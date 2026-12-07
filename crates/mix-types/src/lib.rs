pub mod automation;
pub mod error;
pub mod fsx;
pub mod ir;
pub mod sync;
pub mod tempo;

pub use automation::{AutomationTrack, CurveType, Keyframe, TimelineTime};
pub use error::MixError;
pub use fsx::write_replace;
pub use ir::{
    AstOrigin, BeatGrid, BusId, CompiledMix, DeckId, EqBand, FX_SETTINGS, FilterMode, FilterParam, FxDefaults,
    FxSetting, ParamTarget, PitchMode, PlacementId, StemKind, SyncMode, TempoMode, TrackAsset, TrackId, TrackPlacement,
    TracklistMarker, find_fx_setting,
};
pub use sync::Relock;
pub use tempo::{TempoCurveKind, TempoMap, TempoSegment};
