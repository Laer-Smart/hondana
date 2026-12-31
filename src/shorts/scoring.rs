//! Scoring in the background: every video of every source gets its captions fetched and its
//! words kept, so the feed holds the videos the user knows 80% of without anyone waiting.
//!
//! One thread lists the sources (when hondana starts, after a source changes, and again every
//! half hour) and three fetch captions, most promising first: videos from sources that scored
//! well before, shorter ones before longer ones. Work is bounded: four threads, at most three
//! requests to the helper at once (what the helper allows), a text of 4000 characters at most
//! per video. A helper that keeps failing is left alone for longer each time, and a video that
//! fails is not asked about again for ten minutes. Nothing here runs on a request: a request
//! reads what is kept (see `Service::feed`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use super::helper::{Service, Video};
use super::score;
use super::sources::{self, Source};
use crate::web::{App, Shared};

/// Requests to the helper at once: what `deploy/shorts-helper.py` allows.
pub(super) const WORKERS: usize = 3;
/// Failures in a row after which fetching rests.
const GIVE_UP: u32 = 5;
/// A video whose duration is not known is taken to be this long, in seconds.
const GUESS_SECONDS: u32 = 120;

/// How long things wait. Made smaller by the tests.
#[derive(Clone, Copy)]
pub(crate) struct Timing {
    /// A listing is made again after this.
    pub(crate) refresh: Duration,
    /// A source that failed is tried again after this.
    pub(crate) list_retry: Duration,
    /// A video that failed is left alone this long.
    pub(crate) cooldown: Duration,
    /// The first rest after too many failures: doubled each time, up to `backoff_max`.
    pub(crate) backoff: Duration,
    pub(crate) backoff_max: Duration,
    /// How long a thread with nothing to do sleeps at most.
    pub(crate) idle: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            refresh: Duration::from_secs(30 * 60),
            list_retry: Duration::from_secs(5 * 60),
            cooldown: Duration::from_secs(10 * 60),
            backoff: Duration::from_secs(30),
            backoff_max: Duration::from_secs(10 * 60),
            idle: Duration::from_secs(60),
        }
    }
}

/// A counter threads can wait on.
#[derive(Default)]
struct Wake {
    n: Mutex<u64>,
    cv: Condvar,
}

impl Wake {
    fn current(&self) -> u64 {
        *self.n.lock().expect("lock")
    }
    fn bump(&self) {
        *self.n.lock().expect("lock") += 1;
        self.cv.notify_all();
    }
    /// Returns when the counter is not `seen` any more, or after `most`.
    fn wait(&self, seen: u64, most: Duration) {
        let n = self.n.lock().expect("lock");
        drop(
            self.cv
                .wait_timeout_while(n, most, |n| *n == seen)
                .expect("lock"),
        );
    }
}

/// Places for requests to the helper, shared by listing and fetching.
struct Slots {
    free: Mutex<usize>,
    cv: Condvar,
}

struct Permit<'a>(&'a Slots);

impl Slots {
    fn take(&self) -> Permit<'_> {
        let mut free = self.free.lock().expect("lock");
        while *free == 0 {
            free = self.cv.wait(free).expect("lock");
        }
        *free -= 1;
        Permit(self)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().expect("lock") += 1;
        self.0.cv.notify_one();
    }
}

struct State {
    /// Bumped when what is to be fetched may have changed.
    generation: u64,
    built_for: u64,
    built: Option<Instant>,
    plan: VecDeque<String>,
    /// Videos that failed, and until when they are left alone.
    cooldown: HashMap<String, Instant>,
    failures: u32,
    paused_until: Option<Instant>,
    backoff: Duration,
}

pub(super) struct Sched {
    timing: Timing,
    started: std::sync::atomic::AtomicBool,
    /// Bumped when threads should look again.
    kick: Arc<Wake>,
    /// Bumped when a source has been listed, well or not.
    listed: Arc<Wake>,
    slots: Slots,
    state: Mutex<State>,
}

impl Sched {
    pub(super) fn new(timing: Timing) -> Self {
        Self {
            timing,
            started: false.into(),
            kick: Arc::default(),
            listed: Arc::default(),
            slots: Slots {
                free: Mutex::new(WORKERS),
                cv: Condvar::new(),
            },
            state: Mutex::new(State {
                generation: 1,
                built_for: 0,
                built: None,
                plan: VecDeque::new(),
                cooldown: HashMap::new(),
                failures: 0,
                paused_until: None,
                backoff: timing.backoff,
            }),
        }
    }

    /// Whether fetching is resting after failures.
    pub(super) fn resting(&self) -> bool {
        let st = self.state.lock().expect("lock");
        st.paused_until.is_some_and(|t| t > Instant::now())
    }
}

impl Drop for Sched {
    fn drop(&mut self) {
        // The threads see the service is gone and stop.
        self.kick.bump();
        self.listed.bump();
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Service {
    /// Starts the background work, once. The lists kept from earlier runs are loaded first, so
    /// the feed is there at once. Does nothing without a helper.
    pub(super) fn ensure(self: &Arc<Self>, app: &Shared) {
        if !self.is_set()
            || self
                .sched
                .started
                .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        self.load(&app.data);
        let kick = self.sched.kick.clone();
        let (service, weak, lister_kick) =
            (Arc::downgrade(self), Arc::downgrade(app), kick.clone());
        std::thread::Builder::new()
            .name("shorts-lists".into())
            .spawn(move || lister_loop(&service, &weak, &lister_kick))
            .ok();
        for n in 0..WORKERS {
            let (service, app, kick) = (Arc::downgrade(self), Arc::downgrade(app), kick.clone());
            std::thread::Builder::new()
                .name(format!("shorts-captions-{n}"))
                .spawn(move || worker_loop(&service, &app, &kick))
                .ok();
        }
        self.kick();
    }

    /// Something that decides what to fetch changed (a source, a list): look again.
    pub(super) fn kick(&self) {
        self.sched.state.lock().expect("lock").generation += 1;
        self.sched.kick.bump();
    }

    /// Waits up to `most` for every source to have been listed once: a source just added has
    /// nothing to show before that. Never longer, so a request cannot hang.
    pub(super) fn wait_for_lists(&self, found: &[Source], most: Duration) {
        let end = Instant::now() + most;
        loop {
            let seen = self.sched.listed.current();
            let left = end.saturating_duration_since(Instant::now());
            if self.all_tried(found) || left.is_zero() {
                return;
            }
            self.sched.listed.wait(seen, left);
        }
    }

    fn fetch(&self, data: &Path, id: &str) -> bool {
        let permit = self.sched.slots.take();
        let result = self.captions(id);
        drop(permit);
        match result {
            Ok(text) => {
                if let Err(e) = score::store_captions(data, id, &text) {
                    eprintln!("shorts captions: {e:#}");
                }
                true
            }
            Err(e) => {
                eprintln!("shorts captions: {e}");
                // The helper answered but could not: not the same as not answering.
                if e.starts_with("the Shorts helper failed") {
                    score::store_failed(data, id).ok();
                }
                false
            }
        }
    }

    fn done(&self, id: &str, ok: bool) {
        self.working.lock().expect("lock").remove(id);
        let timing = &self.sched.timing;
        let mut st = self.sched.state.lock().expect("lock");
        if ok {
            st.failures = 0;
            st.backoff = timing.backoff;
            return;
        }
        let now = Instant::now();
        if st.cooldown.len() > 2000 {
            st.cooldown.retain(|_, until| *until > now);
        }
        st.cooldown.insert(id.to_owned(), now + timing.cooldown);
        st.failures += 1;
        if st.failures >= GIVE_UP {
            st.failures = 0;
            st.paused_until = Some(now + st.backoff);
            st.backoff = (st.backoff * 2).min(timing.backoff_max);
        }
    }

    /// The next video to fetch, or how long to wait for one.
    fn next_job(&self, app: &Shared) -> Result<String, Duration> {
        let timing = self.sched.timing;
        let mut st = self.sched.state.lock().expect("lock");
        let now = Instant::now();
        if let Some(until) = st.paused_until {
            if until > now {
                return Err(until - now);
            }
            st.paused_until = None;
        }
        let stale = st.built_for != st.generation
            || (st.plan.is_empty() && st.built.is_none_or(|b| b.elapsed() >= timing.idle));
        if stale {
            st.built_for = st.generation;
            st.built = Some(now);
            st.plan = match self.plan(app) {
                Ok(ids) => ids.into(),
                Err(e) => {
                    eprintln!("shorts plan: {e:#}");
                    VecDeque::new()
                }
            };
        }
        while let Some(id) = st.plan.pop_front() {
            if st.cooldown.get(&id).is_some_and(|until| *until > now) {
                continue;
            }
            if self.working.lock().expect("lock").insert(id.clone()) {
                return Ok(id);
            }
        }
        Err(timing
            .idle
            .saturating_sub(st.built.map_or(Duration::ZERO, |b| b.elapsed()))
            .max(Duration::from_millis(50)))
    }

    /// The ids still to fetch, most promising first.
    fn plan(&self, app: &Shared) -> anyhow::Result<Vec<String>> {
        let found = sources::list(&app.data)?;
        let lists: Vec<Vec<Video>> = {
            let lists = self.lists.lock().expect("lock");
            found
                .iter()
                .map(|s| {
                    lists
                        .get(&(s.kind, s.value.clone()))
                        .map(|e| e.videos.clone())
                        .unwrap_or_default()
                })
                .collect()
        };
        let all: Vec<Video> = lists.iter().flatten().cloned().collect();
        let known = score::Known::load(app)?;
        let checked = score::from_captions(&app.data, &known, &all)?;
        Ok(order(&lists, &checked))
    }

    fn list_round(&self, data: &Path) -> Duration {
        let timing = self.sched.timing;
        let Ok(found) = sources::list(data) else {
            return timing.idle;
        };
        {
            let keep: HashSet<_> = found.iter().map(|s| (s.kind, s.value.clone())).collect();
            self.lists
                .lock()
                .expect("lock")
                .retain(|k, _| keep.contains(k));
        }
        let mut next = timing.idle;
        let mut due: Vec<(i64, &Source)> = Vec::new();
        {
            let lists = self.lists.lock().expect("lock");
            for source in &found {
                let wait = match lists.get(&(source.kind, source.value.clone())) {
                    None => Duration::ZERO,
                    Some(e) => {
                        let failed = e.failed_at > e.at;
                        let every = if failed {
                            timing.list_retry
                        } else {
                            timing.refresh
                        };
                        let since = Duration::from_secs(
                            u64::try_from(now() - e.at.max(e.failed_at)).unwrap_or(0),
                        );
                        every.saturating_sub(since)
                    }
                };
                if wait.is_zero() {
                    due.push((0, source));
                } else {
                    next = next.min(wait);
                }
            }
        }
        for (_, source) in due {
            let permit = self.sched.slots.take();
            let changed = self.refresh(data, source);
            drop(permit);
            if let Err(e) = &changed {
                eprintln!("shorts listing: {e}");
            }
            self.sched.listed.bump();
            if changed == Ok(true) {
                self.kick();
            }
        }
        next.max(Duration::from_millis(50))
    }
}

fn lister_loop(service: &Weak<Service>, app: &Weak<App>, kick: &Wake) {
    loop {
        let seen = kick.current();
        let wait = {
            let (Some(service), Some(app)) = (service.upgrade(), app.upgrade()) else {
                return;
            };
            service.list_round(&app.data)
        };
        kick.wait(seen, wait);
    }
}

fn worker_loop(service: &Weak<Service>, app: &Weak<App>, kick: &Wake) {
    loop {
        let seen = kick.current();
        let wait = {
            let (Some(service), Some(app)) = (service.upgrade(), app.upgrade()) else {
                return;
            };
            match service.next_job(&app) {
                Ok(id) => {
                    let ok = service.fetch(&app.data, &id);
                    service.done(&id, ok);
                    continue;
                }
                Err(wait) => wait,
            }
        };
        kick.wait(seen, wait);
    }
}

/// What to fetch, in order. A source's rate is the share of its checked videos the user
/// knows enough of, nudged toward one half while little is known (so a new source is tried);
/// videos of better sources come first, in steps of a tenth, then the shorter ones, then as
/// listed. A video in two sources is taken once.
fn order(lists: &[Vec<Video>], checked: &HashMap<String, Option<u8>>) -> Vec<String> {
    let mut found: Vec<(i64, u32, usize, usize, &str)> = Vec::new();
    for (s, list) in lists.iter().enumerate() {
        let (mut seen, mut good) = (0.0_f64, 0.0_f64);
        for v in list {
            if let Some(p) = checked.get(&v.id) {
                seen += 1.0;
                if p.is_some_and(|p| p >= score::ENOUGH) {
                    good += 1.0;
                }
            }
        }
        let rate = (good + 1.0) / (seen + 2.0);
        let step = -((rate * 10.0).round() as i64);
        for (at, v) in list.iter().enumerate() {
            if !checked.contains_key(&v.id) {
                found.push((step, v.duration.unwrap_or(GUESS_SECONDS), s, at, &v.id));
            }
        }
    }
    found.sort();
    let mut seen = HashSet::new();
    found
        .into_iter()
        .filter(|f| seen.insert(f.4))
        .map(|f| f.4.to_owned())
        .collect()
}

#[cfg(test)]
pub(super) fn order_for_test(
    lists: &[Vec<Video>],
    checked: &HashMap<String, Option<u8>>,
) -> Vec<String> {
    order(lists, checked)
}
