/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Self-update. A `Source` names the feed to ask and the key updates must be signed with; `check`
// reads the feed, `download` streams the update to disk while checking its signature, and
// `Install::stage` unpacks it beside the install while the app runs; `Install::finish` puts it in
// place when the app restarts or quits. Every call blocks, so the app runs them off the UI thread.

/* === Modules === */

pub mod error;
pub mod feed;
pub mod install;
pub mod stage;
pub mod verify;

/* === Re-Exports === */

pub use error::{Error, Result};
pub use feed::{Asset, Feed};
pub use install::Install;
pub use semver::Version;
pub use stage::Staged;
pub use verify::Key;

/* === Imports === */

// Standard Library Imports
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

// Third Party Imports

// Local Imports

/* === Constants === */

/// The feed's file name in a release.
pub const FEED_FILE: &str = "latest.json";

/// The largest feed read.
const FEED_LIMIT: u64 = 1 << 20;

/// The largest update downloaded.
const DOWNLOAD_LIMIT: u64 = 1 << 30;

/// How long connecting and each read may take.
const TIMEOUT: Duration = Duration::from_secs(30);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Where updates come from: the feed's address (`https://`, `http://` or `file://`) and the key
/// that must have signed them. Without a key, releases are offered as a download page only.
#[derive(Clone, Debug)]
pub struct Source {
    pub feed: String,
    pub key: Option<Key>,
    /// Sent as the User-Agent, such as `Kastalia/0.1.0`.
    pub agent: String,
}

/// A newer release than the running one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub notes: String,
    pub page: Option<String>,
    /// The signed file this install can update itself with, if any.
    pub asset: Option<Asset>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Source {
    /// The release to offer an app at `current` installed as `install`, if the feed has a newer one.
    pub fn check(&self, current: &Version, install: &Install) -> Result<Option<Release>> {
        let mut text = String::new();
        self.open(&self.feed)?.0.take(FEED_LIMIT).read_to_string(&mut text)?;
        let keys = if install.applies_itself() { install.platform_keys() } else { Vec::new() };
        Feed::parse(&text)?.offer(current, &keys, self.key.is_some())
    }

    /// Downloads `release`'s asset into `folder`, reporting bytes done and the total when known, and
    /// returns the file once its signature holds. A file that fails the check is deleted.
    pub fn download(&self, release: &Release, folder: &Path, mut progress: impl FnMut(u64, Option<u64>)) -> Result<PathBuf> {
        let asset = release.asset.as_ref().ok_or(Error::Unsupported("this release has no update for this install"))?;
        let key = self.key.as_ref().ok_or(Error::Unsupported("this build has no update key"))?;
        let name = file_name(&asset.url)?;
        let signature = verify::signature(&asset.signature)?;
        // The Signature Names the File It Was Made For, and That Name Carries the Version, So an Old
        // Signed Installer Cannot Pass for a New Release.
        let signed = verify::signed_file(&signature).unwrap_or_default();
        if signed != name || !name.contains(&format!("-{}-", release.version)) {
            return Err(Error::Signature(format!("it was made for {signed:?}, not {name:?} of version {}", release.version)));
        }
        let mut verifier = key.verifier(&signature)?;

        std::fs::create_dir_all(folder)?;
        let path = folder.join(&name);
        let partial = folder.join(format!("{name}.part"));
        let (mut reader, length) = self.open(&asset.url)?;
        let total = length.or(asset.size);
        if total.is_some_and(|total| total > DOWNLOAD_LIMIT) {
            return Err(Error::TooLarge(DOWNLOAD_LIMIT));
        }
        let result = (|| {
            let mut file = std::fs::File::create(&partial)?;
            let mut buffer = vec![0; 256 * 1024];
            let mut done = 0u64;
            loop {
                let read = reader.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                done += read as u64;
                if done > DOWNLOAD_LIMIT {
                    return Err(Error::TooLarge(DOWNLOAD_LIMIT));
                }
                verifier.update(&buffer[..read]);
                file.write_all(&buffer[..read])?;
                progress(done, total);
            }
            file.sync_all()?;
            verifier.finalize()?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = std::fs::remove_file(&partial);
            return Err(error);
        }
        std::fs::rename(&partial, &path)?;
        // Earlier Downloads Are No Longer Needed.
        for entry in std::fs::read_dir(folder)?.flatten() {
            if entry.path() != path {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(path)
    }

    /// A reader over `address` and its length when known.
    fn open(&self, address: &str) -> Result<(Box<dyn Read>, Option<u64>)> {
        if let Some(path) = local_path(address) {
            let file = std::fs::File::open(path)?;
            let length = file.metadata().ok().map(|metadata| metadata.len());
            return Ok((Box::new(file), length));
        }
        if !(address.starts_with("https://") || address.starts_with("http://")) {
            return Err(Error::Feed(format!("unsupported address {address:?}")));
        }
        let client = reqwest::blocking::Client::builder().user_agent(&self.agent).connect_timeout(TIMEOUT).timeout(None).build()?;
        let response = client.get(address).send()?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(Error::Network(format!("nothing is published at {address}")));
        }
        let response = response.error_for_status()?;
        let length = response.content_length();
        Ok((Box::new(response), length))
    }
}

/* === Public Functions === */

/// The file name at the end of `url`, refused unless it is a plain name.
pub fn file_name(url: &str) -> Result<String> {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default();
    let plain =
        !name.is_empty() && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if plain { Ok(name.to_owned()) } else { Err(Error::Feed(format!("the update address {url:?} does not end in a file name"))) }
}

/* === Private Functions === */

/// The path a `file://` address names.
fn local_path(address: &str) -> Option<PathBuf> {
    let rest = address.strip_prefix("file://")?;
    // `file:///C:/x` Names `C:/x` on Windows.
    let rest = match rest.as_bytes() {
        [b'/', _, b':', ..] => &rest[1..],
        _ => rest,
    };
    Some(PathBuf::from(rest))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    struct Signer(minisign::KeyPair);

    impl Signer {
        fn new() -> Self {
            Self(minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).unwrap())
        }

        /// The public key as cargo-packager writes it.
        fn key(&self) -> Key {
            Key::parse(&STANDARD.encode(self.0.pk.to_box().unwrap().to_string())).unwrap()
        }

        /// A `.sig` for `bytes` named `file`, as cargo-packager writes it.
        fn sign(&self, bytes: &[u8], file: &str) -> String {
            let comment = format!("timestamp:1\tfile:{file}");
            let signed = minisign::sign(None, &self.0.sk, bytes, Some(&comment), Some("signature from cargo-packager secret key")).unwrap();
            STANDARD.encode(signed.to_string())
        }
    }

    /// A `file://` address for `path`, with forward slashes, so `C:\x` becomes `file:///C:/x`.
    fn file_url(path: &Path) -> String {
        let path = path.display().to_string().replace('\\', "/");
        if path.starts_with('/') { format!("file://{path}") } else { format!("file:///{path}") }
    }

    fn release(folder: &Path, name: &str, bytes: &[u8], signature: String) -> Release {
        std::fs::write(folder.join(name), bytes).unwrap();
        let url = file_url(&folder.join(name));
        Release {
            version: Version::new(0, 1, 1),
            notes: String::new(),
            page: None,
            asset: Some(Asset { url, signature, size: None }),
        }
    }

    #[test]
    fn checks_a_local_feed() {
        let folder = tempfile::tempdir().unwrap();
        let feed = folder.path().join(FEED_FILE);
        std::fs::write(&feed, r#"{ "version": "0.1.1", "page": "https://example.com" }"#).unwrap();
        let source = Source {
            feed: file_url(&feed),
            key: None,
            agent: "test".into(),
        };
        let release = source.check(&Version::new(0, 1, 0), &Install::Portable).unwrap().unwrap();
        assert_eq!((release.version, release.page.as_deref()), (Version::new(0, 1, 1), Some("https://example.com")));
        assert!(source.check(&Version::new(0, 1, 1), &Install::Portable).unwrap().is_none());
    }

    #[test]
    fn downloads_a_signed_update() {
        let (signer, source_dir, cache) = (Signer::new(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let name = "kastalia-0.1.1-x86_64-unknown-linux-gnu.AppImage";
        let bytes = vec![7u8; 600_000];
        let release = release(source_dir.path(), name, &bytes, signer.sign(&bytes, name));
        let source = Source {
            feed: String::new(),
            key: Some(signer.key()),
            agent: "test".into(),
        };
        let mut seen = 0;
        let path = source.download(&release, cache.path(), |done, total| {
            seen = done;
            assert_eq!(total, Some(600_000));
        });
        assert_eq!(std::fs::read(path.unwrap()).unwrap(), bytes);
        assert_eq!(seen, 600_000);
    }

    #[test]
    fn refuses_tampered_or_mismatched_updates() {
        let (signer, source_dir, cache) = (Signer::new(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let name = "kastalia-0.1.1-x86_64-unknown-linux-gnu.AppImage";
        let source = Source {
            feed: String::new(),
            key: Some(signer.key()),
            agent: "test".into(),
        };

        // Changed Bytes.
        let tampered = release(source_dir.path(), name, b"evil", signer.sign(b"good", name));
        assert!(matches!(source.download(&tampered, cache.path(), |_, _| {}), Err(Error::Signature(_))));
        assert!(std::fs::read_dir(cache.path()).unwrap().next().is_none(), "a failed download leaves nothing behind");

        // A Validly Signed but Older File Offered as the New Version.
        let old = "kastalia-0.1.0-x86_64-unknown-linux-gnu.AppImage";
        let replayed = release(source_dir.path(), old, b"old", signer.sign(b"old", old));
        assert!(matches!(source.download(&replayed, cache.path(), |_, _| {}), Err(Error::Signature(_))));

        // Another Key.
        let stranger = Signer::new();
        let foreign = release(source_dir.path(), name, b"good", stranger.sign(b"good", name));
        assert!(matches!(source.download(&foreign, cache.path(), |_, _| {}), Err(Error::Signature(_))));
    }

    #[test]
    fn reads_keys_in_every_shape() {
        let signer = Signer::new();
        let text = signer.0.pk.to_box().unwrap().to_string();
        let line = text.lines().nth(1).unwrap();
        for shape in [STANDARD.encode(&text), text.clone(), line.to_owned()] {
            let key = Key::parse(&shape).unwrap();
            let signature = verify::signature(&signer.sign(b"x", "f")).unwrap();
            key.verify(b"x", &signature).unwrap();
        }
        assert!(Key::parse("  ").is_err());
    }

    #[test]
    fn takes_plain_file_names_only() {
        assert_eq!(
            file_name("https://e.com/d/kastalia-0.1.1-x86_64-pc-windows-msvc-setup.exe?x=1").unwrap(),
            "kastalia-0.1.1-x86_64-pc-windows-msvc-setup.exe"
        );
        assert!(file_name("https://e.com/d/").is_err());
        assert!(file_name("https://e.com/d/..").is_err());
        assert!(file_name("https://e.com/d/a%2F..%2Fb").is_err());
    }
}
