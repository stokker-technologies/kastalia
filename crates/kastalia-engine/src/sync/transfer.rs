/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The replica's side of moving files: each goes up or comes down in parts, sealed or opened, hashed and
// written as the parts pass, so a file of any size takes the memory of a few parts. Disk and cipher work
// runs on blocking threads, never on the ones that answer the session.

/* === Imports === */

// Standard Library Imports
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

// Third Party Imports
use kastalia_crypto::blob::{self, BlobKey};
use kastalia_protocol::sync::v1 as pb;
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinSet, spawn_blocking};

// Local Imports
use super::parts::{MAX_WHOLE, PART};
use super::replica::{Client, Link, Stats, server_client, status, timed, transfer_time};
use super::sealed::crypto;
use crate::error::{Error, Result};
use kastalia_blobs::{BlobStore, Folder};

/* === Constants === */

/// The waits before a part that did not arrive is asked for again.
const AGAIN: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(4), Duration::from_secs(10)];

/* === Structs === */

/// Bytes of files on their way, out of how many.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moving {
    pub done: u64,
    pub total: u64,
}

/// One transfer's share of the stats' [`Moving`] bytes, taken back once it ends.
struct Progress<'a> {
    stats: &'a watch::Sender<Stats>,
    up: bool,
    moving: Moving,
}

/// Cuts what is written to it into parts for `sender`, leaving out the first `skip` bytes.
struct Parts {
    sender: mpsc::Sender<Vec<u8>>,
    part: Vec<u8>,
    skip: u64,
    sent: bool,
}

/// Reads the parts a channel brings as one stream.
struct Arriving {
    parts: mpsc::Receiver<Vec<u8>>,
    part: Cursor<Vec<u8>>,
}

/// A server that answered with the first part of a file.
struct Source {
    client: Client,
    request: pb::GetBlobRequest,
    epoch: Option<u32>,
    first: pb::GetBlobResponse,
}

/* === Enums === */

/// How an upload went.
enum Sent {
    /// The server has the file, for which this many bytes went out.
    Bytes(u64),

    /// This device's copy is damaged.
    Damaged,
}

/* === Implementations === */

impl<'a> Progress<'a> {
    fn start(stats: &'a watch::Sender<Stats>, up: bool, total: u64) -> Self {
        let mut progress = Self { stats, up, moving: Moving::default() };
        progress.set(Moving { done: 0, total });
        progress
    }

    fn at(&mut self, done: u64) {
        self.set(Moving {
            done: done.min(self.moving.total),
            total: self.moving.total,
        });
    }

    fn set(&mut self, next: Moving) {
        let last = std::mem::replace(&mut self.moving, next);
        self.stats.send_modify(|stats| {
            let all = if self.up { &mut stats.sending } else { &mut stats.receiving };
            all.done = all.done - last.done + next.done;
            all.total = all.total - last.total + next.total;
        });
    }
}

impl Drop for Progress<'_> {
    fn drop(&mut self) {
        self.set(Moving::default());
    }
}

impl Parts {
    fn send(&mut self) -> std::io::Result<()> {
        self.sent = true;
        let part = std::mem::take(&mut self.part);
        self.sender.blocking_send(part).map_err(|_| std::io::Error::other("the transfer stopped"))
    }

    /// Sends what is left; an empty file is one empty part.
    fn finish(mut self) -> std::io::Result<()> {
        if self.part.is_empty() && self.sent {
            return Ok(());
        }
        self.send()
    }
}

impl Write for Parts {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let skipped = usize::try_from(self.skip).unwrap_or(usize::MAX).min(bytes.len());
        self.skip -= skipped as u64;
        let mut rest = &bytes[skipped..];
        while !rest.is_empty() {
            let (now, later) = rest.split_at(rest.len().min(PART - self.part.len()));
            self.part.extend_from_slice(now);
            rest = later;
            if self.part.len() == PART {
                self.send()?;
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Read for Arriving {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let read = self.part.read(buffer)?;
            if read > 0 || buffer.is_empty() {
                return Ok(read);
            }
            match self.parts.blocking_recv() {
                Some(part) => self.part = Cursor::new(part),
                None => return Ok(0),
            }
        }
    }
}

/* === Public Functions === */

/// Puts a file on the host unless it already holds it, returning the bytes sent. An upload that was cut
/// off goes on where the host's copy ends. A copy missing or damaged here comes from another source first.
pub(super) async fn upload(options: &Link, files: &Folder, hash: &str, size: u64, stats: &watch::Sender<Stats>) -> Result<u64> {
    if files.local_path(hash).is_err() {
        recover(options, files, hash, size, u64::MAX, stats).await?;
    }
    if let Sent::Bytes(sent) = send(options, files, hash, stats).await? {
        return Ok(sent);
    }
    files.remove(hash)?;
    recover(options, files, hash, size, u64::MAX, stats).await?;
    match send(options, files, hash, stats).await? {
        Sent::Bytes(sent) => Ok(sent),
        Sent::Damaged => Err(Error::Sync(format!("This device's copy of file {hash} is damaged"))),
    }
}

/// Brings a file here from whichever source has it, returning its size. Every source is asked at once,
/// so an unreachable server cannot hold up another, and the first to answer sends the rest. A file of
/// more than `most` bytes counts as missing.
pub(super) async fn recover(options: &Link, files: &Folder, hash: &str, size: u64, most: u64, stats: &watch::Sender<Stats>) -> Result<u64> {
    // A Sealed Graph Asks Only by Locator, So No Server Learns Which File It Holds.
    let places: Vec<_> = match &options.sealer() {
        Some(sealer) => sealer.file_locators(hash)?.into_iter().map(|(epoch, locator)| (Some(epoch), locator)).collect(),
        None => vec![(None, hash.to_owned())],
    };
    let mut answers = JoinSet::new();
    for server in std::iter::once(&options.server).chain(&options.sources) {
        for (epoch, place) in &places {
            let Ok(mut client) = server_client(server) else { continue };
            let request = pb::GetBlobRequest {
                graph: options.graph.to_string(),
                hash: place.clone(),
                offset: 0,
                limit: PART as u64,
            };
            let epoch = *epoch;
            answers.spawn(async move {
                // A Server That Knows No Parts Sends the Whole File, Which Takes As Long As It Takes.
                let first = tokio::time::timeout(transfer_time(size), client.get_blob(request.clone())).await.ok()?.ok()?.into_inner();
                Some(Source { client, request, epoch, first })
            });
        }
    }
    while let Some(answer) = answers.join_next().await {
        if let Ok(Some(source)) = answer
            && let Ok(size) = receive(source, options, files, hash, size, most, stats).await
        {
            return Ok(size);
        }
    }
    Err(kastalia_storage::Error::MissingBlob(hash.to_owned()).into())
}

/* === Private Functions === */

/// Sends this device's copy of a file to the host.
async fn send(options: &Link, files: &Folder, hash: &str, stats: &watch::Sender<Stats>) -> Result<Sent> {
    let mut client = server_client(&options.server)?;
    let graph = options.graph.to_string();
    let path = files.local_path(hash)?;
    let length = std::fs::metadata(&path)?.len();
    // A Sealed File Goes Up Under Its Locator; the Same File Always Seals the Same Way.
    let (place, key, total) = match &options.sealer() {
        Some(sealer) => {
            let (locator, key) = sealer.file_key(hash)?;
            (locator, Some(Arc::new(key)), blob::sealed_len(length))
        }
        None => (hash.to_owned(), None, length),
    };
    let begin = pb::BeginBlobRequest {
        graph: graph.clone(),
        hash: place.clone(),
        size: total,
    };
    let begun = match timed(client.begin_blob(begin)).await {
        Ok(begun) => begun.into_inner(),
        Err(error) if error.code() == tonic::Code::Unimplemented => {
            return send_whole(&mut client, graph, files, hash, place, key, total).await;
        }
        Err(error) => return Err(status(error)),
    };
    if begun.stored {
        return Ok(Sent::Bytes(0));
    }
    // The Host Cannot Tell a Damaged File From a Sealed One, So It Is Checked Before Any of It Goes.
    let (checked, name) = (files.clone(), hash.to_owned());
    match spawn_blocking(move || checked.verify(&name)).await.map_err(stopped)? {
        Ok(_) => {}
        Err(kastalia_blobs::Error::Corrupt(_)) => return Ok(Sent::Damaged),
        Err(error) => return Err(error.into()),
    }
    let mut progress = Progress::start(stats, true, total);
    let (mut at, mut sent) = (begun.received, 0);
    progress.at(at);
    'stream: loop {
        let mut parts = parts_of(path.clone(), key.clone(), at);
        while let Some(data) = parts.recv().await {
            let end = at + data.len() as u64;
            let request = pb::PutBlobPartRequest {
                graph: graph.clone(),
                hash: place.clone(),
                size: total,
                offset: at,
                data,
            };
            let stored = tokio::time::timeout(transfer_time(end - at), client.put_blob_part(request))
                .await
                .map_err(|_| Error::Sync(format!("Timed out transferring file {hash}")))?
                .map_err(status)?;
            sent += end - at;
            let received = stored.into_inner().received;
            if received < end && received <= at {
                return Err(Error::Sync(format!("The server lost part of file {hash}. Sending it again.")));
            }
            at = received;
            progress.at(at);
            if at >= total {
                break 'stream;
            }
            // Another Device Sends the Same File, So This One Goes On From There.
            if at != end {
                continue 'stream;
            }
        }
        break;
    }
    match at == total {
        true => Ok(Sent::Bytes(sent)),
        false => Err(Error::Sync(format!("This device's copy of file {hash} could not be read"))),
    }
}

/// Sends a file in one message, to a host that knows no parts.
async fn send_whole(
    client: &mut Client, graph: String, files: &Folder, hash: &str, place: String, key: Option<Arc<BlobKey>>, total: u64,
) -> Result<Sent> {
    if total > MAX_WHOLE {
        return Err(Error::Sync("The server must be updated before it can store files over 256 MB.".into()));
    }
    let sealed = key.is_some();
    let (files, name) = (files.clone(), hash.to_owned());
    let read = spawn_blocking(move || -> Result<Vec<u8>> {
        let data = files.get(&name)?;
        match key {
            Some(key) => blob::seal(&key, &data).map_err(crypto),
            None => Ok(data),
        }
    });
    let data = match read.await.map_err(stopped)? {
        Ok(data) => data,
        Err(Error::Blob(kastalia_blobs::Error::Corrupt(_))) => return Ok(Sent::Damaged),
        Err(error) => return Err(error),
    };
    let timeout = |_| Error::Sync(format!("Timed out transferring file {hash}"));
    // GetBlob Doubles as the Existence Check There.
    let request = pb::GetBlobRequest {
        graph: graph.clone(),
        hash: place.clone(),
        ..pb::GetBlobRequest::default()
    };
    match tokio::time::timeout(transfer_time(total), client.get_blob(request)).await.map_err(timeout)? {
        Ok(found) if found.get_ref().data == data => return Ok(Sent::Bytes(0)),
        Err(error) if error.code() != tonic::Code::NotFound => return Err(status(error)),
        _ => {}
    }
    let locator = if sealed { place.clone() } else { String::new() };
    let request = pb::PutBlobRequest { graph, data, locator };
    let stored = tokio::time::timeout(transfer_time(total), client.put_blob(request)).await.map_err(timeout)?.map_err(status)?;
    if stored.into_inner().hash != place {
        return Err(Error::Sync(format!("The server did not store file {hash}")));
    }
    Ok(Sent::Bytes(total))
}

/// Takes the file `source` started to send, checking it as it is written.
async fn receive(
    mut source: Source, options: &Link, files: &Folder, hash: &str, size: u64, most: u64, stats: &watch::Sender<Stats>,
) -> Result<u64> {
    // A Host That Knows No Parts Sent the Whole File.
    let total = if source.first.size == 0 { source.first.data.len() as u64 } else { source.first.size };
    let key = match (source.epoch, &options.sealer()) {
        (Some(epoch), Some(sealer)) => Some(sealer.file_key_of(epoch, hash)?),
        _ => None,
    };
    // Text That Names a File Carries No Size Here.
    let expected = match key {
        _ if size == u64::MAX => total,
        Some(_) => blob::sealed_len(size),
        None => size,
    };
    if total != expected || total > most {
        return Err(kastalia_storage::Error::MissingBlob(hash.to_owned()).into());
    }
    let (sender, parts) = mpsc::channel(1);
    let (files, name) = (files.clone(), hash.to_owned());
    let storing = spawn_blocking(move || -> Result<u64> {
        let mut writer = files.writer()?;
        let mut arriving = Arriving { parts, part: Cursor::default() };
        match key {
            Some(key) => blob::open_stream(&key, &mut arriving, &mut writer).map_err(crypto)?,
            None => {
                std::io::copy(&mut arriving, &mut writer)?;
            }
        }
        // A Stream Cut Short Does Not Hash Right, So It Is Never Stored.
        Ok(writer.finish(Some(&name))?.1)
    });
    let mut progress = Progress::start(stats, false, total);
    let mut data = source.first.data;
    let mut at = 0;
    loop {
        at += data.len() as u64;
        progress.at(at);
        // Refused Parts Mean the File Did Not Open, Which Storing It Answers With.
        if sender.send(data).await.is_err() || at >= total {
            break;
        }
        source.request.offset = at;
        data = next_part(&mut source.client, &source.request).await?;
        if data.is_empty() {
            break;
        }
    }
    drop(sender);
    storing.await.map_err(stopped)?
}

/// Asks for a part until it comes, a few times.
async fn next_part(client: &mut Client, request: &pb::GetBlobRequest) -> Result<Vec<u8>> {
    let mut waits = AGAIN.iter();
    loop {
        let failed = match tokio::time::timeout(transfer_time(request.limit), client.get_blob(request.clone())).await {
            Ok(Ok(part)) => return Ok(part.into_inner().data),
            Ok(Err(error)) => status(error),
            Err(_) => Error::Sync(format!("Timed out transferring file {}", request.hash)),
        };
        let Some(wait) = waits.next().filter(|_| matches!(failed, Error::Sync(_))) else { return Err(failed) };
        tokio::time::sleep(*wait).await;
    }
}

/// Reads the file at `path`, sealed under `key` when there is one, as parts that start after `skip`
/// bytes. The channel holds one part ahead of the one being sent, and ends early when reading fails.
fn parts_of(path: PathBuf, key: Option<Arc<BlobKey>>, skip: u64) -> mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel(1);
    spawn_blocking(move || {
        let mut parts = Parts {
            sender,
            part: Vec::new(),
            skip,
            sent: skip > 0,
        };
        let read = || -> Result<()> {
            let mut file = std::fs::File::open(&path)?;
            match &key {
                Some(key) => blob::seal_stream(key, file, &mut parts).map_err(crypto)?,
                None => {
                    std::io::copy(&mut file, &mut parts)?;
                }
            }
            Ok(parts.finish()?)
        };
        // The Receiver Tells a File Cut Short by Its Length.
        let _ = read();
    });
    receiver
}

fn stopped(error: tokio::task::JoinError) -> Error {
    Error::Sync(error.to_string())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    async fn read(path: PathBuf, key: Option<Arc<BlobKey>>, skip: u64) -> Vec<Vec<u8>> {
        let mut parts = parts_of(path, key, skip);
        let mut out = Vec::new();
        while let Some(part) = parts.recv().await {
            out.push(part);
        }
        out
    }

    #[tokio::test]
    async fn a_file_is_cut_into_parts_that_resume_anywhere() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("file");
        let bytes: Vec<u8> = (0..2 * PART + 7).map(|at| (at % 253) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let key = Arc::new(BlobKey::new(&kastalia_crypto::GraphKey::generate(1).unwrap(), &[7; 32]).unwrap());
        let sealed = blob::seal(&key, &bytes).unwrap();
        assert_eq!(sealed.len() as u64, blob::sealed_len(bytes.len() as u64));
        for (key, whole) in [(None, &bytes), (Some(key), &sealed)] {
            let parts = read(path.clone(), key.clone(), 0).await;
            assert_eq!(parts.iter().map(Vec::len).collect::<Vec<_>>(), [PART, PART, whole.len() - 2 * PART]);
            assert!(parts.concat() == *whole);
            for skip in [1, PART, PART + 70_000] {
                assert!(read(path.clone(), key.clone(), skip as u64).await.concat() == whole[skip..]);
            }
        }
        std::fs::write(&path, b"").unwrap();
        assert_eq!(read(path, None, 0).await, [Vec::<u8>::new()], "an empty file is one empty part");
    }

    #[test]
    fn progress_adds_up_over_files_and_goes_with_them() {
        let stats = watch::channel(Stats::default()).0;
        let mut first = Progress::start(&stats, true, 100);
        let mut second = Progress::start(&stats, true, 50);
        first.at(40);
        second.at(70);
        assert_eq!(stats.borrow().sending, Moving { done: 90, total: 150 });
        drop(second);
        assert_eq!(stats.borrow().sending, Moving { done: 40, total: 100 });
        drop(first);
        assert_eq!(*stats.borrow(), Stats::default());
    }
}
