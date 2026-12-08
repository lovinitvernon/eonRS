//! Compares loaded ORAS binaries (`code.bin` + CROs) against imported Progress Atlas
//! function boundaries and jump tables to report what is covered vs what is missing.

use std::collections::{BTreeMap, BTreeSet};

use eonrs_loader::GameImage;
use serde::{Deserialize, Serialize};

use crate::jump_tables::scan_arm_switch_candidates;
use crate::schema::{AtlasData, FunctionBoundary, IsaMode, JumpTableEncoding, VerificationStatus};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IntervalStats {
    pub function_count: usize,
    pub functions_with_size: usize,
    pub functions_without_size: usize,
    pub out_of_text_range: usize,
    pub overlapping_pairs: usize,
    pub covered_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleCoverage {
    pub module: String,
    pub text_base: u32,
    pub text_bytes: u64,
    pub indexed_functions: usize,
    pub verified_functions: usize,
    pub runtime_verified_functions: usize,
    pub static_verified_functions: usize,
    pub mapped_functions: usize,
    pub arm_functions: usize,
    pub thumb_functions: usize,
    pub indexed_covered_bytes: u64,
    pub verified_covered_bytes: u64,
    pub indexed_byte_pct: f64,
    pub verified_byte_pct: f64,
    pub overlapping_indexed_pairs: usize,
    pub out_of_range_symbols: usize,
    pub imported_jump_tables: usize,
    pub detected_switch_candidates: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SwitchScanSummary {
    pub total_candidates: usize,
    pub arm_abs32_candidates: usize,
    pub arm_branch_table_candidates: usize,
    pub in_main: usize,
    pub in_cros: usize,
    pub imported_jump_tables: usize,
    pub verified_jump_tables: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverageReport {
    pub game: Option<String>,
    pub version: Option<String>,
    pub loaded_cros: usize,
    pub total_binary_modules: usize,
    pub total_text_bytes: u64,
    pub total_indexed_functions: usize,
    pub total_verified_functions: usize,
    pub total_runtime_verified: usize,
    pub total_static_verified: usize,
    pub total_mapped: usize,
    pub total_unverified: usize,
    pub arm_functions: usize,
    pub thumb_functions: usize,
    pub unknown_mode_functions: usize,
    pub verified_arm_functions: usize,
    pub verified_thumb_functions: usize,
    pub indexed_covered_bytes: u64,
    pub verified_covered_bytes: u64,
    pub uncovered_indexed_bytes: u64,
    pub uncovered_verified_bytes: u64,
    pub indexed_byte_pct: f64,
    pub verified_byte_pct: f64,
    pub overlapping_indexed_pairs: usize,
    pub out_of_range_symbols: usize,
    pub missing_size_symbols: usize,
    pub sqlite_has_jump_tables_table: bool,
    pub switch_scan: SwitchScanSummary,
    pub loaded_modules_missing_from_atlas: Vec<String>,
    pub atlas_modules_missing_from_dump: Vec<String>,
    pub modules: Vec<ModuleCoverage>,
}

/// Analyze how well `atlas` covers the loaded `image` (`code.bin` + CROs).
pub fn analyze_coverage(image: &GameImage, atlas: &AtlasData) -> CoverageReport {
    // Group Atlas functions by lowercase module key (handles CRO header casing such as DllEShop vs DllEshop).
    let mut funcs_by_mod: BTreeMap<String, Vec<&FunctionBoundary>> = BTreeMap::new();
    let mut atlas_display_names: BTreeMap<String, String> = BTreeMap::new();
    for func in atlas.functions.values() {
        let key = func.module.to_ascii_lowercase();
        atlas_display_names
            .entry(key.clone())
            .or_insert_with(|| func.module.clone());
        funcs_by_mod.entry(key).or_default().push(func);
    }

    // Group imported jump tables by lowercase module key.
    let mut jt_by_mod: BTreeMap<String, usize> = BTreeMap::new();
    for jt in &atlas.jump_tables {
        *jt_by_mod.entry(jt.module.to_ascii_lowercase()).or_insert(0) += 1;
    }

    let mut loaded_mod_keys: BTreeMap<String, String> = BTreeMap::new();
    loaded_mod_keys.insert("main".to_string(), "main".to_string());
    for name in image.cros.keys() {
        loaded_mod_keys.insert(name.to_ascii_lowercase(), name.clone());
    }

    let loaded_keys_set: BTreeSet<String> = loaded_mod_keys.keys().cloned().collect();
    let atlas_keys_set: BTreeSet<String> = funcs_by_mod.keys().cloned().collect();

    let loaded_modules_missing_from_atlas: Vec<String> = loaded_keys_set
        .difference(&atlas_keys_set)
        .filter_map(|k| loaded_mod_keys.get(k).cloned())
        .collect();
    let atlas_modules_missing_from_dump: Vec<String> = atlas_keys_set
        .difference(&loaded_keys_set)
        .filter_map(|k| atlas_display_names.get(k).cloned())
        .collect();

    let mut modules = Vec::new();
    let mut switch_scan = SwitchScanSummary {
        imported_jump_tables: atlas.jump_tables.len(),
        verified_jump_tables: atlas.jump_tables.iter().filter(|j| j.verified).count(),
        ..Default::default()
    };

    // Analyze `main` (code.bin).
    let main_switches =
        scan_arm_switch_candidates("main", image.code_bin.text.vaddr, image.code_bin.text_bytes());
    switch_scan.in_main = main_switches.len();
    for s in &main_switches {
        match s.encoding {
            JumpTableEncoding::ArmAbs32 => switch_scan.arm_abs32_candidates += 1,
            JumpTableEncoding::ArmBranchTable => switch_scan.arm_branch_table_candidates += 1,
            _ => {}
        }
    }
    switch_scan.total_candidates += main_switches.len();

    modules.push(analyze_module(
        "main",
        image.code_bin.text.vaddr,
        image.code_bin.text.size as u64,
        funcs_by_mod.get("main").map(Vec::as_slice).unwrap_or(&[]),
        *jt_by_mod.get("main").unwrap_or(&0),
        main_switches.len(),
    ));

    // Analyze each loaded CRO0 module.
    for (name, cro) in &image.cros {
        let (text_base, text_size, sw_count) = match (cro.text_segment(), cro.text_bytes()) {
            (Some(seg), Some(bytes)) => {
                let sw = scan_arm_switch_candidates(name, seg.offset, bytes);
                switch_scan.in_cros += sw.len();
                for s in &sw {
                    match s.encoding {
                        JumpTableEncoding::ArmAbs32 => switch_scan.arm_abs32_candidates += 1,
                        JumpTableEncoding::ArmBranchTable => {
                            switch_scan.arm_branch_table_candidates += 1
                        }
                        _ => {}
                    }
                }
                switch_scan.total_candidates += sw.len();
                (seg.offset, seg.size as u64, sw.len())
            }
            (Some(seg), None) => (seg.offset, seg.size as u64, 0),
            (None, _) => (0, 0, 0),
        };

        let key = name.to_ascii_lowercase();
        modules.push(analyze_module(
            name,
            text_base,
            text_size,
            funcs_by_mod.get(&key).map(Vec::as_slice).unwrap_or(&[]),
            *jt_by_mod.get(&key).unwrap_or(&0),
            sw_count,
        ));
    }

    // Aggregate totals.
    let total_text_bytes: u64 = modules.iter().map(|m| m.text_bytes).sum();
    let indexed_covered_bytes: u64 = modules.iter().map(|m| m.indexed_covered_bytes).sum();
    let verified_covered_bytes: u64 = modules.iter().map(|m| m.verified_covered_bytes).sum();
    let overlapping_indexed_pairs: usize = modules.iter().map(|m| m.overlapping_indexed_pairs).sum();
    let out_of_range_symbols: usize = modules.iter().map(|m| m.out_of_range_symbols).sum();

    let mut total_runtime_verified = 0;
    let mut total_static_verified = 0;
    let mut total_mapped = 0;
    let mut total_unverified = 0;
    let mut arm_functions = 0;
    let mut thumb_functions = 0;
    let mut unknown_mode_functions = 0;
    let mut verified_arm_functions = 0;
    let mut verified_thumb_functions = 0;
    let mut missing_size_symbols = 0;

    for f in atlas.functions.values() {
        match f.status {
            VerificationStatus::RuntimeVerified => total_runtime_verified += 1,
            VerificationStatus::StaticVerified => total_static_verified += 1,
            VerificationStatus::Mapped => total_mapped += 1,
            _ => total_unverified += 1,
        }
        match f.mode {
            IsaMode::Arm => {
                arm_functions += 1;
                if f.status.is_verified() {
                    verified_arm_functions += 1;
                }
            }
            IsaMode::Thumb => {
                thumb_functions += 1;
                if f.status.is_verified() {
                    verified_thumb_functions += 1;
                }
            }
            IsaMode::DataOrPadding | IsaMode::Unknown => unknown_mode_functions += 1,
        }
        if f.size.is_none() {
            missing_size_symbols += 1;
        }
    }

    let total_indexed_functions = atlas.functions.len();
    let total_verified_functions = total_runtime_verified + total_static_verified;

    CoverageReport {
        game: atlas.game.clone(),
        version: atlas.version.clone(),
        loaded_cros: image.cros.len(),
        total_binary_modules: 1 + image.cros.len(),
        total_text_bytes,
        total_indexed_functions,
        total_verified_functions,
        total_runtime_verified,
        total_static_verified,
        total_mapped,
        total_unverified,
        arm_functions,
        thumb_functions,
        unknown_mode_functions,
        verified_arm_functions,
        verified_thumb_functions,
        indexed_covered_bytes,
        verified_covered_bytes,
        uncovered_indexed_bytes: total_text_bytes.saturating_sub(indexed_covered_bytes),
        uncovered_verified_bytes: total_text_bytes.saturating_sub(verified_covered_bytes),
        indexed_byte_pct: pct(indexed_covered_bytes, total_text_bytes),
        verified_byte_pct: pct(verified_covered_bytes, total_text_bytes),
        overlapping_indexed_pairs,
        out_of_range_symbols,
        missing_size_symbols,
        sqlite_has_jump_tables_table: atlas.sqlite_has_jump_tables_table,
        switch_scan,
        loaded_modules_missing_from_atlas,
        atlas_modules_missing_from_dump,
        modules,
    }
}

fn analyze_module(
    module: &str,
    text_base: u32,
    text_bytes: u64,
    funcs: &[&FunctionBoundary],
    imported_jump_tables: usize,
    detected_switch_candidates: usize,
) -> ModuleCoverage {
    let text_end = (text_base as u64).saturating_add(text_bytes);
    let indexed = compute_interval_stats(funcs, text_base as u64, text_end);

    let verified_funcs: Vec<&FunctionBoundary> =
        funcs.iter().copied().filter(|f| f.status.is_verified()).collect();
    let verified = compute_interval_stats(&verified_funcs, text_base as u64, text_end);

    let runtime_verified_functions = funcs
        .iter()
        .filter(|f| f.status == VerificationStatus::RuntimeVerified)
        .count();
    let static_verified_functions = funcs
        .iter()
        .filter(|f| f.status == VerificationStatus::StaticVerified)
        .count();
    let mapped_functions = funcs
        .iter()
        .filter(|f| f.status == VerificationStatus::Mapped)
        .count();
    let arm_functions = funcs.iter().filter(|f| f.mode == IsaMode::Arm).count();
    let thumb_functions = funcs.iter().filter(|f| f.mode == IsaMode::Thumb).count();

    ModuleCoverage {
        module: module.to_string(),
        text_base,
        text_bytes,
        indexed_functions: funcs.len(),
        verified_functions: runtime_verified_functions + static_verified_functions,
        runtime_verified_functions,
        static_verified_functions,
        mapped_functions,
        arm_functions,
        thumb_functions,
        indexed_covered_bytes: indexed.covered_bytes,
        verified_covered_bytes: verified.covered_bytes,
        indexed_byte_pct: pct(indexed.covered_bytes, text_bytes),
        verified_byte_pct: pct(verified.covered_bytes, text_bytes),
        overlapping_indexed_pairs: indexed.overlapping_pairs,
        out_of_range_symbols: indexed.out_of_text_range,
        imported_jump_tables,
        detected_switch_candidates,
    }
}

fn compute_interval_stats(
    funcs: &[&FunctionBoundary],
    text_start: u64,
    text_end: u64,
) -> IntervalStats {
    let mut stats = IntervalStats {
        function_count: funcs.len(),
        ..Default::default()
    };

    let mut intervals: Vec<(u64, u64)> = Vec::new();
    for f in funcs {
        let start = f.address as u64;
        if start < text_start || start >= text_end {
            stats.out_of_text_range += 1;
            continue;
        }
        match f.size {
            Some(sz) if sz > 0 => {
                stats.functions_with_size += 1;
                let end = start.saturating_add(sz as u64).min(text_end);
                if end > start {
                    intervals.push((start, end));
                }
            }
            _ => {
                stats.functions_without_size += 1;
            }
        }
    }

    intervals.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (s, e) in intervals {
        if let Some(last) = merged.last_mut() {
            if s < last.1 {
                stats.overlapping_pairs += 1;
                if e > last.1 {
                    last.1 = e;
                }
            } else if s == last.1 {
                last.1 = e;
            } else {
                merged.push((s, e));
            }
        } else {
            merged.push((s, e));
        }
    }

    stats.covered_bytes = merged.iter().map(|(s, e)| e - s).sum();
    stats
}

fn pct(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        (part as f64 / whole as f64) * 100.0
    }
}
