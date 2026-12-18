//! The Game Knowledge records imported from the legacy workspace load from this
//! repository's own copy (`config/as-v1.4/knowledge`), with nothing outside the repo.

use std::path::PathBuf;

use eonrs_atlas::load_authored_records;

#[test]
fn imported_knowledge_records_load_from_the_repository() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../config/as-v1.4/knowledge");
    let bundle = load_authored_records(&dir).expect("imported records load");
    assert_eq!(bundle.files_loaded.len(), 11, "records.json plus nine area files and the AMX natives");
    assert_eq!(bundle.records.len(), 854 + 558);
    assert_eq!(bundle.kinds.get("function"), Some(&(837 + 558)));
    assert!(bundle
        .records
        .iter()
        .all(|r| r.game.as_deref() == Some("ALPHA_SAPPHIRE") && r.version.as_deref() == Some("1.4")));
}
