//! The statically lifted game: every Progress Atlas function of code.bin and the 145 CROs,
//! lifted from the player's own dump by `eonrs-gen` (`cargo lift`) into 16 shard crates
//! that compile in parallel. Without a generated lift the tables are empty.
//!
//! Besides the lifted functions this exposes the function table itself ([`functions`]:
//! module, entry, size, ISA), which the boot runner's interpreter uses with or without the
//! `lifted` feature.

use std::sync::OnceLock;

use eonrs_cpu::{LiftedFn, ModuleFns};

include!(env!("EONRS_GAME_META"));

/// `functions.bin` from `eonrs-gen`: 12-byte little-endian records
/// `(module slot u16, thumb u8, 0u8, entry u32, size u32)`.
static FUNCTION_TABLE: &[u8] = include_bytes!(env!("EONRS_GAME_FUNCTIONS"));

/// Fingerprint of the lifter and generator sources this crate was built against.
pub const LIFTER_FINGERPRINT: &str = env!("EONRS_LIFTER_FINGERPRINT");

/// Whether the generated shards were made by a different lifter/generator than the one in
/// this checkout (rerun `cargo lift`).
pub fn lift_is_stale() -> bool {
    !GEN_FINGERPRINT.is_empty() && GEN_FINGERPRINT != LIFTER_FINGERPRINT
}

/// Whether this build links the lifted shards (the `lifted` feature).
pub const HAS_LIFTED_CODE: bool = cfg!(feature = "lifted");

type Entry = (&'static str, u32, bool, LiftedFn);
/// `(module, function entry, address, word, thumb, class)` for every untranslated instruction.
pub type Gap = (&'static str, u32, u32, u32, bool, &'static str);
type Failed = (&'static str, u32, bool, &'static str);

macro_rules! shards {
    ($($s:ident),*) => {
        #[cfg(feature = "lifted")]
        static SHARD_FUNCS: &[&[Entry]] = &[$($s::FUNCS),*];
        #[cfg(feature = "lifted")]
        static SHARD_GAPS: &[&[Gap]] = &[$($s::GAPS),*];
        #[cfg(feature = "lifted")]
        static SHARD_FAILED: &[&[Failed]] = &[$($s::FAILED),*];
        /// Atlas functions handed to the lifter / lifted successfully (gaps included).
        #[cfg(feature = "lifted")]
        pub const ATTEMPTED: usize = 0 $(+ $s::ATTEMPTED)*;
        /// Extra entry points derived from direct branches into atlas records.
        #[cfg(feature = "lifted")]
        pub const DERIVED: usize = 0 $(+ $s::DERIVED)*;
        /// Records (ARM or Thumb) extended past their atlas end because their last instruction falls through.
        #[cfg(feature = "lifted")]
        pub const EXTENDED: usize = 0 $(+ $s::EXTENDED)*;
        #[cfg(feature = "lifted")]
        pub const LIFTED: usize = 0 $(+ $s::LIFTED)*;
        /// Gap sites / functions a linear decode of the same slices would report (before/after for reachability decoding).
        #[cfg(feature = "lifted")]
        pub const LINEAR_GAP_SITES: usize = 0 $(+ $s::LINEAR_GAP_SITES)*;
        #[cfg(feature = "lifted")]
        pub const LINEAR_GAP_FUNCS: usize = 0 $(+ $s::LINEAR_GAP_FUNCS)*;
    };
}

shards!(
    eonrs_game_s00, eonrs_game_s01, eonrs_game_s02, eonrs_game_s03, eonrs_game_s04, eonrs_game_s05, eonrs_game_s06, eonrs_game_s07,
    eonrs_game_s08, eonrs_game_s09, eonrs_game_s10, eonrs_game_s11, eonrs_game_s12, eonrs_game_s13, eonrs_game_s14, eonrs_game_s15
);

#[cfg(not(feature = "lifted"))]
static SHARD_FUNCS: &[&[Entry]] = &[];
#[cfg(not(feature = "lifted"))]
static SHARD_GAPS: &[&[Gap]] = &[];
#[cfg(not(feature = "lifted"))]
static SHARD_FAILED: &[&[Failed]] = &[];
#[cfg(not(feature = "lifted"))]
pub const ATTEMPTED: usize = 0;
#[cfg(not(feature = "lifted"))]
pub const DERIVED: usize = 0;
#[cfg(not(feature = "lifted"))]
pub const EXTENDED: usize = 0;
#[cfg(not(feature = "lifted"))]
pub const LIFTED: usize = 0;
#[cfg(not(feature = "lifted"))]
pub const LINEAR_GAP_SITES: usize = 0;
#[cfg(not(feature = "lifted"))]
pub const LINEAR_GAP_FUNCS: usize = 0;

pub fn gaps() -> impl Iterator<Item = &'static Gap> {
    SHARD_GAPS.iter().flat_map(|s| s.iter())
}

pub fn failed() -> impl Iterator<Item = &'static Failed> {
    SHARD_FAILED.iter().flat_map(|s| s.iter())
}

/// Per-module lifted-function tables in slot order (`MODULE_NAMES`; slot 0 is code.bin).
/// Without the `lifted` feature every module has an empty table.
pub fn modules() -> &'static [ModuleFns] {
    static MODULES: OnceLock<Vec<ModuleFns>> = OnceLock::new();
    MODULES.get_or_init(|| {
        let mut per: Vec<Vec<(u32, bool, LiftedFn)>> = vec![Vec::new(); MODULE_NAMES.len()];
        for &(m, off, thumb, f) in SHARD_FUNCS.iter().flat_map(|s| s.iter()) {
            if let Some(i) = MODULE_NAMES.iter().position(|n| *n == m) {
                per[i].push((off, thumb, f));
            }
        }
        for v in &mut per {
            v.sort_unstable_by_key(|e| e.0);
        }
        MODULE_NAMES
            .iter()
            .zip(per)
            .map(|(&name, funcs)| ModuleFns { name, funcs: Box::leak(funcs.into_boxed_slice()) })
            .collect()
    })
}

/// One function the generator planned (lifted or not): what the lifted function covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FnInfo {
    /// Index into [`MODULE_NAMES`] (0 = code.bin).
    pub module: u16,
    pub thumb: bool,
    /// Entry (absolute for code.bin, module-relative for CROs).
    pub addr: u32,
    /// Bytes covered, including any fall-through or switch-target extension.
    pub size: u32,
}

/// Every planned function, sorted by `(module, addr)`.
pub fn functions() -> &'static [FnInfo] {
    static TABLE: OnceLock<Vec<FnInfo>> = OnceLock::new();
    TABLE.get_or_init(|| {
        FUNCTION_TABLE
            .chunks_exact(12)
            .map(|c| FnInfo {
                module: u16::from_le_bytes([c[0], c[1]]),
                thumb: c[2] != 0,
                addr: u32::from_le_bytes([c[4], c[5], c[6], c[7]]),
                size: u32::from_le_bytes([c[8], c[9], c[10], c[11]]),
            })
            .collect()
    })
}
