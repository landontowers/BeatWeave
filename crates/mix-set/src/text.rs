//! Reading and writing v2 files with the v1 DSL's lexer and parser.
//!
//! A v2 file is a list of top-level items, one per line: a keyword, arguments on the same
//! line, and an optional `{ ... }` body. Bodies are parsed by the v1 parser by wrapping them
//! in a v1 construct (`set { }` for plain properties, a `play` block for properties plus
//! effect statements), so effects are written exactly as in a `.mix` file.

use mix_dsl::ast::{Assign, Expr, MixScript, PlayStmt, TimelineStmt, TopItem, Unit};
use mix_dsl::lexer::{Span, Token, TokenKind, tokenize};
use mix_dsl::{parse_script, timeline_stmt_to_effect};
use mix_types::EffectStmt;

use crate::SetError;

/// One top-level item of a v2 file.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub keyword: String,
    /// Byte offset of the keyword, for error messages.
    pub at: usize,
    /// Tokens after the keyword on the same line, before any `{`.
    pub args: Vec<Token>,
    /// The text between the braces, if the item has a body.
    pub body: Option<Span>,
}

/// Splits `src` into top-level items.
pub(crate) fn items(src: &str) -> Result<Vec<Item>, SetError> {
    let tokens = tokenize(src).map_err(|e| SetError::from_dsl(src, 0, e))?;
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        let keyword = match &tok.kind {
            TokenKind::Eof => break,
            TokenKind::Ident(k) => k.clone(),
            other => return Err(SetError::at(src, tok.span.start, format!("expected a keyword, got {other:?}"))),
        };
        let at = tok.span.start;
        let line_end = src[at..].find('\n').map_or(src.len(), |n| at + n);
        i += 1;
        let mut args = Vec::new();
        while i < tokens.len()
            && tokens[i].span.start < line_end
            && !matches!(tokens[i].kind, TokenKind::LBrace | TokenKind::Eof)
        {
            args.push(tokens[i].clone());
            i += 1;
        }
        let mut body = None;
        if i < tokens.len() && matches!(tokens[i].kind, TokenKind::LBrace) {
            let open = tokens[i].span.end;
            let mut depth = 0usize;
            let mut close = None;
            while i < tokens.len() {
                match tokens[i].kind {
                    TokenKind::LBrace => depth += 1,
                    TokenKind::RBrace => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(tokens[i].span.start);
                            i += 1;
                            break;
                        }
                    }
                    TokenKind::Eof => break,
                    _ => {}
                }
                i += 1;
            }
            let close = close.ok_or_else(|| SetError::at(src, open, "unclosed `{`".into()))?;
            body = Some(Span { start: open, end: close });
        }
        out.push(Item { keyword, at, args, body });
    }
    Ok(out)
}

/// Parses `src[body]` wrapped as `prefix + body + suffix`, mapping errors back to `src`.
fn parse_wrapped(src: &str, body: Span, prefix: &str, suffix: &str) -> Result<(MixScript, String), SetError> {
    let wrapped = format!("{prefix}{}{suffix}", &src[body.start..body.end]);
    let offset = body.start as isize - prefix.len() as isize;
    let script = parse_script(&wrapped).map_err(|e| SetError::from_dsl(src, offset, e))?;
    Ok((script, wrapped))
}

/// The `key = value` properties of a body.
pub(crate) fn assigns(src: &str, body: Span) -> Result<Vec<Assign>, SetError> {
    let (script, _) = parse_wrapped(src, body, "set {", "}")?;
    match script.items.into_iter().next().map(|i| i.node) {
        Some(TopItem::Set(props)) => Ok(props),
        _ => Ok(Vec::new()),
    }
}

const LANE_PREFIX: &str = "timeline { play __lane on deck A at 0b {";

/// The source text of a property's value in a body read by [`props_and_effects`].
pub(crate) fn lane_value_text<'a>(src: &'a str, body: Span, a: &Assign) -> &'a str {
    value_text(src, body, a, LANE_PREFIX.len())
}

/// The properties and typed effect statements of a lane-like body.
pub(crate) fn props_and_effects(src: &str, body: Span) -> Result<(Vec<Assign>, Vec<EffectStmt>), SetError> {
    const PREFIX: &str = LANE_PREFIX;
    let (script, wrapped) = parse_wrapped(src, body, PREFIX, "\n} }")?;
    let play = first_play(&script).ok_or_else(|| SetError::at(src, body.start, "expected a block".into()))?;
    let offset = body.start as isize - PREFIX.len() as isize;
    let effects = play
        .effects
        .iter()
        .map(|e| timeline_stmt_to_effect(&e.node, &wrapped).map_err(|err| SetError::from_dsl(src, offset, err)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((play.props.clone(), effects))
}

fn first_play(script: &MixScript) -> Option<&PlayStmt> {
    script.items.iter().find_map(|item| match &item.node {
        TopItem::Timeline(stmts) => stmts.iter().find_map(|s| match &s.node {
            TimelineStmt::Play(p) => Some(p),
            _ => None,
        }),
        _ => None,
    })
}

/// A statement's source text on one line. It is rebuilt from its tokens, so `#` comments
/// (which the lexer drops) go, while string literals keep their spaces: collapsing the raw
/// text would let a comment swallow the rest of the statement once it is on one line. Tokens
/// that touched keep touching (`deck[B].eq.low`, `100%`); any other gap becomes one space.
pub(crate) fn one_line(text: &str) -> String {
    let Ok(tokens) = tokenize(text) else {
        return text.split_whitespace().collect::<Vec<_>>().join(" ");
    };
    let mut out = String::with_capacity(text.len());
    let mut last_end = None;
    for t in tokens.iter().filter(|t| !matches!(t.kind, TokenKind::Eof)) {
        if last_end.is_some_and(|end| end < t.span.start) {
            out.push(' ');
        }
        out.push_str(&text[t.span.start..t.span.end]);
        last_end = Some(t.span.end);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Literal values

pub(crate) fn number(e: &Expr) -> Option<(f64, Unit)> {
    match e {
        Expr::Number(n, u) => Some((*n, u.clone())),
        Expr::Neg(inner) => number(&inner.node).map(|(n, u)| (-n, u)),
        _ => None,
    }
}

pub(crate) fn prop<'a>(props: &'a [Assign], key: &str) -> Option<&'a Assign> {
    props.iter().find(|a| a.key == key)
}

pub(crate) fn want_string(src: &str, props: &[Assign], key: &str) -> Result<Option<String>, SetError> {
    match prop(props, key) {
        None => Ok(None),
        Some(a) => match &a.value.node {
            Expr::StringLit(s) => Ok(Some(s.clone())),
            Expr::Ident(s) => Ok(Some(s.clone())),
            _ => Err(SetError::at(src, a.span.start, format!("`{key}` must be text in quotes"))),
        },
    }
}

/// A beat count (`32b`, or a plain number), possibly negative.
pub(crate) fn want_beats(src: &str, props: &[Assign], key: &str) -> Result<Option<f64>, SetError> {
    match prop(props, key) {
        None => Ok(None),
        Some(a) => match number(&a.value.node) {
            Some((n, Unit::Beats | Unit::None)) => Ok(Some(n)),
            _ => Err(SetError::at(src, a.span.start, format!("`{key}` must be beats, like `32b`"))),
        },
    }
}

pub(crate) fn want_seconds(src: &str, props: &[Assign], key: &str) -> Result<Option<f64>, SetError> {
    match prop(props, key) {
        None => Ok(None),
        Some(a) => match number(&a.value.node) {
            Some((n, Unit::Seconds | Unit::None)) => Ok(Some(n)),
            _ => Err(SetError::at(src, a.span.start, format!("`{key}` must be seconds, like `1.25s`"))),
        },
    }
}

pub(crate) fn want_number(src: &str, props: &[Assign], key: &str) -> Result<Option<f64>, SetError> {
    match prop(props, key) {
        None => Ok(None),
        Some(a) => match number(&a.value.node) {
            Some((n, _)) => Ok(Some(n)),
            _ => Err(SetError::at(src, a.span.start, format!("`{key}` must be a number"))),
        },
    }
}

pub(crate) fn want_bool(src: &str, props: &[Assign], key: &str) -> Result<Option<bool>, SetError> {
    match prop(props, key) {
        None => Ok(None),
        Some(a) => match &a.value.node {
            Expr::Ident(s) if s == "true" || s == "yes" => Ok(Some(true)),
            Expr::Ident(s) if s == "false" || s == "no" => Ok(Some(false)),
            _ => Err(SetError::at(src, a.span.start, format!("`{key}` must be `true` or `false`"))),
        },
    }
}

/// The source text of a property's value (`riser_style = 1` gives `1`).
pub(crate) fn value_text<'a>(src: &'a str, body: Span, a: &Assign, prefix_len: usize) -> &'a str {
    let start = body.start + a.value.span.start - prefix_len;
    let end = body.start + a.value.span.end - prefix_len;
    &src[start..end]
}

pub(crate) fn string_arg(src: &str, item: &Item, n: usize) -> Result<String, SetError> {
    match item.args.get(n).map(|t| &t.kind) {
        Some(TokenKind::StringLit(s)) => Ok(s.clone()),
        _ => Err(SetError::at(src, item.at, format!("`{}` needs text in quotes here", item.keyword))),
    }
}

pub(crate) fn ident_arg(src: &str, item: &Item, n: usize) -> Result<String, SetError> {
    match item.args.get(n).map(|t| &t.kind) {
        Some(TokenKind::Ident(s)) => Ok(s.clone()),
        _ => Err(SetError::at(src, item.at, format!("`{}` needs a name here", item.keyword))),
    }
}

// ---------------------------------------------------------------------------------------------
// Writing

/// `32b`, `-4b`, `564.48b`.
pub fn fmt_beats(beats: f64) -> String {
    mix_dsl::song_edit::fmt_signed_beats(beats)
}

pub(crate) fn quote(s: &str) -> String {
    mix_dsl::lexer::quote_str(s)
}

// ---------------------------------------------------------------------------------------------
// Effect statements

/// Parses one effect statement into [`EffectStmt`].
#[cfg(test)]
pub(crate) fn parse_effect(stmt: &str) -> Result<EffectStmt, SetError> {
    mix_dsl::parse_effect_stmt(stmt).map_err(|e| SetError::Invalid(format!("effect `{stmt}`: {e}")))
}

/// The effect statements of a v1 `play` statement, parsed as typed [`EffectStmt`].
pub(crate) fn play_effects(play_text: &str) -> Result<Vec<EffectStmt>, SetError> {
    let wrapped = format!("timeline {{\n{play_text}\n}}");
    let script = parse_script(&wrapped).map_err(|e| SetError::Invalid(format!("song block: {e}")))?;
    let play = first_play(&script).ok_or_else(|| SetError::Invalid("not a `play` block".into()))?;
    play.effects
        .iter()
        .map(|e| {
            timeline_stmt_to_effect(&e.node, &wrapped).map_err(|err| SetError::Invalid(format!("song block: {err}")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effect_range(stmt: &str) -> Result<Option<(f64, f64)>, SetError> {
        Ok(parse_effect(stmt)?.time_range())
    }

    fn shift_effect(stmt: &str, offset: f64) -> Result<String, SetError> {
        Ok(parse_effect(stmt)?.shift(offset).to_string())
    }

    fn map_effect_times(stmt: &str, f: impl Fn(f64) -> f64) -> Result<String, SetError> {
        Ok(parse_effect(stmt)?.map_times(&f).to_string())
    }

    fn aim_effect_at_deck(stmt: &str, deck: &str) -> Result<String, SetError> {
        Ok(parse_effect(stmt)?.aim_at_deck(deck).to_string())
    }

    #[test]
    fn effects_shift_in_time_and_aim_at_a_deck() {
        let ramp = "ramp eq.low from 100% at 15b to 0% at bar 5.2 curve s_curve";
        assert_eq!(effect_range(ramp).unwrap(), Some((15.0, 17.0)));
        assert_eq!(shift_effect(ramp, 100.0).unwrap(), "ramp eq.low from 100% at 115b to 0% at 117b curve s_curve");
        assert_eq!(
            aim_effect_at_deck(ramp, "B").unwrap(),
            "ramp deck[B].eq.low from 100% at 15b to 0% at 17b curve s_curve"
        );
        assert_eq!(aim_effect_at_deck("set fader = 0% at 0b", "A").unwrap(), "set deck[A].fader = 0% at 0b");
        assert_eq!(aim_effect_at_deck("set deck[C].fader = 0% at 0b", "A").unwrap(), "set deck[C].fader = 0% at 0b");
        assert_eq!(aim_effect_at_deck("use preset warm at 4b", "B").unwrap(), "use preset warm on deck B at 4b");
        assert!(shift_effect("set fader = 0% at 2s", 1.0).is_err());
        // v1 song blocks write early times as `-Nb`: they count from the same zero.
        let early = "ramp lpf.mix from 70% at -0.0625b to 0% at 63.9375b";
        assert_eq!(effect_range(early).unwrap(), Some((-0.0625, 63.9375)));
        assert_eq!(shift_effect(early, 8.0).unwrap(), "ramp lpf.mix from 70% at 7.9375b to 0% at 71.9375b");
        let play = "play x on deck A at 0b {\n  cue_in = 0b\n  ramp fader\n    from 0% at 0b to 100% at 8b\n  set eq.low = 0% at 4b\n}";
        let got: Vec<String> = play_effects(play).unwrap().into_iter().map(|e| e.to_string()).collect();
        assert_eq!(got, vec!["ramp fader from 0% at 0b to 100% at 8b", "set eq.low = 0% at 4b"]);
    }

    #[test]
    fn a_comment_inside_a_multi_line_effect_is_dropped_not_swallowing_the_rest() {
        let play = "play x on deck A at 0b {\n  ramp fader # fade A out\n    from 100% at 8b to 0% at 16b\n  set deck[B].eq.low = 50% at 4b # half\n}";
        let got: Vec<String> = play_effects(play).unwrap().into_iter().map(|e| e.to_string()).collect();
        assert_eq!(got, vec!["ramp fader from 100% at 8b to 0% at 16b", "set deck[B].eq.low = 50% at 4b"]);
        // A `#` inside quotes is text, not a comment, and the text keeps its spaces.
        assert_eq!(one_line("use preset \"a  # b\"\n  at 4b # why"), "use preset \"a  # b\" at 4b");
    }

    #[test]
    fn relative_times_inside_an_at_block_count_from_the_block() {
        // `+4b` inside `at 4b { }` is at 8: it moves with the block, not on its own.
        let at = "at 4b { set fader = 0% at +4b }";
        assert_eq!(effect_range(at).unwrap(), Some((8.0, 8.0)));
        let shifted = shift_effect(at, 64.0).unwrap();
        assert_eq!(shifted, "at 68b { set fader = 0% at +4b }");
        assert_eq!(effect_range(&shifted).unwrap(), Some((72.0, 72.0)));
        // Stretched to twice the length, the distance from the block doubles too.
        assert_eq!(map_effect_times(at, |b| b * 2.0).unwrap(), "at 8b { set fader = 0% at +8b }");
        assert_eq!(map_effect_times(at, |b| b - 12.0).unwrap(), "at -8b { set fader = 0% at +4b }");
        assert_eq!(aim_effect_at_deck(at, "B").unwrap(), "at 4b { set deck[B].fader = 0% at +4b }");
        // Plain beats inside the block still count from the lane's zero.
        assert_eq!(effect_range("at 12b { set fader = 0% at 2b }").unwrap(), Some((2.0, 2.0)));
        assert_eq!(effect_range("at 12b { ramp fader from 0% at +0b to 100% at +8b }").unwrap(), Some((12.0, 20.0)));
        // Outside any `at` block, `+Nb` counts from the lane's zero and is written as plain beats.
        assert_eq!(shift_effect("set fader = 0% at +4b", 64.0).unwrap(), "set fader = 0% at 68b");
    }

    #[test]
    fn items_split_by_line_with_bodies() {
        let src = "song \"a.flac\" {\n  uid = 1\n}\nthen \"tr_1\"\nthen auto\nsong \"b.flac\"\n";
        let items = items(src).unwrap();
        let kinds: Vec<(&str, usize, bool)> =
            items.iter().map(|i| (i.keyword.as_str(), i.args.len(), i.body.is_some())).collect();
        assert_eq!(kinds, vec![("song", 1, true), ("then", 1, false), ("then", 1, false), ("song", 1, false)]);
        let props = assigns(src, items[0].body.unwrap()).unwrap();
        assert_eq!(props[0].key, "uid");
    }
}
