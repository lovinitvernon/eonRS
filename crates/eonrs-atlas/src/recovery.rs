//! Step 2: ARMv6 jump-table recovery pass, overlapping function-interval resolution,
//! and truncated-symbol extraction.
//!
//! Recovers switch bounds and case targets from `code.bin` and `CRO0` internal relocations
//! without implementing a CPU translator.

use std::collections::HashMap;
use std::path::Path;

use eonrs_loader::{CroModule, GameImage};
use serde::{Deserialize, Serialize};

use crate::jump_tables::{scan_arm_switch_candidates, SwitchCandidate};
use crate::schema::{AtlasData, FunctionBoundary, IsaMode, JumpTable, JumpTableEncoding};
use crate::{AtlasError, Result};

/// A detected switch site that could not be fully recovered automatically and needs human review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedSwitchSite {
    pub module: String,
    pub function_address: Option<u32>,
    pub function_symbol: Option<String>,
    pub dispatch_address: u32,
    pub encoding: JumpTableEncoding,
    pub word: u32,
    pub recovered_bound: Option<u32>,
    pub reason: String,
}

/// Complete output of the jump-table recovery pass (serializable as `jump_tables.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JumpTableRecoveryReport {
    pub schema_version: u32,
    pub game: Option<String>,
    pub version: Option<String>,
    pub total_detected_sites: usize,
    pub recovered_count: usize,
    pub unresolved_count: usize,
    pub recovered_in_main: usize,
    pub recovered_in_cros: usize,
    pub total_recovered_targets: usize,
    /// Fully recovered jump tables (compatible with `load_jump_tables_json`).
    pub jump_tables: Vec<JumpTable>,
    /// Sites that still need human inspection.
    pub unresolved_sites: Vec<UnresolvedSwitchSite>,
}

impl JumpTableRecoveryReport {
    pub fn write_json(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|source| AtlasError::Io {
                    path: parent.display().to_string(),
                    source,
                })?;
            }
        }
        let json = serde_json::to_string_pretty(self).map_err(|source| AtlasError::Json {
            path: path.display().to_string(),
            source,
        })?;
        std::fs::write(path, json).map_err(|source| AtlasError::Io {
            path: path.display().to_string(),
            source,
        })
    }
}

/// One resolved overlapping function interval pair in `AtlasData`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlapResolution {
    pub module: String,
    pub first_symbol: Option<String>,
    pub first_address: u32,
    pub first_mode: IsaMode,
    pub old_size: u32,
    pub new_size: u32,
    pub next_symbol: Option<String>,
    pub next_address: u32,
    pub next_mode: IsaMode,
    pub overlap_bytes: u32,
    /// True if an ARM-labeled symbol was clamped to 2 bytes (flag for manual ISA check).
    pub needs_isa_review: bool,
}

/// Summary of resolving all overlapping function intervals.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OverlapResolutionReport {
    pub total_resolved: usize,
    pub thumb_clamped_to_2: usize,
    pub arm_flagged_for_isa_review: usize,
    pub other_clamped: usize,
    pub resolutions: Vec<OverlapResolution>,
}

/// Result of reachability + Thumb-1 verification for one `[ISA REVIEW]` symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsaReviewEntry {
    pub module: String,
    pub symbol: Option<String>,
    pub address: u32,
    pub halfword: u16,
    pub thumb_disasm: Option<String>,
    pub direct_branch_refs: usize,
    pub vtable_refs: usize,
    pub crs_export_refs: usize,
    pub new_mode: IsaMode,
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IsaReviewReport {
    pub total_reviewed: usize,
    pub confirmed_arm_functions: usize,
    pub relabeled_to_thumb: usize,
    pub marked_data_or_padding: usize,
    pub entries: Vec<IsaReviewEntry>,
}

/// Direct binary measurement of one truncated symbol from `code.bin` / CRO `.text` bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruncatedSymbolMeasurement {
    pub symbol: String,
    pub module: String,
    pub address: u32,
    pub atlas_est_bytes: Option<u32>,
    pub measured_code_bytes: u32,
    pub measured_total_bytes: u32,
    pub delta_vs_atlas: Option<i64>,
    pub terminator: String,
}

/// Run the jump-table recovery pass across `code.bin` and all loaded CRO0 modules.
pub fn recover_jump_tables(image: &GameImage, atlas: &AtlasData) -> JumpTableRecoveryReport {
    // Index Atlas functions per lowercase module key, sorted by start address.
    let mut funcs_by_mod: HashMap<String, Vec<&FunctionBoundary>> = HashMap::new();
    for f in atlas.functions.values() {
        funcs_by_mod
            .entry(f.module.to_ascii_lowercase())
            .or_default()
            .push(f);
    }
    for list in funcs_by_mod.values_mut() {
        list.sort_by_key(|f| f.address);
    }

    let mut report = JumpTableRecoveryReport {
        schema_version: 1,
        game: atlas.game.clone(),
        version: atlas.version.clone(),
        total_detected_sites: 0,
        recovered_count: 0,
        unresolved_count: 0,
        recovered_in_main: 0,
        recovered_in_cros: 0,
        total_recovered_targets: 0,
        jump_tables: Vec::new(),
        unresolved_sites: Vec::new(),
    };

    // 1. Recover in `main` (code.bin).
    let main_sites =
        scan_arm_switch_candidates("main", image.code_bin.text.vaddr, image.code_bin.text_bytes());
    let main_funcs = funcs_by_mod
        .get("main")
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for site in main_sites {
        report.total_detected_sites += 1;
        match recover_site_in_code_bin(&site, image, main_funcs) {
            Ok(jt) => {
                report.recovered_count += 1;
                report.recovered_in_main += 1;
                report.total_recovered_targets += jt.targets.len();
                report.jump_tables.push(jt);
            }
            Err(unresolved) => {
                report.unresolved_count += 1;
                report.unresolved_sites.push(unresolved);
            }
        }
    }

    // 2. Recover in each CRO0 module (using internal_relocations for R_ARM_ABS32 slots).
    for (name, cro) in &image.cros {
        let (Some(seg), Some(bytes)) = (cro.text_segment(), cro.text_bytes()) else {
            continue;
        };
        let sites = scan_arm_switch_candidates(name, seg.offset, bytes);
        if sites.is_empty() {
            continue;
        }
        let reloc_map = build_cro_internal_reloc_map(cro);
        let mod_funcs = funcs_by_mod
            .get(&name.to_ascii_lowercase())
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        for site in sites {
            report.total_detected_sites += 1;
            match recover_site_in_cro(&site, cro, &reloc_map, mod_funcs) {
                Ok(jt) => {
                    report.recovered_count += 1;
                    report.recovered_in_cros += 1;
                    report.total_recovered_targets += jt.targets.len();
                    report.jump_tables.push(jt);
                }
                Err(unresolved) => {
                    report.unresolved_count += 1;
                    report.unresolved_sites.push(unresolved);
                }
            }
        }
    }

    report
}

/// Resolve all overlapping function intervals in `atlas` in-place by clamping each
/// overlapping function's `size` to `next_address - first_address`.
pub fn resolve_overlapping_intervals(atlas: &mut AtlasData) -> OverlapResolutionReport {
    let mut keys_by_mod: HashMap<String, Vec<(String, u32)>> = HashMap::new();
    for (module, addr) in atlas.functions.keys() {
        keys_by_mod
            .entry(module.to_ascii_lowercase())
            .or_default()
            .push((module.clone(), *addr));
    }

    let mut report = OverlapResolutionReport::default();
    let mut sorted_mods: Vec<String> = keys_by_mod.keys().cloned().collect();
    sorted_mods.sort();

    for mod_key in sorted_mods {
        let keys = keys_by_mod.get_mut(&mod_key).unwrap();
        keys.sort_by_key(|(_, addr)| *addr);

        for pair in keys.windows(2) {
            let k1 = &pair[0];
            let k2 = &pair[1];
            let (first_size, first_mode, first_sym) = {
                let f1 = &atlas.functions[k1];
                (f1.size, f1.mode, f1.symbol.clone())
            };
            let (next_mode, next_sym) = {
                let f2 = &atlas.functions[k2];
                (f2.mode, f2.symbol.clone())
            };

            let Some(old_size) = first_size else {
                continue;
            };
            let end1 = k1.1.saturating_add(old_size);
            if end1 > k2.1 {
                let new_size = k2.1.saturating_sub(k1.1);
                let overlap_bytes = end1.saturating_sub(k2.1);
                let needs_isa_review = first_mode == IsaMode::Arm && new_size == 2;

                if let Some(f1) = atlas.functions.get_mut(k1) {
                    f1.size = Some(new_size);
                }

                report.total_resolved += 1;
                if first_mode == IsaMode::Thumb && new_size == 2 {
                    report.thumb_clamped_to_2 += 1;
                } else if needs_isa_review {
                    report.arm_flagged_for_isa_review += 1;
                } else {
                    report.other_clamped += 1;
                }

                report.resolutions.push(OverlapResolution {
                    module: k1.0.clone(),
                    first_symbol: first_sym,
                    first_address: k1.1,
                    first_mode,
                    old_size,
                    new_size,
                    next_symbol: next_sym,
                    next_address: k2.1,
                    next_mode,
                    overlap_bytes,
                    needs_isa_review,
                });
            }
        }
    }

    report
}

fn find_owning_function<'a>(
    funcs: &'a [&'a FunctionBoundary],
    addr: u32,
) -> Option<&'a FunctionBoundary> {
    let idx = funcs.partition_point(|f| f.address <= addr);
    if idx == 0 {
        return None;
    }
    let cand = funcs[idx - 1];
    if let Some(sz) = cand.size {
        if addr < cand.address.saturating_add(sz) {
            return Some(cand);
        }
    }
    Some(cand)
}

/// Map `target_file_offset -> resolved_target_file_offset` for `R_ARM_ABS32` (type 2) internal relocs.
fn build_cro_internal_reloc_map(cro: &CroModule) -> HashMap<u32, u32> {
    let mut map = HashMap::with_capacity(cro.internal_relocations.len());
    for rel in &cro.internal_relocations {
        if rel.reloc_type != 2 || !rel.target.is_valid() {
            continue;
        }
        let tseg_idx = rel.target.segment_index() as usize;
        let sseg_idx = rel.aux as usize;
        let (Some(tseg), Some(sseg)) = (cro.segments.get(tseg_idx), cro.segments.get(sseg_idx))
        else {
            continue;
        };
        let slot_file_off = tseg.offset.saturating_add(rel.target.offset());
        let resolved = (sseg.offset as i64).saturating_add(rel.addend as i64);
        if resolved >= 0 {
            map.insert(slot_file_off, resolved as u32);
        }
    }
    map
}

fn recover_site_in_code_bin(
    site: &SwitchCandidate,
    image: &GameImage,
    funcs: &[&FunctionBoundary],
) -> std::result::Result<JumpTable, UnresolvedSwitchSite> {
    let owner = find_owning_function(funcs, site.address);
    let fn_addr = owner.map(|f| f.address);
    let fn_sym = owner.and_then(|f| f.symbol.clone());

    let read_word = |addr: u32| image.code_bin.read_u32(addr);
    let min_scan = fn_addr
        .unwrap_or(image.code_bin.text.vaddr)
        .max(image.code_bin.text.vaddr);

    // Special case (Step 3a): CRT/library `add pc, pc, r12, lsl #2` (`0xE08FF10C`) helper
    // preceded by `and rX, rX, #mask` + `subs r12, rX, #sub_imm` + `bhs dispatch`.
    if site.encoding == JumpTableEncoding::ArmBranchTable && site.word == 0xE08F_F10C {
        if let Some(jt) = recover_add_pc_r12_branch_table(
            "main",
            fn_addr.unwrap_or(site.address),
            site.address,
            min_scan,
            &read_word,
            &|t| image.code_bin.contains_text_vaddr(t & !1),
        ) {
            return Ok(jt);
        }
    }

    let bound = recover_bound_check(site.address, site.word, min_scan, &read_word);
    let Some(entry_count) = bound else {
        return Err(UnresolvedSwitchSite {
            module: site.module.clone(),
            function_address: fn_addr,
            function_symbol: fn_sym,
            dispatch_address: site.address,
            encoding: site.encoding,
            word: site.word,
            recovered_bound: None,
            reason: "no preceding cmp/bound check found for index register".to_string(),
        });
    };

    if entry_count == 0 || entry_count > 4096 {
        return Err(UnresolvedSwitchSite {
            module: site.module.clone(),
            function_address: fn_addr,
            function_symbol: fn_sym,
            dispatch_address: site.address,
            encoding: site.encoding,
            word: site.word,
            recovered_bound: Some(entry_count),
            reason: format!("implausible recovered bound: {entry_count}"),
        });
    }

    let table_address = site.address.saturating_add(8);
    let table_end = table_address.saturating_add(entry_count.saturating_mul(4));
    let mut targets = Vec::with_capacity(entry_count as usize);

    for i in 0..entry_count {
        let slot_addr = table_address.saturating_add(i.saturating_mul(4));
        let Some(raw) = read_word(slot_addr) else {
            return Err(UnresolvedSwitchSite {
                module: site.module.clone(),
                function_address: fn_addr,
                function_symbol: fn_sym,
                dispatch_address: site.address,
                encoding: site.encoding,
                word: site.word,
                recovered_bound: Some(entry_count),
                reason: format!("table slot {i} at 0x{slot_addr:08X} out of code.bin bounds"),
            });
        };

        let target = match site.encoding {
            JumpTableEncoding::ArmAbs32 => raw,
            JumpTableEncoding::ArmBranchTable => match decode_arm_branch(slot_addr, raw) {
                Some(t) => t,
                None => {
                    return Err(UnresolvedSwitchSite {
                        module: site.module.clone(),
                        function_address: fn_addr,
                        function_symbol: fn_sym,
                        dispatch_address: site.address,
                        encoding: site.encoding,
                        word: site.word,
                        recovered_bound: Some(entry_count),
                        reason: format!(
                            "branch-table slot {i} at 0x{slot_addr:08X} is not an ARM B instruction (0x{raw:08X})"
                        ),
                    });
                }
            },
            _ => raw,
        };

        let aligned_target = target & !1;
        if !image.code_bin.contains_text_vaddr(aligned_target)
            || (aligned_target >= table_address && aligned_target < table_end)
        {
            return Err(UnresolvedSwitchSite {
                module: site.module.clone(),
                function_address: fn_addr,
                function_symbol: fn_sym,
                dispatch_address: site.address,
                encoding: site.encoding,
                word: site.word,
                recovered_bound: Some(entry_count),
                reason: format!(
                    "target[{i}] = 0x{target:08X} outside code.bin .text or overlaps table"
                ),
            });
        }
        targets.push(target);
    }

    Ok(JumpTable {
        module: "main".to_string(),
        function_address: fn_addr.unwrap_or(site.address),
        dispatch_address: site.address,
        table_address,
        entry_count,
        encoding: site.encoding,
        targets,
        verified: false,
        source: "eonrs-atlas:recovery-v1".to_string(),
    })
}

fn recover_site_in_cro(
    site: &SwitchCandidate,
    cro: &CroModule,
    reloc_map: &HashMap<u32, u32>,
    funcs: &[&FunctionBoundary],
) -> std::result::Result<JumpTable, UnresolvedSwitchSite> {
    let owner = find_owning_function(funcs, site.address);
    let fn_addr = owner.map(|f| f.address);
    let fn_sym = owner.and_then(|f| f.symbol.clone());

    let text_base = cro.text_segment().map(|s| s.offset).unwrap_or(0);
    let read_word = |addr: u32| cro.read_u32(addr);
    let min_scan = fn_addr.unwrap_or(text_base).max(text_base);

    let bound = recover_bound_check(site.address, site.word, min_scan, &read_word);
    let Some(entry_count) = bound else {
        return Err(UnresolvedSwitchSite {
            module: site.module.clone(),
            function_address: fn_addr,
            function_symbol: fn_sym,
            dispatch_address: site.address,
            encoding: site.encoding,
            word: site.word,
            recovered_bound: None,
            reason: "no preceding cmp/bound check found for index register".to_string(),
        });
    };

    if entry_count == 0 || entry_count > 4096 {
        return Err(UnresolvedSwitchSite {
            module: site.module.clone(),
            function_address: fn_addr,
            function_symbol: fn_sym,
            dispatch_address: site.address,
            encoding: site.encoding,
            word: site.word,
            recovered_bound: Some(entry_count),
            reason: format!("implausible recovered bound: {entry_count}"),
        });
    }

    let table_address = site.address.saturating_add(8);
    let table_end = table_address.saturating_add(entry_count.saturating_mul(4));
    let mut targets = Vec::with_capacity(entry_count as usize);

    for i in 0..entry_count {
        let slot_addr = table_address.saturating_add(i.saturating_mul(4));
        let target = match site.encoding {
            JumpTableEncoding::ArmAbs32 => {
                if let Some(&relocated) = reloc_map.get(&slot_addr) {
                    relocated
                } else {
                    return Err(UnresolvedSwitchSite {
                        module: site.module.clone(),
                        function_address: fn_addr,
                        function_symbol: fn_sym,
                        dispatch_address: site.address,
                        encoding: site.encoding,
                        word: site.word,
                        recovered_bound: Some(entry_count),
                        reason: format!(
                            "missing CRO internal R_ARM_ABS32 relocation for slot {i} at 0x{slot_addr:08X}"
                        ),
                    });
                }
            }
            JumpTableEncoding::ArmBranchTable => {
                let Some(raw) = read_word(slot_addr) else {
                    return Err(UnresolvedSwitchSite {
                        module: site.module.clone(),
                        function_address: fn_addr,
                        function_symbol: fn_sym,
                        dispatch_address: site.address,
                        encoding: site.encoding,
                        word: site.word,
                        recovered_bound: Some(entry_count),
                        reason: format!("slot {i} at 0x{slot_addr:08X} out of CRO bounds"),
                    });
                };
                match decode_arm_branch(slot_addr, raw) {
                    Some(t) => t,
                    None => {
                        return Err(UnresolvedSwitchSite {
                            module: site.module.clone(),
                            function_address: fn_addr,
                            function_symbol: fn_sym,
                            dispatch_address: site.address,
                            encoding: site.encoding,
                            word: site.word,
                            recovered_bound: Some(entry_count),
                            reason: format!(
                                "branch-table slot {i} at 0x{slot_addr:08X} is not an ARM B instruction"
                            ),
                        });
                    }
                }
            }
            _ => 0,
        };

        let aligned_target = target & !1;
        if !cro.contains_text_offset(aligned_target)
            || (aligned_target >= table_address && aligned_target < table_end)
        {
            return Err(UnresolvedSwitchSite {
                module: site.module.clone(),
                function_address: fn_addr,
                function_symbol: fn_sym,
                dispatch_address: site.address,
                encoding: site.encoding,
                word: site.word,
                recovered_bound: Some(entry_count),
                reason: format!(
                    "target[{i}] = 0x{target:08X} outside CRO .text or overlaps table"
                ),
            });
        }
        targets.push(target);
    }

    Ok(JumpTable {
        module: cro.name.clone(),
        function_address: fn_addr.unwrap_or(site.address),
        dispatch_address: site.address,
        table_address,
        entry_count,
        encoding: site.encoding,
        targets,
        verified: false,
        source: "eonrs-atlas:recovery-v1".to_string(),
    })
}

/// Backward-scan up to 24 instructions before `dispatch_addr` for the switch bound check on `rm`.
fn recover_bound_check<F>(
    dispatch_addr: u32,
    dispatch_word: u32,
    min_addr: u32,
    read_word: &F,
) -> Option<u32>
where
    F: Fn(u32) -> Option<u32> + ?Sized,
{
    let cond = dispatch_word >> 28;
    let rm = dispatch_word & 0xF;
    let floor = min_addr.max(dispatch_addr.saturating_sub(24 * 4));

    // Only CC/LO (0x3: unsigned <) and LS (0x9: unsigned <=) carry a direct cmp bound.
    let add_one = match cond {
        0x3 => 0u32, // CC/LO: index < N  => N entries
        0x9 => 1u32, // LS:    index <= N => N+1 entries
        _ => return None,
    };

    let mut addr = dispatch_addr;
    while addr >= floor.saturating_add(4) {
        addr -= 4;
        let w = read_word(addr)?;
        let w_cond = w >> 28;

        // 1. `cmp rm, #imm` (ARM data-processing immediate, opcode=1010, S=1, Rd=0)
        if w_cond == 0xE && (w & 0x0FFF_F000) == (0x0350_0000 | (rm << 16)) {
            let imm = decode_arm_imm12(w & 0xFFF);
            return imm.checked_add(add_one);
        }

        // 2. `cmp rm, rn` (register compare, no shift)
        if w_cond == 0xE && (w & 0x0FFF_FFF0) == (0x0150_0000 | (rm << 16)) {
            let rn = w & 0xF;
            if let Some(imm) = find_const_load(addr, rn, floor, read_word) {
                return imm.checked_add(add_one);
            }
            return None;
        }

        // Stop if we hit a branch or another flag-setting instruction.
        if is_branch_or_flag_clobber(w) {
            return None;
        }
    }
    None
}

/// Look backward up to 8 instructions for `mov rn, #imm` or `ldr rn, [pc, #off]`.
fn find_const_load<F>(cmp_addr: u32, rn: u32, min_addr: u32, read_word: &F) -> Option<u32>
where
    F: Fn(u32) -> Option<u32> + ?Sized,
{
    let floor = min_addr.max(cmp_addr.saturating_sub(8 * 4));
    let mut addr = cmp_addr;
    while addr >= floor.saturating_add(4) {
        addr -= 4;
        let w = read_word(addr)?;
        if (w >> 28) != 0xE {
            continue;
        }
        // `mov rn, #imm`
        if (w & 0x0FEF_F000) == (0x03A0_0000 | (rn << 12)) {
            return Some(decode_arm_imm12(w & 0xFFF));
        }
        // `ldr rn, [pc, #+/-imm12]`
        if (w & 0x0F7F_F000) == (0x051F_0000 | (rn << 12)) {
            let u_bit = (w >> 23) & 1;
            let off = w & 0xFFF;
            let pc = addr.saturating_add(8);
            let lit_addr = if u_bit == 1 {
                pc.saturating_add(off)
            } else {
                pc.saturating_sub(off)
            };
            return read_word(lit_addr);
        }
        // Stop on branch.
        let op27_25 = (w >> 25) & 0x7;
        if op27_25 == 0b101 {
            return None;
        }
    }
    None
}

fn decode_arm_imm12(imm12: u32) -> u32 {
    let rot = ((imm12 >> 8) & 0xF) * 2;
    (imm12 & 0xFF).rotate_right(rot)
}

fn decode_arm_branch(pc_addr: u32, word: u32) -> Option<u32> {
    if (word & 0x0F00_0000) != 0x0A00_0000 {
        return None;
    }
    let imm24 = word & 0x00FF_FFFF;
    let signed = if (imm24 & 0x0080_0000) != 0 {
        (imm24 | 0xFF00_0000) as i32
    } else {
        imm24 as i32
    };
    let target = (pc_addr as i64) + 8 + ((signed as i64) << 2);
    u32::try_from(target).ok()
}

fn is_branch_or_flag_clobber(w: u32) -> bool {
    let op27_25 = (w >> 25) & 0x7;
    // B / BL
    if op27_25 == 0b101 {
        return true;
    }
    // BX / BLX Rm
    if (w & 0x0FFF_FFD0) == 0x012F_FF10 {
        return true;
    }
    // Data-processing with S=1 (bit 20) sets CPSR flags (excluding MSR/MRS/SWP/mul/etc. edge cases).
    if op27_25 == 0b001 && ((w >> 20) & 1) == 1 {
        return true;
    }
    if op27_25 == 0b000 && ((w >> 20) & 1) == 1 {
        // Distinguish normal ALU register ops from halfword loads/stores (bits 7 & 4 both 1).
        let is_extra_ldst = ((w >> 7) & 1) == 1 && ((w >> 4) & 1) == 1;
        if !is_extra_ldst {
            return true;
        }
    }
    false
}

/// Special-case recovery for the ARM C-library `add pc, pc, r12, lsl #2` (`0xE08FF10C`)
/// branch-table helper (`and rX, rX, #mask`; `subs r12, rX, #sub_imm`; `bhs dispatch`;
/// `...`; `add pc, pc, r12, lsl #2`; `nop`; `b case0`; ...; `[caseN fall-through]`).
fn recover_add_pc_r12_branch_table<F, V>(
    module: &str,
    fn_addr: u32,
    dispatch_addr: u32,
    min_addr: u32,
    read_word: &F,
    in_text: &V,
) -> Option<JumpTable>
where
    F: Fn(u32) -> Option<u32> + ?Sized,
    V: Fn(u32) -> bool,
{
    // Confirm `dispatch_addr + 4` is ARM `nop` (`mov r0, r0` = 0xE1A0_0000).
    if read_word(dispatch_addr.saturating_add(4))? != 0xE1A0_0000 {
        return None;
    }

    let floor = min_addr.max(dispatch_addr.saturating_sub(8 * 4));
    let mut sub_imm: Option<u32> = None;
    let mut src_reg: Option<u32> = None;
    let mut bhs_seen = false;
    let mut mask_imm: Option<u32> = None;

    let mut addr = dispatch_addr;
    while addr >= floor.saturating_add(4) {
        addr -= 4;
        let w = read_word(addr)?;

        // `bhs dispatch_addr` (cond = 0x2 CS/HS, B = 0x0A00_0000)
        if (w >> 24) == 0x2A {
            if decode_arm_branch(addr, w) == Some(dispatch_addr) {
                bhs_seen = true;
                continue;
            }
        }

        // `subs r12, rX, #imm` (0xE25X_C... where Rd=12)
        if sub_imm.is_none() && (w & 0xFFF0_F000) == 0xE250_C000 {
            src_reg = Some((w >> 16) & 0xF);
            sub_imm = Some(decode_arm_imm12(w & 0xFFF));
            continue;
        }

        // `and rX, rX, #mask`
        if let Some(rx) = src_reg {
            if (w & 0xFFFF_F000) == (0xE200_0000 | (rx << 16) | (rx << 12)) {
                mask_imm = Some(decode_arm_imm12(w & 0xFFF));
                break;
            }
        }
    }

    if !bhs_seen {
        return None;
    }
    let sub_imm = sub_imm?;
    let mask = mask_imm?;
    // Mask must be of the form (2^k - 1) and greater than or equal to sub_imm.
    let upper_exclusive = mask.checked_add(1)?;
    if upper_exclusive <= sub_imm {
        return None;
    }
    let entry_count = upper_exclusive - sub_imm;
    if entry_count == 0 || entry_count > 64 {
        return None;
    }

    let table_address = dispatch_addr.saturating_add(8);
    let mut targets = Vec::with_capacity(entry_count as usize);

    for i in 0..entry_count {
        let slot_addr = table_address.saturating_add(i.saturating_mul(4));
        let w = read_word(slot_addr)?;
        let target = if (w >> 24) == 0xEA {
            decode_arm_branch(slot_addr, w)?
        } else if i + 1 == entry_count {
            // Final slot falls directly into the last case handler in-place.
            slot_addr
        } else {
            return None;
        };
        if !in_text(target) {
            return None;
        }
        targets.push(target);
    }

    Some(JumpTable {
        module: module.to_string(),
        function_address: fn_addr,
        dispatch_address: dispatch_addr,
        table_address,
        entry_count,
        encoding: JumpTableEncoding::ArmBranchTable,
        targets,
        verified: true,
        source: "eonrs-atlas:recovery-v1:add-pc-r12-helper".to_string(),
    })
}

/// Step 3(b) double-checked: For each `[ISA REVIEW]` symbol, verify whether anything in
/// `code.bin` (ARM `B`/`BL`/`BLX`, Thumb `BL`/`BLX`, `.rodata` vtable slots) or `static.crs`
/// actually reaches it.
/// - If reachable as ARM (`BL` / even vtable pointer): keep `IsaMode::Arm`.
/// - If reachable as Thumb (`BLX` / odd vtable pointer) and decodes cleanly: relabel `IsaMode::Thumb`.
/// - If nothing reaches it: mark `IsaMode::DataOrPadding` (not a function).
pub fn review_and_relabel_isa_symbols(
    image: &GameImage,
    atlas: &mut AtlasData,
    overlaps: &OverlapResolutionReport,
) -> IsaReviewReport {
    let mut report = IsaReviewReport::default();

    let candidates: Vec<&OverlapResolution> = overlaps
        .resolutions
        .iter()
        .filter(|r| r.needs_isa_review)
        .collect();
    if candidates.is_empty() {
        return report;
    }

    // Collect `main` target addresses to scan in a single fast pass over code.bin + static.crs.
    let mut target_addrs: HashMap<u32, (usize, usize, usize, bool)> = HashMap::new();
    // value tuple: (direct_branch_refs, vtable_refs, crs_export_refs, has_thumb_entry_ref)
    for res in &candidates {
        if res.module.eq_ignore_ascii_case("main") {
            target_addrs.insert(res.first_address, (0, 0, 0, false));
        }
    }

    if !target_addrs.is_empty() {
        let text = image.code_bin.text_bytes();
        let text_base = image.code_bin.text.vaddr;

        // 1. Scan ARM B / BL / BLX imm in code.bin .text.
        for (idx, chunk) in text.chunks_exact(4).enumerate() {
            let pc = text_base.saturating_add((idx as u32).saturating_mul(4));
            let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let cond = w >> 28;
            if cond != 0xF && ((w >> 25) & 7) == 5 {
                let imm = w & 0x00FF_FFFF;
                let signed = if (imm & 0x0080_0000) != 0 {
                    (imm | 0xFF00_0000) as i32
                } else {
                    imm as i32
                };
                let tgt = ((pc as i64) + 8 + ((signed as i64) << 2)) as u32;
                if let Some(entry) = target_addrs.get_mut(&tgt) {
                    entry.0 += 1;
                }
            } else if (w >> 25) == 0b1111_101 {
                // ARM BLX imm -> Thumb target
                let imm = w & 0x00FF_FFFF;
                let signed = if (imm & 0x0080_0000) != 0 {
                    (imm | 0xFF00_0000) as i32
                } else {
                    imm as i32
                };
                let h = ((w >> 24) & 1) as i64;
                let tgt = ((pc as i64) + 8 + ((signed as i64) << 2) + (h << 1)) as u32;
                if let Some(entry) = target_addrs.get_mut(&tgt) {
                    entry.0 += 1;
                    entry.3 = true;
                }
            }
        }

        // 2. Scan Thumb 32-bit BL / BLX pairs in code.bin .text.
        if text.len() >= 4 {
            let mut i = 0usize;
            while i + 4 <= text.len() {
                let hw1 = u16::from_le_bytes([text[i], text[i + 1]]);
                let hw2 = u16::from_le_bytes([text[i + 2], text[i + 3]]);
                if (hw1 & 0xF800) == 0xF000
                    && ((hw2 & 0xF800) == 0xF800 || (hw2 & 0xF800) == 0xE800)
                {
                    let mut off = (((hw1 & 0x7FF) as i32) << 12) | (((hw2 & 0x7FF) as i32) << 1);
                    if (off & 0x40_0000) != 0 {
                        off -= 0x80_0000;
                    }
                    let pc = text_base.saturating_add(i as u32);
                    let is_blx = (hw2 & 0xF800) == 0xE800;
                    let tgt = if is_blx {
                        ((((pc + 4) & !3) as i64) + (off as i64)) as u32
                    } else {
                        ((pc as i64) + 4 + (off as i64)) as u32
                    };
                    if let Some(entry) = target_addrs.get_mut(&tgt) {
                        entry.0 += 1;
                        if !is_blx {
                            entry.3 = true;
                        }
                    }
                }
                i += 2;
            }
        }

        // 3. Scan `.rodata` for real vtable function-pointer arrays: the adjacent slot must
        //    point to a known `main` function start in `atlas` (excluding the `[ISA REVIEW]`
        //    candidates themselves), which eliminates coincidental UTF-16LE ASCII pairs
        //    (e.g. `0x00200064` = "d ") whose neighbors also fall numerically inside `.text`.
        let rodata = image.code_bin.rodata_bytes();
        let ro_words: Vec<u32> = rodata
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let known_main_fns: std::collections::HashSet<u32> = atlas
            .functions
            .iter()
            .filter(|((m, a), f)| {
                m.eq_ignore_ascii_case("main")
                    && !target_addrs.contains_key(a)
                    && f.size.unwrap_or(0) >= 4
            })
            .map(|((_, a), _)| *a)
            .collect();
        let is_utf16_ascii_pair = |w: u32| -> bool {
            let lo = w & 0xFFFF;
            let hi = w >> 16;
            (0x20..=0x7E).contains(&lo) && (0x20..=0x7E).contains(&hi)
        };
        let is_known_fn_ptr = |w: u32| -> bool {
            let aligned = w & !1;
            !is_utf16_ascii_pair(w) && known_main_fns.contains(&aligned)
        };
        for (idx, &w) in ro_words.iter().enumerate() {
            let aligned = w & !1;
            if let Some(entry) = target_addrs.get_mut(&aligned) {
                let prev_ok = idx > 0 && is_known_fn_ptr(ro_words[idx - 1]);
                let next_ok = idx + 1 < ro_words.len() && is_known_fn_ptr(ro_words[idx + 1]);
                if prev_ok || next_ok {
                    entry.1 += 1;
                    if (w & 1) == 1 {
                        entry.3 = true;
                    }
                }
            }
        }

        // 4. Check `static.crs` exports.
        if let Some(crs) = &image.static_crs {
            for exp in &crs.exported_named_symbols {
                if exp.target.is_valid() && exp.target.segment_index() == 0 {
                    let tgt = text_base.saturating_add(exp.target.offset());
                    if let Some(entry) = target_addrs.get_mut(&(tgt & !1)) {
                        entry.2 += 1;
                    }
                }
            }
        }
    }

    for res in candidates {
        report.total_reviewed += 1;
        let hw = read_u16_from_image(image, &res.module, res.first_address).unwrap_or(0xFFFF);
        let thumb_disasm = decode_thumb16(hw);
        let (branch_refs, vtable_refs, crs_refs, has_thumb_ref) = target_addrs
            .get(&res.first_address)
            .copied()
            .unwrap_or((0, 0, 0, false));
        let total_refs = branch_refs + vtable_refs + crs_refs;

        let (new_mode, note) = if total_refs == 0 {
            report.marked_data_or_padding += 1;
            (
                IsaMode::DataOrPadding,
                "unreachable (0 BL/BLX, 0 vtable, 0 static.crs refs); marked data/padding"
                    .to_string(),
            )
        } else if has_thumb_ref && thumb_disasm.is_some() {
            report.relabeled_to_thumb += 1;
            (
                IsaMode::Thumb,
                format!("reachable via Thumb ref ({total_refs} refs) and decodes as Thumb-1; relabeled thumb"),
            )
        } else {
            report.confirmed_arm_functions += 1;
            (
                IsaMode::Arm,
                format!("reachable as ARM function (branch={branch_refs}, vtable={vtable_refs}, crs={crs_refs}); kept arm"),
            )
        };

        if let Some(func) = atlas
            .functions
            .get_mut(&(res.module.clone(), res.first_address))
        {
            func.mode = new_mode;
        }

        report.entries.push(IsaReviewEntry {
            module: res.module.clone(),
            symbol: res.first_symbol.clone(),
            address: res.first_address,
            halfword: hw,
            thumb_disasm,
            direct_branch_refs: branch_refs,
            vtable_refs,
            crs_export_refs: crs_refs,
            new_mode,
            note,
        });
    }

    report
}

fn read_u16_from_image(image: &GameImage, module: &str, addr: u32) -> Option<u16> {
    if module.eq_ignore_ascii_case("main") {
        let vaddr = image.code_bin.text.vaddr;
        if addr >= vaddr && addr.saturating_add(2) <= image.code_bin.text_end_vaddr() {
            let off = (addr - vaddr) as usize;
            let b = image.code_bin.text_bytes().get(off..off + 2)?;
            return Some(u16::from_le_bytes([b[0], b[1]]));
        }
        return None;
    }
    let cro = image
        .cros
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(module))
        .map(|(_, v)| v)?;
    let off = addr as usize;
    let b = cro.raw_bytes.get(off..off + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

/// Minimal 16-bit Thumb-1 (ARMv6K) instruction decoder for ISA-review validation.
/// Returns `None` for 32-bit Thumb `BL`/`BLX` halfwords (`0xE800..=0xFFFF`) or undefined opcodes.
pub fn decode_thumb16(hw: u16) -> Option<String> {
    let top5 = hw >> 11;
    match top5 {
        // Shift by immediate: LSLS / LSRS / ASRS Rd, Rm, #imm5
        0b00000 => {
            let rd = hw & 7;
            let rm = (hw >> 3) & 7;
            let imm5 = (hw >> 6) & 0x1F;
            if imm5 == 0 {
                Some(format!("movs r{rd}, r{rm}"))
            } else {
                Some(format!("lsls r{rd}, r{rm}, #{imm5}"))
            }
        }
        0b00001 => {
            let rd = hw & 7;
            let rm = (hw >> 3) & 7;
            let imm5 = (hw >> 6) & 0x1F;
            let amt = if imm5 == 0 { 32 } else { imm5 };
            Some(format!("lsrs r{rd}, r{rm}, #{amt}"))
        }
        0b00010 => {
            let rd = hw & 7;
            let rm = (hw >> 3) & 7;
            let imm5 = (hw >> 6) & 0x1F;
            let amt = if imm5 == 0 { 32 } else { imm5 };
            Some(format!("asrs r{rd}, r{rm}, #{amt}"))
        }
        // Add/subtract register or 3-bit immediate
        0b00011 => {
            let rd = hw & 7;
            let rn = (hw >> 3) & 7;
            let rm_imm = (hw >> 6) & 7;
            match (hw >> 9) & 3 {
                0 => Some(format!("adds r{rd}, r{rn}, r{rm_imm}")),
                1 => Some(format!("subs r{rd}, r{rn}, r{rm_imm}")),
                2 => Some(format!("adds r{rd}, r{rn}, #{rm_imm}")),
                _ => Some(format!("subs r{rd}, r{rn}, #{rm_imm}")),
            }
        }
        // Move / Compare / Add / Sub 8-bit immediate
        0b00100 => Some(format!("movs r{}, #0x{:X}", (hw >> 8) & 7, hw & 0xFF)),
        0b00101 => Some(format!("cmp r{}, #0x{:X}", (hw >> 8) & 7, hw & 0xFF)),
        0b00110 => Some(format!("adds r{}, #0x{:X}", (hw >> 8) & 7, hw & 0xFF)),
        0b00111 => Some(format!("subs r{}, #0x{:X}", (hw >> 8) & 7, hw & 0xFF)),
        // Data-processing / special / LDR literal
        0b01000 => {
            if (hw & 0xFC00) == 0x4000 {
                const OPS: [&str; 16] = [
                    "ands", "eors", "lsls", "lsrs", "asrs", "adcs", "sbcs", "rors", "tst", "negs",
                    "cmp", "cmn", "orrs", "muls", "bics", "mvns",
                ];
                let op = ((hw >> 6) & 0xF) as usize;
                let rd = hw & 7;
                let rm = (hw >> 3) & 7;
                Some(format!("{} r{rd}, r{rm}", OPS[op]))
            } else {
                let op = (hw >> 8) & 3;
                let h1 = (hw >> 7) & 1;
                let h2 = (hw >> 6) & 1;
                let rm = ((h2 << 3) | ((hw >> 3) & 7)) as u8;
                let rd = ((h1 << 3) | (hw & 7)) as u8;
                match op {
                    0 => Some(format!("add r{rd}, r{rm}")),
                    1 => Some(format!("cmp r{rd}, r{rm}")),
                    2 => Some(format!("mov r{rd}, r{rm}")),
                    3 => {
                        if h1 == 0 {
                            Some(format!("bx r{rm}"))
                        } else {
                            Some(format!("blx r{rm}"))
                        }
                    }
                    _ => None,
                }
            }
        }
        0b01001 => Some(format!("ldr r{}, [pc, #0x{:X}]", (hw >> 8) & 7, (hw & 0xFF) * 4)),
        0b01010..=0b10011 => Some(format!("thumb_ldst 0x{hw:04X}")),
        0b10100 => Some(format!("add r{}, pc, #0x{:X}", (hw >> 8) & 7, (hw & 0xFF) * 4)),
        0b10101 => Some(format!("add r{}, sp, #0x{:X}", (hw >> 8) & 7, (hw & 0xFF) * 4)),
        0b10110 | 0b10111 => {
            // Misc 16-bit (ADD/SUB SP, SXTH/UXTH, PUSH/POP, REV, CPS, BKPT)
            let op8 = (hw >> 8) & 0xFF;
            if op8 == 0xB0 || op8 == 0xB2 || op8 == 0xB4 || op8 == 0xB5 || op8 == 0xB6
                || op8 == 0xBA || op8 == 0xBC || op8 == 0xBD || op8 == 0xBE
            {
                Some(format!("thumb_misc 0x{hw:04X}"))
            } else {
                None
            }
        }
        0b11000 => Some(format!("stmia r{}!, {{...}}", (hw >> 8) & 7)),
        0b11001 => Some(format!("ldmia r{}!, {{...}}", (hw >> 8) & 7)),
        0b11010 | 0b11011 => {
            let cond = (hw >> 8) & 0xF;
            if cond == 0xE {
                None // Permanently undefined (UDF)
            } else if cond == 0xF {
                Some(format!("svc #0x{:02X}", hw & 0xFF))
            } else {
                Some(format!("b<cond={cond:X}> #0x{:02X}", hw & 0xFF))
            }
        }
        0b11100 => Some(format!("b #0x{:03X}", hw & 0x7FF)),
        // 0b11101..=0b11111 (0xE800..=0xFFFF) are 32-bit Thumb BL/BLX prefixes/suffixes or undefined.
        _ => None,
    }
}

/// Step 3(c): Re-measure each truncated symbol directly from `code.bin` / CRO `.text` bytes
/// rather than relying on `atlas.sqlite3`'s `guest_bytes_est`.
pub fn remeasure_truncated_symbols(
    image: &GameImage,
    atlas: &AtlasData,
    jump_tables: &[JumpTable],
) -> Vec<TruncatedSymbolMeasurement> {
    let by_sym: HashMap<&str, &FunctionBoundary> = atlas
        .functions
        .values()
        .filter_map(|f| f.symbol.as_deref().map(|s| (s, f)))
        .collect();

    // Group sorted function starts per module so we know the next symbol address as an upper cap.
    let mut starts_by_mod: HashMap<String, Vec<u32>> = HashMap::new();
    for f in atlas.functions.values() {
        starts_by_mod
            .entry(f.module.to_ascii_lowercase())
            .or_default()
            .push(f.address);
    }
    for v in starts_by_mod.values_mut() {
        v.sort_unstable();
        v.dedup();
    }

    // Group recovered jump tables by `(module_lower, function_address)`.
    let mut jts_by_fn: HashMap<(String, u32), Vec<&JumpTable>> = HashMap::new();
    for jt in jump_tables {
        jts_by_fn
            .entry((jt.module.to_ascii_lowercase(), jt.function_address))
            .or_default()
            .push(jt);
    }

    let mut results = Vec::with_capacity(atlas.truncated_symbols.len());

    for sym in &atlas.truncated_symbols {
        let Some(func) = by_sym.get(sym.as_str()) else {
            continue;
        };
        let mod_key = func.module.to_ascii_lowercase();
        let next_sym = starts_by_mod.get(&mod_key).and_then(|v| {
            let idx = v.partition_point(|&a| a <= func.address);
            v.get(idx).copied()
        });
        let fn_jts = jts_by_fn
            .get(&(mod_key.clone(), func.address))
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let (text_end, read_word): (u32, Box<dyn Fn(u32) -> Option<u32> + '_>) =
            if mod_key == "main" {
                (
                    image.code_bin.text_end_vaddr(),
                    Box::new(|a| image.code_bin.read_u32(a)),
                )
            } else if let Some((_, cro)) = image
                .cros
                .iter()
                .find(|(k, _)| k.to_ascii_lowercase() == mod_key)
            {
                let end = cro
                    .text_segment()
                    .map(|s| s.offset.saturating_add(s.size))
                    .unwrap_or(0);
                (end, Box::new(move |a| cro.read_u32(a)))
            } else {
                continue;
            };

        let hard_cap = next_sym
            .map(|n| n.min(text_end))
            .unwrap_or_else(|| func.address.saturating_add(0x20000).min(text_end));

        let (code_bytes, total_bytes, term) =
            measure_arm_function_bytes(func.address, hard_cap, fn_jts, &*read_word);

        let delta = func.size.map(|est| total_bytes as i64 - est as i64);
        results.push(TruncatedSymbolMeasurement {
            symbol: sym.clone(),
            module: func.module.clone(),
            address: func.address,
            atlas_est_bytes: func.size,
            measured_code_bytes: code_bytes,
            measured_total_bytes: total_bytes,
            delta_vs_atlas: delta,
            terminator: term,
        });
    }

    results
}

fn measure_arm_function_bytes<F>(
    start: u32,
    hard_cap: u32,
    fn_jts: &[&JumpTable],
    read_word: &F,
) -> (u32, u32, String)
where
    F: Fn(u32) -> Option<u32> + ?Sized,
{
    let mut max_code_end = start.saturating_add(4);
    let mut max_lit_end = start;
    // Include both the jump-table slots themselves AND all intra-function switch targets!
    for jt in fn_jts {
        let tbl_end = jt
            .table_address
            .saturating_add(jt.entry_count.saturating_mul(4));
        if jt.table_address >= start && tbl_end <= hard_cap {
            max_lit_end = max_lit_end.max(tbl_end);
        }
        for &t in &jt.targets {
            let aligned = t & !1;
            if aligned >= start && aligned < hard_cap {
                max_code_end = max_code_end.max(aligned.saturating_add(4));
            }
        }
    }

    let mut pc = start;
    let mut last_term = "atlas_cap".to_string();

    while pc.saturating_add(4) <= hard_cap {
        let Some(w) = read_word(pc) else {
            break;
        };
        let next_pc = pc.saturating_add(4);
        let cond = w >> 28;

        // Track PC-relative LDR literal pool loads: `ldr{cond} rt, [pc, #+/-imm12]`
        if cond != 0xF && (w & 0x0E5F_0000) == 0x041F_0000 {
            let u_bit = (w >> 23) & 1;
            let off = w & 0xFFF;
            let lit = if u_bit == 1 {
                pc.saturating_add(8).saturating_add(off)
            } else {
                pc.saturating_add(8).saturating_sub(off)
            };
            if lit >= start && lit.saturating_add(4) <= hard_cap {
                max_lit_end = max_lit_end.max(lit.saturating_add(4));
            }
        }
        // Track VFP PC-relative VLDR literal pool loads: `vldr{cond} s/d, [pc, #+/-imm8*4]`
        if cond != 0xF && (w & 0x0F3F_0E00) == 0x0D1F_0A00 {
            let u_bit = (w >> 23) & 1;
            let off = (w & 0xFF) * 4;
            let is_double = ((w >> 8) & 1) == 1;
            let lit = if u_bit == 1 {
                pc.saturating_add(8).saturating_add(off)
            } else {
                pc.saturating_add(8).saturating_sub(off)
            };
            let lit_end = lit.saturating_add(if is_double { 8 } else { 4 });
            if lit >= start && lit_end <= hard_cap {
                max_lit_end = max_lit_end.max(lit_end);
            }
        }

        // Track forward internal `B` / `B{cond}` targets (not `BL`).
        if cond != 0xF && (w & 0x0F00_0000) == 0x0A00_0000 {
            if let Some(tgt) = decode_arm_branch(pc, w) {
                if tgt > pc && tgt < hard_cap {
                    max_code_end = max_code_end.max(tgt.saturating_add(4));
                }
            }
        }

        // Only cut early on a true function return (`bx lr`, `pop {..., pc}`, `mov pc, lr`,
        // `ldr pc, [sp], #imm`) OR an external tail-call `b` (never on an internal/backward loop `b`),
        // AND ONLY if the bytes after the cut + literal pool are clearly another function's
        // entry prologue (e.g. `push {..., lr}` / `str lr, [sp, #-4]!`) or the end of `hard_cap`.
        let term_kind = if cond == 0xE {
            if w == 0xE12F_FF1E {
                Some("bx lr")
            } else if w == 0xE1A0_F00E {
                Some("mov pc, lr")
            } else if (w & 0x0FFF_8000) == 0x08BD_8000 {
                Some("pop {..., pc}")
            } else if (w & 0x0FFF_F000) == 0x049D_F000 {
                Some("ldr pc, [sp], #imm")
            } else if (w & 0x0F00_0000) == 0x0A00_0000 {
                // External tail-call ONLY: target must be strictly outside `[start, hard_cap)`.
                match decode_arm_branch(pc, w) {
                    Some(tgt) if tgt < start || tgt >= hard_cap => Some("b (tail-call)"),
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
        };

        if let Some(kind) = term_kind {
            last_term = kind.to_string();
            if next_pc >= max_code_end {
                let candidate_end = next_pc.max(max_lit_end);
                // Accept cut if we've reached the end (or within 2B alignment pad) OR if the next word
                // is clearly a new ARM function prologue (`push {..., lr}` / `str lr, [sp, #-4]!`).
                let at_end = candidate_end.saturating_add(3) >= hard_cap;
                let next_is_prologue = read_word(candidate_end).is_some_and(is_arm_prologue);
                if at_end || next_is_prologue {
                    let code_bytes = next_pc.saturating_sub(start);
                    let total_bytes = candidate_end.saturating_sub(start);
                    return (code_bytes, total_bytes, kind.to_string());
                }
            }
        }

        pc = next_pc;
    }

    let code_bytes = pc.saturating_sub(start);
    let total_bytes = pc.max(max_lit_end).saturating_sub(start);
    (code_bytes, total_bytes, last_term)
}

fn is_arm_prologue(w: u32) -> bool {
    // `stmdb sp!, {..., lr}` (`push {..., lr}`: 0xE92D_4xxx or 0xE92D_5xxx)
    (w & 0xFFFF_4000) == 0xE92D_4000 || w == 0xE52D_E004
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{AtlasData, FunctionBoundary, VerificationStatus};

    #[test]
    fn recovers_armcc_cmp_ldrcc_bound() {
        // 0x1000: cmp r0, #5        (0xE350_0005)
        // 0x1004: ldr r6, [r5, #8]  (0xE595_6008)
        // 0x1008: ldrcc pc, [pc, r0, lsl #2] (0x379F_F100)
        let insns: HashMap<u32, u32> = HashMap::from([
            (0x1000, 0xE350_0005),
            (0x1004, 0xE595_6008),
            (0x1008, 0x379F_F100),
        ]);
        let bound = recover_bound_check(0x1008, 0x379F_F100, 0x1000, &|a| insns.get(&a).copied());
        assert_eq!(bound, Some(5));
    }

    #[test]
    fn recovers_armcc_cmp_ldrls_bound_plus_one() {
        // 0x1000: cmp r1, #4        (0xE351_0004)
        // 0x1004: ldrls pc, [pc, r1, lsl #2] (0x979F_F101)
        let insns: HashMap<u32, u32> =
            HashMap::from([(0x1000, 0xE351_0004), (0x1004, 0x979F_F101)]);
        let bound = recover_bound_check(0x1004, 0x979F_F101, 0x1000, &|a| insns.get(&a).copied());
        assert_eq!(bound, Some(5));
    }

    #[test]
    fn resolves_thumb_two_byte_overlap() {
        let mut atlas = AtlasData::default();
        atlas.upsert_function(FunctionBoundary {
            module: "main".to_string(),
            address: 0x0010_01DE,
            size: Some(4),
            mode: IsaMode::Thumb,
            symbol: Some("t_001001DE".to_string()),
            record_id: None,
            name: None,
            status: VerificationStatus::Unverified,
            body_hash: None,
        });
        atlas.upsert_function(FunctionBoundary {
            module: "main".to_string(),
            address: 0x0010_01E0,
            size: Some(28),
            mode: IsaMode::Thumb,
            symbol: Some("t_001001E0".to_string()),
            record_id: None,
            name: None,
            status: VerificationStatus::Unverified,
            body_hash: None,
        });

        let report = resolve_overlapping_intervals(&mut atlas);
        assert_eq!(report.total_resolved, 1);
        assert_eq!(report.thumb_clamped_to_2, 1);
        assert_eq!(
            atlas.functions[&("main".to_string(), 0x0010_01DE)].size,
            Some(2)
        );
    }

    #[test]
    fn recovers_add_pc_r12_helper_table() {
        // Synthetic clone of f_00183EF0 @ 0x00183F5C
        let insns: HashMap<u32, u32> = HashMap::from([
            (0x0018_3F44, 0xE204_4007), // and r4, r4, #7
            (0x0018_3F48, 0xE254_C004), // subs r12, r4, #4
            (0x0018_3F4C, 0x2A00_0002), // bhs 0x00183F5C
            (0x0018_3F50, 0xE08E_C104), // add r12, lr, r4, lsl #2
            (0x0018_3F54, 0xE8BD_4010), // pop {r4, lr}
            (0x0018_3F58, 0xE12F_FF1C), // bx r12
            (0x0018_3F5C, 0xE08F_F10C), // add pc, pc, r12, lsl #2
            (0x0018_3F60, 0xE1A0_0000), // nop
            (0x0018_3F64, 0xEA00_0004), // b 0x00183F7C
            (0x0018_3F68, 0xEA00_0004), // b 0x00183F80
            (0x0018_3F6C, 0xEAFF_FFFF), // b 0x00183F70
            (0x0018_3F70, 0xE3A0_0102), // mov r0, #0x80000000 (case 3 fallthrough)
        ]);
        let jt = recover_add_pc_r12_branch_table(
            "main",
            0x0018_3EF0,
            0x0018_3F5C,
            0x0018_3EF0,
            &|a| insns.get(&a).copied(),
            &|t| t >= 0x0010_0000 && t < 0x0057_9804,
        )
        .expect("should recover add pc, pc, r12, lsl #2 table");
        assert_eq!(jt.entry_count, 4);
        assert_eq!(
            jt.targets,
            vec![0x0018_3F7C, 0x0018_3F80, 0x0018_3F70, 0x0018_3F70]
        );
    }

    #[test]
    fn thumb16_decoder_distinguishes_valid_vs_bl_halfwords() {
        assert_eq!(decode_thumb16(0x0020).as_deref(), Some("movs r0, r4"));
        assert_eq!(decode_thumb16(0x4000).as_deref(), Some("ands r0, r0"));
        assert_eq!(decode_thumb16(0xFFA0), None);
        assert_eq!(decode_thumb16(0xFA44), None);
    }
}
