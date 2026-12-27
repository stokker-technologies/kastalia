/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Directional OPUS-MT checkpoints. See docs/voice-engines.md for the pinned Hub trees and licenses.

use crate::{LocalModel, ModelFile};

/// A direct translation and the files to install with [crate::Models].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranslationPair {
    /// Source language code.
    pub from: &'static str,
    /// Target language code.
    pub to: &'static str,
    /// Checkpoint for this direction only.
    pub model: LocalModel,
}

macro_rules! pair {
    ($from:literal, $to:literal, $label:literal, $revision:literal, $(($name:literal, $size:literal, $sha:literal)),+ $(,)?) => {
        TranslationPair {
            from: $from,
            to: $to,
            model: LocalModel {
                id: concat!("opus-mt-", $from, "-", $to),
                name: concat!("OPUS-MT ", $label),
                languages: $label,
                revision: $revision,
                files: &[$(ModelFile {
                    name: $name,
                    url: concat!("https://huggingface.co/Helsinki-NLP/opus-mt-", $from, "-", $to, "/resolve/", $revision, "/", $name),
                    bytes: $size,
                    sha256: $sha,
                }),+],
            },
        }
    };
}

/// Pinned Marian models, independent of the Whisper selection in [crate::LOCAL_MODELS].
pub const TRANSLATION_PAIRS: &[TranslationPair] = &[
    pair!(
        "en",
        "de",
        "English → German",
        "0012d6d6ff4b4dd06bee042d3294295f0e587abd",
        ("config.json", 1_335, "41c7890e6f6c1f72c5c626569cfe739a8362080940edbb1747f25173f541653b"),
        ("vocab.json", 1_273_232, "0d70d89fee4a8b4ef99a56d712163baadcabd5600a597f71515547ee70306329"),
        ("source.spm", 768_489, "678f2a1177d8389f67b66299762dcc4fc567e89b07e212ba91b0c56daecf47ce"),
        ("target.spm", 796_845, "bbd1f495eea99c8e21ae086d9146e0fa7b096c3dfdd9ba07ab8b631889df5c9b"),
        ("model.safetensors", 297_903_668, "3fb78700bce624990eff6468d0e14fbde18a6aedac35821fa8c0c4ead5fae014"),
    ),
    pair!(
        "de",
        "en",
        "German → English",
        "6f6b23ef5ef8a586414ad9d2b7dda64ca5352935",
        ("config.json", 1_381, "89368ef76ea89581025cdf605caac75b8a22af2c1a90ec57c8a5001f10537eeb"),
        ("vocab.json", 1_273_232, "0d70d89fee4a8b4ef99a56d712163baadcabd5600a597f71515547ee70306329"),
        ("source.spm", 796_845, "bbd1f495eea99c8e21ae086d9146e0fa7b096c3dfdd9ba07ab8b631889df5c9b"),
        ("target.spm", 768_489, "678f2a1177d8389f67b66299762dcc4fc567e89b07e212ba91b0c56daecf47ce"),
        ("model.safetensors", 297_903_668, "5b1a66c79f6e871eb01b8818819e29bbdb6a25139af210b97b6efbf862493b4d"),
    ),
    pair!(
        "en",
        "ru",
        "English → Russian",
        "3ff4dbd98515ba253f08f183e0de0b7ccf189ee3",
        ("config.json", 1_381, "d3c2614fd099bc228fc257f047e46f1c6f94cfa12dee2b1fa6c0d780e6b7de06"),
        ("vocab.json", 2_601_758, "33e95da3be3fa3b50169c4c46693ba2f29fbf4cb29d99044bd07d72d181fa1e9"),
        ("source.spm", 802_781, "16bebef1389a0b8ab452772c4e35b9e605e5713f8ac7baa71ca701394eaa086d"),
        ("target.spm", 1_080_169, "745998e51ba5b058e38b7ac7765c25c43ed5c1c39cc92b27163b9b2e323c9d7c"),
        ("model.safetensors", 306_967_464, "07f5d90a45955a73412a118f0635315a28ea5a5d82522f3be008e71d452526c0"),
    ),
    pair!(
        "ru",
        "en",
        "Russian → English",
        "7c84e70e05294db4fead6135d04585020413f78b",
        ("config.json", 1_381, "5ea76c78596bce8fe005ef89e00de0924bf83e5f532ce08784ff1fcefb699f5f"),
        ("vocab.json", 2_601_758, "33e95da3be3fa3b50169c4c46693ba2f29fbf4cb29d99044bd07d72d181fa1e9"),
        ("source.spm", 1_080_169, "745998e51ba5b058e38b7ac7765c25c43ed5c1c39cc92b27163b9b2e323c9d7c"),
        ("target.spm", 802_781, "16bebef1389a0b8ab452772c4e35b9e605e5713f8ac7baa71ca701394eaa086d"),
        ("model.safetensors", 306_967_352, "f73dc54675dc0da9ca6704098cadae3562f149b1f93c585f9d21c8502a760421"),
    ),
    pair!(
        "en",
        "zh",
        "English → Chinese",
        "8d2be98afc1636a4304936a2c5a013d10e02720e",
        ("config.json", 1_403, "bcae8ed74fed77fb51c58462b62397fee6b1a1a34aece79183a0dd02ad329e71"),
        ("vocab.json", 1_617_791, "f1832ca38f7aa158b9a944ff583e4901e6b37d9d4ad9241f03838e636e9cfb03"),
        ("source.spm", 806_435, "5775ddc9e3ff2fae91554da56468ad35ff56edaba870fea74447bc7234bfdaa8"),
        ("target.spm", 804_600, "81dc94efa84e4025ef38d25d5d07429fe41e3eb29d44003f1db6fe98487b0052"),
        ("model.safetensors", 312_062_468, "ff99aaf052d1db882cfbc1dc8dba7d0978a30b128409721a6f8b979532893034"),
    ),
    pair!(
        "zh",
        "en",
        "Chinese → English",
        "badebd2bdd4cdfde141a969df82a0f2c4e3b1dfe",
        ("config.json", 1_394, "d84104da12fa90da59acf5f0ed30428e43cc92574ad4b9dfa88f29eeeb2b0eb0"),
        ("vocab.json", 1_617_902, "c0f79ee4c413ccb24cd808a0c727eec85b2130f23c82802cc1caeb07b5f0d458"),
        ("source.spm", 804_677, "e27a3a1b539f4959ec72ea60e453f49156289f95d4e6000b29332efc45616203"),
        ("target.spm", 806_530, "6a881f4717cd7265f53fea54fd3dc689c767c05338fac7a4590f3088cb2d7855"),
        ("model.safetensors", 312_062_468, "7a567d463a3a859ff4e86ce44e590672b2425ed6cd93b4b98c382cd2b9bea625"),
    ),
    pair!(
        "en",
        "fr",
        "English → French",
        "c96fcd7f38a4c0d1ac9b61e255b47f3f7ff55e5e",
        ("config.json", 1_416, "df92c371911b45282caac6101fe7e7f5d5e9af7f9a99356067ffe306278ce72b"),
        ("vocab.json", 1_339_166, "945c604346ce15ce4aff9001001e7f925e336d942c4087017f191871162cbdc4"),
        ("source.spm", 778_395, "173e9f493a668fe396d599e28d414a201193094e6ffd7a4678e5aab0f6d3d838"),
        ("target.spm", 802_397, "78d0e717c77053f1c4b856d8661d9cb87c64f083a35418c087b9146300e4f585"),
        ("model.safetensors", 300_803_256, "c32d3003ced798c78b9ca90fb69c8e23ad5b4c64c500628bdf3303bbc9272816"),
    ),
    pair!(
        "fr",
        "en",
        "French → English",
        "d1e0695bb7088571b5fdc25e950f415ad45c8ff1",
        ("config.json", 1_416, "b3be13d046d9899d7aab8cf4ed624d9a79f5776038ba793f6b4d2ce3e02192f7"),
        ("vocab.json", 1_339_166, "945c604346ce15ce4aff9001001e7f925e336d942c4087017f191871162cbdc4"),
        ("source.spm", 802_397, "78d0e717c77053f1c4b856d8661d9cb87c64f083a35418c087b9146300e4f585"),
        ("target.spm", 778_395, "173e9f493a668fe396d599e28d414a201193094e6ffd7a4678e5aab0f6d3d838"),
        ("model.safetensors", 300_803_144, "894b8bf2eb4b0938bb167f48cdb54ffbeed36760637ac909ffae94ff9ad0422d"),
    ),
    pair!(
        "en",
        "es",
        "English → Spanish",
        "fdaddf76f50fcc1583ba42f95965862a7ab30f97",
        ("config.json", 1_473, "666ad3c2943674b6a789e311d221e44ec23e27f1bd9727930754bf773ec8e464"),
        ("vocab.json", 1_590_040, "257f346d7a6b2ecceafcca8ba05648ce2fd68dfaf105fb0e913dca7198f3f6d5"),
        ("source.spm", 801_636, "4dd547c24816a335e7b0b2e63376a8f1b3cbfc671eda5ab808dd44fdadaa8791"),
        ("target.spm", 825_924, "e236ee6d866b635c0142114f8647f39831f9d92534aa2aad75c942f6a78ad0e3"),
        ("model.safetensors", 312_062_468, "b3ecbf954573c2fd95d05d3ad4618baf961793db0da07c2add2e8a3a6cd78d0b"),
    ),
    pair!(
        "es",
        "en",
        "Spanish → English",
        "725b7965a8cac11ebe80ea671e72e0b7e8b28a9f",
        ("config.json", 1_438, "374443eacf8986c21386503e2fcd52eae6952ac09c87fd36695f5c12259a4cd1"),
        ("vocab.json", 1_590_040, "257f346d7a6b2ecceafcca8ba05648ce2fd68dfaf105fb0e913dca7198f3f6d5"),
        ("source.spm", 825_924, "e236ee6d866b635c0142114f8647f39831f9d92534aa2aad75c942f6a78ad0e3"),
        ("target.spm", 801_636, "4dd547c24816a335e7b0b2e63376a8f1b3cbfc671eda5ab808dd44fdadaa8791"),
        ("model.safetensors", 312_062_580, "07d9fc8881ac9bc8f06fbe3576ca16045c684c7d529e9733cbeeaaf2c78f9539"),
    ),
    pair!(
        "en",
        "it",
        "English → Italian",
        "5483bd70fe6e934c56875647d5dbad58f09bbd16",
        ("config.json", 1_381, "e0500492a3168b45a79bb6e3f0373d0190a9e3730e83d1316628b31f1b5a50c0"),
        ("vocab.json", 2_351_575, "eb0d25eea013793e15cd574a698105dc147a5d4ba522ba5ddb8fb7554c51d37b"),
        ("source.spm", 789_468, "2efff2c37e51842c2817a6770280979b5dd803cebbe2928e576d42a888f89537"),
        ("target.spm", 813_725, "ef5b179cd5933782af78595099807b5c0156bd67665e4c3af425c7aec6d02d34"),
        ("model.safetensors", 342_912_236, "7012b826195f82a68efc878b39e763d2fbf8ebb485811375e9d9632899eba7d0"),
    ),
    pair!(
        "it",
        "en",
        "Italian → English",
        "d43c8316fd1645309b94b88ec52b13e505cc91d9",
        ("config.json", 1_381, "579f74b8a178cb5d006a521e497d2de643185160d45da2df7cdf2cda65ea2861"),
        ("vocab.json", 2_369_833, "f4ea61764cde265f25c2824bfe5b945685526ede81c5f2f76715a5652a63ccdb"),
        ("source.spm", 813_709, "1bd307e2756991d470e4b40172147f7889b46a323b1a9a2150e66274825b1f21"),
        ("target.spm", 789_549, "5d0ea845f1daa59c379e797de366607b75594935f7c6d476c933e527bf25e0a8"),
        ("model.safetensors", 343_618_124, "a6e1dd4180f8aeec864ea5d79678025fa013e93df935d46159ebd6eb164782c1"),
    ),
];
