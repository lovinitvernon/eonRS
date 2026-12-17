//! Progress Atlas importer (static-verified function boundaries, SQLite symbol index,
//! and jump tables) plus coverage analysis against loaded ORAS binaries.

pub mod amx;
pub mod coverage;
pub mod jump_tables;
pub mod records;
pub mod recovery;
pub mod schema;
pub mod sqlite;

pub use coverage::{
    analyze_coverage, CoverageReport, IntervalStats, ModuleCoverage, SwitchScanSummary,
};
pub use jump_tables::{load_jump_tables_json, scan_arm_switch_candidates, SwitchCandidate};
pub use records::{load_authored_records, AuthoredRecord, AuthoredRecordsBundle};
pub use recovery::{
    decode_thumb16, recover_jump_tables, remeasure_truncated_symbols,
    resolve_overlapping_intervals, review_and_relabel_isa_symbols, IsaReviewEntry, IsaReviewReport,
    JumpTableRecoveryReport, OverlapResolution, OverlapResolutionReport,
    TruncatedSymbolMeasurement, UnresolvedSwitchSite,
};
pub use schema::{
    AtlasData, FunctionBoundary, IsaMode, JumpTable, JumpTableEncoding, VerificationStatus,
};
pub use sqlite::{load_atlas_sqlite, SqliteAtlasSummary};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum AtlasError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("JSON parse error in {path}: {source}")]
    Json {
        path: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, AtlasError>;

/// Normalize module names across `atlas.sqlite3` (`"module:main"`, `"module:DllBattle"`),
/// `records/*.json` (`"main"`, `"DllBattle"`), and `oras-decomp` (`"code.bin"`, `"DllBattle"`).
pub fn normalize_module_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix("module:").unwrap_or(trimmed);
    if stripped.eq_ignore_ascii_case("code.bin") || stripped.eq_ignore_ascii_case("main") {
        "main".to_string()
    } else {
        stripped.to_string()
    }
}
