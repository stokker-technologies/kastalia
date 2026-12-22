/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! CPU-only Marian inference inside the translation worker.

use std::fs;
use std::path::Path;

use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::marian::{Config, MTModel};

use super::tokenizer::Tokenizers;

pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(super) struct Context {
    model: MTModel,
    config: Config,
    tokens: Tokenizers,
}

impl Context {
    pub fn load(path: &Path) -> Result<Self> {
        let mut json: serde_json::Value = serde_json::from_slice(&fs::read(path.join("config.json"))?)?;
        // Older en-de and en-zh exports omit the default for their shared embedding.
        json.as_object_mut().ok_or("invalid Marian config")?.entry("share_encoder_decoder_embeddings").or_insert(true.into());
        let config: Config = serde_json::from_value(json)?;
        if !config.share_encoder_decoder_embeddings || config.max_position_embeddings < 3 {
            return Err("incompatible Marian config".into());
        }
        let tokens = Tokenizers::load(path, config.vocab_size, config.pad_token_id)?;
        let weights = fs::read(path.join("model.safetensors"))?;
        let builder = VarBuilder::from_buffered_safetensors(weights, DType::F32, &Device::Cpu)?;
        let model = MTModel::new(&config, builder)?;
        Ok(Self { model, config, tokens })
    }

    pub fn translate(&mut self, text: &str) -> Result<String> {
        let mut output = Vec::new();
        // Leave room for roughly two output tokens per input token.
        let capacity = self.config.max_position_embeddings / 2;
        for sentence in sentences(text) {
            let encoding = self.tokens.encode(sentence)?;
            translate_chunks(&encoding, capacity, &mut output, |chunk| {
                let mut ids = Vec::with_capacity(chunk.len() + 2);
                ids.extend(self.tokens.prefix);
                ids.extend_from_slice(chunk);
                ids.push(self.config.eos_token_id);
                let result = self.decode(&ids);
                // Every retry must start with fresh encoder and decoder state.
                self.model.reset_kv_cache();
                result
            })?;
        }
        let separator = if self.tokens.prefix.is_some() { "" } else { " " };
        Ok(output.join(separator))
    }

    /// None means the decoder stalled and this chunk needs splitting.
    fn decode(&mut self, ids: &[u32]) -> Result<Option<String>> {
        let source = Tensor::new(ids, &Device::Cpu)?.unsqueeze(0)?;
        let encoded = self.model.encoder().forward(&source, 0)?;
        let mut next = self.config.decoder_start_token_id;
        let mut output = Vec::new();
        for position in 0..self.config.max_position_embeddings {
            let input = Tensor::new(&[[next]], &Device::Cpu)?;
            let logits = self.model.decode(&input, &encoded, position)?;
            next = self.tokens.next(logits.flatten_all()?.to_vec1()?)?;
            if next == self.config.eos_token_id || next == self.config.forced_eos_token_id {
                return self.tokens.decode(&output).map(Some);
            }
            output.push(next);
            if repeating(&output) {
                return Ok(None);
            }
        }
        Ok(None)
    }
}

/// Retry only the stalled portion. Process the left half first and bound work
/// even if the model never emits EOS. Hard inference errors are not retried.
fn translate_chunks(
    ids: &[u32], capacity: usize, output: &mut Vec<String>, mut decode: impl FnMut(&[u32]) -> Result<Option<String>>,
) -> Result<()> {
    let mut pending = Vec::new();
    for chunk in ids.chunks(capacity) {
        pending.push((chunk, 0));
        while let Some((part, depth)) = pending.pop() {
            if let Some(text) = decode(part)? {
                output.push(text);
            } else if depth < 3 && part.len() > 1 {
                let (left, right) = part.split_at(part.len() / 2);
                pending.push((right, depth + 1));
                pending.push((left, depth + 1));
            } else {
                return Err("Marian could not finish translating. Try a shorter sentence.".into());
            }
        }
    }
    Ok(())
}

/// Four identical consecutive phrases, with a minimum of twelve tokens so
/// ordinary punctuation and short emphatic repetitions are left alone.
fn repeating(ids: &[u32]) -> bool {
    (1..=64.min(ids.len() / 4)).any(|period| {
        let length = (4 * period).max(12);
        ids.len() >= length && {
            let tail = &ids[ids.len() - length..];
            tail[period..] == tail[..length - period]
        }
    })
}

fn sentences(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .char_indices()
            .find_map(|(i, c)| {
                let end = i + c.len_utf8();
                let boundary =
                    matches!(c, '。' | '！' | '？') || (matches!(c, '.' | '!' | '?') && rest[end..].starts_with(char::is_whitespace));
                boundary.then_some(end)
            })
            .unwrap_or(rest.len());
        let (sentence, tail) = rest.split_at(end);
        rest = tail;
        Some(sentence)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_only_stalled_chunks_in_order() {
        let mut output = vec!["first sentence".to_owned()];
        let mut attempts = Vec::new();
        translate_chunks(&[1, 2, 3, 4, 5, 6, 7, 8, 9], 4, &mut output, |ids| {
            attempts.push(ids.to_vec());
            Ok((ids[0] != 5 || ids.len() == 1).then(|| format!("{ids:?}")))
        })
        .unwrap();
        assert_eq!(output, ["first sentence", "[1, 2, 3, 4]", "[5]", "[6]", "[7, 8]", "[9]"]);
        assert_eq!(attempts.len(), 7);
        let mut count = 0;
        assert!(
            translate_chunks(&[1; 256], 256, &mut output, |_| {
                count += 1;
                Ok(None)
            })
            .is_err()
        );
        assert_eq!(count, 4);
        assert!(translate_chunks(&[1], 256, &mut output, |_| Ok(None)).is_err());
        let error = translate_chunks(&[1, 2], 256, &mut output, |_| Err("model error".into())).unwrap_err();
        assert_eq!(error.to_string(), "model error");
    }

    #[test]
    fn detects_greedy_loops_after_normal_text() {
        assert!(!repeating(&[7; 11]));
        assert!(repeating(&[7; 12]));
        let mut phrase = vec![9, 8];
        phrase.extend([1, 2, 3, 4, 5].repeat(3));
        assert!(!repeating(&phrase));
        phrase.extend([1, 2, 3, 4, 5]);
        assert!(repeating(&phrase));
        phrase.push(6);
        assert!(!repeating(&phrase));
    }

    #[test]
    fn sentence_boundaries() {
        assert_eq!(
            sentences("  Cost 3.50. Really?! 你好。好！End").collect::<Vec<_>>(),
            ["Cost 3.50.", "Really?!", "你好。", "好！", "End"]
        );
    }
}
