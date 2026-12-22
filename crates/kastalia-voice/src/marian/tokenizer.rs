/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! OPUS-MT uses SentencePiece scores and normalization but assigns IDs in vocab.json.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use prost::Message;
use tokenizers::Tokenizer;
use tokenizers::models::unigram::Unigram;
use tokenizers::normalizers::Precompiled;
use tokenizers::pre_tokenizers::metaspace::{Metaspace, PrependScheme};

use super::inference::Result;

// Only the fields needed from sentencepiece_model.proto for the pinned unigram models.
#[derive(Message)]
struct SentencePiece {
    #[prost(message, repeated, tag = "1")]
    pieces: Vec<Piece>,
    #[prost(message, optional, tag = "3")]
    normalizer: Option<Normalizer>,
}

#[derive(Message)]
struct Piece {
    #[prost(string, tag = "1")]
    text: String,
    #[prost(float, tag = "2")]
    score: f32,
}

#[derive(Message)]
struct Normalizer {
    #[prost(bytes = "vec", tag = "2")]
    chars: Vec<u8>,
}

pub(super) struct Tokenizers {
    pub source: Tokenizer,
    pub target: Tokenizer,
    pub prefix: Option<u32>,
}

impl Tokenizers {
    pub fn load(path: &Path, size: usize) -> Result<Self> {
        let vocab: HashMap<String, usize> = serde_json::from_slice(&fs::read(path.join("vocab.json"))?)?;
        if vocab.len() != size || vocab.values().any(|&id| id >= size) {
            return Err("incompatible Marian vocabulary".into());
        }
        let source = build(&fs::read(path.join("source.spm"))?, &vocab)?;
        let target = build(&fs::read(path.join("target.spm"))?, &vocab)?;
        // Only en-zh is multilingual on the target side and needs a language token.
        let prefix = vocab.get(">>cmn_Hans<<").map(|&id| id as u32);
        Ok(Self { source, target, prefix })
    }
}

fn build(bytes: &[u8], vocab: &HashMap<String, usize>) -> Result<Tokenizer> {
    let model = SentencePiece::decode(bytes)?;
    if model.pieces.is_empty() {
        return Err("empty SentencePiece model".into());
    }
    // A model covers only its side of the vocabulary. Leave gaps for pieces from
    // the other side so that the token IDs are the model's embedding indices.
    let mut pieces = vec![("<unused>".to_owned(), -100.0); vocab.len()];
    for piece in model.pieces {
        if let Some(&id) = vocab.get(&piece.text) {
            pieces[id] = (piece.text, f64::from(piece.score));
        }
    }
    let unknown = *vocab.get("<unk>").ok_or("missing Marian unknown token")?;
    let mut tokenizer = Tokenizer::new(Unigram::from(pieces, Some(unknown), false)?);
    if let Some(spec) = model.normalizer
        && !spec.chars.is_empty()
    {
        tokenizer.with_normalizer(Some(Precompiled::from(&spec.chars)?))?;
    }
    let spaces = Metaspace::new('▁', PrependScheme::Always, true);
    tokenizer.with_pre_tokenizer(Some(spaces.clone()));
    tokenizer.with_decoder(Some(spaces));
    Ok(tokenizer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_round_trip() {
        let model = SentencePiece {
            pieces: ["<unk>", "▁café", "▁au", "▁lait"].into_iter().map(|text| Piece { text: text.into(), score: -1. }).collect(),
            normalizer: None,
        };
        let vocab = ["</s>", "<unk>", "▁lait", "▁au", "▁café"].into_iter().enumerate().map(|(i, s)| (s.into(), i)).collect();
        let tokenizer = build(&model.encode_to_vec(), &vocab).unwrap();
        let ids = tokenizer.encode("café au lait", false).unwrap();
        assert_eq!(ids.get_ids(), [4, 3, 2]);
        assert_eq!(tokenizer.decode(ids.get_ids(), false).unwrap(), "café au lait");
    }
}
