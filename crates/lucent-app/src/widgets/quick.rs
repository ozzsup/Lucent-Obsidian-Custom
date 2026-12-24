//! Alt+Space actions. Only explicit commands selected by the user reach the runner.
//! A single countdown belongs to the process, so changing monitors never duplicates it.
use super::{Act, say::Say};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static DEADLINE: Mutex<Option<Instant>> = Mutex::new(None);

pub(crate) fn remaining() -> Option<u64> {
    let end = (*DEADLINE.lock().ok()?)?;
    Some(
        end.saturating_duration_since(Instant::now())
            .as_secs_f64()
            .ceil() as u64,
    )
}

pub(crate) fn set(seconds: u32) {
    if let Ok(mut timer) = DEADLINE.lock() {
        *timer = (seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds.into()));
    }
}

pub(crate) fn deadline() -> Option<Instant> {
    *DEADLINE.lock().ok()?
}

pub(crate) fn clock(s: u64) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

fn seconds(value: &str) -> Option<u32> {
    let value = value.trim();
    let digits = value.bytes().take_while(u8::is_ascii_digit).count();
    let n: u32 = value[..digits].parse().ok()?;
    let unit = match value[digits..].trim() {
        "s" | "sec" | "seconds" | "second" | "с" | "сек" | "секунда" | "секунду" | "секунды"
        | "секунд" => 1,
        "" | "m" | "min" | "minute" | "minutes" | "м" | "мин" | "минута" | "минуту" | "минуты"
        | "минут" => 60,
        "h" | "hour" | "hours" | "ч" | "час" | "часа" | "часов" => 3600,
        _ => return None,
    };
    let s = n.checked_mul(unit)?;
    (1..=86400).contains(&s).then_some(s)
}

pub(super) fn command(q: &str, ru: bool) -> Option<Say> {
    let folded = q.trim().to_lowercase().replace('ё', "е");
    let tr = |a: &'static str, b: &'static str| if ru { a } else { b };
    let (title, act) = match folded.as_str() {
        "ночь"
        | "ночной режим"
        | "подсветка выкл"
        | "выключить подсветку"
        | "night"
        | "lights off" => (
            tr(
                "NightShift  ·  Выключить подсветку",
                "NightShift  ·  Lights off",
            )
            .into(),
            Act::QuickLight(true),
        ),
        "день"
        | "дневной режим"
        | "подсветка вкл"
        | "включить подсветку"
        | "day"
        | "lights on" => (
            tr(
                "NightShift  ·  Включить подсветку",
                "NightShift  ·  Lights on",
            )
            .into(),
            Act::QuickLight(false),
        ),
        "таймер стоп"
        | "отменить таймер"
        | "остановить таймер"
        | "timer stop"
        | "stop timer"
        | "cancel timer"
            if remaining().is_some() =>
        {
            (
                tr("Отменить таймер", "Cancel timer").into(),
                Act::QuickTimer(0),
            )
        }
        _ => {
            let time = folded
                .strip_prefix("таймер ")
                .or_else(|| folded.strip_prefix("timer "))?;
            let s = seconds(time.trim_start().strip_prefix("на ").unwrap_or(time))?;
            let label = if remaining().is_some() {
                tr("Заменить таймер", "Replace timer")
            } else {
                tr("Запустить таймер", "Start timer")
            };
            (
                format!("{label}  ·  {}", clock(s.into())),
                Act::QuickTimer(s),
            )
        }
    };
    Some(Say {
        title,
        act,
        confirm: false,
    })
}

/// Only used for app names. Never rewrite a command, file path, or a URL.
pub(super) fn alternate(q: &str) -> Option<String> {
    let q = q.trim().to_lowercase();
    if q.chars().count() < 2 || q.chars().count() > 64 {
        return None;
    }
    const EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.";
    const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбю";
    let (from, to) = if q.chars().any(|c| RU.contains(c)) {
        (RU, EN)
    } else {
        (EN, RU)
    };
    q.chars()
        .map(|c| {
            if c.is_ascii_digit() || c == ' ' {
                Some(c)
            } else {
                to.chars().nth(from.chars().position(|k| k == c)?)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_commands_are_explicit_and_bounded() {
        for (q, n) in [
            ("Таймер на 12 минут", 720),
            ("timer 2h", 7200),
            ("таймер 15с", 15),
            ("timer 24h", 86400),
        ] {
            assert_eq!(command(q, true).unwrap().act, Act::QuickTimer(n));
        }
        for q in [
            "timer 0",
            "timer 25h",
            "timer 9999999999h",
            "таймер",
            "дневной отчет",
            "night.txt",
            "night sky",
            "таймер 4 5",
        ] {
            assert!(command(q, true).is_none());
        }
        assert_eq!(command("ночь", true).unwrap().act, Act::QuickLight(true));
        assert_eq!(command("ДЕНЬ", true).unwrap().act, Act::QuickLight(false));
        assert_eq!(clock(3661), "1:01:01");
        assert_eq!(clock(59), "00:59");
    }
    #[test]
    fn quick_app_layout_does_not_change_paths() {
        assert_eq!(alternate("Ыеуфь").as_deref(), Some("steam"));
        assert_eq!(alternate(",kjryjn").as_deref(), Some("блокнот"));
        assert_eq!(alternate("D:\\Apps"), None);
    }
}
