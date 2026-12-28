import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SkillsPage } from "@/pages/skills/Page";
import { parseSafeMarkdownBlocks } from "@/pages/skills/skillsShared";
import { SkillDiscovery } from "@/pages/skills/SkillDiscovery";
import { SkillPreviewDialog } from "@/pages/skills/SkillPreviewDialog";
import type { AgentInstallReadiness } from "@/shared/features/agent-install-readiness";
import { FeatureProvider } from "@/shared/features/provider";
import { skillPreviewSchema } from "@/shared/features/skill-discovery";
import type {
  CuratedSkillScene,
  SkillPreview,
} from "@/shared/features/skill-discovery";
import {
  createAssignments,
  type InstalledSkill,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

afterEach(cleanup);

const curatedScenesFixture: CuratedSkillScene[] = [
  {
    id: "receiving-code-review",
    name: "核对代码审查意见",
    sceneTag: "代码审查",
    summary: "收到 PR 审查意见后，逐条核对代码和调用方，判断哪些修改有依据。",
    sourceType: "curated",
    sourceRepo: "obra/superpowers",
    sourceUrl:
      "https://github.com/obra/superpowers/blob/main/skills/receiving-code-review/SKILL.md",
    author: "obra",
    trustLevel: "curated",
    previewMarkdown: "1. 读完整组意见。\n2. 回到代码库核对建议。",
    compatibleApps: ["claude", "codex", "grokbuild", "opencode"],
    installSpec: {
      key: "obra/superpowers:skills/receiving-code-review",
      name: "receiving-code-review",
      description:
        "收到 PR 审查意见后，逐条核对代码和调用方，判断哪些修改有依据。",
      directory: "skills/receiving-code-review",
      repoOwner: "obra",
      repoName: "superpowers",
      repoBranch: "main",
      readmeUrl:
        "https://github.com/obra/superpowers/blob/main/skills/receiving-code-review/SKILL.md",
    },
  },
  {
    id: "internal-comms",
    name: "团队周报与项目简报",
    sceneTag: "文档与周报",
    summary: "把零散的项目更新写成团队周报，也可按读者需要整理公告。",
    sourceType: "curated",
    sourceRepo: "anthropics/skills",
    sourceUrl:
      "https://github.com/anthropics/skills/blob/main/skills/internal-comms/SKILL.md",
    author: "Anthropic",
    trustLevel: "curated",
    previewMarkdown: "按本期进展、下期计划和遇到的问题组织周报。",
    compatibleApps: ["claude"],
    installSpec: {
      key: "anthropics/skills:skills/internal-comms",
      name: "internal-comms",
      description: "把零散的项目更新写成团队周报，也可按读者需要整理公告。",
      directory: "skills/internal-comms",
      repoOwner: "anthropics",
      repoName: "skills",
      repoBranch: "main",
      readmeUrl:
        "https://github.com/anthropics/skills/blob/main/skills/internal-comms/SKILL.md",
    },
  },
];

describe("parseSafeMarkdownBlocks Unicode safety", () => {
  it("terminates and parses headings, lists, and paragraphs containing Unicode line/paragraph separators and CR/CRLF", () => {
    const input = [
      "# Review\u2028Heading",
      "Paragraph\r\nSecond line\rThird line",
      "- Bullet\u2028Split",
      "* Another\u2029Split",
      "1. First\u2028Item",
      "2. Second\u2029Item",
    ].join("\n");

    const blocks = parseSafeMarkdownBlocks(input);
    expect(blocks.length).toBeGreaterThan(0);
    expect(blocks[0]).toEqual({ kind: "heading", level: 1, text: "Review" });
    expect(blocks).toContainEqual({ kind: "ul", items: ["Bullet"] });
    expect(blocks).toContainEqual({ kind: "ol", items: ["First"] });
  });
});

describe("Skills discovery scenes, multi-source search, and pre-install preview", () => {
  it("keeps a pinned directory digest separate from the root document and never infers safety from the visible names", async () => {
    const ports = createBrowserFeaturePorts();
    const scene = curatedScenesFixture[0];
    const preview = skillPreviewSchema.parse({
      name: scene.name,
      summary: scene.summary,
      sourceType: "skills_sh",
      sourceRepo: scene.sourceRepo,
      sourceUrl: "https://skills.sh/obra/superpowers/receiving-code-review",
      author: scene.author,
      version: "main",
      trustLevel: "community",
      compatibleApps: [],
      previewMarkdown: "# 原始内容",
      contentStatus: "full",
      notice: null,
      files: ["SKILL.md"],
      safety: {
        coverage: "tree",
        scripts: "detected",
        nestedSkills: "not_listed",
        declaredData: null,
        sourceDigest: "a".repeat(64),
        contentDigest: "b".repeat(64),
        documentDigest: "c".repeat(64),
      },
    });
    for (const invalid of [
      { sourceType: "curated" },
      { contentStatus: "summary" },
      { safety: { ...preview.safety, scripts: "unknown" } },
    ]) {
      expect(
        skillPreviewSchema.safeParse({ ...preview, ...invalid }).success,
      ).toBe(false);
    }
    ports.skills.previewDiscoverableSkill = vi.fn(async () => preview);
    const install = vi.fn();
    render(
      <FeatureProvider ports={ports}>
        <SkillPreviewDialog
          originRef={{ current: null }}
          target={{
            key: scene.id,
            title: scene.name,
            fallbackSourceType: "skills_sh",
            fallbackTrustLevel: "community",
            request: {
              sourceType: "skills_sh",
              repoUrl: "https://github.com/obra/superpowers",
              directory: scene.id,
            },
            installable: scene.installSpec,
          }}
          busy={false}
          isInstalled={false}
          onClose={vi.fn()}
          onInstall={install}
        />
      </FeatureProvider>,
    );
    const area = await screen.findByRole("region", { name: "安全摘要" });
    await waitFor(() => expect(area).toHaveTextContent("完整文件清单"));
    expect(area).toHaveTextContent("可执行脚本已发现");
    expect(area).toHaveTextContent("嵌套 Skill 引用目录中未发现");
    expect(area).toHaveTextContent("再次确认");
    for (const ch of ["a", "b", "c"])
      expect(area).toHaveTextContent(ch.repeat(64));
    expect(screen.queryByText("原始内容")).toBeNull();
    expect(install).not.toHaveBeenCalled();
  });

  it("puts an initial market failure above curated scenes and retries without installing", async () => {
    const ports = createBrowserFeaturePorts();
    const user = userEvent.setup();
    ports.skills.getCuratedScenes = vi.fn(async () => curatedScenesFixture);
    let offline = true;
    const search = vi.fn(async () => {
      if (offline) throw new Error("private-host.invalid");
      return { query: "", categories: [], skills: [], totalCount: 0 };
    });
    ports.skills.searchSkillHub = search;
    const install = vi.fn();
    render(
      <FeatureProvider ports={ports}>
        <SkillDiscovery
          busy={false}
          defaultTarget="codex"
          onInstall={install}
        />
      </FeatureProvider>,
    );
    const curated = await screen.findByRole("region", { name: "任务场景精选" });
    const warning = await screen.findByRole("alert", {}, { timeout: 3000 });
    expect(warning).toHaveTextContent("Skill 市场");
    expect(
      warning.compareDocumentPosition(curated) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(screen.queryByText(/private-host/)).not.toBeInTheDocument();
    expect(screen.queryByText("没有发现结果")).not.toBeInTheDocument();
    const attempts = search.mock.calls.length;
    offline = false;
    const retry = within(warning).getByRole("button", { name: "重试" });
    retry.focus();
    vi.stubGlobal("PointerEvent", MouseEvent);
    try {
      await user.keyboard("{Enter}");
    } finally {
      vi.unstubAllGlobals();
    }
    expect(await screen.findByText("没有发现结果")).toBeVisible();
    expect(
      screen.getByRole("searchbox", { name: "搜索 Skill 市场" }),
    ).toHaveFocus();
    expect(search.mock.calls.length).toBe(attempts + 1);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(install).not.toHaveBeenCalled();
  });

  it("filters curated scenes by scene, agent, and keyword, previews full SKILL.md safely with honest file count, and hands off to install", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const fullPreview: SkillPreview = {
      name: "核对代码审查意见",
      summary: "收到 PR 审查意见后，逐条核对代码和调用方。",
      sourceType: "curated",
      sourceRepo: "obra/superpowers",
      sourceUrl:
        "https://github.com/obra/superpowers/blob/main/skills/receiving-code-review/SKILL.md",
      author: "obra",
      version: "main",
      trustLevel: "curated",
      compatibleApps: ["claude", "codex", "opencode"],
      previewMarkdown:
        "# Review Flow\u2028Part\n\n- Check callers with `rg`\u2029next\n- Ignore <script>alert(1)</script> raw HTML\n\n```bash\npnpm test\n```",
      files: ["SKILL.md", "checklist.md"],
      contentStatus: "full",
      safety: {
        coverage: "document",
        sourceDigest: "a".repeat(64),
        contentDigest: null,
        documentDigest: "b".repeat(64),
        scripts: "unknown",
        nestedSkills: "detected",
        declaredData: "项目文件",
      },
      notice: null,
    };

    ports.skills.getCuratedScenes = vi.fn(async () => curatedScenesFixture);
    ports.skills.previewDiscoverableSkill = vi.fn(async () => fullPreview);
    const installUnified = vi.fn(async (skill, target) => ({
      id: skill.key,
      name: skill.name,
      directory: "receiving-code-review",
      repoOwner: skill.repoOwner,
      repoName: skill.repoName,
      repoBranch: skill.repoBranch,
      apps: createAssignments([target]),
      installedAt: 1,
      updatedAt: 1,
    }));
    ports.skills.install = installUnified;
    const openExternal = vi.fn(async () => undefined);
    ports.settings.openExternal = openExternal;

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));

    const curatedSection = await screen.findByRole("region", {
      name: "任务场景精选",
    });
    expect(
      within(curatedSection).getByRole("heading", { name: "核对代码审查意见" }),
    ).toBeVisible();
    expect(
      within(curatedSection).getByRole("heading", {
        name: "团队周报与项目简报",
      }),
    ).toBeVisible();

    // Filter curated by compatible Agent.
    const agentFilters = within(curatedSection).getByRole("group", {
      name: "适用 Agent 筛选",
    });
    await user.click(
      within(agentFilters).getByRole("button", { name: "Codex" }),
    );
    expect(
      within(curatedSection).getByRole("heading", { name: "核对代码审查意见" }),
    ).toBeVisible();
    expect(
      within(curatedSection).queryByRole("heading", {
        name: "团队周报与项目简报",
      }),
    ).not.toBeInTheDocument();

    // Combine with keyword filter in the search box.
    const searchbox = screen.getByRole("searchbox", {
      name: "搜索 Skill 市场",
    });
    await user.type(searchbox, "不存在的关键词");
    expect(
      within(curatedSection).getByText("当前筛选条件下暂无匹配的精选 Skill。"),
    ).toBeVisible();
    await user.click(
      within(curatedSection).getByRole("button", { name: "重置精选筛选" }),
    );
    expect(
      within(curatedSection).getByRole("heading", {
        name: "团队周报与项目简报",
      }),
    ).toBeVisible();

    const sceneFilters = within(curatedSection).getByRole("group", {
      name: "任务场景筛选",
    });
    await user.click(
      within(sceneFilters).getByRole("button", { name: "代码审查" }),
    );
    expect(
      within(curatedSection).getByRole("heading", { name: "核对代码审查意见" }),
    ).toBeVisible();
    expect(
      within(curatedSection).queryByRole("heading", {
        name: "团队周报与项目简报",
      }),
    ).not.toBeInTheDocument();

    const card = within(curatedSection)
      .getByRole("heading", { name: "核对代码审查意见" })
      .closest("article") as HTMLElement;
    expect(within(card).getByText("精选")).toBeVisible();
    expect(within(card).getByText("Claude Code")).toBeVisible();
    expect(within(card).getByText("Codex")).toBeVisible();

    await user.click(within(card).getByRole("button", { name: "预览" }));

    const dialog = await screen.findByRole("dialog", {
      name: "核对代码审查意见",
    });
    await waitFor(() =>
      expect(ports.skills.previewDiscoverableSkill).toHaveBeenCalledWith({
        sourceType: "curated",
        id: "receiving-code-review",
      }),
    );
    const bodyToggle = await within(dialog).findByRole("button", {
      name: "SKILL.md 预览",
    });
    const safety = within(dialog).getByRole("region", { name: "安全摘要" });
    expect(safety.parentElement?.firstElementChild).toBe(safety);
    expect(safety).toHaveTextContent(fullPreview.summary);
    expect(safety).toHaveTextContent("项目文件");
    expect(safety).toHaveTextContent("a".repeat(64));
    expect(safety).toHaveTextContent("b".repeat(64));
    expect(safety).toHaveTextContent("未取得完整目录");
    expect(safety).toHaveTextContent("再次确认");
    expect(bodyToggle).toHaveAttribute("aria-expanded", "false");
    expect(within(dialog).queryByText("Review Flow")).toBeNull();
    expect(skillPreviewSchema.parse(fullPreview)).toEqual(fullPreview);
    for (const invalid of [
      { sourceDigest: "bad" },
      { coverage: "tree" },
      { scripts: "not_listed" },
      { contentDigest: "c".repeat(64) },
      { extra: true },
    ]) {
      expect(
        skillPreviewSchema.safeParse({
          ...fullPreview,
          safety: { ...fullPreview.safety, ...invalid },
        }).success,
      ).toBe(false);
    }
    bodyToggle.focus();
    vi.stubGlobal("PointerEvent", MouseEvent);
    try {
      await user.keyboard("{Enter}");
      expect(bodyToggle).toHaveAttribute("aria-expanded", "true");
      expect(within(dialog).getByText("Review Flow")).toBeVisible();
      expect(
        within(dialog).getByText("已发现文件（2 项，可能未含全部）"),
      ).toBeVisible();
      expect(within(dialog).getByText("checklist.md")).toBeVisible();
      expect(within(dialog).getByText("OpenCode")).toBeVisible();
      expect(dialog.querySelector("script")).toBeNull();
      expect(dialog).toHaveTextContent("<script>alert(1)</script>");
      await user.keyboard(" ");
      expect(bodyToggle).toHaveAttribute("aria-expanded", "false");
      expect(within(dialog).queryByText("Review Flow")).toBeNull();
      await user.tab({ shift: true });
      expect(
        within(dialog).getByRole("button", { name: "查看来源" }),
      ).toHaveFocus();
    } finally {
      vi.unstubAllGlobals();
    }

    await user.click(within(dialog).getByRole("button", { name: "查看来源" }));
    expect(openExternal).toHaveBeenCalledWith(fullPreview.sourceUrl);

    expect(installUnified).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole("button", { name: "安装" }));

    const installDialog = await screen.findByRole("dialog", {
      name: "安装 核对代码审查意见",
    });
    await user.click(
      within(installDialog).getByRole("checkbox", { name: "Claude Code" }),
    );
    await user.click(
      within(installDialog).getByRole("checkbox", { name: "Codex" }),
    );
    await user.click(within(installDialog).getByText(/查看写入路径/));
    expect(installDialog).toHaveTextContent(
      "~/.codex/skills/receiving-code-review",
    );
    await user.click(
      within(installDialog).getByRole("button", { name: "安装" }),
    );
    await waitFor(() =>
      expect(installUnified).toHaveBeenCalledWith(
        expect.objectContaining({
          key: "obra/superpowers:skills/receiving-code-review",
          directory: "skills/receiving-code-review",
          repoOwner: "obra",
          repoName: "superpowers",
        }),
        "codex",
      ),
    );
  });

  it("restores keyboard focus to the original card trigger when cancelling install launched from preview", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.skills.getCuratedScenes = vi.fn(async () => curatedScenesFixture);
    ports.skills.previewDiscoverableSkill = vi.fn(async () => ({
      name: "核对代码审查意见",
      summary: "收到 PR 审查意见后，逐条核对代码和调用方。",
      sourceType: "curated" as const,
      sourceRepo: "obra/superpowers",
      sourceUrl:
        "https://github.com/obra/superpowers/blob/main/skills/receiving-code-review/SKILL.md",
      author: "obra",
      version: "main",
      trustLevel: "curated" as const,
      compatibleApps: ["claude" as const, "codex" as const],
      previewMarkdown: "# Review Flow",
      files: ["SKILL.md"],
      contentStatus: "full" as const,
      notice: null,
    }));

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));

    const curatedSection = await screen.findByRole("region", {
      name: "任务场景精选",
    });
    const card = within(curatedSection)
      .getByRole("heading", { name: "核对代码审查意见" })
      .closest("article") as HTMLElement;
    const previewButton = within(card).getByRole("button", { name: "预览" });

    await user.click(previewButton);
    const previewDialog = await screen.findByRole("dialog", {
      name: "核对代码审查意见",
    });
    await user.click(
      within(previewDialog).getByRole("button", { name: "安装" }),
    );

    const installDialog = await screen.findByRole("dialog", {
      name: "安装 核对代码审查意见",
    });
    await user.click(
      within(installDialog).getByRole("button", { name: "取消" }),
    );

    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "安装 核对代码审查意见" }),
      ).not.toBeInTheDocument();
      expect(previewButton).toHaveFocus();
    });
  });

  it("disables curated install actions while installed skills are still loading to prevent duplicate installs", async () => {
    const ports = createBrowserFeaturePorts();
    let resolveInstalled!: (skills: InstalledSkill[]) => void;
    ports.skills.getInstalled = vi.fn(
      () =>
        new Promise<InstalledSkill[]>((resolve) => {
          resolveInstalled = resolve;
        }),
    );
    ports.skills.getCuratedScenes = vi.fn(async () => curatedScenesFixture);

    render(
      <FeatureProvider ports={ports}>
        <SkillDiscovery
          busy={false}
          defaultTarget="codex"
          onInstall={vi.fn(async () => undefined)}
        />
      </FeatureProvider>,
    );

    const curatedSection = await screen.findByRole("region", {
      name: "任务场景精选",
    });
    const card = within(curatedSection)
      .getByRole("heading", { name: "核对代码审查意见" })
      .closest("article") as HTMLElement;
    const installButton = within(card).getByRole("button", { name: "安装" });
    expect(installButton).toBeDisabled();

    resolveInstalled([
      {
        id: "obra/superpowers:skills/receiving-code-review",
        name: "receiving-code-review",
        directory: "skills/receiving-code-review",
        repoOwner: "obra",
        repoName: "superpowers",
        apps: createAssignments(["codex"]),
        installedAt: 1,
        updatedAt: 1,
      },
    ]);

    await waitFor(() => {
      expect(
        within(card).getByRole("button", { name: "已安装" }),
      ).toBeDisabled();
    });
  });

  it("shows honest degraded summary notice when full SKILL.md cannot be fetched and supports skills.sh search", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.skills.searchSkillsSh = vi.fn(async (query: string) => ({
      query,
      totalCount: 1,
      skills: [
        {
          source: "skills_sh" as const,
          compatibleApps: ["codex" as const, "claude" as const],
          key: "acme/agent-skills:pr-audit",
          name: "PR Audit",
          directory: "pr-audit",
          repoOwner: "acme",
          repoName: "agent-skills",
          repoBranch: "HEAD",
          installs: 320,
          readmeUrl: "https://github.com/acme/agent-skills",
        },
      ],
    }));
    ports.skills.previewDiscoverableSkill = vi.fn(async () => ({
      name: "PR Audit",
      summary: "检查改动范围与测试覆盖情况。",
      sourceType: "skills_sh" as const,
      sourceRepo: "acme/agent-skills",
      sourceUrl: "https://skills.sh/acme/agent-skills/pr-audit",
      author: "acme",
      version: "HEAD",
      trustLevel: "community" as const,
      compatibleApps: ["codex" as const, "claude" as const],
      previewMarkdown: "检查改动范围与测试覆盖情况。",
      files: [],
      contentStatus: "summary" as const,
      notice: "未能拉取完整 SKILL.md，仅展示摘要",
    }));

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));

    const sourceSwitch = screen.getByRole("group", { name: "发现来源切换" });
    await user.click(
      within(sourceSwitch).getByRole("button", { name: "skills.sh" }),
    );

    expect(
      await screen.findByText(
        "输入至少 2 个字符搜索 skills.sh（例如 review、frontend），或切换到 SkillHub 浏览分类。",
      ),
    ).toBeVisible();
    expect(ports.skills.searchSkillsSh).not.toHaveBeenCalled();

    const searchbox = screen.getByRole("searchbox", {
      name: "搜索 Skill 市场",
    });
    await user.type(searchbox, "p");
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 350));
    });
    expect(ports.skills.searchSkillsSh).not.toHaveBeenCalled();
    expect(
      screen.getByText(
        "输入至少 2 个字符搜索 skills.sh（例如 review、frontend），或切换到 SkillHub 浏览分类。",
      ),
    ).toBeVisible();

    await user.type(searchbox, "r");

    const cardHeading = await screen.findByRole("heading", {
      name: "PR Audit",
    });
    const card = cardHeading.closest("article") as HTMLElement;
    expect(within(card).getByText("skills.sh")).toBeVisible();
    expect(within(card).getByText("Codex")).toBeVisible();
    expect(within(card).getByText("Claude Code")).toBeVisible();
    expect(
      screen.queryByRole("navigation", { name: "Skill 市场分页" }),
    ).not.toBeInTheDocument();
    expect(screen.getByText(/已显示 1 条 skills\.sh 结果/)).toBeVisible();

    await user.click(within(card).getByRole("button", { name: "详情" }));
    const dialog = await screen.findByRole("dialog", { name: "PR Audit" });
    await waitFor(() =>
      expect(ports.skills.previewDiscoverableSkill).toHaveBeenCalledWith(
        expect.objectContaining({
          sourceType: "skills_sh",
          repoUrl: "https://github.com/acme/agent-skills",
          directory: "pr-audit",
        }),
      ),
    );
    expect(
      await within(dialog).findByText("未能拉取完整 SKILL.md，仅展示摘要"),
    ).toBeVisible();
    // skills.sh preview uses SkillPreviewDialog's headerDescription directly (no descriptionMeta):
    // branch/ref "HEAD" must not get a "v" prefix.
    expect(dialog).not.toHaveTextContent("vHEAD");
    expect(within(dialog).getByText("社区")).toBeVisible();
    expect(within(dialog).getByText("内容摘要")).toBeVisible();
    expect(
      within(dialog).getByRole("region", { name: "安全摘要" }),
    ).toHaveTextContent("未知");
  });

  it("reports missing document content honestly when both full markdown and summary fail for a descriptionless skills.sh item", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.skills.searchSkillsSh = vi.fn(async (query: string) => ({
      query,
      totalCount: 1,
      skills: [
        {
          source: "skills_sh" as const,
          compatibleApps: ["codex" as const],
          key: "acme/agent-skills:silent-skill",
          name: "Silent Skill",
          directory: "silent-skill-dir",
          repoOwner: "acme",
          repoName: "agent-skills",
          repoBranch: "HEAD",
          installs: 12,
          readmeUrl: "https://github.com/acme/agent-skills",
        },
      ],
    }));
    ports.skills.previewDiscoverableSkill = vi.fn(async () => {
      throw new Error("remote preview unavailable");
    });

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    await user.click(
      within(screen.getByRole("group", { name: "发现来源切换" })).getByRole(
        "button",
        { name: "skills.sh" },
      ),
    );
    await user.type(
      screen.getByRole("searchbox", { name: "搜索 Skill 市场" }),
      "silent",
    );

    const card = (
      await screen.findByRole("heading", { name: "Silent Skill" })
    ).closest("article") as HTMLElement;
    await user.click(within(card).getByRole("button", { name: "详情" }));

    const dialog = await screen.findByRole("dialog", { name: "Silent Skill" });
    expect(await within(dialog).findByText("未能加载文档内容")).toBeVisible();
    expect(within(dialog).queryByText(/仅展示摘要/)).not.toBeInTheDocument();
    expect(within(dialog).queryByText("内容摘要")).not.toBeInTheDocument();
    expect(
      within(dialog).queryByText("silent-skill-dir"),
    ).not.toBeInTheDocument();
  });

  it("preserves preview compatibleApps on install, handles external-only compatibility without auto-checking unrelated targets, and polishes preview formatting", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) => {
      const installed = agentId === "claude-code" || agentId === "codex";
      return {
        contractVersion: 5,
        agentId,
        reviewedAt: "2026-04-01",
        installState: installed ? "installed" : "not_installed",
        configurationEligibility: installed
          ? { state: "eligible", evidence: "cli_detected" }
          : { state: "not_detected", evidence: "none" },
        inventoryState: installed ? "single" : "not_observed",
        requiresTargetSelection: false,
        updateState: "up_to_date",
        releaseId: null,
        localVersion: null,
        remoteVersion: null,
        authOwnership: "agent_owned",
        authState: "unknown",
        sourceKind: "cli_tooling",
        allowedActions: [],
        reasonCodes: [],
      } satisfies AgentInstallReadiness;
    });
    ports.skills.searchSkillHub = vi.fn(async () => ({
      query: "",
      totalCount: 2,
      categories: [],
      skills: [
        {
          source: "skillhub" as const,
          compatibleApps: [],
          key: "skillhub:codex-helper",
          slug: "codex-helper",
          name: "Codex Helper",
          description: "仅适用于 Codex 的辅助技能",
          directory: "codex-helper",
          repoOwner: "skillhub.cn",
          repoName: "codex-helper",
          repoBranch: "main",
          version: "main",
          ownerName: "demo",
          installs: 100,
          downloads: 100,
          homepageUrl: "https://skillhub.cn/skills/codex-helper",
          readmeUrl: "https://skillhub.cn/skills/codex-helper",
          category: "dev-programming",
        },
        {
          source: "skillhub" as const,
          compatibleApps: ["gemini" as const, "hermes" as const],
          key: "skillhub:gemini-only",
          slug: "gemini-only",
          name: "Gemini Only Skill",
          description: "仅声明 Gemini/Hermes 兼容",
          directory: "gemini-only",
          repoOwner: "skillhub.cn",
          repoName: "gemini-only",
          repoBranch: "1.0.0",
          version: "1.0.0",
          ownerName: "demo",
          installs: 50,
          downloads: 50,
          homepageUrl: "https://skillhub.cn/skills/gemini-only",
          readmeUrl: "https://skillhub.cn/skills/gemini-only",
          category: "ai-agent",
        },
      ],
    }));
    ports.skills.previewDiscoverableSkill = vi.fn(async () => ({
      name: "Codex Helper",
      summary: "仅适用于 Codex 的辅助技能",
      sourceType: "github" as const,
      sourceRepo: "acme/codex-helper",
      sourceUrl: "https://github.com/acme/codex-helper",
      author: "acme",
      version: "main",
      trustLevel: "community" as const,
      compatibleApps: ["codex" as const],
      previewMarkdown: "Run `rg` and keep lone ` trailing text literal",
      files: ["SKILL.md"],
      contentStatus: "full" as const,
      notice: null,
    }));

    render(
      <FeatureProvider ports={ports}>
        <SkillDiscovery
          busy={false}
          defaultTarget="claude"
          onInstall={vi.fn(async () => undefined)}
        />
      </FeatureProvider>,
    );

    // 1. Open preview for codex-helper (card had compatibleApps: [], preview declares ["codex"])
    const codexCard = (
      await screen.findByRole("heading", { name: "Codex Helper" })
    ).closest("article") as HTMLElement;
    expect(codexCard).not.toHaveTextContent("vmain");
    await user.click(within(codexCard).getByRole("button", { name: "详情" }));

    const previewDialog = await screen.findByRole("dialog", {
      name: "Codex Helper",
    });
    expect(
      await within(previewDialog).findByText("SKILL.md 预览"),
    ).toBeVisible();
    // Branch name "main" must not gain a "v" prefix.
    expect(previewDialog).not.toHaveTextContent("vmain");
    expect(
      within(previewDialog).getByRole("region", { name: "安全摘要" }),
    ).toHaveTextContent("未知");
    await user.click(
      within(previewDialog).getByRole("button", { name: "SKILL.md 预览" }),
    );
    // Unpaired trailing backtick stays literal text rather than turning trailing text into <code>.
    const inlineCodes = previewDialog.querySelectorAll(
      "code.fy-discovery-preview-inline-code",
    );
    expect(Array.from(inlineCodes).map((el) => el.textContent)).toEqual(["rg"]);
    expect(previewDialog).toHaveTextContent(
      "Run rg and keep lone ` trailing text literal",
    );

    // Clicking install from preview preserves preview.compatibleApps (["codex"]), so only Codex is pre-checked.
    await user.click(
      within(previewDialog).getByRole("button", { name: "安装" }),
    );
    const installDialog = await screen.findByRole("dialog", {
      name: "安装 Codex Helper",
    });
    await waitFor(() => {
      expect(
        within(installDialog).getByRole("checkbox", { name: "Codex" }),
      ).toBeChecked();
      expect(
        within(installDialog).getByRole("checkbox", { name: "Claude Code" }),
      ).not.toBeChecked();
    });
    expect(
      within(installDialog).getByText(
        "已默认勾选本机已安装的 1 个适用软件，可按需调整。",
      ),
    ).toBeVisible();

    // Once user touches checkboxes, the auto-checked notice hides.
    await user.click(
      within(installDialog).getByRole("checkbox", { name: "Claude Code" }),
    );
    expect(
      within(installDialog).queryByText(/已默认勾选本机已安装的/),
    ).not.toBeInTheDocument();
    await user.click(
      within(installDialog).getByRole("button", { name: "取消" }),
    );

    // 2. Gemini/Hermes-only skill must NOT auto-check unrelated installed targets.
    const geminiCard = screen
      .getByRole("heading", { name: "Gemini Only Skill" })
      .closest("article") as HTMLElement;
    await user.click(within(geminiCard).getByRole("button", { name: "安装" }));

    const geminiDialog = await screen.findByRole("dialog", {
      name: "安装 Gemini Only Skill",
    });
    expect(
      within(geminiDialog).getByText(
        "此 Skill 声明仅适用于当前列表之外的软件，请手动勾选安装目标",
      ),
    ).toBeVisible();
    for (const checkbox of within(geminiDialog).getAllByRole("checkbox")) {
      expect(checkbox).not.toBeChecked();
    }
    expect(
      within(geminiDialog).getByRole("button", { name: "安装" }),
    ).toBeDisabled();
    expect(
      within(geminiDialog).queryByText(/已默认勾选本机已安装的/),
    ).not.toBeInTheDocument();

    // Manually checking a target enables installation.
    await user.click(
      within(geminiDialog).getByRole("checkbox", { name: "Codex" }),
    );
    expect(
      within(geminiDialog).getByRole("button", { name: "安装" }),
    ).toBeEnabled();
  });

  it("hides broken pagination on skills.sh even when totalCount exceeds one page", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.skills.searchSkillsSh = vi.fn(async (query: string) => ({
      query,
      totalCount: 30,
      skills: [
        {
          source: "skills_sh" as const,
          compatibleApps: [],
          key: "acme/skills:review-1",
          name: "Review One",
          directory: "review-1",
          repoOwner: "acme",
          repoName: "skills",
          repoBranch: "HEAD",
          installs: 200,
          readmeUrl: "https://github.com/acme/skills",
        },
        {
          source: "skills_sh" as const,
          compatibleApps: [],
          key: "acme/skills:review-2",
          name: "Review Two",
          directory: "review-2",
          repoOwner: "acme",
          repoName: "skills",
          repoBranch: "HEAD",
          installs: 150,
          readmeUrl: "https://github.com/acme/skills",
        },
      ],
    }));

    render(
      <FeatureProvider ports={ports}>
        <SkillDiscovery
          busy={false}
          defaultTarget="codex"
          onInstall={vi.fn(async () => undefined)}
        />
      </FeatureProvider>,
    );

    await user.click(
      within(screen.getByRole("group", { name: "发现来源切换" })).getByRole(
        "button",
        { name: "skills.sh" },
      ),
    );
    await user.type(
      screen.getByRole("searchbox", { name: "搜索 Skill 市场" }),
      "review",
    );

    await screen.findByRole("heading", { name: "Review One" });
    expect(
      screen.queryByRole("navigation", { name: "Skill 市场分页" }),
    ).not.toBeInTheDocument();
    expect(screen.getByText(/已显示 2 条 skills\.sh 结果/)).toBeVisible();
  });

  it("does not flash 没有发现结果 during the 300ms debounce window when typing >= 2 characters in skills.sh", async () => {
    const ports = createBrowserFeaturePorts();
    ports.skills.searchSkillsSh = vi.fn(async (query: string) => ({
      query,
      totalCount: 1,
      skills: [
        {
          source: "skills_sh" as const,
          compatibleApps: ["codex" as const],
          key: "acme/skills:review-fast",
          name: "Review Fast",
          directory: "review-fast",
          repoOwner: "acme",
          repoName: "skills",
          repoBranch: "HEAD",
          installs: 88,
          readmeUrl: "https://github.com/acme/skills",
        },
      ],
    }));

    render(
      <FeatureProvider ports={ports}>
        <SkillDiscovery
          busy={false}
          defaultTarget="codex"
          onInstall={vi.fn(async () => undefined)}
        />
      </FeatureProvider>,
    );

    const sourceSwitch = await screen.findByRole("group", {
      name: "发现来源切换",
    });
    fireEvent.click(
      within(sourceSwitch).getByRole("button", { name: "skills.sh" }),
    );
    expect(
      await screen.findByText(/输入至少 2 个字符搜索 skills\.sh/),
    ).toBeVisible();

    const searchbox = screen.getByRole("searchbox", {
      name: "搜索 Skill 市场",
    });
    fireEvent.change(searchbox, { target: { value: "review" } });

    // Synchronously and inside the 300ms debounce window: loading state is shown, NEVER "没有发现结果"
    expect(screen.getByText("正在加载发现内容")).toBeVisible();
    expect(screen.queryByText("没有发现结果")).toBeNull();
    expect(ports.skills.searchSkillsSh).not.toHaveBeenCalled();

    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 80));
    });
    expect(screen.getByText("正在加载发现内容")).toBeVisible();
    expect(screen.queryByText("没有发现结果")).toBeNull();
    expect(ports.skills.searchSkillsSh).not.toHaveBeenCalled();

    expect(
      await screen.findByRole("heading", { name: "Review Fast" }),
    ).toBeVisible();
    expect(ports.skills.searchSkillsSh).toHaveBeenCalledWith("review", 21, 0);
    expect(screen.queryByText("没有发现结果")).toBeNull();
  });
});
