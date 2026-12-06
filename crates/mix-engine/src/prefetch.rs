//! Decodes the songs a playing mix needs next on a background thread.
//!
//! Without it the audio producer decodes a whole file the moment a song starts, which takes
//! longer than the output buffer lasts and drops out. The engine tells the prefetcher which
//! tracks start soon (nearest first); a worker thread decodes them, and the engine takes the
//! result when the song starts. If the worker is decoding that very track, the engine waits for
//! it instead of decoding it a second time.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use mix_analysis::DecodedFlac;
use mix_stems::StemCache;

use crate::renderer::{DecodedTrackStems, decode_and_resample_track, decode_track_stems};

/// A decoded track and its stems (when separated stems are cached).
pub(crate) struct Prefetched {
    pub source: Arc<DecodedFlac>,
    pub stems: Option<DecodedTrackStems>,
}

#[derive(Default)]
struct State {
    /// Tracks to decode, nearest first.
    wanted: Vec<(String, PathBuf)>,
    ready: HashMap<String, Prefetched>,
    /// Tracks that failed to decode: not retried (the engine reports the error itself).
    failed: HashSet<String>,
    busy: Option<String>,
    stop: bool,
}

struct Shared {
    state: Mutex<State>,
    /// Wakes the worker when the wanted list changes or on stop.
    work: Condvar,
    /// Wakes a caller waiting for the track the worker is decoding.
    done: Condvar,
}

/// Owns the worker thread; dropping it stops the worker (after any decode in progress).
pub struct Prefetcher {
    shared: Arc<Shared>,
}

impl Prefetcher {
    pub fn start(sample_rate: u32, stem_cache: Option<StemCache>) -> Self {
        let shared = Arc::new(Shared { state: Mutex::new(State::default()), work: Condvar::new(), done: Condvar::new() });
        let worker = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("djmix-prefetch".into())
            .spawn(move || run(&worker, sample_rate, stem_cache.as_ref()))
            .expect("spawn prefetch thread");
        Prefetcher { shared }
    }

    /// Replaces the tracks wanted, nearest first. Decoded tracks no longer wanted are dropped.
    pub fn want(&self, tracks: Vec<(String, PathBuf)>) {
        let Ok(mut s) = self.shared.state.lock() else { return };
        if s.wanted == tracks {
            return;
        }
        s.ready.retain(|id, _| tracks.iter().any(|(t, _)| t == id));
        s.wanted = tracks;
        self.shared.work.notify_all();
    }

    /// Whether `id` is decoded and waiting.
    pub fn is_ready(&self, id: &str) -> bool {
        self.shared.state.lock().map(|s| s.ready.contains_key(id)).unwrap_or(false)
    }

    /// Takes track `id` if it is decoded, waiting first if the worker is decoding it now.
    pub(crate) fn take(&self, id: &str) -> Option<Prefetched> {
        let mut s = self.shared.state.lock().ok()?;
        while s.busy.as_deref() == Some(id) {
            s = self.shared.done.wait(s).ok()?;
        }
        let got = s.ready.remove(id);
        if got.is_some() {
            s.wanted.retain(|(t, _)| t != id);
        }
        got
    }
}

impl Drop for Prefetcher {
    fn drop(&mut self) {
        if let Ok(mut s) = self.shared.state.lock() {
            s.stop = true;
        }
        self.shared.work.notify_all();
    }
}

fn run(shared: &Shared, sample_rate: u32, stem_cache: Option<&StemCache>) {
    loop {
        let (id, path) = {
            let Ok(mut s) = shared.state.lock() else { return };
            loop {
                if s.stop {
                    return;
                }
                let next = s
                    .wanted
                    .iter()
                    .find(|(id, _)| !s.ready.contains_key(id) && !s.failed.contains(id))
                    .cloned();
                if let Some(next) = next {
                    s.busy = Some(next.0.clone());
                    break next;
                }
                s = match shared.work.wait(s) {
                    Ok(s) => s,
                    Err(_) => return,
                };
            }
        };

        // A decoder panic must still clear `busy`, or the engine would wait for this track forever.
        let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decode_and_resample_track(&path, sample_rate).map(|d| {
                let len = d.left.len();
                let stems = stem_cache.and_then(|sc| decode_track_stems(&path, Some(len), sample_rate, sc).ok().flatten());
                Prefetched { source: Arc::new(d), stems }
            })
        }))
        .unwrap_or_else(|_| Err(mix_types::MixError::DspProcess(format!("decoding {} panicked", path.display()))));

        let Ok(mut s) = shared.state.lock() else { return };
        s.busy = None;
        match decoded {
            Ok(p) if s.wanted.iter().any(|(t, _)| *t == id) => {
                s.ready.insert(id, p);
            }
            Ok(_) => {}
            Err(_) => {
                s.failed.insert(id);
            }
        }
        shared.done.notify_all();
    }
}
