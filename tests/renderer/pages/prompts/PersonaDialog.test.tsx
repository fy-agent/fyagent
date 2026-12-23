import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PromptsPage } from "@/pages/prompts/Page";
import {
  PersonaPortError,
  type PersonaDoc,
  type PersonaFileResult,
  type PersonaReport,
  type PersonaScope,
  type PersonaState,
} from "@/shared/features/persona";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import {
  PROMPT_APP_IDS,
  type ManagedPrompt,
  type PromptAppId,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { PrimaryBlockerProvider } from "@/shared/ui/PrimaryBlocker";

const UUID_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function makeUuid(n: number): string {
  return `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
}

function makePrompt(
  id: string,
  name: string,
  content = `${name} 正文`,
): ManagedPrompt {
  return {
    id,
    name,
    description: `${name} 说明`,
    content,
    enabled: false,
    createdAt: 1_700_000_000,
    updatedAt: 1_700_000_100,
  };
}

function makePersonaPorts({
  initialPrompts = {},
  initialDocs = {},
}: {
  initialPrompts?: Partial<Record<PromptAppId, ManagedPrompt[]>>;
  initialDocs?: Partial<Record<PersonaScope, PersonaDoc[]>>;
} = {}) {
  let revCounter = 10;
  let tokenCounter = 100;
  let receiptCounter = 200;

  const states: Record<PersonaScope, PersonaState> = {
    personal: {
      scope: "personal",
      revision: makeUuid(1),
      documents: (initialDocs.personal ?? []).map((doc) => ({
        ...doc,
        targets: [...doc.targets],
      })),
    },
    project: {
      scope: "project",
      revision: makeUuid(2),
      documents: (initialDocs.project ?? []).map((doc) => ({
        ...doc,
        targets: [...doc.targets],
      })),
    },
  };

  const pendingTokens = new Map<
    string,
    { scope: PersonaScope; revision: string; files: PersonaFileResult[] }
  >();

  const ports = createBrowserFeaturePorts();

  for (const app of PROMPT_APP_IDS) {
    initialPrompts[app] ??= [];
  }
  ports.prompts.getAll = vi.fn(async (app: PromptAppId) => [
    ...(initialPrompts[app] ?? []),
  ]);
  ports.prompts.getCurrentFileContent = vi.fn(async () => null);

  ports.persona.read = vi.fn<FeaturePorts["persona"]["read"]>(
    async ({ scope }) => ({
      scope: states[scope].scope,
      revision: states[scope].revision,
      documents: states[scope].documents.map((doc) => ({
        ...doc,
        targets: [...doc.targets],
      })),
    }),
  );

  ports.persona.save = vi.fn<FeaturePorts["persona"]["save"]>(
    async ({ scope, revision, documents }) => {
      if (revision !== states[scope].revision) {
        throw new PersonaPortError("stale");
      }
      revCounter += 1;
      const nextRevision = makeUuid(revCounter);
      const savedDocs = documents.map((doc) => ({
        ...doc,
        version: doc.version === 0 ? 1 : doc.version + 1,
        targets: [...doc.targets],
      }));
      states[scope] = {
        scope,
        revision: nextRevision,
        documents: savedDocs,
      };
      return {
        scope,
        revision: nextRevision,
        documents: savedDocs.map((doc) => ({
          ...doc,
          targets: [...doc.targets],
        })),
      };
    },
  );

  ports.persona.preview = vi.fn<FeaturePorts["persona"]["preview"]>(
    async ({ scope, revision, targets }) => {
      if (revision !== states[scope].revision) {
        throw new PersonaPortError("stale");
      }
      tokenCounter += 1;
      const token = makeUuid(tokenCounter);
      const matchingDocs = states[scope].documents.filter((doc) =>
        doc.targets.some((t) => targets.includes(t)),
      );
      const afterText = matchingDocs
        .map((doc) => `## ${doc.title}\n${doc.body}`)
        .join("\n\n");
      const files: PersonaFileResult[] = targets.map((target) => ({
        targets: [target],
        instance: `${target}:default`,
        path:
          scope === "project"
            ? `/selected/project/${target === "codex" ? "AGENTS.md" : `${target}.md`}`
            : `~/.${target}/AGENTS.md`,
        status: "ready",
        before: "旧受管正文",
        after: afterText,
        documentIds: matchingDocs.map((doc) => doc.id),
        missing: [],
        installPrompt: null,
      }));
      pendingTokens.set(token, { scope, revision, files });
      const report: PersonaReport = {
        scope,
        revision,
        token,
        receipt: null,
        files,
      };
      return report;
    },
  );

  ports.persona.apply = vi.fn<FeaturePorts["persona"]["apply"]>(
    async ({ token }) => {
      const entry = pendingTokens.get(token);
      if (!entry) throw new PersonaPortError("expired");
      pendingTokens.delete(token);
      receiptCounter += 1;
      const receipt = makeUuid(receiptCounter);
      return {
        scope: entry.scope,
        revision: entry.revision,
        token: null,
        receipt,
        files: entry.files.map((file) => ({ ...file, status: "written" })),
      };
    },
  );

  ports.persona.undo = vi.fn<FeaturePorts["persona"]["undo"]>(
    async ({ scope, receipt }) => ({
      scope,
      revision: states[scope].revision,
      token: null,
      receipt,
      files: [
        {
          targets: ["codex"],
          instance: "codex:default",
          path: "~/.codex/AGENTS.md",
          status: "undone",
          before: "已写入内容",
          after: "旧受管正文",
          documentIds: [],
          missing: [],
          installPrompt: null,
        },
      ],
    }),
  );

  return { ports, states };
}

function renderPromptsPage(ports: FeaturePorts) {
  const router = createMemoryRouter(
    [
      {
        path: "/prompts",
        element: (
          <PrimaryBlockerProvider>
            <PromptsPage />
          </PrimaryBlockerProvider>
        ),
      },
    ],
    { initialEntries: ["/prompts"] },
  );
  render(
    <FeatureProvider ports={ports}>
      <RouterProvider router={router} />
    </FeatureProvider>,
  );
  return router;
}

describe("PromptsPage digital persona entry & dialog", () => {
  afterEach(() => {
    cleanup();
  });

  it("shows explicit desktop-only notice in browser mode without simulating success", async () => {
    const ports = createBrowserFeaturePorts();
    const user = userEvent.setup();
    renderPromptsPage(ports);

    await user.click(await screen.findByRole("button", { name: "数字人格" }));
    const dialog = await screen.findByRole("dialog", { name: "数字人格" });
    expect(
      await within(dialog).findByText("此功能仅在 FyAgent 桌面应用中可用。"),
    ).toBeVisible();
    expect(
      within(dialog).queryByRole("button", { name: "新增文档" }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).queryByRole("button", { name: "预览变更" }),
    ).not.toBeInTheDocument();
  });

  it("supports independent document add, edit (preserving id), delete, and post-save reread without touching targets", async () => {
    const existingId = makeUuid(50);
    const { ports, states } = makePersonaPorts({
      initialDocs: {
        personal: [
          {
            id: existingId,
            title: "既有文档",
            body: "既有人格正文",
            source: "manual",
            version: 2,
            targets: ["codex"],
          },
        ],
      },
    });
    const user = userEvent.setup();
    renderPromptsPage(ports);

    await user.click(await screen.findByRole("button", { name: "数字人格" }));
    const dialog = await screen.findByRole("dialog", { name: "数字人格" });
    expect(await within(dialog).findByText("既有文档")).toBeVisible();
    expect(ports.persona.read).toHaveBeenCalledTimes(1);

    // Add a new independent document
    await user.click(within(dialog).getByRole("button", { name: "新增文档" }));
    fireEvent.change(
      within(dialog).getByRole("textbox", { name: "文档标题" }),
      {
        target: { value: "架构审查人格" },
      },
    );
    fireEvent.change(
      within(dialog).getByRole("textbox", { name: "文档正文" }),
      {
        target: { value: "优先指出边界缺陷与状态漂移。" },
      },
    );
    await user.click(
      within(dialog).getByRole("checkbox", { name: "适用 OpenCode" }),
    );
    await user.click(within(dialog).getByRole("button", { name: "保存文档" }));

    expect(await within(dialog).findByText("架构审查人格")).toBeVisible();
    expect(ports.persona.save).toHaveBeenCalledTimes(1);
    const saveArg = vi.mocked(ports.persona.save).mock.calls[0][0];
    expect(saveArg.scope).toBe("personal");
    expect(saveArg.documents).toHaveLength(2);
    expect(saveArg.documents[1]).toMatchObject({
      title: "架构审查人格",
      body: "优先指出边界缺陷与状态漂移。",
      source: "manual",
      version: 0,
      targets: ["opencode"],
    });
    expect(saveArg.documents[1].id).toMatch(UUID_REGEX);
    // Reread happened after save, and save did not touch target files
    expect(ports.persona.read).toHaveBeenCalledTimes(2);
    expect(ports.persona.preview).not.toHaveBeenCalled();
    expect(ports.persona.apply).not.toHaveBeenCalled();

    // Edit existing document -> preserves source id & version passed into save
    const editButtons = within(dialog).getAllByRole("button", { name: "编辑" });
    await user.click(editButtons[0]);
    const titleBox = within(dialog).getByRole("textbox", { name: "文档标题" });
    fireEvent.change(titleBox, { target: { value: "既有文档（修订）" } });
    await user.click(within(dialog).getByRole("button", { name: "保存文档" }));

    expect(await within(dialog).findByText("既有文档（修订）")).toBeVisible();
    const editSaveArg = vi.mocked(ports.persona.save).mock.calls[1][0];
    expect(editSaveArg.documents[0].id).toBe(existingId);
    expect(editSaveArg.documents[0].title).toBe("既有文档（修订）");
    expect(ports.persona.read).toHaveBeenCalledTimes(3);

    // Delete first document with confirmation
    const deleteButtons = within(dialog).getAllByRole("button", {
      name: "删除",
    });
    await user.click(deleteButtons[0]);
    const confirm = await screen.findByRole("dialog", {
      name: "删除 既有文档（修订）",
    });
    await user.click(within(confirm).getByRole("button", { name: "确认" }));
    await waitFor(() =>
      expect(
        within(dialog).queryByText("既有文档（修订）"),
      ).not.toBeInTheDocument(),
    );
    expect(states.personal.documents).toHaveLength(1);
    expect(states.personal.documents[0].title).toBe("架构审查人格");
    expect(ports.persona.read).toHaveBeenCalledTimes(4);
  });

  it("imports a candidate from existing prompts only after explicit confirmation", async () => {
    const { ports } = makePersonaPorts({
      initialPrompts: {
        claude: [
          makePrompt("prompt-abc", "代码审查模板", "先查安全再查性能。"),
        ],
      },
    });
    const user = userEvent.setup();
    renderPromptsPage(ports);
    await screen.findByRole("heading", { name: "代码审查模板" });

    await user.click(screen.getByRole("button", { name: "数字人格" }));
    const dialog = await screen.findByRole("dialog", { name: "数字人格" });
    await within(dialog).findByText(/还没有数字人格文档/);

    await user.click(
      within(dialog).getByRole("button", { name: "从提示词导入" }),
    );
    expect(within(dialog).getByText("代码审查模板")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "选为候选" }));

    // Staging candidate must NOT save yet
    expect(ports.persona.save).not.toHaveBeenCalled();
    expect(
      within(dialog).getByRole("textbox", { name: "文档标题" }),
    ).toHaveValue("代码审查模板");
    expect(
      within(dialog).getByRole("textbox", { name: "文档正文" }),
    ).toHaveValue("先查安全再查性能。");

    await user.click(
      within(dialog).getByRole("checkbox", { name: "适用 Codex" }),
    );
    await user.click(within(dialog).getByRole("button", { name: "确认导入" }));

    expect(await within(dialog).findByText("来自已有提示词")).toBeVisible();
    expect(ports.persona.save).toHaveBeenCalledTimes(1);
    const savedDoc = vi.mocked(ports.persona.save).mock.calls[0][0]
      .documents[0];
    expect(savedDoc).toMatchObject({
      title: "代码审查模板",
      body: "先查安全再查性能。",
      source: "prompt:prompt-abc",
      version: 0,
      targets: ["codex"],
    });
    expect(savedDoc.id).toMatch(UUID_REGEX);
  });

  it("requires active target selection, supports personal/project scopes, previews diff, applies truthfully, and undoes per scope", async () => {
    const { ports } = makePersonaPorts({
      initialDocs: {
        personal: [
          {
            id: makeUuid(61),
            title: "个人助手",
            body: "保持简洁中文回复。",
            source: "manual",
            version: 1,
            targets: ["codex"],
          },
        ],
        project: [
          {
            id: makeUuid(62),
            title: "项目约束",
            body: "改动前先核对契约。",
            source: "manual",
            version: 1,
            targets: ["omp"],
          },
        ],
      },
    });
    const user = userEvent.setup();
    renderPromptsPage(ports);

    await user.click(await screen.findByRole("button", { name: "数字人格" }));
    const dialog = await screen.findByRole("dialog", { name: "数字人格" });
    await within(dialog).findByText("个人助手");

    // Preview button disabled until user actively picks target(s)
    const previewBtn = within(dialog).getByRole("button", { name: "预览变更" });
    expect(previewBtn).toBeDisabled();

    const targetGroup = within(dialog).getByRole("group", {
      name: "选择目标软件",
    });
    await user.click(
      within(targetGroup).getByRole("checkbox", { name: "Codex" }),
    );
    expect(previewBtn).toBeEnabled();

    await user.click(previewBtn);
    expect(await within(dialog).findByText("可写入")).toBeVisible();
    expect(within(dialog).getByText("~/.codex/AGENTS.md")).toBeVisible();
    expect(
      within(dialog).getByRole("textbox", { name: "当前内容" }),
    ).toHaveValue("旧受管正文");
    expect(
      within(dialog).getByRole("textbox", { name: "拟写入内容" }),
    ).toHaveValue("## 个人助手\n保持简洁中文回复。");
    expect(within(dialog).getByLabelText("差异对比")).toHaveTextContent(
      "- 旧受管正文",
    );

    // Confirm apply
    await user.click(within(dialog).getByRole("button", { name: "确认写入" }));
    expect(await within(dialog).findByText("已写入")).toBeVisible();
    expect(within(dialog).getByText(/已写入 1 项目标文件/)).toBeVisible();
    expect(
      within(dialog).queryByRole("button", { name: "确认写入" }),
    ).not.toBeInTheDocument();

    // Receipt stays available after switching scope and returning
    await user.click(within(dialog).getByRole("button", { name: "返回文档" }));
    await user.click(within(dialog).getByRole("tab", { name: "项目" }));
    expect(await within(dialog).findByText("项目约束")).toBeVisible();
    expect(
      within(dialog).queryByRole("button", { name: "撤回上次写入" }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).getByRole("button", { name: "选择项目目录并预览" }),
    ).toBeVisible();

    await user.click(
      within(dialog).getByRole("button", { name: "选择项目目录并预览" }),
    );
    expect(ports.persona.preview).toHaveBeenLastCalledWith(
      expect.objectContaining({ scope: "project", targets: ["codex"] }),
    );

    // Switch back to personal -> undo button still present for personal scope
    await user.click(within(dialog).getByRole("button", { name: "返回文档" }));
    await user.click(within(dialog).getByRole("tab", { name: "个人" }));
    const undoBtn = await within(dialog).findByRole("button", {
      name: "撤回上次写入",
    });
    await user.click(undoBtn);
    const undoConfirm = await screen.findByRole("dialog", {
      name: "撤回上次写入",
    });
    await user.click(
      within(undoConfirm).getByRole("button", { name: "确认撤回" }),
    );

    expect(await within(dialog).findByText("已撤回")).toBeVisible();
    expect(ports.persona.undo).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(
        within(dialog).queryByRole("button", { name: "撤回上次写入" }),
      ).not.toBeInTheDocument(),
    );
  });

  it("shows conflict diffs without apply token, displays missing-dependency install prompt, and requires fresh confirm after rescan", async () => {
    const { ports } = makePersonaPorts({
      initialDocs: {
        personal: [
          {
            id: makeUuid(71),
            title: "核心规范",
            body: "输出前自检。",
            source: "manual",
            version: 1,
            targets: ["codex", "omp"],
          },
        ],
      },
    });

    const firstToken = makeUuid(501);
    let previewRound = 0;
    ports.persona.preview = vi.fn<FeaturePorts["persona"]["preview"]>(
      async ({ scope, revision }) => {
        previewRound += 1;
        if (previewRound === 1) {
          return {
            scope,
            revision,
            token: null,
            receipt: null,
            files: [
              {
                targets: ["codex"],
                instance: "codex:default",
                path: "~/.codex/AGENTS.md",
                status: "conflict",
                before: "外部手改内容",
                after: "## 核心规范\n输出前自检。",
                documentIds: [makeUuid(71)],
                missing: [],
                installPrompt: null,
              },
              {
                targets: ["omp"],
                instance: "omp:default",
                path: "",
                status: "incomplete",
                before: "",
                after: "",
                documentIds: [makeUuid(71)],
                missing: ["Oh My Pi (omp)"],
                installPrompt: "仅安装 Oh My Pi 运行环境，不要改写人格文件。",
              },
            ],
          };
        }
        return {
          scope,
          revision,
          token: firstToken,
          receipt: null,
          files: [
            {
              targets: ["omp"],
              instance: "omp:default",
              path: "~/.omp/AGENTS.md",
              status: "ready",
              before: "",
              after: "## 核心规范\n输出前自检。",
              documentIds: [makeUuid(71)],
              missing: [],
              installPrompt: null,
            },
          ],
        };
      },
    );

    ports.persona.apply = vi.fn<FeaturePorts["persona"]["apply"]>(async () => ({
      scope: "personal",
      revision: makeUuid(1),
      token: null,
      receipt: makeUuid(901),
      files: [
        {
          targets: ["omp"],
          instance: "omp:default",
          path: "~/.omp/AGENTS.md",
          status: "written",
          before: "",
          after: "## 核心规范\n输出前自检。",
          documentIds: [makeUuid(71)],
          missing: [],
          installPrompt: null,
        },
      ],
    }));

    const user = userEvent.setup();
    renderPromptsPage(ports);

    await user.click(await screen.findByRole("button", { name: "数字人格" }));
    const dialog = await screen.findByRole("dialog", { name: "数字人格" });
    await within(dialog).findByText("核心规范");

    const targetGroup = within(dialog).getByRole("group", {
      name: "选择目标软件",
    });
    await user.click(
      within(targetGroup).getByRole("checkbox", { name: "Codex" }),
    );
    await user.click(
      within(targetGroup).getByRole("checkbox", { name: "Oh My Pi (omp)" }),
    );
    await user.click(within(dialog).getByRole("button", { name: "预览变更" }));

    // Conflict diff and missing dependency install prompt are both visible; no apply button
    expect(await within(dialog).findByText("存在冲突")).toBeVisible();
    expect(within(dialog).getByText("缺少依赖")).toBeVisible();
    expect(
      within(dialog).getByText(/缺少依赖：Oh My Pi \(omp\)/),
    ).toBeVisible();
    expect(
      within(dialog).getByRole("textbox", { name: "仅安装环境提示词" }),
    ).toHaveValue("仅安装 Oh My Pi 运行环境，不要改写人格文件。");
    expect(within(dialog).getByLabelText("差异对比")).toHaveTextContent(
      "- 外部手改内容",
    );
    expect(
      within(dialog).queryByRole("button", { name: "确认写入" }),
    ).not.toBeInTheDocument();

    // Rescan must reread + re-preview, never auto-apply
    const rescanButtons = within(dialog).getAllByRole("button", {
      name: "复扫并重新预览",
    });
    await user.click(rescanButtons[0]);

    expect(await within(dialog).findByText("可写入")).toBeVisible();
    expect(ports.persona.apply).not.toHaveBeenCalled();

    // Now user explicitly confirms write using the fresh token
    await user.click(within(dialog).getByRole("button", { name: "确认写入" }));
    expect(ports.persona.apply).toHaveBeenCalledWith(
      { token: firstToken },
      expect.any(Function),
    );
    expect(await within(dialog).findByText("已写入")).toBeVisible();
  });

  it("shows warning without claiming synced state when post-save reread fails", async () => {
    const { ports } = makePersonaPorts();
    let reads = 0;
    const baseRead = ports.persona.read;
    ports.persona.read = vi.fn<FeaturePorts["persona"]["read"]>(async (req) => {
      reads += 1;
      if (reads === 2) throw new PersonaPortError("storage");
      return baseRead(req);
    });

    const user = userEvent.setup();
    renderPromptsPage(ports);

    await user.click(await screen.findByRole("button", { name: "数字人格" }));
    const dialog = await screen.findByRole("dialog", { name: "数字人格" });
    await within(dialog).findByText(/还没有数字人格文档/);

    await user.click(within(dialog).getByRole("button", { name: "新增文档" }));
    fireEvent.change(
      within(dialog).getByRole("textbox", { name: "文档标题" }),
      {
        target: { value: "新文档" },
      },
    );
    fireEvent.change(
      within(dialog).getByRole("textbox", { name: "文档正文" }),
      {
        target: { value: "正文" },
      },
    );
    await user.click(within(dialog).getByRole("button", { name: "保存文档" }));

    expect(
      await within(dialog).findByText(/保存可能已完成，但刷新列表失败/),
    ).toBeVisible();
    expect(within(dialog).queryByText("文档已保存")).not.toBeInTheDocument();
  });
});
