//! Control Center uses the dock's own focus, capture and monitor routing.
use super::audio::{self, Pending};
use super::data::{flag, list, num, text};
use super::system::{self, Lighting};
use super::ui::{GREEN, RED, Ui, glyph};
use super::{Act, Cx, DockWidget, Need, Span};
use crate::dock::{Button, Measure};
use crate::ui::paint::Align;
use crate::ui::theme::Size;
use lucent_core::i18n::Lang;
use lucent_core::win32::power::PowerAction;
use lucent_render::Quad;
use std::collections::HashMap;
use std::time::Instant;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    #[default]
    Home,
    Networks,
    Inbox,
    Inputs,
    Outputs,
    Mixer,
    Edit,
    Power,
    Confirm(usize),
    Reset,
}
const SECTIONS: [&str; 4] = ["radios", "sound", "display", "lighting"];
const HEIGHTS: [f32; 4] = [70., 79., 78., 66.];
const POWER: [(PowerAction, &str, &str); 3] = [
    (PowerAction::Sleep, "Sleep", "Сон"),
    (PowerAction::Restart, "Restart", "Перезагрузка"),
    (PowerAction::Shutdown, "Shut down", "Выключение"),
];

fn tr(cx: &Cx, en: &'static str, ru: &'static str) -> &'static str {
    if cx.lang == Lang::Ru { ru } else { en }
}

fn sections(order: Option<&str>) -> Vec<usize> {
    let mut ids = Vec::with_capacity(4);
    for id in order.unwrap_or_default().split(',').chain(SECTIONS) {
        if let Some(i) = SECTIONS.iter().position(|v| *v == id)
            && !ids.contains(&i)
        {
            ids.push(i);
        }
    }
    ids
}

fn enabled(cx: &Cx, i: usize) -> bool {
    !cx.opt("ccHidden")
        .unwrap_or_default()
        .split(',')
        .any(|v| v == SECTIONS[i])
}

fn section_key(ids: &[usize]) -> String {
    ids.iter()
        .map(|&i| SECTIONS[i])
        .collect::<Vec<_>>()
        .join(",")
}

fn surface(ui: &mut Ui, [x, y, w, h]: [f32; 4], radius: f32, active: bool) {
    let t = ui.t();
    let mut ink = if active { t.accent } else { t.text };
    ink[3] = if active { 0.33 } else { 0.077 };
    let mut edge = t.text;
    edge[3] = if active { 0.29 } else { 0.14 };
    ui.quad(Quad::new(x, y, w, h, ink).radius(radius).border(0.85, edge));
}

fn controls(ui: &mut Ui, x: f32, y: f32, s: f32) {
    let ink = ui.t().text;
    if !ui.loaded_mask(
        &crate::ui::icons::lucide_key("controls"),
        [x - s * 0.5, y - s * 0.5, s, s],
        ink,
    ) {
        ui.glyph('\u{E9E9}', s * 0.8, x, y, ink);
    }
}

fn wifi(cx: &Cx) -> Option<bool> {
    cx.data.sample()?.get("radios")?.get("wifi")?.as_bool()
}

#[derive(Default)]
pub(super) struct Center {
    page: Page,
    from_mixer: bool,
    enter: Option<(Instant, f32)>,
    display: usize,
    brightness: audio::Brightness,
    light: Lighting,
    volume: Option<Pending>,
    wheel: Option<Instant>,
    apps: HashMap<u32, Pending>,
}

impl Center {
    fn go(&mut self, page: Page, dir: f32) {
        self.page = page;
        self.enter = (!crate::motion::reduced()).then(|| (Instant::now(), dir));
    }

    fn connections(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let cx = ui.cx;
        let t = cx.theme;
        let mic = cx.data.get("mic");
        let net = cx.data.get("wifi");
        let b = (w - 10.) * 0.5;
        let on = wifi(cx);
        let ssid = net
            .as_array()
            .and_then(|a| a.iter().find(|it| flag(it, "connected")))
            .map(|it| text(it, "ssid"));
        for k in 0..2 {
            let input = k == 1;
            let state = if input {
                flag(mic, "available").then(|| !flag(mic, "muted"))
            } else {
                on
            };
            let l = x + (b + 10.) * k as f32;
            let rect = [l, y, b, 60.];
            surface(ui, rect, 16., false);
            let button = [l, y, b - 28., 60.];
            let hit = ui.row(button);
            if ui.icon_button(
                [l + b - 28., y + 6., 27., 48.],
                glyph::CHEVRON_RIGHT,
                11.,
                t.muted,
                None,
            ) || ui.clicked_with(rect, Button::Right)
                || (hit && state.is_none())
            {
                self.go(if input { Page::Inputs } else { Page::Networks }, 1.);
            } else if hit && let Some(v) = state {
                ui.act(if input {
                    Act::MicMute(v)
                } else {
                    Act::Radio("wifi", !v)
                });
            }
            ui.glyph(
                if input { glyph::MIC } else { glyph::WIFI },
                21.,
                l + 23.,
                y + 30.,
                match state {
                    Some(true) if !input => t.accent,
                    Some(true) => t.text,
                    Some(false) if input => RED,
                    _ => t.muted,
                },
            );
            ui.label(
                if input {
                    tr(cx, "Microphone", "Микрофон")
                } else {
                    "Wi-Fi"
                },
                13.5,
                600,
                l + 44.,
                b - 70.,
                y + 21.,
                Align::Start,
                t.text,
            );
            let status = match state {
                None => tr(cx, "Unavailable", "Недоступно"),
                Some(true) if input => tr(cx, "On", "Включён"),
                Some(true) => ssid.unwrap_or(tr(cx, "On", "Включён")),
                Some(false) => tr(cx, "Off", "Выключен"),
            };
            let dot = if input && state.is_some() {
                ui.quad(
                    Quad::new(
                        l + 44.,
                        y + 37.,
                        6.,
                        6.,
                        if state == Some(true) { GREEN } else { RED },
                    )
                    .radius(3.),
                );
                11.
            } else {
                0.
            };
            ui.label(
                status,
                11.8,
                400,
                l + 44. + dot,
                b - 69. - dot,
                y + 40.,
                Align::Start,
                t.muted,
            );
        }
    }

    fn master(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let cx = ui.cx;
        let t = cx.theme;
        let s = cx.data.get("audio:state");
        let level = audio::resolve(&mut self.volume, num(s, "volume"), 1.5).unwrap_or_default();
        let mute = flag(s, "muted");
        surface(ui, [x, y, w, 69.], 16., false);
        if ui.icon_button(
            [x + 6., y + 4., 33., 36.],
            audio::speaker(level, mute),
            18.,
            if mute { RED } else { t.text },
            None,
        ) && flag(s, "available")
        {
            ui.act(Act::Mute(!mute));
        }
        if ui.row([x + 40., y + 4., w - 100., 35.]) {
            self.from_mixer = self.page == Page::Mixer;
            self.go(Page::Outputs, 1.);
        }
        let name = text(s, "deviceName");
        ui.label(
            if name.is_empty() {
                cx.t("volume.output")
            } else {
                name
            },
            14.,
            500,
            x + 45.,
            w - 132.,
            y + 22.,
            Align::Start,
            t.text,
        );
        ui.glyph(glyph::CHEVRON_RIGHT, 11., x + w - 79., y + 22., t.muted);
        ui.label_ltr(
            &format!("{:.0}%", level),
            13.,
            600,
            x + w - 65.,
            50.,
            y + 22.,
            Align::End,
            t.text,
        );
        if let Some(v) = ui.slider(
            10,
            [x + 17., y + 47., w - 34., 7.],
            level as f32 / 100.,
            t.accent,
            false,
            cx.settings.volume_step as f32 / 100.,
        ) && flag(s, "available")
        {
            let v = (v * 100.).round() as u32;
            self.volume = Some(Pending {
                value: v as f64,
                at: Instant::now(),
            });
            ui.act(Act::Volume(v));
        }
    }

    fn display(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let cx = ui.cx;
        let t = cx.theme;
        let displays = self.brightness.displays(cx);
        self.display = self.display.min(displays.len().saturating_sub(1));
        ui.glyph('\u{E7F4}', 18., x + 23., y + 21., t.text);
        ui.label(
            tr(cx, "Brightness", "Яркость"),
            14.,
            500,
            x + 46.,
            96.,
            y + 21.,
            Align::Start,
            t.text,
        );
        if displays.is_empty() {
            if ui.row([x + 8., y + 34., w - 16., 30.]) {
                ui.act(Act::Open("ms-settings:display".into()));
            }
            ui.label(
                tr(cx, "Windows display settings", "Параметры экрана Windows"),
                12.,
                400,
                x + 17.,
                w - 34.,
                y + 49.,
                Align::Start,
                t.muted,
            );
            return;
        }
        let n = displays.len().min(4);
        let first = self.display.saturating_sub(n - 1);
        let start = x + w - 12. - n as f32 * 32.;
        if n > 1 {
            surface(
                ui,
                [start - 2., y + 7., 32. * n as f32 + 4., 28.],
                10.,
                false,
            );
            for j in 0..n {
                let i = first + j;
                let b = [start + j as f32 * 32., y + 9., 32., 24.];
                if ui.row(b) {
                    self.display = i;
                }
                if self.display == i {
                    surface(ui, b, 8., true);
                }
                ui.label(
                    &(i + 1).to_string(),
                    12.,
                    600,
                    b[0],
                    32.,
                    y + 21.,
                    Align::Center,
                    t.text,
                );
            }
            let d = ui.wheel([start, y, 32. * n as f32, 32.]);
            if d != 0. {
                self.display = (self.display as isize - d.signum() as isize)
                    .clamp(0, displays.len() as isize - 1) as usize;
            }
        }
        let (id, _, v) = &displays[self.display];
        ui.label_ltr(
            &format!("{v:.0}%"),
            12.,
            500,
            x + 138.,
            if n > 1 { start - x - 148. } else { w - 155. },
            y + 21.,
            Align::End,
            t.muted,
        );
        if let Some(p) = ui.slider(
            20 + self.display as u64,
            [x + 17., y + 49., w - 34., 7.],
            *v as f32 / 100.,
            t.accent,
            false,
            0.02,
        ) {
            self.brightness.set(ui, id, p as f64 * 100.);
        }
    }

    fn lighting(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let cx = ui.cx;
        let t = cx.theme;
        let night = self.light.poll(ui);
        surface(ui, [x, y, w, 54.], 16., false);
        ui.glyph(
            if night == Some(false) {
                glyph::SUN
            } else {
                glyph::MOON
            },
            19.,
            x + 23.,
            y + 27.,
            t.text,
        );
        ui.label(
            "NightShift",
            14.,
            500,
            x + 45.,
            w - 220.,
            y + 27.,
            Align::Start,
            t.text,
        );
        if night.is_none() {
            ui.label(
                tr(cx, "Unavailable", "Недоступно"),
                12.,
                400,
                x + w - 160.,
                144.,
                y + 27.,
                Align::End,
                t.muted,
            );
            return;
        }
        surface(ui, [x + w - 167., y + 11., 157., 32.], 16., false);
        for (i, (g, name)) in [
            (glyph::SUN, tr(cx, "Day", "День")),
            (glyph::MOON, tr(cx, "Night", "Ночь")),
        ]
        .iter()
        .enumerate()
        {
            let l = x + w - 165. + i as f32 * 77.;
            let b = [l, y + 13., 76., 28.];
            if ui.clicked(b) {
                self.light.request(ui, Some(i == 1));
            }
            if night == Some(i == 1) || ui.hovered(b) {
                surface(ui, b, 14., night == Some(i == 1));
            }
            ui.glyph(*g, 13., l + 17., y + 27., t.text);
            ui.label(name, 12., 600, l + 29., 43., y + 27., Align::Start, t.text);
        }
    }

    fn home(&mut self, ui: &mut Ui, x: f32, mut y: f32, w: f32) {
        let cx = ui.cx;
        let t = cx.theme;
        for i in sections(cx.opt("ccOrder")) {
            if !enabled(cx, i) {
                continue;
            }
            match i {
                0 => self.connections(ui, x, y, w),
                1 => self.master(ui, x, y, w),
                2 => self.display(ui, x, y, w),
                _ => self.lighting(ui, x, y, w),
            }
            y += HEIGHTS[i];
        }
        let bw = w / 3.;
        ui.hairline(x + 6., y, w - 12.);
        for (i, label) in [
            tr(cx, "Mixer", "Микшер"),
            tr(cx, "Lock", "Блокировка"),
            tr(cx, "Power", "Питание"),
        ]
        .iter()
        .enumerate()
        {
            let l = x + i as f32 * bw;
            if i > 0 {
                ui.quad(Quad::new(l, y + 15., 1., 33., t.border));
            }
            if ui.row([l + 2., y + 6., bw - 4., 55.]) {
                match i {
                    0 => self.go(Page::Mixer, 1.),
                    1 => {
                        ui.close_flyout = true;
                        ui.act(Act::Power(PowerAction::Lock));
                    }
                    _ => self.go(Page::Power, 1.),
                }
            }
            if i == 0 {
                controls(ui, l + bw * 0.5, y + 23., 21.);
            } else {
                ui.glyph(
                    if i == 1 { glyph::LOCK } else { glyph::POWER },
                    18.,
                    l + bw * 0.5,
                    y + 23.,
                    t.text,
                );
            }
            ui.label(label, 12., 500, l, bw, y + 46., Align::Center, t.text);
        }
    }

    fn edit(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let cx = ui.cx;
        let t = cx.theme;
        let ids = sections(cx.opt("ccOrder"));
        let names = [
            tr(cx, "Wi-Fi and microphone", "Wi-Fi и микрофон"),
            tr(cx, "Sound", "Звук"),
            tr(cx, "Brightness", "Яркость"),
            "NightShift",
        ];
        for (k, &i) in ids.iter().enumerate() {
            let cy = y + 27. + k as f32 * 60.;
            surface(ui, [x, cy - 26., w, 52.], 15., false);
            ui.label(
                names[i],
                13.5,
                500,
                x + 15.,
                w - 144.,
                cy,
                Align::Start,
                t.text,
            );
            if ui.glass_toggle(x + w - 55., cy, enabled(cx, i)) {
                let hidden: Vec<_> = (0..4).filter(|&j| enabled(cx, j) == (i == j)).collect();
                ui.act(Act::WidgetOption(
                    cx.instance.into(),
                    "ccHidden",
                    section_key(&hidden),
                ));
            }
            for (j, g) in [glyph::UP, glyph::DOWN].iter().enumerate() {
                let target = k as isize + j as isize * 2 - 1;
                if (0..4).contains(&target)
                    && ui.icon_button(
                        [x + w - 128. + j as f32 * 31., cy - 16., 30., 32.],
                        *g,
                        13.,
                        t.muted,
                        None,
                    )
                {
                    let mut order = ids.clone();
                    order.swap(k, target as usize);
                    ui.act(Act::WidgetOption(
                        cx.instance.into(),
                        "ccOrder",
                        section_key(&order),
                    ));
                }
            }
        }
        let cy = y + 268.;
        surface(ui, [x, cy - 26., w, 52.], 15., false);
        ui.label(
            tr(cx, "Dynamic Island", "Островок событий"),
            13.5,
            500,
            x + 15.,
            w - 90.,
            cy,
            Align::Start,
            t.text,
        );
        let on = crate::activity::enabled(cx.settings);
        if ui.glass_toggle(x + w - 55., cy, on) {
            ui.act(Act::WidgetOption(
                crate::activity::ID.into(),
                "enabled",
                if on { "off" } else { "on" }.into(),
            ));
        }
        let cy = y + 326.;
        surface(ui, [x, cy - 26., w, 52.], 15., false);
        ui.label(
            tr(cx, "Show track changes", "Показывать смену трека"),
            13.5,
            500,
            x + 15.,
            w - 90.,
            cy,
            Align::Start,
            t.text,
        );
        let tracks = cx.settings.automations.track_toast;
        if ui.glass_toggle(x + w - 55., cy, tracks) {
            ui.act(Act::TrackAlerts(!tracks));
        }
        let cy = y + 384.;
        surface(ui, [x, cy - 26., w, 52.], 15., false);
        ui.label(tr(cx, "Windows notifications", "Уведомления Windows"), 13.5, 500, x + 15., w - 90., cy, Align::Start, t.text);
        let windows = crate::notice::enabled();
        if ui.glass_toggle(x + w - 55., cy, windows) {
            ui.act(Act::WindowsAlerts(!windows));
        }
    }

    fn action(ui: &mut Ui, x: f32, y: f32, w: f32, label: &str) -> bool {
        surface(ui, [x, y, w, 42.], 13., false);
        let hit = ui.row([x, y, w, 42.]);
        ui.label(
            label,
            13.,
            500,
            x + 6.,
            w - 12.,
            y + 21.,
            Align::Center,
            ui.t().text,
        );
        hit
    }

    fn mixer(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let cx = ui.cx;
        self.master(ui, x, y, w);
        let apps = cx
            .data
            .get("mixer")
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        self.apps.retain(|_, v| v.at.elapsed().as_secs() < 2);
        if apps.is_empty() {
            ui.label(
                cx.t("volume.noApps"),
                13.,
                400,
                x,
                w,
                y + 166.,
                Align::Center,
                cx.theme.muted,
            );
        } else {
            audio::app_rows(
                ui,
                [x + 3., y + 80., w - 6., 218.],
                apps,
                &mut self.apps,
                37,
            );
        }
        if Self::action(
            ui,
            x,
            y + 308.,
            w * 0.65 - 4.,
            tr(cx, "Windows audio routing", "Выходы приложений"),
        ) {
            ui.act(Act::Open("ms-settings:apps-volume".into()));
            ui.close_flyout = true;
        }
        if !apps.is_empty()
            && Self::action(
                ui,
                x + w * 0.65 + 4.,
                y + 308.,
                w * 0.35 - 4.,
                tr(cx, "Reset", "Сбросить"),
            )
        {
            self.go(Page::Reset, 1.);
        }
    }

    fn devices(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32) {
        let cx = ui.cx;
        let t = cx.theme;
        let rows = list(
            cx.data.get("audio:state"),
            if self.page == Page::Inputs {
                "inputs"
            } else {
                "devices"
            },
        );
        if rows.is_empty() {
            ui.label(
                tr(cx, "No devices", "Нет устройств"),
                13.,
                400,
                x,
                w,
                y + 52.,
                Align::Center,
                t.muted,
            );
        }
        ui.scroll(42, [x, y, w, 290.], rows.len() as f32 * 48., |ui, off| {
            for (j, d) in rows.iter().enumerate() {
                let top = y + 48. * j as f32 - off;
                let active = flag(d, "isDefault");
                let b = [x, top, w, 44.];
                surface(ui, b, 13., active);
                if ui.row(b) {
                    if !active {
                        ui.act(Act::AudioDevice(text(d, "id").into()));
                    }
                    self.back();
                }
                ui.label(
                    text(d, "name"),
                    13.,
                    500,
                    x + 14.,
                    w - 56.,
                    top + 22.,
                    Align::Start,
                    t.text,
                );
                if active {
                    ui.glyph(glyph::CHECK, 15., x + w - 24., top + 22., t.text);
                }
            }
        });
        if Self::action(
            ui,
            x,
            y + 308.,
            w,
            tr(cx, "Sound settings", "Параметры звука"),
        ) {
            ui.act(Act::Open("ms-settings:sound".into()));
            ui.close_flyout = true;
        }
    }

    fn confirm(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32, action: Option<usize>) {
        let cx = ui.cx;
        let question = match action {
            Some(0) => tr(
                cx,
                "Put the computer to sleep?",
                "Перевести компьютер в сон?",
            ),
            Some(1) => tr(cx, "Restart the computer?", "Перезагрузить компьютер?"),
            Some(_) => tr(cx, "Shut down the computer?", "Выключить компьютер?"),
            None => tr(
                cx,
                "Set every app to 100%?",
                "Громкость всех приложений на 100%?",
            ),
        };
        ui.label(
            question,
            15.,
            600,
            x,
            w,
            y + 98.,
            Align::Center,
            cx.theme.text,
        );
        if Self::action(ui, x, y + 150., w, tr(cx, "Cancel", "Отмена")) {
            self.back();
        }
        if Self::action(
            ui,
            x,
            y + 210.,
            w,
            action
                .map(|i| tr(cx, POWER[i].1, POWER[i].2))
                .unwrap_or(tr(cx, "Reset", "Сбросить")),
        ) {
            if let Some(i) = action {
                ui.close_flyout = true;
                ui.act(Act::Power(POWER[i].0));
            } else {
                if let Some(apps) = cx.data.get("mixer").as_array() {
                    for a in apps {
                        if let Some(pid) = num(a, "pid") {
                            ui.act(Act::AppVolume(pid as u32, 100));
                        }
                    }
                }
                self.apps.clear();
                self.back();
            }
        }
    }
}

impl DockWidget for Center {
    fn width(&mut self, _: &Cx, _: &mut dyn Measure, _: Span, size: &Size) -> f32 {
        size.height - 2. * size.padding
    }
    fn tile(&mut self, ui: &mut Ui, r: [f32; 4], _: Span) {
        if ui.card(r, true) {
            ui.toggle_flyout = true;
        }
        let delta = ui.wheel(r);
        if delta != 0. {
            ui.act(Act::VolumeStep(audio::wheel_step(
                delta,
                &mut self.wheel,
                ui.cx.settings.volume_step,
            )));
        }
        controls(
            ui,
            r[0] + r[2] * 0.5,
            r[1] + r[3] * 0.5,
            (r[3] * 0.55).clamp(16., 24.),
        );
    }
    fn flyout_width(&self, _: &Cx) -> Option<f32> {
        Some(374.)
    }
    fn opened(&mut self, _: &mut Vec<Act>) {
        self.page = Page::Home;
        self.enter = None;
        self.from_mixer = false;
    }
    fn back(&mut self) -> bool {
        let parent = match self.page {
            Page::Home => return false,
            Page::Outputs if self.from_mixer => Page::Mixer,
            Page::Reset => Page::Mixer,
            Page::Confirm(_) => Page::Power,
            _ => Page::Home,
        };
        self.go(parent, -1.);
        true
    }
    fn needs(&self, open: bool) -> Vec<Need> {
        let mut v = vec![Need::Audio];
        if open {
            match self.page {
                Page::Home => v.extend([Need::Mic, Need::Brightness, Need::Telemetry, Need::Wifi]),
                Page::Networks => v.extend([Need::Telemetry, Need::Wifi]),
                Page::Inbox => v.push(Need::Notifications),
                _ => {}
            }
            if matches!(self.page, Page::Mixer | Page::Reset) {
                v.push(Need::Mixer);
            }
        }
        v
    }
    fn tick(&self, cx: &Cx, open: bool) -> Option<f32> {
        (open && self.page == Page::Home && enabled(cx, 3))
            .then(|| self.light.tick(cx, true).unwrap_or(1.))
    }
    fn flyout(&mut self, ui: &mut Ui, [x, y, w, h]: [f32; 4]) -> f32 {
        let cx = ui.cx;
        let t = cx.theme;
        let page = self.page;
        let home = page == Page::Home;
        let title = match page {
            Page::Home => tr(cx, "Control Center", "Центр управления"),
            Page::Networks => "Wi-Fi",
            Page::Inputs => tr(cx, "Microphone", "Микрофон"),
            Page::Outputs => tr(cx, "Audio output", "Вывод звука"),
            Page::Mixer => tr(cx, "Mixer", "Микшер"),
            Page::Edit => tr(cx, "Modules", "Модули"),
            Page::Inbox => tr(cx, "Notification Center", "Уведомления"),
            Page::Power | Page::Confirm(_) => tr(cx, "Power", "Питание"),
            Page::Reset => tr(cx, "Reset mixer", "Сброс микшера"),
        };
        if home {
            if ui.icon_button([x + w - 76., y, 36., 38.], glyph::BELL, 17., t.text, None) {
                self.go(Page::Inbox, 1.);
                ui.act(Act::Poke(Need::Notifications));
            }
            if ui.icon_button(
                [x + w - 38., y, 38., 38.],
                glyph::SETTINGS,
                19.,
                t.text,
                None,
            ) {
                self.go(Page::Edit, 1.);
            }
        } else if ui.icon_button([x, y, 36., 38.], glyph::CHEVRON_LEFT, 16., t.text, None) {
            self.back();
        }
        ui.label(
            title,
            18.,
            650,
            x + if home { 10. } else { 42. },
            w - 94.,
            y + 18.,
            Align::Start,
            t.text,
        );
        let mut dx = 0.;
        if let Some((at, d)) = self.enter {
            let remain = (1. - at.elapsed().as_secs_f32() / 0.18).max(0.);
            dx = d * 12. * remain.powi(3);
            ui.moving = remain > 0.;
            if !ui.moving {
                self.enter = None;
            } else if self.page == page {
                ui.alpha *= 1. - 0.65 * remain;
                ui.enabled &= remain < 0.7;
            }
        }
        let x = x + dx;
        let top = y + 46.;
        match page {
            Page::Home => self.home(ui, x, top, w),
            Page::Mixer => self.mixer(ui, x, top, w),
            Page::Edit => self.edit(ui, x, top, w),
            Page::Inbox => {
                super::notifications::inbox(ui, [x, top, w, 348.], true);
            }
            Page::Inputs | Page::Outputs => self.devices(ui, x, top, w),
            Page::Networks => {
                system::radio_list(ui, [x, top, w, h - 46.], top, 0, wifi(cx));
                if Self::action(
                    ui,
                    x,
                    top + 308.,
                    w,
                    tr(cx, "Network settings", "Параметры сети"),
                ) {
                    ui.act(Act::Open("ms-settings:network-wifi".into()));
                    ui.close_flyout = true;
                }
            }
            Page::Power => {
                for (i, (_, en, ru)) in POWER.iter().enumerate() {
                    if Self::action(ui, x, top + i as f32 * 54., w, tr(cx, en, ru)) {
                        self.go(Page::Confirm(i), 1.);
                    }
                }
            }
            Page::Confirm(i) => self.confirm(ui, x, top, w, Some(i)),
            Page::Reset => self.confirm(ui, x, top, w, None),
        }
        if self.page != page {
            ui.moving = true;
        }
        if home {
            110. + (0..4)
                .filter(|&i| enabled(cx, i))
                .map(|i| HEIGHTS[i])
                .sum::<f32>()
        } else {
            if page == Page::Edit {461.} else {403.}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::{
        Data,
        ui::{Input, pointer::with_data},
    };
    use serde_json::json;

    #[test]
    fn layout_is_total_and_stable() {
        let v = sections(Some("lighting,display,garbage,display,sound"));
        assert_eq!(v, vec![3, 2, 1, 0]);
        assert_eq!(sections(Some(&section_key(&v))), v);
        assert_eq!(sections(None), vec![0, 1, 2, 3]);
    }

    fn click(center: &mut Center, p: (f32, f32)) -> Vec<Act> {
        let mut data = Data::default();
        data.apply("audio:state",json!({"available":true,"volume":50,"deviceName":"Speakers","devices":[{"name":"Headphones","id":"phones"}]}));
        data.apply("mic", json!({"available":true,"muted":false}));
        data.apply(
            "brightness",
            json!([{"id":"a","percent":25},{"id":"b","percent":60}]),
        );
        let mut acts = vec![];
        let mut input = Input::default();
        center.enter = None;
        input.cursor = p;
        input.pointer_down(Button::Left, p);
        for up in [false, true] {
            if up {
                input.pointer_up(Button::Left, p);
            }
            with_data(&mut input, Lang::Ru, &data, &mut acts, |ui| {
                center.flyout(ui, [0., 0., 350., 580.]);
            });
        }
        acts
    }

    #[test]
    fn page_navigation_and_isolated_actions() {
        let mut c = Center::default();
        assert!(matches!(
            click(&mut c, (222., 74.)).as_slice(),
            [Act::MicMute(true)]
        ));
        click(&mut c, (314., 216.));
        assert_eq!(c.display, 1);
        assert!(
            click(&mut c, (175., 247.))
                .iter()
                .any(|a| matches!(a,Act::Brightness(id,50) if id=="b"))
        );
        assert!(click(&mut c, (49., 363.)).is_empty());
        assert_eq!(c.page, Page::Mixer);
        click(&mut c, (100., 66.));
        assert_eq!(c.page, Page::Outputs);
        assert!(matches!(click(&mut c,(85.,62.)).as_slice(),[Act::AudioDevice(d)] if d=="phones"));
        assert_eq!(c.page, Page::Mixer);
        assert!(c.back());
        assert!(!c.back());
    }

    #[test]
    fn shutdown_requires_a_second_action_and_can_be_cancelled() {
        let mut c = Center::default();
        assert!(click(&mut c, (292., 365.)).is_empty());
        assert_eq!(c.page, Page::Power);
        assert!(click(&mut c, (90., 168.)).is_empty());
        assert_eq!(c.page, Page::Confirm(2));
        assert!(click(&mut c, (85., 212.)).is_empty());
        assert_eq!(c.page, Page::Power);
        click(&mut c, (90., 168.));
        assert!(matches!(
            click(&mut c, (90., 274.)).as_slice(),
            [Act::Power(PowerAction::Shutdown)]
        ));
    }
}
