//! Reading and writing v2 files with the v1 DSL's lexer and parser.
//!
//! A v2 file is a list of top-level items, one per line: a keyword, arguments on the same
//! line, and an optional `{ ... }` body. Bodies are parsed by the v1 parser by wrapping them
//! in a v1 construct (`set { }` for plain properties, a `play` block for properties plus
//! effect statements), so effects are written exactly as in a `.mix` file.

use mix_dsl::ast::{Assign, Expr, MixScript, PlayStmt, TimeExpr, TimelineStmt, TopItem, Unit};
use mix_dsl::lexer::{Span, Token, TokenKind, tokenize};
use mix_dsl::parse_script;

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

/// The properties and effect statements (as single-line text) of a lane-like body.
pub(crate) fn props_and_effects(src: &str, body: Span) -> Result<(Vec<Assign>, Vec<String>), SetError> {
    const PREFIX: &str = LANE_PREFIX;
    let (script, wrapped) = parse_wrapped(src, body, PREFIX, "\n} }")?;
    let play = first_play(&script).ok_or_else(|| SetError::at(src, body.start, "expected a block".into()))?;
    let effects = play.effects.iter().map(|e| one_line(&wrapped[e.span.start..e.span.end])).collect();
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

/// Wraps one effect statement in a `play` block and parses it.
fn parse_effect(stmt: &str) -> Result<(MixScript, String, usize), SetError> {
    const PREFIX: &str = "timeline { play __fx on deck A at 0b { ";
    let wrapped = format!("{PREFIX}{stmt} }} }}");
    let script = parse_script(&wrapped).map_err(|e| SetError::Invalid(format!("effect `{stmt}`: {e}")))?;
    Ok((script, wrapped, PREFIX.len()))
}

/// One time in an effect statement.
#[derive(Debug, Clone, Copy)]
struct EffectTime {
    /// Where it is written in the statement (a leading `+` included).
    span: Span,
    /// When it is, in beats from the lane's zero.
    beats: f64,
    /// For a `+Nb`/`-Nb` inside an `at X { ... }` block, when `X` is (from the lane's zero):
    /// such a time counts from `X`, not from the lane's zero.
    anchor: Option<f64>,
    /// Whether something happens then. An `at` block's own time only places its body.
    point: bool,
}

/// The times in an effect statement. Inside a lane, plain beats, `bar X.Y` and `+Nb`/`-Nb`
/// all count from the lane's zero (`t = 0`), as inside a v1 song block; only inside an
/// `at X { ... }` block do `+Nb`/`-Nb` count from `X` instead.
fn effect_times(stmt: &str) -> Result<Vec<EffectTime>, SetError> {
    let (script, _, prefix) = parse_effect(stmt)?;
    let play = first_play(&script).ok_or_else(|| SetError::Invalid(format!("effect `{stmt}`")))?;
    let mut out = Vec::new();
    for e in &play.effects {
        collect_times(stmt, &e.node, prefix, None, &mut out)?;
    }
    out.sort_by_key(|t| t.span.start);
    Ok(out)
}

/// Collects the times of `node` into `out`. `anchor` is the enclosing `at` block's time, if
/// any. An `at` block's body is collected with the block's time as its anchor, so a relative
/// time there is read (and later rewritten) as relative to the block, which moves with it.
fn collect_times(
    stmt: &str,
    node: &TimelineStmt,
    prefix: usize,
    anchor: Option<f64>,
    out: &mut Vec<EffectTime>,
) -> Result<(), SetError> {
    let mut push = |t: &mix_dsl::ast::Spanned<TimeExpr>, point: bool| -> Result<f64, SetError> {
        let beats = |e: &mix_dsl::ast::Spanned<Expr>| match number(&e.node) {
            Some((n, Unit::Beats | Unit::None)) => Ok(n),
            _ => Err(SetError::Invalid(format!("effect `{stmt}`: write times as plain beats, like `16b`"))),
        };
        let mut span = Span { start: t.span.start - prefix, end: t.span.end - prefix };
        let (beats, anchor) = match &t.node {
            TimeExpr::BarBeat(bar, beat) => ((bar - 1.0) * 4.0 + (beat - 1.0), None),
            TimeExpr::AbsoluteBeats(e) => (beats(e)?, None),
            TimeExpr::RelativeBeats(e) => {
                // The parser leaves a leading `+` out of the span: take it in, so the time can
                // be rewritten whole (as plain beats, or with its sign).
                let before = stmt[..span.start].trim_end();
                if before.ends_with('+') {
                    span.start = before.len() - 1;
                }
                (anchor.unwrap_or(0.0) + beats(e)?, anchor)
            }
            TimeExpr::Seconds(_) => {
                return Err(SetError::Invalid(format!("effect `{stmt}`: times must be in beats, not seconds")));
            }
        };
        out.push(EffectTime { span, beats, anchor, point });
        Ok(beats)
    };
    match node {
        TimelineStmt::SetParam(sp) => {
            if let Some(t) = &sp.at {
                push(t, true)?;
            }
        }
        TimelineStmt::Ramp(r) => {
            push(&r.from_at, true)?;
            for leg in &r.legs {
                push(&leg.to_at, true)?;
            }
        }
        TimelineStmt::UsePreset(u) => {
            if let Some(t) = &u.at {
                push(t, true)?;
            }
        }
        TimelineStmt::At(block) => {
            let at = push(&block.at, false)?;
            for s in &block.body {
                collect_times(stmt, &s.node, prefix, Some(at), out)?;
            }
        }
        TimelineStmt::Play(_) | TimelineStmt::ApplyTemplate(_) => {
            return Err(SetError::Invalid(format!("`{stmt}` is not an effect")));
        }
    }
    Ok(())
}

/// The earliest and latest time anything happens in an effect statement (from the lane's
/// zero; an `at` block's own time is not one).
pub(crate) fn effect_range(stmt: &str) -> Result<Option<(f64, f64)>, SetError> {
    let times: Vec<f64> = effect_times(stmt)?.into_iter().filter(|t| t.point).map(|t| t.beats).collect();
    let lo = times.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = times.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    Ok(times.first().map(|_| (lo, hi)))
}

/// The statement with every time moved by `offset` beats and written as plain beats.
pub(crate) fn shift_effect(stmt: &str, offset: f64) -> Result<String, SetError> {
    map_effect_times(stmt, |b| b + offset)
}

/// The statement with every time `b` (from the lane's zero) replaced by `f(b)`, written as
/// plain beats. A relative time inside an `at` block stays relative: it becomes the distance
/// from the block's new time, `f(b) - f(anchor)`.
pub(crate) fn map_effect_times(stmt: &str, f: impl Fn(f64) -> f64) -> Result<String, SetError> {
    let mut out = stmt.to_string();
    for t in effect_times(stmt)?.into_iter().rev() {
        let text = match t.anchor {
            None => fmt_beats(f(t.beats)),
            Some(anchor) => {
                let d = fmt_beats(f(t.beats) - f(anchor));
                if d.starts_with('-') { d } else { format!("+{d}") }
            }
        };
        out.replace_range(t.span.start..t.span.end, &text);
    }
    Ok(out)
}

/// The statement aimed at `deck` (`ramp eq.low ...` becomes `ramp deck[B].eq.low ...`;
/// `use preset p at ...` becomes `use preset p on deck B at ...`). Statements that already
/// name a deck, a bus, the crossfader or the tempo are left alone.
/// The effect statements of a v1 `play` statement, one line each.
pub(crate) fn play_effects(play_text: &str) -> Result<Vec<String>, SetError> {
    let wrapped = format!("timeline {{\n{play_text}\n}}");
    let script = parse_script(&wrapped).map_err(|e| SetError::Invalid(format!("song block: {e}")))?;
    let play = first_play(&script).ok_or_else(|| SetError::Invalid("not a `play` block".into()))?;
    Ok(play.effects.iter().map(|e| one_line(&wrapped[e.span.start..e.span.end])).collect())
}

pub(crate) fn aim_effect_at_deck(stmt: &str, deck: &str) -> Result<String, SetError> {
    let tokens = tokenize(stmt).map_err(|e| SetError::Invalid(format!("effect `{stmt}`: {e}")))?;
    let word = |i: usize| match tokens.get(i).map(|t| &t.kind) {
        Some(TokenKind::Ident(s)) => Some(s.as_str()),
        _ => None,
    };
    match word(0) {
        // An `at` block: each statement in its body is aimed.
        Some("at") => {
            let (script, _, prefix) = parse_effect(stmt)?;
            let Some(TimelineStmt::At(block)) = first_play(&script).and_then(|p| p.effects.first()).map(|e| &e.node)
            else {
                return Err(SetError::Invalid(format!("effect `{stmt}`")));
            };
            let mut out = stmt.to_string();
            for s in block.body.iter().rev() {
                let (start, end) = (s.span.start - prefix, s.span.end - prefix);
                out.replace_range(start..end, &aim_effect_at_deck(&stmt[start..end], deck)?);
            }
            Ok(out)
        }
        Some("set" | "ramp" | "point") => match (word(1), tokens.get(1)) {
            (Some("deck" | "bus" | "crossfader" | "tempo"), _) => Ok(stmt.to_string()),
            (Some(_), Some(t)) => {
                let mut out = stmt.to_string();
                out.insert_str(t.span.start, &format!("deck[{deck}]."));
                Ok(out)
            }
            _ => Err(SetError::Invalid(format!("effect `{stmt}` names no parameter"))),
        },
        Some("use") if word(1) == Some("preset") && word(3) != Some("on") => match tokens.get(2) {
            Some(t) => {
                let mut out = stmt.to_string();
                out.insert_str(t.span.end, &format!(" on deck {deck}"));
                Ok(out)
            }
            None => Err(SetError::Invalid(format!("effect `{stmt}` names no preset"))),
        },
        _ => Ok(stmt.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_shift_in_time_and_aim_at_a_deck() {
        let ramp = "ramp eq.low from 100% at 15b to 0% at bar 5.2 curve s_curve";
        assert_eq!(effect_range(ramp).unwrap(), Some((15.0, 17.0)));
        assert_eq!(shift_effect(ramp, 100.0).unwrap(), "ramp eq.low from 100% at 115b to 0% at 117b curve s_curve");
        assert_eq!(
            aim_effect_at_deck(ramp, "B").unwrap(),
            "ramp deck[B].eq.low from 100% at 15b to 0% at bar 5.2 curve s_curve"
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
        assert_eq!(
            play_effects(play).unwrap(),
            vec!["ramp fader from 0% at 0b to 100% at 8b", "set eq.low = 0% at 4b"]
        );
    }

    #[test]
    fn a_comment_inside_a_multi_line_effect_is_dropped_not_swallowing_the_rest() {
        let play = "play x on deck A at 0b {\n  ramp fader # fade A out\n    from 100% at 8b to 0% at 16b\n  set deck[B].eq.low = 50% at 4b # half\n}";
        assert_eq!(
            play_effects(play).unwrap(),
            vec!["ramp fader from 100% at 8b to 0% at 16b", "set deck[B].eq.low = 50% at 4b"]
        );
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
