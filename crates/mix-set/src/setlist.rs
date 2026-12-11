//! A setlist: an ordered list of songs, and its `.set` file format.
//!
//! ```text
//! setlist "Friday warm-up" {
//!   master_bpm = 126      # optional: every song plays at this tempo
//!   start = 0b            # optional: the first song's starting beat
//!   sample_rate = 44100   # optional output settings: sample_rate, target_lufs,
//!   target_lufs = -14.0   #   true_peak_ceiling
//! }
//! fx {
//!   riser_style = 2       # optional: set-wide effect settings (v1 `set { }` keys)
//! }
//! song "Kungs - Nasty.flac" { uid = 1  hash = "9f2c…" }
//! then "tr_7f3a0c51d2e8"  # the transition into the next song: a saved one by id...
//! song "Fred again - Winny.flac" { uid = 2  hash = "41ab…"  bpm = 128 }
//! then auto               # ...or the generated auto transition
//! song "Salute - Run Away With You.flac" { uid = 3  hash = "c0de…" }
//! ```
//!
//! A song with no `then` after it uses the pair's default saved transition, or the auto
//! transition when the pair has none. Positions are never stored: the setlist compiler derives
//! them from the order and the transitions.

use std::collections::HashMap;

use crate::SetError;
use crate::text::{self, fmt_beats, quote};
use crate::track_edit::TrackEdit;

/// Output settings a setlist header may hold, passed to the v1 `set { }` block.
pub const OUTPUT_KEYS: &[&str] = &["sample_rate", "target_lufs", "true_peak_ceiling"];

/// What fills the joint after a song.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum JointChoice {
    /// The pair's default saved transition, else the auto transition.
    #[default]
    Resolve,
    /// Always the generated auto transition.
    Auto,
    /// This saved transition (a variant picked for this setlist).
    Transition(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SetEntry {
    /// Stable within the setlist: survives every edit, so playback can follow songs by it.
    pub uid: u64,
    /// Content fingerprint of the song.
    pub hash: String,
    /// The file name when added, for display and as a lookup hint.
    pub file: String,
    /// This song's body tempo, if not its own BPM (or the setlist's master tempo).
    pub bpm: Option<f64>,
    /// The joint into the next song.
    pub out: JointChoice,
    /// What this setlist does to the song (its track edit): written after it as `track` items.
    pub edit: TrackEdit,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Setlist {
    pub name: String,
    pub master_bpm: Option<f64>,
    /// The first song's starting beat on its own grid (default 0, its first downbeat).
    pub start: Option<f64>,
    /// Output settings (`sample_rate`, `target_lufs`, `true_peak_ceiling`), as `(key, value text)`.
    pub output: Vec<(String, String)>,
    /// Set-wide effect settings, as `(key, value text)`.
    pub fx: Vec<(String, String)>,
    pub entries: Vec<SetEntry>,
}

impl Setlist {
    pub fn new(name: &str) -> Self {
        Setlist { name: name.into(), ..Default::default() }
    }

    /// Reads a `.set` file.
    pub fn parse(src: &str) -> Result<Self, SetError> {
        let mut set = Setlist::default();
        for item in text::items(src)? {
            match item.keyword.as_str() {
                "setlist" => {
                    set.name = text::string_arg(src, &item, 0).unwrap_or_default();
                    if let Some(body) = item.body {
                        let props = text::assigns(src, body)?;
                        set.master_bpm = text::want_number(src, &props, "master_bpm")?;
                        set.start = text::want_beats(src, &props, "start")?;
                        for a in props.iter().filter(|a| OUTPUT_KEYS.contains(&a.key.as_str())) {
                            set.output.push((a.key.clone(), text::value_text(src, body, a, "set {".len()).to_string()));
                        }
                        if let Some(a) = props.iter().find(|a| {
                            !OUTPUT_KEYS.contains(&a.key.as_str()) && a.key != "master_bpm" && a.key != "start"
                        }) {
                            return Err(SetError::at(
                                src,
                                body.start + a.span.start - "set {".len(),
                                format!("unknown setlist setting `{}`", a.key),
                            ));
                        }
                    }
                }
                "fx" => {
                    if let Some(body) = item.body {
                        for a in text::assigns(src, body)? {
                            set.fx.push((a.key.clone(), text::value_text(src, body, &a, "set {".len()).to_string()));
                        }
                    }
                }
                "song" => {
                    let file = text::string_arg(src, &item, 0)?;
                    let props = match item.body {
                        Some(body) => text::assigns(src, body)?,
                        None => Vec::new(),
                    };
                    let hash = text::want_string(src, &props, "hash")?
                        .ok_or_else(|| SetError::at(src, item.at, "`song` needs `hash = \"...\"`".into()))?;
                    let uid = text::want_number(src, &props, "uid")?.map_or(0, |n| n.max(0.0) as u64);
                    set.entries.push(SetEntry {
                        uid,
                        hash,
                        file,
                        bpm: text::want_number(src, &props, "bpm")?,
                        out: JointChoice::Resolve,
                        edit: TrackEdit::default(),
                    });
                }
                "track" => {
                    let last = set
                        .entries
                        .last_mut()
                        .ok_or_else(|| SetError::at(src, item.at, "`track` must follow a `song`".into()))?;
                    last.edit.read_item(src, &item)?;
                }
                "then" => {
                    let choice = match item.args.first().map(|t| &t.kind) {
                        Some(mix_dsl::lexer::TokenKind::StringLit(id)) => JointChoice::Transition(id.clone()),
                        Some(mix_dsl::lexer::TokenKind::Ident(w)) if w == "auto" => JointChoice::Auto,
                        _ => {
                            return Err(SetError::at(
                                src,
                                item.at,
                                "write `then \"<transition id>\"` or `then auto`".into(),
                            ));
                        }
                    };
                    let last = set
                        .entries
                        .last_mut()
                        .ok_or_else(|| SetError::at(src, item.at, "`then` must follow a `song`".into()))?;
                    last.out = choice;
                }
                other => return Err(SetError::at(src, item.at, format!("unknown item `{other}` in a setlist"))),
            }
        }
        // Songs written without a uid get fresh ones; duplicates are renumbered.
        let mut seen = std::collections::HashSet::new();
        let mut next = set.entries.iter().map(|e| e.uid).max().unwrap_or(0) + 1;
        for e in &mut set.entries {
            if e.uid == 0 || !seen.insert(e.uid) {
                e.uid = next;
                seen.insert(next);
                next += 1;
            }
        }
        Ok(set)
    }

    /// Writes the `.set` file text.
    pub fn to_text(&self) -> String {
        let mut out = String::from("# BeatWeave setlist (v2)\n");
        out.push_str(&format!("setlist {} {{\n", quote(&self.name)));
        if let Some(bpm) = self.master_bpm {
            out.push_str(&format!("  master_bpm = {bpm:.3}\n"));
        }
        if let Some(start) = self.start {
            out.push_str(&format!("  start = {}\n", fmt_beats(start)));
        }
        for (k, v) in &self.output {
            out.push_str(&format!("  {k} = {v}\n"));
        }
        out.push_str("}\n");
        if !self.fx.is_empty() {
            out.push_str("\nfx {\n");
            for (k, v) in &self.fx {
                out.push_str(&format!("  {k} = {v}\n"));
            }
            out.push_str("}\n");
        }
        out.push('\n');
        for (i, e) in self.entries.iter().enumerate() {
            out.push_str(&format!("song {} {{ uid = {}  hash = {}", quote(&e.file), e.uid, quote(&e.hash)));
            if let Some(bpm) = e.bpm {
                out.push_str(&format!("  bpm = {bpm:.3}"));
            }
            out.push_str(" }\n");
            out.push_str(&e.edit.to_text());
            if i + 1 < self.entries.len() {
                match &e.out {
                    JointChoice::Resolve => {}
                    JointChoice::Auto => out.push_str("then auto\n"),
                    JointChoice::Transition(id) => out.push_str(&format!("then {}\n", quote(id))),
                }
            }
        }
        out
    }

    pub fn index_of(&self, uid: u64) -> Option<usize> {
        self.entries.iter().position(|e| e.uid == uid)
    }

    fn need(&self, uid: u64) -> Result<usize, SetError> {
        self.index_of(uid).ok_or_else(|| SetError::Invalid(format!("no song {uid} in the setlist")))
    }

    fn next_uid(&self) -> u64 {
        self.entries.iter().map(|e| e.uid).max().unwrap_or(0) + 1
    }

    /// Runs `edit`, then forgets the picked transition at every joint whose pair of songs it
    /// changed: a saved transition is for one pair only.
    fn edit(&mut self, edit: impl FnOnce(&mut Vec<SetEntry>)) {
        let next_of = |entries: &[SetEntry]| -> HashMap<u64, Option<u64>> {
            entries.iter().enumerate().map(|(i, e)| (e.uid, entries.get(i + 1).map(|n| n.uid))).collect()
        };
        let before = next_of(&self.entries);
        edit(&mut self.entries);
        let after = next_of(&self.entries);
        for e in &mut self.entries {
            if before.get(&e.uid) != after.get(&e.uid) {
                e.out = JointChoice::Resolve;
            }
        }
    }

    /// Adds a song at `index` (the end if past it) and returns its uid.
    pub fn insert(&mut self, index: usize, hash: &str, file: &str) -> u64 {
        let uid = self.next_uid();
        let entry = SetEntry {
            uid,
            hash: hash.into(),
            file: file.into(),
            bpm: None,
            out: JointChoice::Resolve,
            edit: TrackEdit::default(),
        };
        self.edit(|entries| entries.insert(index.min(entries.len()), entry));
        uid
    }

    /// Removes a song. Its transitions stay in the library; its neighbours become a new pair.
    pub fn remove(&mut self, uid: u64) -> Result<(), SetError> {
        let i = self.need(uid)?;
        self.edit(|entries| {
            entries.remove(i);
        });
        Ok(())
    }

    /// Puts another song in a song's place. Both of its joints are resolved afresh.
    pub fn replace(&mut self, uid: u64, hash: &str, file: &str) -> Result<(), SetError> {
        let i = self.need(uid)?;
        self.entries[i].hash = hash.into();
        self.entries[i].file = file.into();
        self.entries[i].bpm = None;
        self.entries[i].out = JointChoice::Resolve;
        // The edit was made on the old song's grid.
        self.entries[i].edit = TrackEdit::default();
        if i > 0 {
            self.entries[i - 1].out = JointChoice::Resolve;
        }
        Ok(())
    }

    /// Picks what fills the joint after song `uid`.
    pub fn set_joint(&mut self, uid: u64, choice: JointChoice) -> Result<(), SetError> {
        let i = self.need(uid)?;
        self.entries[i].out = choice;
        Ok(())
    }

    /// Moves the songs from `first` to `last` (inclusive, in setlist order) so they sit before
    /// song `before`, or at the end when `before` is `None`. The joints inside the moved range
    /// keep their transitions.
    pub fn move_range(&mut self, first: u64, last: u64, before: Option<u64>) -> Result<(), SetError> {
        let (a, b) = (self.need(first)?, self.need(last)?);
        if a > b {
            return Err(SetError::Invalid("the range ends before it starts".into()));
        }
        if let Some(target) = before {
            let t = self.need(target)?;
            if (a..=b).contains(&t) {
                return Err(SetError::Invalid("cannot move songs to inside themselves".into()));
            }
        }
        self.edit(|entries| {
            let moved: Vec<SetEntry> = entries.drain(a..=b).collect();
            let at = match before {
                Some(target) => entries.iter().position(|e| e.uid == target).unwrap_or(entries.len()),
                None => entries.len(),
            };
            entries.splice(at..at, moved);
        });
        Ok(())
    }

    /// The run around joint `joint` (between songs `joint` and `joint + 1`): the widest span of
    /// songs chained to it by joints for which `saved` holds. Returns entry indices
    /// `(first, last)`.
    pub fn run_around(&self, joint: usize, saved: impl Fn(usize) -> bool) -> (usize, usize) {
        let mut first = joint;
        while first > 0 && saved(first - 1) {
            first -= 1;
        }
        let mut last = joint + 1;
        while last + 1 < self.entries.len() && saved(last) {
            last += 1;
        }
        (first, last.min(self.entries.len().saturating_sub(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn five() -> Setlist {
        let mut set = Setlist::new("test");
        for h in ["a", "b", "c", "d", "e"] {
            set.insert(usize::MAX, h, &format!("{h}.flac"));
        }
        for e in &mut set.entries[..4] {
            e.out = JointChoice::Transition(format!("tr_{}", e.hash));
        }
        set
    }

    fn order(set: &Setlist) -> String {
        set.entries.iter().map(|e| e.hash.as_str()).collect::<Vec<_>>().join("")
    }

    fn picked(set: &Setlist) -> Vec<Option<&str>> {
        set.entries
            .iter()
            .map(|e| match &e.out {
                JointChoice::Transition(id) => Some(id.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn setlists_round_trip_through_their_file_format() {
        let mut set = five();
        set.master_bpm = Some(126.0);
        set.start = Some(-4.0);
        set.fx.push(("riser_style".into(), "2".into()));
        set.output.push(("sample_rate".into(), "44100".into()));
        set.entries[1].bpm = Some(128.0);
        set.entries[2].out = JointChoice::Auto;
        let text = set.to_text();
        assert_eq!(Setlist::parse(&text).unwrap(), set, "{text}");
        assert!(Setlist::parse("then auto\n").is_err());
        let fresh =
            Setlist::parse("song \"x.flac\" { hash = \"x\" }\nsong \"y.flac\" { hash = \"y\" uid = 1 }\n").unwrap();
        let uids: Vec<u64> = fresh.entries.iter().map(|e| e.uid).collect();
        assert_eq!(uids, vec![2, 1], "missing uids are filled in without clashing");
    }

    #[test]
    fn a_songs_track_edit_is_written_after_it_and_read_back() {
        let src = r#"setlist "t" { }
song "a.flac" { uid = 1  hash = "a" }
track {
  gain_trim = -2.00
  ramp lpf.mix from 0% at 96b to 60% at 112b
}
track clip "Acapella.flac" {
  hash = "m1"
  bpm = 128.000
  downbeat = 0.2000s
  start = 64b
  cue_in = 32b
  duration = 16b
  ramp fader from 0% at 64b to 100% at 68b
}
track loop { start = 32b  end = 40b  count = 4 }
then auto
song "b.flac" { uid = 2  hash = "b" }
"#;
        let set = Setlist::parse(src).unwrap();
        let e = &set.entries[0].edit;
        assert_eq!(e.prop("gain_trim"), Some("-2.00"));
        assert_eq!(e.effects.len(), 1);
        assert_eq!((e.clips.len(), e.clips[0].start, e.clips[0].effects.len()), (1, 64.0, 1));
        assert_eq!(e.loops, vec![crate::SongLoop { start: 32.0, end: 40.0, count: 4 }]);
        assert_eq!(set.entries[0].out, JointChoice::Auto);
        assert!(set.entries[1].edit.is_empty());
        let text = set.to_text();
        assert!(text.contains("song \"a.flac\" { uid = 1  hash = \"a\" }\ntrack {\n  gain_trim = -2.00\n"), "{text}");
        assert!(text.contains("}\ntrack clip \"Acapella.flac\" {\n"), "{text}");
        assert!(text.contains("}\ntrack loop { start = 32b  end = 40b  count = 4 }\nthen auto"), "{text}");
        assert_eq!(Setlist::parse(&text).unwrap(), set);

        // Only a `play` setting a song has may be set; replacing the song drops its edit.
        let bad = src.replace("gain_trim = -2.00", "duration = 8b");
        assert!(Setlist::parse(&bad).unwrap_err().to_string().contains("can't set `duration`"));
        assert!(Setlist::parse("track { }").is_err());
        assert!(Setlist::parse(&src.replace("count = 4", "count = 1")).is_err());
        assert!(Setlist::parse(&src.replace("end = 40b", "end = 30b")).is_err());
        let mut replaced = set.clone();
        replaced.replace(1, "c", "c.flac").unwrap();
        assert!(replaced.entries[0].edit.is_empty());
    }

    #[test]
    fn moving_a_transition_takes_its_songs_and_forgets_only_broken_joints() {
        let mut set = five();
        // a b c d e: move b→c (songs 2 and 3) to the end.
        set.move_range(2, 3, None).unwrap();
        assert_eq!(order(&set), "adebc");
        // b→c kept its transition; a→d, e→b and c (now last) are resolved afresh; d→e kept.
        assert_eq!(picked(&set), vec![None, Some("tr_d"), None, Some("tr_b"), None]);
        // Back before d.
        set.move_range(2, 3, Some(4)).unwrap();
        assert_eq!(order(&set), "abcde");
        assert!(set.move_range(2, 3, Some(3)).is_err(), "not into itself");
    }

    #[test]
    fn runs_follow_saved_joints() {
        let set = five();
        let saved = |j: usize| j != 1; // a→b saved, b→c auto, c→d and d→e saved
        assert_eq!(set.run_around(2, saved), (2, 4));
        assert_eq!(set.run_around(0, saved), (0, 1));
    }

    #[test]
    fn removing_and_replacing_reset_the_joints_they_touch() {
        let mut set = five();
        set.remove(3).unwrap();
        assert_eq!(order(&set), "abde");
        assert_eq!(picked(&set), vec![Some("tr_a"), None, Some("tr_d"), None]);
        set.replace(4, "z", "z.flac").unwrap();
        assert_eq!(order(&set), "abze");
        assert_eq!(picked(&set), vec![Some("tr_a"), None, None, None]);
    }

    mod prop {
        use super::*;
        use proptest::prelude::*;

        fn safe_label() -> impl Strategy<Value = String> {
            "[A-Za-z0-9 _\\-#\\{\\}]{1,20}"
                .prop_map(|s| s.trim().to_string())
                .prop_filter("nonempty", |s| !s.is_empty())
        }

        fn entry_strat(uid: u64) -> impl Strategy<Value = SetEntry> {
            ("[a-f0-9]{4,8}", safe_label(), proptest::option::of(90_u16..=150), 0_u8..=2, "[a-z0-9_]{3,8}").prop_map(
                move |(hash, name, bpm, j, tr_id)| SetEntry {
                    uid,
                    hash,
                    file: format!("{name}.flac"),
                    bpm: bpm.map(f64::from),
                    out: match j {
                        0 => JointChoice::Resolve,
                        1 => JointChoice::Auto,
                        _ => JointChoice::Transition(format!("tr_{tr_id}")),
                    },
                    edit: TrackEdit::default(),
                },
            )
        }

        fn setlist_strat() -> impl Strategy<Value = Setlist> {
            (
                safe_label(),
                proptest::option::of(100_u16..=140),
                proptest::option::of(-8_i16..=8),
                proptest::bool::ANY,
                proptest::collection::vec(entry_strat(1), 0..=4),
            )
                .prop_map(|(name, mbpm, start, has_fx, mut entries)| {
                    for (i, e) in entries.iter_mut().enumerate() {
                        e.uid = (i + 1) as u64;
                    }
                    if let Some(last) = entries.last_mut() {
                        last.out = JointChoice::Resolve;
                    }
                    Setlist {
                        name,
                        master_bpm: mbpm.map(f64::from),
                        start: start.map(f64::from),
                        output: if has_fx { vec![("sample_rate".into(), "44100".into())] } else { Vec::new() },
                        fx: if has_fx { vec![("riser_style".into(), "2".into())] } else { Vec::new() },
                        entries,
                    }
                })
        }

        proptest! {
            #![proptest_config(ProptestConfig {
                cases: 64,
                failure_persistence: None,
                ..ProptestConfig::default()
            })]

            #[test]
            fn generated_setlists_round_trip(set in setlist_strat()) {
                let text = set.to_text();
                let parsed = Setlist::parse(&text);
                prop_assert_eq!(parsed.unwrap(), set);
            }
        }
    }
}
