//! Structured jump-table JSON importer plus a lightweight ARMv6 switch-dispatch
//! idiom scanner used solely for coverage gap reporting (not a CPU translator).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::schema::{JumpTable, JumpTableEncoding};
use crate::{normalize_module_name, AtlasError, Result};

#[derive(Debug, Deserialize)]
struct JumpTablesFile {
    #[serde(default)]
    jump_tables: Vec<JumpTable>,
}

/// Load structured jump tables from a JSON file (`{ "jump_tables": [...] }` or `[...]`).
pub fn load_jump_tables_json(path: &Path) -> Result<Vec<JumpTable>> {
    let text = std::fs::read_to_string(path).map_err(|source| AtlasError::Io {
        path: path.display().to_string(),
        source,
    })?;

    let mut tables: Vec<JumpTable> = if let Ok(wrapped) = serde_json::from_str::<JumpTablesFile>(&text)
    {
        wrapped.jump_tables
    } else {
        serde_json::from_str(&text).map_err(|source| AtlasError::Json {
            path: path.display().to_string(),
            source,
        })?
    };

    for jt in &mut tables {
        jt.module = normalize_module_name(&jt.module);
    }
    Ok(tables)
}

/// A probable ARMv6 switch/jump-table dispatch instruction found by bitmask scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchCandidate {
    pub module: String,
    pub address: u32,
    pub encoding: JumpTableEncoding,
    pub word: u32,
}

/// Scan an aligned ARM `.text` byte slice for canonical ARMv6 compiler-emitted switch
/// dispatch instructions (`armcc 4.1` patterns):
/// - `ldrls pc, [pc, Rm, lsl #2]` (`0x979F_F100` .. `0x979F_F10F`)
/// - `addls pc, pc, Rm, lsl #2` (`0x908F_F100` .. `0x908F_F10F`)
/// - unconditional `ldr pc, [pc, Rm, lsl #2]` (`0xE79F_F100` .. `0xE79F_F10F`)
/// - unconditional `add pc, pc, Rm, lsl #2` (`0xE08F_F100` .. `0xE08F_F10F`)
///
/// This is a static heuristic for coverage reporting only; literal pools and Thumb code
/// may cause minor noise until full CFG/data-boundary analysis runs.
pub fn scan_arm_switch_candidates(
    module: &str,
    base_addr: u32,
    text_bytes: &[u8],
) -> Vec<SwitchCandidate> {
    let mut out = Vec::new();
    let chunks = text_bytes.chunks_exact(4);
    for (idx, chunk) in chunks.enumerate() {
        let word = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let cond = word >> 28;
        // Skip unconditional-space (0xF); armcc 4.1 commonly emits CC/LO (0x3), LS (0x9), or AL (0xE).
        if cond == 0xF {
            continue;
        }
        let op = word & 0x0FFF_FFF0;
        let rm = word & 0xF;
        // Rm == PC (15) is not a register-indexed switch dispatch.
        if rm == 15 {
            continue;
        }

        let encoding = match op {
            0x079F_F100 => Some(JumpTableEncoding::ArmAbs32),
            0x008F_F100 => Some(JumpTableEncoding::ArmBranchTable),
            _ => None,
        };

        if let Some(encoding) = encoding {
            out.push(SwitchCandidate {
                module: module.to_string(),
                address: base_addr.saturating_add((idx as u32).saturating_mul(4)),
                encoding,
                word,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_armcc_switch_idioms() {
        let words: [u32; 4] = [
            0xE12F_FF1E, // bx lr
            0x979F_F100, // ldrls pc, [pc, r0, lsl #2]
            0x908F_F103, // addls pc, pc, r3, lsl #2
            0xE3A0_0000, // mov r0, #0
        ];
        let mut bytes = Vec::new();
        for w in words {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let found = scan_arm_switch_candidates("main", 0x0010_0000, &bytes);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].address, 0x0010_0004);
        assert_eq!(found[0].encoding, JumpTableEncoding::ArmAbs32);
        assert_eq!(found[1].address, 0x0010_0008);
        assert_eq!(found[1].encoding, JumpTableEncoding::ArmBranchTable);
    }
}
