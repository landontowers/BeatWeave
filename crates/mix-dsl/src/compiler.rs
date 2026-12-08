use std::collections::HashMap;
use std::path::PathBuf;

use mix_types::{
    AstOrigin, AutomationTrack, BeatGrid, CompiledMix, CurveType, EqBand, FilterMode, FilterParam, FxDefaults,
    Keyframe, ParamTarget, PitchMode, StemKind, SyncMode, TempoCurveKind, TempoMap, TempoMode, TempoSegment,
    TimelineTime, TrackAsset, TrackPlacement, TracklistMarker,
};

use std::cell::Cell;
use std::rc::Rc;

use crate::ast::*;
use crate::error::DslError;
use crate::lexer::Span;

#[derive(Debug, Clone)]
struct EvalContext {
    vars: HashMap<String, Expr>,
    anchor_beat: f64,
    template_call_id: Option<NodeId>,
    /// Set while compiling a song's own effects (inside its `play` block).
    song: Option<SongScope>,
    /// The templates being applied, outermost first: one may not apply itself.
    templates: Vec<String>,
    /// Statements left to compile, shared by the whole compile: templates applying templates
    /// can multiply a small file into billions of statements, so the total is capped.
    budget: Rc<Cell<u64>>,
}

/// How deeply templates may apply templates.
const MAX_TEMPLATE_DEPTH: usize = 16;
/// How many statements one compile may expand to, templates included (each pass counts).
const MAX_EXPANDED_STATEMENTS: u64 = 2_000_000;
/// How deeply a value may refer to other values (template parameters naming each other).
const MAX_EVAL_DEPTH: u32 = 256;

#[derive(Debug, Clone)]
struct SongScope {
    placement_id: u64,
    deck: String,
    /// Mix beat of the song's beat 0 (its first downbeat): `set_start_beat - cue_in`.
    zero_beat: f64,
}

impl EvalContext {
    fn new() -> Self {
        EvalContext {
            vars: HashMap::new(),
            anchor_beat: 0.0,
            template_call_id: None,
            song: None,
            templates: Vec::new(),
            budget: Rc::new(Cell::new(MAX_EXPANDED_STATEMENTS)),
        }
    }

    /// Counts one statement against the compile's budget.
    fn spend(&self, span: Span) -> Result<(), DslError> {
        let left = self.budget.get();
        if left == 0 {
            return Err(compile_error(
                span,
                "the script expands to too many statements (templates applying templates?)",
            ));
        }
        self.budget.set(left - 1);
        Ok(())
    }
    fn origin(&self, stmt: &Spanned<TimelineStmt>, node_id: NodeId, start: usize, end: usize) -> AstOrigin {
        AstOrigin {
            node_id,
            byte_start: start,
            byte_end: end,
            template_call_id: self.template_call_id,
            stmt_id: stmt.id,
            song: self.song.as_ref().map(|s| s.placement_id),
        }
    }
}

/// `expr`'s value, refused unless it measures one of `accept` and is finite and within `lo..=hi`.
fn eval_within(expr: &Spanned<Expr>, accept: &[Dim], lo: f64, hi: f64, what: &str) -> Result<f64, DslError> {
    let v = eval_as(expr, &HashMap::new(), accept, what)?;
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(v)
    } else {
        Err(compile_error(expr.span, format!("{what} must be from {lo} to {hi}, not {v}")))
    }
}

/// Longest a placement may start or last, in beats (a day at 300 BPM is 432 000).
const MAX_BEATS: f64 = 1_000_000.0;

fn compile_error(span: Span, msg: impl Into<String>) -> DslError {
    DslError::Compile { start: span.start, end: span.end, msg: msg.into() }
}

/// Compiles a parsed `MixScript` into a `CompiledMix` Timeline IR.
/// Optionally accepts pre-analyzed `TrackAsset`s keyed by `track_id` (DSL fields override them).
pub fn compile_script(
    script: &MixScript,
    external_assets: &HashMap<String, TrackAsset>,
) -> Result<CompiledMix, DslError> {
    let mut mix = CompiledMix::default();
    let mut initial_bpm = 124.0_f64;
    let mut default_pitch_mode = PitchMode::KeyLock;

    let mut presets: HashMap<String, PresetDecl> = HashMap::new();
    let mut templates: HashMap<String, TemplateDecl> = HashMap::new();
    let mut track_decls: Vec<TrackDecl> = Vec::new();
    let mut timeline_stmts: Vec<&Spanned<TimelineStmt>> = Vec::new();

    for item in &script.items {
        match &item.node {
            TopItem::Set(assigns) => {
                for a in assigns {
                    match a.key.as_str() {
                        "sample_rate" => {
                            mix.sample_rate =
                                eval_within(&a.value, &[Dim::Plain, Dim::Hz], 8_000.0, 384_000.0, "sample_rate")?
                                    .round() as u32;
                        }
                        "target_lufs" => {
                            mix.target_lufs = eval_within(&a.value, &[Dim::Plain, Dim::Db], -70.0, 0.0, "target_lufs")?;
                        }
                        "true_peak_ceiling" => {
                            mix.true_peak_ceiling_db =
                                eval_within(&a.value, &[Dim::Plain, Dim::Db], -24.0, 0.0, "true_peak_ceiling")?;
                        }
                        "initial_bpm" => {
                            initial_bpm = eval_within(&a.value, &[Dim::Plain], 20.0, 400.0, "initial_bpm")?;
                        }
                        "tempo_mode" => {
                            if let Expr::Ident(m) = &a.value.node {
                                mix.tempo_mode = match m.as_str() {
                                    "manual" => TempoMode::Manual,
                                    _ => TempoMode::AutoCrossfade,
                                };
                            }
                        }
                        "default_pitch_mode" => {
                            default_pitch_mode = eval_pitch_mode(&a.value)?;
                        }
                        "deck_count" => {
                            let count =
                                (eval_number(&a.value, &HashMap::new(), "deck_count")?.round() as usize).clamp(1, 4);
                            let names = ["A", "B", "C", "D"];
                            mix.decks = names[..count].iter().map(|s| s.to_string()).collect();
                        }
                        other => {
                            if let Some(setting) = mix_types::find_fx_setting(other) {
                                let mut v = ParamUnit::of_fx_field(setting.field)
                                    .eval(&a.value, &HashMap::new(), setting.key)?
                                    .clamp(setting.min, setting.max);
                                if setting.round {
                                    v = v.round();
                                }
                                (setting.set)(&mut mix.fx_defaults, v);
                                if setting.key == "echo_time" {
                                    mix.default_echo_beats = v;
                                }
                            } else {
                                return Err(DslError::Compile {
                                    start: a.span.start,
                                    end: a.span.end,
                                    msg: format!("unknown 'set' property '{other}'"),
                                });
                            }
                        }
                    }
                }
            }
            TopItem::Track(t) => track_decls.push(t.clone()),
            TopItem::Preset(p) => {
                presets.insert(p.name.clone(), p.clone());
            }
            TopItem::Template(t) => {
                templates.insert(t.name.clone(), t.clone());
            }
            TopItem::Timeline(stmts) => {
                for s in stmts {
                    timeline_stmts.push(s);
                }
            }
        }
    }

    // Build TrackAssets (external analysis + DSL overrides)
    for t in track_decls {
        let mut asset = external_assets.get(&t.id).cloned().unwrap_or_else(|| TrackAsset {
            id: t.id.clone(),
            path: PathBuf::from(&t.path),
            title: None,
            artist: None,
            duration_samples: 0,
            sample_rate: mix.sample_rate,
            integrated_lufs: mix.target_lufs,
            beatgrid: BeatGrid {
                bpm: initial_bpm,
                first_downbeat_sec: 0.0,
                time_signature: (4, 4),
                key: None,
                custom_beats_sec: None,
            },
        });
        asset.id = t.id.clone();
        asset.path = PathBuf::from(&t.path);

        for prop in &t.props {
            match prop.key.as_str() {
                "bpm" => {
                    let bpm = eval_within(&prop.value, &[Dim::Plain], 20.0, 400.0, "a track's bpm")?;
                    if (bpm - asset.beatgrid.bpm).abs() > 1e-4 {
                        asset.beatgrid.custom_beats_sec = None;
                    }
                    asset.beatgrid.bpm = bpm;
                }
                "downbeat" => {
                    // In seconds: a plain number is read as seconds too.
                    asset.beatgrid.first_downbeat_sec =
                        eval_as(&prop.value, &HashMap::new(), &[Dim::Plain, Dim::Seconds], "downbeat")?;
                }
                "gain_trim" => {
                    // Handled via DeckGain or stored; for now validate numeric dB
                    eval_as(&prop.value, &HashMap::new(), &[Dim::Plain, Dim::Db], "gain_trim")?;
                }
                "lufs" => {
                    asset.integrated_lufs = eval_as(&prop.value, &HashMap::new(), &[Dim::Plain, Dim::Db], "lufs")?;
                }
                // The file's content fingerprint, which the engine uses to find the file in the
                // library when it is not at `path` (see `EngineService`).
                "hash" => {
                    if !matches!(prop.value.node, Expr::StringLit(_)) {
                        return Err(DslError::Compile {
                            start: prop.span.start,
                            end: prop.span.end,
                            msg: "track 'hash' must be a quoted string".into(),
                        });
                    }
                }
                other => {
                    return Err(DslError::Compile {
                        start: prop.span.start,
                        end: prop.span.end,
                        msg: format!("unknown track property '{other}'"),
                    });
                }
            }
        }
        mix.tracks.insert(t.id.clone(), asset);
    }

    mix.initial_bpm = initial_bpm;

    // Pass 1: Flatten timeline statements & extract TempoMap ramps
    let base_ctx = EvalContext::new();

    let mut tempo_ramps: Vec<TempoRamp> = Vec::new();
    collect_tempo_ramps(&timeline_stmts, &templates, &base_ctx, initial_bpm, &mut tempo_ramps)?;

    mix.tempo_map = build_tempo_map(initial_bpm, &tempo_ramps)?;

    // Pass 2: Compile placements, automations, presets, and markers. Every keyframe and marker
    // resolves its beat to a sample against `mix.tempo_map`; the audio follows the sample and
    // the GUI draws the beat, so the two must come from the tempo map the mix actually plays.
    let compile_pass = |mix: &mut CompiledMix| -> Result<HashMap<ParamTarget, AutomationTrack>, DslError> {
        mix.placements.clear();
        mix.markers.clear();
        let mut auto_map = HashMap::new();
        let mut next_placement_id = 1_u64;
        for stmt in &timeline_stmts {
            compile_stmt(
                stmt,
                &templates,
                &presets,
                &base_ctx,
                default_pitch_mode,
                &mut next_placement_id,
                mix,
                &mut auto_map,
            )?;
        }
        Ok(auto_map)
    };
    let mut auto_map = compile_pass(&mut mix)?;

    // In AutoCrossfade mode, if no explicit tempo ramps were scripted, the songs set the tempo:
    // the first song's BPM, crossfading to the next song's across each overlap. That tempo is
    // only known once the songs are placed, so the timeline is compiled again against it.
    if mix.tempo_mode == TempoMode::AutoCrossfade && tempo_ramps.is_empty() && !mix.placements.is_empty() {
        let (first_bpm, auto_ramps) = auto_crossfade_ramps(&mix, initial_bpm);
        let song_tempo = if auto_ramps.is_empty() {
            Some(TempoMap::constant(first_bpm))
        } else {
            build_tempo_map(first_bpm, &auto_ramps).ok()
        };
        if let Some(song_tempo) = song_tempo {
            if song_tempo != mix.tempo_map {
                mix.tempo_map = song_tempo;
                auto_map = compile_pass(&mut mix)?;
            }
            if !auto_ramps.is_empty() {
                let tempo_track = auto_map
                    .entry(ParamTarget::MasterTempoBpm)
                    .or_insert_with(|| AutomationTrack::new(ParamTarget::MasterTempoBpm, first_bpm));
                for r in &auto_ramps {
                    tempo_track.keyframes.push(Keyframe::connected(
                        TimelineTime::from_beat(r.b0, &mix.tempo_map, mix.sample_rate),
                        r.v0,
                        CurveType::SCurve,
                        None,
                    ));
                    tempo_track.keyframes.push(Keyframe::connected(
                        TimelineTime::from_beat(r.b1, &mix.tempo_map, mix.sample_rate),
                        r.v1,
                        CurveType::Linear,
                        None,
                    ));
                }
            }
        }
    }

    // Ensure all automation keyframes are sorted by sample time
    let blocks: Vec<(usize, usize)> = timeline_stmts
        .iter()
        .filter(|s| matches!(s.node, TimelineStmt::At(_)))
        .map(|s| (s.span.start, s.span.end))
        .collect();
    for mut track in auto_map.into_values() {
        track.keyframes.sort_by_key(|k| k.time.sample);
        if track.target.is_contained_effect() {
            disconnect_across_scopes(&mut track.keyframes, &blocks);
        }
        mix.automations.push(track);
    }

    Ok(mix)
}

/// Where an effect keyframe was written: the song whose `play` block holds it, the template
/// call that made it, and the top-level `at` block (by its byte span) it sits in.
type EffectScope = (Option<u64>, Option<u64>, Option<(usize, usize)>);

fn effect_scope(origin: &AstOrigin, blocks: &[(usize, usize)]) -> EffectScope {
    let block = if origin.template_call_id.is_some() {
        None
    } else {
        blocks.iter().copied().find(|&(a, b)| a <= origin.byte_start && origin.byte_start < b)
    };
    (origin.song, origin.template_call_id, block)
}

/// An effect belongs to the song or transition that wrote it, so its curve never runs on into
/// the next keyframe of the same lane written somewhere else. Without this two `set` mutes in
/// one transition joined the next transition's mutes on that deck, holding the stem silent for
/// every song in between.
fn disconnect_across_scopes(keyframes: &mut [Keyframe], blocks: &[(usize, usize)]) {
    for i in 1..keyframes.len() {
        let (Some(a), Some(b)) = (&keyframes[i - 1].origin, &keyframes[i].origin) else {
            continue;
        };
        if effect_scope(a, blocks) != effect_scope(b, blocks) {
            keyframes[i - 1].connect_next = false;
            keyframes[i].connect_prev = false;
        }
    }
}

#[derive(Clone, Copy)]
struct TempoRamp {
    b0: f64,
    b1: f64,
    v0: f64,
    v1: f64,
    kind: TempoCurveKind,
    span: Span,
}

/// The tempo the songs set in AutoCrossfade mode: Master `initial_bpm` by default, with any
/// per-song `target_bpm` overrides smoothly auto-ramped from song to song.
fn auto_crossfade_ramps(mix: &CompiledMix, initial_bpm: f64) -> (f64, Vec<TempoRamp>) {
    let mut ordered = mix.placements.clone();
    ordered.sort_by(|a, b| a.set_start_beat.total_cmp(&b.set_start_beat).then(a.id.cmp(&b.id)));
    let bpm_of = |p: &TrackPlacement| p.target_bpm.unwrap_or(initial_bpm);
    let first_bpm = ordered.first().map(bpm_of).unwrap_or(initial_bpm);

    let mut ramps = Vec::new();
    let mut cursor_end = 0.0_f64;
    for pair in ordered.windows(2) {
        let (p1, p2) = (&pair[0], &pair[1]);
        let bpm1 = bpm_of(p1);
        let bpm2 = bpm_of(p2);
        if (bpm1 - bpm2).abs() <= 0.01 {
            continue;
        }
        let p1_end = p1.set_start_beat + p1.duration_beats;
        let p2_end = p2.set_start_beat + p2.duration_beats;
        let overlap_start = p2.set_start_beat;
        let overlap_end = p1_end.min(p2_end);

        let (seg_start, seg_end) = if overlap_end > overlap_start + 0.25 {
            (overlap_start.max(cursor_end), overlap_end)
        } else if p2.set_start_beat > p1_end + 0.01 {
            (p1_end.max(cursor_end), p2.set_start_beat)
        } else {
            let s = (p2.set_start_beat - 0.01).max(cursor_end).max(0.0);
            let e = p2.set_start_beat.max(s + 0.01);
            (s, e)
        };

        if seg_end > seg_start + 1e-4 {
            ramps.push(TempoRamp {
                b0: seg_start,
                b1: seg_end,
                v0: bpm1,
                v1: bpm2,
                kind: TempoCurveKind::SCurve,
                span: Span { start: 0, end: 0 },
            });
            cursor_end = seg_end;
        }
    }
    (first_bpm, ramps)
}

fn collect_tempo_ramps(
    stmts: &[&Spanned<TimelineStmt>],
    templates: &HashMap<String, TemplateDecl>,
    ctx: &EvalContext,
    initial_bpm: f64,
    out: &mut Vec<TempoRamp>,
) -> Result<(), DslError> {
    let temp_tm = TempoMap::constant(initial_bpm);
    for stmt in stmts {
        ctx.spend(stmt.span)?;
        match &stmt.node {
            TimelineStmt::At(at_blk) => {
                let b = eval_time_beat(&at_blk.at, ctx, &temp_tm)?;
                let sub_ctx = EvalContext {
                    vars: ctx.vars.clone(),
                    anchor_beat: b,
                    template_call_id: ctx.template_call_id,
                    song: ctx.song.clone(),
                    templates: ctx.templates.clone(),
                    budget: ctx.budget.clone(),
                };
                let refs: Vec<&Spanned<TimelineStmt>> = at_blk.body.iter().collect();
                collect_tempo_ramps(&refs, templates, &sub_ctx, initial_bpm, out)?;
            }
            TimelineStmt::Ramp(r) if matches!(r.target, TargetExpr::Tempo) => {
                let mut b0 = eval_time_beat(&r.from_at, ctx, &temp_tm)?;
                let mut v0 = eval_number(&r.from_val, &ctx.vars, "tempo")?;
                for leg in &r.legs {
                    let b1 = eval_time_beat(&leg.to_at, ctx, &temp_tm)?;
                    let v1 = eval_number(&leg.to_val, &ctx.vars, "tempo")?;
                    if !v0.is_finite() || !v1.is_finite() || v0 <= 0.0 || v1 <= 0.0 {
                        return Err(compile_error(leg.to_val.span, "tempo BPM must be positive"));
                    }
                    if !b0.is_finite() || !b1.is_finite() || b1 <= b0 {
                        return Err(compile_error(leg.to_at.span, "this tempo ramp ends at or before its start"));
                    }
                    let kind = match curve_type(leg.curve.as_ref())? {
                        CurveType::SCurve => TempoCurveKind::SCurve,
                        CurveType::SCurveWeighted { tension } => TempoCurveKind::SCurveWeighted(tension),
                        _ => TempoCurveKind::Linear,
                    };
                    out.push(TempoRamp { b0, b1, v0, v1, kind, span: stmt.span });
                    b0 = b1;
                    v0 = v1;
                }
            }
            TimelineStmt::SetParam(sp) if matches!(sp.target, TargetExpr::Tempo) => {
                let b = match &sp.at {
                    Some(t) => eval_time_beat(t, ctx, &temp_tm)?,
                    None => ctx.anchor_beat,
                };
                let v = eval_number(&sp.value, &ctx.vars, "tempo")?;
                if !v.is_finite() || v <= 0.0 {
                    return Err(compile_error(sp.value.span, "tempo BPM must be positive"));
                }
                if !b.is_finite() {
                    return Err(compile_error(stmt.span, "tempo change time must be finite"));
                }
                out.push(TempoRamp {
                    b0: b,
                    b1: b + 0.01,
                    v0: v,
                    v1: v,
                    kind: TempoCurveKind::Linear,
                    span: stmt.span,
                });
            }
            TimelineStmt::ApplyTemplate(app) => {
                if let Some(tpl) = templates.get(&app.template_name) {
                    let sub_ctx = bind_template_args(tpl, app, ctx, stmt.id, stmt.span)?;
                    let refs: Vec<&Spanned<TimelineStmt>> = tpl.body.iter().collect();
                    collect_tempo_ramps(&refs, templates, &sub_ctx, initial_bpm, out)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn build_tempo_map(initial_bpm: f64, ramps: &[TempoRamp]) -> Result<TempoMap, DslError> {
    if ramps.is_empty() {
        return Ok(TempoMap::constant(initial_bpm));
    }

    let mut sorted = ramps.to_vec();
    sorted.sort_by(|a, b| a.b0.total_cmp(&b.b0));

    let mut segs = Vec::new();
    let mut cursor_beat = 0.0;
    let mut cursor_bpm = initial_bpm;

    for ramp in sorted {
        // `TempoMap::from_segments` checks these too, but only knows segment indices: checked
        // here, the error points at the statement that caused it.
        if !(ramp.b0.is_finite() && ramp.b1.is_finite() && ramp.v0.is_finite() && ramp.v1.is_finite()) {
            return Err(compile_error(ramp.span, "tempo change times and BPM must be finite"));
        }
        if ramp.v0 <= 0.0 || ramp.v1 <= 0.0 {
            return Err(compile_error(ramp.span, "tempo BPM must be positive"));
        }
        if ramp.b1 <= ramp.b0 {
            return Err(compile_error(ramp.span, "this tempo ramp ends at or before its start"));
        }
        if ramp.b0 < -1e-9 {
            return Err(compile_error(ramp.span, format!("tempo change at beat {:.2} starts before beat 0", ramp.b0)));
        }
        if ramp.b0 < cursor_beat - 1e-9 {
            return Err(compile_error(
                ramp.span,
                format!(
                    "tempo change at beat {:.2} overlaps an earlier tempo change ending at beat {:.2}",
                    ramp.b0, cursor_beat
                ),
            ));
        }
        let start = ramp.b0.max(cursor_beat);
        if start > cursor_beat + 1e-9 {
            segs.push(TempoSegment {
                start_beat: cursor_beat,
                end_beat: Some(start),
                start_bpm: cursor_bpm,
                end_bpm: cursor_bpm,
                curve: TempoCurveKind::Linear,
            });
        }
        segs.push(TempoSegment {
            start_beat: start,
            end_beat: Some(ramp.b1),
            start_bpm: ramp.v0,
            end_bpm: ramp.v1,
            curve: ramp.kind,
        });
        cursor_beat = ramp.b1;
        cursor_bpm = ramp.v1;
    }

    segs.push(TempoSegment {
        start_beat: cursor_beat,
        end_beat: None,
        start_bpm: cursor_bpm,
        end_bpm: cursor_bpm,
        curve: TempoCurveKind::Linear,
    });

    // Anything left is a gap or overlap between the changes: point at the last one.
    let last = ramps.iter().max_by(|a, b| a.b0.total_cmp(&b.b0)).map_or(Span { start: 0, end: 0 }, |r| r.span);
    TempoMap::from_segments(segs).map_err(|e| compile_error(last, format!("invalid tempo changes: {e}")))
}

#[allow(clippy::too_many_arguments)]
fn compile_stmt(
    stmt: &Spanned<TimelineStmt>,
    templates: &HashMap<String, TemplateDecl>,
    presets: &HashMap<String, PresetDecl>,
    ctx: &EvalContext,
    default_pitch_mode: PitchMode,
    next_placement_id: &mut u64,
    mix: &mut CompiledMix,
    auto_map: &mut HashMap<ParamTarget, AutomationTrack>,
) -> Result<(), DslError> {
    ctx.spend(stmt.span)?;
    match &stmt.node {
        TimelineStmt::At(at_blk) => {
            let b = eval_time_beat(&at_blk.at, ctx, &mix.tempo_map)?;
            let sub_ctx = EvalContext {
                vars: ctx.vars.clone(),
                anchor_beat: b,
                template_call_id: ctx.template_call_id,
                song: ctx.song.clone(),
                templates: ctx.templates.clone(),
                budget: ctx.budget.clone(),
            };
            for s in &at_blk.body {
                compile_stmt(s, templates, presets, &sub_ctx, default_pitch_mode, next_placement_id, mix, auto_map)?;
            }
        }
        TimelineStmt::Play(play) => {
            if ctx.song.is_some() {
                return Err(compile_error(stmt.span, "a song cannot be played inside another song's block"));
            }
            if !mix.tracks.contains_key(&play.track_id) {
                return Err(DslError::Compile {
                    start: stmt.span.start,
                    end: stmt.span.end,
                    msg: format!("unknown track '{}'", play.track_id),
                });
            }
            if !mix.decks.contains(&play.deck) {
                mix.decks.push(play.deck.clone());
            }

            let set_start_beat = eval_time_beat(&play.at, ctx, &mix.tempo_map)?;
            let mut key: Option<String> = None;
            let mut cue_in_beat = 0.0;
            let mut duration_beats = 64.0;
            let mut target_bpm: Option<f64> = None;
            let mut pitch_mode = default_pitch_mode;
            let mut sync_mode = SyncMode::Beatmatched;
            let mut gain_trim_db = 0.0;

            for prop in &play.props {
                match prop.key.as_str() {
                    "cue_in" => {
                        // Beats on the track's own grid: seconds would need the track's
                        // tempo, which may differ from the mix's, so they are refused.
                        cue_in_beat = eval_as(&prop.value, &ctx.vars, &[Dim::Plain, Dim::Beats], "cue_in")?;
                        if !(cue_in_beat.is_finite() && cue_in_beat.abs() <= MAX_BEATS) {
                            return Err(compile_error(prop.value.span, "cue_in is out of range"));
                        }
                    }
                    "duration" => {
                        duration_beats = eval_as(&prop.value, &ctx.vars, &[Dim::Plain, Dim::Beats], "duration")?;
                        if !(duration_beats.is_finite() && duration_beats.abs() <= MAX_BEATS) {
                            return Err(compile_error(prop.value.span, "duration is out of range"));
                        }
                    }
                    "target_bpm" => {
                        let bpm = eval_number(&prop.value, &ctx.vars, "target_bpm")?.clamp(40.0, 240.0);
                        target_bpm = Some(bpm);
                    }
                    "pitch_mode" => pitch_mode = eval_pitch_mode(&prop.value)?,
                    "sync_mode" => sync_mode = eval_sync_mode(&prop.value)?,
                    "gain_trim" => {
                        gain_trim_db = eval_as(&prop.value, &ctx.vars, &[Dim::Plain, Dim::Db], "gain_trim")?;
                    }
                    "key" => match &prop.value.node {
                        Expr::StringLit(s) if !s.trim().is_empty() => key = Some(s.clone()),
                        Expr::StringLit(_) => {
                            return Err(compile_error(prop.value.span, "key cannot be empty"));
                        }
                        _ => {
                            return Err(compile_error(prop.value.span, "expected string for 'key'"));
                        }
                    },
                    other => {
                        return Err(DslError::Compile {
                            start: prop.span.start,
                            end: prop.span.end,
                            msg: format!("unknown 'play' property '{other}'"),
                        });
                    }
                }
            }

            let id = *next_placement_id;
            *next_placement_id += 1;

            mix.markers.push(TracklistMarker {
                title: play.track_id.clone(),
                performer: None,
                start_beat: set_start_beat,
                start_sec: mix.tempo_map.beat_to_seconds(set_start_beat),
            });

            mix.placements.push(TrackPlacement {
                id,
                key,
                track_id: play.track_id.clone(),
                deck: play.deck.clone(),
                set_start_beat,
                track_cue_in_beat: cue_in_beat,
                duration_beats,
                target_bpm,
                pitch_mode,
                sync_mode,
                gain_trim_db,
                origin: Some(ctx.origin(stmt, stmt.id, stmt.span.start, stmt.span.end)),
            });

            let zero_beat = set_start_beat - cue_in_beat;
            let song_ctx = EvalContext {
                vars: ctx.vars.clone(),
                anchor_beat: zero_beat,
                template_call_id: ctx.template_call_id,
                song: Some(SongScope { placement_id: id, deck: play.deck.clone(), zero_beat }),
                templates: ctx.templates.clone(),
                budget: ctx.budget.clone(),
            };
            for s in &play.effects {
                compile_stmt(s, templates, presets, &song_ctx, default_pitch_mode, next_placement_id, mix, auto_map)?;
            }
        }
        TimelineStmt::Ramp(ramp) => {
            if matches!(ramp.target, TargetExpr::Tempo) {
                reject_global_target_in_song(&ramp.target, ctx, stmt.span)?;
                let b0 = eval_time_beat(&ramp.from_at, ctx, &mix.tempo_map)?;
                let v0 = eval_number(&ramp.from_val, &ctx.vars, "tempo")?;
                let track = auto_map
                    .entry(ParamTarget::MasterTempoBpm)
                    .or_insert_with(|| AutomationTrack::new(ParamTarget::MasterTempoBpm, v0));
                let first_curve = curve_type(ramp.legs.first().and_then(|l| l.curve.as_ref()))?;
                track.keyframes.push(Keyframe {
                    time: TimelineTime::from_beat(b0, &mix.tempo_map, mix.sample_rate),
                    value: v0,
                    curve: first_curve,
                    origin: Some(ctx.origin(stmt, ramp.from_val.id, ramp.from_val.span.start, ramp.from_at.span.end)),
                    connect_prev: false,
                    connect_next: true,
                });
                for (i, leg) in ramp.legs.iter().enumerate() {
                    let b = eval_time_beat(&leg.to_at, ctx, &mix.tempo_map)?;
                    let v = eval_number(&leg.to_val, &ctx.vars, "tempo")?;
                    let next_curve = ramp
                        .legs
                        .get(i + 1)
                        .map(|n| curve_type(n.curve.as_ref()))
                        .transpose()?
                        .unwrap_or(CurveType::Linear);
                    track.keyframes.push(Keyframe {
                        time: TimelineTime::from_beat(b, &mix.tempo_map, mix.sample_rate),
                        value: v,
                        curve: next_curve,
                        origin: Some(ctx.origin(stmt, leg.to_val.id, leg.to_val.span.start, leg.to_at.span.end)),
                        connect_prev: true,
                        connect_next: i + 1 < ramp.legs.len(),
                    });
                }
                return Ok(());
            }
            let target = resolve_target(&ramp.target, ctx, stmt.span)?;
            let parse_leg_curve = |curve: Option<&Spanned<String>>| match curve {
                None => Ok(CurveType::Linear),
                Some(c) => {
                    let name = match ctx.vars.get(&c.node) {
                        Some(Expr::Ident(bound)) => bound.as_str(),
                        _ => c.node.as_str(),
                    };
                    parse_curve_type(name, c.span)
                }
            };
            let b0 = eval_time_beat(&ramp.from_at, ctx, &mix.tempo_map)?;
            let v0 = eval_param_value(&target, &ramp.from_val, &ctx.vars)?;
            let first_curve = parse_leg_curve(ramp.legs.first().and_then(|l| l.curve.as_ref()))?;

            let mut compiled_kfs = Vec::with_capacity(ramp.legs.len() + 1);
            compiled_kfs.push(Keyframe {
                time: TimelineTime::from_beat(b0, &mix.tempo_map, mix.sample_rate),
                value: v0,
                curve: first_curve,
                origin: Some(ctx.origin(stmt, ramp.from_val.id, ramp.from_val.span.start, ramp.from_at.span.end)),
                connect_prev: false,
                connect_next: true,
            });
            for (i, leg) in ramp.legs.iter().enumerate() {
                let b = eval_time_beat(&leg.to_at, ctx, &mix.tempo_map)?;
                let v = eval_param_value(&target, &leg.to_val, &ctx.vars)?;
                let next_curve = ramp
                    .legs
                    .get(i + 1)
                    .map(|n| parse_leg_curve(n.curve.as_ref()))
                    .transpose()?
                    .unwrap_or(CurveType::Linear);
                compiled_kfs.push(Keyframe {
                    time: TimelineTime::from_beat(b, &mix.tempo_map, mix.sample_rate),
                    value: v,
                    curve: next_curve,
                    origin: Some(ctx.origin(stmt, leg.to_val.id, leg.to_val.span.start, leg.to_at.span.end)),
                    connect_prev: true,
                    connect_next: i + 1 < ramp.legs.len(),
                });
            }

            let track = auto_map.entry(target.clone()).or_insert_with(|| {
                AutomationTrack::new(target.clone(), default_param_value(&target, &mix.fx_defaults))
            });
            track.keyframes.extend(compiled_kfs);
        }
        TimelineStmt::SetParam(sp) => {
            let target = resolve_target(&sp.target, ctx, stmt.span)?;
            let b = match &sp.at {
                Some(t) => eval_time_beat(t, ctx, &mix.tempo_map)?,
                None => ctx.anchor_beat,
            };
            let val = eval_param_value(&target, &sp.value, &ctx.vars)?;
            let track = auto_map.entry(target.clone()).or_insert_with(|| {
                AutomationTrack::new(target.clone(), default_param_value(&target, &mix.fx_defaults))
            });
            let span_end = sp.at.as_ref().map(|t| t.span.end).unwrap_or(sp.value.span.end);
            let is_discrete = match &target {
                ParamTarget::DeckFilterMode { .. } => true,
                ParamTarget::DeckInsertFx { fx_id, .. } => fx_id == "roll",
                _ => false,
            };
            track.keyframes.push(Keyframe {
                time: TimelineTime::from_beat(b, &mix.tempo_map, mix.sample_rate),
                value: val,
                curve: if is_discrete { CurveType::Step } else { CurveType::Linear },
                origin: Some(ctx.origin(stmt, sp.value.id, sp.value.span.start, span_end)),
                connect_prev: !sp.isolated,
                connect_next: !sp.isolated,
            });
        }
        TimelineStmt::UsePreset(up) => {
            let preset = presets.get(&up.preset_name).ok_or_else(|| DslError::Compile {
                start: stmt.span.start,
                end: stmt.span.end,
                msg: format!("unknown preset '{}'", up.preset_name),
            })?;
            let b = match &up.at {
                Some(t) => eval_time_beat(t, ctx, &mix.tempo_map)?,
                None => ctx.anchor_beat,
            };
            let deck = match (&up.deck, &ctx.song) {
                (Some(d), None) => d.clone(),
                (None, Some(song)) => song.deck.clone(),
                (Some(_), Some(_)) => {
                    return Err(compile_error(
                        stmt.span,
                        "inside a song, presets apply to the song's own deck: drop `on deck`",
                    ));
                }
                (None, None) => {
                    return Err(compile_error(stmt.span, "`use preset` needs `on deck X` outside a song"));
                }
            };
            if preset.kind == "filter" {
                for prop in &preset.props {
                    let target = match prop.key.as_str() {
                        "mode" => ParamTarget::DeckFilterMode { deck: deck.clone() },
                        "cutoff" => ParamTarget::DeckFilter { deck: deck.clone(), param: FilterParam::CutoffHz },
                        "resonance" => ParamTarget::DeckFilter { deck: deck.clone(), param: FilterParam::ResonanceQ },
                        "mix" => ParamTarget::DeckFilter { deck: deck.clone(), param: FilterParam::Mix },
                        other => {
                            return Err(DslError::Compile {
                                start: prop.span.start,
                                end: prop.span.end,
                                msg: format!("unknown filter preset property '{other}'"),
                            });
                        }
                    };
                    let val = eval_param_value(&target, &prop.value, &ctx.vars)?;
                    // The track's default is the parameter's own "no effect" value, not the
                    // preset's: outside its points an effect is absent.
                    let default = default_param_value(&target, &mix.fx_defaults);
                    let track = auto_map.entry(target.clone()).or_insert_with(|| AutomationTrack::new(target, default));
                    track.keyframes.push(Keyframe::connected(
                        TimelineTime::from_beat(b, &mix.tempo_map, mix.sample_rate),
                        val,
                        CurveType::Step,
                        Some(ctx.origin(stmt, stmt.id, stmt.span.start, stmt.span.end)),
                    ));
                }
            }
        }
        TimelineStmt::ApplyTemplate(app) => {
            if ctx.song.is_some() {
                return Err(compile_error(
                    stmt.span,
                    "templates name their decks, so they cannot go inside a song: apply them outside",
                ));
            }
            let tpl = templates.get(&app.template_name).ok_or_else(|| DslError::Compile {
                start: stmt.span.start,
                end: stmt.span.end,
                msg: format!("unknown template '{}'", app.template_name),
            })?;
            let sub_ctx = bind_template_args(tpl, app, ctx, stmt.id, stmt.span)?;
            for s in &tpl.body {
                compile_stmt(s, templates, presets, &sub_ctx, default_pitch_mode, next_placement_id, mix, auto_map)?;
            }
        }
    }
    Ok(())
}

fn default_param_value(target: &ParamTarget, fx: &FxDefaults) -> f64 {
    match target {
        ParamTarget::DeckFader { .. }
        | ParamTarget::DeckEq { .. }
        | ParamTarget::DeckStem { .. }
        | ParamTarget::DeckFilter { param: FilterParam::Mix, .. } => 1.0,
        ParamTarget::DeckFilter { param: FilterParam::CutoffHz, .. } => 1_000.0,
        ParamTarget::DeckFilter { param: FilterParam::ResonanceQ, .. } => 0.707,
        ParamTarget::DeckInsertFx { fx_id, param, .. } => match (fx_id.as_str(), param.as_str()) {
            ("echo", "time") => fx.echo_beats,
            ("echo", "feedback") => fx.echo_feedback,
            ("echo", "damping") => fx.echo_damping,
            ("gate", "rate") => fx.gate_rate_beats,
            ("gate", "duty") => fx.gate_duty,
            ("roll", "beats") => fx.roll_beats,
            ("crush", "bits") => fx.crush_bits,
            ("crush", "downsample") => fx.crush_downsample,
            ("drive", "amount") => fx.drive_amount,
            ("flanger", "rate") => fx.flanger_rate_hz,
            ("flanger", "feedback") => fx.flanger_feedback,
            ("phaser", "rate") => fx.phaser_rate_hz,
            ("phaser", "feedback") => fx.phaser_feedback,
            ("chorus", "rate") => fx.chorus_rate_hz,
            ("chorus", "depth") => fx.chorus_depth_ms,
            ("duck", "rate") => fx.duck_rate_beats,
            ("duck", "release") => fx.duck_release,
            ("autopan", "rate") => fx.autopan_rate_beats,
            ("tremolo", "rate") => fx.tremolo_rate_beats,
            ("shimmer", "beats") => fx.shimmer_beats,
            ("shimmer", "feedback") => fx.shimmer_feedback,
            ("riser", "res") => fx.riser_res,
            ("riser", "style") => fx.riser_style,
            ("riser", "pitch") => fx.riser_pitch,
            ("riser", "range") => fx.riser_range,
            ("lpf", "res") => fx.lpf_res,
            ("hpf", "res") => fx.hpf_res,
            _ => 0.0,
        },
        ParamTarget::BusParam { bus, param } => match (bus.as_str(), param.as_str()) {
            ("echo", "time" | "beats") => fx.echo_beats,
            ("echo", "feedback") => fx.echo_feedback,
            ("echo", "damping") => fx.echo_damping,
            ("reverb", "size") => fx.reverb_size,
            ("reverb", "damping") => fx.reverb_damping,
            _ => 0.0,
        },
        _ => 0.0,
    }
}

fn bind_template_args(
    tpl: &TemplateDecl,
    app: &ApplyTemplateStmt,
    parent_ctx: &EvalContext,
    call_id: NodeId,
    span: Span,
) -> Result<EvalContext, DslError> {
    if parent_ctx.templates.contains(&app.template_name) {
        return Err(compile_error(span, format!("template '{}' applies itself", app.template_name)));
    }
    if parent_ctx.templates.len() >= MAX_TEMPLATE_DEPTH {
        return Err(compile_error(span, format!("templates apply templates more than {MAX_TEMPLATE_DEPTH} deep")));
    }
    // Parameters are bound to values, never to expressions: each is evaluated once, here, so a
    // name means what it meant where it was written and can never refer to itself.
    //
    // An argument is read where the template is applied, in the caller's scope (so
    // `apply t(bars = bars)` passes the caller's `bars`).
    let mut vars: HashMap<String, Expr> = HashMap::new();
    for arg in &app.args {
        let value = bind_value(&arg.value, &[&parent_ctx.vars])?;
        vars.insert(arg.name.clone(), value);
    }
    // A default is read in the template's own scope: the parameters bound so far, and only then
    // the caller's names (so `template mid(len = bars)` applied from a template with `bars = 8`
    // gets 8, and an inner template's own `bars` default can't change it).
    for p in &tpl.params {
        if let Some(def) = &p.default
            && !vars.contains_key(&p.name)
        {
            let value = bind_value(def, &[&vars, &parent_ctx.vars])?;
            vars.insert(p.name.clone(), value);
        }
    }
    // The body sees only the template's parameters: the caller's other names don't leak in.
    let mut templates = parent_ctx.templates.clone();
    templates.push(app.template_name.clone());
    Ok(EvalContext {
        vars,
        anchor_beat: parent_ctx.anchor_beat,
        template_call_id: Some(call_id),
        song: parent_ctx.song.clone(),
        templates,
        budget: parent_ctx.budget.clone(),
    })
}

/// A template parameter's value: a number with its unit, a string, or a bare name (a deck, a
/// curve, a mode) that no scope in `scopes` (searched in order) binds.
fn bind_value(expr: &Spanned<Expr>, scopes: &[&HashMap<String, Expr>]) -> Result<Expr, DslError> {
    match &expr.node {
        Expr::StringLit(_) => Ok(expr.node.clone()),
        Expr::Ident(name) => Ok(scopes.iter().find_map(|s| s.get(name)).cloned().unwrap_or_else(|| expr.node.clone())),
        _ => {
            let scope = scopes.iter().rev().fold(HashMap::new(), |mut acc, s| {
                acc.extend(s.iter().map(|(k, v)| (k.clone(), v.clone())));
                acc
            });
            let q = eval_qty(expr, &scope)?;
            Ok(Expr::Number(q.v, q.dim.unit()))
        }
    }
}

/// Song effects act on the song's own deck, so they cannot name a deck, a bus, the
/// crossfader or the mix tempo.
fn reject_global_target_in_song(t: &TargetExpr, ctx: &EvalContext, span: Span) -> Result<(), DslError> {
    if ctx.song.is_none() {
        return Ok(());
    }
    let msg = match t {
        TargetExpr::SongField { .. } => return Ok(()),
        TargetExpr::DeckField { path, .. } => format!(
            "inside a song, effects apply to the song's own deck: write `{}` without `deck[..]`",
            path.join(".")
        ),
        TargetExpr::Tempo => "tempo belongs to the whole mix: set it outside songs".to_string(),
        TargetExpr::Crossfader | TargetExpr::BusField { .. } => {
            "the crossfader and buses belong to the whole mix: automate them outside songs".to_string()
        }
    };
    Err(compile_error(span, msg))
}

fn resolve_target(t: &TargetExpr, ctx: &EvalContext, span: Span) -> Result<ParamTarget, DslError> {
    reject_global_target_in_song(t, ctx, span)?;
    match t {
        TargetExpr::Tempo => Ok(ParamTarget::MasterTempoBpm),
        TargetExpr::Crossfader => Ok(ParamTarget::Crossfader),
        TargetExpr::SongField { path } => match &ctx.song {
            Some(song) => deck_param(song.deck.clone(), path, span),
            None => Err(compile_error(
                span,
                format!(
                    "`{0}` has no deck here: write `deck[A].{0}`, or put it inside a song's `play` block",
                    path.join(".")
                ),
            )),
        },
        TargetExpr::DeckField { deck, path } => {
            let deck_name = match deck {
                ExprOrIdent::Ident(id) => match ctx.vars.get(id) {
                    Some(Expr::Ident(v)) => v.clone(),
                    _ => id.clone(),
                },
            };
            deck_param(deck_name, path, span)
        }
        TargetExpr::BusField { bus, path } => {
            let bus_name = match bus {
                ExprOrIdent::Ident(id) => id.clone(),
            };
            Ok(ParamTarget::BusParam { bus: bus_name, param: path.join(".") })
        }
    }
}

fn deck_param(deck_name: String, path: &[String], span: Span) -> Result<ParamTarget, DslError> {
    let joined = path.join(".");
    match joined.as_str() {
        "fader" => Ok(ParamTarget::DeckFader { deck: deck_name }),
        "gain" => Ok(ParamTarget::DeckGain { deck: deck_name }),
        "eq.low" => Ok(ParamTarget::DeckEq { deck: deck_name, band: EqBand::Low }),
        "eq.mid" => Ok(ParamTarget::DeckEq { deck: deck_name, band: EqBand::Mid }),
        "eq.high" => Ok(ParamTarget::DeckEq { deck: deck_name, band: EqBand::High }),
        "stem.vocals" | "vocals" => Ok(ParamTarget::DeckStem { deck: deck_name, stem: StemKind::Vocals }),
        "stem.drums" | "drums" => Ok(ParamTarget::DeckStem { deck: deck_name, stem: StemKind::Drums }),
        "stem.bass" | "bass" => Ok(ParamTarget::DeckStem { deck: deck_name, stem: StemKind::Bass }),
        "stem.other" | "other" => Ok(ParamTarget::DeckStem { deck: deck_name, stem: StemKind::Other }),
        "filter.cutoff" => Ok(ParamTarget::DeckFilter { deck: deck_name, param: FilterParam::CutoffHz }),
        "filter.resonance" => Ok(ParamTarget::DeckFilter { deck: deck_name, param: FilterParam::ResonanceQ }),
        "filter.mix" => Ok(ParamTarget::DeckFilter { deck: deck_name, param: FilterParam::Mix }),
        "filter.mode" => Ok(ParamTarget::DeckFilterMode { deck: deck_name }),
        s if s.starts_with("send.") => {
            Ok(ParamTarget::DeckSend { deck: deck_name, bus: s.trim_start_matches("send.").to_string() })
        }
        "color_filter" => {
            Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "color_filter".into(), param: "amount".into() })
        }
        "pan" => Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "pan".into(), param: "amount".into() }),
        "gate.mix" => Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "gate".into(), param: "mix".into() }),
        "crush.mix" => Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "crush".into(), param: "mix".into() }),
        "drive.mix" => Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "drive".into(), param: "mix".into() }),
        "flanger.mix" => {
            Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "flanger".into(), param: "mix".into() })
        }
        "roll.active" => {
            Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "roll".into(), param: "active".into() })
        }
        "echo.time" => Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "echo".into(), param: "time".into() }),
        "lpf" | "lpf.mix" => {
            Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "lpf".into(), param: "mix".into() })
        }
        "hpf" | "hpf.mix" => {
            Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: "hpf".into(), param: "mix".into() })
        }
        "pitch.shift" | "phaser.mix" | "chorus.mix" | "duck.mix" | "autopan.mix" | "tremolo.mix" | "riser.mix"
        | "lpf.res" | "hpf.res" | "echo.feedback" | "echo.damping" | "gate.rate" | "gate.duty" | "roll.beats"
        | "crush.bits" | "crush.downsample" | "drive.amount" | "flanger.rate" | "flanger.feedback" | "phaser.rate"
        | "phaser.feedback" | "chorus.rate" | "chorus.depth" | "duck.rate" | "duck.release" | "autopan.rate"
        | "tremolo.rate" | "shimmer.beats" | "shimmer.feedback" | "riser.res" | "riser.style" | "riser.pitch"
        | "riser.range" => {
            let (fx, param) = joined.split_once('.').unwrap_or((joined.as_str(), ""));
            Ok(ParamTarget::DeckInsertFx { deck: deck_name, fx_id: fx.to_string(), param: param.to_string() })
        }
        _ => Err(DslError::Compile {
            start: span.start,
            end: span.end,
            msg: format!("unknown deck parameter '{joined}'"),
        }),
    }
}

fn eval_time_beat(te: &Spanned<TimeExpr>, ctx: &EvalContext, tempo_map: &TempoMap) -> Result<f64, DslError> {
    // Inside a song, `bar X.Y` and `Nb` are on the song's own beat grid.
    let zero = ctx.song.as_ref().map_or(0.0, |s| s.zero_beat);
    let in_song_seconds =
        || compile_error(te.span, "inside a song, times are on the song's beat grid: use `Nb`, `bar X.Y` or `+Nb`");
    match &te.node {
        TimeExpr::BarBeat(bar, beat) => Ok(zero + (bar - 1.0) * 4.0 + (beat - 1.0)),
        TimeExpr::RelativeBeats(expr) => match eval_time(expr, &ctx.vars)? {
            Qty { v, dim: Dim::Plain | Dim::Beats } => Ok(ctx.anchor_beat + v),
            // `+10s`: ten seconds after the anchor, through the tempo map.
            Qty { v, .. } if ctx.song.is_none() => {
                Ok(tempo_map.seconds_to_beat(tempo_map.beat_to_seconds(ctx.anchor_beat) + v))
            }
            _ => Err(in_song_seconds()),
        },
        TimeExpr::AbsoluteBeats(expr) => match eval_time(expr, &ctx.vars)? {
            Qty { v, dim: Dim::Plain | Dim::Beats } => Ok(zero + v),
            Qty { v, .. } if ctx.song.is_none() => Ok(tempo_map.seconds_to_beat(v)),
            _ => Err(in_song_seconds()),
        },
        TimeExpr::Seconds(_) if ctx.song.is_some() => Err(in_song_seconds()),
        TimeExpr::Seconds(sec) => Ok(tempo_map.seconds_to_beat(*sec)),
    }
}

/// A time's value: beats (or a plain number, read as beats) or seconds.
fn eval_time(expr: &Spanned<Expr>, vars: &HashMap<String, Expr>) -> Result<Qty, DslError> {
    let q = eval_qty(expr, vars)?;
    match q.dim {
        Dim::Plain | Dim::Beats | Dim::Seconds => Ok(q),
        other => Err(compile_error(
            expr.span,
            format!("a time is in beats (`16b`) or seconds (`10s`), not {}", other.describe()),
        )),
    }
}

/// What a value measures, once its unit is applied: `50%` is the plain number 0.5 and `2kHz`
/// is 2000 hertz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dim {
    Plain,
    Beats,
    Seconds,
    Db,
    Hz,
}

impl Dim {
    fn describe(self) -> &'static str {
        match self {
            Dim::Plain => "a plain number",
            Dim::Beats => "beats (`16b`)",
            Dim::Seconds => "seconds (`10s`)",
            Dim::Db => "decibels (`-6dB`)",
            Dim::Hz => "hertz (`800Hz`)",
        }
    }

    /// The unit that writes a value of this kind back as an [`Expr::Number`].
    fn unit(self) -> Unit {
        match self {
            Dim::Plain => Unit::None,
            Dim::Beats => Unit::Beats,
            Dim::Seconds => Unit::Seconds,
            Dim::Db => Unit::Db,
            Dim::Hz => Unit::Hz,
        }
    }
}

/// A value and what it measures.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Qty {
    v: f64,
    dim: Dim,
}

/// `expr`'s value, refused unless it measures one of `accept`. `what` names the value in the
/// error (`"cue_in"`).
fn eval_as(expr: &Spanned<Expr>, vars: &HashMap<String, Expr>, accept: &[Dim], what: &str) -> Result<f64, DslError> {
    let q = eval_qty(expr, vars)?;
    if accept.contains(&q.dim) {
        return Ok(q.v);
    }
    let wanted: Vec<&str> = accept.iter().map(|d| d.describe()).collect();
    Err(compile_error(expr.span, format!("{what} takes {}, not {}", wanted.join(" or "), q.dim.describe())))
}

/// A plain number (a BPM, a count, a level): any unit is refused.
fn eval_number(expr: &Spanned<Expr>, vars: &HashMap<String, Expr>, what: &str) -> Result<f64, DslError> {
    eval_as(expr, vars, &[Dim::Plain], what)
}

fn eval_qty(expr: &Spanned<Expr>, vars: &HashMap<String, Expr>) -> Result<Qty, DslError> {
    eval_raw_qty(&expr.node, expr.span, vars, 0)
}

fn eval_raw_qty(expr: &Expr, span: Span, vars: &HashMap<String, Expr>, depth: u32) -> Result<Qty, DslError> {
    if depth > MAX_EVAL_DEPTH {
        return Err(compile_error(span, "this value nests too deeply"));
    }
    match expr {
        Expr::Number(n, unit) => Ok(number_qty(*n, unit)),
        // Template parameters are bound to values (see `bind_template_args`), never to other
        // expressions, so a name is looked up once and never refers to itself.
        Expr::Ident(name) => match vars.get(name) {
            Some(Expr::Number(n, unit)) => Ok(number_qty(*n, unit)),
            Some(Expr::Ident(bound)) => Err(compile_error(span, format!("'{name}' is `{bound}`, not a number"))),
            Some(_) => Err(compile_error(span, format!("'{name}' is not a number"))),
            None => Err(compile_error(span, format!("unbound numeric identifier '{name}'"))),
        },
        Expr::Neg(inner) => {
            let q = eval_raw_qty(&inner.node, inner.span, vars, depth + 1)?;
            Ok(Qty { v: -q.v, dim: q.dim })
        }
        Expr::Binary(l, op, r) => {
            let a = eval_raw_qty(&l.node, l.span, vars, depth + 1)?;
            let b = eval_raw_qty(&r.node, r.span, vars, depth + 1)?;
            let mismatch = |verb: &str| {
                compile_error(span, format!("cannot {verb} {} and {}", a.dim.describe(), b.dim.describe()))
            };
            // A plain number takes the other side's unit (`bars*0.5b`, `1 + 3*4b`).
            let joined = |verb: &str| match (a.dim, b.dim) {
                (x, y) if x == y => Ok(x),
                (Dim::Plain, y) => Ok(y),
                (x, Dim::Plain) => Ok(x),
                _ => Err(mismatch(verb)),
            };
            Ok(match op {
                BinOp::Add => Qty { v: a.v + b.v, dim: joined("add")? },
                BinOp::Sub => Qty { v: a.v - b.v, dim: joined("subtract")? },
                BinOp::Mul => match (a.dim, b.dim) {
                    (Dim::Plain, dim) | (dim, Dim::Plain) => Qty { v: a.v * b.v, dim },
                    _ => return Err(mismatch("multiply")),
                },
                BinOp::Div => {
                    let dim = match (a.dim, b.dim) {
                        (x, Dim::Plain) => x,
                        (x, y) if x == y => Dim::Plain,
                        _ => return Err(mismatch("divide")),
                    };
                    if b.v.abs() < 1e-12 {
                        return Err(compile_error(span, "division by zero"));
                    }
                    Qty { v: a.v / b.v, dim }
                }
            })
        }
        Expr::StringLit(_) => Err(compile_error(span, "expected number, got string")),
    }
}

/// A literal's value: percentages become fractions and kilohertz hertz.
fn number_qty(n: f64, unit: &Unit) -> Qty {
    match unit {
        Unit::None => Qty { v: n, dim: Dim::Plain },
        Unit::Percent => Qty { v: n * 0.01, dim: Dim::Plain },
        Unit::Beats => Qty { v: n, dim: Dim::Beats },
        Unit::Seconds => Qty { v: n, dim: Dim::Seconds },
        Unit::Db => Qty { v: n, dim: Dim::Db },
        Unit::Hz => Qty { v: n, dim: Dim::Hz },
        Unit::Khz => Qty { v: n * 1000.0, dim: Dim::Hz },
    }
}

/// What a parameter's value measures, for checking and converting the units written for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParamUnit {
    /// A plain number: a mix amount, a feedback, a BPM, semitones.
    Plain,
    /// A linear gain (fader, EQ band, stem, send): `-6dB` is converted to about 0.5.
    Gain,
    /// Decibels (the deck's gain trim).
    Db,
    /// Beats (echo time, gate rate).
    Beats,
    /// Hertz (filter cutoff, modulation rates).
    Hz,
}

impl ParamUnit {
    fn accepts(self) -> &'static [Dim] {
        match self {
            ParamUnit::Plain => &[Dim::Plain],
            ParamUnit::Gain | ParamUnit::Db => &[Dim::Plain, Dim::Db],
            ParamUnit::Beats => &[Dim::Plain, Dim::Beats],
            ParamUnit::Hz => &[Dim::Plain, Dim::Hz],
        }
    }

    /// An effect setting's unit, from the field it is stored in (`gate_rate_beats`).
    fn of_fx_field(field: &str) -> Self {
        if field.ends_with("_beats") {
            ParamUnit::Beats
        } else if field.ends_with("_hz") {
            ParamUnit::Hz
        } else {
            ParamUnit::Plain
        }
    }

    fn of(target: &ParamTarget) -> Self {
        match target {
            ParamTarget::DeckGain { .. } => ParamUnit::Db,
            ParamTarget::DeckFader { .. }
            | ParamTarget::DeckEq { .. }
            | ParamTarget::DeckStem { .. }
            | ParamTarget::DeckSend { .. } => ParamUnit::Gain,
            ParamTarget::DeckFilter { param: FilterParam::CutoffHz, .. } => ParamUnit::Hz,
            ParamTarget::DeckInsertFx { fx_id, param, .. } => {
                let name = format!("{fx_id}.{param}");
                mix_types::FX_SETTINGS
                    .iter()
                    .find(|s| s.param == Some(name.as_str()))
                    .map_or(ParamUnit::Plain, |s| ParamUnit::of_fx_field(s.field))
            }
            ParamTarget::BusParam { bus, param } if bus == "echo" && matches!(param.as_str(), "time" | "beats") => {
                ParamUnit::Beats
            }
            _ => ParamUnit::Plain,
        }
    }

    /// `expr`'s value for a parameter of this unit.
    fn eval(self, expr: &Spanned<Expr>, vars: &HashMap<String, Expr>, what: &str) -> Result<f64, DslError> {
        let q = eval_qty(expr, vars)?;
        if self == ParamUnit::Gain && q.dim == Dim::Db {
            return Ok(10f64.powf(q.v / 20.0));
        }
        eval_as(expr, vars, self.accepts(), what)
    }
}

fn eval_pitch_mode(expr: &Spanned<Expr>) -> Result<PitchMode, DslError> {
    match &expr.node {
        Expr::Ident(s) if s == "key_lock" => Ok(PitchMode::KeyLock),
        Expr::Ident(s) if s == "vinyl_warp" => Ok(PitchMode::VinylWarp),
        _ => Err(DslError::Compile {
            start: expr.span.start,
            end: expr.span.end,
            msg: "expected pitch_mode 'key_lock' or 'vinyl_warp'".into(),
        }),
    }
}

fn eval_sync_mode(expr: &Spanned<Expr>) -> Result<SyncMode, DslError> {
    match &expr.node {
        Expr::Ident(s) if s == "beatmatched" => Ok(SyncMode::Beatmatched),
        Expr::Ident(s) if s == "free_run" => Ok(SyncMode::FreeRun),
        _ => Err(DslError::Compile {
            start: expr.span.start,
            end: expr.span.end,
            msg: "expected sync_mode 'beatmatched' or 'free_run'".into(),
        }),
    }
}

fn eval_param_value(target: &ParamTarget, expr: &Spanned<Expr>, vars: &HashMap<String, Expr>) -> Result<f64, DslError> {
    if matches!(target, ParamTarget::DeckFilterMode { .. })
        && let Expr::Ident(s) = &expr.node
    {
        let mode = match s.as_str() {
            "bypass" => FilterMode::Bypass,
            "lpf" => FilterMode::LowPass,
            "hpf" => FilterMode::HighPass,
            "bpf" => FilterMode::BandPass,
            "notch" => FilterMode::Notch,
            _ => {
                return Err(DslError::Compile {
                    start: expr.span.start,
                    end: expr.span.end,
                    msg: format!("unknown filter mode '{s}'"),
                });
            }
        };
        return Ok(mode as u8 as f64);
    }
    ParamUnit::of(target).eval(expr, vars, "this parameter")
}

/// A ramp leg's `curve ...`, linear when it has none.
fn curve_type(curve: Option<&Spanned<String>>) -> Result<CurveType, DslError> {
    curve.map_or(Ok(CurveType::Linear), |c| parse_curve_type(&c.node, c.span))
}

/// The curve `raw` names; errors point at `span`, the curve as written.
fn parse_curve_type(raw: &str, span: Span) -> Result<CurveType, DslError> {
    if let Some((base, rest)) = raw.split_once('(')
        && let Some(arg) = rest.strip_suffix(')')
    {
        let tension =
            arg.trim().parse::<f64>().map_err(|_| compile_error(span, format!("invalid curve tension in '{raw}'")))?;
        if !tension.is_finite() || tension <= 0.0 {
            return Err(compile_error(span, format!("curve tension must be positive in '{raw}'")));
        }
        return match base.trim() {
            "s_curve" => {
                if (tension - 1.0).abs() < 1e-6 {
                    Ok(CurveType::Linear)
                } else {
                    Ok(CurveType::SCurveWeighted { tension })
                }
            }
            "exp" => Ok(CurveType::Exponential { tension }),
            "log" => Ok(CurveType::Logarithmic { tension }),
            other => Err(compile_error(span, format!("curve type '{other}' does not accept a tension argument"))),
        };
    }
    match raw {
        "linear" => Ok(CurveType::Linear),
        "s_curve" => Ok(CurveType::SCurve),
        "exp" => Ok(CurveType::Exponential { tension: 2.0 }),
        "log" => Ok(CurveType::Logarithmic { tension: 2.0 }),
        "step" => Ok(CurveType::Step),
        other => Err(compile_error(span, format!("unknown curve type '{other}'"))),
    }
}

#[cfg(test)]
mod tests {

    /// Parses and compiles with no tracks.
    fn compile_src(src: &str) -> Result<CompiledMix, DslError> {
        compile_script(&crate::parse_script(src)?, &HashMap::new())
    }

    #[test]
    fn recursive_and_self_referring_templates_are_errors_not_crashes() {
        for src in [
            "template t() { apply t() }\ntimeline { apply t() }",
            "template a() { apply b() }\ntemplate b() { apply a() }\ntimeline { apply a() }",
            "template t(x = 1) { set deck[A].fader = x at 0b }\ntimeline { apply t(x = x) }",
            "template t(a = b, b = a) { set deck[A].fader = a at 0b }\ntimeline { apply t() }",
        ] {
            assert!(matches!(compile_src(src), Err(DslError::Compile { .. })), "{src}");
        }
    }

    #[test]
    fn arguments_are_read_where_the_template_is_applied() {
        // CORE-9: `bars` in the argument is outer's (8), not inner's default (4).
        let src = "template inner(len, bars = 4) { ramp deck[A].fader from 0% at +0b to 100% at +len*1b }\n\
                   template outer(bars) { apply inner(len = bars * 2) }\n\
                   timeline { apply outer(bars = 8) }";
        let mix = compile_src(src).unwrap();
        let fader = mix.automations.iter().find(|a| matches!(a.target, ParamTarget::DeckFader { .. })).unwrap();
        let last = fader.keyframes.last().unwrap();
        assert!((last.time.beat - 16.0).abs() < 1e-9, "ends at {}", last.time.beat);
    }

    #[test]
    fn parameters_are_values_bound_where_they_are_written() {
        // CORE-9: mid's default `bars` is outer's 8 when mid is bound; inner's own `bars = 4`
        // default must not change what `len` already is.
        let src = "template inner(len, bars = 4) { ramp deck[A].fader from 0% at +0b to 100% at +len*1b }\n\
                   template mid(len = bars) { apply inner(len = len) }\n\
                   template outer(bars) { apply mid() }\n\
                   timeline { apply outer(bars = 8) }";
        let mix = compile_src(src).unwrap();
        let fader = mix.automations.iter().find(|a| matches!(a.target, ParamTarget::DeckFader { .. })).unwrap();
        assert!((fader.keyframes.last().unwrap().time.beat - 8.0).abs() < 1e-9);

        // A default may use the parameters before it.
        let src = "template t(bars, len = bars * 2) { set deck[A].fader = 0% at +len*1b }\n\
                   timeline { apply t(bars = 3) }";
        assert!((compile_src(src).unwrap().automations[0].keyframes[0].time.beat - 6.0).abs() < 1e-9);

        // The caller's names don't leak into a template's body.
        let src = "template inner() { set deck[A].fader = 0% at +bars*1b }\n\
                   template outer(bars) { apply inner() }\n\
                   timeline { apply outer(bars = 8) }";
        let err = compile_src(src).unwrap_err();
        assert!(err.to_string().contains("bars"), "{err}");
    }

    /// The keyframe beats and values of the first automation track.
    fn first_points(src: &str) -> Vec<(f64, f64)> {
        let mix = compile_src(src).unwrap_or_else(|e| panic!("{e}\n{src}"));
        mix.automations[0].keyframes.iter().map(|k| (k.time.beat, k.value)).collect()
    }

    #[test]
    fn units_are_checked_and_converted_not_ignored() {
        // CORE-8: seconds after an anchor go through the tempo map (120 BPM: 10 s is 20 beats).
        let pts = first_points("set { initial_bpm = 120 }\ntimeline { at 64b { set deck[A].fader = 0% at +10s } }");
        assert!((pts[0].0 - 84.0).abs() < 1e-9, "{pts:?}");
        let pts = first_points("set { initial_bpm = 120 }\ntimeline { set deck[A].fader = 0% at (10s + 5s) }");
        assert!((pts[0].0 - 30.0).abs() < 1e-9, "{pts:?}");
        // A fader is a linear gain: -6 dB is about half.
        let pts = first_points("timeline { set deck[A].fader = -6dB at 0b }");
        assert!((pts[0].1 - 10f64.powf(-6.0 / 20.0)).abs() < 1e-12, "{pts:?}");
        // The deck gain is in decibels already.
        let pts = first_points("timeline { set deck[A].gain = -6dB at 0b }");
        assert!((pts[0].1 + 6.0).abs() < 1e-12, "{pts:?}");
        let pts = first_points("timeline { set deck[A].filter.cutoff = 2kHz at 0b }");
        assert!((pts[0].1 - 2000.0).abs() < 1e-9, "{pts:?}");

        let track = "track a \"a.flac\" { bpm = 120 }\n";
        for (body, culprit) in [
            ("timeline { play a on deck A at 0b { cue_in = 30s } }", "30s"),
            ("timeline { play a on deck A at 0b { duration = 1:30 } }", "1:30"),
            ("timeline { play a on deck A at 0b { duration = 64b set fader = 0% at +2s } }", "2s"),
            ("timeline { set deck[A].fader = 50% + 2b at 0b }", "50% + 2b"),
            ("timeline { set deck[A].fader = 2b * 2b at 0b }", "2b * 2b"),
            ("timeline { set deck[A].fader = 0% at 4dB }", "4dB"),
            ("timeline { set deck[A].pan = -6dB at 0b }", "-6dB"),
            ("timeline { set deck[A].filter.cutoff = 10s at 0b }", "10s"),
            ("timeline { ramp tempo from 120s at 0b to 124 at 4b }", "120s"),
            ("set { initial_bpm = 120b }", "120b"),
        ] {
            let src = format!("{track}{body}");
            let Err(DslError::Compile { start, end, msg }) = compile_src(&src) else {
                panic!("accepted {body}");
            };
            assert_eq!(&src[start..end], culprit, "{msg}");
        }
        let downbeat = |d: &str| {
            let src = format!("track a \"a.flac\" {{ bpm = 120 downbeat = {d} }}");
            compile_src(&src).map(|m| m.tracks["a"].beatgrid.first_downbeat_sec)
        };
        assert_eq!(downbeat("0.5s"), Ok(0.5));
        assert_eq!(downbeat("0.5"), Ok(0.5), "a plain number is seconds");
        assert!(downbeat("1b").is_err());
    }

    #[test]
    fn exponential_expansion_stops_at_the_budget() {
        let mut src = String::from("template t0() { set deck[A].fader = 50% at 0b }\n");
        // Ten levels of eight: 8^10 statements from under a kilobyte.
        for n in 1..=10 {
            src.push_str(&format!("template t{n}() {{ {} }}\n", format!("apply t{}() ", n - 1).repeat(8)));
        }
        src.push_str("timeline { apply t10() }");
        let started = std::time::Instant::now();
        let err = compile_src(&src).unwrap_err();
        assert!(err.to_string().contains("too many statements"), "{err}");
        assert!(started.elapsed().as_secs() < 30);
    }

    #[test]
    fn numbers_out_of_range_are_errors() {
        for src in [
            "set { sample_rate = 0 }",
            "set { sample_rate = -44100 }",
            "set { initial_bpm = 0 }",
            "set { initial_bpm = 100000 }",
            "track a \"a.flac\" { bpm = 0 }",
            "set { target_lufs = 5 }",
        ] {
            assert!(matches!(compile_src(src), Err(DslError::Compile { .. })), "{src}");
        }
        let huge = format!("set {{ initial_bpm = 1{} }}", "0".repeat(400));
        assert!(crate::parse_script(&huge).is_err(), "a number too big for f64 is not infinity");
    }

    #[test]
    fn deep_nesting_is_a_parse_error() {
        for src in [
            format!("set {{ initial_bpm = {}120{} }}", "(".repeat(100_000), ")".repeat(100_000)),
            format!("set {{ initial_bpm = {}120 }}", "-".repeat(100_000)),
            format!("timeline {{ {} }}", "at 0b { ".repeat(100_000)),
        ] {
            assert!(matches!(crate::parse_script(&src), Err(DslError::Parse { .. })));
        }
    }

    use super::*;
    use crate::parser::parse_script;

    #[test]
    fn curve_and_tempo_errors_point_at_their_source() {
        // CORE-15: these were all reported at bytes 0..0 (line 1 in the GUI).
        for (src, culprit) in [
            ("timeline {\n  ramp deck[A].fader from 0% at 0b to 100% at 4b curve bogus\n}", "bogus"),
            ("timeline {\n  ramp deck[A].fader from 0% at 0b to 100% at 4b curve step(2)\n}", "step(2)"),
            ("timeline {\n  ramp deck[A].fader from 0% at 0b to 100% at 4b curve exp(0)\n}", "exp(0)"),
            ("timeline {\n  ramp tempo from 120 at 0b to 124 at 4b curve wobble\n}", "wobble"),
        ] {
            let Err(DslError::Compile { start, end, .. }) = compile_src(src) else { panic!("accepted {src}") };
            assert_eq!(&src[start..end], culprit);
        }
        let span = Span { start: 10, end: 20 };
        let ramp = TempoRamp { b0: 4.0, b1: 4.0, v0: 120.0, v1: 124.0, kind: TempoCurveKind::Linear, span };
        let err = build_tempo_map(120.0, &[ramp]).unwrap_err();
        assert!(matches!(err, DslError::Compile { start: 10, end: 20, .. }), "{err}");
    }

    #[test]
    fn long_operator_chains_fail_cleanly_on_a_small_stack() {
        // SEC-2: the app compiles on tokio worker threads with 2 MiB stacks.
        let result = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let chain = format!("set {{ initial_bpm = 1{} }}", "+1".repeat(100_000));
                let long = compile_src(&chain).map(|_| ());
                let mixed = format!("set {{ initial_bpm = 2{} }}", "*1-0".repeat(50_000));
                let mixed = compile_src(&mixed).map(|_| ());
                let ok = format!("set {{ initial_bpm = 100{} }}", "+1".repeat(20));
                (long, mixed, compile_src(&ok).map(|m| m.initial_bpm))
            })
            .unwrap()
            .join()
            .expect("no stack overflow");
        assert!(matches!(result.0, Err(DslError::Parse { .. })), "{:?}", result.0);
        assert!(matches!(result.1, Err(DslError::Parse { .. })), "{:?}", result.1);
        assert_eq!(result.2, Ok(120.0));
    }

    #[test]
    fn compiles_templates_presets_tempo_ramps_and_automations() {
        let src = r#"
            set { sample_rate = 48000 initial_bpm = 124.0 }
            track t1 "a.flac" { bpm = 124.0 }
            track t2 "b.flac" { bpm = 126.0 }
            preset warm_hpf : filter { mode = hpf resonance = 0.35 }
            template bass_swap(from_deck, to_deck, bars = 16) {
                ramp deck[to_deck].fader from 0% at +0b to 100% at +bars*0.5b curve s_curve
                ramp deck[from_deck].eq.low from 100% at +bars*0.5b-1b to 0% at +bars*0.5b+1b curve linear
            }
            timeline {
                play t1 on deck A at bar 1.1 { duration = 64b }
                play t2 on deck B at bar 13.1 { duration = 64b }
                at bar 13.1 {
                    apply bass_swap(from_deck = A, to_deck = B, bars = 16)
                    ramp tempo from 124.0 at +0b to 126.0 at +16b curve s_curve
                    use preset warm_hpf on deck B
                }
            }
        "#;
        let ast = parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();

        assert_eq!(mix.placements.len(), 2);
        assert_eq!(mix.markers.len(), 2);
        assert!((mix.tempo_map.bpm_at_beat(48.0) - 124.0).abs() < 1e-6);
        assert!((mix.tempo_map.bpm_at_beat(56.0) - 125.0).abs() < 1e-6);
        assert!((mix.tempo_map.bpm_at_beat(64.0) - 126.0).abs() < 1e-6);
        assert!(mix.automations.iter().any(|a| a.target == ParamTarget::DeckFader { deck: "B".into() }));
        assert!(
            mix.automations.iter().any(|a| a.target == ParamTarget::DeckEq { deck: "A".into(), band: EqBand::Low })
        );
    }

    #[test]
    fn set_mutes_in_one_transition_end_there_and_do_not_join_the_next() {
        let src = r#"
            set { sample_rate = 48000 initial_bpm = 120.0 }
            track t1 "a.flac" { bpm = 120.0 }
            timeline {
                play t1 on deck A at 0b { duration = 512b }
                at 0b {
                    set deck[A].stem.drums = 0% at 0b
                    set deck[A].stem.drums = 0% at 32b
                }
                at 256b {
                    set deck[A].stem.drums = 0% at 256b
                    set deck[A].stem.drums = 0% at 288b
                }
                set deck[A].fader = 50% at 300b
                set deck[A].fader = 50% at 400b
            }
        "#;
        let ast = parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();
        let track = |t: ParamTarget| mix.automations.iter().find(|a| a.target == t).unwrap();
        let at = |beat: f64| (beat * 24_000.0) as u64; // 120 bpm at 48 kHz
        let drums = track(ParamTarget::DeckStem { deck: "A".into(), stem: StemKind::Drums });
        assert_eq!(drums.evaluate_at_sample(at(16.0)), 0.0, "muted inside its transition");
        assert_eq!(drums.evaluate_at_sample(at(100.0)), 1.0, "back after it, not held to the next one");
        assert_eq!(drums.evaluate_at_sample(at(270.0)), 0.0);
        assert_eq!(drums.evaluate_at_sample(at(300.0)), 1.0);
        // Two sets written in the same place still join.
        let fader = track(ParamTarget::DeckFader { deck: "A".into() });
        assert_eq!(fader.evaluate_at_sample(at(350.0)), 0.5);
    }

    #[test]
    fn supports_up_to_4_decks_via_deck_count() {
        let src = r#"
            set { deck_count = 4 }
            track t1 "a.flac" { bpm = 128.0 }
            timeline {
                play t1 on deck C at bar 1.1 { duration = 16b }
            }
        "#;
        let ast = parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();
        assert_eq!(mix.decks, vec!["A", "B", "C", "D"]);
        assert_eq!(mix.placements[0].deck, "C");
    }

    #[test]
    fn set_param_keyframes_interpolate_linearly_for_reverb_and_continuous_fx() {
        let src = r#"
            set { sample_rate = 48000 initial_bpm = 120.0 }
            track t1 "a.flac" { bpm = 120.0 }
            timeline {
                play t1 on deck A at 0b { duration = 64b }
                set deck[A].send.reverb = 0% at 16b
                set deck[A].send.reverb = 80% at 32b
            }
        "#;
        let ast = parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();
        let rev = mix
            .automations
            .iter()
            .find(|a| a.target == ParamTarget::DeckSend { deck: "A".into(), bus: "reverb".into() })
            .unwrap();
        // At 120 BPM, 1 beat = 0.5s = 24,000 samples at 48kHz; beat 24 = 576,000 samples
        let mid_val = rev.evaluate_at_sample(24 * 24_000);
        assert!((mid_val - 0.40).abs() < 1e-6, "expected 0.40 halfway along reverb ramp, got {mid_val}");
    }

    #[test]
    fn compiles_effect_sub_parameters_defaults_and_automation() {
        let src = r#"
            set { sample_rate = 48000 initial_bpm = 120.0 gate_rate = 0.25 gate_duty = 30% reverb_size = 0.7 crush_bits = 4 }
            track t1 "a.flac" { bpm = 120.0 }
            timeline {
                play t1 on deck A at 0b { duration = 32b }
                set deck[A].gate.duty = 0.8 at 8b
            }
        "#;
        let ast = parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();
        assert!((mix.fx_defaults.gate_rate_beats - 0.25).abs() < 1e-9);
        assert!((mix.fx_defaults.gate_duty - 0.3).abs() < 1e-9);
        assert!((mix.fx_defaults.reverb_size - 0.7).abs() < 1e-9);
        assert!((mix.fx_defaults.crush_bits - 4.0).abs() < 1e-9);
        let duty = mix
            .automations
            .iter()
            .find(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "gate" && param == "duty"))
            .unwrap();
        assert!((duty.default_value - 0.3).abs() < 1e-9);
        assert!((duty.evaluate_at_sample(8 * 24_000) - 0.8).abs() < 1e-9);
    }

    #[test]
    fn compiles_echo_time_in_set_block_deck_and_bus() {
        let src = r#"
            set { sample_rate = 48000 initial_bpm = 120.0 echo_time = 0.5b }
            track t1 "a.flac" { bpm = 120.0 }
            timeline {
                play t1 on deck A at 0b { duration = 32b }
                set deck[A].echo.time = 0.25 at 8b
                set bus[echo].time = 1.0 at 16b
            }
        "#;
        let ast = parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();
        assert!((mix.default_echo_beats - 0.5).abs() < 1e-6);

        let deck_echo = mix
            .automations
            .iter()
            .find(|a| {
                matches!(
                    &a.target,
                    ParamTarget::DeckInsertFx { deck, fx_id, param }
                        if deck == "A" && fx_id == "echo" && param == "time"
                )
            })
            .unwrap();
        assert!((deck_echo.default_value - 0.5).abs() < 1e-6);
        assert!((deck_echo.evaluate_at_sample(0) - 0.5).abs() < 1e-6);
        assert!((deck_echo.evaluate_at_sample(8 * 24_000) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn auto_crossfades_tempo_across_overlapping_songs_unless_manual() {
        // Without per-song target_bpm overrides, master initial_bpm sets the default for all songs.
        let default_src = r#"
            set { initial_bpm = 128.0 }
            track t1 "a.flac" { bpm = 120.0 }
            track t2 "b.flac" { bpm = 136.0 }
            timeline {
                play t1 on deck A at bar 1.1 { duration = 32b }
                play t2 on deck B at bar 5.1 { duration = 32b }
            }
        "#;
        let default_mix = compile_script(&parse_script(default_src).unwrap(), &HashMap::new()).unwrap();
        assert_eq!(default_mix.tempo_mode, TempoMode::AutoCrossfade);
        assert!((default_mix.initial_bpm - 128.0).abs() < 1e-6);
        assert!((default_mix.tempo_map.bpm_at_beat(8.0) - 128.0).abs() < 1e-6);
        assert!((default_mix.tempo_map.bpm_at_beat(24.0) - 128.0).abs() < 1e-6);
        assert!((default_mix.tempo_map.bpm_at_beat(40.0) - 128.0).abs() < 1e-6);

        // Overriding target_bpm per song transitions smoothly across overlaps and back to master default.
        let auto_src = r#"
            set { initial_bpm = 120.0 }
            track t1 "a.flac" { bpm = 124.0 }
            track t2 "b.flac" { bpm = 126.0 }
            track t3 "c.flac" { bpm = 122.0 }
            timeline {
                play t1 on deck A at bar 1.1 { duration = 32b }
                play t2 on deck B at bar 5.1 { duration = 32b target_bpm = 130.0 }
                play t3 on deck A at 40b { duration = 32b }
            }
        "#;
        let auto_mix = compile_script(&parse_script(auto_src).unwrap(), &HashMap::new()).unwrap();
        assert_eq!(auto_mix.placements[0].target_bpm, None);
        assert_eq!(auto_mix.placements[1].target_bpm, Some(130.0));
        // Beat 8: t1 uses master 120; Beat 24: midpoint of 16..32 overlap = 125; Beat 36: t2 = 130.
        assert!((auto_mix.tempo_map.bpm_at_beat(8.0) - 120.0).abs() < 1e-6);
        assert!((auto_mix.tempo_map.bpm_at_beat(24.0) - 125.0).abs() < 1e-6);
        assert!((auto_mix.tempo_map.bpm_at_beat(36.0) - 130.0).abs() < 1e-6);
        // Beat 44: midpoint of 40..48 overlap back to t3 (master 120) = 125; Beat 56: 120.
        assert!((auto_mix.tempo_map.bpm_at_beat(44.0) - 125.0).abs() < 1e-6);
        assert!((auto_mix.tempo_map.bpm_at_beat(56.0) - 120.0).abs() < 1e-6);

        let manual_src = r#"
            set { initial_bpm = 126.0 tempo_mode = manual }
            track t1 "a.flac" { bpm = 120.0 }
            track t2 "b.flac" { bpm = 130.0 }
            timeline {
                play t1 on deck A at bar 1.1 { duration = 32b target_bpm = 120.0 }
                play t2 on deck B at bar 5.1 { duration = 32b target_bpm = 130.0 }
            }
        "#;
        let manual_mix = compile_script(&parse_script(manual_src).unwrap(), &HashMap::new()).unwrap();
        assert_eq!(manual_mix.tempo_mode, TempoMode::Manual);
        assert!((manual_mix.tempo_map.bpm_at_beat(24.0) - 126.0).abs() < 1e-6);
    }

    /// The audio follows a keyframe's sample and the GUI draws its beat; when the songs set a
    /// target_bpm other than `initial_bpm`, both must come from the target tempo, or effects play
    /// later (or earlier) than drawn, more so the later they are.
    #[test]
    fn effects_and_markers_are_timed_on_the_tempo_the_songs_set() {
        let sr = 44_100;
        let check = |src: &str| {
            let mix = compile_script(&parse_script(src).unwrap(), &HashMap::new()).unwrap();
            assert!(!mix.automations.is_empty());
            for track in &mix.automations {
                for kf in &track.keyframes {
                    let expected = mix.tempo_map.beat_to_sample(kf.time.beat, sr).round() as u64;
                    assert_eq!(kf.time.sample, expected, "{:?} at beat {}", track.target, kf.time.beat);
                }
            }
            for m in &mix.markers {
                assert!((m.start_sec - mix.tempo_map.beat_to_seconds(m.start_beat)).abs() < 1e-9);
            }
            mix
        };

        // One tempo throughout: 140 BPM from both songs' target_bpm overrides, not 128 BPM initial_bpm.
        let steady = check(
            r#"
            set { sample_rate = 44100 initial_bpm = 128.0 }
            track a "a.flac" { bpm = 140.0 }
            track b "b.flac" { bpm = 140.0 }
            timeline {
                play a on deck A at 0b {
                    duration = 364b
                    target_bpm = 140.0
                    set send.reverb = 0% at 184b
                    set send.reverb = 100% at 200b
                }
                play b on deck B at 200b { duration = 418b target_bpm = 140.0 }
                at 300b { set deck[B].eq.low = 0% at +0b }
            }
            "#,
        );
        assert!((steady.tempo_map.bpm_at_beat(0.0) - 140.0).abs() < 1e-9);
        let reverb = steady
            .automations
            .iter()
            .find(|t| matches!(&t.target, ParamTarget::DeckSend { bus, .. } if bus == "reverb"))
            .unwrap();
        // Beat 200 at 140 BPM is 85.714 s, not the 93.75 s it would be at 128 BPM.
        assert_eq!(reverb.keyframes[1].time.sample, (200.0 * 60.0 / 140.0 * sr as f64).round() as u64);

        // A tempo crossfade between song target_bpm overrides, plus non-overlapping gap transition.
        check(
            r#"
            set { sample_rate = 44100 initial_bpm = 100.0 }
            track a "a.flac" { bpm = 120.0 }
            track b "b.flac" { bpm = 130.0 }
            timeline {
                play a on deck A at bar 1.1 { duration = 64b target_bpm = 120.0 ramp fader from 100% at 40b to 0% at 60b }
                play b on deck B at bar 9.1 { duration = 64b target_bpm = 130.0 set eq.low = 0% at 8b }
            }
            "#,
        );

        // Gap between non-overlapping songs transitions smoothly before the next song starts.
        let gapped = check(
            r#"
            set { sample_rate = 44100 initial_bpm = 120.0 }
            track a "a.flac" { bpm = 120.0 }
            track b "b.flac" { bpm = 132.0 }
            timeline {
                play a on deck A at 0b { duration = 16b set fader = 100% at 0b }
                play b on deck B at 32b { duration = 16b target_bpm = 132.0 }
            }
            "#,
        );
        assert!((gapped.tempo_map.bpm_at_beat(16.0) - 120.0).abs() < 1e-6);
        assert!((gapped.tempo_map.bpm_at_beat(24.0) - 126.0).abs() < 1e-6);
        assert!((gapped.tempo_map.bpm_at_beat(32.0) - 132.0).abs() < 1e-6);
    }

    #[test]
    fn compiles_all_insert_fx_and_bus_params_and_rejects_invalid_scripts() {
        let src = r#"
            set { sample_rate = 48000 initial_bpm = 120.0 riser_style = 2.6 riser_pitch = -5 riser_range = 99 }
            track a "a.flac" { bpm = 120.0 }
            timeline {
                play a on deck A at 0b {
                    duration = 32b
                    set riser.style = 1 at 17b
                    set riser.pitch = 3 at 17b
                    set riser.range = 12 at 17b
                    set color_filter = -0.5 at 2b
                    set pan = 0.25 at 2b
                    set gate.mix = 100% at 4b
                    set gate.rate = 0.25b at 4b
                    set gate.duty = 50% at 4b
                    set crush.mix = 80% at 6b
                    set crush.bits = 6 at 6b
                    set crush.downsample = 4 at 6b
                    set drive.mix = 50% at 8b
                    set drive.amount = 4 at 8b
                    set flanger.mix = 60% at 10b
                    set flanger.rate = 0.5Hz at 10b
                    set flanger.feedback = 40% at 10b
                    set roll.active = 1 at 12b
                    set roll.beats = 0.25b at 12b
                    set echo.feedback = 55% at 14b
                    set echo.damping = 30% at 14b
                    set pitch.shift = 3 at 4b
                    set phaser.mix = 50% at 6b
                    set chorus.mix = 60% at 8b
                    set duck.mix = 75% at 10b
                    set autopan.mix = 40% at 12b
                    set tremolo.mix = 55% at 14b
                    set send.shimmer = 70% at 16b
                    set riser.mix = 90% at 18b
                    set lpf.mix = 45% at 18b
                    set hpf.mix = 35% at 19b
                    set stem.vocals = 0% at 20b
                    set drums = 50% at 21b
                }
                at 16b {
                    set bus[reverb].size = 80% at +0b
                    set bus[reverb].damping = 40% at +0b
                    set bus[echo].feedback = 60% at +0b
                }
            }
        "#;
        let mix = compile_script(&parse_script(src).unwrap(), &HashMap::new()).unwrap();
        assert!(mix.automations.iter().any(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "flanger" && param == "rate")));
        assert!(mix.automations.iter().any(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "pitch" && param == "shift")));
        assert!(mix.automations.iter().any(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "phaser" && param == "mix")));
        assert!(mix.automations.iter().any(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "chorus" && param == "mix")));
        assert!(mix.automations.iter().any(
            |a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "duck" && param == "mix")
        ));
        assert!(mix.automations.iter().any(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "autopan" && param == "mix")));
        assert!(mix.automations.iter().any(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "tremolo" && param == "mix")));
        assert!(mix.automations.iter().any(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "riser" && param == "mix")));
        for p in ["style", "pitch", "range"] {
            assert!(mix.automations.iter().any(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "riser" && param == p)), "riser.{p}");
        }
        // Before a deck switches its riser, it plays the mix-wide sound and settings.
        let style = mix.automations.iter().find(|a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "riser" && param == "style")).unwrap();
        assert_eq!(style.evaluate_at_sample(0), 3.0);
        assert_eq!(style.evaluate_at_sample(48_000 * 10), 1.0);
        // Mix-wide riser settings: the style is a whole number, the range is capped.
        assert_eq!(
            (mix.fx_defaults.riser_style, mix.fx_defaults.riser_pitch, mix.fx_defaults.riser_range),
            (3.0, -5.0, 48.0)
        );
        assert!(mix.automations.iter().any(
            |a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "lpf" && param == "mix")
        ));
        assert!(mix.automations.iter().any(
            |a| matches!(&a.target, ParamTarget::DeckInsertFx { fx_id, param, .. } if fx_id == "hpf" && param == "mix")
        ));
        assert!(
            mix.automations
                .iter()
                .any(|a| a.target == ParamTarget::DeckStem { deck: "A".into(), stem: StemKind::Vocals })
        );
        assert!(
            mix.automations
                .iter()
                .any(|a| a.target == ParamTarget::DeckStem { deck: "A".into(), stem: StemKind::Drums })
        );
        assert!(
            mix.automations.iter().any(|a| matches!(&a.target, ParamTarget::DeckSend { bus, .. } if bus == "shimmer"))
        );
        assert!(
            mix.automations.iter().any(
                |a| matches!(&a.target, ParamTarget::BusParam { bus, param } if bus == "reverb" && param == "size")
            )
        );

        for bad in [
            "timeline { play missing on deck A at 0b { duration = 8b } }",
            "track a \"a.flac\" { bpm = 120.0 } timeline { set deck[A].fader = (1 / 0) at 0b }",
            "track a \"a.flac\" { bpm = 120.0 } timeline { play a on deck A at 0b { set unknown_fx = 1 at 0b } }",
            "track a \"a.flac\" { bpm = 120.0 } timeline { play a on deck A at 0b { use preset nope } }",
            "track a \"a.flac\" { bpm = 120.0 } timeline { play a on deck A at 0b { set tempo = 125 at 0b } }",
            "track a \"a.flac\" { bpm = 120.0 } timeline { play a on deck A at 0b { set fader = 50% at 0:02.0s } }",
            "track a \"a.flac\" { bpm = 120.0 } timeline { play a on deck A at 0b { set deck[A].fader = 50% at 1b } }",
        ] {
            let ast = parse_script(bad).expect(bad);
            assert!(compile_script(&ast, &HashMap::new()).is_err(), "expected compile error for: {bad}");
        }
    }

    #[test]
    fn overlapping_and_backwards_tempo_ramps_are_rejected_and_guarded_in_edits() {
        let overlapping = "set { initial_bpm = 120 }\ntimeline {\n  ramp tempo from 120 at 0b to 128 at 32b\n  set tempo = 124 at 16b\n}\n";
        let ast = parse_script(overlapping).unwrap();
        let err = compile_script(&ast, &HashMap::new()).unwrap_err();
        assert!(err.to_string().contains("overlaps"), "{err}");

        let backwards = "set { initial_bpm = 120 }\ntimeline {\n  ramp tempo from 120 at 16b to 124 at 8b\n}\n";
        let ast_back = parse_script(backwards).unwrap();
        assert!(compile_script(&ast_back, &HashMap::new()).is_err());

        let ramp_only = "set { initial_bpm = 120 }\ntimeline {\n  ramp tempo from 120 at 0b to 128 at 32b\n}\n";
        let mix = compile_script(&parse_script(ramp_only).unwrap(), &HashMap::new()).unwrap();
        assert!(crate::song_edit::add_effect_keyframe(ramp_only, &mix, "A", 16.0, "tempo", "124").is_err());
        assert!(crate::song_edit::add_effect_keyframe(ramp_only, &mix, "A", 40.0, "tempo", "130").is_ok());
    }

    #[test]
    fn compiler_rejects_deep_nesting_recursion_and_template_blowup_quickly() {
        // CORE-1: self-recursive and deep template chains fail cleanly instead of overflowing stack.
        let recursive = r#"
template loop_a() {
  apply loop_a()
}
timeline {
  at 0b { apply loop_a() }
}
"#;
        assert!(compile_script(&parse_script(recursive).unwrap(), &HashMap::new()).is_err());

        // Deep call chain (> 16 template depth).
        let mut chain = String::new();
        for i in 0..20 {
            if i == 19 {
                chain.push_str(&format!("template t{i}() {{ set deck[A].fader = 100% at +0b }}\n"));
            } else {
                chain.push_str(&format!("template t{i}() {{ apply t{}() }}\n", i + 1));
            }
        }
        chain.push_str("timeline { at 0b { apply t0() } }\n");
        assert!(compile_script(&parse_script(&chain).unwrap(), &HashMap::new()).is_err());

        // SEC-2: deeply nested parenthesized expressions (> 64 levels) fail cleanly in parser.
        let deep_expr = format!("set {{ initial_bpm = {}120{} }}", "(".repeat(80), ")".repeat(80));
        assert!(parse_script(&deep_expr).is_err());

        // SEC-4: exponential template fanout is bounded cleanly well under a second.
        let mut exp = String::from("template e0() { set deck[A].fader = 100% at +0b }\n");
        for i in 1..=22 {
            exp.push_str(&format!("template e{i}() {{ apply e{}()\n  apply e{}() }}\n", i - 1, i - 1));
        }
        exp.push_str("timeline { at 0b { apply e22() } }\n");
        let start = std::time::Instant::now();
        let res = compile_script(&parse_script(&exp).unwrap(), &HashMap::new());
        assert!(res.is_err());
        assert!(start.elapsed() < std::time::Duration::from_secs(2), "fanout took {:?}", start.elapsed());
    }

    mod prop {
        use super::*;
        use proptest::prelude::*;

        #[derive(Clone, Debug)]
        enum TempoStmt {
            Set { beat: f64, bpm: f64 },
            Ramp { b0: f64, b1: f64, bpm0: f64, bpm1: f64, scurve: bool },
        }

        fn tempo_stmt() -> impl Strategy<Value = TempoStmt> {
            prop_oneof![
                (0_u16..=64, 40_u16..=200).prop_map(|(b, bpm)| TempoStmt::Set { beat: b as f64, bpm: bpm as f64 }),
                (0_u16..=56, 1_u16..=16, 40_u16..=200, 40_u16..=200, proptest::bool::ANY).prop_map(
                    |(b0, len, bpm0, bpm1, scurve)| TempoStmt::Ramp {
                        b0: b0 as f64,
                        b1: (b0 + len) as f64,
                        bpm0: bpm0 as f64,
                        bpm1: bpm1 as f64,
                        scurve,
                    }
                ),
            ]
        }

        #[derive(Clone, Debug)]
        enum ScriptPiece {
            Fade { at: u16, end: u16, scurve: bool },
            EqCut { at: u16, pct: u16 },
            UseTpl { at: u16, level: u16 },
            BadRef { at: u16 },
        }

        fn grammar_script() -> impl Strategy<Value = String> {
            (
                100_u16..=150,
                proptest::collection::vec(
                    prop_oneof![
                        (0_u16..=12, 1_u16..=8, proptest::bool::ANY)
                            .prop_map(|(a, d, s)| ScriptPiece::Fade { at: a, end: a + d, scurve: s }),
                        (0_u16..=16, 0_u16..=100).prop_map(|(a, p)| ScriptPiece::EqCut { at: a, pct: p }),
                        (0_u16..=16, 0_u16..=100).prop_map(|(a, l)| ScriptPiece::UseTpl { at: a, level: l }),
                        (0_u16..=16).prop_map(|a| ScriptPiece::BadRef { at: a }),
                    ],
                    0..=8,
                ),
            )
                .prop_map(|(bpm, pieces)| {
                    let mut out = format!(
                        "set {{\n  initial_bpm = {bpm}\n}}\n\
                         track t \"t.flac\" {{ bpm = {bpm} }}\n\
                         template inner(v = 50) {{ set deck[A].eq.mid = v% at +0b }}\n\
                         template outer(d = A, x = 50) {{ apply inner(v = x)\n  ramp deck[d].fader from 0% at +0b to (100 - 0)% at +(2 * 2)b }}\n\
                         timeline {{\n  play t on deck A at 0b {{\n    duration = 32b\n"
                    );
                    for p in &pieces {
                        match p {
                            ScriptPiece::Fade { at, end, scurve } => {
                                let c = if *scurve { " curve s_curve" } else { "" };
                                out.push_str(&format!("    ramp fader from 0% at {at}b to 100% at {end}b{c}\n"));
                            }
                            ScriptPiece::EqCut { at, pct } => {
                                out.push_str(&format!("    set eq.low = {pct}% at {at}b\n"));
                            }
                            ScriptPiece::UseTpl { .. } | ScriptPiece::BadRef { .. } => {}
                        }
                    }
                    out.push_str("  }\n");
                    for p in &pieces {
                        match p {
                            ScriptPiece::UseTpl { at, level } => {
                                out.push_str(&format!("  at {at}b {{ apply outer(d = A, x = {level}) }}\n"));
                            }
                            ScriptPiece::BadRef { at } => {
                                out.push_str(&format!("  at {at}b {{ set deck[Z].eq.low = 50% at +0b }}\n"));
                            }
                            _ => {}
                        }
                    }
                    out.push_str("}\n");
                    out
                })
        }

        proptest! {
            #![proptest_config(ProptestConfig {
                cases: 48,
                failure_persistence: None,
                ..ProptestConfig::default()
            })]

            #[test]
            fn tempo_statements_compile_to_strictly_increasing_time(
                stmts in proptest::collection::vec(tempo_stmt(), 1..=6),
            ) {
                let mut src = String::from("set { initial_bpm = 120.0 }\ntimeline {\n");
                for st in stmts {
                    match st {
                        TempoStmt::Set { beat, bpm } => src.push_str(&format!("  set tempo = {bpm} at {beat}b\n")),
                        TempoStmt::Ramp { b0, b1, bpm0, bpm1, scurve } => {
                            let c = if scurve { " curve s_curve" } else { "" };
                            src.push_str(&format!("  ramp tempo from {bpm0} at {b0}b to {bpm1} at {b1}b{c}\n"));
                        }
                    }
                }
                src.push_str("}\n");
                let Ok(ast) = parse_script(&src) else {
                    prop_assert!(false, "generated script failed to parse:\n{src}");
                    unreachable!();
                };
                if let Ok(mix) = compile_script(&ast, &HashMap::new()) {
                    let mut prev = -1.0_f64;
                    for step in 0..=256 {
                        let beat = step as f64 * 0.25;
                        let sec = mix.tempo_map.beat_to_seconds(beat);
                        prop_assert!(sec > prev, "non-monotonic tempo map at beat {beat} in:\n{src}");
                        prev = sec;
                    }
                }
            }

            #[test]
            fn generated_grammar_scripts_never_panic_or_hang(src in grammar_script()) {
                let t0 = std::time::Instant::now();
                if let Ok(ast) = parse_script(&src) {
                    let _ = compile_script(&ast, &HashMap::new());
                }
                prop_assert!(t0.elapsed() < std::time::Duration::from_secs(1), "slow compile on:\n{src}");
            }
        }
    }

    #[test]
    fn fx_settings_compile_at_both_bounds_of_their_ranges() {
        for setting in mix_types::FX_SETTINGS {
            for bound in [setting.min, setting.max] {
                let script =
                    format!("set {{\n  {} = {:.4}{}\n}}\ntimeline {{\n}}\n", setting.key, bound, setting.suffix);
                let ast = parse_script(&script).unwrap_or_else(|e| panic!("parse failed for {}: {e}", setting.key));
                let mix = compile_script(&ast, &HashMap::new())
                    .unwrap_or_else(|e| panic!("compile failed for {}: {e}", setting.key));
                let expected = if setting.round { bound.round() } else { (bound * 10_000.0).round() / 10_000.0 };
                let actual = (setting.get)(&mix.fx_defaults);
                assert!(
                    (actual - expected).abs() < 1e-3,
                    "setting {} at bound {bound}: expected {expected}, got {actual}",
                    setting.key
                );
            }
        }
    }

    #[test]
    fn play_block_records_optional_stable_key() {
        let src = r#"
track t "a.flac" { bpm = 120 }
timeline {
  play t on deck A at 0b {
    key = "song:42"
    duration = 16b
  }
}
"#;
        let ast = crate::parse_script(src).unwrap();
        let mix = compile_script(&ast, &HashMap::new()).unwrap();
        assert_eq!(mix.placements[0].key.as_deref(), Some("song:42"));
    }
}
