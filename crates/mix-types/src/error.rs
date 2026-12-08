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

/// Attaches a lower-case action/path context (`"<what>: <error>"`) when converting errors for UI/CLI display.
pub trait Ctx<T> {
    fn ctx(self, what: impl std::fmt::Display) -> Result<T, String>;
}

impl<T, E: std::fmt::Display> Ctx<T> for Result<T, E> {
    fn ctx(self, what: impl std::fmt::Display) -> Result<T, String> {
        self.map_err(|e| format!("{what}: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctx_formats_context_and_cause() {
        let res: Result<(), std::io::Error> = Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
        assert_eq!(res.ctx("reading /tmp/a.set").unwrap_err(), "reading /tmp/a.set: missing");
    }
}
