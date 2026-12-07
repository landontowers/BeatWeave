use thiserror::Error;

/// Top-level error type shared across the workspace.
#[derive(Debug, Error)]
pub enum MixError {
    #[error("invalid tempo map: {0}")]
    InvalidTempoMap(String),

    #[error("invalid automation curve: {0}")]
    InvalidAutomation(String),

    #[error("DSP initialization error: {0}")]
    DspInit(String),

    #[error("DSP processing error: {0}")]
    DspProcess(String),

    #[error("script error: {0}")]
    Script(String),

    #[error("document conflict: {0}")]
    Conflict(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
