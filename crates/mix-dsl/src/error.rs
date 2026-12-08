use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DslError {
    #[error("lex error at byte {pos}: {msg}")]
    Lex { pos: usize, msg: String },

    #[error("parse error at bytes {start}..{end}: {msg}")]
    Parse { start: usize, end: usize, msg: String },

    #[error("compile error at bytes {start}..{end}: {msg}")]
    Compile { start: usize, end: usize, msg: String },

    #[error("patch error: {0}")]
    Patch(String),
}
