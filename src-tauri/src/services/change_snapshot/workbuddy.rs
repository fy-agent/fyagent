//! WorkBuddy offline exit can read the authenticated preimage of a published
//! model save. It never replays the provider/runtime snapshot or starts a proxy.
use super::*;

pub(crate) struct Projection {
    pub(crate) before: Zeroizing<Option<Vec<u8>>>,
    pub(crate) post_hash: String,
    pub(crate) prior: Option<String>,
    pub(crate) applied: String,
}

fn setting(document: &Value, at: &str) -> Result<Option<String>, AppError> {
    let Some(raw) =
        document["payload"]["rows"][at]["settings"].get(r#"["workbuddy_subscription_binding_v1"]"#)
    else {
        return Ok(None);
    };
    let invalid = || error("snapshot_binding_invalid");
    let (key, record): (String, String) =
        serde_json::from_str(raw.as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
    if key != "workbuddy_subscription_binding_v1" {
        return Err(invalid());
    }
    Ok(Some(record))
}

/// Newest first, while the caller holds the snapshot and WorkBuddy write locks.
/// The caller must validate the exact binding chain and reconstruct each postimage.
pub(crate) fn visit(
    state: &crate::store::AppState,
    mut next: impl FnMut(Projection) -> Result<bool, AppError>,
) -> Result<(), AppError> {
    as_user(|| {
        let dir = storage::directory();
        let db = storage::reader(&dir)?.ok_or_else(|| error("snapshot_not_found"))?;
        let _lease = storage::lease(&dir)?;
        let cipher = private_image::Cipher::load(&db)?;
        let path = crate::services::workbuddy::config::current_paths().models;
        let name = path
            .to_str()
            .ok_or_else(|| error("snapshot_path_encoding"))?;
        let mut stmt=db.prepare("SELECT h.id,h.domain,f.preimage,f.posthash FROM history h LEFT JOIN files f ON f.id=h.id AND f.path=?1
        WHERE h.action='model_save' AND h.published=1 AND h.undone IS NULL AND json_extract(h.apps,'$[0]')='workbuddy' ORDER BY h.seq DESC")?;
        let mut rows = stmt.query([name])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let encoded: String = row.get(1)?;
            if !private_image::available(&encoded) {
                continue;
            }
            let document = cipher.open_domain(&id, &encoded)?;
            if document["kind"] != "provider" || document["payload"]["app"] != "workbuddy" {
                continue;
            }
            let Some(applied) = setting(&document, "after")? else {
                continue;
            };
            if document["payload"]["database_path"].as_str()
                != Some(business_database_identity(&state.db)?.as_str())
            {
                return Err(error("snapshot_binding_invalid"));
            }
            let active_incarnation = state
                .db
                .route_incarnation()
                .map_err(|_| error("snapshot_binding_invalid"))?;
            if document["payload"]["database_incarnation"].as_str()
                != Some(active_incarnation.as_str())
            {
                return Err(error("snapshot_binding_invalid"));
            }
            let prior = setting(&document, "before")?;
            // An unchanged file contributes no managed delta; follow its predecessor.
            let (before, post_hash) = match (
                row.get::<_, Option<Vec<u8>>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ) {
                (Some(bytes), Some(hash)) => (cipher.open_file(&id, name, &bytes)?, hash),
                (None, None) => (Zeroizing::new(None), String::new()),
                _ => return Err(error("snapshot_binding_invalid")),
            };
            if next(Projection {
                before,
                post_hash,
                prior,
                applied,
            })? {
                return Ok(());
            }
        }
        Err(error("snapshot_not_found"))
    })
}
