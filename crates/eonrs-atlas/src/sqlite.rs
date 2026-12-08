//! Importer for the Tier 1 Progress Atlas SQLite database (`atlas.sqlite3`).

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::schema::{AtlasData, FunctionBoundary, IsaMode, JumpTable, JumpTableEncoding, VerificationStatus};
use crate::{normalize_module_name, Result};

/// Summary metadata read from `atlas.sqlite3`.
#[derive(Debug, Clone, Default)]
pub struct SqliteAtlasSummary {
    pub schema_version: Option<String>,
    pub game: Option<String>,
    pub version: Option<String>,
    pub archive_sha256: Option<String>,
    pub symbol_count: usize,
    pub call_edge_count: usize,
    pub clone_cluster_count: usize,
    pub has_jump_tables_table: bool,
    pub jump_table_count: usize,
}

/// Open `atlas.sqlite3` read-only and merge all indexed function boundaries (and jump tables,
/// if a `jump_tables` table exists) into `atlas`.
pub fn load_atlas_sqlite(db_path: &Path, atlas: &mut AtlasData) -> Result<SqliteAtlasSummary> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut summary = SqliteAtlasSummary::default();

    // Read meta key/values if table exists.
    if table_exists(&conn, "meta")? {
        let mut stmt = conn.prepare("SELECT key, value FROM meta")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (k, v) = row?;
            match k.as_str() {
                "schema_version" => summary.schema_version = Some(v),
                "game" => {
                    summary.game = Some(v.clone());
                    atlas.game = Some(v);
                }
                "version" => {
                    summary.version = Some(v.clone());
                    atlas.version = Some(v);
                }
                "archive_sha256" => {
                    summary.archive_sha256 = Some(v.clone());
                    atlas.archive_sha256 = Some(v);
                }
                "classifier_run" => {
                    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&v) {
                        if let Some(arr) = parsed.get("truncated_symbols").and_then(|a| a.as_array())
                        {
                            atlas.truncated_symbols = arr
                                .iter()
                                .filter_map(|item| item.as_str().map(ToString::to_string))
                                .collect();
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Read indexed function boundaries from `symbols`.
    if table_exists(&conn, "symbols")? {
        let mut stmt = conn.prepare(
            "SELECT symbol, group_id, address, mode, guest_bytes_est, body_hash FROM symbols",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;

        for row in rows {
            let (symbol, group_id, raw_addr, mode_str, raw_size, body_hash) = row?;
            let Ok(address) = u32::try_from(raw_addr) else {
                continue;
            };
            let size = raw_size.and_then(|s| if s > 0 { u32::try_from(s).ok() } else { None });
            let mode = mode_str
                .as_deref()
                .map(IsaMode::from_str_lossy)
                .unwrap_or(IsaMode::Unknown);
            let module = normalize_module_name(&group_id);

            atlas.upsert_function(FunctionBoundary {
                module,
                address,
                size,
                mode,
                symbol: Some(symbol),
                record_id: None,
                name: None,
                status: VerificationStatus::Unverified,
                body_hash,
            });
            summary.symbol_count += 1;
        }
    }

    if table_exists(&conn, "call_edges")? {
        summary.call_edge_count =
            conn.query_row("SELECT COUNT(*) FROM call_edges", [], |r| r.get::<_, usize>(0))?;
        atlas.sqlite_call_edges = summary.call_edge_count;
    }

    if table_exists(&conn, "clone_clusters")? {
        summary.clone_cluster_count = conn.query_row(
            "SELECT COUNT(*) FROM clone_clusters",
            [],
            |r| r.get::<_, usize>(0),
        )?;
        atlas.sqlite_clone_clusters = summary.clone_cluster_count;
    }

    // Optional future `jump_tables` table in `atlas.sqlite3`.
    summary.has_jump_tables_table = table_exists(&conn, "jump_tables")?;
    atlas.sqlite_has_jump_tables_table = summary.has_jump_tables_table;
    if summary.has_jump_tables_table {
        let mut stmt = conn.prepare(
            "SELECT module, function_address, dispatch_address, table_address, entry_count, encoding, targets_json, verified FROM jump_tables",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        for row in rows {
            let (module, fn_addr, disp_addr, tbl_addr, count, enc, targets_json, verified) = row?;
            let targets: Vec<u32> = targets_json
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default();
            let encoding = match enc.as_deref() {
                Some("arm_abs32") => JumpTableEncoding::ArmAbs32,
                Some("arm_branch_table") => JumpTableEncoding::ArmBranchTable,
                Some("relative_offset") => JumpTableEncoding::RelativeOffset,
                _ => JumpTableEncoding::Unknown,
            };
            atlas.jump_tables.push(JumpTable {
                module: normalize_module_name(&module),
                function_address: fn_addr as u32,
                dispatch_address: disp_addr as u32,
                table_address: tbl_addr as u32,
                entry_count: count as u32,
                encoding,
                targets,
                verified: verified != 0,
                source: "atlas.sqlite3".to_string(),
            });
            summary.jump_table_count += 1;
        }
    }

    Ok(summary)
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let count: usize = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [name],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}
