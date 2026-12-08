//! Parses single effect statements from DSL text into typed [`mix_types::EffectStmt`].

use mix_types::{BeatTime, EffectRampLeg, EffectStmt};

use crate::ast::{Expr, ExprOrIdent, TargetExpr, TimeExpr, TimelineStmt, TopItem, Unit};
use crate::error::DslError;
use crate::lexer::{TokenKind, tokenize};
use crate::parse_script;

/// Parses one effect statement (as written inside a `play` or transition lane block) into [`EffectStmt`].
pub fn parse_effect_stmt(stmt: &str) -> Result<EffectStmt, DslError> {
    const PREFIX: &str = "timeline { play __fx on deck A at 0b { ";
    let wrapped = format!("{PREFIX}{stmt} }} }}");
    let script = parse_script(&wrapped)?;
    let play = script
        .items
        .iter()
        .find_map(|item| match &item.node {
            TopItem::Timeline(stmts) => stmts.iter().find_map(|s| match &s.node {
                TimelineStmt::Play(p) => Some(p),
                _ => None,
            }),
            _ => None,
        })
        .ok_or_else(|| DslError::Parse { start: 0, end: stmt.len(), msg: format!("invalid effect `{stmt}`") })?;

    match play.effects.as_slice() {
        [single] => timeline_stmt_to_effect(&single.node, &wrapped),
        [] => Err(DslError::Parse { start: 0, end: 0, msg: "empty effect statement".into() }),
        [_, second, ..] => Err(DslError::Parse {
            start: second.span.start.saturating_sub(PREFIX.len()),
            end: second.span.end.saturating_sub(PREFIX.len()),
            msg: "expected a single effect statement".into(),
        }),
    }
}

/// Converts a parsed [`TimelineStmt`] (from `src`) into [`EffectStmt`].
pub fn timeline_stmt_to_effect(stmt: &TimelineStmt, src: &str) -> Result<EffectStmt, DslError> {
    match stmt {
        TimelineStmt::SetParam(sp) => Ok(EffectStmt::Set {
            param: target_to_string(&sp.target),
            value: one_line(&src[sp.value.span.start..sp.value.span.end]),
            at: sp.at.as_ref().map(|t| time_expr_to_beat(&t.node, t.span)).transpose()?,
            isolated: sp.isolated,
        }),
        TimelineStmt::Ramp(r) => {
            let mut legs = Vec::with_capacity(r.legs.len());
            for leg in &r.legs {
                legs.push(EffectRampLeg {
                    to_val: one_line(&src[leg.to_val.span.start..leg.to_val.span.end]),
                    to_at: time_expr_to_beat(&leg.to_at.node, leg.to_at.span)?,
                    curve: leg.curve.as_ref().map(|c| one_line(&src[c.span.start..c.span.end])),
                });
            }
            Ok(EffectStmt::Ramp {
                param: target_to_string(&r.target),
                from_val: one_line(&src[r.from_val.span.start..r.from_val.span.end]),
                from_at: time_expr_to_beat(&r.from_at.node, r.from_at.span)?,
                legs,
            })
        }
        TimelineStmt::UsePreset(u) => Ok(EffectStmt::UsePreset {
            name: u.preset_name.clone(),
            deck: u.deck.clone(),
            at: u.at.as_ref().map(|t| time_expr_to_beat(&t.node, t.span)).transpose()?,
        }),
        TimelineStmt::At(block) => {
            let at = time_expr_to_beat(&block.at.node, block.at.span)?;
            let mut body = Vec::with_capacity(block.body.len());
            for s in &block.body {
                body.push(timeline_stmt_to_effect(&s.node, src)?);
            }
            Ok(EffectStmt::AtBlock { at, body })
        }
        TimelineStmt::Play(_) | TimelineStmt::ApplyTemplate(_) => Err(DslError::Compile {
            start: 0,
            end: 0,
            msg: "expected an effect statement, not a play or template call".into(),
        }),
    }
}

fn target_to_string(target: &TargetExpr) -> String {
    match target {
        TargetExpr::Tempo => "tempo".to_string(),
        TargetExpr::Crossfader => "crossfader".to_string(),
        TargetExpr::DeckField { deck: ExprOrIdent::Ident(d), path } => format!("deck[{d}].{}", path.join(".")),
        TargetExpr::BusField { bus: ExprOrIdent::Ident(b), path } => format!("bus[{b}].{}", path.join(".")),
        TargetExpr::SongField { path } => path.join("."),
    }
}

fn expr_beats(expr: &Expr) -> Option<f64> {
    match expr {
        Expr::Number(n, Unit::Beats | Unit::None) => Some(*n),
        Expr::Neg(inner) => expr_beats(&inner.node).map(|n| -n),
        _ => None,
    }
}

fn time_expr_to_beat(t: &TimeExpr, span: crate::lexer::Span) -> Result<BeatTime, DslError> {
    match t {
        TimeExpr::BarBeat(bar, beat) => Ok(BeatTime::abs((bar - 1.0) * 4.0 + (beat - 1.0))),
        TimeExpr::AbsoluteBeats(e) => expr_beats(&e.node).map(BeatTime::abs).ok_or_else(|| DslError::Compile {
            start: span.start,
            end: span.end,
            msg: "write times as plain beats, like `16b`".into(),
        }),
        TimeExpr::RelativeBeats(e) => expr_beats(&e.node).map(BeatTime::rel).ok_or_else(|| DslError::Compile {
            start: span.start,
            end: span.end,
            msg: "write times as plain beats, like `16b`".into(),
        }),
        TimeExpr::Seconds(_) => Err(DslError::Compile {
            start: span.start,
            end: span.end,
            msg: "times in transition effects must be in beats, not seconds".into(),
        }),
    }
}

/// Collapses multi-line DSL source to a single line, dropping `#` comments and preserving strings.
pub fn one_line(raw: &str) -> String {
    let Ok(tokens) = tokenize(raw) else {
        return raw.split_whitespace().collect::<Vec<_>>().join(" ");
    };
    let mut out = String::with_capacity(raw.len());
    let mut prev_end = None;
    for tok in tokens {
        if matches!(tok.kind, TokenKind::Eof) {
            break;
        }
        if let Some(end) = prev_end
            && tok.span.start > end
        {
            out.push(' ');
        }
        out.push_str(&raw[tok.span.start..tok.span.end]);
        prev_end = Some(tok.span.end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_effects_round_trip() {
        for s in [
            "set eq.low = 0% at 0b",
            "point fader = 50% at 4b",
            "ramp fader from 100% at 8b to 0% at 16b curve s_curve",
            "ramp eq.low from 0% at 0b to 0% at 4b to 100% at 8b curve s_curve(2.4)",
            "use preset drop_eq on deck B at 4b",
            "at 4b { set fader = 0% at +4b }",
        ] {
            let parsed = parse_effect_stmt(s).unwrap_or_else(|e| panic!("{s}: {e}"));
            assert_eq!(parsed.to_string(), s);
        }
        assert!(parse_effect_stmt("set fader = 0% at 2s").is_err());
    }
}
