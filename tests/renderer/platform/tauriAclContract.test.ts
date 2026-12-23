import { readFileSync, readdirSync } from "node:fs";
import { extname, join } from "node:path";

import ts from "typescript";
import { describe, expect, it } from "vitest";
import {
  auditTauriHandlerPermissionClosure,
  loadRepositoryTauriAclInput,
  type TauriAclAudit,
} from "../../architecture/support/tauriAcl";

const root = process.cwd();

function listTypeScriptFiles(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true })
    .flatMap((entry) => {
      const entryPath = join(directory, entry.name);
      if (entry.isDirectory()) return listTypeScriptFiles(entryPath);
      return [".ts", ".tsx"].includes(extname(entry.name)) ? [entryPath] : [];
    })
    .sort();
}

function rendererInvokeCommands(): {
  commands: Set<string>;
  dynamicInvokes: string[];
} {
  const commands = new Set<string>();
  const dynamicInvokes: string[] = [];

  for (const path of listTypeScriptFiles(
    join(root, "src/shared/platform/tauri"),
  )) {
    const source = readFileSync(path, "utf8");
    const file = ts.createSourceFile(
      path,
      source,
      ts.ScriptTarget.Latest,
      true,
    );

    const visit = (node: ts.Node): void => {
      if (
        ts.isCallExpression(node) &&
        ts.isIdentifier(node.expression) &&
        node.expression.text === "invoke"
      ) {
        const command = node.arguments[0];
        if (command && ts.isStringLiteral(command)) {
          commands.add(command.text);
        } else {
          const position = file.getLineAndCharacterOfPosition(node.getStart());
          dynamicInvokes.push(
            `${path}:${position.line + 1}:${position.character + 1}`,
          );
        }
      }
      ts.forEachChild(node, visit);
    };
    visit(file);
  }
  return { commands, dynamicInvokes };
}

function loadAclAudit(): TauriAclAudit {
  const input = loadRepositoryTauriAclInput(root);
  expect(input.capabilityJson.windows).toEqual(["main"]);
  expect(input.capabilityJson.remote).toBeUndefined();
  const audit = auditTauriHandlerPermissionClosure(input);
  expect(audit.duplicatePermissionIdentifiers).toEqual([]);
  expect(audit.unresolvedCapabilityPermissions).toEqual([]);
  expect(audit.allowDenyConflicts).toEqual([]);
  expect(audit.duplicateHandlers).toEqual([]);
  expect(audit.overlappingActiveCommands).toEqual([]);
  return audit;
}

function registeredCommands(): Set<string> {
  return new Set(loadAclAudit().registeredHandlers);
}

function activeAclPermissions(): Map<string, Set<string>> {
  return loadAclAudit().activePermissionsById;
}

function activeAclCommands(): Set<string> {
  return loadAclAudit().activeAllowedCommands;
}

describe("Native ACL contract", () => {
  it("keeps every literal renderer invoke registered and allowed by the main capability", () => {
    const renderer = rendererInvokeCommands();
    const registered = registeredCommands();
    const allowed = activeAclCommands();

    expect(renderer.dynamicInvokes).toEqual([]);
    expect(renderer.commands.size).toBe(285);
    for (const retiredCommand of [
      "get_curated_skill_scenes",
      "preview_discoverable_skill",
      "search_skills_sh",
      "search_skillhub",
      "install_skillhub",
      "install_skill_unified",
      "discover_available_skills",
      "discover_available_skills_page",
      "get_global_proxy_config",
      "update_global_proxy_config",
      "get_proxy_access_key",
      "regenerate_proxy_access_key",
    ]) {
      expect(renderer.commands.has(retiredCommand)).toBe(false);
      expect(registered.has(retiredCommand)).toBe(false);
      expect(allowed.has(retiredCommand)).toBe(false);
    }
    for (const command of [
      "managed_auth_confirm_login",
      "get_providers",
      "add_provider_with_result",
      "update_provider_with_result",
      "switch_provider_with_result",
      "get_app_mode",
      "set_proxy_route",
      "get_proxy_stack",
      "set_proxy_stack_member",
      "adopt_codex_stack_catalog",
      "restart_codex_app_server_daemon",
      "update_tray_menu",
      "read_omp_config",
      "discover_omp_cli",
      "preview_omp_save",
      "apply_omp_save",
      "preview_batch_provider_setup",
      "apply_batch_provider_setup",
      "get_model_health_overview",
      "preview_clone_model_config",
      "apply_clone_model_config",
      "preview_api_key_rotation",
      "apply_api_key_rotation",
      "list_custom_gateway_templates",
      "save_custom_gateway_template",
      "delete_custom_gateway_template",
      "pick_workspace_pack_export_path",
      "pick_workspace_pack_file",
      "preview_workspace_pack_export",
      "export_workspace_pack",
      "inspect_workspace_pack",
      "apply_workspace_pack_import",
      "list_ssh_hosts",
      "test_ssh_target",
      "preview_ssh_config_push",
      "apply_ssh_config_push",
      "probe_saved_model",
      "read_workbench_project",
      "read_workbench_history_page",
      "read_state_diagnostics",
      "create_workbench_project",
      "select_workbench_project",
      "remove_workbench_index",
      "save_workbench_next_step",
      "read_workbench_outcome",
      "export_workbench_history",
      "get_workbench_source",
      "submit_workbench_task",
      "read_workbench_memory",
      "read_tool_catalog_drift",
      "read_tool_catalog",
      "probe_tool_catalog",
      "read_workbench_methods",
      "update_workbench_methods",
      "preview_workbench_method",
      "preview_method_export",
      "export_workbench_method",
      "import_workbench_method",
      "get_palette_receipt",
      "begin_palette_import",
      "preview_palette_import",
      "cancel_palette_import",
      "apply_palette_import",
      "preview_workbench_handoff",
      "prepare_workbench_handoff",
      "read_workbench_team",
      "preview_team_package",
      "accept_team_package",
      "revoke_workbench_team",
      "update_workbench_memory",
      "persona_read",
      "persona_save",
      "persona_preview",
      "persona_apply",
      "persona_cancel",
      "persona_undo",
      "preview_workbench_rules",
      "confirm_workbench_rules",
      "inspect_workbench_context",
      "read_workbench_review",
      "acknowledge_workbench_review",
      "get_workbench_result",
      "get_workbench_draft",
      "save_workbench_draft",
      "clear_workbench_draft",
      "observe_workbench_first_use",
      "read_workbench_first_use_sample",
      "record_workbench_metric",
      "get_selection_rewrite",
      "save_selection_rewrite",
      "prepare_selection_rewrite",
      "generate_selection_rewrite",
      "replace_selection_rewrite",
      "undo_selection_rewrite",
      "get_byok_backup",
      "set_byok_backup",
      "get_provider_header_summary",
      "retry_provider_headers",
      "get_credential_vault_status",
      "manage_credential_vault",
      "probe_codex_draft",
      "probe_remote_mcp_server",
    ]) {
      expect(renderer.commands.has(command)).toBe(true);
    }
    expect(renderer.commands.has("preview_claude_quick_setup")).toBe(true);
    expect(renderer.commands.has("apply_claude_quick_setup_preview")).toBe(
      true,
    );
    expect(renderer.commands.has("list_db_backups")).toBe(true);
    expect(renderer.commands.has("restore_db_backup_outcome")).toBe(true);
    expect(renderer.commands.has("check_db_recovery_readability")).toBe(true);
    expect(renderer.commands.has("run_tool_lifecycle_action")).toBe(false);
    expect(renderer.commands.has("projects_prepare_codex")).toBe(false);
    expect(renderer.commands.has("projects_bind_delivery_kit")).toBe(false);
    expect(renderer.commands.has("projects_dependency_snapshot")).toBe(false);
    expect(renderer.commands.has("list_delivery_kits")).toBe(false);
    expect(renderer.commands.has("get_project_verification")).toBe(false);
    expect(renderer.commands.has("bind_managed_proxy_provider")).toBe(true);
    expect(renderer.commands.has("bind_xai_managed_provider")).toBe(true);
    expect(renderer.commands.has("bind_opencode_managed_proxy")).toBe(true);
    expect(renderer.commands.has("set_proxy_takeover_for_app")).toBe(true);
    expect(renderer.commands.has("get_first_use_guide_state")).toBe(true);
    expect(renderer.commands.has("dismiss_first_use_guide")).toBe(true);
    expect(renderer.commands.has("get_agent_health")).toBe(false);
    expect(renderer.commands.has("set_window_theme")).toBe(true);
    expect(
      [...renderer.commands].filter((command) => !registered.has(command)),
    ).toEqual([]);
    expect(
      [...renderer.commands].filter((command) => !allowed.has(command)),
    ).toEqual([]);
    expect([...registered].filter((command) => !allowed.has(command))).toEqual(
      [],
    );
    expect([...allowed].filter((command) => !registered.has(command))).toEqual(
      [],
    );
  });

  it("registers Change Plan, Agent action, and Agent auth commands", () => {
    const registered = registeredCommands();
    const expected = [
      "restore_db_backup_outcome",
      "check_db_recovery_readability",
      "create_codex_provider_switch_plan",
      "create_codex_provider_upsert_plan",
      "create_workbuddy_save_plan",
      "apply_change_plan",
      "read_change_plan_receipts",
      "get_change_job",
      "list_recoverable_change_jobs",
      "get_agent_install_readiness",
      "get_agent_installation_inventory",
      "get_agent_install_preflight",
      "get_proxy_restore_preview",
      "codex_desktop_prepare_install",
      "start_agent_action",
      "cancel_agent_action",
      "get_agent_action_job",
      "get_agent_auth_observation",
      "start_agent_auth_session",
      "get_agent_auth_session",
      "get_active_agent_auth_session",
      "stop_waiting_for_agent_auth",
    ];
    expect(expected.filter((command) => !registered.has(command))).toEqual([]);

    const forbidden = [...registered].filter((command) =>
      /(?:agent_install_(?:start|get_job|cancel|probe|doctor|helper)|fake_change|change_plan_cancel)/u.test(
        command,
      ),
    );
    expect(forbidden).toEqual([]);
  });

  it("ratchets legacy ACL growth and keeps scoped permissions 100% renderer-used", () => {
    const renderer = rendererInvokeCommands();
    const permissions = activeAclPermissions();
    const legacy = permissions.get("allow-legacy-application-commands");
    expect(legacy).toBeDefined();
    // Ratchet: new features must declare a scoped permission file instead of expanding legacy.
    expect(legacy!.size).toBeLessThanOrEqual(335);

    expect(permissions.get("allow-usage-quota-dashboard")).toEqual(
      new Set([
        "get_usage_dashboard",
        "get_usage_day_breakdown",
        "get_session_usage_summary",
        "sync_session_usage",
        "list_usage_quota_channels",
        "get_usage_quota_channel",
      ]),
    );

    expect(permissions.get("allow-workbench-project")).toEqual(
      new Set([
        "read_workbench_project",
        "read_workbench_history_page",
        "create_workbench_project",
        "select_workbench_project",
        "remove_workbench_index",
        "save_workbench_next_step",
        "read_workbench_outcome",
        "export_workbench_history",
      ]),
    );
    expect(permissions.has("allow-skill-discovery-preview")).toBe(false);
    expect(permissions.get("allow-workbench-task")).toEqual(
      new Set([
        "get_workbench_source",
        "submit_workbench_task",
        "read_workbench_memory",
        "read_tool_catalog_drift",
        "read_tool_catalog",
        "probe_tool_catalog",
        "read_workbench_methods",
        "update_workbench_methods",
        "preview_workbench_method",
        "preview_method_export",
        "export_workbench_method",
        "import_workbench_method",
        "get_palette_receipt",
        "begin_palette_import",
        "preview_palette_import",
        "cancel_palette_import",
        "apply_palette_import",
        "preview_workbench_handoff",
        "prepare_workbench_handoff",
        "read_workbench_team",
        "preview_team_package",
        "accept_team_package",
        "revoke_workbench_team",
        "update_workbench_memory",
        "persona_read",
        "persona_save",
        "persona_preview",
        "persona_apply",
        "persona_cancel",
        "persona_undo",
        "preview_workbench_rules",
        "confirm_workbench_rules",
        "inspect_workbench_context",
        "read_workbench_review",
        "acknowledge_workbench_review",
        "get_workbench_result",
        "get_workbench_draft",
        "save_workbench_draft",
        "clear_workbench_draft",
        "observe_workbench_first_use",
        "read_workbench_first_use_sample",
        "record_workbench_metric",
        "get_selection_rewrite",
        "save_selection_rewrite",
        "prepare_selection_rewrite",
        "generate_selection_rewrite",
        "replace_selection_rewrite",
        "undo_selection_rewrite",
      ]),
    );
    const modelLoop = permissions.get("allow-model-management-loop");
    const workspaceTransfer = permissions.get("allow-workspace-transfer");
    const mcpRemoteProbe = permissions.get("allow-mcp-remote-probe");
    expect(permissions.get("allow-app-updater")).toEqual(
      new Set([
        "get_app_update_state",
        "check_app_update",
        "skip_app_update_version",
        "download_app_update",
        "cancel_app_update_download",
        "apply_app_update",
        "get_updater_cache_info",
        "clear_updater_cache",
      ]),
    );
    expect(permissions.get("allow-change-snapshots")).toEqual(
      new Set([
        "preview_user_config_write",
        "get_write_operation_receipt",
        "list_change_snapshots",
        "undo_change_snapshot",
        "preview_interrupted_config",
        "keep_interrupted_config",
        "preview_legacy_snapshot_cleanup",
        "confirm_legacy_snapshot_cleanup",
      ]),
    );
    expect(permissions.get("allow-experimental-subscriptions")).toEqual(
      new Set([
        "get_experimental_subscriptions",
        "set_experimental_subscriptions_visible",
        "accept_experimental_subscription",
        "disconnect_experimental_subscription",
        "list_experimental_subscription_bindings",
        "pause_experimental_subscription",
      ]),
    );
    expect(permissions.has("allow-mcp-runtime-check")).toBe(false);
    expect(permissions.get("allow-batch-assignment")).toEqual(
      new Set([
        "batch_toggle_skill_app",
        "batch_toggle_mcp_app",
        "preview_assignment_write",
        "apply_assignment_write",
        "list_pending_assignments",
        "acknowledge_assignment",
      ]),
    );
    expect(modelLoop?.size).toBe(23);
    expect(modelLoop?.has("get_byok_backup")).toBe(true);
    expect(modelLoop?.has("set_byok_backup")).toBe(true);
    expect(workspaceTransfer?.size).toBe(16);
    expect(mcpRemoteProbe?.size).toBe(1);
    expect(mcpRemoteProbe?.has("probe_remote_mcp_server")).toBe(true);
    for (const command of [
      "list_ssh_push_profiles",
      "save_ssh_push_profile",
      "delete_ssh_push_profile",
      "list_wsl_distros",
      "preview_wsl_config_sync",
      "apply_wsl_config_sync",
    ]) {
      expect(workspaceTransfer?.has(command), command).toBe(true);
    }

    for (const [identifier, commands] of permissions.entries()) {
      if (identifier === "allow-legacy-application-commands") continue;
      const unused = [...commands].filter(
        (command) => !renderer.commands.has(command),
      );
      expect(
        unused,
        `unused commands in scoped permission ${identifier}`,
      ).toEqual([]);
      const overlappingLegacy = [...commands].filter((command) =>
        legacy!.has(command),
      );
      expect(
        overlappingLegacy,
        `scoped permission ${identifier} overlaps legacy`,
      ).toEqual([]);
    }
  });
});

it("registers and grants only native WorkBuddy subscription plan/read commands", () => {
  const renderer = rendererInvokeCommands();
  const registered = registeredCommands();
  const allowed = activeAclCommands();
  for (const command of [
    "create_workbuddy_subscription_plan",
    "get_workbuddy_subscription_source",
  ]) {
    expect(renderer.commands.has(command)).toBe(true);
    expect(registered.has(command)).toBe(true);
    expect(allowed.has(command)).toBe(true);
  }
});
