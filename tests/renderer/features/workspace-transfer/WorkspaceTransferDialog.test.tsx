import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { FeatureProvider } from "@/shared/features/provider";
import type { RemotePushPreviewResult } from "@/shared/features/workspace-transfer";
import { WorkspaceTransferDialog } from "@/shared/features/workspace-transfer-ui/WorkspaceTransferDialog";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function renderDialog(ports: ReturnType<typeof createBrowserFeaturePorts>) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <MemoryRouter>
      <QueryClientProvider client={queryClient}>
        <FeatureProvider ports={ports}>
          <WorkspaceTransferDialog open onOpenChange={vi.fn()} />
        </FeatureProvider>
      </QueryClientProvider>
    </MemoryRouter>,
  );
}

describe("WorkspaceTransferDialog", () => {
  it("estimates <=100 MiB projection budget and exports an encrypted .fyagent-pack", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.previewExport = vi.fn(async () => ({
      counts: {
        models: 2,
        customTemplates: 1,
        mcpServers: 3,
        prompts: 2,
        skills: 4,
        sessionsIncluded: 42,
        sessionsExcluded: 5,
      },
      apiKeyCount: 2,
      breakdown: {
        modelsBytes: 1024,
        templatesBytes: 512,
        mcpBytes: 2048,
        promptsBytes: 4096,
        skillsBytes: 200_000,
        sessionsBytes: 4_000_000,
        totalUncompressedBytes: 4_207_680,
        estimatedCompressedBytes: 620_000,
        softWarningBytes: 80 * 1024 * 1024,
        hardLimitBytes: 100 * 1024 * 1024,
        withinHardLimit: true,
      },
      warnings: ["为控制在 100 MiB 硬上限内，已排除 5 条较旧会话。"],
    }));
    ports.workspaceTransfer.pickExportPath = vi.fn(
      async () => "/tmp/my-pc.fyagent-pack",
    );
    ports.workspaceTransfer.exportPack = vi.fn(async (req) => ({
      path: req.targetPath,
      packId: "fypk-unit-1",
      compressedBytes: 615_000,
      uncompressedBytes: 4_207_680,
      fileSha256: "f".repeat(64),
      hasEncryptedSecrets: Boolean(req.passphrase),
      counts: {
        models: 2,
        customTemplates: 1,
        mcpServers: 3,
        prompts: 2,
        skills: 4,
        sessionsIncluded: 42,
        sessionsExcluded: 5,
      },
      warnings: [],
    }));

    renderDialog(ports);

    await user.click(screen.getByRole("button", { name: /仅保留最近 6 轮/ }));

    await waitFor(() =>
      expect(ports.workspaceTransfer.previewExport).toHaveBeenCalledWith(
        expect.objectContaining({ sessionMode: "compact_context" }),
      ),
    );
    expect(await screen.findByText(/预计体积：/)).toBeVisible();

    await user.click(
      screen.getByRole("checkbox", {
        name: "包含 API Key（设置口令加密，官方登录账号不导出）",
      }),
    );
    await user.type(
      screen.getByPlaceholderText("输入不少于 6 位的加密口令"),
      "hardware-pass-2026",
    );
    await user.click(screen.getByRole("button", { name: "导出换机包" }));

    await waitFor(() =>
      expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledWith(
        expect.objectContaining({
          targetPath: "/tmp/my-pc.fyagent-pack",
          passphrase: "hardware-pass-2026",
        }),
      ),
    );
    expect(await screen.findByText(/换机包已导出/)).toBeVisible();
    expect(screen.getByText("/tmp/my-pc.fyagent-pack")).toBeVisible();
  });

  it("clears stale preview and blocks import when switching to an unreadable pack (#470)", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    const makePreview = (path: string, models: number, prompts: number) => ({
      path,
      manifest: {
        schema: "fyagent-workspace-pack/v1",
        packId: `pack-${path}`,
        exportedAt: 1763550000,
        appVersion: "0.4.18",
        platform: "windows",
        hasEncryptedSecrets: false,
        sessionProjectionMode: "full_dialogue" as const,
        payloadSha256: "a".repeat(64),
        uncompressedBytes: 2048,
        compressedBytes: 865,
        budgetLimitBytes: 100 * 1024 * 1024,
        counts: {
          models,
          customTemplates: 0,
          mcpServers: 0,
          prompts,
          skills: 0,
          sessionsIncluded: 0,
          sessionsExcluded: 0,
        },
        warnings: [],
      },
      secretsLocked: false,
      decryptedApiKeyTargets: [],
      modelTargets: models > 0 ? (["codex"] as const).slice() : [],
      strictSessionCount: 0,
      portableSessionCount: 0,
      warnings: [],
    });

    const pickQueue: Array<string | null> = [
      "/tmp/pack-a.fyagent-pack",
      null,
      "/tmp/pack-b-missing.fyagent-pack",
      "/tmp/pack-c.fyagent-pack",
    ];
    ports.workspaceTransfer.pickImportFile = vi.fn(
      async () => pickQueue.shift() ?? null,
    );
    ports.workspaceTransfer.inspectPack = vi.fn(async (req) => {
      if (req.path.includes("pack-b")) {
        throw new Error("文件不存在：pack-b");
      }
      if (req.path.includes("pack-c")) {
        return makePreview(req.path, 0, 2);
      }
      return makePreview(req.path, 1, 1);
    });
    ports.workspaceTransfer.applyImport = vi.fn(async () => ({
      modelsApplied: 0,
      modelsSkipped: 0,
      templatesImported: 0,
      mcpImported: 0,
      promptsImported: 2,
      skillsImported: 0,
      sessionsArchived: 0,
      warnings: [],
    }));

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "导入换机包" }));

    // 1. Pick valid pack A
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 换机包" }),
    );
    expect(await screen.findByText("提示词：1 条")).toBeVisible();
    const confirmBtn = screen.getByRole("button", { name: "确认导入所选内容" });
    expect(confirmBtn).toBeEnabled();

    // 2. Open picker and cancel -> keeps A intact
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 换机包" }),
    );
    expect(screen.getByText("/tmp/pack-a.fyagent-pack")).toBeVisible();
    expect(confirmBtn).toBeEnabled();

    // 3. Switch to unreadable pack B -> clears A preview and disables confirm
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 换机包" }),
    );
    expect(await screen.findByText("文件不存在：pack-b")).toBeVisible();
    expect(screen.queryByText("/tmp/pack-a.fyagent-pack")).toBeNull();
    expect(confirmBtn).toBeDisabled();
    expect(ports.workspaceTransfer.applyImport).not.toHaveBeenCalled();

    // 4. Switch to valid pack C -> submits only C
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 换机包" }),
    );
    expect(await screen.findByText("提示词：2 条")).toBeVisible();
    expect(confirmBtn).toBeEnabled();
    await user.click(confirmBtn);
    await waitFor(() =>
      expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledTimes(1),
    );
    expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledWith(
      expect.objectContaining({
        path: "/tmp/pack-c.fyagent-pack",
        importPrompts: true,
        importModels: false,
      }),
    );
  });

  it("shows prompts count and disables empty categories in import preview (#473)", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.pickImportFile = vi.fn(
      async () => "/tmp/prompts-and-models.fyagent-pack",
    );
    ports.workspaceTransfer.inspectPack = vi.fn(async (req) => ({
      path: req.path,
      manifest: {
        schema: "fyagent-workspace-pack/v1",
        packId: "fypk-473",
        exportedAt: 1763550000,
        appVersion: "0.4.18",
        platform: "windows",
        hasEncryptedSecrets: false,
        sessionProjectionMode: "full_dialogue" as const,
        payloadSha256: "b".repeat(64),
        uncompressedBytes: 1200,
        compressedBytes: 865,
        budgetLimitBytes: 100 * 1024 * 1024,
        counts: {
          models: 1,
          customTemplates: 0,
          mcpServers: 0,
          prompts: 1,
          skills: 0,
          sessionsIncluded: 0,
          sessionsExcluded: 0,
        },
        warnings: [],
      },
      secretsLocked: false,
      decryptedApiKeyTargets: [],
      modelTargets: (["codex"] as const).slice(),
      strictSessionCount: 0,
      portableSessionCount: 0,
      warnings: [],
    }));
    ports.workspaceTransfer.applyImport = vi.fn(async () => ({
      modelsApplied: 0,
      modelsSkipped: 0,
      templatesImported: 0,
      mcpImported: 0,
      promptsImported: 1,
      skillsImported: 0,
      sessionsArchived: 0,
      warnings: [],
    }));

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "导入换机包" }));
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 换机包" }),
    );

    expect(await screen.findByText("模型：1 端")).toBeVisible();
    expect(screen.getByText("提示词：1 条")).toBeVisible();

    // Empty categories are disabled and unchecked by default
    const skillsCb = screen.getByRole("checkbox", { name: "Skills（0 项）" });
    expect(skillsCb).toBeDisabled();
    expect(skillsCb).not.toBeChecked();

    // Unchecking models once leaves only prompts selected
    const modelsCb = screen.getByRole("checkbox", { name: "模型配置（1 端）" });
    const promptsCb = screen.getByRole("checkbox", {
      name: "全局提示词（1 条）",
    });
    expect(modelsCb).toBeChecked();
    expect(promptsCb).toBeChecked();

    await user.click(modelsCb);
    await user.click(promptsCb);
    expect(screen.getByText("请至少勾选一项要导入的内容。")).toBeVisible();
    expect(
      screen.getByRole("button", { name: "确认导入所选内容" }),
    ).toBeDisabled();

    await user.click(promptsCb);
    await user.click(screen.getByRole("button", { name: "确认导入所选内容" }));
    await waitFor(() =>
      expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledWith(
        expect.objectContaining({
          importModels: false,
          importPrompts: true,
          importSkills: false,
          importMcp: false,
        }),
      ),
    );
  });

  it("shows export result status immediately and clears stale success on cancel or failure (#475)", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.previewExport = vi.fn(async () => ({
      counts: {
        models: 1,
        customTemplates: 0,
        mcpServers: 0,
        prompts: 1,
        skills: 0,
        sessionsIncluded: 0,
        sessionsExcluded: 0,
      },
      apiKeyCount: 0,
      breakdown: {
        modelsBytes: 512,
        templatesBytes: 0,
        mcpBytes: 0,
        promptsBytes: 256,
        skillsBytes: 0,
        sessionsBytes: 0,
        totalUncompressedBytes: 768,
        estimatedCompressedBytes: 865,
        softWarningBytes: 80 * 1024 * 1024,
        hardLimitBytes: 100 * 1024 * 1024,
        withinHardLimit: true,
      },
      warnings: [],
    }));
    const paths: Array<string | null> = [
      "C:\\FyUAT\\first.fyagent-pack",
      null,
      "C:\\FyUAT\\fail.fyagent-pack",
    ];
    ports.workspaceTransfer.pickExportPath = vi.fn(
      async () => paths.shift() ?? null,
    );
    ports.workspaceTransfer.exportPack = vi
      .fn()
      .mockResolvedValueOnce({
        path: "C:\\FyUAT\\first.fyagent-pack",
        packId: "pack-1",
        compressedBytes: 865,
        uncompressedBytes: 1024,
        fileSha256: "a".repeat(64),
        hasEncryptedSecrets: false,
        counts: {
          models: 1,
          customTemplates: 0,
          mcpServers: 0,
          prompts: 1,
          skills: 0,
          sessionsIncluded: 0,
          sessionsExcluded: 0,
        },
        warnings: [],
      })
      .mockRejectedValueOnce(new Error("磁盘写入失败"));

    renderDialog(ports);

    // 1. Success shows status region with filename and full path
    await user.click(screen.getByRole("button", { name: "导出换机包" }));
    const status = await screen.findByRole("status", {
      name: "换机包导出结果",
    });
    expect(status).toHaveTextContent("first.fyagent-pack");
    expect(status).toHaveTextContent("C:\\FyUAT\\first.fyagent-pack");

    // 2. Cancel clears previous success
    await user.click(screen.getByRole("button", { name: "导出换机包" }));
    expect(await screen.findByText(/已取消保存/)).toBeVisible();
    expect(screen.queryByText(/first\.fyagent-pack/)).toBeNull();

    // 3. Failure clears previous status and shows error
    await user.click(screen.getByRole("button", { name: "导出换机包" }));
    expect(await screen.findByText("磁盘写入失败")).toBeVisible();
    expect(screen.queryByText(/已取消保存/)).toBeNull();
  });

  it("inspects, unlocks passphrase-encrypted secrets, and imports a .fyagent-pack", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.pickImportFile = vi.fn(
      async () => "/tmp/from-old-pc.fyagent-pack",
    );
    ports.workspaceTransfer.inspectPack = vi.fn(async (req) => {
      const unlocked = req.passphrase === "unlock-pass";
      return {
        path: req.path,
        manifest: {
          schema: "fyagent-workspace-pack/v1",
          packId: "fypk-old",
          exportedAt: 1763550000,
          appVersion: "0.4.16",
          platform: "macos",
          hasEncryptedSecrets: true,
          sessionProjectionMode: "full_dialogue" as const,
          payloadSha256: "c".repeat(64),
          uncompressedBytes: 500_000,
          compressedBytes: 90_000,
          budgetLimitBytes: 100 * 1024 * 1024,
          counts: {
            models: 2,
            customTemplates: 1,
            mcpServers: 2,
            prompts: 1,
            skills: 2,
            sessionsIncluded: 12,
            sessionsExcluded: 0,
          },
          warnings: [],
        },
        secretsLocked: !unlocked,
        decryptedApiKeyTargets: unlocked
          ? (["codex", "claude"] as const).slice()
          : [],
        modelTargets: (["codex", "claude"] as const).slice(),
        strictSessionCount: 7,
        portableSessionCount: 5,
        warnings: [],
      };
    });
    ports.workspaceTransfer.applyImport = vi.fn(async () => ({
      modelsApplied: 2,
      modelsSkipped: 0,
      templatesImported: 1,
      mcpImported: 2,
      promptsImported: 1,
      skillsImported: 2,
      sessionsArchived: 12,
      sessionArchiveDir: "~/.fyagent/imported-sessions/fypk-old",
      warnings: [],
    }));

    renderDialog(ports);

    await user.click(screen.getByRole("tab", { name: "导入换机包" }));
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 换机包" }),
    );

    expect(
      await screen.findByPlaceholderText("输入导出时设置的加密口令"),
    ).toBeVisible();
    await user.type(
      screen.getByPlaceholderText("输入导出时设置的加密口令"),
      "unlock-pass",
    );
    await user.click(screen.getByRole("button", { name: "解锁加密密钥" }));
    expect(await screen.findByText(/已解锁 2 端加密 API Key/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "确认导入所选内容" }));
    await waitFor(() =>
      expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledWith(
        expect.objectContaining({
          path: "/tmp/from-old-pc.fyagent-pack",
          passphrase: "unlock-pass",
        }),
      ),
    );
    expect(await screen.findByText(/模型写入 2 端/)).toBeVisible();
  });

  it("discovers SSH config hosts, previews agentless target files, and pushes directly", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.listSshHosts = vi.fn(async () => [
      {
        alias: "dev-box",
        hostName: "10.0.0.12",
        user: "alice",
        port: 2222,
        identityFile: "~/.ssh/id_ed25519",
      },
    ]);
    ports.workspaceTransfer.testSshTarget = vi.fn(async () => ({
      ok: true,
      remoteHome: "/Users/alice",
      message: "SSH 连通正常",
    }));
    ports.workspaceTransfer.previewSshPush = vi.fn(async () => ({
      destination: "alice@dev-box",
      remoteHome: "/Users/alice",
      reachable: true,
      files: [
        {
          remotePath: "~/.codex/config.toml",
          category: "model_config" as const,
          bytes: 380,
          mode: "644",
          containsSecret: false,
          action: "update" as const,
        },
        {
          remotePath: "~/.codex/auth.json",
          category: "model_config" as const,
          bytes: 60,
          mode: "600",
          containsSecret: true,
          action: "create" as const,
        },
      ],
      totalBytes: 440,
      warnings: [],
    }));
    ports.workspaceTransfer.applySshPush = vi.fn(async () => ({
      ok: true,
      backupDir: "/Users/alice/.fyagent-remote-backups/20261119T143000Z",
      outcomes: [
        {
          remotePath: "~/.codex/config.toml",
          ok: true,
          action: "updated",
          message: "已备份原文件并更新生效",
        },
        {
          remotePath: "~/.codex/auth.json",
          ok: true,
          action: "created",
          message: "已创建并生效",
        },
      ],
      warnings: [],
    }));

    renderDialog(ports);

    await user.click(screen.getByRole("tab", { name: "推送到 SSH" }));
    const hostChip = await screen.findByRole("button", {
      name: /dev-box \(10\.0\.0\.12\)/,
    });
    await user.click(hostChip);

    await user.click(screen.getByRole("button", { name: "测试 SSH 连通性" }));
    expect(await screen.findByText(/已连通 · \/Users\/alice/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "预览远端推送清单" }));
    expect(await screen.findByText("~/.codex/auth.json")).toBeVisible();
    expect(screen.getByText("chmod 600")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "确认推送配置文件" }));
    await waitFor(() =>
      expect(ports.workspaceTransfer.applySshPush).toHaveBeenCalledWith(
        expect.objectContaining({
          target: expect.objectContaining({
            host: "dev-box",
            user: "alice",
            port: 2222,
          }),
        }),
      ),
    );
    expect(await screen.findByText(/推送已完成/)).toBeVisible();
  });

  describe.each(["ssh", "wsl"] as const)("%s preview", (transport) => {
    it.each(["target", "mapping", "selection"])(
      "requires a fresh preview after editing the %s during a pending preview",
      async (edit) => {
        const user = userEvent.setup();
        const ports = createBrowserFeaturePorts();
        const ssh = transport === "ssh";
        ports.workspaceTransfer.listWslDistros = vi.fn(async () => ({
          supported: true,
          available: true,
          distros: [],
        }));
        const result: RemotePushPreviewResult = {
          destination: "current",
          reachable: true,
          files: [
            {
              remotePath: "~/.codex/config.toml",
              category: "model_config",
              bytes: 1,
              mode: "644",
              containsSecret: false,
              action: "create",
            },
          ],
          totalBytes: 1,
          warnings: [],
        };
        let finishOld!: (result: RemotePushPreviewResult) => void;
        const oldPreview = new Promise<RemotePushPreviewResult>((resolve) => {
          finishOld = resolve;
        });
        let finishNew!: (result: RemotePushPreviewResult) => void;
        const newPreview = new Promise<RemotePushPreviewResult>((resolve) => {
          finishNew = resolve;
        });
        const port = ports.workspaceTransfer;
        const preview = vi
          .spyOn(port, ssh ? "previewSshPush" : "previewWslSync")
          .mockReturnValueOnce(oldPreview)
          .mockReturnValueOnce(newPreview);
        const apply = vi
          .spyOn(port, ssh ? "applySshPush" : "applyWslSync")
          .mockResolvedValue({
            ok: true,
            backupDir: "~",
            outcomes: [],
            warnings: [],
          });
        renderDialog(ports);
        await user.click(
          screen.getByRole("tab", {
            name: ssh ? "推送到 SSH" : "同步到 WSL",
          }),
        );
        const panel = within(screen.getByRole("tabpanel"));
        const target = ssh
          ? panel.getByPlaceholderText("例如 dev-box 或 10.0.0.12")
          : panel.getByRole("textbox", { name: "发行版名称" });
        const previewName = ssh ? "预览远端推送清单" : "预览 WSL 同步清单";
        const applyName = ssh ? "确认推送配置文件" : "确认同步到 WSL";
        await user.type(target, "host-a");
        await user.click(screen.getByRole("button", { name: previewName }));

        if (edit === "target") {
          await user.clear(target);
          await user.type(target, "host-b");
        } else if (edit === "mapping") {
          await user.click(panel.getByText(/自定义目录映射/));
          await user.type(
            panel.getByRole("textbox", { name: "目标根目录" }),
            "~/new",
          );
        } else {
          await user.click(
            panel.getByRole("checkbox", { name: /Skills 纯文本目录/ }),
          );
        }

        if (edit === "mapping") {
          await user.click(screen.getByRole("button", { name: previewName }));
        }
        await act(async () => finishOld({ ...result, destination: "stale" }));
        expect(screen.queryByText(/目标 stale/)).toBeNull();
        expect(screen.queryByRole("button", { name: applyName })).toBeNull();
        expect(apply).not.toHaveBeenCalled();
        if (edit === "mapping") {
          expect(
            screen.getByRole("button", { name: "正在探测…" }),
          ).toBeDisabled();
        } else {
          await user.click(screen.getByRole("button", { name: previewName }));
        }
        await act(async () => finishNew(result));
        await user.click(
          await screen.findByRole("button", { name: applyName }),
        );
        expect(preview).toHaveBeenCalledTimes(2);
        const submitted = apply.mock.calls[0]?.[0];
        const expectedHost = edit === "target" ? "host-b" : "host-a";
        expect(submitted).toBe(preview.mock.calls[1]?.[0]);
        expect(submitted).toMatchObject({
          ...(ssh
            ? { target: { host: expectedHost } }
            : { distro: expectedHost }),
          ...(edit === "mapping" ? { pathMapping: { homeRoot: "~/new" } } : {}),
          selection: { includeSkills: edit !== "selection" },
        });
      },
    );
  });

  it("rejects invalid SSH ports instead of silently falling back and renders outcome warnings", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.workspaceTransfer.listSshHosts = vi.fn(async () => []);
    ports.workspaceTransfer.testSshTarget = vi.fn(async () => ({
      ok: true,
      remoteHome: "/Users/dev",
      message: "SSH 连通正常",
    }));

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "推送到 SSH" }));
    await user.type(
      screen.getByPlaceholderText("例如 dev-box 或 10.0.0.12"),
      "dev-box",
    );
    await user.type(screen.getByPlaceholderText("22"), "99999");
    await user.click(screen.getByRole("button", { name: "测试 SSH 连通性" }));

    expect(
      await screen.findByText("SSH 端口必须为 1–65535 之间的正整数。"),
    ).toBeVisible();
    expect(ports.workspaceTransfer.testSshTarget).not.toHaveBeenCalled();
  });

  it("saves SSH host profiles with custom path mapping and previews/applies WSL sync", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.listSshHosts = vi.fn(async () => []);
    ports.workspaceTransfer.listSshPushProfiles = vi.fn(async () => []);
    ports.workspaceTransfer.saveSshPushProfile = vi.fn(async (req) => ({
      id: "ssh-profile-test1",
      name: req.name,
      host: req.host,
      user: req.user ?? undefined,
      port: req.port ?? undefined,
      identityFile: req.identityFile ?? undefined,
      pathMapping: req.pathMapping ?? {},
      updatedAt: 1764000000,
    }));
    ports.workspaceTransfer.listWslDistros = vi.fn(async () => ({
      supported: true,
      available: true,
      distros: [
        {
          name: "DevEnv-24",
          state: "Running",
          version: 2,
          isDefault: true,
        },
      ],
    }));
    ports.workspaceTransfer.previewWslSync = vi.fn(async (req) => ({
      destination: `WSL:${req.distro}`,
      remoteHome: "/Users/dev",
      reachable: true,
      files: [
        {
          remotePath: "~/work-env/.codex/auth.json",
          category: "model_config" as const,
          bytes: 64,
          mode: "600",
          containsSecret: true,
          action: "create" as const,
          summary: "Codex API 凭据 · api.deepseek.com（密钥已隐藏）",
        },
      ],
      totalBytes: 64,
      warnings: [],
    }));
    ports.workspaceTransfer.applyWslSync = vi.fn(async () => ({
      ok: true,
      backupDir: "~/.fyagent-wsl-backups/20261125T180000Z",
      outcomes: [
        {
          remotePath: "~/work-env/.codex/auth.json",
          ok: true,
          action: "created",
          message: "已创建并生效",
        },
      ],
      warnings: [],
    }));

    renderDialog(ports);

    // 1. Save an SSH profile with custom path mapping
    await user.click(screen.getByRole("tab", { name: "推送到 SSH" }));
    const sshPanel = screen.getByRole("tabpanel");
    await user.type(
      within(sshPanel).getByPlaceholderText("例如 dev-box 或 10.0.0.12"),
      "gpu-node",
    );
    await user.click(
      within(sshPanel).getByText(
        /自定义目录映射（选填，留空默认使用 \$HOME 标准目录）/,
      ),
    );
    await user.type(
      within(sshPanel).getByPlaceholderText("留空默认 ~，如 ~/work-env"),
      "~/work-env",
    );
    await user.click(
      within(sshPanel).getByRole("button", { name: "存为常用主机" }),
    );
    await user.clear(within(sshPanel).getByPlaceholderText("例如 GPU 开发机"));
    await user.type(
      within(sshPanel).getByPlaceholderText("例如 GPU 开发机"),
      "GPU 主节点",
    );
    await user.click(
      within(sshPanel).getByRole("button", { name: "保存主机档案" }),
    );

    await waitFor(() =>
      expect(ports.workspaceTransfer.saveSshPushProfile).toHaveBeenCalledWith(
        expect.objectContaining({
          name: "GPU 主节点",
          host: "gpu-node",
          pathMapping: { homeRoot: "~/work-env" },
        }),
      ),
    );

    // 2. Switch to WSL tab, preview with redacted summary, and sync
    await user.click(screen.getByRole("tab", { name: "同步到 WSL" }));
    expect(
      await screen.findByRole("button", { name: /DevEnv-24/ }),
    ).toBeVisible();
    await user.click(screen.getByRole("button", { name: "预览 WSL 同步清单" }));
    expect(
      await screen.findByText(/Codex API 凭据 · api\.deepseek\.com/),
    ).toBeVisible();

    await user.click(screen.getByRole("button", { name: "确认同步到 WSL" }));
    await waitFor(() =>
      expect(ports.workspaceTransfer.applyWslSync).toHaveBeenCalledWith(
        expect.objectContaining({ distro: "DevEnv-24" }),
      ),
    );
    expect(await screen.findByText(/WSL 同步已完成/)).toBeVisible();
  });
});
