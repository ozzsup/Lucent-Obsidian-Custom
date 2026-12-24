//! Out-of-process taskbar guardian.
//!
//! In-process hooks cannot run when lucent is hard-killed (Task Manager "End task",
//! `taskkill /F`, a debugger stop, a fatal fault). The guardian is a second, windowless copy of the
//! same executable that waits on lucent's process handle; the moment lucent exits, it repairs
//! the taskbar from the persisted original state if lucent did not already restore it.

use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, DETACHED_PROCESS, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

use super::taskbar;

pub const GUARDIAN_FLAG: &str = "--lucent-guardian";

fn ready(pid:u32)->String { format!(r"Local\LucentObsidian.Guardian.{pid}") }
pub fn watching()->bool { instance_running(&ready(std::process::id())) }

/// Launch the guardian for the current process. Failure is logged, never fatal.
pub fn spawn() {
    let Ok(exe) = std::env::current_exe() else { return };
    let result = Command::new(exe)
        .arg(GUARDIAN_FLAG)
        .arg(std::process::id().to_string())
        .creation_flags(CREATE_NO_WINDOW.0 | DETACHED_PROCESS.0)
        .spawn();
    if let Err(err) = result {
        eprintln!("[lucent] could not start taskbar guardian: {err}");
    }
}

const RETRIES: &str = "LUCENT_DOCK_RECOVERIES";

fn retry(code: u32, attempts: usize, uptime: u64) -> Option<(usize, u64)> {
    if code == 0 || code == 0xc000013a { return None; }
    let used = if uptime >= 120 { 0 } else { attempts };
    [2, 5, 15].get(used).map(|&delay| (used + 1, delay))
}

fn recover(code: u32, uptime: u64) {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    let used = std::env::var(RETRIES).ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let Some((next, delay)) = retry(code, used, uptime) else { return };
    let Ok(exe) = std::env::current_exe() else { return };
    if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 { return; }
    std::thread::sleep(std::time::Duration::from_secs(delay));
    if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 || instance_running(OPTIMIZED_MUTEX) || instance_running(TAURI_MUTEX) { return; }
    exit_log(&format!("guardian: restarting the dock after {code:#x} (attempt {next})"));
    if let Err(e) = Command::new(exe).env(RETRIES, next.to_string()).creation_flags(CREATE_NO_WINDOW.0).spawn() {
        exit_log(&format!("guardian: restart failed: {e}"));
    }
}

#[test]
fn retry_only_on_abnormal_exit_with_a_finite_backoff() {
    assert_eq!(retry(0, 0, 60), None);
    assert_eq!(retry(0xc000013a, 1, 200), None);
    assert_eq!(retry(0xc0000005, 0, 50), Some((1, 2)));
    assert_eq!(retry(101, 1, 50), Some((2, 5)));
    assert_eq!(retry(1, 2, 50), Some((3, 15)));
    assert_eq!(retry(1, 3, 50), None);
    assert_eq!(retry(1, 3, 120), Some((1, 2)));
}

/// Guardian entry point: block until `pid` exits, then repair if needed.
pub fn run(pid: u32) {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Threading::{PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    let since = std::time::Instant::now();
    unsafe {
        // SYNCHRONIZE alone cannot read the exit status. Preserve Explorer
        // repair even when Windows denies the optional query permission.
        let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .or_else(|_| OpenProcess(PROCESS_SYNCHRONIZE, false, pid)) else {
            // The watched process is already gone.
            taskbar::repair_from_persisted();
            super::appbar::repair_from_persisted();
            return;
        };
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let own = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, windows::core::PWSTR(path.as_mut_ptr()), &mut len).is_ok()
            && std::env::current_exe().is_ok_and(|exe| exe.as_os_str() == std::ffi::OsString::from_wide(&path[..len as usize]));
        let _ready = own.then(|| acquire_single_instance(&ready(pid))).flatten();
        let waited = WaitForSingleObject(handle, INFINITE);
        let mut code = 0u32;
        let known = windows::Win32::System::Threading::GetExitCodeProcess(handle, &mut code).is_ok();
        let _ = CloseHandle(handle);
        if waited == WAIT_OBJECT_0 {
            // Exit code 0 after a logged quit is normal; anything else is a crash or a hard kill.
            super::exit_log(&format!("guardian: lucent pid {pid} ended with exit code {code:#x}"));
            if own { super::banners::repair(Some(pid)); }
            taskbar::repair_from_persisted();
            // A killed Lucent never removed its appbars: Explorer would keep their bands off the work area.
            super::appbar::repair_from_persisted();
            if own && known { recover(code, since.elapsed().as_secs()); }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Single instance, crash-path restore hooks and the exit watchdog (moved from src-tauri's win32/mod.rs)
// ---------------------------------------------------------------------------------------------

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::{BOOL, HSTRING};

use super::exit_log;

/// The Tauri app's mutex. Its name predates both renames: WinGlass, WinGloss and Lucent never run side by side.
pub const TAURI_MUTEX: &str = r"Global\WinGlassSingleInstanceMutex";
/// lucent-obsidian's own mutex: one native dock per session. Former name kept, so it never runs beside an old copy.
pub const OPTIMIZED_MUTEX: &str = r"Local\LucentOptimizedSingleInstance";

/// Keeps the named mutex handle alive for the lifetime of the process.
pub struct SingleInstanceGuard(#[allow(dead_code)] HANDLE);

// The handle is only held, never used across threads.
unsafe impl Send for SingleInstanceGuard {}
unsafe impl Sync for SingleInstanceGuard {}

/// Acquire the named mutex `name`. Returns `None` when another process owns it.
pub fn acquire_single_instance(name: &str) -> Option<SingleInstanceGuard> {
    unsafe {
        let handle = CreateMutexW(None, true, &HSTRING::from(name)).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return None;
        }
        Some(SingleInstanceGuard(handle))
    }
}

/// Does some process hold the named mutex `name` (checked without taking it)?
pub fn instance_running(name: &str) -> bool {
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(name)) } {
        Ok(h) => {
            unsafe {
                let _ = CloseHandle(h);
            }
            true
        }
        Err(_) => false,
    }
}

unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> BOOL {
    exit_log(&format!("console control event {ctrl_type}"));
    taskbar::restore();
    // FALSE: let the default handler terminate the process after we restored.
    BOOL(0)
}

/// Install every crash-path restore hook that does not depend on a UI toolkit (panic hook, console Ctrl+C / close).
pub fn install_crash_guards() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        exit_log(&format!("panic on thread {}: {info}", thread.name().unwrap_or("?")));
        taskbar::restore();
        previous(info);
    }));
    unsafe {
        if let Err(err) = SetConsoleCtrlHandler(Some(console_ctrl_handler), true) {
            eprintln!("[lucent] SetConsoleCtrlHandler failed: {err}");
        }
    }
}

static EXIT_WATCHDOG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const EXIT_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

/// Called once the taskbar has been restored for exit: if WebView2 / COM / GPU teardown stalls, end the
/// process after `EXIT_GRACE` instead of lingering (a lingering lucent holds the single-instance
/// mutex and blocks the next launch). Safe because restoration already happened.
pub fn arm_exit_watchdog() {
    use std::sync::atomic::Ordering;
    if EXIT_WATCHDOG.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new().name("lucent-exit-watchdog".into()).spawn(|| {
        std::thread::sleep(EXIT_GRACE);
        taskbar::restore();
        unsafe {
            let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), 0);
        }
    });
}
