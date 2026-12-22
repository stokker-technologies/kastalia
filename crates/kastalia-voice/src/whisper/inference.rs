/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! CPU transcription with Candle.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fs;
use std::path::Path;

// Third Party Imports
use candle_core::{Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as w, model::Whisper};
use tokenizers::Tokenizer;

// Local Imports
use super::mel::{BINS, Mel};
use super::protocol::Recognition;
use crate::Segment;

/* === Constants === */

const STEP_MS: u64 = 20;
const INITIAL_STEPS: usize = 50;

/* === Macros === */

/* === Type Aliases === */

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/* === Structs === */

pub(super) struct Context {
    model: Whisper,
    tokenizer: Tokenizer,
    tokens: Tokens,
    mel: Mel,
}

struct Tokens {
    start: u32,
    end: u32,
    transcribe: u32,
    no_speech: u32,
    timestamp: u32,
    languages: Vec<(u32, String)>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Context {
    pub(super) fn load(path: &Path) -> Result<Self> {
        let config: w::Config = serde_json::from_slice(&fs::read(path.join("config.json"))?)?;
        if config.num_mel_bins != BINS || config.max_source_positions * 2 != w::N_FRAMES {
            return Err("incompatible Whisper audio dimensions".into());
        }
        let tokenizer = Tokenizer::from_file(path.join("tokenizer.json"))?;
        let tokens = Tokens::new(&tokenizer)?;
        if tokens.timestamp as usize + w::N_FRAMES / 2 + 1 != config.vocab_size {
            return Err("incompatible Whisper vocabulary".into());
        }
        let weights = fs::read(path.join("model.safetensors"))?;
        let builder = VarBuilder::from_buffered_safetensors(weights, w::DTYPE, &Device::Cpu)?;
        let model = Whisper::load(&builder, config)?;
        Ok(Self {
            model,
            tokenizer,
            tokens,
            mel: Mel::new(),
        })
    }

    pub(super) fn transcribe(&mut self, samples: &[f32], hint: Option<&str>) -> Result<Recognition> {
        let result = self.windows(samples, hint);
        // Keep weights warm without retaining any audio-derived state between requests.
        self.model.reset_kv_cache();
        result
    }

    fn windows(&mut self, samples: &[f32], hint: Option<&str>) -> Result<Recognition> {
        let mut language = match hint {
            Some(code) => Some(self.tokens.languages.iter().find(|(_, name)| name == code).ok_or("unsupported Whisper language")?.clone()),
            None => None,
        };
        let mut result = Recognition {
            text: String::new(),
            segments: Vec::new(),
            language: None,
        };
        let mut seek = 0;
        while seek < samples.len() {
            let window = &samples[seek..samples.len().min(seek + w::N_SAMPLES)];
            let offset = (seek * 1000 / w::SAMPLE_RATE) as u64;
            seek += window.len();
            if window.iter().all(|&v| v == 0.0) {
                continue;
            }
            let mel = Tensor::from_vec(self.mel.compute(window), (1, BINS, w::N_FRAMES), &Device::Cpu)?;
            let audio = self.model.encoder.forward(&mel, true)?;
            // The first forward pass flushes the previous window's cross-attention cache.
            let first = self.logits(&audio, &[self.tokens.start])?;
            let likely_silent = probability(&first, self.tokens.no_speech) > w::NO_SPEECH_THRESHOLD as f32;
            let candidate = language.clone().unwrap_or_else(|| {
                self.tokens.languages.iter().max_by(|(a, _), (b, _)| first[*a as usize].total_cmp(&first[*b as usize])).unwrap().clone()
            });
            let duration = (window.len() * 1000).div_ceil(w::SAMPLE_RATE) as u64;
            let Some((generated, limited)) = self.decode(&audio, candidate.0, duration, likely_silent)? else {
                continue;
            };
            // Noise in a skipped window must not fix the language for the rest of the recording.
            language = Some(candidate);
            let (finished, advance) = self.tokens.completed(&generated, limited, duration);
            self.tokens.append(&self.tokenizer, finished, offset, advance, &mut result)?;
            if advance < duration {
                seek = seek - window.len() + advance as usize * (w::SAMPLE_RATE / 1000);
            }
        }
        result.text = result.text.trim().to_owned();
        result.language = language.map(|(_, code)| code);
        Ok(result)
    }

    fn logits(&mut self, audio: &Tensor, ids: &[u32]) -> Result<Vec<f32>> {
        // Candle caches cross-attention only. Feed the full prefix, but project
        // just the last state onto the 51k-token vocabulary.
        let input = Tensor::new(ids, &Device::Cpu)?.unsqueeze(0)?;
        let states = self.model.decoder.forward(&input, audio, ids.len() == 1)?;
        let last = states.narrow(1, ids.len() - 1, 1)?;
        Ok(self.model.decoder.final_linear(&last)?.flatten_all()?.to_vec1()?)
    }

    fn decode(&mut self, audio: &Tensor, language: u32, duration: u64, likely_silent: bool) -> Result<Option<(Vec<u32>, bool)>> {
        let mut ids = vec![self.tokens.start, language, self.tokens.transcribe];
        let prompt = ids.len();
        let mut logprob = 0.;
        let mut steps = 0;
        let mut limited = true;
        while ids.len() < self.model.config.max_target_positions {
            let mut scores = self.logits(audio, &ids)?;
            for &id in &self.model.config.suppress_tokens {
                scores[id as usize] = f32::NEG_INFINITY;
            }
            let next = self.tokens.next(&mut scores, &ids[prompt..]);
            // Only ambiguous windows need the extra softmax over the vocabulary.
            if likely_silent {
                logprob += probability(&scores, next).ln();
                steps += 1;
            }
            if next == self.tokens.end {
                limited = false;
                break;
            }
            ids.push(next);
            if next >= self.tokens.timestamp && u64::from(next - self.tokens.timestamp) * STEP_MS >= duration {
                limited = false;
                break;
            }
        }
        if likely_silent && !confident(logprob, steps) {
            return Ok(None);
        }
        Ok(Some((ids.split_off(prompt), limited)))
    }
}

impl Tokens {
    fn new(tokenizer: &Tokenizer) -> Result<Self> {
        let lookup = |text: &str| tokenizer.token_to_id(text).ok_or_else(|| format!("missing Whisper token {text}"));
        let start = lookup(w::SOT_TOKEN)?;
        let mut languages = Vec::new();
        for id in start + 1..lookup(w::TRANSLATE_TOKEN)? {
            let token = tokenizer.id_to_token(id).ok_or("missing language token")?;
            let code = token.strip_prefix("<|").and_then(|s| s.strip_suffix("|>")).ok_or("invalid language token")?;
            languages.push((id, code.to_owned()));
        }
        if languages.is_empty() {
            return Err("missing Whisper languages".into());
        }
        Ok(Self {
            start,
            languages,
            end: lookup(w::EOT_TOKEN)?,
            transcribe: lookup(w::TRANSCRIBE_TOKEN)?,
            no_speech: w::NO_SPEECH_TOKENS.iter().find_map(|token| tokenizer.token_to_id(token)).ok_or("missing no-speech token")?,
            timestamp: lookup("<|0.00|>")?,
        })
    }

    fn next(&self, scores: &mut [f32], generated: &[u32]) -> u32 {
        let ts = self.timestamp as usize;
        let end = self.end as usize;
        // No task, language or other control tokens in generated text.
        scores[end + 1..ts].fill(f32::NEG_INFINITY);
        if generated.is_empty() {
            scores[..ts].fill(f32::NEG_INFINITY);
            scores[ts + INITIAL_STEPS + 1..].fill(f32::NEG_INFINITY);
            return self.timestamp + best(&scores[ts..=ts + INITIAL_STEPS]) as u32;
        }
        if let Some(i) = generated.iter().rposition(|&id| id >= self.timestamp) {
            let at_boundary = i + 1 == generated.len();
            let opening = i == 0 || generated[i - 1] >= self.timestamp;
            if at_boundary && opening {
                // An opening timestamp must be followed by text.
                scores[end..].fill(f32::NEG_INFINITY);
                return best(&scores[..end]) as u32;
            }
            if at_boundary {
                // A closing timestamp permits only end-of-text or a new start.
                scores[..end].fill(f32::NEG_INFINITY);
            }
            let minimum = generated[i] as usize + usize::from(!at_boundary);
            scores[ts..minimum].fill(f32::NEG_INFINITY);
        }
        // Whisper compares the total timestamp probability with the best text
        // probability before taking the greedy maximum.
        let word = best(&scores[..=end]);
        let time = ts + best(&scores[ts..]);
        let peak = scores[time];
        if peak.is_finite()
            && (peak >= scores[word] || scores[ts..].iter().map(|v| (v - peak).exp()).sum::<f32>().ln() + peak > scores[word])
        {
            scores[..ts].fill(f32::NEG_INFINITY);
            time as u32
        } else {
            word as u32
        }
    }

    /// On exhaustion, retry the unfinished tail in the next window. With no
    /// positive closing timestamp, retain the partial text and advance a whole
    /// window so a degenerate decoder cannot keep retrying the same samples.
    fn completed<'a>(&self, ids: &'a [u32], limited: bool, duration: u64) -> (&'a [u32], u64) {
        if limited && let Some(i) = ids.windows(2).rposition(|pair| pair[0] < self.end && pair[1] >= self.timestamp) {
            let end = u64::from(ids[i + 1] - self.timestamp) * STEP_MS;
            if end > 0 && end < duration {
                return (&ids[..i + 2], end);
            }
        }
        (ids, duration)
    }

    fn append(&self, tokenizer: &Tokenizer, ids: &[u32], offset: u64, duration: u64, result: &mut Recognition) -> Result<()> {
        let mut text = Vec::new();
        let mut start = 0;
        // Close any remaining text only after deciding how much audio to consume.
        for &id in ids.iter().chain([self.timestamp + (w::N_FRAMES / 2) as u32].iter()) {
            if id < self.end {
                text.push(id);
            } else if id >= self.timestamp {
                let time = (u64::from(id - self.timestamp) * STEP_MS).min(duration);
                if !text.is_empty() && start < time {
                    let words = tokenizer.decode(&text, true)?;
                    if !words.trim().is_empty() {
                        result.text.push_str(&words);
                        result.segments.push(Segment {
                            text: words.trim().to_owned(),
                            start_ms: offset + start,
                            end_ms: offset + time,
                        });
                    }
                }
                text.clear();
                start = time;
            }
        }
        Ok(())
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn best(scores: &[f32]) -> usize {
    scores.iter().enumerate().max_by(|(_, a), (_, b)| a.total_cmp(b)).unwrap().0
}

fn confident(logprob: f32, steps: usize) -> bool {
    steps > 0 && logprob / steps as f32 > w::LOGPROB_THRESHOLD as f32
}

fn probability(scores: &[f32], id: u32) -> f32 {
    let peak = scores[best(scores)];
    (scores[id as usize] - peak).exp() / scores.iter().map(|score| (score - peak).exp()).sum::<f32>()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn tokenizer() -> Tokenizer {
        Tokenizer::from_bytes(
            r#"{
            "model":{"type":"BPE","vocab":{
                "Hello":0, "Ġworld":1, "<|endoftext|>":2, "<|startoftranscript|>":3,
                "<|en|>":4, "<|fr|>":5, "<|translate|>":6, "<|transcribe|>":7,
                "<|nocaptions|>":8, "<|notimestamps|>":9, "<|0.00|>":10
            }, "merges":[]},
            "decoder":{"type":"ByteLevel","add_prefix_space":false,"trim_offsets":false,"use_regex":false}
        }"#,
        )
        .unwrap()
    }

    #[test]
    fn control_and_timestamp_tokens_are_never_text() {
        let tokenizer = tokenizer();
        let tokens = Tokens::new(&tokenizer).unwrap();
        let mut result = Recognition {
            text: String::new(),
            language: None,
            segments: vec![],
        };
        tokens.append(&tokenizer, &[3, 4, 7, 10, 0, 20, 2], 0, 30_000, &mut result).unwrap();
        tokens.append(&tokenizer, &[12, 1, 35], 30_000, 320, &mut result).unwrap();
        assert_eq!(result.text, "Hello world");
        assert_eq!(result.segments[0].end_ms, 200);
        assert_eq!(result.segments[1].text, "world");
        assert_eq!(result.segments[1].start_ms, 30_040);
        assert_eq!(result.segments[1].end_ms, 30_320);
    }

    #[test]
    fn exhausted_window_retries_only_the_unfinished_tail() {
        let tokens = Tokens::new(&tokenizer()).unwrap();
        let ids = [10, 0, 60, 65, 1, 110, 120, 0];
        assert_eq!(tokens.completed(&ids, true, 30_000), (&ids[..6], 2_000));
        assert_eq!(tokens.completed(&ids[..6], true, 30_000), (&ids[..6], 2_000));
        assert_eq!(tokens.completed(&ids[..6], false, 30_000), (&ids[..6], 30_000));
        for partial in [&[10, 0][..], &[10, 0, 10, 10, 1], &[]] {
            assert_eq!(tokens.completed(partial, true, 30_000), (partial, 30_000));
        }
    }

    #[test]
    fn confident_transcript_overrides_no_speech() {
        assert!(confident(-2.9, 3));
        assert!(!confident(-3., 3));
        assert!(!confident(-4., 3));
        assert!(!confident(0., 0));
    }

    #[test]
    fn greedy_timestamps_are_paired_and_monotone() {
        let tokens = Tokens::new(&tokenizer()).unwrap();
        let mut logits = [f32::NEG_INFINITY; 64];
        logits[7] = 100.;
        logits[0] = 5.;
        logits[2] = 2.;
        logits[10] = 7.;
        logits[14] = 4.9;
        logits[15] = 4.8;
        logits[61] = 8.;
        assert_eq!(tokens.next(&mut logits.clone(), &[]), 10);
        assert_eq!(tokens.next(&mut logits.clone(), &[10]), 0);
        logits[61] = f32::NEG_INFINITY;
        // The two plausible ends together outweigh the best text token.
        assert_eq!(tokens.next(&mut logits.clone(), &[10, 0]), 14);
        assert_eq!(tokens.next(&mut logits.clone(), &[10, 0, 14]), 14);
        assert_eq!(tokens.next(&mut logits.clone(), &[10, 0, 14, 14]), 0);
        assert_eq!(tokens.next(&mut logits, &[10, 0, 15, 15, 0]), 0);
    }
}
