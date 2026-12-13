import { describe, expect, it, vi } from "vitest";

import {
  normalizeTeamFingerprint,
  type Team,
  type TeamPreview,
} from "@/shared/features/workbench-team";
import { createWorkbenchTeamPort } from "@/shared/platform/tauri/feature-ports/workbenchTeam";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const SCOPE = "a1111111-1111-4111-8111-11111111111a";
const OTHER_SCOPE = "b2222222-2222-4222-8222-22222222222b";
const ORG_ID = "c3333333-3333-4333-8333-33333333333c";
const OTHER_ORG_ID = "d4444444-4444-4444-8444-44444444444d";
const TOKEN = "e5555555-5555-4555-8555-55555555555e";
const RULE_ID = "f6666666-6666-4666-8666-66666666666f";
const FINGERPRINT = "a".repeat(64);
const EXPIRES_AT_MS = 1_800_000_000_000;

function makeEmptyTeam(scope = SCOPE): Team {
  return {
    scope,
    state: "none",
    organizationId: null,
    generation: 0,
    fingerprint: null,
    expiresAtMs: null,
    rules: [],
    bans: [],
    drift: "none",
  };
}

function makeActiveTeam(overrides: Partial<Team> = {}): Team {
  return {
    scope: SCOPE,
    state: "active",
    organizationId: ORG_ID,
    generation: 2,
    fingerprint: FINGERPRINT,
    expiresAtMs: EXPIRES_AT_MS,
    rules: [
      {
        id: RULE_ID,
        key: "代码审查规范",
        text: "提交前必须完成本地检查。",
        required: true,
      },
    ],
    bans: [
      { kind: "app", target: "codex", tool: null },
      { kind: "source", target: "corp-mcp", tool: null },
      { kind: "tool", target: "corp-mcp", tool: "deploy_prod" },
      { kind: "external", target: null, tool: null },
    ],
    drift: "none",
    ...overrides,
  };
}

function makePreview(overrides: Partial<TeamPreview> = {}): TeamPreview {
  return {
    scope: SCOPE,
    token: TOKEN,
    firstTrust: true,
    proposed: makeActiveTeam(),
    ...overrides,
  };
}

describe("createWorkbenchTeamPort", () => {
  it("normalizes user-entered fingerprints to lowercase hex64", () => {
    expect(normalizeTeamFingerprint(`  ${"A1b2".repeat(16)}  `)).toBe(
      "a1b2".repeat(16),
    );
    expect(normalizeTeamFingerprint("a".repeat(63))).toBeNull();
    expect(normalizeTeamFingerprint("g".repeat(64))).toBeNull();
    expect(
      normalizeTeamFingerprint(`${"a".repeat(32)} ${"a".repeat(32)}`),
    ).toBeNull();
  });

  it("reads valid empty, active, expired, revoked, and pending states", async () => {
    const port = createWorkbenchTeamPort();
    const cases: Team[] = [
      makeEmptyTeam(),
      makeActiveTeam(),
      makeActiveTeam({ state: "expired", rules: [], drift: "changed" }),
      makeActiveTeam({ state: "revoked", rules: [], bans: [] }),
      makeActiveTeam({ state: "pending", rules: [], drift: "unknown" }),
    ];

    for (const expected of cases) {
      invoke.mockResolvedValueOnce(expected);
      await expect(port.read(SCOPE)).resolves.toEqual(expected);
      expect(invoke).toHaveBeenLastCalledWith("read_workbench_team", {
        scope: SCOPE,
      });
    }
  });

  it("rejects invalid scope and malformed read payloads", async () => {
    const port = createWorkbenchTeamPort();

    await expect(port.read("not-a-uuid")).rejects.toThrow("unsafe_input");
    expect(invoke).not.toHaveBeenCalled();

    const invalidPayloads: unknown[] = [
      { ...makeEmptyTeam(), scope: OTHER_SCOPE },
      { ...makeEmptyTeam(), generation: 1 },
      { ...makeEmptyTeam(), organizationId: ORG_ID },
      { ...makeEmptyTeam(), rules: makeActiveTeam().rules },
      { ...makeActiveTeam(), organizationId: null },
      { ...makeActiveTeam(), generation: 0 },
      { ...makeActiveTeam(), fingerprint: "A".repeat(64) },
      { ...makeActiveTeam(), expiresAtMs: null },
      {
        ...makeActiveTeam(),
        rules: [makeActiveTeam().rules[0], makeActiveTeam().rules[0]],
      },
      {
        ...makeActiveTeam(),
        bans: [{ kind: "all", target: "codex", tool: null }],
      },
      {
        ...makeActiveTeam(),
        bans: [{ kind: "app", target: null, tool: null }],
      },
      {
        ...makeActiveTeam(),
        bans: [{ kind: "tool", target: "src", tool: null }],
      },
      {
        ...makeActiveTeam(),
        bans: [{ kind: "external", target: null, tool: "run" }],
      },
      { ...makeActiveTeam(), extra: true },
    ];

    for (const payload of invalidPayloads) {
      invoke.mockResolvedValueOnce(payload);
      await expect(port.read(SCOPE)).rejects.toThrow("invalid_result");
    }
  });

  it("handles cancelled preview (null) and validates proposed active or revoked packages", async () => {
    const port = createWorkbenchTeamPort();

    invoke.mockResolvedValueOnce(null);
    await expect(port.preview(SCOPE)).resolves.toBeNull();
    expect(invoke).toHaveBeenLastCalledWith("preview_team_package", {
      scope: SCOPE,
    });

    const activePreview = makePreview();
    invoke.mockResolvedValueOnce(activePreview);
    await expect(port.preview(SCOPE)).resolves.toEqual(activePreview);

    const revokedPreview = makePreview({
      firstTrust: false,
      proposed: makeActiveTeam({ state: "revoked", rules: [], bans: [] }),
    });
    invoke.mockResolvedValueOnce(revokedPreview);
    await expect(port.preview(SCOPE)).resolves.toEqual(revokedPreview);

    for (const badPreview of [
      makePreview({ scope: OTHER_SCOPE }),
      makePreview({ proposed: makeActiveTeam({ scope: OTHER_SCOPE }) }),
      makePreview({ proposed: makeEmptyTeam() }),
      makePreview({ proposed: makeActiveTeam({ state: "expired" }) }),
      makePreview({ proposed: makeActiveTeam({ state: "pending" }) }),
    ]) {
      invoke.mockResolvedValueOnce(badPreview);
      await expect(port.preview(SCOPE)).rejects.toThrow("invalid_result");
    }
  });

  it("normalizes uppercase fingerprint on accept and verifies returned team binding", async () => {
    const port = createWorkbenchTeamPort();
    const accepted = makeActiveTeam();

    invoke.mockResolvedValueOnce(accepted);
    await expect(
      port.accept(SCOPE, { token: TOKEN, fingerprint: "A".repeat(64) }),
    ).resolves.toEqual(accepted);
    expect(invoke).toHaveBeenLastCalledWith("accept_team_package", {
      scope: SCOPE,
      request: { token: TOKEN, fingerprint: FINGERPRINT },
    });

    await expect(
      port.accept(SCOPE, { token: "bad", fingerprint: FINGERPRINT }),
    ).rejects.toThrow("unsafe_input");
    await expect(
      port.accept(SCOPE, { token: TOKEN, fingerprint: ` ${FINGERPRINT} ` }),
    ).rejects.toThrow("unsafe_input");

    for (const badReply of [
      makeEmptyTeam(),
      makeActiveTeam({ scope: OTHER_SCOPE }),
      makeActiveTeam({ fingerprint: "b".repeat(64) }),
    ]) {
      invoke.mockResolvedValueOnce(badReply);
      await expect(
        port.accept(SCOPE, { token: TOKEN, fingerprint: FINGERPRINT }),
      ).rejects.toThrow("invalid_result");
    }
  });

  it("enforces explicitConsent on revoke and verifies revoked/pending readback", async () => {
    const port = createWorkbenchTeamPort();
    const revoked = makeActiveTeam({
      state: "revoked",
      generation: 3,
      rules: [],
      bans: [],
    });

    invoke.mockResolvedValueOnce(revoked);
    await expect(
      port.revoke(SCOPE, {
        organizationId: ORG_ID,
        generation: 2,
        explicitConsent: true,
      }),
    ).resolves.toEqual(revoked);
    expect(invoke).toHaveBeenLastCalledWith("revoke_workbench_team", {
      scope: SCOPE,
      request: {
        organizationId: ORG_ID,
        generation: 2,
        explicitConsent: true,
      },
    });

    const pending = makeActiveTeam({
      state: "pending",
      generation: 2,
      rules: [],
      drift: "unknown",
    });
    invoke.mockResolvedValueOnce(pending);
    await expect(
      port.revoke(SCOPE, {
        organizationId: ORG_ID,
        generation: 2,
        explicitConsent: true,
      }),
    ).resolves.toEqual(pending);

    await expect(
      port.revoke(SCOPE, {
        organizationId: ORG_ID,
        generation: 0,
        explicitConsent: true,
      }),
    ).rejects.toThrow("unsafe_input");
    await expect(
      port.revoke(SCOPE, {
        organizationId: ORG_ID,
        generation: 2,
        explicitConsent: false as unknown as true,
      }),
    ).rejects.toThrow("unsafe_input");

    for (const badReply of [
      makeActiveTeam(),
      makeEmptyTeam(),
      makeActiveTeam({ state: "revoked", organizationId: OTHER_ORG_ID }),
      makeActiveTeam({ state: "revoked", generation: 1 }),
    ]) {
      invoke.mockResolvedValueOnce(badReply);
      await expect(
        port.revoke(SCOPE, {
          organizationId: ORG_ID,
          generation: 2,
          explicitConsent: true,
        }),
      ).rejects.toThrow("invalid_result");
    }
  });

  it("maps native errors to closed codes without leaking raw exception text", async () => {
    const port = createWorkbenchTeamPort();

    invoke.mockRejectedValueOnce(new Error("private-fixture-secret"));
    await expect(port.read(SCOPE)).rejects.toThrow("storage");

    invoke.mockRejectedValueOnce(new Error("private-fixture-secret"));
    await expect(port.preview(SCOPE)).rejects.toThrow("unavailable");

    invoke.mockRejectedValueOnce(new Error("private-fixture-secret"));
    const acceptErr = await port
      .accept(SCOPE, { token: TOKEN, fingerprint: FINGERPRINT })
      .catch((error: unknown) => error);
    expect(acceptErr).toBeInstanceOf(Error);
    expect((acceptErr as Error).message).toBe("pending_verification");
    expect((acceptErr as Error).message).not.toContain(
      "private-fixture-secret",
    );

    invoke.mockRejectedValueOnce({ code: "fingerprint_mismatch" });
    await expect(
      port.accept(SCOPE, { token: TOKEN, fingerprint: FINGERPRINT }),
    ).rejects.toThrow("fingerprint_mismatch");

    invoke.mockRejectedValueOnce(new Error("private-fixture-secret"));
    await expect(
      port.revoke(SCOPE, {
        organizationId: ORG_ID,
        generation: 2,
        explicitConsent: true,
      }),
    ).rejects.toThrow("pending_verification");
  });
});
