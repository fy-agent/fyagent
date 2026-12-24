import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterAll, describe, expect, it } from "vitest";
// @ts-expect-error The task helper is dependency-free JavaScript used by runtime scripts.
import { isPosixTaskHost } from "../scripts/tasks/platform.mjs";
import {
  EXPECTED_INSTALLERS_BY_TARGET,
  EXPECTED_TARGETS,
  expectedInstallerNames,
} from "../scripts/release/release-contract.mjs";
// @ts-expect-error The release workflow executes this dependency-free helper directly.
import * as pinnedInputsModule from "../scripts/release/pin-release-build-inputs.mjs";

const ROOT = path.resolve(__dirname, "..");
const WORKFLOWS_DIR = path.join(ROOT, ".github", "workflows");
const RELEASE_WORKFLOW = path.join(WORKFLOWS_DIR, "release.yml");
const CI_WORKFLOW = path.join(ROOT, ".github", "workflows", "ci.yml");
const CARGO_TOML = path.join(ROOT, "src-tauri", "Cargo.toml");
const TAURI_CONFIG = path.join(ROOT, "src-tauri", "tauri.conf.json");
const BUILD_RS = path.join(ROOT, "src-tauri", "build.rs");
const TEST_MANIFEST = path.join(
  ROOT,
  "src-tauri",
  "windows",
  "fyagent-test.manifest",
);
const RELEASE_MANIFEST = path.join(
  ROOT,
  "src-tauri",
  "windows",
  "fyagent-release.manifest",
);
const TAURI_WINDOWS_CONFIG = path.join(
  ROOT,
  "src-tauri",
  "tauri.windows.conf.json",
);
const NSIS_TEMPLATE = path.join(ROOT, "src-tauri", "nsis", "installer.nsi");
const NSIS_CONTRACT = path.join(
  ROOT,
  "scripts",
  "release",
  "verify-windows-nsis-contract.mjs",
);
const NSIS_LIFECYCLE = path.join(
  ROOT,
  "scripts",
  "release",
  "verify-windows-nsis-lifecycle.ps1",
);
const WINDOWS_MANIFEST_VERIFIER = path.join(
  ROOT,
  "scripts",
  "release",
  "verify-windows-release-manifest.ps1",
);
const WINDOWS_SIGNING = path.join(
  ROOT,
  "scripts",
  "release",
  "windows-signing.mjs",
);
const WINDOWS_SIGNING_EVIDENCE = path.join(
  ROOT,
  "scripts",
  "release",
  "windows-signing-evidence.ps1",
);
const MACOS_SIGNED_APP_VERIFIER = path.join(
  ROOT,
  "scripts",
  "release",
  "verify-macos-signed-app.sh",
);
const MACOS_PRIVILEGED_HELPER_VERIFIER = path.join(
  ROOT,
  "scripts",
  "release",
  "verify-macos-privileged-helper.sh",
);
const MACOS_PRIVILEGED_HELPER_EMBED = path.join(
  ROOT,
  "scripts",
  "release",
  "embed-macos-privileged-helper.sh",
);
const MACOS_PRIVILEGED_HELPER_BUILD = path.join(
  ROOT,
  "scripts",
  "release",
  "build-macos-privileged-helper.sh",
);
const MACOS_INFO_PLIST = path.join(ROOT, "src-tauri", "Info.plist");
const MACOS_HELPER_INFO_PLIST = path.join(
  ROOT,
  "src-tauri",
  "macos-privileged-helper",
  "Resources",
  "helper-info.plist",
);
const MACOS_SIGNED_DMG_VERIFIER = path.join(
  ROOT,
  "scripts",
  "release",
  "verify-macos-signed-dmg.sh",
);
const PRIVILEGED_HELPER_RELPATH =
  "Contents/Library/LaunchServices/com.fyagent.desktop.system-commit-helper";
const PRIVILEGED_CLIENT_RELPATH =
  "Contents/Frameworks/libFyAgentPrivilegedClient.dylib";
const PRIVILEGED_HELPER_IDENTIFIER = "com.fyagent.desktop.system-commit-helper";
const MACOS_DEVELOPER_ID = path.join(
  ROOT,
  "scripts",
  "release",
  "macos-developer-id.sh",
);
const MACOS_SIGNING_POLICY = path.join(
  ROOT,
  "scripts",
  "release",
  "macos-signing-policy.sh",
);
const MACOS_HDIUTIL_RETRY = path.join(
  ROOT,
  "scripts",
  "release",
  "retry-hdiutil.sh",
);
const MACOS_CREATE_DMG = path.join(
  ROOT,
  "scripts",
  "release",
  "create-macos-dmg.sh",
);
const MACOS_DMG_LAYOUT = path.join(
  ROOT,
  "scripts",
  "release",
  "write-dmg-layout.py",
);
const MACOS_DMG_BACKGROUND_RENDERER = path.join(
  ROOT,
  "scripts",
  "release",
  "render-dmg-background.mjs",
);
const PLATFORM_METADATA_WRITER = path.join(
  ROOT,
  "scripts",
  "release",
  "write-platform-metadata.mjs",
);
const RELEASE_CONTRACT = path.join(
  ROOT,
  "scripts",
  "release",
  "release-contract.mjs",
);
const RELEASE_CONTRACT_TYPES = path.join(
  ROOT,
  "scripts",
  "release",
  "release-contract.d.mts",
);
const AUTO_LAUNCH = path.join(ROOT, "src-tauri", "src", "auto_launch.rs");
const LIB_RS = path.join(ROOT, "src-tauri", "src", "lib.rs");
const temporaryRoots: string[] = [];

const createTrustedBuildInputs =
  pinnedInputsModule.createTrustedBuildInputs as (options: {
    inputRoot: string;
    outputRoot: string;
    version: string;
    sourceSha: string;
  }) => Promise<{ artifacts: Array<{ name: string }> }>;
const verifyTrustedBuildInputs =
  pinnedInputsModule.verifyTrustedBuildInputs as (options: {
    root: string;
    version: string;
    sourceSha: string;
  }) => Promise<unknown>;

function read(file: string): string {
  return fs.readFileSync(file, "utf8").replace(/\r\n/g, "\n");
}

function resolveBashExecutable(): string {
  if (isPosixTaskHost(process.platform)) return "bash";

  if (process.platform === "win32") {
    const gitExecPath = spawnSync("git", ["--exec-path"], {
      encoding: "utf8",
      windowsHide: true,
    });
    if (gitExecPath.status !== 0) {
      throw new Error(`git --exec-path failed: ${gitExecPath.stderr}`);
    }
    const gitRoot = path.resolve(gitExecPath.stdout.trim(), "..", "..", "..");
    for (const candidate of [
      path.join(gitRoot, "bin", "bash.exe"),
      path.join(gitRoot, "usr", "bin", "bash.exe"),
    ]) {
      if (fs.existsSync(candidate)) return candidate;
    }
    throw new Error(`Git Bash was not found below ${gitRoot}`);
  }

  throw new Error(`Unsupported test host: ${process.platform}`);
}

function trackedMode(file: string): string {
  const relative = path.relative(ROOT, file).replace(/\\/gu, "/");
  const result = spawnSync("git", ["ls-files", "--stage", "--", relative], {
    cwd: ROOT,
    encoding: "utf8",
    windowsHide: true,
  });
  if (result.status !== 0 || !result.stdout.trim()) {
    throw new Error(
      `unable to read Git mode for ${relative}: ${result.stderr}`,
    );
  }
  return result.stdout.trim().split(/\s+/u)[0];
}

let notaryFixturePython: string | undefined;

function resolveNotaryFixturePython(): string {
  if (notaryFixturePython) return notaryFixturePython;
  let executable: string;
  if (process.platform === "win32") {
    executable = path.join(ROOT, ".venv", "Scripts", "python.exe");
  } else if (isPosixTaskHost(process.platform)) {
    executable = path.join(ROOT, ".venv", "bin", "python");
  } else {
    throw new Error(`Unsupported test host: ${process.platform}`);
  }
  if (!fs.existsSync(executable)) {
    throw new Error(".venv is missing; run mise run python:sync");
  }
  const result = spawnSync(executable, ["--version"], {
    encoding: "utf8",
    windowsHide: true,
  });
  const expected = `Python ${read(path.join(ROOT, ".python-version")).trim()}`;
  if (result.status !== 0 || result.stdout.trim() !== expected) {
    throw new Error(
      `Notary fixture requires ${expected}: ${result.stderr || result.stdout}`,
    );
  }
  notaryFixturePython = executable;
  return executable;
}

type WorkflowFile = {
  name: string;
  source: string;
};

type ReleaseWorkflowGraph = {
  entry: WorkflowFile;
  reusables: Map<string, WorkflowFile>;
  files: WorkflowFile[];
  combined: string;
};

const LOCAL_REUSABLE_REF = /^\.\/\.github\/workflows\/(_reusable-[a-z0-9-]+\.yml)$/u;
const SECRET_PERMISSION_LEVELS = new Map<string, number>([
  ["none", 0],
  ["read", 1],
  ["write", 2],
]);

function extractYamlTopLevelSection(source: string, key: string): string {
  const marker = `\n${key}:\n`;
  const start = source.startsWith(`${key}:\n`) ? 0 : source.indexOf(marker);
  if (start < 0) return "";
  const bodyStart = start === 0 ? key.length + 2 : start + marker.length;
  const remainder = source.slice(bodyStart);
  const next = remainder.search(/^[A-Za-z][A-Za-z0-9_-]*:/mu);
  return next < 0 ? remainder : remainder.slice(0, next);
}

function extractDirectJobEntries(
  source: string,
): Array<{ id: string; block: string }> {
  const jobsStart = source.indexOf("\njobs:\n");
  if (jobsStart < 0) {
    throw new Error("workflow has no jobs mapping");
  }
  const lines = source.slice(jobsStart + "\njobs:\n".length).split("\n");
  const starts: Array<{ id: string; lineIndex: number }> = [];

  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    if (!/^  \S/u.test(line) || /^  #/u.test(line)) continue;
    const match =
      /^  (?:(?<plain>[A-Za-z_][A-Za-z0-9_-]*)|'(?<single>[A-Za-z_][A-Za-z0-9_-]*)'|"(?<double>[A-Za-z_][A-Za-z0-9_-]*)"):$/u.exec(
        line,
      );
    if (!match) {
      throw new Error(`unsupported Release job key syntax: ${line.trim()}`);
    }
    starts.push({
      id: String(
        match.groups?.plain ?? match.groups?.single ?? match.groups?.double,
      ),
      lineIndex: index,
    });
  }

  return starts.map((entry, index) => {
    const endLine =
      index + 1 < starts.length ? starts[index + 1].lineIndex : lines.length;
    return {
      id: entry.id,
      block: `\n${lines.slice(entry.lineIndex, endLine).join("\n")}`,
    };
  });
}

function parseWorkflowPermissions(block: string): Map<string, string> {
  const perms = new Map<string, string>();
  const match = /^(?:permissions:|    permissions:)\n((?:(?:  |      )[a-z-]+:\s*(?:read|write|none)\n?)+)/mu.exec(
    block,
  );
  if (!match) return perms;
  for (const line of match[1].trimEnd().split("\n")) {
    const entry = /^\s+([a-z-]+):\s*(read|write|none)\s*$/u.exec(line);
    if (entry) perms.set(entry[1], entry[2]);
  }
  return perms;
}

function parseWorkflowCallBlock(
  source: string,
  section: "inputs" | "outputs" | "secrets",
): string[] {
  const onSection = extractYamlTopLevelSection(source, "on");
  const callMatch = /^  workflow_call:\n([\s\S]*)$/mu.exec(onSection);
  if (!callMatch) return [];
  const callBody = callMatch[1];
  const sectionMatch = new RegExp(
    `^    ${section}:\\n((?:(?: {6,}.*|\\s*)\\n?)*)`,
    "mu",
  ).exec(callBody);
  if (!sectionMatch) return [];
  const names: string[] = [];
  for (const line of sectionMatch[1].split("\n")) {
    const key = /^ {6}([A-Za-z_][A-Za-z0-9_-]*):\s*(?:$|\S)/u.exec(line);
    if (key) names.push(key[1]);
    if (/^ {4}[a-z]/u.test(line)) break;
  }
  return names;
}

function parseWorkflowCallInputs(
  source: string,
): Array<{ name: string; required: boolean }> {
  const onSection = extractYamlTopLevelSection(source, "on");
  const callMatch = /^  workflow_call:\n([\s\S]*)$/mu.exec(onSection);
  if (!callMatch) return [];
  const callBody = callMatch[1];
  const sectionMatch = /^    inputs:\n((?:(?: {6,}.*|\s*)\n?)*)/mu.exec(
    callBody,
  );
  if (!sectionMatch) return [];
  const inputs: Array<{ name: string; required: boolean }> = [];
  let current: { name: string; required: boolean } | undefined;
  for (const line of sectionMatch[1].split("\n")) {
    if (/^ {4}[a-z]/u.test(line)) break;
    const key = /^ {6}([A-Za-z_][A-Za-z0-9_-]*):\s*(?:$|\S)/u.exec(line);
    if (key) {
      current = { name: key[1], required: false };
      inputs.push(current);
      continue;
    }
    if (current && /^ {8}required:\s*true\s*$/u.test(line)) {
      current.required = true;
    }
  }
  return inputs;
}

function parseCallerWithKeys(jobBlock: string): string[] {
  const match = /^    with:\n((?: {6,}.*\n?)*)/mu.exec(jobBlock);
  if (!match) return [];
  const names: string[] = [];
  for (const line of match[1].split("\n")) {
    if (/^ {4}[a-z]/u.test(line)) break;
    const entry = /^ {6}([A-Za-z_][A-Za-z0-9_-]*):/u.exec(line);
    if (entry) names.push(entry[1]);
  }
  return names;
}

function parseCallerSecrets(jobBlock: string): {
  inherits: boolean;
  names: string[];
} {
  if (/^\s+secrets:\s*inherit\b/mu.test(jobBlock)) {
    return { inherits: true, names: [] };
  }
  const match = /^    secrets:\n((?: {6,}.*\n?)*)/mu.exec(jobBlock);
  if (!match) return { inherits: false, names: [] };
  const names: string[] = [];
  for (const line of match[1].split("\n")) {
    const entry = /^ {6}([A-Za-z_][A-Za-z0-9_-]*):/u.exec(line);
    if (entry) names.push(entry[1]);
    if (/^ {4}[a-z]/u.test(line)) break;
  }
  return { inherits: false, names };
}

function loadReleaseWorkflowGraph(
  entryPath = RELEASE_WORKFLOW,
): ReleaseWorkflowGraph {
  const workflowsDir = path.dirname(entryPath);
  const entrySource = read(entryPath);
  const entry: WorkflowFile = {
    name: path.basename(entryPath),
    source: entrySource,
  };
  const reusables = new Map<string, WorkflowFile>();
  const visiting = new Set<string>([entry.name]);

  const visit = (file: WorkflowFile) => {
    for (const job of extractDirectJobEntries(file.source)) {
      const usesMatch = /^    uses:\s+(\S+)\s*$/mu.exec(job.block);
      if (!usesMatch) continue;
      const target = usesMatch[1];
      if (!target.startsWith("./")) {
        throw new Error(`unexpected reusable workflow reference: ${target}`);
      }
      const localMatch = LOCAL_REUSABLE_REF.exec(target);
      if (!localMatch) {
        throw new Error(`invalid local reusable workflow path: ${target}`);
      }
      const reusableName = localMatch[1];
      if (visiting.has(reusableName)) {
        throw new Error(`cycle detected in reusable workflows: ${reusableName}`);
      }
      if (!reusables.has(reusableName)) {
        const reusablePath = path.join(workflowsDir, reusableName);
        if (!fs.existsSync(reusablePath)) {
          throw new Error(`missing local reusable workflow: ${target}`);
        }
        const reusableFile: WorkflowFile = {
          name: reusableName,
          source: read(reusablePath),
        };
        reusables.set(reusableName, reusableFile);
        visiting.add(reusableName);
        visit(reusableFile);
        visiting.delete(reusableName);
      }
    }
  };

  visit(entry);
  const files = [entry, ...reusables.values()];
  return {
    entry,
    reusables,
    files,
    combined: files.map((file) => file.source).join("\n"),
  };
}

function expandWorkflowJobs(workflowOrGraph: string | ReleaseWorkflowGraph): Array<{
  id: string;
  block: string;
  file: string;
}> {
  if (typeof workflowOrGraph === "string") {
    return extractDirectJobEntries(workflowOrGraph).map((entry) => ({
      ...entry,
      file: "release.yml",
    }));
  }
  const jobs: Array<{ id: string; block: string; file: string }> = [];
  for (const file of workflowOrGraph.files) {
    for (const entry of extractDirectJobEntries(file.source)) {
      if (/^    uses:\s+\.\/\.github\/workflows\//mu.test(entry.block)) {
        continue;
      }
      jobs.push({ id: entry.id, block: entry.block, file: file.name });
    }
  }
  return jobs;
}

function workflowJobBlock(
  sourceOrGraph: string | ReleaseWorkflowGraph,
  job: string,
  _nextJob?: string,
): string {
  const matches = expandWorkflowJobs(sourceOrGraph).filter(
    (entry) => entry.id === job,
  );
  expect(matches.length, `job ${job}`).toBe(1);
  return matches[0].block;
}

function assertReusableWorkflowCallGraph(graph: ReleaseWorkflowGraph) {
  const onDiskReusables = fs
    .readdirSync(WORKFLOWS_DIR)
    .filter((name) => /^_reusable-.*\.yml$/u.test(name))
    .sort();
  expect([...graph.reusables.keys()].sort()).toEqual(onDiskReusables);

  for (const file of graph.files) {
    expect(file.source, `${file.name} secrets: inherit`).not.toMatch(
      /^\s*secrets:\s*inherit\b/mu,
    );
  }

  const defaultPerms = parseWorkflowPermissions(
    extractYamlTopLevelSection(graph.entry.source, "permissions"),
  );
  const entryJobs = extractDirectJobEntries(graph.entry.source);
  for (const caller of entryJobs) {
    const usesMatch = /^    uses:\s+(\S+)\s*$/mu.exec(caller.block);
    if (!usesMatch) continue;
    const localMatch = LOCAL_REUSABLE_REF.exec(usesMatch[1]);
    expect(localMatch, `caller ${caller.id} uses`).not.toBeNull();
    const reusableName = localMatch![1];
    const reusable = graph.reusables.get(reusableName);
    expect(reusable, reusableName).toBeDefined();

    // Exact caller with: <-> callee on.workflow_call.inputs validation.
    const declaredInputs = parseWorkflowCallInputs(reusable!.source);
    const declaredInputNames = new Set(declaredInputs.map((i) => i.name));
    const callerWithKeys = parseCallerWithKeys(caller.block);
    const callerWithSet = new Set(callerWithKeys);
    for (const input of declaredInputs) {
      if (input.required) {
        expect(
          callerWithSet.has(input.name),
          `${caller.id} must supply required input ${input.name}`,
        ).toBe(true);
      }
      expect(
        reusable!.source,
        `${reusableName} must reference declared input ${input.name}`,
      ).toMatch(new RegExp(`\\binputs\\.${input.name}\\b`, "u"));
    }
    for (const key of callerWithKeys) {
      expect(
        declaredInputNames.has(key),
        `${caller.id} passes undeclared input ${key} to ${reusableName}`,
      ).toBe(true);
    }
    for (const exprMatch of reusable!.source.matchAll(/\$\{\{([\s\S]*?)\}\}/gu)) {
      for (const ref of exprMatch[1].matchAll(
        /(?<![A-Za-z0-9_-])inputs\.([A-Za-z_][A-Za-z0-9_-]*)\b/gu,
      )) {
        expect(
          declaredInputNames.has(ref[1]),
          `${reusableName} references undeclared input ${ref[1]}`,
        ).toBe(true);
      }
    }
    // Also check bare `if:` lines without ${{ ... }} wrapper.
    for (const ifLine of reusable!.source.matchAll(/^\s+if:\s+(.+)$/gmu)) {
      for (const ref of ifLine[1].matchAll(
        /(?<![A-Za-z0-9_-])inputs\.([A-Za-z_][A-Za-z0-9_-]*)\b/gu,
      )) {
        expect(
          declaredInputNames.has(ref[1]),
          `${reusableName} references undeclared input ${ref[1]}`,
        ).toBe(true);
      }
    }

    // Exact explicit secret matching (zero unused, zero undeclared, zero inherit).
    const declaredSecrets = parseWorkflowCallBlock(
      reusable!.source,
      "secrets",
    ).sort();
    const callerSecrets = parseCallerSecrets(caller.block);
    expect(callerSecrets.inherits, `${caller.id} inherits secrets`).toBe(false);
    expect([...callerSecrets.names].sort(), `${caller.id} secret mapping`).toEqual(
      declaredSecrets,
    );
    for (const secretName of declaredSecrets) {
      expect(
        reusable!.source,
        `${reusableName} references ${secretName}`,
      ).toContain(`secrets.${secretName}`);
    }

    // Enforce least-privilege secret isolation per reusable workflow.
    if (reusableName === "_reusable-build-macos.yml") {
      expect(declaredSecrets).toEqual([
        "FYAGENT_APPLE_APP_SPECIFIC_PASSWORD",
        "FYAGENT_APPLE_CERTIFICATE_P12_BASE64",
        "FYAGENT_APPLE_CERTIFICATE_PASSWORD",
        "FYAGENT_APPLE_ID",
      ]);
    } else {
      expect(declaredSecrets, `${reusableName} must carry zero secrets`).toEqual(
        [],
      );
      expect(reusable!.source, `${reusableName} must not reference secrets`).not.toContain(
        "${{ secrets.",
      );
    }

    // Caller permissions must cover every permission requested inside called jobs.
    const callerPerms = new Map(defaultPerms);
    for (const [k, v] of parseWorkflowPermissions(caller.block)) {
      callerPerms.set(k, v);
    }
    const reusableDefaultPerms = parseWorkflowPermissions(
      extractYamlTopLevelSection(reusable!.source, "permissions"),
    );
    for (const innerJob of extractDirectJobEntries(reusable!.source)) {
      const innerPerms = new Map(reusableDefaultPerms);
      for (const [k, v] of parseWorkflowPermissions(innerJob.block)) {
        innerPerms.set(k, v);
      }
      for (const [scope, level] of innerPerms) {
        const callerLevel = callerPerms.get(scope) ?? "none";
        expect(
          SECRET_PERMISSION_LEVELS.get(callerLevel) ?? -1,
          `${caller.id} permission ${scope} >= ${reusableName}/${innerJob.id}`,
        ).toBeGreaterThanOrEqual(SECRET_PERMISSION_LEVELS.get(level) ?? 99);
      }
    }

    // Every downstream output consumed from this caller job must be declared.
    const declaredOutputs = new Set(
      parseWorkflowCallBlock(reusable!.source, "outputs"),
    );
    const outputRefPattern = new RegExp(
      `needs(?:\\.${caller.id}|\\['${caller.id}'\\])\\.outputs\\.([a-z0-9_-]+)`,
      "gu",
    );
    for (const match of graph.entry.source.matchAll(outputRefPattern)) {
      expect(
        declaredOutputs.has(match[1]),
        `${reusableName} must declare output ${match[1]}`,
      ).toBe(true);
    }
  }
}

function namedStepBlock(source: string, name: string) {
  const start = source.indexOf(`\n      - name: ${name}\n`);
  expect(start, name).toBeGreaterThanOrEqual(0);
  const end = source.indexOf("\n      - name:", start + 1);
  return source.slice(start, end < 0 ? source.length : end);
}

function expectExactLine(source: string, line: string) {
  expect(
    source.split(/\r?\n/).filter((candidate) => candidate === line),
  ).toEqual([line]);
}

type WindowsReleaseMatrixRow = {
  runner?: string;
  target_group: string;
  architecture: string;
  rust_target?: string;
};

type WindowsReleaseMatrixContract = {
  job: string;
  nextJob: string;
  rows: readonly WindowsReleaseMatrixRow[];
};

const WINDOWS_RELEASE_MATRIX_CONTRACTS = [
  {
    job: "build-windows",
    nextJob: "prove-windows-preflight",
    rows: [
      {
        runner: "windows-2025",
        target_group: "windows-x64",
        architecture: "x64",
        rust_target: "x86_64-pc-windows-msvc",
      },
      {
        runner: "windows-11-vs2026-arm",
        target_group: "windows-arm64",
        architecture: "arm64",
        rust_target: "aarch64-pc-windows-msvc",
      },
    ],
  },
  {
    job: "prove-windows-preflight",
    nextJob: "sign-windows-formal",
    rows: [
      {
        runner: "windows-2025",
        target_group: "windows-x64",
        architecture: "x64",
      },
      {
        runner: "windows-11-vs2026-arm",
        target_group: "windows-arm64",
        architecture: "arm64",
      },
    ],
  },
  {
    job: "sign-windows-formal",
    nextJob: "seal-windows-formal",
    rows: [
      {
        target_group: "windows-x64",
        architecture: "x64",
      },
      {
        target_group: "windows-arm64",
        architecture: "arm64",
      },
    ],
  },
  {
    job: "seal-windows-formal",
    nextJob: "admit-offline-windows-formal",
    rows: [
      {
        runner: "windows-2025",
        target_group: "windows-x64",
        architecture: "x64",
      },
      {
        runner: "windows-11-vs2026-arm",
        target_group: "windows-arm64",
        architecture: "arm64",
      },
    ],
  },
] as const satisfies readonly WindowsReleaseMatrixContract[];

function windowsReleaseMatrixRows(
  source: string | ReleaseWorkflowGraph,
  contract: WindowsReleaseMatrixContract,
): Array<Record<string, string>> {
  const job = workflowJobBlock(source, contract.job, contract.nextJob);
  const marker = "\n      matrix:\n        include:\n";
  const matrixStart = job.indexOf(marker);
  expect(matrixStart, `${contract.job} matrix`).toBeGreaterThanOrEqual(0);

  const remainder = job.slice(matrixStart + marker.length);
  const matrixEnd = remainder.search(/^    [a-z][a-z0-9_-]*:\s*$/mu);
  expect(matrixEnd, `${contract.job} matrix boundary`).toBeGreaterThan(0);
  const lines = remainder.slice(0, matrixEnd).trimEnd().split("\n");
  const rows: Array<Record<string, string>> = [];
  let current: Record<string, string> | undefined;

  for (const line of lines) {
    const rowStart = /^          - ([a-z][a-z0-9_]*): (\S.*)$/u.exec(line);
    const field = /^            ([a-z][a-z0-9_]*): (\S.*)$/u.exec(line);
    const match = rowStart ?? field;
    if (!match || (!rowStart && !current)) {
      throw new Error(
        `${contract.job} matrix contains an unsupported row: ${line}`,
      );
    }
    if (rowStart) {
      current = {};
      rows.push(current);
    }
    if (Object.prototype.hasOwnProperty.call(current, match[1])) {
      throw new Error(`${contract.job} matrix row repeats field ${match[1]}`);
    }
    current![match[1]] = match[2];
  }

  return rows;
}

function assertExactWindowsReleaseMatrices(
  source: string | ReleaseWorkflowGraph,
): void {
  for (const contract of WINDOWS_RELEASE_MATRIX_CONTRACTS) {
    expect(windowsReleaseMatrixRows(source, contract), contract.job).toEqual(
      contract.rows,
    );
  }
}

function mutateReleaseJob(
  source: string | ReleaseWorkflowGraph,
  contract: WindowsReleaseMatrixContract,
  mutate: (job: string) => string,
): string | ReleaseWorkflowGraph {
  const job = workflowJobBlock(source, contract.job, contract.nextJob);
  const mutated = mutate(job);
  expect(mutated, `${contract.job} mutation`).not.toBe(job);
  if (typeof source === "string") {
    return source.replace(job, () => mutated);
  }
  const files = source.files.map((file) =>
    file.source.includes(job)
      ? { ...file, source: file.source.replace(job, () => mutated) }
      : file,
  );
  const reusables = new Map<string, WorkflowFile>();
  for (const file of files.slice(1)) {
    reusables.set(file.name, file);
  }
  return {
    entry: files[0],
    reusables,
    files,
    combined: files.map((file) => file.source).join("\n"),
  };
}

function replaceInJob(
  graph: ReleaseWorkflowGraph,
  jobId: string,
  target: string,
  replacement: string,
): ReleaseWorkflowGraph {
  const jobBlock = workflowJobBlock(graph, jobId);
  expect(jobBlock, `${jobId} contains target`).toContain(target);
  const mutatedJob = jobBlock.replace(target, replacement);
  const files = graph.files.map((file) =>
    file.source.includes(jobBlock)
      ? { ...file, source: file.source.replace(jobBlock, () => mutatedJob) }
      : file,
  );
  const reusables = new Map<string, WorkflowFile>();
  for (const file of files.slice(1)) {
    reusables.set(file.name, file);
  }
  return {
    entry: files[0],
    reusables,
    files,
    combined: files.map((file) => file.source).join("\n"),
  };
}

function replaceInGraph(
  graph: ReleaseWorkflowGraph,
  target: string,
  replacement: string,
): ReleaseWorkflowGraph {
  let replaced = false;
  const files = graph.files.map((file) => {
    if (!replaced && file.source.includes(target)) {
      replaced = true;
      return { ...file, source: file.source.replace(target, replacement) };
    }
    return file;
  });
  const reusables = new Map<string, WorkflowFile>();
  for (const file of files.slice(1)) {
    reusables.set(file.name, file);
  }
  return {
    entry: files[0],
    reusables,
    files,
    combined: files.map((file) => file.source).join("\n"),
  };
}

function swapFirstPair(source: string, left: string, right: string): string {
  const placeholder = "__fyagent_matrix_swap__";
  return source
    .replace(left, placeholder)
    .replace(right, left)
    .replace(placeholder, right);
}

const EXPECTED_RELEASE_JOB_IDS = [
  "eligibility",
  "build-windows",
  "prove-windows-preflight",
  "sign-windows-formal",
  "seal-windows-formal",
  "admit-offline-windows-formal",
  "build-macos",
  "pin-release-build-inputs",
  "verify-assets",
  "attest",
  "publish",
] as const;

const ATTEST_JOB_IF_LINE = "    if: ${{ !cancelled() }}";
const PUBLISH_JOB_IF_LINE =
  "    if: ${{ !cancelled() && (github.event_name == 'push' || github.event_name == 'workflow_dispatch') && needs.eligibility.result == 'success' && needs.eligibility.outputs.release_mode == 'formal' && needs.attest.result == 'success' }}";
const REUSABLE_PUBLISH_JOB_IF_LINE =
  "    if: ${{ !cancelled() && (github.event_name == 'push' || github.event_name == 'workflow_dispatch') && inputs.eligibility_result == 'success' && inputs.release_mode == 'formal' && needs.attest.result == 'success' }}";
const ATTEST_PREREQUISITE_STEP = `      - name: Require successful attestation prerequisites
        shell: bash
        env:
          ELIGIBILITY_RESULT: \${{ needs.eligibility.result }}
          VERIFY_ASSETS_RESULT: \${{ needs['verify-assets'].result }}
        run: |
          set -euo pipefail
          if [ "$ELIGIBILITY_RESULT" != "success" ] || [ "$VERIFY_ASSETS_RESULT" != "success" ]; then
            echo "Attestation prerequisites were not successful: eligibility=$ELIGIBILITY_RESULT verify-assets=$VERIFY_ASSETS_RESULT" >&2
            exit 1
          fi`;
const REUSABLE_ATTEST_PREREQUISITE_STEP = `      - name: Require successful attestation prerequisites
        shell: bash
        env:
          ELIGIBILITY_RESULT: \${{ inputs.eligibility_result }}
          VERIFY_ASSETS_RESULT: \${{ inputs.verify_assets_result }}
        run: |
          set -euo pipefail
          if [ "$ELIGIBILITY_RESULT" != "success" ] || [ "$VERIFY_ASSETS_RESULT" != "success" ]; then
            echo "Attestation prerequisites were not successful: eligibility=$ELIGIBILITY_RESULT verify-assets=$VERIFY_ASSETS_RESULT" >&2
            exit 1
          fi`;
const RAW_WINDOWS_SETUP_ICON_GATE_STEP = `- name: Verify raw Windows setup embeds the canonical FyAgent icon
        shell: pwsh
        run: |
          $ErrorActionPreference = 'Stop'
          node scripts/release/verify-windows-setup-icon.mjs \`
            $env:FYAGENT_WINDOWS_RAW_ASSET \`
            src-tauri/icons/icon.ico
          if ($LASTEXITCODE -ne 0) {
            throw "Raw Windows setup icon verification failed with exit code $LASTEXITCODE"
          }`;
const SEALED_WINDOWS_SETUP_ICON_GATE_LINES = [
  '          node scripts/release/verify-windows-setup-icon.mjs "installers/FyAgent-$APP_VERSION-Windows-x64-setup.exe" src-tauri/icons/icon.ico',
  '          node scripts/release/verify-windows-setup-icon.mjs "installers/FyAgent-$APP_VERSION-Windows-arm64-setup.exe" src-tauri/icons/icon.ico',
] as const;

type TailJobResult = "failure" | "skipped" | "success";

type ReleaseTailGateInput = {
  cancelled: boolean;
  eligibilityResult: TailJobResult;
  eventName: "push" | "workflow_dispatch";
  mode: "formal" | "preflight";
  verifyAssetsResult: TailJobResult;
};

function releaseTailGateOutcome(input: ReleaseTailGateInput) {
  const attestRuns = !input.cancelled;
  const attestResult: TailJobResult = !attestRuns
    ? "skipped"
    : input.eligibilityResult === "success" &&
        input.verifyAssetsResult === "success"
      ? "success"
      : "failure";
  const publishRuns =
    !input.cancelled &&
    (input.eventName === "push" || input.eventName === "workflow_dispatch") &&
    input.eligibilityResult === "success" &&
    input.mode === "formal" &&
    attestResult === "success";

  return { attestResult, attestRuns, publishRuns };
}

function assertReleaseTailStatusGates(
  workflow: string | ReleaseWorkflowGraph,
) {
  const isModular =
    typeof workflow !== "string" &&
    workflow.reusables.has("_reusable-publish.yml");
  const attest = workflowJobBlock(workflow, "attest");
  const publish = workflowJobBlock(workflow, "publish");

  const expectedPublishIf = isModular
    ? REUSABLE_PUBLISH_JOB_IF_LINE
    : PUBLISH_JOB_IF_LINE;
  const expectedPrerequisiteStep = isModular
    ? REUSABLE_ATTEST_PREREQUISITE_STEP
    : ATTEST_PREREQUISITE_STEP;

  const exactLineCount = (block: string, line: string) =>
    block.split("\n").filter((candidate) => candidate === line).length;
  if (exactLineCount(attest, ATTEST_JOB_IF_LINE) !== 1) {
    throw new Error("attest must have exactly one explicit !cancelled() gate");
  }
  if (exactLineCount(publish, expectedPublishIf) !== 1) {
    throw new Error(
      "publish must bind !cancelled(), a supported formal event, eligibility success, and attestation success",
    );
  }

  const stepsIndex = attest.indexOf("\n    steps:\n");
  const firstStepIndex = attest.indexOf("\n      - name:", stepsIndex);
  const prerequisiteIndex = attest.indexOf(
    "\n      - name: Require successful attestation prerequisites\n",
    stepsIndex,
  );
  if (stepsIndex < 0 || firstStepIndex !== prerequisiteIndex) {
    throw new Error(
      "attest must fail closed on direct needs in its first step",
    );
  }
  if (!attest.includes(expectedPrerequisiteStep)) {
    throw new Error(
      "attest prerequisite step must require eligibility and verify-assets success",
    );
  }
}

function assertWindowsSetupIconGates(
  workflow: string | ReleaseWorkflowGraph,
) {
  const combined =
    typeof workflow === "string" ? workflow : workflow.combined;
  const windowsBuild = workflowJobBlock(workflow, "build-windows");
  const rawIconGate = namedStepBlock(
    windowsBuild,
    "Verify raw Windows setup embeds the canonical FyAgent icon",
  );
  if (rawIconGate.trim() !== RAW_WINDOWS_SETUP_ICON_GATE_STEP) {
    throw new Error(
      "each raw Windows setup must pass the exact fail-closed canonical PE icon gate",
    );
  }

  const verify = workflowJobBlock(workflow, "verify-assets");
  const aggregate = namedStepBlock(
    verify,
    "Verify exact three installers and generate three machine-readable subjects",
  );
  const aggregateLines = aggregate.split("\n");
  if (
    (aggregate.match(/verify-windows-setup-icon\.mjs/gu) ?? []).length !== 2 ||
    aggregateLines.filter((line) => line === "          set -euo pipefail")
      .length !== 1 ||
    SEALED_WINDOWS_SETUP_ICON_GATE_LINES.some(
      (requiredLine) =>
        aggregateLines.filter((line) => line === requiredLine).length !== 1,
    ) ||
    /(?:\|\||;)\s*(?:true|:)\b|\bset\s+\+(?:e|o\s+errexit)\b/iu.test(aggregate)
  ) {
    throw new Error(
      "both sealed Windows setups must pass exact fail-closed canonical PE icon gates before attestation",
    );
  }
  if (
    (combined.match(/scripts\/release\/verify-windows-setup-icon\.mjs/gu) ?? [])
      .length !== 3
  ) {
    throw new Error(
      "Release must invoke the Windows setup PE icon verifier exactly three times",
    );
  }
}

function releaseWorkflowJobIds(workflow: string): string[] {
  const jobsStart = workflow.indexOf("\njobs:\n");
  if (jobsStart < 0) {
    throw new Error("release workflow has no jobs mapping");
  }

  // GitHub job IDs may start with a letter or underscore and may otherwise
  // contain alphanumeric characters, hyphens, and underscores. YAML permits
  // those keys in plain, single-quoted, or double-quoted form. Fail closed on
  // any other direct jobs key syntax instead of silently omitting an escaped
  // or inline YAML spelling from the topology comparison.
  const jobIds: string[] = [];
  for (const line of workflow.slice(jobsStart).split("\n")) {
    if (!/^  \S/u.test(line) || /^  #/u.test(line)) continue;
    const match =
      /^  (?:(?<plain>[A-Za-z_][A-Za-z0-9_-]*)|'(?<single>[A-Za-z_][A-Za-z0-9_-]*)'|"(?<double>[A-Za-z_][A-Za-z0-9_-]*)"):$/u.exec(
        line,
      );
    if (!match) {
      throw new Error(`unsupported Release job key syntax: ${line.trim()}`);
    }
    jobIds.push(
      String(
        match.groups?.plain ?? match.groups?.single ?? match.groups?.double,
      ),
    );
  }
  return jobIds;
}

function releaseWorkflowRunScripts(workflow: string): string[] {
  const lines = workflow.split("\n");
  const scripts: string[] = [];
  const jobsIndex = lines.indexOf("jobs:");
  if (jobsIndex < 0) {
    throw new Error("release workflow has no jobs mapping");
  }
  const allowedInlineScripts = new Set([
    "pnpm install --frozen-lockfile",
    "node scripts/release/verify-windows-nsis-contract.mjs",
    "pnpm tauri build --target universal-apple-darwin --bundles app",
    'node scripts/release/verify-release-files.mjs subjects verified-subjects "$APP_VERSION"',
    "node scripts/ci/verify-toolchain.mjs --emit-github-output",
    "uv sync --locked --group dmg-layout",
  ]);

  for (let index = 0; index < lines.length; index += 1) {
    if (
      index > jobsIndex &&
      /^ {6}-\s/u.test(lines[index]) &&
      !/^ {6}- name:\s+\S/u.test(lines[index])
    ) {
      throw new Error(
        `unsupported Release step sequence item syntax: ${lines[index].trim()}`,
      );
    }

    const directMapping = /^ {8}\S/u.test(lines[index]);
    const canonicalDirectMapping =
      /^ {8}(?:[A-Za-z_][A-Za-z0-9_-]*|'[A-Za-z_][A-Za-z0-9_-]*'|"[A-Za-z_][A-Za-z0-9_-]*")\s*:/u.test(
        lines[index],
      );
    if (
      directMapping &&
      lines[index].includes(":") &&
      !canonicalDirectMapping
    ) {
      throw new Error(
        `unsupported Release direct mapping key syntax: ${lines[index].trim()}`,
      );
    }

    const run = /^(\s*)(?:run|'run'|"run")\s*:\s*(.*)$/u.exec(lines[index]);
    if (!run) continue;

    const scalar = run[2];
    const blockScalar =
      /^[|>](?:(?:[+-][1-9]?)|(?:[1-9][+-]?))?(?:[ \t]+#.*)?[ \t]*$/u.test(
        scalar,
      );
    if (!blockScalar) {
      if (/^[|>]/u.test(scalar)) {
        throw new Error(
          `unsupported Release run block scalar syntax: ${lines[index].trim()}`,
        );
      }
      const inlineScript = scalar.trim();
      if (!allowedInlineScripts.has(inlineScript)) {
        throw new Error(
          `unsupported Release inline run scalar: ${lines[index].trim()}`,
        );
      }
      scripts.push(inlineScript);
      continue;
    }

    const indentation = run[1].length;
    const scriptLines: string[] = [];
    for (index += 1; index < lines.length; index += 1) {
      const line = lines[index];
      if (
        line.trim() !== "" &&
        line.length - line.trimStart().length <= indentation
      ) {
        index -= 1;
        break;
      }
      scriptLines.push(line);
    }
    scripts.push(scriptLines.join("\n"));
  }

  return scripts;
}

function assertReleaseWorkflowDoesNotExecuteInstallers(
  workflowOrGraph: string | ReleaseWorkflowGraph,
) {
  const files =
    typeof workflowOrGraph === "string"
      ? [{ name: "release.yml", source: workflowOrGraph }]
      : workflowOrGraph.files;
  const combined =
    typeof workflowOrGraph === "string"
      ? workflowOrGraph
      : workflowOrGraph.combined;
  const jobIds = expandWorkflowJobs(workflowOrGraph).map((entry) => entry.id);
  if (
    JSON.stringify([...jobIds].sort()) !==
    JSON.stringify([...EXPECTED_RELEASE_JOB_IDS].sort())
  ) {
    throw new Error(`unexpected Release job topology: ${jobIds.join(", ")}`);
  }

  const allowedPowerShellCallOperators = [
    /^\s*\$evidenceJson\s*=\s*&\s+\.\/scripts\/release\/windows-signing-evidence\.ps1\s+`\s*$/u,
    /^\s*&\s+node\s+@commonArguments\s+--mode\s+unsigned\s*$/u,
    /^\s*&\s+node\s+@commonArguments\s+`\s*$/u,
  ];
  const forbiddenRunScriptLaunches = [
    {
      name: "Windows lifecycle diagnostic",
      pattern: /verify-windows-nsis-lifecycle\.ps1/iu,
    },
    {
      name: "Start-Process",
      pattern: /(^\s*|[;|]\s*)Start-Process\b/iu,
    },
    {
      name: "cmd command shell",
      pattern: /^\s*(?:&\s*)?cmd(?:\.exe)?\s+\/c\b/iu,
    },
    {
      name: "dynamic variable command",
      pattern:
        /^\s*\$(?:env:)?[A-Za-z_][A-Za-z0-9_]*\s+(?:["']?\/S\b|["']?\/D=|["']?_\?=)/iu,
    },
    {
      name: "direct executable command",
      pattern: /^\s*(?:["'][^"'\r\n]+\.exe["']|[^\s#"']+\.exe)(?:\s|$)/iu,
    },
  ];

  for (const file of files) {
    for (const script of releaseWorkflowRunScripts(file.source)) {
      for (const line of script.split("\n")) {
        for (const { name, pattern } of forbiddenRunScriptLaunches) {
          if (pattern.test(line)) {
            throw new Error(
              `Release workflow must not execute installers via ${name}: ${line.trim()}`,
            );
          }
        }

        if (
          /(^|[=\s])&\s+/u.test(line) &&
          !allowedPowerShellCallOperators.some((pattern) => pattern.test(line))
        ) {
          throw new Error(
            `Release workflow contains a non-allowlisted PowerShell call operator: ${line.trim()}`,
          );
        }
      }
    }
  }

  if (/verify-windows-nsis-lifecycle\.ps1/iu.test(combined)) {
    throw new Error(
      "Release workflow must not reference the Windows lifecycle diagnostic",
    );
  }
}

function createBuildInputFixture(version: string) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fyagent-release-pin-"));
  temporaryRoots.push(root);
  const installerNames = expectedInstallerNames(version);
  const artifacts: Array<
    | { name: string; files: readonly number[] }
    | { name: string; metadata: string }
  > = [
    ...(["windows-x64", "windows-arm64"] as const).map((target) => ({
      name: `raw-${target}`,
      files: EXPECTED_INSTALLERS_BY_TARGET[target],
    })),
    {
      name: "installers-macos-universal",
      files: EXPECTED_INSTALLERS_BY_TARGET["macos-universal"],
    },
    ...EXPECTED_TARGETS.map(({ targetGroup }) => ({
      name: `metadata-${targetGroup}`,
      metadata: `${targetGroup}.json`,
    })),
  ];
  for (const artifact of artifacts) {
    const artifactRoot = path.join(root, artifact.name);
    fs.mkdirSync(artifactRoot);
    if ("files" in artifact) {
      for (const index of artifact.files) {
        const name = installerNames[index];
        fs.writeFileSync(
          path.join(artifactRoot, name),
          `fixture:${artifact.name}:${name}`,
        );
      }
    } else {
      fs.writeFileSync(
        path.join(artifactRoot, artifact.metadata),
        `${JSON.stringify({ artifact: artifact.name })}\n`,
      );
    }
  }
  return root;
}

function writeFakeCodesignTools(root: string) {
  const binRoot = path.join(root, "bin");
  fs.mkdirSync(binRoot);
  fs.writeFileSync(
    path.join(binRoot, "codesign"),
    `#!/usr/bin/env bash
set -euo pipefail
printf '%s\\n' "$*" >> "$FYAGENT_FAKE_CODESIGN_LOG"
target=""
for target in "$@"; do
  :
done
if [[ "$target" == *system-commit-helper* ]]; then
  mode="\${FYAGENT_FAKE_HELPER_MODE:-accepted}"
  identifier='com.fyagent.desktop.system-commit-helper'
  executable='com.fyagent.desktop.system-commit-helper'
elif [[ "$target" == *libFyAgentPrivilegedClient* ]]; then
  mode="\${FYAGENT_FAKE_CLIENT_MODE:-\${FYAGENT_FAKE_HELPER_MODE:-accepted}}"
  identifier='libFyAgentPrivilegedClient.dylib'
  executable='libFyAgentPrivilegedClient.dylib'
else
  mode="$FYAGENT_FAKE_MODE"
  identifier='com.fyagent.desktop'
  executable='FyAgent'
fi
if [ "$1" = '--display' ]; then
  case "$mode" in
    adhoc)
      printf '%s\\n' \\
        "Executable=$executable" \\
        "Identifier=$identifier" \\
        'CodeDirectory v=20400 size=1 flags=0x2(adhoc) hashes=1+0 location=embedded' \\
        'Signature=adhoc' \\
        'TeamIdentifier=not set' \\
        'Sealed Resources version=2 rules=13 files=4'
      ;;
    linker)
      printf '%s\\n' \\
        "Executable=$executable" \\
        "Identifier=$identifier" \\
        'CodeDirectory v=20500 size=1 flags=0x12000(runtime,linker-signed) hashes=1+0 location=embedded' \\
        'Authority=Developer ID Application: William Wang (HY446996QX)' \\
        'TeamIdentifier=HY446996QX' \\
        'Timestamp=20 Aug 2026 at 00:00:00' \\
        'Sealed Resources version=2 rules=13 files=4'
      ;;
    team)
      printf '%s\\n' \\
        "Executable=$executable" \\
        "Identifier=$identifier" \\
        'CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+0 location=embedded' \\
        'Authority=Developer ID Application: William Wang (HY446996QX)' \\
        'TeamIdentifier=ABCDE12345' \\
        'Timestamp=20 Aug 2026 at 00:00:00' \\
        'Sealed Resources version=2 rules=13 files=4'
      ;;
    timestamp)
      printf '%s\\n' \\
        "Executable=$executable" \\
        "Identifier=$identifier" \\
        'CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+0 location=embedded' \\
        'Authority=Developer ID Application: William Wang (HY446996QX)' \\
        'TeamIdentifier=HY446996QX' \\
        'Timestamp=none' \\
        'Sealed Resources version=2 rules=13 files=4'
      ;;
    unsealed)
      printf '%s\\n' \\
        "Executable=$executable" \\
        "Identifier=$identifier" \\
        'CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+0 location=embedded' \\
        'Authority=Developer ID Application: William Wang (HY446996QX)' \\
        'TeamIdentifier=HY446996QX' \\
        'Timestamp=20 Aug 2026 at 00:00:00' \\
        'Sealed Resources=none'
      ;;
    authority)
      printf '%s\\n' \\
        "Executable=$executable" \\
        "Identifier=$identifier" \\
        'CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+0 location=embedded' \\
        'Authority=Apple Development: Example' \\
        'TeamIdentifier=HY446996QX' \\
        'Timestamp=20 Aug 2026 at 00:00:00' \\
        'Sealed Resources version=2 rules=13 files=4'
      ;;
    *)
      printf '%s\\n' \\
        "Executable=$executable" \\
        "Identifier=$identifier" \\
        'CodeDirectory v=20500 size=1 flags=0x10000(runtime) hashes=1+0 location=embedded' \\
        'Authority=Developer ID Application: William Wang (HY446996QX)' \\
        'Authority=Developer ID Certification Authority' \\
        'Authority=Apple Root CA' \\
        'TeamIdentifier=HY446996QX' \\
        'Timestamp=20 Aug 2026 at 00:00:00' \\
        'Sealed Resources version=2 rules=13 files=4'
      ;;
  esac
  exit 0
fi
if [ "$1" = '--verify' ]; then
  if [[ "$target" == *system-commit-helper* ]] || [[ "$target" == *libFyAgentPrivilegedClient* ]]; then
    [ "\${FYAGENT_FAKE_HELPER_MODE:-accepted}" != verify-fail ]
  else
    [ "$FYAGENT_FAKE_MODE" != verify-fail ]
  fi
  exit
fi
exit 2
`,
    { mode: 0o755 },
  );
  fs.writeFileSync(
    path.join(binRoot, "xcrun"),
    `#!/usr/bin/env bash
[ "$FYAGENT_FAKE_MODE" != not-stapled ]
`,
    { mode: 0o755 },
  );
  fs.writeFileSync(
    path.join(binRoot, "lipo"),
    `#!/usr/bin/env bash
set -euo pipefail
if [ "\${1:-}" = '-archs' ]; then
  case "\${FYAGENT_FAKE_LIPO_MODE:-universal}" in
    arm64-only) printf 'arm64\\n' ;;
    *) printf 'arm64 x86_64\\n' ;;
  esac
  exit 0
fi
exit 2
`,
    { mode: 0o755 },
  );
  fs.writeFileSync(
    path.join(binRoot, "otool"),
    `#!/usr/bin/env bash
set -euo pipefail
case "\${1:-}" in
  -L)
    printf '%s\\n' \\
      "\${2}:" \\
      $'\\t@rpath/libFyAgentPrivilegedClient.dylib (compatibility version 1.0.0, current version 1.0.0)'
    ;;
  -l)
    printf '%s\\n' \\
      'Load command 1' \\
      '          cmd LC_RPATH' \\
      '      cmdsize 48' \\
      '         path @executable_path/../Frameworks (offset 12)'
    ;;
  *) exit 2 ;;
esac
`,
    { mode: 0o755 },
  );
  fs.writeFileSync(
    path.join(binRoot, "PlistBuddy"),
    `#!/usr/bin/env bash
set -euo pipefail
[ "\${1:-}" = '-c' ] || exit 2
[ "\${2:-}" = 'Print :CFBundleExecutable' ] || exit 2
printf 'FyAgent\\n'
`,
    { mode: 0o755 },
  );
  return binRoot;
}

function plantMacAppLayout(appPath: string) {
  const contents = path.join(appPath, "Contents");
  const macos = path.join(contents, "MacOS");
  fs.mkdirSync(macos, { recursive: true });
  fs.writeFileSync(
    path.join(contents, "Info.plist"),
    `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>FyAgent</string>
  <key>CFBundleIdentifier</key><string>com.fyagent.desktop</string>
  <key>CFBundleShortVersionString</key><string>0.4.2</string>
  <key>CFBundleVersion</key><string>0.4.2</string>
</dict>
</plist>
`,
  );
  fs.writeFileSync(path.join(macos, "FyAgent"), "fake-main-executable");
}

function plantPrivilegedHelper(
  appPath: string,
  state: "present" | "absent" | "no-label" | "extra-helper" = "present",
) {
  if (state === "absent") return;
  fs.mkdirSync(path.join(appPath, "Contents", "Library", "LaunchServices"), {
    recursive: true,
  });
  fs.mkdirSync(path.join(appPath, "Contents", "Frameworks"), {
    recursive: true,
  });
  const helperBody =
    state === "no-label"
      ? "fake-helper-without-mach-service"
      : `fake-helper ${PRIVILEGED_HELPER_IDENTIFIER} MachServices`;
  fs.writeFileSync(path.join(appPath, PRIVILEGED_HELPER_RELPATH), helperBody);
  fs.writeFileSync(
    path.join(appPath, PRIVILEGED_CLIENT_RELPATH),
    "fake-client",
  );
  if (state === "extra-helper") {
    fs.writeFileSync(
      path.join(
        appPath,
        "Contents",
        "Library",
        "LaunchServices",
        "unexpected-helper",
      ),
      "unexpected",
    );
  }
}

function runMacSignedAppVerifier(
  mode: string,
  extraArgs: string[] = [],
  options: {
    helper?: "present" | "absent" | "no-label" | "extra-helper";
    env?: NodeJS.ProcessEnv;
  } = {},
) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fyagent-macos-signed-"));
  temporaryRoots.push(root);
  const appPath = path.join(root, "FyAgent.app");
  const callLog = path.join(root, "codesign.log");
  const binRoot = writeFakeCodesignTools(root);
  fs.mkdirSync(appPath);
  plantMacAppLayout(appPath);
  plantPrivilegedHelper(appPath, options.helper ?? "present");
  const result = spawnSync(
    resolveBashExecutable(),
    [MACOS_SIGNED_APP_VERIFIER, ...extraArgs, appPath],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        FYAGENT_FAKE_CODESIGN_LOG: callLog,
        FYAGENT_FAKE_MODE: mode,
        PATH: `${binRoot}:${process.env.PATH ?? ""}`,
        ...options.env,
      },
    },
  );
  return {
    ...result,
    stderr: result.stderr,
    calls: fs.existsSync(callLog) ? read(callLog).trim().split("\n") : [],
  };
}

function runMacPrivilegedHelperVerifier(
  extraArgs: string[] = [],
  options: {
    helper?: "present" | "absent" | "no-label" | "extra-helper";
    env?: NodeJS.ProcessEnv;
  } = {},
) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fyagent-macos-helper-"));
  temporaryRoots.push(root);
  const appPath = path.join(root, "FyAgent.app");
  const callLog = path.join(root, "codesign.log");
  const binRoot = writeFakeCodesignTools(root);
  fs.mkdirSync(appPath);
  plantMacAppLayout(appPath);
  plantPrivilegedHelper(appPath, options.helper ?? "present");
  const result = spawnSync(
    resolveBashExecutable(),
    [MACOS_PRIVILEGED_HELPER_VERIFIER, ...extraArgs, appPath],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        FYAGENT_FAKE_CODESIGN_LOG: callLog,
        FYAGENT_FAKE_MODE: "accepted",
        PATH: `${binRoot}:${process.env.PATH ?? ""}`,
        ...options.env,
      },
    },
  );
  return {
    ...result,
    calls: fs.existsSync(callLog) ? read(callLog).trim().split("\n") : [],
  };
}

function runEmbedPrivilegedHelper(
  env: NodeJS.ProcessEnv = {},
  appExists = true,
) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fyagent-macos-embed-"));
  temporaryRoots.push(root);
  const appPath = path.join(root, "FyAgent.app");
  const artifactRoot = path.join(root, "artifacts");
  fs.mkdirSync(artifactRoot, { recursive: true });
  if (appExists) {
    fs.mkdirSync(path.join(appPath, "Contents"), { recursive: true });
  }
  const result = spawnSync(
    resolveBashExecutable(),
    [MACOS_PRIVILEGED_HELPER_EMBED, appPath],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        FYAGENT_PRIVILEGED_ARTIFACT_ROOT: artifactRoot,
        ...env,
      },
    },
  );
  return { ...result, root, appPath };
}

function runMacSignedDmgVerifier(mode: string) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "fyagent-macos-dmg-"));
  temporaryRoots.push(root);
  const dmgPath = path.join(root, "FyAgent-0.4.1-macOS.dmg");
  const callLog = path.join(root, "codesign.log");
  const binRoot = writeFakeCodesignTools(root);
  fs.writeFileSync(dmgPath, "fake-dmg");
  const result = spawnSync(
    resolveBashExecutable(),
    [MACOS_SIGNED_DMG_VERIFIER, dmgPath],
    {
      encoding: "utf8",
      env: {
        ...process.env,
        FYAGENT_FAKE_CODESIGN_LOG: callLog,
        FYAGENT_FAKE_MODE: mode,
        PATH: `${binRoot}:${process.env.PATH ?? ""}`,
      },
    },
  );
  return {
    ...result,
    calls: fs.existsSync(callLog) ? read(callLog).trim().split("\n") : [],
  };
}

function runMacNotarization(scenario: string) {
  const root = fs.mkdtempSync(
    path.join(os.tmpdir(), "fyagent-notary-sequence-"),
  );
  temporaryRoots.push(root);
  const state = path.join(root, "fyagent-macos-signing");
  const app = path.join(root, "FyAgent.app");
  const dmg = path.join(root, "FyAgent.dmg");
  const log = path.join(root, "calls.log");
  const pythonLog = path.join(root, "python-calls.jsonl");
  const pythonBridge = path.join(root, "python-bridge.py");
  for (const directory of [state, app]) fs.mkdirSync(directory);
  fs.writeFileSync(path.join(state, "signing.keychain-db"), "fixture");
  fs.writeFileSync(
    path.join(state, "state.env"),
    'KEYCHAIN_PATH="$STATE_DIR/signing.keychain-db"\nKEYCHAIN_PASSWORD=fixture-only\n',
  );
  if (process.platform === "win32") {
    fs.writeFileSync(
      pythonBridge,
      `import hashlib
import io
import json
import os
import pathlib
import sys
import time
import traceback

request = sys.stdin.buffer
response = sys.stdout.buffer
audit = open(os.environ["FYAGENT_FIXTURE_PYTHON_LOG"], "a", encoding="utf-8")

def read_frame():
    chunks = bytearray()
    while True:
        byte = request.read(1)
        if not byte:
            if chunks:
                raise EOFError("incomplete Python fixture request")
            return None
        if byte == b"\\0":
            return chunks.decode("utf-8")
        chunks.extend(byte)

while (count := read_frame()) is not None:
    arguments = [read_frame() for _ in range(int(count))]
    source = read_frame()
    if source is None or any(argument is None for argument in arguments):
        raise EOFError("incomplete Python fixture request")
    if not arguments or arguments[0] != "-":
        raise ValueError("Python fixture only accepts real stdin snippets")
    stdout, stderr = io.StringIO(), io.StringIO()
    original_streams = sys.stdin, sys.stdout, sys.stderr
    original_argv = sys.argv
    exit_code = 0
    input_path = pathlib.Path(arguments[1])
    input_bytes = input_path.read_bytes() if input_path.is_file() else None
    started = time.perf_counter_ns()
    try:
        sys.argv = arguments
        # python - has consumed its source before executing the snippet.
        sys.stdin, sys.stdout, sys.stderr = io.StringIO(""), stdout, stderr
        namespace = {"__name__": "__main__", "__file__": "<stdin>", "__package__": None}
        exec(compile(source, "<stdin>", "exec"), namespace)
    except SystemExit as error:
        if error.code is None:
            exit_code = 0
        elif isinstance(error.code, int):
            exit_code = error.code
        else:
            print(error.code, file=stderr)
            exit_code = 1
    except BaseException as error:
        traceback.print_exc(file=stderr)
        exit_code = 130 if isinstance(error, KeyboardInterrupt) else 1
    finally:
        sys.stdin, sys.stdout, sys.stderr = original_streams
        sys.argv = original_argv
    record = {
        "processId": os.getpid(),
        "argv": arguments,
        "sourceSha256": hashlib.sha256(source.encode("utf-8")).hexdigest(),
        "inputSha256": hashlib.sha256(input_bytes).hexdigest() if input_bytes is not None else None,
        "exitCode": exit_code,
        "elapsedNs": time.perf_counter_ns() - started,
    }
    audit.write(json.dumps(record) + "\\n")
    if "FYAGENT_TRACE_LOG" in os.environ:
        with open(os.environ["FYAGENT_TRACE_LOG"], "a", encoding="utf-8") as trace:
            trace.write("python-fixture " + json.dumps(record) + "\\n")
    for frame in (str(exit_code), stdout.getvalue(), stderr.getvalue()):
        response.write(frame.encode("utf-8") + b"\\0")
    response.flush()
audit.close()
`,
    );
  } else if (isPosixTaskHost(process.platform)) {
    resolveNotaryFixturePython();
  } else {
    throw new Error(`Unsupported test host: ${process.platform}`);
  }
  // Execute the real Python snippets with the repository's locked interpreter,
  // rather than repeatedly invoking a WindowsApps python3 launcher.
  // Explicit returns and local variables retain each fake tool's process-local
  // exit behavior without forking a Bash subshell for every tool invocation.
  const fakeTools = `
security() { return 0; }
python3() { "$FYAGENT_FIXTURE_PYTHON" "$@"; }
ditto() {
[ "$#" -eq 5 ] && [ "$1" = -c ] && [ "$2" = -k ] && [ "$3" = --keepParent ] || return 1
[ -d "$4" ] || return 1
printf 'archive-app\\n' >> "$FYAGENT_FAKE_NOTARY_LOG" || return
printf 'signed-app-archive' > "$5" || return
}
xcrun() {
local kind status
case "$1 $2" in
  'notarytool submit')
    [ -f "$3" ] || return 1
    case "$3" in *.zip) kind=app ;; *.dmg) kind=dmg ;; *) return 2 ;; esac
    printf 'submit-%s\\n' "$kind" >> "$FYAGENT_FAKE_NOTARY_LOG" || return
    if [ "$FYAGENT_FAKE_NOTARY_SCENARIO" = missing-id ]; then printf '{}\\n' || return; else printf '{"id":"%s-id"}\\n' "$kind" || return; fi
    ;;
  'notarytool info')
    case "$3" in app-id) kind=app ;; dmg-id) kind=dmg ;; *) return 2 ;; esac
    status=Accepted
    if [ "$FYAGENT_FAKE_NOTARY_SCENARIO" = invalid ] || { [ "$kind" = dmg ] && [ "$FYAGENT_FAKE_NOTARY_SCENARIO" = dmg-invalid ]; }; then
      status=Invalid
    elif [ "$FYAGENT_FAKE_NOTARY_SCENARIO" = timeout ]; then
      status='In Progress'
    elif [ ! -f "$FYAGENT_FAKE_NOTARY_ROOT/polled-$kind" ]; then
      status='In Progress'
      : > "$FYAGENT_FAKE_NOTARY_ROOT/polled-$kind" || return
    fi
    printf 'info-%s-%s\\n' "$kind" "$status" >> "$FYAGENT_FAKE_NOTARY_LOG" || return
    if [ "$status" = Accepted ]; then : > "$FYAGENT_FAKE_NOTARY_ROOT/accepted-$kind" || return; fi
    printf '{"status":"%s"}\\n' "$status" || return
    ;;
  'notarytool log') printf 'denial-log\\n' >> "$FYAGENT_FAKE_NOTARY_LOG" || return ;;
  'stapler staple')
    case "$3" in *.app) kind=app ;; *.dmg) kind=dmg ;; *) return 2 ;; esac
    [ -f "$FYAGENT_FAKE_NOTARY_ROOT/accepted-$kind" ] || return 91
    printf 'staple-%s\\n' "$kind" >> "$FYAGENT_FAKE_NOTARY_LOG" || return
    if [ "$kind" = app ]; then : > "$3/.ticket" || return; fi
    ;;
  *) return 2 ;;
esac
}
export -f security python3 ditto xcrun
`;
  let windowsPythonBridge: string;
  if (process.platform === "win32") {
    windowsPythonBridge = `
# One real locked interpreter per fixture; each request executes the unchanged
# stdin source with fresh globals, argv and streams. No parsing result is cached.
export LC_ALL=C
coproc NOTARY_PYTHON { "$FYAGENT_FIXTURE_PYTHON" -u "$FYAGENT_FIXTURE_PYTHON_BRIDGE"; }
notary_python_pid="$NOTARY_PYTHON_PID"
python_reply_fd="\${NOTARY_PYTHON[0]}"
python_request_fd="\${NOTARY_PYTHON[1]}"
exec 7<&"$python_reply_fd" 8>&"$python_request_fd"
exec {python_reply_fd}<&- {python_request_fd}>&-
trap 'exec 8>&-; wait "$notary_python_pid"; exec 7<&-' EXIT
python3() {
  local source exit_code stdout stderr
  IFS= read -r -d '' source || true
  printf '%s\\0' "$#" "$@" "$source" >&8
  IFS= read -r -d '' exit_code <&7 || return 96
  IFS= read -r -d '' stdout <&7 || return 96
  IFS= read -r -d '' stderr <&7 || return 96
  printf '%s' "$stdout"
  printf '%s' "$stderr" >&2
  return "$exit_code"
}
# These adapters retain the real wall clock and the exact requested zero wait.
date() {
  if [ "$#" -eq 1 ] && [ "$1" = '+%s' ]; then printf '%(%s)T\\n' -1; else command date "$@"; fi
}
sleep() {
  if [ "$#" -eq 1 ] && [ "$1" = 0 ]; then return 0; else command sleep "$@"; fi
}
`;
  } else if (isPosixTaskHost(process.platform)) {
    windowsPythonBridge = "";
  } else {
    throw new Error(`Unsupported test host: ${process.platform}`);
  }
  const result = spawnSync(
    resolveBashExecutable(),
    [
      "-c",
      `
set -euo pipefail
${fakeTools}
notary_script="$1"
app_path="$2"
dmg_path="$3"
${windowsPythonBridge}
# Reuse only real command results for the same immutable path arguments.
archive_path="$RUNNER_TEMP/fyagent-macos-signing/app-notarization.zip"
fixture_script_dir="$(command dirname "$notary_script")"
fixture_app_name="$(command basename "$app_path")"
fixture_dmg_name="$(command basename "$dmg_path")"
fixture_archive_name="$(command basename "$archive_path")"
dirname() {
  if [ "$#" -eq 1 ] && [ "$1" = "$notary_script" ]; then printf '%s\\n' "$fixture_script_dir"; else command dirname "$@"; fi
}
basename() {
  if [ "$#" -eq 1 ]; then
    case "$1" in
      "$app_path") printf '%s\\n' "$fixture_app_name"; return ;;
      "$dmg_path") printf '%s\\n' "$fixture_dmg_name"; return ;;
      "$archive_path") printf '%s\\n' "$fixture_archive_name"; return ;;
    esac
  fi
  command basename "$@"
}
# Source the unchanged entry in isolated subshells, preserving its dispatch,
# errexit, and exit behavior without three fresh Bash executable launches.
invoke_notary() ( source "$notary_script" "$@"; )
invoke_notary notarize-app "$app_path"
invoke_notary staple-app "$app_path"
test -f "$app_path/.ticket"
printf 'package-ticketed-app\\n' >> "$FYAGENT_FAKE_NOTARY_LOG"
printf 'container-with-app-ticket' > "$dmg_path"
invoke_notary notarize-dmg "$dmg_path"
`,
      "notary-fixture",
      MACOS_DEVELOPER_ID,
      app,
      dmg,
    ],
    {
      encoding: "utf8",
      timeout: 10_000,
      env: {
        ...process.env,
        RUNNER_TEMP: root,
        FYAGENT_NOTARY_WAIT_SECONDS: scenario === "timeout" ? "0" : "5",
        FYAGENT_NOTARY_POLL_SECONDS: "0",
        FYAGENT_FAKE_NOTARY_ROOT: root,
        FYAGENT_FAKE_NOTARY_LOG: log,
        FYAGENT_FAKE_NOTARY_SCENARIO: scenario,
        FYAGENT_FIXTURE_PYTHON: resolveNotaryFixturePython(),
        FYAGENT_FIXTURE_PYTHON_BRIDGE: pythonBridge,
        FYAGENT_FIXTURE_PYTHON_LOG: pythonLog,
      },
    },
  );
  if (result.error) throw result.error;
  return {
    ...result,
    calls: fs.existsSync(log) ? read(log).trim().split("\n") : [],
    privateArchiveExists: fs.existsSync(
      path.join(state, "app-notarization.zip"),
    ),
    pythonCalls: fs.existsSync(pythonLog)
      ? read(pythonLog)
          .trim()
          .split("\n")
          .map(
            (line) =>
              JSON.parse(line) as {
                processId: number;
                argv: string[];
                sourceSha256: string;
                inputSha256: string | null;
                exitCode: number;
                elapsedNs: number;
              },
          )
      : [],
  };
}

afterAll(() => {
  for (const root of temporaryRoots) {
    fs.rmSync(root, { force: true, recursive: true });
  }
});

describe("FyAgent release workflow", () => {
  const graph = loadReleaseWorkflowGraph();
  const entrySource = graph.entry.source;
  const source = graph.combined;
  const isModular = graph.reusables.size > 0;
  const platformMetadataWriter = read(PLATFORM_METADATA_WRITER);
  const releaseContract = read(RELEASE_CONTRACT);
  const releaseContractTypes = read(RELEASE_CONTRACT_TYPES);
  const windowsManifestVerifier = read(WINDOWS_MANIFEST_VERIFIER);

  it("enforces local reusable workflow call-graph integrity and least privilege", () => {
    expect(() => assertReusableWorkflowCallGraph(graph)).not.toThrow();
    const buildWindows = workflowJobBlock(graph, "build-windows");
    const statusStep = namedStepBlock(
      buildWindows,
      "Record job completion status",
    );
    expect(statusStep).toContain("shell: pwsh");
    expect(statusStep).not.toContain("shell: bash");
  });

  it("waits for app acceptance before packaging its ticket and notarizes the final container", () => {
    const result = runMacNotarization("accepted");
    expect(result.status, result.stderr).toBe(0);
    expect(result.calls).toEqual([
      "archive-app",
      "submit-app",
      "info-app-In Progress",
      "info-app-Accepted",
      "staple-app",
      "package-ticketed-app",
      "submit-dmg",
      "info-dmg-In Progress",
      "info-dmg-Accepted",
      "staple-dmg",
    ]);
    expect(result.privateArchiveExists).toBe(false);
    if (process.platform === "win32") {
      expect(result.pythonCalls.map((call) => call.argv.length)).toEqual([
        2, 2, 2, 3, 2, 2, 2, 3,
      ]);
      expect(result.pythonCalls.every((call) => call.exitCode === 0)).toBe(
        true,
      );
      expect(
        new Set(result.pythonCalls.map((call) => call.sourceSha256)).size,
      ).toBe(3);
      expect(
        new Set(result.pythonCalls.map((call) => call.processId)).size,
      ).toBe(1);
    }
  });

  it.each(["invalid", "missing-id", "timeout"])(
    "stops before app staple and DMG creation on %s notarization",
    (scenario) => {
      const result = runMacNotarization(scenario);
      expect(result.status, result.stderr).not.toBe(0);
      expect(result.calls.filter((call) => call.startsWith("submit-"))).toEqual(
        ["submit-app"],
      );
      expect(result.calls).not.toContain("staple-app");
      expect(result.calls).not.toContain("package-ticketed-app");
      expect(result.calls).not.toContain("staple-dmg");
      if (process.platform === "win32") {
        expect(result.pythonCalls).toHaveLength(
          scenario === "missing-id" ? 1 : 2,
        );
        expect(result.pythonCalls.at(-1)?.exitCode).toBe(
          scenario === "missing-id" ? 1 : 0,
        );
      }
    },
  );

  it("does not staple a denied final DMG even after app acceptance", () => {
    const result = runMacNotarization("dmg-invalid");
    expect(result.status, result.stderr).not.toBe(0);
    expect(result.calls).toContain("staple-app");
    expect(result.calls).toContain("submit-dmg");
    expect(result.calls).toContain("info-dmg-Invalid");
    expect(result.calls).not.toContain("staple-dmg");
    if (process.platform === "win32") {
      expect(result.pythonCalls.map((call) => call.argv.length)).toEqual([
        2, 2, 2, 3, 2, 2,
      ]);
      expect(result.pythonCalls.every((call) => call.exitCode === 0)).toBe(
        true,
      );
    }
  });

  it("pins every pre-signer build input by exact file identity", async () => {
    const version = "12.34.56";
    const sourceSha = "0123456789abcdef0123456789abcdef01234567";
    const inputRoot = createBuildInputFixture(version);
    const outputRoot = path.join(
      inputRoot,
      "..",
      `${path.basename(inputRoot)}-trusted`,
    );
    temporaryRoots.push(outputRoot);

    const manifest = await createTrustedBuildInputs({
      inputRoot,
      outputRoot,
      version,
      sourceSha,
    });
    expect(manifest.artifacts.map(({ name }) => name)).toEqual([
      "raw-windows-x64",
      "raw-windows-arm64",
      "installers-macos-universal",
      "metadata-macos-universal",
      "metadata-windows-x64",
      "metadata-windows-arm64",
    ]);
    expect(manifest.artifacts).toHaveLength(6);
    await expect(
      verifyTrustedBuildInputs({ root: outputRoot, version, sourceSha }),
    ).resolves.toBeTruthy();

    await expect(
      verifyTrustedBuildInputs({
        root: outputRoot,
        version,
        sourceSha: "1123456789abcdef0123456789abcdef01234567",
      }),
    ).rejects.toThrow(/manifest does not exactly bind/u);

    const rawPath = path.join(
      outputRoot,
      "raw-windows-x64",
      expectedInstallerNames(version)[1],
    );
    const rawBytes = fs.readFileSync(rawPath);
    fs.appendFileSync(rawPath, "tampered");
    await expect(
      verifyTrustedBuildInputs({ root: outputRoot, version, sourceSha }),
    ).rejects.toThrow(/manifest does not exactly bind/u);
    fs.writeFileSync(rawPath, rawBytes);

    const metadataPath = path.join(
      outputRoot,
      "metadata-macos-universal",
      "macos-universal.json",
    );
    const metadataBytes = fs.readFileSync(metadataPath);
    fs.rmSync(metadataPath);
    await expect(
      verifyTrustedBuildInputs({ root: outputRoot, version, sourceSha }),
    ).rejects.toThrow(/must contain exactly 1 files/u);
    fs.writeFileSync(metadataPath, metadataBytes);

    const unknownPath = path.join(outputRoot, "unknown.txt");
    fs.writeFileSync(unknownPath, "unknown");
    await expect(
      verifyTrustedBuildInputs({ root: outputRoot, version, sourceSha }),
    ).rejects.toThrow(/Unexpected trusted build input entry/u);
  });

  it("supports trusted-main preflight and tag-bound formal dispatch without weakening stable tag routing", () => {
    const trigger = entrySource.slice(0, entrySource.indexOf("\npermissions:"));
    expect(trigger).toContain('      - "v*.*.*"');
    expect(trigger).not.toContain('      - "v*"');
    expect(trigger).not.toMatch(/^\s+- ["']v\d+\.\d+\.\d+["']\s*$/mu);
    expect(trigger).toContain("workflow_dispatch:");
    expect(trigger).toContain("mode:");
    expect(trigger).toContain("type: choice");
    expect(trigger).toContain("default: preflight");
    expect(trigger).toContain("          - preflight");
    expect(trigger).toContain("          - signed-preflight");
    expect(trigger).toContain("          - formal");
    expect(trigger).toContain("          - formal-repair");
    expect(trigger).toContain("source_sha:");
    expect(trigger).toContain("release_tag:");
    expect(trigger).toContain(
      "Immutable 40-character candidate commit. Required for preflight, signed-preflight and formal-repair. Leave empty for tag formal.",
    );
    expect(trigger).toContain("        required: false");
    expect(source).toContain("release_mode='preflight'");
    expect(source).toContain("release_mode='formal'");
    expect(source).toContain(
      isModular ? REUSABLE_PUBLISH_JOB_IF_LINE : PUBLISH_JOB_IF_LINE,
    );
    expect(source).toContain(
      "workflow_dispatch formal source_sha must be empty; the selected tag ref is authoritative",
    );
    expect(source).toContain("[ \"$GITHUB_REF_TYPE\" = 'tag' ]");
    expect(source).toContain(
      '[ "$GITHUB_WORKFLOW_REF" = "${expected_workflow_ref_prefix}refs/tags/$GITHUB_REF_NAME" ]',
    );
    expect(entrySource).toContain(
      "group: release-${{ github.event_name == 'push' && 'formal' || (inputs.mode == 'formal-repair' && 'formal' || inputs.mode) }}-${{ (github.event_name == 'push' || inputs.mode == 'formal') && github.ref_name || (inputs.mode == 'formal-repair' && inputs.release_tag || inputs.source_sha) }}",
    );
    expect(source).not.toContain("gh release create");
    expect(source).toContain("draft:true,prerelease:false");
    expect(source).toContain("draft:false,prerelease:false");
  });

  it("signs only the exact protected main revision during rehearsal and cannot publish it", () => {
    const eligibility = workflowJobBlock(graph, "eligibility");
    const request = namedStepBlock(
      eligibility,
      "Validate the untrusted request envelope before checkout",
    );
    expect(request).toContain("preflight|signed-preflight)");
    expect(request).toContain("[ \"$GITHUB_REF\" = 'refs/heads/main' ]");
    expect(request).toContain(
      '[ "$GITHUB_REF_PROTECTED" = \'true\' ] && [ "$DISPATCH_SOURCE_SHA" = "$GITHUB_WORKFLOW_SHA" ]',
    );
    const contract = namedStepBlock(
      eligibility,
      "Validate repository, workflow, ref, source, and version",
    );
    expect(contract).toContain(
      '[ "$GITHUB_REF_PROTECTED" = \'true\' ] && [ "$source_sha" = "$workflow_commit" ]',
    );
    expect(contract).toContain("release_mode=\'preflight\'");
    expect(contract).toContain("windows_signing_rehearsal=true");
    expect(contract).toContain(
      "Formal Windows release requires the configured signing provider or a sealed signed installer pair.",
    );
    expect(contract).toContain("windows_byte_source=offline-sealed");
    expect(contract).toContain(
      "DigiCert cloud signing requires protected main or a protected release tag.",
    );
    const signer = workflowJobBlock(graph, "sign-windows-formal");
    expect(signer).toContain(
      "Signed preflight requires the pinned Certum key on the dedicated signing runner.",
    );
    const sealer = workflowJobBlock(graph, "seal-windows-formal");
    expect(sealer).toContain("$env:PUBLIC_SIGNING_MODE = \'provider\'");
    const verify = workflowJobBlock(graph, "verify-assets");
    expect(verify).toContain(
      '.mode == "signed" and all(.assets[]; .signature.status == "Valid")',
    );
    expect(verify).toContain(
      'if [ "$RELEASE_MODE" = formal ] || [ "$WINDOWS_SIGNING_REHEARSAL" = true ]; then',
    );
    const publish = workflowJobBlock(graph, "publish");
    expect(publish.match(/\.mode == "signed" and/gu)).toHaveLength(2);
    expect(publish).not.toContain('.mode == "unsigned"');
    expect(publish).toContain(
      isModular ? REUSABLE_PUBLISH_JOB_IF_LINE : PUBLISH_JOB_IF_LINE,
    );
    expect(publish).not.toContain("signed-preflight");
  });

  it("makes attestation and formal publication status propagation explicit and fail-closed", () => {
    expect(() => assertReleaseTailStatusGates(graph)).not.toThrow();

    const publishIfLine = isModular
      ? REUSABLE_PUBLISH_JOB_IF_LINE
      : PUBLISH_JOB_IF_LINE;
    const verifyAssetsEnv = isModular
      ? "          VERIFY_ASSETS_RESULT: ${{ inputs.verify_assets_result }}"
      : "          VERIFY_ASSETS_RESULT: ${{ needs['verify-assets'].result }}";
    const eligibilitySuccessToken = isModular
      ? "inputs.eligibility_result == 'success' && "
      : "needs.eligibility.result == 'success' && ";

    const mutations = [
      {
        name: "implicit attest success propagation",
        workflow: replaceInJob(
          graph,
          "attest",
          ATTEST_JOB_IF_LINE,
          "    if: ${{ success() }}",
        ),
      },
      {
        name: "missing verify-assets direct-needs result",
        workflow: replaceInJob(
          graph,
          "attest",
          verifyAssetsEnv,
          '          VERIFY_ASSETS_RESULT: "success"',
        ),
      },
      {
        name: "publish without an explicit status function",
        workflow: replaceInJob(
          graph,
          "publish",
          publishIfLine,
          publishIfLine.replace("!cancelled() && ", ""),
        ),
      },
      {
        name: "publish without eligibility success",
        workflow: replaceInJob(
          graph,
          "publish",
          publishIfLine,
          publishIfLine.replace(eligibilitySuccessToken, ""),
        ),
      },
      {
        name: "publish without attestation success",
        workflow: replaceInJob(
          graph,
          "publish",
          publishIfLine,
          publishIfLine.replace(" && needs.attest.result == 'success'", ""),
        ),
      },
    ];

    for (const mutation of mutations) {
      expect(mutation.workflow.combined, mutation.name).not.toBe(
        graph.combined,
      );
      expect(
        () => assertReleaseTailStatusGates(mutation.workflow),
        mutation.name,
      ).toThrow();
    }
  });

  it("enforces the preflight and formal tail-job truth table", () => {
    const truthTable: Array<{
      expected: ReturnType<typeof releaseTailGateOutcome>;
      input: ReleaseTailGateInput;
      name: string;
    }> = [
      {
        name: "successful preflight attests without publishing",
        input: {
          cancelled: false,
          eligibilityResult: "success",
          eventName: "workflow_dispatch",
          mode: "preflight",
          verifyAssetsResult: "success",
        },
        expected: {
          attestResult: "success",
          attestRuns: true,
          publishRuns: false,
        },
      },
      {
        name: "successful formal tag push attests and publishes",
        input: {
          cancelled: false,
          eligibilityResult: "success",
          eventName: "push",
          mode: "formal",
          verifyAssetsResult: "success",
        },
        expected: {
          attestResult: "success",
          attestRuns: true,
          publishRuns: true,
        },
      },
      {
        name: "unexpected skipped preflight assets fail attestation",
        input: {
          cancelled: false,
          eligibilityResult: "success",
          eventName: "workflow_dispatch",
          mode: "preflight",
          verifyAssetsResult: "skipped",
        },
        expected: {
          attestResult: "failure",
          attestRuns: true,
          publishRuns: false,
        },
      },
      {
        name: "failed formal eligibility fails attestation",
        input: {
          cancelled: false,
          eligibilityResult: "failure",
          eventName: "push",
          mode: "formal",
          verifyAssetsResult: "skipped",
        },
        expected: {
          attestResult: "failure",
          attestRuns: true,
          publishRuns: false,
        },
      },
      {
        name: "failed formal assets fail attestation",
        input: {
          cancelled: false,
          eligibilityResult: "success",
          eventName: "push",
          mode: "formal",
          verifyAssetsResult: "failure",
        },
        expected: {
          attestResult: "failure",
          attestRuns: true,
          publishRuns: false,
        },
      },
      {
        name: "successful tag-bound formal dispatch attests and publishes",
        input: {
          cancelled: false,
          eligibilityResult: "success",
          eventName: "workflow_dispatch",
          mode: "formal",
          verifyAssetsResult: "success",
        },
        expected: {
          attestResult: "success",
          attestRuns: true,
          publishRuns: true,
        },
      },
      {
        name: "push cannot publish in preflight mode",
        input: {
          cancelled: false,
          eligibilityResult: "success",
          eventName: "push",
          mode: "preflight",
          verifyAssetsResult: "success",
        },
        expected: {
          attestResult: "success",
          attestRuns: true,
          publishRuns: false,
        },
      },
      {
        name: "cancellation starts neither tail job",
        input: {
          cancelled: true,
          eligibilityResult: "success",
          eventName: "push",
          mode: "formal",
          verifyAssetsResult: "success",
        },
        expected: {
          attestResult: "skipped",
          attestRuns: false,
          publishRuns: false,
        },
      },
    ];

    for (const row of truthTable) {
      expect(releaseTailGateOutcome(row.input), row.name).toEqual(row.expected);
    }
  });

  it("keeps authorized run observation synchronous and completion-scoped", () => {
    expect(source).toContain(
      "Authorized callers wait synchronously for this whole run to complete",
    );
    expect(source).toContain("read its final state once");
    expect(source).toContain(
      "fetch failed-job logs only after the completed run reports failure",
    );
    for (const forbiddenMonitor of [
      "gh run watch",
      "gh run view",
      "Start-Job",
      "Start-ThreadJob",
      "Start-Process",
      "nohup",
      "disown",
    ]) {
      expect(source).not.toContain(forbiddenMonitor);
    }
  });

  it("pins every third-party Action and every release runner", () => {
    const actionRefs = [...source.matchAll(/uses:\s+([^\s#]+)/g)].map(
      ([, reference]) => reference,
    );
    expect(actionRefs.length).toBeGreaterThan(0);
    for (const reference of actionRefs) {
      if (LOCAL_REUSABLE_REF.test(reference)) continue;
      expect(reference).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
    }
    for (const runner of [
      "ubuntu-24.04",
      "windows-2025",
      "windows-11-vs2026-arm",
      "macos-15",
    ]) {
      expect(source).toContain(runner);
    }
    for (const job of [
      "eligibility",
      "pin-release-build-inputs",
      "verify-assets",
      "attest",
      "publish",
    ] as const) {
      expectExactLine(
        workflowJobBlock(graph, job),
        "    runs-on: ubuntu-24.04",
      );
    }
    expect(source).not.toContain("windows-2022");
    expect(source).not.toMatch(/runs-on:\s*[^\n]*-latest/);
    expect(source).not.toMatch(
      /uses:\s*(?:actions\/cache|Swatinem\/rust-cache)(?:\/|@)/,
    );
    expect(source).not.toContain("cache: true");
    expect(source).not.toContain("cache: pnpm");
    expect(source.match(/package-manager-cache: false/g)).toHaveLength(2);
    expect(source.match(/uses: actions\/checkout@/g)).toHaveLength(
      source.match(/persist-credentials: false/g)?.length ?? 0,
    );
  });

  it("freezes every Windows release matrix as an exact native target mapping", () => {
    expect(() => assertExactWindowsReleaseMatrices(graph)).not.toThrow();

    const mutations = WINDOWS_RELEASE_MATRIX_CONTRACTS.flatMap((contract) => [
      {
        name: `${contract.job} runner swap`,
        workflow: mutateReleaseJob(graph, contract, (job) => {
          const [first, second] = contract.rows;
          if ("runner" in first && "runner" in second) {
            return swapFirstPair(job, first.runner, second.runner);
          }
          return job.replace(
            "          - target_group: windows-x64",
            "          - runner: wrong-signing-runner\n            target_group: windows-x64",
          );
        }),
      },
      {
        name: `${contract.job} extra matrix row`,
        workflow: mutateReleaseJob(graph, contract, (job) => {
          const row = contract.rows[0];
          const rustTarget =
            "rust_target" in row
              ? `\n            rust_target: ${row.rust_target}`
              : "";
          return job.replace(
            "    env:\n",
            `          - target_group: ${row.target_group}\n            architecture: ${row.architecture}${rustTarget}\n    env:\n`,
          );
        }),
      },
      {
        name: `${contract.job} target group swap`,
        workflow: mutateReleaseJob(graph, contract, (job) =>
          swapFirstPair(job, "windows-x64", "windows-arm64"),
        ),
      },
    ]);

    for (const mutation of mutations) {
      expect(
        () => assertExactWindowsReleaseMatrices(mutation.workflow),
        mutation.name,
      ).toThrow();
    }
  });

  it("bootstraps native jobs without implicit tools, broad Git trust, or release caches", () => {
    const nativeJobs = [
      {
        block: workflowJobBlock(graph, "build-windows"),
        rustStep: "Setup Rust",
      },
      {
        block: workflowJobBlock(graph, "build-macos"),
        rustStep: "Setup Rust with both universal targets",
      },
    ];

    for (const { block, rustStep } of nativeJobs) {
      const nodeIndex = block.indexOf("- name: Setup Node.js");
      const pnpmIndex = block.indexOf("- name: Setup pnpm");
      expect(pnpmIndex).toBeGreaterThanOrEqual(0);
      expect(nodeIndex).toBeGreaterThan(pnpmIndex);
      expect(namedStepBlock(block, "Setup Node.js")).toContain(
        "uses: actions/setup-node@",
      );
      expect(namedStepBlock(block, "Setup Node.js")).toContain(
        "package-manager-cache: false",
      );
      const pnpmStep = namedStepBlock(block, "Setup pnpm");
      expectExactLine(pnpmStep, "          run_install: false");
      expect(pnpmStep).not.toContain("cache: false");
      const rustSetupStep = namedStepBlock(block, rustStep);
      expect(rustSetupStep).toContain(
        "uses: actions-rust-lang/setup-rust-toolchain@",
      );
      expectExactLine(rustSetupStep, "          cache: false");
      expect(block).not.toContain("Cache Cargo registry");
      expect(block).not.toContain("restore-keys:");
    }

    expect(source).not.toContain("RUSTC_WRAPPER");
    expect(source).not.toContain("sccache");
    expect(source).not.toMatch(/safe\.directory\s+["']?\*["']?/);
  });

  it("uses read-only defaults and isolates attestation and publication writes", () => {
    expect(entrySource).toContain("permissions:\n  contents: read");
    expect(source.match(/^    environment: windows-code-signing$/gmu)).toHaveLength(1);
    expect(source.match(/^    environment:/gmu)).toHaveLength(1);
    const attest = workflowJobBlock(graph, "attest");
    expect(attest).toContain("artifact-metadata: write");
    expect(attest).toContain("attestations: write");
    expect(attest).toContain("id-token: write");
    expect(attest).not.toContain("contents: write");
    const publish = workflowJobBlock(graph, "publish");
    expect(publish).toContain("contents: write");
    for (const job of expandWorkflowJobs(graph)) {
      if (job.id === "publish") continue;
      expect(job.block, `job ${job.id} must not grant contents: write`).not.toContain(
        "contents: write",
      );
    }
    if (isModular) {
      expect(entrySource.slice(0, entrySource.indexOf("\n  publish:\n"))).not.toContain(
        "contents: write",
      );
    } else {
      expect(entrySource.slice(0, entrySource.indexOf("\n  publish:\n"))).not.toContain(
        "contents: write",
      );
    }
  });

  it("binds the formal tag and trusted-main preflight through the repository-owned verifier", () => {
    const eligibility = workflowJobBlock(graph, "eligibility");
    expect(eligibility).toContain("expected_repository='fy-agent/fyagent'");
    expect(eligibility).toContain("expected_repository_id='1313497021'");
    expect(eligibility).toContain("GITHUB_WORKFLOW_REF");
    expect(eligibility).toContain("GITHUB_WORKFLOW_SHA");
    expect(eligibility).toContain("path: candidate-source");
    expect(eligibility).not.toContain("installer-actions");
    expect(eligibility).not.toContain("pnpm install");
    expect(eligibility).toContain("refs/heads/main");
    expect(eligibility).toContain("path: candidate-source");
    expect(eligibility).toContain(
      "ref: ${{ steps.request.outputs.requested_source_sha }}",
    );
    expect(eligibility).toContain('"refs/tags/$GITHUB_REF_NAME"');
    expect(eligibility).toContain('release_tag="v$app_version"');
    expect(eligibility).toContain('check --tag "$release_tag"');
    const versionContractStep = namedStepBlock(
      eligibility,
      "Validate repository, workflow, ref, source, and version",
    );
    expectExactLine(
      versionContractStep,
      '            "$candidate_contract_root/src-tauri/user-helper"',
    );
    expectExactLine(
      versionContractStep,
      '          cp candidate-source/src-tauri/user-helper/Cargo.toml "$candidate_contract_root/src-tauri/user-helper/Cargo.toml"',
    );
    expect(
      versionContractStep.indexOf(
        "cp candidate-source/src-tauri/user-helper/Cargo.toml",
      ),
    ).toBeLessThan(versionContractStep.indexOf('app_version="$(node'));
    expect(eligibility).toContain(
      "node scripts/release/verify-dev-release-remote.mjs",
    );
    expect(eligibility).toContain(
      '--evidence "$RUNNER_TEMP/fyagent-release-remote-evidence.json"',
    );
    expect(eligibility).toContain(
      "RELEASE_DISPATCH_MODE: ${{ inputs.mode == 'signed-preflight' && 'preflight' || inputs.mode }}",
    );
    expect(eligibility).toContain(
      "RELEASE_DISPATCH_SOURCE_SHA: ${{ inputs.source_sha }}",
    );
    expect(eligibility).toContain(
      "GITHUB_WORKFLOW_SHA: ${{ github.workflow_sha }}",
    );
    expect(eligibility).toContain("unset RELEASE_DISPATCH_SOURCE_SHA");
    expect(eligibility).toContain(
      "ci_run_id: ${{ steps.remote.outputs.ci_run_id }}",
    );
    expect(eligibility).toContain(
      "ci_run_attempt: ${{ steps.remote.outputs.ci_run_attempt }}",
    );
    expect(eligibility).toContain("checks: read");
    expect(eligibility).toContain(
      'git merge-base --is-ancestor "$source_sha" "$workflow_commit"',
    );
    const tagFormalStart = eligibility.indexOf(
      "validate_formal_tag_contract() {",
    );
    const tagFormalContract = eligibility.slice(
      tagFormalStart,
      eligibility.indexOf('case "$GITHUB_EVENT_NAME" in', tagFormalStart),
    );
    expect(tagFormalContract).not.toContain("merge-base --is-ancestor");
    expect(eligibility).not.toContain("refs/remotes/origin/main");
    expect(eligibility).not.toContain("branch=main");
    expect(
      namedStepBlock(
        eligibility,
        "Bind remote tag and authority-branch evidence",
      ),
    ).not.toContain("\n        if:");
  });

  it("records source-explicit runner metadata for all three targets", () => {
    const windowsMetadataStep = namedStepBlock(
      workflowJobBlock(graph, "build-windows"),
      "Record Windows build metadata",
    );
    const macosMetadataStep = namedStepBlock(
      workflowJobBlock(graph, "build-macos"),
      "Record macOS build metadata",
    );
    for (const step of [windowsMetadataStep, macosMetadataStep]) {
      expectExactLine(step, "          ACTUAL_RUNNER_OS: ${{ runner.os }}");
      expectExactLine(step, "          ACTUAL_RUNNER_ARCH: ${{ runner.arch }}");
      expect(step).toContain("write-platform-metadata.mjs");
    }
    expectExactLine(
      windowsMetadataStep,
      "          REQUESTED_RUNNER_LABEL: ${{ matrix.runner }}",
    );
    expect(windowsMetadataStep).toContain(
      "node scripts/tasks/windows-msvc-env.mjs --json",
    );
    expect(windowsMetadataStep).toContain(
      "$env:ACTUAL_VISUAL_STUDIO_VERSION = [string]$nativeToolchain.visualStudio",
    );
    expect(windowsMetadataStep).toContain(
      "$env:ACTUAL_MSVC_VERSION = [string]$nativeToolchain.msvc",
    );
    expect(macosMetadataStep).not.toContain("ACTUAL_VISUAL_STUDIO_VERSION");
    expect(macosMetadataStep).not.toContain("ACTUAL_MSVC_VERSION");
    expect(platformMetadataWriter).toContain("nativeToolchain");
    expect(releaseContract).toContain("WINDOWS_NATIVE_TOOLCHAIN_KEYS");
    for (const ambientVariable of [
      '"RUNNER_OS"',
      '"RUNNER_ARCH"',
      '"ImageOS"',
      '"ImageVersion"',
    ]) {
      expect(platformMetadataWriter).not.toContain(ambientVariable);
    }
    for (const retiredField of ["imageOs", "imageVersion"]) {
      expect(platformMetadataWriter).not.toContain(retiredField);
      expect(releaseContract).not.toContain(retiredField);
      expect(releaseContractTypes).not.toContain(retiredField);
    }
    expect(releaseContract).toContain('schema: "fyagent-platform-build/v3"');
    expect(releaseContract).toContain('schema: "fyagent-build-metadata/v2"');
    expect(releaseContract).toContain('schema: "fyagent-download-manifest/v3"');
  });

  it("isolates raw NSIS builds from signing credentials and lifecycle execution", () => {
    const windowsBuild = workflowJobBlock(graph, "build-windows");
    expect(windowsBuild).toContain("runner: windows-2025");
    expect(windowsBuild).toContain("target_group: windows-x64");
    expect(windowsBuild).toContain("rust_target: x86_64-pc-windows-msvc");
    expect(windowsBuild).toContain("runner: windows-11-vs2026-arm");
    expect(windowsBuild).toContain("target_group: windows-arm64");
    expect(windowsBuild).toContain("rust_target: aarch64-pc-windows-msvc");
    expect(
      windowsBuild.match(/FYAGENT_WINDOWS_MANIFEST: release/g),
    ).toHaveLength(2);
    expect(
      windowsBuild.match(/verify-windows-nsis-contract\.mjs/g),
    ).toHaveLength(2);
    expect(windowsBuild).toContain("verify-windows-release-manifest.ps1");
    expect(windowsManifestVerifier).toContain("Resolve-WindowsSdkManifestTool");
    expect(windowsManifestVerifier).toContain("requireAdministrator");
    expect(windowsManifestVerifier).toContain("0xAA64");
    expect(windowsManifestVerifier).toContain("0x8664");

    const bundle = namedStepBlock(
      windowsBuild,
      "Bundle Windows NSIS setup executable",
    );
    expect(bundle).toContain(
      "pnpm tauri bundle --target '${{ matrix.rust_target }}' --bundles nsis --verbose",
    );
    expect(bundle).toContain("pnpm tauri bundle --bundles nsis --verbose");
    expect(bundle).not.toContain("--config");
    expect(bundle).toContain("$bundleExitCode = $LASTEXITCODE");
    expect(bundle.indexOf("if ($bundleExitCode -ne 0)")).toBeLessThan(
      bundle.indexOf("Get-ChildItem"),
    );
    expect(bundle).toContain("bundle/nsis");
    expect(bundle).toContain(
      "Expected exactly one raw Windows NSIS setup executable",
    );

    const normalize = namedStepBlock(
      windowsBuild,
      "Normalize exact unsigned Windows candidate",
    );
    expect(normalize).toContain(
      '"FyAgent-$env:APP_VERSION-Windows-${{ matrix.architecture }}-setup.exe"',
    );
    expect(normalize).toContain("raw-windows-candidate");
    expect(normalize).toContain("Expected exactly one normalized raw");

    const unsignedProof = namedStepBlock(
      windowsBuild,
      "Prove raw Windows candidate is strictly unsigned",
    );
    expect(unsignedProof).toContain("windows-signing-evidence.ps1");
    expect(unsignedProof).toContain("fyagent-authenticode-evidence/v1");
    expect(unsignedProof).toContain("NotSigned");
    expect(unsignedProof).toContain("PE security directory is not empty");
    expect(windowsBuild).toContain("name: raw-${{ matrix.target_group }}");
    expect(windowsBuild).toContain("name: metadata-${{ matrix.target_group }}");
    expect(windowsBuild).not.toContain("${{ secrets.");
    expect(windowsBuild).not.toMatch(/\bSIGNER_/u);
    expect(windowsBuild).not.toContain("FYAGENT_WINDOWS_SIGN");
    expect(windowsBuild).not.toContain("windows-signing.mjs asset");
    expect(windowsBuild).not.toContain("verify-windows-nsis-lifecycle.ps1");
    expect(windowsBuild).not.toContain(
      "name: installers-${{ matrix.target_group }}",
    );
    expect(windowsBuild).not.toContain(
      "name: signing-${{ matrix.target_group }}",
    );
    expect(windowsBuild).not.toMatch(/\.msi\b/i);
    expect(windowsBuild).not.toMatch(/\bwix\b/i);
    expect(windowsBuild).not.toContain("installer-actions");
  });

  it("proves canonical FyAgent PE icon resources in raw and sealed Windows setups", () => {
    expect(() => assertWindowsSetupIconGates(graph)).not.toThrow();

    const mutations = [
      replaceInGraph(
        graph,
        "node scripts/release/verify-windows-setup-icon.mjs `",
        "node scripts/release/windows-signing.mjs `",
      ),
      replaceInGraph(
        graph,
        '"installers/FyAgent-$APP_VERSION-Windows-x64-setup.exe"',
        '"installers/FyAgent-$APP_VERSION-Windows-x86-setup.exe"',
      ),
      replaceInGraph(
        graph,
        "            src-tauri/icons/icon.ico\n          if ($LASTEXITCODE -ne 0)",
        "            src-tauri/icons/32x32.png\n          if ($LASTEXITCODE -ne 0)",
      ),
      replaceInGraph(
        graph,
        "            src-tauri/icons/icon.ico\n          if ($LASTEXITCODE -ne 0)",
        "            src-tauri/icons/icon.ico\n          $global:LASTEXITCODE = 0\n          if ($LASTEXITCODE -ne 0)",
      ),
      replaceInGraph(
        graph,
        SEALED_WINDOWS_SETUP_ICON_GATE_LINES[0],
        `${SEALED_WINDOWS_SETUP_ICON_GATE_LINES[0]} || true`,
      ),
    ];
    for (const mutation of mutations) {
      expect(mutation.combined).not.toBe(graph.combined);
      expect(() => assertWindowsSetupIconGates(mutation)).toThrow(
        /canonical PE icon gate|exactly three times/u,
      );
    }
  });

  it("seals unsigned preflight assets in a job whose payload has no signer secrets", () => {
    const preflight = workflowJobBlock(graph, "prove-windows-preflight");
    if (isModular) {
      expectExactLine(
        preflight,
        "    if: \"${{ !cancelled() && inputs.eligibility_result == 'success' && inputs.pin_result == 'success' && inputs.release_mode == 'preflight' && inputs.windows_signing_rehearsal != 'true' && inputs.windows_byte_source == 'rebuild' && github.event_name == 'workflow_dispatch' }}\"",
      );
      expect(preflight).toContain(
        "artifact-ids: ${{ inputs.pinned_artifact_id }}",
      );
    } else {
      expectExactLine(
        preflight,
        "    if: \"${{ !cancelled() && needs.eligibility.result == 'success' && needs['pin-release-build-inputs'].result == 'success' && needs.eligibility.outputs.release_mode == 'preflight' && needs.eligibility.outputs.windows_signing_rehearsal != 'true' && needs.eligibility.outputs.windows_byte_source == 'rebuild' && github.event_name == 'workflow_dispatch' }}\"",
      );
      expectExactLine(
        preflight,
        "    needs: [eligibility, pin-release-build-inputs]",
      );
      expect(preflight).toContain(
        "artifact-ids: ${{ needs['pin-release-build-inputs'].outputs.artifact_id }}",
      );
    }
    expect(preflight).toContain("runner: windows-2025");
    expect(preflight).toContain("runner: windows-11-vs2026-arm");
    expect(preflight).toContain("permissions:\n      contents: read");
    expect(preflight).not.toContain("id-token:");
    expect(preflight).not.toContain("${{ secrets.");
    expect(preflight).not.toContain("SIGNER_ADAPTER");
    expect(preflight).not.toContain("SIGNER_CREDENTIAL");
    expect(preflight).not.toContain("SIGN_EXPECTED_PUBLISHER");
    expect(preflight).not.toContain("SIGN_EXPECTED_CERTIFICATE");
    expect(preflight).not.toContain("verify-windows-nsis-lifecycle.ps1");
    expect(preflight).not.toContain("pnpm install");
    expect(preflight).not.toMatch(/\bcargo\b/iu);
    expect(preflight).not.toContain("pnpm tauri");
    expect(preflight).not.toContain("name: raw-${{ matrix.target_group }}");
    expect(preflight).toContain("pin-release-build-inputs.mjs verify");

    const unsigned = namedStepBlock(
      preflight,
      "Prove unsigned preflight Windows setup executable",
    );
    expectExactLine(
      unsigned,
      "          FYAGENT_WINDOWS_SIGNING_MODE: unsigned",
    );
    expect(unsigned).toContain("windows-signing.mjs asset");
    expect(unsigned).toContain(
      "--output $env:FYAGENT_WINDOWS_SIGNING_FRAGMENT",
    );
    const validation = namedStepBlock(
      preflight,
      "Validate unsigned Windows preflight output before immutable upload",
    );
    expect(validation).toContain("$fragment.mode -cne 'unsigned'");
    expect(validation).toContain(
      "$fragment.asset.signature.status -cne 'NotSigned'",
    );
    expect(validation).toContain(
      "$null -ne $fragment.asset.signature.publisher",
    );
    expect(validation).toContain(
      "$null -ne $fragment.asset.signature.signerCertificate",
    );
    expect(validation).toContain(
      "$null -ne $fragment.asset.signature.timestampCertificate",
    );
    expect(validation).toContain("$fragment.asset.sha256 -cne $assetSha256");
    expect(preflight).toContain("name: installers-${{ matrix.target_group }}");
    expect(preflight).toContain("name: signing-${{ matrix.target_group }}");
    expect(preflight.match(/uses: actions\/upload-artifact@/gu)).toHaveLength(
      2,
    );
  });

  it("limits the secret-bearing formal producer to one untrusted candidate artifact", () => {
    const formal = workflowJobBlock(graph, "sign-windows-formal");
    expectExactLine(
      formal,
      "    if: \"${{ !cancelled() && needs.eligibility.result == 'success' && needs['pin-release-build-inputs'].result == 'success' && ((needs.eligibility.outputs.release_mode == 'formal' && needs.eligibility.outputs.windows_byte_source != 'offline-sealed' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch')) || (github.event_name == 'workflow_dispatch' && needs.eligibility.outputs.release_mode == 'preflight' && needs.eligibility.outputs.windows_signing_rehearsal == 'true' && needs.eligibility.outputs.windows_byte_source == 'rebuild')) }}\"",
    );
    expectExactLine(
      formal,
      "    needs: [eligibility, pin-release-build-inputs]",
    );
    expect(formal).toContain(
      `runs-on: \${{ fromJSON(vars.FYAGENT_WINDOWS_SIGNER_BACKEND == 'digicert-keylocker' && '["windows-2025"]' || '["self-hosted","Windows","X64","fyagent-simplysign"]') }}`,
    );
    expect(formal).not.toContain("runner: windows-11-vs2026-arm");
    expect(formal).toContain(
      "Expected $env:EXPECTED_RUNNER_ENVIRONMENT Windows x64 signing runner",
    );
    expect(formal).toContain("permissions:\n      contents: read");
    expect(formal).not.toContain("id-token:");
    expect(formal).not.toContain("verify-windows-nsis-lifecycle.ps1");
    expect(formal).not.toContain("pnpm install");
    expect(formal).not.toMatch(/\bcargo\b/iu);
    expect(formal).not.toContain("pnpm tauri");
    expect(formal).toContain(
      "artifact-ids: ${{ needs['pin-release-build-inputs'].outputs.artifact_id }}",
    );
    expect(formal).not.toContain("name: raw-${{ matrix.target_group }}");
    expect(formal).toContain("pin-release-build-inputs.mjs verify");

    const transform = namedStepBlock(
      formal,
      "Produce untrusted formal Windows candidate",
    );
    expect(transform).toContain("windows-signing.mjs transform");
    expect(transform).not.toContain("windows-signing.mjs asset");
    expect(transform).not.toContain("--output");
    expect(transform).toContain(
      "SIGNING_MODE_CONFIG: ${{ vars.FYAGENT_WINDOWS_SIGNING_MODE }}",
    );
    expect(transform).toContain("Formal Windows signing requires provider mode.");
    expect(transform).not.toContain("'unsigned'");
    expect(transform).toContain(
      "$requiredProviderConfig | Where-Object { $_ -ceq '' }",
    );
    expect(transform).toContain(
      "if ([string]$env:SIGNER_CREDENTIAL_CONFIG -cne '')",
    );
    expect(transform).toContain("$stagingSignerEnvironment");
    expect(transform).toContain("$managedSignerEnvironment");
    expect(transform).toContain(
      "@($managedSignerEnvironment + $stagingSignerEnvironment)",
    );
    expect(transform).toContain("[IO.File]::Delete($adapterPath)");
    expect(
      transform.indexOf("foreach ($name in $stagingSignerEnvironment)"),
    ).toBeLessThan(
      transform.indexOf("node scripts/release/windows-signing.mjs transform"),
    );
    expect(transform.slice(transform.indexOf("run: |"))).not.toContain(
      "${{ secrets.",
    );
    expect(
      formal.match(/&& secrets\.FYAGENT_WINDOWS_SIGNER_[A-Z0-9_]+ \|\| ''/gu),
    ).toHaveLength(2);
    expect(formal).toContain(
      "name: formal-candidate-${{ matrix.target_group }}",
    );
    expect(formal).not.toContain("name: installers-${{ matrix.target_group }}");
    expect(formal).not.toContain("name: signing-${{ matrix.target_group }}");
    expect(formal).not.toContain("signing-fragments");
    expect(formal).not.toContain("verify-sealed");
    expect(formal).not.toContain("windows-signing-evidence.ps1");
    expect(formal).not.toContain("verify-windows-nsis-lifecycle.ps1");
    expect(formal.match(/uses: actions\/upload-artifact@/gu)).toHaveLength(1);
    expect(formal.trimEnd()).toMatch(/retention-days: 7$/u);
  });

  it("verifies and seals formal bytes on a fresh no-secret native runner", () => {
    const sealer = workflowJobBlock(graph, "seal-windows-formal");
    if (isModular) {
      expectExactLine(
        sealer,
        "    if: \"${{ !cancelled() && inputs.eligibility_result == 'success' && inputs.pin_result == 'success' && inputs.sign_windows_result == 'success' && ((inputs.release_mode == 'formal' && inputs.windows_byte_source != 'offline-sealed' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch')) || (github.event_name == 'workflow_dispatch' && inputs.release_mode == 'preflight' && inputs.windows_signing_rehearsal == 'true' && inputs.windows_byte_source == 'rebuild')) }}\"",
      );
      expect(sealer).toContain(
        "artifact-ids: ${{ inputs.pinned_artifact_id }}",
      );
    } else {
      expectExactLine(
        sealer,
        "    if: \"${{ !cancelled() && needs.eligibility.result == 'success' && needs['pin-release-build-inputs'].result == 'success' && needs['sign-windows-formal'].result == 'success' && ((needs.eligibility.outputs.release_mode == 'formal' && needs.eligibility.outputs.windows_byte_source != 'offline-sealed' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch')) || (github.event_name == 'workflow_dispatch' && needs.eligibility.outputs.release_mode == 'preflight' && needs.eligibility.outputs.windows_signing_rehearsal == 'true' && needs.eligibility.outputs.windows_byte_source == 'rebuild')) }}\"",
      );
      expectExactLine(
        sealer,
        "    needs: [eligibility, pin-release-build-inputs, sign-windows-formal]",
      );
      expect(sealer).toContain(
        "artifact-ids: ${{ needs['pin-release-build-inputs'].outputs.artifact_id }}",
      );
    }
    expect(sealer).toContain("runner: windows-2025");
    expect(sealer).toContain("runner: windows-11-vs2026-arm");
    expect(sealer).toContain("permissions:\n      contents: read");
    expect(sealer).not.toContain("${{ secrets.");
    expect(sealer).not.toContain("SIGNER_ADAPTER");
    expect(sealer).not.toContain("SIGNER_CREDENTIAL");
    expect(sealer).not.toContain("SIGNER_ADAPTER_BASE64_CONFIG");
    expect(sealer).not.toContain("FYAGENT_WINDOWS_SIGNER_ADAPTER");
    expect(sealer).not.toContain("windows-signing.mjs transform");
    expect(sealer).not.toContain("windows-signing.mjs asset");
    expect(sealer).not.toContain("verify-windows-nsis-lifecycle.ps1");
    expect(sealer).not.toContain("pnpm install");
    expect(sealer).not.toMatch(/\bcargo\b/iu);
    expect(sealer).not.toContain("pnpm tauri");
    expect(sealer).not.toContain("name: raw-${{ matrix.target_group }}");
    expect(sealer).toContain("pin-release-build-inputs.mjs verify");
    expect(sealer).toContain(
      "name: formal-candidate-${{ matrix.target_group }}",
    );
    expect(sealer).toContain("name: installers-${{ matrix.target_group }}");
    expect(sealer).toContain("name: signing-${{ matrix.target_group }}");
    expect(sealer.match(/uses: actions\/upload-artifact@/gu)).toHaveLength(2);

    const verification = namedStepBlock(
      sealer,
      "Independently verify and seal formal Windows candidate",
    );
    expect(verification).toContain("windows-signing.mjs");
    expect(verification).toContain("'verify-sealed'");
    expect(verification).toContain("'--raw'");
    expect(verification).toContain("'--candidate'");
    expect(verification).not.toContain("--mode unsigned");
    expect(verification).toContain("--mode provider");
    expect(verification).toContain("--expected-publisher");
    expect(verification).toContain("--expected-certificate-sha256");
  });

  it("uses service credentials only on the DigiCert signer and keeps verification independent", () => {
    const signer = workflowJobBlock(graph, "sign-windows-formal");
    expect(signer).toContain("environment: windows-code-signing");
    const cloud = namedStepBlock(
      signer,
      "Sign Windows candidate with DigiCert KeyLocker",
    );
    expect(cloud).toContain(
      "vars.FYAGENT_WINDOWS_SIGNER_BACKEND == 'digicert-keylocker'",
    );
    expect(cloud).toContain(
      "digicert/code-signing-software-trust-action@fae23a455ba4bde62b64fd7cb2f81ade788f5a95",
    );
    expect(cloud).toContain("simple-signing-mode: true");
    expect(cloud).toContain("timestamp: true");
    expect(cloud).toContain("zero-exit-code-on-failure: false");
    expect(signer).toContain("Remove DigiCert client authentication file");
    const sealer = workflowJobBlock(graph, "seal-windows-formal");
    expect(sealer).not.toContain("secrets.SM_");
    expect(sealer).toContain("$env:PUBLIC_SIGNER_BACKEND -cne 'digicert-keylocker'");
  });

  it("routes successful builds and Windows sealing directly into asset verification without installer execution", () => {
    expect(() =>
      assertReleaseWorkflowDoesNotExecuteInstallers(graph),
    ).not.toThrow();
    const verify = workflowJobBlock(graph, "verify-assets");
    if (isModular) {
      expectExactLine(
        verify,
        "    if: ${{ always() && inputs.eligibility_result == 'success' && inputs.build_macos_result == 'success' && inputs.windows_build_result == 'success' && inputs.pin_result == 'success' && ((github.event_name == 'workflow_dispatch' && inputs.release_mode == 'preflight' && inputs.windows_signing_rehearsal != 'true' && inputs.windows_byte_source == 'rebuild' && inputs.build_windows_result == 'success' && inputs.admit_offline_result == '' && needs['prove-windows-preflight'].result == 'success' && inputs.sign_windows_result == 'skipped' && needs['seal-windows-formal'].result == 'skipped') || ((((github.event_name == 'push' || github.event_name == 'workflow_dispatch') && inputs.release_mode == 'formal') || (github.event_name == 'workflow_dispatch' && inputs.release_mode == 'preflight' && inputs.windows_signing_rehearsal == 'true')) && inputs.windows_byte_source == 'rebuild' && inputs.build_windows_result == 'success' && inputs.admit_offline_result == '' && needs['prove-windows-preflight'].result == 'skipped' && inputs.sign_windows_result == 'success' && needs['seal-windows-formal'].result == 'success') || ((github.event_name == 'push' || github.event_name == 'workflow_dispatch') && inputs.release_mode == 'formal' && inputs.windows_byte_source == 'offline-sealed' && inputs.build_windows_result == '' && inputs.admit_offline_result == 'success' && needs['prove-windows-preflight'].result == 'skipped' && inputs.sign_windows_result == 'skipped' && needs['seal-windows-formal'].result == 'skipped')) }}",
      );
      expectExactLine(
        verify,
        "    needs: [prove-windows-preflight, seal-windows-formal]",
      );
      expect(verify).toContain(
        "artifact-ids: ${{ inputs.pinned_artifact_id }}",
      );
    } else {
      expectExactLine(
        verify,
        "    if: ${{ always() && needs.eligibility.result == 'success' && needs['build-macos'].result == 'success' && needs['pin-release-build-inputs'].result == 'success' && ((github.event_name == 'workflow_dispatch' && needs.eligibility.outputs.release_mode == 'preflight' && needs.eligibility.outputs.windows_signing_rehearsal != 'true' && needs.eligibility.outputs.windows_byte_source == 'rebuild' && needs['build-windows'].result == 'success' && needs['prove-windows-preflight'].result == 'success' && needs['sign-windows-formal'].result == 'skipped' && needs['seal-windows-formal'].result == 'skipped' && needs['admit-offline-windows-formal'].result == 'skipped') || ((((github.event_name == 'push' || github.event_name == 'workflow_dispatch') && needs.eligibility.outputs.release_mode == 'formal') || (github.event_name == 'workflow_dispatch' && needs.eligibility.outputs.release_mode == 'preflight' && needs.eligibility.outputs.windows_signing_rehearsal == 'true')) && needs.eligibility.outputs.windows_byte_source == 'rebuild' && needs['build-windows'].result == 'success' && needs['prove-windows-preflight'].result == 'skipped' && needs['sign-windows-formal'].result == 'success' && needs['seal-windows-formal'].result == 'success' && needs['admit-offline-windows-formal'].result == 'skipped') || ((github.event_name == 'push' || github.event_name == 'workflow_dispatch') && needs.eligibility.outputs.release_mode == 'formal' && needs.eligibility.outputs.windows_byte_source == 'offline-sealed' && needs['build-windows'].result == 'skipped' && needs['prove-windows-preflight'].result == 'skipped' && needs['sign-windows-formal'].result == 'skipped' && needs['seal-windows-formal'].result == 'skipped' && needs['admit-offline-windows-formal'].result == 'success')) }}",
      );
      expect(verify).toContain(
        "    needs:\n      [\n        eligibility,\n        build-windows,\n        build-macos,\n        pin-release-build-inputs,\n        prove-windows-preflight,\n        sign-windows-formal,\n        seal-windows-formal,\n        admit-offline-windows-formal,\n      ]",
      );
      expect(verify).toContain(
        "artifact-ids: ${{ needs['pin-release-build-inputs'].outputs.artifact_id }}",
      );
    }
    expect(verify).toContain("pattern: installers-windows-*");
    expect(verify).toContain("pattern: signing-*");
    expect(verify).toContain("windows-signing.mjs aggregate");
    expectExactLine(verify, "    runs-on: ubuntu-24.04");
  });

  it("parses every legal GitHub Actions job ID shape used by the topology guard", () => {
    expect(
      releaseWorkflowJobIds(`
jobs:
  _Leading_ID:
    runs-on: macos-15
  'UpperCase':
    runs-on: macos-15
  "lower-hyphen_2":
    runs-on: macos-15
`),
    ).toEqual(["_Leading_ID", "UpperCase", "lower-hyphen_2"]);
  });

  it.each(["_Windows_SMOKE", "'_Windows_SMOKE'", '"_Windows_SMOKE"'])(
    "rejects an extra legal Actions job key %s independently of its behavior",
    (jobKey) => {
      const mutated = replaceInGraph(
        graph,
        "\n  verify-assets:\n",
        `
  ${jobKey}:
    runs-on: macos-15
    steps:
      - name: Harmless topology mutation
        run: echo unexpected extra job

  verify-assets:
`,
      );
      expect(mutated.combined).not.toBe(graph.combined);
      expect(() =>
        assertReleaseWorkflowDoesNotExecuteInstallers(mutated),
      ).toThrow(/unexpected Release job topology:.*_Windows_SMOKE/u);
    },
  );

  it("fails closed on an escaped YAML spelling of a legal Actions job ID", () => {
    const mutated = replaceInGraph(
      graph,
      "\n  verify-assets:\n",
      `
  "\\x5fWindows_SMOKE":
    runs-on: macos-15
    steps:
      - run: echo unexpected escaped job key

  verify-assets:
`,
    );
    expect(mutated.combined).not.toBe(graph.combined);
    expect(() => expandWorkflowJobs(mutated)).toThrow(
      /unsupported Release job key syntax/u,
    );
  });

  it("fails closed on an escaped YAML spelling of the run step key", () => {
    const step = `
      - name: Mutated escaped run key
        shell: pwsh
        "\\x72un": '.\\release-assets\\FyAgent-smoke-setup.exe /S'
`;
    const mutated = replaceInGraph(
      graph,
      "\n      - name: Checkout immutable formal verification boundary\n",
      `${step}\n      - name: Checkout immutable formal verification boundary\n`,
    );
    expect(mutated.combined).not.toBe(graph.combined);
    expect(
      [...expandWorkflowJobs(mutated).map((entry) => entry.id)].sort(),
    ).toEqual([...EXPECTED_RELEASE_JOB_IDS].sort());
    expect(() =>
      assertReleaseWorkflowDoesNotExecuteInstallers(mutated),
    ).toThrow(/unsupported Release direct mapping key syntax/u);
  });

  it("fails closed on sequence-first run keys and flow-mapping steps", () => {
    const sequenceItems = [
      "      - run: .\\release-assets\\FyAgent-smoke-setup.exe /S",
      "      - { run: .\\release-assets\\FyAgent-smoke-setup.exe /S }",
    ];
    for (const sequenceItem of sequenceItems) {
      const mutated = replaceInGraph(
        graph,
        "\n      - name: Checkout immutable formal verification boundary\n",
        `\n${sequenceItem}\n\n      - name: Checkout immutable formal verification boundary\n`,
      );
      expect(mutated.combined).not.toBe(graph.combined);
      expect(
        [...expandWorkflowJobs(mutated).map((entry) => entry.id)].sort(),
      ).toEqual([...EXPECTED_RELEASE_JOB_IDS].sort());
      expect(() =>
        assertReleaseWorkflowDoesNotExecuteInstallers(mutated),
      ).toThrow(/unsupported Release step sequence item syntax/u);
    }
  });

  it.each(["'", '"'])(
    "rejects a %s-quoted inline installer command before shell scanning",
    (quote) => {
      const step = `
      - name: Mutated quoted installer execution
        shell: pwsh
        run: ${quote}.\\release-assets\\FyAgent-smoke-setup.exe /S${quote}
`;
      const mutated = replaceInGraph(
        graph,
        "\n      - name: Checkout immutable formal verification boundary\n",
        `${step}\n      - name: Checkout immutable formal verification boundary\n`,
      );
      expect(mutated.combined).not.toBe(graph.combined);
      expect(
        [...expandWorkflowJobs(mutated).map((entry) => entry.id)].sort(),
      ).toEqual([...EXPECTED_RELEASE_JOB_IDS].sort());
      expect(() =>
        assertReleaseWorkflowDoesNotExecuteInstallers(mutated),
      ).toThrow(/unsupported Release inline run scalar/u);
    },
  );

  it.each([
    {
      launch: "lowercase Start-Process under a commented quoted run key",
      runHeader: '"run" : |2- # execution-guard mutation',
      script: "start-process $env:FYAGENT_WINDOWS_FINAL_ASSET /S",
      expectedError: /via Start-Process/u,
    },
    {
      launch: "a variable command",
      script:
        "$candidate = $env:FYAGENT_WINDOWS_FINAL_ASSET\n          & $candidate /S",
      expectedError: /non-allowlisted PowerShell call operator/u,
    },
    {
      launch: "cmd.exe",
      script: 'cmd.exe /c "$env:FYAGENT_WINDOWS_FINAL_ASSET /S"',
      expectedError: /via cmd command shell/u,
    },
    {
      launch: "the PowerShell call operator with an environment variable",
      script: "& $env:FYAGENT_WINDOWS_FINAL_ASSET /S",
      expectedError: /non-allowlisted PowerShell call operator/u,
    },
    {
      launch: "a direct executable path",
      script: ".\\release-assets\\FyAgent-smoke-setup.exe /S",
      expectedError: /via direct executable command/u,
    },
  ])(
    "rejects installer execution in an existing job via $launch",
    ({ runHeader = "run: |", script, expectedError }) => {
      const step = `
      - name: Mutated installer execution
        shell: pwsh
        ${runHeader}
          ${script}
`;
      const mutated = replaceInGraph(
        graph,
        "\n      - name: Checkout immutable formal verification boundary\n",
        `${step}\n      - name: Checkout immutable formal verification boundary\n`,
      );
      expect(mutated.combined).not.toBe(graph.combined);
      expect(
        [...expandWorkflowJobs(mutated).map((entry) => entry.id)].sort(),
      ).toEqual([...EXPECTED_RELEASE_JOB_IDS].sort());
      expect(() =>
        assertReleaseWorkflowDoesNotExecuteInstallers(mutated),
      ).toThrow(expectedError);
    },
  );

  it("pins all build outputs before the provider receives an artifact token", () => {
    const pin = workflowJobBlock(graph, "pin-release-build-inputs");
    if (isModular) {
      expectExactLine(
        pin,
        "    needs: [eligibility, windows-build, build-macos]",
      );
    } else {
      expectExactLine(
        pin,
        "    needs: [eligibility, build-windows, build-macos, admit-offline-windows-formal]",
      );
    }
    expectExactLine(pin, "    runs-on: ubuntu-24.04");
    expect(pin).toContain(
      "artifact_id: ${{ steps.upload.outputs.artifact-id }}",
    );
    expect(pin).toContain(
      "artifact_digest: ${{ steps.upload.outputs.artifact-digest }}",
    );
    expect(pin).toContain("pattern: raw-windows-*");
    expect(pin).toContain("name: installers-macos-universal");
    expect(pin).toContain(
      "path: release-build-inputs/installers-macos-universal",
    );
    expect(pin).not.toContain("pattern: installers-macos-*");
    expect(pin).toContain("pattern: metadata-*");
    expect(pin).toContain("pin-release-build-inputs.mjs create");
    expect(pin).toContain("name: trusted-build-inputs");
    expect(pin.match(/uses: actions\/upload-artifact@/gu)).toHaveLength(1);
    expect(pin).not.toContain("${{ secrets.");
    expect(pin).not.toContain("SIGNER_");

    const formal = workflowJobBlock(graph, "sign-windows-formal");
    expect(formal).toContain("pin-release-build-inputs");
  });

  it("aggregates signing evidence and attests six subjects into seven attachments", () => {
    const verify = workflowJobBlock(graph, "verify-assets");
    expect(verify).toContain(
      isModular
        ? "artifact-ids: ${{ inputs.pinned_artifact_id }}"
        : "artifact-ids: ${{ needs['pin-release-build-inputs'].outputs.artifact_id }}",
    );
    expect(verify).toContain("pin-release-build-inputs.mjs verify");
    expect(verify).toContain("pattern: installers-windows-*");
    expect(verify).not.toContain("pattern: metadata-*");
    expect(verify).toContain("pattern: signing-*");
    expect(verify).not.toContain("pattern: raw-*");
    expect(verify).not.toContain("formal-candidate-");
    expect(verify).toContain("signing downloaded-signing signing-fragments");
    expect(verify).toContain("windows-signing.mjs aggregate");
    expect(verify).toContain(
      "--x64-status signing-fragments/windows-signing-x64.json",
    );
    expect(verify).toContain(
      "--arm64-status signing-fragments/windows-signing-arm64.json",
    );
    expect(verify).toContain("--output verified-subjects/signing-status.json");
    expect(verify).toContain("Upload the exact six attestation subjects");

    const attest = workflowJobBlock(graph, "attest");
    if (!isModular) {
      expectExactLine(attest, "    needs: [eligibility, verify-assets]");
    }
    expectExactLine(attest, "    runs-on: ubuntu-24.04");
    expect(attest).toContain(
      "actions/attest@1e69f48acb82d1966a394da916b4c1698aa569d6",
    );
    expect(attest).toContain("subject-path: verified-subjects/*");
    expect(attest).toContain("Recheck the exact six subjects");
    expect(attest).toContain("exact seven Release attachments");
    expect(attest).toContain("prepare-release-publication.mjs assemble");

    const publish = workflowJobBlock(graph, "publish");
    expectExactLine(
      publish,
      isModular ? "    needs: [attest]" : "    needs: [eligibility, attest]",
    );
    expectExactLine(publish, "    runs-on: ubuntu-24.04");
    expect(publish).toContain("fyagent-windows-signing-status/v1");
    expect(publish).toContain("## Windows installer signing status");
    expect(publish).toContain(".signature.status");
    expect(publish).toContain(".signature.publisher");
    expect(publish).toContain(".signature.timestampCertificate");
    expect(publish).toContain(".attestation.bundle");
    expect(publish).toContain(".attestation.subjectName");
    expect(publish).toContain(".attestation.subjectDigest");
    expect(publish).toContain("signing-status.json");
    expect(publish).toContain("length == 7");
    expect(publish).toContain("(.assets | length) == 7");
  });

  it("seals the universal macOS app with Developer ID and notarizes the DMG", () => {
    const macJob = workflowJobBlock(graph, "build-macos");
    const macSignedAppVerifier = read(MACOS_SIGNED_APP_VERIFIER);
    const macSignedDmgVerifier = read(MACOS_SIGNED_DMG_VERIFIER);
    const macDeveloperId = read(MACOS_DEVELOPER_ID);
    const macSigningPolicy = read(MACOS_SIGNING_POLICY);
    const hdiutilRetry = read(MACOS_HDIUTIL_RETRY);
    const createDmg = read(MACOS_CREATE_DMG);
    const dmgLayout = read(MACOS_DMG_LAYOUT);
    const dmgBackground = read(MACOS_DMG_BACKGROUND_RENDERER);
    const macPrivilegedHelperVerifier = read(MACOS_PRIVILEGED_HELPER_VERIFIER);
    const macPrivilegedHelperEmbed = read(MACOS_PRIVILEGED_HELPER_EMBED);
    const macPrivilegedHelperBuild = read(MACOS_PRIVILEGED_HELPER_BUILD);
    const macInfoPlist = read(MACOS_INFO_PLIST);
    const macHelperInfoPlist = read(MACOS_HELPER_INFO_PLIST);
    expect(trackedMode(MACOS_SIGNED_APP_VERIFIER)).toBe("100755");
    expect(trackedMode(MACOS_SIGNED_DMG_VERIFIER)).toBe("100755");
    expect(trackedMode(MACOS_DEVELOPER_ID)).toBe("100755");
    for (const helper of [
      MACOS_PRIVILEGED_HELPER_VERIFIER,
      MACOS_PRIVILEGED_HELPER_EMBED,
      MACOS_PRIVILEGED_HELPER_BUILD,
    ]) {
      expect(trackedMode(helper)).toBe("100755");
      if (isPosixTaskHost(process.platform)) {
        expect((fs.statSync(helper).mode & 0o111) !== 0).toBe(true);
      }
    }
    const tauriConfig = JSON.parse(read(TAURI_CONFIG)) as {
      bundle?: {
        macOS?: {
          signingIdentity?: string;
          hardenedRuntime?: boolean;
          entitlements?: string;
        };
      };
    };
    expect(source).toContain("--target universal-apple-darwin");
    expect(source).toContain("--bundles app");
    expect(source).toContain("--features macos-privileged-client");
    expect(source).toContain("lipo -archs");
    expect(source).toContain("CFBundleShortVersionString");
    expect(source).toContain("com.fyagent.desktop");
    expect(macJob).toContain("scripts/release/macos-developer-id.sh prepare");
    expect(macJob).toContain("scripts/release/macos-developer-id.sh sign-app");
    expect(macJob).toContain(
      "scripts/release/build-macos-privileged-helper.sh",
    );
    expect(macJob).toContain(
      "scripts/release/embed-macos-privileged-helper.sh",
    );
    expect(
      macJob.indexOf("scripts/release/build-macos-privileged-helper.sh"),
    ).toBeLessThan(macJob.indexOf("Build universal macOS app"));
    expect(
      macJob.indexOf("scripts/release/embed-macos-privileged-helper.sh"),
    ).toBeGreaterThan(
      macJob.indexOf("scripts/release/build-macos-privileged-helper.sh"),
    );
    expect(
      macJob.indexOf("scripts/release/macos-developer-id.sh sign-app"),
    ).toBeGreaterThan(
      macJob.indexOf("scripts/release/embed-macos-privileged-helper.sh"),
    );
    expect(
      macJob.indexOf("scripts/release/macos-developer-id.sh sign-app"),
    ).toBeGreaterThan(
      macJob.indexOf("verify-macos-privileged-helper.sh --structure-only"),
    );
    expect(macJob).toContain(
      "scripts/release/macos-developer-id.sh notarize-app",
    );
    expect(macJob).toContain("scripts/release/macos-developer-id.sh sign-dmg");
    expect(macJob).toContain(
      "scripts/release/macos-developer-id.sh notarize-dmg",
    );
    expect(macJob).toContain(
      "scripts/release/macos-developer-id.sh staple-app",
    );
    expect(macJob).toContain("scripts/release/create-macos-dmg.sh");
    expect(macJob).toContain("src-tauri/icons/dmg-background.png");
    expect(macJob).toContain(
      '[ -f "$mount_point/.background/background.png" ]',
    );
    expect(macJob).toContain('[ -f "$mount_point/.DS_Store" ]');
    expect(macJob).toContain(
      "astral-sh/setup-uv@c771a70e6277c0a99b617c7a806ffedaca235ff9",
    );
    expect(macJob).toContain(
      "run: node scripts/ci/verify-toolchain.mjs --emit-github-output",
    );
    expect(macJob).toContain("run: uv sync --locked --group dmg-layout");
    expect(createDmg).toContain('ln -s /Applications "$stage/Applications"');
    expect(createDmg).toContain("--app-xy 180,188");
    expect(createDmg).toContain("--apps-xy 480,188");
    expect(createDmg).toContain("--window 660x400");
    expect(createDmg).toContain("--icon-size 128");
    expect(createDmg).toContain("uv run --locked --group dmg-layout python");
    expect(createDmg).toContain(
      'create -volname \'FyAgent\' -srcfolder "$stage" -ov -fs HFS+ -format UDRW "$udrw_path"',
    );
    expect(createDmg).toContain(
      'convert "$udrw_path" -format UDZO -imagekey zlib-level=9 -ov -o "$output_path"',
    );
    expect(createDmg).not.toContain("osascript");
    expect(createDmg).not.toContain("bless");
    expect(createDmg).not.toContain("skip-jenkins");
    expect(createDmg).not.toContain("dmgbuild");
    expect(createDmg).not.toContain("hdiutil detach -force");
    expect(dmgLayout).toContain('store[app_name]["Iloc"] = app_xy');
    expect(dmgLayout).toContain(
      'store[applications_name]["Iloc"] = applications_xy',
    );
    expect(dmgLayout).toContain("backgroundImageAlias");
    expect(dmgLayout).toContain(
      '"{{%d, %d}, {%d, %d}}"\n            % (left, top, window[0], window[1])',
    );
    expect(dmgLayout).not.toContain("right = left + window[0]");
    expect(dmgLayout).not.toContain('["vSrn"]');
    expect(dmgLayout).toContain("ContainerShowSidebar");
    expect(dmgLayout).toContain('".fseventsd"');
    expect(dmgLayout).toContain("HIDDEN_ILOC");
    expect(createDmg).toContain("$mount_point/.fseventsd");
    expect(createDmg).toContain("chflags hidden");
    expect(dmgLayout).not.toContain("osascript");
    expect(dmgLayout).not.toContain("hdiutil");
    expect(dmgBackground).toContain("DMG_WINDOW_WIDTH_PT = 660");
    expect(dmgBackground).toContain("DMG_BACKGROUND_SCALE = 2");
    expect(dmgBackground).toContain("DMG_BACKGROUND_PIXELS_PER_METER = 5669");
    expect(macJob).toContain('[ -L "$mount_point/Applications" ]');
    expect(macJob).toContain(
      '[ "$(readlink "$mount_point/Applications")" = "/Applications" ]',
    );
    expect(macJob).toContain(
      'scripts/release/verify-macos-signed-app.sh "$APP_PATH"',
    );
    expect(macJob).not.toContain("macOS.zip");
    expect(macJob).not.toContain("ditto -c -k");
    expect(macJob).not.toContain("unzip_root");
    expect(macJob).toContain("scripts/release/macos-developer-id.sh teardown");
    expect(macJob).toContain("secrets.FYAGENT_APPLE_CERTIFICATE_P12_BASE64");
    expect(macJob).toContain("secrets.FYAGENT_APPLE_CERTIFICATE_PASSWORD");
    expect(macJob).toContain("secrets.FYAGENT_APPLE_ID");
    expect(macJob).toContain("secrets.FYAGENT_APPLE_APP_SPECIFIC_PASSWORD");
    expect(macJob.match(/\$\{\{ secrets\.FYAGENT_APPLE_/gu)).toHaveLength(4);
    expectExactLine(
      namedStepBlock(macJob, "Seal and verify the Developer ID app"),
      isModular
        ? "        if: inputs.release_mode == 'formal'"
        : "        if: needs.eligibility.outputs.release_mode == 'formal'",
    );
    expectExactLine(
      namedStepBlock(macJob, "Create and notarize the styled Developer ID DMG"),
      isModular
        ? "        if: inputs.release_mode == 'formal'"
        : "        if: needs.eligibility.outputs.release_mode == 'formal'",
    );
    expect(macDeveloperId).toContain("notarytool");
    expect(macDeveloperId).toContain("notarytool submit");
    expect(macDeveloperId).toContain("notarytool info");
    expect(macDeveloperId).toContain("notarytool log");
    expect(macDeveloperId).not.toMatch(/^\s*xcrun notarytool wait\b/m);
    expect(macDeveloperId).toContain("FYAGENT_NOTARY_WAIT_SECONDS");
    expect(macDeveloperId.match(/notarytool submit/gu)).toHaveLength(1);
    expectExactLine(macJob, "    timeout-minutes: 360");
    expect(macDeveloperId).toContain("notarize_app");
    expect(macDeveloperId).toContain("stapler staple");
    expect(macDeveloperId).toContain("--options runtime");
    expect(macDeveloperId).toContain("--timestamp");
    expect(macDeveloperId).toContain("apple-root-ca.cer");
    expect(macDeveloperId).toContain("apple-developer-id-g2-ca.cer");
    expect(macDeveloperId).not.toContain("codesign --force --sign -");
    expect(macSigningPolicy).toContain(
      "Developer ID Application: William Wang (HY446996QX)",
    );
    expect(macSigningPolicy).toContain("HY446996QX");
    expect(macSigningPolicy).toContain(PRIVILEGED_HELPER_IDENTIFIER);
    expect(macSigningPolicy).toContain(PRIVILEGED_HELPER_RELPATH);
    expect(macSigningPolicy).toContain(PRIVILEGED_CLIENT_RELPATH);
    expect(source).toContain("hdiutil attach");
    expect(source).toContain("-readonly");
    expect(createDmg).toContain('RETRY_HDIUTIL="$SCRIPT_DIR/retry-hdiutil.sh"');
    expect(createDmg.match(/"\$RETRY_HDIUTIL"/gu)?.length).toBe(3);
    expect(hdiutilRetry).toContain("create|convert");
    expect(hdiutilRetry).toContain("max_attempts=5");
    expect(hdiutilRetry).toContain("grep -Fq -- 'Resource busy'");
    expect(hdiutilRetry).toContain(
      "grep -Fq -- 'Resource temporarily unavailable'",
    );
    expect(hdiutilRetry).toContain("delay=$((1 << attempt))");
    expect(hdiutilRetry).toContain('hdiutil "$@" >"$log_file" 2>&1');
    expect(hdiutilRetry).not.toContain(" | ");
    expect(hdiutilRetry).not.toContain("|| true");
    expect(macJob).not.toContain("osascript");
    expect(macJob).not.toContain("skip-jenkins");
    expect(macJob).not.toContain("dmgbuild");
    expect(macJob).not.toContain("pip3 install");
    expect(macJob).not.toContain("hdiutil detach -force");
    expect(macJob).not.toMatch(/kill[^\n]*diskimages/iu);
    expect(tauriConfig.bundle?.macOS).not.toHaveProperty("signingIdentity");
    expect(tauriConfig.bundle?.macOS?.hardenedRuntime).toBe(true);
    expect(tauriConfig.bundle?.macOS?.entitlements).toBe(
      "entitlements.macos.plist",
    );
    expect(macJob).not.toContain("APPLE_SIGNING_IDENTITY");
    expect(macJob).not.toContain("codesign --force --sign -");
    expect(
      macJob.match(/scripts\/release\/verify-macos-signed-app\.sh/gu),
    ).toHaveLength(3);
    const appStaple = macJob.indexOf(
      'scripts/release/macos-developer-id.sh staple-app "$APP_PATH"',
    );
    const appNotarize = macJob.indexOf(
      'scripts/release/macos-developer-id.sh notarize-app "$APP_PATH"',
    );
    const dmgCreate = macJob.indexOf("scripts/release/create-macos-dmg.sh");
    expect(appNotarize).toBeGreaterThan(
      macJob.indexOf("scripts/release/macos-developer-id.sh sign-app"),
    );
    expect(appNotarize).toBeLessThan(appStaple);
    expect(appStaple).toBeGreaterThan(-1);
    expect(appStaple).toBeLessThan(dmgCreate);
    expect(macJob).toContain(
      'scripts/release/verify-macos-signed-app.sh "$mount_point/FyAgent.app"',
    );
    expect(macJob).not.toContain(
      'scripts/release/verify-macos-signed-app.sh --signature-only "$mount_point/FyAgent.app"',
    );
    expect(
      macJob.match(/scripts\/release\/verify-macos-signed-dmg\.sh/gu),
    ).toHaveLength(1);
    expect(macSignedAppVerifier).toContain(
      "for architecture in arm64 x86_64; do",
    );
    expect(macSignedAppVerifier).toContain("Signature=adhoc");
    expect(macSignedAppVerifier).toContain("flags=.*runtime");
    expect(macSignedAppVerifier).toContain("TeamIdentifier=$EXPECTED_TEAM_ID");
    expect(macSignedAppVerifier).toContain("^Sealed Resources version=");
    expect(macSignedAppVerifier).toContain(
      "codesign --verify --deep --strict --verbose=4",
    );
    expect(macSignedAppVerifier).toContain("xcrun stapler validate");
    expect(macSignedAppVerifier).toContain(
      'verify-macos-privileged-helper.sh" "$app_path"',
    );
    expect(macSignedAppVerifier).toContain(
      "formal Developer ID verification requires the nested privileged helper",
    );
    expect(macSignedAppVerifier).toContain(
      "nested privileged helper is absent; skipping nested helper verification",
    );
    expect(macSignedAppVerifier).not.toMatch(
      /codesign\s+--force[^\n]*--deep/gu,
    );
    expect(macDeveloperId).toContain("sign_nested_privileged_code");
    expect(macDeveloperId).toContain("EXPECTED_PRIVILEGED_CLIENT_RELPATH");
    expect(macDeveloperId).toContain("EXPECTED_PRIVILEGED_HELPER_RELPATH");
    expect(macDeveloperId).toContain("FYAGENT_ALLOW_APP_ONLY_SIGN:-0");
    expect(macDeveloperId.lastIndexOf('"$client_path"')).toBeGreaterThan(0);
    expect(macDeveloperId.lastIndexOf('"$helper_path"')).toBeGreaterThan(
      macDeveloperId.lastIndexOf('"$client_path"'),
    );
    expect(
      macDeveloperId.indexOf('--entitlements "$ENTITLEMENTS"'),
    ).toBeGreaterThan(macDeveloperId.lastIndexOf('"$helper_path"'));
    expect(macDeveloperId).not.toMatch(/^\s*codesign\s+[^\n]*--deep/mu);
    expect(macPrivilegedHelperVerifier).toContain("--structure-only");
    expect(macPrivilegedHelperVerifier).toContain(
      "for architecture in arm64 x86_64; do",
    );
    expect(macPrivilegedHelperVerifier).toContain(
      "Identifier=$expected_identifier",
    );
    expect(macPrivilegedHelperVerifier).toContain("Signature=adhoc");
    expect(macPrivilegedHelperVerifier).toContain("flags=.*runtime");
    expect(macPrivilegedHelperVerifier).toContain(
      "TeamIdentifier=$EXPECTED_TEAM_ID",
    );
    expect(macPrivilegedHelperVerifier).toContain("lipo -archs");
    expect(macPrivilegedHelperVerifier).not.toContain("notarytool");
    expect(macPrivilegedHelperVerifier).not.toMatch(
      /codesign\s+--force[^\n]*--deep/gu,
    );
    expect(macPrivilegedHelperEmbed).toContain(
      "privileged helper artifacts are absent; leaving $EXPECTED_BUNDLE_NAME unchanged",
    );
    expect(macPrivilegedHelperEmbed).toContain(
      "formal privileged helper artifacts are required before embedding",
    );
    expect(macPrivilegedHelperEmbed).toContain(
      "FYAGENT_REQUIRE_PRIVILEGED_HELPER:-0",
    );
    expect(macPrivilegedHelperEmbed).toContain(
      "FYAGENT_PRIVILEGED_ARTIFACT_ROOT:-$REPO_ROOT/src-tauri/macos-privileged-helper",
    );
    expect(macPrivilegedHelperEmbed).not.toContain("notarytool");
    expect(macPrivilegedHelperEmbed).not.toContain("codesign");
    expect(macPrivilegedHelperBuild).toContain("--arch arm64 --arch x86_64");
    expect(macPrivilegedHelperBuild).toContain(
      "--disable-automatic-resolution",
    );
    expect(macPrivilegedHelperBuild).toContain(
      'MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-12.0}"',
    );
    expect(macPrivilegedHelperBuild).toContain(
      "src-tauri/macos-privileged-helper",
    );
    expect(macPrivilegedHelperBuild).toContain(PRIVILEGED_HELPER_IDENTIFIER);
    expect(macPrivilegedHelperBuild).toContain(
      "libFyAgentPrivilegedClient.dylib",
    );
    expect(macPrivilegedHelperBuild).toContain("lipo -create");
    expect(macPrivilegedHelperBuild).not.toContain("notarytool");
    expect(macPrivilegedHelperBuild).not.toContain("codesign");
    expect(macPrivilegedHelperBuild).not.toMatch(/branch:\s*["']main["']/u);
    expect(macInfoPlist).toContain("CFBundleURLTypes");
    expect(macInfoPlist).toContain("<string>fyagent</string>");
    expect(macInfoPlist).toContain("SMPrivilegedExecutables");
    expect(macInfoPlist).toContain(PRIVILEGED_HELPER_IDENTIFIER);
    expect(macInfoPlist).toContain("anchor apple generic");
    expect(macInfoPlist).toContain("HY446996QX");
    expect(macHelperInfoPlist).toContain(
      "<string>com.fyagent.desktop.system-commit-helper</string>",
    );
    const appVersion = execFileSync(
      process.execPath,
      [path.join(ROOT, "scripts", "version.mjs"), "get"],
      { cwd: ROOT, encoding: "utf8" },
    ).trim();
    expect(macHelperInfoPlist).toContain(`<string>${appVersion}</string>`);
    expect(macInfoPlist).toContain(
      `info[CFBundleVersion] &gt;= "${appVersion}"`,
    );
    expect(read(BUILD_RS)).toContain("emit_privileged_client_link");
    expect(read(BUILD_RS)).toContain(
      "macos-privileged-helper/dist/libFyAgentPrivilegedClient.dylib",
    );
    expect(
      namedStepBlock(macJob, "Build nested privileged helper and client"),
    ).toContain('FYAGENT_REQUIRE_PRIVILEGED_HELPER: "1"');
    expect(namedStepBlock(macJob, "Embed nested privileged helper")).toContain(
      "verify-macos-privileged-helper.sh --structure-only",
    );
    expect(macJob).not.toContain("FYAGENT_MACOS_SYSTEM_COMMIT_MODE: formal");
    expect(macJob).toContain(
      "production runtime remains compile-time disabled until a dedicated",
    );
    expect(macSignedDmgVerifier).toContain("Authority=$EXPECTED_AUTHORITY");
    expect(macSignedDmgVerifier).toContain("xcrun stapler validate");
    expect(macJob).not.toContain("unexpectedly has a code signature");
    expect(macJob).not.toContain("code object is not signed at all");
    expect(source).toContain("FyAgent-${APP_VERSION}-macOS.dmg");
    expect(source).not.toContain("FyAgent-${APP_VERSION}-macOS.zip");
  });

  it("keeps macOS preflight packaging secret-free and separate from formal signing", () => {
    const macJob = workflowJobBlock(graph, "build-macos");
    const preflight = namedStepBlock(
      macJob,
      "Package secret-free macOS preflight DMG",
    );
    expectExactLine(
      preflight,
      isModular
        ? "        if: inputs.release_mode == 'preflight'"
        : "        if: needs.eligibility.outputs.release_mode == 'preflight'",
    );
    expect(preflight).toContain("scripts/release/create-macos-dmg.sh");
    expect(preflight).not.toContain("${{ secrets.");
    expect(preflight).not.toContain("macos-developer-id.sh");
    expect(preflight).not.toContain("verify-macos-signed-");
    expect(preflight).not.toContain("notarytool");
    expect(preflight).toContain(
      "prepare-release-publication.mjs verify-target",
    );
  });

  describe("executes the Developer ID verifiers for both slices and fails closed on trust drift", () => {
    it("accepts both application slices", { timeout: 30_000 }, () => {
      const accepted = runMacSignedAppVerifier("accepted");
      expect(accepted.status, accepted.stderr).toBe(0);
      const displayCalls = accepted.calls.filter((call) =>
        call.startsWith("--display "),
      );
      expect(displayCalls.slice(0, 2)).toEqual([
        expect.stringContaining("--architecture arm64"),
        expect.stringContaining("--architecture x86_64"),
      ]);
      expect(
        displayCalls.filter((call) => call.includes("system-commit-helper")),
      ).toHaveLength(2);
      expect(
        displayCalls.filter((call) =>
          call.includes("libFyAgentPrivilegedClient"),
        ),
      ).toHaveLength(2);
      expect(accepted.calls).toContainEqual(
        expect.stringContaining("--verify --deep --strict"),
      );
    });

    it.each([
      "adhoc",
      "authority",
      "linker",
      "not-stapled",
      "team",
      "timestamp",
      "unsealed",
      "verify-fail",
    ])(
      "rejects application trust drift: %s",
      { timeout: 30_000 },
      (rejected) => {
        const result = runMacSignedAppVerifier(rejected);
        expect(result.status, `${rejected}: ${result.stderr}`).not.toBe(0);
      },
    );

    it("permits an unstapled signature-only check", { timeout: 30_000 }, () => {
      const signatureOnlyUnstapled = runMacSignedAppVerifier("not-stapled", [
        "--signature-only",
      ]);
      expect(signatureOnlyUnstapled.status, signatureOnlyUnstapled.stderr).toBe(
        0,
      );
    });

    it("accepts a signed and stapled DMG", { timeout: 30_000 }, () => {
      const acceptedDmg = runMacSignedDmgVerifier("accepted");
      expect(acceptedDmg.status, acceptedDmg.stderr).toBe(0);
    });

    it.each(["adhoc", "authority", "not-stapled", "team"])(
      "rejects DMG trust drift: %s",
      { timeout: 30_000 },
      (rejected) => {
        const result = runMacSignedDmgVerifier(rejected);
        expect(result.status, `dmg ${rejected}: ${result.stderr}`).not.toBe(0);
      },
    );
  });

  describe("requires nested privileged helper signatures after the main app checks", () => {
    it("rejects a missing formal helper", { timeout: 30_000 }, () => {
      const missingFormal = runMacSignedAppVerifier("accepted", [], {
        helper: "absent",
      });
      expect(missingFormal.status, missingFormal.stderr).not.toBe(0);
      expect(missingFormal.stderr).toContain(
        "formal Developer ID verification requires the nested privileged helper",
      );
    });

    it(
      "allows a missing helper for signature-only",
      { timeout: 30_000 },
      () => {
        const missingSignatureOnly = runMacSignedAppVerifier(
          "accepted",
          ["--signature-only"],
          { helper: "absent" },
        );
        expect(missingSignatureOnly.status, missingSignatureOnly.stderr).toBe(
          0,
        );
        expect(missingSignatureOnly.stderr).toContain(
          "nested privileged helper is absent; skipping nested helper verification",
        );
      },
    );

    it(
      "allows an explicitly optional missing helper",
      { timeout: 30_000 },
      () => {
        const missingSkipEnv = runMacSignedAppVerifier("accepted", [], {
          helper: "absent",
          env: { FYAGENT_REQUIRE_PRIVILEGED_HELPER: "0" },
        });
        expect(missingSkipEnv.status, missingSkipEnv.stderr).toBe(0);
        expect(missingSkipEnv.stderr).toContain(
          "nested privileged helper is absent; skipping nested helper verification",
        );
      },
    );

    it("rejects an ad-hoc helper", { timeout: 30_000 }, () => {
      const helperAdhoc = runMacSignedAppVerifier("accepted", [], {
        env: { FYAGENT_FAKE_HELPER_MODE: "adhoc" },
      });
      expect(helperAdhoc.status, helperAdhoc.stderr).not.toBe(0);
      expect(helperAdhoc.stderr).toContain("ad-hoc");
    });

    it("rejects a single-architecture helper", { timeout: 30_000 }, () => {
      const helperThin = runMacSignedAppVerifier("accepted", [], {
        env: { FYAGENT_FAKE_LIPO_MODE: "arm64-only" },
      });
      expect(helperThin.status, helperThin.stderr).not.toBe(0);
      expect(helperThin.stderr).toContain("universal");
    });

    it(
      "checks structure without signature inspection",
      { timeout: 30_000 },
      () => {
        const structureOnly = runMacPrivilegedHelperVerifier(
          ["--structure-only"],
          {
            env: { FYAGENT_FAKE_HELPER_MODE: "adhoc" },
          },
        );
        expect(structureOnly.status, structureOnly.stderr).toBe(0);
        expect(
          structureOnly.calls.some((call) => call.startsWith("--display ")),
        ).toBe(false);
      },
    );

    it("rejects a missing Mach service label", { timeout: 30_000 }, () => {
      const missingLabel = runMacPrivilegedHelperVerifier([], {
        helper: "no-label",
      });
      expect(missingLabel.status, missingLabel.stderr).not.toBe(0);
      expect(missingLabel.stderr).toContain("Mach service label");
    });

    it("rejects additional privileged helpers", { timeout: 30_000 }, () => {
      const extraHelper = runMacPrivilegedHelperVerifier(["--structure-only"], {
        helper: "extra-helper",
      });
      expect(extraHelper.status, extraHelper.stderr).not.toBe(0);
      expect(extraHelper.stderr).toContain("exactly one privileged helper");
    });

    it(
      "accepts both nested binaries and architectures",
      { timeout: 30_000 },
      () => {
        const acceptedHelper = runMacPrivilegedHelperVerifier();
        expect(acceptedHelper.status, acceptedHelper.stderr).toBe(0);
        expect(
          acceptedHelper.calls.filter((call) => call.startsWith("--display ")),
        ).toHaveLength(4);
      },
    );

    it(
      "leaves the app unchanged without optional artifacts",
      { timeout: 30_000 },
      () => {
        const missingArtifacts = runEmbedPrivilegedHelper();
        expect(missingArtifacts.status, missingArtifacts.stderr).toBe(0);
        expect(missingArtifacts.stderr).toContain(
          "leaving FyAgent.app unchanged",
        );
        expect(
          fs.existsSync(
            path.join(missingArtifacts.appPath, PRIVILEGED_HELPER_RELPATH),
          ),
        ).toBe(false);
      },
    );

    it(
      "rejects missing required artifacts before embedding",
      { timeout: 30_000 },
      () => {
        const requiredMissing = runEmbedPrivilegedHelper({
          FYAGENT_REQUIRE_PRIVILEGED_HELPER: "1",
        });
        expect(requiredMissing.status, requiredMissing.stderr).not.toBe(0);
        expect(requiredMissing.stderr).toContain(
          "formal privileged helper artifacts are required before embedding",
        );
        expect(
          fs.existsSync(
            path.join(requiredMissing.appPath, PRIVILEGED_HELPER_RELPATH),
          ),
        ).toBe(false);
      },
    );

    it(
      "embeds the provided helper and client bytes",
      { timeout: 30_000 },
      () => {
        const sourceRoot = fs.mkdtempSync(
          path.join(os.tmpdir(), "fyagent-helper-src-"),
        );
        temporaryRoots.push(sourceRoot);
        const helperSrc = path.join(sourceRoot, "helper-bin");
        const clientSrc = path.join(sourceRoot, "client.dylib");
        fs.writeFileSync(helperSrc, "helper-bytes");
        fs.writeFileSync(clientSrc, "client-bytes");
        const embedded = runEmbedPrivilegedHelper({
          FYAGENT_PRIVILEGED_HELPER_BIN: helperSrc,
          FYAGENT_PRIVILEGED_CLIENT_DYLIB: clientSrc,
        });
        expect(embedded.status, embedded.stderr).toBe(0);
        expect(
          fs.readFileSync(
            path.join(embedded.appPath, PRIVILEGED_HELPER_RELPATH),
            "utf8",
          ),
        ).toBe("helper-bytes");
        expect(
          fs.readFileSync(
            path.join(embedded.appPath, PRIVILEGED_CLIENT_RELPATH),
            "utf8",
          ),
        ).toBe("client-bytes");
      },
    );

    it(
      "rejects partial artifacts without adding a helper",
      { timeout: 30_000 },
      () => {
        const sourceRoot = fs.mkdtempSync(
          path.join(os.tmpdir(), "fyagent-helper-src-"),
        );
        temporaryRoots.push(sourceRoot);
        const helperSrc = path.join(sourceRoot, "helper-bin");
        fs.writeFileSync(helperSrc, "helper-bytes");
        const partial = runEmbedPrivilegedHelper({
          FYAGENT_PRIVILEGED_HELPER_BIN: helperSrc,
        });
        expect(partial.status, partial.stderr).not.toBe(0);
        expect(fs.existsSync(partial.appPath)).toBe(true);
        expect(
          fs.existsSync(path.join(partial.appPath, PRIVILEGED_HELPER_RELPATH)),
        ).toBe(false);
      },
    );
  });

  it("recovers only an owned failed draft, then publishes once through a fresh verified transaction", () => {
    const publish = workflowJobBlock(graph, "publish");
    expect(publish).toContain("releases?per_page=100");
    expect(publish).toContain(
      "A published Release already exists for $RELEASE_TAG; published versions are immutable",
    );
    const repairIdentity = publish.indexOf(
      '[ "$RELEASE_DISPATCH_MODE" = formal-repair ]',
    );
    const immutableRelease = publish.indexOf(
      "A published Release already exists for $RELEASE_TAG; published versions are immutable",
    );
    expect(repairIdentity).toBeGreaterThan(0);
    expect(immutableRelease).toBeGreaterThan(repairIdentity);
    expect(publish).toContain(
      '[ "$GITHUB_WORKFLOW_SHA" = "$SOURCE_SHA" ] && [ "$TRUSTED_WORKFLOW_SHA" = "$SOURCE_SHA" ]',
    );
    expect(publish).toContain("verify-release-draft-ownership.mjs inspect");
    expect(publish).toContain("verify-release-draft-ownership.mjs verify");
    expect(publish).toContain(
      "actions/runs/$recovery_run_id/attempts/$recovery_run_attempt",
    );
    expect(publish).toContain(
      "actions/runs/$recovery_run_id/attempts/$recovery_run_attempt/jobs?per_page=100",
    );
    expect(publish).toContain("recovery-release-fresh.json");
    expect(publish).toContain(
      '--request DELETE --output "$recovery_delete_json"',
    );
    expect(publish).toContain(
      "Owned draft id=$recovery_release_id still resolves after deletion",
    );
    expect(publish).toContain(
      "Recovered owned failed draft id=$recovery_release_id",
    );
    expect(publish).toContain("draft:true,prerelease:false");
    expect(publish).toContain('all(.state == "uploaded" and .size > 0)');
    expect(publish).toContain(
      "prepare-release-publication.mjs verify-downloads",
    );
    expect(publish).toContain("for download_attempt in 1 2 3 4; do");
    expect(publish).toContain("sleep 5");
    expect(publish).toContain("downloads_verified=true");
    const assetDownloadStart = publish.indexOf(
      'download_status="$(curl --silent',
    );
    const assetDownloadEnd = publish.indexOf(
      'if [ "$download_status" != 200 ]',
      assetDownloadStart,
    );
    const assetDownload = publish.slice(assetDownloadStart, assetDownloadEnd);
    expect(assetDownload).toContain("Accept: application/octet-stream");
    expect(assetDownload).toContain("Authorization: Bearer $GH_TOKEN");
    expect(assetDownload).not.toContain("${api_headers[@]}");
    expect(assetDownload).not.toContain("Accept: application/vnd.github+json");
    expect(publish).toContain(
      "Re-downloaded Release attachments did not converge to the verified local payload",
    );
    expect(publish).toContain("draft:false,prerelease:false");
    expect(publish).toContain('make_latest:"true"');
    expect(publish).toContain("releases/latest");
    expect(publish).toContain("failure-release-state.json");
    expect(publish).toContain("The publish outcome is unknown");
    expect(publish).toContain("published-confirmed.json");
    expect(publish).toContain(
      'release_notes_path="docs/release-notes/${RELEASE_TAG}-en.md"',
    );
    expect(publish).not.toContain("gh release create");
    expect(publish).not.toContain("gh release delete");
    expect(publish).not.toMatch(/git (?:push --delete|tag -d)/);
    expect(publish.match(/--request DELETE/gu)).toHaveLength(1);
    expect(publish).not.toMatch(/--request DELETE[^\n]*releases\/assets/iu);
    expect(publish).toContain(
      "a later formal retry may recover it only after exact source and originating-workflow provenance checks",
    );
  });

  it("checks out the immutable formal source at the publish root before the repair workflow directory", () => {
    const publish = workflowJobBlock(graph, "publish");
    const sourceStep = namedStepBlock(
      publish,
      "Checkout immutable formal source",
    );
    const repairStep = namedStepBlock(
      publish,
      "Checkout repair eligibility scripts",
    );
    const sourceAt = publish.indexOf(
      "\n      - name: Checkout immutable formal source\n",
    );
    const repairAt = publish.indexOf(
      "\n      - name: Checkout repair eligibility scripts\n",
    );
    const expectedSourceRef = isModular
      ? "\n          ref: ${{ inputs.source_sha }}\n"
      : "\n          ref: ${{ needs.eligibility.outputs.source_sha }}\n";
    const expectedWorkflowRef = isModular
      ? "ref: ${{ inputs.workflow_sha }}"
      : "ref: ${{ needs.eligibility.outputs.workflow_sha }}";
    const expectedRepairIf = isModular
      ? "if: inputs.repair == 'true'"
      : "if: needs.eligibility.outputs.repair == 'true'";
    const rootSourceRef = publish.indexOf(expectedSourceRef);
    const repairPath = publish.indexOf("\n          path: repair-workflow\n");

    expect(sourceAt).toBeGreaterThanOrEqual(0);
    expect(repairAt).toBeGreaterThan(sourceAt);
    expect(rootSourceRef).toBeGreaterThanOrEqual(0);
    expect(repairPath).toBeGreaterThan(rootSourceRef);
    expect(publish.slice(0, rootSourceRef)).not.toContain(
      "path: repair-workflow",
    );

    expect(sourceStep).toContain("fetch-depth: 0");
    expect(sourceStep).toContain("fetch-tags: true");
    expect(sourceStep).toContain("persist-credentials: false");
    expect(sourceStep).toContain(expectedSourceRef.trim());
    expect(sourceStep).not.toMatch(/\n\s+path:/);
    expect(sourceStep).not.toContain("clean:");

    expect(repairStep).toContain(expectedRepairIf);
    expect(repairStep).toContain("fetch-depth: 0");
    expect(repairStep).toContain("fetch-tags: true");
    expect(repairStep).toContain("persist-credentials: false");
    expect(repairStep).toContain("path: repair-workflow");
    expect(repairStep).toContain(expectedWorkflowRef);
    expect(repairStep).not.toContain("clean:");

    expect(publish).toContain(
      '[ "$GITHUB_WORKFLOW_SHA" = "$SOURCE_SHA" ] && [ "$TRUSTED_WORKFLOW_SHA" = "$SOURCE_SHA" ]',
    );
    expect(publish).toContain('[ "$TRUSTED_WORKFLOW_SHA" != "$SOURCE_SHA" ]');
    expect(publish).toContain('test "$(git rev-parse HEAD)" = "$SOURCE_SHA"');
    expect(publish).toContain('[ "$(git rev-parse HEAD)" = "$SOURCE_SHA" ]');
    expect(publish).toContain(
      'test "$(git -C repair-workflow rev-parse HEAD)" = "$TRUSTED_WORKFLOW_SHA"',
    );
  });

  it("rechecks the exact frozen remote eligibility before publication starts and immediately before the final PATCH", () => {
    const publish = workflowJobBlock(graph, "publish");
    expect(publish).toContain(
      isModular ? REUSABLE_PUBLISH_JOB_IF_LINE : PUBLISH_JOB_IF_LINE,
    );
    expect(publish).toContain(
      "permissions:\n      actions: read\n      checks: read\n      contents: write",
    );
    expect(publish).toContain(
      "GITHUB_WORKFLOW_SHA: ${{ github.workflow_sha }}",
    );
    expect(publish).toContain(
      "Revalidate frozen main release eligibility at publish start",
    );
    expect(
      publish.match(/node scripts\/release\/verify-dev-release-remote\.mjs/gu),
    ).toHaveLength(2);
    expect(
      publish.match(
        /node repair-workflow\/scripts\/release\/verify-dev-release-remote\.mjs/gu,
      ),
    ).toHaveLength(2);
    expect(publish.match(/--expected /gu)).toHaveLength(4);
    expect(publish).toContain('--expected "$frozen_eligibility"');
    expect(publish).toContain(
      '--expected "$RUNNER_TEMP/fyagent-frozen-release-eligibility.json"',
    );
    for (const frozenField of [
      "appVersion",
      "releaseTag",
      "sourceSha",
      "workflowSha",
      "ciRunId",
      "ciRunAttempt",
      'mode:"formal"',
    ]) {
      expect(publish).toContain(frozenField);
    }
    const finalRecheck = publish.lastIndexOf(
      "node scripts/release/verify-dev-release-remote.mjs",
    );
    const publishRequest = publish.indexOf(
      'publish_status="$(curl --silent',
      finalRecheck,
    );
    const finalPatch = publish.indexOf("--request PATCH", finalRecheck);
    expect(finalRecheck).toBeGreaterThan(
      publish.indexOf('prepublish_json="$transaction_root/prepublish.json"'),
    );
    expect(publishRequest).toBeGreaterThan(finalRecheck);
    expect(finalPatch).toBeGreaterThan(finalRecheck);
    expect(publish.slice(finalRecheck, publishRequest)).not.toContain(
      "curl --silent",
    );
  });

  it("keeps formal assets free of MSI, WiX, portable, and updater surfaces", () => {
    const normalized = source.toLowerCase();
    expect(source).not.toMatch(
      /(?:verified-subjects|release-attachments)\/latest\.json/i,
    );
    expect(normalized).not.toContain("tauri_signing_private_key");
    expect(normalized).not.toContain("portable");
    expect(source).not.toMatch(/\.msi\b/i);
    expect(source).not.toMatch(/\bwix\b/i);
    expect(source).not.toContain("installer-actions");
  });
});

describe("FyAgent Windows NSIS, elevation, signing, and manual diagnostics", () => {
  const windowsConfig = JSON.parse(read(TAURI_WINDOWS_CONFIG)) as {
    bundle: {
      targets: string[];
      windows: {
        webviewInstallMode: { type: string };
        nsis: {
          template: string;
          installerHooks: string;
          installerIcon: string;
          installMode: string;
          languages: string[];
          displayLanguageSelector: boolean;
          startMenuFolder: string;
        };
      };
    };
  };
  const template = read(NSIS_TEMPLATE);
  const contract = read(NSIS_CONTRACT);
  const lifecycle = read(NSIS_LIFECYCLE);
  const signing = read(WINDOWS_SIGNING);
  const signingEvidence = read(WINDOWS_SIGNING_EVIDENCE);
  const releaseWorkflow = loadReleaseWorkflowGraph().combined;
  const buildRs = read(BUILD_RS);
  const testManifest = read(TEST_MANIFEST);
  const releaseManifest = read(RELEASE_MANIFEST);
  const ciWorkflow = read(CI_WORKFLOW);
  const cargoToml = read(CARGO_TOML);
  const autoLaunch = read(AUTO_LAUNCH);
  const libRs = read(LIB_RS);

  it("selects normal-privilege tests and an elevated formal application manifest", () => {
    expect(testManifest).toContain(
      '<requestedExecutionLevel level="asInvoker" uiAccess="false" />',
    );
    expect(testManifest).not.toContain("requireAdministrator");
    expect(releaseManifest).toContain(
      '<requestedExecutionLevel level="requireAdministrator" uiAccess="false" />',
    );
    for (const manifest of [testManifest, releaseManifest]) {
      expect(manifest).toContain("Microsoft.Windows.Common-Controls");
      expect(manifest).toContain('version="6.0.0.0"');
    }
    expect(buildRs).toContain("FYAGENT_WINDOWS_MANIFEST");
    expect(buildRs).toContain("WindowsAttributes::new().app_manifest");
    expect(buildRs).toContain("cargo:rustc-cfg=fyagent_windows_release");
    expect(buildRs).toContain("cargo:rustc-link-arg=/MANIFEST:EMBED");
    expect(buildRs).toContain("cargo:rustc-link-arg-bins=/MANIFEST:NO");
    expect(buildRs).not.toContain("cargo:rustc-link-arg-tests=");
    expect(ciWorkflow).toContain("FYAGENT_WINDOWS_MANIFEST: test");
  });

  it("selects only per-machine bilingual NSIS with WebView2 bootstrap download", () => {
    expect(windowsConfig.bundle.targets).toEqual(["nsis"]);
    expect(windowsConfig.bundle.windows.webviewInstallMode).toEqual({
      type: "downloadBootstrapper",
    });
    expect(windowsConfig.bundle.windows.nsis).toEqual({
      template: "nsis/installer.nsi",
      installerHooks: "nsis/webview2-command.nsh",
      installerIcon: "icons/icon.ico",
      installMode: "perMachine",
      languages: ["English", "SimpChinese"],
      displayLanguageSelector: false,
      startMenuFolder: "FyAgent",
    });
    expect(template).toContain("RequestExecutionLevel admin");
    expect(template).toContain("{{#each languages}}");
    expect(template).toContain('!insertmacro MUI_LANGUAGE "{{this}}"');
    expect(template).toContain('!if "${DISPLAYLANGUAGESELECTOR}" == "true"');
    expect(template).toContain('!define MUI_ICON "${INSTALLERICON}"');
    expect(template).toContain('!define MUI_UNICON "${INSTALLERICON}"');
  });

  it("leaves installation-path selection to the standard NSIS directory flow", () => {
    expect(template).toContain("!insertmacro MUI_PAGE_DIRECTORY");
    expect(template).not.toContain("Function FyAgentValidateFinalInstallDir");
    expect(template).not.toContain("GetDriveTypeW");
    expect(template).not.toContain("FYAGENT_DRIVE_FIXED");
    expect(template).not.toContain("MUI_PAGE_CUSTOMFUNCTION_LEAVE");
    expect(template).not.toContain("Section -FyAgentInstallDirGate");

    const earlyChecks = template.indexOf("Section EarlyChecks");
    const webview = template.indexOf("Section WebView2");
    const setOutPath = template.indexOf("SetOutPath $INSTDIR");
    expect(earlyChecks).toBeGreaterThan(-1);
    expect(webview).toBeGreaterThan(earlyChecks);
    expect(setOutPath).toBeGreaterThan(webview);
  });

  it("pins a hermetic NSIS source verifier to the config and template boundary", () => {
    expect(contract).toContain("tauri.windows.conf.json");
    expect(contract).toContain("nsis/installer.nsi");
    expect(contract).toContain("downloadBootstrapper");
    expect(contract).toContain("perMachine");
    expect(contract).toContain("assertInstallPathPolicyContract");
    expect(contract).toContain(
      "must not reintroduce custom installation-path restriction",
    );
    expect(contract).toContain("WebView2");
    expect(contract).toContain("SetOutPath");
  });

  it("retains the manual native lifecycle diagnostic and derives product architecture from installed fyagent.exe", () => {
    expect(lifecycle).toContain("fyagent.exe");
    expect(lifecycle).toContain("0x8664");
    expect(lifecycle).toContain("0xAA64");
    expect(lifecycle).toContain("$InstallerPath");
    expect(lifecycle).toContain("$Architecture");
    expect(lifecycle).toContain("$AppVersion");
    expect(lifecycle).toContain("DisplayVersion");
    expect(lifecycle).toMatch(/\/D=/);
    expect(lifecycle).not.toContain("relative-path-negative");
    expect(lifecycle).not.toContain("unc-network-negative");
    expect(lifecycle).not.toContain("unsupported-drive-network-negative");
    expect(lifecycle).not.toContain("NativeNetworkDrive");
    expect(lifecycle).toContain("default-install");
    expect(lifecycle).toContain("custom-space-unicode-silent-D");
    expect(lifecycle).toContain(".fyagent");
    expect(lifecycle).toContain("com.fyagent.desktop");
    expect(lifecycle).toContain("uninstall.exe");
    expect(lifecycle).not.toMatch(/installer[^\n]*PE Machine/i);
  });

  it("preserves user state while removing bounded installer-owned runtime state", () => {
    expect(template).toContain(
      "!macro FyAgentCleanupLegacyMachineRuntime Label",
    );
    expect(template).toContain(
      '!insertmacro FyAgentValidateLegacyRuntimeName "$R1" ${Label}_legacy_entry $R5',
    );
    expect(template).toContain(
      '!insertmacro FyAgentDeleteRegularFileRelativeToHandle r3 $3 "$R1" ${Label}_legacy_file',
    );
    expect(template).toContain(
      "!insertmacro FyAgentMarkEmptyDirectoryForDeletion r3 ${Label}_legacy_runtime",
    );
    expect(template).not.toMatch(
      /Delete\s+"\$COMMONPROGRAMDATA\\FyAgent\\runtime\\business-\*\.(?:state|lock)"/u,
    );
    expect(template).not.toContain(
      'RMDir "$COMMONPROGRAMDATA\\FyAgent\\runtime"',
    );
    expect(template).toContain("~/.fyagent data");
    expect(template).not.toMatch(
      /RMDir\s+\/r[^\n]*(?:APPDATA|LOCALAPPDATA|\.fyagent)/i,
    );
    expect(lifecycle).toContain("default-uninstall-user-data-preservation");
    expect(lifecycle).toContain("custom-uninstall-user-data-preservation");
    expect(lifecycle).toContain("User data sentinel was deleted by uninstall");
  });

  it("keeps signing provider-neutral, fail-closed, and independent of launcher architecture", () => {
    expect(signing).toContain("FYAGENT_WINDOWS_SIGNER_ADAPTER");
    expect(releaseWorkflow).toContain(
      "secrets.FYAGENT_WINDOWS_SIGNER_ADAPTER_BASE64",
    );
    expect(releaseWorkflow).toContain(
      "secrets.FYAGENT_WINDOWS_SIGNER_CREDENTIAL",
    );
    expect(releaseWorkflow).not.toContain(
      "vars.FYAGENT_WINDOWS_SIGNER_ADAPTER",
    );
    expect(releaseWorkflow).toContain("[IO.FileMode]::CreateNew");
    expect(releaseWorkflow).toContain("[IO.FileShare]::None");
    expect(releaseWorkflow).toContain(
      "[Environment]::SetEnvironmentVariable($name, $null, 'Process')",
    );
    expect(releaseWorkflow).toContain("[Array]::Clear($providerConfig");
    expect(signing).toContain("FYAGENT_WINDOWS_SIGNING_MODE");
    expect(signing).toContain("FYAGENT_WINDOWS_SIGN_EXPECTED_PUBLISHER");
    expect(signing).toContain(
      "FYAGENT_WINDOWS_SIGN_EXPECTED_CERTIFICATE_SHA256",
    );
    expect(signing).toContain("Windows signer configuration is partial");
    expect(signing).toContain("SUPPORTED_LAUNCHER_PE_MACHINES");
    expect(signing).toContain("0x014c");
    expect(signing).toContain("assertAuthenticodeOnlyMutation");
    expect(signing).toContain('if (command === "asset")');
    expect(signing).toContain('if (command === "transform")');
    expect(signing).toContain('if (command === "verify-sealed")');
    expect(signing).toContain('if (command === "aggregate")');
    expect(signing).not.toContain("PE_MACHINE = Object.freeze({ x64");
    expect(signingEvidence).toContain("Get-AuthenticodeSignature");
    expect(signingEvidence).toContain("TimeStamperCertificate");
    expect(signingEvidence).toContain(
      "$PSModuleAutoLoadingPreference = 'None'",
    );
    expect(signingEvidence).toContain(
      "Microsoft.PowerShell.Security\\Get-AuthenticodeSignature",
    );
    expect(signingEvidence).not.toMatch(
      /^\s*\$signature\s*=\s*Get-AuthenticodeSignature/mu,
    );
  });

  it("removes the MSI/WiX helper, query, verifier, and fixture implementation", () => {
    for (const retired of [
      path.join(ROOT, "src-tauri", "installer-actions"),
      path.join(ROOT, "src-tauri", "wix"),
      path.join(ROOT, "scripts", "release", "WindowsInstallerQuery.psm1"),
      path.join(ROOT, "scripts", "release", "verify-windows-msi.ps1"),
      path.join(ROOT, "scripts", "release", "verify-windows-msi-structure.ps1"),
      path.join(ROOT, "scripts", "release", "verify-windows-unsigned.ps1"),
      path.join(ROOT, "tests", "windowsInstallerQuery.integration.ps1"),
      path.join(ROOT, "tests", "windowsInstallerQueryContract.test.ts"),
      path.join(ROOT, "tests", "fixtures", "windows-installer-query"),
    ]) {
      expect(fs.existsSync(retired), retired).toBe(false);
    }
    expect(cargoToml).not.toContain("installer-actions");
    expect(cargoToml).not.toContain("wix");
  });

  it("disables Windows autolaunch without widening cleanup ownership", () => {
    expect(autoLaunch).toContain(
      'const WINDOWS_AUTO_LAUNCH_VALUE: &str = "FyAgent";',
    );
    expect(autoLaunch).toContain("clear_windows_auto_launch_entry");
    expect(autoLaunch).toContain("enforce_platform_auto_launch_policy");
    expect(autoLaunch).toContain("open_shell_user_run_update()");
    expect(autoLaunch).not.toContain("HKEY_USERS");
    expect(autoLaunch).not.toContain("shell_user_registry_subkey");
    expect(autoLaunch).not.toContain(
      'WINDOWS_AUTO_LAUNCH_VALUE: &str = "CC Switch"',
    );
    const cleanupIndex = libRs.indexOf(
      "auto_launch::enforce_platform_auto_launch_policy()",
    );
    const builderIndex = libRs.indexOf(
      "let builder = tauri::Builder::default();",
    );
    const setupIndex = libRs.indexOf(".setup(|app| {");
    const webviewIndex = libRs.indexOf("create_main_webview(app.handle())?");
    expect(cleanupIndex).toBeGreaterThan(-1);
    expect(cleanupIndex).toBeGreaterThan(builderIndex);
    expect(cleanupIndex).toBeGreaterThan(setupIndex);
    expect(cleanupIndex).toBeGreaterThan(webviewIndex);
    expect(libRs).toMatch(
      /if let Err\(error\) = auto_launch::enforce_platform_auto_launch_policy\(\) \{\s+log::warn!\(/,
    );
  });
});
