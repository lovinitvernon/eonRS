//! Version-1 JSON-lines stdio bridge for `EonRS.Launcher`.
//!
//! Speaks the same framing protocol (`protocol_version`, `request_id`, `operation`, `payload`)
//! as the legacy Python bridge, backed directly by `eonrs-loader` (zero Python dependency).

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use eonrs_loader::{GameImage, LoadOptions};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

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
        "launch" => Err((
            "runtime_not_ready".to_string(),
            "Whole-game static recompilation runtime is not built yet (currently at Step 4: 20/20 matched ARM functions verified).".to_string(),
        )),
        other => Err((
            "unknown_operation".to_string(),
            format!("unsupported bridge operation: {other}"),
        )),
    }
}

struct DumpSummary {
    process_name: Option<String>,
    cro_count: usize,
    code_text_bytes: u32,
    total_text_bytes: u64,
    has_static_crs: bool,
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
