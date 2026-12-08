//! Importer for Progress Atlas authored JSON records (`records.json` + `records/*.json`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::schema::{AtlasData, FunctionBoundary, IsaMode, VerificationStatus};
use crate::{normalize_module_name, AtlasError, Result};

#[derive(Debug, Deserialize)]
struct RecordFile {
    #[serde(default)]
    records: Vec<AuthoredRecord>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthoredRecord {
    pub id: String,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub game: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    pub status: String,
    #[serde(default)]
    pub address: Option<RecordAddress>,
    #[serde(default)]
    pub mapping: Option<RecordMapping>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RecordAddress {
    #[serde(default)]
    pub space: Option<String>,
    pub value: Option<u64>,
    pub module: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RecordMapping {
    pub symbol: Option<String>,
    pub archive_sha256: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AuthoredRecordsBundle {
    pub files_loaded: Vec<PathBuf>,
    pub records: Vec<AuthoredRecord>,
    pub kinds: BTreeMap<String, usize>,
    pub function_statuses: BTreeMap<String, usize>,
}

/// Load `records.json` and, if a sibling `records/` directory exists, all `*.json` shards inside it.
pub fn load_authored_records(records_path: &Path) -> Result<AuthoredRecordsBundle> {
    let mut files = Vec::new();
    if records_path.is_file() {
        files.push(records_path.to_path_buf());
        if let Some(parent) = records_path.parent() {
            let shard_dir = parent.join("records");
            if shard_dir.is_dir() {
                collect_json_files(&shard_dir, &mut files)?;
            }
        }
    } else if records_path.is_dir() {
        let root_json = records_path.join("records.json");
        if root_json.is_file() {
            files.push(root_json);
        }
        let shard_dir = records_path.join("records");
        if shard_dir.is_dir() {
            collect_json_files(&shard_dir, &mut files)?;
        } else {
            collect_json_files(records_path, &mut files)?;
        }
    } else {
        return Err(AtlasError::Io {
            path: records_path.display().to_string(),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "records path does not exist",
            ),
        });
    }

    let mut records = Vec::new();
    let mut kinds = BTreeMap::new();
    let mut function_statuses = BTreeMap::new();

    for file in &files {
        let text = std::fs::read_to_string(file).map_err(|source| AtlasError::Io {
            path: file.display().to_string(),
            source,
        })?;
        let parsed: RecordFile = serde_json::from_str(&text).map_err(|source| AtlasError::Json {
            path: file.display().to_string(),
            source,
        })?;

        for rec in parsed.records {
            *kinds.entry(rec.kind.clone()).or_insert(0) += 1;
            if rec.kind == "function" {
                *function_statuses.entry(rec.status.clone()).or_insert(0) += 1;
            }
            records.push(rec);
        }
    }

    Ok(AuthoredRecordsBundle {
        files_loaded: files,
        records,
        kinds,
        function_statuses,
    })
}

/// Merge authored function records into `AtlasData`.
pub fn merge_authored_records(atlas: &mut AtlasData, bundle: &AuthoredRecordsBundle) {
    atlas.authored_record_kinds = bundle.kinds.clone();
    atlas.authored_status_counts = bundle.function_statuses.clone();

    for rec in &bundle.records {
        if atlas.game.is_none() {
            atlas.game = rec.game.clone();
        }
        if atlas.version.is_none() {
            atlas.version = rec.version.clone();
        }
        if rec.kind != "function" {
            continue;
        }
        let Some(addr_obj) = &rec.address else {
            continue;
        };
        let (Some(raw_val), Some(raw_mod)) = (addr_obj.value, addr_obj.module.as_deref()) else {
            continue;
        };
        let Ok(address) = u32::try_from(raw_val) else {
            continue;
        };

        let module = normalize_module_name(raw_mod);
        let status = VerificationStatus::from_str_lossy(&rec.status);
        let symbol = rec.mapping.as_ref().and_then(|m| m.symbol.clone());
        if atlas.archive_sha256.is_none() {
            atlas.archive_sha256 = rec.mapping.as_ref().and_then(|m| m.archive_sha256.clone());
        }

        // Infer ARM vs Thumb from generated symbol prefix (`t_...` or `mNNN_t_...`) if SQLite isn't loaded.
        let mode = symbol
            .as_deref()
            .map(infer_mode_from_symbol)
            .unwrap_or(IsaMode::Unknown);

        atlas.upsert_function(FunctionBoundary {
            module,
            address,
            size: None,
            mode,
            symbol,
            record_id: Some(rec.id.clone()),
            name: Some(rec.name.clone()),
            status,
            body_hash: None,
        });
    }
}

fn infer_mode_from_symbol(sym: &str) -> IsaMode {
    if sym.starts_with("t_") || sym.contains("_t_") {
        IsaMode::Thumb
    } else if sym.starts_with("f_") || sym.contains("_f_") {
        IsaMode::Arm
    } else {
        IsaMode::Unknown
    }
}

fn collect_json_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|source| AtlasError::Io {
        path: dir.display().to_string(),
        source,
    })? {
        let entry = entry.map_err(|source| AtlasError::Io {
            path: dir.display().to_string(),
            source,
        })?;
        let p = entry.path();
        if p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            paths.push(p);
        }
    }
    paths.sort();
    for p in paths {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_merges_authored_record() {
        let json = r#"{
            "schema_version": 1,
            "records": [{
                "id": "function.test.one",
                "kind": "function",
                "name": "Test Func",
                "game": "ALPHA_SAPPHIRE",
                "version": "1.4",
                "status": "STATIC_VERIFIED",
                "address": { "space": "module_relative", "value": 4096, "module": "DllBattle" },
                "mapping": { "symbol": "m003_f_00001000", "archive_sha256": "deadbeef" }
            }]
        }"#;
        let parsed: RecordFile = serde_json::from_str(json).expect("valid json");
        let bundle = AuthoredRecordsBundle {
            files_loaded: vec![],
            records: parsed.records,
            kinds: BTreeMap::from([("function".to_string(), 1)]),
            function_statuses: BTreeMap::from([("STATIC_VERIFIED".to_string(), 1)]),
        };
        let mut atlas = AtlasData::default();
        merge_authored_records(&mut atlas, &bundle);

        let f = atlas
            .functions
            .get(&("DllBattle".to_string(), 0x1000))
            .expect("function present");
        assert_eq!(f.status, VerificationStatus::StaticVerified);
        assert_eq!(f.mode, IsaMode::Arm);
        assert_eq!(f.symbol.as_deref(), Some("m003_f_00001000"));
    }
}
