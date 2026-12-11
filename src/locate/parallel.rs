//! Scoped-thread bands for the search passes. Results never depend on the
//! thread count: bands are contiguous and returned in order.
use crate::error::Result;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

type Check<'a> = &'a mut dyn FnMut() -> Result<()>;

/// Worker threads for the search passes. Bounded: the
/// passes are memory-bound well before every core of a large machine is busy.
fn workers() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8)
}

// Spawning costs tens of microseconds; small searches stay on the caller's thread.
const PARALLEL_MIN_WORK: usize = 1 << 16;

/// Run `job` over `items` split into contiguous bands on scoped threads,
/// returning each band's final state in band order. Items of one band are
/// visited in order. The calling thread works the first band and polls the
/// fail-safe `check` before each item, then keeps polling it (at least once a
/// millisecond) until every other band has finished, stopping the other bands
/// on error. A panicking band stops the others before the panic is resumed.
pub(crate) fn parallel<I, S>(
    items: Vec<I>,
    work: usize,
    init: impl Fn() -> S + Sync,
    job: impl Fn(&mut S, I) + Sync,
    check: Check<'_>,
) -> Result<Vec<S>>
where
    I: Send,
    S: Send,
{
    let threads = workers().min(work / PARALLEL_MIN_WORK);
    parallel_bands(items, threads, init, job, check)
}

/// Sets the shared abort flag when its thread unwinds, so a panic in one band
/// stops the others instead of leaving the scope waiting for all of them.
struct AbortOnPanic<'a>(&'a AtomicBool);

impl Drop for AbortOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.store(true, Ordering::Relaxed);
        }
    }
}

/// Counts a worker band as finished when it returns or unwinds. The joining
/// caller reads the count instead of `JoinHandle::is_finished`, which turns
/// true only after the thread has fully exited.
struct Finished<'a>(&'a AtomicUsize);

impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Release);
    }
}

/// [`parallel`] with an explicit band count (clamped to `1..=items.len()`).
fn parallel_bands<I, S>(
    items: Vec<I>,
    threads: usize,
    init: impl Fn() -> S + Sync,
    job: impl Fn(&mut S, I) + Sync,
    check: Check<'_>,
) -> Result<Vec<S>>
where
    I: Send,
    S: Send,
{
    let threads = threads.min(items.len()).max(1);
    let band = items.len().div_ceil(threads).max(1);
    let mut bands = Vec::with_capacity(threads);
    let mut rest = items;
    while rest.len() > band {
        let tail = rest.split_off(band);
        bands.push(rest);
        rest = tail;
    }
    bands.push(rest);
    let abort = AtomicBool::new(false);
    let done = AtomicUsize::new(0);
    let (init, job, abort, done) = (&init, &job, &abort, &done);
    std::thread::scope(|scope| {
        let mut bands = bands.into_iter();
        let first = bands.next().unwrap_or_default();
        let handles: Vec<_> = bands
            .map(|band| {
                scope.spawn(move || {
                    // Dropped last: the abort flag is set before the count.
                    let _finished = Finished(done);
                    let _guard = AbortOnPanic(abort);
                    let mut state = init();
                    for item in band {
                        if abort.load(Ordering::Relaxed) {
                            break;
                        }
                        job(&mut state, item);
                    }
                    state
                })
            })
            .collect();
        let mut result = Ok(());
        let state = {
            let _guard = AbortOnPanic(abort);
            let mut state = init();
            for item in first {
                if abort.load(Ordering::Relaxed) {
                    break; // another band panicked; join below resumes it
                }
                if let Err(error) = check() {
                    abort.store(true, Ordering::Relaxed);
                    result = Err(error);
                    break;
                }
                job(&mut state, item);
            }
            // Keep honouring the fail-safe while the other bands finish:
            // yield for up to JOIN_SPIN (bands of equal size usually end
            // together), then sleep between polls.
            let joining = std::time::Instant::now();
            while result.is_ok() && done.load(Ordering::Acquire) < handles.len() {
                if let Err(error) = check() {
                    abort.store(true, Ordering::Relaxed);
                    result = Err(error);
                    break;
                }
                if joining.elapsed() < JOIN_SPIN {
                    std::thread::yield_now();
                } else {
                    std::thread::sleep(JOIN_POLL);
                }
            }
            state
        };
        let mut states = Vec::with_capacity(handles.len() + 1);
        states.push(state);
        for handle in handles {
            match handle.join() {
                Ok(state) => states.push(state),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        result.map(|()| states)
    })
}

/// How long the caller yields (polling the fail-safe and the finished count
/// between yields) before it sleeps between polls.
const JOIN_SPIN: std::time::Duration = std::time::Duration::from_millis(1);

/// Sleep between fail-safe polls after [`JOIN_SPIN`]. `thread::sleep` is
/// high-resolution (about 0.5 ms for this request on Windows). Not
/// `park_timeout`: on Windows its timeout rounds up to the 15.6 ms system
/// tick, which would poll the fail-safe far less than once a millisecond.
const JOIN_POLL: std::time::Duration = std::time::Duration::from_micros(250);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use crate::types::Point;

    #[test]
    fn bands_preserve_item_order_and_visit_everything() {
        for (items, work) in [
            (0usize, 0usize),
            (1, 1 << 24),
            (7, 1 << 24),
            (1000, 1 << 24),
            (1000, 10),
        ] {
            let mut checks = 0;
            let bands = parallel(
                (0..items).collect(),
                work,
                Vec::new,
                |seen: &mut Vec<usize>, item: usize| seen.push(item),
                &mut || {
                    checks += 1;
                    Ok(())
                },
            )
            .unwrap();
            let flat: Vec<usize> = bands.into_iter().flatten().collect();
            assert_eq!(flat, (0..items).collect::<Vec<_>>());
            assert!(checks >= items.min(1), "fail-safe never polled");
        }
    }

    #[test]
    fn fail_safe_error_stops_the_search() {
        let visited = std::sync::atomic::AtomicUsize::new(0);
        let mut checks = 0;
        let result = parallel(
            (0..10_000).collect(),
            1 << 24,
            || (),
            |_, _: usize| {
                visited.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_micros(50));
            },
            &mut || {
                checks += 1;
                if checks == 3 {
                    Err(Error::FailSafe(Point::new(0, 0)))
                } else {
                    Ok(())
                }
            },
        );
        assert!(matches!(result, Err(Error::FailSafe(_))));
        assert_eq!(checks, 3);
        assert!(visited.load(Ordering::Relaxed) < 10_000);
    }

    /// Band 0 is instant; the other bands are slow, so the fail-safe trips
    /// only while the caller waits for them to finish.
    #[test]
    fn fail_safe_is_polled_while_joining_other_bands() {
        let visited = std::sync::atomic::AtomicUsize::new(0);
        let mut checks = 0;
        let result = parallel_bands(
            (0..400).collect(),
            4,
            || (),
            |_, item: usize| {
                if item >= 100 {
                    visited.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            },
            &mut || {
                checks += 1;
                // 100 checks cover band 0; the next ones happen during join.
                if checks == 105 {
                    Err(Error::FailSafe(Point::new(0, 0)))
                } else {
                    Ok(())
                }
            },
        );
        assert!(matches!(result, Err(Error::FailSafe(_))));
        assert_eq!(checks, 105);
        assert!(
            visited.load(Ordering::Relaxed) < 300,
            "workers kept running"
        );
    }

    /// While the caller waits for slow bands it keeps polling the fail-safe
    /// about once a millisecond or more often: well over 15 polls in a 60 ms
    /// wait. A `park_timeout(1 ms)` wait polls about 4 times on Windows
    /// (15.6 ms system tick).
    #[test]
    fn fail_safe_is_polled_often_while_waiting_for_slow_bands() {
        let mut checks = 0;
        let start = std::time::Instant::now();
        parallel_bands(
            (0..4).collect(),
            4,
            || (),
            |_, item: usize| {
                if item > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
            },
            &mut || {
                checks += 1;
                Ok(())
            },
        )
        .unwrap();
        let waited = start.elapsed().as_secs_f64() * 1000.0;
        assert!(checks >= 15, "{checks} polls in {waited:.1} ms");
    }

    /// Keeps the default panic hook quiet for this module's deliberate
    /// "fake job failure" panics. With RUST_BACKTRACE=1 (as in CI) the
    /// default hook symbolizes a backtrace *before* unwinding starts, which
    /// can take seconds and lets the other bands finish, so the "stops the
    /// other bands" assertions would measure the hook instead of the code.
    fn quiet_fake_panics() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                if info.payload().downcast_ref::<&str>() != Some(&"fake job failure") {
                    previous(info);
                }
            }));
        });
    }

    #[test]
    fn panic_in_callers_band_stops_workers() {
        quiet_fake_panics();
        let visited = std::sync::atomic::AtomicUsize::new(0);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            parallel_bands(
                (0..400).collect(),
                4,
                || (),
                |_, item: usize| {
                    if item == 0 {
                        panic!("fake job failure");
                    }
                    visited.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                },
                &mut || Ok(()),
            )
        }));
        assert!(outcome.is_err(), "panic must propagate");
        assert!(
            visited.load(Ordering::Relaxed) < 300,
            "workers kept running"
        );
    }

    #[test]
    fn panic_in_worker_band_stops_caller_and_other_workers() {
        quiet_fake_panics();
        let visited = std::sync::atomic::AtomicUsize::new(0);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            parallel_bands(
                (0..400).collect(),
                4,
                || (),
                |_, item: usize| {
                    if item == 100 {
                        panic!("fake job failure");
                    }
                    visited.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                },
                &mut || Ok(()),
            )
        }));
        assert!(outcome.is_err(), "panic must propagate");
        assert!(visited.load(Ordering::Relaxed) < 300, "bands kept running");
    }
}
