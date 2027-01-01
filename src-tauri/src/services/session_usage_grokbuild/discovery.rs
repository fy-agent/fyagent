use super::*;

pub(super) fn grok_session_has_outstanding_ambiguity_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    file_path_str: &str,
) -> Result<bool, AppError> {
    let exact_meta = format!("{session_id}\n{file_path_str}");
    if !session_id.is_empty() && session_id != "unknown" {
        let prefix = format!("{session_id}\n");
        let upper = binary_prefix_upper_bound(&prefix);
        conn.prepare_cached(
            "SELECT EXISTS(
                 SELECT 1 FROM session_usage_dedup
                 WHERE data_source = ?1
                   AND semantic_id >= ?2
                   AND semantic_id < ?3
             )",
        )
        .and_then(|mut stmt| {
            stmt.query_row(
                rusqlite::params![GROK_AMBIGUITY_SOURCE, &prefix, &upper],
                |r| r.get(0),
            )
        })
        .map_err(|e| AppError::Database(format!("查询 Grok 会话待核验碰撞组歧义失败: {e}")))
    } else {
        conn.prepare_cached(
            "SELECT EXISTS(
                 SELECT 1 FROM session_usage_dedup
                 WHERE data_source = ?1 AND semantic_id = ?2
             )",
        )
        .and_then(|mut stmt| {
            stmt.query_row(rusqlite::params![GROK_AMBIGUITY_SOURCE, &exact_meta], |r| {
                r.get(0)
            })
        })
        .map_err(|e| AppError::Database(format!("查询 Grok 文件待核验碰撞组歧义失败: {e}")))
    }
}

pub(super) fn sync_grokbuild_usage_from_roots(
    db: &Database,
    roots: &[PathBuf],
) -> Result<SessionSyncResult, AppError> {
    let mut files = Vec::new();
    for root in roots {
        collect_files_named(root, "updates.jsonl", &mut files, 0);
    }

    let mut result = SessionSyncResult {
        files_scanned: files.len() as u32,
        ..Default::default()
    };

    let cursors = crate::services::session_usage::load_sync_cursors(db)?;
    let mut visited_paths: HashSet<String> = HashSet::with_capacity(files.len());
    let mut visited_sessions: HashSet<String> = HashSet::with_capacity(files.len());

    for file_path in &files {
        visited_paths.insert(file_path.to_string_lossy().to_string());
        if let Some(sid) = extract_grok_session_id(file_path) {
            visited_sessions.insert(sid.to_string());
        }
        match sync_single_grok_file(db, file_path, &cursors) {
            Ok(file_result) => result.merge(file_result),
            Err(e) => {
                let msg = format!("Grok Build 会话文件解析失败 {}: {e}", file_path.display());
                log::warn!("[GROK-SYNC] 会话文件解析失败；详细信息仅返回当前同步结果");
                result.errors.push(msg);
            }
        }
    }

    // P2 #10：检查扫描根目录下已持久化未核验负水位但当前磁盘上已移除（且未迁往其他路径访问）的会话游标，
    // 绝不可因其余文件成功导入就把来源状态洗白为 complete。
    let mut missing_unresolved_by_session: HashMap<String, String> = HashMap::new();
    for (path_str, cursor) in &cursors {
        if visited_paths.contains(path_str) {
            continue;
        }
        let p = Path::new(path_str);
        if !roots.iter().any(|r| p.starts_with(r)) {
            continue;
        }
        let Some(sid) = extract_grok_session_id(p) else {
            continue;
        };
        if visited_sessions.contains(sid) {
            continue;
        }
        if cursor_has_unresolved_warning(Some(cursor)) {
            missing_unresolved_by_session
                .entry(sid.to_string())
                .or_insert_with(|| path_str.clone());
        }
    }
    // Pass-10 P2 #8：同步检查独立碰撞组歧义表（覆盖拥有干净正向 `legacy_boundary` 的已删除歧义文件）
    let ambiguity_targets = {
        let conn = lock_conn!(db.conn);
        list_group_ambiguity_targets_on_conn(&conn, GROK_AMBIGUITY_SOURCE)?
    };
    for meta in ambiguity_targets {
        let (sid, path_str) = meta.split_once('\n').unwrap_or(("", meta.as_str()));
        if visited_paths.contains(path_str) {
            continue;
        }
        let p = Path::new(path_str);
        if !roots.iter().any(|r| p.starts_with(r)) {
            continue;
        }
        let effective_sid = if !sid.is_empty() && sid != "unknown" {
            sid
        } else if let Some(extracted) = extract_grok_session_id(p) {
            extracted
        } else {
            path_str
        };
        if !sid.is_empty() && sid != "unknown" && visited_sessions.contains(sid) {
            continue;
        }
        if visited_sessions.contains(effective_sid) {
            continue;
        }
        missing_unresolved_by_session
            .entry(effective_sid.to_string())
            .or_insert_with(|| path_str.to_string());
    }
    let mut missing_paths: Vec<String> = missing_unresolved_by_session.into_values().collect();
    missing_paths.sort();
    for path_str in missing_paths {
        result.suspected_duplicates = result.suspected_duplicates.saturating_add(1);
        result.errors.push(format!(
            "{path_str}: 历史会话区间或碰撞歧义仍未核验（会话文件已移除），旧区间已跳过以防重复计数"
        ));
    }

    if result.imported > 0 {
        log::info!(
            "[GROK-SYNC] 同步完成: 导入 {} 条, 跳过 {} 条, 扫描 {} 个文件, 延后 {} 个文件",
            result.imported,
            result.skipped,
            result.files_scanned,
            result.deferred_files
        );
    }

    Ok(result)
}

pub(super) fn extract_grok_session_id(path: &Path) -> Option<&str> {
    if path.file_name().and_then(|n| n.to_str()) != Some("updates.jsonl") {
        return None;
    }
    path.parent()
        .and_then(|dir| dir.file_name())
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty() && *s != "unknown")
}

/// 单个 updates.jsonl 文件读取上限（50 MiB）。JSONL 单行事件通常几 KiB，
/// 正常活跃会话数月也到不了这个量级；超过则视为异常/恶意文件，跳过。
pub(super) const MAX_GROK_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// 递归收集 session 日志时的最大目录深度，防止 symlink 循环导致栈溢出。
const MAX_COLLECT_DEPTH: usize = 16;

/// 递归收集目录下指定文件名的文件（容忍布局深度变化，对齐会话浏览器的做法）
pub(super) fn collect_files_named(root: &Path, name: &str, files: &mut Vec<PathBuf>, depth: usize) {
    if depth > MAX_COLLECT_DEPTH {
        log::warn!(
            "Grok session directory traversal exceeded max depth {} at {}",
            MAX_COLLECT_DEPTH,
            root.display()
        );
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // `entry.metadata()` 不跟随符号链接（不同于 `path.is_dir()`），这里据此
        // **无条件跳过一切 symlink**：目录 symlink 不递归（避免循环），文件
        // symlink 也不收集——同名文件若经 symlink 指向 sessions 根之外，会把用户
        // 意料之外的内容当作会话日志读入。代价：把 sessions 目录整体做成 symlink
        // 的用户会同步不到数据，所以跳过必须留日志，便于排查"用量数据静默缺失"。
        let metadata = entry.metadata();
        if metadata.as_ref().map(|m| m.is_symlink()).unwrap_or(false) {
            log::info!("[GROK-SYNC] 跳过符号链接（不跟随）: {}", path.display());
            continue;
        }
        let is_dir = metadata.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        if is_dir {
            collect_files_named(&path, name, files, depth + 1);
        } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
            files.push(path);
        }
    }
}

/// 收集同一 `session_id` 在 `sessions/` 与 `archived_sessions/` 下的全部历史游标（含 `last_modified == 0`
/// 的暂缓负水位游标），联合还原升级前边界并继承任意路径上的未核验/碰撞歧义告警（P2 #11 & Pass-9 P2 #8）。
pub(super) fn resolve_grok_session_boundary(
    cursors: &std::collections::HashMap<String, SyncCursor>,
    file_path_str: &str,
    session_id: &str,
) -> (Option<LegacyPreUpgradeBoundary>, bool, Vec<String>) {
    let exact_cursor = cursors.get(file_path_str);
    let mut sibling_paths: Vec<String> = Vec::new();
    let mut sibling_cursors: Vec<&SyncCursor> = Vec::new();

    if !session_id.is_empty() && session_id != "unknown" {
        for (path_str, cursor) in cursors {
            if extract_grok_session_id(Path::new(path_str)) == Some(session_id) {
                if path_str != file_path_str {
                    sibling_paths.push(path_str.clone());
                }
                sibling_cursors.push(cursor);
            }
        }
    }

    let exact_boundary = resolve_legacy_boundary(exact_cursor, false);
    let mut boundary = exact_boundary;
    let mut has_persisted_warning = cursor_has_unresolved_warning(exact_cursor);

    // Pass-26 P1 #3：无论精确路径当前是否为空游标或纯账本 `(NULL, 0)` 游标，只要同一 `session_id`
    // 在任意兄弟路径（`sessions/` <-> `archived_sessions/`）上存在升级前旧游标或已冻结正/负水位边界，
    // 一律合并最强历史边界（最大偏移与最大时间水位），防止会话迁徙后丢失旧区间保护或跨会话减半否决证据！
    for cursor in sibling_cursors {
        if cursor_has_unresolved_warning(Some(cursor)) {
            has_persisted_warning = true;
        }
        if let Some(sb) = resolve_legacy_boundary(Some(cursor), false) {
            if sb.has_unresolved {
                has_persisted_warning = true;
            }
            match &mut boundary {
                Some(b) => {
                    b.boundary = b.boundary.max(sb.boundary);
                    b.watermark_secs = b.watermark_secs.max(sb.watermark_secs);
                    b.has_unresolved |= sb.has_unresolved;
                }
                None => boundary = Some(sb),
            }
        }
    }
    if let Some(ref mut b) = boundary {
        b.already_frozen = exact_boundary.is_some_and(|eb| {
            eb.already_frozen && eb.boundary >= b.boundary && eb.watermark_secs >= b.watermark_secs
        });
        if b.has_unresolved {
            has_persisted_warning = true;
        }
    }

    (boundary, has_persisted_warning, sibling_paths)
}
