//! When the activity island is available, take just the three unmodified
//! volume keys. The normal Core Audio callback draws the island. Letting
//! the shell also handle a key would both step twice and show its own OSD.
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

const BASE: i32 = 0x5640;
const KEYS: [u16; 3] = [VK_VOLUME_DOWN.0, VK_VOLUME_UP.0, VK_VOLUME_MUTE.0];
pub(super) const TIMER: usize = 0x5654;
const TIMEOUT_MS: u32 = 4500;
thread_local! { static ACTIVE: Cell<bool> = const { Cell::new(false) }; }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    Down,
    Up,
    Mute,
}

fn decode(id: i32, data: LPARAM) -> Option<Key> {
    let index = usize::try_from(id.checked_sub(BASE)?).ok()?;
    let vk = *KEYS.get(index)?;
    if (data.0 >> 16) as u16 != vk || data.0 & 0x0f != 0 {
        return None;
    }
    Some([Key::Down, Key::Up, Key::Mute][index])
}

fn release(hwnd: HWND, count: usize) {
    for i in 0..count {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), BASE + i as i32);
        }
    }
}

/// Called only by the sentinel window. Both the UI and the Core Audio
/// worker must make progress to renew the lease. Windows also releases
/// all three registrations automatically when the process dies.
pub(super) fn renew(hwnd: HWND, enabled: bool) {
    if !enabled {
        if ACTIVE.replace(false) {
            release(hwnd, KEYS.len());
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER);
            }
        }
        return;
    }
    if !ACTIVE.get() {
        for (i, key) in KEYS.iter().enumerate() {
            let mods = if *key == VK_VOLUME_MUTE.0 {
                MOD_NOREPEAT
            } else {
                Default::default()
            };
            if unsafe { RegisterHotKey(Some(hwnd), BASE + i as i32, mods, u32::from(*key)) }
                .is_err()
            {
                release(hwnd, i);
                return;
            }
        }
        ACTIVE.set(true);
    }
    if unsafe { SetTimer(Some(hwnd), TIMER, TIMEOUT_MS, None) } == 0 {
        renew(hwnd, false);
    }
}

pub(super) fn handle(hwnd: HWND, id: i32, data: LPARAM) -> bool {
    if !ACTIVE.get() {
        return false;
    }
    let Some(key) = decode(id, data) else {
        return false;
    };
    if !super::audio::enqueue_key(key) {
        renew(hwnd, false);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_dedicated_unmodified_keys_are_routed() {
        for (i, k) in [Key::Down, Key::Up, Key::Mute].into_iter().enumerate() {
            let data = (KEYS[i] as isize) << 16;
            assert_eq!(decode(BASE + i as i32, LPARAM(data)), Some(k));
            assert_eq!(decode(BASE + i as i32, LPARAM(data | 2)), None);
            assert_eq!(decode(BASE + i as i32, LPARAM(0)), None);
        }
        for id in [i32::MIN, BASE - 1, BASE + 3, i32::MAX] {
            assert_eq!(decode(id, LPARAM((VK_VOLUME_UP.0 as isize) << 16)), None);
        }
    }
}
