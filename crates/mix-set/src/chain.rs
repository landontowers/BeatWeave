//! A set chain (`.chain`): an ordered sequence of independent `.set` setlists linked by
//! transitions between the last song of one set and the first song of the next.
//!
//! ```text
//! # BeatWeave set chain (v2)
//! chain "Festival Night" {
//!   sample_rate = 44100
//! }
//!
//! set "Warmup.set" { uid = 1 }
//! then "tr_7f3a0c51d2e8"
//! set "Peak Hour.set" { uid = 2 }
//! then auto
//! set "Closing.set" { uid = 3 }
//! ```

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::setlist::{JointChoice, SetEntry, Setlist};
use crate::text::{self, quote};
use crate::{SetError, is_valid_id};

const OUTPUT_KEYS: &[&str] = &["sample_rate", "target_lufs", "true_peak_ceiling"];

#[derive(Debug, Clone, PartialEq)]
pub struct ChainEntry {
    pub uid: u64,
    /// Path to the `.set` file (relative to the `.chain` file's directory when possible, else absolute).
    pub path: String,
    /// Transition choice from this set's last song into the next set's first song.
    pub out: JointChoice,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetChain {
    pub name: String,
    pub output: Vec<(String, String)>,
    pub entries: Vec<ChainEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChainSubSet {
    pub uid: u64,
    pub path: String,
    pub resolved_path: PathBuf,
    pub setlist: Setlist,
    /// Range `[start, start + count)` in the flattened `Setlist::entries`.
    pub song_start: usize,
    pub song_count: usize,
    pub out: JointChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainJointOwner {
    /// An internal joint inside `subsets[set_index]`.
    SubSet { set_index: usize, local_joint: usize },
    /// The boundary joint linking `subsets[from_set_index]`'s last song to the next set's first song.
    Boundary { from_set_index: usize },
}

#[derive(Debug, Clone)]
pub struct FlattenedChain {
    pub setlist: Setlist,
    pub subsets: Vec<ChainSubSet>,
    pub joint_owners: Vec<ChainJointOwner>,
}

impl SetChain {
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), ..Default::default() }
    }

    pub fn parse(src: &str) -> Result<Self, SetError> {
        let mut chain = SetChain::default();
        for item in text::items(src)? {
            match item.keyword.as_str() {
                "chain" => {
                    chain.name = text::string_arg(src, &item, 0).unwrap_or_default();
                    if let Some(body) = item.body {
                        let props = text::assigns(src, body)?;
                        for a in props.iter().filter(|a| OUTPUT_KEYS.contains(&a.key.as_str())) {
                            chain
                                .output
                                .push((a.key.clone(), text::value_text(src, body, a, "set {".len()).to_string()));
                        }
                        if let Some(a) = props.iter().find(|a| !OUTPUT_KEYS.contains(&a.key.as_str())) {
                            return Err(SetError::at(
                                src,
                                body.start + a.span.start - "set {".len(),
                                format!("unknown chain setting `{}`", a.key),
                            ));
                        }
                    }
                }
                "set" => {
                    let path = text::string_arg(src, &item, 0)?;
                    let props = match item.body {
                        Some(body) => text::assigns(src, body)?,
                        None => Vec::new(),
                    };
                    let uid = text::want_number(src, &props, "uid")?.map_or(0, |n| n.max(0.0) as u64);
                    chain.entries.push(ChainEntry { uid, path, out: JointChoice::Resolve });
                }
                "then" => {
                    let choice = match item.args.first().map(|t| &t.kind) {
                        Some(mix_dsl::lexer::TokenKind::StringLit(id)) => {
                            if !is_valid_id(id) {
                                return Err(SetError::at(src, item.at, format!("invalid transition id `{id}`")));
                            }
                            JointChoice::Transition(id.clone())
                        }
                        Some(mix_dsl::lexer::TokenKind::Ident(w)) if w == "auto" => JointChoice::Auto,
                        _ => {
                            return Err(SetError::at(
                                src,
                                item.at,
                                "write `then \"<transition id>\"` or `then auto`".into(),
                            ));
                        }
                    };
                    let last = chain
                        .entries
                        .last_mut()
                        .ok_or_else(|| SetError::at(src, item.at, "`then` must follow a `set`".into()))?;
                    last.out = choice;
                }
                other => return Err(SetError::at(src, item.at, format!("unknown item `{other}` in a set chain"))),
            }
        }
        let mut seen = HashSet::new();
        let mut next = chain.entries.iter().map(|e| e.uid).max().unwrap_or(0) + 1;
        for e in &mut chain.entries {
            if e.uid == 0 || !seen.insert(e.uid) {
                e.uid = next;
                seen.insert(next);
                next += 1;
            }
        }
        Ok(chain)
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from("# BeatWeave set chain (v2)\n");
        out.push_str(&format!("chain {} {{\n", quote(&self.name)));
        for (k, v) in &self.output {
            out.push_str(&format!("  {k} = {v}\n"));
        }
        out.push_str("}\n\n");
        for (i, e) in self.entries.iter().enumerate() {
            out.push_str(&format!("set {} {{ uid = {} }}\n", quote(&e.path), e.uid));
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
        self.index_of(uid).ok_or_else(|| SetError::Invalid(format!("no set {uid} in the chain")))
    }

    fn next_uid(&self) -> u64 {
        self.entries.iter().map(|e| e.uid).max().unwrap_or(0) + 1
    }

    fn edit(&mut self, edit: impl FnOnce(&mut Vec<ChainEntry>)) {
        let next_of = |entries: &[ChainEntry]| -> HashMap<u64, Option<u64>> {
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

    pub fn insert(&mut self, index: usize, path: &str) -> u64 {
        let uid = self.next_uid();
        let entry = ChainEntry { uid, path: path.into(), out: JointChoice::Resolve };
        self.edit(|entries| entries.insert(index.min(entries.len()), entry));
        uid
    }

    pub fn remove(&mut self, uid: u64) -> Result<(), SetError> {
        let i = self.need(uid)?;
        self.edit(|entries| {
            entries.remove(i);
        });
        Ok(())
    }

    pub fn move_to(&mut self, uid: u64, to_index: usize) -> Result<(), SetError> {
        let from = self.need(uid)?;
        let to = to_index.min(self.entries.len().saturating_sub(1));
        if from == to {
            return Ok(());
        }
        self.edit(|entries| {
            let item = entries.remove(from);
            entries.insert(to, item);
        });
        Ok(())
    }

    pub fn set_joint(&mut self, uid: u64, choice: JointChoice) -> Result<(), SetError> {
        let i = self.need(uid)?;
        if i + 1 >= self.entries.len() {
            return Err(SetError::Invalid("the last set in a chain has no outgoing transition".into()));
        }
        self.entries[i].out = choice;
        Ok(())
    }
}

pub fn resolve_chain_set_path(chain_dir: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() { p.to_path_buf() } else { chain_dir.join(p) }
}

/// Flattens a [`SetChain`] into a virtual [`Setlist`] while keeping each referenced `.set`
/// independent and tracking which set or boundary owns each joint.
pub fn flatten_chain(
    chain: &SetChain,
    chain_dir: &Path,
    mut load_set: impl FnMut(&Path) -> Result<Setlist, SetError>,
) -> Result<FlattenedChain, SetError> {
    if chain.entries.is_empty() {
        return Err(SetError::Invalid("the set chain has no setlists".into()));
    }

    let mut subsets = Vec::with_capacity(chain.entries.len());
    let mut flat_entries: Vec<SetEntry> = Vec::new();
    let mut joint_owners = Vec::new();
    let mut next_uid = 1u64;

    for (set_index, chain_entry) in chain.entries.iter().enumerate() {
        let resolved_path = resolve_chain_set_path(chain_dir, &chain_entry.path);
        let setlist = load_set(&resolved_path)?;
        if setlist.entries.is_empty() {
            return Err(SetError::Invalid(format!("setlist `{}` has no songs", setlist.name)));
        }
        let song_start = flat_entries.len();
        let song_count = setlist.entries.len();
        let has_next_set = set_index + 1 < chain.entries.len();

        for (entry_index, entry) in setlist.entries.iter().enumerate() {
            let is_last_in_set = entry_index + 1 == song_count;
            let out = if !is_last_in_set {
                entry.out.clone()
            } else if has_next_set {
                chain_entry.out.clone()
            } else {
                JointChoice::Resolve
            };
            flat_entries.push(SetEntry {
                uid: next_uid,
                hash: entry.hash.clone(),
                file: entry.file.clone(),
                bpm: entry.bpm.or(setlist.master_bpm),
                out,
                edit: entry.edit.clone(),
            });
            next_uid += 1;

            if !is_last_in_set {
                joint_owners.push(ChainJointOwner::SubSet { set_index, local_joint: entry_index });
            } else if has_next_set {
                joint_owners.push(ChainJointOwner::Boundary { from_set_index: set_index });
            }
        }

        subsets.push(ChainSubSet {
            uid: chain_entry.uid,
            path: chain_entry.path.clone(),
            resolved_path,
            setlist,
            song_start,
            song_count,
            out: chain_entry.out.clone(),
        });
    }

    let first = &subsets[0].setlist;
    let setlist = Setlist {
        name: if chain.name.trim().is_empty() { "Set Chain".into() } else { chain.name.clone() },
        master_bpm: None,
        start: first.start,
        output: if chain.output.is_empty() { first.output.clone() } else { chain.output.clone() },
        fx: first.fx.clone(),
        entries: flat_entries,
    };

    Ok(FlattenedChain { setlist, subsets, joint_owners })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_set(name: &str, master_bpm: Option<f64>, songs: &[(&str, &str)]) -> Setlist {
        let mut s = Setlist::new(name);
        s.master_bpm = master_bpm;
        for (i, (file, hash)) in songs.iter().enumerate() {
            s.entries.push(SetEntry {
                uid: (i + 1) as u64,
                hash: (*hash).into(),
                file: (*file).into(),
                bpm: None,
                out: JointChoice::Resolve,
                edit: Default::default(),
            });
        }
        s
    }

    #[test]
    fn chain_parse_round_trip_and_edit_resets_changed_boundary_only() {
        let mut chain = SetChain::new("All Night");
        let u1 = chain.insert(0, "warmup.set");
        let u2 = chain.insert(1, "peak.set");
        let u3 = chain.insert(2, "closing.set");
        chain.set_joint(u1, JointChoice::Transition("tr_12".into())).unwrap();
        chain.set_joint(u2, JointChoice::Auto).unwrap();

        let text = chain.to_text();
        let parsed = SetChain::parse(&text).unwrap();
        assert_eq!(parsed, chain);

        // Moving closing before peak changes u1->u2 and u2->u3, so both reset; inserting at end keeps u1->u3?
        let mut c2 = parsed.clone();
        c2.move_to(u3, 1).unwrap();
        assert_eq!(c2.entries[0].out, JointChoice::Resolve);
        assert_eq!(c2.entries[1].out, JointChoice::Resolve);
    }

    #[test]
    fn flatten_chain_preserves_subset_tempos_and_maps_boundary_joints() {
        let mut chain = SetChain::new("Festival");
        let u1 = chain.insert(0, "a.set");
        let _u2 = chain.insert(1, "b.set");
        chain.set_joint(u1, JointChoice::Transition("tr_bridge".into())).unwrap();

        let mut a = mk_set("Warmup", Some(122.0), &[("a1.flac", "ha1"), ("a2.flac", "ha2")]);
        a.entries[0].out = JointChoice::Auto;
        let b = mk_set("Peak", Some(128.0), &[("b1.flac", "hb1"), ("b2.flac", "hb2")]);

        let flat =
            flatten_chain(
                &chain,
                Path::new("/sets"),
                |p| {
                    if p.ends_with("a.set") { Ok(a.clone()) } else { Ok(b.clone()) }
                },
            )
            .unwrap();

        assert_eq!(flat.setlist.entries.len(), 4);
        assert_eq!(flat.setlist.entries[0].bpm, Some(122.0));
        assert_eq!(flat.setlist.entries[1].bpm, Some(122.0));
        assert_eq!(flat.setlist.entries[2].bpm, Some(128.0));
        assert_eq!(flat.setlist.entries[3].bpm, Some(128.0));

        assert_eq!(flat.setlist.entries[0].out, JointChoice::Auto);
        assert_eq!(flat.setlist.entries[1].out, JointChoice::Transition("tr_bridge".into()));
        assert_eq!(flat.setlist.entries[2].out, JointChoice::Resolve);

        assert_eq!(
            flat.joint_owners,
            vec![
                ChainJointOwner::SubSet { set_index: 0, local_joint: 0 },
                ChainJointOwner::Boundary { from_set_index: 0 },
                ChainJointOwner::SubSet { set_index: 1, local_joint: 0 },
            ]
        );
    }
}
