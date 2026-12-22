//! File shelf (« Étagère »): paths held in `kv.file_shelf`. The entries are the real files, where they are: adding or
//! taking one off the shelf touches nothing. A dropped text becomes a real `.txt` file in `Documents\Lucent Custom`.
//! Only `rename` and `recycle` change a file, when the user asks.

use crate::storage::db::Db;
use crate::win32::file_drag::{self, Dropped};
use crate::win32::{app_search, apps_enum, clipboard, recent};

const KEY: &str = "file_shelf";
const MAX: usize = 64;

#[derive(serde::Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShelfItem {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

fn paths(db: &Db) -> Vec<String> {
    db.kv_get(KEY).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}

/// The shelf as shown: entries whose file is gone are left out (kept in the list, they come back with the drive).
pub fn list(db: &Db) -> Vec<ShelfItem> {
    paths(db)
        .into_iter()
        .filter_map(|path| {
            let p = std::path::Path::new(&path);
            let meta = std::fs::metadata(p).ok()?;
            Some(ShelfItem { name: p.file_name().and_then(|n| n.to_str()).unwrap_or(&path).to_string(), is_dir: meta.is_dir(), path })
        })
        .collect()
}

fn save(db: &Db, all: &[String]) -> Result<Vec<ShelfItem>, String> {
    db.kv_set(KEY, &serde_json::to_string(all).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(list(db))
}

/// `added` put first (newest first), duplicates (any case) dropped, at most `MAX` kept.
fn merged(mut all: Vec<String>, added: Vec<String>) -> Vec<String> {
    for p in added.into_iter().take(MAX) {
        all.retain(|x| !x.eq_ignore_ascii_case(&p));
        all.insert(0, p);
    }
    all.truncate(MAX);
    all
}

/// Files dropped on the shelf tile: existing local paths only.
pub fn add(db: &Db, added: Vec<String>) -> Result<Vec<ShelfItem>, String> {
    let ok: Vec<String> = added.into_iter().filter(|p| app_search::is_local_path(p) && std::path::Path::new(p).exists()).collect();
    save(db, &merged(paths(db), ok))
}

/// Where dropped texts are kept: `Documents\Lucent Custom` (the real Documents folder, OneDrive's too).
fn texts_dir() -> Option<std::path::PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Documents, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None).ok()?;
        let dir = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        dir.map(|d| std::path::Path::new(&d).join("Lucent Custom"))
    }
}

/// A file name from the text's first line with words.
fn title(text: &str) -> String {
    let line = text.lines().find(|l| l.chars().any(char::is_alphanumeric)).unwrap_or("");
    let safe: String = line.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect();
    let mut out = String::new();
    for w in safe.split_whitespace() {
        if !out.is_empty() && out.chars().count() + w.chars().count() > 40 {
            break;
        }
        out.extend(w.chars().take(40));
        out.push(' ');
    }
    let out = out.trim_end_matches(['.', ' ']);
    // Words Windows keeps for devices (« con », « nul »…) are no file names.
    let device = matches!(out.to_lowercase().as_str(), "con" | "prn" | "aux" | "nul") || (out.len() == 4 && ["com", "lpt"].iter().any(|d| out.to_lowercase().starts_with(d)));
    if out.is_empty() || device { "Texte".into() } else { out.into() }
}

fn add_text(db: &Db, dir: &std::path::Path, text: &str) -> Result<Vec<ShelfItem>, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = title(text);
    for n in 1..1000 {
        let path = dir.join(if n == 1 { format!("{name}.txt") } else { format!("{name} ({n}).txt") });
        // Never over an existing file.
        match std::fs::File::create_new(&path) {
            Ok(mut f) => {
                f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
                return add(db, vec![path.to_string_lossy().into_owned()]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("too many texts with this name".into())
}

/// Files or a text dropped on the shelf.
pub fn take(db: &Db, what: Dropped) -> Result<Vec<ShelfItem>, String> {
    match what {
        Dropped::Files(paths) => add(db, paths),
        Dropped::Text(t) => add_text(db, &texts_dir().ok_or("no Documents folder")?, &t),
    }
}

/// « Coller »: what the clipboard holds. Blocking, on a thread of its own.
pub fn paste(db: &Db) -> Result<Vec<ShelfItem>, String> {
    take(db, file_drag::clipboard().ok_or("no file or text on the clipboard")?)
}

/// The text of a file the shelf made from one: it leaves as text too, not only as a file.
fn own_text(path: &str) -> Option<String> {
    let p = std::path::Path::new(path);
    let ours = p.parent() == texts_dir().as_deref() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    (ours && std::fs::metadata(p).ok()?.len() < 4 << 20).then(|| std::fs::read_to_string(p).ok())?
}

/// `path` = None clears the shelf.
pub fn remove(db: &Db, path: Option<&str>) -> Result<Vec<ShelfItem>, String> {
    let mut all = paths(db);
    match path {
        Some(p) => all.retain(|x| !x.eq_ignore_ascii_case(p)),
        None => all.clear(),
    }
    save(db, &all)
}

/// Folder -> Explorer; a program or a shortcut the user put there -> started (its open window comes forward); scripts
/// and installers -> revealed, never run; other files -> default app. Only a path on the shelf is opened. Blocking.
pub fn open(db: &Db, path: &str) -> Result<(), String> {
    if !paths(db).iter().any(|x| x.eq_ignore_ascii_case(path)) {
        return Err("this file is no longer on the shelf".into());
    }
    let ext = std::path::Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if std::path::Path::new(path).is_dir() {
        apps_enum::shell_open("explorer.exe", Some(&format!("\"{path}\"")))
    } else if ext == "exe" || ext == "lnk" {
        apps_enum::launch(path)
    } else if recent::runs_code(path) {
        apps_enum::shell_open("explorer.exe", Some(&format!("/select,\"{path}\"")))
    } else {
        apps_enum::shell_open(path, None)
    }
}

fn on_shelf(all: &[String], path: &str) -> Result<usize, String> {
    all.iter().position(|x| x.eq_ignore_ascii_case(path)).ok_or_else(|| "this file is no longer on the shelf".into())
}

/// A name Windows accepts, with no way out of the folder. Windows drops trailing dots and spaces itself.
fn valid_name(name: &str) -> Option<&str> {
    let n = name.trim().trim_end_matches(['.', ' ']);
    let bad = |c: char| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
    (!n.is_empty() && !n.contains(bad)).then_some(n)
}

/// Renames the real file in its folder; never over another one.
pub fn rename(db: &Db, path: &str, name: &str) -> Result<Vec<ShelfItem>, String> {
    let mut all = paths(db);
    let i = on_shelf(&all, path)?;
    let name = valid_name(name).ok_or("this name is not allowed")?;
    let from = std::path::Path::new(path);
    let to = from.with_file_name(name);
    let to_s = to.to_string_lossy().into_owned();
    // The same name in another case is the file itself.
    if to.exists() && !to_s.to_lowercase().eq(&path.to_lowercase()) {
        return Err(format!("« {name} » already exists in this folder"));
    }
    std::fs::rename(from, &to).map_err(|e| e.to_string())?;
    all[i] = to_s;
    save(db, &all)
}

/// Sends the real file to the Recycle Bin (Windows asks first if that drive has none), then off the shelf. Blocking.
pub fn recycle(db: &Db, path: &str) -> Result<Vec<ShelfItem>, String> {
    on_shelf(&paths(db), path)?;
    recycle_file(path)?;
    remove(db, Some(path))
}

fn recycle_file(path: &str) -> Result<(), String> {
    use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW};
    // A list of paths, ended by an empty one.
    let from: Vec<u16> = path.encode_utf16().chain([0, 0]).collect();
    let flags = FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_WANTNUKEWARNING.0;
    let mut op = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: windows::core::PCWSTR(from.as_ptr()), fFlags: flags as u16, ..Default::default() };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 || op.fAnyOperationsAborted.as_bool() || std::path::Path::new(path).exists() {
        return Err(format!("the file was not deleted ({r:#x})"));
    }
    Ok(())
}

/// Drags the real file out; the drop copies it. Blocking until the button is let go (`file_drag::copy_out`).
pub fn drag_out(db: &Db, path: &str, ui_thread: u32) -> Result<bool, String> {
    on_shelf(&paths(db), path)?;
    file_drag::copy_out(path, own_text(path).as_deref(), ui_thread)
}

/// Puts shelf files on the clipboard as files (paste them in Explorer or any app). None = the whole shelf.
pub fn copy(db: &Db, path: Option<&str>) -> Result<(), String> {
    let all: Vec<String> = list(db).into_iter().map(|i| i.path).filter(|p| path.is_none_or(|x| x.eq_ignore_ascii_case(p))).collect();
    if all.is_empty() {
        return Err("nothing to copy".into());
    }
    match path.and_then(|_| own_text(&all[0])) {
        Some(t) => clipboard::copy_file_and_text(&all[0], &t),
        None => clipboard::copy_files(&all),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_stays_in_the_folder_and_never_overwrites() {
        assert_eq!(valid_name(" a b.txt. "), Some("a b.txt"));
        for bad in ["", "..", "..\\x", "a/b", "c:x", "a?"] {
            assert_eq!(valid_name(bad), None, "{bad}");
        }
        let dir = std::env::temp_dir().join(format!("lucent-shelf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = |n: &str| dir.join(n).to_string_lossy().into_owned();
        for n in ["one.txt", "two.txt"] {
            std::fs::write(p(n), n).unwrap();
        }
        let db = Db::open_file(&dir.join("t.db")).unwrap();
        add(&db, vec![p("one.txt")]).unwrap();
        assert!(rename(&db, &p("one.txt"), "two.txt").is_err());
        assert!(rename(&db, &p("two.txt"), "x.txt").is_err(), "not on the shelf");
        assert_eq!(std::fs::read_to_string(p("two.txt")).unwrap(), "two.txt");
        assert_eq!(rename(&db, &p("one.txt"), "Été.txt").unwrap()[0].path, p("Été.txt"));
        assert_eq!(rename(&db, &p("Été.txt"), "été.TXT").unwrap()[0].name, "été.TXT");
        // Texts: named after their first words, never over each other.
        let texts = dir.join("texts");
        assert_eq!(add_text(&db, &texts, "\n  Liste: pain / lait ?\nœufs").unwrap()[0].name, "Liste pain lait.txt");
        let second = add_text(&db, &texts, "Liste: pain / lait ?").unwrap()[0].clone();
        assert_eq!(second.name, "Liste pain lait (2).txt");
        assert_eq!(std::fs::read_to_string(&second.path).unwrap(), "Liste: pain / lait ?");
        assert_eq!((title("con"), title("..."), title(&"a".repeat(90)).len()), ("Texte".into(), "Texte".into(), 40));
        remove(&db, Some(&second.path)).unwrap();
        remove(&db, Some(&texts.join("Liste pain lait.txt").to_string_lossy())).unwrap();
        assert!(recycle(&db, &p("été.TXT")).unwrap().is_empty());
        assert!(!dir.join("été.TXT").exists());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_paths_go_first_without_duplicates() {
        let all = merged(vec!["C:\\a".into(), "C:\\b".into()], vec!["c:\\B".into(), "C:\\c".into()]);
        assert_eq!(all, ["C:\\c", "c:\\B", "C:\\a"]);
        let many: Vec<String> = (0..100).map(|i| format!("C:\\{i}")).collect();
        assert_eq!(merged(Vec::new(), many).len(), MAX);
    }
}
