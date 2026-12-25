//! The letters of a text file, whatever program wrote it. Not everything on Windows is UTF-8:
//! PowerShell writes UTF-16 and older programs write one byte for each letter.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

impl Encoding {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Windows1252 => "Windows-1252",
        }
    }

    /// The one a file says it has in its first bytes.
    #[must_use]
    pub fn of_mark(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [0xEF, 0xBB, 0xBF, ..] => Some(Self::Utf8Bom),
            [0xFF, 0xFE, ..] => Some(Self::Utf16Le),
            [0xFE, 0xFF, ..] => Some(Self::Utf16Be),
            _ => None,
        }
    }
}

/// What 0x80 to 0x9F are in Windows-1252; the other bytes are the letters of their number.
const HIGH: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

/// The text of a file and how it was written. The mark of a UTF-8 file stays in the text, so
/// what is saved keeps it; the one of UTF-16, which is never saved, does not.
#[must_use]
pub fn decode(bytes: &[u8]) -> (String, Encoding) {
    let wide = |of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| of([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    match Encoding::of_mark(bytes) {
        Some(Encoding::Utf16Le) => return (wide(u16::from_le_bytes), Encoding::Utf16Le),
        Some(Encoding::Utf16Be) => return (wide(u16::from_be_bytes), Encoding::Utf16Be),
        Some(mark) => return (String::from_utf8_lossy(bytes).into_owned(), mark),
        None => {}
    }
    // Letters of more than one byte that are right, and bytes that belong to none. A letter cut
    // by the end of what was read is neither.
    let (mut right, mut wrong) = (0_usize, 0_usize);
    for chunk in bytes.utf8_chunks() {
        right += chunk.valid().chars().filter(|c| !c.is_ascii()).count();
        wrong += usize::from(!chunk.invalid().is_empty());
    }
    let cut = std::str::from_utf8(bytes).is_err_and(|error| error.error_len().is_none());
    if wrong == 0 || cut || right > wrong {
        return (String::from_utf8_lossy(bytes).into_owned(), Encoding::Utf8);
    }
    let text = bytes
        .iter()
        .map(|&byte| match byte {
            0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
            _ => char::from(byte),
        })
        .collect();
    (text, Encoding::Windows1252)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_read_however_it_was_written() {
        let words = "Ação — coração €";
        assert_eq!(decode(words.as_bytes()), (words.into(), Encoding::Utf8));
        let mark = format!("\u{feff}{words}");
        assert_eq!(
            decode(mark.as_bytes()),
            (mark.clone(), Encoding::Utf8Bom),
            "saved again, it keeps its mark"
        );
        let wide =
            |of: fn(u16) -> [u8; 2]| -> Vec<u8> { mark.encode_utf16().flat_map(of).collect() };
        assert_eq!(
            decode(&wide(u16::to_le_bytes)),
            (words.into(), Encoding::Utf16Le)
        );
        assert_eq!(
            decode(&wide(u16::to_be_bytes)),
            (words.into(), Encoding::Utf16Be)
        );
        assert_eq!(
            decode(b"A\xe7\xe3o \x97 cora\xe7\xe3o \x80"),
            (words.into(), Encoding::Windows1252)
        );
        assert_eq!(decode(b""), (String::new(), Encoding::Utf8));
    }

    #[test]
    fn utf8_with_a_wrong_byte_or_a_cut_letter_is_still_utf8() {
        let (text, encoding) = decode(b"a\xc3\xa7\xc3\xa3o \xff cora\xc3\xa7\xc3\xa3o");
        assert_eq!(encoding, Encoding::Utf8);
        assert_eq!(text, "ação \u{fffd} coração");
        assert_eq!(decode(b"cora\xc3").1, Encoding::Utf8);
    }
}
