//! The exact content-token counter of the pinned model: BERT `WordPiece`, uncased (`4-Q38`, `4-Q58`).
//!
//! The vocabulary ships with the crate (`assets/nomic-embed-text-v1.5.vocab.txt`, extracted from
//! the pinned model, see `assets/README.md`). The count is the number of `WordPiece` tokens of the
//! block's content alone: no `search_document:` prefix and no `[CLS]`/`[SEP]`. Any other model
//! has no exact counter here and gets an explicit error.

use std::collections::HashSet;
use std::sync::OnceLock;

use icu_normalizer::DecomposingNormalizerBorrowed;
use unicode_general_category::{GeneralCategory, get_general_category};

use super::{DocumentTokenCounter, EmbeddingModelPin, IndexError, IndexErrorCode};

/// The vocabulary bytes, kept identical to the model's (`assets/README.md`).
pub const VOCABULARY: &str = include_str!("../../assets/nomic-embed-text-v1.5.vocab.txt");
/// SHA-256 of [`VOCABULARY`].
pub const VOCABULARY_SHA256: &str =
    "07eced375cec144d27c900241f3e339478dec958f92fddbc551f295c992038a3";
/// The manifest digest the vocabulary belongs to.
pub const VOCABULARY_MODEL_MANIFEST: &str =
    "0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f";

const MAX_WORD_CHARS: usize = 100;
const UNKNOWN: &str = "[UNK]";

fn vocabulary() -> &'static HashSet<&'static str> {
    static WORDS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    WORDS.get_or_init(|| {
        VOCABULARY
            .split('\n')
            .map(|line| line.trim_end_matches('\r'))
            .filter(|line| !line.is_empty())
            .collect()
    })
}

fn is_whitespace(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r')
        || get_general_category(character) == GeneralCategory::SpaceSeparator
}

fn is_control(character: char) -> bool {
    !matches!(character, '\t' | '\n' | '\r')
        && matches!(
            get_general_category(character),
            GeneralCategory::Control | GeneralCategory::Format
        )
}

fn is_punctuation(character: char) -> bool {
    let code = u32::from(character);
    (33..=47).contains(&code)
        || (58..=64).contains(&code)
        || (91..=96).contains(&code)
        || (123..=126).contains(&code)
        || matches!(
            get_general_category(character),
            GeneralCategory::ConnectorPunctuation
                | GeneralCategory::DashPunctuation
                | GeneralCategory::OpenPunctuation
                | GeneralCategory::ClosePunctuation
                | GeneralCategory::InitialPunctuation
                | GeneralCategory::FinalPunctuation
                | GeneralCategory::OtherPunctuation
        )
}

fn is_cjk(character: char) -> bool {
    matches!(
        u32::from(character),
        0x4E00..=0x9FFF
            | 0x3400..=0x4DBF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
            | 0xF900..=0xFAFF
            | 0x2F800..=0x2FA1F
    )
}

/// The basic BERT pass: clean, isolate CJK, lowercase, strip accents, split punctuation.
fn basic_words(text: &str) -> Vec<String> {
    let mut spaced = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '\0' || character == '\u{FFFD}' || is_control(character) {
            continue;
        }
        if is_whitespace(character) {
            spaced.push(' ');
        } else if is_cjk(character) {
            spaced.push(' ');
            spaced.push(character);
            spaced.push(' ');
        } else {
            spaced.push(character);
        }
    }
    let normalizer = DecomposingNormalizerBorrowed::new_nfd();
    let mut words = Vec::new();
    for raw in spaced.split(' ').filter(|word| !word.is_empty()) {
        let lowered = raw.to_lowercase();
        let stripped: String = normalizer
            .normalize(&lowered)
            .chars()
            .filter(|character| get_general_category(*character) != GeneralCategory::NonspacingMark)
            .collect();
        let mut current = String::new();
        for character in stripped.chars() {
            if is_punctuation(character) {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
                words.push(character.to_string());
            } else {
                current.push(character);
            }
        }
        if !current.is_empty() {
            words.push(current);
        }
    }
    words
}

/// The `WordPiece` tokens of `text`, greedy longest match first, as the model sees them.
pub fn wordpiece_tokens(text: &str) -> Vec<String> {
    let vocabulary = vocabulary();
    let mut tokens = Vec::new();
    for word in basic_words(text) {
        let characters: Vec<char> = word.chars().collect();
        if characters.len() > MAX_WORD_CHARS {
            tokens.push(UNKNOWN.to_owned());
            continue;
        }
        let mut pieces = Vec::new();
        let mut start = 0;
        let mut unknown = false;
        while start < characters.len() {
            let mut end = characters.len();
            let mut found = None;
            while start < end {
                let piece: String = characters[start..end].iter().collect();
                let candidate = if start > 0 {
                    format!("##{piece}")
                } else {
                    piece
                };
                if vocabulary.contains(candidate.as_str()) {
                    found = Some(candidate);
                    break;
                }
                end -= 1;
            }
            match found {
                Some(piece) => {
                    pieces.push(piece);
                    start = end;
                }
                None => {
                    unknown = true;
                    break;
                }
            }
        }
        if unknown {
            tokens.push(UNKNOWN.to_owned());
        } else {
            tokens.extend(pieces);
        }
    }
    tokens
}

/// The exact counter of the pinned model (`4-Q38`): content tokens only.
#[derive(Debug, Clone, Copy, Default)]
pub struct WordPieceTokenCounter;

impl DocumentTokenCounter for WordPieceTokenCounter {
    fn count_content_tokens(
        &mut self,
        pin: &EmbeddingModelPin,
        content: &str,
    ) -> Result<usize, IndexError> {
        if pin.manifest_sha256 != VOCABULARY_MODEL_MANIFEST {
            return Err(IndexError {
                code: IndexErrorCode::EmbeddingsUnavailable,
                message: "No exact token counter for this embedding model.".to_owned(),
            });
        }
        Ok(wordpiece_tokens(content).len())
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::index::pinned_embedding_model;

    #[test]
    fn the_shipped_vocabulary_is_the_pinned_one() {
        let digest: String = Sha256::digest(VOCABULARY.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(digest, VOCABULARY_SHA256);
        assert_eq!(vocabulary().len(), 30_522);
        assert_eq!(
            pinned_embedding_model().manifest_sha256,
            VOCABULARY_MODEL_MANIFEST
        );
    }

    #[test]
    fn words_split_into_the_model_pieces() {
        assert_eq!(wordpiece_tokens("Shipping"), ["shipping"]);
        assert_eq!(
            wordpiece_tokens("Totals don't round."),
            ["totals", "don", "'", "t", "round", "."]
        );
        assert_eq!(wordpiece_tokens("Café"), ["cafe"], "accents are stripped");
        assert_eq!(wordpiece_tokens("unaffable"), ["una", "##ffa", "##ble"]);
        assert_eq!(wordpiece_tokens("北京"), ["北", "京"]);
        assert_eq!(wordpiece_tokens(&"x".repeat(101)), ["[UNK]"]);
        assert_eq!(wordpiece_tokens("a\u{0}b\tc"), ["ab", "c"]);
        assert!(wordpiece_tokens("   ").is_empty());
    }

    #[test]
    fn the_counter_counts_content_only_and_refuses_other_models() {
        let mut counter = WordPieceTokenCounter;
        let pin = pinned_embedding_model();
        assert_eq!(
            counter
                .count_content_tokens(&pin, "Shipping is added to the order total.")
                .expect("count"),
            8
        );
        let other = EmbeddingModelPin {
            manifest_sha256: "f".repeat(64),
            ..pin
        };
        let refused = counter
            .count_content_tokens(&other, "text")
            .expect_err("unknown model");
        assert_eq!(refused.code, IndexErrorCode::EmbeddingsUnavailable);
    }
}
