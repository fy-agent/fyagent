import { beforeEach, describe, expect, it, vi } from "vitest";

import type {
  ToolCatalogBudget,
  ToolCatalogProbeReport,
  ToolCatalogResponse,
} from "@/shared/features/tool-catalog";
import { createToolCatalogPort } from "@/shared/platform/tauri/feature-ports/toolCatalog";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const SCOPE_ID = "123e4567-e89b-12d3-a456-426614174000";
const OTHER_SCOPE_ID = "223e4567-e89b-12d3-a456-426614174000";
const TOKEN_ID = "323e4567-e89b-12d3-a456-426614174000";
const SERVER_ID = "local-docs-mcp";

function sampleReport(
  overrides: Partial<ToolCatalogProbeReport> = {},
): ToolCatalogProbeReport {
  return {
    targetId: SERVER_ID,
    sourceDigest: "a".repeat(64),
    toolNamesDigest: "b".repeat(64),
    toolCount: 4,
    paginationComplete: true,
    schemaDigest: "c".repeat(64),
    estimatedTokens: 1200,
    schemaBytes: 1200,
    estimatorVersion: "mcp-utf8-byte-upper-v1",
    verifiedAt: 1764000000000,
    unknownReason: null,
    ...overrides,
  };
}

function sampleBudget(
  overrides: Partial<ToolCatalogBudget> = {},
): ToolCatalogBudget {
  return {
    single: 1200,
    project: {
      estimatedTokens: 2400,
      limit: 10000,
      status: "within",
    },
    global: {
      estimatedTokens: 4800,
      limit: 20000,
      status: "within",
    },
    ...overrides,
  };
}

function sampleResponse(
  overrides: Partial<ToolCatalogResponse> = {},
): ToolCatalogResponse {
  return {
    scope: SCOPE_ID,
    serverId: SERVER_ID,
    token: TOKEN_ID,
    sourceKind: "http",
    supportsCatalog: true,
    destination: "https://catalog.example.org",
    state: "verified",
    report: sampleReport(),
    budget: sampleBudget(),
    ...overrides,
  };
}

describe("Tauri tool catalog port", () => {
  beforeEach(() => invoke.mockReset());

  it("calls read_tool_catalog and probe_tool_catalog with exact closed payloads", async () => {
    const port = createToolCatalogPort();
    const readPayload = sampleResponse();
    invoke.mockResolvedValueOnce(readPayload);

    await expect(port.read(SCOPE_ID, SERVER_ID)).resolves.toEqual(readPayload);
    expect(invoke).toHaveBeenLastCalledWith("read_tool_catalog", {
      scope: SCOPE_ID,
      serverId: SERVER_ID,
    });

    const probePayload = sampleResponse({
      token: null,
      budget: sampleBudget({
        single: 8000,
        project: {
          estimatedTokens: 8000,
          limit: 10000,
          status: "warning",
        },
        global: {
          estimatedTokens: 20000,
          limit: 20000,
          status: "requires_confirmation",
        },
      }),
    });
    invoke.mockResolvedValueOnce(probePayload);

    await expect(
      port.probe(SCOPE_ID, {
        serverId: SERVER_ID,
        token: TOKEN_ID,
        explicitConsent: true,
      }),
    ).resolves.toEqual(probePayload);
    expect(invoke).toHaveBeenLastCalledWith("probe_tool_catalog", {
      scope: SCOPE_ID,
      request: {
        serverId: SERVER_ID,
        token: TOKEN_ID,
        explicitConsent: true,
      },
    });
  });

  it("accepts genuinely verified empty catalogs and unknown failure reports", async () => {
    const port = createToolCatalogPort();

    const emptyCatalog = sampleResponse({
      report: sampleReport({
        toolCount: 0,
        estimatedTokens: 0,
        schemaBytes: 2,
      }),
      budget: sampleBudget({
        single: 0,
        project: { estimatedTokens: 0, limit: 10000, status: "within" },
        global: { estimatedTokens: 0, limit: 20000, status: "within" },
      }),
    });
    invoke.mockResolvedValueOnce(emptyCatalog);
    await expect(port.read(SCOPE_ID, SERVER_ID)).resolves.toEqual(emptyCatalog);

    const unknownReport = sampleResponse({
      state: "unknown",
      report: sampleReport({
        toolNamesDigest: null,
        toolCount: null,
        paginationComplete: false,
        schemaDigest: null,
        estimatedTokens: null,
        schemaBytes: null,
        unknownReason: "timeout",
      }),
      budget: sampleBudget({
        single: null,
        project: { estimatedTokens: null, limit: 10000, status: "unknown" },
        global: { estimatedTokens: null, limit: 20000, status: "unknown" },
      }),
    });
    invoke.mockResolvedValueOnce(unknownReport);
    await expect(port.read(SCOPE_ID, SERVER_ID)).resolves.toEqual(
      unknownReport,
    );
  });

  it("rejects malformed scope, serverId, token, or missing explicitConsent before IPC", async () => {
    const port = createToolCatalogPort();

    await expect(port.read("not-a-uuid", SERVER_ID)).rejects.toThrow(
      "Tool catalog request is invalid",
    );
    await expect(port.read(SCOPE_ID, " leading-space")).rejects.toThrow(
      "Tool catalog request is invalid",
    );
    await expect(port.read(SCOPE_ID, "bad\nid")).rejects.toThrow(
      "Tool catalog request is invalid",
    );
    await expect(
      port.probe(SCOPE_ID, {
        serverId: SERVER_ID,
        token: "not-a-uuid",
        explicitConsent: true,
      }),
    ).rejects.toThrow("Tool catalog request is invalid");
    await expect(
      port.probe(SCOPE_ID, {
        serverId: SERVER_ID,
        token: TOKEN_ID,
        explicitConsent: false as unknown as true,
      }),
    ).rejects.toThrow("Tool catalog request is invalid");

    expect(invoke).not.toHaveBeenCalled();
  });

  it("rejects mismatched scope/serverId/targetId, excess fields, and invalid budget or token invariants", async () => {
    const port = createToolCatalogPort();

    // Mismatched scope
    invoke.mockResolvedValueOnce(sampleResponse({ scope: OTHER_SCOPE_ID }));
    await expect(port.read(SCOPE_ID, SERVER_ID)).rejects.toThrow(
      "Tool catalog is unavailable",
    );

    // Mismatched serverId
    invoke.mockResolvedValueOnce(sampleResponse({ serverId: "other-server" }));
    await expect(port.read(SCOPE_ID, SERVER_ID)).rejects.toThrow(
      "Tool catalog is unavailable",
    );

    // Mismatched report.targetId
    invoke.mockResolvedValueOnce(
      sampleResponse({ report: sampleReport({ targetId: "other-server" }) }),
    );
    await expect(port.read(SCOPE_ID, SERVER_ID)).rejects.toThrow(
      "Tool catalog is unavailable",
    );

    // Token issued when supportsCatalog is false
    invoke.mockResolvedValueOnce(
      sampleResponse({
        supportsCatalog: false,
        destination: null,
        sourceKind: "stdio",
        token: TOKEN_ID,
        state: "unverified",
        report: null,
        budget: sampleBudget({
          single: null,
          project: { estimatedTokens: null, limit: 10000, status: "unknown" },
          global: { estimatedTokens: null, limit: 20000, status: "unknown" },
        }),
      }),
    );
    await expect(port.read(SCOPE_ID, SERVER_ID)).rejects.toThrow(
      "Tool catalog is unavailable",
    );

    // Expired state must have single=null
    invoke.mockResolvedValueOnce(
      sampleResponse({
        state: "expired",
        budget: sampleBudget({ single: 1200 }),
      }),
    );
    await expect(port.read(SCOPE_ID, SERVER_ID)).rejects.toThrow(
      "Tool catalog is unavailable",
    );

    // Unknown budget tokens must never be labeled within
    invoke.mockResolvedValueOnce(
      sampleResponse({
        state: "unknown",
        report: null,
        budget: sampleBudget({
          single: null,
          project: { estimatedTokens: null, limit: 10000, status: "within" },
          global: { estimatedTokens: null, limit: 20000, status: "unknown" },
        }),
      }),
    );
    await expect(port.read(SCOPE_ID, SERVER_ID)).rejects.toThrow(
      "Tool catalog is unavailable",
    );

    // Excess response field
    invoke.mockResolvedValueOnce({
      ...sampleResponse(),
      rawConfig: { url: "http://127.0.0.1:8080/mcp" },
    });
    await expect(port.read(SCOPE_ID, SERVER_ID)).rejects.toThrow(
      "Tool catalog is unavailable",
    );

    // Unknown enum value
    invoke.mockResolvedValueOnce({
      ...sampleResponse(),
      sourceKind: "grpc",
    });
    await expect(port.read(SCOPE_ID, SERVER_ID)).rejects.toThrow(
      "Tool catalog is unavailable",
    );

    // Threshold contradiction (100% cannot claim within)
    invoke.mockResolvedValueOnce(
      sampleResponse({
        budget: sampleBudget({
          project: { estimatedTokens: 10000, limit: 10000, status: "within" },
        }),
      }),
    );
    await expect(port.read(SCOPE_ID, SERVER_ID)).rejects.toThrow(
      "Tool catalog is unavailable",
    );
  });
});

describe("matrix catalog observations", () => {
  it("requests only the active scope, without probing or issuing per-server approval", async () => {
    invoke.mockReset().mockResolvedValue({
      scope: SCOPE_ID,
      entries: [
        { serverId: "a", state: "current" },
        { serverId: "b", state: "changed" },
        { serverId: "c", state: "unknown" },
      ],
    });
    const observed = await createToolCatalogPort().readDrift(SCOPE_ID);
    expect(observed).toEqual(
      new Map([
        ["a", "current"],
        ["b", "changed"],
        ["c", "unknown"],
      ]),
    );
    expect(invoke).toHaveBeenCalledExactlyOnceWith("read_tool_catalog_drift", {
      scope: SCOPE_ID,
    });
  });
  it.each([
    { scope: OTHER_SCOPE_ID, entries: [] },
    {
      scope: SCOPE_ID,
      entries: [
        { serverId: "a", state: "current" },
        { serverId: "a", state: "changed" },
      ],
    },
    {
      scope: SCOPE_ID,
      entries: [{ serverId: "a", state: "current", token: TOKEN_ID }],
    },
    { scope: SCOPE_ID, entries: [{ serverId: "a", state: "verified" }] },
    { scope: SCOPE_ID, entries: [{ serverId: "", state: "current" }] },
  ])(
    "rejects stale, malformed or excessive drift projections %#",
    async (value) => {
      invoke.mockReset().mockResolvedValue(value);
      await expect(
        createToolCatalogPort().readDrift(SCOPE_ID),
      ).rejects.toThrow();
    },
  );
});
