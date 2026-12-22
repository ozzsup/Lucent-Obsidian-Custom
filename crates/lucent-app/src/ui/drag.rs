//! Drag an app icon sideways to a new slot, as in PinnedRunningApps.tsx: the drag starts after 6 px of mostly
//! horizontal motion, the dragged icon follows the pointer, its neighbours make room one slot over, and the drop
//! writes the new order to `appOrder` (`orderApps` / `moveId` in src/lib/dockApps.ts).

use lucent_core::win32::apps_enum::{AppEntry, exe_matches};

pub const START_PX: f32 = 6.0;

/// A press becomes a drag once it moved this way.
pub fn starts(dx: f32, dy: f32) -> bool {
    dx.abs() > START_PX && dx.abs() > dy.abs() * 1.2
}

/// Where the dragged icon lands: the number of other slots whose centre lies before its centre in reading order.
/// `centers`: resting centres by app index (layout order).
pub fn target(centers: &[f32], from: usize, center: f32, rtl: bool) -> usize {
    centers.iter().enumerate().filter(|&(i, &c)| i != from && if rtl { c > center } else { c < center }).count()
}

/// Offset of app `i` while `from` is dragged over `to`: the ones in between move one `step` toward `from`.
pub fn sibling_offset(i: usize, from: usize, to: usize, step: f32, rtl: bool) -> f32 {
    let shift = if rtl { -step } else { step };
    if from < to && i > from && i <= to {
        -shift
    } else if from > to && i >= to && i < from {
        shift
    } else {
        0.0
    }
}

/// The ids after moving `from` to `to` (indices in `ids`).
pub fn move_id(ids: &[String], from: usize, to: usize) -> Vec<String> {
    let mut next = ids.to_vec();
    if from < next.len() {
        let moved = next.remove(from);
        next.insert(to.min(next.len()), moved);
    }
    next
}

/// The apps in their saved order. An id changes when its app is pinned, or when its pin moves to the app's launcher
/// (`app-1.0.9\Discord.exe` -> `Discord.exe`): its program then finds the place.
pub fn order_apps(apps: Vec<AppEntry>, order: &[String], max: usize) -> Vec<AppEntry> {
    let place = |a: &AppEntry| {
        let by_exe = |exe: &String| order.iter().position(|o| exe_matches(o, exe));
        order.iter().position(|o| *o == a.id).or_else(|| a.exe_path.as_ref().filter(|_| !a.id.to_ascii_lowercase().starts_with("shell:")).and_then(by_exe))
    };
    let mut sorted = order_by(apps, place, 0);
    sorted.sort_by_key(|a| !is_persistent(a));
    if max > 0 { sorted.truncate(max); }
    sorted
}

// A tray shortcut is a persistent pin too, although it has no launch path.
pub fn is_persistent(a: &AppEntry) -> bool {
    a.pinned_path.is_some() || a.id.starts_with("tray-item:")
}

#[test]
fn pinned_apps_precede_running_even_after_saved_drag_order() {
    let app = |id: &str, pinned: bool| AppEntry {
        id:id.into(), name:id.into(), exe_path:None, icon_key:id.into(), pinned_path:pinned.then(|| id.into()),
        launch_path:None, windows:vec![], is_active:false
    };
    let list=order_apps(vec![app("run",false),app("steam",true),app("tray-item:clock",false)],&["run".into(),"steam".into()],2);
    assert_eq!([list[0].id.as_str(),list[1].id.as_str()],["steam","tray-item:clock"]);
}

/// `items` sorted by their `place`, those without one after in their own order; `max` > 0 keeps the first ones.
fn order_by<T>(items: Vec<T>, place: impl Fn(&T) -> Option<usize>, max: usize) -> Vec<T> {
    let mut ranked: Vec<((bool, usize), T)> = items.into_iter().enumerate().map(|(i, t)| (place(&t).map_or((true, i), |p| (false, p)), t)).collect();
    ranked.sort_by_key(|(r, _)| *r);
    let mut out: Vec<T> = ranked.into_iter().map(|(_, t)| t).collect();
    if max > 0 {
        out.truncate(max);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_needs_a_sideways_move() {
        assert!(!starts(6.0, 0.0));
        assert!(starts(7.0, 0.0));
        assert!(!starts(7.0, 6.0), "mostly vertical");
    }

    #[test]
    fn dropping_past_two_neighbours_moves_the_icon_two_slots() {
        let centers = [21.0, 65.0, 109.0, 153.0];
        // App 0 dragged to just past app 2's centre.
        let to = target(&centers, 0, 112.0, false);
        assert_eq!(to, 2);
        assert_eq!((0..4).map(|i| sibling_offset(i, 0, to, 44.0, false)).collect::<Vec<_>>(), [0.0, -44.0, -44.0, 0.0]);
        let ids: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        assert_eq!(move_id(&ids, 0, to), ["b", "c", "a", "d"]);
        // Right to left: centres are mirrored, the count runs from the right.
        let mirrored = [153.0, 109.0, 65.0, 21.0];
        assert_eq!(target(&mirrored, 0, 62.0, true), 2);
        assert_eq!(sibling_offset(1, 0, 2, 44.0, true), 44.0);
    }

    #[test]
    fn saved_order_first_then_the_rest() {
        let order = ["c".to_string(), "a".to_string()];
        let place = |s: &&str| order.iter().position(|o| o == s);
        let got = order_by(vec!["a", "b", "c", "d"], place, 0);
        assert_eq!(got, ["c", "a", "b", "d"]);
        assert_eq!(order_by(vec!["a", "b", "c"], place, 2), ["c", "a"]);
    }

    #[test]
    fn an_app_keeps_its_place_when_its_id_changes() {
        let app = |id: &str, exe: &str| AppEntry { id: id.into(), name: id.into(), exe_path: Some(exe.into()), icon_key: id.into(), pinned_path: None, launch_path: None, windows: vec![], is_active: false };
        let order = [r"C:\D\app-1.0.9\Discord.exe", r"c:\p\paint.exe", r"c:\b\browser.exe", "z.lnk"].map(String::from);
        // Discord's pin moved to its launcher, Paint was pinned through its shortcut; a web app is not its browser.
        let apps = vec![app(r"C:\Start\Paint.lnk", r"C:\P\Paint.exe"), app(r"shell:AppsFolder\Web", r"C:\B\browser.exe"), app("z.lnk", r"C:\z.exe"), app(r"C:\D\Discord.exe", r"C:\D\Discord.exe")];
        let got: Vec<String> = order_apps(apps, &order, 0).into_iter().map(|a| a.id).collect();
        assert_eq!(got, [r"C:\D\Discord.exe", r"C:\Start\Paint.lnk", "z.lnk", r"shell:AppsFolder\Web"]);
    }
}
