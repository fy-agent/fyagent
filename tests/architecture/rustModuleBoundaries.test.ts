import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  maskRustCommentsAndStrings,
  stripRustTestItems,
} from "./support/rustSource";

const repositoryRoot = path.resolve(process.cwd());

function read(relativePath: string): string {
  return fs.readFileSync(path.join(repositoryRoot, relativePath), "utf8");
}

function expectBlock(source: string, expected: string) {
  const compact = (value: string) => value.trim().replace(/\s+/gu, " ");
  expect(compact(source)).toContain(compact(expected));
}

describe("Rust modular architecture boundaries", () => {
  it("keeps backup and undo below ordinary configuration writers and bounds bypass owners", () => {
    const config = read("src-tauri/src/config.rs");
    expect(config).toMatch(
      /pub fn atomic_write\([^}]+recovery::write\(path, Some\(data\), false\)/su,
    );
    expect(config).toMatch(
      /pub\(crate\) fn atomic_write_private\([^}]+recovery::write\(path, Some\(data\), true\)/su,
    );
    expect(config).toMatch(
      /pub fn delete_file\([^}]+recovery::write\(path, None, false\)/su,
    );
    expect(config).toContain("atomic_write(path, &contents)?");
    expect(config).toContain("atomic_write(path, data.as_bytes())");
    expect(config).not.toMatch(/pub(?:\(crate\))? fn atomic_write_unbacked/u);
    const root = path.join(repositoryRoot, "src-tauri/src");
    const sources = fs
      .readdirSync(root, { recursive: true, encoding: "utf8" })
      .filter((entry) => entry.endsWith(".rs"))
      .map(
        (entry) =>
          [
            entry.split(path.sep).join("/"),
            fs.readFileSync(path.join(root, entry), "utf8"),
          ] as const,
      );
    // Count references, including imports and declarations, so aliases and
    // extra writers in an already reviewed module also require review.
    function references(pattern: RegExp) {
      return Object.fromEntries(
        sources.flatMap(([file, source]) => {
          const matches = source.match(pattern);
          return matches ? [[file, matches.length]] : [];
        }),
      );
    }
    expect(references(/\batomic_write_unbacked\b/gu)).toEqual({
      "config.rs": 4,
    });
    expect(references(/\brestore_file_preimage\b/gu)).toEqual({
      "codex_config/storage.rs": 2,
      "config.rs": 1,
      "services/provider/mod.rs": 1,
    });
    expect(references(/\bwrite_backup_file\b/gu)).toEqual({
      "codex_history_migration.rs": 1,
      "config.rs": 2,
      "database/backup.rs": 1,
      "hermes_config.rs": 1,
      "openclaw_config.rs": 1,
      "services/managed_auth/codex_handoff.rs": 1,
    });
    expect(references(/\bwrite_vault_file\b/gu)).toEqual({
      "config.rs": 3, // definition and two rejection checks
      "services/secret/local_vault/storage.rs": 1,
    });
    expect(references(/\bcreate_private_file\b/gu)).toEqual({
      "config.rs": 1,
      "services/provider/headers/store.rs": 1,
    });
    expect(references(/\brestore_file_preimage_if_owned\b/gu)).toEqual({
      "config.rs": 1, // re-export
      "config/recovery.rs": 1, // definition
      "config/recovery/tests.rs": 2, // two regression cases
      "omp_config/mod.rs": 3,
      "services/change_snapshot/undo.rs": 1,
      "services/managed_auth/codex_handoff_target.rs": 1,
      "services/managed_auth/consumers/codex/project.rs": 1,
      "services/mcp_live_changes.rs": 1,
      "services/provider/mod.rs": 1,
      "services/proxy/legacy_recovery.rs": 1,
      "services/proxy/managed_recovery.rs": 1,
      "services/proxy/opencode.rs": 1,
      "services/workbuddy/config.rs": 1,
      "services/workbuddy/subscription.rs": 1,
      "settings.rs": 1,
    });
    const codexSwap = read(
      "src-tauri/src/services/managed_auth/consumers/codex/swap.rs",
    );
    expect(codexSwap).toContain("try_replace_rotating_auth(");
    expect(codexSwap).not.toMatch(/restore_file_preimage|write_backup_file/u);
    const handoff = read(
      "src-tauri/src/services/managed_auth/codex_handoff.rs",
    );
    expect(handoff.match(/write_backup_file\(/gu)).toHaveLength(1);
    expect(handoff).toContain("write_backup_file(&path, &encoded)");
    expect(handoff).toContain("serde_json::to_vec(&intent)");
    const rotatingWriters = sources
      .filter(([, source]) => /\btry_replace_rotating_auth\s*\(/u.test(source))
      .map(([file]) => file)
      .sort();
    expect(rotatingWriters).toEqual([
      "config/recovery/rotating_auth.rs",
      "services/managed_auth/consumers/codex/swap.rs",
      "services/managed_auth/consumers/opencode.rs",
    ]);
    const omp = read("src-tauri/src/omp_config/mod.rs");
    expect(omp).toContain("atomic_write_private(path, bytes)");
    expect(omp).not.toMatch(
      /\b(?:atomic_write_unbacked|restore_file_preimage|write_backup_file)\b/u,
    );
    // The managed writer rotates the backups. Both sidecars must pass
    // preflight before the first of the two private writes.
    expectBlock(
      omp,
      `
      receipt.stage = Stage::Backup;
      for (changed, path) in [
          (prepared.models_changed, &prepared.models_before.path),
          (prepared.config_changed, &prepared.config_before.path),
      ] {
          if changed {
              crate::config::read_user_file(&crate::config::rolling_backup_path(path))?;
          }
      }

      receipt.stage = Stage::Write;
    `,
    );
    expect(omp).toMatch(
      /restore_file_preimage_if_owned\(\s*&prepared\.models_before\.path,\s*prepared\.models_before\.preimage\(\),\s*Some\(&expected_models_hash\)/u,
    );
    expect(
      read("src-tauri/src/services/managed_auth/consumers/codex/project.rs"),
    ).not.toMatch(/ProviderService|switch_with_lock|write_text_file/u);
  });

  it("creates only an absent private header ledger under the checked store lease", () => {
    const config = read("src-tauri/src/config.rs");
    expectBlock(
      config,
      `
      pub(crate) fn create_private_file(path: &Path, data: &[u8]) -> Result<(), AppError> {
          validate_user_file_path(path)?;
          let parent = Parent::open(path.parent().ok_or_else(invalid_path)?, true)?;
          let staged = stage_at(path, data, true, parent, None, None)?;
          staged.publish().inspect_err(|_| staged.cleanup())
      }
    `,
    );
    expectBlock(
      config,
      `
      self.verify()?;
      if self.original.is_none() {
          return publish_new(&self.tmp, &self.path, &self.parent);
      }
      rename_staged(&self.tmp, &self.path, &self.parent)
    `,
    );
    const headers = read("src-tauri/src/services/provider/headers/store.rs");
    expect(headers.match(/\binitialize_ledger\b/gu)).toHaveLength(3); // Owner, regression test, open_inner.
    expectBlock(
      headers,
      `
      pub(super) fn root() -> PathBuf {
          config::get_app_config_dir().join("credentials-headers")
      }

      fn check(path: &Path) -> Result<(), HeaderError> {
          for file in [
              "headers.sqlite3",
              "headers.sqlite3-wal",
              "headers.sqlite3-shm",
              "headers.sqlite3-journal",
          ] {
              check_private_file(&path.join(file)).map_err(|_| HeaderCode::Storage)?;
          }
          Ok(())
      }

      fn initialize_ledger(path: &Path) -> Result<(), HeaderError> {
          config::create_private_file(path, &[]).map_err(|_| HeaderCode::Storage.into())
      }
    `,
    );
    expectBlock(
      headers,
      `
      fn open_inner(mode: OpenMode) -> Result<Option<Self>, HeaderError> {
          let create = matches!(mode, OpenMode::Create);
          let write = create || matches!(mode, OpenMode::ExistingWrite);
          let observe = matches!(mode, OpenMode::Observe);
          let dir = config::resolved_parent(&root()).map_err(|_| HeaderCode::Storage)?;
          let path = dir.join("headers.sqlite3");
          config::validate_user_file_path(&path).map_err(|_| HeaderCode::Storage)?;
          if observe {
              for name in [
                  "headers.sqlite3-wal",
                  "headers.sqlite3-shm",
                  "headers.sqlite3-journal",
              ] {
                  if dir
                      .join(name)
                      .try_exists()
                      .map_err(|_| HeaderCode::Storage)?
                  {
                      return Err(HeaderCode::Unknown.into());
                  }
              }
          }
          if !create && !path.try_exists().map_err(|_| HeaderCode::Storage)? {
              return Ok(None);
          }
          let lease = if observe {
              let lease = PrivateLease::existing_lease(&dir).map_err(|_| HeaderCode::Storage)?;
              lease
                  .require_rollback_format(&path)
                  .map_err(|_| HeaderCode::Storage)?;
              lease
          } else {
              private_lease(&dir).map_err(|_| HeaderCode::Storage)?
          };
          check(&dir)?;
          if create && !path.try_exists().map_err(|_| HeaderCode::Storage)? {
              initialize_ledger(&path)?;
          }
          check(&dir)?;
          let ledger = Ledger::open(&path, write)?;
          check(&dir)?;
          Ok(Some(Self {
              ledger,
              _lease: lease,
          }))
      }
    `,
    );
  });

  it("keeps vault writes private, leased, path-checked and byte-verified", () => {
    const config = read("src-tauri/src/config.rs");
    expectBlock(
      config,
      `
      pub(crate) fn write_backup_file(path: &Path, data: &[u8]) -> Result<(), AppError> {
          atomic_write_unbacked(path, data, true)
      }
    `,
    );
    expectBlock(
      config,
      `
      fn atomic_write_unbacked(path: &Path, data: &[u8], private: bool) -> Result<(), AppError> {
          let staged = stage_write(path, data, private.then_some(0o600), true)?;
          staged.publish().inspect_err(|_| staged.cleanup())
      }
    `,
    );
    expectBlock(
      config,
      `
      let staged = stage_write(path, data, Some(0o600), true)?;
      let publish = || {
          check_private(&staged.tmp)?;
          check_private(path)?;
          #[cfg(target_os = "windows")]
          if staged.original.is_some() {
      `,
    );
    expectBlock(
      config,
      `
          staged.verify()?;
          let target = staged
              .parent
              .resolved
              .join(path.file_name().ok_or_else(invalid_path)?);
          fs::rename(&staged.tmp, target).map_err(|e| AppError::io(path, e))?;
          return staged.sync_directory();
        }
        staged.publish()
      };
      publish().inspect_err(|_| staged.cleanup())
      `,
    );
    const vault = read("src-tauri/src/services/secret/local_vault/storage.rs");
    expect(vault).toContain("let lease = private_lease(path)");
    expect(vault).toContain("let parent = config::Parent::open(path, false)");
    expectBlock(
      vault,
      `
      fn as_store_user<T>(operation: impl FnOnce() -> Result<T, VaultError>) -> Result<T, VaultError> {
          crate::services::change_snapshot::as_user(|| Ok(operation()))
              .map_err(|_| VaultError::Storage)?
      }
      `,
    );
    expectBlock(
      vault,
      `
      pub(in crate::services::secret) fn open(path: &Path) -> Result<Self, VaultError> {
          as_store_user(|| {
              #[cfg(test)]
              crate::services::change_snapshot::assert_user_scope();
              config::validate_user_file_path(&path.join(DATA)).map_err(|_| VaultError::Storage)?;
      `,
    );
    expectBlock(
      vault,
      `
      fn checked(&self, name: &str) -> Result<PathBuf, VaultError> {
          #[cfg(test)]
          crate::services::change_snapshot::assert_user_scope();
          self.parent
              .verify(&self.path)
              .map_err(|_| VaultError::Storage)?;
          let path = self.path.join(name);
          check_private_file(&path).map_err(|_| VaultError::Storage)?;
          Ok(path)
      }
      pub(in crate::services::secret) fn read(
          &self,
          name: &str,
      ) -> Result<Option<Vec<u8>>, VaultError> {
          as_store_user(|| self.read_owned(name))
      }
      fn read_owned(&self, name: &str) -> Result<Option<Vec<u8>>, VaultError> {
          let path = self.checked(name)?;
          let data = config::read_user_file_limited(&path, LIMIT).map_err(|_| VaultError::Storage)?;
          self.checked(name)?;
          Ok(data)
      }
      pub(in crate::services::secret) fn set(
          &self,
          name: &str,
          bytes: &[u8],
      ) -> Result<(), VaultError> {
          as_store_user(|| {
              if bytes.len() as u64 > LIMIT {
                  return Err(VaultError::Storage);
              }
              let path = self.checked(name)?;
              // Atomic, 0600 from creation, fsync, no rolling backup or undo sidecar.
              config::write_vault_file(&path, bytes, check_private_file)
                  .map_err(|_| VaultError::Storage)?;
              if self.read_owned(name)?.as_deref() != Some(bytes) {
                  return Err(VaultError::Integrity);
              }
              Ok(())
          })
      }
      `,
    );
    expectBlock(
      vault,
      `
      pub(in crate::services::secret) fn remove(
          &self,
          name: &str,
          expected: &[u8],
      ) -> Result<(), VaultError> {
          as_store_user(|| {
              let path = self.checked(name)?;
      `,
    );
    expectBlock(
      vault,
      `
      fn epoch(&self) -> Result<u64, VaultError> {
          as_store_user(|| {
              #[cfg(test)]
              crate::services::change_snapshot::assert_user_scope();
      `,
    );
  });

  it("retires cloud commands and workers while keeping SQLite listener isolation", () => {
    const database = read("src-tauri/src/database/mod.rs");
    expect(database).toMatch(
      /#\[cfg\(test\)\]\s+pub\(crate\) fn set_change_listener/u,
    );
    const backup = read("src-tauri/src/database/backup.rs");
    expect(backup).not.toMatch(
      /export_sql_string_for_sync|import_sql_string_for_sync|SYNC_SKIP_TABLES|SYNC_PRESERVE_TABLES/u,
    );
    expect(backup).toContain("pub fn export_sql_string(");
    expect(backup).toContain("pub fn import_sql_string(");
    expect(database).not.toMatch(/services::(?:s3|webdav)_auto_sync/u);
    expect(read("src-tauri/src/lib.rs")).not.toMatch(
      /(?:webdav|s3)_(?:sync|auto_sync|test_connection)/u,
    );
    expect(read("src-tauri/src/lib.rs")).not.toContain(
      "db.set_change_listener",
    );
    expect(read("src-tauri/src/commands/mod.rs")).not.toMatch(
      /(?:s3|webdav)_sync/u,
    );
    expect(read("src-tauri/src/services/mod.rs")).not.toMatch(
      /mod (?:auto_sync|s3|s3_auto_sync|s3_sync|webdav|webdav_auto_sync|webdav_sync|sync_protocol);/u,
    );
    expect(
      read("src-tauri/permissions/legacy-application-commands.toml"),
    ).not.toMatch(/"(?:s3|webdav)_(?:sync|test_connection)/u);
    for (const file of [
      "auto_sync",
      "s3",
      "s3_auto_sync",
      "s3_sync",
      "webdav",
      "webdav_auto_sync",
      "webdav_sync",
      "sync_protocol",
    ]) {
      expect(
        fs.existsSync(
          path.join(repositoryRoot, `src-tauri/src/services/${file}.rs`),
        ),
      ).toBe(false);
    }
  });

  it("requires mature version parsing and one private MCP document owner", () => {
    const versions = read("src-tauri/src/services/tooling/versions.rs");
    expect(versions).toContain("semver::Version::parse");
    expect(versions).toContain("cmp_precedence");
    expect(versions).not.toMatch(/fn parse_semver/u);
    expect(read("src-tauri/src/mcp/mod.rs")).toMatch(/^mod json_document;$/mu);
    for (const name of ["workbuddy", "qoderwork", "traework"]) {
      const source = stripRustTestItems(read(`src-tauri/src/mcp/${name}.rs`));
      expect(source).toContain("super::json_document::");
      expect(source).toContain("write_servers(");
      expect(source).not.toMatch(
        /serde_json::(?:from_str|to_string_pretty)|atomic_write\(|object\.remove\(/u,
      );
    }
  });

  it("keeps service implementation modules crate-scoped", () => {
    const services = read("src-tauri/src/services/mod.rs");
    const declarations = [
      ...services.matchAll(/^pub(?:\(crate\))? mod ([a-z0-9_]+);$/gmu),
    ];

    expect(declarations.length).toBeGreaterThan(30);
    expect(
      declarations
        .filter((match) => !match[0].startsWith("pub(crate) mod "))
        .map((match) => match[0]),
    ).toEqual([]);
  });

  it("registers backend session usage with the dashboard main-window permission", () => {
    const command = "get_session_usage_summary";
    const host = read("src-tauri/src/lib.rs");
    const permissions = read(
      "src-tauri/permissions/usage-quota-dashboard.toml",
    );
    const capability = read("src-tauri/capabilities/default.json");
    expect(host.match(new RegExp(`commands::${command},`, "gu"))).toHaveLength(
      1,
    );
    expect(permissions).toContain(`"${command}"`);
    expect(capability).toContain('"allow-usage-quota-dashboard"');
    expect(
      read("src/shared/platform/tauri/feature-ports/usageQuota.ts"),
    ).toContain(`"${command}"`);
    expect(read("src-tauri/src/commands/usage.rs")).toContain(
      `pub async fn ${command}(`,
    );
    expect(read("src-tauri/src/commands/mod.rs")).toContain(
      "pub use usage::*;",
    );
    expect(
      read("src/shared/platform/tauri/feature-ports/sessionMigration.ts"),
    ).not.toContain(command);
  });

  it("keeps catch-all commands retired and system commands explicitly owned", () => {
    const commandModules = read("src-tauri/src/commands/mod.rs");
    const systemCommands = read("src-tauri/src/commands/system.rs");
    const toolingCommands = read("src-tauri/src/commands/tooling.rs");

    expect(commandModules).not.toMatch(/\bmod misc;/u);
    expect(commandModules).toContain("mod system;");
    expect(commandModules).toContain("mod tooling;");

    for (const command of [
      "open_external",
      "copy_text_to_clipboard",
      "is_portable_mode",
      "get_init_error",
      "get_migration_result",
      "get_skills_migration_result",
      "set_window_theme",
    ]) {
      expect(systemCommands).toMatch(
        new RegExp(`pub async fn ${command}\\b`, "u"),
      );
      expect(toolingCommands).not.toMatch(
        new RegExp(`pub async fn ${command}\\b`, "u"),
      );
    }
  });

  it("keeps Tooling transport limited to the reviewed Tauri command surface", () => {
    const toolingCommands = read("src-tauri/src/commands/tooling.rs");
    const toolingService = read("src-tauri/src/services/tooling.rs");
    const toolingLifecycle = read(
      "src-tauri/src/services/tooling/lifecycle.rs",
    );
    const toolingDiscovery = read(
      "src-tauri/src/services/tooling/discovery.rs",
    );
    const toolingTerminal = read("src-tauri/src/services/tooling/terminal.rs");
    const toolingVersions = read("src-tauri/src/services/tooling/versions.rs");
    const services = read("src-tauri/src/services/mod.rs");
    const commandNames = [
      ...toolingCommands.matchAll(
        /#\[tauri::command\]\s+pub async fn ([a-z0-9_]+)\b/gmu,
      ),
    ].map((match) => match[1]);

    expect(commandNames).toEqual([
      "get_tool_versions",
      "run_tool_lifecycle_action",
      "probe_tool_installations",
      "open_provider_terminal",
    ]);
    expect(services).toContain("pub(crate) mod tooling;");
    for (const implementationMarker of [
      "ELEVATED_WINDOWS_CLI_BOUNDARY_MESSAGE",
    ]) {
      expect(toolingCommands).not.toContain(implementationMarker);
      expect(toolingService).toContain(implementationMarker);
    }
    for (const implementationMarker of [
      "build_tool_lifecycle_command",
      "enum ToolLifecycleAction",
    ]) {
      expect(toolingCommands).not.toContain(implementationMarker);
      expect(toolingLifecycle).toContain(implementationMarker);
    }
    expect(toolingService).not.toMatch(/\bfn build_tool_lifecycle_command\b/u);
    expect(toolingService).not.toMatch(/\benum ToolLifecycleAction\b/u);
    const grokRules = read("src-tauri/user-helper/src/grok.rs");
    expect(grokRules).toContain("fn powershell_encoded_command");
    expect(grokRules).toContain("GROK_NATIVE_WINDOWS_INSTALL_SCRIPT");
    expect(toolingLifecycle).toContain("fn grok_install_windows_command");
    for (const movedGrokRule of [
      "fn powershell_encoded_command",
      "GROK_INSTALL_WINDOWS_SCRIPT",
      "GROK_NATIVE_WINDOWS_INSTALL_SCRIPT",
    ]) {
      expect(toolingCommands).not.toContain(movedGrokRule);
      expect(toolingLifecycle).not.toContain(movedGrokRule);
      expect(toolingService).not.toContain(movedGrokRule);
    }
    expect(toolingService).toContain("mod grok_npm;");
    expect(toolingService).toMatch(
      /#\[cfg\(target_os = "macos"\)\]\s+use lifecycle::GROK_INSTALL_UNIX;/u,
    );
    for (const implementationMarker of [
      "fetch_npm_latest_for_tool",
      "pick_latest_version",
    ]) {
      expect(toolingCommands).not.toContain(implementationMarker);
      expect(toolingVersions).toContain(implementationMarker);
    }
    expect(toolingService).not.toMatch(/\bfn fetch_npm_latest_for_tool\b/u);
    expect(toolingService).not.toMatch(/\bfn pick_latest_version\b/u);
    for (const implementationMarker of [
      "struct ToolInstallationReport",
      "run_detected_tool_command_with_timeout",
    ]) {
      expect(toolingCommands).not.toContain(implementationMarker);
      expect(toolingDiscovery).toContain(implementationMarker);
    }
    expect(toolingService).not.toMatch(/\bstruct ToolInstallationReport\b/u);
    expect(toolingService).not.toMatch(
      /\bfn run_detected_tool_command_with_timeout\b/u,
    );
    for (const implementationMarker of [
      "extract_env_vars_from_config",
      "launch_terminal_running",
    ]) {
      expect(toolingCommands).not.toContain(implementationMarker);
      expect(toolingTerminal).toContain(implementationMarker);
    }
    expect(toolingService).not.toMatch(/\bfn extract_env_vars_from_config\b/u);
    expect(toolingService).not.toMatch(/\bfn launch_terminal_running\b/u);
    expect(toolingService).toContain("mod discovery;");
    expect(toolingService).toContain("mod lifecycle;");
    expect(toolingService).toContain("mod terminal;");
    expect(toolingService).toContain("mod versions;");
    expect(toolingService).not.toMatch(
      /pub(?:\(crate\))? mod (?:discovery|lifecycle|terminal|versions);/u,
    );
  });

  it("keeps extracted backend subdomains private behind their owning facades", () => {
    const provider = read("src-tauri/src/services/provider/mod.rs");
    const skill = read("src-tauri/src/services/skill.rs");
    const proxy = read("src-tauri/src/services/proxy.rs");
    const codex = read("src-tauri/src/codex_config.rs");
    const codexCatalog = read("src-tauri/src/codex_config/catalog.rs");

    expect(provider).toContain("mod common_config;");
    expect(provider).toContain("mod universal;");
    expect(skill).toContain("mod assignment;");
    expect(skill).toContain("mod discovery;");
    expect(skill).toContain("mod marketplace;");
    expect(skill).toContain("mod migration;");
    expect(skill).toContain("mod repository;");
    expect(proxy).toContain("mod takeover;");
    expect(codex).toContain("mod auth;");
    expect(codex).toContain("mod catalog;");
    expect(codex).toContain("mod features;");
    expect(codex).toContain("mod storage;");
    expect(codexCatalog).toContain("CODEX_MODEL_CATALOG_TEMPLATE_CACHE");
    expect(codexCatalog).toContain("fn codex_model_catalog_from_settings");
    expect(codexCatalog).toContain(
      "fn prepare_codex_config_text_with_model_catalog",
    );
    expect(codex).not.toMatch(/\bfn codex_model_catalog_from_settings\b/u);
    expect(codex).not.toMatch(
      /\bfn prepare_codex_config_text_with_model_catalog\b/u,
    );

    for (const source of [provider, skill, proxy, codex]) {
      expect(source).not.toMatch(
        /pub(?:\(crate\))? mod (?:common_config|universal|assignment|discovery|marketplace|migration|repository|takeover|auth|catalog|features|storage);/u,
      );
    }
  });

  it("keeps agent_install split across focused private submodules and three command facades", () => {
    const commandsMod = maskRustCommentsAndStrings(
      stripRustTestItems(read("src-tauri/src/commands/mod.rs")),
    );
    const agentInstallMod = maskRustCommentsAndStrings(
      stripRustTestItems(read("src-tauri/src/agent_install/mod.rs")),
    );

    expect(
      fs.existsSync(
        path.join(repositoryRoot, "src-tauri/src/agent_install.rs"),
      ),
    ).toBe(false);

    for (const facade of [
      "agent_auth",
      "agent_catalog",
      "agent_install_readiness",
    ]) {
      expect(commandsMod).toMatch(
        new RegExp(
          `(?<!\\bpub(?:\\s*\\([^)]*\\))?\\s+)\\bmod\\s+${facade}\\s*;`,
          "u",
        ),
      );
      expect(commandsMod).toMatch(
        new RegExp(`\\bpub\\s+use\\s+${facade}\\s*::\\s*\\*\\s*;`, "u"),
      );
      expect(
        fs.existsSync(
          path.join(repositoryRoot, `src-tauri/src/commands/${facade}.rs`),
        ),
      ).toBe(true);
    }

    for (const submod of [
      "auth_actions",
      "auth_sessions",
      "inventory",
      "jobs",
      "lifecycle_policy",
      "preflight",
      "sources",
      "types",
    ]) {
      expect(agentInstallMod).toMatch(
        new RegExp(`\\bmod\\s+${submod}\\s*;`, "u"),
      );
      expect(agentInstallMod).not.toMatch(
        new RegExp(`\\bpub(?:\\s*\\([^)]*\\))?\\s+mod\\s+${submod}\\b`, "u"),
      );
    }
  });
});
