//! Core data types for imported Progress Atlas function boundaries and jump tables.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Guest instruction set mode for a function entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IsaMode {
    Arm,
    Thumb,
    DataOrPadding,
    Unknown,
}

impl IsaMode {
    pub fn from_str_lossy(s: &str) -> Self {
        if s.eq_ignore_ascii_case("arm") {
            Self::Arm
        } else if s.eq_ignore_ascii_case("thumb") {
            Self::Thumb
        } else {
            Self::Unknown
        }
    }
}

/// Verification status from Progress Atlas authored records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum VerificationStatus {
    RuntimeVerified,
    StaticVerified,
    Mapped,
    ExternalReference,
    Unresolved,
    Unverified,
}

impl VerificationStatus {
    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "RUNTIME_VERIFIED" => Self::RuntimeVerified,
            "STATIC_VERIFIED" => Self::StaticVerified,
            "MAPPED" => Self::Mapped,
            "EXTERNAL_REFERENCE" => Self::ExternalReference,
            "UNRESOLVED" => Self::Unresolved,
            _ => Self::Unverified,
        }
    }

    /// True if the function has at least static verification in the Progress Atlas.
    pub fn is_verified(self) -> bool {
        matches!(self, Self::StaticVerified | Self::RuntimeVerified)
    }
}

/// A function boundary imported from Progress Atlas (`atlas.sqlite3` + authored records).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionBoundary {
    /// Normalized module name (`"main"` for `code.bin`, or CRO name such as `"DllBattle"`).
    pub module: String,
    /// Guest virtual address (for `main`) or CRO file-relative offset (for `*.cro`).
    pub address: u32,
    /// Estimated guest byte length (`None` if only present in authored records without SQLite).
    pub size: Option<u32>,
    /// ARM or Thumb mode.
    pub mode: IsaMode,
    /// Generated/indexed symbol name (e.g. `f_00100000`, `m003_f_0001BC48`).
    pub symbol: Option<String>,
    /// Authored record ID (if backed by a record in `records.json` / `records/*.json`).
    pub record_id: Option<String>,
    /// Descriptive or original name from authored records.
    pub name: Option<String>,
    /// Verification level.
    pub status: VerificationStatus,
    /// Normalized COFF body hash from `atlas.sqlite3` (if present).
    pub body_hash: Option<String>,
}

/// Jump-table encoding kind for ARMv6 / Thumb-1 switch tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JumpTableEncoding {
    /// `ldrls pc, [pc, rX, lsl #2]` — table of absolute 32-bit addresses.
    ArmAbs32,
    /// `addls pc, pc, rX, lsl #2` — inline branch table (`b target`).
    ArmBranchTable,
    /// Relative offset table (`u8`/`u16`/`i32` offsets added to table/dispatch base).
    RelativeOffset,
    Unknown,
}

/// A structured jump table entry for indirect switch-branch resolution during lifting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JumpTable {
    pub module: String,
    pub function_address: u32,
    pub dispatch_address: u32,
    pub table_address: u32,
    pub entry_count: u32,
    pub encoding: JumpTableEncoding,
    pub targets: Vec<u32>,
    pub verified: bool,
    pub source: String,
}

/// Combined Atlas dataset produced by joining `atlas.sqlite3`, authored `records/*.json`,
/// and any external `jump_tables.json`.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct AtlasData {
    pub game: Option<String>,
    pub version: Option<String>,
    pub archive_sha256: Option<String>,
    /// Functions indexed by `(module, address)`.
    pub functions: BTreeMap<(String, u32), FunctionBoundary>,
    /// Structured jump tables imported from SQLite or JSON.
    pub jump_tables: Vec<JumpTable>,
    /// Counts of authored records by `kind` (function, structure, format, subsystem, ...).
    pub authored_record_kinds: BTreeMap<String, usize>,
    /// Counts of authored function records by status.
    pub authored_status_counts: BTreeMap<String, usize>,
    /// Total call edges indexed in `atlas.sqlite3` (if loaded).
    pub sqlite_call_edges: usize,
    /// Total clone clusters indexed in `atlas.sqlite3` (if loaded).
    pub sqlite_clone_clusters: usize,
    /// Whether `atlas.sqlite3` contained a `jump_tables` table.
    pub sqlite_has_jump_tables_table: bool,
    /// Symbols flagged as truncated in `atlas.sqlite3` `meta.classifier_run`.
    pub truncated_symbols: Vec<String>,
}

impl AtlasData {
    /// Insert or merge a function boundary (preserving SQLite size/mode and upgrading
    /// verification status/metadata from authored records).
    pub fn upsert_function(&mut self, incoming: FunctionBoundary) {
        let key = (incoming.module.clone(), incoming.address);
        match self.functions.get_mut(&key) {
            Some(existing) => {
                if existing.size.is_none() {
                    existing.size = incoming.size;
                }
                if existing.mode == IsaMode::Unknown {
                    existing.mode = incoming.mode;
                }
                if existing.symbol.is_none() {
                    existing.symbol = incoming.symbol;
                }
                if existing.body_hash.is_none() {
                    existing.body_hash = incoming.body_hash;
                }
                if incoming.record_id.is_some() {
                    existing.record_id = incoming.record_id;
                }
                if incoming.name.is_some() {
                    existing.name = incoming.name;
                }
                if status_rank(incoming.status) > status_rank(existing.status) {
                    existing.status = incoming.status;
                }
            }
            None => {
                self.functions.insert(key, incoming);
            }
        }
    }
}

fn status_rank(status: VerificationStatus) -> u8 {
    match status {
        VerificationStatus::Unverified => 0,
        VerificationStatus::Unresolved => 1,
        VerificationStatus::ExternalReference => 2,
        VerificationStatus::Mapped => 3,
        VerificationStatus::StaticVerified => 4,
        VerificationStatus::RuntimeVerified => 5,
    }
}
