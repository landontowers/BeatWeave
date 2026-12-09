pub mod analyzer;
pub mod audio_io;
pub mod beatgrid;
pub mod cache;
pub mod flac_io;
pub mod peaks;

pub use analyzer::{
    ANALYSIS_VERSION, AnalyzedTrack, CachedAnalysisMeta, analyze_flac_track, fallback_title_artist,
    populate_display_metadata, read_display_metadata,
};
pub use audio_io::{ExportFormat, SUPPORTED_INPUT_EXTENSIONS, encode_mp3_320_streaming, is_supported_audio_path};
pub use cache::{AnalysisCache, fingerprint_file, write_atomic};
pub use flac_io::{
    DecodedFlac, DecodedFlacF32, FlacInfo, FlacMetadata, FlacPicture, StreamingFlacReader, decode_flac_stereo,
    decode_flac_stereo_f32, decode_flac_stereo_f32_cancellable, encode_flac_24bit, encode_flac_24bit_streaming,
    read_flac_info, read_flac_metadata, read_flac_picture,
};
pub use peaks::{PeakBucket, WaveformPeaks};
