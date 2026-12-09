pub mod metadata;
pub mod player;
pub mod prefetch;
pub mod renderer;
pub mod service;

pub use metadata::{
    CueTrack, export_cue_and_tracklist, export_metadata, format_cue_sheet, format_cue_timestamp, format_cue_tracks,
    format_hms_timestamp, format_readable_tracklist, format_tracklist_json, format_tracklist_txt, safe_file_name,
};
pub use player::{PreviewTransport, TransportHandle, play_audio_blocking};
pub use renderer::{
    DEFAULT_AUDIO_CACHE_BYTES, DecodedAudio, DecodedTrackStems, MixPlaybackEngine, RENDER_CANCELLED, RenderOptions,
    RenderedAudio, StemFailureHook, decode_mix_tracks, mix_needs_stems_for_track, render_mix_range,
    render_mix_range_with_stems, render_mix_to_audio, render_mix_to_flac, render_placements_aligned, total_mix_beats,
};
pub use service::{
    DocKind, EngineService, LiveEnginePrep, MissingTrack, ProjectSnapshot, TrackLocatorFn, path_for_script,
    warm_analysis, warm_analysis_with,
};
