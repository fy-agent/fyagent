import { readFile, stat } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDirectory = path.dirname(fileURLToPath(import.meta.url));
const repositoryRoot = path.resolve(scriptDirectory, "..");

export const RENDERER_ROUTE_ENTRIES = Object.freeze([
  "pages/agents/Page.tsx",
  "pages/agents/WorkbenchHome.tsx",
  "pages/auth/Page.tsx",
  "pages/models/Page.tsx",
  "pages/skills/Page.tsx",
  "pages/mcp/Page.tsx",
  "pages/prompts/Page.tsx",
  "pages/memory/Page.tsx",
  "pages/sessions/Page.tsx",
]);

const experimentalSubscriptions =
  "shared/platform/tauri/feature-ports/experimentalSubscriptions.ts";

// These capability adapters are loaded only when their port is first used.
// Keep the list explicit: additional lazy entries still require review.
export const RENDERER_BOOTSTRAP_DEFERRED_PORT_ENTRIES = Object.freeze([
  "shared/features/palette-import.ts",
  "shared/features/persona.ts",
  "shared/platform/tauri/feature-ports/persona.ts",
  "shared/platform/tauri/app-updater.ts",
  "shared/platform/tauri/feature-ports/agentAuth.ts",
  "shared/platform/tauri/feature-ports/agentInstallReadiness.ts",
  "shared/platform/tauri/feature-ports/configWrites.ts",
  "shared/platform/tauri/feature-ports/credentialVault.ts",
  experimentalSubscriptions,
  "shared/platform/tauri/feature-ports/paletteImport.ts",
  "shared/platform/tauri/feature-ports/projectHome.ts",
  "shared/platform/tauri/feature-ports/stateDiagnostics.ts",
  "shared/platform/tauri/feature-ports/toolCatalog.ts",
  "shared/platform/tauri/feature-ports/workbenchContext.ts",
  "shared/platform/tauri/feature-ports/workbenchHandoff.ts",
  "shared/platform/tauri/feature-ports/workbenchMemory.ts",
  "shared/platform/tauri/feature-ports/workbenchMethods.ts",
  "shared/platform/tauri/feature-ports/workbenchRules.ts",
  "shared/platform/tauri/feature-ports/workbenchTask.ts",
  "shared/platform/tauri/feature-ports/workbenchTeam.ts",
  "shared/platform/tauri/feature-ports/application.ts",
  "shared/platform/tauri/feature-ports/models.ts",
  "shared/platform/tauri/feature-ports/databaseRecovery.ts",
  "shared/platform/tauri/feature-ports/configPack.ts",
  "shared/platform/tauri/feature-ports/codexDesktop.ts",
  "shared/platform/tauri/feature-ports/sessionMigration.ts",
  "shared/platform/tauri/feature-ports/managedAuth.ts",
  "shared/platform/tauri/feature-ports/changePlans.ts",
  "shared/platform/tauri/feature-ports/changeSnapshots.ts",
  "shared/platform/tauri/feature-ports/qoderTrae.ts",
  "shared/platform/tauri/feature-ports/content.ts",
  "shared/platform/tauri/feature-ports/workspaceTransfer.ts",
  "shared/platform/tauri/feature-ports/usageQuota.ts",
  "shared/platform/browser/usageQuotaPreview.ts",
]);

export const RENDERER_DEFERRED_SHELL_ENTRIES = Object.freeze([
  "widgets/app-shell/AboutDialog.tsx",
  "widgets/app-shell/CodexReloadBanner.tsx",
  "shared/features/change-snapshots-ui/ChangeHistoryDialog.tsx",
  "shared/features/database-recovery-ui/DatabaseRecoveryDialog.tsx",
  "shared/features/workspace-transfer-ui/WorkspaceTransferDialog.tsx",
  "shared/features/usage-quota-ui/UsageQuotaDialog.tsx",
]);

const guide = "pages/agents/FirstUseGuide.tsx";
const updateSection = "shared/features/app-updater-ui/UpdateSection.tsx";

export const RENDERER_NESTED_SUBSCRIPTION_PORT = Object.freeze({
  importer: "shared/platform/tauri/feature-ports/models.ts",
  entry: "shared/platform/tauri/feature-ports/managedSubscriptions.ts",
});

export const RENDERER_DEFERRED_PORT_ENTRIES = Object.freeze([
  ...RENDERER_BOOTSTRAP_DEFERRED_PORT_ENTRIES,
  RENDERER_NESTED_SUBSCRIPTION_PORT.entry,
]);

export const RENDERER_BUILD_BUDGET = Object.freeze({
  initialJavaScriptBytes: 650 * 1024,
  initialChunkBytes: 300 * 1024,
  initialCssBytes: 64 * 1024,
  routeChunkBytes: 180 * 1024,
});

function assertManifestRecord(manifest, key) {
  const record = manifest[key];
  if (
    !record ||
    typeof record !== "object" ||
    typeof record.file !== "string"
  ) {
    throw new Error(
      `Renderer build manifest is missing a valid record: ${key}`,
    );
  }
  return record;
}

async function assetSize(distributionDirectory, relativePath) {
  const absolutePath = path.resolve(distributionDirectory, relativePath);
  const relative = path.relative(distributionDirectory, absolutePath);
  if (
    relative === "" ||
    relative === ".." ||
    relative.startsWith(`..${path.sep}`) ||
    path.isAbsolute(relative)
  ) {
    throw new Error(`Renderer build asset escaped dist: ${relativePath}`);
  }
  return (await stat(absolutePath)).size;
}

function collectStaticClosure(manifest, roots) {
  const closure = new Set();
  const queue = [...roots];
  while (queue.length > 0) {
    const key = queue.shift();
    if (closure.has(key)) continue;
    const record = assertManifestRecord(manifest, key);
    closure.add(key);
    for (const dependency of record.imports ?? []) queue.push(dependency);
  }
  return closure;
}

export async function verifyRouteChunks({
  distributionDirectory = path.join(repositoryRoot, "dist"),
  budget = RENDERER_BUILD_BUDGET,
} = {}) {
  const manifestPath = path.join(
    distributionDirectory,
    ".vite",
    "manifest.json",
  );
  const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
  const entry = assertManifestRecord(manifest, "index.html");
  const initialKeys = collectStaticClosure(manifest, ["index.html"]);
  for (const key of [
    ...RENDERER_ROUTE_ENTRIES,
    ...RENDERER_DEFERRED_PORT_ENTRIES,
    ...RENDERER_DEFERRED_SHELL_ENTRIES,
    updateSection,
    guide,
  ]) {
    if (initialKeys.has(key)) {
      throw new Error(
        `Renderer deferred entry leaked into the initial graph: ${key}`,
      );
    }
  }
  const dynamicEntries = new Set(
    [...initialKeys].flatMap((key) => manifest[key].dynamicImports ?? []),
  );
  const expectedDynamicEntries = [
    ...RENDERER_ROUTE_ENTRIES,
    ...RENDERER_BOOTSTRAP_DEFERRED_PORT_ENTRIES,
    ...RENDERER_DEFERRED_SHELL_ENTRIES,
  ];
  if (
    dynamicEntries.size !== expectedDynamicEntries.length ||
    expectedDynamicEntries.some((key) => !dynamicEntries.has(key))
  ) {
    const missing = expectedDynamicEntries.filter(
      (key) => !dynamicEntries.has(key),
    );
    const unexpected = [...dynamicEntries].filter(
      (key) => !expectedDynamicEntries.includes(key),
    );
    throw new Error(
      `Renderer bootstrap must dynamically import exactly ${RENDERER_ROUTE_ENTRIES.length} product pages, ${RENDERER_BOOTSTRAP_DEFERRED_PORT_ENTRIES.length} deferred ports and ${RENDERER_DEFERRED_SHELL_ENTRIES.length} shell dialogs. Missing: ${missing.join(", ")}. Unexpected: ${unexpected.join(", ")}`,
    );
  }

  const about = "widgets/app-shell/AboutDialog.tsx";
  const section = assertManifestRecord(manifest, updateSection);
  if (
    section.isDynamicEntry !== true ||
    !assertManifestRecord(manifest, about).dynamicImports?.includes(
      updateSection,
    ) ||
    collectStaticClosure(manifest, [about]).has(updateSection)
  ) {
    throw new Error("Renderer About dialog must lazy-load the update section");
  }

  const guideChunk = assertManifestRecord(manifest, guide);
  for (const host of [
    "pages/agents/Page.tsx",
    "pages/agents/WorkbenchHome.tsx",
  ]) {
    if (
      guideChunk.isDynamicEntry !== true ||
      !guideChunk.file.endsWith(".js") ||
      !assertManifestRecord(manifest, host).dynamicImports?.includes(guide) ||
      collectStaticClosure(manifest, [host]).has(guide)
    ) {
      throw new Error(`Renderer ${host} must lazy-load the first-use guide`);
    }
  }
  const guideBytes = await assetSize(distributionDirectory, guideChunk.file);
  if (guideBytes > budget.routeChunkBytes) {
    throw new Error(
      `Renderer first-use guide exceeds ${budget.routeChunkBytes} bytes (${guideBytes})`,
    );
  }

  const nested = RENDERER_NESTED_SUBSCRIPTION_PORT;
  const modelPort = assertManifestRecord(manifest, nested.importer);
  const nestedEntries = new Set(modelPort.dynamicImports ?? []);
  // Managed subscriptions are exclusive to Models. Experimental subscriptions
  // also have explicit entry points in the shell and change plans.
  const subscriptions = [nested.entry, experimentalSubscriptions];
  if (
    nestedEntries.size !== subscriptions.length ||
    subscriptions.some((key) => !nestedEntries.has(key))
  ) {
    throw new Error(
      "Renderer Models port must dynamically import only the two subscription ports",
    );
  }
  const modelClosure = collectStaticClosure(manifest, [nested.importer]);
  if (subscriptions.some((key) => modelClosure.has(key))) {
    throw new Error(
      "Renderer subscription port must remain deferred from Models",
    );
  }

  const routeFiles = new Set();
  const routeChunks = [];
  for (const route of RENDERER_ROUTE_ENTRIES) {
    const record = assertManifestRecord(manifest, route);
    if (record.isDynamicEntry !== true || !record.file.endsWith(".js")) {
      throw new Error(
        `Renderer product page is not a JavaScript dynamic entry: ${route}`,
      );
    }
    if (routeFiles.has(record.file)) {
      throw new Error(
        `Renderer product pages share an entry chunk: ${record.file}`,
      );
    }
    routeFiles.add(record.file);
    const bytes = await assetSize(distributionDirectory, record.file);
    if (bytes > budget.routeChunkBytes) {
      throw new Error(
        `Renderer route chunk exceeds ${budget.routeChunkBytes} bytes: ${route} (${bytes})`,
      );
    }
    routeChunks.push({ route, file: record.file, bytes });
  }

  const deferredPortChunks = [];
  for (const key of RENDERER_DEFERRED_PORT_ENTRIES) {
    const record = assertManifestRecord(manifest, key);
    if (record.isDynamicEntry !== true || !record.file.endsWith(".js")) {
      throw new Error(`Renderer deferred port is not a dynamic entry: ${key}`);
    }
    const bytes = await assetSize(distributionDirectory, record.file);
    if (bytes > budget.routeChunkBytes) {
      throw new Error(
        `Renderer deferred port exceeds ${budget.routeChunkBytes} bytes: ${key} (${bytes})`,
      );
    }
    deferredPortChunks.push({ key, file: record.file, bytes });
  }

  for (const key of RENDERER_DEFERRED_SHELL_ENTRIES) {
    const record = assertManifestRecord(manifest, key);
    if (record.isDynamicEntry !== true || !record.file.endsWith(".js")) {
      throw new Error(`Renderer shell dialog is not a dynamic entry: ${key}`);
    }
    const bytes = await assetSize(distributionDirectory, record.file);
    if (bytes > budget.routeChunkBytes) {
      throw new Error(
        `Renderer shell dialog exceeds ${budget.routeChunkBytes} bytes: ${key} (${bytes})`,
      );
    }
  }

  let initialJavaScriptBytes = 0;
  const initialChunks = [];
  const cssFiles = new Set();
  for (const key of initialKeys) {
    const record = assertManifestRecord(manifest, key);
    for (const css of record.css ?? []) cssFiles.add(css);
    if (!record.file.endsWith(".js")) continue;
    const bytes = await assetSize(distributionDirectory, record.file);
    if (bytes > budget.initialChunkBytes) {
      throw new Error(
        `Renderer initial chunk exceeds ${budget.initialChunkBytes} bytes: ${record.file} (${bytes})`,
      );
    }
    initialJavaScriptBytes += bytes;
    initialChunks.push({ key, file: record.file, bytes });
  }
  if (initialJavaScriptBytes > budget.initialJavaScriptBytes) {
    throw new Error(
      `Renderer initial JavaScript exceeds ${budget.initialJavaScriptBytes} bytes (${initialJavaScriptBytes})`,
    );
  }

  let initialCssBytes = 0;
  for (const css of cssFiles) {
    initialCssBytes += await assetSize(distributionDirectory, css);
  }
  if (initialCssBytes > budget.initialCssBytes) {
    throw new Error(
      `Renderer initial CSS exceeds ${budget.initialCssBytes} bytes (${initialCssBytes})`,
    );
  }

  return {
    initialJavaScriptBytes,
    initialCssBytes,
    initialChunks,
    routeChunks,
    deferredPortChunks,
  };
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const result = await verifyRouteChunks();
  console.log(
    `Renderer route chunks verified: ${result.routeChunks.length} routes, ` +
      `${result.initialJavaScriptBytes} initial JS bytes, ` +
      `${result.initialCssBytes} initial CSS bytes.`,
  );
}
