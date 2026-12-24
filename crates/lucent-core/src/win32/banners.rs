//! Per-sender presentation lease. Never change Enabled, sounds, DND, or history.
//! A write-ahead DWORD lives alongside ShowBanner, so even a hard kill leaves
//! enough information to undo just our changes. No notification text is stored.
use std::collections::{HashMap, HashSet};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

const ROOT: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings");
const MARK: PCWSTR = w!("LucentObsidian.BannerLease.v1");
const SHOW: PCWSTR = w!("ShowBanner");

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

impl Key {
    fn open(root: HKEY, name: PCWSTR, access: REG_SAM_FLAGS) -> Option<Self> {
        let mut h = HKEY::default();
        unsafe {
            RegOpenKeyExW(root, name, None, access, &mut h).ok().ok()?;
        }
        Some(Self(h))
    }

    // Unknown value types or unreadable flags are never treated as defaults.
    fn get(&self, name: PCWSTR) -> Result<Option<u32>, ()> {
        let mut val = 0u32;
        let mut size = 4;
        let rc = unsafe {
            RegGetValueW(
                self.0,
                PCWSTR::null(),
                name,
                RRF_RT_REG_DWORD,
                None,
                Some((&mut val as *mut u32).cast()),
                Some(&mut size),
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            Ok(None)
        } else if rc.is_ok() && size == 4 {
            Ok(Some(val))
        } else {
            Err(())
        }
    }
    fn put(&self, name: PCWSTR, val: Option<u32>) -> bool {
        unsafe {
            match val {
                Some(n) => {
                    RegSetValueExW(self.0, name, None, REG_DWORD, Some(&n.to_le_bytes())).is_ok()
                }
                None => {
                    let e = RegDeleteValueW(self.0, name);
                    e.is_ok() || e == ERROR_FILE_NOT_FOUND
                }
            }
        }
    }
    fn active(&self) -> bool {
        // Only a sender with a history. Muted and banner-only senders stay
        // native. AllowUrgentNotifications is a priority exception during DND,
        // when the supervisor releases all leases, not a per-toast flag.
        let mut time = 0u64;
        let mut size = 8;
        (unsafe {
            RegGetValueW(
                self.0,
                PCWSTR::null(),
                w!("LastNotificationAddedTime"),
                RRF_RT_REG_QWORD,
                None,
                Some((&mut time as *mut u64).cast()),
                Some(&mut size),
            )
            .is_ok()
        }) && time > 0
            && matches!(self.get(w!("Enabled")), Ok(None | Some(1)))
            && matches!(self.get(w!("ShowInActionCenter")), Ok(None | Some(1)))
    }
    fn restore(&self, tag: u32) -> bool {
        if self.get(MARK) != Ok(Some(tag)) {
            return false;
        }
        // Another writer may already have changed the setting. Respect it.
        match self.get(SHOW) {
            Err(()) => return false,
            Ok(Some(0)) if !self.put(SHOW, original(tag)) => return false,
            _ => {}
        }
        self.put(MARK, None)
    }
}

fn visit(mut each: impl FnMut(&str, &Key)) {
    let Some(root) = Key::open(HKEY_CURRENT_USER, ROOT, KEY_READ) else {
        return;
    };
    children(&root, "", 0, &mut each);
}

fn valid_sender(sender: &str) -> bool {
    !sender.contains('\0')
        && sender
            .split('\\')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

// A desktop AUMID can be a known-folder GUID followed by a relative path.
// Such a sender is stored as nested keys. Only use names enumerated from
// Settings, and use the exact same walk for startup, normal and crash recovery.
fn children(root: &Key, prefix: &str, depth: u8, each: &mut impl FnMut(&str, &Key)) {
    if depth >= 24 {
        return;
    }
    for i in 0..4096 {
        let mut name = [0u16; 512];
        let mut n = name.len() as u32;
        if unsafe {
            RegEnumKeyExW(
                root.0,
                i,
                Some(PWSTR(name.as_mut_ptr())),
                &mut n,
                None,
                None,
                None,
                None,
            )
        }
        .is_err()
        {
            break;
        }
        let Ok(segment) = String::from_utf16(&name[..n as usize]) else {
            continue;
        };
        if !valid_sender(&segment) {
            continue;
        }
        let sender = if prefix.is_empty() {
            segment
        } else {
            format!("{prefix}\\{segment}")
        };
        if let Some(key) = Key::open(
            root.0,
            PCWSTR(name.as_ptr()),
            KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_ENUMERATE_SUB_KEYS,
        ) {
            each(&sender, &key);
            children(&key, &sender, depth + 1, each);
        }
    }
}

fn marker(pid: u32, value: Option<u32>) -> Option<u32> {
    if pid == 0 || pid > u32::MAX / 2 || !matches!(value, None | Some(1)) {
        return None;
    }
    Some(pid * 2 + value.unwrap_or(0))
}
fn original(tag: u32) -> Option<u32> {
    (tag & 1 == 1).then_some(1)
}

fn dead(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                let dead = WaitForSingleObject(h, 0) == WAIT_OBJECT_0;
                let _ = CloseHandle(h);
                dead
            }
            Err(e) => e.code() == ERROR_INVALID_PARAMETER.to_hresult(),
        }
    }
}

/// The guardian may restore only its own dock's leases. At login, repair
/// interrupted leases from a dead process as well.
pub fn repair(owner: Option<u32>) {
    let mut count = 0;
    visit(|_, key| {
        if let Ok(Some(tag)) = key.get(MARK) {
            let pid = tag / 2;
            if pid != 0 && owner.map_or_else(|| dead(pid), |p| pid == p) && key.restore(tag) {
                count += 1;
            }
        }
    });
    if count != 0 {
        super::exit_log(&format!("island: restored {count} native banner settings"));
    }
}

#[derive(Default)]
pub struct Session {
    since: HashMap<String, i64>,
    overrides: HashSet<String>,
}

impl Session {
    pub fn len(&self) -> usize {
        self.since.len()
    }
    pub fn routed(&self, sender: &str, at: i64) -> bool {
        let name = sender.to_lowercase();
        if !self.since.get(&name).is_some_and(|&start| at >= start) || !valid_sender(sender) {
            return false;
        }
        let Some(root) = Key::open(HKEY_CURRENT_USER, ROOT, KEY_READ) else {
            return false;
        };
        let name = HSTRING::from(sender);
        let Some(k) = Key::open(root.0, PCWSTR(name.as_ptr()), KEY_READ) else {
            return false;
        };
        matches!(k.get(MARK), Ok(Some(tag)) if tag/2==std::process::id())
            && k.get(SHOW) == Ok(Some(0))
            && k.active()
    }
    pub fn refresh(&mut self) {
        let pid = std::process::id();
        let mut active = HashMap::new();
        visit(|name, k| {
            let name = name.to_lowercase();
            let Ok(tag) = k.get(MARK) else { return };
            let Ok(current) = k.get(SHOW) else { return };
            if let Some(tag) = tag {
                if tag / 2 != pid {
                    return;
                }
                if current != Some(0) || !k.active() {
                    k.restore(tag);
                    self.overrides.insert(name);
                    return;
                }
                active.insert(
                    name.clone(),
                    self.since.get(&name).copied().unwrap_or_else(now_ms),
                );
                return;
            }
            if self.overrides.contains(&name) || !k.active() {
                return;
            }
            let Some(tag) = marker(pid, current) else {
                return;
            };
            if !k.put(MARK, Some(tag)) {
                return;
            }
            if k.get(SHOW) != Ok(current) || !k.put(SHOW, Some(0)) {
                // We have not written ShowBanner. A concurrent change is the
                // user's own value, even if it is exactly the zero we intended.
                if k.get(MARK) == Ok(Some(tag)) {
                    k.put(MARK, None);
                }
                self.overrides.insert(name);
                return;
            }
            if k.get(SHOW) != Ok(Some(0)) {
                k.restore(tag);
                self.overrides.insert(name);
                return;
            }
            // Native alerts already posted by newly discovered senders stay native.
            active.insert(name, now_ms());
        });
        self.since = active;
    }
}
fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
impl Drop for Session {
    fn drop(&mut self) {
        repair(Some(std::process::id()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_names_are_scoped_to_the_sender_tree() {
        assert!(valid_sender(r"{KnownFolder}\Publisher\App\Client.exe"));
        assert!(valid_sender("Package_abc!App"));
        for id in ["", r"\outer", r"App\\Other", r"App\..\Other", "a\0b"] {
            assert!(!valid_sender(id));
        }
    }
    #[test]
    fn journal_preserves_absent_or_explicit_defaults_and_ignores_mutes() {
        for old in [None, Some(1)] {
            let tag = marker(237, old).unwrap();
            assert_eq!(tag / 2, 237);
            assert_eq!(original(tag), old);
        }
        for value in [Some(0), Some(2), Some(u32::MAX)] {
            assert_eq!(marker(237, value), None);
        }
        assert!(marker(0, None).is_none());
    }
}
