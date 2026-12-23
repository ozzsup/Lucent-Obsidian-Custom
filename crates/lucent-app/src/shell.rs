//! Process-level safety, all of it lucent-core's (the Tauri app's) code: the guardian entry point, the single-instance
//! mutex, the sentinel (Ctrl+Alt+Shift+R, session end, graceful `taskkill`, Explorer restarts, foreground changes) and
//! the taskbar engine with its crash-proof restore.
//!
//! The Windows taskbar is touched only with `--hide-taskbar` (and never while the Tauri Lucent runs: both would fight
//! over it). Then: the original state is captured and persisted before any change (`taskbar::init`), the guardian
//! process repairs it after a hard kill, the panic hook and console handler restore it, and `TaskbarGuard` restores it
//! on every way out of `main` (normal exit, error, unwinding).

use std::sync::Arc;
use std::time::{Duration, Instant};

use lucent_core::win32::dock::{DockEdge, MonitorRect};
use lucent_core::win32::guardian::{self, GUARDIAN_FLAG, OPTIMIZED_MUTEX, SingleInstanceGuard, TAURI_MUTEX};
use lucent_core::win32::sentinel::{self, SentinelEvent};
use lucent_core::win32::taskbar::{self, TaskbarMode};
use lucent_core::win32::{appbar, exit_log};
use parking_lot::Mutex;
use winit::event_loop::EventLoopProxy;

/// What the sentinel tells the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Restore and quit: the emergency hotkey (the sentinel already restored), session end, WM_CLOSE on the sentinel.
    Quit,
    /// Explorer came back: hide its new taskbar again, register the bands again.
    TaskbarRecreated,
    /// The session moved to or back from Remote Desktop: the bars and their bands are made again.
    SessionReturned,
    /// Another window took the foreground: the fullscreen check runs now.
    Foreground,
    /// A window changed size/zoom/minimize state: the dock watcher checks now.
    WindowState,
    /// The PC woke from sleep: the bars are made again.
    Resumed,
    /// Opt-in Alt+Space hotkey (`searchHotkey`): toggle Lucent search on the cursor's screen.
    SearchHotkey,
    /// A volume arrived or left (`WM_DEVICECHANGE`): refresh the USB widget immediately when active.
    DevicesChanged,
    /// Laptop panel brightness changed outside Lucent (`PBT_POWERSETTINGCHANGE`): refresh brightness when active.
    BrightnessChanged,
}

/// `lucent-obsidian --lucent-guardian <pid>`: the guardian copy of this exe (started by `guardian::spawn`). Runs it and
/// returns true when this process is one.
pub fn run_guardian() -> bool {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(GUARDIAN_FLAG) {
        return false;
    }
    if let Some(pid) = args.next().and_then(|p| p.parse().ok()) {
        guardian::run(pid);
    }
    true
}

/// One native dock per session: `None` when another lucent-obsidian holds the mutex (the caller exits quietly).
pub fn single_instance() -> Option<SingleInstanceGuard> {
    // Never compete with a running Tauri dock for global hotkeys or the taskbar.
    // Retain the native mutex so stock Obsidian cannot start alongside this fork.
    if guardian::instance_running(TAURI_MUTEX) { return None; }
    guardian::acquire_single_instance(OPTIMIZED_MUTEX)
}

/// Request a graceful exit of this exact custom binary in the same desktop session.
pub const QUIT_FLAG: &str = "--quit";

pub fn quit_running(wait: std::time::Duration) -> bool {
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
    use windows::core::{PWSTR, w};
    let Ok(path) = std::env::current_exe() else { return false };
    let own = path.as_os_str();
    let mut exited = true;
    let me = std::process::id();
    let mut handles = Vec::new();
    unsafe {
        let mut prev: Option<HWND> = None;
        while let Ok(hwnd) = FindWindowExW(None, prev, w!("LucentCustomSentinelWindow"), None) {
            prev = Some(hwnd);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == me {
                continue;
            }
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) else { continue };
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            use std::os::windows::ffi::OsStringExt;
            let matches = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
                .is_ok() && std::ffi::OsString::from_wide(&buf[..len as usize]) == own;
            if matches {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                handles.push(h);
            } else {
                let _ = CloseHandle(h);
            }
        }
        let until = std::time::Instant::now() + wait;
        for h in handles {
            let left = until.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            if WaitForSingleObject(h, left) != WAIT_OBJECT_0 {
                exited = false;
                exit_log("Custom dock still running, graceful exit timed out");
            }
            let _ = CloseHandle(h);
        }
    }
    exited
}

/// Start the sentinel; its events reach the event loop through `proxy`.
pub fn start_sentinel<E: From<Event> + 'static + Send + std::fmt::Debug>(proxy: EventLoopProxy<E>) {
    let proxy = Arc::new(Mutex::new(proxy));
    sentinel::start(Box::new(move |event| {
        let ev = match event {
            SentinelEvent::EmergencyRestore => {
                exit_log("lucent-obsidian: Ctrl+Alt+Shift+R");
                Event::Quit
            }
            SentinelEvent::SessionEnding | SentinelEvent::CloseRequested => {
                exit_log(&format!("lucent-obsidian: sentinel {event:?}"));
                // Restored right here: the session may end before the event loop gets to it.
                if taskbar_modified() {
                    taskbar::restore_for_exit();
                }
                Event::Quit
            }
            SentinelEvent::TaskbarRecreated => Event::TaskbarRecreated,
            SentinelEvent::SessionReturned => {
                exit_log("lucent-obsidian: session moved to or back from Remote Desktop");
                Event::SessionReturned
            }
            SentinelEvent::ForegroundChanged(_) => Event::Foreground,
            SentinelEvent::WindowStateChanged => Event::WindowState,
            SentinelEvent::Resumed => {
                exit_log("lucent-obsidian: woke from sleep");
                Event::Resumed
            }
            SentinelEvent::SearchHotkey => Event::SearchHotkey,
            SentinelEvent::DevicesChanged => Event::DevicesChanged,
            SentinelEvent::BrightnessChanged(_) => Event::BrightnessChanged,
            _ => return,
        };
        let _ = proxy.lock().send_event(ev.into());
    }));
}

static HIDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn taskbar_modified() -> bool {
    HIDING.load(std::sync::atomic::Ordering::SeqCst)
}

/// After a screen changed, Explorer re-docks its taskbars and may give auto-hide up on the way
/// (`taskbar::auto_hide_dropped`): watched this long (Explorer is done within seconds).
const SCREENS_WATCH: Duration = Duration::from_secs(30);
/// Auto-hide is put back once no screen nor work area changed for this long: sooner, a taskbar still on its way to its
/// new place makes Explorer refuse again.
const SCREENS_STILL: Duration = Duration::from_secs(3);
/// Put back at most this many times per change of the screens: Explorer refusing every time must not become a stream
/// of boxes.
const MAX_PUT_BACK: u8 = 2;
/// Explorer's box can come a moment after it gave auto-hide up: still closed this long after auto-hide was put back.
const LATE_BOX: Duration = Duration::from_secs(5);

/// Owns the Windows taskbar while lucent-obsidian hides it. Dropping it gives everything back (the taskbar, its
/// auto-hide state, the work areas).
pub struct TaskbarGuard {
    mode: TaskbarMode,
    applied: bool,
    /// The last change of a screen itself (gone, back, moved) while it is watched, the last change of anything on the
    /// screens (work areas included), and the times auto-hide was put back since that screen change (the last one).
    screens_at: Option<Instant>,
    still_since: Instant,
    put_back: u8,
    put_back_at: Option<Instant>,
}

impl TaskbarGuard {
    /// Arms the taskbar engine (repairs a previous crash's leftovers, records the original state) and the guardian,
    /// but changes nothing yet: `apply` runs once the dock is on screen. `None` when the Tauri Lucent runs.
    pub fn arm(mode: &str) -> Option<TaskbarGuard> {
        if guardian::instance_running(TAURI_MUTEX) {
            eprintln!("lucent-obsidian: Lucent (Tauri) is running and owns the taskbar: --hide-taskbar ignored");
            return None;
        }
        // Rearming the taskbar guard from Settings must not start another
        // recovery process or stack panic hooks.
        static HOOKS: std::sync::Once = std::sync::Once::new();
        static WATCH: std::sync::Once = std::sync::Once::new();
        HOOKS.call_once(guardian::install_crash_guards);
        // Dropping the previous guard (the mode changed in Settings) latched « quitting », which refuses every hide.
        taskbar::cancel_quit();
        taskbar::init();
        appbar::repair_from_persisted();
        WATCH.call_once(guardian::spawn);
        HIDING.store(true, std::sync::atomic::Ordering::SeqCst);
        Some(TaskbarGuard { mode: TaskbarMode::parse(mode), applied: false, screens_at: None, still_since: Instant::now(), put_back: 0, put_back_at: None })
    }

    /// The dock is up: hide / auto-hide the taskbar now (once).
    pub fn apply(&mut self) {
        if !self.applied {
            self.applied = true;
            exit_log(&format!("lucent-obsidian: taskbar mode {:?}", self.mode));
            taskbar::apply(self.mode);
        }
    }

    /// The mode was applied, « native » (which hides nothing) included.
    pub fn applied(&self) -> bool {
        self.applied
    }

    /// True while the Windows taskbar is out of the way (the docks then use the whole monitor).
    pub fn hides(&self) -> bool {
        self.applied && self.mode != TaskbarMode::Native
    }

    /// « Réserver l'espace »: one band per dock, `logical` px tall at the bottom of each monitor (none = give it back).
    /// One band per dock, each at its own edge (a screen's bar may sit elsewhere).
    pub fn set_bands(&self, bands: Vec<(MonitorRect, f64, f64, DockEdge)>) {
        appbar::set_bands(bands.into_iter().map(|(m, logical, scale, edge)| appbar::Band::new(m, edge, logical, scale)).collect());
    }

    /// Explorer restarted.
    pub fn explorer_restarted(&self) {
        if self.applied {
            taskbar::reapply();
            appbar::explorer_restarted();
        }
    }

    /// The screens changed (`screen`: a screen itself went, came back or moved; else only a work area). Explorer
    /// re-docks its taskbars meanwhile: `enforce` watches what it does to auto-hide.
    pub fn screens_changed(&mut self, screen: bool) {
        self.still_since = Instant::now();
        if screen {
            self.screens_at = Some(Instant::now());
            self.put_back = 0;
        }
    }

    /// The 500 ms watcher: Windows re-shows a hidden tray when Start opens. After a screen changed, Explorer may give
    /// auto-hide up: its box is closed at once, and auto-hide put back once the screens are still.
    pub fn enforce(&mut self) {
        if !self.applied {
            return;
        }
        // Not behind a game: a window shown or hidden there can take its cursor lock away.
        if !lucent_core::win32::dock::gaming() {
            taskbar::enforce_hidden();
        }
        appbar::verify_reserved();
        if self.screens_at.is_some_and(|at| at.elapsed() > SCREENS_WATCH) {
            self.screens_at = None;
        }
        if self.screens_at.is_none() || !self.hides() {
            return;
        }
        let dropped = taskbar::auto_hide_dropped();
        if (dropped || self.put_back_at.is_some_and(|at| at.elapsed() < LATE_BOX)) && taskbar::close_auto_hide_box() {
            exit_log("lucent-obsidian: Explorer gave auto-hide up after the screens changed, its box closed");
        }
        if dropped && self.still_since.elapsed() >= SCREENS_STILL && self.put_back < MAX_PUT_BACK {
            self.put_back += 1;
            self.put_back_at = Some(Instant::now());
            exit_log("lucent-obsidian: auto-hide put back after the screens changed");
            taskbar::reapply();
        }
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        taskbar::restore_for_exit();
        HIDING.store(false, std::sync::atomic::Ordering::SeqCst);
        exit_log("lucent-obsidian: taskbar restored");
    }
}
