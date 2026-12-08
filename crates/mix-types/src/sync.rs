//! Locks that survive a panic elsewhere.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// `Mutex::lock` that takes the data back from a thread that panicked while holding it.
///
/// A poisoned mutex otherwise fails every later `lock()`, so one panic (in a GPU driver, say)
/// would disable the library, the engine or the setlist until the app restarts. The data a panic
/// leaves behind is at worst a half-finished edit, which is better than an app that stops working.
pub trait Relock<T: ?Sized> {
    fn relock(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> Relock<T> for Mutex<T> {
    fn relock(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_lock_poisoned_by_a_panic_still_opens() {
        let m = Arc::new(Mutex::new(1));
        let held = Arc::clone(&m);
        let _ = std::thread::spawn(move || {
            let mut g = held.lock().unwrap();
            *g = 2;
            panic!("poison it");
        })
        .join();
        assert!(m.is_poisoned());
        assert_eq!(*m.relock(), 2);
    }
}
