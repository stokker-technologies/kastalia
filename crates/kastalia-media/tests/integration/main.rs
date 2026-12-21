/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Decoding from extensionless local files.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{fs, path::PathBuf, time::Duration};

// Third Party Imports
use tempfile::TempDir;

// Local Imports
use kastalia_media::{Error, Recording, decode_for_speech};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn wav(rate: u32) -> Vec<u8> {
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + rate * 2).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend(b"\x02\0\x10\0data");
    bytes.extend((rate * 2).to_le_bytes());
    for i in 0..rate {
        let sample = (std::f64::consts::TAU * 440. * i as f64 / rate as f64).sin();
        bytes.extend(((sample * 16000.) as i16).to_le_bytes());
    }
    bytes
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn check(name: &str, rate: u32, channels: usize, tolerance: f64) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("blob");
    if name == "wav" {
        fs::write(&path, wav(rate)).unwrap()
    } else {
        fs::copy(fixture(name), &path).unwrap();
    }
    let audio = decode_for_speech(&path).unwrap();
    assert_eq!(audio.sample_rate, 16000);
    assert!((audio.pcm.len() as f64 / 16000. - 1.).abs() < tolerance);
    pitch(&audio.pcm.iter().map(|&sample| f32::from(sample)).collect::<Vec<_>>(), audio.sample_rate);

    let mut recording = Recording::open(path).unwrap();
    let format = recording.format();

    assert_eq!((format.rate, format.channels), (rate, channels));
    // Raw AAC Does Not State Its Length, and GStreamer Does Not Guess One
    let unknown = cfg!(target_os = "linux") && name == "sine.aac";
    assert!(format.duration.map_or(unknown, |duration| (duration.as_secs_f64() - 1.).abs() < tolerance));
    if name == "sine.opus" {
        assert_eq!(format.duration, Some(Duration::from_secs(1)));
    }
    let mut left = Vec::new();
    while let Some(chunk) = recording.read().unwrap() {
        assert!((chunk.position.as_secs_f64() - left.len() as f64 / rate as f64).abs() < 1e-6);
        left.extend(chunk.samples.into_iter().step_by(channels));
        assert!(left.len() < rate as usize * 2);
    }

    assert!((left.len() as f64 / rate as f64 - 1.).abs() < tolerance);
    pitch(&left, rate);
    let target = Duration::from_millis(517);
    let landed = recording.seek(target).unwrap();
    let chunk = recording.read().unwrap().unwrap();
    assert_eq!(chunk.position, landed);
    let packet = tolerance.min(1024. / rate as f64).max(if name == "sine.mp3" { 1152. / rate as f64 } else { 0. });
    assert!(target.abs_diff(landed).as_secs_f64() <= packet);
    let mut remaining = chunk.samples.len() / channels;
    while let Some(next) = recording.read().unwrap() {
        remaining += next.samples.len() / channels;
    }
    let index = (target.as_secs_f64() * rate as f64).round() as usize;
    assert!(left.len().abs_diff(index + remaining) as f64 <= packet * rate as f64, "{name} {remaining} frames after seek");
    assert_eq!(recording.seek(Duration::ZERO).unwrap(), Duration::ZERO);
    assert_eq!(recording.read().unwrap().unwrap().position, Duration::ZERO);
    if tolerance <= 0.001 {
        let index = (landed.as_secs_f64() * rate as f64).round() as usize;
        assert_eq!(left[index], chunk.samples[0]);
    }
}

fn pitch(samples: &[f32], rate: u32) {
    let middle = &samples[rate as usize / 4..rate as usize * 3 / 4];
    let cycles = middle.windows(2).filter(|p| p[0] <= 0. && p[1] > 0.).count();
    assert!(cycles.abs_diff(220) <= 2, "{cycles}");
}

/* === Tests === */

#[test]
fn attachment_cutoff() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("blob");
    let mut bytes = wav(8000);
    bytes.resize(44 + 62 * 8000 * 2, 0);
    bytes[4..8].copy_from_slice(&(36 + 62 * 8000 * 2u32).to_le_bytes());
    bytes[40..44].copy_from_slice(&(62 * 8000 * 2u32).to_le_bytes());
    fs::write(&path, bytes).unwrap();
    assert_eq!(decode_for_speech(path).unwrap().pcm.len(), 61 * 16000);
}

#[test]
fn wave() {
    check("wav", 44100, 1, 0.001)
}

#[test]
fn flac() {
    check("sine.flac", 44100, 2, 0.001)
}

#[test]
fn mp3() {
    check("sine.mp3", 44100, 2, 0.027)
}

#[test]
fn vorbis() {
    check("sine.ogg", 44100, 2, 0.024)
}

#[test]
fn opus() {
    check("sine.opus", 48000, 2, 0.020)
}

#[test]
fn system_audio() {
    for name in ["sine.m4a", "video.mp4", "sine.aac"] {
        #[cfg(any(windows, target_os = "linux"))]
        if let Err(Error::Codec(codec)) = Recording::open(fixture(name)) {
            eprintln!("Skipping {name} because the system decoder for {codec} is unavailable.");
            continue;
        }
        check(name, 44100, 2, 0.055)
    }
}

#[test]
fn refused() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("blob");
    assert!(matches!(Recording::open(&path), Err(Error::Read(_))));
    let mut invalid = wav(44100);
    invalid[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
    for bytes in [&b"this is not audio"[..], &wav(44100)[..32], &wav(44100)[..44], &invalid] {
        fs::write(&path, bytes).unwrap();
        assert!(Recording::open(&path).is_err());
    }
}

#[test]
fn truncated_audio_plays_to_the_cut() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("blob");
    let mut wave = wav(44100);
    wave.truncate(44 + 22050 * 2);
    let mut streamed = wave.clone();
    streamed[4..8].fill(255);
    streamed[40..44].fill(255);
    let mut mp3 = fs::read(fixture("sine.mp3")).unwrap();
    mp3.truncate(4400);
    for (bytes, range) in [(wave, 22050..=22050), (streamed, 22050..=22050), (mp3, 19000..=24000)] {
        fs::write(&path, bytes).unwrap();
        let mut recording = Recording::open(&path).unwrap();
        let mut frames = 0;
        while let Some(chunk) = recording.read().unwrap() {
            frames += chunk.samples.len() / recording.format().channels;
            assert!(frames <= 44100);
        }
        assert!(range.contains(&frames), "{frames}");
    }
}

#[test]
fn damaged_mp3_preserves_timeline() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("blob");
    let mut bytes = fs::read(fixture("sine.mp3")).unwrap();
    // Invalidate The First Granule's Big Values Count In One MPEG Frame
    let frame = 2108;
    assert_eq!(&bytes[frame..frame + 2], &[0xff, 0xfb]);
    bytes[frame + 8..frame + 10].fill(0xff);
    fs::write(&path, bytes).unwrap();
    let mut recording = Recording::open(&path).unwrap();
    let mut frames = 0;
    let mut silence = false;
    while let Some(chunk) = recording.read().unwrap() {
        assert_eq!((chunk.position.as_secs_f64() * 44100.).round() as usize, frames);
        if chunk.samples.iter().all(|&s| s == 0.) {
            assert_eq!(chunk.samples.len(), 1152 * 2);
            silence = true;
        }
        frames += chunk.samples.len() / 2;
    }
    assert!(silence);
    assert_eq!(frames, 44100);
}
