import fs from "node:fs";
import path from "node:path";
import { parse as parseToml } from "smol-toml";
import {
  maskRustCommentsAndStrings,
  skipBalancedRustDelimiter,
  stripRustOuterAttributes,
  stripRustTestItems,
} from "./rustSource";

export interface PermissionTomlEntry {
  identifier?: string;
  commands?: {
    allow?: string[];
    deny?: string[];
  };
}

export interface CapabilityManifest {
  windows?: string[];
  remote?: unknown;
  permissions: string[];
}

export interface TauriAclAuditInput {
  libRsSource: string;
  capabilityJson: CapabilityManifest;
  permissionTomls: ReadonlyArray<{ file: string; source: string }>;
}

export interface TauriAclAudit {
  registeredHandlers: string[];
  duplicateHandlers: string[];
  duplicatePermissionIdentifiers: string[];
  unresolvedCapabilityPermissions: string[];
  overlappingActiveCommands: string[];
  allowDenyConflicts: string[];
  handlersMissingPermission: string[];
  permittedMissingHandler: string[];
  activePermissionsById: Map<string, Set<string>>;
  activeAllowedCommands: Set<string>;
  permissionFileCount: number;
  declaredPermissionCount: number;
}

export const WORKSPACE_TRANSFER_FIXED_NON_SUBSYSTEM_COMMANDS = Object.freeze([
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
  "list_ssh_push_profiles",
  "save_ssh_push_profile",
  "delete_ssh_push_profile",
]);

export function parseRegisteredTauriHandlers(libRsSource: string): string[] {
  const production = maskRustCommentsAndStrings(
    stripRustTestItems(libRsSource),
  );
  const markerIndex = production.indexOf("generate_handler!");
  if (markerIndex === -1) {
    throw new Error("tauri::generate_handler! macro not found in lib.rs");
  }
  const openBracket = production.indexOf("[", markerIndex);
  if (openBracket === -1) {
    throw new Error("tauri::generate_handler! opening bracket not found");
  }
  const closeBracket = skipBalancedRustDelimiter(
    production,
    openBracket,
    "[",
    "]",
  );
  const body = stripRustOuterAttributes(
    production.slice(openBracket + 1, closeBracket - 1),
  );
  return body
    .split(",")
    .map((entry) => entry.trim())
    .filter(Boolean)
    .map((entry) => entry.split("::").at(-1)!.trim());
}

export function loadRepositoryTauriAclInput(
  repositoryRoot: string,
): TauriAclAuditInput {
  const libRsSource = fs.readFileSync(
    path.join(repositoryRoot, "src-tauri/src/lib.rs"),
    "utf8",
  );
  const capabilityJson = JSON.parse(
    fs.readFileSync(
      path.join(repositoryRoot, "src-tauri/capabilities/default.json"),
      "utf8",
    ),
  ) as CapabilityManifest;
  const permissionsDir = path.join(repositoryRoot, "src-tauri/permissions");
  const permissionFiles = fs
    .readdirSync(permissionsDir, { withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".toml"))
    .map((entry) => path.join(permissionsDir, entry.name))
    .sort();
  const permissionTomls = permissionFiles.map((file) => ({
    file: path.relative(repositoryRoot, file).split(path.sep).join("/"),
    source: fs.readFileSync(file, "utf8"),
  }));

  return {
    libRsSource,
    capabilityJson,
    permissionTomls,
  };
}

export function auditTauriHandlerPermissionClosure(
  input: TauriAclAuditInput,
): TauriAclAudit {
  const registeredHandlers = parseRegisteredTauriHandlers(input.libRsSource);
  const seenHandlers = new Set<string>();
  const duplicateHandlers = new Set<string>();
  for (const handler of registeredHandlers) {
    if (seenHandlers.has(handler)) {
      duplicateHandlers.add(handler);
    }
    seenHandlers.add(handler);
  }

  const declaredPermissions = new Map<
    string,
    { allow: string[]; deny: string[] }
  >();
  const duplicatePermissionIdentifiers = new Set<string>();

  for (const { source } of input.permissionTomls) {
    const parsed = parseToml(source) as {
      permission?: PermissionTomlEntry[];
    };
    for (const entry of parsed.permission ?? []) {
      if (typeof entry.identifier !== "string") continue;
      if (declaredPermissions.has(entry.identifier)) {
        duplicatePermissionIdentifiers.add(entry.identifier);
      }
      declaredPermissions.set(entry.identifier, {
        allow: entry.commands?.allow ?? [],
        deny: entry.commands?.deny ?? [],
      });
    }
  }

  const unresolvedCapabilityPermissions: string[] = [];
  const allowOwners = new Map<string, string[]>();
  const denyOwners = new Map<string, string[]>();
  const rawAllowsByPermission = new Map<string, Set<string>>();

  for (const permissionId of input.capabilityJson.permissions) {
    if (permissionId.includes(":")) {
      // Scoped Tauri plugin permissions (e.g., log:allow-log) are audited
      // separately in tests/desktopSecurityBoundary.test.ts.
      continue;
    }
    const definition = declaredPermissions.get(permissionId);
    if (!definition) {
      unresolvedCapabilityPermissions.push(permissionId);
      continue;
    }

    const permAllows = new Set<string>();
    for (const cmd of definition.allow) {
      permAllows.add(cmd);
      const owners = allowOwners.get(cmd) ?? [];
      owners.push(permissionId);
      allowOwners.set(cmd, owners);
    }
    rawAllowsByPermission.set(permissionId, permAllows);

    for (const cmd of definition.deny) {
      const owners = denyOwners.get(cmd) ?? [];
      owners.push(permissionId);
      denyOwners.set(cmd, owners);
    }
  }

  // Detect overlapping active allows AND same-permission OR cross-permission allow/deny conflicts
  const overlappingActiveCommands = new Set<string>();
  for (const [cmd, owners] of allowOwners.entries()) {
    if (owners.length > 1) {
      overlappingActiveCommands.add(cmd);
    }
  }

  const allowDenyConflicts = new Set<string>();
  for (const [cmd, deniedBy] of denyOwners.entries()) {
    const allowedBy = allowOwners.get(cmd);
    if (allowedBy && allowedBy.length > 0) {
      allowDenyConflicts.add(
        `${cmd} (allow: ${allowedBy.sort().join(",")}; deny: ${deniedBy.sort().join(",")})`,
      );
    }
  }

  // Compute global effective allowed commands (all active allows minus ALL active denies across permissions)
  const activeAllowedCommands = new Set<string>();
  const activePermissionsById = new Map<string, Set<string>>();
  for (const [permissionId, rawAllows] of rawAllowsByPermission.entries()) {
    const effectiveForPermission = new Set<string>();
    for (const cmd of rawAllows) {
      if (!denyOwners.has(cmd)) {
        effectiveForPermission.add(cmd);
        activeAllowedCommands.add(cmd);
      }
    }
    activePermissionsById.set(permissionId, effectiveForPermission);
  }

  const handlersMissingPermission = [...seenHandlers]
    .filter((cmd) => !activeAllowedCommands.has(cmd))
    .sort();
  const permittedMissingHandler = [...activeAllowedCommands]
    .filter((cmd) => !seenHandlers.has(cmd))
    .sort();

  return {
    registeredHandlers,
    duplicateHandlers: [...duplicateHandlers].sort(),
    duplicatePermissionIdentifiers: [...duplicatePermissionIdentifiers].sort(),
    unresolvedCapabilityPermissions: unresolvedCapabilityPermissions.sort(),
    overlappingActiveCommands: [...overlappingActiveCommands].sort(),
    allowDenyConflicts: [...allowDenyConflicts].sort(),
    handlersMissingPermission,
    permittedMissingHandler,
    activePermissionsById,
    activeAllowedCommands,
    permissionFileCount: input.permissionTomls.length,
    declaredPermissionCount: declaredPermissions.size,
  };
}

/**
 * Structurally derives the 3 Windows subsystem sync commands from the reviewed
 * `allow-workspace-transfer` permission set by subtracting the 13 fixed
 * non-subsystem commands (asserting exact cardinality = 3). This avoids
 * string-obfuscation hacks while ensuring new permission additions never
 * inherit typed-invoke ratchet exemptions.
 */
export function resolveWorkspaceTransferSubsystemCommands(
  audit: TauriAclAudit,
): string[] {
  const workspaceTransfer = audit.activePermissionsById.get(
    "allow-workspace-transfer",
  );
  if (!workspaceTransfer) {
    throw new Error(
      "Expected allow-workspace-transfer permission in capabilities/default.json",
    );
  }
  const fixed = new Set(WORKSPACE_TRANSFER_FIXED_NON_SUBSYSTEM_COMMANDS);
  for (const required of fixed) {
    if (!workspaceTransfer.has(required)) {
      throw new Error(
        `allow-workspace-transfer missing expected fixed command "${required}"`,
      );
    }
  }
  const remaining = [...workspaceTransfer]
    .filter((cmd) => !fixed.has(cmd))
    .sort();
  if (remaining.length !== 3) {
    throw new Error(
      `Expected exactly 3 subsystem commands in allow-workspace-transfer remainder, got ${remaining.length}`,
    );
  }
  return remaining;
}
