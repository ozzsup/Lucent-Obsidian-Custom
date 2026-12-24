//! The visibility watcher, one thread for every dock: lucent-core's foreground-only fullscreen rule (`should_hide_for`,
//! woken at once by the sentinel's EVENT_SYSTEM_FOREGROUND hook, 150 ms fallback poll) and its auto-hide state machine
//! (`AutoHide`, 35 ms polls near a dock or mid-slide, 100 ms otherwise), plus monitor hot-plug detection. It only
//! decides; the event loop shows, hides and slides the windows.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use lucent_core::win32::dock::{
    AUTO_HIDE_IDLE_POLL, AUTO_HIDE_MARGIN, AUTO_HIDE_POLL, AutoHide, AutoHideEffect, AutoHideSample, DockEdge, EdgeDwell, FULLSCREEN_DWELL, ForegroundInfo, FullscreenHold, MAXIMIZED_DWELL, SHELL_CLASSES, StaleHold, at_reveal_edge,
    d3d_fullscreen, foreground_info, in_edge_gap, near_any, should_hide_for,
};
use parking_lot::Mutex;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, IsIconic, IsWindowVisible, IsZoomed, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT};
use windows::core::BOOL;
use winit::event_loop::EventLoopProxy;

fn buttons_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0 }
}

/// The edge belongs to a game even when its menu shows a desktop pointer.
/// Gate only the game display, and do not inherit that gate on a focus change.
fn game_here(fg: Option<&ForegroundInfo>, monitor: RECT) -> bool {
    fg.is_some_and(|f| f.game && !f.own_process && f.monitor == monitor)
}

fn can_transfer(dock: &Dock, secondary_shown: bool, game: bool, animating: bool) -> bool {
    dock.primary && !dock.shown && secondary_shown && !game && !animating
}

fn allow_edge(reveal: bool, only_max: bool, elsewhere: bool, fullscreen: bool, game: bool) -> bool {
    !game && (only_max || (reveal && (elsewhere || fullscreen)))
}

fn startup_frame(primary:bool, only_max:bool, fullscreen:bool, game:bool, elapsed:Duration)->bool {
    primary && only_max && !fullscreen && !game && elapsed < Duration::from_millis(950)
}

const FULLSCREEN_POLL: Duration = Duration::from_millis(150);
const EDGE_POLL: Duration = Duration::from_millis(16);
const TRANSFER_DWELL: Duration = Duration::from_millis(32);
const EXIT_GRACE: Duration = Duration::from_millis(145);
const MONITOR_POLL: Duration = Duration::from_millis(500);
/// Cursor polls stay fast within this many physical px of a dock (as the Tauri watcher's `POLL_NEAR_PX`).
const NEAR_PX: i32 = 240;
/// Debounce leaving « Mode jeu » so a brief foreground drop or overlay popup never flashes a topmost dock over a game.
const GAME_LEAVE_GRACE: Duration = Duration::from_millis(350);
/// Transient `NULL` / staging foreground handles during exclusive fullscreen switches stay suppressed longer.
const NULL_FG_GRACE: Duration = Duration::from_millis(1000);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Dock `index` is behind a fullscreen app on its monitor (true) or not any more.
    Fullscreen(usize, isize, bool),
    /// The pointer revealed this dock while the application still covers its screen.
    EdgeReveal(usize, isize),
    AutoHide(usize, AutoHideEffect),
    /// Whatever keeps dock `index` open was left behind (`StaleHold`): close it.
    ReleaseHolds(usize),
    /// Monitors were added, removed or moved, or a work area changed. True when a screen itself changed (not just its
    /// work area).
    Monitors(bool),
    /// Every 500 ms (taskbar re-hide).
    Tick,
    /// A maximized or fullscreen app window is in front on dock `index`'s screen (the adaptive bar stretches).
    Maximized(usize, bool),
    /// « Mode jeu »: a game is in front (every dock steps back, Lucent goes quiet) or not any more.
    Game(bool),
    /// A fullscreen app that is no game (a video) is in front on dock `index`'s screen: the dynamic notch steps back.
    Video(usize, bool),
}

/// What the watcher knows of one dock (screen physical px), kept current by the event loop.
#[derive(Debug, Clone, Default)]
pub struct Dock {
    pub primary: bool,
    pub monitor: RECT,
    pub window: RECT,
    /// The capsule, an open menu, the preview card: what counts as "near the dock".
    pub rects: Vec<RECT>,
    pub scale: f64,
    /// Something open keeps it on screen.
    pub hold: bool,
    /// The event loop showed it itself (Win key): the watcher's auto-hide starts again from « shown ».
    pub revealed: bool,
    /// The dock window (kept above Windows' auto-hide taskbar).
    pub hwnd: isize,
    /// Its own edge when it differs per screen; `None` = the shared one.
    pub edge: Option<DockEdge>,
    /// How the event loop shows it right now (hidden over a fullscreen app / slid away by auto-hide): the watcher
    /// starts again from there after `set_docks`, not from « shown ». Starting from « shown » left a hidden dock
    /// hidden for good (no Reveal is sent for a dock the watcher believes visible), e.g. after a resolution change.
    pub full: bool,
    pub auto_hidden: bool,
    /// Selected by the UI thread. Other displays stay eligible for fallback,
    /// but are not missing windows that the edge should try to repair.
    pub shown: bool,
}

impl Dock {
    fn touches_reveal_edge(&self, cursor: POINT, edge: DockEdge) -> bool {
        // The entire bottom of the primary display remains a target even
        // while its hidden window still has an old or compact client rect.
        if self.primary && edge == DockEdge::Bottom {
            let m = self.monitor;
            let depth = (8.0 * self.scale.max(1.0)).round() as i32;
            return (m.left..m.right).contains(&cursor.x) && (m.bottom - depth..m.bottom).contains(&cursor.y);
        }
        let span = if edge.vertical() { (self.window.top, self.window.bottom) } else { (self.window.left, self.window.right) };
        at_reveal_edge(cursor, self.monitor, span, edge)
    }
}

#[derive(Default)]
struct State {
    generation: u64,
    docks: Vec<Dock>,
    /// Latch a displacement even if the primary was shown and hidden
    /// between two cursor samples, or the topology is resynced meanwhile.
    dismissed_primary: Option<isize>,
    auto_hide: bool,
    hide_on_fullscreen: bool,
    hide_on_maximized: bool,
    game_mode: bool,
    edge: Option<DockEdge>,
    /// « Seulement sur le bureau »: an app window in front slides the dock away like auto-hide.
    desktop_only: bool,
    /// Over a fullscreen app, the cursor resting at the docked edge brings the dock back until it leaves.
    fullscreen_reveal: bool,
    keep_others: bool,
    adaptive_keep_stretched: bool,
    adaptive_split_stretch: bool,
}

/// What `set_docks` needs besides the docks.
#[derive(Debug, Clone, Copy)]
pub struct Rules {
    pub auto_hide: bool,
    pub hide_on_fullscreen: bool,
    pub hide_on_maximized: bool,
    /// « Mode jeu »: a game in front (even windowed) hides the dock on its screen.
    pub game_mode: bool,
    pub edge: DockEdge,
    pub desktop_only: bool,
    pub fullscreen_reveal: bool,
    /// Only the screen a game or fullscreen app covers loses its dock, and for as long as it is covered.
    pub keep_others: bool,
    /// Keep the adaptive bar stretched while any visible, uncloaked maximized window exists on the monitor.
    pub adaptive_keep_stretched: bool,
    /// Keep the adaptive bar stretched when snapped split-screen windows fill the monitor.
    pub adaptive_split_stretch: bool,
}

#[derive(Clone)]
pub struct Watch {
    state: Arc<Mutex<State>>,
    poke: Sender<()>,
}

impl Watch {
    /// A new set of docks (start, monitor change): the per-dock state starts over.
    pub fn set_docks(&self, docks: Vec<Dock>, r: Rules) {
        let mut s = self.state.lock();
        s.generation += 1;
        (s.docks, s.auto_hide, s.hide_on_fullscreen, s.edge, s.desktop_only, s.fullscreen_reveal, s.game_mode, s.keep_others) = (docks, r.auto_hide, r.hide_on_fullscreen, Some(r.edge), r.desktop_only, r.fullscreen_reveal, r.game_mode, r.keep_others);
        s.hide_on_maximized = r.hide_on_maximized;
        s.adaptive_keep_stretched = r.adaptive_keep_stretched;
        s.adaptive_split_stretch = r.adaptive_split_stretch;
        drop(s);
        self.poke();
    }

    pub fn update(&self, index: usize, f: impl FnOnce(&mut Dock)) {
        if let Some(d) = self.state.lock().docks.get_mut(index) {
            f(d);
        }
    }

    pub fn set_shown(&self, index: usize, shown: bool) {
        let mut s = self.state.lock();
        let Some(d) = s.docks.get_mut(index) else { return };
        let displaced = d.primary && d.shown && !shown;
        d.shown = shown;
        if displaced {
            s.dismissed_primary = Some(d.hwnd);
            drop(s);
            self.poke();
        }
    }

    /// Foreground changed: check now.
    pub fn poke(&self) {
        let _ = self.poke.send(());
    }
}

pub fn start<E: From<Event> + Send + 'static + std::fmt::Debug>(proxy: EventLoopProxy<E>) -> Watch {
    let (poke, rx) = mpsc::channel();
    let watch = Watch { state: Arc::new(Mutex::new(State::default())), poke };
    let state = watch.state.clone();
    let _ = std::thread::Builder::new().name("lucent-watch".into()).spawn(move || run(state, rx, proxy));
    watch
}

#[derive(Default)]
struct PerDock {
    hwnd: isize,
    full: Option<bool>,
    /// A fullscreen video (no game) is in front on this screen.
    video: bool,
    /// The window that covers this screen (`keep_others`), 0 when none.
    cover: isize,
    cover_game: bool,
    other_focus_max: Option<(Instant, RECT, Option<bool>)>,
    maximized: bool,
    /// Keeps the dock behind a fullscreen app through foreground flickers, and the window that hid it.
    hold: FullscreenHold,
    hold_hwnd: isize,
    unmax_since: Option<Instant>,
    auto: AutoHide,
    /// A new contact is a request even when this display was already eligible
    /// but a menu on the other display owned the single visible dock.
    edge_request: bool,
    /// Shown over a fullscreen app by the edge (`fullscreen_reveal`).
    peek: bool,
    left_at: Option<Instant>,
    dwell: EdgeDwell,
    /// A window animation just landed with the cursor at the edge: it must leave the edge before resting there counts.
    landed: bool,
    stale: StaleHold,
}

/// A fullscreen app (or a game covering it) is in front on `monitor` now.
pub fn fullscreen_in_front(monitor: RECT) -> bool {
    let fg = foreground_info(unsafe { GetForegroundWindow() });
    should_hide_for(fg.as_ref(), monitor, fg.is_some() && d3d_fullscreen())
}

impl PerDock {
    // A held fullscreen hide can outlive a foreground change. Never replace
    // this display's covering HWND with a window from another display.
    fn remember_cover(&mut self, fg: Option<&ForegroundInfo>, monitor: RECT, hwnd: isize) {
        if fg.is_some_and(|f| !f.own_process) && !elsewhere(fg, monitor) {
            self.cover = hwnd;
            self.cover_game = game_here(fg, monitor);
        }
    }

    /// True while a window animation runs (`genie`): the dock on
    /// screen stays as it is, so it never blinks away and pops back mid-pour. Once a restored window has landed
    /// (`landing`) the edge peek ends too, so the bar does not linger over it.
    fn keep_through_genie(&mut self, genie: bool, landing: bool, fullscreen_app: bool) -> bool {
        if landing {
            (self.peek, self.landed) = (false, true);
            self.left_at = None;
            self.dwell.reset();
        }
        let keep = genie && !landing && !fullscreen_app && self.full == Some(false);
        if keep {
            self.hold = FullscreenHold::default();
        }
        keep
    }

    /// The other monitor can open Search during the exit grace interval.
    /// Drop the stale hover so a quick return is a fresh edge contact.
    fn release_peek(&mut self) {
        self.peek = false;
        self.edge_request = false;
        self.left_at = None;
        self.dwell.reset();
    }

    /// Keep a short bridge between the activation edge and the floating pill.
    /// This also covers the interval before the first hit rectangles arrive.
    fn edge_peek(&mut self, d: &Dock, edge: DockEdge, c: POINT, pressed: bool, now: Instant, wait: Duration) -> bool {
        let at_edge = d.touches_reveal_edge(c, edge);
        self.landed &= at_edge;
        if self.peek {
            let margin = (AUTO_HIDE_MARGIN * d.scale).round() as i32;
            let nearby = at_edge || near_any(c, &d.rects, margin) || in_edge_gap(c, &d.rects, d.monitor, edge);
            if nearby || d.hold {
                self.left_at = None;
            } else if now.duration_since(*self.left_at.get_or_insert(now)) >= EXIT_GRACE {
                self.peek = false;
                self.left_at = None;
            }
        } else if self.dwell.step_for(at_edge && !self.landed, pressed, c, now, wait) {
            self.peek = true;
            self.edge_request = true;
            self.left_at = None;
            self.dwell.reset();
        }
        at_edge || self.peek
    }

    fn visibility_event(&mut self, index: usize, state: bool) -> Option<Event> {
        let old = self.full.replace(state);
        let request = std::mem::take(&mut self.edge_request);
        if !state && self.peek && (request || old == Some(true)) {
            return Some(Event::EdgeReveal(index, self.hwnd));
        }
        (old != Some(state)).then_some(Event::Fullscreen(index, self.hwnd, state))
    }
}

fn reconcile_docks(per: &mut Vec<PerDock>, docks: &[Dock]) {
    let mut previous = std::mem::take(per);
    *per = docks.iter().map(|dock| {
        let old = previous.iter().position(|p| p.hwnd == dock.hwnd);
        old.map_or_else(|| PerDock { hwnd: dock.hwnd, hold: FullscreenHold::new(dock.full), auto: if dock.auto_hidden { AutoHide::hidden() } else { AutoHide::default() }, ..PerDock::default() }, |i| previous.swap_remove(i))
    }).collect();
}

/// Hold `gaming` across transient NULL/staging/overlay foreground flickers so topmost windows never flash over a game.
/// Returns `(gaming, fast_poll)`.
fn resolve_gaming(was_gaming: bool, game_mode: bool, fg: Option<&ForegroundInfo>, un_game_since: &mut Option<Instant>, now: Instant) -> (bool, bool) {
    if !game_mode {
        *un_game_since = None;
        return (false, false);
    }
    if fg.is_some_and(|f| f.game && !f.own_process) {
        *un_game_since = None;
        return (true, false);
    }
    if !was_gaming || fg.is_some_and(|f| f.own_process) {
        *un_game_since = None;
        return (false, false);
    }
    let since = *un_game_since.get_or_insert(now);
    let transient_shell = fg.is_none_or(|f| matches!(f.class.as_str(), "ForegroundStaging" | "TaskSwitcherOverlayWnd"));
    let grace = if transient_shell { NULL_FG_GRACE } else { GAME_LEAVE_GRACE };
    let hold = now.duration_since(since) < grace;
    if !hold {
        *un_game_since = None;
    }
    (hold, hold)
}

/// « Seulement sur le bureau » (Lucent 2.1.5 `desktop_in_front`): the desktop, a shell surface (Start, Alt+Tab, the
/// tray) or Lucent itself is in front.

pub fn desktop_in_front(fg: Option<&ForegroundInfo>) -> bool {
    fg.is_none_or(|fg| fg.own_process || SHELL_CLASSES.contains(&fg.class.as_str()))
}

/// The adaptive bar's trigger: an app window in front on this screen, maximized or covering it.
pub fn maximized_on(fg: Option<&ForegroundInfo>, monitor: RECT) -> bool {
    fg.is_some_and(|fg| {
        let covers = fg.rect.left <= fg.monitor.left && fg.rect.top <= fg.monitor.top && fg.rect.right >= fg.monitor.right && fg.rect.bottom >= fg.monitor.bottom;
        !desktop_in_front(Some(fg)) && fg.monitor == monitor && (fg.zoomed || covers)
    })
}

/// Any visible, uncloaked, maximized app window on `monitor`: keeps the adaptive bar stretched when a smaller
/// unmaximized window is opened on top of a maximized app.
fn any_maximized_on(monitor: RECT) -> bool {
    covering_window(monitor, false).is_some()
}

/// The frontmost maximized window on this display, or a borderless fullscreen
/// game when requested. Preserve its game flag across changes of keyboard focus.
fn covering_window(monitor: RECT, include_games: bool) -> Option<bool> {
    struct Ctx {
        monitor: RECT,
        include_games: bool,
        found: Option<bool>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            if !IsZoomed(hwnd).as_bool() {
                let mut r = RECT::default();
                if !ctx.include_games || windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut r).is_err()
                    || r.left > ctx.monitor.left || r.top > ctx.monitor.top || r.right < ctx.monitor.right || r.bottom < ctx.monitor.bottom {
                    return BOOL(1);
                }
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, std::mem::size_of::<u32>() as u32);
            if cloaked != 0 {
                return BOOL(1);
            }
        }
        if let Some(info) = foreground_info(hwnd) {
            if !desktop_in_front(Some(&info)) && !info.wallpaper && info.monitor == ctx.monitor
                && (info.zoomed || (ctx.include_games && info.game && maximized_on(Some(&info), ctx.monitor))) {
                ctx.found = Some(info.game);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut ctx = Ctx { monitor, include_games, found: None };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.found
}

/// Visible, uncloaked app windows on `monitor` filling the screen in Windows Snap (e.g. left/right split).
fn any_snapped_on(monitor: RECT) -> bool {
    struct Ctx {
        monitor: RECT,
        rects: Vec<RECT>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0) != 0 {
                return BOOL(1);
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, std::mem::size_of::<u32>() as u32);
            if cloaked != 0 {
                return BOOL(1);
            }
        }
        if let Some(info) = foreground_info(hwnd) {
            if !desktop_in_front(Some(&info)) && !info.own_process && !info.wallpaper && info.monitor == ctx.monitor {
                ctx.rects.push(info.rect);
            }
        }
        BOOL(1)
    }
    let mut ctx = Ctx { monitor, rects: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    covers_split(&ctx.rects, monitor)
}

/// True when 2+ snapped windows together cover at least 85% of `monitor` (e.g. left/right or 3/4-way Snap).
fn covers_split(rects: &[RECT], monitor: RECT) -> bool {
    let mw = (monitor.right - monitor.left) as i64;
    let mh = (monitor.bottom - monitor.top) as i64;
    if mw <= 0 || mh <= 0 || rects.len() < 2 {
        return false;
    }
    let min_h = (mh * 40) / 100;
    let clipped: Vec<RECT> = rects
        .iter()
        .filter_map(|r| {
            let l = r.left.max(monitor.left);
            let t = r.top.max(monitor.top);
            let right = r.right.min(monitor.right);
            let b = r.bottom.min(monitor.bottom);
            (right > l && (b - t) as i64 >= min_h).then_some(RECT { left: l, top: t, right, bottom: b })
        })
        .collect();
    if clipped.len() < 2 {
        return false;
    }
    let mut xs: Vec<i32> = clipped.iter().flat_map(|r| [r.left, r.right]).collect();
    xs.sort_unstable();
    xs.dedup();
    let mut covered: i64 = 0;
    for w in xs.windows(2) {
        let (x0, x1) = (w[0], w[1]);
        let mut ys: Vec<(i32, i32)> = clipped.iter().filter(|r| r.left <= x0 && r.right >= x1).map(|r| (r.top, r.bottom)).collect();
        if ys.is_empty() {
            continue;
        }
        ys.sort_unstable();
        let (mut cur_t, mut cur_b) = ys[0];
        let mut y_span: i64 = 0;
        for (t, b) in ys.into_iter().skip(1) {
            if t <= cur_b {
                cur_b = cur_b.max(b);
            } else {
                y_span += (cur_b - cur_t) as i64;
                (cur_t, cur_b) = (t, b);
            }
        }
        y_span += (cur_b - cur_t) as i64;
        covered += (x1 - x0) as i64 * y_span;
    }
    covered * 100 >= mw * mh * 85
}
/// `keep_others`: focus is on another screen (or the desktop, whose window spans them all), so whatever covered this
/// one may still do so.
fn elsewhere(fg: Option<&ForegroundInfo>, monitor: RECT) -> bool {
    fg.is_none_or(|f| f.monitor != monitor || matches!(f.class.as_str(), "Progman" | "WorkerW"))
}

/// Window `hwnd` still covers `monitor`.
fn still_covers(hwnd: isize, monitor: RECT) -> bool {
    let h = windows::Win32::Foundation::HWND(hwnd as *mut _);
    (unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() }) && should_hide_for(foreground_info(h).as_ref(), monitor, true)
}

fn run<E: From<Event> + std::fmt::Debug>(state: Arc<Mutex<State>>, poke: Receiver<()>, proxy: EventLoopProxy<E>) {
    let mut startup=None;
    let send = |e: Event| proxy.send_event(e.into()).is_ok();
    let (mut generation, mut per): (u64, Vec<PerDock>) = (u64::MAX, Vec::new());
    let mut monitors = monitor_rects();
    let mut last_tick = Instant::now();
    let mut was_gaming = false;
    let mut un_game_since: Option<Instant> = None;
    loop {
        let (docks, auto_hide, hide_full, hide_max, edge, desktop_only, reveal, game_mode, keep_others, adaptive_keep_stretched, adaptive_split_stretch) = {
            let mut s = state.lock();
            if s.generation != generation {
                generation = s.generation;
                reconcile_docks(&mut per, &s.docks);
            }
            let dismissed = s.dismissed_primary.take();
            for (d, st) in s.docks.iter_mut().zip(per.iter_mut()) {
                if d.primary && !d.shown && dismissed == Some(d.hwnd) {
                    st.release_peek();
                }
                if std::mem::take(&mut d.revealed) {
                    st.auto = AutoHide::default();
                }
            }
            (s.docks.clone(), s.auto_hide, s.hide_on_fullscreen, s.hide_on_maximized, s.edge.unwrap_or(DockEdge::Bottom), s.desktop_only, s.fullscreen_reveal, s.game_mode, s.keep_others, s.adaptive_keep_stretched, s.adaptive_split_stretch)
        };
        let now = Instant::now();
        let front = unsafe { GetForegroundWindow() };
        let fg = foreground_info(front);
        // SHQueryUserNotificationState only when a fullscreen hide is possible at all.
        let d3d = hide_full && fg.is_some() && d3d_fullscreen();
        let cursor = crate::overlay::cursor().map(|(x, y)| POINT { x, y });
        // An app window in front: a desktop-only dock slides away (the edge still brings it back).
        let app_in_front = desktop_only && !desktop_in_front(fg.as_ref());
        // Genie lock: the dock stays put while a window pours into it or back out (its icon is the target).
        let genie = lucent_core::win32::genie::busy();
        let landing = genie && lucent_core::win32::genie::landing(front);
        let mut fast = false;
        let mut edge_pending = false;
        let mut edge_eligible = false;
        // « Mode jeu »: a game in front steps every dock back, on every screen, even in a window.
        let (gaming, game_fast) = resolve_gaming(was_gaming, game_mode, fg.as_ref(), &mut un_game_since, now);
        fast |= game_fast;
        if gaming != was_gaming {
            was_gaming = gaming;
            if !send(Event::Game(gaming)) {
                return;
            }
        }
        let secondary_shown = docks.iter().skip(1).any(|d| d.shown);
        for (i, (d, st)) in docks.iter().zip(per.iter_mut()).enumerate() {
            let edge = d.edge.unwrap_or(edge);
            // What hides the bar is the window in front; what keeps it stretched may sit behind it.
            // The foreground may be on a different screen. Inspect this monitor
            // independently, with a bounded polling cost even during edge dwell.
            let away = keep_others && elsewhere(fg.as_ref(), d.monitor);
            let behind = if away && (hide_max || hide_full || game_mode) {
                if st.other_focus_max.is_none_or(|(t,m,_)| m != d.monitor || now.duration_since(t) >= Duration::from_millis(240)) {
                    st.other_focus_max = Some((now, d.monitor, covering_window(d.monitor, true)));
                }
                st.other_focus_max.and_then(|(_, _, game)| game)
            } else {
                st.other_focus_max = None;
                None
            };
            let front_max = maximized_on(fg.as_ref(), d.monitor) || (hide_max && behind.is_some());
            let maximized = if adaptive_keep_stretched || adaptive_split_stretch {
                let transient_focus = fg.as_ref().is_none_or(|f| f.own_process);
                let raw = if transient_focus {
                    st.maximized
                } else {
                    front_max
                        || (adaptive_keep_stretched && any_maximized_on(d.monitor))
                        || (adaptive_split_stretch && !desktop_in_front(fg.as_ref()) && any_snapped_on(d.monitor))
                };
                if raw {
                    st.unmax_since = None;
                    true
                } else if st.maximized {
                    let since = *st.unmax_since.get_or_insert(now);
                    fast = true;
                    now.duration_since(since) < Duration::from_millis(180)
                } else {
                    false
                }
            } else {
                st.unmax_since = None;
                front_max
            };
            let fullscreen = should_hide_for(fg.as_ref(), d.monitor, d3d);
            let video = fullscreen && fg.as_ref().is_some_and(|f| !f.game && !f.own_process);
            if video != st.video {
                st.video = video;
                if !send(Event::Video(i, video)) {
                    return;
                }
            }
            // A maximized window and a fullscreen app use the same reveal gesture.
            let game_front = game_here(fg.as_ref(), d.monitor);
            let local_game = (gaming && (!keep_others || game_front)) || (game_mode && behind == Some(true));
            let only_max = hide_max && front_max && !(hide_full && fullscreen) && !local_game;
            let mut full = (hide_full && fullscreen) || (hide_max && front_max);
            full |= local_game;
            // No foreground or a Lucent window in front is no switch away from the game: the dock stays behind it while
            // it still covers the screen, and another app must stay in front a moment (games flicker focus as they load).
            let real = fg.as_ref().is_some_and(|f| !f.own_process);
            if full && real && !away {
                st.hold_hwnd = front.0 as isize;
            }
            let (rule, switched) = (full, real || st.hold_hwnd == 0 || !still_covers(st.hold_hwnd, d.monitor));
            full = st.hold.step(rule, switched, now);
            let keep = st.keep_through_genie(genie, landing && only_max, gaming || (hide_full && fullscreen));
            if !full {
                st.hold_hwnd = 0;
            }
            // Settling after a switch: polled fast so the dock comes back on time.
            fast |= full && !rule && switched;
            // Covered by a game on this screen while focus is on another one (`keep_others`).
            let mut covered_elsewhere = false;
            if keep_others {
                if full {
                    st.remember_cover(fg.as_ref(), d.monitor, front.0 as isize);
                } else if st.cover != 0 && away && still_covers(st.cover, d.monitor) {
                    full = true;
                    covered_elsewhere = true;
                } else {
                    st.cover = 0;
                }
            } else {
                st.cover = 0;
            }
            let held_game = st.cover_game && (covered_elsewhere || (full && !rule && (away || !real)));
            let block_game = local_game || game_front || behind == Some(true) || held_game;
            // A transfer is independent of the current foreground HWND. This
            // also works while a secondary flyout owns focus or a hide settles.
            let transfer = can_transfer(d, secondary_shown, block_game, genie);
            // Start transfers focus to its search field. The fullscreen hold
            // still covers the screen, but the foreground flags just went away.
            // Keep the existing peek through that handoff, even before the
            // opening flyout has published its first hit rectangles.
            let handoff = st.peek && !real && !block_game;
            // Present one real frame over a maximized desktop window before hiding
            // Explorer. Otherwise its work area blocks the first reveal indefinitely.
            if keep || startup_frame(d.primary,only_max,fullscreen,block_game,startup.get_or_insert(now).elapsed()) {
                full = false;
            } else if transfer || handoff || (full && allow_edge(reveal, only_max, covered_elsewhere, fullscreen, block_game)) {
                edge_eligible = true;
                if let Some(c) = cursor {
                    let wait = if transfer { TRANSFER_DWELL } else if only_max { MAXIMIZED_DWELL } else { FULLSCREEN_DWELL };
                    let at_edge = d.touches_reveal_edge(c, edge);
                    fast |= st.edge_peek(d, edge, c, at_edge && buttons_down(), now, wait);
                    edge_pending |= at_edge && !st.peek && !st.landed;
                } else {
                    st.dwell.reset();
                }
                full &= !st.peek;
            } else {
                st.release_peek();
            }
            // Never behind a fullscreen app: only a dock on screen is put back over the taskbar.
            if d.shown && !full && d.hwnd != 0 && crate::overlay::keep_above_taskbar(windows::Win32::Foundation::HWND(d.hwnd as *mut _), d.window) {
                eprintln!("lucent-obsidian: dock {i} put back over the Windows taskbar");
            }
            if maximized != st.maximized {
                st.maximized = maximized;
                if !send(Event::Maximized(i, maximized)) {
                    return;
                }
            }
            if let Some(event) = st.visibility_event(i, full) {
                if full {
                    st.auto.settle();
                }
                if !send(event) {
                    return;
                }
            }
            // The rules say shown, yet its window is hidden (a theme switch, another program) and no change is left to
            // announce: the pointer at the edge brings it back.
            let lost = d.shown && !full && !st.auto.is_hidden() && d.hwnd != 0 && cursor.is_some_and(|c| d.touches_reveal_edge(c, edge)) && !crate::overlay::is_visible(HWND(d.hwnd as *mut _));
            if lost && !send(Event::AutoHide(i, AutoHideEffect::Reveal)) {
                return;
            }
            // Auto-hide and desktop-only rules are separate from fullscreen peeking.
            let hides = auto_hide || app_in_front;
            // A menu, card or drag left open with the pointer away, no button down and another app in front.
            let margin = (AUTO_HIDE_MARGIN * d.scale).round() as i32;
            let left_open = (hides || full || st.peek) && d.hold && !genie && !buttons_down() && fg.as_ref().is_none_or(|f| !f.own_process) && cursor.is_some_and(|c| !near_any(c, &d.rects, margin));
            if st.stale.step(left_open, now) && !send(Event::ReleaseHolds(i)) {
                return;
            }
            if full || !hides {
                if !hides && st.auto.is_hidden() {
                    st.auto = AutoHide::default();
                    if !send(Event::AutoHide(i, AutoHideEffect::Reveal)) {
                        return;
                    }
                }
                continue;
            }
            let Some(c) = cursor else { continue };
            let sample = AutoHideSample {
                away: !d.rects.is_empty() && !near_any(c, &d.rects, margin) && !in_edge_gap(c, &d.rects, d.monitor, edge),
                at_edge: d.touches_reveal_edge(c, edge),
                hold: d.hold || genie,
            };
            if let Some(effect) = st.auto.step(true, sample, now) {
                if !send(Event::AutoHide(i, effect)) {
                    return;
                }
            }
            fast |= st.auto.is_leaving() || near_any(c, &[d.window], NEAR_PX);
        }
        if now.duration_since(last_tick) >= MONITOR_POLL {
            last_tick = now;
            let fresh = monitor_rects();
            if fresh != monitors {
                let screens = fresh.len() != monitors.len() || fresh.iter().zip(&monitors).any(|(a, b)| (a.0, a.1, a.2, a.3) != (b.0, b.1, b.2, b.3));
                monitors = fresh;
                if !send(Event::Monitors(screens)) {
                    return;
                }
            }
            if !send(Event::Tick) {
                return;
            }
        }
        let wait = if fast { AUTO_HIDE_POLL } else if !auto_hide && !desktop_only { FULLSCREEN_POLL } else { AUTO_HIDE_IDLE_POLL };
        // Waiting for the 150 ms foreground poll made short edge touches disappear.
        // Probe just the pointer between polls, without re-enumerating windows.
        let deadline = Instant::now() + if edge_pending { EDGE_POLL } else { wait };
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let interval = if edge_eligible && !fast { left.min(EDGE_POLL) } else { left };
            match poke.recv_timeout(interval) {
                Err(RecvTimeoutError::Disconnected) => return,
                Ok(()) => {
                    while poke.try_recv().is_ok() {}
                    break;
                }
                Err(RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline { break; }
                    if let Some((x, y)) = crate::overlay::cursor() {
                        if docks.iter().zip(&per).any(|(d, st)| {
                            (st.full == Some(true) || (d.primary && secondary_shown)) && d.touches_reveal_edge(POINT { x, y }, d.edge.unwrap_or(edge))
                        }) { break; }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_frame_only_over_maximized_desktop_on_primary() {
        assert!(startup_frame(true,true,false,false,Duration::ZERO));
        assert!(!startup_frame(true,true,false,false,Duration::from_secs(1)));
        assert!(!startup_frame(true,true,false,true,Duration::ZERO));
        assert!(!startup_frame(true,true,true,false,Duration::ZERO));
        assert!(!startup_frame(false,true,false,false,Duration::ZERO));
    }

    #[test]
    fn startup_announces_the_free_screen_even_when_the_game_hides_the_primary() {
        let mut per = Vec::new();
        let docks = [1, 2].map(|hwnd| Dock { hwnd, ..Dock::default() });
        reconcile_docks(&mut per, &docks);
        assert_eq!(per[0].visibility_event(0, true), Some(Event::Fullscreen(0, 1, true)));
        assert_eq!(per[1].visibility_event(1, false), Some(Event::Fullscreen(1, 2, false)));
        reconcile_docks(&mut per, &docks);
        assert_eq!(per[1].visibility_event(1, false), None);
        assert_eq!(per[0].visibility_event(0, false), Some(Event::Fullscreen(0, 1, false)));
    }

    #[test]
    fn game_cover_survives_focus_on_another_screen_without_maximized_hiding() {
        let mut game = fg("SDL_app", RECT::default(), true);
        game.game = true;
        let mut other = fg("Chrome_WidgetWin_1", RECT::default(), false);
        other.monitor = RECT { left: 2560, top: -219, right: 3640, bottom: 1701 };
        let mut st = PerDock::default();
        st.remember_cover(Some(&game), game.monitor, 41);
        st.remember_cover(Some(&other), game.monitor, 52);
        assert_eq!((st.cover, st.cover_game), (41, true));
        assert!(!allow_edge(true, false, true, false, st.cover_game));
        other.monitor = game.monitor;
        st.remember_cover(Some(&other), game.monitor, 52);
        assert_eq!((st.cover, st.cover_game), (52, false));
    }

    #[test]
    fn games_block_edge_reveal_on_their_own_display_even_in_menus() {
        let mut game = fg("SDL_app", RECT::default(), true);
        game.game = true;
        let other = RECT { left: 2560, top: -219, right: 3640, bottom: 1701 };
        assert!(game_here(Some(&game), game.monitor));
        assert!(!game_here(Some(&game), other));
        for (max, away, full) in [(true, false, false), (false, true, false), (false, false, true)] {
            assert!(!allow_edge(true, max, away, full, true));
            assert!(allow_edge(true, max, away, full, false));
        }
    }

    #[test]
    fn primary_bottom_reclaims_once_from_a_secondary_even_without_a_fullscreen_change() {
        let monitor = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let mut d = Dock { primary: true, monitor, window: RECT { left: 400, right: 2100, ..monitor }, hwnd: 91, scale: 1.0, ..Dock::default() };
        assert!(can_transfer(&d, true, false, false));
        assert!(!can_transfer(&d, true, true, false));
        assert!(!can_transfer(&d, true, false, true));
        assert!(!can_transfer(&d, false, false, false));
        for (x, y) in [(0, 1432), (1280, 1439), (2559, 1435)] {
            assert!(d.touches_reveal_edge(POINT { x, y }, DockEdge::Bottom));
        }
        for (x, y) in [(-1, 1439), (2560, 1439), (10, 1440), (600, 1431)] {
            assert!(!d.touches_reveal_edge(POINT { x, y }, DockEdge::Bottom));
        }
        d.rects.push(RECT { left: 400, top: 1365, right: 2100, bottom: 1430 });
        for was_covered in [false, true] {
            let mut st = PerDock { hwnd: 91, full: Some(was_covered), ..PerDock::default() };
            let now = Instant::now();
            let at = POINT { x: 1280, y: 1434 };
            for (ms, pressed) in [(0, true), (50, true), (60, false), (76, false)] {
                st.edge_peek(&d, DockEdge::Bottom, at, pressed, now + Duration::from_millis(ms), TRANSFER_DWELL);
                assert!(!st.peek);
            }
            st.edge_peek(&d, DockEdge::Bottom, at, false, now + Duration::from_millis(92), TRANSFER_DWELL);
            assert_eq!(st.visibility_event(0, false), Some(Event::EdgeReveal(0, 91)));
            st.edge_peek(&d, DockEdge::Bottom, POINT { x: 1280, y: 1395 }, false, now + Duration::from_millis(370), FULLSCREEN_DWELL);
            assert!(st.peek);
            assert_eq!(st.visibility_event(0, false), None);
        }
        d.shown = true;
        assert!(!can_transfer(&d, true, false, false));
        d.shown = false;
        d.primary = false;
        assert!(!can_transfer(&d, true, false, false));
    }

    #[test]
    fn search_on_secondary_rearms_primary_inside_exit_grace() {
        let monitor = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let d = Dock { primary: true, monitor, window: monitor, hwnd: 91, shown: true, ..Dock::default() };
        let (tx, rx) = mpsc::channel();
        let watch = Watch { state: Arc::new(Mutex::new(State { docks: vec![d.clone()], ..State::default() })), poke: tx };
        let now = Instant::now();
        let mut st = PerDock { hwnd: 91, full: Some(false), peek: true, left_at: Some(now), ..PerDock::default() };
        watch.set_shown(0, false);
        assert!(rx.try_recv().is_ok());
        let mut state = watch.state.lock();
        assert_eq!(state.dismissed_primary.take(), Some(91));
        let hidden = &state.docks[0];
        assert!(!hidden.shown);
        st.release_peek();
        for ms in [10, 50] {
            st.edge_peek(hidden, DockEdge::Bottom, POINT { x: 700, y: 1439 }, false, now + Duration::from_millis(ms), TRANSFER_DWELL);
        }
        assert_eq!(st.visibility_event(0, false), Some(Event::EdgeReveal(0, 91)));
        assert_eq!(st.visibility_event(0, false), None);
    }

    #[test]
    fn start_focus_keeps_one_reveal_until_the_menu_closes() {
        let monitor = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let mut d = Dock { window: monitor, monitor, hwnd: 91, scale: 1.0, ..Dock::default() };
        let mut st = PerDock { hwnd: 91, full: Some(true), ..PerDock::default() };
        let now = Instant::now();
        for t in [0, 65] {
            st.edge_peek(&d, DockEdge::Bottom, POINT { x: 700, y: 1439 }, false, now + Duration::from_millis(t), FULLSCREEN_DWELL);
        }
        assert_eq!(st.visibility_event(0, !st.peek), Some(Event::EdgeReveal(0, 91)));
        let away = POINT { x: 720, y: 890 };
        for t in [85, 300, 600, 1700] {
            d.hold = true;
            st.edge_peek(&d, DockEdge::Bottom, away, false, now + Duration::from_millis(t), FULLSCREEN_DWELL);
            assert!(st.peek);
            assert_eq!(st.visibility_event(0, !st.peek), None);
        }
        d.hold = false;
        for t in [1800, 2000] {
            st.edge_peek(&d, DockEdge::Bottom, away, false, now + Duration::from_millis(t), FULLSCREEN_DWELL);
        }
        assert_eq!(st.visibility_event(0, !st.peek), Some(Event::Fullscreen(0, 91, true)));
    }

    #[test]
    fn peek_is_local_and_survives_the_trip_to_the_icons() {
        for (x, y, w, h) in [(0, 0, 2560, 1440), (2560, -219, 1080, 1920)] {
            let monitor = RECT { left: x, top: y, right: x+w, bottom: y+h };
            let mut dock = Dock { window: monitor, monitor, scale: 1.0, ..Dock::default() };
            let mut st = PerDock::default();
            let start = Instant::now();
            let mut visit = |d: &Dock, x, y, t, down| {
                st.edge_peek(d, DockEdge::Bottom, POINT { x, y }, down, start+Duration::from_millis(t), FULLSCREEN_DWELL);
                st.peek
            };
            let end = y+h-1;
            assert!(!visit(&dock, x-1, end, 0, false));
            assert!(!visit(&dock, x+5, end, 120, true));
            assert!(!visit(&dock, x+5, end, 140, false));
            assert!(visit(&dock, x+93, end-2, 205, false));
            assert!(visit(&dock, x+200, end-21, 220, false));
            dock.rects.push(RECT { left: x+260, top: end-62, right: x+850, bottom: end-8 });
            assert!(visit(&dock, x+350, end-40, 320, false));
            assert!(visit(&dock, x+350, end-40, 610, false));
            assert!(visit(&dock, x+350, end-300, 650, false));
            assert!(!visit(&dock, x+350, end-300, 810, false));
            assert!(!visit(&dock, x+350, end, 825, false));
        }
    }

    #[test]
    fn a_window_animation_never_blinks_the_dock() {
        let shown = || PerDock { full: Some(false), peek: true, hold: FullscreenHold::new(true), ..PerDock::default() };
        // Minimizing: stays on screen, and the « hidden » hold is dropped so it does not vanish afterwards.
        let mut st = shown();
        assert!(st.keep_through_genie(true, false, false) && st.peek);
        assert!(!st.hold.step(false, true, Instant::now()));
        // The restored window landed: the peek ends and the edge must be left first.
        let mut st = shown();
        assert!(!st.keep_through_genie(true, true, false) && !st.peek && st.landed);
        // A hidden dock, a fullscreen app or no animation: the usual rules.
        assert!(!PerDock { full: Some(true), ..PerDock::default() }.keep_through_genie(true, false, false));
        assert!(!shown().keep_through_genie(true, false, true) && !shown().keep_through_genie(false, false, false));
    }

    fn fg(class: &str, rect: RECT, zoomed: bool) -> ForegroundInfo {
        let monitor = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        ForegroundInfo { class: class.into(), own_process: false, zoomed, has_caption: true, has_thick_frame: true, rect, monitor, game: false, wallpaper: false }
    }

    #[test]
    fn the_reveal_zone_follows_each_monitor_edge() {
        let monitor = RECT { left: 1920, top: -150, right: 3520, bottom: 750 };
        let side = RECT { left: 1920, top: -100, right: 2550, bottom: 710 };
        let horizontal = RECT { left: 1960, top: 440, right: 3490, bottom: 750 };
        for (edge, window, cursor, outside_span) in [
            (DockEdge::Left, side, POINT { x: 1920, y: 300 }, POINT { x: 1920, y: -130 }),
            (DockEdge::Right, RECT { left: 2890, right: 3520, ..side }, POINT { x: 3519, y: 300 }, POINT { x: 3519, y: -130 }),
            (DockEdge::Top, RECT { top: -150, bottom: 160, ..horizontal }, POINT { x: 2800, y: -150 }, POINT { x: 1930, y: -150 }),
            (DockEdge::Bottom, horizontal, POINT { x: 2800, y: 749 }, POINT { x: 1930, y: 749 }),
        ] {
            let dock = Dock { monitor, window, ..Dock::default() };
            assert!(dock.touches_reveal_edge(cursor, edge), "{edge:?}");
            assert!(!dock.touches_reveal_edge(outside_span, edge), "{edge:?}");
            assert!(!dock.touches_reveal_edge(POINT { x: 1919, y: 300 }, edge), "{edge:?}");
        }
    }

    #[test]
    fn desktop_only_and_the_adaptive_bar_read_the_foreground() {
        let mon = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let small = RECT { left: 100, top: 100, right: 900, bottom: 700 };
        assert!(desktop_in_front(None));
        assert!(desktop_in_front(Some(&fg("Progman", mon, false))));
        assert!(!desktop_in_front(Some(&fg("Chrome_WidgetWin_1", small, false))));
        assert!(!maximized_on(Some(&fg("Chrome_WidgetWin_1", small, false)), mon));
        assert!(maximized_on(Some(&fg("Chrome_WidgetWin_1", small, true)), mon));
        assert!(maximized_on(Some(&fg("Chrome_WidgetWin_1", mon, false)), mon));
        assert!(!maximized_on(Some(&fg("WorkerW", mon, false)), mon), "the wallpaper never stretches the bar");
        let other = RECT { left: 1920, top: 0, right: 3840, bottom: 1080 };
        assert!(!maximized_on(Some(&fg("Chrome_WidgetWin_1", small, true)), other));
        // A covered screen is let go only once something on that screen comes to the front.
        assert!(elsewhere(Some(&fg("Chrome_WidgetWin_1", small, false)), other));
        assert!(elsewhere(Some(&fg("WorkerW", mon, false)), mon) && elsewhere(None, mon));
        assert!(!elsewhere(Some(&fg("Chrome_WidgetWin_1", small, false)), mon));
    }

    #[test]
    fn gaming_mode_holds_across_transient_foreground_drops() {
        let mon = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let mut since = None;
        let t0 = Instant::now();
        // Transient NULL foreground keeps game mode active until NULL_FG_GRACE elapses.
        assert_eq!(resolve_gaming(true, true, None, &mut since, t0), (true, true));
        assert_eq!(resolve_gaming(true, true, None, &mut since, t0 + Duration::from_millis(500)), (true, true));
        assert_eq!(resolve_gaming(true, true, None, &mut since, t0 + NULL_FG_GRACE + Duration::from_millis(1)), (false, false));
        // Brief non-game overlay flicker (< 350 ms) holds, then exits once sustained.
        let chrome = fg("Chrome_WidgetWin_1", mon, false);
        assert_eq!(resolve_gaming(true, true, Some(&chrome), &mut since, t0), (true, true));
        assert_eq!(resolve_gaming(true, true, Some(&chrome), &mut since, t0 + GAME_LEAVE_GRACE + Duration::from_millis(1)), (false, false));
        // Lucent's own foreground (e.g. Win key Search) leaves immediately.
        let own = ForegroundInfo { own_process: true, ..chrome };
        assert_eq!(resolve_gaming(true, true, Some(&own), &mut since, t0), (false, false));
    }
    #[test]
    fn split_screen_windows_count_as_maximized_coverage() {
        let mon = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let left = RECT { left: 0, top: 0, right: 1280, bottom: 1382 };
        let right = RECT { left: 1280, top: 0, right: 2560, bottom: 1382 };
        assert!(!covers_split(&[left], mon));
        assert!(covers_split(&[left, right], mon));
        // Two small floating windows do not trigger stretch.
        let s1 = RECT { left: 100, top: 100, right: 700, bottom: 800 };
        let s2 = RECT { left: 800, top: 100, right: 1400, bottom: 800 };
        assert!(!covers_split(&[s1, s2], mon));
    }
}

/// Every monitor's rect and work area, in enumeration order: a change means a hot-plug, a move, a resolution change,
/// or the taskbar / appbars settling on the new size a little after it (a game that switched to 4:3 and back): the
/// docks are placed again on the final work area, not on the one Windows reported mid-change.
fn monitor_rects() -> Vec<(i32, i32, i32, i32, i32, i32, i32, i32)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    type Out = Vec<(i32, i32, i32, i32, i32, i32, i32, i32)>;
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, r: *mut RECT, data: LPARAM) -> BOOL {
        let out = unsafe { &mut *(data.0 as *mut Out) };
        let r = unsafe { *r };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let w = if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() { info.rcWork } else { r };
        out.push((r.left, r.top, r.right, r.bottom, w.left, w.top, w.right, w.bottom));
        BOOL(1)
    }
    let mut out: Out = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

// WINDOWPLACEMENT uses workspace coordinates. Keep showCmd, including minimized
// and maximized state. Avoid restoring or activating foreign windows on the way.
fn move_axis(x: i32, width: i32, old: (i32,i32), new: (i32,i32)) -> (i32,i32) {
    let len = width.max(1).min((new.1-new.0).max(1));
    let fraction = ((x-old.0) as f64 / (old.1-old.0-width).max(1) as f64).clamp(0.0,1.0);
    let start = new.0 + ((new.1-new.0-len).max(0) as f64 * fraction).round() as i32;
    (start, start+len)
}

pub fn move_to_next(raw: i64) -> Result<(), String> {
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, SetWindowPlacement, WINDOWPLACEMENT};
    let hwnd = HWND(raw as _);
    let mut monitors = monitor_rects();
    if monitors.len() < 2 { return Ok(()); }
    monitors.sort_unstable();
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe {
        GetWindowPlacement(hwnd, &mut wp).map_err(|e| e.to_string())?;
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).ok().map_err(|e| e.to_string())?;
    }
    let i = monitors.iter().position(|m| (m.0,m.1) == (info.rcMonitor.left,info.rcMonitor.top)).ok_or("Display disconnected")?;
    let (a,b) = (monitors[i], monitors[(i+1) % monitors.len()]);
    let rc = &mut wp.rcNormalPosition;
    (rc.left,rc.right) = move_axis(rc.left,rc.right-rc.left,(a.0,a.0+a.6-a.4),(b.0,b.0+b.6-b.4));
    (rc.top,rc.bottom) = move_axis(rc.top,rc.bottom-rc.top,(a.1,a.1+a.7-a.5),(b.1,b.1+b.7-b.5));
    wp.ptMaxPosition = POINT { x: -1, y: -1 };
    wp.ptMinPosition = wp.ptMaxPosition;
    unsafe { SetWindowPlacement(hwnd, &wp) }.map_err(|e| e.to_string())
}

#[test]
fn transfer_clamps_to_smaller_work_area_and_handles_negative_origins() {
    assert_eq!(move_axis(960,960,(0,1920),(-1280,0)),(-960,0));
    assert_eq!(move_axis(-1920,1920,(-1920,0),(0,1280)),(0,1280));
    assert_eq!(move_axis(400,200,(0,1000),(1000,2200)),(1500,1700));
}
