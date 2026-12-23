import { describe, expect, it } from "vitest";

import { parseChangePlan } from "@/shared/features/change-plans";
import {
  assertHeaderApply,
  assertHeaderDraft,
  MAX_HEADER_RULES,
  MAX_HEADER_VALUE_BYTES,
  normalizeHttpOrigin,
  parseHeaderError,
  parseHeaderPreview,
  parseHeaderSummary,
  type HeaderApply,
  type HeaderDraft,
  type HeaderPreview,
  type HeaderSummary,
} from "@/shared/features/provider-headers";
import {
  changePlanUpsertWire,
  changePlanWire,
  changePlanWorkBuddyWire,
} from "../fixtures/changePlans";

const VALID_OPERATION_ID = "12345678-1234-4234-8234-123456789abc";

const VALID_DRAFT: HeaderDraft = {
  target: "codex",
  providerId: "fyagent-v2-quick-setup-codex",
  expectedVersion: 2,
  rules: [
    {
      id: "hdr_team_id",
      name: "X-Team-Id",
      source: { kind: "literal", value: "team-alpha" },
    },
    {
      id: "hdr_gateway_auth",
      name: "X-Gateway-Auth",
      source: { kind: "credential", refId: "hc_01abc_99" },
      userMarkedSensitive: true,
    },
    {
      id: "hdr_env_token",
      name: "CF-Access-Client-Secret",
      source: { kind: "env", variable: "CF_SECRET" },
    },
  ],
  authorizedForOrigin: [
    { id: "hdr_gateway_auth", origin: "https://gateway.example.com" },
  ],
  credentialStore: "native",
};

const VALID_SUMMARY: HeaderSummary = {
  version: 2,
  origin: "https://gateway.example.com",
  rules: [
    {
      id: "hdr_team_id",
      name: "X-Team-Id",
      sensitive: false,
      source: { kind: "literal", value: "team-alpha" },
      state: "ready",
    },
    {
      id: "hdr_gateway_auth",
      name: "X-Gateway-Auth",
      sensitive: true,
      source: { kind: "credential", refId: "hc_01abc_99" },
      state: "ready",
    },
    {
      id: "hdr_env_token",
      name: "CF-Access-Client-Secret",
      sensitive: true,
      source: { kind: "env", variable: "CF_SECRET" },
      state: "missing",
    },
  ],
};

const VALID_PREVIEW: HeaderPreview = {
  previewId: "hpv_codex_01",
  expectedVersion: 2,
  origin: "https://gateway.example.com",
  client: "codex",
  file: "config.toml",
  added: ["X-Team-Id"],
  changed: ["X-Gateway-Auth"],
  removed: [],
  preserved: ["X-Custom-Handwritten"],
  plaintext: [{ id: "hdr_gateway_auth", name: "X-Gateway-Auth" }],
  externalRedirectRisk: true,
};

const VALID_APPLY: HeaderApply = {
  operationId: VALID_OPERATION_ID,
  previewId: VALID_PREVIEW.previewId,
  draft: VALID_DRAFT,
  plaintextConfirmedIds: ["hdr_gateway_auth"],
  externalRedirectRiskConfirmed: true,
};

describe("#502 provider header wire contracts", () => {
  describe("normalizeHttpOrigin", () => {
    it("normalizes HTTP(S) origins, lowercases host, omits default ports, and keeps custom ports", () => {
      expect(normalizeHttpOrigin("HTTPS://API.Example.COM:443/v1")).toBe(
        "https://api.example.com",
      );
      expect(normalizeHttpOrigin("http://LocalHost:80/openai/v1")).toBe(
        "http://localhost",
      );
      expect(normalizeHttpOrigin("https://gateway.example.com:8443/v1")).toBe(
        "https://gateway.example.com:8443",
      );
      expect(normalizeHttpOrigin("http://[::1]:8080/v1")).toBe(
        "http://[::1]:8080",
      );
    });

    it("rejects non-HTTP(S), embedded credentials, query, fragment, and empty strings", () => {
      for (const invalid of [
        "",
        "   ",
        "ftp://example.com",
        "https://user:pass@example.com/v1",
        "https://example.com/v1?a=1",
        "https://example.com/v1#hash",
        "not-a-url",
      ]) {
        expect(normalizeHttpOrigin(invalid)).toBeNull();
      }
    });
  });

  describe("assertHeaderDraft", () => {
    it("accepts valid drafts including empty rules deletion and localVault store", () => {
      expect(assertHeaderDraft(VALID_DRAFT)).toEqual(VALID_DRAFT);
      expect(
        assertHeaderDraft({
          target: "codex",
          providerId: "fyagent-v2-quick-setup-codex",
          expectedVersion: 0,
          rules: [],
          credentialStore: "localVault",
        }),
      ).toEqual({
        target: "codex",
        providerId: "fyagent-v2-quick-setup-codex",
        expectedVersion: 0,
        rules: [],
        credentialStore: "localVault",
      });
    });

    it("rejects invalid row IDs, >64 rows, control chars, >2480 byte values, non-hc_ refs, and excess keys", () => {
      const tooManyRules = Array.from(
        { length: MAX_HEADER_RULES + 1 },
        (_, i) => ({
          id: `row_${i}`,
          name: `X-Header-${i}`,
          source: { kind: "literal" as const, value: "ok" },
        }),
      );
      const overByteValue = "中".repeat(
        Math.ceil(MAX_HEADER_VALUE_BYTES / 3) + 1,
      );

      for (const invalid of [
        { ...VALID_DRAFT, extra: "nope" },
        { ...VALID_DRAFT, expectedVersion: -1 },
        { ...VALID_DRAFT, expectedVersion: 1.5 },
        { ...VALID_DRAFT, credentialStore: "customStore" },
        { ...VALID_DRAFT, rules: tooManyRules },
        {
          ...VALID_DRAFT,
          rules: [
            {
              id: "bad id with spaces",
              name: "X-A",
              source: { kind: "literal", value: "1" },
            },
          ],
        },
        {
          ...VALID_DRAFT,
          rules: [
            {
              id: "a".repeat(81),
              name: "X-A",
              source: { kind: "literal", value: "1" },
            },
          ],
        },
        {
          ...VALID_DRAFT,
          rules: [
            { id: "dup", name: "X-A", source: { kind: "literal", value: "1" } },
            { id: "dup", name: "X-B", source: { kind: "literal", value: "2" } },
          ],
        },
        {
          ...VALID_DRAFT,
          rules: [
            {
              id: "r1",
              name: "X-A\r\nInjected",
              source: { kind: "literal", value: "1" },
            },
          ],
        },
        {
          ...VALID_DRAFT,
          rules: [
            {
              id: "r1",
              name: "X-A",
              source: { kind: "literal", value: "" },
            },
          ],
        },
        {
          ...VALID_DRAFT,
          rules: [
            {
              id: "r1",
              name: "X-A",
              source: { kind: "literal", value: "abc\ndef" },
            },
          ],
        },
        {
          ...VALID_DRAFT,
          rules: [
            {
              id: "r1",
              name: "X-A",
              source: { kind: "literal", value: "abc\tdef" },
            },
          ],
        },
        {
          ...VALID_DRAFT,
          rules: [
            {
              id: "r1",
              name: "X-A",
              source: { kind: "literal", value: overByteValue },
            },
          ],
        },
        {
          ...VALID_DRAFT,
          rules: [
            {
              id: "r1",
              name: "X-Secret",
              source: { kind: "credential", refId: "sys_keychain_1" },
            },
          ],
        },
        {
          ...VALID_DRAFT,
          rules: [
            {
              id: "r1",
              name: "X-Secret",
              source: { kind: "credential", refId: "hc_ok", extra: 1 },
            },
          ],
        },
        {
          ...VALID_DRAFT,
          authorizedForOrigin: [
            {
              id: "hdr_gateway_auth",
              origin: "https://gateway.example.com:443",
            },
          ],
        },
        {
          ...VALID_DRAFT,
          authorizedForOrigin: [
            {
              id: "hdr_gateway_auth",
              origin: "https://gateway.example.com/v1",
            },
          ],
        },
      ]) {
        expect(() => assertHeaderDraft(invalid)).toThrow();
      }
    });
  });

  describe("parseHeaderSummary", () => {
    it("accepts valid summaries including empty unconfigured origin", () => {
      expect(parseHeaderSummary(VALID_SUMMARY)).toEqual(VALID_SUMMARY);
      expect(parseHeaderSummary({ version: 0, origin: "", rules: [] })).toEqual(
        { version: 0, origin: "", rules: [] },
      );
    });

    it("fails closed on sensitive literal readback, excess keys, or invalid state", () => {
      for (const invalid of [
        { ...VALID_SUMMARY, rawSecrets: [] },
        {
          ...VALID_SUMMARY,
          rules: [
            {
              id: "hdr_bad",
              name: "X-Secret",
              sensitive: true,
              source: { kind: "literal", value: "leaked-plaintext" },
              state: "ready",
            },
          ],
        },
        {
          ...VALID_SUMMARY,
          rules: [
            {
              ...VALID_SUMMARY.rules[0],
              state: "unknown_state",
            },
          ],
        },
        {
          ...VALID_SUMMARY,
          origin: "https://gateway.example.com:443",
        },
      ]) {
        expect(() => parseHeaderSummary(invalid)).toThrow();
      }
    });
  });

  describe("parseHeaderPreview", () => {
    it("accepts exact Codex config.toml preview without values or paths", () => {
      expect(parseHeaderPreview(VALID_PREVIEW)).toEqual(VALID_PREVIEW);
    });

    it("rejects excess keys (values/paths/hashes), non-codex client, non-config.toml file, or duplicate plaintext IDs", () => {
      for (const invalid of [
        { ...VALID_PREVIEW, filePath: "/Users/me/.codex/config.toml" },
        { ...VALID_PREVIEW, secretDigest: "abc" },
        { ...VALID_PREVIEW, client: "claude" },
        { ...VALID_PREVIEW, file: "settings.json" },
        {
          ...VALID_PREVIEW,
          plaintext: [{ id: "hdr_1", name: "X-Secret", value: "plain" }],
        },
        {
          ...VALID_PREVIEW,
          plaintext: [
            { id: "hdr_1", name: "X-A" },
            { id: "hdr_1", name: "X-B" },
          ],
        },
      ]) {
        expect(() => parseHeaderPreview(invalid)).toThrow();
      }
    });
  });

  describe("assertHeaderApply", () => {
    it("accepts valid lowercase UUIDv4 operationId and exact approval payload", () => {
      expect(assertHeaderApply(VALID_APPLY)).toEqual(VALID_APPLY);
    });

    it("rejects uppercase UUIDv4, non-UUIDv4, duplicate plaintextConfirmedIds, and excess keys", () => {
      for (const invalid of [
        { ...VALID_APPLY, operationId: VALID_OPERATION_ID.toUpperCase() },
        { ...VALID_APPLY, operationId: "not-a-uuid" },
        { ...VALID_APPLY, previewId: "" },
        { ...VALID_APPLY, plaintextConfirmedIds: ["hdr_1", "hdr_1"] },
        { ...VALID_APPLY, extra: true },
      ]) {
        expect(() => assertHeaderApply(invalid)).toThrow();
      }
    });
  });

  describe("parseHeaderError", () => {
    it("parses structured { code, rowId? } and closed header error strings without exposing raw messages", () => {
      expect(
        parseHeaderError({
          code: "origin_confirmation_required",
          rowId: "hdr_gateway_auth",
        }),
      ).toEqual({
        code: "origin_confirmation_required",
        rowId: "hdr_gateway_auth",
      });
      expect(parseHeaderError({ code: "preview_expired" })).toEqual({
        code: "preview_expired",
      });
      expect(parseHeaderError("unsupported_client")).toEqual({
        code: "unsupported_client",
      });
      expect(parseHeaderError("origin_confirmation_required")).toEqual({
        code: "origin_confirmation_required",
      });
      expect(parseHeaderError("preview_expired")).toEqual({
        code: "preview_expired",
      });
      expect(
        parseHeaderError(new Error("raw upstream body sk-secret-1234")),
      ).toBeNull();
      expect(
        parseHeaderError({
          code: "origin_confirmation_required",
          rowId: "../bad",
        }),
      ).toBeNull();
    });

    it("excludes ChangePlan credential and non-header plan error codes while preserving forward-compatible structured HeaderError objects", () => {
      for (const nonHeaderCode of [
        "credential_read_failed",
        "managed_binding_unavailable",
        "invalid_configuration",
        "missing_api_key",
        "secret_dependency_unavailable",
        "unsupported_operation",
        "invalid_target",
        "target_not_found",
        "target_already_current",
        "proxy_route_required",
        "invalid_digest",
        "expired",
        "consumed",
        "plan_not_found",
        "job_not_found",
        "internal",
      ] as const) {
        expect(parseHeaderError({ code: nonHeaderCode })).toBeNull();
        expect(
          parseHeaderError({ code: nonHeaderCode, rowId: "hdr_1" }),
        ).toBeNull();
        expect(
          parseHeaderError(JSON.stringify({ code: nonHeaderCode })),
        ).toBeNull();
        expect(
          parseHeaderError(new Error(JSON.stringify({ code: nonHeaderCode }))),
        ).toBeNull();
        expect(parseHeaderError(nonHeaderCode)).toBeNull();
      }

      // Overlapping header/plan codes remain valid HeaderError payloads
      expect(parseHeaderError({ code: "stale" })).toEqual({ code: "stale" });
      expect(parseHeaderError({ code: "repreview_required" })).toEqual({
        code: "repreview_required",
      });

      // Forward-compatible structured HeaderError objects (current Rust variants & future codes) continue to parse
      expect(parseHeaderError({ code: "invalid_input" })).toEqual({
        code: "invalid_input",
      });
      expect(
        parseHeaderError({
          code: "authentication_conflict",
          rowId: "hdr_gateway_auth",
        }),
      ).toEqual({
        code: "authentication_conflict",
        rowId: "hdr_gateway_auth",
      });
      expect(
        parseHeaderError({
          code: "future_header_policy_violation",
          rowId: "hdr_gateway_auth",
        }),
      ).toEqual({
        code: "future_header_policy_violation",
        rowId: "hdr_gateway_auth",
      });
      expect(
        parseHeaderError(
          JSON.stringify({ code: "future_header_policy_violation" }),
        ),
      ).toEqual({
        code: "future_header_policy_violation",
      });
      // Bare unknown string without structured object must remain null
      expect(parseHeaderError("future_header_policy_violation")).toBeNull();
    });
  });

  describe("parseChangePlan requestHeaderPreview integration", () => {
    it("parses codex upsert ChangePlan with optional requestHeaderPreview and preserves legacy plans", () => {
      expect(parseChangePlan(changePlanUpsertWire)).toEqual(
        changePlanUpsertWire,
      );
      expect(
        parseChangePlan({
          ...changePlanUpsertWire,
          requestHeaderPreview: VALID_PREVIEW,
        }),
      ).toEqual({
        ...changePlanUpsertWire,
        requestHeaderPreview: VALID_PREVIEW,
      });
      expect(
        parseChangePlan({
          ...changePlanUpsertWire,
          requestHeaderPreview: null,
        }),
      ).toEqual(changePlanUpsertWire);
    });

    it("rejects requestHeaderPreview on non-codex-upsert plans, malformed previews, and unrelated excess keys", () => {
      expect(() =>
        parseChangePlan({
          ...changePlanWire,
          requestHeaderPreview: VALID_PREVIEW,
        }),
      ).toThrow("Change Plan is unavailable");
      expect(() =>
        parseChangePlan({
          ...changePlanWorkBuddyWire,
          requestHeaderPreview: VALID_PREVIEW,
        }),
      ).toThrow("Change Plan is unavailable");
      expect(() =>
        parseChangePlan({
          ...changePlanUpsertWire,
          requestHeaderPreview: { ...VALID_PREVIEW, value: "secret" },
        }),
      ).toThrow("Change Plan is unavailable");
      expect(() =>
        parseChangePlan({
          ...changePlanUpsertWire,
          unexpectedField: true,
        }),
      ).toThrow("Change Plan is unavailable");
    });
  });
});
