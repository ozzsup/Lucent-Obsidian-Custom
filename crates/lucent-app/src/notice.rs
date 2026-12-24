//! Windows toast delivery. UI consent is local to this installation, not part
//! of an imported layout. Only a live UI, reader and guardian can hold a lease.
use crate::{UserEvent, activity, toast::Toast};
use lucent_core::win32::{
    banners, exit_log, guardian,
    notification_feed::{self, Changes},
    notifications::Note,
};
use parking_lot::Mutex;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use winit::event_loop::EventLoopProxy;
const SECOND: Duration = Duration::from_secs(1);
const TTL: Duration = Duration::from_secs(6);
pub const KEY: &str = "island_windows";
static ENABLED: AtomicBool = AtomicBool::new(false);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static UI: Mutex<Option<Instant>> = Mutex::new(None);
static BLOCKED: Mutex<Option<Instant>> = Mutex::new(None);
static PRESENT: Mutex<Option<Instant>> = Mutex::new(None);

pub fn presenting() {
    PRESENT.lock().get_or_insert_with(Instant::now);
}
pub fn presented() {
    *PRESENT.lock() = None;
}

pub fn enable(on: bool) {
    ENABLED.store(on, Ordering::Release);
    if !on {
        pulse(false);
    }
}
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}
pub fn pulse(ready: bool) {
    *UI.lock() = (enabled() && ready).then(Instant::now)
}
pub fn failed() {
    *BLOCKED.lock() = Some(Instant::now());
    pulse(false);
}
fn healthy() -> bool {
    enabled()
        && UI.lock().is_some_and(|t| t.elapsed() < TTL)
        && BLOCKED
            .lock()
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
        && guardian::watching()
}
pub fn current(epoch: u64) -> bool {
    epoch == EPOCH.load(Ordering::Acquire) && enabled()
}
pub fn start(proxy: EventLoopProxy<UserEvent>, on: bool) {
    enable(on);
    let _ = thread::Builder::new()
        .name("island-supervisor".into())
        .spawn(move || {
            // A separate supervisor owns the settings. A blocked COM operation
            // cannot delay restoration or pause the dock.
            let mut reader = None;
            let mut next_retry = Instant::now();
            let mut last_guardian = Instant::now();
            let mut refresh = Instant::now();
            let mut probe = Instant::now();
            let mut last_read = Instant::now();
            let mut lease: Option<banners::Session> = None;
            let mut running: Option<thread::JoinHandle<()>> = None;
            loop {
                let now = Instant::now();
                if PRESENT
                    .lock()
                    .is_some_and(|t| t.elapsed() > Duration::from_secs(3))
                {
                    presented();
                    failed();
                    exit_log("island: no visible frame, returning banners to Windows");
                }
                if now >= probe {
                    if proxy.send_event(UserEvent::NoticePulse).is_err() {
                        break;
                    }
                    probe = now + SECOND;
                    if !guardian::watching() && last_guardian.elapsed() > Duration::from_secs(10) {
                        guardian::spawn();
                        last_guardian = now;
                    }
                }
                if !healthy() || (reader.is_some() && last_read.elapsed() > TTL) {
                    if reader.take().is_some() {
                        EPOCH.fetch_add(1, Ordering::AcqRel);
                        lease = None;
                        next_retry = now + SECOND;
                    }
                    thread::sleep(Duration::from_millis(300));
                    continue;
                }
                if reader.is_none() {
                    if now < next_retry || running.as_ref().is_some_and(|r| !r.is_finished()) {
                        thread::sleep(Duration::from_millis(300));
                        continue;
                    }
                    let (tx, rx) = mpsc::sync_channel::<Changes>(4);
                    running = thread::Builder::new()
                        .name("island-listener".into())
                        .spawn(move || {
                            let _ = notification_feed::listen(tx);
                        })
                        .ok();
                    reader = Some(rx);
                    last_read = now;
                }
                let Some(rx) = reader.as_ref() else { continue };
                let mut delta = match rx.recv_timeout(Duration::from_millis(350)) {
                    Ok(d) => d,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        EPOCH.fetch_add(1, Ordering::AcqRel);
                        lease = None;
                        reader = None;
                        next_retry = Instant::now() + Duration::from_secs(10);
                        continue;
                    }
                };
                last_read = Instant::now();
                if !healthy() || delta.quiet {
                    if lease.take().is_some() {
                        EPOCH.fetch_add(1, Ordering::AcqRel);
                    }
                    continue;
                }
                if lease.is_none() {
                    let mut session = banners::Session::default();
                    session.refresh();
                    exit_log(&format!(
                        "island: listener ready, {} senders",
                        session.len()
                    ));
                    lease = Some(session);
                    refresh = Instant::now() + Duration::from_secs(12);
                    continue; // baseline and all messages already shown by Windows
                }
                let Some(session) = lease.as_mut() else {
                    continue;
                };
                // No historical alerts on startup, wake, access recovery or a new sender's first toast.
                let had_new = !delta.added.is_empty();
                delta.added.retain(|n| session.routed(&n.aumid, n.at));
                if had_new || Instant::now() >= refresh {
                    session.refresh();
                    refresh = Instant::now() + Duration::from_secs(12);
                }
                if (!delta.added.is_empty() || !delta.removed.is_empty())
                    && proxy
                        .send_event(UserEvent::Notices(EPOCH.load(Ordering::Acquire), delta))
                        .is_err()
                {
                    break;
                }
            }
        });
}

#[derive(Default)]
pub struct Queue {
    waiting: VecDeque<Note>,
    seen: VecDeque<Note>,
    epoch: u64,
    overflow: usize,
    waiting_since: Option<Instant>,
}

impl Queue {
    pub fn clear(&mut self) {
        self.waiting.clear();
        self.seen.clear();
        self.waiting_since = None;
        self.overflow = 0;
    }
    pub fn valid(&self) -> bool {
        current(self.epoch)
    }
    pub fn update(&mut self, epoch: u64, c: Changes, active: Option<u32>) -> Option<Note> {
        if self.epoch != epoch {
            self.clear();
            self.epoch = epoch;
        }
        self.waiting.retain(|v| !c.removed.contains(&v.id));
        self.seen.retain(|v| !c.removed.contains(&v.id));
        let mut replacement = None;
        for n in c.added {
            if self.seen.iter().any(|v| {
                (v.id == n.id || v.at.abs_diff(n.at) < 2000)
                    && v.aumid == n.aumid
                    && v.body == n.body
                    && v.title == n.title
            }) {
                continue;
            }
            self.seen.retain(|v| v.id != n.id);
            self.seen.push_back(n.clone());
            if self.seen.len() > 96 {
                self.seen.pop_front();
            }
            if active == Some(n.id) {
                replacement = Some(n);
                continue;
            }
            if let Some(old) = self.waiting.iter_mut().find(|v| v.id == n.id) {
                *old = n;
                continue;
            }
            self.waiting.push_back(n);
            if self.waiting.len() > 12 {
                self.waiting.pop_front();
                self.overflow += 1;
            }
        }
        if self.waiting.is_empty() && self.overflow == 0 {
            self.waiting_since = None;
        } else {
            self.waiting_since.get_or_insert_with(Instant::now);
        }
        replacement
    }
    pub fn overdue(&self, timeout: Duration) -> bool {
        self.waiting_since
            .is_some_and(|since| since.elapsed() >= timeout)
    }
    pub fn next(&mut self, ru: bool) -> Option<Note> {
        let count = self.waiting.len() + self.overflow;
        if count > 3 || self.overflow > 0 {
            // A burst gets one actionable summary, never minutes of stale cards.
            self.waiting.clear();
            self.waiting_since = None;
            self.overflow = 0;
            let (title, body) = if ru {
                (
                    format!("Новых уведомлений — {count}"),
                    "Открыть центр уведомлений",
                )
            } else {
                (
                    format!("{count} new notifications"),
                    "Open notification center",
                )
            };
            return Some(Note {
                id: 0,
                app: "Windows".into(),
                aumid: String::new(),
                title,
                body: body.into(),
                at: 0,
            });
        }
        let item = self.waiting.pop_front();
        self.waiting_since = (!self.waiting.is_empty()).then(Instant::now);
        item
    }
}

pub fn card(note: Note) -> Toast {
    let title = if note.title.is_empty() {
        note.app.clone()
    } else {
        note.title.clone()
    };
    let mut t = Toast::new(activity::ID, "windows", title, Some(note.body.clone())).lasting(5200);
    t.notice = Some(note);
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    fn n(id: u32, text: &str) -> Note {
        Note {
            id,
            app: "App".into(),
            aumid: "App".into(),
            title: text.into(),
            body: String::new(),
            at: 0,
        }
    }
    fn batch(added: Vec<Note>) -> Changes {
        Changes {
            added,
            ..Default::default()
        }
    }
    #[test]
    fn dedup_replace_dismiss_and_burst() {
        let mut q = Queue::default();
        q.update(
            1,
            batch(vec![n(1, "a"), n(1, "a"), n(2, "b"), n(2, "c")]),
            None,
        );
        assert_eq!(q.next(false), Some(n(1, "a")));
        assert!(q.update(1, batch(vec![n(1, "a")]), Some(1)).is_none());
        assert_eq!(
            q.update(1, batch(vec![n(1, "new")]), Some(1)),
            Some(n(1, "new"))
        );
        assert_eq!(q.next(false), Some(n(2, "c")));
        assert!(q.next(false).is_none());
        q.update(
            1,
            batch((3..90).map(|id| n(id, &format!("burst {id}"))).collect()),
            None,
        );
        q.update(
            1,
            Changes {
                removed: vec![89],
                ..Default::default()
            },
            None,
        );
        assert_eq!(q.waiting.len(), 11);
        assert_eq!(q.next(false).unwrap().title, "86 new notifications");
        assert!(!q.overdue(Duration::ZERO));
        q.update(2, batch(vec![n(2, "c")]), None);
        assert_eq!(q.next(false), Some(n(2, "c")));
        assert!(q.next(false).is_none());
    }
    #[test]
    fn stalled_and_repeated_posts() {
        let mut q = Queue::default();
        q.update(0, batch(vec![n(21, "same"), n(22, "same")]), None);
        assert_eq!(q.waiting.len(), 1);
        q.waiting_since = Some(Instant::now() - Duration::from_secs(11));
        assert!(q.overdue(Duration::from_secs(10)));
        q.next(false);
        assert!(!q.overdue(Duration::ZERO));
    }
}
