//! Heartbeat watchdog: the main thread names the phase it is in; a side thread reports when the
//! heartbeat goes stale, while the main thread is still stuck, so the phase is known even if
//! Android kills the app. Native only; wasm gets no-op stubs.
//! (Round 21, from Claude's code reply #6: the ~10 s round-start stall is roughly constant
//! across stages, so the phase name — not a guess — decides the fix.)

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    struct State {
        origin: Instant,
        beat_us: AtomicU64,
        phase: Mutex<&'static str>,
    }
    static STATE: OnceLock<State> = OnceLock::new();

    fn state() -> &'static State {
        STATE.get_or_init(|| State { origin: Instant::now(), beat_us: AtomicU64::new(0), phase: Mutex::new("start") })
    }

    fn now_us(s: &State) -> u64 {
        u64::try_from(s.origin.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    pub fn beat() {
        let s = state();
        s.beat_us.store(now_us(s), Ordering::Relaxed);
    }

    pub fn phase(name: &'static str) {
        let s = state();

        if let Ok(mut p) = s.phase.lock() {
            *p = name;
        }
        s.beat_us.store(now_us(s), Ordering::Relaxed);
    }

    pub fn current() -> &'static str {
        state().phase.lock().map(|p| *p).unwrap_or("?")
    }

    /// Run `f` inside a named phase, log it when it takes 100 ms or more, and restore the previous phase.
    pub fn scope<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
        let prev = current();
        phase(name);
        let t0 = Instant::now();
        let out = f();
        let ms = t0.elapsed().as_secs_f64() * 1e3;
        if ms >= 100.0 {
            log::warn!("slow: {name} took {ms:.0} ms");
        } else {
            log::debug!("{name} took {ms:.1} ms");
        }
        phase(prev);
        out
    }

    pub struct Watchdog {
        stop: Arc<AtomicBool>,
    }

    impl Drop for Watchdog {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Calls `sink` when the heartbeat is older than `threshold` (again every 2 s while stuck, and once on recovery).
    pub fn start(threshold: Duration, sink: impl Fn(String) + Send + 'static) -> Watchdog {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let tick = (threshold / 4).clamp(Duration::from_millis(10), Duration::from_millis(250));
        let spawned = std::thread::Builder::new().name("watchdog".into()).spawn(move || {
            let s = state();
            let mut stuck: Option<(&'static str, Duration)> = None; // phase when it went stale, longest age seen
            let mut last_report = Duration::ZERO;
            while !flag.load(Ordering::Relaxed) {
                std::thread::sleep(tick);
                let age = Duration::from_micros(now_us(s).saturating_sub(s.beat_us.load(Ordering::Relaxed)));
                if age >= threshold {
                    let in_phase = match stuck {
                        Some((p, _)) => p,
                        None => current(),
                    };
                    if stuck.is_none() || age.saturating_sub(last_report) >= Duration::from_secs(2) {
                        sink(format!("main thread silent for {:.1} s in phase \"{in_phase}\"", age.as_secs_f64()));
                        last_report = age;
                    }
                    stuck = Some((in_phase, age));
                } else if let Some((in_phase, longest)) = stuck.take() {
                    sink(format!("main thread resumed after about {:.1} s; it was in phase \"{in_phase}\"", longest.as_secs_f64()));
                    last_report = Duration::ZERO;
                }
            }
        });

        if let Err(e) = spawned {
            log::warn!("watchdog: cannot start: {e}");
        }
        Watchdog { stop }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use imp::{beat, current, phase, scope, start, Watchdog};

#[cfg(target_arch = "wasm32")]
pub struct Watchdog;
#[cfg(target_arch = "wasm32")]
pub fn phase(_: &'static str) {}
#[cfg(target_arch = "wasm32")]
pub fn beat() {}
#[cfg(target_arch = "wasm32")]
pub fn scope<T>(_: &'static str, f: impl FnOnce() -> T) -> T {
    f()
}
#[cfg(target_arch = "wasm32")]
pub fn start(_: std::time::Duration, _: impl Fn(String) + Send + 'static) -> Watchdog {
    Watchdog
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    static SERIAL: Mutex<()> = Mutex::new(()); // the watchdog state is process-wide

    fn lines(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        log.lock().map(|v| v.clone()).unwrap_or_default()
    }

    #[test]
    fn reports_the_phase_while_stuck_and_when_it_resumes() {
        let _g = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = {
            let log = Arc::clone(&log);
            move |m: String| {
                if let Ok(mut v) = log.lock() {
                    v.push(m);
                }
            }
        };
        let _dog = start(Duration::from_millis(60), sink);
        phase("loading fighters");
        std::thread::sleep(Duration::from_millis(400));
        let stuck = lines(&log);
        assert!(stuck.iter().any(|m| m.contains("silent") && m.contains("loading fighters")), "{stuck:?}");
        phase("running");
        std::thread::sleep(Duration::from_millis(200));
        let after = lines(&log);
        assert!(after.iter().any(|m| m.contains("resumed") && m.contains("loading fighters")), "{after:?}");
    }

    #[test]
    fn scope_restores_the_previous_phase_and_returns_the_value() {
        let _g = SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        phase("outer");

        let v = scope("inner", || {
            assert_eq!(current(), "inner");
            7
        });
        assert_eq!((v, current()), (7, "outer"));
    }
}
