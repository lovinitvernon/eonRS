//! `mod.toml`: the manifest every mod carries.

use serde::{Deserialize, Serialize};

/// What a mod changes. A mod may declare several.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModType {
    /// Table edits in `data/*.toml` (stats, moves, items, trainers, encounters, text).
    Data,
    /// New or patched RomFS files in `assets/`.
    Assets,
    /// code.bin patches in `code/*.toml`; needs the runtime hook API.
    Code,
}

/// Which game a mod is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameTarget {
    As,
    Or,
    Both,
}

impl GameTarget {
    pub fn includes(self, edition: &str) -> bool {
        match self {
            GameTarget::Both => true,
            GameTarget::As => edition.eq_ignore_ascii_case("as") || edition.starts_with("alpha"),
            GameTarget::Or => edition.eq_ignore_ascii_case("or") || edition.starts_with("omega"),
        }
    }
}

/// A checked manifest.
#[derive(Debug, Clone, Serialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub game: GameTarget,
    pub load_order: i64,
    pub dependencies: Vec<String>,
    pub types: Vec<ModType>,
    pub description: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    id: Option<String>,
    name: Option<String>,
    author: Option<String>,
    version: Option<String>,
    game: Option<String>,
    load_order: Option<i64>,
    dependencies: Option<Vec<String>>,
    #[serde(rename = "type")]
    kind: Option<OneOrMany>,
    description: Option<String>,
    // Accepted for compatibility with oras-modkit manifests; the launcher keeps its own
    // enabled list and does not use these.
    #[allow(dead_code)]
    enabled: Option<bool>,
    #[allow(dead_code)]
    language: Option<String>,
}

/// Parse and check a manifest. Every problem found is returned, not only the first.
pub fn parse(text: &str) -> Result<Manifest, Vec<String>> {
    let raw: Raw = toml::from_str(text).map_err(|e| vec![format!("mod.toml: {}", e.message())])?;
    let mut errors = Vec::new();

    let id = raw.id.unwrap_or_default();
    if id.is_empty() {
        errors.push("mod.toml: `id` is required".to_string());
    } else if !id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        || id.len() > 64
    {
        errors.push(format!("mod.toml: id `{id}` may use only a-z, 0-9, - and _ (at most 64)"));
    }
    let name = raw.name.unwrap_or_default();
    if name.trim().is_empty() {
        errors.push("mod.toml: `name` is required".to_string());
    }
    let version = raw.version.unwrap_or_default();
    if version.trim().is_empty() {
        errors.push("mod.toml: `version` is required".to_string());
    }
    let game = match raw.game.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("as") => GameTarget::As,
        Some("or") => GameTarget::Or,
        Some("both") => GameTarget::Both,
        Some(other) => {
            errors.push(format!("mod.toml: game `{other}` must be as, or or both"));
            GameTarget::Both
        }
        None => {
            errors.push("mod.toml: `game` is required (as, or or both)".to_string());
            GameTarget::Both
        }
    };
    let kinds = match raw.kind {
        None => {
            errors.push("mod.toml: `type` is required (data, assets or code, or a list of them)".to_string());
            Vec::new()
        }
        Some(OneOrMany::One(s)) => vec![s],
        Some(OneOrMany::Many(v)) => v,
    };
    let mut types = Vec::new();
    for k in kinds {
        let t = match k.to_ascii_lowercase().as_str() {
            "data" => ModType::Data,
            "assets" | "asset" => ModType::Assets,
            "code" => ModType::Code,
            other => {
                errors.push(format!("mod.toml: type `{other}` must be data, assets or code"));
                continue;
            }
        };
        if !types.contains(&t) {
            types.push(t);
        }
    }
    let mut dependencies = Vec::new();
    for d in raw.dependencies.unwrap_or_default() {
        // "id", or "id >= 1.0" / "id@1.0": the launcher checks the id only.
        let dep: String = d.trim().chars().take_while(|c| !c.is_whitespace() && !"<>=@^~".contains(*c)).collect();
        if dep.is_empty() {
            errors.push(format!("mod.toml: dependency `{d}` has no id"));
        } else if dep == id {
            errors.push("mod.toml: a mod cannot depend on itself".to_string());
        } else if !dependencies.contains(&dep) {
            dependencies.push(dep);
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Manifest {
        id,
        name: name.trim().to_string(),
        author: raw.author.unwrap_or_default().trim().to_string(),
        version: version.trim().to_string(),
        game,
        load_order: raw.load_order.unwrap_or(0),
        dependencies,
        types,
        description: raw.description.unwrap_or_default(),
    })
}
