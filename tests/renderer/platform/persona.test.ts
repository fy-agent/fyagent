import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  PERSONA_APPS,
  PERSONA_ERROR_CODES,
  PERSONA_NATIVE_ONLY_MESSAGE,
  PersonaPortError,
  computePersonaLineDiff,
  extractPersonaErrorCode,
  personaErrorMessage,
  type PersonaDoc,
  type PersonaFileResult,
  type PersonaPort,
  type PersonaReport,
  type PersonaState,
} from "@/shared/features/persona";
import { createBrowserPersonaPort } from "@/shared/platform/browser/feature-ports/persona";
import {
  createBrowserFeaturePorts,
  NATIVE_ONLY_ERROR,
} from "@/shared/platform/browser/features";
import { createPersonaPort } from "@/shared/platform/tauri/feature-ports/persona";
import { createTauriFeaturePorts } from "@/shared/platform/tauri/features";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const REV_1 = "11111111-1111-4111-8111-111111111111";
const REV_2 = "22222222-2222-4222-8222-222222222222";
const DOC_1 = "33333333-3333-4333-8333-333333333333";
const DOC_2 = "44444444-4444-4444-8444-444444444444";
const TOKEN_1 = "55555555-5555-4555-8555-555555555555";
const RECEIPT_1 = "66666666-6666-4666-8666-666666666666";
const RECEIPT_2 = "77777777-7777-4777-8777-777777777777";

function makeDoc(overrides: Partial<PersonaDoc> = {}): PersonaDoc {
  return {
    id: DOC_1,
    title: "中文简洁风格",
    body: "先给结论，再给步骤。",
    source: "manual",
    version: 1,
    targets: ["codex", "opencode"],
    ...overrides,
  };
}

function makeState(overrides: Partial<PersonaState> = {}): PersonaState {
  return {
    scope: "personal",
    revision: REV_1,
    documents: [makeDoc()],
    ...overrides,
  };
}

function makeFileResult(
  overrides: Partial<PersonaFileResult> = {},
): PersonaFileResult {
  return {
    targets: ["codex"],
    instance: "codex:default",
    path: "~/.codex/AGENTS.md",
    status: "ready",
    before: "旧规则",
    after: "先给结论，再给步骤。",
    documentIds: [DOC_1],
    missing: [],
    installPrompt: null,
    ...overrides,
  };
}

function makeReport(overrides: Partial<PersonaReport> = {}): PersonaReport {
  return {
    scope: "personal",
    revision: REV_1,
    token: TOKEN_1,
    receipt: null,
    files: [makeFileResult()],
    ...overrides,
  };
}

describe("persona domain diff helper and error mapping", () => {
  it("computes exact line diffs for empty, identical, modified and CRLF texts", () => {
    expect(computePersonaLineDiff("", "")).toEqual([]);
    expect(computePersonaLineDiff("", "a\nb")).toEqual([
      { kind: "added", text: "a" },
      { kind: "added", text: "b" },
    ]);
    expect(computePersonaLineDiff("a\nb", "")).toEqual([
      { kind: "removed", text: "a" },
      { kind: "removed", text: "b" },
    ]);
    expect(computePersonaLineDiff("a\r\nb", "a\nb")).toEqual([
      { kind: "context", text: "a" },
      { kind: "context", text: "b" },
    ]);
    expect(computePersonaLineDiff("a\nold\nc", "a\nnew1\nnew2\nc")).toEqual([
      { kind: "context", text: "a" },
      { kind: "removed", text: "old" },
      { kind: "added", text: "new1" },
      { kind: "added", text: "new2" },
      { kind: "context", text: "c" },
    ]);
  });

  it("maps allowlisted codes and known AppError prefixes statically without leaking raw details", () => {
    for (const code of PERSONA_ERROR_CODES) {
      expect(extractPersonaErrorCode(code)).toBe(code);
      expect(extractPersonaErrorCode(new PersonaPortError(code))).toBe(code);
      expect(personaErrorMessage(code)).not.toContain("/Users/");
      expect(personaErrorMessage(code).length).toBeGreaterThan(0);
    }
    expect(extractPersonaErrorCode("无效输入: stale")).toBe("stale");
    expect(extractPersonaErrorCode("并发冲突: /Users/alice/AGENTS.md")).toBe(
      "conflict",
    );
    expect(extractPersonaErrorCode("锁获取失败: mutex poisoned")).toBe("busy");
    expect(extractPersonaErrorCode("数据库错误: sqlite busy")).toBe("storage");
    expect(extractPersonaErrorCode("ENOENT /Users/alice/secret")).toBeNull();
    expect(personaErrorMessage(new Error("ENOENT /Users/alice/secret"))).toBe(
      "操作未能完成，请稍后重试。",
    );
  });
});

describe("createPersonaPort Tauri contract", () => {
  let port: PersonaPort;

  beforeEach(() => {
    invoke.mockReset();
    port = createPersonaPort();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("wires persona through createTauriFeaturePorts with exact command names and { request } envelope", async () => {
    const featurePorts = createTauriFeaturePorts();
    const state = makeState();
    invoke.mockResolvedValueOnce(state);

    const readResult = await featurePorts.persona.read({ scope: "personal" });
    expect(readResult).toEqual(state);
    expect(invoke).toHaveBeenLastCalledWith("persona_read", {
      request: { scope: "personal" },
    });

    const saveReq = {
      scope: "project" as const,
      revision: REV_1,
      documents: [
        makeDoc({
          id: DOC_2,
          source: "prompt:prompt-1",
          version: 0,
          targets: ["codex", "opencode", "omp"],
        }),
      ],
    };
    const savedState = makeState({
      scope: "project",
      revision: REV_2,
      documents: [{ ...saveReq.documents[0], version: 1 }],
    });
    invoke.mockResolvedValueOnce(savedState);
    expect(await featurePorts.persona.save(saveReq)).toEqual(savedState);
    expect(invoke).toHaveBeenLastCalledWith("persona_save", {
      request: saveReq,
    });

    const previewReq = {
      scope: "project" as const,
      revision: REV_2,
      targets: [...PERSONA_APPS],
    };
    const previewReport = makeReport({
      scope: "project",
      revision: REV_2,
      files: [
        makeFileResult({
          targets: ["codex", "opencode", "omp"],
          path: "/repo/AGENTS.md",
        }),
      ],
    });
    invoke.mockResolvedValueOnce(previewReport);
    expect(await featurePorts.persona.preview(previewReq)).toEqual(
      previewReport,
    );
    expect(invoke).toHaveBeenLastCalledWith("persona_preview", {
      request: previewReq,
    });

    const applyReport = makeReport({
      scope: "project",
      revision: REV_2,
      token: null,
      receipt: RECEIPT_1,
      files: [makeFileResult({ status: "written" })],
    });
    invoke.mockResolvedValueOnce(applyReport);
    expect(await featurePorts.persona.apply({ token: TOKEN_1 })).toEqual(
      applyReport,
    );
    expect(invoke).toHaveBeenLastCalledWith("persona_apply", {
      request: { token: TOKEN_1 },
    });

    const undoReport = makeReport({
      scope: "project",
      revision: REV_2,
      token: null,
      receipt: RECEIPT_1,
      files: [makeFileResult({ status: "undone" })],
    });
    invoke.mockResolvedValueOnce(undoReport);
    expect(
      await featurePorts.persona.undo({
        scope: "project",
        receipt: RECEIPT_1,
      }),
    ).toEqual(undoReport);
    expect(invoke).toHaveBeenLastCalledWith("persona_undo", {
      request: { scope: "project", receipt: RECEIPT_1 },
    });
  });

  describe("request validation (rejects before IPC)", () => {
    it.each<[string, () => Promise<unknown>]>([
      ["read invalid scope", () => port.read({ scope: "global" as never })],
      [
        "read extra key",
        () => port.read({ scope: "personal", path: "/tmp" } as never),
      ],
      [
        "save non-uuid revision",
        () =>
          port.save({
            scope: "personal",
            revision: "not-a-uuid",
            documents: [],
          }),
      ],
      [
        "save duplicate document ids",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ id: DOC_1 }), makeDoc({ id: DOC_1 })],
          }),
      ],
      [
        "save negative doc version",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ version: -1 })],
          }),
      ],
      [
        "save blank title",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ title: "   " })],
          }),
      ],
      [
        "save control char in title",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ title: "line1\nline2" })],
          }),
      ],
      [
        "save blank body",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ body: " \n " })],
          }),
      ],
      [
        "save empty source",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ source: "" })],
          }),
      ],
      [
        "save unknown target app",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ targets: ["claude" as never] })],
          }),
      ],
      [
        "save duplicate target app",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ targets: ["codex", "codex"] })],
          }),
      ],
      [
        "preview empty targets",
        () =>
          port.preview({
            scope: "personal",
            revision: REV_1,
            targets: [],
          }),
      ],
      [
        "preview duplicate targets",
        () =>
          port.preview({
            scope: "personal",
            revision: REV_1,
            targets: ["omp", "omp"],
          }),
      ],
      [
        "preview extra path field",
        () =>
          port.preview({
            scope: "project",
            revision: REV_1,
            targets: ["codex"],
            projectDir: "/Users/alice/repo",
          } as never),
      ],
      ["apply invalid token", () => port.apply({ token: "bad-token" })],
      [
        "apply extra field",
        () => port.apply({ token: TOKEN_1, force: true } as never),
      ],
      [
        "undo invalid receipt",
        () => port.undo({ scope: "personal", receipt: "not-uuid" }),
      ],
    ])(
      "rejects %s with unsafe_input without calling invoke",
      async (_name, run) => {
        await expect(run()).rejects.toMatchObject({
          name: "PersonaPortError",
          code: "unsafe_input",
        });
        expect(invoke).not.toHaveBeenCalled();
      },
    );

    it("accepts save with empty targets and new doc version 0", async () => {
      const request = {
        scope: "personal" as const,
        revision: REV_1,
        documents: [
          makeDoc({
            id: DOC_2,
            version: 0,
            source: "manual",
            targets: [],
          }),
        ],
      };
      const expectedState = makeState({
        revision: REV_2,
        documents: [{ ...request.documents[0], version: 1 }],
      });
      invoke.mockResolvedValueOnce(expectedState);
      expect(await port.save(request)).toEqual(expectedState);
    });
  });

  describe("strict response parsing (fail-closed)", () => {
    it.each<[string, unknown]>([
      ["non-object state", null],
      ["mismatched scope", makeState({ scope: "project" })],
      ["non-uuid revision", makeState({ revision: "v1" })],
      ["extra field on state", { ...makeState(), extra: true }],
      [
        "missing field on doc",
        {
          ...makeState(),
          documents: [{ id: DOC_1, title: "A", body: "B", source: "manual" }],
        },
      ],
      [
        "version 0 returned by backend",
        makeState({ documents: [makeDoc({ version: 0 })] }),
      ],
      [
        "duplicate document ids returned by backend",
        makeState({ documents: [makeDoc(), makeDoc()] }),
      ],
    ])("rejects malformed read state: %s", async (_label, raw) => {
      invoke.mockResolvedValueOnce(raw);
      await expect(port.read({ scope: "personal" })).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "invalid_result",
      });
    });

    it.each<[string, unknown]>([
      ["mismatched scope", makeReport({ scope: "project" })],
      ["mismatched revision", makeReport({ revision: REV_2 })],
      ["non-null receipt on preview", makeReport({ receipt: RECEIPT_1 })],
      [
        "written status on preview",
        makeReport({ files: [makeFileResult({ status: "written" })] }),
      ],
      [
        "undone status on preview",
        makeReport({ files: [makeFileResult({ status: "undone" })] }),
      ],
      [
        "token granted when only unchanged files exist",
        makeReport({
          token: TOKEN_1,
          files: [makeFileResult({ status: "unchanged" })],
        }),
      ],
      [
        "token granted when only incomplete files exist",
        makeReport({
          token: TOKEN_1,
          files: [
            makeFileResult({
              status: "incomplete",
              missing: ["Codex CLI"],
              installPrompt: "请只安装 Codex CLI 环境。",
            }),
          ],
        }),
      ],
      [
        "token omitted on clean ready preview",
        makeReport({
          token: null,
          files: [makeFileResult({ status: "ready" })],
        }),
      ],
      [
        "incomplete file missing empty dependency list",
        makeReport({
          token: null,
          files: [
            makeFileResult({
              status: "incomplete",
              missing: [],
              installPrompt: "install",
            }),
          ],
        }),
      ],
      [
        "ready file with non-empty missing list",
        makeReport({
          token: TOKEN_1,
          files: [
            makeFileResult({
              status: "ready",
              missing: ["Codex CLI"],
            }),
          ],
        }),
      ],
      [
        "blank installPrompt string instead of null",
        makeReport({
          token: null,
          files: [
            makeFileResult({
              status: "incomplete",
              missing: ["Codex CLI"],
              installPrompt: "   ",
            }),
          ],
        }),
      ],
      [
        "empty path on ready file",
        makeReport({ files: [makeFileResult({ status: "ready", path: "" })] }),
      ],
      [
        "extra key on file result",
        makeReport({ files: [{ ...makeFileResult(), extra: 1 } as never] }),
      ],
    ])("rejects malformed preview report: %s", async (_label, raw) => {
      invoke.mockResolvedValueOnce(raw);
      await expect(
        port.preview({
          scope: "personal",
          revision: REV_1,
          targets: ["codex"],
        }),
      ).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "invalid_result",
      });
    });

    it("accepts preview with null token when blocked by conflict or incomplete, and accepts empty files", async () => {
      const blocked = makeReport({
        token: null,
        files: [
          makeFileResult({ status: "ready" }),
          makeFileResult({
            targets: ["opencode"],
            instance: "opencode:default",
            path: "~/.config/opencode/AGENTS.md",
            status: "conflict",
            before: "手动改动",
            after: "生成内容",
          }),
        ],
      });
      invoke.mockResolvedValueOnce(blocked);
      expect(
        await port.preview({
          scope: "personal",
          revision: REV_1,
          targets: ["codex", "opencode"],
        }),
      ).toEqual(blocked);

      const incompleteOnly = makeReport({
        token: null,
        files: [
          makeFileResult({
            targets: ["omp"],
            instance: "omp:default",
            path: "",
            status: "incomplete",
            before: "",
            after: "",
            documentIds: [],
            missing: ["Oh My Pi (omp)"],
            installPrompt: "请仅安装 Oh My Pi 环境，不要写入配置。",
          }),
        ],
      });
      invoke.mockResolvedValueOnce(incompleteOnly);
      expect(
        await port.preview({
          scope: "personal",
          revision: REV_1,
          targets: ["omp"],
        }),
      ).toEqual(incompleteOnly);

      const empty = makeReport({
        scope: "project",
        token: null,
        receipt: null,
        files: [],
      });
      invoke.mockResolvedValueOnce(empty);
      expect(
        await port.preview({
          scope: "project",
          revision: REV_1,
          targets: ["codex"],
        }),
      ).toEqual(empty);
    });

    it.each<[string, unknown]>([
      [
        "apply returns non-null token",
        makeReport({
          token: TOKEN_1,
          receipt: RECEIPT_1,
          files: [makeFileResult({ status: "written" })],
        }),
      ],
      [
        "apply returns ready status",
        makeReport({
          token: null,
          receipt: null,
          files: [makeFileResult({ status: "ready" })],
        }),
      ],
      [
        "apply returns receipt when nothing written",
        makeReport({
          token: null,
          receipt: RECEIPT_1,
          files: [makeFileResult({ status: "failed" })],
        }),
      ],
      [
        "apply omits receipt when file written",
        makeReport({
          token: null,
          receipt: null,
          files: [makeFileResult({ status: "written" })],
        }),
      ],
    ])("rejects malformed apply report: %s", async (_label, raw) => {
      invoke.mockResolvedValueOnce(raw);
      await expect(port.apply({ token: TOKEN_1 })).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "invalid_result",
      });
    });

    it.each<[string, unknown]>([
      [
        "undo returns mismatched scope",
        makeReport({
          scope: "project",
          token: null,
          receipt: null,
          files: [makeFileResult({ status: "undone" })],
        }),
      ],
      [
        "undo returns non-null token",
        makeReport({
          token: TOKEN_1,
          receipt: null,
          files: [makeFileResult({ status: "undone" })],
        }),
      ],
      [
        "undo returns unrelated receipt id",
        makeReport({
          token: null,
          receipt: RECEIPT_2,
          files: [makeFileResult({ status: "undone" })],
        }),
      ],
      [
        "undo returns written status",
        makeReport({
          token: null,
          receipt: null,
          files: [makeFileResult({ status: "written" })],
        }),
      ],
    ])("rejects malformed undo report: %s", async (_label, raw) => {
      invoke.mockResolvedValueOnce(raw);
      await expect(
        port.undo({ scope: "personal", receipt: RECEIPT_1 }),
      ).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "invalid_result",
      });
    });
  });

  describe("native error sanitization", () => {
    it("maps raw native errors to static fallback codes without leaking paths", async () => {
      invoke.mockRejectedValueOnce(
        new Error("read failed /Users/alice/secret"),
      );
      await expect(port.read({ scope: "personal" })).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "storage",
      });

      invoke.mockRejectedValueOnce(new Error("save failed /Users/alice/db"));
      await expect(
        port.save({ scope: "personal", revision: REV_1, documents: [] }),
      ).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "pending_verification",
      });

      invoke.mockRejectedValueOnce("cancelled");
      await expect(
        port.preview({
          scope: "project",
          revision: REV_1,
          targets: ["codex"],
        }),
      ).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "cancelled",
      });

      invoke.mockRejectedValueOnce("expired");
      await expect(port.apply({ token: TOKEN_1 })).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "expired",
      });

      invoke.mockRejectedValueOnce(new Error("socket dropped"));
      await expect(
        port.undo({ scope: "personal", receipt: RECEIPT_1 }),
      ).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "pending_verification",
      });
    });
  });
});

describe("browser persona port", () => {
  it("explicitly rejects every operation with native-only error and never simulates success", async () => {
    for (const persona of [
      createBrowserPersonaPort(),
      createBrowserFeaturePorts().persona,
    ]) {
      for (const promise of [
        persona.read({ scope: "personal" }),
        persona.save({ scope: "personal", revision: REV_1, documents: [] }),
        persona.preview({
          scope: "personal",
          revision: REV_1,
          targets: ["codex"],
        }),
        persona.apply({ token: TOKEN_1 }),
        persona.undo({ scope: "personal", receipt: RECEIPT_1 }),
      ]) {
        await expect(promise).rejects.toThrow(NATIVE_ONLY_ERROR);
        await expect(promise).rejects.toMatchObject({
          name: "PersonaPortError",
          code: "native_only",
          message: PERSONA_NATIVE_ONLY_MESSAGE,
        });
      }
    }
  });
});
