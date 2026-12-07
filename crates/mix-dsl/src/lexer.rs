use crate::error::DslError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    StringLit(String),
    Number(f64),
    TimecodeSec(f64), // e.g. 03:10.000s or 190.5s
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Eq,
    Comma,
    Dot,
    Colon,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

/// `s` written as a string literal the lexer reads back unchanged: `\\`, `"`, newline, carriage
/// return and tab are escaped, and any other control character becomes a space. Nothing in it can
/// end the line, so it is safe in a `#` comment too.
pub fn quote_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    out.push_str(&escape_str(s));
    out.push('"');
    out
}

/// The inside of [`quote_str`]'s literal, without the quotes.
pub fn escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// `s` on one line: line breaks and other control characters become spaces. For text written
/// into a `#` comment, a CUE sheet or a tracklist line.
pub fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

pub fn tokenize(src: &str) -> Result<Vec<Token>, DslError> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        let start = i;
        match b {
            b'{' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::LBrace, span: Span { start, end: i } });
            }
            b'}' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::RBrace, span: Span { start, end: i } });
            }
            b'(' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::LParen, span: Span { start, end: i } });
            }
            b')' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::RParen, span: Span { start, end: i } });
            }
            b'[' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::LBracket, span: Span { start, end: i } });
            }
            b']' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::RBracket, span: Span { start, end: i } });
            }
            b'=' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::Eq, span: Span { start, end: i } });
            }
            b',' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::Comma, span: Span { start, end: i } });
            }
            b'.' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::Dot, span: Span { start, end: i } });
            }
            b':' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::Colon, span: Span { start, end: i } });
            }
            b'+' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::Plus, span: Span { start, end: i } });
            }
            b'-' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::Minus, span: Span { start, end: i } });
            }
            b'*' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::Star, span: Span { start, end: i } });
            }
            b'/' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::Slash, span: Span { start, end: i } });
            }
            b'%' => {
                i += 1;
                tokens.push(Token { kind: TokenKind::Percent, span: Span { start, end: i } });
            }
            b'"' => {
                i += 1;
                let mut val = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        let ch = src[i + 1..].chars().next().unwrap();
                        val.push(match ch {
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            other => other,
                        });
                        i += 1 + ch.len_utf8();
                    } else if bytes[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        let ch = src[i..].chars().next().unwrap();
                        val.push(ch);
                        i += ch.len_utf8();
                    }
                }
                if !closed {
                    return Err(DslError::Lex {
                        pos: start,
                        msg: "unterminated string literal".into(),
                    });
                }
                tokens.push(Token {
                    kind: TokenKind::StringLit(val),
                    span: Span { start, end: i },
                });
            }
            c if c.is_ascii_digit() => {
                // Could be a number (124.0) or mm:ss.sss timecode (03:10.000s)
                while i < bytes.len()
                    && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b':')
                {
                    i += 1;
                }
                let raw = &src[start..i];
                if raw.contains(':') {
                    // Consume optional trailing 's'
                    if i < bytes.len() && bytes[i] == b's' {
                        i += 1;
                    }
                    let secs = parse_mmss(raw).ok_or_else(|| DslError::Lex {
                        pos: start,
                        msg: format!("invalid timecode '{raw}'"),
                    })?;
                    tokens.push(Token {
                        kind: TokenKind::TimecodeSec(secs),
                        span: Span { start, end: i },
                    });
                } else {
                    let num: f64 = raw.parse().ok().filter(|n: &f64| n.is_finite()).ok_or_else(|| DslError::Lex {
                        pos: start,
                        msg: format!("invalid number '{raw}'"),
                    })?;
                    tokens.push(Token {
                        kind: TokenKind::Number(num),
                        span: Span { start, end: i },
                    });
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::Ident(src[start..i].to_string()),
                    span: Span { start, end: i },
                });
            }
            _ => {
                let ch = src[start..].chars().next().unwrap();
                return Err(DslError::Lex {
                    pos: start,
                    msg: format!("unexpected character '{ch}'"),
                });
            }
        }
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span {
            start: src.len(),
            end: src.len(),
        },
    });
    Ok(tokens)
}

fn parse_mmss(raw: &str) -> Option<f64> {
    let parts: Vec<&str> = raw.split(':').collect();
    if parts.len() == 2 {
        let mins: f64 = parts[0].parse().ok()?;
        let secs: f64 = parts[1].parse().ok()?;
        Some(mins * 60.0 + secs)
    } else if parts.len() == 3 {
        let hrs: f64 = parts[0].parse().ok()?;
        let mins: f64 = parts[1].parse().ok()?;
        let secs: f64 = parts[2].parse().ok()?;
        Some(hrs * 3600.0 + mins * 60.0 + secs)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_comments_timecodes_and_units() {
        let toks = tokenize("# hi\nramp deck[A].fader from 50% at 03:10.500s to 100%").unwrap();
        assert!(matches!(toks[0].kind, TokenKind::Ident(ref s) if s == "ramp"));
        assert!(toks.iter().any(|t| matches!(t.kind, TokenKind::TimecodeSec(s) if (s - 190.5).abs() < 1e-9)));
        assert!(toks.iter().any(|t| t.kind == TokenKind::Percent));
    }

    #[test]
    fn quoted_strings_read_back_unchanged_and_stay_on_one_line() {
        for s in ["plain", "a \"quote\" and a \\ back", "two\nlines\r\tand tab", "bell\u{7}"] {
            let quoted = quote_str(s);
            assert!(!quoted.contains('\n') && !quoted.contains('\r'), "{quoted}");
            let toks = tokenize(&quoted).unwrap();
            let expected = s.replace('\u{7}', " ");
            assert!(matches!(toks[0].kind, TokenKind::StringLit(ref v) if *v == expected), "{quoted}");
        }
        assert_eq!(one_line("a\nb\rc"), "a b c");
    }

    #[test]
    fn rejects_unterminated_string_and_bad_char() {
        assert!(tokenize("\"unclosed").is_err());
        assert!(tokenize("@").is_err());
    }

    #[test]
    fn tokenizes_hms_timecodes_operators_and_percent_strings() {
        let toks = tokenize(r#"set { title = "hi there" } ramp (1 + 2 * 3 - 4 / 2) at 01:02:03.500s"#).unwrap();
        assert!(toks.iter().any(|t| matches!(&t.kind, TokenKind::StringLit(s) if s == "hi there")));
        assert!(toks.iter().any(|t| matches!(t.kind, TokenKind::TimecodeSec(sec) if (sec - 3723.5).abs() < 1e-6)));
        for expected in [TokenKind::LParen, TokenKind::RParen, TokenKind::Plus, TokenKind::Star, TokenKind::Minus, TokenKind::Slash] {
            assert!(toks.iter().any(|t| t.kind == expected), "missing {expected:?}");
        }
        assert!(tokenize("01:02:03:04s").is_err());
    }

    #[test]
    fn preserves_utf8_characters_in_string_literals() {
        let toks = tokenize(r#"track t1 "../Angèle - What You Want (Café).flac" {}"#).unwrap();
        assert!(toks.iter().any(
            |t| matches!(&t.kind, TokenKind::StringLit(s) if s == "../Angèle - What You Want (Café).flac")
        ));
    }
}
