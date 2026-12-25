//! Reading `.env` text: the project's `.env` file, and the variables typed in a run configuration.
//!
//! One `NAME=value` per line; `export`, blank lines and `#` comments are allowed. A value in quotes may
//! go on over several lines and may be followed by a comment. `\n` means a new line only inside double
//! quotes, and not there either when the value is a Windows path (`"C:\new_data"`).
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

/// The text of a project's `.env` file, if it has one that can be read.
pub fn read(cwd: &Path) -> Option<String> {
    decode(std::fs::read(cwd.join(".env")).ok()?)
}

/// UTF-8, or UTF-16 with its byte-order mark, which is what `>` writes in Windows PowerShell 5.
fn decode(bytes: Vec<u8>) -> Option<String> {
    let unit: fn([u8; 2]) -> u16 = match bytes.get(..2) {
        Some([0xff, 0xfe]) => u16::from_le_bytes,
        Some([0xfe, 0xff]) => u16::from_be_bytes,
        // Takes over the buffer, so no second copy of the secrets is made.
        _ => return String::from_utf8(bytes).map_err(|error| error.into_bytes().zeroize()).ok(),
    };
    let bytes = Zeroizing::new(bytes);
    // Room for the longest result (3 bytes a unit), so it never moves and leaves a copy behind.
    let mut text = Zeroizing::new(String::with_capacity(bytes.len() / 2 * 3));
    for char in char::decode_utf16(bytes[2..].chunks_exact(2).map(|pair| unit([pair[0], pair[1]]))) {
        text.push(char.ok()?);
    }
    Some(std::mem::take(&mut *text))
}

/// The variables in `text`, in order. Lines that aren't one are skipped.
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = text.trim_start_matches('\u{feff}');
    while !rest.is_empty() {
        let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
        let Some((name, value)) = assignment(line) else {
            rest = after;
            continue;
        };
        // From the opening quote on, to look for the closing one on later lines too.
        let from_value = &rest[value.as_ptr() as usize - rest.as_ptr() as usize..];
        let quote = value.chars().next().filter(|char| matches!(char, '"' | '\''));
        if let Some((quote, (inside, after))) = quote.and_then(|quote| Some((quote, quoted(from_value, quote)?))) {
            found.push((name.to_owned(), unquote(inside, quote)));
            rest = after;
        } else {
            found.push((name.to_owned(), value.split(" #").next().unwrap_or(value).trim().to_owned()));
            rest = after;
        }
    }
    found
}

/// The name and the trimmed text after `=`, if the line sets a variable.
fn assignment(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with('#') { return None }
    let (name, value) = line.strip_prefix("export ").unwrap_or(line).split_once('=')?;
    let name = name.trim();
    let valid = !name.is_empty() && name.chars().all(|char| char.is_ascii_alphanumeric() || char == '_');
    valid.then(|| (name, value.trim()))
}

/// Splits text that starts with `quote` into what is inside the quotes and the lines after them.
fn quoted(text: &str, quote: char) -> Option<(&str, &str)> {
    let mut start = 1;
    let mut first = true;
    while start <= text.len() {
        let end = text[start..].find('\n').map_or(text.len(), |at| start + at);
        let line = &text[start..end];
        // A later line that sets its own quoted variable: the first quote was never closed.
        if !first && assignment(line).is_some_and(|(_, value)| value.starts_with(quote)) { return None }
        // On the first line `\"` may also close the value, as in "C:\folder\".
        let close = closing(line, quote, false).or_else(|| first.then(|| closing(line, quote, true)).flatten());
        if let Some(at) = close {
            return Some((&text[1..start + at], text.get(end + 1..).unwrap_or("")));
        }
        first = false;
        start = end + 1;
    }
    None
}

/// Where a line closes the value: at a quote with nothing after it but a comment.
fn closing(line: &str, quote: char, escaped: bool) -> Option<usize> {
    line.match_indices(quote).map(|(at, _)| at).find(|&at| {
        let after = &line[at + 1..];
        let slashes = line[..at].bytes().rev().take_while(|byte| *byte == b'\\').count();
        let ends = after.trim().is_empty() || after.starts_with(char::is_whitespace) && after.trim_start().starts_with('#');
        ends && (escaped || quote == '\'' || slashes % 2 == 0)
    })
}

fn unquote(inside: &str, quote: char) -> String {
    let bytes = inside.as_bytes();
    let windows_path = inside.starts_with(r"\\") || bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == br":\";
    // Built once at its largest size: replacing in steps would leave copies of the value behind.
    let mut value = String::with_capacity(inside.len());
    let mut rest = inside;
    while let Some(char) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("\r\n") {
            value.push('\n');
            rest = after;
        } else if let Some(after) = rest.strip_prefix(r"\n").filter(|_| quote == '"' && !windows_path) {
            value.push('\n');
            rest = after;
        } else {
            value.push(char);
            rest = &rest[char.len_utf8()..];
        }
    }
    value
}

#[cfg(test)]
mod check {
    use super::*;

    fn one(text: &str) -> String {
        let mut found = parse(text);
        assert_eq!(found.len(), 1, "{found:?}");
        found.remove(0).1
    }

    #[test]
    fn backslash_n_is_a_new_line_only_in_double_quotes() {
        assert_eq!(one(r"DATA=C:\new_data"), r"C:\new_data");
        assert_eq!(one(r"DATA='C:\new_data'"), r"C:\new_data");
        assert_eq!(one(r#"DATA="C:\new_data""#), r"C:\new_data");
        assert_eq!(one(r#"DATA="\\server\new""#), r"\\server\new");
        assert_eq!(one(r#"KEY="one\ntwo""#), "one\ntwo");
    }

    #[test]
    fn quotes_with_a_comment_after_them() {
        assert_eq!(one(r#"A="x" # note"#), "x");
        assert_eq!(one(r#"A="x" # a "quoted" note"#), "x");
        assert_eq!(one("A='x y'\t# it's a note"), "x y");
        assert_eq!(one(r#"A="x # kept""#), "x # kept");
        assert_eq!(one("A=x # note"), "x");
        assert_eq!(one("A=x#kept"), "x#kept");
    }

    #[test]
    fn what_worked_before_still_does() {
        assert_eq!(one(r#"A="say "hi" now""#), r#"say "hi" now"#);
        assert_eq!(one(r#"A="{\"a\":1}""#), r#"{\"a\":1}"#);
        assert_eq!(one(r#"A="C:\folder\""#), r"C:\folder\");
        assert_eq!(one("A="), "");
        assert_eq!(one("A=\"\""), "");
        assert_eq!(one("A=\""), "\"");
        assert_eq!(one("A=a=b"), "a=b");
        assert_eq!(parse("\n# c\n export X = 1 \nnot a line\nbad-name=2\r\nY=2"), [("X".into(), "1".into()), ("Y".into(), "2".into())]);
    }

    #[test]
    fn values_over_several_lines() {
        let text = "KEY=\"-----BEGIN-----\r\nab\"c=\r\n-----END-----\" # pem\r\nNEXT=1\r\n";
        assert_eq!(parse(text), [("KEY".into(), "-----BEGIN-----\nab\"c=\n-----END-----".into()), ("NEXT".into(), "1".into())]);
        assert_eq!(parse("J='{\n  \"a\": 1\n}'\nB=2"), [("J".into(), "{\n  \"a\": 1\n}".into()), ("B".into(), "2".into())]);
    }

    #[test]
    fn a_quote_that_is_never_closed_keeps_the_lines_after_it() {
        assert_eq!(parse("A=\"open\nB=2\nC=3"), [("A".into(), "\"open".into()), ("B".into(), "2".into()), ("C".into(), "3".into())]);
        assert_eq!(parse("A='tis fine\nB='x'\nC=3"), [("A".into(), "'tis fine".into()), ("B".into(), "x".into()), ("C".into(), "3".into())]);
    }

    #[test]
    fn files_written_by_windows() {
        let text = "FIRST=é\r\nSECOND=😀\r\n";
        let expected = vec![("FIRST".to_owned(), "é".to_owned()), ("SECOND".to_owned(), "😀".to_owned())];
        let wide = |mark: [u8; 2], bytes: fn(u16) -> [u8; 2]| mark.into_iter().chain(text.encode_utf16().flat_map(bytes)).collect::<Vec<u8>>();
        for bytes in [text.as_bytes().to_vec(), [b"\xef\xbb\xbf", text.as_bytes()].concat(), wide([0xff, 0xfe], u16::to_le_bytes), wide([0xfe, 0xff], u16::to_be_bytes)] {
            assert_eq!(parse(&decode(bytes).unwrap()), expected);
        }
        assert_eq!(decode(b"A=\xff".to_vec()), None);
    }
}
