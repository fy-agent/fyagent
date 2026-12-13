import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  CredentialVaultPortError,
  type CredentialVaultStatus,
} from "@/shared/features/credential-vault";
import {
  NATIVE_ONLY_ERROR,
  createBrowserFeaturePorts,
} from "@/shared/platform/browser/features";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const VALID_UUID = "123e4567-e89b-42d3-a456-426614174000";

function validStatus(): CredentialVaultStatus {
  return {
    native: "ready",
    vault: {
      state: "unlocked",
      revision: 4,
      epoch: 1,
      entries: 2,
      retryAfterSeconds: 0,
      idleSeconds: 900,
    },
    wrappingRevision: 1,
    hasSession: false,
    connections: [
      {
        providerId: "prov-1",
        name: "Codex API",
        storage: "localVault",
        canMigrate: true,
      },
    ],
    reset: null,
    pendingMigration: null,
  };
}

describe("CredentialVault native and browser ports", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("holds a temporary key only in the native process for the chosen endpoint", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const vault = createTauriFeaturePorts().credentialVault;
    const request = {
      kind: "sessionOnly" as const,
      expectedTrialRevision: "2123f456-e89b-42d3-a456-426614174000",
      operationId: VALID_UUID,
      baseUrl: "https://gateway.example.test/v1",
      apiKey: "key-fixture",
    };
    invoke.mockResolvedValueOnce({
      ...validStatus(),
      hasSession: true,
      trialRevision: request.expectedTrialRevision,
    });
    await expect(vault.perform(request)).resolves.toMatchObject({
      hasSession: true,
      trialRevision: request.expectedTrialRevision,
    });
    expect(invoke).toHaveBeenCalledWith("manage_credential_vault", { request });
    await expect(
      vault.perform({ ...request, expectedTrialRevision: "" }),
    ).rejects.toMatchObject({ code: "invalid_input" });
    await expect(vault.perform({ ...request, apiKey: " " })).rejects.toThrow();
    await expect(
      vault.perform({ ...request, refreshToken: "illegal" } as never),
    ).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("preserves the trial identity on cleanup and never downgrades malformed ids to a manual clear", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const vault = createTauriFeaturePorts().credentialVault;
    const request = {
      kind: "clearSession" as const,
      expectedOperationId: VALID_UUID,
    };
    invoke.mockResolvedValue(validStatus());
    await vault.perform(request);
    expect(invoke).toHaveBeenLastCalledWith("manage_credential_vault", {
      request,
    });
    for (const expectedOperationId of [
      null,
      undefined,
      "",
      VALID_UUID.toUpperCase(),
    ]) {
      await expect(
        vault.perform({ ...request, expectedOperationId } as never),
      ).rejects.toMatchObject({ code: "invalid_input" });
    }
    await vault.perform({ kind: "clearSession" });
    expect(invoke).toHaveBeenLastCalledWith("manage_credential_vault", {
      request: { kind: "clearSession" },
    });
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("validates saveOnly strictly using assertUpsertRequest and invokes manage_credential_vault", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const vault = createTauriFeaturePorts().credentialVault;
    const action = {
      kind: "saveOnly" as const,
      operationId: VALID_UUID,
      revision: 4,
      request: {
        name: "FyAgent Codex",
        baseUrl: "https://gateway.example.test/v1",
        apiKey: "local-copy-fixture",
        modelId: "gpt-5",
        protocol: "responses" as const,
      },
    };
    const expected = {
      ...validStatus(),
      connections: [
        {
          providerId: `local-${VALID_UUID}`,
          name: "FyAgent Codex",
          storage: "localVault" as const,
          canMigrate: false,
        },
      ],
    };
    invoke.mockResolvedValueOnce(expected);

    await expect(vault.perform(action)).resolves.toEqual(expected);
    expect(invoke).toHaveBeenCalledWith("manage_credential_vault", {
      request: action,
    });

    await expect(
      vault.perform({
        ...action,
        request: { ...action.request, apiKey: "" },
      }),
    ).rejects.toMatchObject({
      name: "CredentialVaultPortError",
      code: "invalid_input",
    });
    await expect(
      vault.perform({
        ...action,
        request: { ...action.request, extraField: "nope" } as never,
      }),
    ).rejects.toMatchObject({
      name: "CredentialVaultPortError",
      code: "invalid_input",
    });
    await expect(
      vault.perform({ ...action, refreshToken: "forbidden" } as never),
    ).rejects.toMatchObject({
      name: "CredentialVaultPortError",
      code: "invalid_input",
    });
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("invokes get_credential_vault_status and parses strict status", async () => {
    const expected = validStatus();
    invoke.mockResolvedValueOnce(expected);

    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    const result = await ports.credentialVault.status();

    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("get_credential_vault_status");
    expect(result).toEqual(expected);
  });

  it("validates action and invokes manage_credential_vault with { request }", async () => {
    const expected = validStatus();
    invoke.mockResolvedValueOnce(expected);

    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    const request = {
      kind: "migrate" as const,
      operationId: VALID_UUID,
      revision: 4,
      providerId: "prov-1",
    };

    const result = await ports.credentialVault.perform(request);

    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("manage_credential_vault", { request });
    expect(result).toEqual(expected);
  });

  it("rejects invalid actions before calling native invoke", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();

    await expect(
      ports.credentialVault.perform({
        kind: "create",
        operationId: VALID_UUID,
        revision: 0,
        passphrase: "short",
        riskAcknowledged: true,
      }),
    ).rejects.toMatchObject({
      name: "CredentialVaultPortError",
      code: "passphrase_too_short",
    });

    await expect(
      ports.credentialVault.perform({
        kind: "setIdle",
        seconds: 30,
      }),
    ).rejects.toMatchObject({
      name: "CredentialVaultPortError",
      code: "invalid_input",
    });

    expect(invoke).not.toHaveBeenCalled();
  });

  it("rejects unknown fields or unknown states from native status response without leaking raw details", async () => {
    invoke.mockResolvedValueOnce({
      ...validStatus(),
      unexpectedDebugField: "secret-leak",
    });

    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();

    let caught: unknown;
    try {
      await ports.credentialVault.status();
    } catch (error) {
      caught = error;
    }

    expect(caught).toBeInstanceOf(CredentialVaultPortError);
    expect((caught as CredentialVaultPortError).code).toBe("unknown");
    expect((caught as Error).message).not.toContain("secret-leak");
  });

  it("maps native closed snake_case errors and scrubs raw backend error messages", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();

    invoke.mockRejectedValueOnce("wrong_passphrase");
    await expect(
      ports.credentialVault.perform({ kind: "unlock", passphrase: "wrong" }),
    ).rejects.toMatchObject({
      name: "CredentialVaultPortError",
      code: "wrong_passphrase",
    });

    invoke.mockRejectedValueOnce({ code: "wrap_key_missing" });
    await expect(ports.credentialVault.status()).rejects.toMatchObject({
      name: "CredentialVaultPortError",
      code: "wrap_key_missing",
    });

    invoke.mockRejectedValueOnce(
      "OSStatus -25300 internal keychain path /Users/alice/Library/Keychains",
    );
    let rawCaught: unknown;
    try {
      await ports.credentialVault.status();
    } catch (error) {
      rawCaught = error;
    }
    expect(rawCaught).toBeInstanceOf(CredentialVaultPortError);
    expect((rawCaught as CredentialVaultPortError).code).toBe("unknown");
    expect((rawCaught as Error).message).not.toContain("OSStatus");
    expect((rawCaught as Error).message).not.toContain("/Users/alice");
  });

  it("disables credentialVault in browser feature ports", async () => {
    const ports = createBrowserFeaturePorts();

    await expect(ports.credentialVault.status()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      ports.credentialVault.perform({ kind: "lock" }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
  });
});
