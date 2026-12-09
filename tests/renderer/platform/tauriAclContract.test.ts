import { readFileSync, readdirSync } from "node:fs";
import { extname, join } from "node:path";

import { parse as parseToml } from "smol-toml";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const root = process.cwd();

type PermissionEntry = {
  identifier: string;
  commands: { allow: string[]; deny?: string[] };
};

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

function registeredCommands(): Set<string> {
  const source = readFileSync(join(root, "src-tauri/src/lib.rs"), "utf8");
  const handler = source.slice(
    source.indexOf(".invoke_handler(tauri::generate_handler!["),
  );
  const commands = new Set(
    [...handler.matchAll(/^\s*commands::([A-Za-z0-9_]+),/gm)].map(
      (match) => match[1],
    ),
  );
  if (/^\s*update_tray_menu,/m.test(handler)) commands.add("update_tray_menu");
  return commands;
}

function activeAclPermissions(): Map<string, Set<string>> {
  const capability = JSON.parse(
    readFileSync(join(root, "src-tauri/capabilities/default.json"), "utf8"),
  ) as {
    windows: string[];
    remote?: unknown;
    permissions: string[];
  };
  expect(capability.windows).toEqual(["main"]);
  expect(capability.remote).toBeUndefined();

  const activeAppPermissions = new Set(
    capability.permissions.filter((identifier) => !identifier.includes(":")),
  );
  const definitions = new Map<string, PermissionEntry>();
  const permissionsDirectory = join(root, "src-tauri/permissions");
  for (const file of readdirSync(permissionsDirectory).filter((name) =>
    name.endsWith(".toml"),
  )) {
    const manifest = parseToml(
      readFileSync(join(permissionsDirectory, file), "utf8"),
    ) as { permission?: PermissionEntry[] };
    for (const permission of manifest.permission ?? []) {
      expect(definitions.has(permission.identifier)).toBe(false);
      definitions.set(permission.identifier, permission);
    }
  }

  const perPermission = new Map<string, Set<string>>();
  for (const identifier of activeAppPermissions) {
    const permission = definitions.get(identifier);
    expect(permission, `missing app permission ${identifier}`).toBeDefined();
    const commands = new Set<string>();
    for (const command of permission?.commands.allow ?? [])
      commands.add(command);
    for (const command of permission?.commands.deny ?? [])
      commands.delete(command);
    perPermission.set(identifier, commands);
  }
  return perPermission;
}

function activeAclCommands(): Set<string> {
  const allowed = new Set<string>();
  for (const commands of activeAclPermissions().values()) {
    for (const command of commands) allowed.add(command);
  }
  return allowed;
}

describe("Native ACL contract", () => {
  it("keeps every literal renderer invoke registered and allowed by the main capability", () => {
    const renderer = rendererInvokeCommands();
    const registered = registeredCommands();
    const allowed = activeAclCommands();

    expect(renderer.dynamicInvokes).toEqual([]);
    expect(renderer.commands.size).toBe(213);
    for (const retiredCommand of [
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

    const modelLoop = permissions.get("allow-model-management-loop");
    const workspaceTransfer = permissions.get("allow-workspace-transfer");
    const mcpRemoteProbe = permissions.get("allow-mcp-remote-probe");
    expect(permissions.get("allow-skill-discovery-preview")).toEqual(
      new Set(["get_curated_skill_scenes", "preview_discoverable_skill"]),
    );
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
      new Set(["list_change_snapshots", "undo_change_snapshot"]),
    );
    expect(permissions.get("allow-batch-assignment")).toEqual(
      new Set(["batch_toggle_skill_app", "batch_toggle_mcp_app"]),
    );
    expect(modelLoop?.size).toBe(16);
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
