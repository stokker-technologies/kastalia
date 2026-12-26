/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Symphonia formats and the libopus decoder.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs::File;

// Third Party Imports
use symphonia::core::{
    codecs::audio::well_known::CODEC_ID_OPUS,
    codecs::{audio::AudioDecoder, registry::CodecRegistry},
    common::Limit,
    errors::Error as DecodeError,
    formats::{FormatReader, SeekMode, SeekTo, TrackType},
    io::MediaSourceStream,
    meta::MetadataOptions,
    units::Timestamp,
};
use symphonia_adapter_libopus::OpusDecoder;

// Local Imports
use crate::{Decoder, Error, Format, MAX_BYTES, Result};

/* === Constants === */

const MAX_FAILURES: usize = 64;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

struct Reader {
    source: Box<dyn FormatReader>,
    codec: Box<dyn AudioDecoder>,
    track: u32,
    format: Format,
    delay: u64,
    failures: usize,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Decoder for Reader {
    fn read(&mut self) -> Result<Option<Vec<f32>>> {
        for _ in 0..64 {
            let packet = match self.source.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => return Ok(None),
                Err(DecodeError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(DecodeError::IoError(e)) => return Err(Error::Read(e)),
                Err(_) => return Err(Error::Damaged),
            };
            if packet.track_id != self.track {
                continue;
            }
            if packet.data.is_empty() {
                return Ok(None);
            }
            if packet.data.len() > MAX_BYTES {
                return Err(Error::Damaged);
            }
            let Ok(audio) = self.codec.decode(&packet) else {
                self.failures += 1;
                // Packet Duration Already Excludes Encoder Delay And Padding
                let frames = packet.dur.get();
                if self.failures >= MAX_FAILURES || frames > (MAX_BYTES / 4 / self.format.channels) as u64 {
                    return Err(Error::Damaged);
                }
                if frames == 0 {
                    continue;
                }
                return Ok(Some(vec![0.; frames as usize * self.format.channels]));
            };
            self.failures = 0;
            if audio.samples_interleaved() == 0 {
                continue;
            }
            if audio.samples_interleaved() > MAX_BYTES / 4
                || audio.spec().rate() != self.format.rate
                || audio.spec().channels().count() != self.format.channels
            {
                return Err(Error::Damaged);
            }
            let mut samples = Vec::new();
            audio.copy_to_vec_interleaved(&mut samples);
            return Ok(Some(samples));
        }
        Err(Error::Damaged)
    }

    fn seek(&mut self, frame: u64) -> Result<u64> {
        // Warm Up Overlapping Transforms And The MP3 Bit Reservoir
        let lead = frame.saturating_sub(u64::from(self.format.rate) / 4);
        let ts = Timestamp::new(lead.try_into().map_err(|_| Error::Damaged)?);
        let landed = self.source.seek(SeekMode::Accurate, SeekTo::Timestamp { ts, track_id: self.track }).map_err(|_| Error::Damaged)?;
        self.failures = 0;
        let actual = landed.actual_ts.get().max(0) as u64;
        if self.delay > 0 && actual == 0 {
            // Restore The One-Time Opus Pre-Skip On Rewind
            let mut registry = CodecRegistry::new();
            registry.register_audio_decoder::<OpusDecoder>();
            self.codec = registry.make_audio_decoder(self.codec.codec_params(), &Default::default()).map_err(|_| Error::Damaged)?;
        } else {
            self.codec.reset();
        }
        Ok(actual.saturating_sub(self.delay))
    }
}

/* === Public Functions === */

pub(super) fn open(file: File) -> Result<(Format, Box<dyn Decoder>)> {
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let source = symphonia::default::get_probe()
        .probe(
            &Default::default(),
            stream,
            Default::default(),
            MetadataOptions::default().limit_tag_bytes(Limit::Maximum(MAX_BYTES)).limit_visual_bytes(Limit::Maximum(MAX_BYTES)),
        )
        .map_err(|_| Error::NotAudio)?;
    let track = source.default_track(TrackType::Audio).ok_or(Error::NotAudio)?;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or(Error::NotAudio)?;
    // The Opus Adapter Trims Pre-Skip From PCM But Ogg Counts It In The Duration
    let delay = if params.codec == CODEC_ID_OPUS {
        params.extra_data.as_deref().and_then(|header| header.get(10..12)).map_or(0, |b| u64::from(u16::from_le_bytes([b[0], b[1]])))
    } else {
        0
    };
    let format = Format::new(
        params.channels.as_ref().ok_or(Error::Damaged)?.count(),
        params.sample_rate.ok_or(Error::Damaged)?,
        track.num_frames.or_else(|| track.duration.map(|d| d.get())).map(|n| n.saturating_sub(delay)),
    )?;
    if params.max_frames_per_packet.is_some_and(|n| n > (MAX_BYTES / 4 / format.channels) as u64) {
        return Err(Error::Damaged);
    }
    let mut registry = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut registry);
    registry.register_audio_decoder::<OpusDecoder>();
    let codec = registry
        .make_audio_decoder(params, &Default::default())
        .map_err(|_| if params.codec == CODEC_ID_OPUS { Error::Codec("Opus") } else { Error::Damaged })?;
    let track = track.id;
    Ok((
        format,
        Box::new(Reader {
            source,
            codec,
            track,
            format,
            delay,
            failures: 0,
        }),
    ))
}

/* === Private Functions === */

/* === Tests === */
