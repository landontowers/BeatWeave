//! Decodes the songs a playing mix needs next on a background thread.
//!
//! Without it the audio producer decodes a whole file the moment a song starts, which takes
//! longer than the output buffer lasts and drops out. The engine tells the prefetcher which
//! tracks start soon (nearest first); a worker thread decodes them, and the engine takes the
//! result when the song starts without ever blocking the real-time producer thread.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use mix_types::{MixError, Relock};

use crate::renderer::{
    DecodedAudio, DecodedTrackStems, StemFailureHook, decode_and_resample_track_cancellable,
    decode_track_stems_cancellable,
};

/// A decoded track and its stems (when separated stems are cached and needed).
pub(crate) struct Prefetched {
    pub source: Arc<DecodedAudio>,
    pub stems: Option<DecodedTrackStems>,
    pub checked_stems: bool,
    /// Why the cached stems could not be read: the song then plays its full mix.
    pub stem_error: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct WantedTrack {
    pub id: String,
    pub path: PathBuf,
    pub need_stems: bool,
}

#[derive(Default)]
struct State {
    /// Tracks to decode, nearest first.
    wanted: Vec<WantedTrack>,
    ready: HashMap<String, Prefetched>,
    /// Tracks that failed to decode: `id -> error message`.
    failed: HashMap<String, String>,
    busy: Option<String>,
    active_cancel: Option<Arc<AtomicBool>>,
    stop: bool,
}

struct Shared {
    state: Mutex<State>,
    /// Wakes the worker when the wanted list changes or on stop.
    work: Condvar,
}

/// Owns the worker thread; dropping it stops and cancels any decode in progress.
pub struct Prefetcher {
    shared: Arc<Shared>,
}

impl Prefetcher {
    pub fn start(
        sample_rate: u32,
        stem_cache: Option<mix_stems::StemCache>,
        on_stem_failure: Option<StemFailureHook>,
    ) -> Result<Self, MixError> {
        let shared = Arc::new(Shared { state: Mutex::new(State::default()), work: Condvar::new() });
        let worker = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("djmix-prefetch".into())
            .spawn(move || run(&worker, sample_rate, stem_cache.as_ref(), on_stem_failure.as_ref()))
            .map_err(|e| MixError::DspInit(format!("failed to spawn prefetch thread: {e}")))?;
        Ok(Prefetcher { shared })
    }

    /// Replaces the tracks wanted, nearest first. Decoded tracks no longer wanted are dropped.
    pub(crate) fn want(&self, tracks: Vec<WantedTrack>) {
        let mut s = self.shared.state.relock();
        if s.wanted == tracks {
            return;
        }
        s.ready.retain(|id, _| tracks.iter().any(|t| t.id == *id));
        s.wanted = tracks;
        self.shared.work.notify_all();
    }

    /// Requests `id` at top priority without blocking.
    pub(crate) fn want_now(&self, id: String, path: PathBuf, need_stems: bool) {
        let mut s = self.shared.state.relock();
        if s.ready.contains_key(&id) || s.failed.contains_key(&id) || s.busy.as_deref() == Some(id.as_str()) {
            return;
        }
        if let Some(pos) = s.wanted.iter().position(|t| t.id == id) {
            if pos == 0 {
                if need_stems {
                    s.wanted[0].need_stems = true;
                }
                return;
            }
            s.wanted.remove(pos);
        }
        s.wanted.insert(0, WantedTrack { id, path, need_stems });
        self.shared.work.notify_all();
    }

    /// Whether `id` is decoded and waiting.
    pub fn is_ready(&self, id: &str) -> bool {
        self.shared.state.relock().ready.contains_key(id)
    }

    /// Non-blocking take: returns `Some` only if `id` is already decoded.
    pub(crate) fn try_take(&self, id: &str) -> Option<Prefetched> {
        let mut s = self.shared.state.relock();
        let got = s.ready.remove(id);
        if got.is_some() {
            s.wanted.retain(|t| t.id != id);
        }
        got
    }

    /// Takes a recorded decode error for `id` (if this track failed to decode).
    pub(crate) fn take_failed(&self, id: &str) -> Option<String> {
        let mut s = self.shared.state.relock();
        let err = s.failed.remove(id);
        if err.is_some() {
            s.wanted.retain(|t| t.id != id);
        }
        err
    }
}

impl Drop for Prefetcher {
    fn drop(&mut self) {
        let mut s = self.shared.state.relock();
        s.stop = true;
        if let Some(cancel) = &s.active_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.shared.work.notify_all();
    }
}

fn run(
    shared: &Shared,
    sample_rate: u32,
    stem_cache: Option<&mix_stems::StemCache>,
    on_stem_failure: Option<&StemFailureHook>,
) {
    loop {
        let (job, cancel) = {
            let mut s = shared.state.relock();
            loop {
                if s.stop {
                    return;
                }
                let next =
                    s.wanted.iter().find(|t| !s.ready.contains_key(&t.id) && !s.failed.contains_key(&t.id)).cloned();
                if let Some(next) = next {
                    let cancel = Arc::new(AtomicBool::new(false));
                    s.busy = Some(next.id.clone());
                    s.active_cancel = Some(Arc::clone(&cancel));
                    break (next, cancel);
                }
                s = shared.work.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
        };

        // A decoder panic must still clear `busy`, or the engine would wait for this track forever.
        let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decode_and_resample_track_cancellable(&job.path, sample_rate, Some(&cancel)).and_then(|d| {
                let len = d.left.len();
                let mut stem_error = None;
                let stems = match stem_cache.filter(|_| job.need_stems) {
                    Some(sc) => {
                        match decode_track_stems_cancellable(&job.path, Some(len), sample_rate, sc, Some(&cancel)) {
                            Ok(stems) => stems,
                            Err(e) if cancel.load(Ordering::Relaxed) => return Err(e),
                            // Unreadable stems must not silence the song: it plays its full mix.
                            Err(e) => {
                                if let Some(hook) = on_stem_failure {
                                    hook(&job.path, &e.to_string());
                                }
                                stem_error = Some(e.to_string());
                                None
                            }
                        }
                    }
                    None => None,
                };
                Ok(Prefetched { source: Arc::new(d), stems, checked_stems: job.need_stems, stem_error })
            })
        }))
        .unwrap_or_else(|_| Err(MixError::DspProcess(format!("decoding {} panicked", job.path.display()))));

        let mut s = shared.state.relock();
        s.busy = None;
        s.active_cancel = None;
        if s.stop || cancel.load(Ordering::Relaxed) {
            continue;
        }
        match decoded {
            Ok(p) if s.wanted.iter().any(|t| t.id == job.id) => {
                s.ready.insert(job.id, p);
            }
            Ok(_) => {}
            Err(e) => {
                s.failed.insert(job.id, e.to_string());
            }
        }
    }
}
