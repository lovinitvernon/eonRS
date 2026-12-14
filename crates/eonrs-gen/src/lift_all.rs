//! Planning and code generation for the lifted game (`eonrs-game` and its shard crates).
//!
//! Lifts every Progress Atlas function (ARM, Thumb, VFP) in code.bin and all CROs from
//! the player's prepared files. Instructions the lifter cannot translate become
//! `rt.lift_gap(..)` traps and are listed in the shard's gap table instead of failing the
//! build. Functions are spread over `SHARDS` crates by a hash of `(module, entry)`, so an
//! atlas edit only changes the shards holding the edited functions.
//!
//! Inputs (first match wins):
//!   dump:      $ORAS_ORIG_DIR, <data>/as-v1.4 (eonrs_loader::paths: $EONRS_DATA_DIR or
//!              <work>/data), %LOCALAPPDATA%/eonRS/data/as-v1.4, ../oras-decomp/orig/as-v1.4
//!   atlas:     $ORAS_DECOMP_DIR/config/as-v1.4/functions.csv (default ../oras-decomp)
//!   switches:  <repo>/.cache/jump_tables.json (optional)
//!   ISA fixes: <repo>/config/as-v1.4/thumb_atlas_corrections.csv
//! Set EONRS_SKIP_LIFT=1 to generate empty tables.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use eonrs_atlas::JumpTable;
use eonrs_lift::{lift_with_options, LiftInput, LiftOptions};
use eonrs_loader::{GameImage, LoadOptions};

pub const SHARDS: usize = 16;

pub struct Inputs {
    pub orig_dir: PathBuf,
    pub functions_csv: PathBuf,
    pub jump_tables: Option<PathBuf>,
    pub corrections: PathBuf,
}

pub fn repo_root() -> PathBuf {
    // This crate lives at crates/eonrs-gen; walk up to the workspace.
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    while !p.join("config").join("as-v1.4").is_dir() {
        if !p.pop() {
            panic!("could not locate the eonRS workspace root");
        }
    }
    p
}

pub fn find_inputs() -> Option<Inputs> {
    if std::env::var("EONRS_SKIP_LIFT").is_ok_and(|v| v == "1") {
        return None;
    }
    let root = repo_root();
    let decomp = std::env::var("ORAS_DECOMP_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("..").join("oras-decomp"));
    let mut candidates = Vec::new();
    if let Ok(d) = std::env::var("ORAS_ORIG_DIR") {
        candidates.push(PathBuf::from(d));
    }
    // Same data folder the launcher/bridge prepare into (<work>/data by default),
    // then the pre-move %LOCALAPPDATA%\eonRS\data.
    candidates.push(eonrs_loader::paths::default_data_dir().join("as-v1.4"));
    if let Some(l) = eonrs_loader::paths::legacy_data_dir() {
        candidates.push(l.join("as-v1.4"));
    }
    candidates.push(decomp.join("orig").join("as-v1.4"));
    let orig_dir = candidates.into_iter().find(|d| d.join("exefs").join("code.bin").is_file() || d.join("code.bin").is_file())?;
    let functions_csv = decomp.join("config").join("as-v1.4").join("functions.csv");
    if !functions_csv.is_file() {
        return None;
    }
    let jt = root.join(".cache").join("jump_tables.json");
    Some(Inputs {
        orig_dir,
        functions_csv,
        jump_tables: jt.is_file().then_some(jt),
        corrections: root.join("config").join("as-v1.4").join("thumb_atlas_corrections.csv"),
    })
}

/// One function to lift.
#[derive(Clone)]
pub struct Job {
    pub module: String,
    pub addr: u32,
    pub size: u32,
    pub thumb: bool,
    /// Entry point found from a direct branch into the middle of an atlas record.
    pub derived: bool,
    /// Bytes appended because the record's last instruction falls through.
    pub extended: u32,
}

pub struct Plan {
    pub image: GameImage,
    pub modules: Vec<String>,
    pub jobs: Vec<Job>,
    pub jump_tables: BTreeMap<String, Vec<JumpTable>>,
    pub switch8: Vec<u32>,
    /// code.bin words ldr:ro rewrites at run time: every `static.crs` external relocation
    /// target (import veneer literals and literal-pool pointers to CRO symbols). Sorted.
    pub runtime_literals: Vec<u32>,
    /// Atlas records skipped before lifting (data reclassifications, duplicates, bad bounds).
    pub skipped: Vec<(String, u32, String)>,
}

pub fn fn_bytes<'a>(image: &'a GameImage, module: &str, addr: u32, size: u32) -> Option<&'a [u8]> {
    if module == "main" {
        let off = addr.checked_sub(image.code_bin.text.vaddr)? as usize;
        image.code_bin.text_bytes().get(off..off + size as usize)
    } else {
        image.cros.get(module)?.raw_bytes.get(addr as usize..(addr + size) as usize)
    }
}

pub fn plan(inputs: &Inputs) -> Plan {
    let image = GameImage::load(&LoadOptions::from_orig_dir(&inputs.orig_dir).expect("dump layout")).expect("load dump");
    let mut modules = vec!["main".to_string()];
    modules.extend(image.cros.keys().cloned());

    let corrections: BTreeMap<u32, Vec<String>> = std::fs::read_to_string(&inputs.corrections)
        .unwrap()
        .lines()
        .skip(1)
        .map(|l| {
            let c: Vec<String> = l.split(',').map(str::to_string).collect();
            (u32::from_str_radix(&c[0], 16).unwrap(), c)
        })
        .collect();

    let mut seen = BTreeSet::new();
    let mut jobs = Vec::new();
    let mut skipped = Vec::new();
    for line in std::fs::read_to_string(&inputs.functions_csv).unwrap().lines().skip(1) {
        let c: Vec<&str> = line.split(',').collect();
        if c.len() < 5 {
            continue;
        }
        // Atlas uses file names; CROs are keyed by their internal name (case can differ,
        // e.g. DllEshop.cro is "DllEShop").
        let module = if c[0] == "code.bin" {
            "main".to_string()
        } else {
            modules.iter().find(|m| m.eq_ignore_ascii_case(c[0])).cloned().unwrap_or_else(|| c[0].to_string())
        };
        let mut addr = u32::from_str_radix(c[1], 16).unwrap();
        let mut size: u32 = c[3].parse().unwrap();
        let mut thumb = c[4] == "thumb";
        if thumb && module == "main" {
            if let Some(fix) = corrections.get(&addr) {
                let ok = fix[1].parse::<u32>().ok() == Some(size)
                    && fn_bytes(&image, &module, addr, size).is_some_and(|b| eonrs_loader::sha256_hex(b) == fix[8]);
                if ok {
                    if fix[4] == "data" {
                        skipped.push((module, addr, "reclassified as data".into()));
                        continue;
                    }
                    addr = u32::from_str_radix(&fix[2], 16).unwrap();
                    size = fix[3].parse().unwrap();
                    thumb = false;
                }
            }
        }
        if !modules.contains(&module) {
            skipped.push((module, addr, "module not in dump".into()));
            continue;
        }
        if !seen.insert((module.clone(), addr)) {
            skipped.push((module, addr, "duplicate entry after ISA correction".into()));
            continue;
        }
        if fn_bytes(&image, &module, addr, size).is_none() || size == 0 {
            skipped.push((module, addr, format!("bounds outside module (size {size})")));
            continue;
        }
        jobs.push(Job { module, addr, size, thumb, derived: false, extended: 0 });
    }
    let mut jump_tables: BTreeMap<String, Vec<JumpTable>> = BTreeMap::new();
    if let Some(p) = &inputs.jump_tables {
        for jt in eonrs_atlas::load_jump_tables_json(p).expect("jump_tables.json") {
            let m = if jt.module == "code.bin" {
                "main".to_string()
            } else {
                modules.iter().find(|m| m.eq_ignore_ascii_case(&jt.module)).cloned().unwrap_or(jt.module.clone())
            };
            jump_tables.entry(m).or_default().push(jt);
        }
    }

    for j in jobs.iter_mut() {
        extend_fallthrough(&image, j);
        extend_to_switch_targets(&image, j, jump_tables.get(&j.module).map_or(&[][..], |v| &v[..]));
    }
    // Derived entries can hold further entries (an interworking veneer found inside a
    // record leads into Thumb code), so derive again over each round's new jobs.
    let mut known: BTreeSet<(String, u32)> = jobs.iter().map(|j| (j.module.clone(), j.addr)).collect();
    let mut scan = jobs.clone();
    for _round in 0..4 {
        let mut derived: Vec<Job> = derive_entries(&image, &scan, &jump_tables)
            .into_iter()
            .filter(|j| !known.contains(&(j.module.clone(), j.addr)))
            .collect();
        if derived.is_empty() {
            break;
        }
        for j in derived.iter_mut().filter(|j| !j.thumb) {
            align_arm_size(&image, j);
        }
        known.extend(derived.iter().map(|j| (j.module.clone(), j.addr)));
        scan.extend(derived.iter().cloned());
        jobs.extend(derived);
    }
    jobs.sort_by(|a, b| {
        let ia = modules.iter().position(|m| *m == a.module);
        let ib = modules.iter().position(|m| *m == b.module);
        (ia, a.addr).cmp(&(ib, b.addr))
    });

    let helper_words = [0xe55ec001u32, 0xe153000c, 0x27de300c, 0x37de3003, 0xe08ec083, 0xe12fff1c];
    let signature: Vec<u8> = helper_words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let switch8 = image
        .code_bin
        .text_bytes()
        .windows(signature.len())
        .enumerate()
        .filter(|(off, b)| off % 4 == 0 && *b == signature.as_slice())
        .map(|(off, _)| image.code_bin.text.vaddr + off as u32)
        .collect();

    let runtime_literals = static_crs_import_targets(&image);
    Plan { image, modules, jobs, jump_tables, switch8, runtime_literals, skipped }
}

/// Addresses in code.bin that `static.crs` external relocations patch when modules load.
fn static_crs_import_targets(image: &GameImage) -> Vec<u32> {
    let Some(crs) = &image.static_crs else { return Vec::new() };
    let mut out: Vec<u32> = crs
        .external_relocations
        .iter()
        .filter(|r| r.target.is_valid())
        .filter_map(|r| {
            let seg = crs.segments.get(usize::from(r.target.segment_index()))?;
            // A CRS describes code.bin in place: segment offsets are virtual addresses.
            Some(seg.offset.wrapping_add(r.target.offset()))
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn is_arm_terminator(insn: eonrs_lift::ArmInsn) -> bool {
    use eonrs_lift::{ArmInsn, DataOp};
    match insn {
        ArmInsn::Branch { cond: 14, link: false, .. } | ArmInsn::Bx { cond: 14, link: false, .. } => true,
        ArmInsn::BlockTransfer { cond: 14, load: true, reg_mask, .. } => reg_mask & 0x8000 != 0,
        ArmInsn::SingleTransfer { cond: 14, load: true, rd: 15, .. } => true,
        ArmInsn::DataProc { cond: 14, rd: 15, op, .. } => !matches!(op, DataOp::Tst | DataOp::Teq | DataOp::Cmp | DataOp::Cmn),
        _ => false,
    }
}

/// Round an ARM job up to whole instructions. Some atlas records (and entries derived
/// inside them) end two bytes into an ARM instruction, e.g. `main:0x003730F0` (1142 bytes),
/// which the lifter would reject as a misaligned slice.
fn align_arm_size(image: &GameImage, j: &mut Job) {
    let size = j.size.div_ceil(4) * 4;
    if size != j.size && fn_bytes(image, &j.module, j.addr, size).is_some() {
        j.extended += size - j.size;
        j.size = size;
    }
}

/// Atlas records sometimes stop before the end of an ARM function (the tail was
/// mislabelled as a separate, often Thumb, record). If the last instruction can fall
/// through, extend the slice to the next unconditional terminator (at most 16 KiB).
fn extend_fallthrough(image: &GameImage, j: &mut Job) {
    if j.thumb {
        return extend_fallthrough_thumb(image, j);
    }
    align_arm_size(image, j);
    if j.size < 4 {
        return;
    }
    use eonrs_lift::{arm_decode::AddrOffset, ArmInsn, VfpInsn};
    let word = |a: u32| fn_bytes(image, &j.module, a, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    // Words read by PC-relative loads are literal pool data, not the final instruction.
    let end = j.addr + (j.size & !3);
    let mut literals = BTreeSet::new();
    let mut a = j.addr;
    while a < end {
        match eonrs_lift::decode_arm(a, word(a).unwrap_or(0)) {
            ArmInsn::SingleTransfer { load: true, pre_index: true, rn: 15, add, offset: AddrOffset::Imm(off), .. } => {
                literals.insert(if add { a + 8 + off } else { (a + 8).wrapping_sub(off) });
            }
            ArmInsn::Vfp { op: VfpInsn::LoadStore { load: true, rn: 15, add, imm, double, .. }, .. } => {
                let l = if add { a + 8 + imm } else { (a + 8).wrapping_sub(imm) };
                literals.insert(l);
                if double {
                    literals.insert(l + 4);
                }
            }
            _ => {}
        }
        a += 4;
    }
    let mut last = end - 4;
    while last > j.addr && literals.contains(&last) {
        last -= 4;
    }
    match word(last) {
        Some(w) if is_arm_terminator(eonrs_lift::decode_arm(last, w)) => return,
        None => return,
        _ => {}
    }
    let mut reach = branch_reach(j.addr, end, |a| word(a).map(|w| (eonrs_lift::decode_arm(a, w), 4)));
    let mut a = last + 4;
    while a < j.addr + j.size + 0x4000 {
        let Some(w) = word(a) else { return };
        let insn = eonrs_lift::decode_arm(a, w);
        reach = reach.max(forward_target(a, insn));
        if is_arm_terminator(insn) && a >= reach {
            let new_size = a + 4 - j.addr;
            j.extended = new_size - j.size;
            j.size = new_size;
            return;
        }
        a += 4;
    }
}

/// A switch's case blocks belong to the function that dispatches them. When an atlas
/// record stops before some of its own jump-table targets (the tail was mislabelled as a
/// separate record, e.g. a bogus Thumb entry inside ARM code), extend the ARM slice past the
/// furthest target to the next unconditional terminator that no forward branch skips
/// (at most 16 KiB past the record). Otherwise the lifted dispatch jumps to a block the
/// function does not contain.
fn extend_to_switch_targets(image: &GameImage, j: &mut Job, tables: &[JumpTable]) {
    if j.thumb || j.size < 4 {
        return;
    }
    let end = j.addr + j.size;
    let furthest = tables
        .iter()
        .filter(|t| t.dispatch_address >= j.addr && t.dispatch_address < end)
        .flat_map(|t| t.targets.iter().map(|&x| x & !1))
        .filter(|&x| x >= end && x - end < 0x4000)
        .max();
    let Some(furthest) = furthest else { return };
    let word = |a: u32| fn_bytes(image, &j.module, a, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut extend_to = |last: u32| {
        let new_size = last + 4 - j.addr;
        j.extended += new_size - j.size;
        j.size = new_size;
    };
    let mut reach = furthest;
    // First terminator at or after the furthest case: the fallback end when forward
    // branches (or literal words that decode as branches) keep pushing `reach` past the
    // cap. Branches beyond it leave the slice as tail calls.
    let mut after_cases = None;
    let mut a = end & !3;
    while a < end + 0x4000 {
        let Some(w) = word(a) else { break };
        let insn = eonrs_lift::decode_arm(a, w);
        reach = reach.max(forward_target(a, insn));
        if is_arm_terminator(insn) {
            if a >= reach {
                return extend_to(a);
            }
            if a >= furthest && after_cases.is_none() {
                after_cases = Some(a);
            }
        }
        a += 4;
    }
    if let Some(last) = after_cases {
        extend_to(last);
    }
}

/// Target of a non-linking direct branch that jumps forward by less than 16 KiB, else 0.
fn forward_target(pc: u32, insn: eonrs_lift::ArmInsn) -> u32 {
    match insn {
        eonrs_lift::ArmInsn::Branch { link: false, target, .. } if target > pc && target - pc < 0x4000 => target,
        _ => 0,
    }
}

/// Furthest forward branch target in `[start, end)`, decoded with `decode` (which
/// returns the instruction and its width). Literal-pool words may decode as branches;
/// that only makes the extension continue a little further.
fn branch_reach(start: u32, end: u32, decode: impl Fn(u32) -> Option<(eonrs_lift::ArmInsn, u32)>) -> u32 {
    let mut reach = 0;
    let mut a = start;
    while a < end {
        let Some((insn, width)) = decode(a) else { break };
        reach = reach.max(forward_target(a, insn));
        a += width;
    }
    reach
}

/// Thumb variant of [`extend_fallthrough`]: decode linearly (skipping literal-pool
/// words named by `LDR rd, [pc, #imm]`); if the last instruction can fall through,
/// continue to the next unconditional terminator. Stops at an atlas ARM record's
/// boundary only via the 16 KiB cap, since mislabelled ARM tails are the usual cause.
fn extend_fallthrough_thumb(image: &GameImage, j: &mut Job) {
    use eonrs_lift::{arm_decode::AddrOffset, ArmInsn};
    if j.size < 2 {
        return;
    }
    let half = |a: u32| fn_bytes(image, &j.module, a, 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let decode = |a: u32| -> Option<(ArmInsn, u32)> {
        let h = half(a)?;
        let (insn, width) = eonrs_lift::decode_thumb(a, h, half(a + 2));
        Some((insn, width))
    };
    let end = j.addr + j.size;
    let mut literals = BTreeSet::new();
    let mut a = j.addr;
    let mut last = None;
    while a < end {
        if literals.contains(&(a & !3)) {
            a += 2;
            continue;
        }
        let Some((insn, width)) = decode(a) else { return };
        if a + width > end {
            break;
        }
        if let ArmInsn::SingleTransfer { load: true, rn: 15, offset: AddrOffset::Imm(off), .. } = insn {
            let l = ((a + 4) & !3) + off;
            literals.insert(l);
        }
        last = Some(insn);
        a += width;
    }
    match last {
        Some(insn) if !is_arm_terminator(insn) => {}
        _ => return,
    }
    let mut reach = branch_reach(j.addr, a, decode);
    let mut a = a;
    while a < end + 0x4000 {
        let Some((insn, width)) = decode(a) else { return };
        reach = reach.max(forward_target(a, insn));
        if is_arm_terminator(insn) && a >= reach {
            let new_size = a + width - j.addr;
            j.extended = new_size - j.size;
            j.size = new_size;
            return;
        }
        a += width;
    }
}

/// Direct `BL`/`BLX`/`B` targets that land strictly inside an atlas record of the
/// become extra entry points (the atlas sometimes merges a function into
/// its predecessor). Each is lifted from the target to the end of the containing record.
fn derive_entries(image: &GameImage, jobs: &[Job], jump_tables: &BTreeMap<String, Vec<JumpTable>>) -> Vec<Job> {
    use eonrs_lift::{decode_arm, decode_thumb, ArmInsn};
    let mut by_module: BTreeMap<&str, Vec<&Job>> = BTreeMap::new();
    for j in jobs {
        by_module.entry(&j.module).or_default().push(j);
    }
    for v in by_module.values_mut() {
        v.sort_by_key(|j| j.addr);
    }
    let starts: BTreeSet<(&str, u32)> = jobs.iter().map(|j| (j.module.as_str(), j.addr)).collect();
    let mut found: BTreeMap<(String, u32), Job> = BTreeMap::new();
    for j in jobs {
        let bytes = fn_bytes(image, &j.module, j.addr, j.size).unwrap();
        let mut targets: Vec<(u32, bool)> = Vec::new();
        if j.thumb {
            let mut off = 0usize;
            // Literal loaded into each low register by `ldr rN, [pc, #imm]`, for the
            // position-independent code-pointer idiom `ldr rN, =rel; ...; add rN, pc`.
            let mut pc_literal: [Option<u32>; 8] = [None; 8];
            while off + 2 <= bytes.len() {
                let pc = j.addr + off as u32;
                let h = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
                let suffix = bytes.get(off + 2..off + 4).map(|b| u16::from_le_bytes([b[0], b[1]]));
                if h & 0xF800 == 0x4800 {
                    let lit = ((pc + 4) & !3) + u32::from(h & 0xFF) * 4;
                    pc_literal[usize::from((h >> 8) & 7)] = fn_bytes(image, &j.module, lit, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                } else if h & 0xFF78 == 0x4478 && h & 0x80 == 0 {
                    // add rN, pc (rN low): rN = rel + pc + 4. Odd results are Thumb code.
                    if let Some(rel) = pc_literal[usize::from(h & 7)].take() {
                        let t = rel.wrapping_add(pc + 4);
                        if t & 1 != 0 {
                            targets.push((t & !1, true));
                        }
                    }
                }
                let (insn, width) = decode_thumb(pc, h, suffix);
                match insn {
                    // Like ARM: calls, and plain branches that leave the record (tail
                    // branches, e.g. into Thumb code the atlas labels ARM).
                    ArmInsn::Branch { link, target, .. } if link || target < j.addr || target >= j.addr + j.size => targets.push((target, true)),
                    ArmInsn::BlxImm { target } => targets.push((target, false)),
                    _ => {}
                }
                off += width as usize;
            }
        } else {
            // `add rX, pc, #imm` then `bx rX`: an interworking veneer into the code at
            // pc + 8 + imm (Thumb when odd), e.g. main:0x00100938 entering Thumb at 0x100940.
            let mut pc_relative: Option<(u8, u32)> = None;
            for (i, c) in bytes.chunks_exact(4).enumerate() {
                let pc = j.addr + 4 * i as u32;
                let insn = decode_arm(pc, u32::from_le_bytes([c[0], c[1], c[2], c[3]]));
                match insn {
                    ArmInsn::Branch { link, target, .. } if link || target < j.addr || target >= j.addr + j.size => targets.push((target, false)),
                    ArmInsn::BlxImm { target } => targets.push((target, true)),
                    ArmInsn::Bx { rm, .. } => {
                        if let Some((rd, t)) = pc_relative {
                            if rd == rm {
                                targets.push((t & !1, t & 1 != 0));
                            }
                        }
                    }
                    _ => {}
                }
                pc_relative = match insn {
                    ArmInsn::DataProc { cond: 14, op: eonrs_lift::DataOp::Add, rn: 15, rd, rhs: eonrs_lift::arm_decode::ShiftedOperand::Imm { value, .. }, .. } if rd != 15 => {
                        Some((rd, pc.wrapping_add(8).wrapping_add(value)))
                    }
                    _ => None,
                };
            }
        }
        // Switch cases outside the dispatching slice are tail calls, so each needs an
        // entry (e.g. a second switch the slice took in when it was extended).
        let end = j.addr + j.size;
        for t in jump_tables.get(&j.module).into_iter().flatten().filter(|t| t.dispatch_address >= j.addr && t.dispatch_address < end) {
            targets.extend(t.targets.iter().filter(|&&x| (x & !1) < j.addr || (x & !1) >= end).map(|&x| (x & !1, x & 1 != 0)));
        }
        add_targets(&mut found, &by_module, &starts, &j.module, targets);
    }
    add_targets(&mut found, &by_module, &starts, "main", init_array_targets(image));
    add_targets(&mut found, &by_module, &starts, "main", data_pointer_targets(image, by_module.get("main").map_or(&[][..], |v| &v[..])));
    found.into_values().collect()
}

/// Functions reached only through pointers in code.bin's `.rodata`/`.data` (vtables,
/// callback tables) whose atlas record was merged into the function before them. A data
/// word counts as such a pointer when it addresses the inside of a record of the same ISA
/// (odd = Thumb) right after an unconditional terminator (`pop {..pc}`, `bx lr`, `b`):
/// that is where a merged second function starts. Padding NOPs (`mov r0, r0`, Thumb
/// `mov r8, r8`) between the terminator and the target are skipped, and a target preceded
/// only by padding back to the record start counts too (main:0x003397FC: the record
/// starts with one `mov r0, r0`, the function after it, reached through a vtable at
/// 0x005DC9D0). A target whose first instruction pushes `lr` (`push {.., lr}`,
/// `str lr, [sp, #-4]!`) counts too, whatever precedes it: main:0x00339784 follows
/// a function that ends `pop {r4-r6, lr}` and falls into it (vtable 0x005DC9D4).
/// Pointers to record starts need nothing.
fn data_pointer_targets(image: &GameImage, records: &[&Job]) -> Vec<(u32, bool)> {
    const ARM_NOP: u32 = 0xE1A0_0000;
    const THUMB_NOP: u16 = 0x46C0;
    use eonrs_lift::{decode_arm, decode_thumb, ArmInsn};
    let cb = &image.code_bin;
    let (text_lo, text_hi) = (cb.text.vaddr, cb.text_end_vaddr());
    let half = |a: u32| fn_bytes(image, "main", a, 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let word = |a: u32| fn_bytes(image, "main", a, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let thumb_terminator = |at: u32| -> bool {
        let Some(h) = half(at) else { return false };
        match decode_thumb(at, h, half(at + 2)).0 {
            ArmInsn::BlockTransfer { load: true, reg_mask, .. } => reg_mask & 0x8000 != 0,
            ArmInsn::Bx { link: false, cond: 14, .. } => true,
            ArmInsn::Branch { link: false, cond: 14, .. } => true,
            _ => false,
        }
    };
    let mut out = Vec::new();
    for bytes in [cb.rodata_bytes(), cb.data_bytes()] {
        for c in bytes.chunks_exact(4) {
            let w = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let (t, thumb) = (w & !1, w & 1 != 0);
            if t < text_lo || t >= text_hi || (!thumb && t & 3 != 0) {
                continue;
            }
            let idx = records.partition_point(|r| r.addr <= t);
            if idx == 0 {
                continue;
            }
            let r = records[idx - 1];
            if r.addr == t || t >= r.addr + r.size || r.thumb != thumb {
                continue;
            }
            let pushes_lr = if thumb {
                half(t).is_some_and(|h| h & 0xFF00 == 0xB500)
            } else {
                word(t).is_some_and(|w| w & 0xFFFF_4000 == 0xE92D_4000 || w == 0xE52D_E004)
            };
            let after_terminator = pushes_lr || if thumb {
                let mut at = t - 2;
                while at > r.addr && half(at) == Some(THUMB_NOP) {
                    at -= 2;
                }
                (at == r.addr && half(at) == Some(THUMB_NOP)) || thumb_terminator(at)
            } else {
                let mut at = t - 4;
                while at > r.addr && word(at) == Some(ARM_NOP) {
                    at -= 4;
                }
                (at == r.addr && word(at) == Some(ARM_NOP)) || word(at).is_some_and(|x| is_arm_terminator(decode_arm(at, x)))
            };
            if after_terminator {
                out.push((t, thumb));
            }
        }
    }
    out
}

/// Record each target that starts strictly inside a record as a derived job running
/// to the end of that record.
fn add_targets(found: &mut BTreeMap<(String, u32), Job>, by_module: &BTreeMap<&str, Vec<&Job>>, starts: &BTreeSet<(&str, u32)>, module: &str, targets: Vec<(u32, bool)>) {
    let Some(list) = by_module.get(module) else { return };
    for (t, thumb) in targets {
        if (!thumb && t & 3 != 0) || starts.contains(&(module, t)) {
            continue;
        }
        // Containing record: last start <= t.
        let idx = list.partition_point(|r| r.addr <= t);
        if idx == 0 {
            continue;
        }
        let r = list[idx - 1];
        // The branch kind says which ISA the target is; the record's label may be
        // wrong (crt0 veneers such as `add ip, pc, #1; bx ip` sit inside Thumb records).
        if t >= r.addr + r.size {
            continue;
        }
        found.entry((module.to_string(), t)).or_insert(Job { module: module.to_string(), addr: t, size: r.addr + r.size - t, thumb, derived: true, extended: 0 });
    }
}

/// Static constructors of code.bin. The crt0 init loop (`ldr r4,=rel; add r4,pc;
/// ldr r5,=rel; add r5,pc; b test; loop: ldr r0,[r4]; adds r0,r0,r4; blx r0; ...`)
/// walks a table of self-relative pointers. Those targets are reached only
/// indirectly, and some start inside atlas records.
fn init_array_targets(image: &GameImage) -> Vec<(u32, bool)> {
    const TAIL: [u8; 14] = [0x03, 0xe0, 0x20, 0x68, 0x00, 0x19, 0x80, 0x47, 0x24, 0x1d, 0xac, 0x42, 0xf9, 0xd1];
    let text = image.code_bin.text_bytes();
    let base = image.code_bin.text.vaddr;
    let half = |a: u32| fn_bytes(image, "main", a, 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    // The table sits in .rodata; code.bin's sections are laid out contiguously from .text.
    let word = |a: u32| {
        let off = a.checked_sub(base)? as usize;
        let b = image.code_bin.raw_bytes.get(off..off + 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    // `ldr rN, [pc, #imm]` at `at`, then `add rN, pc` at `at + 2` (pc reads as at + 6).
    let pc_rel = |at: u32| -> Option<u32> {
        let ldr = half(at)?;
        let add = half(at + 2)?;
        if ldr & 0xF800 != 0x4800 || add & 0xFF78 != 0x4478 {
            return None;
        }
        let lit = ((at + 4) & !3) + (ldr as u32 & 0xFF) * 4;
        Some(word(lit)?.wrapping_add(at + 6))
    };
    let mut out = Vec::new();
    for (off, _) in text.windows(TAIL.len()).enumerate().filter(|(off, w)| off % 2 == 0 && *w == TAIL) {
        let s = base + off as u32;
        let (Some(start), Some(end)) = (pc_rel(s - 8), pc_rel(s - 4)) else { continue };
        if end < start || end - start > 0x10000 {
            continue;
        }
        let mut a = start;
        while a < end {
            if let Some(w) = word(a) {
                let t = w.wrapping_add(a);
                out.push((t & !1, t & 1 != 0));
            }
            a += 4;
        }
    }
    out
}

/// Coarse instruction class for gap reports.
pub fn classify(word: u32, thumb: bool) -> &'static str {
    if thumb {
        return match word >> 11 {
            0x1D => "thumb BLX suffix / undefined",
            0x1E | 0x1F => "thumb BL pair (malformed)",
            _ if word >> 8 == 0xDE => "thumb UDF",
            _ if word >> 8 == 0xB6 => "thumb CPS/SETEND",
            _ => "thumb other",
        };
    }
    let cond = word >> 28;
    if cond == 0xF {
        return "unconditional space (PLD/CPS/SRS/RFE/...)";
    }
    if word & 0x0FF0_00F0 == 0x0190_0090 || word & 0x0FF0_00F0 == 0x0180_0090 || word & 0x0FB0_00F0 == 0x01B0_0090 || word & 0x0FB0_00F0 == 0x01A0_0090 || word & 0x0FF0_00F0 == 0x01D0_0090 || word & 0x0FF0_00F0 == 0x01C0_0090 || word & 0x0FF0_00F0 == 0x01F0_0090 || word & 0x0FF0_00F0 == 0x01E0_0090 {
        return "LDREX/STREX family";
    }
    if word & 0x0F80_00F0 == 0x0080_0090 {
        return "long multiply (UMULL/SMULL/UMLAL/SMLAL)";
    }
    if word & 0x0FF0_00F0 == 0x0040_0090 {
        return "UMAAL";
    }
    if word & 0x0FB0_0FF0 == 0x0100_0090 {
        return "SWP/SWPB";
    }
    if word & 0x0F90_0090 == 0x0100_0080 {
        return "signed halfword multiply (SMULxy/SMLAxy/SMULWy/...)";
    }
    if word & 0x0F90_00F0 == 0x0100_0050 {
        return "saturating add/sub (QADD/QSUB/...)";
    }
    if word & 0x0FB0_00F0 == 0x0100_0000 || word & 0x0DB0_F000 == 0x0120_F000 {
        return "MRS/MSR";
    }
    if (word >> 25) & 7 == 3 && word & 0x10 != 0 {
        return "ARMv6 media (pack/sat/SIMD/USAD/extend-add/SEL)";
    }
    if (word >> 26) & 3 == 3 {
        return if (word >> 8) & 0xE == 0xA { "VFP (unsupported form)" } else { "coprocessor (MRC/MCR/CDP/LDC)" };
    }
    if word & 0x0FFF_FFFF == 0x0320_F000 || word & 0x0FFF_FF00 == 0x0320_F000 {
        return "hint (NOP/YIELD/WFE/WFI/SEV)";
    }
    if word & 0x0FF0_00F0 == 0x0120_0070 {
        return "BKPT";
    }
    if (word >> 25) & 7 == 3 {
        return "undefined (media space)";
    }
    "other"
}

/// Shard a function belongs to: a hash of `(module, entry)`, stable across atlas edits.
pub fn shard_of(job: &Job) -> usize {
    let mut h = crate::Fnv::new();
    h.write(job.module.as_bytes());
    h.write(&job.addr.to_le_bytes());
    (h.finish() % SHARDS as u64) as usize
}

/// Indices into `plan.jobs` of each shard's functions, in plan order.
pub fn shard_jobs(plan: &Plan) -> Vec<Vec<usize>> {
    let mut out = vec![Vec::new(); SHARDS];
    for (i, j) in plan.jobs.iter().enumerate() {
        out[shard_of(j)].push(i);
    }
    out
}

/// Everything a shard's generated source depends on besides the lifter/generator code:
/// each function's slot, bounds, ISA, flags, bytes and jump tables, plus the code.bin-wide
/// switch8 helper and runtime-literal lists.
pub fn shard_key(plan: &Plan, jobs: &[usize], fingerprint: &str) -> String {
    let mut h = crate::Fnv::new();
    h.write(fingerprint.as_bytes());
    h.write(format!("{:?}{:?}", plan.switch8, plan.runtime_literals).as_bytes());
    for &i in jobs {
        let j = &plan.jobs[i];
        let slot = plan.modules.iter().position(|m| *m == j.module).unwrap();
        h.write(format!("|{}#{slot}@{:X}+{:X} t{} d{} e{}|", j.module, j.addr, j.size, j.thumb, j.derived, j.extended).as_bytes());
        h.write(fn_bytes(&plan.image, &j.module, j.addr, j.size).unwrap_or(&[]));
        for t in plan.jump_tables.get(&j.module).into_iter().flatten() {
            if t.dispatch_address >= j.addr && t.dispatch_address < j.addr + j.size {
                h.write(format!("{t:?}").as_bytes());
            }
        }
    }
    format!("{:016x}", h.finish())
}

/// Generate one shard's Rust source from the plan's jobs at `jobs`.
pub fn generate_shard(plan: &Plan, shard: usize, jobs: &[usize]) -> String {
    let mut out = format!(
        "// AUTO-GENERATED by crates/eonrs-gen (`cargo lift`): shard {shard:02} of the lifted game.\n// DO NOT EDIT OR COMMIT: generated from the player's own dump; change the generator instead.\n"
    );
    let mut table = String::new();
    let mut gaps = String::new();
    let mut failed = String::new();
    let empty = Vec::new();
    let (mut lifted, mut gap_count) = (0usize, 0usize);
    let (mut linear_sites, mut linear_funcs) = (0usize, 0usize);
    for job in jobs.iter().map(|&i| &plan.jobs[i]) {
        let slot = plan.modules.iter().position(|m| *m == job.module).unwrap() as u32;
        let bytes = fn_bytes(&plan.image, &job.module, job.addr, job.size).unwrap();
        let symbol = format!("f{slot}_{:08X}", job.addr);
        let tables: Vec<JumpTable> = plan
            .jump_tables
            .get(&job.module)
            .unwrap_or(&empty)
            .iter()
            .filter(|t| t.dispatch_address >= job.addr && t.dispatch_address < job.addr + job.size)
            .cloned()
            .collect();
        let input = LiftInput { module: &job.module, symbol: &symbol, entry_addr: job.addr, bytes, jump_tables: &tables };
        let opts = LiftOptions {
            thumb: job.thumb,
            switch8_helpers: if job.thumb { &plan.switch8 } else { &[] },
            base_slot: (slot != 0).then_some(slot),
            boot: true,
            runtime_literals: if slot == 0 { &plan.runtime_literals } else { &[] },
        };
        match lift_with_options(&input, &opts) {
            Ok(f) => {
                lifted += 1;
                let linear = if job.thumb { f.gaps.len() } else { linear_arm_unknowns(job.addr, bytes) };
                linear_sites += linear;
                linear_funcs += usize::from(linear != 0);
                for &(a, w) in &f.gaps {
                    gap_count += 1;
                    writeln!(gaps, "({:?}, 0x{:X}, 0x{a:X}, 0x{w:X}, {}, {:?}),", job.module, job.addr, job.thumb, classify(w, job.thumb)).unwrap();
                }
                out.push_str(&f.rust_source);
                writeln!(table, "({:?}, 0x{:X}, {}, {symbol} as eonrs_cpu::LiftedFn),", job.module, job.addr, job.thumb).unwrap();
            }
            Err(e) => {
                writeln!(failed, "({:?}, 0x{:X}, {}, {:?}),", job.module, job.addr, job.thumb, e.to_string()).unwrap();
            }
        }
    }
    let _ = gap_count;
    writeln!(out, "/// `(module, entry, thumb, function)`.").unwrap();
    writeln!(out, "pub static FUNCS: &[(&str, u32, bool, eonrs_cpu::LiftedFn)] = &[\n{table}];").unwrap();
    writeln!(out, "/// `(module, function entry, address, word, thumb, class)` for every untranslated instruction.").unwrap();
    writeln!(out, "pub static GAPS: &[(&str, u32, u32, u32, bool, &str)] = &[\n{gaps}];").unwrap();
    writeln!(out, "/// `(module, entry, thumb, error)` for functions that could not be lifted at all.").unwrap();
    writeln!(out, "pub static FAILED: &[(&str, u32, bool, &str)] = &[\n{failed}];").unwrap();
    writeln!(out, "pub const ATTEMPTED: usize = {};\npub const LIFTED: usize = {lifted};", jobs.len()).unwrap();
    writeln!(out, "pub const DERIVED: usize = {};", jobs.iter().filter(|&&i| plan.jobs[i].derived).count()).unwrap();
    writeln!(out, "pub const EXTENDED: usize = {};", jobs.iter().filter(|&&i| plan.jobs[i].extended != 0).count()).unwrap();
    writeln!(out, "/// Gap sites / functions a straight linear decode of the same slices would report.").unwrap();
    writeln!(out, "pub const LINEAR_GAP_SITES: usize = {linear_sites};\npub const LINEAR_GAP_FUNCS: usize = {linear_funcs};").unwrap();
    out
}

/// Unknown words in a linear decode of an ARM slice, skipping words named by
/// PC-relative `LDR`/`VLDR` (the Step 7 behaviour, kept for before/after reporting).
fn linear_arm_unknowns(addr: u32, bytes: &[u8]) -> usize {
    use eonrs_lift::{arm_decode::AddrOffset, ArmInsn, VfpInsn};
    let words: Vec<(u32, ArmInsn)> = bytes
        .chunks_exact(4)
        .enumerate()
        .map(|(i, c)| {
            let a = addr + 4 * i as u32;
            (a, eonrs_lift::decode_arm(a, u32::from_le_bytes([c[0], c[1], c[2], c[3]])))
        })
        .collect();
    let mut literals = BTreeSet::new();
    for &(a, insn) in &words {
        match insn {
            ArmInsn::SingleTransfer { load: true, pre_index: true, rn: 15, add, offset: AddrOffset::Imm(off), .. } => {
                literals.insert(if add { a + 8 + off } else { (a + 8).wrapping_sub(off) });
            }
            ArmInsn::Vfp { op: VfpInsn::LoadStore { load: true, rn: 15, add, imm, double, .. }, .. } => {
                let l = if add { a + 8 + imm } else { (a + 8).wrapping_sub(imm) };
                literals.insert(l);
                if double {
                    literals.insert(l + 4);
                }
            }
            _ => {}
        }
    }
    words.iter().filter(|(a, i)| matches!(i, ArmInsn::Unknown(_)) && !literals.contains(a)).count()
}
