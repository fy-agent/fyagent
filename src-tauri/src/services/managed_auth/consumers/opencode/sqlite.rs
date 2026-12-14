//! Read-only OpenCode schema probe and narrow credential transactions.
//!
//! Verified against anomalyco/opencode b578b726, v2.2.7 and v2.5.1,
//! packages/core/src/database/{schema.gen,migration,migration.gen}.ts.
//! The legacy release already has the exact same nine-column credential
//! table. Only the v2 lineage has both session_v2 and a completed
//! 20260805200742_import_legacy_credentials. Never replay that migration.

use std::{collections::BTreeMap, time::Duration};

use rusqlite::{
    config::DbConfig, Connection, DatabaseName, ErrorCode, OpenFlags, TransactionBehavior,
};

use serde_json::Value;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{
    stable_revision, storage, AuthJsonValue, AuthJsonWriteReceipt, ObservedEntryKind as Kind,
    OpencodeAuthError as Error, OpencodeAuthObservation, Path, ProjectionEntry,
    MAX_AUTH_JSON_BYTES, MAX_PROVIDER_KEYS, OPENCODE_EXTERNAL_WRITE_HOT_RELOAD_PROVEN,
};

const LEGACY: usize = 38;
const V2_2_7: usize = 59;
const V2_5_1: usize = 75;

// Ordered source migration ids. The two older pins are exact prefixes.
// Do not match a MAX(id) alone: a partly completed upgrade can have gaps.
pub(super) const JOURNAL: [&str; V2_5_1] = [
    "20260127222353_familiar_lady_ursula",
    "20260211171708_add_project_commands",
    "20260213144116_wakeful_the_professor",
    "20260225215848_workspace",
    "20260227213759_add_session_workspace_id",
    "20260228203230_blue_harpoon",
    "20260303231226_add_workspace_fields",
    "20260309230000_move_org_to_state",
    "20260312043431_session_message_cursor",
    "20260323234822_events",
    "20260410174513_workspace-name",
    "20260413175956_chief_energizer",
    "20260423070820_add_icon_url_override",
    "20260427172553_slow_nightmare",
    "20260428004200_add_session_path",
    "20260501142318_next_venus",
    "20260504145000_add_sync_owner",
    "20260507164347_add_workspace_time",
    "20260510033149_session_usage",
    "20260511000411_data_migration_state",
    "20260511173437_session-metadata",
    "20260601010001_normalize_storage_paths",
    "20260601202201_amazing_prowler",
    "20260602002951_lowly_union_jack",
    "20260602182828_add_project_directories",
    "20260603001617_session_message_projection_indexes",
    "20260603040000_session_message_projection_order",
    "20260603141458_session_input_inbox",
    "20260603160727_jittery_ezekiel_stane",
    "20260604172448_event_sourced_session_input",
    "20260605003541_add_session_context_snapshot",
    "20260605042240_add_context_epoch_agent",
    "20260611035744_credential",
    "20260611192811_lush_chimera",
    "20260612174303_project_dir_strategy",
    "20260622142730_simplify_session_context_epoch",
    "20260622170816_reset_v2_session_state",
    "20260622202450_simplify_session_input",
    "20260804233008_loose_psylocke",
    "20260805200742_import_legacy_credentials",
    "20260808023530_workspace_domain",
    "20260811161259_execution_claim_attempts",
    "20260812181746_session_inbox",
    "20260812213948_worktree",
    "20260819222447_session_viewed_state",
    "20260823191254_nullable_workspace_binding",
    "20260910120000_clear_v1_session_permission",
    "20260923013825_project_time_active",
    "20261007190000_azure_cli_external_credential",
    "20261010180456_project_time_archived",
    "20261024002554_session_allowance",
    "20261024175301_drop_session_allowance",
    "20261025123711_blob",
    "20261025154125_drop_session_pending",
    "20261026223005_schedule",
    "20261029002625_session_part",
    "20261029073502_session_time_busy",
    "20261029165540_schedule_checks",
    "20261030054400_job",
    "20261116043204_automation",
    "20261116181958_automation_event_position",
    "20261116213417_automation_active_index",
    "20261119211416_machine",
    "20261120004954_machine-key",
    "20261123115523_space",
    "20261125001949_artifact",
    "20261125002931_artifact-provider",
    "20261130201611_blob_catalog",
    "20261201211559_inbox_wake_on_restart",
    "20261202041631_blob_hash",
    "20261202051500_blob_hash_cleanup",
    "20261203211648_session_parent_time_updated",
    "20261206024613_codemode_repl",
    "20261206082423_codemode_repl_metadata",
    "20261209143635_add_env_secret",
];

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::Busy,
            Some(ErrorCode::ReadOnly | ErrorCode::PermissionDenied) => Self::ReadOnly,
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Self::Corrupt,
            Some(ErrorCode::CannotOpen | ErrorCode::SystemIoFailure | ErrorCode::DiskFull) => {
                Self::Io
            }
            _ => Self::Unsupported,
        }
    }
}

fn retry_busy<T>(mut attempt: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
    for ms in [15, 30, 60] {
        match attempt() {
            Err(Error::Busy) => std::thread::sleep(Duration::from_millis(ms)),
            result => return result,
        }
    }
    attempt()
}

fn open(db: &Path, write: bool) -> Result<Connection, Error> {
    crate::config::validate_user_file_path(db).map_err(|_| Error::Unsupported)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = db.as_os_str().to_owned();
        sidecar.push(suffix);
        crate::config::validate_user_file_path(Path::new(&sidecar))
            .map_err(|_| Error::Unsupported)?;
    }
    let mode = if write {
        storage::ensure_writable(db)?;
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let conn = Connection::open_with_flags(db, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    conn.busy_timeout(Duration::ZERO)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    conn.pragma_update(None, "trusted_schema", false)?;
    if write {
        if conn.is_readonly(DatabaseName::Main)? {
            return Err(Error::ReadOnly);
        }
        conn.pragma_update(None, "foreign_keys", true)?;
    }
    Ok(conn)
}

fn has_table(conn: &Connection, name: &str) -> Result<bool, Error> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1 AND rootpage>0)",
        [name],
        |row| row.get(0),
    )?)
}

// Compare the complete two contracts, including the absence of foreign keys,
// alternate collations, generated columns, default values and custom indexes.
fn check_table(conn: &Connection, name: &str, expected: &str) -> Result<(), Error> {
    let sql: String = conn.query_row(
        "SELECT sql FROM sqlite_schema WHERE type='table' AND name=?1 AND rootpage>0",
        [name],
        |row| row.get(0),
    )?;
    let canonical = |value: &str| {
        value
            .replace(['`', '"'], "")
            .split_whitespace()
            .collect::<String>()
            .to_ascii_lowercase()
    };
    if canonical(&sql) != canonical(expected) || conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE tbl_name=?1 AND type IN ('trigger','index') AND sql IS NOT NULL)",
        [name],
        |row| row.get::<_,bool>(0),
    )? {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn schema(conn: &Connection) -> Result<usize, Error> {
    check_table(
        conn,
        "credential",
        "CREATE TABLE credential(
        id TEXT PRIMARY KEY, integration_id TEXT, label TEXT NOT NULL, value TEXT NOT NULL,
        connector_id TEXT, method_id TEXT, active INTEGER,
        time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL)",
    )?;
    check_table(
        conn,
        "migration",
        "CREATE TABLE migration(id TEXT PRIMARY KEY, time_completed INTEGER NOT NULL)",
    )?;
    let mut statement =
        conn.prepare("SELECT id, time_completed FROM migration ORDER BY id LIMIT ?1")?;
    let mut rows = statement.query([JOURNAL.len() + 1])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let id = row.get_ref(0)?.as_str().map_err(|_| Error::Unsupported)?;
        if JOURNAL.get(count).copied() != Some(id) || row.get::<_, i64>(1)? <= 0 {
            return Err(Error::Unsupported);
        }
        count += 1;
    }
    let v2 = has_table(conn, "session_v2")?;
    match count {
        LEGACY if !v2 && has_table(conn, "session")? => {
            if conn.query_row("SELECT EXISTS(SELECT 1 FROM credential)", [], |row| {
                row.get::<_, bool>(0)
            })? {
                return Err(Error::Ambiguous);
            }
        }
        V2_2_7 | V2_5_1 if v2 => {
            // v1-migration.bun.ts keeps the old session table during an
            // upgrade. Do not compete with a migration still in progress.
            if has_table(conn, "session")? && (!has_table(conn,"kv")? || !conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM kv WHERE key='migration.v1-v2'
                 AND CASE WHEN json_valid(value) THEN json_extract(value,'$.phase')='completed' ELSE 0 END)",
                [], |row| row.get::<_,bool>(0),
            )?) {
                return Err(Error::Ambiguous);
            }
        }
        _ => return Err(Error::Unsupported),
    }
    Ok(count)
}

// Native metadata only. Row payloads remain in SQLite and the short-lived,
// zeroized decoder; neither observations nor errors contain credential IDs.
struct Entry {
    id: String,
    kind: Kind,
    proof: super::SlotProof,
}

struct Snapshot {
    observation: OpencodeAuthObservation,
    entries: BTreeMap<String, Entry>,
}

fn entry_kind(encoded: &str) -> Result<Kind, Error> {
    let value = Zeroizing::new(AuthJsonValue(
        serde_json::from_str(encoded).map_err(|_| Error::Corrupt)?,
    ));
    let map = value.0.as_object().ok_or(Error::Corrupt)?;
    if map.get("metadata").is_some_and(|v| !v.is_object()) {
        return Err(Error::Corrupt);
    }
    match map.get("type").and_then(Value::as_str) {
        Some("key") if super::non_empty_string(map.get("key")).is_some() => Ok(Kind::Api),
        Some("oauth")
            if super::valid_oauth(map)
                && super::non_empty_string(map.get("methodID")).is_some() =>
        {
            Ok(Kind::Oauth)
        }
        Some("external") => Ok(Kind::Unknown),
        _ => Err(Error::Unsupported),
    }
}

fn snapshot(conn: &Connection, db: &Path, version: usize) -> Result<Snapshot, Error> {
    let mut entries = BTreeMap::<String, Entry>::new();
    let mut digest = Sha256::new();
    let mut size = 0;
    // Credential.Service ignores rows without an integration_id. Its public
    // activation API targets a credential ID, whereas this adapter only has
    // a provider slot. Multiple IDs for a slot must never select one silently.
    let mut statement = conn.prepare(
        "SELECT id, integration_id, label, value, connector_id, method_id, active, time_created, time_updated
         FROM credential WHERE integration_id IS NOT NULL ORDER BY id LIMIT ?1",
    )?;
    let mut rows = statement.query([MAX_PROVIDER_KEYS + 1])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += 1;
        if count > MAX_PROVIDER_KEYS {
            return Err(Error::Invalid);
        }
        let text = |index: usize| row.get_ref(index)?.as_str().map_err(|_| Error::Corrupt);
        let (id, key, label, value) = (text(0)?, text(1)?, text(2)?, text(3)?);
        for field in [id, key, label, value] {
            size += field.len();
            if size > MAX_AUTH_JSON_BYTES {
                return Err(Error::Invalid);
            }
            digest.update((field.len() as u64).to_be_bytes());
            digest.update(field.as_bytes());
        }
        if id.is_empty()
            || key.is_empty()
            || !matches!(row.get_ref(4)?, rusqlite::types::ValueRef::Null)
            || !matches!(row.get_ref(5)?, rusqlite::types::ValueRef::Null)
        {
            return Err(Error::Unsupported);
        }
        let active = row.get::<_, Option<i64>>(6)?;
        if !matches!(active, None | Some(0 | 1)) {
            return Err(Error::Corrupt);
        }
        digest.update(active.unwrap_or(-1).to_be_bytes());
        let created = row.get::<_, i64>(7)?;
        let updated = row.get::<_, i64>(8)?;
        digest.update(created.to_be_bytes());
        digest.update(updated.to_be_bytes());
        let kind = entry_kind(value)?;
        entries
            .entry(key.to_owned())
            .and_modify(|entry| entry.kind = Kind::Unknown)
            .or_insert_with(|| Entry {
                id: id.to_owned(),
                kind,
                proof: super::SlotProof::new(
                    row_anchor(db, key, id, label, active, created),
                    &super::sha256_hex(value.as_bytes()),
                    &updated.to_string(),
                ),
            });
    }
    let mut providers = Vec::new();
    let mut unknown_entry_count = 0;
    for (key, entry) in &entries {
        if let Some(mut provider) = super::observed_provider(key, entry.kind) {
            provider.proof = Some(entry.proof.clone());
            providers.push(provider);
        }
        if entry.kind == Kind::Unknown || !super::is_safe_provider_key(key) {
            unknown_entry_count += 1;
        }
    }
    let revision = super::live_revision(&[
        "opencode-sqlite-v2",
        &super::sha256_hex(db.as_os_str().as_encoded_bytes()),
        JOURNAL[version - 1],
        &format!("{:x}", digest.finalize()),
    ]);
    Ok(Snapshot {
        observation: OpencodeAuthObservation {
            file_present: true,
            readable: true,
            revision,
            providers,
            unknown_entry_count,
            storage_error: None,
        },
        entries,
    })
}

pub(super) fn observe(db: &Path) -> Result<Option<OpencodeAuthObservation>, Error> {
    retry_busy(|| {
        let mut conn = open(db, false)?;
        let tx = conn.transaction()?;
        let version = schema(&tx)?;
        if version == LEGACY {
            return Ok(None);
        }
        Ok(Some(snapshot(&tx, db, version)?.observation))
    })
}

// Same field mapping as 20260805200742_import_legacy_credentials.ts.
// Never migrate auth.json here, even when the database is empty.
fn encode(key: &str, entry: &ProjectionEntry) -> Result<Zeroizing<String>, Error> {
    let mut value = Zeroizing::new(AuthJsonValue(super::projection_value(entry)?));
    let map = value.0.as_object_mut().ok_or(Error::Invalid)?;
    match entry {
        ProjectionEntry::Api { .. } => {
            map.insert("type".into(), Value::String("key".into()));
        }
        ProjectionEntry::Oauth { .. } => {
            let method = match key {
                "openai" => "chatgpt-browser",
                "xai" | "github-copilot" => "device",
                _ => return Err(Error::Unsupported),
            };
            map.insert("methodID".into(), Value::String(method.into()));
            if let Some(id) = map.remove("accountId") {
                let mut metadata = serde_json::Map::new();
                metadata.insert("accountID".into(), id);
                map.insert("metadata".into(), Value::Object(metadata));
            }
        }
    }
    let encoded = Zeroizing::new(serde_json::to_string(&value.0).map_err(|_| Error::Invalid)?);
    if encoded.len() > MAX_AUTH_JSON_BYTES {
        return Err(Error::Invalid);
    }
    entry_kind(&encoded)?;
    Ok(encoded)
}

// Credential.ID accepts a string. Match Identifier.ascending's 12-hex-digit
// clock prefix and 14 alphanumeric suffix with an OS-random UUID component.
fn new_id(now: i64) -> String {
    let clock = ((now as u64) << 12 | 1) & 0xffff_ffff_ffff;
    let random = uuid::Uuid::new_v4().simple().to_string();
    format!("cred_{clock:012x}{}", &random[..14])
}

// The value alone cannot establish that a newly created credential
// row with an identical payload belongs to the previous transfer.
fn row_anchor(
    db: &Path,
    key: &str,
    id: &str,
    label: &str,
    active: Option<i64>,
    created: i64,
) -> String {
    stable_revision(&[
        "opencode-v2-slot-v1",
        &super::sha256_hex(db.as_os_str().as_encoded_bytes()),
        key,
        id,
        label,
        &active.unwrap_or(-1).to_string(),
        &created.to_string(),
    ])
}

pub(super) struct WritePlan {
    id: String,
    at: i64,
    label: &'static str,
    value: Zeroizing<String>,
    pub(super) proof: super::SlotProof,
}

pub(super) fn plan(
    db: &Path,
    key: &str,
    entry: &ProjectionEntry,
    current: Option<&super::SlotProof>,
) -> Result<WritePlan, Error> {
    let at = chrono::Utc::now().timestamp_millis();
    let id = new_id(at);
    let label = match entry {
        ProjectionEntry::Api { .. } => "API key",
        ProjectionEntry::Oauth { .. } => "OAuth",
    };
    let anchor = current.map_or_else(
        || row_anchor(db, key, &id, label, Some(1), at),
        |row| row.anchor.clone(),
    );
    let encoded = encode(key, entry)?;
    let proof = super::SlotProof::new(
        anchor,
        &super::sha256_hex(encoded.as_bytes()),
        &at.to_string(),
    );
    Ok(WritePlan {
        id,
        at,
        label,
        value: encoded,
        proof,
    })
}

fn mutate(
    conn: &Connection,
    key: &str,
    update: Option<&WritePlan>,
    current: Option<&Entry>,
) -> Result<(), Error> {
    if current.is_some_and(|row| row.kind == Kind::Unknown) {
        return Err(Error::Ambiguous);
    }
    let affected = match (update, current) {
        (None, None) => return Err(Error::NotFound),
        (None, Some(row)) => conn.execute(
            "DELETE FROM credential WHERE id=?1 AND integration_id=?2",
            [&row.id, key],
        )?,
        (Some(plan), target) => {
            if let Some(row) = target {
                conn.execute(
                    "UPDATE credential SET value=?1, time_updated=?2 WHERE id=?3 AND integration_id=?4",
                    rusqlite::params![plan.value.as_str(), plan.at, row.id, key],
                )?
            } else {
                conn.execute(
                    "INSERT INTO credential(id, integration_id, label, value, active, time_created, time_updated)
                     VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)",
                    rusqlite::params![plan.id, key, plan.label, plan.value.as_str(), plan.at],
                )?
            }
        }
    };
    if affected != 1 {
        return Err(Error::Stale);
    }
    Ok(())
}

pub(super) fn write(
    db: &Path,
    key: &str,
    update: Option<&WritePlan>,
    expected_revision: Option<&str>,
) -> Result<AuthJsonWriteReceipt, Error> {
    let expected = expected_revision.ok_or(Error::Stale)?;
    let revision = retry_busy(|| {
        let mut conn = open(db, true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = schema(&tx)?;
        if version == LEGACY {
            return Err(Error::Stale);
        }
        for query in [
            "PRAGMA quick_check(credential)",
            "PRAGMA quick_check(migration)",
        ] {
            if tx.query_row(query, [], |row| row.get::<_, String>(0))? != "ok" {
                return Err(Error::Corrupt);
            }
        }
        // Never allow a cascade outside the selected integration, even in a
        // modified database where the credential table itself looks genuine.
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema s, pragma_foreign_key_list(s.name) f
             WHERE s.type='table' AND f.\"table\"='credential' COLLATE NOCASE)",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(Error::Unsupported);
        }
        let before = snapshot(&tx, db, version)?;
        if before.observation.revision != expected {
            return Err(Error::Stale);
        }
        let prior = before.entries.get(key);
        mutate(&tx, key, update, prior)?;
        let after = snapshot(&tx, db, version)?;
        if after.entries.get(key).map(|row| &row.proof) != update.map(|plan| &plan.proof) {
            return Err(Error::Stale);
        }
        tx.commit()?;
        Ok(after.observation.revision)
    })?;
    // No replay after commit. A fresh handle must observe the exact update.
    // This is persistence evidence, never evidence that a live client reloaded.
    let readback = observe(db)?.ok_or(Error::Stale)?;
    if readback.revision != revision {
        return Err(Error::Stale);
    }
    Ok(AuthJsonWriteReceipt {
        revision,
        pending_restart: !OPENCODE_EXTERNAL_WRITE_HOT_RELOAD_PROVEN,
    })
}
