//! Mod discovery, validation, conflicts, state and the apply hook, on synthetic mods only.

use std::io::Write;
use std::path::{Path, PathBuf};

use eonrs_mods::{apply_mods, check, install_zip, ordered, scan, ApplyStatus, ModState, OriginalIndex};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("eonrs-mods-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write(path: &Path, text: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn manifest(id: &str, ty: &str, deps: &[&str]) -> String {
    format!(
        "id = \"{id}\"\nname = \"Mod {id}\"\nauthor = \"tester\"\nversion = \"1.0.0\"\ngame = \"both\"\ntype = {ty}\ndependencies = [{}]\n",
        deps.iter().map(|d| format!("\"{d}\"")).collect::<Vec<_>>().join(", ")
    )
}

fn folder_mod(dir: &Path, id: &str, ty: &str, deps: &[&str], files: &[(&str, &[u8])]) {
    let root = dir.join(id);
    write(&root.join("mod.toml"), manifest(id, ty, deps).as_bytes());
    for (p, data) in files {
        write(&root.join(p), data);
    }
}

fn zip_mod(path: &Path, prefix: &str, files: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (p, data) in files {
        z.start_file(format!("{prefix}{p}"), opts).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
}

#[test]
fn manifest_errors_are_all_reported() {
    let errs = eonrs_mods::manifest::parse("id = \"Bad Id\"\ngame = \"xy\"\n").unwrap_err();
    let all = errs.join("\n");
    assert!(all.contains("id `Bad Id`"), "{all}");
    assert!(all.contains("`name` is required"), "{all}");
    assert!(all.contains("`version` is required"), "{all}");
    assert!(all.contains("game `xy`"), "{all}");
    assert!(all.contains("`type` is required"), "{all}");
    assert!(eonrs_mods::manifest::parse("id = \"a\"\nsurprise = 1\n").unwrap_err()[0].contains("surprise"));

    let ok = eonrs_mods::manifest::parse(&manifest("good", "[\"data\", \"code\"]", &["base >= 1.0"])).unwrap();
    assert_eq!(ok.dependencies, vec!["base"]);
    assert_eq!(ok.types, vec![eonrs_mods::ModType::Data, eonrs_mods::ModType::Code]);
}

#[test]
fn scans_folders_and_zips_and_flags_problems() {
    let dir = tmp("scan");
    folder_mod(&dir, "alpha", "\"data\"", &[], &[("data/pokemon.toml", b"[pokemon.Torchic]\nbase_speed = 70\n")]);
    zip_mod(
        &dir.join("beta.zip"),
        "beta/",
        &[("mod.toml", manifest("beta", "\"assets\"", &[]).as_bytes()), ("assets/a/0/1/3.bps", b"BPS1")],
    );
    // code folder present but type says data only -> error
    folder_mod(&dir, "gamma", "\"data\"", &[], &[("code/x.toml", b"[[patch]]\ntarget = \"kIsShiny\"\nreplace = \"00\"\n")]);
    // duplicate id
    zip_mod(&dir.join("alpha-copy.zip"), "", &[("mod.toml", manifest("alpha", "\"data\"", &[]).as_bytes())]);
    // not a mod
    std::fs::create_dir_all(dir.join("empty")).unwrap();

    let mods = scan(&dir, None).unwrap();
    let get = |id: &str, entry: &str| mods.iter().find(|m| m.id == id && m.entry_name == entry).unwrap();
    assert!(get("alpha", "alpha").errors.iter().any(|e| e.contains("also has id")));
    assert!(get("beta", "beta.zip").is_valid(), "{:?}", get("beta", "beta.zip").errors);
    assert_eq!(get("beta", "beta.zip").touches[0].key, "file:a/0/1/3");
    assert!(get("gamma", "gamma").errors.iter().any(|e| e.contains("code/ is present")));
    assert!(get("empty", "empty").errors.iter().any(|e| e.contains("no mod.toml")));
    assert!(get("alpha", "alpha").touches.iter().any(|t| t.key == "data:pokemon/torchic/basespeed"));
}

#[test]
fn refuses_unmodified_original_files() {
    let dir = tmp("orig");
    let prepared = dir.join("prepared");
    write(&prepared.join("romfs/a/0/1/3"), b"pretend original file bytes");
    let idx = OriginalIndex::load(&prepared).unwrap();
    assert!(!idx.complete);
    let mods = dir.join("mods");
    folder_mod(&mods, "copycat", "\"assets\"", &[], &[("assets/a/0/1/3", b"pretend original file bytes")]);
    folder_mod(&mods, "changed", "\"assets\"", &[], &[("assets/a/0/1/3", b"pretend original file BYTES")]);
    let found = scan(&mods, Some(&idx)).unwrap();
    let copy = found.iter().find(|m| m.id == "copycat").unwrap();
    assert!(copy.errors.iter().any(|e| e.contains("unmodified original game file (romfs/a/0/1/3)")), "{:?}", copy.errors);
    assert!(found.iter().find(|m| m.id == "changed").unwrap().is_valid());

    let z = dir.join("copycat.zip");
    zip_mod(&z, "", &[("mod.toml", manifest("zipcopy", "\"assets\"", &[]).as_bytes()), ("assets/x", b"pretend original file bytes")]);
    let err = install_zip(&z, &mods, Some(&idx)).unwrap_err().to_string();
    assert!(err.contains("unmodified original"), "{err}");
}

#[test]
fn conflicts_dependencies_order_and_state() {
    let dir = tmp("check");
    let mods_dir = dir.join("mods");
    folder_mod(&mods_dir, "base", "\"data\"", &[], &[("data/p.toml", b"[pokemon.Torchic]\nbase_speed = 70\nability2 = \"Speed Boost\"\n")]);
    folder_mod(&mods_dir, "fast", "\"data\"", &["base"], &[("data/p.toml", b"[pokemon.torchic]\nbase_speed = 90\n")]);
    folder_mod(&mods_dir, "lonely", "[\"data\", \"code\"]", &["nowhere"], &[
        ("data/t.toml", b"[text.game.14]\n52 = \"Cinder\"\n"),
        ("code/c.toml", b"[[patch]]\ntarget = \"kIsShiny\"\nreplace = \"00\"\n"),
    ]);
    folder_mod(&mods_dir, "rival", "\"code\"", &[], &[("code/c.toml", b"[[patch]]\ntarget = \"kIsShiny\"\nreplace = \"01\"\n")]);
    let mods = scan(&mods_dir, None).unwrap();
    assert!(mods.iter().all(|m| m.is_valid()), "{:?}", mods.iter().map(|m| &m.errors).collect::<Vec<_>>());

    let settings = dir.join("settings.json");
    write(&settings, br#"{"ThemeId": "duo", "BaseGamePath": "x"}"#);
    let mut st = ModState::load(&settings).unwrap();
    for id in ["fast", "base", "lonely", "rival"] {
        st.set_enabled(id, true);
    }
    st.set_order(&["fast".into(), "base".into(), "lonely".into(), "rival".into()]);
    st.save(&settings).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(saved["ThemeId"], "duo");
    assert_eq!(saved["ModOrder"][0], "fast");
    let st = ModState::load(&settings).unwrap();

    let order: Vec<&str> = ordered(&mods, &st).iter().map(|m| m.id.as_str()).collect();
    assert_eq!(order, ["fast", "base", "lonely", "rival"]);

    let rep = check(&mods, &st);
    let probs: Vec<(&str, &str, &str)> =
        rep.dependencies.iter().map(|d| (d.id.as_str(), d.dependency.as_str(), d.problem.as_str())).collect();
    assert!(probs.contains(&("fast", "base", "after")), "{probs:?}");
    assert!(probs.contains(&("lonely", "nowhere", "missing")), "{probs:?}");

    let speed = rep.conflicts.iter().find(|c| c.mods == ["fast", "base"]).expect("stat conflict");
    assert_eq!(speed.winner, "base");
    assert_eq!(speed.items, ["pokemon torchic: base_speed"]); // label from the first mod in load order
    let shiny = rep.conflicts.iter().find(|c| c.mods == ["lonely", "rival"]).expect("function conflict");
    assert_eq!(shiny.items, ["function kIsShiny"]);

    let mut st2 = st.clone();
    st2.set_enabled("base", false);
    let rep2 = check(&mods, &st2);
    assert!(rep2.dependencies.iter().any(|d| d.id == "fast" && d.problem == "disabled"));
    assert!(rep2.conflicts.iter().all(|c| !c.mods.contains(&"base".to_string())));

    let enabled: Vec<_> = ordered(&mods, &st).into_iter().filter(|m| st.is_enabled(&m.id)).collect();
    let report = apply_mods(&dir, &enabled).unwrap();
    let status = |id: &str| report.mods.iter().find(|m| m.id == id).unwrap().status;
    assert_eq!(status("base"), ApplyStatus::Ready);
    assert_eq!(status("lonely"), ApplyStatus::NeedsRuntime);
    assert!(!report.applied_any);
}

#[test]
fn install_zip_copies_and_refuses_duplicates() {
    let dir = tmp("install");
    let mods_dir = dir.join("mods");
    let z = dir.join("download.zip");
    zip_mod(&z, "", &[("mod.toml", manifest("newmod", "\"data\"", &[]).as_bytes()), ("data/x.toml", b"[move.Ember]\npower = 60\n")]);
    let m = install_zip(&z, &mods_dir, None).unwrap();
    assert_eq!(m.id, "newmod");
    assert!(mods_dir.join("newmod.zip").is_file());
    let err = install_zip(&z, &mods_dir, None).unwrap_err().to_string();
    assert!(err.contains("already installed"), "{err}");
}

#[test]
fn install_zip_with_replace_updates_zips_but_not_folders() {
    let dir = tmp("replace");
    let mods_dir = dir.join("mods");
    let v1 = dir.join("v1.zip");
    let v2 = dir.join("v2.zip");
    let m1 = manifest("upd", "\"data\"", &[]);
    let m2 = m1.replace("1.0.0", "1.1.0");
    zip_mod(&v1, "", &[("mod.toml", m1.as_bytes()), ("data/x.toml", b"[move.Ember]\npower = 60\n")]);
    zip_mod(&v2, "", &[("mod.toml", m2.as_bytes()), ("data/x.toml", b"[move.Ember]\npower = 70\n")]);
    install_zip(&v1, &mods_dir, None).unwrap();
    let m = eonrs_mods::install_zip_with(&v2, &mods_dir, None, true).unwrap();
    assert_eq!(m.manifest.as_ref().unwrap().version, "1.1.0");
    let left: Vec<_> = std::fs::read_dir(&mods_dir).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, vec![std::ffi::OsString::from("upd.zip")]);

    // A broken update leaves the installed version alone.
    let bad = dir.join("bad.zip");
    zip_mod(&bad, "", &[("mod.toml", b"id = \"upd\"\n")]);
    assert!(eonrs_mods::install_zip_with(&bad, &mods_dir, None, true).is_err());
    assert!(mods_dir.join("upd.zip").is_file());

    // Folders are never replaced.
    let folders = dir.join("folders");
    folder_mod(&folders, "upd", "\"data\"", &[], &[("data/x.toml", b"[move.Ember]\npower = 60\n")]);
    let err = eonrs_mods::install_zip_with(&v2, &folders, None, true).unwrap_err().to_string();
    assert!(err.contains("as a folder"), "{err}");
    assert!(folders.join("upd").is_dir());
}

/// Indexes the player's own dump when ORAS_BASE and ORAS_UPDATE point at it; skipped otherwise.
#[test]
fn indexes_real_romfs_when_dump_given() {
    let (Ok(base), Ok(update)) = (std::env::var("ORAS_BASE"), std::env::var("ORAS_UPDATE")) else {
        eprintln!("ORAS_BASE / ORAS_UPDATE not set: skipped");
        return;
    };
    let prepared = tmp("real");
    let idx = OriginalIndex::build(&prepared, Path::new(&base), Path::new(&update)).unwrap();
    assert!(idx.complete);
    assert!(idx.files.len() > 500, "{} files", idx.files.len());
    for p in ["romfs/a/0/1/3", "romfs/a/1/9/5", "romfs/DllBattle.cro"] {
        assert!(idx.files.contains_key(p), "missing {p}");
    }
    let reloaded = OriginalIndex::load(&prepared).unwrap();
    assert_eq!(reloaded.files.len(), idx.files.len());
    let _ = std::fs::remove_dir_all(&prepared);
}
