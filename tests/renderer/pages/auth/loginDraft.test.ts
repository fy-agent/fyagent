import { describe, expect, it } from "vitest";

import {
  applyProvidersForGeneration,
  chooseSaveOnlyFromUnsupported,
  createLoginDraft,
  resetLoginDraft,
  resolveSafeDraftPhase,
  selectDraftConsumer,
  setDraftConfirmConnection,
  setDraftPhase,
  switchDraftProvider,
} from "@/pages/auth/loginDraft";
import { managedAuthOverviewFixture } from "../../fixtures/managedAuth";

describe("loginDraft state machine (#497)", () => {
  it("routes Grok Build to unsupported_consumer and switches cleanly to save-only Step 1", () => {
    const overview = managedAuthOverviewFixture();
    const draft = createLoginDraft(
      { initialConsumer: "grokbuild", reauthenticateAccount: null },
      { providers: overview.providers, connections: overview.connections },
    );

    expect(draft.phase).toBe("unsupported_consumer");
    expect(draft.provider).toBeNull();
    expect(draft.consumer).toBeNull();
    expect(draft.saveOnly).toBe(true);
    expect(draft.confirmConnectionOnComplete).toBe(false);

    const next = chooseSaveOnlyFromUnsupported(draft, overview.providers);
    expect(next.phase).toBe("select_provider");
    expect(next.draftGeneration).toBe(draft.draftGeneration + 1);
    expect(next.saveOnly).toBe(true);
    expect(next.consumer).toBeNull();

    const switched = switchDraftProvider(next, "xai", overview.providers);
    expect(switched.draftGeneration).toBe(next.draftGeneration + 1);
    expect(switched.provider).toBe("xai");
    expect(switched.consumer).toBeNull();
    expect(switched.saveOnly).toBe(true);
    expect(switched.confirmConnectionOnComplete).toBe(false);
  });

  it("increments draftGeneration monotonically on provider switch and ignores stale g1 async provider responses", () => {
    const overview = managedAuthOverviewFixture();
    const entry = { initialConsumer: null, reauthenticateAccount: null };
    const g1 = createLoginDraft(entry, {
      providers: overview.providers,
      connections: overview.connections,
    });
    expect(g1.draftGeneration).toBe(1);
    expect(g1.provider).toBe("openai");

    const g2 = switchDraftProvider(g1, "xai", overview.providers);
    expect(g2.draftGeneration).toBe(2);
    expect(g2.provider).toBe("xai");
    expect(g2.method).toBe("device_code");

    // Stale async response from g1 claiming only OpenAI is available MUST NOT overwrite g2.
    const staleOpenAiOnly = overview.providers.map((item) =>
      item.provider === "openai"
        ? item
        : { ...item, available: false, loginMethods: [] },
    );
    const afterStale = applyProvidersForGeneration(
      g2,
      g1.draftGeneration,
      entry,
      {
        providers: staleOpenAiOnly,
        connections: overview.connections,
      },
    );
    expect(afterStale).toBe(g2);
    expect(afterStale.provider).toBe("xai");
    expect(afterStale.draftGeneration).toBe(2);
  });

  it("clears target consumer and confirmation opt-in without silently substituting another software on incompatible provider switch", () => {
    const overview = managedAuthOverviewFixture();
    const entry = {
      initialConsumer: "codex" as const,
      reauthenticateAccount: null,
    };
    let draft = createLoginDraft(entry, {
      providers: overview.providers,
      connections: overview.connections,
    });
    expect(draft.phase).toBe("configure_use");
    expect(draft.provider).toBe("openai");
    expect(draft.consumer).toBe("codex");
    expect(draft.confirmConnectionOnComplete).toBe(false);

    draft = setDraftConfirmConnection(draft, true);
    draft = setDraftPhase(draft, "select_provider");
    const switched = switchDraftProvider(draft, "xai", overview.providers);

    expect(switched.provider).toBe("xai");
    expect(switched.consumer).toBeNull();
    expect(switched.saveOnly).toBe(true);
    expect(switched.confirmConnectionOnComplete).toBe(false);
    expect(switched.incompatibilityNotice).toContain("Codex");
    expect(switched.incompatibilityNotice).toContain("xAI");
  });

  it("locks reauthentication identity and routes to reauth_unavailable when original provider is unavailable", () => {
    const overview = managedAuthOverviewFixture();
    const account = overview.accounts[0]; // openai
    const unavailableOpenAi = overview.providers.map((item) =>
      item.provider === "openai"
        ? { ...item, available: false, loginMethods: [] }
        : item,
    );
    const draft = createLoginDraft(
      { initialConsumer: null, reauthenticateAccount: account },
      { providers: unavailableOpenAi, connections: overview.connections },
    );
    expect(draft.phase).toBe("reauth_unavailable");
    expect(draft.provider).toBe("openai");
    expect(switchDraftProvider(draft, "xai", unavailableOpenAi)).toBe(draft);
  });

  it("resets all draft fields and increments draftGeneration on reopen", () => {
    const overview = managedAuthOverviewFixture();
    const entry = {
      initialConsumer: "codex" as const,
      reauthenticateAccount: null,
    };
    const initial = createLoginDraft(entry, {
      providers: overview.providers,
      connections: overview.connections,
    });
    const modified = setDraftConfirmConnection(
      selectDraftConsumer(
        switchDraftProvider(initial, "xai", overview.providers),
        "opencode",
      ),
      true,
    );
    const reopened = resetLoginDraft(modified, entry, {
      providers: overview.providers,
      connections: overview.connections,
    });

    expect(reopened.draftGeneration).toBeGreaterThan(modified.draftGeneration);
    expect(reopened.phase).toBe("configure_use");
    expect(reopened.provider).toBe("openai");
    expect(reopened.consumer).toBe("codex");
    expect(reopened.saveOnly).toBe(false);
    expect(reopened.confirmConnectionOnComplete).toBe(false);
    expect(reopened.method).toBe("browser_loopback");
    expect(reopened.incompatibilityNotice).toBeNull();
  });

  it("enforces zero-blank-body hard fallback if configure_use loses its provider or method", () => {
    const overview = managedAuthOverviewFixture();
    const draft = createLoginDraft(
      { initialConsumer: "codex", reauthenticateAccount: null },
      { providers: overview.providers, connections: overview.connections },
    );
    const corrupted = { ...draft, provider: null };
    expect(resolveSafeDraftPhase(corrupted, overview.providers)).toBe(
      "select_provider",
    );
    expect(resolveSafeDraftPhase(corrupted, [])).toBe("providers_error");
  });

  it("never silently substitutes OpenAI when an explicit initialProvider (e.g. xAI on OpenCode) is unavailable or incompatible", () => {
    const overview = managedAuthOverviewFixture();
    const xaiUnavailable = overview.providers.map((item) =>
      item.provider === "xai"
        ? { ...item, available: false, loginMethods: [] }
        : item,
    );
    const unavailableDraft = createLoginDraft(
      {
        initialConsumer: "opencode",
        initialProvider: "xai",
        reauthenticateAccount: null,
      },
      { providers: xaiUnavailable, connections: overview.connections },
    );
    expect(unavailableDraft.phase).toBe("select_provider");
    expect(unavailableDraft.consumer).toBeNull();
    expect(unavailableDraft.saveOnly).toBe(true);
    expect(unavailableDraft.incompatibilityNotice).toContain("xAI");

    const xaiWithoutOpencode = overview.providers.map((item) =>
      item.provider === "xai"
        ? { ...item, consumers: ["fyagent_proxy" as const] }
        : item,
    );
    const incompatibleDraft = createLoginDraft(
      {
        initialConsumer: "opencode",
        initialProvider: "xai",
        reauthenticateAccount: null,
      },
      { providers: xaiWithoutOpencode, connections: overview.connections },
    );
    expect(incompatibleDraft.phase).toBe("select_provider");
    expect(incompatibleDraft.provider).toBe("xai");
    expect(incompatibleDraft.consumer).toBeNull();
    expect(incompatibleDraft.saveOnly).toBe(true);
    expect(incompatibleDraft.incompatibilityNotice).toContain("xAI");
    expect(incompatibleDraft.incompatibilityNotice).toContain("OpenCode");
  });
});
