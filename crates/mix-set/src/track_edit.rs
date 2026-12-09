//! A track edit: what a setlist does to one of its songs beyond playing it, made in the track
//! editor. It belongs to that song in that setlist only (it is written in the `.set` file, after
//! the song), and is timed on the song's own beat grid (beat 0 is its first downbeat), so it
//! stays put when the song moves in the setlist.
//!
//! ```text
//! song "Fred again - Winny.flac" { uid = 2  hash = "41ab…" }
//! track {
//!   gain_trim = -2.00
//!   ramp lpf.mix from 0% at 96b to 60% at 112b
//!   set stem.vocals = 0% at 128b
//! }
//! track clip "Acapella.flac" {
//!   hash = "77d0…"  bpm = 128.00  downbeat = 0.200s
//!   start = 64b  cue_in = 32b  duration = 16b
//! }
//! ```
//!
//! Its effects may reach into the transitions on either side of the song: there they play
//! together with the transition's own, as the editor shows them.

use mix_types::EffectStmt;

use crate::SetError;
use crate::text::{self, Item};
use crate::transition::Clip;

/// The `play` settings a track edit keeps.
pub const TRACK_PROPS: [&str; 2] = ["gain_trim", "pitch_mode"];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrackEdit {
    /// `play` settings, as written (`gain_trim`, `pitch_mode`).
    pub props: Vec<(String, String)>,
    /// Effects, on the song's own grid.
    pub effects: Vec<EffectStmt>,
    /// Extra audio on decks of its own; `start` is the song's beat where each comes in.
    pub clips: Vec<Clip>,
}

impl TrackEdit {
    pub fn is_empty(&self) -> bool {
        self.props.is_empty() && self.effects.is_empty() && self.clips.is_empty()
    }

    /// Reads a `track { }` or `track clip "file" { }` item into this edit.
    pub(crate) fn read_item(&mut self, src: &str, item: &Item) -> Result<(), SetError> {
        if item.args.is_empty() {
            let body = item.body.ok_or_else(|| SetError::at(src, item.at, "`track` needs a `{ }` block".into()))?;
            let (props, effects) = text::props_and_effects(src, body)?;
            for a in &props {
                if !TRACK_PROPS.contains(&a.key.as_str()) {
                    return Err(SetError::at(
                        src,
                        item.at,
                        format!("a track edit can't set `{}` (only {})", a.key, TRACK_PROPS.join(", ")),
                    ));
                }
                self.props.push((a.key.clone(), text::lane_value_text(src, body, a).to_string()));
            }
            self.effects.extend(effects);
            return Ok(());
        }
        match text::ident_arg(src, item, 0)?.as_str() {
            "clip" => {
                let file = text::string_arg(src, item, 1)?;
                self.clips.push(Clip::parse(src, item, file)?);
                Ok(())
            }
            _ => Err(SetError::at(src, item.at, "write `track { ... }` or `track clip \"file\" { ... }`".into())),
        }
    }

    /// The edit as `.set` file text (nothing when empty).
    pub(crate) fn to_text(&self) -> String {
        let mut out = String::new();
        if !self.props.is_empty() || !self.effects.is_empty() {
            out.push_str("track {\n");
            for (k, v) in &self.props {
                out.push_str(&format!("  {k} = {v}\n"));
            }
            for e in &self.effects {
                out.push_str(&format!("  {e}\n"));
            }
            out.push_str("}\n");
        }
        for c in &self.clips {
            out.push_str(&format!("track clip {}", c.body_text()));
        }
        out
    }

    /// The edit's `play` setting `key`, if it has one.
    pub fn prop(&self, key: &str) -> Option<&str> {
        self.props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}
