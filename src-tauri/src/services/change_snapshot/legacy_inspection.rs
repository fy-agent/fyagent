//! V1 lacked a cryptographic binding to a write target. Only a closed native
//! path with a verified postimage and a narrowly parsed, non-credential
//! document may regain undo capability. All other rows stay read-only.
use super::*;
use rusqlite::Connection;

fn model_selection(raw: &[u8]) -> bool {
    if raw.len() > 2048 || private_image::rotating(raw) {
        return false;
    }
    let Ok(Value::Object(doc)) = serde_json::from_slice(raw) else {
        return false;
    };
    !doc.is_empty()
        && doc.iter().all(|(field, value)| {
            matches!(field.as_str(), "model" | "small_model")
                && value.as_str().is_some_and(|v| {
                    v.len() <= 160
                        && v.split_once('/')
                            .is_some_and(|(prefix, id)| !prefix.is_empty() && !id.is_empty())
                        && v.bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_./-".contains(&c))
                })
        })
}

pub(super) fn inspect_batch(db: &Connection) -> Result<(), AppError> {
    let mut stmt = db.prepare(
        "SELECT id,action,apps,domain,undone FROM history WHERE published=-4 ORDER BY seq LIMIT 8",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    for (id, action, apps, domain, undone) in rows {
        if action == "model_save"
            && apps == r#"["opencode"]"#
            && domain == "null"
            && undone.is_none()
            && uuid::Uuid::parse_str(&id)
                .is_ok_and(|u| u.get_version() == Some(uuid::Version::Random))
        {
            if let Ok(path) = crate::opencode_config::try_get_opencode_config_path() {
                if inspect_model(db, &id, &path)? {
                    continue;
                }
            }
        }
        db.execute(
            "UPDATE history SET published=-5 WHERE id=? AND published=-4",
            [&id],
        )?;
    }
    Ok(())
}

fn inspect_model(db: &Connection, id: &str, native: &Path) -> Result<bool, AppError> {
    let Some(path) = native.to_str() else {
        return Ok(false);
    };
    let candidate: Option<(Vec<u8>, String)> = db
        .query_row(
            "SELECT preimage,posthash FROM files
        WHERE id=?1 AND path=?2 AND typeof(preimage)='blob' AND length(preimage)<=2048
        AND posthash IS NOT NULL AND (SELECT count(*) FROM files WHERE id=?1)=1",
            params![id, path],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((raw, posthash)) = candidate else {
        return Ok(false);
    };
    let raw = Zeroizing::new(raw);
    if !model_selection(&raw) {
        return Ok(false);
    }
    let Ok(Some(current)) = config::read_user_file_limited(native, 2048) else {
        return Ok(false);
    };
    if !model_selection(&current)
        || digest(Some(&current)).as_deref() != Some(posthash.as_str())
        || current == *raw
    {
        return Ok(false);
    }
    let cipher = private_image::Cipher::create_or_load(db)?;
    let image = cipher.file(id, path, Some(&raw))?;
    if cipher.open_file(id, path, &image)?.as_deref() != Some(raw.as_slice()) {
        return Err(error("snapshot_image_invalid"));
    }
    if !config::read_user_file_limited(native, 2048).is_ok_and(|new| new.as_ref() == Some(&current))
    {
        return Ok(false);
    }
    db.execute(
        "UPDATE files SET preimage=? WHERE id=? AND path=?",
        params![image, id, path],
    )?;
    db.execute(
        "UPDATE history SET domain=?,published=1,title='已验证的旧版模型选择',paths=?
        WHERE id=? AND published=-4",
        params![
            cipher.domain(id, &Value::Null, true)?,
            serde_json::json!([config::display_user_path(native)]).to_string(),
            id
        ],
    )?;
    Ok(true)
}

#[test]
fn inspection_migrates_only_verified_non_secret_model_selections() {
    let (_temp, root, dir) = super::tests::fixture();
    let native = root.join("opencode.json");
    let current = br#"{"model":"local/b"}"#;
    std::fs::write(&native, current).unwrap();
    let guard = storage::lease(&dir).unwrap();
    let db = storage::writer(&guard).unwrap();
    let old = br#"{"model":"local/a"}"#;
    for (raw, valid_hash, allowed) in [
        (old.as_slice(), true, true),
        (old.as_slice(), false, false),
        (br#"{"apiKey":"fixture"}"#.as_slice(), true, false),
    ] {
        let id = uuid::Uuid::new_v4().to_string();
        db.execute(
            "INSERT INTO history(id,created,action,title,apps,paths,domain,published)
            VALUES(?1,'2026','model_save','test','[]','[]','null',-4)",
            [&id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO files VALUES(?1,?2,?3,?4)",
            params![
                id,
                native.to_str(),
                raw,
                if valid_hash {
                    digest(Some(current))
                } else {
                    Some("stale".to_owned())
                }
            ],
        )
        .unwrap();
        assert_eq!(inspect_model(&db, &id, &native).unwrap(), allowed);
    }
    assert_eq!(std::fs::read(native).unwrap(), current);
}
