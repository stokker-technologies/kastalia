/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Each request has a JSON header and raw little-endian PCM. Replies are JSON.
//! Each frame begins with its byte count as a little-endian u32.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::io::{self, Read, Write};
use std::path::PathBuf;

// Third Party Imports
use serde::{Deserialize, Serialize};

// Local Imports
use crate::Segment;

/* === Constants === */

pub(super) const MAX_SAMPLES: usize = 10 * 60 * 16_000;
const HEADER_LIMIT: usize = 128 * 1024;
const REPLY_LIMIT: usize = 2 * 1024 * 1024;

/* === Macros === */

/* === Type Aliases === */

pub(super) type Reply = Result<Recognition, String>;

/* === Structs === */

#[derive(Serialize, Deserialize)]
pub(super) struct Header {
    pub path: PathBuf,
    pub language: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Recognition {
    pub text: String,
    pub segments: Vec<Segment>,
    pub language: Option<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

pub(super) fn send_request(mut writer: impl Write, header: &Header, pcm: &[i16]) -> io::Result<()> {
    write_frame(&mut writer, &serde_json::to_vec(header)?, HEADER_LIMIT)?;
    write_length(&mut writer, std::mem::size_of_val(pcm), MAX_SAMPLES * 2)?;
    let mut buffer = [0; 16 * 1024];
    for samples in pcm.chunks(buffer.len() / 2) {
        for (pair, sample) in buffer.as_chunks_mut::<2>().0.iter_mut().zip(samples) {
            *pair = sample.to_le_bytes();
        }
        writer.write_all(&buffer[..samples.len() * 2])?;
    }
    writer.flush()
}

pub(super) fn receive_request(mut reader: impl Read) -> io::Result<Option<(Header, Vec<f32>)>> {
    let mut length = [0; 4];
    if reader.read(&mut length[..1])? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut length[1..])?;
    let header = read_body(&mut reader, length, HEADER_LIMIT)?;
    let header = serde_json::from_slice(&header)?;
    reader.read_exact(&mut length)?;
    if length[0] & 1 != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "incomplete PCM sample"));
    }
    let bytes = read_body(reader, length, MAX_SAMPLES * 2)?;
    let samples = bytes.as_chunks::<2>().0.iter().map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32768.0).collect();
    Ok(Some((header, samples)))
}

pub(super) fn send_reply(mut writer: impl Write, reply: &Reply) -> io::Result<()> {
    write_frame(&mut writer, &serde_json::to_vec(reply)?, REPLY_LIMIT)?;
    writer.flush()
}

pub(super) fn receive_reply(mut reader: impl Read) -> io::Result<Reply> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    Ok(serde_json::from_slice(&read_body(reader, length, REPLY_LIMIT)?)?)
}

/* === Private Functions === */

fn write_frame(mut writer: impl Write, bytes: &[u8], limit: usize) -> io::Result<()> {
    write_length(&mut writer, bytes.len(), limit)?;
    writer.write_all(bytes)
}

fn write_length(mut writer: impl Write, length: usize, limit: usize) -> io::Result<()> {
    validate(length, limit)?;
    writer.write_all(&(length as u32).to_le_bytes())
}

fn read_body(mut reader: impl Read, length: [u8; 4], limit: usize) -> io::Result<Vec<u8>> {
    let length = u32::from_le_bytes(length) as usize;
    validate(length, limit)?;
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn validate(length: usize, limit: usize) -> io::Result<()> {
    if length == 0 || length > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid Whisper frame length"));
    }
    Ok(())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_requests() {
        let header = Header {
            path: "café/model.bin".into(),
            language: Some("it".into()),
        };
        let mut bytes = Vec::new();
        for _ in 0..2 {
            send_request(&mut bytes, &header, &[i16::MIN, 0, 16384]).unwrap();
        }
        let mut input = bytes.as_slice();
        for _ in 0..2 {
            let (decoded, samples) = receive_request(&mut input).unwrap().unwrap();
            assert_eq!(decoded.path, header.path);
            assert_eq!(decoded.language, header.language);
            assert_eq!(samples, [-1.0, 0.0, 0.5]);
        }
        assert!(receive_request(input).unwrap().is_none());
    }

    #[test]
    fn rejects_invalid_frames_before_allocation() {
        for length in [0, u32::MAX] {
            assert!(receive_request(&length.to_le_bytes()[..]).is_err());
            assert!(receive_reply(&length.to_le_bytes()[..]).is_err());
        }
        let mut request = Vec::new();
        send_request(&mut request, &Header { path: "test".into(), language: None }, &[1]).unwrap();
        request.truncate(request.len() - 6);
        for length in [1, MAX_SAMPLES as u32 * 2 + 2, 4] {
            let bytes = [&request[..], &length.to_le_bytes()].concat();
            assert!(receive_request(bytes.as_slice()).is_err());
        }
    }
}
