import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  AGENT_CATALOG_IDS,
  type AgentCatalogId,
} from "@/shared/features/directory";
import {
  STATE_DIAGNOSTICS_EVIDENCE,
  STATE_DIAGNOSTICS_STATUSES,
  StateDiagnosticsPortError,
  hasDiagnosticsRisk,
  parseStateDiagnosticsSnapshot,
  type StateDiagnosticsEvidence,
  type StateDiagnosticsLayer,
  type StateDiagnosticsSnapshot,
  type StateDiagnosticsStatus,
} from "@/shared/features/state-diagnostics";
import { createStateDiagnosticsPort } from "@/shared/platform/tauri/feature-ports/stateDiagnostics";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const CHECKED_AT_MS = 1_765_600_000_000;

function makeLayer(
  overrides: Partial<StateDiagnosticsLayer> = {},
): StateDiagnosticsLayer {
  return {
    status: "normal",
    evidence: "source_present",
    checkedAtMs: CHECKED_AT_MS,
    ...overrides,
  };
}

function makeSnapshot(
  agentId: AgentCatalogId = "codex",
  overrides: Partial<StateDiagnosticsSnapshot> = {},
): StateDiagnosticsSnapshot {
  return {
    agentId,
    database: makeLayer({
      status: "normal",
      evidence: "source_present",
      checkedAtMs: CHECKED_AT_MS,
    }),
    configuration: makeLayer({
      status: "normal",
      evidence: "fields_match",
      checkedAtMs: CHECKED_AT_MS + 1_000,
    }),
    credentials: makeLayer({
      status: "normal",
      evidence: "source_present",
      checkedAtMs: CHECKED_AT_MS + 2_000,
    }),
    adoption: makeLayer({
      status: "unknown",
      evidence: "no_adoption_proof",
      checkedAtMs: CHECKED_AT_MS + 3_000,
    }),
    ...overrides,
  };
}

describe("createStateDiagnosticsPort Tauri read-only contract", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("passes only a bounded opaque evidence revision alongside legacy four-layer snapshots", async () => {
    const port = createStateDiagnosticsPort();
    const expected = { ...makeSnapshot(), evidenceRevision: "a".repeat(64) };
    invoke.mockResolvedValueOnce(expected);
    await expect(port.read("codex")).resolves.toEqual(expected);
    for (const evidenceRevision of [
      null,
      undefined,
      "",
      "a".repeat(63),
      "a".repeat(65),
      "G".repeat(64),
      "private-location",
      123,
    ]) {
      invoke.mockResolvedValueOnce({ ...expected, evidenceRevision });
      await expect(port.read("codex")).rejects.toMatchObject({
        code: "invalid_payload",
      });
    }
  });

  it("exposes strictly a read-only port surface with static read_state_diagnostics invoke", async () => {
    const port = createStateDiagnosticsPort();
    expect(Object.keys(port)).toEqual(["read"]);

    const expected = makeSnapshot("codex");
    invoke.mockResolvedValueOnce(expected);

    const result = await port.read("codex");
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("read_state_diagnostics", {
      agentId: "codex",
    });
    expect(result).toEqual(expected);
  });

  it("accepts every catalog agentId, all 7 closed statuses, and all 20 closed evidence values", async () => {
    const port = createStateDiagnosticsPort();
    expect(STATE_DIAGNOSTICS_STATUSES).toEqual([
      "normal",
      "error",
      "locked",
      "expired",
      "drift",
      "unknown",
      "not_applicable",
    ]);
    expect(STATE_DIAGNOSTICS_EVIDENCE).toEqual([
      "unsupported_target",
      "read_failed",
      "no_managed_source",
      "source_present",
      "invalid_record",
      "binding_missing",
      "file_missing",
      "invalid_file",
      "syntax_only",
      "fields_match",
      "fields_changed",
      "metadata_unavailable",
      "credential_missing",
      "credential_revoked",
      "vault_locked",
      "credential_expired",
      "no_managed_credential",
      "pending_reload",
      "no_adoption_proof",
      "state_changed",
    ]);

    for (const agentId of AGENT_CATALOG_IDS) {
      const payload = makeSnapshot(agentId);
      invoke.mockResolvedValueOnce(payload);
      await expect(port.read(agentId)).resolves.toEqual(payload);
    }

    for (const status of STATE_DIAGNOSTICS_STATUSES) {
      const payload = makeSnapshot("claude-code", {
        configuration: makeLayer({ status, evidence: "fields_match" }),
      });
      invoke.mockResolvedValueOnce(payload);
      await expect(port.read("claude-code")).resolves.toEqual(payload);
    }

    for (const evidence of STATE_DIAGNOSTICS_EVIDENCE) {
      const payload = makeSnapshot("workbuddy", {
        adoption: makeLayer({ status: "unknown", evidence }),
      });
      invoke.mockResolvedValueOnce(payload);
      await expect(port.read("workbuddy")).resolves.toEqual(payload);
    }
  });

  it.each([
    "",
    "CODEX",
    "codex ",
    "unknown-agent",
    "../codex",
    "gemini",
    null,
    undefined,
    42,
    {},
  ])("rejects invalid target %j before invoking Tauri", async (badTarget) => {
    const port = createStateDiagnosticsPort();
    let caught: unknown;
    try {
      await port.read(badTarget as AgentCatalogId);
    } catch (error) {
      caught = error;
    }

    expect(invoke).not.toHaveBeenCalled();
    expect(caught).toBeInstanceOf(StateDiagnosticsPortError);
    expect((caught as StateDiagnosticsPortError).code).toBe("invalid_target");
    if (typeof badTarget === "string" && badTarget.length > 0) {
      expect((caught as Error).message).not.toContain(badTarget);
    }
  });

  it("rejects target mismatch when backend responds with another agentId", async () => {
    const port = createStateDiagnosticsPort();
    invoke.mockResolvedValueOnce(makeSnapshot("claude-code"));

    await expect(port.read("codex")).rejects.toMatchObject({
      name: "StateDiagnosticsPortError",
      code: "target_mismatch",
    });
  });

  it("rejects invalid agentId returned from backend", async () => {
    const port = createStateDiagnosticsPort();
    invoke.mockResolvedValueOnce({
      ...makeSnapshot("codex"),
      agentId: "not-in-catalog",
    });

    await expect(port.read("codex")).rejects.toMatchObject({
      name: "StateDiagnosticsPortError",
      code: "invalid_target",
    });
  });

  it.each([
    0,
    -1,
    1_700_000_000,
    1_700_000_000_000_000,
    1_765_600_000_000.5,
    Number.NaN,
    Number.POSITIVE_INFINITY,
    "1765600000000",
    null,
    undefined,
  ])(
    "rejects non-millisecond or out-of-range checkedAtMs value %j",
    async (badTimestamp) => {
      const port = createStateDiagnosticsPort();
      invoke.mockResolvedValueOnce(
        makeSnapshot("codex", {
          database: {
            status: "normal",
            evidence: "source_present",
            checkedAtMs: badTimestamp as unknown as number,
          },
        }),
      );

      await expect(port.read("codex")).rejects.toMatchObject({
        name: "StateDiagnosticsPortError",
        code: "invalid_timestamp",
      });
    },
  );

  it.each(["ok", "healthy", "adopted", "warning", "", null, 1])(
    "rejects unknown layer status %j",
    async (badStatus) => {
      const port = createStateDiagnosticsPort();
      invoke.mockResolvedValueOnce(
        makeSnapshot("codex", {
          configuration: {
            status: badStatus as StateDiagnosticsStatus,
            evidence: "fields_match",
            checkedAtMs: CHECKED_AT_MS,
          },
        }),
      );

      await expect(port.read("codex")).rejects.toMatchObject({
        name: "StateDiagnosticsPortError",
        code: "unknown_status",
      });
    },
  );

  it.each(["adopted", "running_verified", "raw_detail", "", null, 123])(
    "rejects unknown layer evidence %j",
    async (badEvidence) => {
      const port = createStateDiagnosticsPort();
      invoke.mockResolvedValueOnce(
        makeSnapshot("codex", {
          adoption: {
            status: "unknown",
            evidence: badEvidence as StateDiagnosticsEvidence,
            checkedAtMs: CHECKED_AT_MS,
          },
        }),
      );

      await expect(port.read("codex")).rejects.toMatchObject({
        name: "StateDiagnosticsPortError",
        code: "unknown_evidence",
      });
    },
  );

  it("rejects missing keys, excess top-level fields, excess layer fields, and non-object responses", async () => {
    const port = createStateDiagnosticsPort();

    const invalidPayloads: unknown[] = [
      null,
      [],
      "codex",
      {
        ...makeSnapshot("codex"),
        rawServerMessage: "secret-leak",
      },
      {
        ...makeSnapshot("codex"),
        adoption: {
          ...makeSnapshot("codex").adoption,
          detail: "should-not-pass",
        },
      },
      {
        agentId: "codex",
        database: makeLayer(),
        configuration: makeLayer(),
        credentials: makeLayer(),
      },
    ];

    for (const badPayload of invalidPayloads) {
      invoke.mockResolvedValueOnce(badPayload);
      let caught: unknown;
      try {
        await port.read("codex");
      } catch (error) {
        caught = error;
      }
      expect(caught).toBeInstanceOf(StateDiagnosticsPortError);
      expect((caught as StateDiagnosticsPortError).code).toBe(
        "invalid_payload",
      );
      expect((caught as Error).message).not.toContain("secret-leak");
      expect((caught as Error).message).not.toContain("should-not-pass");
    }
  });

  it("scrubs raw native backend errors and never leaks paths, tokens, or stack text", async () => {
    const port = createStateDiagnosticsPort();

    invoke.mockRejectedValueOnce(
      new Error(
        "SQLITE_CANTOPEN /Users/alice/.codex/auth.json sk-live-secret-998877",
      ),
    );
    let caught: unknown;
    try {
      await port.read("codex");
    } catch (error) {
      caught = error;
    }

    expect(caught).toBeInstanceOf(StateDiagnosticsPortError);
    expect((caught as StateDiagnosticsPortError).code).toBe("read_failed");
    expect((caught as Error).message).not.toContain("SQLITE_CANTOPEN");
    expect((caught as Error).message).not.toContain("/Users/alice");
    expect((caught as Error).message).not.toContain("sk-live-secret");

    invoke.mockRejectedValueOnce("仅在 FyAgent 桌面应用中可用");
    await expect(port.read("codex")).rejects.toMatchObject({
      name: "StateDiagnosticsPortError",
      code: "native_only",
    });
  });

  it("parses snapshots standalone and classifies risk accurately without flagging honest adoption limits", () => {
    const healthyNoProof = parseStateDiagnosticsSnapshot(
      makeSnapshot("codex"),
      "codex",
    );
    expect(hasDiagnosticsRisk(healthyNoProof)).toBe(false);

    const healthyPendingReload = makeSnapshot("codex", {
      adoption: makeLayer({
        status: "unknown",
        evidence: "pending_reload",
      }),
    });
    expect(hasDiagnosticsRisk(healthyPendingReload)).toBe(false);

    const unsupportedAll = makeSnapshot("omp", {
      database: makeLayer({
        status: "not_applicable",
        evidence: "unsupported_target",
      }),
      configuration: makeLayer({
        status: "not_applicable",
        evidence: "unsupported_target",
      }),
      credentials: makeLayer({
        status: "not_applicable",
        evidence: "no_managed_credential",
      }),
      adoption: makeLayer({
        status: "not_applicable",
        evidence: "unsupported_target",
      }),
    });
    expect(hasDiagnosticsRisk(unsupportedAll)).toBe(false);

    const riskCases: StateDiagnosticsSnapshot[] = [
      makeSnapshot("codex", {
        database: makeLayer({ status: "error", evidence: "invalid_record" }),
      }),
      makeSnapshot("codex", {
        configuration: makeLayer({
          status: "drift",
          evidence: "fields_changed",
        }),
      }),
      makeSnapshot("codex", {
        credentials: makeLayer({ status: "locked", evidence: "vault_locked" }),
      }),
      makeSnapshot("codex", {
        credentials: makeLayer({
          status: "expired",
          evidence: "credential_expired",
        }),
      }),
      makeSnapshot("codex", {
        configuration: makeLayer({
          status: "unknown",
          evidence: "metadata_unavailable",
        }),
      }),
      makeSnapshot("codex", {
        configuration: makeLayer({
          status: "unknown",
          evidence: "syntax_only",
        }),
      }),
      makeSnapshot("codex", {
        adoption: makeLayer({
          status: "unknown",
          evidence: "state_changed",
        }),
      }),
    ];

    for (const risky of riskCases) {
      expect(hasDiagnosticsRisk(risky)).toBe(true);
    }
  });
});
