use super::*;

impl SkillService {
    /// Copy into Qoder/TRAE's fixed-home directories without following any
    /// source or destination indirection. The old destination is not touched
    /// until both the source's authoritative post-copy snapshot and the
    /// sibling temporary tree have been verified.
    pub(super) fn replace_vendor_dest_with_copy(
        source: &Path,
        dest: &Path,
        directory: &str,
        previously_enabled: bool,
    ) -> Result<()> {
        let trusted_home = crate::config::get_home_dir();
        Self::replace_vendor_dest_with_copy_inner(
            source,
            dest,
            directory,
            &trusted_home,
            previously_enabled,
            || Ok(()),
        )
    }

    pub(super) fn replace_vendor_dest_with_copy_inner<F>(
        source: &Path,
        dest: &Path,
        directory: &str,
        trusted_home: &Path,
        previously_enabled: bool,
        after_copy: F,
    ) -> Result<()>
    where
        F: FnOnce() -> Result<()>,
    {
        Self::validate_sync_source_dir(source, directory)?;
        let parent = Self::ensure_vendor_target_parent(trusted_home, dest)?;
        let parent_before = vendor_open_directory(&parent)?.1;
        let before = Self::scan_vendor_tree(source)?;
        if !before.entries.iter().any(|entry| {
            entry.relative == Path::new("SKILL.md") && entry.kind == VendorTreeEntryKind::File
        }) {
            return Err(anyhow!(
                "Skill 源目录缺少普通 SKILL.md: {}",
                source.display()
            ));
        }

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let safe_name = Self::sanitize_backup_segment(directory);
        let tmp = parent.join(format!(
            ".{safe_name}.vendor-tmp-{}-{nonce}",
            std::process::id()
        ));
        let backup = parent.join(format!(
            ".{safe_name}.vendor-old-{}-{nonce}",
            std::process::id()
        ));

        if fs::symlink_metadata(&tmp).is_ok() || fs::symlink_metadata(&backup).is_ok() {
            return Err(anyhow!("Vendor Skill 临时路径冲突"));
        }
        fs::create_dir(&tmp)
            .with_context(|| format!("创建 Vendor Skill 临时目录失败: {}", tmp.display()))?;
        let result = (|| {
            vendor_open_directory(&tmp)?;
            Self::copy_vendor_tree(source, &tmp, &before)?;
            after_copy()?;

            let source_after = Self::scan_vendor_tree(source)?;
            if source_after != before {
                return Err(anyhow!("Skill 源目录在复制期间发生变化，已拒绝替换"));
            }
            let copied = Self::scan_vendor_tree(&tmp)?;
            if !before.has_same_content(&copied) {
                return Err(anyhow!("Vendor Skill 临时副本校验失败"));
            }
            if !vendor_open_directory(&parent)?.1.same_object(parent_before) {
                return Err(anyhow!("Vendor Skill 目标目录在复制期间发生变化"));
            }

            let existing = match fs::symlink_metadata(dest) {
                Ok(metadata) => {
                    if !previously_enabled {
                        return Err(Self::skill_projection_conflict(dest));
                    }
                    vendor_validate_directory_metadata(&metadata)?;
                    Some(vendor_open_directory(dest)?.1)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            if let Some(identity) = existing {
                if !vendor_open_directory(dest)?.1.same_object(identity) {
                    return Err(anyhow!("Vendor Skill 目标目录 identity 漂移"));
                }
                fs::rename(dest, &backup)
                    .with_context(|| format!("冻结旧 Vendor Skill 目录失败: {}", dest.display()))?;
            }

            if let Err(error) = Self::publish_skill_projection(&tmp, dest) {
                if existing.is_some() {
                    let _ = pack_import::rename_new_directory(&backup, dest);
                }
                return Err(error);
            }

            let installed = Self::scan_vendor_tree(dest);
            if !matches!(installed.as_ref(), Ok(snapshot) if before.has_same_content(snapshot)) {
                let failed = parent.join(format!(
                    ".{safe_name}.vendor-failed-{}-{nonce}",
                    std::process::id()
                ));
                let _ = fs::rename(dest, &failed);
                if existing.is_some() {
                    let _ = pack_import::rename_new_directory(&backup, dest);
                }
                let _ = Self::remove_vendor_tree(&failed);
                return Err(anyhow!("Vendor Skill 安装后权威校验失败"));
            }

            if existing.is_some() {
                Self::remove_vendor_tree(&backup)?;
            }
            Ok(())
        })();

        if result.is_err() {
            let _ = Self::remove_vendor_tree(&tmp);
            if fs::symlink_metadata(&backup).is_ok() && fs::symlink_metadata(dest).is_err() {
                let _ = pack_import::rename_new_directory(&backup, dest);
            }
        }
        result
    }

    pub(super) fn ensure_vendor_target_parent(trusted_home: &Path, dest: &Path) -> Result<PathBuf> {
        let parent = dest
            .parent()
            .ok_or_else(|| anyhow!("Invalid Vendor Skill destination"))?;
        let qoder = trusted_home.join(".qoderworkcn").join("skills");
        let trae = trusted_home.join(".trae-cn").join("skills");
        let workbuddy = trusted_home.join(".workbuddy").join("skills");
        if parent != qoder && parent != trae && parent != workbuddy {
            return Err(anyhow!("Vendor Skill destination is outside trusted home"));
        }

        let home_metadata = fs::symlink_metadata(trusted_home)
            .with_context(|| format!("读取 trusted home 失败: {}", trusted_home.display()))?;
        vendor_validate_directory_metadata(&home_metadata)?;
        let mut held = Vec::with_capacity(3);
        let (home_handle, home_identity) = vendor_open_directory(trusted_home)?;
        held.push((trusted_home.to_path_buf(), home_handle, home_identity));
        let mut current = trusted_home.to_path_buf();
        for component in parent
            .strip_prefix(trusted_home)
            .map_err(|_| anyhow!("Vendor Skill destination escaped trusted home"))?
            .components()
        {
            let Component::Normal(component) = component else {
                return Err(anyhow!("Invalid Vendor Skill destination component"));
            };
            current.push(component);
            match fs::symlink_metadata(&current) {
                Ok(metadata) => vendor_validate_directory_metadata(&metadata)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(&current).with_context(|| {
                        format!("创建 Vendor Skill 目标目录失败: {}", current.display())
                    })?;
                }
                Err(error) => return Err(error.into()),
            }
            let (handle, identity) = vendor_open_directory(&current)?;
            held.push((current.clone(), handle, identity));
        }
        for (path, _handle, identity) in held {
            if !vendor_open_directory(&path)?.1.same_object(identity) {
                return Err(anyhow!("Vendor Skill 目标祖先 identity 漂移"));
            }
        }
        Ok(parent.to_path_buf())
    }

    pub(super) fn scan_vendor_tree(root: &Path) -> Result<VendorTreeSnapshot> {
        let mut snapshot = VendorTreeSnapshot {
            entries: Vec::new(),
            total_bytes: 0,
        };
        Self::scan_vendor_tree_recursive(root, root, 0, &mut snapshot)?;
        snapshot
            .entries
            .sort_by(|left, right| left.relative.cmp(&right.relative));
        Ok(snapshot)
    }

    fn scan_vendor_tree_recursive(
        root: &Path,
        current: &Path,
        depth: usize,
        snapshot: &mut VendorTreeSnapshot,
    ) -> Result<()> {
        if depth > MAX_VENDOR_TREE_DEPTH || snapshot.entries.len() >= MAX_ARCHIVE_ENTRIES {
            return Err(anyhow!("Vendor Skill 源树超出条目或深度上限"));
        }
        let relative = current
            .strip_prefix(root)
            .map_err(|_| anyhow!("Vendor Skill 源路径逃逸"))?
            .to_path_buf();
        Self::validate_vendor_relative_path(&relative)?;
        let metadata = fs::symlink_metadata(current)
            .with_context(|| format!("读取 Skill 条目失败: {}", current.display()))?;
        if skill_metadata_is_link(&metadata) {
            return Err(anyhow!(format_skill_error(
                "SKILL_LINK_READ_ONLY",
                &[("reason", "symlink/reparse")],
                Some("useOrdinaryDirectory"),
            )));
        }
        if metadata.is_dir() {
            vendor_validate_directory_metadata(&metadata)?;
            let (_guard_path, identity) = vendor_open_directory(current)?;
            snapshot.entries.push(VendorTreeEntry {
                relative,
                kind: VendorTreeEntryKind::Directory,
                identity,
                content_hash: None,
            });
            let mut entries = fs::read_dir(current)
                .with_context(|| format!("读取 Skill 目录失败: {}", current.display()))?
                .collect::<io::Result<Vec<_>>>()?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                Self::scan_vendor_tree_recursive(root, &entry.path(), depth + 1, snapshot)?;
            }
            if !vendor_open_directory(current)?.1.same_object(identity) {
                return Err(anyhow!("Vendor Skill 目录 identity 漂移"));
            }
            return Ok(());
        }
        if !metadata.is_file() {
            return Err(anyhow!("Vendor Skill 拒绝非普通文件条目"));
        }
        let (identity, hash) = vendor_hash_regular_file(current)?;
        snapshot.total_bytes = snapshot
            .total_bytes
            .checked_add(identity.size)
            .filter(|size| *size <= MAX_ARCHIVE_TOTAL_BYTES)
            .ok_or_else(|| anyhow!("Vendor Skill 源树超出字节上限"))?;
        snapshot.entries.push(VendorTreeEntry {
            relative,
            kind: VendorTreeEntryKind::File,
            identity,
            content_hash: Some(hash),
        });
        Ok(())
    }

    pub(super) fn validate_vendor_relative_path(path: &Path) -> Result<()> {
        if path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
            || path.as_os_str().is_empty()
        {
            Ok(())
        } else {
            Err(anyhow!("Vendor Skill 条目路径逃逸"))
        }
    }

    pub(super) fn copy_vendor_tree(
        source: &Path,
        temp: &Path,
        before: &VendorTreeSnapshot,
    ) -> Result<()> {
        for entry in &before.entries {
            if entry.relative.as_os_str().is_empty() {
                continue;
            }
            Self::validate_vendor_relative_path(&entry.relative)?;
            let source_path = source.join(&entry.relative);
            let dest_path = temp.join(&entry.relative);
            match entry.kind {
                VendorTreeEntryKind::Directory => {
                    let (_, identity) = vendor_open_directory(&source_path)?;
                    if !identity.same_object(entry.identity) {
                        return Err(anyhow!("Vendor Skill 源目录在复制前发生变化"));
                    }
                    fs::create_dir(&dest_path).with_context(|| {
                        format!("创建 Vendor Skill 子目录失败: {}", dest_path.display())
                    })?;
                    vendor_open_directory(&dest_path)?;
                }
                VendorTreeEntryKind::File => {
                    vendor_copy_regular_file(
                        &source_path,
                        &dest_path,
                        entry.identity,
                        entry.content_hash.ok_or_else(|| anyhow!("缺少文件 hash"))?,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn remove_vendor_tree(path: &Path) -> Result<()> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        vendor_validate_directory_metadata(&metadata)?;
        let (_, identity) = vendor_open_directory(path)?;
        if !vendor_open_directory(path)?.1.same_object(identity) {
            return Err(anyhow!("Vendor Skill 删除目标 identity 漂移"));
        }
        Self::remove_skill_tree(path)
            .with_context(|| format!("删除 Vendor Skill 目录失败: {}", path.display()))
    }

    pub(super) fn remove_vendor_dest(trusted_home: &Path, dest: &Path) -> Result<()> {
        let parent = Self::ensure_vendor_target_parent(trusted_home, dest)?;
        let parent_identity = vendor_open_directory(&parent)?.1;
        match fs::symlink_metadata(dest) {
            Ok(metadata) => vendor_validate_directory_metadata(&metadata)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        if !vendor_open_directory(&parent)?
            .1
            .same_object(parent_identity)
        {
            return Err(anyhow!("Vendor Skill 目标祖先 identity 漂移"));
        }
        Self::remove_vendor_tree(dest)
    }
}

fn vendor_validate_directory_metadata(metadata: &fs::Metadata) -> Result<()> {
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(anyhow!("Vendor Skill 拒绝 linked/reparse 目录"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        let unsafe_attributes = FILE_ATTRIBUTE_REPARSE_POINT.0
            | FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
        if metadata.file_attributes() & unsafe_attributes != 0 {
            return Err(anyhow!("Vendor Skill 拒绝 reparse/offline 目录"));
        }
    }
    Ok(())
}

fn vendor_validate_regular_metadata(metadata: &fs::Metadata) -> Result<()> {
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(anyhow!("Vendor Skill 拒绝非普通文件"));
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(anyhow!("Vendor Skill 拒绝 hardlink 文件"));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        let unsafe_attributes = FILE_ATTRIBUTE_REPARSE_POINT.0
            | FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
        if metadata.file_attributes() & unsafe_attributes != 0 {
            return Err(anyhow!("Vendor Skill 拒绝 reparse/offline 文件"));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn vendor_identity(file: &fs::File, directory: bool) -> Result<VendorObjectIdentity> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut information) }
        .map_err(|_| anyhow!("Vendor Skill 无法读取 object identity"))?;
    if !directory && information.nNumberOfLinks != 1 {
        return Err(anyhow!("Vendor Skill 拒绝 hardlink 文件"));
    }
    Ok(VendorObjectIdentity {
        volume: u64::from(information.dwVolumeSerialNumber),
        file_id: (u64::from(information.nFileIndexHigh) << 32)
            | u64::from(information.nFileIndexLow),
        size: if directory {
            0
        } else {
            (u64::from(information.nFileSizeHigh) << 32) | u64::from(information.nFileSizeLow)
        },
        changed_at: (u64::from(information.ftLastWriteTime.dwHighDateTime) << 32)
            | u64::from(information.ftLastWriteTime.dwLowDateTime),
    })
}

#[cfg(target_os = "macos")]
fn vendor_identity(file: &fs::File, directory: bool) -> Result<VendorObjectIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    if directory {
        vendor_validate_directory_metadata(&metadata)?;
    } else {
        vendor_validate_regular_metadata(&metadata)?;
    }
    Ok(VendorObjectIdentity {
        volume: metadata.dev(),
        file_id: metadata.ino(),
        size: if directory { 0 } else { metadata.size() },
        changed_at: (metadata.mtime() as u64).wrapping_mul(1_000_000_000)
            ^ metadata.mtime_nsec() as u64,
    })
}

#[cfg(windows)]
pub(super) fn vendor_open_directory(path: &Path) -> Result<(fs::File, VendorObjectIdentity)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let file = fs::OpenOptions::new()
        .access_mode((FILE_GENERIC_READ | FILE_READ_ATTRIBUTES).0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .with_context(|| format!("安全打开 Vendor Skill 目录失败: {}", path.display()))?;
    vendor_validate_directory_metadata(&file.metadata()?)?;
    let identity = vendor_identity(&file, true)?;
    Ok((file, identity))
}

#[cfg(target_os = "macos")]
pub(super) fn vendor_open_directory(path: &Path) -> Result<(fs::File, VendorObjectIdentity)> {
    use std::os::unix::fs::OpenOptionsExt;
    const O_NOFOLLOW: i32 = 0x0000_0100;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("安全打开 Vendor Skill 目录失败: {}", path.display()))?;
    vendor_validate_directory_metadata(&file.metadata()?)?;
    let identity = vendor_identity(&file, true)?;
    Ok((file, identity))
}

#[cfg(windows)]
pub(super) fn vendor_open_regular_file(path: &Path) -> Result<(fs::File, VendorObjectIdentity)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_READ,
    };
    let file = fs::OpenOptions::new()
        .access_mode(FILE_GENERIC_READ.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .with_context(|| format!("安全打开 Vendor Skill 文件失败: {}", path.display()))?;
    vendor_validate_regular_metadata(&file.metadata()?)?;
    let identity = vendor_identity(&file, false)?;
    Ok((file, identity))
}

#[cfg(target_os = "macos")]
pub(super) fn vendor_open_regular_file(path: &Path) -> Result<(fs::File, VendorObjectIdentity)> {
    use std::os::unix::fs::OpenOptionsExt;
    const O_NOFOLLOW: i32 = 0x0000_0100;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("安全打开 Vendor Skill 文件失败: {}", path.display()))?;
    vendor_validate_regular_metadata(&file.metadata()?)?;
    let identity = vendor_identity(&file, false)?;
    Ok((file, identity))
}

fn vendor_hash_regular_file(path: &Path) -> Result<(VendorObjectIdentity, [u8; 32])> {
    use sha2::{Digest, Sha256};
    let (mut file, identity) = vendor_open_regular_file(path)?;
    if identity.size > MAX_ARCHIVE_TOTAL_BYTES {
        return Err(anyhow!("Vendor Skill 文件超出字节上限"));
    }
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .filter(|size| *size <= identity.size && *size <= MAX_ARCHIVE_TOTAL_BYTES)
            .ok_or_else(|| anyhow!("Vendor Skill 文件在读取期间增长"))?;
        hasher.update(&buffer[..read]);
    }
    if total != identity.size || vendor_identity(&file, false)? != identity {
        return Err(anyhow!("Vendor Skill 文件在读取期间发生变化"));
    }
    Ok((identity, hasher.finalize().into()))
}

fn vendor_copy_regular_file(
    source: &Path,
    dest: &Path,
    expected_identity: VendorObjectIdentity,
    expected_hash: [u8; 32],
) -> Result<()> {
    use sha2::{Digest, Sha256};
    let (mut input, identity) = vendor_open_regular_file(source)?;
    if identity != expected_identity {
        return Err(anyhow!("Vendor Skill 源文件在复制前发生变化"));
    }
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .with_context(|| format!("创建 Vendor Skill 文件失败: {}", dest.display()))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .filter(|size| *size <= expected_identity.size)
            .ok_or_else(|| anyhow!("Vendor Skill 源文件在复制期间增长"))?;
        output.write_all(&buffer[..read])?;
        hasher.update(&buffer[..read]);
    }
    output.flush()?;
    output.sync_all()?;
    if total != expected_identity.size
        || vendor_identity(&input, false)? != expected_identity
        || <[u8; 32]>::from(hasher.finalize()) != expected_hash
    {
        return Err(anyhow!("Vendor Skill 源文件在复制期间发生变化"));
    }
    Ok(())
}
