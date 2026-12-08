//! The statically lifted game: every Progress Atlas function of code.bin and the 145 CROs,
//! lifted at build time from the player's own dump (see `gen/lift_all.rs`) and split over
//! 16 shard crates so they compile in parallel. Without a dump the tables are empty.

use std::sync::OnceLock;

use eonrs_runtime::{LiftedFn, ModuleFns};

include!(concat!(env!("OUT_DIR"), "/meta.rs"));

type Entry = (&'static str, u32, bool, LiftedFn);

static SHARD_FUNCS: [&[Entry]; 16] = [
    &eonrs_game_s00::FUNCS,
    &eonrs_game_s01::FUNCS,
    &eonrs_game_s02::FUNCS,
    &eonrs_game_s03::FUNCS,
    &eonrs_game_s04::FUNCS,
    &eonrs_game_s05::FUNCS,
    &eonrs_game_s06::FUNCS,
    &eonrs_game_s07::FUNCS,
    &eonrs_game_s08::FUNCS,
    &eonrs_game_s09::FUNCS,
    &eonrs_game_s10::FUNCS,
    &eonrs_game_s11::FUNCS,
    &eonrs_game_s12::FUNCS,
    &eonrs_game_s13::FUNCS,
    &eonrs_game_s14::FUNCS,
    &eonrs_game_s15::FUNCS,
];

/// `(module, function entry, address, word, thumb, class)` for every untranslated instruction.
pub type Gap = (&'static str, u32, u32, u32, bool, &'static str);
static SHARD_GAPS: [&[Gap]; 16] = [
    eonrs_game_s00::GAPS,
    eonrs_game_s01::GAPS,
    eonrs_game_s02::GAPS,
    eonrs_game_s03::GAPS,
    eonrs_game_s04::GAPS,
    eonrs_game_s05::GAPS,
    eonrs_game_s06::GAPS,
    eonrs_game_s07::GAPS,
    eonrs_game_s08::GAPS,
    eonrs_game_s09::GAPS,
    eonrs_game_s10::GAPS,
    eonrs_game_s11::GAPS,
    eonrs_game_s12::GAPS,
    eonrs_game_s13::GAPS,
    eonrs_game_s14::GAPS,
    eonrs_game_s15::GAPS,
];
static SHARD_FAILED: [&[(&str, u32, bool, &str)]; 16] = [
    eonrs_game_s00::FAILED,
    eonrs_game_s01::FAILED,
    eonrs_game_s02::FAILED,
    eonrs_game_s03::FAILED,
    eonrs_game_s04::FAILED,
    eonrs_game_s05::FAILED,
    eonrs_game_s06::FAILED,
    eonrs_game_s07::FAILED,
    eonrs_game_s08::FAILED,
    eonrs_game_s09::FAILED,
    eonrs_game_s10::FAILED,
    eonrs_game_s11::FAILED,
    eonrs_game_s12::FAILED,
    eonrs_game_s13::FAILED,
    eonrs_game_s14::FAILED,
    eonrs_game_s15::FAILED,
];

/// Atlas functions handed to the lifter / lifted successfully (gaps included).
pub const ATTEMPTED: usize = eonrs_game_s00::ATTEMPTED + eonrs_game_s01::ATTEMPTED + eonrs_game_s02::ATTEMPTED + eonrs_game_s03::ATTEMPTED + eonrs_game_s04::ATTEMPTED + eonrs_game_s05::ATTEMPTED + eonrs_game_s06::ATTEMPTED + eonrs_game_s07::ATTEMPTED + eonrs_game_s08::ATTEMPTED + eonrs_game_s09::ATTEMPTED + eonrs_game_s10::ATTEMPTED + eonrs_game_s11::ATTEMPTED + eonrs_game_s12::ATTEMPTED + eonrs_game_s13::ATTEMPTED + eonrs_game_s14::ATTEMPTED + eonrs_game_s15::ATTEMPTED;
/// Extra entry points derived from direct branches into atlas records.
pub const DERIVED: usize = eonrs_game_s00::DERIVED + eonrs_game_s01::DERIVED + eonrs_game_s02::DERIVED + eonrs_game_s03::DERIVED + eonrs_game_s04::DERIVED + eonrs_game_s05::DERIVED + eonrs_game_s06::DERIVED + eonrs_game_s07::DERIVED + eonrs_game_s08::DERIVED + eonrs_game_s09::DERIVED + eonrs_game_s10::DERIVED + eonrs_game_s11::DERIVED + eonrs_game_s12::DERIVED + eonrs_game_s13::DERIVED + eonrs_game_s14::DERIVED + eonrs_game_s15::DERIVED;
/// Records (ARM or Thumb) extended past their atlas end because their last instruction falls through.
pub const EXTENDED: usize = eonrs_game_s00::EXTENDED + eonrs_game_s01::EXTENDED + eonrs_game_s02::EXTENDED + eonrs_game_s03::EXTENDED + eonrs_game_s04::EXTENDED + eonrs_game_s05::EXTENDED + eonrs_game_s06::EXTENDED + eonrs_game_s07::EXTENDED + eonrs_game_s08::EXTENDED + eonrs_game_s09::EXTENDED + eonrs_game_s10::EXTENDED + eonrs_game_s11::EXTENDED + eonrs_game_s12::EXTENDED + eonrs_game_s13::EXTENDED + eonrs_game_s14::EXTENDED + eonrs_game_s15::EXTENDED;
pub const LIFTED: usize = eonrs_game_s00::LIFTED + eonrs_game_s01::LIFTED + eonrs_game_s02::LIFTED + eonrs_game_s03::LIFTED + eonrs_game_s04::LIFTED + eonrs_game_s05::LIFTED + eonrs_game_s06::LIFTED + eonrs_game_s07::LIFTED + eonrs_game_s08::LIFTED + eonrs_game_s09::LIFTED + eonrs_game_s10::LIFTED + eonrs_game_s11::LIFTED + eonrs_game_s12::LIFTED + eonrs_game_s13::LIFTED + eonrs_game_s14::LIFTED + eonrs_game_s15::LIFTED;

/// Gap sites / functions a linear decode of the same slices would report (before/after for reachability decoding).
pub const LINEAR_GAP_SITES: usize = eonrs_game_s00::LINEAR_GAP_SITES + eonrs_game_s01::LINEAR_GAP_SITES + eonrs_game_s02::LINEAR_GAP_SITES + eonrs_game_s03::LINEAR_GAP_SITES + eonrs_game_s04::LINEAR_GAP_SITES + eonrs_game_s05::LINEAR_GAP_SITES + eonrs_game_s06::LINEAR_GAP_SITES + eonrs_game_s07::LINEAR_GAP_SITES + eonrs_game_s08::LINEAR_GAP_SITES + eonrs_game_s09::LINEAR_GAP_SITES + eonrs_game_s10::LINEAR_GAP_SITES + eonrs_game_s11::LINEAR_GAP_SITES + eonrs_game_s12::LINEAR_GAP_SITES + eonrs_game_s13::LINEAR_GAP_SITES + eonrs_game_s14::LINEAR_GAP_SITES + eonrs_game_s15::LINEAR_GAP_SITES;
pub const LINEAR_GAP_FUNCS: usize = eonrs_game_s00::LINEAR_GAP_FUNCS + eonrs_game_s01::LINEAR_GAP_FUNCS + eonrs_game_s02::LINEAR_GAP_FUNCS + eonrs_game_s03::LINEAR_GAP_FUNCS + eonrs_game_s04::LINEAR_GAP_FUNCS + eonrs_game_s05::LINEAR_GAP_FUNCS + eonrs_game_s06::LINEAR_GAP_FUNCS + eonrs_game_s07::LINEAR_GAP_FUNCS + eonrs_game_s08::LINEAR_GAP_FUNCS + eonrs_game_s09::LINEAR_GAP_FUNCS + eonrs_game_s10::LINEAR_GAP_FUNCS + eonrs_game_s11::LINEAR_GAP_FUNCS + eonrs_game_s12::LINEAR_GAP_FUNCS + eonrs_game_s13::LINEAR_GAP_FUNCS + eonrs_game_s14::LINEAR_GAP_FUNCS + eonrs_game_s15::LINEAR_GAP_FUNCS;

pub fn gaps() -> impl Iterator<Item = &'static Gap> {
    SHARD_GAPS.iter().flat_map(|s| s.iter())
}

pub fn failed() -> impl Iterator<Item = &'static (&'static str, u32, bool, &'static str)> {
    SHARD_FAILED.iter().flat_map(|s| s.iter())
}

/// Per-module function tables in slot order (`MODULE_NAMES`; slot 0 is code.bin).
pub fn modules() -> &'static [ModuleFns] {
    static MODULES: OnceLock<Vec<ModuleFns>> = OnceLock::new();
    MODULES.get_or_init(|| {
        let mut per: Vec<Vec<(u32, bool, LiftedFn)>> = vec![Vec::new(); MODULE_NAMES.len()];
        for &(m, off, thumb, f) in SHARD_FUNCS.iter().flat_map(|s| s.iter()) {
            if let Some(i) = MODULE_NAMES.iter().position(|n| *n == m) {
                per[i].push((off, thumb, f));
            }
        }
        MODULE_NAMES
            .iter()
            .zip(per)
            .map(|(&name, funcs)| ModuleFns { name, funcs: Box::leak(funcs.into_boxed_slice()) })
            .collect()
    })
}
