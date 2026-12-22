//! Profiles (« Travail », « Jeu », « Cours »…): whole dock setups saved under a name and switched in one click.
//! A profile is a copy of the stored pieces that make the dock: the settings, the widget layout, the dock pins, the
//! Start menu pins and its folders / order. Kept in `kv.profiles` as `{ "active": name, "list": [Profile] }`.
//! Switching saves the current setup into the active profile first, so nothing changed since is lost.

use serde::{Deserialize, Serialize};

use super::db::Db;

/// The kv keys a profile copies.
pub const KV_KEYS: [&str; 4] = ["settings", "layout", "pinned_apps", "start_pins"];
/// The notes a profile copies (Start menu folders and order).
pub const NOTE_KEYS: [&str; 2] = ["start-folders", "start-order"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    /// Raw stored text by key (kv keys and note ids); a key missing here is left as it is on switch.
    pub data: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Profiles {
    #[serde(default)]
    pub active: Option<String>,
    #[serde(default)]
    pub list: Vec<Profile>,
}

impl Profiles {
    pub fn load(db: &Db) -> Profiles {
        db.kv_get("profiles").and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
    }

    pub fn save(&self, db: &Db) -> Result<(), String> {
        let json = serde_json::to_string(self).map_err(|e| e.to_string())?;
        db.kv_set("profiles", &json).map_err(|e| e.to_string())
    }

    pub fn names(&self) -> Vec<String> {
        self.list.iter().map(|p| p.name.clone()).collect()
    }

    /// `p` replaces the profile of the same name (case-insensitive), else joins the end.
    pub fn upsert(&mut self, p: Profile) {
        match self.list.iter_mut().find(|q| q.name.eq_ignore_ascii_case(&p.name)) {
            Some(q) => *q = p,
            None => self.list.push(p),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.list.retain(|p| !p.name.eq_ignore_ascii_case(name));
        if self.active.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(name)) {
            self.active = None;
        }
    }

    /// Renames `old` to `new` (trimmed, not blank, not taken by another profile). False when refused.
    pub fn rename(&mut self, old: &str, new: &str) -> bool {
        let new = new.trim();
        if new.is_empty() || self.list.iter().any(|p| p.name.eq_ignore_ascii_case(new) && !p.name.eq_ignore_ascii_case(old)) {
            return false;
        }
        let Some(p) = self.list.iter_mut().find(|p| p.name.eq_ignore_ascii_case(old)) else { return false };
        p.name = new.to_string();
        if self.active.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(old)) {
            self.active = Some(new.to_string());
        }
        true
    }

    /// A free name `<base> N` (N from 1).
    pub fn free_name(&self, base: &str) -> String {
        (1..).map(|n| format!("{base} {n}")).find(|n| !self.list.iter().any(|p| p.name.eq_ignore_ascii_case(n))).unwrap_or_default()
    }
}

/// The current setup as a profile named `name`.
pub fn snapshot(db: &Db, name: &str) -> Profile {
    let mut data = std::collections::BTreeMap::new();
    for k in KV_KEYS {
        if let Some(v) = db.kv_get(k) {
            data.insert(k.to_string(), v);
        }
    }
    for k in NOTE_KEYS {
        data.insert(format!("note:{k}"), db.get_note(k));
    }
    Profile { name: name.to_string(), data }
}

/// Writes `p` back as the current setup (the caller then applies it live).
pub fn restore(db: &Db, p: &Profile) -> Result<(), String> {
    for (k, v) in &p.data {
        match k.strip_prefix("note:") {
            Some(note) if NOTE_KEYS.contains(&note) => db.save_note(note, v).map_err(|e| e.to_string())?,
            None if k == "settings" => {
                let mut value = serde_json::from_str(v).map_err(|e| format!("Invalid profile settings: {e}"))?;
                super::settings::retain_local_choices(&mut value, db);
                db.kv_set(k, &value.to_string()).map_err(|e| e.to_string())?;
            }
            None if KV_KEYS.contains(&k.as_str()) => db.kv_set(k, v).map_err(|e| e.to_string())?,
            // Unknown keys (a later version's) are skipped, never written blind.
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(n: &str) -> Profile {
        Profile { name: n.into(), data: Default::default() }
    }

    #[test]
    fn names_stay_unique_and_follow_renames() {
        let mut ps = Profiles::default();
        ps.upsert(p("Travail"));
        ps.upsert(p("travail"));
        assert_eq!(ps.list.len(), 1, "same name, any case, replaces");
        ps.upsert(p("Jeu"));
        ps.active = Some("Jeu".into());
        assert!(!ps.rename("Jeu", "TRAVAIL"), "taken");
        assert!(!ps.rename("Jeu", "  "), "blank");
        assert!(ps.rename("Jeu", "Gaming"));
        assert_eq!(ps.active.as_deref(), Some("Gaming"));
        assert_eq!(ps.free_name("Profil"), "Profil 1");
        ps.upsert(p("Profil 1"));
        assert_eq!(ps.free_name("Profil"), "Profil 2");
        ps.remove("gaming");
        assert_eq!(ps.names(), ["travail", "Profil 1"]);
        assert_eq!(ps.active, None);
    }
}
