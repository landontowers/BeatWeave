//! What may change in a setlist while it plays (design §5.2–§5.3a).
//!
//! Measured from the playhead, the set falls into zones:
//!
//! - **started**: songs and transitions that have begun (or begin within
//!   [`STARTED_GUARD_BEATS`], the time an edit takes to reach the audio). Nothing about them may
//!   change, except where a playing song ends: its transition out may still change while that
//!   transition is ahead.
//! - **armed**: songs that start within the lock margin ([`lock_beats`]). They stay where they
//!   are in the order and keep their tempo, so their audio is decoded in time; the transition
//!   into one may still be switched until it begins.
//! - **future**: everything after that, free to edit.

use crate::compile::CompiledSet;
use crate::setlist::Setlist;

/// The lock margin is the longer of these.
pub const LOCK_MIN_BEATS: f64 = 16.0;
pub const LOCK_MIN_SEC: f64 = 8.0;

/// What starts this close to the playhead counts as started: the audio output runs a little
/// ahead, and an edit takes a moment to compile and reach the engine.
pub const STARTED_GUARD_BEATS: f64 = 2.0;

/// The lock margin, in beats, at tempo `bpm`.
pub fn lock_beats(bpm: f64) -> f64 {
    LOCK_MIN_BEATS.max(LOCK_MIN_SEC * bpm.max(1.0) / 60.0)
}

/// Checks that compiling `new` instead of `old` leaves what is playing alone, with the
/// playhead at mix beat `playhead` and tempo `bpm`. `set` and `new_set` are the setlists they
/// were compiled from.
pub fn check_live_edit(
    set: &Setlist,
    old: &CompiledSet,
    new_set: &Setlist,
    new: &CompiledSet,
    playhead: f64,
    bpm: f64,
) -> Result<(), String> {
    const EPS: f64 = 1e-6;
    let started = playhead + STARTED_GUARD_BEATS;
    let locked = playhead + lock_beats(bpm);
    let name = |uid: u64| -> String {
        set.entries
            .iter()
            .find(|e| e.uid == uid)
            .map(|e| {
                let file = e.file.rsplit(['/', '\\']).next().unwrap_or(&e.file);
                let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
                format!("“{stem}”")
            })
            .unwrap_or_else(|| "that song".into())
    };

    for (i, op) in old.positions.iter().enumerate() {
        if op.start_beat >= locked {
            break;
        }
        let playing = op.start_beat <= started;
        let hash = |s: &Setlist| s.entries.iter().find(|e| e.uid == op.uid).map(|e| e.hash.clone());
        let np = new.positions.get(i).filter(|np| np.uid == op.uid && hash(set) == hash(new_set));
        let Some(np) = np else {
            return Err(if playing {
                format!("{} has already started: it stays where it is while the set plays.", name(op.uid))
            } else {
                format!("{} is up next, too soon to move, remove or replace it.", name(op.uid))
            });
        };
        if (np.bpm - op.bpm).abs() > EPS {
            return Err(format!("{} is playing or up next: its tempo can't change now.", name(op.uid)));
        }
        if playing {
            if (np.start_beat - op.start_beat).abs() > EPS
                || (np.cue_beat - op.cue_beat).abs() > EPS
                || np.deck != op.deck
            {
                return Err(format!("{} has already started: the transition into it can't change now.", name(op.uid)));
            }
            // A loop that changes must do so after the lock: where the song plays up to then
            // stays as it was.
            let changed = op
                .loops
                .iter()
                .filter(|l| !np.loops.contains(l))
                .map(|l| op.zero() + crate::heard_beat(&op.loops, l.start))
                .chain(
                    np.loops
                        .iter()
                        .filter(|l| !op.loops.contains(l))
                        .map(|l| np.zero() + crate::heard_beat(&np.loops, l.start)),
                )
                .fold(f64::INFINITY, f64::min);
            if changed < locked {
                return Err(format!(
                    "{} is playing: a loop this close to the playhead can't change now.",
                    name(op.uid)
                ));
            }
        } else if np.start_beat <= started {
            return Err(format!("That would start {} now or in the past: too late for that change.", name(op.uid)));
        }
    }

    // A transition that has begun stays as it is; and none may begin behind the playhead.
    for (j, nj) in new.joints.iter().enumerate() {
        if nj.at_beat > started {
            continue;
        }
        let same = old.joints.get(j).is_some_and(|oj| {
            oj.from_uid == nj.from_uid
                && oj.to_uid == nj.to_uid
                && (oj.at_beat - nj.at_beat).abs() <= EPS
                && oj.transition.to_text() == nj.transition.to_text()
        });
        if !same {
            return Err(format!(
                "The transition from {} into {} would start now or already has: too late to change it.",
                name(nj.from_uid),
                name(nj.to_uid)
            ));
        }
    }
    for (j, oj) in old.joints.iter().enumerate() {
        if oj.at_beat <= started && new.joints.get(j).is_none_or(|nj| nj.at_beat > started) {
            return Err(format!(
                "The transition from {} into {} is playing: it can't change now.",
                name(oj.from_uid),
                name(oj.to_uid)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::compile_setlist;
    use crate::compile::tests::{library, setlist};
    use crate::setlist::JointChoice;
    use crate::store::TransitionStore;
    use crate::transition::tests::sample;

    // Songs of 256 beats at 120 BPM. a→b saved (`sample`: exit 64, 16 beats, entry 0), so b
    // starts at beat 64; b→c auto (exit 192), so c starts at 64 + 192 = 256.
    fn setup() -> (Setlist, TransitionStore, std::collections::HashMap<String, crate::compile::SongInfo>) {
        let mut ab2 = sample("tr_ab2", "a", "b");
        ab2.exit = 96.0;
        let store = TransitionStore::in_memory(vec![sample("tr_ab", "a", "b"), ab2]);
        let mut set = setlist("abc");
        let a = set.entries[0].uid;
        set.set_joint(a, JointChoice::Transition("tr_ab".into())).unwrap();
        (set, store, library(256.0))
    }

    #[test]
    fn edits_ahead_of_the_lock_margin_are_free() {
        let (set, store, songs) = setup();
        let old = compile_setlist(&set, &store, &songs).unwrap();
        assert_eq!(old.positions[1].start_beat, 64.0);
        assert_eq!(old.positions[2].start_beat, 256.0);

        // Playing a (beat 10): replacing c, far ahead, is fine.
        let mut edited = set.clone();
        edited.replace(set.entries[2].uid, "d", "d.flac").unwrap();
        let new = compile_setlist(&edited, &store, &songs).unwrap();
        check_live_edit(&set, &old, &edited, &new, 10.0, 120.0).unwrap();

        // Removing a, which is playing, is not.
        let mut removed = set.clone();
        removed.remove(set.entries[0].uid).unwrap();
        let new = compile_setlist(&removed, &store, &songs).unwrap();
        let err = check_live_edit(&set, &old, &removed, &new, 10.0, 120.0).unwrap_err();
        assert!(err.contains("“a”") && err.contains("already started"), "{err}");
    }

    #[test]
    fn the_next_song_is_locked_but_its_transition_can_switch_until_it_starts() {
        let (set, store, songs) = setup();
        let old = compile_setlist(&set, &store, &songs).unwrap();
        // 56: b starts at 64, inside the lock margin (16 beats at 120 BPM).
        let mut replaced = set.clone();
        replaced.replace(set.entries[1].uid, "d", "d.flac").unwrap();
        let new = compile_setlist(&replaced, &store, &songs).unwrap();
        let err = check_live_edit(&set, &old, &replaced, &new, 56.0, 120.0).unwrap_err();
        assert!(err.contains("up next"), "{err}");
        // At 40 it is still in the future.
        check_live_edit(&set, &old, &replaced, &new, 40.0, 120.0).unwrap();

        // Switching a→b to the variant that leaves a later (exit 96): fine at 56 …
        let mut switched = set.clone();
        switched.set_joint(set.entries[0].uid, JointChoice::Transition("tr_ab2".into())).unwrap();
        let new = compile_setlist(&switched, &store, &songs).unwrap();
        assert_eq!(new.positions[1].start_beat, 96.0);
        check_live_edit(&set, &old, &switched, &new, 56.0, 120.0).unwrap();
        // … not once the transition has begun.
        let err = check_live_edit(&set, &old, &switched, &new, 63.0, 120.0).unwrap_err();
        assert!(err.contains("started"), "{err}");

        // Switching back from the late variant at beat 90 would start b behind the playhead.
        let err = check_live_edit(&switched, &new, &set, &old, 90.0, 120.0).unwrap_err();
        assert!(err.contains("too late"), "{err}");
    }

    #[test]
    fn the_playing_song_keeps_its_tempo() {
        let (set, store, songs) = setup();
        let old = compile_setlist(&set, &store, &songs).unwrap();
        let mut faster = set.clone();
        faster.master_bpm = Some(124.0);
        let new = compile_setlist(&faster, &store, &songs).unwrap();
        let err = check_live_edit(&set, &old, &faster, &new, 10.0, 120.0).unwrap_err();
        assert!(err.contains("tempo"), "{err}");
        // A later song's tempo is free.
        let mut later = set.clone();
        later.entries[2].bpm = Some(126.0);
        let new = compile_setlist(&later, &store, &songs).unwrap();
        check_live_edit(&set, &old, &later, &new, 10.0, 120.0).unwrap();
    }

    #[test]
    fn lock_margin_is_the_longer_of_16_beats_and_8_seconds() {
        assert_eq!(lock_beats(120.0), 16.0);
        assert_eq!(lock_beats(150.0), 20.0);
    }
}
