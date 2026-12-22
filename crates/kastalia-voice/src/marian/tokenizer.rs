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
    source: Tokenizer,
    source_ids: Vec<u32>,
    target: Vec<String>,
    forbidden: Vec<usize>,
    pub prefix: Option<u32>,
}

impl Tokenizers {
    pub fn load(path: &Path, size: usize, pad: u32) -> Result<Self> {
        let vocab = serde_json::from_slice(&fs::read(path.join("vocab.json"))?)?;
        Self::build(&fs::read(path.join("source.spm"))?, vocab, size, pad)
    }

    fn build(bytes: &[u8], vocab: HashMap<String, usize>, size: usize, pad: u32) -> Result<Self> {
        if vocab.len() != size || pad as usize >= size {
            return Err("incompatible Marian vocabulary".into());
        }
        let (source, source_ids) = build_source(bytes, &vocab)?;
        // Only en-zh is multilingual on the target side and needs a language token.
        let prefix = vocab.get(">>cmn_Hans<<").map(|&id| id as u32);
        // Decoder indices address the entire shared vocabulary, including pieces
        // absent from target.spm. Language selectors belong only on the encoder.
        let mut target = vec![String::new(); size];
        let mut forbidden = vec![pad as usize];
        for (piece, id) in vocab {
            if id >= size || piece.is_empty() || !target[id].is_empty() {
                return Err("incompatible Marian vocabulary".into());
            }
            if piece == "<pad>" || piece == "<s>" || (piece.starts_with(">>") && piece.ends_with("<<")) {
                forbidden.push(id);
            }
            target[id] = piece;
        }
        Ok(Self {
            source,
            source_ids,
            target,
            forbidden,
            prefix,
        })
    }

    pub fn encode(&self, text: &str) -> Result<Vec<u32>> {
        let encoding = self.source.encode(text, false)?;
        Ok(encoding.get_ids().iter().map(|&id| self.source_ids[id as usize]).collect())
    }

    pub fn next(&self, mut scores: Vec<f32>) -> Result<u32> {
        if scores.len() != self.target.len() {
            return Err("incompatible Marian decoder vocabulary".into());
        }
        for &id in &self.forbidden {
            scores[id] = f32::NEG_INFINITY;
        }
        scores
            .into_iter()
            .enumerate()
            .filter(|(_, score)| score.is_finite())
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id as u32)
            .ok_or_else(|| "no valid Marian output token".into())
    }

    pub fn decode(&self, ids: &[u32]) -> Result<String> {
        let mut text = String::new();
        for &id in ids {
            text.push_str(self.target.get(id as usize).ok_or("invalid Marian output token")?);
        }
        Ok(text.replace('▁', " ").trim().to_owned())
    }
}

fn build_source(bytes: &[u8], vocab: &HashMap<String, usize>) -> Result<(Tokenizer, Vec<u32>)> {
    let model = SentencePiece::decode(bytes)?;
    let mut pieces = Vec::new();
    let mut ids = Vec::new();
    for piece in model.pieces {
        if let Some(&id) = vocab.get(&piece.text) {
            ids.push(id as u32);
            pieces.push((piece.text, f64::from(piece.score)));
        }
    }
    let unknown = pieces.iter().position(|(piece, _)| piece == "<unk>").ok_or("missing Marian unknown token")?;
    let mut tokenizer = Tokenizer::new(Unigram::from(pieces, Some(unknown), false)?);
    if let Some(spec) = model.normalizer
        && !spec.chars.is_empty()
    {
        tokenizer.with_normalizer(Some(Precompiled::from(&spec.chars)?))?;
    }
    tokenizer.with_pre_tokenizer(Some(Metaspace::new('▁', PrependScheme::Always, true)));
    Ok((tokenizer, ids))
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
        let vocab = ["</s>", "<unk>", "▁lait", "▁au", "▁café", "▁Berlin", ">>cmn_Hans<<", "<pad>"]
            .into_iter()
            .enumerate()
            .map(|(i, s)| (s.into(), i))
            .collect();
        let tokens = Tokenizers::build(&model.encode_to_vec(), vocab, 8, 7).unwrap();
        let ids = tokens.encode("café au lait").unwrap();
        assert_eq!(ids, [4, 3, 2]);
        assert_eq!(tokens.decode(&ids).unwrap(), "café au lait");
        assert_eq!(tokens.decode(&[4, 5]).unwrap(), "café Berlin");
        assert!(tokens.decode(&[8]).is_err());
        assert_eq!(tokens.next(vec![0., 0., 0., 0., 0., 1., 2., 3.]).unwrap(), 5);
        assert_eq!(tokens.next(vec![1., 0., 0., 0., 0., 0., 2., 3.]).unwrap(), 0);
        assert!(tokens.next(vec![f32::NEG_INFINITY; 8]).is_err());
    }
}
