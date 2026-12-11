//! BeatWeave v2: transitions, setlists and the setlist compiler.
//!
//! See `docs/V2_DESIGN.md`. A [`Transition`] is a saved, reusable passage from one song into
//! another, stored in the library by a [`TransitionStore`]. A [`Setlist`] is an ordered list of
//! songs; the joint between each pair holds a saved transition or the generated auto
//! transition. [`compile_setlist`] turns a setlist into an ordinary v1 `.mix` script, so the v1
//! compiler, renderer and DSP play it unchanged.

mod chain;
mod compile;
mod grids;
mod import;
mod live;
mod setlist;
mod store;
mod text;
mod track_edit;
mod track_workspace;
mod transition;
mod workspace;

pub use chain::{
    ChainEntry, ChainJointOwner, ChainSubSet, FlattenedChain, SetChain, flatten_chain, resolve_chain_set_path,
};
pub use compile::{
    CompiledSet, EntryPosition, JointKind, ResolvedJoint, SongInfo, SongSource, auto_transition, compile_setlist,
};
pub use grids::{GridOverride, GridOverrides, WithGrids};
pub use import::{FindSong, FoundSong, Imported, import_mix, is_rendered, save_or_reuse_transition};
pub use live::{LOCK_MIN_BEATS, LOCK_MIN_SEC, STARTED_GUARD_BEATS, check_live_edit, lock_beats};
pub use mix_types::{BeatTime, EffectRampLeg, EffectStmt};
pub use setlist::{JointChoice, SetEntry, Setlist};
pub use store::{TransitionStore, default_data_dir};
pub use track_edit::{
    MIN_LOOP_BEATS, SongLoop, SongPart, TRACK_PROPS, TrackEdit, heard_beat, loops_extra, loops_of_parts, song_parts,
    usable_loops,
};
pub use track_workspace::{EditedTrack, TrackContext, read_track_workspace, track_workspace};
pub use transition::{
    Clip, Keep, Lane, Side, SongRef, TempoChange, TempoCurve, Transition, is_valid_id, new_transition_id,
};
pub use workspace::{
    CONTEXT_BEATS, ClipFiles, EditedTransition, ResizeRoom, read_workspace, resize_workspace, transition_workspace,
    transition_workspace_with,
};

/// An error reading, editing or compiling v2 files.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SetError {
    /// A file did not parse.
    #[error("line {line}: {msg}")]
    Syntax { line: usize, msg: String },
    /// The content is not usable as asked.
    #[error("{0}")]
    Invalid(String),
    /// Reading or writing a file failed.
    #[error("{0}")]
    Io(String),
}

impl SetError {
    pub(crate) fn at(src: &str, pos: usize, msg: String) -> Self {
        let pos = pos.min(src.len());
        SetError::Syntax { line: src[..pos].matches('\n').count() + 1, msg }
    }

    /// A v1 parser error in text that was wrapped, `offset` bytes from where it sits in `src`.
    pub(crate) fn from_dsl(src: &str, offset: isize, e: mix_dsl::DslError) -> Self {
        use mix_dsl::DslError::*;
        let shift = |p: usize| (p as isize + offset).max(0) as usize;
        match e {
            Lex { pos, msg } => Self::at(src, shift(pos), msg),
            Parse { start, msg, .. } | Compile { start, msg, .. } => Self::at(src, shift(start), msg),
            Patch(msg) => SetError::Invalid(msg),
        }
    }
}

impl From<std::io::Error> for SetError {
    fn from(e: std::io::Error) -> Self {
        SetError::Io(e.to_string())
    }
}
