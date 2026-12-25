import { execFileSync, execSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
// @ts-expect-error The task helper is dependency-free JavaScript used by runtime scripts.
import { isPosixTaskHost } from "../scripts/tasks/platform.mjs";
import {
  EXPECTED_REPOSITORY_ID,
  EXPECTED_TARGETS,
  buildBuildMetadata,
  type ReleaseIdentity,
} from "../scripts/release/release-contract.mjs";
import {
  WORKFLOW_ONLY_PATHS,
  assertAdmittedWindowsMetadata,
  assertProductJobsPreserved,
  assertPublishedAdmission,
  bindFormalSigningStatus,
  classifyWindowsByteSource,
  productJobFingerprint,
  productTreeHash,
  proveFormalOfflineAdmission,
  readFormalOfflineAdmissionManifest,
  resolveReleaseWorkflowText,
  type FormalOfflineAdmissionInput,
  type FormalOfflineAdmissionProof,
  stageMetadataForAggregate,
} from "../scripts/release/windows-formal-offline-admission.mjs";

const ROOT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const ARTIFACT_SOURCE = "4f5e0543bae400e0c4447c10c164cd7e285f01df";
const TAGGED_RELEASE = "b581222135e3db66e0e6e3fdba908662bc60dcda";
const RELEASE_SOURCE = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PRODUCT_JOB_FINGERPRINT =
  "2dfed0ae63ddb55d266866fb6c760df94cc6c8bd7af084c586e9988de8de0b36";
const BLOB = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

function sha256(bytes: Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function ensureCommitObject(sha: string) {
  try {
    execFileSync("git", ["cat-file", "-e", `${sha}^{commit}`], {
      cwd: ROOT,
      stdio: "ignore",
    });
    return;
  } catch {
    execFileSync(
      "git",
      [
        "-c",
        "protocol.version=2",
        "fetch",
        "--no-tags",
        "--depth=1",
        "origin",
        sha,
      ],
      {
        cwd: ROOT,
        env: { ...process.env, GIT_TERMINAL_PROMPT: "0" },
        stdio: "pipe",
      },
    );
  }
  execFileSync("git", ["cat-file", "-e", `${sha}^{commit}`], {
    cwd: ROOT,
    stdio: "ignore",
  });
}

function workflowYaml(releaseGate: boolean): string {
  const windowsIf = releaseGate
    ? "\n    if: needs.eligibility.outputs.windows_byte_source != 'offline-sealed'"
    : "";
  const formalIf = releaseGate
    ? "\"${{ !cancelled() && needs.eligibility.result == 'success' && needs['pin-release-build-inputs'].result == 'success' && needs.eligibility.outputs.release_mode == 'formal' && needs.eligibility.outputs.windows_byte_source != 'offline-sealed' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch') }}\""
    : "needs.eligibility.outputs.release_mode == 'formal' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch')";
  return `name: Release

jobs:
  build-windows:${windowsIf}
    runs-on: windows-2025
  prove-windows-preflight:
    runs-on: windows-2025
  sign-windows-formal:
    if: ${formalIf}
    runs-on: windows-2025
  seal-windows-formal:
    if: ${formalIf}
    runs-on: windows-2025
  build-macos:
    runs-on: macos-15
  tail:
    runs-on: ubuntu-24.04
`;
}

function tree(extra = ""): string {
  return `100644 blob ${BLOB}\tsrc/main.rs\n100644 blob ${"b".repeat(40)}\t.github/workflows/release.yml\n${extra}`;
}

function run(overrides: Record<string, unknown> = {}) {
  return {
    id: 42421033643,
    run_attempt: 1,
    head_sha: ARTIFACT_SOURCE,
    status: "completed",
    conclusion: "success",
    event: "workflow_dispatch",
    name: "Release",
    path: ".github/workflows/release.yml",
    repository: { id: Number(EXPECTED_REPOSITORY_ID) },
    ...overrides,
  };
}

function offlineRun(overrides: Record<string, unknown> = {}) {
  return run({
    id: 42424610543,
    name: "Windows offline sign return",
    path: ".github/workflows/windows-offline-sign-return.yml",
    ...overrides,
  });
}

function fixture() {
  const rawX64 = Buffer.from("raw-x64-installer");
  const rawArm64 = Buffer.from("raw-arm64-installer");
  const signedX64 = Buffer.from("signed-x64-installer");
  const signedArm64 = Buffer.from("signed-arm64-installer");
  const assets = [
    {
      architecture: "x64",
      name: "FyAgent-0.4.15-Windows-x64-setup.exe",
      rawSha256: sha256(rawX64),
      signedSha256: sha256(signedX64),
    },
    {
      architecture: "arm64",
      name: "FyAgent-0.4.15-Windows-arm64-setup.exe",
      rawSha256: sha256(rawArm64),
      signedSha256: sha256(signedArm64),
    },
  ];
  const listing = tree();
  const manifest = {
    schema: "fyagent-windows-formal-offline-admission/v1",
    version: "0.4.15",
    artifactSourceSha: ARTIFACT_SOURCE,
    productTreeHash: productTreeHash(listing),
    preflightRunId: "42421033643",
    preflightRunAttempt: "1",
    offlineRunId: "42424610543",
    offlineRunAttempt: "1",
    assets,
  };
  const policy = {
    schema: "fyagent-windows-offline-signing-policy/v1",
    publisher: "Hangzhou Fuyu Talent Service Co., Ltd.",
    certificateSha256: "c".repeat(64),
  };
  const binding = {
    schema: "fyagent-windows-offline-sealed-binding/v1",
    product: "FyAgent",
    sourceRunId: manifest.preflightRunId,
    sourceRunAttempt: manifest.preflightRunAttempt,
    sourceSha: ARTIFACT_SOURCE,
    version: "0.4.15",
    repositoryId: EXPECTED_REPOSITORY_ID,
    workflow: ".github/workflows/release.yml",
    publisher: policy.publisher,
    certificateSha256: policy.certificateSha256,
    assets,
  };
  const input = {
    manifest,
    policy,
    releaseSha: RELEASE_SOURCE,
    ancestor: true,
    artifactLsTree: listing,
    releaseLsTree: listing,
    diffStatus: "M\t.github/workflows/release.yml\n",
    artifactWorkflow: workflowYaml(false),
    releaseWorkflow: workflowYaml(true),
    preflightRun: run(),
    offlineRun: offlineRun(),
    binding,
    rawBytesByArchitecture: { x64: rawX64, arm64: rawArm64 },
    signedBytesByArchitecture: { x64: signedX64, arm64: signedArm64 },
  };
  return {
    input: input satisfies FormalOfflineAdmissionInput,
    rawX64,
    rawArm64,
    signedX64,
    signedArm64,
    policy,
  };
}

function prove(change: (input: FormalOfflineAdmissionInput) => void = () => {}) {
  const { input } = fixture();
  change(input);
  return proveFormalOfflineAdmission(input);
}

function formalReleaseIdentity(proof: FormalOfflineAdmissionProof): ReleaseIdentity {
  return {
    productVersion: proof.version,
    tag: `v${proof.version}`,
    sourceSha: proof.releaseSha,
    repository: "fy-agent/fyagent",
    repositoryId: EXPECTED_REPOSITORY_ID,
    workflowPath: ".github/workflows/release.yml",
    workflowRef:
      `fy-agent/fyagent/.github/workflows/release.yml@refs/tags/v${proof.version}`,
    workflowSha: proof.releaseSha,
    runId: "99",
    runAttempt: "1",
    event: "push",
    mode: "formal",
    ciWorkflowPath: ".github/workflows/ci.yml",
    ciRunId: null,
    ciRunAttempt: null,
  };
}

function writeAdmittedPlatformMetadata(
  directory: string,
  proof: FormalOfflineAdmissionProof,
  releaseIdentity: ReleaseIdentity,
) {
  for (const target of EXPECTED_TARGETS) {
    const identity =
      target.platform === "windows"
        ? {
            productVersion: proof.version,
            tag: `v${proof.version}`,
            sourceSha: proof.artifactSourceSha,
            repository: "fy-agent/fyagent",
            repositoryId: EXPECTED_REPOSITORY_ID,
            workflowPath: ".github/workflows/release.yml",
            workflowRef:
              "fy-agent/fyagent/.github/workflows/release.yml@refs/heads/main",
            workflowSha: proof.artifactSourceSha,
            runId: proof.preflightRunId,
            runAttempt: proof.preflightRunAttempt,
            event: "workflow_dispatch",
            mode: "preflight",
            ciWorkflowPath: ".github/workflows/ci.yml",
            ciRunId: null,
            ciRunAttempt: null,
          }
        : releaseIdentity;
    writeFileSync(
      path.join(directory, `${target.targetGroup}.json`),
      `${JSON.stringify({
        schema: "fyagent-platform-build/v3",
        targetGroup: target.targetGroup,
        platform: target.platform,
        architecture: target.architecture,
        runner: {
          requestedLabel: target.requestedRunnerLabel,
          context: {
            os: target.expectedRunnerOs,
            arch: target.expectedRunnerArch,
          },
        },
        toolchain: {
          node: "v24.19.0",
          pnpm: "10.12.3",
          rustc: "rustc 1.97.1 (fixture)",
        },
        nativeToolchain:
          target.platform === "windows"
            ? { visualStudio: "18.11.12328.437", msvc: "14.51.36231" }
            : null,
        identity,
      })}\n`,
    );
  }
}

describe("formal offline Windows admission", () => {
  it("checks the repository admission against the canonical release version", () => {
    const version = execFileSync(
      process.execPath,
      [path.join(ROOT, "scripts/version.mjs"), "get"],
      { cwd: ROOT, encoding: "utf8" },
    ).trim();
    const directory = path.join(ROOT, "docs/release");
    const file = "windows-formal-offline-admission.json";
    const manifest = readdirSync(directory).includes(file)
      ? readFormalOfflineAdmissionManifest(
          JSON.parse(readFileSync(path.join(directory, file), "utf8")),
        )
      : null;
    expect(classifyWindowsByteSource({ mode: "formal", version, manifest })).toBe(
      manifest ? "offline-sealed" : "rebuild",
    );
    expect(classifyWindowsByteSource({ mode: "preflight", version, manifest })).toBe(
      "rebuild",
    );
  });

  it("rejects quoted tree paths and preserves the product build jobs", () => {
    const quotedTree = execSync("git -c core.quotePath=true ls-tree -r HEAD", {
      cwd: ROOT,
      encoding: "utf8",
      maxBuffer: 8 * 1024 * 1024,
    });
    expect(() => productTreeHash(quotedTree)).toThrow(
      /git ls-tree path must be unquoted/,
    );
    expect(productJobFingerprint(resolveReleaseWorkflowText(
      path.join(ROOT, ".github/workflows/release.yml"),
    ))).toBe(PRODUCT_JOB_FINGERPRINT);
  });

  it("rebuilds Windows when the admission manifest is absent", () => {
    expect(classifyWindowsByteSource({
      mode: "formal",
      version: "0.4.16",
      manifest: null,
    })).toBe("rebuild");
    expect(classifyWindowsByteSource({
      mode: "preflight",
      version: "0.4.16",
      manifest: null,
    })).toBe("rebuild");
  });

  it("uses a matching seal only in formal mode and rejects a stale manifest", () => {
    const { manifest } = fixture().input;
    const version = manifest.version;
    expect(classifyWindowsByteSource({ mode: "formal", version, manifest })).toBe(
      "offline-sealed",
    );
    expect(classifyWindowsByteSource({ mode: "preflight", version, manifest })).toBe(
      "rebuild",
    );
    expect(() =>
      classifyWindowsByteSource({ mode: "formal", version: "0.4.16", manifest }),
    ).toThrow(/version does not match/);
  });

  it("keeps the delta from the sealed source inside the workflow allowlist", () => {
    ensureCommitObject(ARTIFACT_SOURCE);
    ensureCommitObject(TAGGED_RELEASE);
    const changed = execSync(
      `git diff --name-only ${ARTIFACT_SOURCE} ${TAGGED_RELEASE}`,
      {
        cwd: ROOT,
        encoding: "utf8",
      },
    )
      .split("\n")
      .filter(Boolean);
    for (const candidate of changed) {
      expect(WORKFLOW_ONLY_PATHS, candidate).toContain(candidate);
    }
    expect(WORKFLOW_ONLY_PATHS).not.toContain("src-tauri/Cargo.toml");
    expect(WORKFLOW_ONLY_PATHS).not.toContain("scripts/release/windows-signing.mjs");
    expect(WORKFLOW_ONLY_PATHS).not.toContain(
      "scripts/release/dev-release-eligibility.mjs",
    );
    expect(WORKFLOW_ONLY_PATHS).not.toContain(
      "scripts/release/release-contract.mjs",
    );
  }, 60_000);

  it("resolves post-split workflows from a temp directory outside the repo and fails closed on unsafe refs", () => {
    const tempRoot = mkdtempSync(path.join(tmpdir(), "fyagent-wf-resolve-"));
    try {
      const wfDir = path.join(tempRoot, ".github", "workflows");
      mkdirSync(wfDir, { recursive: true });
      const entry = path.join(wfDir, "release.yml");
      const reusable = path.join(wfDir, "_reusable-build.yml");
      writeFileSync(
        entry,
        `name: Release\n\njobs:\n  build:\n    uses: ./.github/workflows/_reusable-build.yml\n  pin:\n    runs-on: ubuntu-24.04\n`,
      );
      writeFileSync(
        reusable,
        `name: Reusable\n\njobs:\n  build-windows:\n    runs-on: windows-2025\n  build-macos:\n    runs-on: macos-15\n`,
      );
      const resolved = resolveReleaseWorkflowText(entry);
      expect(resolved).toContain("  build-windows:\n");
      expect(resolved).toContain("  build-macos:\n");
      expect(resolved).toContain("  pin:\n");

      // Non-_reusable local uses: must fail closed.
      writeFileSync(
        entry,
        `name: Release\n\njobs:\n  bad:\n    uses: ./.github/workflows/other.yml\n`,
      );
      expect(() => resolveReleaseWorkflowText(entry)).toThrow(
        /Invalid reusable workflow reference/,
      );

      // Duplicate non-product job ID across entry and reusable must fail closed.
      writeFileSync(
        entry,
        `name: Release\n\njobs:\n  build:\n    uses: ./.github/workflows/_reusable-build.yml\n  helper:\n    runs-on: ubuntu-24.04\n`,
      );
      writeFileSync(
        reusable,
        `name: Reusable\n\njobs:\n  helper:\n    runs-on: ubuntu-24.04\n`,
      );
      expect(() => resolveReleaseWorkflowText(entry)).toThrow(
        /more than one helper job/,
      );

      // Symlinked reusable workflow must fail closed.
      if (isPosixTaskHost(process.platform)) {
        const outside = path.join(tempRoot, "outside.yml");
        writeFileSync(outside, `name: Outside\n\njobs:\n  evil:\n    runs-on: ubuntu-24.04\n`);
        rmSync(reusable);
        symlinkSync(outside, reusable);
        expect(() => resolveReleaseWorkflowText(entry)).toThrow(
          /regular file|symlinks/,
        );
      }
    } finally {
      rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("normalizes post-split inputs.* admission gates and rejects non-gate edits or duplicate gates", () => {
    const postSplit = (opts: {
      gated: boolean;
      extraRunnerEdit?: boolean;
      duplicateGate?: boolean;
    }) => {
      const windowsIf = opts.gated
        ? "\n    if: inputs.windows_byte_source != 'offline-sealed'" +
          (opts.duplicateGate
            ? "\n    if: inputs.windows_byte_source != 'offline-sealed'"
            : "")
        : "";
      const signIf = opts.gated
        ? "\"${{ !cancelled() && inputs.eligibility_result == 'success' && inputs.pin_result == 'success' && inputs.release_mode == 'formal' && inputs.windows_byte_source != 'offline-sealed' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch') }}\""
        : "inputs.release_mode == 'formal' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch')";
      const sealIf = opts.gated
        ? "\"${{ !cancelled() && inputs.eligibility_result == 'success' && inputs.pin_result == 'success' && inputs.sign_windows_result == 'success' && inputs.release_mode == 'formal' && inputs.windows_byte_source != 'offline-sealed' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch') }}\""
        : "inputs.release_mode == 'formal' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch')";
      const sealDuplicate = opts.duplicateGate ? `\n    if: ${sealIf}` : "";
      const macRunner = opts.extraRunnerEdit ? "macos-14" : "macos-15";
      return `name: Release

jobs:
  build-windows:${windowsIf}
    runs-on: windows-2025
  prove-windows-preflight:
    runs-on: windows-2025
  sign-windows-formal:
    if: ${signIf}
    runs-on: windows-2025
  seal-windows-formal:
    if: ${sealIf}${sealDuplicate}
    runs-on: windows-2025
  build-macos:
    runs-on: ${macRunner}
`;
    };

    assertProductJobsPreserved(
      postSplit({ gated: false }),
      postSplit({ gated: true }),
    );
    expect(() =>
      assertProductJobsPreserved(
        postSplit({ gated: false }),
        postSplit({ gated: true, extraRunnerEdit: true }),
      ),
    ).toThrow(/Product build job build-macos changed/);
    expect(() =>
      assertProductJobsPreserved(
        postSplit({ gated: false }),
        postSplit({ gated: true, duplicateGate: true }),
      ),
    ).toThrow(/admission gate is duplicated/);
  });

  it("admits matching sealed bytes and preserves product build jobs", () => {
    const proof = prove();
    expect(proof.releaseSha).toBe(RELEASE_SOURCE);
    expect(proof.artifactSourceSha).toBe(ARTIFACT_SOURCE);
    expect(proof.publisher).toBe("Hangzhou Fuyu Talent Service Co., Ltd.");
    expect(proof.diffPaths).toEqual([".github/workflows/release.yml"]);
    assertProductJobsPreserved(workflowYaml(false), workflowYaml(true));
  });

  it.each<[string, (input: FormalOfflineAdmissionInput) => void, RegExp]>([
    ["missing raw bytes", (input) => {
      input.rawBytesByArchitecture.x64 = Buffer.alloc(0);
    }, /x64 raw installer must be non-empty bytes/],
    ["tampered signed bytes", (input) => {
      input.signedBytesByArchitecture.arm64 = Buffer.from("tampered");
    }, /arm64 signed installer SHA-256 does not match/],
    ["wrong preflight run", (input) => {
      input.preflightRun = run({ id: 42421033644 });
    }, /Preflight run does not match/],
    ["wrong preflight attempt", (input) => {
      input.preflightRun = run({ run_attempt: 2 });
    }, /Preflight run does not match/],
    ["wrong artifact source", (input) => {
      input.preflightRun = run({ head_sha: "c".repeat(40) });
    }, /Preflight run does not match/],
    ["failed preflight", (input) => {
      input.preflightRun = run({ conclusion: "failure" });
    }, /Preflight run must be a completed successful run/],
    ["wrong workflow", (input) => {
      input.preflightRun = run({ name: "CI", path: ".github/workflows/ci.yml" });
    }, /Preflight run does not match/],
    ["wrong repository", (input) => {
      input.offlineRun = offlineRun({ repository: { id: 1 } });
    }, /Offline seal run belongs to a different repository/],
    ["wrong offline attempt", (input) => {
      input.offlineRun = offlineRun({ run_attempt: 3 });
    }, /Offline seal run does not match/],
    ["unrelated source", (input) => {
      input.ancestor = false;
    }, /not an ancestor/],
    ["application byte drift", (input) => {
      input.releaseLsTree = tree(`100644 blob ${"d".repeat(40)}\tsrc/other.rs\n`);
    }, /Application bytes differ/],
    ["cross-source path", (input) => {
      input.diffStatus = "M\tsrc/main.rs\n";
    }, /non-workflow path: src\/main.rs/],
    ["missing sealed binding", (input) => {
      input.binding = { schema: "other" };
    }, /sealed binding keys must be exactly/],
  ])("rejects %s", (_label, change, error) => {
    expect(() => prove(change)).toThrow(error);
  });

  it("rejects an unsigned candidate and a product-job edit", () => {
    expect(() =>
      readFormalOfflineAdmissionManifest({
        ...fixture().input.manifest,
        assets: fixture().input.manifest.assets.map((asset) => ({
          ...asset,
          signedSha256: asset.rawSha256,
        })),
      }),
    ).toThrow(/unsigned output cannot enter a formal release/);
    const edited = workflowYaml(true).replace(
      "    runs-on: macos-15\n",
      "    runs-on: macos-15\n    steps:\n      - run: echo changed\n",
    );
    expect(() => assertProductJobsPreserved(workflowYaml(false), edited)).toThrow(
      /Product build job build-macos changed/,
    );
  });

  it("rejects unsigned status and mismatched published bytes", () => {
    const proof = prove();
    const signed = {
      schema: "fyagent-windows-signing-status/v1",
      product: "FyAgent",
      version: proof.version,
      sourceSha: proof.artifactSourceSha,
      mode: "unsigned",
      assets: proof.assets.map((asset) => ({
        ...asset,
        sha256: asset.signedSha256,
        sourceSha: proof.artifactSourceSha,
        signature: { status: "NotSigned", publisher: null },
      })),
    };
    expect(() => bindFormalSigningStatus(signed, proof)).toThrow(
      /Unsigned Windows signing status cannot enter/,
    );
    const valid = bindFormalSigningStatus(
      {
        ...signed,
        mode: "signed",
        assets: signed.assets.map((asset) => ({
          ...asset,
          signature: {
            status: "Valid",
            publisher: proof.publisher,
            signerCertificate: { sha256: proof.certificateSha256 },
          },
        })),
      },
      proof,
    );
    expect(valid.sourceSha).toBe(RELEASE_SOURCE);
    expect(valid.assets[0]?.sourceSha).toBe(ARTIFACT_SOURCE);
    const signedBytesByArchitecture = fixture().input.signedBytesByArchitecture;
    expect(() =>
      assertPublishedAdmission({
        proof,
        signingStatus: valid,
        buildMetadata: { offlineAdmission: proof },
        signedBytesByArchitecture: {
          ...signedBytesByArchitecture,
          x64: Buffer.from("swapped"),
        },
      }),
    ).toThrow(/x64 published installer SHA-256 does not match/);
    expect(
      assertPublishedAdmission({
        proof,
        signingStatus: valid,
        buildMetadata: { offlineAdmission: proof },
        signedBytesByArchitecture,
      }),
    ).toBe(true);
  });

  it("keeps preflight Windows metadata bound to the artifact run", () => {
    const proof = prove();
    const releaseIdentity = formalReleaseIdentity(proof);
    const directory = mkdtempSync(path.join(tmpdir(), "fyagent-admission-"));
    const staged = path.join(
      tmpdir(),
      `fyagent-admission-staged-${process.pid}-${Date.now()}`,
    );
    try {
      writeAdmittedPlatformMetadata(directory, proof, releaseIdentity);
      assertAdmittedWindowsMetadata(directory, proof);
      stageMetadataForAggregate({
        sourceDirectory: directory,
        destinationDirectory: staged,
        proof,
        releaseIdentity,
      });
      const metadata = buildBuildMetadata({
        metadataDirectory: staged,
        identity: releaseIdentity,
        generatedAt: "2026-11-11T08:57:00.000Z",
      });
      expect(metadata.sourceSha).toBe(proof.releaseSha);
      expect(metadata.targets).toHaveLength(3);
      const wrong = path.join(directory, "windows-x64.json");
      const parsed = JSON.parse(readFileSync(wrong, "utf8"));
      parsed.identity.runId = "1";
      writeFileSync(wrong, `${JSON.stringify(parsed)}\n`);
      expect(() => assertAdmittedWindowsMetadata(directory, proof)).toThrow(
        /windows-x64 metadata does not belong to the admitted preflight run/,
      );
    } finally {
      rmSync(directory, { recursive: true, force: true });
      rmSync(staged, { recursive: true, force: true });
    }
  });

  it("stages admitted metadata into the empty directory mkdtemp creates", () => {
    const proof = prove();
    const releaseIdentity = formalReleaseIdentity(proof);
    const root = mkdtempSync(path.join(tmpdir(), "fyagent-admitted-aggregate-"));
    const directory = path.join(root, "platform-metadata");
    const proofPath = path.join(root, "admission-proof.json");
    const output = path.join(root, "build-metadata.json");
    const staged = mkdtempSync(path.join(tmpdir(), "fyagent-admitted-metadata-"));
    try {
      mkdirSync(directory);
      writeAdmittedPlatformMetadata(directory, proof, releaseIdentity);
      writeFileSync(proofPath, `${JSON.stringify(proof)}\n`);
      stageMetadataForAggregate({
        sourceDirectory: directory,
        destinationDirectory: staged,
        proof,
        releaseIdentity,
      });
      expect(readdirSync(staged).sort()).toEqual([
        "macos-universal.json",
        "windows-arm64.json",
        "windows-x64.json",
      ]);
      const stagedWindows = JSON.parse(
        readFileSync(path.join(staged, "windows-x64.json"), "utf8"),
      );
      expect(stagedWindows.identity).toEqual(releaseIdentity);
      const sourceWindows = JSON.parse(
        readFileSync(path.join(directory, "windows-x64.json"), "utf8"),
      );
      expect(sourceWindows.identity.sourceSha).toBe(proof.artifactSourceSha);
      expect(sourceWindows.identity.mode).toBe("preflight");
      const metadata = buildBuildMetadata({
        metadataDirectory: staged,
        identity: releaseIdentity,
        generatedAt: "2026-11-11T08:57:00.000Z",
      });
      expect(metadata.sourceSha).toBe(proof.releaseSha);
      execFileSync(
        process.execPath,
        [
          path.join(ROOT, "scripts/release/generate-build-metadata.mjs"),
          directory,
          releaseIdentity.productVersion,
          releaseIdentity.tag,
          releaseIdentity.sourceSha,
          releaseIdentity.repository,
          releaseIdentity.repositoryId,
          releaseIdentity.runId,
          releaseIdentity.runAttempt,
          releaseIdentity.event,
          releaseIdentity.mode,
          releaseIdentity.workflowRef,
          releaseIdentity.workflowSha,
          "",
          "",
          "2026-11-11T08:57:00.000Z",
          output,
        ],
        {
          env: {
            ...process.env,
            FYAGENT_WINDOWS_OFFLINE_PROOF: proofPath,
          },
          encoding: "utf8",
        },
      );
      const aggregate = JSON.parse(readFileSync(output, "utf8"));
      expect(aggregate.schema).toBe("fyagent-build-metadata/v2");
      expect(aggregate.sourceSha).toBe(proof.releaseSha);
      expect(aggregate.offlineAdmission).toEqual(proof);
      expect(aggregate.targets).toHaveLength(3);
    } finally {
      rmSync(root, { recursive: true, force: true });
      rmSync(staged, { recursive: true, force: true });
    }
  });

  it("keeps assert-publish fail-closed on the original proof and installer hashes for a repair SHA split", () => {
    const proof = prove();
    const releaseIdentity: ReleaseIdentity = {
      ...formalReleaseIdentity(proof),
      event: "workflow_dispatch",
      workflowRef:
        "fy-agent/fyagent/.github/workflows/release.yml@refs/heads/main",
      workflowSha: "e".repeat(40),
    };
    const root = mkdtempSync(path.join(tmpdir(), "fyagent-repair-aggregate-"));
    const directory = path.join(root, "platform-metadata");
    const proofPath = path.join(root, "admission-proof.json");
    const output = path.join(root, "build-metadata.json");
    const staged = mkdtempSync(path.join(tmpdir(), "fyagent-repair-staged-"));
    const signedBytesByArchitecture = fixture().input.signedBytesByArchitecture;
    try {
      mkdirSync(directory);
      writeAdmittedPlatformMetadata(directory, proof, releaseIdentity);
      writeFileSync(proofPath, `${JSON.stringify(proof)}\n`);
      expect(() =>
        buildBuildMetadata({
          metadataDirectory: directory,
          identity: releaseIdentity,
          generatedAt: "2026-11-11T08:57:00.000Z",
        }),
      ).toThrow(/Formal trusted workflow SHA must equal the release source/);
      stageMetadataForAggregate({
        sourceDirectory: directory,
        destinationDirectory: staged,
        proof,
        releaseIdentity,
      });
      const metadata = buildBuildMetadata({
        metadataDirectory: staged,
        identity: releaseIdentity,
        generatedAt: "2026-11-11T08:57:00.000Z",
        repair: true,
      });
      expect(metadata.sourceSha).toBe(proof.releaseSha);
      expect(metadata.workflow.sha).toBe(releaseIdentity.workflowSha);
      expect(metadata.workflow.ref).toBe(releaseIdentity.workflowRef);
      expect(metadata.workflow.mode).toBe("formal");
      expect(() =>
        execFileSync(
          process.execPath,
          [
            path.join(ROOT, "scripts/release/generate-build-metadata.mjs"),
            directory,
            releaseIdentity.productVersion,
            releaseIdentity.tag,
            releaseIdentity.sourceSha,
            releaseIdentity.repository,
            releaseIdentity.repositoryId,
            releaseIdentity.runId,
            releaseIdentity.runAttempt,
            releaseIdentity.event,
            releaseIdentity.mode,
            releaseIdentity.workflowRef,
            releaseIdentity.workflowSha,
            "",
            "",
            "2026-11-11T08:57:00.000Z",
            output,
          ],
          {
            env: { ...process.env, FYAGENT_WINDOWS_OFFLINE_PROOF: proofPath },
            encoding: "utf8",
            stdio: ["ignore", "pipe", "pipe"],
          },
        ),
      ).toThrow();
      execFileSync(
        process.execPath,
        [
          path.join(ROOT, "scripts/release/generate-build-metadata.mjs"),
          directory,
          releaseIdentity.productVersion,
          releaseIdentity.tag,
          releaseIdentity.sourceSha,
          releaseIdentity.repository,
          releaseIdentity.repositoryId,
          releaseIdentity.runId,
          releaseIdentity.runAttempt,
          releaseIdentity.event,
          releaseIdentity.mode,
          releaseIdentity.workflowRef,
          releaseIdentity.workflowSha,
          "",
          "",
          "2026-11-11T08:57:00.000Z",
          output,
        ],
        {
          env: {
            ...process.env,
            FYAGENT_WINDOWS_OFFLINE_PROOF: proofPath,
            FYAGENT_FORMAL_REPAIR: "true",
          },
          encoding: "utf8",
        },
      );
      const aggregate = JSON.parse(readFileSync(output, "utf8"));
      expect(aggregate.sourceSha).toBe(proof.releaseSha);
      expect(aggregate.workflow.sha).toBe(releaseIdentity.workflowSha);
      expect(aggregate.workflow.ref).toContain("@refs/heads/main");
      expect(aggregate.workflow.ref).not.toContain("refs/tags/");
      expect(aggregate.offlineAdmission).toEqual(proof);
      expect(aggregate.offlineAdmission.releaseSha).not.toBe(
        aggregate.workflow.sha,
      );
      const signed = {
        schema: "fyagent-windows-signing-status/v1",
        product: "FyAgent",
        version: proof.version,
        sourceSha: proof.artifactSourceSha,
        mode: "unsigned",
        assets: proof.assets.map((asset) => ({
          ...asset,
          sha256: asset.signedSha256,
          sourceSha: proof.artifactSourceSha,
          signature: { status: "NotSigned", publisher: null },
        })),
      };
      const valid = bindFormalSigningStatus(
        {
          ...signed,
          mode: "signed",
          assets: signed.assets.map((asset) => ({
            ...asset,
            signature: {
              status: "Valid",
              publisher: proof.publisher,
              signerCertificate: { sha256: proof.certificateSha256 },
            },
          })),
        },
        proof,
      );
      expect(
        assertPublishedAdmission({
          proof,
          signingStatus: valid,
          buildMetadata: aggregate,
          signedBytesByArchitecture,
        }),
      ).toBe(true);
      expect(() =>
        assertPublishedAdmission({
          proof,
          signingStatus: valid,
          buildMetadata: aggregate,
          signedBytesByArchitecture: {
            ...signedBytesByArchitecture,
            x64: Buffer.from("swapped-repair-bytes"),
          },
        }),
      ).toThrow(/x64 published installer SHA-256 does not match/);
      expect(() =>
        assertPublishedAdmission({
          proof,
          signingStatus: valid,
          buildMetadata: {
            ...aggregate,
            offlineAdmission: {
              ...proof,
              releaseSha: releaseIdentity.workflowSha,
            },
          },
          signedBytesByArchitecture,
        }),
      ).toThrow(/does not match the recomputed admission proof/);
    } finally {
      rmSync(root, { recursive: true, force: true });
      rmSync(staged, { recursive: true, force: true });
    }
  });

  it("refuses a non-empty staging directory without changing its files", () => {
    const proof = prove();
    const releaseIdentity = formalReleaseIdentity(proof);
    const directory = mkdtempSync(path.join(tmpdir(), "fyagent-admission-"));
    const staged = mkdtempSync(path.join(tmpdir(), "fyagent-admitted-metadata-"));
    const occupied = path.join(staged, "windows-x64.json");
    const occupiedBytes = Buffer.from('{"keep":true}\n');
    try {
      writeAdmittedPlatformMetadata(directory, proof, releaseIdentity);
      writeFileSync(occupied, occupiedBytes);
      writeFileSync(path.join(staged, "extra.txt"), "extra");
      expect(() =>
        stageMetadataForAggregate({
          sourceDirectory: directory,
          destinationDirectory: staged,
          proof,
          releaseIdentity,
        }),
      ).toThrow(/Staged metadata directory already exists/);
      expect(readFileSync(occupied)).toEqual(occupiedBytes);
      expect(readFileSync(path.join(staged, "extra.txt"), "utf8")).toBe("extra");
      expect(readdirSync(staged).sort()).toEqual(["extra.txt", "windows-x64.json"]);
      const sourceWindows = JSON.parse(
        readFileSync(path.join(directory, "windows-x64.json"), "utf8"),
      );
      expect(sourceWindows.identity.mode).toBe("preflight");
      expect(sourceWindows.identity.sourceSha).toBe(proof.artifactSourceSha);
    } finally {
      rmSync(directory, { recursive: true, force: true });
      rmSync(staged, { recursive: true, force: true });
    }
  });

  it("refuses a staging path that is already a file", () => {
    const proof = prove();
    const releaseIdentity = formalReleaseIdentity(proof);
    const directory = mkdtempSync(path.join(tmpdir(), "fyagent-admission-"));
    const root = mkdtempSync(path.join(tmpdir(), "fyagent-admitted-metadata-"));
    const staged = path.join(root, "occupied");
    const occupiedBytes = Buffer.from("not-a-directory");
    try {
      writeAdmittedPlatformMetadata(directory, proof, releaseIdentity);
      writeFileSync(staged, occupiedBytes);
      expect(() =>
        stageMetadataForAggregate({
          sourceDirectory: directory,
          destinationDirectory: staged,
          proof,
          releaseIdentity,
        }),
      ).toThrow(/Staged metadata directory already exists/);
      expect(readFileSync(staged)).toEqual(occupiedBytes);
    } finally {
      rmSync(directory, { recursive: true, force: true });
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("classifies a missing manifest as rebuild and rejects an unknown command", () => {
    const script = path.join(
      ROOT,
      "scripts/release/windows-formal-offline-admission.mjs",
    );
    const result = execFileSync(
      process.execPath,
      [script, "classify", "--manifest-absent", "yes", "--version", "0.4.15", "--mode", "formal", "--github-output", path.join(tmpdir(), "fyagent-admission-output.txt")],
      { encoding: "utf8" },
    );
    expect(result).toBe("");
    expect(() =>
      execFileSync(process.execPath, [script, "not-a-command"], {
        encoding: "utf8",
        stdio: "pipe",
      }),
    ).toThrow(/Usage: windows-formal-offline-admission.mjs/);
  });
});
