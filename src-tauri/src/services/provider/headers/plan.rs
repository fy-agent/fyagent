use super::{
    codex::{self, Changes, Managed},
    store::{self, Store},
    *,
};
use crate::{
    config,
    database::dao::provider_headers::{Admission, Row},
    provider::Provider,
    store::AppState,
};
use ring::{hmac, rand::SystemRandom};
use std::{
    sync::{Arc, Mutex},
    thread::ThreadId,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disclosure {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeaderPreview {
    pub preview_id: String,
    pub expected_version: u64,
    pub origin: String,
    pub client: String,
    pub file: String,
    #[serde(flatten)]
    changes: Changes,
    pub plaintext: Vec<Disclosure>,
    pub external_redirect_risk: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HeaderApply {
    pub operation_id: String,
    pub preview_id: String,
    pub draft: HeaderDraft,
    pub plaintext_confirmed_ids: Vec<String>,
    pub external_redirect_risk_confirmed: bool,
}

struct Active {
    stamp: String,
    thread: ThreadId,
    context: HeaderContext,
    approval: HeaderApply,
}

/// Process-private only. No draft header value, HMAC or key is serialized
/// into the business database, change ledger, diff, summary or provider DTO.
pub struct HeaderPlan {
    pub(crate) preview: HeaderPreview,
    key: hmac::Key,
    tag: hmac::Tag,
    active: Mutex<Option<Active>>,
}
impl std::fmt::Debug for HeaderPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeaderPlan([REDACTED])")
    }
}

pub(crate) struct AuthorizationGuard(Arc<HeaderPlan>);
impl Drop for AuthorizationGuard {
    fn drop(&mut self) {
        *self.0.active.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

pub struct Projection {
    old: Vec<Managed>,
    desired: ResolvedHeaders,
    original: Zeroizing<String>,
}
impl std::fmt::Debug for Projection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeaderProjection([REDACTED])")
    }
}
impl Projection {
    pub(crate) fn patch(
        &self,
        current: &str,
        patched: &str,
    ) -> Result<Zeroizing<String>, HeaderError> {
        if current != self.original.as_str() {
            return Err(HeaderCode::Stale.into());
        }
        Ok(codex::projected(current, patched, &self.old, &self.desired)?.0)
    }
    fn verify(&self, live: &str) -> Result<(), HeaderError> {
        codex::verify(live, &self.desired)?;
        let doc = codex::parse(live)?;
        let (id, _) = codex::endpoint(live)?;
        let table = doc
            .get("model_providers")
            .and_then(|m| m.get(&id))
            .and_then(toml_edit::Item::as_table_like)
            .ok_or(HeaderCode::Unknown)?;
        for old in &self.old {
            if self
                .desired
                .rows
                .iter()
                .any(|r| r.name.as_str().eq_ignore_ascii_case(&old.name))
            {
                continue;
            }
            for key in ["http_headers", "env_http_headers"] {
                if table
                    .get(key)
                    .and_then(toml_edit::Item::as_table_like)
                    .is_some_and(|m| {
                        m.iter()
                            .any(|(name, _)| name.eq_ignore_ascii_case(&old.name))
                    })
                {
                    return Err(HeaderCode::Unknown.into());
                }
            }
        }
        Ok(())
    }
}

struct Inspection {
    projection: Projection,
    owner: String,
    changes: Changes,
    previous_origin: Option<String>,
    tag: hmac::Tag,
}

fn inspect(
    state: &AppState,
    provider: &Provider,
    context: &HeaderContext,
    draft: &HeaderDraft,
    key: &hmac::Key,
    store: Option<&Store>,
) -> Result<Inspection, HeaderError> {
    if draft.provider_id != provider.id || provider.uses_subscription_proxy() {
        return Err(HeaderCode::UnsupportedClient.into());
    }
    let owner = context.owner(&state.db, &provider.id)?;
    let ledger = store.map(|s| &s.ledger);
    let set = store::check_set(&state.db, ledger, &provider.id, &owner)?;
    let desired_config = store::text(provider)?;
    let (_, endpoint) = codex::endpoint(desired_config)?;
    let desired = store::resolve(
        &state.db,
        context,
        draft,
        &endpoint,
        true,
        ledger,
        set.as_ref(),
    )?;
    let old = store::previous(context, &state.db, ledger, &provider.id, set.as_ref())?;
    let path = crate::codex_config::get_codex_config_path();
    let original = Zeroizing::new(
        String::from_utf8(
            config::read_user_file(&path)
                .map_err(|_| HeaderCode::Storage)?
                .unwrap_or_default(),
        )
        .map_err(|_| HeaderCode::ExternalConflict)?,
    );
    let patched = Zeroizing::new(
        crate::codex_config::patch_codex_quick_setup_live_config(&original, desired_config)
            .map_err(|_| HeaderCode::ExternalConflict)?,
    );
    let (_, changes) = codex::projected(&original, &patched, &old, &desired)?;
    let mut h = hmac::Context::with_key(key);
    let mut add = |part: &str| {
        h.update(&(part.len() as u64).to_be_bytes());
        h.update(part.as_bytes());
    };
    for part in [
        &owner,
        &draft.provider_id,
        &draft.target,
        &endpoint,
        &original,
        &path.to_string_lossy().to_string(),
    ] {
        add(part);
    }
    add(&draft.expected_version.to_string());
    add(set.as_ref().map_or("", |s| s.definition.as_str()));
    add(match draft.credential_store {
        HeaderStoreKind::Native => "native",
        HeaderStoreKind::LocalVault => "localVault",
    });
    for (row, input) in desired.rows.iter().zip(&draft.rules) {
        add(&row.id);
        add(&row.original_name);
        add(&row.value);
        add(if row.sensitive { "sensitive" } else { "public" });
        match &input.source {
            HeaderSourceInput::Literal { .. } => add("literal"),
            HeaderSourceInput::Credential { ref_id } => {
                add("credential");
                add(ref_id);
            }
            HeaderSourceInput::Env { variable } => {
                add("env");
                add(variable);
            }
        }
    }
    for grant in &draft.authorized_for_origin {
        add(&grant.id);
        add(&grant.origin);
    }
    Ok(Inspection {
        projection: Projection {
            original,
            old,
            desired,
        },
        owner,
        changes,
        previous_origin: set.map(|s| s.origin),
        tag: h.sign(),
    })
}

impl HeaderPlan {
    pub(crate) fn preview(
        state: &AppState,
        provider: &Provider,
        draft: HeaderDraft,
        context: HeaderContext,
    ) -> Result<Arc<Self>, HeaderError> {
        let key = hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new())
            .map_err(|_| HeaderCode::Storage)?;
        let store = Store::open(false)?;
        let inspected = inspect(state, provider, &context, &draft, &key, store.as_ref())?;
        let desired = &inspected.projection.desired;
        let disclosure = |row: &&ResolvedRow| {
            row.sensitive && row.name.as_str() != crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER
        };
        let plaintext = desired
            .rows
            .iter()
            .filter(disclosure)
            .filter(|r| r.variable.is_none())
            .map(|r| Disclosure {
                id: r.id.clone(),
                name: r.original_name.clone(),
            })
            .collect();
        let preview = HeaderPreview {
            preview_id: uuid::Uuid::new_v4().to_string(),
            expected_version: draft.expected_version,
            origin: desired.origin.clone(),
            client: "codex".into(),
            file: "config.toml".into(),
            changes: inspected.changes,
            plaintext,
            external_redirect_risk: desired.rows.iter().any(|r| disclosure(&r)),
        };
        Ok(Arc::new(Self {
            preview,
            key,
            tag: inspected.tag,
            active: Mutex::new(None),
        }))
    }
    fn check(
        &self,
        state: &AppState,
        provider: &Provider,
        active: &Active,
        store: Option<&Store>,
    ) -> Result<Inspection, HeaderError> {
        let approval = &active.approval;
        if active.thread != std::thread::current().id()
            || approval.preview_id != self.preview.preview_id
        {
            return Err(HeaderCode::PreviewExpired.into());
        }
        let id =
            uuid::Uuid::parse_str(&approval.operation_id).map_err(|_| HeaderCode::InvalidInput)?;
        if id.get_version_num() != 4
            || id.get_variant() != uuid::Variant::RFC4122
            || id.to_string() != approval.operation_id
        {
            return Err(HeaderCode::InvalidInput.into());
        }
        let confirmed = approval
            .plaintext_confirmed_ids
            .iter()
            .collect::<HashSet<_>>();
        if confirmed.len() != self.preview.plaintext.len()
            || confirmed.len() != approval.plaintext_confirmed_ids.len()
            || self
                .preview
                .plaintext
                .iter()
                .any(|row| !confirmed.contains(&row.id))
            || (self.preview.external_redirect_risk && !approval.external_redirect_risk_confirmed)
        {
            return Err(HeaderCode::PlaintextConfirmationRequired.into());
        }
        let inspection = inspect(
            state,
            provider,
            &active.context,
            &approval.draft,
            &self.key,
            store,
        )?;
        use subtle::ConstantTimeEq;
        if !bool::from(inspection.tag.as_ref().ct_eq(self.tag.as_ref())) {
            return Err(HeaderCode::Stale.into());
        }
        Ok(inspection)
    }
    pub(crate) fn authorize(
        self: &Arc<Self>,
        plan_id: &str,
        state: &AppState,
        provider: &Provider,
        approval: HeaderApply,
        context: HeaderContext,
    ) -> Result<AuthorizationGuard, HeaderError> {
        let active = Active {
            stamp: approval.public_stamp(plan_id),
            thread: std::thread::current().id(),
            approval,
            context,
        };
        let mut slot = self.active.lock().map_err(|_| HeaderCode::Storage)?;
        if slot.is_some() {
            return Err(HeaderCode::Stale.into());
        }
        let store = Store::open(false)?;
        self.check(state, provider, &active, store.as_ref())?;
        *slot = Some(active);
        Ok(AuthorizationGuard(self.clone()))
    }
    pub(crate) fn precheck(
        &self,
        state: &AppState,
        provider: &Provider,
    ) -> Result<(), HeaderError> {
        let slot = self.active.lock().map_err(|_| HeaderCode::Storage)?;
        let active = slot
            .as_ref()
            .ok_or(HeaderCode::PlaintextConfirmationRequired)?;
        let store = Store::open(false)?;
        self.check(state, provider, active, store.as_ref())?;
        Ok(())
    }
}

pub(crate) struct HeaderCommit {
    store: Store,
    context: HeaderContext,
    provider: String,
    owner: String,
    operation: String,
    stamp: String,
    preview: HeaderPreview,
    pub(crate) projection: Arc<Projection>,
    rows: Vec<Row>,
}

impl HeaderCommit {
    pub(crate) fn begin(
        state: &AppState,
        provider: &Provider,
        plan: &HeaderPlan,
    ) -> Result<Self, HeaderError> {
        let slot = plan.active.lock().map_err(|_| HeaderCode::Storage)?;
        let active = slot
            .as_ref()
            .ok_or(HeaderCode::PlaintextConfirmationRequired)?;
        let store = Store::open(true)?.ok_or(HeaderCode::Storage)?;
        let inspection = plan.check(state, provider, active, Some(&store))?;
        let mut work = Self {
            store,
            context: active.context.clone(),
            provider: provider.id.clone(),
            owner: inspection.owner,
            operation: active.approval.operation_id.clone(),
            stamp: active.stamp.clone(),
            preview: plan.preview.clone(),
            projection: Arc::new(inspection.projection),
            rows: Vec::new(),
        };
        work.stage(
            state,
            &active.approval.draft,
            inspection.previous_origin.as_deref(),
        )?;
        Ok(work)
    }
    fn stage(
        &mut self,
        state: &AppState,
        draft: &HeaderDraft,
        previous: Option<&str>,
    ) -> Result<(), HeaderError> {
        let a = Admission {
            operation: &self.operation,
            stamp: &self.stamp,
            preview: &self.preview.preview_id,
            provider: &self.provider,
            owner: &self.owner,
            origin: &self.preview.origin,
            expected: self.preview.expected_version,
        };
        let credentials = self.context.credentials(&state.db);
        let ledger = &self.store.ledger;
        let _ = credentials.cleanup(ledger, &self.owner);
        ledger.admit(&a)?;
        let result = (|| {
            for (row, input) in self.projection.desired.rows.iter().zip(&draft.rules) {
                if row.name.as_str() == crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER {
                    continue;
                }
                let (source, argument) = match &input.source {
                    HeaderSourceInput::Env { variable } => ("env", variable.clone()),
                    HeaderSourceInput::Literal { value } if !row.sensitive => {
                        ("literal", value.to_string())
                    }
                    HeaderSourceInput::Credential { ref_id }
                        if previous == Some(self.preview.origin.as_str()) =>
                    {
                        ("credential", ref_id.clone())
                    }
                    _ => (
                        "credential",
                        credentials
                            .create(ledger, &a, row, draft.credential_store)
                            .map_err(|e| e.row(&row.id))?,
                    ),
                };
                self.rows.push(Row {
                    id: row.id.clone(),
                    name: row.original_name.clone(),
                    source: source.to_owned(),
                    argument,
                    sensitive: row.sensitive,
                });
            }
            Ok::<(), HeaderError>(())
        })();
        if let Err(error) = result {
            self.abort(state, false)?;
            return Err(error);
        }
        Ok(())
    }
    pub(crate) fn finish(
        &mut self,
        state: &AppState,
        persisted: &Provider,
        live: &[u8],
    ) -> Result<(), HeaderError> {
        self.projection
            .verify(std::str::from_utf8(live).map_err(|_| HeaderCode::Unknown)?)?;
        if self.context.owner(&state.db, &self.provider)? != self.owner
            || persisted.id != self.provider
        {
            return Err(HeaderCode::Stale.into());
        }
        let a = Admission {
            operation: &self.operation,
            stamp: &self.stamp,
            preview: &self.preview.preview_id,
            provider: &self.provider,
            owner: &self.owner,
            origin: &self.preview.origin,
            expected: self.preview.expected_version,
        };
        self.store
            .ledger
            .finish(&a, &store::definition(persisted)?, &self.rows)?;
        Ok(())
    }
    pub(crate) fn abort(&mut self, state: &AppState, uncertain: bool) -> Result<(), HeaderError> {
        self.store.ledger.abort(&self.operation, uncertain)?;
        if !uncertain {
            self.context
                .credentials(&state.db)
                .cleanup(&self.store.ledger, &self.owner)?;
        }
        Ok(())
    }
}

pub(crate) fn guard_direct(provider: &Provider) -> Result<(), HeaderError> {
    if let Some(store) = Store::open(false)? {
        if store
            .ledger
            .get(&provider.id)?
            .is_some_and(|s| !s.rows.is_empty())
        {
            return Err(HeaderCode::PlaintextConfirmationRequired.into());
        }
    }
    Ok(())
}

impl HeaderApply {
    // Bind public intent only. Sensitive literals are checked against their
    // still-active authoritative credential, never an exported value hash.
    fn public_stamp(&self, plan_id: &str) -> String {
        let mut fields = vec![
            plan_id.to_owned(),
            self.draft.target.clone(),
            self.preview_id.clone(),
            format!("{}", self.external_redirect_risk_confirmed),
            self.plaintext_confirmed_ids.len().to_string(),
        ];
        fields.extend(self.plaintext_confirmed_ids.iter().cloned());
        fields.push(
            match self.draft.credential_store {
                HeaderStoreKind::Native => "native",
                HeaderStoreKind::LocalVault => "localVault",
            }
            .to_owned(),
        );
        fields.push(self.draft.rules.len().to_string());
        for row in &self.draft.rules {
            fields.extend([
                row.id.clone(),
                row.name.clone(),
                row.user_marked_sensitive.to_string(),
            ]);
            match &row.source {
                HeaderSourceInput::Literal { .. } => fields.push("literal".into()),
                HeaderSourceInput::Credential { ref_id } => {
                    fields.extend(["credential".into(), ref_id.clone()])
                }
                HeaderSourceInput::Env { variable } => {
                    fields.extend(["env".into(), variable.clone()])
                }
            }
        }
        for grant in &self.draft.authorized_for_origin {
            fields.extend([grant.id.clone(), grant.origin.clone()]);
        }
        store::fingerprint(&fields.iter().map(String::as_str).collect::<Vec<_>>())
    }
    pub(crate) fn check_replay(
        &self,
        state: &AppState,
        context: &HeaderContext,
        plan_id: &str,
    ) -> Result<(), HeaderError> {
        let store = Store::open(false)?.ok_or(HeaderCode::Stale)?;
        let provider = &self.draft.provider_id;
        let owner = context.owner(&state.db, provider)?;
        let set = store::check_set(&state.db, Some(&store.ledger), provider, &owner)?
            .ok_or(HeaderCode::Stale)?;
        let stamp = self.public_stamp(plan_id);
        let a = Admission {
            operation: &self.operation_id,
            preview: &self.preview_id,
            provider,
            owner: &owner,
            origin: &set.origin,
            expected: self.draft.expected_version,
            stamp: &stamp,
        };
        if Some(set.version) != a.expected.checked_add(1) || !store.ledger.applied(&a)? {
            return Err(HeaderCode::Stale.into());
        }
        for input in &self.draft.rules {
            let HeaderSourceInput::Literal { value } = &input.source else {
                continue;
            };
            if input
                .name
                .eq_ignore_ascii_case(crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER)
            {
                if value.as_str() != crate::codex_config::CODEX_IMAGE_EXTENSION_VALUE {
                    return Err(HeaderCode::Stale.into());
                }
                continue;
            }
            let row = set
                .rows
                .iter()
                .find(|r| r.id == input.id && r.name == input.name)
                .ok_or(HeaderCode::Stale)?;
            let stored = if row.source == "literal" {
                Zeroizing::new(row.argument.clone())
            } else {
                context.credentials(&state.db).resolve(
                    &store.ledger,
                    provider,
                    &set,
                    &row.id,
                    &row.name.to_ascii_lowercase(),
                    &row.argument,
                )?
            };
            use subtle::ConstantTimeEq;
            if !bool::from(stored.as_bytes().ct_eq(value.as_bytes())) {
                return Err(HeaderCode::Stale.into());
            }
        }
        if context.owner(&state.db, provider)? != owner {
            return Err(HeaderCode::Stale.into());
        }
        Ok(())
    }
}
