//! The enabled list and load order, kept in the launcher's settings.json
//! (`%LOCALAPPDATA%\eonRS\Launcher\settings.json`) next to its other settings.
//!
//! Keys: `ModsFolder` (string, empty = default), `EnabledMods` (ids) and `ModOrder` (ids,
//! first loads first). Every other key in the file is kept as it is.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::{Error, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModState {
    pub mods_folder: String,
    pub enabled: Vec<String>,
    pub order: Vec<String>,
}

pub fn default_settings_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("eonRS").join("Launcher").join("settings.json")
}

fn read_object(path: &Path) -> Result<Map<String, Value>> {
    if !path.is_file() {
        return Ok(Map::new());
    }
    let text = std::fs::read_to_string(path).map_err(|e| Error::Io(path.display().to_string(), e))?;
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(text) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(Error::Invalid(format!("{} is not a JSON object", path.display()))),
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

impl ModState {
    pub fn load(settings: &Path) -> Result<ModState> {
        let m = read_object(settings)?;
        Ok(ModState {
            mods_folder: m.get("ModsFolder").and_then(Value::as_str).unwrap_or("").to_string(),
            enabled: strings(m.get("EnabledMods")),
            order: strings(m.get("ModOrder")),
        })
    }

    /// Write `EnabledMods` and `ModOrder` (and `ModsFolder`), keeping all other settings.
    pub fn save(&self, settings: &Path) -> Result<()> {
        let mut m = read_object(settings)?;
        m.insert("ModsFolder".into(), Value::from(self.mods_folder.clone()));
        m.insert("EnabledMods".into(), Value::from(self.enabled.clone()));
        m.insert("ModOrder".into(), Value::from(self.order.clone()));
        if let Some(dir) = settings.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::Io(dir.display().to_string(), e))?;
        }
        let text = serde_json::to_string_pretty(&Value::Object(m)).map_err(|e| Error::Invalid(e.to_string()))?;
        let tmp = settings.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| Error::Io(tmp.display().to_string(), e))?;
        std::fs::rename(&tmp, settings).map_err(|e| Error::Io(settings.display().to_string(), e))
    }

    pub fn mods_dir(&self) -> PathBuf {
        if self.mods_folder.trim().is_empty() {
            crate::default_mods_dir()
        } else {
            PathBuf::from(self.mods_folder.trim())
        }
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled.iter().any(|e| e == id)
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        self.enabled.retain(|e| e != id);
        if on {
            self.enabled.push(id.to_string());
        }
    }

    /// Replace the order with `ids`, then append any previously ordered ids not in it.
    pub fn set_order(&mut self, ids: &[String]) {
        let mut order: Vec<String> = Vec::new();
        for id in ids.iter().chain(self.order.iter()) {
            if !order.contains(id) {
                order.push(id.clone());
            }
        }
        self.order = order;
    }
}
