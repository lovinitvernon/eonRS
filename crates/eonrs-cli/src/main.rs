mod bridge;
mod mods_ops;

use std::path::PathBuf;
use std::process::ExitCode;

use eonrs_atlas::records::{load_authored_records, merge_authored_records};
use eonrs_atlas::{
    analyze_coverage, load_atlas_sqlite, load_jump_tables_json, recover_jump_tables,
    remeasure_truncated_symbols, resolve_overlapping_intervals, review_and_relabel_isa_symbols,
    AtlasData, CoverageReport,
};
use eonrs_loader::{GameImage, LoadOptions};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print_usage();
        return ExitCode::SUCCESS;
    }

    match args[0].as_str() {
        "inspect-binaries" => match cmd_inspect_binaries(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        "coverage-report" => match cmd_coverage_report(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        "recover-jump-tables" => match cmd_recover_jump_tables(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        "amx-coverage-report" => match cmd_amx_coverage(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        "bridge" => match bridge::run_bridge() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        other => {
            eprintln!("unknown command: {other}");
            print_usage();
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!(
        "eonrs-cli (binary loader + Progress Atlas importer & Step 2 jump-table recovery)\n\
         \n\
         USAGE:\n\
           eonrs-cli inspect-binaries --orig-dir <DIR>\n\
           eonrs-cli coverage-report --orig-dir <DIR> [--records-path <PATH>] [--atlas-db <PATH>] [--jump-tables <PATH>] [--json]\n\
           eonrs-cli amx-coverage-report --evidence-dir <DIR> [--unit <ID> --offset <DECIMAL>]\n\
           eonrs-cli recover-jump-tables --orig-dir <DIR> [--atlas-db <PATH>] [--records-path <PATH>] [--out <PATH>]\n"
    );
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].clone())
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn cmd_amx_coverage(args: &[String]) -> Result<(), String> {
    let evidence = PathBuf::from(arg_value(args, "--evidence-dir").ok_or("missing --evidence-dir <DIR>")?);
    match (arg_value(args, "--unit"), arg_value(args, "--offset")) {
        (None, None) => {
            let report = eonrs_atlas::amx::AmxCoverage::load_archive(&evidence)
                .map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?);
        }
        (Some(unit), Some(offset)) => {
            let offset = offset
                .parse::<u32>()
                .map_err(|e| format!("invalid AMX offset: {e}"))?;
            let report = eonrs_atlas::amx::callsite_witnesses(&evidence, &unit, offset)
                .map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?);
        }
        _ => return Err("provide --unit and --offset together".into()),
    }
    Ok(())
}

fn cmd_inspect_binaries(args: &[String]) -> Result<(), String> {
    let orig_dir = PathBuf::from(
        arg_value(args, "--orig-dir").ok_or("missing required --orig-dir <DIR>")?,
    );
    let opts = LoadOptions::from_orig_dir(&orig_dir).map_err(|e| e.to_string())?;
    let image = GameImage::load(&opts).map_err(|e| e.to_string())?;

    println!("Loaded ORAS binaries from {}", orig_dir.display());
    println!(
        "  code.bin: layout={:?} process={:?} raw=0x{:X}",
        image.code_bin.layout_source,
        image.code_bin.process_name,
        image.code_bin.raw_bytes.len()
    );
    println!(
        "    .text  : 0x{:08X} size=0x{:X} ({} bytes)",
        image.code_bin.text.vaddr, image.code_bin.text.size, image.code_bin.text.size
    );
    println!(
        "    .rodata: 0x{:08X} size=0x{:X} ({} bytes)",
        image.code_bin.rodata.vaddr, image.code_bin.rodata.size, image.code_bin.rodata.size
    );
    println!(
        "    .data  : 0x{:08X} size=0x{:X} ({} bytes)",
        image.code_bin.data.vaddr, image.code_bin.data.size, image.code_bin.data.size
    );
    println!(
        "    .bss   : 0x{:08X} size=0x{:X} ({} bytes)",
        image.code_bin.bss.vaddr, image.code_bin.bss.size, image.code_bin.bss.size
    );

    if let Some(crs) = &image.static_crs {
        println!(
            "  static.crs: name={:?} exports={} import_modules={} ext_relocs={}",
            crs.name,
            crs.exported_named_symbols.len(),
            crs.import_modules.len(),
            crs.external_relocations.len()
        );
    } else {
        println!("  static.crs: not present");
    }

    let total_cro_text: u64 = image
        .cros
        .values()
        .filter_map(|c| c.text_segment())
        .map(|s| s.size as u64)
        .sum();
    let total_cro_exports: usize = image
        .cros
        .values()
        .map(|c| c.exported_named_symbols.len())
        .sum();
    let total_cro_int_relocs: usize = image
        .cros
        .values()
        .map(|c| c.internal_relocations.len())
        .sum();
    let total_cro_ext_relocs: usize = image
        .cros
        .values()
        .map(|c| c.external_relocations.len())
        .sum();
    let total_cro_stat_relocs: usize = image
        .cros
        .values()
        .map(|c| c.static_relocations.len())
        .sum();

    println!(
        "  CRO0 modules: {} loaded | total .text={} bytes | named_exports={} | int_relocs={} | ext_relocs={} | static_relocs={}",
        image.cros.len(),
        total_cro_text,
        total_cro_exports,
        total_cro_int_relocs,
        total_cro_ext_relocs,
        total_cro_stat_relocs
    );
    println!("  Total .text bytes (code.bin + CROs): {}", image.total_text_bytes());

    Ok(())
}

fn cmd_coverage_report(args: &[String]) -> Result<(), String> {
    let orig_dir = PathBuf::from(
        arg_value(args, "--orig-dir").ok_or("missing required --orig-dir <DIR>")?,
    );
    let opts = LoadOptions::from_orig_dir(&orig_dir).map_err(|e| e.to_string())?;
    let image = GameImage::load(&opts).map_err(|e| e.to_string())?;

    let mut atlas = AtlasData::default();

    if let Some(db) = arg_value(args, "--atlas-db") {
        load_atlas_sqlite(&PathBuf::from(db), &mut atlas).map_err(|e| e.to_string())?;
    }
    if let Some(rec) = arg_value(args, "--records-path") {
        let bundle = load_authored_records(&PathBuf::from(rec)).map_err(|e| e.to_string())?;
        merge_authored_records(&mut atlas, &bundle);
    }
    if let Some(jt) = arg_value(args, "--jump-tables") {
        let tables = load_jump_tables_json(&PathBuf::from(jt)).map_err(|e| e.to_string())?;
        atlas.jump_tables.extend(tables);
    }

    let report = analyze_coverage(&image, &atlas);

    if has_flag(args, "--json") {
        let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        println!("{json}");
    } else {
        print_human_report(&report);
    }
    Ok(())
}

fn cmd_recover_jump_tables(args: &[String]) -> Result<(), String> {
    let orig_dir = PathBuf::from(
        arg_value(args, "--orig-dir").ok_or("missing required --orig-dir <DIR>")?,
    );
    let out_path = PathBuf::from(
        arg_value(args, "--out").unwrap_or_else(|| ".cache/jump_tables.json".to_string()),
    );

    let opts = LoadOptions::from_orig_dir(&orig_dir).map_err(|e| e.to_string())?;
    let image = GameImage::load(&opts).map_err(|e| e.to_string())?;

    let mut atlas = AtlasData::default();
    if let Some(db) = arg_value(args, "--atlas-db") {
        load_atlas_sqlite(&PathBuf::from(db), &mut atlas).map_err(|e| e.to_string())?;
    }
    if let Some(rec) = arg_value(args, "--records-path") {
        let bundle = load_authored_records(&PathBuf::from(rec)).map_err(|e| e.to_string())?;
        merge_authored_records(&mut atlas, &bundle);
    }

    // 1. Resolve overlapping function intervals.
    let overlap_report = resolve_overlapping_intervals(&mut atlas);

    // 2. Step 3(b): Disassemble [ISA REVIEW] symbols as Thumb-1 and relabel valid ones.
    let isa_report = review_and_relabel_isa_symbols(&image, &mut atlas, &overlap_report);

    // 3. Run jump-table recovery pass (including Step 3(a) add pc, pc, r12, lsl #2 helper).
    let jt_report = recover_jump_tables(&image, &atlas);
    jt_report.write_json(&out_path).map_err(|e| e.to_string())?;

    // 4. Step 3(c): Re-measure the 61 truncated symbols directly from code.bin / CRO bytes.
    let trunc_measurements =
        remeasure_truncated_symbols(&image, &atlas, &jt_report.jump_tables);

    // 5. Re-verify coverage with resolved intervals and recovered jump tables.
    atlas.jump_tables = jt_report.jump_tables.clone();
    let post_cov = analyze_coverage(&image, &atlas);

    println!("=== eonRS Step 2: Jump-Table Recovery & Hygiene Report ===");
    println!("Wrote jump tables JSON to: {}", out_path.display());
    println!();
    println!("--- Jump-Table Recovery ---");
    let pct = if jt_report.total_detected_sites == 0 {
        0.0
    } else {
        (jt_report.recovered_count as f64 / jt_report.total_detected_sites as f64) * 100.0
    };
    println!(
        "  Detected switch sites : {}",
        jt_report.total_detected_sites
    );
    println!(
        "  Fully recovered       : {} / {} ({:.2}%) [code.bin: {}, CROs: {}]",
        jt_report.recovered_count,
        jt_report.total_detected_sites,
        pct,
        jt_report.recovered_in_main,
        jt_report.recovered_in_cros
    );
    println!(
        "  Total case targets    : {}",
        jt_report.total_recovered_targets
    );
    println!(
        "  Needs human review    : {}",
        jt_report.unresolved_count
    );

    if !jt_report.unresolved_sites.is_empty() {
        println!();
        println!("--- Unresolved Switch Sites (Needs Human) ---");
        for u in &jt_report.unresolved_sites {
            let fn_str = match (u.function_symbol.as_deref(), u.function_address) {
                (Some(sym), Some(a)) => format!("{sym} (0x{a:08X})"),
                (None, Some(a)) => format!("0x{a:08X}"),
                _ => "<unknown>".to_string(),
            };
            println!(
                "  {:<24} dispatch=0x{:08X} word=0x{:08X} fn={:<28} bound={:?} | {}",
                u.module, u.dispatch_address, u.word, fn_str, u.recovered_bound, u.reason
            );
        }
    }

    println!();
    println!("--- Overlapping Function Intervals ---");
    println!(
        "  Resolved total            : {} (post-resolution overlaps: {})",
        overlap_report.total_resolved, post_cov.overlapping_indexed_pairs
    );
    println!(
        "  Thumb clamped 4B -> 2B    : {}",
        overlap_report.thumb_clamped_to_2
    );
    println!(
        "  ARM-labeled clamped to 2B : {} (flagged for ISA review)",
        overlap_report.arm_flagged_for_isa_review
    );
    if overlap_report.arm_flagged_for_isa_review > 0 {
        for r in overlap_report
            .resolutions
            .iter()
            .filter(|r| r.needs_isa_review)
        {
            println!(
                "    [ISA REVIEW] {}: {} (0x{:08X}, arm, {}B->{}B) -> {} (0x{:08X}, {:?})",
                r.module,
                r.first_symbol.as_deref().unwrap_or("?"),
                r.first_address,
                r.old_size,
                r.new_size,
                r.next_symbol.as_deref().unwrap_or("?"),
                r.next_address,
                r.next_mode
            );
        }
    }

    println!();
    println!("--- Step 3(b): [ISA REVIEW] Reachability & Thumb-1 Classification ---");
    println!(
        "  Reviewed: {} | Confirmed ARM fn: {} | Relabeled thumb: {} | Marked data/padding: {}",
        isa_report.total_reviewed,
        isa_report.confirmed_arm_functions,
        isa_report.relabeled_to_thumb,
        isa_report.marked_data_or_padding
    );
    for e in &isa_report.entries {
        println!(
            "  {:<12} 0x{:08X} hw=0x{:04X} br={} vt={} crs={} -> {:<13?} | {}",
            e.symbol.as_deref().unwrap_or("?"),
            e.address,
            e.halfword,
            e.direct_branch_refs,
            e.vtable_refs,
            e.crs_export_refs,
            e.new_mode,
            e.note
        );
    }

    println!();
    println!(
        "--- Step 3(c): Re-measured Truncated Symbols ({}) ---",
        trunc_measurements.len()
    );
    let exact_matches = trunc_measurements
        .iter()
        .filter(|m| m.delta_vs_atlas == Some(0))
        .count();
    let smaller = trunc_measurements
        .iter()
        .filter(|m| m.delta_vs_atlas.is_some_and(|d| d < 0))
        .count();
    println!(
        "  Exact match vs atlas est: {} | Smaller than atlas est: {} | Total: {}",
        exact_matches,
        smaller,
        trunc_measurements.len()
    );
    println!(
        "  {:<18} {:<18} {:<10} {:>7} {:>7} {:>7} {:>7}  {}",
        "Symbol", "Module", "Address", "Est B", "Code B", "Tot B", "Delta", "Terminator"
    );
    for m in &trunc_measurements {
        let est_s = m
            .atlas_est_bytes
            .map(|v| v.to_string())
            .unwrap_or_else(|| "?".to_string());
        let delta_s = m
            .delta_vs_atlas
            .map(|d| format!("{d:+}"))
            .unwrap_or_else(|| "?".to_string());
        println!(
            "  {:<18} {:<18} 0x{:08X} {:>7} {:>7} {:>7} {:>7}  {}",
            m.symbol,
            m.module,
            m.address,
            est_s,
            m.measured_code_bytes,
            m.measured_total_bytes,
            delta_s,
            m.terminator
        );
    }

    Ok(())
}

fn print_human_report(r: &CoverageReport) {
    println!("=== eonRS Step 1: Progress Atlas Coverage Report ===");
    println!(
        "Target: {} {}",
        r.game.as_deref().unwrap_or("Unknown"),
        r.version.as_deref().unwrap_or("")
    );
    println!(
        "Binaries loaded: 1 code.bin + {} CRO0 modules ({} total modules, {} .text bytes)",
        r.loaded_cros, r.total_binary_modules, r.total_text_bytes
    );
    println!();
    println!("--- Function Boundaries ---");
    let verified_fn_pct = if r.total_indexed_functions == 0 {
        0.0
    } else {
        (r.total_verified_functions as f64 / r.total_indexed_functions as f64) * 100.0
    };
    println!(
        "  Indexed functions (Atlas): {} (ARM: {}, Thumb: {}, Unknown: {})",
        r.total_indexed_functions, r.arm_functions, r.thumb_functions, r.unknown_mode_functions
    );
    println!(
        "  Verified functions       : {} / {} ({:.2}%) [STATIC_VERIFIED: {}, RUNTIME_VERIFIED: {}]",
        r.total_verified_functions,
        r.total_indexed_functions,
        verified_fn_pct,
        r.total_static_verified,
        r.total_runtime_verified
    );
    println!(
        "  Verified by ISA          : ARM {} / {} | Thumb {} / {}",
        r.verified_arm_functions,
        r.arm_functions,
        r.verified_thumb_functions,
        r.thumb_functions
    );
    println!(
        "  Mapped (unverified)      : {} | Unverified/other: {}",
        r.total_mapped, r.total_unverified
    );
    println!();
    println!("--- .text Byte Coverage (interval-union, overlaps clamped) ---");
    println!(
        "  All indexed boundaries   : {} / {} bytes ({:.2}%) | uncovered: {} bytes",
        r.indexed_covered_bytes, r.total_text_bytes, r.indexed_byte_pct, r.uncovered_indexed_bytes
    );
    println!(
        "  Verified boundaries only : {} / {} bytes ({:.2}%) | uncovered: {} bytes",
        r.verified_covered_bytes,
        r.total_text_bytes,
        r.verified_byte_pct,
        r.uncovered_verified_bytes
    );
    println!(
        "  Boundary hygiene         : overlaps={} | out_of_range={} | missing_size={}",
        r.overlapping_indexed_pairs, r.out_of_range_symbols, r.missing_size_symbols
    );
    println!();
    println!("--- Jump Tables / Switch Dispatch ---");
    println!(
        "  atlas.sqlite3 jump_tables table present: {}",
        r.sqlite_has_jump_tables_table
    );
    println!(
        "  Imported jump tables     : {} (verified: {})",
        r.switch_scan.imported_jump_tables, r.switch_scan.verified_jump_tables
    );
    println!(
        "  Detected ARM switch sites: {} total (code.bin: {}, CROs: {}) [ldr pc: {}, add pc: {}]",
        r.switch_scan.total_candidates,
        r.switch_scan.in_main,
        r.switch_scan.in_cros,
        r.switch_scan.arm_abs32_candidates,
        r.switch_scan.arm_branch_table_candidates
    );
    println!();
    println!("--- Module Alignment ---");
    println!(
        "  Loaded modules missing from Atlas: {:?}",
        r.loaded_modules_missing_from_atlas
    );
    println!(
        "  Atlas modules missing from dump  : {:?}",
        r.atlas_modules_missing_from_dump
    );
    println!();
    println!("--- Top 10 Largest Modules by .text Size ---");
    let mut by_size = r.modules.clone();
    by_size.sort_by(|a, b| b.text_bytes.cmp(&a.text_bytes));
    println!(
        "  {:<28} {:>10} {:>8} {:>8} {:>9} {:>9} {:>6}",
        "Module", ".text B", "Indexed", "Verif", "Idx %B", "Ver %B", "SwSite"
    );
    for m in by_size.iter().take(10) {
        println!(
            "  {:<28} {:>10} {:>8} {:>8} {:>8.2}% {:>8.2}% {:>6}",
            m.module,
            m.text_bytes,
            m.indexed_functions,
            m.verified_functions,
            m.indexed_byte_pct,
            m.verified_byte_pct,
            m.detected_switch_candidates
        );
    }
}
