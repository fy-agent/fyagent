import { describe, expect, it } from "vitest";

import {
  CREDENTIAL_VAULT_ERROR_CODES,
  CredentialVaultPortError,
  assertCredentialVaultAction,
  assertUpsertRequest,
  classifyCredentialVaultError,
  createCredentialVaultOperationId,
  credentialVaultErrorNotice,
  isLowercaseUuidV4,
  parseCredentialVaultStatus,
  type CredentialVaultAction,
  type CredentialVaultStatus,
} from "@/shared/features/credential-vault";
import { NATIVE_ONLY_ERROR } from "@/shared/platform/browser/features";

const VALID_UUID = "123e4567-e89b-42d3-a456-426614174000";

function makeStatus(
  overrides: Partial<CredentialVaultStatus> = {},
): CredentialVaultStatus {
  return {
    native: "unavailable",
    vault: {
      state: "locked",
      revision: 3,
      epoch: 1,
      entries: 2,
      retryAfterSeconds: 0,
      idleSeconds: 900,
    },
    wrappingRevision: null,
    hasSession: false,
    connections: [
      {
        providerId: "prov-claude-1",
        name: "主力 Claude",
        storage: "localVault",
        canMigrate: true,
      },
    ],
    reset: null,
    pendingMigration: null,
    ...overrides,
  };
}

describe("credential-vault contract parsing and validation", () => {
  it("parses valid CredentialVaultStatus snapshots across all closed enums", () => {
    for (const native of [
      "ready",
      "unavailable",
      "locked",
      "denied",
      "missing",
    ] as const) {
      for (const state of [
        "absent",
        "locked",
        "unlocked",
        "cooldown",
      ] as const) {
        const input = makeStatus({
          native,
          vault: {
            state,
            revision: 7,
            epoch: 2,
            entries: state === "absent" ? 0 : 4,
            retryAfterSeconds: state === "cooldown" ? 45 : 0,
            idleSeconds: 900,
          },
          wrappingRevision: native === "ready" ? 2 : null,
          hasSession: true,
          connections: [
            {
              providerId: "p1",
              name: "Conn Native",
              storage: "native",
              canMigrate: false,
            },
            {
              providerId: "p2",
              name: "Conn Vault",
              storage: "localVault",
              canMigrate: true,
            },
            {
              providerId: "p3",
              name: "Conn Wrapped",
              storage: "wrapped",
              canMigrate: false,
            },
          ],
          reset: {
            confirmationId: "reset-confirm-1",
            expectedRevision: 7,
            providerIds: ["p2"],
            headers: 3,
            unmatched: 1,
          },
          pendingMigration: {
            providerId: "p2",
            revision: 7,
            operationId: VALID_UUID,
          },
        });
        const parsed = parseCredentialVaultStatus(input);
        expect(parsed).toEqual(input);
        expect(parsed).not.toBe(input);
        expect(parsed.connections).not.toBe(input.connections);
      }
    }
  });

  it("allows a legacy overview but only accepts a canonical trial revision when present", () => {
    const status = makeStatus();
    expect(parseCredentialVaultStatus(status)).not.toHaveProperty(
      "trialRevision",
    );
    expect(
      parseCredentialVaultStatus({ ...status, trialRevision: VALID_UUID }),
    ).toMatchObject({ trialRevision: VALID_UUID });
    for (const trialRevision of [
      null,
      undefined,
      0,
      "",
      VALID_UUID.toUpperCase(),
    ]) {
      expect(() =>
        parseCredentialVaultStatus({ ...status, trialRevision }),
      ).toThrow(CredentialVaultPortError);
    }
  });

  it("strictly rejects unknown fields, unknown enum states, and malformed values in status", () => {
    const base = makeStatus();

    const invalidPayloads: unknown[] = [
      null,
      undefined,
      "ok",
      [],
      { ...base, extraField: 1 },
      { ...base, native: "broken" },
      { ...base, vault: { ...base.vault, state: "open" } },
      { ...base, vault: { ...base.vault, extra: true } },
      { ...base, vault: { ...base.vault, revision: -1 } },
      { ...base, vault: { ...base.vault, revision: 1.5 } },
      { ...base, vault: { ...base.vault, epoch: Number.NaN } },
      { ...base, vault: { ...base.vault, entries: -2 } },
      { ...base, vault: { ...base.vault, retryAfterSeconds: -1 } },
      { ...base, vault: { ...base.vault, idleSeconds: -60 } },
      { ...base, wrappingRevision: -1 },
      { ...base, wrappingRevision: "1" },
      { ...base, hasSession: "yes" },
      {
        ...base,
        connections: [
          {
            providerId: "p1",
            name: "A",
            storage: "plaintext",
            canMigrate: false,
          },
        ],
      },
      {
        ...base,
        connections: [
          {
            providerId: "",
            name: "A",
            storage: "localVault",
            canMigrate: false,
          },
        ],
      },
      {
        ...base,
        connections: [
          {
            providerId: "p1",
            name: "A",
            storage: "localVault",
            canMigrate: false,
            secret: "leaked",
          },
        ],
      },
      {
        ...base,
        reset: {
          confirmationId: "",
          expectedRevision: 1,
          providerIds: [],
          headers: 0,
          unmatched: 0,
        },
      },
      {
        ...base,
        reset: {
          confirmationId: "c1",
          expectedRevision: 1,
          providerIds: ["p1"],
          headers: -1,
          unmatched: 0,
        },
      },
      {
        ...base,
        reset: {
          confirmationId: "c1",
          expectedRevision: 1,
          providerIds: ["p1"],
          headers: 0,
          unmatched: 0,
          extra: true,
        },
      },
      {
        ...base,
        pendingMigration: {
          providerId: "p1",
          revision: 1,
          operationId: VALID_UUID.toUpperCase(),
        },
      },
      {
        ...base,
        pendingMigration: {
          providerId: "p1",
          revision: 1,
          operationId: "123e4567-e89b-12d3-a456-426614174000", // v1, not v4
        },
      },
      {
        ...base,
        pendingMigration: {
          providerId: "p1",
          revision: 1,
          operationId: VALID_UUID,
          extra: 1,
        },
      },
    ];

    for (const payload of invalidPayloads) {
      expect(() => parseCredentialVaultStatus(payload)).toThrow(
        CredentialVaultPortError,
      );
    }
  });

  it("validates all CredentialVaultAction variants and rejects invalid payloads", () => {
    const validActions: CredentialVaultAction[] = [
      {
        kind: "create",
        operationId: VALID_UUID,
        revision: 0,
        passphrase: "correct horse battery staple",
        riskAcknowledged: true,
      },
      {
        kind: "changePassphrase",
        operationId: VALID_UUID,
        revision: 2,
        passphrase: "一二三四五六七八九十十一",
        riskAcknowledged: true,
      },
      { kind: "unlock", passphrase: "any-non-empty-passphrase" },
      { kind: "lock" },
      { kind: "clearSession" },
      { kind: "clearSession", expectedOperationId: VALID_UUID },
      { kind: "prepareReset" },
      { kind: "setIdle", seconds: 60 },
      { kind: "setIdle", seconds: 3600 },
      {
        kind: "reset",
        operationId: VALID_UUID,
        revision: 3,
        confirmationId: "reset-1",
        acknowledged: true,
      },
      {
        kind: "migrate",
        operationId: VALID_UUID,
        revision: 3,
        providerId: "prov-claude-1",
      },
      {
        kind: "sessionOnly",
        expectedTrialRevision: VALID_UUID,
        operationId: VALID_UUID,
        baseUrl: "https://gateway.example.test/v1",
        apiKey: "session-key-1",
      },
      {
        kind: "saveOnly",
        operationId: VALID_UUID,
        revision: 4,
        request: {
          name: "FyAgent Codex",
          baseUrl: "https://gateway.example.test/v1",
          apiKey: "save-only-key-1",
          modelId: "gpt-5",
          protocol: "responses",
          codexFeatures: { imageExtension: false, websockets: false },
        },
      },
    ];

    for (const action of validActions) {
      expect(assertCredentialVaultAction(action)).toEqual(action);
    }

    // Passphrase length < 12 -> passphrase_too_short
    try {
      assertCredentialVaultAction({
        kind: "create",
        operationId: VALID_UUID,
        revision: 0,
        passphrase: "short-11-ch",
        riskAcknowledged: true,
      });
      expect.unreachable();
    } catch (error) {
      expect(error).toBeInstanceOf(CredentialVaultPortError);
      expect((error as CredentialVaultPortError).code).toBe(
        "passphrase_too_short",
      );
    }

    // Missing risk acknowledgement -> confirmation_required
    try {
      assertCredentialVaultAction({
        kind: "changePassphrase",
        operationId: VALID_UUID,
        revision: 1,
        passphrase: "long-enough-passphrase-123",
        riskAcknowledged: false,
      });
      expect.unreachable();
    } catch (error) {
      expect(error).toBeInstanceOf(CredentialVaultPortError);
      expect((error as CredentialVaultPortError).code).toBe(
        "confirmation_required",
      );
    }

    // Reset without acknowledged: true -> confirmation_required
    try {
      assertCredentialVaultAction({
        kind: "reset",
        operationId: VALID_UUID,
        revision: 1,
        confirmationId: "reset-1",
        acknowledged: false,
      });
      expect.unreachable();
    } catch (error) {
      expect(error).toBeInstanceOf(CredentialVaultPortError);
      expect((error as CredentialVaultPortError).code).toBe(
        "confirmation_required",
      );
    }

    const invalidInputs: unknown[] = [
      null,
      { kind: "unknown_kind" },
      { kind: "lock", extra: true },
      { kind: "unlock", passphrase: "" },
      { kind: "setIdle", seconds: 59 },
      { kind: "setIdle", seconds: 3601 },
      { kind: "setIdle", seconds: 90.5 },
      {
        kind: "create",
        operationId: VALID_UUID.toUpperCase(),
        revision: 0,
        passphrase: "long-enough-passphrase",
        riskAcknowledged: true,
      },
      {
        kind: "create",
        operationId: VALID_UUID,
        revision: 0,
        passphrase: "long-enough-passphrase",
        riskAcknowledged: true,
        extra: "nope",
      },
      {
        kind: "migrate",
        operationId: "not-a-uuid",
        revision: 1,
        providerId: "p1",
      },
      {
        kind: "migrate",
        operationId: VALID_UUID,
        revision: 1,
        providerId: "   ",
      },
      {
        kind: "sessionOnly",
        expectedTrialRevision: VALID_UUID,
        baseUrl: "https://gateway.example.test/v1",
        apiKey: "session-key-1",
      },
      {
        kind: "sessionOnly",
        expectedTrialRevision: VALID_UUID,
        operationId: VALID_UUID.toUpperCase(),
        baseUrl: "https://gateway.example.test/v1",
        apiKey: "session-key-1",
      },
      {
        kind: "sessionOnly",
        operationId: VALID_UUID,
        baseUrl: "https://gateway.example.test/v1",
        apiKey: "session-key-1",
      },
      {
        kind: "sessionOnly",
        operationId: VALID_UUID,
        expectedTrialRevision: VALID_UUID.toUpperCase(),
        baseUrl: "https://gateway.example.test/v1",
        apiKey: "session-key-1",
      },
      { kind: "clearSession", expectedOperationId: null },
      { kind: "clearSession", operationId: VALID_UUID },
      {
        kind: "sessionOnly",
        expectedTrialRevision: VALID_UUID,
        operationId: VALID_UUID,
        baseUrl: "ftp://invalid.example/v1",
        apiKey: "session-key-1",
      },
      {
        kind: "sessionOnly",
        expectedTrialRevision: VALID_UUID,
        operationId: VALID_UUID,
        baseUrl: "https://user:pass@gateway.example.test/v1",
        apiKey: "session-key-1",
      },
      {
        kind: "sessionOnly",
        expectedTrialRevision: VALID_UUID,
        operationId: VALID_UUID,
        baseUrl: "https://gateway.example.test/v1",
        apiKey: "session-key-1",
        extra: true,
      },
      {
        kind: "saveOnly",
        operationId: VALID_UUID,
        revision: 4,
        request: {
          name: "FyAgent Codex",
          baseUrl: "https://gateway.example.test/v1",
          apiKey: "",
          modelId: "gpt-5",
        },
      },
      {
        kind: "saveOnly",
        operationId: VALID_UUID,
        revision: 4,
        request: {
          name: "FyAgent Codex",
          baseUrl: "https://gateway.example.test/v1",
          apiKey: "save-only-key-1",
          modelId: "gpt-5",
          extraField: "forbidden",
        },
      },
      {
        kind: "saveOnly",
        operationId: VALID_UUID,
        revision: 4,
        request: {
          name: "FyAgent Codex",
          baseUrl: "https://gateway.example.test/v1",
          apiKey: "save-only-key-1",
          modelId: "gpt-5",
          codexFeatures: { imageExtension: false, extra: true },
        },
      },
      {
        kind: "saveOnly",
        operationId: VALID_UUID,
        revision: 4,
        request: {
          name: "FyAgent Codex",
          baseUrl: "https://gateway.example.test/v1",
          apiKey: "save-only-key-1",
          modelId: "gpt-5",
          protocol: "chat",
          codexFeatures: { websockets: true },
        },
      },
      {
        kind: "saveOnly",
        operationId: VALID_UUID,
        revision: 4,
        extra: "forbidden",
        request: {
          name: "FyAgent Codex",
          baseUrl: "https://gateway.example.test/v1",
          apiKey: "save-only-key-1",
          modelId: "gpt-5",
        },
      },
    ];

    for (const invalid of invalidInputs) {
      expect(() => assertCredentialVaultAction(invalid)).toThrow(
        CredentialVaultPortError,
      );
    }

    expect(
      assertUpsertRequest({
        name: "Gateway",
        baseUrl: "https://gateway.example.test/v1",
        apiKey: "",
        modelId: "gpt-5",
      }),
    ).toEqual({
      name: "Gateway",
      baseUrl: "https://gateway.example.test/v1",
      apiKey: "",
      modelId: "gpt-5",
    });
    expect(() =>
      assertUpsertRequest({
        name: "Gateway",
        baseUrl: "https://gateway.example.test/v1",
        apiKey: "k",
        modelId: "gpt-5",
        codexFeatures: { unknownFlag: true } as never,
      }),
    ).toThrow("Change Plan upsert request is invalid");
  });

  it("generates lowercase RFC 4122 UUID v4 operation IDs", () => {
    const id = createCredentialVaultOperationId();
    expect(id).toBe(id.toLowerCase());
    expect(isLowercaseUuidV4(id)).toBe(true);
    expect(isLowercaseUuidV4(id.toUpperCase())).toBe(false);
    expect(isLowercaseUuidV4("123e4567-e89b-12d3-a456-426614174000")).toBe(
      false,
    );
  });

  it("exposes the exact 20 closed snake_case error codes and never leaks raw exception strings", () => {
    expect(CREDENTIAL_VAULT_ERROR_CODES).toEqual([
      "invalid_input",
      "forbidden_purpose",
      "confirmation_required",
      "passphrase_too_short",
      "wrong_passphrase",
      "cooldown",
      "locked",
      "already_exists",
      "missing",
      "stale",
      "integrity",
      "storage",
      "busy",
      "native_locked",
      "native_denied",
      "native_missing",
      "native_unavailable",
      "session_disk_forbidden",
      "wrap_key_missing",
      "migration_pending",
    ]);

    for (const code of CREDENTIAL_VAULT_ERROR_CODES) {
      expect(classifyCredentialVaultError(code)).toBe(code);
      expect(classifyCredentialVaultError({ code })).toBe(code);
      expect(classifyCredentialVaultError(JSON.stringify({ code }))).toBe(code);
      expect(
        classifyCredentialVaultError(new CredentialVaultPortError(code)),
      ).toBe(code);
      const notice = credentialVaultErrorNotice(code);
      expect(notice.title.length).toBeGreaterThan(0);
      expect(notice.description.length).toBeGreaterThan(0);
      expect(notice.title).not.toContain(code);
      expect(notice.description).not.toContain(code);
    }

    expect(classifyCredentialVaultError(new Error(NATIVE_ONLY_ERROR))).toBe(
      "native_only",
    );

    const rawSecretLeak =
      "Keychain SQLite panic: /Users/alice/secret.db sk-live-secret123";
    expect(classifyCredentialVaultError(rawSecretLeak)).toBe("unknown");
    expect(classifyCredentialVaultError(new Error(rawSecretLeak))).toBe(
      "unknown",
    );
    const fallbackNotice = credentialVaultErrorNotice(
      classifyCredentialVaultError(rawSecretLeak),
    );
    expect(fallbackNotice.title).not.toContain("SQLite");
    expect(fallbackNotice.description).not.toContain("sk-live");
  });
});
