import { invoke } from "@tauri-apps/api/core";

import {
  CredentialVaultPortError,
  assertCredentialVaultAction,
  classifyCredentialVaultError,
  parseCredentialVaultStatus,
  type CredentialVaultPort,
} from "../../../features/credential-vault";

async function runVaultCall(call: () => Promise<unknown>) {
  try {
    return parseCredentialVaultStatus(await call());
  } catch (error) {
    throw new CredentialVaultPortError(classifyCredentialVaultError(error));
  }
}

export function createCredentialVaultPort(): CredentialVaultPort {
  return {
    status: () =>
      runVaultCall(() => invoke<unknown>("get_credential_vault_status")),
    perform: async (request) => {
      const validated = assertCredentialVaultAction(request);
      return runVaultCall(() =>
        invoke<unknown>("manage_credential_vault", { request: validated }),
      );
    },
  };
}
