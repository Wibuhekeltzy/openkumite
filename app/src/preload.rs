//! Background loading for the select screen: one worker thread runs jobs in order; the main
//! thread takes finished results one per call, so a GPU upload can be paced at one per frame.
//! wasm has no threads: a job runs inside `poll_one`, one per call.
//!
//! (Round 20, from Claude's code reply #5 — the module the select-stutter fix is built on,
//! staged here before the device numbers land. The wiring against `Posers::step`/`load`
//! waits on the select-load/select-gpu profiler numbers: which phase dominates decides
//! whether the Preloader parses characters off-thread, paces GPU uploads, or both.)

// (Round 24, from Claude's code reply #7: the Preloader now cancels. The round-20
// version had no cancellation — flicking through characters queued a stale neighbour
// job per move (~1.4 s each) on the one worker, and the character the user lands on
// waited behind them all. Each pending job now has an id and a cancel flag: `cancel`
// forgets a key (a job that has not started never runs; one already running finishes
// and its result is dropped), `retain` drops every pending key a predicate rejects,
// and a key requested again after a cancel gets a new id, so only the new job's
// result counts. `poll_one` skips cancelled or superseded results.)
// (Round 25, from Claude's code reply #8: two workers — one worker takes ~8 s against
// the 4 s VS window, two take ~4 s, the active pair finishing at ~2 s. `with_workers`
// shares the job Receiver behind a Mutex, locked only while a worker waits for the
// next job; `new` stays one worker so the "in order" test stays valid. `WaitGate` is
// the 20 s deadline for waiting on fight preloads, and `evict_over_cap` caps the
// actor cache.)
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use web_time::Duration; // (std::time::Duration on native; the app's `started` epoch is a web_time::Instant, so the gate takes this type on both targets)

type Job<V> = Box<dyn FnOnce() -> V + Send>;

struct Entry {
    id: u64,
    cancelled: Arc<AtomicBool>,
}

pub struct Preloader<K, V> {
    pending: HashMap<K, Entry>,
    next_id: u64,
    #[cfg(not(target_arch = "wasm32"))]
    jobs: std::sync::mpsc::Sender<(K, u64, Arc<AtomicBool>, Job<V>)>,
    #[cfg(not(target_arch = "wasm32"))]
    done: std::sync::mpsc::Receiver<(K, u64, Option<V>)>,
    #[cfg(target_arch = "wasm32")]
    queue: std::collections::VecDeque<(K, u64, Arc<AtomicBool>, Job<V>)>,
}

impl<K: Eq + Hash + Clone + Send + 'static, V: Send + 'static> Default for Preloader<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Eq + Hash + Clone + Send + 'static, V: Send + 'static> Preloader<K, V> {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new() -> Self {
        Self::with_workers(1)
    }

    /// One worker per `workers` (round 25, Claude reply #8 §2): the workers share the job
    /// Receiver behind a Mutex, locked only while a worker waits for the next job — the
    /// job itself runs unlocked, so two workers parse two fighters at once. When the
    /// Preloader is dropped the sender goes away and every worker's `recv` fails, so
    /// they all exit.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_workers(workers: usize) -> Self {
        let (jobs, jobs_rx) = std::sync::mpsc::channel::<(K, u64, Arc<AtomicBool>, Job<V>)>();
        let (done_tx, done) = std::sync::mpsc::channel::<(K, u64, Option<V>)>();
        let jobs_rx = Arc::new(std::sync::Mutex::new(jobs_rx));
        for _ in 0..workers.max(1) {
            let jobs_rx = Arc::clone(&jobs_rx);
            let done_tx = done_tx.clone();
            let spawned = std::thread::Builder::new().name("preload".into()).spawn(move || loop {
                let next = {
                    let rx = jobs_rx.lock().unwrap_or_else(|e| e.into_inner());
                    rx.recv()
                };
                match next {
                    Ok((key, id, cancelled, job)) => {
                        // a job cancelled before it starts never runs; a panicking job reports None
                        let value = if cancelled.load(Ordering::Relaxed) { None } else { std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).ok() };
                        if done_tx.send((key, id, value)).is_err() {
                            break;
                        }
                    }
                    Err(_) => break, // the sender is gone
                }
            });
            if let Err(e) = spawned {
                log::warn!("preload: cannot start a worker thread: {e}");
            }
        }
        Self { pending: HashMap::new(), next_id: 0, jobs, done }
    }

    /// No threads on wasm: the worker count is ignored and jobs run inside `poll_one`.
    #[cfg(target_arch = "wasm32")]
    pub fn with_workers(_workers: usize) -> Self {
        Self::new()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn new() -> Self {
        Self { pending: HashMap::new(), next_id: 0, queue: std::collections::VecDeque::new() }
    }

    /// Queue `job` under `key`. False (nothing queued) if that key is already pending.
    pub fn request(&mut self, key: K, job: impl FnOnce() -> V + Send + 'static) -> bool {
        if self.pending.contains_key(&key) {
            return false;
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        #[cfg(not(target_arch = "wasm32"))]
        if self.jobs.send((key.clone(), id, Arc::clone(&cancelled), Box::new(job))).is_err() {
            return false; // the worker never started or has gone
        }
        #[cfg(target_arch = "wasm32")]
        self.queue.push_back((key.clone(), id, Arc::clone(&cancelled), Box::new(job)));
        self.pending.insert(key, Entry { id, cancelled });
        true
    }

    /// Forget `key`. A job that has not started will not run; one already running finishes and its
    /// result is dropped. The key can be requested again at once; only the new job's result counts.
    pub fn cancel(&mut self, key: &K) -> bool {
        match self.pending.remove(key) {
            Some(e) => {
                e.cancelled.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    /// Cancel every pending key `keep` rejects. Returns how many were cancelled.
    pub fn retain(&mut self, keep: impl Fn(&K) -> bool) -> usize {
        let stale: Vec<K> = self.pending.keys().filter(|k| !keep(k)).cloned().collect();
        stale.iter().filter(|k| self.cancel(k)).count()
    }

    pub fn is_pending(&self, key: &K) -> bool {
        self.pending.contains_key(key)
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// At most one finished job per call. `None` inside means the job panicked.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn poll_one(&mut self) -> Option<(K, Option<V>)> {
        loop {
            let (key, id, value) = self.done.try_recv().ok()?;
            if self.pending.get(&key).is_some_and(|e| e.id == id) {
                self.pending.remove(&key);
                return Some((key, value));
            }
            // a cancelled or superseded job: drop its result and look at the next
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn poll_one(&mut self) -> Option<(K, Option<V>)> {
        loop {
            let (key, id, cancelled, job) = self.queue.pop_front()?;
            if cancelled.load(Ordering::Relaxed) || !self.pending.get(&key).is_some_and(|e| e.id == id) {
                continue;
            }
            let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).ok();
            self.pending.remove(&key);
            return Some((key, value));
        }
    }
}

/// How many preload workers to run (round 25, Claude reply #8 §2): one less than the
/// cores, clamped to 1..=2 — two workers take ~4 s against the 4 s VS window, where one
/// takes ~8 s. A free function, not an associated one: `Preloader::default_workers()`
/// cannot infer its `K`/`V` (it takes no argument), so the call site would need a
/// turbofish. On wasm there are no threads, so 1.
#[cfg(not(target_arch = "wasm32"))]
pub fn default_workers() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).saturating_sub(1).clamp(1, 2)
}

#[cfg(target_arch = "wasm32")]
pub fn default_workers() -> usize {
    1
}

/// How long a loading screen waits for background jobs (round 25, Claude reply #8 §1b):
/// waits while `pending`, gives up after `limit` (the caller then cancels the pending
/// jobs and loads synchronously), and re-arms once nothing is pending. `now` is an elapsed
/// time from the caller's epoch (the App's `started`); it must never go backwards.
#[derive(Debug, Clone, Copy)]
pub struct WaitGate {
    since: Option<Duration>,
    gave_up: bool,
    limit: Duration,
}

impl WaitGate {
    pub fn new(limit: Duration) -> Self {
        Self { since: None, gave_up: false, limit }
    }

    /// True = keep waiting.
    pub fn should_wait(&mut self, now: Duration, pending: bool) -> bool {
        if !pending {
            self.since = None;
            self.gave_up = false;
            return false;
        }
        if self.gave_up {
            return false;
        }
        let start = *self.since.get_or_insert(now);
        if now.saturating_sub(start) >= self.limit {
            self.gave_up = true;
            return false;
        }
        true
    }
}

/// Drop cached actors until at most `cap` remain (round 25, Claude reply #8 §3),
/// never touching `keep`. Smallest keys first, so the eviction is deterministic. The
/// cap is picked without data — the next device log's memory numbers will size it.
pub fn evict_over_cap<K: Ord + Clone + Hash, V>(cache: &mut HashMap<K, V>, keep: &[K], cap: usize) {
    if cache.len() <= cap {
        return;
    }
    let mut keys: Vec<K> = cache.keys().filter(|k| !keep.contains(k)).cloned().collect();
    keys.sort();
    for k in keys.into_iter().take(cache.len() - cap) {
        cache.remove(&k);
    }
}

/// Roster positions to preload around `cursor`: nearest first, forward before back, never the
/// cursor, no repeats. `wrap` makes the roster a ring. A grid screen should map its own
/// neighbourhood onto roster order and pass the result through the same pacing.
pub fn neighbours(cursor: usize, len: usize, radius: usize, wrap: bool) -> Vec<usize> {
    let mut out = Vec::new();
    if cursor >= len {
        return out;
    }
    for d in 1..=radius {
        let (fwd, back) = if wrap { (Some((cursor + d) % len), Some((cursor + len - d % len) % len)) } else { (Some(cursor + d).filter(|&i| i < len), cursor.checked_sub(d)) };
        for i in [fwd, back].into_iter().flatten() {
            if i != cursor && !out.contains(&i) {
                out.push(i);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn drain(p: &mut Preloader<u32, u32>, want: usize) -> Vec<(u32, Option<u32>)> {
        let mut got = Vec::new();
        let start = Instant::now();
        while got.len() < want && start.elapsed() < Duration::from_secs(5) {
            match p.poll_one() {
                Some(r) => got.push(r),
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        got
    }

    #[test]
    fn every_job_returns_once_in_order() {
        let mut p = Preloader::new();
        for k in 1..=3u32 {
            assert!(p.request(k, move || k * 10));
        }
        assert_eq!(drain(&mut p, 3), vec![(1, Some(10)), (2, Some(20)), (3, Some(30))]);
        assert_eq!(p.pending_len(), 0);
        assert!(p.poll_one().is_none());
    }

    #[test]
    fn a_pending_key_is_not_queued_twice_but_can_be_requested_again_after_it_is_taken() {
        let mut p = Preloader::new();
        assert!(p.request(7u32, || 1u32));
        assert!(!p.request(7, || 2));
        assert!(p.is_pending(&7));
        assert_eq!(drain(&mut p, 1), vec![(7, Some(1))]);
        assert!(p.request(7, || 3));
        assert_eq!(drain(&mut p, 1), vec![(7, Some(3))]);
    }

    #[test]
    fn a_panicking_job_reports_none_and_does_not_block_the_next() {
        let mut p = Preloader::new();
        assert!(p.request(1u32, || -> u32 { panic!("corrupt model") }));
        assert!(p.request(2, || 20));
        assert_eq!(drain(&mut p, 2), vec![(1, None), (2, Some(20))]);
    }

    #[test]
    fn neighbours_go_outwards_and_respect_the_edges() {
        assert_eq!(neighbours(5, 10, 2, false), vec![6, 4, 7, 3]);
        assert_eq!(neighbours(0, 10, 2, false), vec![1, 2]);
        assert_eq!(neighbours(9, 10, 2, false), vec![8, 7]);
        assert_eq!(neighbours(0, 10, 2, true), vec![1, 9, 2, 8]);
        assert_eq!(neighbours(0, 3, 5, true), vec![1, 2]);
        assert!(neighbours(0, 0, 3, true).is_empty());
        assert!(neighbours(4, 4, 3, false).is_empty());
    }

    // (Round 24, from Claude's reply #7: cancellation — a job cancelled before it starts
    // never runs, a re-requested key returns only the new result, and `retain` drops
    // everything the predicate rejects.)
    #[test]
    fn a_cancelled_job_that_has_not_started_never_runs() {
        use std::sync::atomic::AtomicUsize;
        let ran = Arc::new(AtomicUsize::new(0));
        let mut p = Preloader::new();
        assert!(p.request(1u32, || {
            std::thread::sleep(Duration::from_millis(150));
            1u32
        }));
        let r = Arc::clone(&ran);
        assert!(p.request(2, move || {
            r.fetch_add(1, Ordering::Relaxed);
            2
        }));
        assert!(p.cancel(&2));
        assert!(!p.cancel(&2));
        assert_eq!(drain(&mut p, 1), vec![(1, Some(1))]);
        std::thread::sleep(Duration::from_millis(200));
        assert!(p.poll_one().is_none());
        assert_eq!(ran.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_key_requested_again_after_cancel_returns_only_the_new_result() {
        let mut p = Preloader::new();
        assert!(p.request(1u32, || {
            std::thread::sleep(Duration::from_millis(100));
            1u32
        }));
        assert!(p.request(9, || 90));
        assert!(p.cancel(&9));
        assert!(p.request(9, || 91)); // a new request with a new id
        assert_eq!(drain(&mut p, 2), vec![(1, Some(1)), (9, Some(91))]);
        std::thread::sleep(Duration::from_millis(100));
        assert!(p.poll_one().is_none());
        assert_eq!(p.pending_len(), 0);
    }

    #[test]
    fn retain_cancels_everything_it_rejects() {
        let mut p = Preloader::new();
        for k in 1..=4u32 {
            p.request(k, move || k);
        }
        assert_eq!(p.retain(|k| k % 2 == 0), 2);
        assert!(p.is_pending(&2) && p.is_pending(&4));
        assert!(!p.is_pending(&1) && !p.is_pending(&3));
    }

    // (Round 25, from Claude's reply #8 §2: two workers run two jobs at the same time.
    // With one worker the barrier never trips — the drain times out and the assert fails
    // instead of hanging. Meaningless on wasm, where there are no threads.)
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn two_workers_run_two_jobs_at_the_same_time() {
        use std::sync::Barrier;
        let barrier = Arc::new(Barrier::new(2));
        let mut p = Preloader::with_workers(2);
        for k in 1..=2u32 {
            let b = Arc::clone(&barrier);
            assert!(p.request(k, move || {
                b.wait();
                k
            }));
        }
        assert_eq!(drain(&mut p, 2).len(), 2);
    }

    // (Round 25, from Claude's reply #8 §1b: the gate gives up once at the limit, stays
    // given up while still pending, and re-arms when nothing is pending.)
    #[test]
    fn the_wait_gate_gives_up_once_and_rearms_when_nothing_is_pending() {
        let s = Duration::from_secs;
        let mut g = WaitGate::new(s(20));
        assert!(g.should_wait(s(100), true));
        assert!(g.should_wait(s(119), true));
        assert!(!g.should_wait(s(120), true)); // the limit
        assert!(!g.should_wait(s(121), true)); // stays given up while still pending
        assert!(!g.should_wait(s(122), false)); // nothing pending: re-armed
        assert!(g.should_wait(s(123), true)); // a new wait gets a fresh window
        assert!(!g.should_wait(s(150), false));
    }

    // (Round 25, from Claude's reply #8 §3: eviction keeps the fight and drops the
    // smallest keys first.)
    #[test]
    fn evict_over_cap_keeps_the_fight_and_drops_the_smallest_first() {
        let mut cache: HashMap<usize, usize> = (0..5).map(|k| (k, k * 10)).collect();
        evict_over_cap(&mut cache, &[3], 2);
        assert_eq!(cache.len(), 2);
        assert!(cache.contains_key(&3));
        assert!(cache.contains_key(&4)); // largest non-kept key survives
    }
}
