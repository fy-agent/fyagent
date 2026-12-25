import { expect, test, type Page } from "@playwright/test";

import { installRichTauriFeatureFixture } from "./support/features";

const contentDigest = `fyc1:${"a".repeat(64)}`;
const snapshotId = `fys1:${"b".repeat(64)}`;

async function installSessionMigrationFixture(page: Page): Promise<void> {
  await installRichTauriFeatureFixture(page);
  await page.addInitScript(
    ({ digest, snapshot }) => {
      const firstSession = {
        providerId: "codex",
        sessionId: "source-session-a",
        title: "相同正文 · 来源 A",
        summary: "同正文不能折叠",
        projectDir: "/source/private-a",
        lastActiveAt: 1_795_478_400_000,
        sourcePath: "/isolated/codex-a.jsonl",
      };
      const secondSession = {
        ...firstSession,
        sessionId: "source-session-b",
        title: "相同正文 · 来源 B",
        projectDir: "/source/private-b",
        sourcePath: "/isolated/codex-b.jsonl",
      };
      const firstOrigin = {
        originId: "11111111-1111-4111-8111-111111111111",
        providerId: "codex",
        sessionId: firstSession.sessionId,
      };
      const messages = [
        {
          seq: 0,
          kind: "userText",
          text: "A：这一问被用户中断，没有答复。",
        },
        {
          seq: 1,
          kind: "userText",
          text: "B：重新提问，只回答 B。正文路径 /Users/alice/demo 与 D:\\work\\demo。",
        },
        {
          seq: 2,
          kind: "assistantFinal",
          text: "B 的最终答复。FINAL-T2-KEEP",
        },
        { seq: 3, kind: "userText", text: "C：尾部未完成输入。" },
      ];
      const firstPreview = {
        snapshotId: snapshot,
        contentDigest: digest,
        origin: firstOrigin,
        workspaceLabel: "private-a",
        messages,
        extraction: {
          ruleId: "codex.rollout.phase-v1",
          ruleVerifiedVersions: [],
          openUserMessages: [0, 3],
          omitted: {
            toolEvents: 2,
            reasoningBlocks: 1,
            commentaryMessages: 1,
            attachments: 1,
            runtimeInjections: 2,
            unknownBlocks: 0,
          },
          sourcePathFamily: "posix",
        },
      };
      const secondPreview = {
        ...structuredClone(firstPreview),
        snapshotId: `fys1:${"d".repeat(64)}`,
        origin: {
          ...firstOrigin,
          originId: "44444444-4444-4444-8444-444444444444",
          sessionId: secondSession.sessionId,
        },
        workspaceLabel: "private-b",
      };
      const attempt = {
        attemptId: "22222222-2222-4222-8222-222222222222",
        requestId: "33333333-3333-4333-8333-333333333333",
        snapshotId: snapshot,
        requestKind: "defaultImport",
        idempotencySlot: `fyslot1:${"c".repeat(64)}`,
        contentDigest: digest,
        origin: firstOrigin,
        targetProviderId: "codex",
        targetStoreId: "isolated-target-store",
        targetNativeNonce: "isolated-native-nonce",
        targetNativeId: "isolated-native-id",
        targetWorkspace: "/tmp/fyagent-session-migration",
        stage: "nativeWritten",
        attemptCount: 1,
        userAttestation: null,
        createdAt: 1_795_478_400_000,
        updatedAt: 1_795_478_401_000,
      };

      const delegate = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = async (command, payload = {}) => {
        window.__FYAGENT_FEATURE_FIXTURE__.calls.push({ command, payload });
        switch (command) {
          case "list_sessions":
            return structuredClone([firstSession, secondSession]);
          case "get_session_messages":
            return [];
          case "preview_session_migration":
            return structuredClone(
              payload.sourcePath === secondSession.sourcePath
                ? secondPreview
                : firstPreview,
            );
          case "probe_local_provider":
            return {
              providerId: payload.providerId,
              installed: true,
              extractionSupported: payload.providerId === "codex",
              writeSupported: false,
              reasonCode: "targetStoreUnidentified",
            };
          case "get_release_capability_matrix":
            return [
              {
                providerId: "codex",
                extractionRule: {
                  ruleId: "codex.rollout.phase-v1",
                  verifiedVersions: [],
                },
                writeStrategy: null,
                verifiedStages: [],
              },
            ];
          case "list_restore_attempts":
            return [structuredClone(attempt)];
          case "verify_native_readback":
            return {
              ...structuredClone(attempt),
              stage: "nativeReadbackVerified",
            };
          case "pick_directory":
            return "/tmp/new-target-workspace";
          case "open_restored_session":
            return true;
          default:
            return delegate(command, payload);
        }
      };
    },
    { digest: contentDigest, snapshot: snapshotId },
  );
}

test("keeps same-body sources distinct and preserves consecutive unfinished users", async ({
  page,
}) => {
  await installSessionMigrationFixture(page);
  await page.goto("/#/sessions");

  const list = page.getByRole("complementary", { name: "会话列表" });
  for (const [name, folder] of [
    ["A", "private-a"],
    ["B", "private-b"],
  ]) {
    const row = list
      .getByRole("region", { name: folder })
      .getByRole("button", { name: new RegExp("相同正文 · 来源 " + name) });
    await row.click();
    await expect(row).toHaveAttribute("aria-current", "true");
    await expect(
      page.getByRole("heading", { name: "相同正文 · 来源 " + name }),
    ).toBeVisible();
    await expect(
      page.getByText("B 的最终答复。FINAL-T2-KEEP", { exact: true }),
    ).toBeVisible();
  }

  const previewSourcePaths = await page.evaluate(() =>
    window.__FYAGENT_FEATURE_FIXTURE__.calls
      .filter((call) => call.command === "preview_session_migration")
      .map((call) => call.payload.sourcePath),
  );
  expect(previewSourcePaths).toEqual(
    expect.arrayContaining([
      "/isolated/codex-a.jsonl",
      "/isolated/codex-b.jsonl",
    ]),
  );

  for (const body of [
    "A：这一问被用户中断，没有答复。",
    "B：重新提问，只回答 B。正文路径 /Users/alice/demo 与 D:\\work\\demo。",
    "B 的最终答复。FINAL-T2-KEEP",
    "C：尾部未完成输入。",
  ]) {
    await expect(page.getByText(body, { exact: true })).toBeVisible();
  }
  await expect(page.getByRole("article")).toHaveCount(4);
  await expect(
    page.getByRole("article").getByText("你", { exact: true }),
  ).toHaveCount(3);
  await expect(
    page.getByText(/LEAK_(?:TOOL|PROGRESS|REASONING|FILE)/u),
  ).toHaveCount(0);
});

test("browsing does not launch an Agent, write a session or ask for a version", async ({
  page,
}) => {
  await installSessionMigrationFixture(page);
  await page.goto("/#/sessions");
  await expect(
    page.getByText("B 的最终答复。FINAL-T2-KEEP", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", {
      name: /打开目标会话|手动续聊|系统读回核验|在另一台电脑恢复/,
    }),
  ).toHaveCount(0);
  await expect(
    page.getByText(/限定版本|当前版本的恢复能力|只允许向/),
  ).toHaveCount(0);
  const calls = await page.evaluate(() =>
    window.__FYAGENT_FEATURE_FIXTURE__.calls.map((c) => c.command),
  );
  expect(calls).not.toContain("open_restored_session");
  expect(calls).not.toContain("restore_session_package");
  expect(calls).not.toContain("verify_native_readback");
});

test("retains the legacy memory bookmark under digital persona without a duplicate main entry", async ({
  page,
}) => {
  await installSessionMigrationFixture(page);
  await page.goto("/#/memory");
  await expect(page).toHaveURL(/#\/knowledge\/memory$/u);
  await expect(page.getByTestId("memory-page")).toBeVisible();
  const header = page.getByRole("navigation", { name: "主导航" });
  await expect(header.getByRole("link", { name: "数字人格" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  await expect(
    header.getByRole("link", { name: /资料与记忆|记忆模块/ }),
  ).toHaveCount(0);
});
