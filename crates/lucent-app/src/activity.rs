//! Single, transient activity at the top of the primary display.
//! Deduplicate observations before delivery, including when a game suppresses UI.
use crate::toast::Toast;
use crate::ui::paint::Align;
use crate::widgets::Act;
use crate::widgets::{
    data::{flag, num, text},
    ui::{Ui, glyph},
};
use lucent_core::{
    events::Sink, i18n::Lang, storage::settings::Settings, win32::media_smtc::MediaCommand,
};
use serde_json::Value;

pub const ID: &str = "shell-activity";
pub fn permitted(topic: &str, s: &Settings) -> bool {
    topic != "media:state" || s.automations.track_toast
}

pub fn enabled(s: &Settings) -> bool {
    crate::widgets::opt(s, ID, "enabled") != Some("off")
}

#[derive(Default)]
pub struct Events {
    volume: Option<(String, u32, bool)>,
    mic: Option<bool>,
    media: Option<(String, String, bool)>,
    low: Option<Vec<String>>,
}

impl Events {
    pub fn update(&mut self, topic: &str, v: &Value, lang: Lang) -> Option<Toast> {
        let tr = |en, ru| if lang == Lang::Ru { ru } else { en };
        let item = |kind: &str, title: &str, sub: Option<String>, ms: u64| {
            Toast::new(ID, kind, title, sub).lasting(ms)
        };
        match topic {
            "audio:state" | "audio:limit" if flag(v, "available") => {
                let name = text(v, "deviceName");
                let new = (
                    text(v, "deviceId").to_string(),
                    num(v, "volume")? as u32,
                    flag(v, "muted"),
                );
                let prev = self.volume.replace(new.clone())?;
                if prev.0 != new.0 && !name.is_empty() {
                    return Some(item(
                        "output",
                        name,
                        Some(tr("Audio output", "Вывод звука").into()),
                        2900,
                    ));
                }
                (prev != new || topic == "audio:limit").then(|| {
                    item(
                        "level",
                        if new.2 {
                            tr("Muted", "Без звука")
                        } else {
                            tr("Volume", "Громкость")
                        },
                        Some(format!("{}%", new.1)),
                        1550,
                    )
                })
            }
            "mic:switch" => {
                let off = v.as_bool()?;
                (self.mic.replace(off)? != off).then(|| {
                    item(
                        "microphone",
                        if off {
                            tr("Microphone off", "Микрофон выключен")
                        } else {
                            tr("Microphone on", "Микрофон включён")
                        },
                        None,
                        2100,
                    )
                })
            }
            "media:state" => {
                let title = text(v, "title");
                let artist = text(v, "artist");
                let playing = text(v, "status") == "Playing" && !title.is_empty();
                let previous = self.media.replace((title.into(), artist.into(), playing))?;
                (playing && (!previous.2 || previous.0 != title || previous.1 != artist))
                    .then(|| item("playing", title, Some(artist.into()), 4700))
            }
            "batteries" => {
                let devices = v.as_array()?;
                let low: Vec<_> = devices
                    .iter()
                    .filter(|d| !flag(d, "charging") && num(d, "battery").is_some_and(|p| p <= 20.))
                    .map(|d| text(d, "name").to_string())
                    .collect();
                let prev = self.low.replace(low.clone())?;
                let name = low.into_iter().find(|n| !prev.contains(n))?;
                let pct = devices
                    .iter()
                    .find(|d| text(d, "name") == name)?
                    .get("battery")?
                    .as_u64()?;
                Some(item(
                    "battery",
                    &name,
                    Some(format!("{} · {}%", tr("Low battery", "Низкий заряд"), pct)),
                    4500,
                ))
            }
            "lighting:confirmed" => {
                let night = v.as_bool()?;
                Some(item(
                    if night { "moon" } else { "sun" },
                    "NightShift",
                    Some(
                        if night {
                            tr("Night mode", "Ночной режим")
                        } else {
                            tr("Day mode", "Дневной режим")
                        }
                        .to_string(),
                    ),
                    2400,
                ))
            }
            "download:finished" => Some(item(
                "download",
                tr("Download complete", "Загрузка завершена"),
                None,
                2400,
            )),
            _ => None,
        }
    }
}

pub fn paint(ui: &mut Ui, r: [f32; 4], spec: &Toast) -> bool {
    let [x, y, w, h] = r;
    let cy = y + h / 2.;
    let t = ui.cx.theme;
    let kind = spec.kind.as_deref().unwrap_or_default();
    let mut left = x + 53.;
    let mut right = x + w - 20.;
    let sub = spec.subtitle.as_deref().unwrap_or_default();
    if let Some(note) = &spec.notice {
        let icon = [x + 18., cy - 16., 32., 32.];
        if note.aumid.is_empty() || note.aumid.contains(['\\','/']) || !ui.loaded_icon(&format!(r"shell:AppsFolder\{}", note.aumid), icon) {
            ui.glyph(glyph::BELL, 20., x + 34., cy, t.text);
        }
        let x1 = x + 63.;
        let width = w - 111.;
        let app = if note.app.is_empty() { "Windows" } else { &note.app };
        let shift = if sub.is_empty() { 9. } else { 0. };
        let head=cy - 19. + shift;
        let level=spec.inline_volume.is_some();
        ui.label(app, 11., 550, x1, if level {width-128.} else {width}, head, Align::Start, t.muted);
        if level {
            let device=ui.cx.data.get("audio:state");
            let percent=num(device,"volume").unwrap_or(0.).clamp(0.,100.);
            let muted=flag(device,"muted");
            let end=x1+width;
            ui.glyph(crate::widgets::audio::speaker(percent,muted),13.,end-110.,head,t.text);
            ui.progress_ltr([end-96.,head-1.5,52.,3.],if muted {0.} else {percent as f32/100.},t.text);
            ui.label_ltr(&format!("{percent:.0}%"),11.,600,end-42.,42.,head,Align::End,t.text);
        }
        ui.label(&spec.title, 14., 650, x1, width, cy + shift, Align::Start, t.text);
        if !sub.is_empty() {
            ui.label(sub, 12.5, 450, x1, width, cy + 19., Align::Start, t.text);
        }
        if ui.icon_button([x+w-44.,cy-15.,30.,30.], '\u{E711}', 12., t.muted, None) {
            return true;
        }
        if ui.clicked([x,y,w-46.,h]) {
            lucent_core::win32::win_key::open_notification_center();
            return true;
        }
        return false;
    }
    if kind == "playing" {
        let media = ui.cx.data.get("media:state");
        let thumb = text(media, "thumbnail");
        let art = [x + 10., cy - 20., 40., 40.];
        if thumb.is_empty()
            || !ui.picture(
                &crate::widgets::media::hash_key("activity", thumb),
                thumb,
                art,
                true,
                12.,
            )
        {
            ui.music_note(art, t.accent);
        }
        left = x + 62.;
        right = x + w - 133.;
        let playing = text(media, "status") == "Playing";
        for (i, (icon, cmd)) in [
            (glyph::PREV, MediaCommand::Previous),
            (
                if playing { glyph::PAUSE } else { glyph::PLAY },
                MediaCommand::TogglePlayPause,
            ),
            (glyph::NEXT, MediaCommand::Next),
        ]
        .into_iter()
        .enumerate()
        {
            if ui.icon_button(
                [right + 6. + 38. * i as f32, cy - 18., 36., 36.],
                icon,
                if i == 1 { 17. } else { 14. },
                t.text,
                None,
            ) {
                ui.act(Act::Media(cmd));
            }
        }
        let wheel = ui.wheel(r);
        if wheel != 0. {
            ui.act(Act::VolumeStep(
                wheel.signum() as i32 * ui.cx.settings.volume_step.round() as i32,
            ));
        }
    } else {
        let audio = ui.cx.data.get("audio:state");
        let muted = flag(audio, "muted");
        let icon = match kind {
            "moon" => glyph::MOON,
            "sun" => glyph::SUN,
            "microphone" => glyph::MIC,
            "battery" => '\u{EBA0}',
            "output" => '\u{E7F6}',
            "download" => glyph::DOWNLOAD,
            "timer" => glyph::TIMER,
            "level" => crate::widgets::audio::speaker(num(audio, "volume").unwrap_or(0.), muted),
            _ => '\u{E916}',
        };
        let ink = if kind == "sun" {
            [1., 0.83, 0.46, 1.]
        } else {
            t.text
        };
        ui.glyph(icon, 20., x + 29., cy, ink);
        if kind == "level" {
            let level = num(audio, "volume").unwrap_or(0.) as f32 / 100.;
            ui.label(
                &spec.title,
                13.,
                550,
                left,
                w - 132.,
                cy - 8.,
                Align::Start,
                t.text,
            );
            ui.label_ltr(
                sub,
                12.,
                600,
                right - 48.,
                48.,
                cy - 8.,
                Align::End,
                t.muted,
            );
            ui.progress_ltr(
                [left, cy + 8., right - left, 5.],
                if muted { 0. } else { level },
                t.text,
            );
            return ui.clicked(r);
        }
    }
    ui.label(
        &spec.title,
        14.,
        600,
        left,
        right - left,
        cy - if sub.is_empty() { 0. } else { 9. },
        Align::Start,
        t.text,
    );
    if !sub.is_empty() {
        ui.label(
            sub,
            12.,
            400,
            left,
            right - left,
            cy + 10.,
            Align::Start,
            t.muted,
        );
    }
    ui.clicked([x, y, right - x, h])
}

/// NightLighting signals these only after its device checks have completed.
/// An absent receiver leaves the standalone notifier in charge.
pub fn listen(sink: Sink) {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForMultipleObjects};
    use windows::core::w;
    let _ = std::thread::Builder::new()
        .name("lighting-notices".into())
        .spawn(move || unsafe {
            let Ok(day) = CreateEventW(
                None,
                false,
                false,
                w!(r"Local\Lucent.NightShift.AppliedDay"),
            ) else {
                return;
            };
            let Ok(night) = CreateEventW(
                None,
                false,
                false,
                w!(r"Local\Lucent.NightShift.AppliedNight"),
            ) else {
                let _ = CloseHandle(day);
                return;
            };
            loop {
                let index = WaitForMultipleObjects(&[day, night], false, INFINITE)
                    .0
                    .wrapping_sub(WAIT_OBJECT_0.0);
                if index > 1 {
                    break;
                }
                sink.emit("lighting:confirmed", Value::Bool(index == 1));
            }
            let _ = CloseHandle(night);
            let _ = CloseHandle(day);
        });
}

fn completed(previous: &str, new: &str) -> bool {
    let previous = previous.to_ascii_lowercase();
    let new = new.to_ascii_lowercase();
    [".crdownload", ".part"].iter().any(|suffix| {
        previous.ends_with(suffix)
            && !new.ends_with(".crdownload")
            && !new.ends_with(".part")
            && !new.ends_with(".tmp")
    })
}

/// Watch only final renames in the known Downloads directory. No scans, file
/// contents, paths or filenames in the event stream.
pub fn watch_downloads(sink: Sink) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::*;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let _ = std::thread::Builder::new()
        .name("download-events".into())
        .spawn(move || unsafe {
            let Ok(dir) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) else {
                return;
            };
            let open = CreateFileW(
                dir,
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            );
            CoTaskMemFree(Some(dir.0.cast()));
            let Ok(handle) = open else { return };
            let mut buf = [0u32; 4096];
            let mut prev = String::new();
            loop {
                let mut used = 0;
                if ReadDirectoryChangesW(
                    handle,
                    buf.as_mut_ptr().cast(),
                    std::mem::size_of_val(&buf) as u32,
                    false,
                    FILE_NOTIFY_CHANGE_FILE_NAME,
                    Some(&mut used),
                    None,
                    None,
                )
                .is_err()
                {
                    break;
                }
                if used == 0 {
                    prev.clear();
                    continue;
                }
                let mut at = 0;
                while at + 12 <= used as usize {
                    let b = &buf[at / 4..];
                    let len = b[2] as usize;
                    if at + 12 + len > used as usize || len % 2 != 0 {
                        break;
                    }
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(
                        b.as_ptr().add(3).cast::<u16>(),
                        len / 2,
                    ));
                    if b[1] == FILE_ACTION_RENAMED_NEW_NAME.0 && completed(&prev, &name) {
                        sink.emit("download:finished", Value::Null);
                    }
                    if b[1] == FILE_ACTION_RENAMED_OLD_NAME.0 {
                        prev = name;
                    } else {
                        prev.clear();
                    }
                    if b[0] < 12 || b[0] % 4 != 0 {
                        break;
                    }
                    at += b[0] as usize;
                }
            }
            let _ = CloseHandle(handle);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn music_respects_existing_preference() {
        let mut settings = Settings::default();
        assert!(!permitted("media:state", &settings));
        assert!(permitted("lighting:confirmed", &settings));
        settings.automations.track_toast = true;
        assert!(permitted("media:state", &settings));
    }
    #[test]
    fn session_mute_does_not_change_the_endpoint_switch() {
        let mut events = Events::default();
        for (topic, v) in [
            ("mic:switch", json!(false)),
            ("mic", json!({"available":true,"muted":true})),
            ("mic:switch", json!(false)),
        ] {
            assert!(events.update(topic, &v, Lang::Ru).is_none());
        }
    }
    #[test]
    fn a_key_at_the_volume_limit_still_gets_one_island() {
        let mut events=Events::default();
        let v=json!({"available":true,"volume":100,"muted":false});
        assert!(events.update("audio:state",&v,Lang::Ru).is_none());
        let card=events.update("audio:limit",&v,Lang::Ru).unwrap();
        assert_eq!(card.id,ID);
        assert_eq!(card.subtitle.as_deref(),Some("100%"));
        assert!(events.update("audio:state",&v,Lang::Ru).is_none());
    }
    #[test]
    fn changes_only() {
        let mut events = Events::default();
        for (topic, v, changed) in [
            ("mic:switch", json!(false), json!(true)),
            (
                "audio:state",
                json!({"available":true,"volume":40}),
                json!({"available":true,"volume":41}),
            ),
            (
                "media:state",
                json!({}),
                json!({"title":"Test","status":"Playing"}),
            ),
            (
                "batteries",
                json!([{"name":"Mouse","battery":21}]),
                json!([{"name":"Mouse","battery":20}]),
            ),
        ] {
            assert!(events.update(topic, &v, Lang::Ru).is_none());
            assert!(events.update(topic, &changed, Lang::Ru).is_some());
            assert!(events.update(topic, &changed, Lang::Ru).is_none());
        }
    }
    #[test]
    fn download_requires_a_final_rename() {
        assert!(!completed("a.part", "a.tmp"));
        assert!(!completed("b.png", "a.png"));
        assert!(completed("foo.zip.crdownload", "foo.zip"));
    }
}
