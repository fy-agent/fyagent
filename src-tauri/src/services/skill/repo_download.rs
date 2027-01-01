use super::*;

impl SkillService {
    /// GitHub 账号名（user / org login）。
    ///
    /// 只放行 ASCII 字母数字与 `-`。这比 GitHub 自身的规则更严，但该字段会被拼进
    /// 下载 URL，任何 `/`、`.`、`%`、`\` 都可能改写请求落点（见 validate_repo_ref）。
    fn is_valid_github_owner(owner: &str) -> bool {
        !owner.is_empty()
            && owner.len() <= 39
            && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    }

    /// GitHub 仓库名。允许 `.` `-` `_`，但整体不能是 `.` 或 `..`。
    fn is_valid_github_repo_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 100
            && name != "."
            && name != ".."
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    }

    // Empty legacy rows and the case-insensitive HEAD sentinel follow the repository default.
    pub(super) fn repo_branch_or_head(branch: &str) -> &str {
        if branch.is_empty() || branch.eq_ignore_ascii_case(Self::DEFAULT_REPO_REF) {
            Self::DEFAULT_REPO_REF
        } else {
            branch
        }
    }

    /// git 分支名。
    ///
    /// 分支名合法含 `/`（`feature/x`），所以不能整体禁掉分隔符——按段做白名单。
    /// 逐段 `!starts_with('.')` 比整体 `contains("..")` 更稳：它同时挡掉 `a/./b`、
    /// `a/.../b` 这类变形。除 `git check-ref-format` 的规则外还额外禁掉 `#` 与 `%`：
    /// 前者会把 URL 后半截变成 fragment，后者可用百分号编码绕过字符检查。
    fn is_valid_git_branch(branch: &str) -> bool {
        let branch = Self::repo_branch_or_head(branch);
        if branch.len() > 255 {
            return false;
        }
        if branch.starts_with('/') || branch.ends_with('/') || branch.contains("//") {
            return false;
        }
        if branch.contains("@{") {
            return false;
        }
        // `is_ascii_control()` 的范围是 U+0000..=U+001F **加上** U+007F DELETE，
        // 所以不需要另外再点名 DEL。
        if branch
            .chars()
            .any(|c| c.is_ascii_control() || " ~^:?*[\\#%".contains(c))
        {
            return false;
        }
        branch.split('/').all(|segment| {
            !segment.is_empty()
                && !segment.starts_with('.')
                && !segment.ends_with('.')
                && !segment.ends_with(".lock")
        })
    }

    /// 校验一组仓库坐标，用于任何会被拼进 github.com URL 的地方。
    ///
    /// 动机：`download_repo` 把 owner/name/branch 直接 format 进
    /// `https://github.com/{owner}/{name}/archive/refs/heads/{branch}.zip`，而 URL
    /// 解析会消解点段——branch 写成 `../../../releases/download/v1/evil` 时，落点变成
    /// 该仓库的 **release asset**，即攻击者可上传的任意字节。归档内容一旦可控，
    /// 解压路径校验就成了唯一防线，所以这一层必须堵死。
    pub(crate) fn validate_repo_ref(owner: &str, name: &str, branch: &str) -> Result<()> {
        if !Self::is_valid_github_owner(owner) || !Self::is_valid_github_repo_name(name) {
            return Err(anyhow!(format_skill_error(
                "INVALID_REPO_REF",
                &[("owner", owner), ("name", name)],
                Some("checkRepoUrl"),
            )));
        }
        if !Self::is_valid_git_branch(branch) {
            return Err(anyhow!(format_skill_error(
                "INVALID_REPO_REF",
                &[("owner", owner), ("name", name), ("branch", branch)],
                Some("checkRepoUrl"),
            )));
        }
        Ok(())
    }

    pub(super) fn repo_archive_candidates<'a>(
        owner: &str,
        name: &str,
        branch: &'a str,
    ) -> Vec<(&'a str, String)> {
        let base = format!("https://github.com/{owner}/{name}/archive");
        let branch = Self::repo_branch_or_head(branch);
        if branch == Self::DEFAULT_REPO_REF {
            // GitHub resolves HEAD even when the default is trunk and main also exists.
            return vec![(branch, format!("{base}/{branch}.zip"))];
        }

        let mut branches = vec![branch];
        for fallback in ["main", "master"] {
            if !branches.contains(&fallback) {
                branches.push(fallback);
            }
        }
        branches
            .into_iter()
            .map(|branch| (branch, format!("{base}/refs/heads/{branch}.zip")))
            .collect()
    }

    /// 出口断言：URL 拼好后再确认它确实指向预期的 github.com 路径。
    ///
    /// 这是纵深防御——即便上面的字符集校验将来漏了某种变形（百分号编码、新的
    /// 分隔符语义等），这里也能拦住落点被改写的请求。
    pub(super) fn assert_github_archive_url(url: &str, owner: &str, name: &str) -> Result<()> {
        let parsed = url::Url::parse(url).map_err(|e| anyhow!("Invalid archive URL: {e}"))?;
        let expected_prefix = format!("/{owner}/{name}/archive/refs/heads/");
        if parsed.scheme() != "https"
            || parsed.host_str() != Some("github.com")
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || !(parsed.path().starts_with(&expected_prefix)
                || parsed.path() == format!("/{owner}/{name}/archive/HEAD.zip"))
        {
            return Err(anyhow!(format_skill_error(
                "INVALID_REPO_REF",
                &[("owner", owner), ("name", name)],
                Some("checkRepoUrl"),
            )));
        }
        Ok(())
    }

    /// 下载仓库
    ///
    // Test-only transport injection is explicitly admitted only by update and
    // update checks; ordinary install/discovery and marketplace keep the
    // production global HTTP-client entry point.
    pub(super) fn update_download_client(&self) -> Option<&reqwest::Client> {
        #[cfg(test)]
        {
            self.update_test_client.as_ref()
        }
        #[cfg(not(test))]
        {
            None
        }
    }

    /// 这里是仓库坐标进入 URL 的**唯一收敛点**——`fetch_repo_skills`、`install`、
    /// `check_updates`、`update_skill` 四条路径都经过它，而 `skill_repos` / `skills`
    /// 两张表都会被同步导入的远端快照整表覆盖，入库校验管不住它们。所以主防线放这里。
    pub(super) async fn download_repo(
        &self,
        repo: &SkillRepo,
        client: Option<&reqwest::Client>,
    ) -> Result<(tempfile::TempDir, String)> {
        Self::validate_repo_ref(&repo.owner, &repo.name, &repo.branch)?;

        // 守卫全程持有，成功后连同目录一起交给调用方（见 `extract_local_zip` 的说明）。
        // 原来这里立刻 keep()，任何一步失败——下载超时、ARCHIVE_TOO_LARGE、解压出错
        // ——都会把半个解压目录永久留在磁盘上，反复触发即可持续填盘。
        let temp_root = crate::config::get_user_temp_dir();
        fs::create_dir_all(&temp_root)?;
        // Allocate our own scratch directory on the physical temp root. macOS
        // may spell it through /var; guarded copies must not receive that link
        // spelling. User-selected Skill paths still undergo lexical link checks.
        let temp_root = temp_root.canonicalize()?;
        let temp_dir = tempfile::tempdir_in(&temp_root)?;
        let temp_path = temp_dir.path().to_path_buf();

        // Exercise the real install/update flow without network access in unit tests.
        #[cfg(test)]
        if let Some(fixture) = &self.repo_fixture {
            Self::copy_dir_recursive(fixture, &temp_path)?;
            return Ok((temp_dir, repo.branch.clone()));
        }

        let mut last_error = None;
        for (branch, url) in Self::repo_archive_candidates(&repo.owner, &repo.name, &repo.branch) {
            Self::assert_github_archive_url(&url, &repo.owner, &repo.name)?;

            match self.download_and_extract(&url, &temp_path, client).await {
                Ok(_) => return Ok((temp_dir, branch.to_string())),
                Err(e) => {
                    // 每个分支各自重算预算，所以失败后必须把上一轮的残留清掉——
                    // 否则 N 个候选分支等于 N 倍的落盘量堆在同一个目录里。
                    let _ = Self::remove_skill_tree(&temp_path);
                    let _ = fs::create_dir_all(&temp_path);
                    last_error = Some(e);
                    continue;
                }
            }
        }

        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("所有分支下载失败")))
    }

    /// 下载并解压 ZIP
    async fn download_and_extract(
        &self,
        url: &str,
        dest: &Path,
        client: Option<&reqwest::Client>,
    ) -> Result<()> {
        let parsed = url::Url::parse(url).map_err(|e| anyhow!("Invalid archive URL: {e}"))?;
        let body = match client {
            Some(client) => {
                Self::download_bounded_bytes_with_client(client, parsed, Duration::from_secs(60))
                    .await?
            }
            None => Self::download_bounded_bytes(parsed, Duration::from_secs(60)).await?,
        };
        let cursor = std::io::Cursor::new(body);
        let archive = zip::ZipArchive::new(cursor)?;
        Self::extract_repo_archive(archive, dest)
    }

    /// 按实际上传字节卡住压缩体大小，不信 Content-Length。
    /// 复用 preview_fetch 的 HTTPS:443、DNS 校验（含显式 socks5://）与单跳白名单重定向。
    pub(super) async fn download_bounded_bytes(
        url: url::Url,
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        let (status, body) =
            preview_fetch::fetch_archive(url, MAX_ARCHIVE_DOWNLOAD_BYTES as usize, timeout)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
        if !status.is_success() {
            let status_code = status.as_u16().to_string();
            return Err(anyhow::anyhow!(format_skill_error(
                "DOWNLOAD_FAILED",
                &[("status", &status_code)],
                match status_code.as_str() {
                    "403" => Some("http403"),
                    "404" => Some("http404"),
                    "429" => Some("http429"),
                    _ => Some("checkNetwork"),
                },
            )));
        }
        Ok(body)
    }

    async fn download_bounded_bytes_with_client(
        client: &reqwest::Client,
        url: url::Url,
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        let response = client.get(url).timeout(timeout).send().await?;
        if !response.status().is_success() {
            let status = response.status().as_u16().to_string();
            return Err(anyhow::anyhow!(format_skill_error(
                "DOWNLOAD_FAILED",
                &[("status", &status)],
                match status.as_str() {
                    "403" => Some("http403"),
                    "404" => Some("http404"),
                    "429" => Some("http429"),
                    _ => Some("checkNetwork"),
                },
            )));
        }

        let mut response = response;
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len().saturating_add(chunk.len()) as u64 > MAX_ARCHIVE_DOWNLOAD_BYTES {
                let limit_mb = (MAX_ARCHIVE_DOWNLOAD_BYTES / 1024 / 1024).to_string();
                return Err(anyhow::anyhow!(format_skill_error(
                    "ARCHIVE_TOO_LARGE",
                    &[("limit_mb", &limit_mb)],
                    Some("checkZipContent"),
                )));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}
