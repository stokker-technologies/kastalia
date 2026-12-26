/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A blob store in an S3-compatible bucket, with a local folder as its cache.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::io::{Read, Write};
use std::path::PathBuf;

// Third Party Imports
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use tokio::runtime::Runtime;

// Local Imports
use crate::layout::{self, LayoutFingerprint, OpenOutcome, STAMP, StorageFormat, StorageLayout};
use crate::{BlobStore, Error, Folder, Result, check, hash};
use harmos_storage::StorageFuture;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Blobs in a bucket under `prefix/ab/abcdef…`, cached in a local folder. A blob is cached when it is
/// stored or first read, and uploaded only if the bucket lacks it.
///
/// The object store client is async; the store keeps a small runtime of its own and blocks on it, so
/// its calls must not run inside another Tokio runtime.
pub struct S3 {
    bucket: AmazonS3,
    prefix: String,
    cache: Folder,
    runtime: Runtime,
    outcome: OpenOutcome,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl S3 {
    /// A store configured from the `AWS_*` environment variables, such as `AWS_BUCKET`, `AWS_REGION`,
    /// `AWS_ENDPOINT_URL`, `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`.
    pub fn from_env(prefix: impl Into<String>, cache: impl Into<PathBuf>) -> Result<Self> {
        Self::with(AmazonS3Builder::from_env(), prefix, cache)
    }

    /// A store over a configured builder, for a bucket or endpoint chosen in settings. Opening reads
    /// the stamp under the prefix, refuses a layout this build cannot read, and stamps a new or
    /// unstamped prefix with this build's layout.
    pub fn with(builder: AmazonS3Builder, prefix: impl Into<String>, cache: impl Into<PathBuf>) -> Result<Self> {
        let bucket = builder.build().map_err(remote)?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let mut store = Self {
            bucket,
            prefix: prefix.into().trim_matches('/').to_owned(),
            cache: Folder::new(cache),
            runtime,
            outcome: OpenOutcome::Current,
        };
        store.outcome = store.open()?;
        Ok(store)
    }

    fn open(&self) -> Result<OpenOutcome> {
        let key = Path::from(format!("{}/{STAMP}", self.prefix).trim_start_matches('/'));
        let found = match self.runtime.block_on(async { self.bucket.get(&key).await?.bytes().await }) {
            Ok(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            Err(object_store::Error::NotFound { .. }) => None,
            Err(error) => return Err(remote(error)),
        };
        let outcome = layout::classify(found.as_deref())?;
        if found.as_deref() != Some(layout::stamp().as_str()) {
            let stamp = PutPayload::from(layout::stamp().into_bytes());
            self.runtime.block_on(self.bucket.put(&key, stamp)).map_err(remote)?;
        }
        Ok(outcome)
    }

    fn key(&self, hash: &str) -> Result<Path> {
        check(hash)?;
        let key = format!("{}/{}/{hash}", self.prefix, &hash[..2]);
        Ok(Path::from(key.trim_start_matches('/')))
    }

    fn remote_has(&self, hash: &str) -> Result<bool> {
        let key = self.key(hash)?;
        match self.runtime.block_on(self.bucket.head(&key)) {
            Ok(_) => Ok(true),
            Err(object_store::Error::NotFound { .. }) => Ok(false),
            Err(error) => Err(remote(error)),
        }
    }

    /// Downloads a blob the cache lacks, checking it against its hash.
    fn fetch(&self, hash: &str) -> Result<()> {
        if self.cache.has(hash)? {
            return Ok(());
        }
        let key = self.key(hash)?;
        let bytes = self.runtime.block_on(async { self.bucket.get(&key).await?.bytes().await }).map_err(|error| match error {
            object_store::Error::NotFound { .. } => Error::Missing(hash.to_owned()),
            error => remote(error),
        })?;
        if crate::hash(&bytes) != hash {
            return Err(Error::Corrupt(hash.to_owned()));
        }
        self.cache.put_hashed(hash, &bytes)
    }
}

impl StorageLayout for S3 {
    fn format(&self) -> StorageFormat {
        layout::format()
    }

    fn open_outcome(&self) -> OpenOutcome {
        self.outcome.clone()
    }

    fn layout_fingerprint(&self) -> StorageFuture<'_, LayoutFingerprint> {
        Box::pin(async { Ok(layout::fingerprint()) })
    }
}

impl BlobStore for S3 {
    fn put(&self, bytes: &[u8]) -> Result<String> {
        let hash = hash(bytes);
        self.cache.put_hashed(&hash, bytes)?;
        if !self.remote_has(&hash)? {
            let key = self.key(&hash)?;
            self.runtime.block_on(self.bucket.put(&key, PutPayload::from(bytes.to_vec()))).map_err(remote)?;
        }
        Ok(hash)
    }

    fn put_from(&self, reader: &mut dyn Read, expected: Option<&str>) -> Result<(String, u64)> {
        let (hash, size) = self.cache.put_from(reader, expected)?;
        if !self.remote_has(&hash)? {
            let bytes = self.cache.get(&hash)?;
            self.runtime.block_on(self.bucket.put(&self.key(&hash)?, PutPayload::from(bytes))).map_err(remote)?;
        }
        Ok((hash, size))
    }

    fn copy_to(&self, hash: &str, writer: &mut dyn Write) -> Result<u64> {
        self.fetch(hash)?;
        self.cache.copy_to(hash, writer)
    }

    fn repair(&self, bytes: &[u8]) -> Result<String> {
        let hash = hash(bytes);
        let key = self.key(&hash)?;
        self.runtime.block_on(self.bucket.put(&key, PutPayload::from(bytes.to_vec()))).map_err(remote)?;
        self.cache.repair(bytes)
    }

    fn get(&self, hash: &str) -> Result<Vec<u8>> {
        self.fetch(hash)?;
        self.cache.get(hash)
    }

    fn get_limited(&self, hash: &str, limit: u64) -> Result<Vec<u8>> {
        if self.cache.has(hash)? {
            return self.cache.get_limited(hash, limit);
        }
        let key = self.key(hash)?;
        let size = self.runtime.block_on(self.bucket.head(&key)).map_err(remote)?.size;
        if size > limit {
            return Err(Error::Limit(limit));
        }
        let bytes =
            if size == 0 { Vec::new() } else { self.runtime.block_on(self.bucket.get_range(&key, 0..size)).map_err(remote)?.to_vec() };
        if crate::hash(&bytes) != hash {
            return Err(Error::Corrupt(hash.into()));
        }
        self.cache.put_hashed(hash, &bytes)?;
        Ok(bytes)
    }

    fn has(&self, hash: &str) -> Result<bool> {
        Ok(self.cache.has(hash)? || self.remote_has(hash)?)
    }

    fn local_path(&self, hash: &str) -> Result<PathBuf> {
        self.fetch(hash)?;
        self.cache.local_path(hash)
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn remote(error: impl std::fmt::Display) -> Error {
    Error::Remote(error.to_string())
}

/* === Tests === */
