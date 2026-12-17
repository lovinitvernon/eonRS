//! Read the preserved AMX coverage reports without adding AMX offsets to the native atlas.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{AtlasError, Result};

#[derive(Debug, Deserialize, Serialize)]
pub struct CorpusCoverage {
    pub expected_units: u64,
    pub extracted_units: u64,
    pub fully_decoded_units: u64,
    pub decoded_instructions: u64,
    pub distinct_observed_opcodes: u64,
    pub named_reference_callbacks: u64,
    pub distinct_reference_native_hashes: u64,
    pub unresolved_control_flow: u64,
    pub unresolved_frontiers: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct KeyCoverage {
    pub argument_relationships: u64,
    pub distinct_amx_callsites_with_key_witness: u64,
    pub lookup_sites: u64,
    pub classified_key_sites: u64,
    #[serde(rename(deserialize = "operand:exact_constant"))]
    pub exact_constants: u64,
}

#[derive(Debug, Serialize)]
pub struct AmxCoverage {
    pub corpus: CorpusCoverage,
    pub keys: KeyCoverage,
}

impl AmxCoverage {
    /// The archived reports contain static observations from Alpha Sapphire v1.4.
    pub fn load_archive(evidence: &Path) -> Result<Self> {
        Ok(Self {
            corpus: read_json(&evidence.join("cycle-full/coverage.json"))?,
            keys: read_json(
                &evidence.join("cycle11-structure/extended-cross-layer-coverage.json"),
            )?,
        })
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = std::fs::read(path).map_err(|source| AtlasError::Io {
        path: path.display().to_string(),
        source,
    })?;
    serde_json::from_slice(&bytes).map_err(|source| AtlasError::Json {
        path: path.display().to_string(),
        source,
    })
}

/// Query the archived witnesses without promoting conditional links to native symbols.
pub fn callsite_witnesses(evidence: &Path, unit: &str, offset: u32) -> Result<serde_json::Value> {
    use std::io::{BufRead, BufReader};

    let manifest: serde_json::Value = read_json(&evidence.join("cycle-full/manifest.json"))?;
    let source = "cycle11-structure/extended-cross-layer-key-witnesses.jsonl";
    let path = evidence.join(source);
    let io_error = |source| AtlasError::Io {
        path: path.display().to_string(),
        source,
    };
    let reader = BufReader::new(std::fs::File::open(&path).map_err(io_error)?);
    let mut witnesses = Vec::new();
    for (index, line) in reader.lines().enumerate() {
        let line = line.map_err(io_error)?;
        let witness: serde_json::Value =
            serde_json::from_str(&line).map_err(|source| AtlasError::Json {
                path: format!("{}:{}", path.display(), index + 1),
                source,
            })?;
        if witness["unit"].as_str() == Some(unit)
            && witness["offset"].as_u64() == Some(u64::from(offset))
        {
            witnesses.push(witness);
        }
    }
    let unit_metadata = manifest["units"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["id"].as_str() == Some(unit));
    let archive_metadata = unit_metadata
        .and_then(|entry| entry["archive"].as_str())
        .and_then(|archive| manifest["archives"].get(archive));
    Ok(serde_json::json!({
        "game": manifest["game"],
        "revision": manifest["revision"],
        "source": source,
        "unit": unit,
        "offset": offset,
        "unit_metadata": unit_metadata,
        "archive_metadata": archive_metadata,
        // Cycle 11 disassembles wrappers in DllField file coordinates and
        // resolves the shared lookup target against code.bin.
        "native_coordinates": {
            "wrapper_module": "DllField",
            "wrapper_space": "file_offset",
            "engine_module": "main",
            "engine_space": "static_guest",
        },
        "witnesses": witnesses,
    }))
}
