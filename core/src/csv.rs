//! Minimal RFC 4180 CSV: quoted fields, embedded commas, quotes and newlines.

use std::collections::HashMap;

use crate::text::trim_spaces;

pub fn parse(text: &str) -> Vec<Vec<String>> {
    // Some spreadsheet apps start the file with a byte order mark.
    let mut chars = text.strip_prefix('\u{FEFF}').unwrap_or(text).chars().peekable();
    let (mut rows, mut row, mut field) = (vec![], vec![], String::new());
    let mut in_quotes = false;
    let end_row = |row: &mut Vec<String>, field: &mut String, rows: &mut Vec<Vec<String>>| {
        row.push(std::mem::take(field));
        let row = std::mem::take(row);
        if row != [""] {
            rows.push(row);
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes => {
                if chars.next_if_eq(&'"').is_some() {
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            }
            _ if in_quotes => field.push(c),
            '"' if field.is_empty() => in_quotes = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {
                chars.next_if_eq(&'\n');
                end_row(&mut row, &mut field, &mut rows);
            }
            '\n' => end_row(&mut row, &mut field, &mut rows),
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        end_row(&mut row, &mut field, &mut rows);
    }
    rows
}

/// Rows keyed by the (lowercased, trimmed) header row.
pub fn records(text: &str) -> Vec<HashMap<String, String>> {
    let rows = parse(text);
    let Some((header, rows)) = rows.split_first() else { return vec![] };
    let keys: Vec<String> = header.iter().map(|key| trim_spaces(key).to_lowercase()).collect();
    rows.iter().map(|row| keys.iter().cloned().zip(row.iter().map(|value| trim_spaces(value).to_owned())).collect()).collect()
}

pub fn write(header: &[String], rows: &[Vec<String>]) -> String {
    let line = |row: &[String]| row.iter().map(|field| escape(field)).collect::<Vec<_>>().join(",") + "\n";
    line(header) + &rows.iter().map(|row| line(row)).collect::<String>()
}

fn escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) { format!("\"{}\"", field.replace('"', "\"\"")) } else { field.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_by_header() {
        let records = records(" Chinese ,English\n微信, WeChat \n加油\n");
        assert_eq!(records[0]["chinese"], "微信");
        assert_eq!(records[0]["english"], "WeChat");
        assert!(!records[1].contains_key("english"));
        let quoted = super::records("Chinese,English\n还,\"\r\n still\r\n\"\n");
        assert_eq!(quoted[0]["english"], "\r\n still\r\n", "line breaks in quotes are the user's");
    }
}
