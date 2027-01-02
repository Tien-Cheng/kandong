//! Reads values out of JSON that is still being written.

/// The string value of the first `key` property so far, or `None` if it hasn't started.
/// `{"translation": "Chinese class at` gives "Chinese class at". Only object keys count: a string
/// value that happens to equal `key` is skipped.
pub fn string_value(key: &str, text: &str) -> Option<String> {
    let text: Vec<char> = text.chars().collect();
    let at = value_start(key, &text)?;
    (text.get(at) == Some(&'"')).then(|| read_string(&text, at + 1).value)
}

/// One property of an object that may still be being written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Property {
    pub key: String,
    pub value: String,
    pub is_complete: bool,
}

/// The string values of the object under `key`, so far and in order: of
/// `{"passages": {"p01": "One.", "p02": "Tw` that's p01, complete, and p02, not.
pub fn string_values(key: &str, text: &str) -> Vec<Property> {
    let text: Vec<char> = text.chars().collect();
    let mut values = vec![];
    let Some(at) = value_start(key, &text).filter(|at| text.get(*at) == Some(&'{')) else { return values };
    let mut at = at + 1;
    loop {
        at = skip(&text, at, ',');
        if text.get(at) != Some(&'"') {
            return values;
        }
        let name = read_string(&text, at + 1);
        at = skip(&text, name.end, ':');
        if !name.is_complete || text.get(at) != Some(&'"') {
            return values;
        }
        let Read { value, end, is_complete } = read_string(&text, at + 1);
        values.push(Property { key: name.value, value, is_complete });
        if !is_complete {
            return values;
        }
        at = end;
    }
}

/// Where the value of the first `key` property starts, which may be the end of the text.
fn value_start(key: &str, text: &[char]) -> Option<usize> {
    let mut at = 0;
    while at < text.len() {
        if text[at] != '"' {
            at += 1;
            continue;
        }
        let string = read_string(text, at + 1);
        if !string.is_complete {
            return None;
        }
        at = string.end;
        // A key is followed by a colon.
        let next = skip(text, at, ' ');
        if text.get(next) == Some(&':') {
            at = next + 1;
            if string.value == key {
                return Some(skip(text, at, ' '));
            }
        }
    }
    None
}

/// Past whitespace and `mark`.
fn skip(text: &[char], from: usize, mark: char) -> usize {
    from + text[from..].iter().take_while(|c| c.is_whitespace() || **c == mark).count()
}

struct Read {
    value: String,
    /// After the closing quote.
    end: usize,
    is_complete: bool,
}

/// A JSON string from just after its opening quote. Stops before an escape that isn't complete or
/// isn't valid.
fn read_string(text: &[char], start: usize) -> Read {
    let mut value = String::new();
    let mut at = start;
    let hex = |at: usize| text.get(at..at + 4)?.iter().try_fold(0, |sum, c| Some(sum * 16 + c.to_digit(16)?));
    while let Some(&c) = text.get(at) {
        if c == '"' {
            return Read { value, end: at + 1, is_complete: true };
        }
        if c != '\\' {
            value.push(c);
            at += 1;
            continue;
        }
        let Some(&escaped) = text.get(at + 1) else { break };
        match escaped {
            'n' => value.push('\n'),
            't' => value.push('\t'),
            'r' => value.push('\r'),
            'b' | 'f' => {}
            'u' => {
                let Some(mut code) = hex(at + 2) else { break };
                if (0xD800..0xDC00).contains(&code) {
                    // A high surrogate needs a low one (\uDC00–\uDFFF) right after it.
                    let low = (text.get(at + 6..at + 8) == Some(&['\\', 'u'])).then(|| hex(at + 8)).flatten();
                    let Some(low) = low.filter(|low| (0xDC00..0xE000).contains(low)) else { break };
                    code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                    at += 6;
                }
                let Some(c) = char::from_u32(code) else { break };
                value.push(c);
                at += 4;
            }
            c => value.push(c),
        }
        at += 2;
    }
    Read { value, end: at, is_complete: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(key: &str, text: &str) -> Option<String> {
        string_value(key, text)
    }

    #[test]
    fn reads_a_string_still_being_written() {
        let translation = |text| value("translation", text);
        assert_eq!(translation(r#"{"translation": "Chinese class at"#).unwrap(), "Chinese class at");
        assert_eq!(translation(r#"{"readingCorrections": [], "translation" : "Done"}"#).unwrap(), "Done");
        for nothing in [r#"{"transl"#, r#"{"translation"#, r#"{"translation": "#, r#"{"translation": 3"#, ""] {
            assert_eq!(translation(nothing), None, "{nothing}");
        }
        // Cut anywhere, it is always the start of the whole.
        let whole = r#"{"chinese": "他说：\"好\u5427\ud83d\ude00\"。\n走"}"#;
        for (cut, _) in whole.char_indices() {
            assert!(
                "他说：\"好吧😀\"。\n走".starts_with(&value("chinese", &whole[..cut]).unwrap_or_default()),
                "{}",
                &whole[..cut]
            );
        }
    }

    #[test]
    fn stops_before_an_escape_that_is_unfinished_or_wrong() {
        for (text, read) in [
            (r#"{"t": "a\"b\nc\\d"#, "a\"b\nc\\d"),
            (r#"{"t": "caf\u00e9 \ud83d\ude00!"}"#, "café 😀!"),
            (r#"{"t": "ok\u00"#, "ok"),
            (r#"{"t": "ok\ud83d"#, "ok"),
            (r#"{"t": "ok\ud83d\ude"#, "ok"),
            (r#"{"t": "ok\"#, "ok"),
            (r#"{"t": "a\ud800\u0000b"}"#, "a"),
            (r#"{"t": "a\ud800\ue000b"}"#, "a"),
            (r#"{"t": "a\udc00b"}"#, "a"),
        ] {
            assert_eq!(value("t", text).as_deref(), Some(read), "{text}");
        }
    }

    #[test]
    fn only_matches_keys() {
        assert_eq!(value("chinese", r#"{"note": "chinese", "chinese": "你好"}"#).unwrap(), "你好");
        let quoting = r#"{"translation": "the word \"translation\": means"}"#;
        assert_eq!(value("translation", quoting).unwrap(), r#"the word "translation": means"#);
        assert_eq!(value("chinese", r#"{"note": "chinese"#), None);
    }

    #[test]
    fn reads_every_passage_so_far() {
        let passages = |text| -> Vec<(String, String, bool)> {
            string_values("passages", text).into_iter().map(|p| (p.key, p.value, p.is_complete)).collect()
        };
        assert_eq!(
            passages(r#"{"passages": {"p01": "One, \"quoted\".", "p02": "Tw"#),
            [("p01".into(), "One, \"quoted\".".into(), true), ("p02".into(), "Tw".into(), false)]
        );
        for nothing in [r#"{"passages": {"p0"#, r#"{"passages": "#, r#"{"passages": "none"}"#] {
            assert!(passages(nothing).is_empty(), "{nothing}");
        }
        assert_eq!(passages(r#"{"passages": {"p01": "a"}, "readings": {"w1": "hái"}}"#).len(), 1);
    }
}
