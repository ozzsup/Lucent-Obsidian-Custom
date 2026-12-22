use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
use windows::core::w;

fn saved_night() -> Option<bool> {
    let mut buffer = [0u16; 8];
    let mut size = size_of_val(&buffer) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, w!(r"Software\NightLighting"), w!("Mode"), RRF_RT_REG_SZ,
            None, Some(buffer.as_mut_ptr().cast()), Some(&mut size),
        ).ok().ok()?;
    }
    match super::from_wide(&buffer).as_str() {
        "Night" => Some(true),
        "Day" => Some(false),
        _ => None,
    }
}

pub fn current_night() -> Option<bool> {
    let listener = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, w!(r"Local\NightLighting.Trigger")) }.ok()?;
    let _ = unsafe { CloseHandle(listener) };
    saved_night()
}

pub fn set_night(night: bool) -> Result<bool, String> {
    let name = if night { w!(r"Local\NightLighting.Night") } else { w!(r"Local\NightLighting.Day") };
    let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, name) }.map_err(|e| e.to_string())?;
    let sent = unsafe { SetEvent(event) };
    let _ = unsafe { CloseHandle(event) };
    sent.map_err(|e| e.to_string())?;

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if saved_night() == Some(night) {
            return Ok(night);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err("NightLighting did not confirm the requested mode".into())
}
