import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  PERSONA_APPS,
  PERSONA_CONDITION_MAX_BYTES,
  PERSONA_DOC_CATEGORIES,
  PERSONA_DOC_USAGES,
  PERSONA_ERROR_CODES,
  PERSONA_NATIVE_ONLY_MESSAGE,
  PERSONA_PROGRESS_STAGES,
  PersonaPortError,
  computePersonaLineDiff,
  effectivePersonaDocUsage,
  extractPersonaErrorCode,
  parsePersonaProgress,
  parsePersonaState,
  personaErrorMessage,
  type PersonaDoc,
  type PersonaFileResult,
  type PersonaPort,
  type PersonaProgress,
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

const { invoke, MockChannel } = vi.hoisted(() => {
  const invoke = vi.fn();
  class MockChannel<T = unknown> {
    onmessage: (message: T) => void;
    constructor(onmessage?: (message: T) => void) {
      this.onmessage = onmessage ?? (() => {});
    }
    emit(message: T) {
      this.onmessage(message);
    }
  }
  return { invoke, MockChannel };
});
vi.mock("@tauri-apps/api/core", () => ({ invoke, Channel: MockChannel }));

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
        "apply non-function progress listener",
        () => port.apply({ token: TOKEN_1 }, "bad-listener" as never),
      ],
      ["cancel invalid token", () => port.cancel({ token: "bad-token" })],
      [
        "cancel extra field",
        () => port.cancel({ token: TOKEN_1, extra: 1 } as never),
      ],
      [
        "undo invalid receipt",
        () => port.undo({ scope: "personal", receipt: "not-uuid" }),
      ],
      [
        "save invalid usage",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ usage: "auto" as never })],
          }),
      ],
      [
        "save null usage",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ usage: null as never })],
          }),
      ],
      [
        "save conditional without condition",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ usage: "conditional" })],
          }),
      ],
      [
        "save conditional with blank condition",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ usage: "conditional", condition: "   " })],
          }),
      ],
      [
        "save conditional with multiline condition",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [
              makeDoc({ usage: "conditional", condition: "第一行\n第二行" }),
            ],
          }),
      ],
      [
        "save conditional with condition exceeding 1024 UTF-8 bytes",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [
              makeDoc({
                usage: "conditional",
                condition: "中".repeat(342),
              }),
            ],
          }),
      ],
      [
        "save always with stray condition",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ usage: "always", condition: "写 SQL 时" })],
          }),
      ],
      [
        "save legacy doc (default always) with stray condition",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ condition: "写 SQL 时" })],
          }),
      ],
      [
        "save manual with non-empty targets",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ usage: "manual", targets: ["codex"] })],
          }),
      ],
      [
        "save manual with condition",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [
              makeDoc({
                usage: "manual",
                condition: "手动触发",
                targets: [],
              }),
            ],
          }),
      ],
      [
        "save invalid category",
        () =>
          port.save({
            scope: "personal",
            revision: REV_1,
            documents: [makeDoc({ category: "skill" as never })],
          }),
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

    it("accepts save with empty targets, new doc version 0, and preserves optional doc fields exactly", async () => {
      const exact1024BytesCondition = `${"中".repeat(341)}a`;
      expect(new TextEncoder().encode(exact1024BytesCondition).byteLength).toBe(
        PERSONA_CONDITION_MAX_BYTES,
      );

      const legacyDoc = makeDoc({
        id: DOC_1,
        version: 1,
        targets: ["codex"],
      });
      const conditionalDoc = makeDoc({
        id: DOC_2,
        version: 0,
        source: "manual",
        targets: ["codex", "omp"],
        usage: "conditional",
        condition: exact1024BytesCondition,
        category: "rule",
      });
      const manualDoc = makeDoc({
        id: "88888888-8888-4888-8888-888888888888",
        version: 0,
        source: "manual",
        targets: [],
        usage: "manual",
        category: "memory",
      });
      const request = {
        scope: "personal" as const,
        revision: REV_1,
        documents: [legacyDoc, conditionalDoc, manualDoc],
      };
      const expectedState = makeState({
        revision: REV_2,
        documents: [
          legacyDoc,
          { ...conditionalDoc, version: 1 },
          { ...manualDoc, version: 1 },
        ],
      });
      invoke.mockResolvedValueOnce(expectedState);

      const saved = await port.save(request);
      expect(saved).toEqual(expectedState);
      expect(effectivePersonaDocUsage(saved.documents[0])).toBe("always");
      expect("usage" in saved.documents[0]).toBe(false);
      expect("condition" in saved.documents[0]).toBe(false);
      expect("category" in saved.documents[0]).toBe(false);
      expect(saved.documents[1].usage).toBe("conditional");
      expect(saved.documents[1].condition).toBe(exact1024BytesCondition);
      expect(saved.documents[1].category).toBe("rule");
      expect(saved.documents[2].usage).toBe("manual");
      expect(saved.documents[2].targets).toEqual([]);
      expect("condition" in saved.documents[2]).toBe(false);

      const sentDocs = (
        invoke.mock.calls[0][1] as { request: { documents: PersonaDoc[] } }
      ).request.documents;
      expect("usage" in sentDocs[0]).toBe(false);
      expect("condition" in sentDocs[0]).toBe(false);
      expect("category" in sentDocs[0]).toBe(false);
    });

    it("omits undefined optional fields on save requests without mutating absent keys", async () => {
      const request = {
        scope: "personal" as const,
        revision: REV_1,
        documents: [
          makeDoc({
            usage: undefined,
            condition: undefined,
            category: undefined,
          }),
        ],
      };
      const wireState = makeState({
        revision: REV_2,
        documents: [makeDoc()],
      });
      invoke.mockResolvedValueOnce(wireState);

      await port.save(request);
      const sentDoc = (
        invoke.mock.calls[0][1] as { request: { documents: PersonaDoc[] } }
      ).request.documents[0];
      expect(Object.keys(sentDoc).sort()).toEqual([
        "body",
        "id",
        "source",
        "targets",
        "title",
        "version",
      ]);
    });

    it("supports all declared doc usages and categories", async () => {
      for (const category of PERSONA_DOC_CATEGORIES) {
        for (const usage of PERSONA_DOC_USAGES) {
          const doc: PersonaDoc =
            usage === "conditional"
              ? makeDoc({ usage, condition: "编写测试时", category })
              : usage === "manual"
                ? makeDoc({ usage, targets: [], category })
                : makeDoc({ usage, category });
          const state = makeState({ documents: [doc] });
          invoke.mockResolvedValueOnce(state);
          expect(await port.read({ scope: "personal" })).toEqual(state);
        }
      }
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
      [
        "response doc with undefined optional usage",
        makeState({ documents: [makeDoc({ usage: undefined })] }),
      ],
      [
        "response doc with manual usage and non-empty targets",
        makeState({
          documents: [makeDoc({ usage: "manual", targets: ["codex"] })],
        }),
      ],
      [
        "response doc with conditional usage missing condition",
        makeState({ documents: [makeDoc({ usage: "conditional" })] }),
      ],
      [
        "response doc with always usage carrying condition",
        makeState({
          documents: [makeDoc({ usage: "always", condition: "unexpected" })],
        }),
      ],
      [
        "response doc with condition > 1024 bytes",
        makeState({
          documents: [
            makeDoc({ usage: "conditional", condition: "a".repeat(1025) }),
          ],
        }),
      ],
      [
        "response doc with unknown category",
        makeState({
          documents: [makeDoc({ category: "tool" as never })],
        }),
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
        "stopped status on preview",
        makeReport({
          token: null,
          files: [makeFileResult({ status: "stopped" })],
        }),
      ],
      [
        "restored status on preview",
        makeReport({
          token: null,
          files: [makeFileResult({ status: "restored" })],
        }),
      ],
      [
        "unverified status on preview",
        makeReport({
          token: null,
          files: [makeFileResult({ status: "unverified" })],
        }),
      ],
      [
        "startedMs present on preview",
        makeReport({
          files: [makeFileResult({ status: "ready", startedMs: 100 })],
        }),
      ],
      [
        "elapsedMs present on preview",
        makeReport({
          files: [makeFileResult({ status: "ready", elapsedMs: 10 })],
        }),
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
      [
        "apply returns receipt when only stopped and restored files exist",
        makeReport({
          token: null,
          receipt: RECEIPT_1,
          files: [
            makeFileResult({ status: "stopped" }),
            makeFileResult({ status: "restored" }),
          ],
        }),
      ],
      [
        "apply negative startedMs",
        makeReport({
          token: null,
          receipt: RECEIPT_1,
          files: [makeFileResult({ status: "written", startedMs: -1 })],
        }),
      ],
      [
        "apply float elapsedMs",
        makeReport({
          token: null,
          receipt: RECEIPT_1,
          files: [makeFileResult({ status: "written", elapsedMs: 12.5 })],
        }),
      ],
      [
        "apply NaN startedMs",
        makeReport({
          token: null,
          receipt: RECEIPT_1,
          files: [makeFileResult({ status: "written", startedMs: Number.NaN })],
        }),
      ],
      [
        "apply unsafe integer elapsedMs",
        makeReport({
          token: null,
          receipt: RECEIPT_1,
          files: [
            makeFileResult({
              status: "written",
              elapsedMs: Number.MAX_SAFE_INTEGER + 1,
            }),
          ],
        }),
      ],
      [
        "apply null startedMs",
        makeReport({
          token: null,
          receipt: RECEIPT_1,
          files: [
            makeFileResult({ status: "written", startedMs: null as never }),
          ],
        }),
      ],
      [
        "apply unverified with non-empty missing",
        makeReport({
          token: null,
          receipt: RECEIPT_1,
          files: [
            makeFileResult({
              status: "unverified",
              missing: ["Codex CLI"],
            }),
          ],
        }),
      ],
    ])("rejects malformed apply report: %s", async (_label, raw) => {
      invoke.mockResolvedValueOnce(raw);
      await expect(port.apply({ token: TOKEN_1 })).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "invalid_result",
      });
    });

    it("accepts apply reports with stopped/restored/unverified statuses, timing fields, and receipt rules", async () => {
      const partialWrittenWithFailure = makeReport({
        token: null,
        receipt: RECEIPT_1,
        files: [
          makeFileResult({
            status: "written",
            startedMs: 1_700_000_000_000,
            elapsedMs: 45,
          }),
          makeFileResult({
            targets: ["opencode"],
            instance: "opencode:default",
            path: "~/.config/opencode/AGENTS.md",
            status: "failed",
            startedMs: 1_700_000_000_045,
            elapsedMs: 0,
          }),
        ],
      });
      invoke.mockResolvedValueOnce(partialWrittenWithFailure);
      const parsedPartial = await port.apply({ token: TOKEN_1 });
      expect(parsedPartial).toEqual(partialWrittenWithFailure);
      expect(parsedPartial.files[0].startedMs).toBe(1_700_000_000_000);
      expect(parsedPartial.files[0].elapsedMs).toBe(45);

      const unverifiedWithReceipt = makeReport({
        token: null,
        receipt: RECEIPT_1,
        files: [makeFileResult({ status: "unverified" })],
      });
      invoke.mockResolvedValueOnce(unverifiedWithReceipt);
      const parsedUnverifiedWithReceipt = await port.apply({ token: TOKEN_1 });
      expect(parsedUnverifiedWithReceipt).toEqual(unverifiedWithReceipt);
      expect("startedMs" in parsedUnverifiedWithReceipt.files[0]).toBe(false);
      expect("elapsedMs" in parsedUnverifiedWithReceipt.files[0]).toBe(false);

      const unverifiedWithoutReceipt = makeReport({
        token: null,
        receipt: null,
        files: [makeFileResult({ status: "unverified", elapsedMs: 12 })],
      });
      invoke.mockResolvedValueOnce(unverifiedWithoutReceipt);
      const parsedUnverifiedNoReceipt = await port.apply({ token: TOKEN_1 });
      expect(parsedUnverifiedNoReceipt).toEqual(unverifiedWithoutReceipt);
      expect("startedMs" in parsedUnverifiedNoReceipt.files[0]).toBe(false);
      expect(parsedUnverifiedNoReceipt.files[0].elapsedMs).toBe(12);

      const stoppedAndRestored = makeReport({
        token: null,
        receipt: null,
        files: [
          makeFileResult({ status: "restored", startedMs: 100, elapsedMs: 25 }),
          makeFileResult({ status: "stopped" }),
        ],
      });
      invoke.mockResolvedValueOnce(stoppedAndRestored);
      expect(await port.apply({ token: TOKEN_1 })).toEqual(stoppedAndRestored);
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
      [
        "undo returns stopped status",
        makeReport({
          token: null,
          receipt: null,
          files: [makeFileResult({ status: "stopped" })],
        }),
      ],
      [
        "undo returns restored status",
        makeReport({
          token: null,
          receipt: null,
          files: [makeFileResult({ status: "restored" })],
        }),
      ],
      [
        "undo returns unverified status",
        makeReport({
          token: null,
          receipt: null,
          files: [makeFileResult({ status: "unverified" })],
        }),
      ],
      [
        "undo returns startedMs",
        makeReport({
          token: null,
          receipt: null,
          files: [makeFileResult({ status: "undone", startedMs: 0 })],
        }),
      ],
      [
        "undo returns elapsedMs",
        makeReport({
          token: null,
          receipt: null,
          files: [makeFileResult({ status: "undone", elapsedMs: 5 })],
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

      invoke.mockRejectedValueOnce("busy");
      await expect(port.cancel({ token: TOKEN_1 })).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "busy",
      });

      invoke.mockRejectedValueOnce(new Error("cancel failed /private/path"));
      await expect(port.cancel({ token: TOKEN_1 })).rejects.toMatchObject({
        name: "PersonaPortError",
        code: "failed",
      });
    });
  });

  describe("apply progress channel & cancel command", () => {
    it("passes Channel<unknown> as top-level onProgress only when listener is provided and filters invalid events", async () => {
      const report = makeReport({
        token: null,
        receipt: RECEIPT_1,
        files: [
          makeFileResult({ status: "written", startedMs: 10, elapsedMs: 50 }),
        ],
      });

      // Without listener: exact legacy { request } envelope
      invoke.mockResolvedValueOnce(report);
      expect(await port.apply({ token: TOKEN_1 })).toEqual(report);
      expect(invoke).toHaveBeenLastCalledWith("persona_apply", {
        request: { token: TOKEN_1 },
      });
      const legacyArgs = invoke.mock.calls[0][1] as Record<string, unknown>;
      expect(Object.keys(legacyArgs)).toEqual(["request"]);

      // With listener: passes Channel instance as top-level onProgress and forwards only valid events
      const received: PersonaProgress[] = [];
      let capturedChannel: InstanceType<typeof MockChannel> | null = null;
      invoke.mockImplementationOnce(
        async (
          cmd: string,
          args: {
            request: unknown;
            onProgress?: InstanceType<typeof MockChannel>;
          },
        ) => {
          expect(cmd).toBe("persona_apply");
          expect(args.request).toEqual({ token: TOKEN_1 });
          expect(args.onProgress).toBeInstanceOf(MockChannel);
          capturedChannel = args.onProgress!;

          // Emit all valid stages interspersed with invalid payloads
          capturedChannel.emit(null);
          capturedChannel.emit("bad");
          capturedChannel.emit({ fileIndex: -1, stage: "reading", atMs: 10 });
          capturedChannel.emit({ fileIndex: 0.5, stage: "reading", atMs: 10 });
          capturedChannel.emit({
            fileIndex: 0,
            stage: "unknown_stage",
            atMs: 10,
          });
          capturedChannel.emit({
            fileIndex: 0,
            stage: "reading",
            atMs: Number.NaN,
          });
          capturedChannel.emit({
            fileIndex: 0,
            stage: "reading",
            atMs: Number.POSITIVE_INFINITY,
          });
          capturedChannel.emit({
            fileIndex: 0,
            stage: "reading",
            atMs: Number.MAX_SAFE_INTEGER + 1,
          });
          capturedChannel.emit({
            fileIndex: 0,
            stage: "reading",
            atMs: 10,
            extra: true,
          });
          capturedChannel.emit({ fileIndex: 0, stage: "reading" });

          for (const [index, stage] of PERSONA_PROGRESS_STAGES.entries()) {
            capturedChannel.emit({
              fileIndex: index,
              stage,
              atMs: index * 10,
            });
          }

          return report;
        },
      );

      const applied = await port.apply({ token: TOKEN_1 }, (event) => {
        received.push(event);
      });
      expect(applied).toEqual(report);
      expect(received).toEqual(
        PERSONA_PROGRESS_STAGES.map((stage, index) => ({
          fileIndex: index,
          stage,
          atMs: index * 10,
        })),
      );

      // Late events after apply settles must not reach the UI callback
      capturedChannel!.emit({ fileIndex: 0, stage: "finalizing", atMs: 999 });
      expect(received).toHaveLength(PERSONA_PROGRESS_STAGES.length);
    });

    it("keeps apply resolving even if UI progress listener throws", async () => {
      const report = makeReport({
        token: null,
        receipt: RECEIPT_1,
        files: [makeFileResult({ status: "written" })],
      });
      invoke.mockImplementationOnce(
        async (
          _cmd: string,
          args: { onProgress: InstanceType<typeof MockChannel> },
        ) => {
          args.onProgress.emit({ fileIndex: 0, stage: "writing", atMs: 12 });
          return report;
        },
      );

      const result = await port.apply({ token: TOKEN_1 }, () => {
        throw new Error("ui callback error");
      });
      expect(result).toEqual(report);
    });

    it("parses valid PersonaProgress strictly via parsePersonaProgress", () => {
      expect(
        parsePersonaProgress({ fileIndex: 0, stage: "finalizing", atMs: 0 }),
      ).toEqual({
        ok: true,
        value: { fileIndex: 0, stage: "finalizing", atMs: 0 },
      });
      expect(
        parsePersonaProgress({ fileIndex: -1, stage: "reading", atMs: 1 }),
      ).toEqual({ ok: false, error: "invalid_result" });
      expect(
        parsePersonaProgress({ fileIndex: 0, stage: "written", atMs: 1 }),
      ).toEqual({ ok: false, error: "invalid_result" });
    });

    it("invokes persona_cancel with { request } and parses strict boolean response", async () => {
      invoke.mockResolvedValueOnce(true);
      expect(await port.cancel({ token: TOKEN_1 })).toBe(true);
      expect(invoke).toHaveBeenLastCalledWith("persona_cancel", {
        request: { token: TOKEN_1 },
      });

      invoke.mockResolvedValueOnce(false);
      expect(await port.cancel({ token: TOKEN_1 })).toBe(false);

      for (const malformed of [null, undefined, 1, 0, "true", { ok: true }]) {
        invoke.mockResolvedValueOnce(malformed);
        await expect(port.cancel({ token: TOKEN_1 })).rejects.toMatchObject({
          name: "PersonaPortError",
          code: "invalid_result",
        });
      }
    });
  });
});

describe("browser persona port", () => {
  it("explicitly rejects every operation with native-only error and never simulates success", async () => {
    const onProgress = vi.fn();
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
        persona.apply({ token: TOKEN_1 }, onProgress),
        persona.cancel({ token: TOKEN_1 }),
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
    expect(onProgress).not.toHaveBeenCalled();
  });
});

describe("parsePersonaState lastPublished", () => {
  it("preserves backward compatibility when lastPublished is absent", () => {
    const legacy = makeState();
    const parsed = parsePersonaState(legacy, "personal");
    expect(parsed).toEqual({ ok: true, value: legacy });
    if (parsed.ok) {
      expect("lastPublished" in parsed.value).toBe(false);
      expect("lastReceipt" in parsed.value).toBe(false);
    }

    const withReceiptOnly = makeState({ lastReceipt: RECEIPT_1 });
    const parsedWithReceipt = parsePersonaState(withReceiptOnly, "personal");
    expect(parsedWithReceipt).toEqual({ ok: true, value: withReceiptOnly });
    if (parsedWithReceipt.ok) {
      expect("lastPublished" in parsedWithReceipt.value).toBe(false);
      expect(parsedWithReceipt.value.lastReceipt).toBe(RECEIPT_1);
    }
  });

  it("accepts strict lastPublished array with unique existing docs and non-empty target subsets", () => {
    const doc1 = makeDoc({ id: DOC_1, targets: ["codex", "opencode"] });
    const doc2 = makeDoc({ id: DOC_2, targets: ["omp"] });
    const raw = makeState({
      lastReceipt: RECEIPT_1,
      documents: [doc1, doc2],
      lastPublished: [
        { id: DOC_1, targets: ["codex"] },
        { id: DOC_2, targets: ["omp"] },
      ],
    });
    const parsed = parsePersonaState(raw, "personal");
    expect(parsed).toEqual({ ok: true, value: raw });
    if (parsed.ok) {
      expect(parsed.value.lastPublished).not.toBe(raw.lastPublished);
      expect(parsed.value.lastPublished?.[0].targets).not.toBe(
        raw.lastPublished?.[0].targets,
      );
    }

    const emptyPublished = makeState({ documents: [], lastPublished: [] });
    const parsedEmpty = parsePersonaState(emptyPublished, "personal");
    expect(parsedEmpty).toEqual({ ok: true, value: emptyPublished });
    if (parsedEmpty.ok) {
      expect(parsedEmpty.value.lastPublished).toEqual([]);
      expect("lastReceipt" in parsedEmpty.value).toBe(false);
    }
  });

  it.each<[string, unknown]>([
    ["lastPublished null", { ...makeState(), lastPublished: null }],
    ["lastPublished undefined", { ...makeState(), lastPublished: undefined }],
    ["lastPublished non-array object", { ...makeState(), lastPublished: {} }],
    ["lastPublished string", { ...makeState(), lastPublished: "[]" }],
    ["entry null", { ...makeState(), lastPublished: [null] }],
    [
      "entry missing targets",
      { ...makeState(), lastPublished: [{ id: DOC_1 }] },
    ],
    [
      "entry missing id",
      { ...makeState(), lastPublished: [{ targets: ["codex"] }] },
    ],
    [
      "entry extra field",
      {
        ...makeState(),
        lastPublished: [{ id: DOC_1, targets: ["codex"], version: 1 }],
      },
    ],
    [
      "entry non-uuid id",
      {
        ...makeState(),
        lastPublished: [{ id: "not-uuid", targets: ["codex"] }],
      },
    ],
    [
      "entry referencing missing document",
      { ...makeState(), lastPublished: [{ id: DOC_2, targets: ["codex"] }] },
    ],
    [
      "entry case-mismatched id",
      {
        ...makeState({
          documents: [makeDoc({ id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa" })],
        }),
        lastPublished: [
          {
            id: "AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA",
            targets: ["codex"],
          },
        ],
      },
    ],
    [
      "duplicate document ids in lastPublished",
      {
        ...makeState(),
        lastPublished: [
          { id: DOC_1, targets: ["codex"] },
          { id: DOC_1, targets: ["opencode"] },
        ],
      },
    ],
    [
      "entry with empty targets",
      { ...makeState(), lastPublished: [{ id: DOC_1, targets: [] }] },
    ],
    [
      "entry with duplicate targets",
      {
        ...makeState(),
        lastPublished: [{ id: DOC_1, targets: ["codex", "codex"] }],
      },
    ],
    [
      "entry with unknown app target",
      { ...makeState(), lastPublished: [{ id: DOC_1, targets: ["claude"] }] },
    ],
    [
      "entry targets not subset of document targets",
      {
        ...makeState({
          documents: [makeDoc({ id: DOC_1, targets: ["codex"] })],
        }),
        lastPublished: [{ id: DOC_1, targets: ["codex", "omp"] }],
      },
    ],
    [
      "entry targeting manual doc with empty targets",
      {
        ...makeState({
          documents: [makeDoc({ id: DOC_1, usage: "manual", targets: [] })],
        }),
        lastPublished: [{ id: DOC_1, targets: ["codex"] }],
      },
    ],
    [
      "invalid lastReceipt alongside valid lastPublished",
      {
        ...makeState(),
        lastReceipt: "bad-receipt",
        lastPublished: [{ id: DOC_1, targets: ["codex"] }],
      },
    ],
  ])(
    "rejects malformed lastPublished (%s) with invalid_result",
    (_label, raw) => {
      expect(parsePersonaState(raw, "personal")).toEqual({
        ok: false,
        error: "invalid_result",
      });
    },
  );
});
