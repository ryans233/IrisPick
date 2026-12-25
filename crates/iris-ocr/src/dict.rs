//! Character dictionary for the PP-OCRv6 small CTC head.

use std::fs;
use std::path::Path;

use crate::error::{OcrError, Result};

/// Official PP-OCRv6 small has 18,708 dictionary characters. The model has
/// 18,710 output classes because PaddleOCR prepends `blank` and appends
/// `space` (`use_space_char=True`).
pub const EXPECTED_DICT_CHARS: usize = 18_708;

#[derive(Clone, Debug)]
pub struct Dictionary {
    chars: Vec<char>,
}

impl Dictionary {
    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).map_err(|err| {
            OcrError::ModelUnavailable(format!("read OCR dictionary {}: {err}", path.display()))
        })?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let mut chars = Vec::with_capacity(EXPECTED_DICT_CHARS);
        for (line_no, line) in text.lines().enumerate() {
            let mut iter = line.chars();
            let Some(ch) = iter.next() else {
                return Err(OcrError::ModelUnavailable(format!(
                    "OCR dictionary has an empty entry at line {}",
                    line_no + 1
                )));
            };
            if iter.next().is_some() {
                return Err(OcrError::ModelUnavailable(format!(
                    "OCR dictionary entry at line {} is not a single character",
                    line_no + 1
                )));
            }
            chars.push(ch);
        }
        if chars.is_empty() {
            return Err(OcrError::ModelUnavailable("OCR dictionary is empty".into()));
        }
        Ok(Self { chars })
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    /// Number of output classes including CTC blank and the trailing space.
    pub fn num_classes(&self) -> usize {
        self.chars.len() + 2
    }

    /// Map a raw model class index to a character. Index 0 is CTC blank and
    /// therefore not a character.
    pub fn lookup(&self, index: usize) -> Option<char> {
        if index == 0 {
            None
        } else if index <= self.chars.len() {
            Some(self.chars[index - 1])
        } else if index == self.chars.len() + 1 {
            Some(' ')
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_skips_blank_and_appends_space() {
        let dict = Dictionary::parse("A\n你\n").unwrap();
        assert_eq!(dict.len(), 2);
        assert_eq!(dict.num_classes(), 4);
        assert_eq!(dict.lookup(0), None);
        assert_eq!(dict.lookup(1), Some('A'));
        assert_eq!(dict.lookup(2), Some('你'));
        assert_eq!(dict.lookup(3), Some(' '));
        assert_eq!(dict.lookup(4), None);
    }

    #[test]
    fn rejects_multi_character_entries() {
        assert!(Dictionary::parse("ab\n").is_err());
    }

    #[test]
    fn bundled_dictionary_has_the_expected_shape() {
        let dict = Dictionary::parse(include_str!("../assets/ppocrv6_small_dict.txt")).unwrap();
        assert_eq!(dict.len(), EXPECTED_DICT_CHARS);
        assert_eq!(dict.num_classes(), 18_710);
        assert_eq!(dict.lookup(1), Some('!'));
        assert_eq!(dict.lookup(18_708), Some('🛅'));
        assert_eq!(dict.lookup(18_709), Some(' '));
    }
}
