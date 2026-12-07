use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::automation::AutomationTrack;
use crate::tempo::TempoMap;

pub type TrackId = String;
pub type DeckId = String;
pub type BusId = String;
pub type PlacementId = u64;

/// Traces an IR node back to its source in the `.mix` DSL for bidirectional GUI patching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AstOrigin {
    pub node_id: u64,
    pub byte_start: usize,
    pub byte_end: usize,
    pub template_call_id: Option<u64>,
    /// The timeline statement that produced the node: the unit that is deleted or moved as a
    /// whole. For a template's keyframes it is the statement in the template body, and the
    /// editable unit is the call (`template_call_id`).
    #[serde(default)]
    pub stmt_id: u64,
    /// The song placement whose `play` block owns the node, if any.
    #[serde(default)]
    pub song: Option<PlacementId>,
}

/// Time-stretching mode for a placed track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PitchMode {
    /// Pitch-preserving time stretch (Master Tempo via Rubber Band R3).
    #[default]
    KeyLock,
    /// Vinyl-style speed/pitch coupled resampling (via Rubato).
    VinylWarp,
}

/// Whether a placement locks to the global `TempoMap` or plays at native speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SyncMode {
    #[default]
    Beatmatched,
    FreeRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EqBand {
    Low,
    Mid,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum FilterMode {
    #[default]
    Bypass,
    LowPass,
    HighPass,
    BandPass,
    Notch,
}

/// Separated audio stems produced by source separation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StemKind {
    Vocals,
    Drums,
    Bass,
    Other,
}

impl StemKind {
    pub const ALL: [Self; 4] = [Self::Vocals, Self::Drums, Self::Bass, Self::Other];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vocals => "vocals",
            Self::Drums => "drums",
            Self::Bass => "bass",
            Self::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Vocals => "Vocals",
            Self::Drums => "Drums",
            Self::Bass => "Bass",
            Self::Other => "Other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "vocals" | "vocal" => Some(Self::Vocals),
            "drums" | "drum" => Some(Self::Drums),
            "bass" => Some(Self::Bass),
            "other" | "inst" | "melody" => Some(Self::Other),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FilterParam {
    CutoffHz,
    ResonanceQ,
    Mix,
}

/// Target parameter controlled by a timecoded `AutomationTrack`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ParamTarget {
    DeckGain { deck: DeckId },
    DeckFader { deck: DeckId },
    DeckEq { deck: DeckId, band: EqBand },
    DeckFilter { deck: DeckId, param: FilterParam },
    DeckFilterMode { deck: DeckId },
    DeckStem { deck: DeckId, stem: StemKind },
    DeckSend { deck: DeckId, bus: BusId },
    DeckInsertFx { deck: DeckId, fx_id: String, param: String },
    Crossfader,
    BusParam { bus: BusId, param: String },
    MasterTempoBpm,
}

impl ParamTarget {
    /// Whether automation of this target is an effect contained between its first and last
    /// keyframe: outside them the parameter is at its default, as if the effect were absent.
    /// These are the parameters the GUI draws as lanes of points. Everything else (filter
    /// type, FX rates and other sub-settings, gain, crossfader, buses, tempo) is a setting
    /// that holds its last value.
    pub fn is_contained_effect(&self) -> bool {
        match self {
            ParamTarget::DeckFader { .. }
            | ParamTarget::DeckEq { .. }
            | ParamTarget::DeckFilter { .. }
            | ParamTarget::DeckStem { .. }
            | ParamTarget::DeckSend { .. } => true,
            ParamTarget::DeckInsertFx { fx_id, param, .. } => matches!(
                (fx_id.as_str(), param.as_str()),
                ("color_filter" | "pan", "amount")
                    | ("pitch", "shift")
                    | (
                        "gate"
                            | "crush"
                            | "drive"
                            | "flanger"
                            | "phaser"
                            | "chorus"
                            | "duck"
                            | "autopan"
                            | "tremolo"
                            | "riser"
                            | "lpf"
                            | "hpf",
                        "mix"
                    )
                    | ("roll", "active")
                    | ("echo", "time")
            ),
            ParamTarget::DeckGain { .. }
            | ParamTarget::DeckFilterMode { .. }
            | ParamTarget::Crossfader
            | ParamTarget::BusParam { .. }
            | ParamTarget::MasterTempoBpm => false,
        }
    }
}

/// Musical beatgrid and harmonic metadata for a source audio track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeatGrid {
    pub bpm: f64,
    pub first_downbeat_sec: f64,
    pub time_signature: (u8, u8),
    pub key: Option<String>,
    pub custom_beats_sec: Option<Vec<f64>>,
}

/// Analyzed audio asset metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackAsset {
    pub id: TrackId,
    pub path: PathBuf,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    pub duration_samples: u64,
    pub sample_rate: u32,
    pub integrated_lufs: f64,
    pub beatgrid: BeatGrid,
}

/// A track scheduled onto a deck along the set timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackPlacement {
    pub id: PlacementId,
    /// Optional stable identity across recompiles (used by generated setlist scripts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub track_id: TrackId,
    pub deck: DeckId,
    pub set_start_beat: f64,
    pub track_cue_in_beat: f64,
    pub duration_beats: f64,
    /// Optional target playback BPM override for this song (`None` inherits Master `initial_bpm`).
    #[serde(default)]
    pub target_bpm: Option<f64>,
    pub pitch_mode: PitchMode,
    pub sync_mode: SyncMode,
    pub gain_trim_db: f64,
    pub origin: Option<AstOrigin>,
}

/// Tracklist / `.cue` marker generated from placements.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TracklistMarker {
    pub title: String,
    pub performer: Option<String>,
    pub start_beat: f64,
    pub start_sec: f64,
}

/// Whether set tempo automatically crossfades between overlapping songs or uses a manual override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TempoMode {
    #[default]
    AutoCrossfade,
    Manual,
}

fn default_echo_beats() -> f64 {
    0.75
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FxDefaults {
    pub gate_rate_beats: f64,
    pub gate_duty: f64,
    pub roll_beats: f64,
    pub crush_bits: f64,
    pub crush_downsample: f64,
    pub drive_amount: f64,
    pub flanger_rate_hz: f64,
    pub flanger_feedback: f64,
    pub phaser_rate_hz: f64,
    pub phaser_feedback: f64,
    pub chorus_rate_hz: f64,
    pub chorus_depth_ms: f64,
    pub duck_rate_beats: f64,
    pub duck_release: f64,
    pub autopan_rate_beats: f64,
    pub tremolo_rate_beats: f64,
    pub echo_beats: f64,
    pub echo_feedback: f64,
    pub echo_damping: f64,
    pub reverb_size: f64,
    pub reverb_damping: f64,
    pub shimmer_beats: f64,
    pub shimmer_feedback: f64,
    pub riser_res: f64,
    /// Riser sound, numbered as `mix_dsp::RiserStyle` (0 noise sweep, 1 snare roll, 2 synth
    /// rise, 3 siren, 4 Shepard tone, 5 whoosh).
    pub riser_style: f64,
    /// Tonal riser styles' starting note, in semitones from A3.
    pub riser_pitch: f64,
    /// Semitones the tonal riser styles climb by the peak of the build.
    pub riser_range: f64,
    pub lpf_res: f64,
    pub hpf_res: f64,
}

impl Default for FxDefaults {
    fn default() -> Self {
        Self {
            gate_rate_beats: 0.5,
            gate_duty: 0.5,
            roll_beats: 0.5,
            crush_bits: 6.0,
            crush_downsample: 6.0,
            drive_amount: 4.5,
            flanger_rate_hz: 0.35,
            flanger_feedback: 0.45,
            phaser_rate_hz: 0.40,
            phaser_feedback: 0.45,
            chorus_rate_hz: 0.80,
            chorus_depth_ms: 4.5,
            duck_rate_beats: 1.0,
            duck_release: 0.55,
            autopan_rate_beats: 2.0,
            tremolo_rate_beats: 0.5,
            echo_beats: 0.75,
            echo_feedback: 0.45,
            echo_damping: 0.35,
            reverb_size: 0.89,
            reverb_damping: 0.24,
            shimmer_beats: 0.5,
            shimmer_feedback: 0.65,
            riser_res: 2.2,
            riser_style: 0.0,
            riser_pitch: 0.0,
            riser_range: 24.0,
            lpf_res: 1.0,
            hpf_res: 1.0,
        }
    }
}

/// Shared schema entry for every effect setting accepted in a script's `set { }` block.
#[derive(Debug, Clone, Copy)]
pub struct FxSetting {
    pub key: &'static str,
    pub field: &'static str,
    pub param: Option<&'static str>,
    pub min: f64,
    pub max: f64,
    pub suffix: &'static str,
    pub round: bool,
    pub get: fn(&FxDefaults) -> f64,
    pub set: fn(&mut FxDefaults, f64),
}

/// Serializable effect setting metadata exported to the UI so slider bounds stay synced with Rust.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FxSettingSchema {
    pub key: String,
    pub field: String,
    pub param: Option<String>,
    pub min: f64,
    pub max: f64,
    pub suffix: String,
    pub round: bool,
    pub default_value: f64,
}

macro_rules! fx_setting {
    ($key:literal, $param:expr, $field:ident, $min:expr, $max:expr, $suffix:literal, $round:expr) => {
        FxSetting {
            key: $key,
            field: stringify!($field),
            param: $param,
            min: $min,
            max: $max,
            suffix: $suffix,
            round: $round,
            get: |d| d.$field,
            set: |d, v| d.$field = v,
        }
    };
}

pub const FX_SETTINGS: &[FxSetting] = &[
    fx_setting!("echo_time", Some("echo.time"), echo_beats, 0.0625, 4.0, "b", false),
    fx_setting!("echo_feedback", Some("echo.feedback"), echo_feedback, 0.0, 0.95, "", false),
    fx_setting!("echo_damping", Some("echo.damping"), echo_damping, 0.0, 0.95, "", false),
    fx_setting!("reverb_size", None, reverb_size, 0.1, 0.96, "", false),
    fx_setting!("reverb_damping", None, reverb_damping, 0.0, 0.95, "", false),
    fx_setting!("gate_rate", Some("gate.rate"), gate_rate_beats, 0.0625, 4.0, "", false),
    fx_setting!("gate_duty", Some("gate.duty"), gate_duty, 0.1, 0.9, "", false),
    fx_setting!("roll_beats", Some("roll.beats"), roll_beats, 0.0625, 4.0, "", false),
    fx_setting!("crush_bits", Some("crush.bits"), crush_bits, 2.0, 24.0, "", false),
    fx_setting!("crush_downsample", Some("crush.downsample"), crush_downsample, 1.0, 32.0, "", true),
    fx_setting!("drive_amount", Some("drive.amount"), drive_amount, 1.0, 10.0, "", false),
    fx_setting!("flanger_rate", Some("flanger.rate"), flanger_rate_hz, 0.05, 5.0, "", false),
    fx_setting!("flanger_feedback", Some("flanger.feedback"), flanger_feedback, -0.85, 0.85, "", false),
    fx_setting!("phaser_rate", Some("phaser.rate"), phaser_rate_hz, 0.05, 5.0, "", false),
    fx_setting!("phaser_feedback", Some("phaser.feedback"), phaser_feedback, -0.85, 0.85, "", false),
    fx_setting!("chorus_rate", Some("chorus.rate"), chorus_rate_hz, 0.05, 5.0, "", false),
    fx_setting!("chorus_depth", Some("chorus.depth"), chorus_depth_ms, 0.5, 12.0, "", false),
    fx_setting!("duck_rate", Some("duck.rate"), duck_rate_beats, 0.25, 4.0, "", false),
    fx_setting!("duck_release", Some("duck.release"), duck_release, 0.15, 0.95, "", false),
    fx_setting!("autopan_rate", Some("autopan.rate"), autopan_rate_beats, 0.25, 8.0, "", false),
    fx_setting!("tremolo_rate", Some("tremolo.rate"), tremolo_rate_beats, 0.125, 4.0, "", false),
    fx_setting!("shimmer_beats", Some("shimmer.beats"), shimmer_beats, 0.0625, 4.0, "", false),
    fx_setting!("shimmer_feedback", Some("shimmer.feedback"), shimmer_feedback, 0.0, 0.95, "", false),
    fx_setting!("riser_res", Some("riser.res"), riser_res, 0.5, 8.0, "", false),
    fx_setting!("riser_style", Some("riser.style"), riser_style, 0.0, 5.0, "", true),
    fx_setting!("riser_pitch", Some("riser.pitch"), riser_pitch, -24.0, 24.0, "", false),
    fx_setting!("riser_range", Some("riser.range"), riser_range, 0.0, 48.0, "", false),
    fx_setting!("lpf_res", Some("lpf.res"), lpf_res, 0.5, 8.0, "", false),
    fx_setting!("hpf_res", Some("hpf.res"), hpf_res, 0.5, 8.0, "", false),
];

pub fn find_fx_setting(key: &str) -> Option<&'static FxSetting> {
    FX_SETTINGS.iter().find(|s| s.key == key)
}

/// Returns serializable metadata and default values for all supported `set { }` effect parameters.
pub fn fx_settings_schema() -> Vec<FxSettingSchema> {
    let defaults = FxDefaults::default();
    FX_SETTINGS
        .iter()
        .map(|s| FxSettingSchema {
            key: s.key.to_string(),
            field: s.field.to_string(),
            param: s.param.map(str::to_string),
            min: s.min,
            max: s.max,
            suffix: s.suffix.to_string(),
            round: s.round,
            default_value: (s.get)(&defaults),
        })
        .collect()
}

/// Flattened, sample-accurate Timeline IR consumed by `mix-engine`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompiledMix {
    pub sample_rate: u32,
    pub target_lufs: f64,
    pub true_peak_ceiling_db: f64,
    pub tempo_mode: TempoMode,
    #[serde(default = "default_initial_bpm")]
    pub initial_bpm: f64,
    #[serde(default = "default_echo_beats")]
    pub default_echo_beats: f64,
    #[serde(default)]
    pub fx_defaults: FxDefaults,
    pub decks: Vec<DeckId>,
    pub fx_buses: Vec<BusId>,
    pub tracks: HashMap<TrackId, TrackAsset>,
    pub tempo_map: TempoMap,
    pub placements: Vec<TrackPlacement>,
    pub automations: Vec<AutomationTrack>,
    pub markers: Vec<TracklistMarker>,
}

fn default_initial_bpm() -> f64 {
    128.0
}

impl Default for CompiledMix {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            target_lufs: -14.0,
            true_peak_ceiling_db: -1.0,
            tempo_mode: TempoMode::AutoCrossfade,
            initial_bpm: 124.0,
            default_echo_beats: 0.75,
            fx_defaults: FxDefaults::default(),
            decks: vec!["A".to_string(), "B".to_string()],
            fx_buses: vec!["echo".to_string(), "reverb".to_string(), "shimmer".to_string()],
            tracks: HashMap::new(),
            tempo_map: TempoMap::constant(124.0),
            placements: Vec::new(),
            automations: Vec::new(),
            markers: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contained_effects_vs_persistent_settings() {
        let contained = [
            ParamTarget::DeckFader { deck: "A".into() },
            ParamTarget::DeckEq { deck: "A".into(), band: EqBand::Low },
            ParamTarget::DeckFilter { deck: "A".into(), param: FilterParam::CutoffHz },
            ParamTarget::DeckSend { deck: "A".into(), bus: "reverb".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "gate".into(), param: "mix".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "color_filter".into(), param: "amount".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "roll".into(), param: "active".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "echo".into(), param: "time".into() },
        ];
        for t in &contained {
            assert!(t.is_contained_effect(), "{t:?} should be a contained effect");
        }

        let settings = [
            ParamTarget::DeckGain { deck: "A".into() },
            ParamTarget::DeckFilterMode { deck: "A".into() },
            ParamTarget::Crossfader,
            ParamTarget::MasterTempoBpm,
            ParamTarget::BusParam { bus: "echo".into(), param: "time".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "gate".into(), param: "rate".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "crush".into(), param: "bits".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "roll".into(), param: "beats".into() },
        ];
        for t in &settings {
            assert!(!t.is_contained_effect(), "{t:?} should hold its last value");
        }

        let new_contained = [
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "pitch".into(), param: "shift".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "phaser".into(), param: "mix".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "chorus".into(), param: "mix".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "duck".into(), param: "mix".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "autopan".into(), param: "mix".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "tremolo".into(), param: "mix".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "riser".into(), param: "mix".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "lpf".into(), param: "mix".into() },
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "hpf".into(), param: "mix".into() },
            ParamTarget::DeckSend { deck: "A".into(), bus: "shimmer".into() },
        ];
        for t in &new_contained {
            assert!(t.is_contained_effect(), "{t:?} should be a contained effect");
        }

        let def = CompiledMix::default();
        assert_eq!(def.decks, vec!["A", "B"]);
        assert_eq!(def.fx_buses, vec!["echo", "reverb", "shimmer"]);
        assert!((def.fx_defaults.echo_beats - 0.75).abs() < 1e-9);
    }
}
