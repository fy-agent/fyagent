//! Acknowledgement accepts the current state; it never replays a writer.
//! The sealed witness contains only closed selectors and digests. It works
//! even when the history deliberately excluded the original secret material.
use super::super::{as_user, config_head, private_image::Cipher, storage};
use super::*;

#[derive(Serialize, Deserialize)]
enum Selector {
    Mcp {
        id: String,
        targets: Vec<McpTargetId>,
        preferences: Vec<String>,
    },
    Prompts {
        app: AppType,
        enabled_set: bool,
        ids: Vec<String>,
        live: bool,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Witness {
    selector: Selector,
    database: String,
    incarnation: Option<String>,
    rows: String,
    #[serde(default)]
    backups: Option<String>,
    files: Vec<(String, Option<String>)>,
}

fn path_digest(path: &std::path::Path) -> Result<String, AppError> {
    digest(Some(path.to_str().ok_or_else(invalid)?.as_bytes())).ok_or_else(invalid)
}

fn key(value: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn row_digest(image: &Image) -> Result<String, AppError> {
    // Redact the resource locator in the image too. A missing resource has
    // no raw ID to recover, and does not need one to prove its absence.
    let mut normalized = image.clone();
    match &mut normalized {
        Image::Mcp { id, .. } => *id = key(id),
        Image::Prompts { rows, .. } => {
            *rows = std::mem::take(rows)
                .into_iter()
                .map(|(id, row)| (key(&id), row))
                .collect()
        }
    }
    hash(&normalized)
}

pub(super) fn evidence(
    change: &Change,
    draft: &SnapshotDraft,
    db: &Database,
) -> Result<Value, AppError> {
    witness(change, Some(db), |path| {
        draft.preimage_hash(path).ok_or_else(invalid)
    })
}

fn witness(
    change: &Change,
    db: Option<&Database>,
    mut before: impl FnMut(&std::path::Path) -> Result<Option<String>, AppError>,
) -> Result<Value, AppError> {
    let selector = match &change.before {
        Image::Mcp { id, .. } => Selector::Mcp {
            id: key(id),
            targets: change.targets.clone(),
            preferences: McpTargetId::all()
                .map(|target| Database::assignment_preference_key(false, id, target.as_str()))
                .collect(),
        },
        Image::Prompts {
            app,
            enabled_set,
            rows,
        } => Selector::Prompts {
            app: app.clone(),
            enabled_set: *enabled_set,
            ids: rows.keys().map(|id| key(id)).collect(),
            live: !change.paths.is_empty(),
        },
    };
    let files: Vec<_> = change
        .paths
        .iter()
        .map(|path| Ok((path_digest(path)?, before(path)?)))
        .collect::<Result<_, AppError>>()?;
    let backups = if let Some(db) = db {
        backup_revision(db, &selector, &files)?
    } else {
        None
    };
    serde_json::to_value(Witness {
        backups,
        selector,
        database: key(&change.database),
        incarnation: change.incarnation.as_deref().map(key),
        rows: row_digest(&change.before)?,
        files,
    })
    .map_err(|_| invalid())
}

// An external Prompt backup is an independent, durable insertion. It can
// survive a rejected edit or a process exit before the primary row changes.
// Bind only disabled backups of the captured live bytes, never their content.
fn backup_revision(
    db: &Database,
    selector: &Selector,
    files: &[(String, Option<String>)],
) -> Result<Option<String>, AppError> {
    let (
        Selector::Prompts {
            app, live: true, ..
        },
        [(_, Some(preimage))],
    ) = (selector, files)
    else {
        return Ok(None);
    };
    let rows: BTreeMap<_, _> = db
        .get_prompts(app.as_str())?
        .into_iter()
        .filter(|(id, row)| {
            id.starts_with("backup-") && !row.enabled && key(&row.content) == *preimage
        })
        .collect();
    let encoded = Zeroizing::new(serde_json::to_vec(&rows).map_err(|_| invalid())?);
    Ok(digest(Some(&encoded)))
}

impl Witness {
    // The preferred OpenCode file can change without moving the original.
    // Re-resolve both names from native policy only, never from stored text.
    fn checked_paths(&self, mut current: Vec<PathBuf>) -> Result<Vec<PathBuf>, AppError> {
        if current.len() != self.files.len() {
            return Err(invalid());
        }
        for (index, (original, _)) in self.files.iter().enumerate() {
            let path = &current[index];
            if path_digest(path)? == *original {
                continue;
            }
            let Selector::Mcp { targets, .. } = &self.selector else {
                return Err(invalid());
            };
            if targets.get(index) != Some(&McpTargetId::OpenCode) {
                return Err(invalid());
            }
            let prior = match path.file_name().and_then(|name| name.to_str()) {
                Some("opencode.jsonc") => path.with_file_name("opencode.json"),
                Some("opencode.json") => path.with_file_name("opencode.jsonc"),
                _ => return Err(invalid()),
            };
            if path_digest(&prior)? != *original {
                return Err(invalid());
            }
            current.push(prior);
        }
        Ok(current)
    }
}

impl Selector {
    fn current(&self, db: &Database) -> Result<(Image, Vec<PathBuf>), AppError> {
        Ok(match self {
            Self::Mcp {
                id,
                targets,
                preferences,
            } => {
                let row = db.review_mcp_image(|native| key(native) == *id, preferences)?;
                (
                    Image::Mcp {
                        id: id.clone(),
                        row: Box::new(row),
                    },
                    targets
                        .iter()
                        .copied()
                        .map(mcp::live_config_path)
                        .collect::<Result<_, _>>()?,
                )
            }
            Self::Prompts {
                app,
                enabled_set,
                ids,
                live,
            } => {
                let mut rows: BTreeMap<_, _> = ids.iter().cloned().map(|id| (id, None)).collect();
                for (id, row) in db.get_prompts(app.as_str())? {
                    let locator = key(&id);
                    if (*enabled_set && row.enabled) || rows.contains_key(&locator) {
                        rows.insert(locator, Some(row));
                    }
                }
                (
                    Image::Prompts {
                        app: app.clone(),
                        enabled_set: *enabled_set,
                        rows,
                    },
                    if *live {
                        vec![prompt_file_path(app)?]
                    } else {
                        vec![]
                    },
                )
            }
        })
    }
}

pub(super) fn overlaps(
    db: &rusqlite::Connection,
    cipher: &Cipher,
    id: &str,
    original: &Change,
) -> Result<bool, AppError> {
    let Some(value) = config_head::owner_data(db, cipher, id)? else {
        // No evidence of independence for old excluded entries.
        return Ok(true);
    };
    let later: Witness = serde_json::from_value(value).map_err(|_| invalid())?;
    if key(&original.database) != later.database
        || original.incarnation.as_deref().map(key) != later.incarnation
    {
        return Ok(false);
    }
    Ok(match (&original.before, later.selector) {
        (Image::Mcp { id, .. }, Selector::Mcp { id: other, .. }) => key(id) == other,
        (
            Image::Prompts { app, rows, .. },
            Selector::Prompts {
                app: other, ids, ..
            },
        ) => *app == other && rows.keys().any(|id| ids.contains(&key(id))),
        _ => return Err(invalid()),
    })
}

fn load(db: &rusqlite::Connection, cipher: &Cipher, id: &str) -> Result<Witness, AppError> {
    let value = if let Some(value) = config_head::review_data(db, cipher, id)? {
        value
    } else {
        // Older checkpoints have a signed domain but no selector index.
        // An excluded domain is never guessed from a title, path or app.
        let encoded: String =
            db.query_row("SELECT domain FROM history WHERE id=?", [id], |r| r.get(0))?;
        let change = decode(&cipher.open_domain(id, &encoded)?)?;
        let (family, target) = match &change.before {
            Image::Mcp { id, .. } => ("mcp", id.as_str()),
            Image::Prompts { app, .. } => ("prompt", app.as_str()),
        };
        if !config_head::matches_slot(db, cipher, id, &change.database, family, target)? {
            return Err(invalid());
        }
        witness(&change, None, |path| {
            let path = path.to_str().ok_or_else(invalid)?;
            let raw: Vec<u8> = db.query_row(
                "SELECT preimage FROM files WHERE id=? AND path=?",
                rusqlite::params![id, path],
                |r| r.get(0),
            )?;
            Ok(digest(cipher.open_file(id, path, &raw)?.as_deref()))
        })?
    };
    serde_json::from_value(value).map_err(|_| invalid())
}

fn inspect(
    state: &AppState,
    id: &str,
    witness: &Witness,
) -> Result<(String, bool, bool), AppError> {
    let db = &state.db;
    if key(&business_database_identity(db)?) != witness.database {
        return Err(invalid());
    }
    let generation = db.get_setting(Database::ROUTE_INCARNATION)?;
    let (rows, paths) = witness.selector.current(db)?;
    let current = hash(&rows)?;
    let paths = witness.checked_paths(paths)?;
    let backups = backup_revision(db, &witness.selector, &witness.files)?;
    let files = paths
        .iter()
        .map(|path| {
            let raw = Zeroizing::new(config::read_user_file(path)?);
            Ok((path_digest(path)?, digest(raw.as_deref())))
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    let bound = proof((
        "keep-config/v2",
        id,
        witness,
        &generation,
        &current,
        &files,
        &backups,
    ))?;
    let bytes = *Uuid::parse_str(&bound[..32])
        .map_err(|_| invalid())?
        .as_bytes();
    let review_id = uuid::Builder::from_random_bytes(bytes)
        .into_uuid()
        .to_string();
    Ok((
        review_id,
        files != witness.files,
        current != witness.rows
            || backups != witness.backups
            || generation.as_deref().map(key) != witness.incarnation,
    ))
}

// Preference snapshots intentionally contain only one-way keys. Match the
// protected keys without requiring a deleted server to still be in the DB.
// The undo caller already owns the history lease and restore guard.
pub(crate) fn check_preference_undo<'a>(
    database: &str,
    keys: impl IntoIterator<Item = &'a String>,
) -> Result<(), AppError> {
    let keys = keys.into_iter().collect::<std::collections::BTreeSet<_>>();
    config_head::with_heads(|db, cipher| {
        for snapshot in config_head::pending(db)?.into_keys() {
            let action: String =
                db.query_row("SELECT action FROM history WHERE id=?", [&snapshot], |r| {
                    r.get(0)
                })?;
            if !matches!(action.as_str(), "mcp.upsert" | "mcp.delete") {
                continue;
            }
            let witness = load(db, cipher, &snapshot)?;
            let Selector::Mcp { preferences, .. } = witness.selector else {
                return Err(invalid());
            };
            if witness.database == key(database) && preferences.iter().any(|k| keys.contains(k)) {
                return Err(error("snapshot_config_review_required"));
            }
        }
        Ok(())
    })
}

fn mcp_record(id: &str) -> Result<bool, AppError> {
    if Uuid::parse_str(id).is_err() {
        return Err(invalid());
    }
    let db = storage::reader(&storage::directory())?.ok_or_else(invalid)?;
    let witness = load(&db, &Cipher::load(&db)?, id)?;
    Ok(matches!(witness.selector, Selector::Mcp { .. }))
}

pub(crate) fn preview_interrupted_config(state: &AppState, id: &str) -> Result<Value, AppError> {
    as_user(|| {
        let mcp = mcp_record(id)?;
        let _domain = lock(state, mcp)?;
        let db = storage::reader(&storage::directory())?.ok_or_else(invalid)?;
        let witness = load(&db, &Cipher::load(&db)?, id)?;
        let (review_id, files_changed, database_changed) = inspect(state, id, &witness)?;
        Ok(
            json!({"snapshotId":id,"reviewId":review_id,"filesChanged":files_changed,"databaseChanged":database_changed}),
        )
    })
}

pub(crate) fn keep_interrupted_config(
    state: &AppState,
    id: &str,
    review_id: &str,
) -> Result<Value, AppError> {
    as_user(|| {
        let mcp = mcp_record(id)?;
        let _assignment = mcp.then(super::super::assignment_lease).transpose()?;
        let _tx = transaction_lock()?;
        let _domain = lock(state, mcp)?;
        let lease = storage::lease(&storage::directory())?;
        let db = storage::writer(&lease)?;
        let cipher = Cipher::load(&db)?;
        let witness = load(&db, &cipher, id)?;
        if inspect(state, id, &witness)?.0 != review_id {
            return Err(AppError::Conflict("配置又有变化，请重新核对。".into()));
        }
        config_head::keep(
            &db,
            &cipher,
            id,
            &serde_json::to_value(&witness).map_err(|_| invalid())?,
        )?;
        db.execute_batch("COMMIT")?;
        Ok(json!({"snapshotId":id,"status":"kept"}))
    })
}
