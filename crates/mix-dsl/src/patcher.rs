use mix_types::{AstOrigin, CompiledMix};
use serde::{Deserialize, Serialize};

use crate::error::DslError;

/// Bidirectional GUI -> DSL patch operations that preserve formatting and comments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum AstPatch {
    /// Replaces an arbitrary AST span (e.g. a keyframe value+time or a template argument).
    ReplaceSpan { byte_start: usize, byte_end: usize, replacement: String },
    /// Updates a keyframe's `AstOrigin` span (either raw DSL `replacement` or structured `value` + mix `beat`).
    UpdateKeyframe {
        origin: AstOrigin,
        #[serde(default)]
        replacement: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beat: Option<f64>,
    },
    /// Deletes a single keyframe (one point from a 3+ point `ramp`, or the owning statement).
    DeleteKeyframe { origin: AstOrigin },
    /// Inserts an intermediate point inside a `ramp` after `after_node_id`.
    InsertRampPoint {
        stmt_id: u64,
        after_node_id: u64,
        #[serde(default)]
        replacement: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beat: Option<f64>,
    },
    /// Connects two adjacent keyframes (`left` earlier in time than `right`) while preserving
    /// their positions.
    ConnectKeyframes { left: AstOrigin, right: AstOrigin },
    /// Updates the curve shape on a connected segment (`left` -> `right`).
    SetSegmentCurve { left: AstOrigin, right: AstOrigin, curve: Option<String> },
    /// Connects an existing isolated point / ramp endpoint `anchor` to a newly clicked point.
    ExtendFromPoint {
        anchor: AstOrigin,
        #[serde(default)]
        replacement: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beat: Option<f64>,
        beat_is_after: bool,
    },
    /// Deletes timeline statements by id, at any depth (song effects, `at` blocks, template
    /// calls). `at` blocks left empty go too.
    DeleteStatements { ids: Vec<u64> },
    /// Expands an `apply template(...)` call into explicit statements in place.
    UnrollTemplate { call_id: u64 },
    /// Makes a song's pitch keyshift jump between its points (`curve step`) or glide.
    SetSongKeyshiftMotion { song: u64, jump: bool },
    /// Shifts a whole song by `semitones`, replacing its keyshift (`0` removes it).
    SetSongKeyshift { song: u64, semitones: f64 },
}

fn resolve_keyframe_text(
    src: &str,
    mix: Option<&CompiledMix>,
    stmt_id: u64,
    song_hint: Option<u64>,
    replacement: &str,
    value: Option<&str>,
    beat: Option<f64>,
) -> Result<String, DslError> {
    if let (Some(val), Some(mix_beat)) = (value, beat) {
        return crate::song_edit::format_keyframe_text(src, mix, stmt_id, song_hint, val, mix_beat);
    }
    if replacement.trim().is_empty() {
        return Err(DslError::Patch("patch replacement cannot be empty".into()));
    }
    Ok(replacement.to_string())
}

/// Applies an `AstPatch` to the `.mix` source text, using `mix` when formatting song-relative coordinates.
pub fn apply_patch(src: &str, patch: &AstPatch) -> Result<String, DslError> {
    apply_patch_with_mix(src, None, patch)
}

/// Applies an `AstPatch` to `src`, resolving any structured `{ value, beat }` against `mix`.
pub fn apply_patch_with_mix(src: &str, mix: Option<&CompiledMix>, patch: &AstPatch) -> Result<String, DslError> {
    match patch {
        AstPatch::UnrollTemplate { call_id } => return unroll_template_in_source(src, *call_id),
        AstPatch::DeleteStatements { ids } => return crate::song_edit::delete_statements(src, ids),
        AstPatch::DeleteKeyframe { origin } if origin.template_call_id.is_none() && origin.stmt_id != 0 => {
            return crate::song_edit::delete_keyframe(src, origin);
        }
        AstPatch::InsertRampPoint { stmt_id, after_node_id, replacement, value, beat } => {
            let text = resolve_keyframe_text(src, mix, *stmt_id, None, replacement, value.as_deref(), *beat)?;
            return crate::song_edit::insert_ramp_point(src, *stmt_id, *after_node_id, &text);
        }
        AstPatch::ConnectKeyframes { left, right } => {
            return crate::song_edit::connect_keyframes(src, left, right);
        }
        AstPatch::SetSegmentCurve { left, right, curve } => {
            return crate::song_edit::set_segment_curve(src, left, right, curve.as_deref());
        }
        AstPatch::SetSongKeyshiftMotion { song, jump } => {
            let mix =
                mix.ok_or_else(|| DslError::Patch("the mix must compile before changing keyshift motion".into()))?;
            return crate::song_edit::set_song_keyshift_motion(src, mix, *song, *jump);
        }
        AstPatch::SetSongKeyshift { song, semitones } => {
            let mix = mix.ok_or_else(|| DslError::Patch("the mix must compile before shifting a song".into()))?;
            return crate::song_edit::set_song_keyshift(src, mix, *song, *semitones);
        }
        AstPatch::ExtendFromPoint { anchor, replacement, value, beat, beat_is_after } => {
            let text =
                resolve_keyframe_text(src, mix, anchor.stmt_id, anchor.song, replacement, value.as_deref(), *beat)?;
            return crate::song_edit::extend_from_point(src, anchor, &text, *beat_is_after);
        }
        _ => {}
    }

    let formatted_update;
    let (start, end, replacement) = match patch {
        AstPatch::UnrollTemplate { .. }
        | AstPatch::DeleteStatements { .. }
        | AstPatch::InsertRampPoint { .. }
        | AstPatch::ConnectKeyframes { .. }
        | AstPatch::SetSegmentCurve { .. }
        | AstPatch::SetSongKeyshiftMotion { .. }
        | AstPatch::SetSongKeyshift { .. }
        | AstPatch::ExtendFromPoint { .. } => unreachable!(),
        AstPatch::ReplaceSpan { byte_start, byte_end, replacement } => (*byte_start, *byte_end, replacement.as_str()),
        AstPatch::UpdateKeyframe { origin, replacement, value, beat } => {
            if origin.template_call_id.is_some() {
                return Err(DslError::Patch(
                    "cannot directly patch keyframe inside an unexpanded template; unroll template first".into(),
                ));
            }
            formatted_update =
                resolve_keyframe_text(src, mix, origin.stmt_id, origin.song, replacement, value.as_deref(), *beat)?;
            (origin.byte_start, origin.byte_end, formatted_update.as_str())
        }
        AstPatch::DeleteKeyframe { origin } => {
            if origin.template_call_id.is_some() {
                return Err(DslError::Patch(
                    "cannot directly delete keyframe inside an unexpanded template; unroll template first".into(),
                ));
            }
            if origin.byte_start > src.len() {
                return Err(DslError::Patch("delete origin out of bounds".into()));
            }
            let line_start = src[..origin.byte_start].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let line_end = src[origin.byte_start..].find('\n').map(|i| origin.byte_start + i + 1).unwrap_or(src.len());
            (line_start, line_end, "")
        }
    };

    if start > end || end > src.len() {
        return Err(DslError::Patch(format!("patch span {start}..{end} out of bounds (len {})", src.len())));
    }
    if !src.is_char_boundary(start) || !src.is_char_boundary(end) {
        return Err(DslError::Patch("patch span is not on UTF-8 char boundary".into()));
    }

    let mut out = String::with_capacity(src.len() - (end - start) + replacement.len());
    out.push_str(&src[..start]);
    out.push_str(replacement);
    out.push_str(&src[end..]);
    Ok(out)
}

fn unroll_template_in_source(src: &str, call_id: u64) -> Result<String, DslError> {
    use crate::ast::{Expr, TimelineStmt, TopItem};
    use crate::parser::parse_script;
    use std::collections::HashMap;

    let ast = parse_script(src)?;
    let mut templates = HashMap::new();
    let mut target_call = None;

    fn find_call(
        stmts: &[crate::ast::Spanned<TimelineStmt>],
        call_id: u64,
    ) -> Option<(crate::lexer::Span, &crate::ast::ApplyTemplateStmt)> {
        for s in stmts {
            if s.id == call_id
                && let TimelineStmt::ApplyTemplate(app) = &s.node
            {
                return Some((s.span, app));
            }
            if let TimelineStmt::At(at_blk) = &s.node
                && let Some(found) = find_call(&at_blk.body, call_id)
            {
                return Some(found);
            }
        }
        None
    }

    for item in &ast.items {
        match &item.node {
            TopItem::Template(t) => {
                templates.insert(t.name.clone(), t);
            }
            TopItem::Timeline(stmts) => {
                if let Some(found) = find_call(stmts, call_id) {
                    target_call = Some(found);
                }
            }
            _ => {}
        }
    }

    let (call_span, app) =
        target_call.ok_or_else(|| DslError::Patch(format!("template call id {call_id} not found")))?;
    let tpl = templates
        .get(&app.template_name)
        .ok_or_else(|| DslError::Patch(format!("template '{}' not found", app.template_name)))?;

    // Each value is pasted in place of its name, so one with operators is parenthesized: `bars*2b`
    // with `bars = 4 + 4` must read `(4 + 4)*2b`, not `4 + 4*2b`.
    let value_text = |value: &crate::ast::Spanned<Expr>, text: String| match value.node {
        Expr::Binary(..) | Expr::Neg(_) => format!("({text})"),
        _ => text,
    };
    let mut subs: HashMap<String, String> = HashMap::new();
    for arg in &app.args {
        subs.insert(
            arg.name.clone(),
            value_text(&arg.value, src[arg.value.span.start..arg.value.span.end].to_string()),
        );
    }
    // A default is read in the template's own scope, so it may name parameters given before it.
    for p in &tpl.params {
        if let Some(def) = &p.default
            && !subs.contains_key(&p.name)
        {
            let text = substitute_identifiers(&src[def.span.start..def.span.end], &subs);
            subs.insert(p.name.clone(), value_text(def, text));
        }
    }

    // Preserve indentation of the `apply ...` line
    let line_start = src[..call_span.start].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let indent: String = src[line_start..call_span.start].chars().take_while(|c| c.is_whitespace()).collect();

    let mut expanded_lines = Vec::new();
    for (idx, stmt) in tpl.body.iter().enumerate() {
        let raw_line = &src[stmt.span.start..stmt.span.end];
        let substituted = substitute_identifiers(raw_line, &subs);
        if idx == 0 {
            expanded_lines.push(substituted);
        } else {
            expanded_lines.push(format!("{indent}{substituted}"));
        }
    }

    let replacement = expanded_lines.join("\n");
    let mut out = String::with_capacity(src.len() + replacement.len());
    out.push_str(&src[..call_span.start]);
    out.push_str(&replacement);
    out.push_str(&src[call_span.end..]);
    Ok(out)
}

fn substitute_identifiers(text: &str, subs: &std::collections::HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut prev_word = String::new();
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &text[start..i];
            // A word right after a number is its unit (`0.5b`, `10s`), never a parameter.
            let is_unit = start > 0 && (bytes[start - 1].is_ascii_digit() || bytes[start - 1] == b'.');
            if is_unit {
                out.push_str(word);
                prev_word = word.to_string();
                continue;
            }
            // Never replace DSL keywords (e.g. `curve` in `curve curve`, `set`, `deck`, `at`, `from`, `to`)
            let is_kw = matches!(word, "ramp" | "from" | "at" | "to" | "set" | "deck" | "bus")
                || (word == "curve" && prev_word != "curve");
            if !is_kw && let Some(val) = subs.get(word) {
                out.push_str(val);
                prev_word = word.to_string();
                continue;
            }
            out.push_str(word);
            prev_word = word.to_string();
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use mix_types::ParamTarget;

    use super::*;
    use crate::compiler::compile_script;
    use crate::parser::parse_script;

    #[test]
    fn patches_keyframe_in_place_preserving_comments() {
        let src = "# Keep this comment!\ntimeline {\n  ramp deck[A].fader from 50% at 0b to 100% at 8b\n}\n";
        let ast = parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();

        let fader_track =
            mix.automations.iter().find(|a| a.target == ParamTarget::DeckFader { deck: "A".into() }).unwrap();
        let kf0_origin = fader_track.keyframes[0].origin.clone().unwrap();

        let patched = apply_patch(
            src,
            &AstPatch::UpdateKeyframe { origin: kf0_origin, replacement: "75% at 2b".into(), value: None, beat: None },
        )
        .unwrap();

        assert!(patched.starts_with("# Keep this comment!"));
        assert!(patched.contains("from 75% at 2b to 100% at 8b"));

        let re_ast = parse_script(&patched).unwrap();
        let re_mix = compile_script(&re_ast, &HashMap::new()).unwrap();
        let re_fader =
            re_mix.automations.iter().find(|a| a.target == ParamTarget::DeckFader { deck: "A".into() }).unwrap();
        assert!((re_fader.keyframes[0].value - 0.75).abs() < 1e-9);
    }

    #[test]
    fn patches_set_param_keyframe_in_place_cleanly() {
        let src = "timeline {\n  set deck[A].fader = 50% at 4.00b\n}\n";
        let ast = parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();
        let track = &mix.automations[0];
        let origin = track.keyframes[0].origin.clone().unwrap();

        let patched = apply_patch(
            src,
            &AstPatch::UpdateKeyframe {
                origin: origin.clone(),
                replacement: "80% at 6.00b".into(),
                value: None,
                beat: None,
            },
        )
        .unwrap();
        assert_eq!(patched, "timeline {\n  set deck[A].fader = 80% at 6.00b\n}\n");
        let re_ast = parse_script(&patched).unwrap();
        let re_mix = compile_script(&re_ast, &HashMap::new()).unwrap();
        assert!((re_mix.automations[0].keyframes[0].value - 0.80).abs() < 1e-9);

        let deleted = apply_patch(&patched, &AstPatch::DeleteKeyframe { origin }).unwrap();
        assert_eq!(deleted, "timeline {\n}\n");
    }

    #[test]
    fn unrolls_template_call_into_editable_ramps() {
        let src = r#"
template swap(from_deck, to_deck, bars = 16, curve = s_curve) {
  ramp deck[to_deck].fader from 0% at +0b to 100% at +bars*0.5b curve curve
  ramp deck[from_deck].fader from 100% at +bars*0.5b to 0% at +bars*1b curve curve
}
timeline {
  at bar 5.1 {
    apply swap(from_deck = A, to_deck = B, bars = 32)
  }
}
"#;
        let ast = parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();
        let call_id = mix.automations[0].keyframes[0].origin.as_ref().unwrap().template_call_id.unwrap();

        let unrolled = apply_patch(src, &AstPatch::UnrollTemplate { call_id }).unwrap();
        assert!(!unrolled.contains("apply swap"));
        assert!(unrolled.contains("ramp deck[B].fader"));
        assert!(unrolled.contains("ramp deck[A].fader"));

        let re_ast = parse_script(&unrolled).unwrap();
        let re_mix = compile_script(&re_ast, &HashMap::new()).unwrap();
        assert!(re_mix.automations[0].keyframes[0].origin.as_ref().unwrap().template_call_id.is_none());
    }

    #[test]
    fn unrolling_keeps_operator_precedence_and_units() {
        // CORE-10: `+bars*2b` with `bars = 4 + 4` became `+4 + 4*2b` (beat 12, not 16), and a
        // parameter named `b` rewrote the unit in `0.5b`.
        let src = "template t(bars, b = 2, len = bars - 1) {\n  ramp deck[A].fader from 0% at +b*0.5b to 100% at +bars*2b\n  set deck[A].eq.low = 0% at +len*1b\n}\ntimeline {\n  at 4b {\n    apply t(bars = 4 + 4, b = -2 + 4)\n  }\n}\n";
        let mix = compile_script(&parse_script(src).unwrap(), &HashMap::new()).unwrap();
        let call_id = mix.automations[0].keyframes[0].origin.as_ref().unwrap().template_call_id.unwrap();
        let unrolled = apply_patch(src, &AstPatch::UnrollTemplate { call_id }).unwrap();
        let re_mix = compile_script(&parse_script(&unrolled).unwrap(), &HashMap::new())
            .unwrap_or_else(|e| panic!("{e}\n{unrolled}"));
        assert_eq!(automation_values(&mix), automation_values(&re_mix), "{unrolled}");
        let beats: Vec<f64> = re_mix
            .automations
            .iter()
            .find(|a| a.target == ParamTarget::DeckFader { deck: "A".into() })
            .unwrap()
            .keyframes
            .iter()
            .map(|k| k.time.beat)
            .collect();
        assert_eq!(beats, vec![5.0, 20.0], "{unrolled}");
    }

    /// A self-contained, project-shaped script (comments, set block, tracks, preset,
    /// multi-parameter template, nested `at` blocks) so the test never depends on local files.
    const PROJECT_SCRIPT: &str = r#"
# Two-deck tech house transition
set {
  sample_rate = 48000
  target_lufs = -14.0
  initial_bpm = 124.0
}

track t1 "music/track_one.flac" {
  bpm = 124.0
  downbeat = 0:00.412s
}

track t2 "music/track_two.flac" {
  bpm = 124.0
  downbeat = 0:01.105s
}

preset warm_hpf : filter {
  mode = hpf
  resonance = 0.9
}

template bass_swap(from_deck, to_deck, bars = 16, curve = s_curve) {
  ramp deck[to_deck].fader   from 0%   at +0b            to 100% at +bars*2b   curve curve
  ramp deck[from_deck].eq.low from 100% at +bars*2b-1b to 0%   at +bars*2b+1b curve linear
  ramp deck[to_deck].eq.low   from 0%   at +bars*2b-1b to 100% at +bars*2b+1b curve linear
  ramp deck[from_deck].fader from 100% at +bars*2b     to 0%   at +bars*4b   curve curve
}

timeline {
  play t1 on deck A at bar 1.1 { duration = 128b }
  play t2 on deck B at bar 17.1 { cue_in = 16b duration = 128b }

  # The transition itself
  at bar 17.1 {
    apply bass_swap(from_deck = A, to_deck = B, bars = 8)
    use preset warm_hpf on deck B
    ramp deck[B].filter.cutoff from 800Hz at +0b to 20Hz at +16b curve log
  }
}
"#;

    /// `(target, [(sample, value)])` for every automation, sorted, ignoring AST origins.
    fn automation_values(mix: &mix_types::CompiledMix) -> Vec<(String, Vec<(u64, i64)>)> {
        let mut out: Vec<(String, Vec<(u64, i64)>)> = mix
            .automations
            .iter()
            .map(|a| {
                let kfs = a.keyframes.iter().map(|k| (k.time.sample, (k.value * 1e9).round() as i64)).collect();
                (format!("{:?}", a.target), kfs)
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn unrolls_template_in_full_project_script_then_patches_unrolled_keyframe() {
        let ast = parse_script(PROJECT_SCRIPT).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();
        let call_id = mix
            .automations
            .iter()
            .flat_map(|a| a.keyframes.iter())
            .find_map(|k| k.origin.as_ref().and_then(|o| o.template_call_id))
            .unwrap();

        let unrolled = apply_patch(PROJECT_SCRIPT, &AstPatch::UnrollTemplate { call_id }).unwrap();
        assert!(!unrolled.contains("apply bass_swap"));
        assert!(unrolled.contains("# The transition itself"));
        assert!(unrolled.contains("use preset warm_hpf on deck B"));

        // Unrolling must not change what the mix sounds like.
        let unrolled_mix = compile_script(&parse_script(&unrolled).unwrap(), &HashMap::new()).unwrap();
        assert_eq!(automation_values(&mix), automation_values(&unrolled_mix));
        assert!(
            unrolled_mix
                .automations
                .iter()
                .flat_map(|a| a.keyframes.iter())
                .all(|k| k.origin.as_ref().is_none_or(|o| o.template_call_id.is_none()))
        );

        // Unrolled keyframes are now individually editable.
        let fader_b =
            unrolled_mix.automations.iter().find(|a| a.target == ParamTarget::DeckFader { deck: "B".into() }).unwrap();
        let origin = fader_b.keyframes[1].origin.clone().unwrap();
        let edited = apply_patch(
            &unrolled,
            &AstPatch::UpdateKeyframe { origin, replacement: "90% at +12b".into(), value: None, beat: None },
        )
        .unwrap();
        let edited_mix = compile_script(&parse_script(&edited).unwrap(), &HashMap::new()).unwrap();
        let edited_fader_b =
            edited_mix.automations.iter().find(|a| a.target == ParamTarget::DeckFader { deck: "B".into() }).unwrap();
        assert!((edited_fader_b.keyframes[1].value - 0.90).abs() < 1e-9);
        assert!((edited_fader_b.keyframes[1].time.beat - (64.0 + 12.0)).abs() < 1e-9);
    }

    #[test]
    fn rejects_invalid_spans_and_template_keyframes() {
        assert!(
            apply_patch("abc", &AstPatch::ReplaceSpan { byte_start: 2, byte_end: 10, replacement: "x".into() })
                .is_err()
        );
        assert!(
            apply_patch(
                "abc",
                &AstPatch::UpdateKeyframe {
                    origin: AstOrigin {
                        node_id: 1,
                        byte_start: 0,
                        byte_end: 1,
                        template_call_id: Some(99),
                        stmt_id: 1,
                        song: None,
                    },
                    replacement: "x".into(),
                    value: None,
                    beat: None,
                }
            )
            .is_err()
        );
    }

    #[test]
    fn deletes_single_keyframe_statement_and_updates_song_keyframe() {
        let src = r#"
track t1 "a.flac" { bpm = 120.0 }
timeline {
  play t1 on deck A at 0b {
    duration = 32b
    set eq.low = 0% at 8b
    ramp fader from 100% at 16b to 0% at 24b curve linear
  }
}
"#;
        let mix = compile_script(&parse_script(src).unwrap(), &HashMap::new()).unwrap();
        let low = mix
            .automations
            .iter()
            .find(|a| matches!(&a.target, ParamTarget::DeckEq { band: mix_types::EqBand::Low, .. }))
            .unwrap();
        let updated = apply_patch(
            src,
            &AstPatch::UpdateKeyframe {
                origin: low.keyframes[0].origin.clone().unwrap(),
                replacement: "25% at 10b".into(),
                value: None,
                beat: None,
            },
        )
        .unwrap();
        assert!(updated.contains("set eq.low = 25% at 10b"));

        let deleted = apply_patch(
            &updated,
            &AstPatch::DeleteKeyframe {
                origin: compile_script(&parse_script(&updated).unwrap(), &HashMap::new())
                    .unwrap()
                    .automations
                    .iter()
                    .find(|a| matches!(&a.target, ParamTarget::DeckEq { band: mix_types::EqBand::Low, .. }))
                    .unwrap()
                    .keyframes[0]
                    .origin
                    .clone()
                    .unwrap(),
            },
        )
        .unwrap();
        assert!(!deleted.contains("eq.low"));
        assert!(deleted.contains("ramp fader"));
    }

    #[test]
    fn points_connect_insert_and_delete_across_multiple_regions() {
        use crate::song_edit::add_effect_keyframe_with_mode;
        let base = r#"
track t1 "a.flac" { bpm = 120.0 }
timeline {
  play t1 on deck A at 0b {
    duration = 64b
  }
}
"#;
        let mix0 = compile_script(&parse_script(base).unwrap(), &HashMap::new()).unwrap();
        // Add two unconnected points on deck A eq.low at 8b and 16b
        let s1 = add_effect_keyframe_with_mode(base, &mix0, "A", 8.0, "eq.low", "100%", false).unwrap();
        assert!(s1.contains("point eq.low = 100% at 8b"), "{s1}");
        let mix1 = compile_script(&parse_script(&s1).unwrap(), &HashMap::new()).unwrap();
        let s2 = add_effect_keyframe_with_mode(&s1, &mix1, "A", 16.0, "eq.low", "0%", false).unwrap();
        assert!(s2.contains("point eq.low = 0% at 16b"), "{s2}");

        let mix2 = compile_script(&parse_script(&s2).unwrap(), &HashMap::new()).unwrap();
        let low2 = &mix2.automations[0];
        assert_eq!(low2.keyframes.len(), 2);
        assert!(!low2.is_connected_segment(0));

        // Connect 8b and 16b while keeping both in their original locations
        let connected = apply_patch(
            &s2,
            &AstPatch::ConnectKeyframes {
                left: low2.keyframes[0].origin.clone().unwrap(),
                right: low2.keyframes[1].origin.clone().unwrap(),
            },
        )
        .unwrap();
        assert!(connected.contains("ramp eq.low from 100% at 8b to 0% at 16b"), "{connected}");
        assert!(!connected.contains("point "), "{connected}");

        // Insert intermediate point on the ramp line -> multi-leg ramp
        let mix_conn = compile_script(&parse_script(&connected).unwrap(), &HashMap::new()).unwrap();
        let o0 = mix_conn.automations[0].keyframes[0].origin.clone().unwrap();
        let inserted = apply_patch(
            &connected,
            &AstPatch::InsertRampPoint {
                stmt_id: o0.stmt_id,
                after_node_id: o0.node_id,
                replacement: "50% at 12b".into(),
                value: None,
                beat: None,
            },
        )
        .unwrap();
        assert!(inserted.contains("ramp eq.low from 100% at 8b to 50% at 12b to 0% at 16b"), "{inserted}");

        // Add an unconnected point beyond the region at 32b and a 4th point at 48b, connect -> 2 separate regions
        let mix_ins = compile_script(&parse_script(&inserted).unwrap(), &HashMap::new()).unwrap();
        let s3 = add_effect_keyframe_with_mode(&inserted, &mix_ins, "A", 32.0, "eq.low", "80%", false).unwrap();
        let mix3 = compile_script(&parse_script(&s3).unwrap(), &HashMap::new()).unwrap();
        let s4 = add_effect_keyframe_with_mode(&s3, &mix3, "A", 48.0, "eq.low", "20%", false).unwrap();
        let mix4 = compile_script(&parse_script(&s4).unwrap(), &HashMap::new()).unwrap();
        let low4 = &mix4.automations[0];
        assert_eq!(low4.keyframes.len(), 5);
        assert!(low4.is_connected_segment(0));
        assert!(low4.is_connected_segment(1));
        assert!(!low4.is_connected_segment(2)); // gap between 16b and 32b!
        assert!(!low4.is_connected_segment(3)); // unconnected 32b and 48b

        // Dragging unconnected 48b onto 32b connects region 2 while keeping 32b..48b at their positions
        let two_regions = apply_patch(
            &s4,
            &AstPatch::ConnectKeyframes {
                left: low4.keyframes[3].origin.clone().unwrap(),
                right: low4.keyframes[4].origin.clone().unwrap(),
            },
        )
        .unwrap();
        let mix_two = compile_script(&parse_script(&two_regions).unwrap(), &HashMap::new()).unwrap();
        let low_two = &mix_two.automations[0];
        assert_eq!(low_two.keyframes.len(), 5);
        assert!(low_two.is_connected_segment(0));
        assert!(low_two.is_connected_segment(1));
        assert!(!low_two.is_connected_segment(2)); // gap 16b..32b remains disconnected
        assert!(low_two.is_connected_segment(3)); // region 2 32b..48b connected
        // Beat 24b is in the gap -> neutral default (1.0)
        assert!((low_two.evaluate_at_sample(24 * 24_000) - 1.0).abs() < 1e-9);

        // Deleting just the middle point (12b) of the 3-point ramp leaves 8b..16b intact
        let del_mid = apply_patch(
            &two_regions,
            &AstPatch::DeleteKeyframe { origin: low_two.keyframes[1].origin.clone().unwrap() },
        )
        .unwrap();
        assert!(del_mid.contains("ramp eq.low from 100% at 8b to 0% at 16b"), "{del_mid}");
        assert!(del_mid.contains("ramp eq.low from 80% at 32b to 20% at 48b"), "{del_mid}");

        // Extending from an isolated point forms a ramp in one step (either after or before anchor)
        let p_after = add_effect_keyframe_with_mode(base, &mix0, "A", 10.0, "eq.low", "90%", false).unwrap();
        let o_after = compile_script(&parse_script(&p_after).unwrap(), &HashMap::new()).unwrap().automations[0]
            .keyframes[0]
            .origin
            .clone()
            .unwrap();
        let ext_right = apply_patch(
            &p_after,
            &AstPatch::ExtendFromPoint {
                anchor: o_after,
                replacement: "20% at 20b".into(),
                value: None,
                beat: None,
                beat_is_after: true,
            },
        )
        .unwrap();
        assert!(ext_right.contains("ramp eq.low from 90% at 10b to 20% at 20b"), "{ext_right}");

        let p_before = add_effect_keyframe_with_mode(base, &mix0, "A", 30.0, "fader", "100%", false).unwrap();
        let o_before = compile_script(&parse_script(&p_before).unwrap(), &HashMap::new()).unwrap().automations[0]
            .keyframes[0]
            .origin
            .clone()
            .unwrap();
        let ext_left = apply_patch(
            &p_before,
            &AstPatch::ExtendFromPoint {
                anchor: o_before,
                replacement: "0% at 18b".into(),
                value: None,
                beat: None,
                beat_is_after: false,
            },
        )
        .unwrap();
        assert!(ext_left.contains("ramp fader from 0% at 18b to 100% at 30b"), "{ext_left}");

        // Structured value+beat converts mix beats into song-relative coordinates in Rust.
        let shifted_src = r#"
track t "a.flac" { bpm = 120.0 }
timeline {
  play t on deck A at 16b {
    cue_in = 4b
    duration = 32b
    point eq.low = 50% at 8b
  }
}
"#;
        let shifted_mix = compile_script(&parse_script(shifted_src).unwrap(), &HashMap::new()).unwrap();
        let o_shifted = shifted_mix.automations[0].keyframes[0].origin.clone().unwrap();
        // Mix beat 22b inside a song starting at 16b with cue_in=4b -> zero_beat=12b -> 10b song beat.
        let extended_structured = apply_patch_with_mix(
            shifted_src,
            Some(&shifted_mix),
            &AstPatch::ExtendFromPoint {
                anchor: o_shifted,
                replacement: String::new(),
                value: Some("0%".into()),
                beat: Some(22.0),
                beat_is_after: true,
            },
        )
        .unwrap();
        assert!(extended_structured.contains("ramp eq.low from 50% at 8b to 0% at 10b"), "{extended_structured}");
    }
}
