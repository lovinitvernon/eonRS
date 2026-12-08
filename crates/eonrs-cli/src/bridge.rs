//! Version-1 JSON-lines stdio bridge for `EonRS.Launcher`.
//!
//! Speaks the same framing protocol (`protocol_version`, `request_id`, `operation`, `payload`)
//! as the legacy Python bridge, backed directly by `eonrs-loader` (zero Python dependency).

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use eonrs_loader::{prepare_from_containers, GameImage, LoadOptions, LoaderError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::mods_ops;

const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
struct Request {
    protocol_version: u32,
    request_id: String,
    operation: String,
    #[serde(default)]
    payload: Value,
}

#[derive(Debug, Serialize)]
struct Response {
    protocol_version: u32,
    request_id: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ErrorBody>,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    code: String,
    message: String,
}

pub fn run_bridge() -> Result<(), String> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(e) => return Err(format!("stdin read error: {e}")),
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: Request = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let resp = Response {
                    protocol_version: PROTOCOL_VERSION,
                    request_id: String::new(),
                    ok: false,
                    result: None,
                    error: Some(ErrorBody {
                        code: "invalid_json".to_string(),
                        message: e.to_string(),
                    }),
                };
                write_frame(&mut stdout, &resp)?;
                continue;
            }
        };

        let resp = if req.protocol_version != PROTOCOL_VERSION {
            Response {
                protocol_version: PROTOCOL_VERSION,
                request_id: req.request_id,
                ok: false,
                result: None,
                error: Some(ErrorBody {
                    code: "unsupported_protocol".to_string(),
                    message: format!("expected protocol_version {PROTOCOL_VERSION}"),
                }),
            }
        } else {
            match dispatch(&req.operation, &req.payload) {
                Ok(result) => Response {
                    protocol_version: PROTOCOL_VERSION,
                    request_id: req.request_id,
                    ok: true,
                    result: Some(result),
                    error: None,
                },
                Err((code, message)) => Response {
                    protocol_version: PROTOCOL_VERSION,
                    request_id: req.request_id,
                    ok: false,
                    result: None,
                    error: Some(ErrorBody { code, message }),
                },
            }
        };

        write_frame(&mut stdout, &resp)?;
    }

    Ok(())
}

fn write_frame(stdout: &mut io::Stdout, resp: &Response) -> Result<(), String> {
    let text = serde_json::to_string(resp).map_err(|e| e.to_string())?;
    writeln!(stdout, "{text}").map_err(|e| e.to_string())?;
    stdout.flush().map_err(|e| e.to_string())
}

fn dispatch(operation: &str, payload: &Value) -> Result<Value, (String, String)> {
    match operation {
        "health" => Ok(json!({
            "available": true,
            "protocol_version": PROTOCOL_VERSION,
            "backend": "eonrs-cli (Rust)"
        })),
        "release_info" => Ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "release_channel": "dev",
            "game": "Pokémon Omega Ruby & Alpha Sapphire",
            "game_version": "v1.4",
            "releases": [
                {
                    "version": "0.1.0",
                    "date": "Step 4",
                    "is_unreleased": true,
                    "summary": "ARMv6K static lifter verified 20/20 bit-for-bit against matched oras-decomp C++.",
                    "sections": [
                        {
                            "title": "Static Recompilation Pipeline",
                            "items": [
                                "eonrs-loader parses user-dumped exheader.bin, code.bin, static.crs, and all 145 CRO0 modules.",
                                "eonrs-atlas recovers 1,738/1,738 (100%) ARM switch jump tables and resolves all 118 function overlaps.",
                                "eonrs-lift translates ARMv6K functions to Rust with 20/20 differential agreement against oras-decomp."
                            ]
                        }
                    ]
                }
            ]
        })),
        "status" => {
            let dump_dir = payload
                .get("dump_dir")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if let Some(dir) = dump_dir {
                match inspect_dump(PathBuf::from(dir)) {
                    Ok(info) => Ok(json!({
                        "ready": true,
                        "runtime_playable": false,
                        "dump_valid": true,
                        "summary": format!(
                            "Dump verified: code.bin + {} CRO0 modules ({:.2} MB .text)",
                            info.cro_count,
                            info.total_text_bytes as f64 / (1024.0 * 1024.0)
                        ),
                        "cro_count": info.cro_count,
                        "code_text_bytes": info.code_text_bytes,
                        "total_text_bytes": info.total_text_bytes,
                    })),
                    Err(msg) => Ok(json!({
                        "ready": false,
                        "runtime_playable": false,
                        "dump_valid": false,
                        "summary": msg,
                    })),
                }
            } else {
                Ok(json!({
                    "ready": false,
                    "runtime_playable": false,
                    "dump_valid": false,
                    "summary": "Select your dumped ORAS folder (code.bin + CROs) in Setup."
                }))
            }
        }
        "validate_dump" => {
            let dir = payload
                .get("dump_dir")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ("invalid_request".to_string(), "dump_dir is required".to_string()))?;

            let info = inspect_dump(PathBuf::from(dir))
                .map_err(|msg| ("invalid_dump".to_string(), msg))?;
            Ok(json!({
                "valid": true,
                "process_name": info.process_name,
                "cro_count": info.cro_count,
                "code_text_bytes": info.code_text_bytes,
                "total_text_bytes": info.total_text_bytes,
                "has_static_crs": info.has_static_crs,
                "summary": format!(
                    "Verified {} — code.bin ({} B .text) + {} CRO0 modules ({} total .text B)",
                    info.process_name.as_deref().unwrap_or("ORAS"),
                    info.code_text_bytes,
                    info.cro_count,
                    info.total_text_bytes
                )
            }))
        }
        "prepare_build" => {
            let base_str = payload
                .get("base_path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ("invalid_request".to_string(), "Base game file (.3ds/.cci/.cia) is required.".to_string()))?;
            let update_str = payload
                .get("update_path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ("invalid_request".to_string(), "v1.4 update file (.cia) is required.".to_string()))?;

            let base_path = PathBuf::from(base_str);
            let update_path = PathBuf::from(update_str);
            if base_path == update_path {
                return Err((
                    "invalid_request".to_string(),
                    "Base game and v1.4 update must be different files.".to_string(),
                ));
            }

            let output_dir = payload
                .get("output_dir")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(default_user_data_dir);

            // Validate the system font first so a bad path fails before the long extraction.
            let font_path = payload
                .get("system_font_path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            if let Some(p) = &font_path {
                let data = std::fs::read(p).map_err(|e| ("invalid_font".to_string(), format!("cannot read {}: {e}", p.display())))?;
                eonrs_loader::sysfont::build_shared_font_block(&data).map_err(|e| ("invalid_font".to_string(), e))?;
            }

            match prepare_from_containers(&base_path, &update_path, &output_dir) {
                Ok(rep) => {
                    let font = match &font_path {
                        Some(p) => Some(install_font(p, &output_dir)?),
                        None => None,
                    };
                    // Hash every original file (paths and hashes only) so mods that ship an
                    // unmodified game file can be refused.
                    let originals = eonrs_mods::OriginalIndex::build(Path::new(&rep.output_dir), &base_path, &update_path);
                    let originals_files = originals.as_ref().map_or(0, |i| i.files.len());
                    let originals_error = originals.err().map(|e| e.to_string());
                    Ok(json!({
                    "originals_indexed": originals_files,
                    "originals_error": originals_error,
                    "ready": true,
                    "edition": rep.edition.label(),
                    "code_sha256": rep.code_sha256,
                    "code_bytes": rep.code_bytes,
                    "cro_count": rep.cro_count,
                    "has_static_crs": rep.has_static_crs,
                    "output_dir": rep.output_dir,
                    "romfs_files": rep.romfs_files,
                    "romfs_bytes": rep.romfs_bytes,
                    "system_font": font,
                    "summary": format!(
                        "Verified {} — code.bin ({} B), {} CRO0 modules and the full RomFS ({} files, {:.0} MB) extracted to {}{}",
                        rep.edition.label(),
                        rep.code_bytes,
                        rep.cro_count,
                        rep.romfs_files,
                        rep.romfs_bytes as f64 / (1024.0 * 1024.0),
                        rep.output_dir,
                        if font_path.is_some() { "; system font installed" } else { "" }
                    )
                    }))
                }
                Err(e @ LoaderError::EncryptedContainer { .. }) => {
                    Err(("encrypted_container".to_string(), e.to_string()))
                }
                Err(e @ LoaderError::HashMismatch { .. }) => {
                    Err(("hash_mismatch".to_string(), e.to_string()))
                }
                Err(e) => Err(("prepare_failed".to_string(), e.to_string())),
            }
        }
        "set_system_font" => {
            let font = payload
                .get("font_path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ("invalid_request".to_string(), "font_path is required".to_string()))?;
            let data_dir = payload
                .get("output_dir")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(default_user_data_dir);
            install_font(Path::new(font), &data_dir)
        }
        "system_font_status" => {
            let data_dir = payload
                .get("output_dir")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(default_user_data_dir);
            let path = eonrs_loader::sysfont::prepared_font_path(&data_dir);
            let state = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|d| eonrs_loader::sysfont::build_shared_font_block(&d));
            Ok(match state {
                Ok(b) => json!({ "installed": true, "path": path.display().to_string(), "font_bytes": b.font_size,
                    "summary": format!("System font installed ({:.1} MB, {} glyph sheets).", b.font_size as f64 / (1024.0 * 1024.0), b.glyph_sheets) }),
                Err(_) if !path.exists() => json!({ "installed": false, "summary": "No system font installed yet." }),
                Err(e) => json!({ "installed": false, "summary": format!("The installed system font is unusable: {e}") }),
            })
        }
        "list_mods" => mods_ops::list_mods(payload, &default_user_data_dir()),
        "set_mod_enabled" => mods_ops::set_mod_enabled(payload, &default_user_data_dir()),
        "set_mod_order" => mods_ops::set_mod_order(payload, &default_user_data_dir()),
        "check_conflicts" => mods_ops::check_conflicts(payload, &default_user_data_dir()),
        "install_mod" => mods_ops::install_mod(payload, &default_user_data_dir()),
        "launch" => {
            // Hand the enabled mods to the apply hook first; it applies nothing yet.
            let mods_note = match mods_ops::apply_enabled(payload, &default_user_data_dir()) {
                Ok(rep) if !rep.mods.is_empty() => {
                    let ready = rep.mods.iter().filter(|m| m.status == eonrs_mods::ApplyStatus::Ready).count();
                    format!(
                        " {} enabled mods ({ready} ready, {} need the runtime) were not applied.",
                        rep.mods.len(),
                        rep.mods.len() - ready
                    )
                }
                _ => String::new(),
            };
            Err((
                "runtime_not_ready".to_string(),
                format!("Whole-game static recompilation runtime is not built yet (currently at Step 4: 20/20 matched ARM functions verified).{mods_note}"),
            ))
        }
        other => Err((
            "unknown_operation".to_string(),
            format!("unsupported bridge operation: {other}"),
        )),
    }
}

/// Validate the player's system font and store the shared font block in the data folder.
fn install_font(font: &Path, data_dir: &Path) -> Result<Value, (String, String)> {
    let (path, b) = eonrs_loader::sysfont::install_shared_font(font, data_dir).map_err(|e| ("invalid_font".to_string(), e))?;
    Ok(json!({
        "installed": true,
        "path": path.display().to_string(),
        "source": format!("{:?}", b.source),
        "font_bytes": b.font_size,
        "glyph_sheets": b.glyph_sheets,
        "summary": format!(
            "System font verified ({:.1} MB CFNT, {} sections, {} glyph sheets) and installed to {}",
            b.font_size as f64 / (1024.0 * 1024.0),
            b.sections,
            b.glyph_sheets,
            path.display()
        ),
    }))
}

struct DumpSummary {
    process_name: Option<String>,
    cro_count: usize,
    code_text_bytes: u32,
    total_text_bytes: u64,
    has_static_crs: bool,
}

fn default_user_data_dir() -> PathBuf {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local_app_data).join("eonRS").join("data");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local").join("share").join("eonRS").join("data");
    }
    std::env::temp_dir().join("eonRS-data")
}

fn inspect_dump(dir: PathBuf) -> Result<DumpSummary, String> {
    let opts = LoadOptions::from_orig_dir(&dir).map_err(|e| e.to_string())?;
    let image = GameImage::load(&opts).map_err(|e| e.to_string())?;
    Ok(DumpSummary {
        process_name: image.code_bin.process_name.clone(),
        cro_count: image.cros.len(),
        code_text_bytes: image.code_bin.text.size,
        total_text_bytes: image.total_text_bytes(),
        has_static_crs: image.static_crs.is_some(),
    })
}
