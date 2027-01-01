# fix(skills): harden marketplace transport, zip install, pack symlinks, and IPv6 loopback (#489)

## Context

Issue #489 reports 5 verified security and consistency vulnerabilities in Skill marketplace search, SkillHub download/ZIP install, Pack import symlink isolation, explicit SOCKS5 proxy DNS / IPv6 loopback detection, and `.curated` dot-directory parity.

Important overlap guard: open PR #531 modifies `src-tauri/src/services/skill.rs` around lines 25, 78, 1643, 2258-2343, and 6955. Keep edits in `services/skill.rs` scoped strictly to the SkillHub/ZIP/directory-name/dot-dir areas (around lines 3135-4396 and corresponding tests) so there is zero hunk conflict with PR #531.

## Requirements

1. **Unified hardened Skill marketplace HTTP transport** (`preview_fetch.rs`, `marketplace.rs`, `skill.rs`):
   - Share HTTPS-only + public-DNS pinning (`PreviewDnsResolver`) + bounded streaming read client builder.
   - `search_skills_sh` and `search_skillhub`: disable arbitrary redirects, enforce 2 MiB max response body before JSON parsing.
   - `install_skillhub` / `SkillService::download_bounded_bytes`: reject HTTP downgrade and private/loopback redirects; allow only the documented single HTTPS:443 hop from `api.skillhub.cn/api/v1/download` to SkillHub COS host(s) with DNS re-validation.
   - Mount `PreviewDnsResolver` (or enforce `socks5h://` / fail-closed DNS check) on explicit proxy branch in `preview_fetch.rs` so `socks5://` cannot bypass `approve_addresses()`.
2. **Cross-platform directory validation & ZIP install safety** (`skill.rs`):
   - Harden `sanitize_install_name` and `require_valid_directory` to reject trailing `.` and spaces, `:`, control chars, and Windows reserved device names (including with extensions like `NUL.txt`, `CON`, `PRN`, `AUX`, `COM1`-`COM9`, `LPT1`-`LPT9`, case-insensitive). Normalize case-insensitive duplicate checks.
   - Before deleting/replacing `dest` in `install_from_zip_with_provenance`, check if an unmanaged directory already exists on disk (`dest.exists()`) and fail closed without calling `remove_skill_tree`.
   - Derive unique provenance DB IDs for multi-skill ZIP entries (e.g. `skillhub:{slug}:{install_name}`) and update the occupied set inside the install loop so entries never overwrite each other via `INSERT OR REPLACE`.
   - Pass `fallback_name = Some(slug)` when a root Skill omits `name:`.
3. **Pack import symlink isolation & disable cleanup** (`pack_import.rs`):
   - `project_imported_skill`: only reuse an existing symlink when `!target.requires_copy()` AND the link resolves to the exact current SSOT directory. For `requires_copy()` targets, never retain a symlink (replace/fail safely with an independent copy).
   - `remove_pre_import_copy`: when `dest` is a managed symlink pointing to the current `root.join(directory)`, remove only the symlink safely (without following it and without deleting SSOT contents) so disabled targets never retain a live link.
4. **IPv6 loopback proxy detection** (`src-tauri/src/proxy/http_client.rs`):
   - Match `parsed.host()` (`Host::Ipv4`, `Host::Ipv6`, `Host::Domain("localhost")`) instead of calling `parse::<IpAddr>()` on bracketed `host_str()` so `http://[::1]:15721` and `[::1]:15721` return `true`.
5. **Dot-directory parity** (`preview_repository.rs`, `skill.rs`):
   - Align `find_skill_dir_by_name` / `scan_skills_recursive` with the controlled dot-directory allowlist used by `preview_repository.rs` (e.g. `.curated`, `.claude`, `.agents`, etc. — check exact list in `preview_repository.rs`).

## Acceptance Criteria

- [ ] Unit tests prove `search_*` and `install_skillhub` reject HTTP downgrade, private/loopback redirects, and oversized bodies.
- [ ] `sanitize_install_name` / `require_valid_directory` reject `"existing-skill."`, `"CON"`, `"NUL.txt"`, `"foo:ads"`, trailing spaces, and control chars; ZIP install preserves unmanaged directories and installs multi-skill ZIPs with distinct DB IDs and `slug` fallback.
- [ ] Pack import never leaves symlinks on `requires_copy()` targets and cleanly removes managed symlinks when disabling a target (DB and disk match).
- [ ] `proxy_points_to_loopback("http://[::1]:15721")` and `"[::1]:15721"` return `true`; explicit `socks5://` cannot bypass public DNS validation.
- [ ] Controlled dot-directory skills (e.g. `.curated`) work in both preview and install.
- [ ] `rust:fmt:check`, `rust:clippy`, affected `rust:test` suites, `supported-platform:check`, and `check:contracts` pass.
- [ ] Zero concrete workstation paths anywhere in modified or task files.
