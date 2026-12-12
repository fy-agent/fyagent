use super::*;
use tempfile::tempdir;

#[test]
fn corrupt_database_never_reverts_to_stale_auth_json() {
    let dir = tempdir().unwrap();
    let auth = dir.path().join("auth.json");
    let db = dir.path().join("opencode.db");
    let legacy = br#"{"openai":{"type":"api","key":"fixture"}}"#;
    fs::write(&auth, legacy).unwrap();
    fs::write(&db, b"not a database").unwrap();
    let attempted = remove_file_key(&auth, "openai", None);
    assert!(
        attempted.is_err(),
        "removed from legacy storage despite a broken database"
    );
    assert!(!observe_auth_store(&auth).readable);
    assert_eq!(fs::read(&auth).unwrap(), legacy);
    assert_eq!(fs::read(&db).unwrap(), b"not a database");
}

#[test]
fn channel_database_or_leftover_journal_blocks_legacy_creation() {
    for name in [
        "opencode-next.db",
        "opencode.db-wal",
        "opencode.db-shm",
        "opencode.db-journal",
    ] {
        let root = tempdir().unwrap();
        let auth = root.path().join(AUTH_JSON_NAME);
        let marker = root.path().join(name);
        fs::write(&marker, b"keep").unwrap();
        assert_eq!(auth_write_target(&auth), Err(OpencodeAuthError::Ambiguous));
        assert!(!observe_auth_store(&auth).readable);
        assert!(!auth.exists());
        assert_eq!(fs::read(marker).unwrap(), b"keep");
    }
}

#[test]
fn legacy_compare_before_commit_protects_late_changes_and_readonly_files() {
    let root = tempdir().unwrap();
    let auth = root.path().join(AUTH_JSON_NAME);
    let before = br#"{"openai":{"type":"api","key":"fixture"}}"#;
    fs::write(&auth, before).unwrap();
    assert_eq!(
        commit_map(&auth, &Map::new(), Some(b"{}")).unwrap_err(),
        OpencodeAuthError::Stale
    );
    let original = fs::metadata(&auth).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&auth, readonly).unwrap();
    let error = remove_file_key(&auth, "openai", None).unwrap_err();
    fs::set_permissions(&auth, original).unwrap();
    assert_eq!(error, OpencodeAuthError::ReadOnly);
    assert_eq!(fs::read(&auth).unwrap(), before);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}
