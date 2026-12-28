//! Minimal JSON parser for the Steam Store `appdetails` response
//! (ticket 05). The workspace deliberately avoids a general-purpose
//! JSON dependency (Cargo.lock stays untouched), so this parser covers
//! exactly what the API returns: objects, arrays, strings with escapes
//! (including `\uXXXX` surrogate pairs), numbers, booleans and null.
//! It is strict about trailing garbage and caps nesting depth.

#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            Self::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

const MAX_DEPTH: usize = 128;

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

pub fn parse_json(text: &str) -> Result<JsonValue, String> {
    let mut parser = Parser {
        chars: text.chars().collect(),
        pos: 0,
    };
    let value = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.chars.len() {
        return Err(format!(
            "trailing characters at offset {} in JSON",
            parser.pos
        ));
    }
    Ok(value)
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, wanted: char) -> Result<(), String> {
        self.skip_ws();
        match self.next() {
            Some(c) if c == wanted => Ok(()),
            other => Err(format!(
                "expected '{wanted}' at offset {}, found {other:?}",
                self.pos
            )),
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, String> {
        if depth > MAX_DEPTH {
            return Err("JSON nesting too deep".to_owned());
        }
        self.skip_ws();
        match self.peek() {
            Some('{') => {
                self.next();
                let mut entries = Vec::new();
                self.skip_ws();
                if self.peek() == Some('}') {
                    self.next();
                    return Ok(JsonValue::Object(entries));
                }
                loop {
                    self.skip_ws();
                    let key = match self.parse_value(depth + 1)? {
                        JsonValue::String(s) => s,
                        _ => return Err("object key must be a string".to_owned()),
                    };
                    self.expect(':')?;
                    let value = self.parse_value(depth + 1)?;
                    entries.push((key, value));
                    self.skip_ws();
                    match self.next() {
                        Some(',') => continue,
                        Some('}') => break,
                        other => {
                            return Err(format!(
                                "expected ',' or '}}' at offset {}, found {other:?}",
                                self.pos
                            ));
                        }
                    }
                }
                Ok(JsonValue::Object(entries))
            }
            Some('[') => {
                self.next();
                let mut items = Vec::new();
                self.skip_ws();
                if self.peek() == Some(']') {
                    self.next();
                    return Ok(JsonValue::Array(items));
                }
                loop {
                    items.push(self.parse_value(depth + 1)?);
                    self.skip_ws();
                    match self.next() {
                        Some(',') => continue,
                        Some(']') => break,
                        other => {
                            return Err(format!(
                                "expected ',' or ']' at offset {}, found {other:?}",
                                self.pos
                            ));
                        }
                    }
                }
                Ok(JsonValue::Array(items))
            }
            Some('"') => Ok(JsonValue::String(self.parse_string()?)),
            Some('t') => self.parse_literal("true", JsonValue::Bool(true)),
            Some('f') => self.parse_literal("false", JsonValue::Bool(false)),
            Some('n') => self.parse_literal("null", JsonValue::Null),
            Some(c) if c == '-' || c.is_ascii_digit() => self.parse_number(),
            other => Err(format!(
                "unexpected character {other:?} at offset {}",
                self.pos
            )),
        }
    }

    fn parse_literal(&mut self, literal: &str, value: JsonValue) -> Result<JsonValue, String> {
        for expected in literal.chars() {
            if self.next() != Some(expected) {
                return Err(format!("invalid JSON literal at offset {}", self.pos));
            }
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.next();
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '.' || c == 'e' || c == 'E' || c == '+' || c == '-')
        {
            self.next();
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<f64>()
            .map(JsonValue::Number)
            .map_err(|_| format!("invalid JSON number '{text}' at offset {start}"))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        // Opening quote is current.
        self.next();
        let mut out = String::new();
        loop {
            let Some(c) = self.next() else {
                return Err("unterminated JSON string".to_owned());
            };
            match c {
                '"' => break,
                '\\' => {
                    let Some(escaped) = self.next() else {
                        return Err("unterminated JSON escape".to_owned());
                    };
                    match escaped {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000C}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let first = self.parse_hex4()?;
                            if (0xD800..0xDC00).contains(&first) {
                                // High surrogate: expect a low-surrogate pair.
                                if self.next() == Some('\\') && self.peek() == Some('u') {
                                    self.next();
                                    let second = self.parse_hex4()?;
                                    if (0xDC00..0xE000).contains(&second) {
                                        let combined = 0x1_0000
                                            + (((first as u32 - 0xD800) << 10)
                                                | (second as u32 - 0xDC00));
                                        out.push(char::from_u32(combined).unwrap_or('\u{FFFD}'));
                                    } else {
                                        out.push('\u{FFFD}');
                                        out.push(
                                            char::from_u32(second as u32).unwrap_or('\u{FFFD}'),
                                        );
                                    }
                                } else {
                                    out.push('\u{FFFD}');
                                }
                            } else if (0xDC00..0xE000).contains(&first) {
                                out.push('\u{FFFD}');
                            } else {
                                out.push(char::from_u32(first as u32).unwrap_or('\u{FFFD}'));
                            }
                        }
                        other => return Err(format!("invalid JSON escape '\\{other}'")),
                    }
                }
                c if (c as u32) < 0x20 => {
                    return Err("unescaped control character in JSON string".to_owned());
                }
                other => out.push(other),
            }
        }
        Ok(out)
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let mut value: u32 = 0;
        for _ in 0..4 {
            let Some(c) = self.next() else {
                return Err("truncated \\u escape in JSON string".to_owned());
            };
            let digit = c
                .to_digit(16)
                .ok_or_else(|| format!("invalid hex digit '{c}' in JSON string"))?;
            value = value * 16 + digit;
        }
        Ok(value as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_objects_arrays_and_scalars() {
        let value = parse_json(
            r#"{"name":"Counter-Strike 2","appid":730,"free":true,"tags":["fps",null],"price":0.5}"#,
        )
        .expect("valid json");
        assert_eq!(
            value.get("name").and_then(JsonValue::as_str),
            Some("Counter-Strike 2")
        );
        assert_eq!(value.get("appid"), Some(&JsonValue::Number(730.0)));
        assert_eq!(value.get("free").and_then(JsonValue::as_bool), Some(true));
        match value.get("tags") {
            Some(JsonValue::Array(items)) => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].as_str(), Some("fps"));
                assert_eq!(items[1], JsonValue::Null);
            }
            other => panic!("tags array expected, got {other:?}"),
        }
    }

    #[test]
    fn string_escapes_and_unicode_surrogate_pairs_decode() {
        let value = parse_json(r#""A\n\t\"\\ é 𝄞""#).expect("valid json");
        assert_eq!(value.as_str(), Some("A\n\t\"\\ é 𝄞"));
        let lone = parse_json(r#""\uD800x""#).expect("lone surrogate tolerated");
        assert!(lone.as_str().unwrap().starts_with('\u{FFFD}'));
    }

    #[test]
    fn numbers_cover_signs_fractions_and_exponents() {
        assert_eq!(parse_json("-12.5e2").unwrap(), JsonValue::Number(-1250.0));
        assert_eq!(parse_json("0").unwrap(), JsonValue::Number(0.0));
    }

    #[test]
    fn malformed_json_is_rejected() {
        assert!(parse_json("").is_err());
        assert!(parse_json("{").is_err());
        assert!(parse_json(r#"{"a":}"#).is_err());
        assert!(parse_json(r#"{"a":1} trailing"#).is_err());
        assert!(parse_json("\"unterminated").is_err());
        assert!(parse_json("nul").is_err());
        assert!(parse_json(r#"{"a" 1}"#).is_err());
    }

    #[test]
    fn empty_containers_parse() {
        assert_eq!(parse_json("{}").unwrap(), JsonValue::Object(vec![]));
        assert_eq!(parse_json(" [ ] ").unwrap(), JsonValue::Array(vec![]));
    }
}
