//! Text files that aren't UTF-8. Older Windows programs save in Windows-1252 (Latin-1 with a few more
//! characters), where every byte is one character. Such a file opens as text and is saved back in the
//! same encoding, so what wasn't edited stays byte for byte the same.
use crate::workspace::Result;
use std::{fs, path::Path};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Utf8,
    Windows1252,
}

/// Windows-1252's characters for the bytes 0x80 to 0x9F; the other bytes are their own code points. Five
/// bytes have no character: they stand for the control characters of the same number, as in browsers.
const HIGH: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

fn to_char(byte: u8) -> char {
    if (0x80..0xa0).contains(&byte) { HIGH[usize::from(byte - 0x80)] } else { char::from(byte) }
}

fn to_byte(character: char) -> Option<u8> {
    match u32::from(character) {
        code @ (0..=0x7f | 0xa0..=0xff) => Some(code as u8),
        _ => HIGH.iter().position(|high| *high == character).map(|at| at as u8 + 0x80),
    }
}

/// A file's bytes as text, or why they aren't text.
pub fn decode(bytes: Vec<u8>) -> Result<(String, Encoding)> {
    if bytes.contains(&0) {
        return Err("This file contains binary data.".into());
    }
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => return Ok((text, Encoding::Utf8)),
        Err(error) => error.into_bytes(),
    };
    // Text has no control characters except tabs, line and page breaks, backspaces and terminal colours.
    if bytes.iter().any(|byte| matches!(byte, 1..=7 | 14..=26 | 28..=31 | 127)) {
        return Err("This file contains binary data.".into());
    }
    // Mostly UTF-8, with a few damaged characters: read as Windows-1252 all the others would look wrong.
    let (good, bad) = bytes.utf8_chunks().fold((0, 0), |(good, bad), chunk| {
        (good + chunk.valid().chars().filter(|character| !character.is_ascii()).count(), bad + usize::from(!chunk.invalid().is_empty()))
    });
    if good > bad {
        return Err("Some characters in this file are damaged, so Still can't open it as text.".into());
    }
    Ok((bytes.into_iter().map(to_char).collect(), Encoding::Windows1252))
}

/// Text as bytes in a file's own encoding, or why it can't be saved in it.
pub fn encode(text: String, encoding: Encoding) -> Result<Vec<u8>> {
    if encoding == Encoding::Utf8 { return Ok(text.into_bytes()) }
    let mut bytes = Vec::with_capacity(text.len());
    for character in text.chars() {
        let Some(byte) = to_byte(character) else {
            return Err(format!("This file uses the older Windows-1252 encoding, which has no “{character}”, so it wasn't saved. Remove that character, or use Save as to keep a copy in UTF-8."));
        };
        bytes.push(byte);
    }
    // What was typed may happen to spell something else in UTF-8, and would then open as that.
    match decode(bytes.clone()) {
        Ok((again, _)) if again == text => Ok(bytes),
        _ => Err("This file uses the older Windows-1252 encoding, and wouldn't open the same way again, so it wasn't saved. Use Save as to keep a copy in UTF-8.".into()),
    }
}

/// A text file on disk, or None when it can't be read or isn't text.
pub fn read(path: &Path) -> Option<String> {
    Some(decode(fs::read(path).ok()?).ok()?.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_survives_opening_and_saving() {
        let bytes: Vec<u8> = [b'\t', b'\n', b'\r'].into_iter().chain(32..=126).chain(128..=255).collect();
        let (text, encoding) = decode(bytes.clone()).unwrap();
        assert_eq!(encoding, Encoding::Windows1252);
        assert!(text.contains("€") && text.contains("é") && text.contains("“”"));
        assert_eq!(encode(text, encoding).unwrap(), bytes);
    }

    #[test]
    fn utf8_stays_utf8() {
        let text = "\u{feff}naïve → 日本\r\n";
        assert_eq!(decode(text.as_bytes().to_vec()).unwrap(), (text.into(), Encoding::Utf8));
        assert_eq!(encode(text.into(), Encoding::Utf8).unwrap(), text.as_bytes());
    }

    #[test]
    fn data_and_damaged_text_are_refused() {
        assert!(decode(b"a\0b".to_vec()).unwrap_err().contains("binary"));
        assert!(decode(b"\x89PNG\x1a\n".to_vec()).unwrap_err().contains("binary"));
        let mut damaged = "déjà vu, très bien".as_bytes().to_vec();
        damaged.push(0xe9);
        assert!(decode(damaged).unwrap_err().contains("damaged"));
    }

    #[test]
    fn what_the_encoding_cannot_hold_is_not_saved() {
        assert!(encode("a → b".into(), Encoding::Windows1252).unwrap_err().contains('→'));
        // These two characters together are "é" in UTF-8.
        assert!(encode("Ã©".into(), Encoding::Windows1252).is_err());
        assert_eq!(encode("café".into(), Encoding::Windows1252).unwrap(), b"caf\xe9");
    }
}
