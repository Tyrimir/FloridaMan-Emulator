//! Coordinate slow allocations without locking the texture queue or heap table
//! during driver calls. See the streaming bursts in LarpCity #3919.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub(super) struct Refill {
    busy: Mutex<bool>,
    done: Condvar,
}

impl Refill {
    pub(super) const fn new() -> Self {
        Self {
            busy: Mutex::new(false),
            done: Condvar::new(),
        }
    }

    /// `take` returns None only if more capacity is needed. A failed take
    /// must release its data lock before waiting. Publish before grow returns.
    pub(super) fn get_or_grow<T>(
        &self,
        mut take: impl FnMut() -> Option<T>,
        grow: impl FnOnce() -> T,
    ) -> T {
        if let Some(piece) = take() {
            return piece;
        }
        // A stalled driver call must not stop all further allocations.
        let _permit = self.begin(Duration::from_secs(2));
        // Another thread may have installed capacity even if we didn't wait.
        take().unwrap_or_else(grow)
    }

    fn begin(&self, limit: Duration) -> Option<Permit<'_>> {
        let busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        let (mut busy, _) = self
            .done
            .wait_timeout_while(busy, limit, |b| *b)
            .unwrap_or_else(|e| e.into_inner());
        if *busy {
            // Timed out. Allocate independently without clearing the owner's flag.
            return None;
        }
        *busy = true;
        Some(Permit(self))
    }
}

struct Permit<'a>(&'a Refill);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap_or_else(|e| e.into_inner()) = false;
        self.0.done.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::thread;

    #[test]
    fn simultaneous_misses_share_new_capacity() {
        // Force eight misses *before* any allocation. Each piece represents
        // 4 MiB in a 32 MiB upload arena. No driver, timing or sleeps needed.
        const N: usize = 8;
        let missed = Barrier::new(N);
        let refill = Refill::new();
        let pieces = Mutex::new(Vec::new());
        let allocations = AtomicUsize::new(0);
        let mut offsets = thread::scope(|scope| {
            let workers: Vec<_> = (0..N)
                .map(|_| {
                    scope.spawn(|| {
                        let mut first = true;
                        refill.get_or_grow(
                            || {
                                let piece = pieces.lock().unwrap().pop();
                                if first {
                                    first = false;
                                    missed.wait();
                                }
                                piece
                            },
                            || {
                                allocations.fetch_add(1, Relaxed);
                                let mut pieces = pieces.lock().unwrap();
                                if pieces.is_empty() {
                                    pieces.extend(0..N);
                                }
                                pieces.pop().unwrap()
                            },
                        )
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(allocations.load(Relaxed), 1);
        offsets.sort_unstable();
        assert_eq!(offsets, (0..N).collect::<Vec<_>>());
    }

    #[test]
    fn existing_capacity_skips_a_busy_refill_and_timeout_keeps_its_owner() {
        let refill = Refill::new();
        let owner = refill.begin(Duration::ZERO).unwrap();
        assert_eq!(
            refill.get_or_grow(|| Some(7), || panic!("unexpected growth")),
            7
        );
        assert!(refill.begin(Duration::ZERO).is_none());
        assert!(refill.begin(Duration::ZERO).is_none());
        drop(owner);
        assert!(refill.begin(Duration::ZERO).is_some());
    }

    #[test]
    fn failed_growth_can_be_retried() {
        let refill = Refill::new();
        assert_eq!(refill.get_or_grow(|| None, || None::<u8>), None);
        assert!(refill.begin(Duration::ZERO).is_some());
        assert_eq!(refill.get_or_grow(|| None, || Some(1)), Some(1));
    }
}
