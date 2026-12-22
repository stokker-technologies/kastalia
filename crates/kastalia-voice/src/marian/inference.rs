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
        let tokens = Tokenizers::load(path, config.vocab_size)?;
        let weights = fs::read(path.join("model.safetensors"))?;
        let builder = VarBuilder::from_buffered_safetensors(weights, DType::F32, &Device::Cpu)?;
        let model = MTModel::new(&config, builder)?;
        Ok(Self { model, config, tokens })
    }

    pub fn translate(&mut self, text: &str) -> Result<String> {
        let mut output = Vec::new();
        let capacity = self.config.max_position_embeddings - 1 - usize::from(self.tokens.prefix.is_some());
        for sentence in sentences(text) {
            let encoding = self.tokens.source.encode(sentence, false)?;
            for chunk in encoding.get_ids().chunks(capacity) {
                let mut ids = Vec::with_capacity(chunk.len() + 2);
                ids.extend(self.tokens.prefix);
                ids.extend_from_slice(chunk);
                ids.push(self.config.eos_token_id);
                let result = self.decode(&ids);
                // Both encoder and decoder cache attention state, including on an error.
                self.model.reset_kv_cache();
                output.push(result?);
            }
        }
        let separator = if self.tokens.prefix.is_some() { "" } else { " " };
        Ok(output.join(separator))
    }

    fn decode(&mut self, ids: &[u32]) -> Result<String> {
        let source = Tensor::new(ids, &Device::Cpu)?.unsqueeze(0)?;
        let encoded = self.model.encoder().forward(&source, 0)?;
        let mut next = self.config.decoder_start_token_id;
        let mut output = Vec::new();
        for position in 0..self.config.max_position_embeddings {
            let input = Tensor::new(&[[next]], &Device::Cpu)?;
            let logits = self.model.decode(&input, &encoded, position)?;
            next = logits.flatten_all()?.argmax(0)?.to_scalar::<u32>()?;
            if next == self.config.eos_token_id || next == self.config.forced_eos_token_id {
                return self.tokens.target.decode(&output, false);
            }
            output.push(next);
        }
        Err("Marian output exceeded the model context. Try a shorter sentence.".into())
    }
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
    fn sentence_boundaries() {
        assert_eq!(
            sentences("  Cost 3.50. Really?! 你好。好！End").collect::<Vec<_>>(),
            ["Cost 3.50.", "Really?!", "你好。", "好！", "End"]
        );
    }
}
