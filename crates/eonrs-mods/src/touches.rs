//! What a mod changes, as keys two mods can share: RomFS files, table entries and fields,
//! text lines and code.bin functions.

use serde::Serialize;
use toml::Value;

use crate::source::{ModFile, ModSource};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Touch {
    /// Compared between mods, e.g. `file:a/0/1/3`, `data:pokemon/torchic/base_speed`,
    /// `text:game/14/52`, `function:kisshiny`.
    pub key: String,
    /// Shown to the player, e.g. `file a/0/1/3`, `pokemon Torchic: base_speed`.
    pub label: String,
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric() || *c == '#').flat_map(char::to_lowercase).collect()
}

/// Collect the touches of a mod. Unreadable data or code files are errors.
pub fn collect(src: &ModSource, files: &[ModFile]) -> Result<Vec<Touch>, Vec<String>> {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for f in files {
        if let Some(rel) = f.path.strip_prefix("assets/") {
            let target = rel.strip_suffix(".bps").unwrap_or(rel);
            out.push(Touch { key: format!("file:{}", target.to_ascii_lowercase()), label: format!("file {target}") });
        } else if f.path.starts_with("data/") && f.path.ends_with(".toml") {
            match parse(src, &f.path) {
                Ok(v) => data_touches(&v, &mut out),
                Err(e) => errors.push(e),
            }
        } else if f.path.starts_with("code/") && f.path.ends_with(".toml") {
            match parse(src, &f.path) {
                Ok(v) => code_touches(&v, &mut out),
                Err(e) => errors.push(e),
            }
        }
    }
    if errors.is_empty() {
        out.dedup_by(|a, b| a.key == b.key);
        Ok(out)
    } else {
        Err(errors)
    }
}

fn parse(src: &ModSource, rel: &str) -> Result<Value, String> {
    let text = src.read_string(rel).map_err(|e| e.to_string())?;
    text.parse::<toml::Table>().map(Value::Table).map_err(|e| format!("{rel}: {}", e.message()))
}

fn data_touches(v: &Value, out: &mut Vec<Touch>) {
    let Some(top) = v.as_table() else { return };
    for (section, body) in top {
        let Some(entries) = body.as_table() else { continue };
        if section == "text" {
            // [text.game.14] 52 = "..."
            for (kind, files) in entries {
                for (file, lines) in files.as_table().into_iter().flatten() {
                    for (line, _) in lines.as_table().into_iter().flatten() {
                        out.push(Touch {
                            key: format!("text:{}/{}/{}", norm(kind), norm(file), norm(line)),
                            label: format!("{kind} text file {file}, line {line}"),
                        });
                    }
                }
            }
            continue;
        }
        for (key, entry) in entries {
            match entry.as_table() {
                Some(fields) => {
                    for (field, _) in fields {
                        out.push(Touch {
                            key: format!("data:{}/{}/{}", norm(section), norm(key), norm(field)),
                            label: format!("{section} {key}: {field}"),
                        });
                    }
                }
                None => out.push(Touch {
                    key: format!("data:{}/{}", norm(section), norm(key)),
                    label: format!("{section} {key}"),
                }),
            }
        }
    }
}

fn code_touches(v: &Value, out: &mut Vec<Touch>) {
    let Some(top) = v.as_table() else { return };
    for (section, field) in [("patch", "target"), ("blob", "at")] {
        for item in top.get(section).and_then(Value::as_array).into_iter().flatten() {
            let target = item
                .get(field)
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    ["address", "as_address", "or_address"]
                        .iter()
                        .find_map(|k| item.get(*k).and_then(Value::as_integer))
                        .map(|a| format!("0x{a:08X}"))
                });
            if let Some(t) = target {
                out.push(Touch { key: format!("function:{}", t.to_ascii_lowercase()), label: format!("function {t}") });
            }
        }
    }
}
