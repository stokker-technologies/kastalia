/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Structural checks for encoded speech files.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::AudioFormat;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl AudioFormat {
    pub(crate) fn accepts_header(self, bytes: &[u8; 12]) -> bool {
        match self {
            Self::Mp3 => id3_len(bytes).is_some() || frame_len(bytes).is_some(),
            Self::Wav => bytes.starts_with(b"RIFF") && &bytes[8..] == b"WAVE",
            Self::OggOpus => bytes.starts_with(b"OggS\x00\x02"),
        }
    }

    pub(crate) fn accepts(self, bytes: &[u8]) -> bool {
        let Some(header) = bytes.first_chunk() else { return false };
        if !self.accepts_header(header) {
            return false;
        }
        match self {
            Self::Mp3 => mp3(bytes),
            Self::Wav => wave(bytes),
            Self::OggOpus => opus(bytes),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn id3_len(bytes: &[u8]) -> Option<usize> {
    let [b'I', b'D', b'3', version @ 2..=4, 0..=254, flags, size @ ..] = bytes.get(..10)? else {
        return None;
    };
    // The four size bytes are synchsafe (seven bits each), excluding header and optional v2.4 footer.
    if size.iter().any(|byte| *byte >= 128) {
        return None;
    }
    let payload = size.iter().fold(0usize, |len, byte| (len << 7) | usize::from(*byte));
    let footer = *version == 4 && flags & 0x10 != 0;
    Some(10 + payload + if footer { 10 } else { 0 })
}

fn frame_len(bytes: &[u8]) -> Option<usize> {
    let [0xff, flags, indices, mode, ..] = *bytes else { return None };
    // Eleven sync bits, Layer III, and no reserved emphasis.
    if flags & 0xe6 != 0xe2 || mode & 3 == 2 {
        return None;
    }
    let version = (flags >> 3) & 3;
    let divisor = match version {
        3 => 1,
        2 => 2,
        0 => 4,
        _ => return None,
    };
    let sample_rate = [44100, 48000, 32000].get(usize::from((indices >> 2) & 3))? / divisor;
    let bitrate_index = usize::from(indices >> 4);
    if bitrate_index == 0 || bitrate_index == 15 {
        return None;
    }
    // MPEG-1 carries 1152 samples per frame, MPEG-2 and 2.5 carry 576.
    let (factor, rates) = if version == 3 {
        (144000, [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320])
    } else {
        (72000, [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160])
    };
    Some(factor * rates[bitrate_index - 1] / sample_rate + usize::from((indices >> 1) & 1))
}

fn mp3(bytes: &[u8]) -> bool {
    let Some(frames) = bytes.get(id3_len(bytes).unwrap_or(0)..) else { return false };
    let Some(rest) = frame_len(frames).and_then(|len| frames.get(len..)) else { return false };
    rest.is_empty() || frame_len(rest).is_some_and(|len| len <= rest.len())
}

fn wave(bytes: &[u8]) -> bool {
    let riff_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    if riff_size != bytes.len() - 8 {
        return false;
    }
    let mut chunks = &bytes[12..];
    let mut format = false;
    let mut data = false;
    while !chunks.is_empty() {
        let Some((header, rest)) = chunks.split_first_chunk::<8>() else { return false };
        let size = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
        if size > rest.len() {
            return false;
        }
        match &header[..4] {
            b"fmt " => format = size >= 16,
            b"data" => data = size > 0,
            _ => {}
        }
        // RIFF pads odd-sized chunks to an even boundary.
        let Some(next) = rest.get(size + (size & 1)..) else { return false };
        chunks = next;
    }
    format && data
}

fn opus(bytes: &[u8]) -> bool {
    // The first Ogg page contains exactly the Opus identification packet.
    let Some((&count, rest)) = bytes.get(26..).and_then(|rest| rest.split_first()) else { return false };
    let Some((segments, payload)) = rest.split_at_checked(usize::from(count)) else { return false };
    let Some((&last, full)) = segments.split_last() else { return false };
    if last == 255 || full.iter().any(|&n| n != 255) {
        return false;
    }
    let Some(packet) = payload.get(..full.len() * 255 + usize::from(last)) else { return false };
    packet.len() >= 19 && packet.starts_with(b"OpusHead") && packet[8] < 16 && packet[9] != 0
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::AudioFormat::*;

    #[test]
    fn consecutive_frames() {
        let mut frame = vec![0xff, 0xfb, 0x90, 0x64];
        frame.resize(417, 0);
        assert!(Mp3.accepts(&frame));
        assert!(!Mp3.accepts(&frame[..416]));
        let mut pair = frame.repeat(2);
        assert!(Mp3.accepts(&pair));
        assert!(!Mp3.accepts(&pair[..833]));
        for invalid in [[0xff, 0xf3, 0xfc, 0], [0xff, 0xeb, 0x90, 0], [0xff, 0xfb, 0x9c, 0], [0xff, 0xfd, 0x90, 0]] {
            pair[417..421].copy_from_slice(&invalid);
            assert!(!Mp3.accepts(&pair));
        }
        let mut padded = vec![0xff, 0xf3, 0x82, 0];
        padded.resize(209, 0);
        assert!(Mp3.accepts(&padded.repeat(2)));
    }

    #[test]
    fn id3_size() {
        let mut clip = b"ID3\x04\0\0\0\0\x01\x01".to_vec();
        clip.resize(10 + 129, 0);
        assert!(!Mp3.accepts(&clip));
        clip.extend([0xff, 0xfb, 0x90, 0x64]);
        clip.resize(139 + 417, 0);
        assert!(Mp3.accepts(&clip));
        for size in [0, 2, 128] {
            clip[9] = size;
            assert!(!Mp3.accepts(&clip));
        }
    }

    #[test]
    fn wave_chunks() {
        let mut wave = *b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";
        assert!(Wav.accepts(&wave));
        assert!(!Wav.accepts(&wave[..45]));
        for offset in [12, 16, 36, 40] {
            let mut invalid = wave;
            invalid[offset] = 0xff;
            assert!(!Wav.accepts(&invalid));
        }
        wave[4] = 4;
        assert!(!Wav.accepts(&wave));
    }

    #[test]
    fn opus_page() {
        let mut page = b"OggS\0\x02".to_vec();
        page.resize(26, 0);
        page.extend(b"\x01\x13OpusHead\x01\x02\0\0\x80\xbb\0\0\0\0\0");
        assert!(OggOpus.accepts(&page));
        for len in 0..page.len() {
            assert!(!OggOpus.accepts(&page[..len]));
        }
        for offset in [4, 5, 26, 27, 28] {
            let mut invalid = page.clone();
            invalid[offset] = 0xff;
            assert!(!OggOpus.accepts(&invalid));
        }
    }
}
