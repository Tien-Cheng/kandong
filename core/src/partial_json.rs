//! Reads values out of JSON that is still being written.

/// A value of an object, so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub value: String,
    pub is_complete: bool,
}

/// The string value of the first `key` property so far, or none if it hasn't started.
/// `{"translation": "Chinese class at` gives "Chinese class at". Only the first object's own
/// properties count, as they do once the reply is complete: not what is nested in it, nor a string
/// value that happens to equal `key`.
pub fn string_value(key: &str, text: &str) -> Option<String> {
    let mut reader = Reader::new(text);
    reader.find(key)?;
    reader.take('"').then(|| reader.string().0)
}

/// The string values of the object under `key`, so far and in order: of
/// `{"passages": {"p01": "One.", "p02": "Tw` that's p01, complete, and p02, not.
pub fn string_values(key: &str, text: &str) -> Vec<Entry> {
    let mut reader = Reader::new(text);
    let mut entries = vec![];
    if reader.find(key).is_none() || !reader.take('{') {
        return entries;
    }
    loop {
        reader.skip(|c| c.is_whitespace() || c == ',');
        if !reader.take('"') {
            return entries;
        }
        let (key, true) = reader.string() else { return entries };
        reader.skip(|c| c.is_whitespace() || c == ':');
        if !reader.take('"') {
            return entries;
        }
        let (value, is_complete) = reader.string();
        entries.push(Entry { key, value, is_complete });
        if !is_complete {
            return entries;
        }
    }
}

struct Reader {
    chars: Vec<char>,
    at: usize,
}

impl Reader {
    fn new(text: &str) -> Self {
        Self { chars: text.chars().collect(), at: 0 }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    fn skip(&mut self, skips: impl Fn(char) -> bool) {
        while self.peek(0).is_some_and(&skips) {
            self.at += 1;
        }
    }

    fn take(&mut self, wanted: char) -> bool {
        let found = self.peek(0) == Some(wanted);
        self.at += usize::from(found);
        found
    }

    /// Moves to the value of the first object's first `key` property.
    fn find(&mut self, key: &str) -> Option<()> {
        self.skip(|c| c != '{');
        let mut depth = 0;
        loop {
            self.skip(|c| !matches!(c, '"' | '{' | '}' | '[' | ']'));
            let found = self.peek(0)?;
            self.at += 1;
            match found {
                '{' | '[' => depth += 1,
                '"' => {
                    let (string, true) = self.string() else { return None };
                    self.skip(char::is_whitespace);
                    // A string is a key only with a colon after it.
                    if self.take(':') && depth == 1 && string == key {
                        self.skip(char::is_whitespace);
                        return Some(());
                    }
                }
                _ if depth == 1 => return None,
                _ => depth -= 1,
            }
        }
    }

    fn hex(&self, ahead: usize) -> Option<u32> {
        let digits: String = self.chars.get(self.at + ahead..self.at + ahead + 4)?.iter().collect();
        u32::from_str_radix(&digits, 16).ok()
    }

    /// Reads on from just after an opening quote: the text so far, and whether its closing quote was
    /// reached. Stops before an escape that isn't complete or isn't valid.
    fn string(&mut self) -> (String, bool) {
        let mut value = String::new();
        while let Some(c) = self.peek(0) {
            if c == '"' {
                self.at += 1;
                return (value, true);
            }
            if c != '\\' {
                value.push(c);
                self.at += 1;
                continue;
            }
            match self.peek(1) {
                None => break,
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some('r') => value.push('\r'),
                Some('b' | 'f') => {}
                Some('u') => {
                    let Some((c, length)) = self.unicode_escape() else { break };
                    value.push(c);
                    self.at += length;
                    continue;
                }
                Some(escaped) => value.push(escaped),
            }
            self.at += 2;
        }
        (value, false)
    }

    /// The character `\uXXXX` stands for, or two of them for one beyond the first 65,536.
    fn unicode_escape(&self) -> Option<(char, usize)> {
        let code = self.hex(2)?;
        if !(0xD800..0xDC00).contains(&code) {
            return Some((char::from_u32(code)?, 6));
        }
        let low = (self.peek(6) == Some('\\') && self.peek(7) == Some('u')).then(|| self.hex(8))??;
        let low = (0xDC00..0xE000).contains(&low).then_some(low)?;
        Some((char::from_u32(0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00))?, 12))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_objects_own_properties_count() {
        let value = |text: &str| string_value("translation", text);
        assert_eq!(value(r#"{"metadata": {"translation": "nested"}, "translation": "act"#).as_deref(), Some("act"));
        assert_eq!(value(r#"{"list": [{"translation": "nested"}, "translation"], "translation": "a"#).as_deref(), Some("a"));
        assert_eq!(value(r#"{"metadata": {"translation": "nested"#), None);
        assert_eq!(value(r#"{"note": "a } and a {", "translation": "a"#).as_deref(), Some("a"));
        assert_eq!(value(r#"{"note": "none"} {"translation": "another"}"#), None);
        assert_eq!(value("Here it is:\n```json\n{\"translation\": \"a").as_deref(), Some("a"));
        assert!(string_values("passages", r#"{"note": {"passages": {"p01": "nested"}}}"#).is_empty());
    }
}
