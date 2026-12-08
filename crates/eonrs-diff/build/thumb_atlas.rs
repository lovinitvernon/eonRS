use eonrs_lift::{lift_thumb_function_with_switch8, LiftInput};
use eonrs_loader::GameImage;
use std::{fmt::Write, fs, path::Path};

pub fn generate(decomp: &Path, image: &GameImage, out_dir: &Path) {
    let csv = decomp.join("config/as-v1.4/functions.csv");
    println!("cargo:rerun-if-changed={}", csv.display());
    let helper_words = [
        0xe55ec001u32,
        0xe153000c,
        0x27de300c,
        0x37de3003,
        0xe08ec083,
        0xe12fff1c,
    ];
    let signature: Vec<u8> = helper_words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let helpers: Vec<u32> = image
        .code_bin
        .text_bytes()
        .windows(signature.len())
        .enumerate()
        .filter(|(off, b)| off % 4 == 0 && *b == signature.as_slice())
        .map(|(off, _)| image.code_bin.text.vaddr + off as u32)
        .collect();
    let mut out = String::from("// Generated atlas Thumb functions.\n");
    let mut entries = String::new();
    let mut candidates: Vec<(u32, usize)> = Vec::new();
    let mut errors = String::new();
    let corrections_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../config/as-v1.4/thumb_atlas_corrections.csv");
    println!("cargo:rerun-if-changed={}", corrections_path.display());
    let corrections: std::collections::BTreeMap<u32, Vec<String>> =
        fs::read_to_string(corrections_path)
            .unwrap()
            .lines()
            .skip(1)
            .map(|line| {
                let c: Vec<_> = line.split(',').map(str::to_string).collect();
                assert_eq!(c.len(), 9, "correction CSV schema");
                (u32::from_str_radix(&c[0], 16).unwrap(), c)
            })
            .collect();
    let mut corrected_count = 0;
    let mut data_count = 0;
    let mut report = String::from("module,original,size,status,corrected,corrected_size\n");
    let mut count = 0;
    let mut lifted = 0;
    for line in fs::read_to_string(csv).unwrap().lines().skip(1) {
        let cols: Vec<_> = line.split(',').collect();
        if cols.len() < 5 || cols[4] != "thumb" {
            continue;
        }
        count += 1;
        let module = cols[0];
        let original_addr = u32::from_str_radix(cols[1], 16).unwrap();
        let original_size: usize = cols[3].parse().unwrap();
        if let Some(c) = corrections.get(&original_addr) {
            assert_eq!(
                original_size,
                c[1].parse::<usize>().unwrap(),
                "stale atlas correction"
            );
            let original =
                super::get_fn_bytes(image, module, original_addr, original_size).unwrap();
            assert_eq!(
                eonrs_loader::sha256_hex(original),
                c[8],
                "correction byte hash changed"
            );
            let evidence_addr = u32::from_str_radix(&c[5], 16).unwrap();
            let evidence = super::get_fn_bytes(image, module, evidence_addr, 4).unwrap();
            let hex: String = evidence.iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(hex, c[6], "correction evidence changed");
            match c[4].as_str() {
                "arm" => corrected_count += 1,
                "data" => data_count += 1,
                _ => panic!("invalid correction ISA"),
            }
            writeln!(
                report,
                "{module},{original_addr:08X},{original_size},reclassified_{},{},{}",
                c[4], c[2], c[3]
            )
            .unwrap();
            continue;
        }
        let (addr, size) = (original_addr, original_size);
        let symbol = format!("t_{}_{original_addr:08X}", module.replace('.', "_"));
        let bytes = super::get_fn_bytes(image, module, addr, size).expect("atlas Thumb bytes");
        let input = LiftInput {
            module,
            symbol: &symbol,
            entry_addr: addr,
            bytes,
            jump_tables: &[],
        };
        let result = lift_thumb_function_with_switch8(&input, &helpers);
        match result {
            Ok(f) => {
                lifted += 1;
                writeln!(
                    report,
                    "{module},{addr:08X},{size},lifted_thumb,{addr:08X},{size}"
                )
                .unwrap();
                if size >= 16 && size <= 256 && (bytes[1] == 0xb5 || addr == 0x104324) {
                    candidates.push((addr, size));
                }
                out.push_str(&f.rust_source);
                writeln!(entries, "ThumbCase {{ module: {module:?}, addr: 0x{addr:X}, size: {size}, symbol: {symbol:?}, lifted: {symbol} }},").unwrap();
            }
            Err(e) => writeln!(errors, "({symbol:?}, {:?}),", e.to_string()).unwrap(),
        }
    }
    writeln!(out, "pub const SWITCH8_HELPERS: &[u32] = &{:?};", helpers).unwrap();
    candidates.sort_by_key(|&(a, size)| (a != 0x104324, std::cmp::Reverse(size), a));
    let selected: Vec<_> = candidates.iter().take(50).map(|&(a, _)| a).collect();
    writeln!(out, "pub const THUMB_DIFF_ADDRS: &[u32] = &{:?};", selected).unwrap();
    out.push_str("pub struct ThumbCase { pub module: &'static str, pub addr: u32, pub size: usize, pub symbol: &'static str, pub lifted: eonrs_runtime::LiftedFn }\n");
    writeln!(out, "pub const ISA_CORRECTIONS: usize = {corrected_count};\npub const DATA_CORRECTIONS: usize = {data_count};").unwrap();
    writeln!(out, "pub const ATLAS_THUMB_COUNT: usize = {count};\npub const CASES_THUMB: &[ThumbCase] = &[{entries}];\npub const THUMB_ERRORS: &[(&str,&str)] = &[{errors}];").unwrap();
    fs::write(out_dir.join("lifted_thumb.rs"), out).unwrap();
    fs::write(out_dir.join("thumb_lift_errors.txt"), &errors).unwrap();
    fs::write(out_dir.join("thumb_atlas_report.csv"), report).unwrap();
    assert_eq!(
        lifted + corrected_count + data_count,
        count,
        "unaccounted atlas entries: {errors}"
    );
    println!("cargo:warning=Atlas: {count} entries, {lifted} Thumb lifted, {corrected_count} ARM corrections, {data_count} data corrections; report {}", out_dir.join("thumb_lift_errors.txt").display());
}
