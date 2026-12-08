pub mod automation;
pub mod effect;
pub mod error;
pub mod fsx;
pub mod ir;
pub mod sync;
pub mod tempo;

pub use automation::{AutomationTrack, CurveType, Keyframe, TimelineTime};
pub use effect::{BeatTime, EffectRampLeg, EffectStmt};
pub use error::{Ctx, MixError};
pub use fsx::write_replace;
pub use ir::{
    AstOrigin, BeatGrid, BusId, CompiledMix, DeckId, EqBand, FX_SETTINGS, FilterMode, FilterParam, FxDefaults,
    FxSetting, FxSettingSchema, ParamTarget, PitchMode, PlacementId, StemKind, SyncMode, TempoMode, TrackAsset,
    TrackId, TrackPlacement, TracklistMarker, find_fx_setting, fx_settings_schema,
};
pub use sync::Relock;
pub use tempo::{TempoCurveKind, TempoMap, TempoSegment};
