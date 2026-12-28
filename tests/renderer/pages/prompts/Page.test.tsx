import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  createMemoryRouter,
  RouterProvider,
  useLocation,
  useNavigate,
} from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { featureKeys } from "@/shared/features/queries";
import { PromptsPage } from "@/pages/prompts/Page";
import { FDE_PROMPT_PRESETS } from "@/pages/prompts/presets";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import { PrimaryBlockerProvider } from "@/shared/ui/PrimaryBlocker";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";
import {
  PROMPT_APP_IDS,
  type ManagedPrompt,
  type PromptAppId,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function prompt(
  id: string,
  name: string,
  enabled = false,
  content = `${name} content`,
): ManagedPrompt {
  return {
    id,
    name,
    description: `${name} description`,
    content,
    enabled,
    createdAt: 1_700_000_000,
    updatedAt: 1_700_000_100,
  };
}

function emptyStores(): Record<PromptAppId, ManagedPrompt[]> {
  return {
    claude: [],
    codex: [],
    gemini: [],
    grokbuild: [],
    opencode: [],
    openclaw: [],
    hermes: [],
  };
}

function clonePrompt(value: ManagedPrompt): ManagedPrompt {
  return { ...value };
}

function statefulPorts(
  initial: Partial<Record<PromptAppId, ManagedPrompt[]>> = {},
) {
  const stores: Record<PromptAppId, ManagedPrompt[]> = emptyStores();
  for (const app of PROMPT_APP_IDS) {
    stores[app] = (initial[app] ?? []).map(clonePrompt);
  }
  const liveFiles: Record<PromptAppId, string | null> = Object.fromEntries(
    PROMPT_APP_IDS.map((app) => [app, null]),
  ) as Record<PromptAppId, string | null>;
  const ports = createBrowserFeaturePorts();
  ports.prompts.getAll = vi.fn(async (app: PromptAppId) =>
    stores[app].map(clonePrompt),
  );
  ports.prompts.getCurrentFileContent = vi.fn(
    async (app: PromptAppId) => liveFiles[app],
  );
  ports.prompts.upsert = vi.fn(
    async (app: PromptAppId, value: ManagedPrompt) => {
      const current = stores[app];
      const index = current.findIndex((candidate) => candidate.id === value.id);
      if (index >= 0) current[index] = clonePrompt(value);
      else current.unshift(clonePrompt(value));
      if (value.enabled) liveFiles[app] = value.content;
      else if (!current.some((candidate) => candidate.enabled))
        liveFiles[app] = null;
    },
  );
  ports.prompts.enable = vi.fn(async (app: PromptAppId, id: string) => {
    stores[app] = stores[app].map((candidate) => ({
      ...candidate,
      enabled: candidate.id === id,
    }));
    liveFiles[app] =
      stores[app].find((candidate) => candidate.id === id)?.content ?? null;
  });
  ports.prompts.delete = vi.fn(async (app: PromptAppId, id: string) => {
    stores[app] = stores[app].filter((candidate) => candidate.id !== id);
  });
  ports.prompts.importFromFile = vi.fn(async (app: PromptAppId) => {
    const imported = prompt(`${app}-imported`, `${app} imported`);
    stores[app].unshift(imported);
    return imported.id;
  });
  return { ports, stores, liveFiles };
}

function PromptsRouteFixture({
  showNavigationControl,
}: {
  showNavigationControl: boolean;
}) {
  const navigate = useNavigate();
  return (
    <PrimaryBlockerProvider>
      {showNavigationControl ? (
        <button
          type="button"
          aria-label="打开记忆测试目标"
          style={{
            position: "absolute",
            width: 1,
            height: 1,
            overflow: "hidden",
          }}
          onClick={() => void navigate("/memory")}
        >
          打开记忆测试目标
        </button>
      ) : null}
      <PromptsPage />
    </PrimaryBlockerProvider>
  );
}

function CaptureQueryClient({
  capture,
}: {
  capture: (client: QueryClient) => void;
}) {
  capture(useQueryClient());
  return null;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function renderPrompts(
  ports: FeaturePorts,
  {
    showNavigationControl = false,
    initialEntry = "/prompts",
    captureClient,
  }: {
    showNavigationControl?: boolean;
    initialEntry?: string;
    captureClient?: (client: QueryClient) => void;
  } = {},
) {
  const router = createMemoryRouter(
    [
      {
        path: "/prompts",
        element: (
          <PromptsRouteFixture showNavigationControl={showNavigationControl} />
        ),
      },
      { path: "/memory", element: <h1>记忆目标页</h1> },
    ],
    { initialEntries: [initialEntry] },
  );
  render(
    <FeatureProvider ports={ports}>
      {captureClient && <CaptureQueryClient capture={captureClient} />}
      <RouterProvider router={router} />
    </FeatureProvider>,
  );
  return router;
}

function PersistentPromptsFixture() {
  const location = useLocation();
  return (
    <PrimaryBlockerProvider>
      <PersistentSurface active={location.pathname === "/prompts"}>
        <PromptsPage />
      </PersistentSurface>
    </PrimaryBlockerProvider>
  );
}

describe("PromptsPage native business management", () => {
  it.each(["save", "create", "import", "delete", "enable", "disable"] as const)(
    "#363 %s rereads after writing and ignores old snapshots in either completion order",
    async (operation) => {
      for (const oldFirst of [true, false]) {
        const initiallyEnabled =
          operation === "save" || operation === "disable";
        const { ports, stores, liveFiles } = statefulPorts({
          claude: [prompt("existing", "Existing", initiallyEnabled)],
          codex: [prompt("other", "Other")],
        });
        liveFiles.claude = initiallyEnabled ? "Existing content" : null;
        let client!: QueryClient;
        const user = userEvent.setup();
        renderPrompts(ports, {
          captureClient: (value) => {
            client = value;
          },
        });
        await screen.findByRole("heading", { name: "Existing" });

        let editorDialog: HTMLElement | null = null;
        if (operation === "create") {
          await user.click(screen.getByRole("button", { name: "新建提示词" }));
          editorDialog = await screen.findByRole("dialog", {
            name: "新建 Claude Code 提示词",
          });
        } else if (operation === "save") {
          await user.click(screen.getByRole("button", { name: "编辑" }));
          editorDialog = await screen.findByRole("dialog", {
            name: "编辑 Existing",
          });
        }
        if (editorDialog) {
          fireEvent.change(
            within(editorDialog).getByRole("textbox", { name: "名称" }),
            { target: { value: "Updated" } },
          );
          fireEvent.change(
            within(editorDialog).getByRole("textbox", { name: "内容" }),
            { target: { value: "Updated content" } },
          );
        }

        const oldLibrary = deferred<ManagedPrompt[]>();
        const oldLive = deferred<string | null>();
        const other = deferred<ManagedPrompt[]>();
        const newReads = deferred<void>();
        let snapshot!: ManagedPrompt[];
        let liveSnapshot!: string | null;
        const getAll = ports.prompts.getAll;
        const getLive = ports.prompts.getCurrentFileContent;
        ports.prompts.getAll = vi
          .fn(async (app) => {
            if (app === "codex") return other.promise;
            await newReads.promise;
            return getAll(app);
          })
          .mockImplementationOnce(() => {
            snapshot = stores.claude.map(clonePrompt);
            return oldLibrary.promise;
          });
        ports.prompts.getCurrentFileContent = vi
          .fn(async (app) => {
            await newReads.promise;
            return getLive(app);
          })
          .mockImplementationOnce(() => {
            liveSnapshot = liveFiles.claude;
            return oldLive.promise;
          });
        const reads = [
          client
            .fetchQuery({
              queryKey: featureKeys.prompts("claude"),
              queryFn: () => ports.prompts.getAll("claude"),
              staleTime: 0,
            })
            .catch(() => undefined),
          client
            .fetchQuery({
              queryKey: featureKeys.promptLiveFile("claude"),
              queryFn: () => ports.prompts.getCurrentFileContent("claude"),
              staleTime: 0,
            })
            .catch(() => undefined),
          client.fetchQuery({
            queryKey: featureKeys.prompts("codex"),
            queryFn: () => ports.prompts.getAll("codex"),
            staleTime: 0,
          }),
        ];
        expect(
          client.getQueryState(featureKeys.prompts("claude"))?.fetchStatus,
        ).toBe("fetching");
        expect(
          client.getQueryState(featureKeys.promptLiveFile("claude"))
            ?.fetchStatus,
        ).toBe("fetching");

        if (operation === "save" && editorDialog)
          await user.click(
            within(editorDialog).getByRole("button", { name: "保存" }),
          );
        else if (operation === "create" && editorDialog)
          await user.click(
            within(editorDialog).getByRole("button", { name: "仅保存草稿" }),
          );
        else if (operation === "import")
          await user.click(screen.getByRole("button", { name: "从文件导入" }));
        else if (operation === "delete") {
          await user.click(screen.getByRole("button", { name: "删除" }));
          await user.click(
            within(
              screen.getByRole("dialog", { name: "删除 Existing" }),
            ).getByRole("button", { name: "确认" }),
          );
        } else
          await user.click(
            screen.getByRole("switch", {
              name: `${initiallyEnabled ? "停用" : "启用"}Existing`,
            }),
          );

        const success = {
          save: "提示词已保存",
          create: "提示词已创建",
          import: "提示词已从文件导入",
          delete: "提示词已删除",
          enable: "提示词已启用",
          disable: "提示词已停用",
        }[operation];
        if (oldFirst)
          await act(async () => {
            oldLibrary.resolve(snapshot);
            oldLive.resolve(liveSnapshot);
          });
        await act(async () => {
          newReads.resolve();
        });
        await screen.findByText(success, { exact: true });
        await waitFor(() =>
          expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
        );
        if (!oldFirst)
          await act(async () => {
            oldLibrary.resolve(snapshot);
            oldLive.resolve(liveSnapshot);
          });
        expect(client.getQueryData(featureKeys.prompts("claude"))).toEqual(
          stores.claude,
        );
        expect(client.getQueryData(featureKeys.promptLiveFile("claude"))).toBe(
          liveFiles.claude,
        );
        if (operation === "delete")
          expect(
            screen.queryByRole("heading", { name: "Existing" }),
          ).not.toBeInTheDocument();
        else {
          const expectedName =
            operation === "save" || operation === "create"
              ? "Updated"
              : operation === "import"
                ? "claude imported"
                : "Existing";
          expect(
            screen.getByRole("heading", { name: expectedName }),
          ).toBeVisible();
          expect(
            screen.getByRole("button", { name: new RegExp(expectedName) }),
          ).toBeVisible();
          expect(screen.getByRole("textbox", { name: "内容" })).toHaveValue(
            stores.claude.find((item) => item.name === expectedName)?.content,
          );
        }
        if (liveFiles.claude !== null) {
          expect(
            screen.getByRole("textbox", { name: "当前使用的内容" }),
          ).toHaveValue(liveFiles.claude);
        } else if (operation === "delete") {
          expect(screen.getByText("Claude Code 还没有提示词")).toBeVisible();
          expect(
            screen.queryByRole("textbox", { name: "当前使用的内容" }),
          ).not.toBeInTheDocument();
        } else
          expect(
            screen.getByText("当前没有使用中的内容。"),
          ).toBeInTheDocument();
        expect(
          client.getQueryState(featureKeys.prompts("codex"))?.fetchStatus,
        ).toBe("fetching");
        await act(async () => {
          other.resolve(stores.codex.map(clonePrompt));
          await Promise.all(reads);
        });
        expect(client.getQueryData(featureKeys.prompts("codex"))).toEqual(
          stores.codex,
        );
        cleanup();
      }
    },
  );

  it.each(["library", "live"])(
    "#363 retains the failed %s read cache without success",
    async (failedRead) => {
      const { ports, liveFiles } = statefulPorts({
        claude: [prompt("existing", "Existing", true)],
      });
      liveFiles.claude = "Existing content";
      let client!: QueryClient;
      const user = userEvent.setup();
      renderPrompts(ports, {
        captureClient: (value) => {
          client = value;
        },
      });
      await screen.findByRole("heading", { name: "Existing" });
      const key =
        failedRead === "library"
          ? featureKeys.prompts("claude")
          : featureKeys.promptLiveFile("claude");
      const previous = client.getQueryData(key);
      client.setDefaultOptions({ queries: { retry: false } });
      if (failedRead === "library") {
        let wrote = false;
        const baseUpsert = ports.prompts.upsert;
        const baseGetAll = ports.prompts.getAll;
        ports.prompts.upsert = vi.fn(async (targetApp, value) => {
          await baseUpsert(targetApp, value);
          wrote = true;
        });
        ports.prompts.getAll = vi.fn(async (targetApp) => {
          if (wrote) throw new Error("unavailable");
          return baseGetAll(targetApp);
        });
      } else {
        ports.prompts.getCurrentFileContent = vi.fn(async () => {
          throw new Error("unavailable");
        });
      }
      await user.click(screen.getByRole("button", { name: "编辑" }));
      const dialog = await screen.findByRole("dialog", {
        name: "编辑 Existing",
      });
      fireEvent.change(within(dialog).getByRole("textbox", { name: "内容" }), {
        target: { value: "Changed" },
      });
      await user.click(within(dialog).getByRole("button", { name: "保存" }));
      expect(
        await screen.findByText(
          /写入可能已完成，但状态刷新失败。已保留上一次成功读取的数据/,
        ),
      ).toBeVisible();
      await waitFor(() =>
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
      );
      expect(client.getQueryData(key)).toEqual(previous);
      expect(
        screen.queryByText("提示词已保存", { exact: true }),
      ).not.toBeInTheDocument();
    },
  );

  it("opens the requested app and saves only to that prompt library", async () => {
    const { ports, stores } = statefulPorts({
      claude: [prompt("claude-one", "Claude rule")],
      codex: [prompt("codex-one", "Codex rule")],
    });
    const user = userEvent.setup();
    renderPrompts(ports, {
      initialEntry:
        "/prompts?target=codex&agentReturn=codex&agentSection=prompts",
    });
    await screen.findByRole("heading", { name: "Codex rule" });
    expect(screen.getByTestId("prompt-app-codex")).toHaveAttribute(
      "aria-current",
      "true",
    );
    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", {
      name: "编辑 Codex rule",
    });
    await user.type(
      within(dialog).getByRole("textbox", { name: "内容" }),
      " edited",
    );
    await user.click(
      within(dialog).getByRole("button", { name: "仅保存草稿" }),
    );
    await waitFor(() =>
      expect(stores.codex[0].content).toBe("Codex rule content edited"),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(stores.claude[0].content).toBe("Claude rule content");
    expect(ports.prompts.upsert).toHaveBeenCalledWith(
      "codex",
      expect.anything(),
    );
  });

  it.each(["unknown", "codex&target=claude"])(
    "ignores invalid or duplicate target %s",
    async (target) => {
      const { ports } = statefulPorts();
      renderPrompts(ports, { initialEntry: `/prompts?target=${target}` });
      expect(await screen.findByText("Claude Code 还没有提示词")).toBeVisible();
      expect(screen.getByRole("button", { name: "新建提示词" })).toBeVisible();
    },
  );

  it("freezes a hidden target and honors a new explicit target after returning", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("claude-one", "Claude rule")],
      codex: [prompt("codex-one", "Codex rule")],
    });
    const user = userEvent.setup();
    const router = createMemoryRouter(
      [{ path: "*", element: <PersistentPromptsFixture /> }],
      { initialEntries: ["/prompts?target=codex"] },
    );
    render(
      <FeatureProvider ports={ports}>
        <RouterProvider router={router} />
      </FeatureProvider>,
    );
    await screen.findByRole("heading", { name: "Codex rule" });
    await user.type(
      screen.getByRole("searchbox", { name: "搜索提示词" }),
      "Codex",
    );
    await user.click(screen.getByRole("tab", { name: "项目交付模板" }));

    await act(() => router.navigate("/agents?target=claude"));
    expect(screen.getByTestId("prompt-app-codex")).toHaveAttribute(
      "aria-current",
      "true",
    );
    await act(() => router.navigate("/prompts"));
    expect(screen.getByTestId("prompt-app-codex")).toHaveAttribute(
      "aria-current",
      "true",
    );
    expect(screen.getByRole("tab", { name: "项目交付模板" })).toHaveAttribute(
      "aria-selected",
      "true",
    );

    await act(() => router.navigate("/prompts?target=claude"));
    expect(screen.getByTestId("prompt-app-claude")).toHaveAttribute(
      "aria-current",
      "true",
    );
    expect(screen.getByRole("tab", { name: "项目交付模板" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await user.click(screen.getByRole("tab", { name: "我的提示词" }));
    expect(
      await screen.findByRole("heading", { name: "Claude rule" }),
    ).toBeVisible();
    expect(screen.getByRole("searchbox", { name: "搜索提示词" })).toHaveValue(
      "",
    );
    expect(ports.prompts.upsert).not.toHaveBeenCalled();
  });

  it("creates collision-resistant library IDs without requiring crypto.randomUUID", async () => {
    const uuid = vi.spyOn(crypto, "randomUUID").mockImplementation(() => {
      throw new Error("randomUUID unavailable");
    });
    try {
      const { ports, stores } = statefulPorts();
      const user = userEvent.setup();
      renderPrompts(ports);
      await screen.findByText("Claude Code 还没有提示词");
      await user.click(screen.getByRole("tab", { name: "项目交付模板" }));
      await user.click(screen.getByRole("button", { name: "使用此预设" }));
      const dialog = await screen.findByRole("dialog", {
        name: "新建 Claude Code 提示词",
      });
      await user.click(
        within(dialog).getByRole("button", { name: "仅保存草稿" }),
      );
      await waitFor(() => expect(stores.claude).toHaveLength(1));
      await waitFor(() =>
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
      );
      expect(stores.claude[0].id).toMatch(/^prompt-[0-9a-f]{32}$/u);
      expect(uuid).not.toHaveBeenCalled();
    } finally {
      uuid.mockRestore();
    }
  });

  it("previews presets without writes and saves independent disabled copies without changing the live prompt", async () => {
    const { ports, stores, liveFiles } = statefulPorts({
      claude: [prompt("active", "Active", true)],
    });
    liveFiles.claude = "Active content";
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Active" });
    const preset = FDE_PROMPT_PRESETS[0];
    for (let copy = 0; copy < 2; copy += 1) {
      await user.click(screen.getByRole("tab", { name: "项目交付模板" }));
      expect(screen.getByRole("textbox", { name: "预设内容" })).toHaveValue(
        preset.content,
      );
      expect(ports.prompts.upsert).toHaveBeenCalledTimes(copy);
      await user.click(screen.getByRole("button", { name: "使用此预设" }));
      const dialog = await screen.findByRole("dialog", {
        name: "新建 Claude Code 提示词",
      });
      expect(within(dialog).getByRole("textbox", { name: "内容" })).toHaveValue(
        preset.content,
      );
      expect(ports.prompts.upsert).toHaveBeenCalledTimes(copy);
      await user.click(
        within(dialog).getByRole("button", { name: "仅保存草稿" }),
      );
      await waitFor(() => expect(stores.claude).toHaveLength(copy + 2));
      await waitFor(() =>
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
      );
    }
    const copies = stores.claude.filter((item) => item.name === preset.name);
    expect(copies).toHaveLength(2);
    expect(new Set(copies.map((item) => item.id)).size).toBe(2);
    expect(copies.every((item) => !item.enabled && item.id !== preset.id)).toBe(
      true,
    );
    expect(liveFiles.claude).toBe("Active content");
    expect(ports.prompts.enable).not.toHaveBeenCalled();
  });

  it.each(PROMPT_APP_IDS)(
    "uses presets only in the selected %s library by default",
    async (app) => {
      const { ports, stores } = statefulPorts();
      const user = userEvent.setup();
      renderPrompts(ports);
      await screen.findByText("Claude Code 还没有提示词");
      await user.click(screen.getByTestId(`prompt-app-${app}`));
      await user.click(screen.getByRole("tab", { name: "项目交付模板" }));
      await waitFor(() =>
        expect(
          screen.getByRole("button", { name: "使用此预设" }),
        ).toBeEnabled(),
      );
      await user.click(screen.getByRole("button", { name: "使用此预设" }));
      const dialog = await screen.findByRole("dialog");
      await user.click(
        within(dialog).getByRole("button", { name: "仅保存草稿" }),
      );
      await waitFor(() => expect(stores[app]).toHaveLength(1));
      await waitFor(() =>
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
      );
      for (const other of PROMPT_APP_IDS.filter((id) => id !== app))
        expect(stores[other]).toEqual([]);
      expect(stores[app][0].enabled).toBe(false);
    },
  );

  it("lets the browser read and filter static presets without pretending native writes are available", async () => {
    const ports = createBrowserFeaturePorts();
    const upsert = vi.spyOn(ports.prompts, "upsert");
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByText("请使用 FyAgent 桌面应用", undefined, {
      timeout: 5_000,
    });
    await user.click(screen.getByRole("tab", { name: "项目交付模板" }));
    expect(screen.getByRole("button", { name: "使用此预设" })).toBeDisabled();
    await user.selectOptions(
      screen.getByRole("combobox", { name: "预设领域" }),
      "public",
    );
    await user.type(
      screen.getByRole("searchbox", { name: "搜索项目交付模板" }),
      "环保",
    );
    expect(
      screen.getByRole("heading", { name: "FDE · 环保监测与验收材料" }),
    ).toBeVisible();
    await user.type(
      screen.getByRole("searchbox", { name: "搜索项目交付模板" }),
      " absent",
    );
    expect(screen.getByText("没有匹配的项目交付模板")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "清空筛选" }));
    expect(screen.getByText("领域预设 · 30")).toBeVisible();
    expect(upsert).not.toHaveBeenCalled();
  });

  it("uses top capsule app switcher without CatalogRail and keeps all seven applications independent", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("claude-one", "Claude rule", true)],
      codex: [prompt("codex-one", "Codex rule")],
    });
    const user = userEvent.setup();
    renderPrompts(ports);

    const page = screen.getByTestId("prompts-page");
    const pageHeader = page.querySelector<HTMLElement>(
      ":scope > .fy-feature-header",
    );
    expect(pageHeader).not.toBeNull();
    expect(
      within(pageHeader!).getByRole("heading", {
        level: 1,
        name: "提示词管理",
      }),
    ).toBeVisible();
    expect(
      within(pageHeader!).getByRole("button", { name: "从文件导入" }),
    ).toBeVisible();
    expect(
      await within(pageHeader!).findByRole("button", { name: "新建提示词" }),
    ).toBeVisible();

    // Old third-column app rail is replaced by compact horizontal capsule switcher
    expect(document.querySelector(".fy-prompts-app-rail")).toBeNull();
    const switcher = screen.getByRole("navigation", { name: "提示词应用" });
    expect(switcher).toBeVisible();

    expect(
      await screen.findByRole("heading", { name: "Claude rule" }),
    ).toBeVisible();
    const detail = screen.getByRole("region", { name: "提示词详情" });
    const detailHead = detail.querySelector<HTMLElement>(
      ".fy-prompts-editor-head",
    );
    expect(detailHead).not.toBeNull();
    expect(
      within(detailHead!).getByRole("switch", { name: "停用Claude rule" }),
    ).toBeVisible();
    expect(
      within(detailHead!).getByRole("button", { name: "编辑" }),
    ).toBeVisible();
    expect(
      within(detailHead!).getByRole("button", { name: "删除" }),
    ).toBeVisible();
    expect(screen.getByRole("textbox", { name: "内容" })).toBeVisible();
    expect(screen.getByRole("textbox", { name: "内容" })).toHaveValue(
      "Claude rule content",
    );
    expect(document.querySelector(".fy-prompts-live")).not.toHaveAttribute(
      "open",
    );
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByTestId("prompts-page")).toHaveAttribute(
      "data-data-source",
      "native",
    );
    expect(
      screen.queryByText(/前端原型|注入目标|已保存到前端预览/),
    ).not.toBeInTheDocument();
    expect(screen.getByTestId("prompt-app-claude")).toHaveAttribute(
      "aria-current",
      "true",
    );
    const claudePill = screen.getByTestId("prompt-app-claude");
    expect(await within(claudePill).findByText("1")).toBeVisible();
    expect(within(claudePill).getByLabelText("1 条已启用")).toBeVisible();
    const codexPill = screen.getByTestId("prompt-app-codex");
    expect(codexPill.querySelector(".fy-prompts-app-pill-count")).toBeNull();
    expect(within(codexPill).queryByText(/读取中|条已启用/)).toBeNull();
    expect(
      PROMPT_APP_IDS.map((id) => screen.getByTestId(`prompt-app-${id}`)),
    ).toHaveLength(7);
    expect(
      Array.from(document.querySelectorAll('[data-testid^="prompt-app-"]')).map(
        (node) => node.getAttribute("data-testid"),
      ),
    ).toEqual(PROMPT_APP_IDS.map((id) => `prompt-app-${id}`));
    expect(screen.getByTestId("prompt-app-grokbuild")).toHaveTextContent(
      "Grok Build",
    );
    expect(screen.getByTestId("prompt-app-claude")).toHaveTextContent(
      "Claude Code",
    );

    await user.click(screen.getByTestId("prompt-app-codex"));
    expect(
      await screen.findByRole("heading", { name: "Codex rule" }),
    ).toBeVisible();
    expect(screen.queryByText("Claude rule")).not.toBeInTheDocument();
    await user.click(screen.getByTestId("prompt-app-claude"));
    expect(
      await screen.findByRole("heading", { name: "Claude rule" }),
    ).toBeVisible();
  });

  it("#474 supports full keyboard creation flow in wide dialog at 900x600 and enables immediately", async () => {
    const { ports, stores, liveFiles } = statefulPorts();
    const user = userEvent.setup();
    renderPrompts(ports);

    // Empty state collapses height and renders direct create CTA
    expect(await screen.findByText("Claude Code 还没有提示词")).toBeVisible();
    expect(
      screen.queryByRole("searchbox", { name: "搜索提示词" }),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "新建提示词" }));
    const dialog = await screen.findByRole("dialog", {
      name: "新建 Claude Code 提示词",
    });
    expect(dialog).toHaveClass("fy-control-dialog-wide");

    // Name input receives initial focus through Dialog initialFocusRef
    const nameInput = within(dialog).getByRole("textbox", { name: "名称" });
    const descInput = within(dialog).getByRole("textbox", { name: "描述" });
    const bodyInput = within(dialog).getByRole("textbox", { name: "内容" });
    await waitFor(() => expect(nameInput).toHaveFocus());

    // Pure keyboard flow: type name -> Tab -> type description -> Tab -> type long body
    await user.keyboard("Keyboard Rule");
    await user.tab();
    expect(descInput).toHaveFocus();
    await user.keyboard("Created via keyboard");
    await user.tab();
    expect(bodyInput).toHaveFocus();
    const longBody = Array.from(
      { length: 20 },
      (_, index) => `Rule line ${index + 1}`,
    ).join("\n");
    fireEvent.change(bodyInput, { target: { value: longBody } });

    // Switching fields preserves draft
    await user.click(nameInput);
    expect(descInput).toHaveValue("Created via keyboard");
    expect(bodyInput).toHaveValue(longBody);

    // Fixed footer actions remain visible inside non-shrinking footer
    const footer = dialog.querySelector<HTMLElement>(
      ".fy-control-dialog-actions",
    );
    expect(footer).not.toBeNull();
    expect(within(footer!).getByRole("button", { name: "取消" })).toBeVisible();
    expect(
      within(footer!).getByRole("button", { name: "仅保存草稿" }),
    ).toBeVisible();
    const primarySave = within(footer!).getByRole("button", {
      name: "保存并启用",
    });
    expect(primarySave).toBeVisible();

    // Tab until reaching primary Save & Enable button and activate with Enter
    let guard = 0;
    while (document.activeElement !== primarySave && guard < 20) {
      await user.tab();
      guard += 1;
    }
    expect(primarySave).toHaveFocus();
    const hadPointerEvent = "PointerEvent" in window;
    if (!hadPointerEvent) {
      Object.defineProperty(window, "PointerEvent", {
        configurable: true,
        value: MouseEvent,
      });
    }
    try {
      await user.keyboard("{Enter}");
    } finally {
      if (!hadPointerEvent) {
        delete (window as { PointerEvent?: unknown }).PointerEvent;
      }
    }

    await waitFor(() => expect(stores.claude).toHaveLength(1));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(stores.claude[0]).toMatchObject({
      name: "Keyboard Rule",
      description: "Created via keyboard",
      content: longBody,
      enabled: true,
    });
    expect(liveFiles.claude).toBe(longBody);
    expect(
      await screen.findByRole("heading", { name: "Keyboard Rule" }),
    ).toBeVisible();
  });

  it("syncs and enables a new prompt across multiple selected target apps in one click", async () => {
    const { ports, stores, liveFiles } = statefulPorts();
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByText("Claude Code 还没有提示词");

    await user.click(screen.getByRole("button", { name: "新建提示词" }));
    const dialog = await screen.findByRole("dialog", {
      name: "新建 Claude Code 提示词",
    });

    await user.type(
      within(dialog).getByRole("textbox", { name: "名称" }),
      "Shared Engineering Rule",
    );
    await user.type(
      within(dialog).getByRole("textbox", { name: "内容" }),
      "Always write tests first.",
    );

    const targetsGroup = within(dialog).getByRole("group", {
      name: "同步到软件",
    });
    expect(
      within(targetsGroup).getByRole("checkbox", { name: "Claude Code" }),
    ).toBeChecked();
    await user.click(
      within(targetsGroup).getByRole("checkbox", { name: "Codex" }),
    );
    await user.click(
      within(targetsGroup).getByRole("checkbox", { name: "Gemini" }),
    );

    await user.click(
      within(dialog).getByRole("button", { name: "保存并启用" }),
    );

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    for (const appId of ["claude", "codex", "gemini"] as const) {
      expect(stores[appId]).toHaveLength(1);
      expect(stores[appId][0]).toMatchObject({
        name: "Shared Engineering Rule",
        content: "Always write tests first.",
        enabled: true,
      });
      expect(liveFiles[appId]).toBe("Always write tests first.");
    }
    expect(stores.opencode).toEqual([]);
  });

  it("searches authoritative records and distinguishes no results", async () => {
    const { ports } = statefulPorts({
      claude: [
        prompt("review", "Review rule", false, "inspect regressions"),
        prompt("reply", "Reply rule", false, "answer briefly"),
      ],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Review rule" });

    await user.type(
      screen.getByRole("searchbox", { name: "搜索提示词" }),
      "regressions",
    );
    expect(screen.getAllByText("Review rule").length).toBeGreaterThan(0);
    expect(screen.queryByText("Reply rule")).not.toBeInTheDocument();
    await user.clear(screen.getByRole("searchbox", { name: "搜索提示词" }));
    await user.type(
      screen.getByRole("searchbox", { name: "搜索提示词" }),
      "missing",
    );
    expect(screen.getByText("没有匹配的提示词")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "清空搜索" }));
    expect(await screen.findByText("Reply rule")).toBeVisible();
  });

  it("keeps the selected prompt while search hides it from the list", async () => {
    const { ports } = statefulPorts({
      claude: [
        prompt("review", "Review rule", false, "inspect regressions"),
        prompt("reply", "Reply rule", false, "answer briefly"),
      ],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Review rule" });
    await user.click(screen.getByRole("button", { name: /Reply rule/ }));
    expect(
      await screen.findByRole("heading", { name: "Reply rule" }),
    ).toBeVisible();

    await user.type(
      screen.getByRole("searchbox", { name: "搜索提示词" }),
      "regressions",
    );
    const library = screen.getByRole("region", { name: "提示词列表" });
    expect(within(library).queryByText("Reply rule")).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Reply rule" })).toBeVisible();
    expect(screen.getByRole("textbox", { name: "内容" })).toHaveValue(
      "answer briefly",
    );

    await user.clear(screen.getByRole("searchbox", { name: "搜索提示词" }));
    await user.type(
      screen.getByRole("searchbox", { name: "搜索提示词" }),
      "missing",
    );
    expect(screen.getByRole("heading", { name: "Reply rule" })).toBeVisible();
    expect(screen.getByText("当前查看的提示词不在搜索结果中。")).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "清空搜索" }),
    ).not.toBeInTheDocument();
  });

  it("creates and edits in dialog with collision-resistant ids and timestamps", async () => {
    const { ports, stores } = statefulPorts({
      claude: [prompt("existing", "Existing")],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Existing" });

    await user.click(screen.getByRole("button", { name: "新建提示词" }));
    const createDialog = await screen.findByRole("dialog", {
      name: "新建 Claude Code 提示词",
    });
    await user.type(
      within(createDialog).getByRole("textbox", { name: "名称" }),
      "New rule",
    );
    await user.type(
      within(createDialog).getByRole("textbox", { name: "描述" }),
      "New description",
    );
    await user.type(
      within(createDialog).getByRole("textbox", { name: "内容" }),
      "New content",
    );
    await user.click(
      within(createDialog).getByRole("button", { name: "仅保存草稿" }),
    );

    expect(
      await screen.findByRole("heading", { name: "New rule" }),
    ).toBeVisible();
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    const created = stores.claude.find(
      (candidate) => candidate.name === "New rule",
    );
    expect(created?.id).toMatch(/^prompt-[0-9a-f]{32}$/u);
    expect(created?.createdAt).toEqual(expect.any(Number));
    expect(created?.updatedAt).toEqual(expect.any(Number));
    expect(created?.enabled).toBe(false);

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const editDialog = await screen.findByRole("dialog", {
      name: "编辑 New rule",
    });
    const description = within(editDialog).getByRole("textbox", {
      name: "描述",
    });
    await user.clear(description);
    await user.type(description, "Updated description");
    await user.click(
      within(editDialog).getByRole("button", { name: "仅保存草稿" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(
      await screen.findByRole("button", {
        name: /New rule.*Updated description/,
      }),
    ).toBeVisible();
    expect(
      stores.claude.find((candidate) => candidate.id === created?.id)
        ?.description,
    ).toBe("Updated description");
  });

  it("imports, enables mutually, rereads the live file, disables, and deletes", async () => {
    const { ports, stores, liveFiles } = statefulPorts({
      claude: [
        prompt("first", "First", true, "first live"),
        prompt("second", "Second"),
      ],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "First" });

    await user.click(
      screen.getByRole("button", { name: /Second description/ }),
    );
    expect(
      await screen.findByRole("heading", { name: "Second" }),
    ).toBeVisible();
    await user.click(screen.getByRole("switch", { name: "启用Second" }));
    expect(
      await screen.findByRole("switch", { name: "停用Second" }),
    ).toBeChecked();
    expect(
      stores.claude.find((candidate) => candidate.id === "first")?.enabled,
    ).toBe(false);
    expect(screen.getByRole("textbox", { name: "当前使用的内容" })).toHaveValue(
      "Second content",
    );

    await user.click(screen.getByRole("button", { name: "编辑" }));
    let editDialog = await screen.findByRole("dialog", { name: "编辑 Second" });
    await user.clear(within(editDialog).getByRole("textbox", { name: "内容" }));
    await user.type(
      within(editDialog).getByRole("textbox", { name: "内容" }),
      "Edited after enable",
    );
    await user.click(within(editDialog).getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(
        stores.claude.find((candidate) => candidate.id === "second")?.content,
      ).toBe("Edited after enable"),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(
      stores.claude.find((candidate) => candidate.id === "second")?.enabled,
    ).toBe(true);
    expect(ports.prompts.upsert).toHaveBeenLastCalledWith(
      "claude",
      expect.objectContaining({ id: "second", enabled: true }),
    );

    await user.click(screen.getByRole("switch", { name: "停用Second" }));
    expect(
      await screen.findByRole("switch", { name: "启用Second" }),
    ).not.toBeChecked();
    await user.click(screen.getByRole("button", { name: "编辑" }));
    editDialog = await screen.findByRole("dialog", { name: "编辑 Second" });
    await user.clear(within(editDialog).getByRole("textbox", { name: "内容" }));
    await user.type(
      within(editDialog).getByRole("textbox", { name: "内容" }),
      "Edited after disable",
    );
    await user.click(
      within(editDialog).getByRole("button", { name: "仅保存草稿" }),
    );
    await waitFor(() =>
      expect(
        stores.claude.find((candidate) => candidate.id === "second")?.content,
      ).toBe("Edited after disable"),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(
      stores.claude.find((candidate) => candidate.id === "second")?.enabled,
    ).toBe(false);
    expect(ports.prompts.upsert).toHaveBeenLastCalledWith(
      "claude",
      expect.objectContaining({ id: "second", enabled: false }),
    );
    expect(liveFiles.claude).toBeNull();

    await user.click(screen.getByRole("button", { name: "删除" }));
    const confirm = screen.getByRole("dialog", { name: "删除 Second" });
    await user.click(within(confirm).getByRole("button", { name: "确认" }));
    await waitFor(() =>
      expect(screen.queryByText("Second")).not.toBeInTheDocument(),
    );

    await user.click(screen.getByRole("button", { name: "从文件导入" }));
    expect(
      await screen.findByRole("heading", { name: "claude imported" }),
    ).toBeVisible();
    expect(ports.prompts.importFromFile).toHaveBeenCalledWith("claude");
  });

  it("rejects deleting an enabled prompt before invoking the backend", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("active", "Active", true)],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Active" });

    await user.click(screen.getByRole("button", { name: "删除" }));
    expect(
      screen.getByText("已启用提示词不能删除，请先停用后再删除"),
    ).toBeVisible();
    expect(ports.prompts.delete).not.toHaveBeenCalled();
  });

  it.each([
    "提示词文件不是有效 UTF-8，未导入。请保留原文件，将副本转换为 UTF-8 后重试。",
    "无法读取提示词文件，未导入。请检查文件类型和读取权限后重试。",
    "无法确认提示词是否已导入。请先刷新管理列表核对结果，再决定是否重试。",
  ])(
    "shows the safe public import reason without replacing the selected prompt: %s",
    async (message) => {
      const { ports } = statefulPorts({
        claude: [prompt("existing", "Existing")],
      });
      ports.prompts.importFromFile = vi.fn(async () => {
        throw message;
      });
      const user = userEvent.setup();
      renderPrompts(ports);
      await screen.findByRole("heading", { name: "Existing" });
      await user.click(screen.getByRole("button", { name: "从文件导入" }));
      expect(
        await screen.findByText(`提示词导入遇到问题：${message}`),
      ).toBeVisible();
      expect(screen.getByRole("heading", { name: "Existing" })).toBeVisible();
      expect(
        screen.queryByText("提示词已从文件导入", { exact: true }),
      ).not.toBeInTheDocument();
    },
  );

  it("does not expose or blindly recommend retrying an unknown import failure", async () => {
    const { ports } = statefulPorts();
    ports.prompts.importFromFile = vi.fn(async () => {
      throw new Error("private-path private-token");
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByText("Claude Code 还没有提示词");
    await user.click(screen.getByRole("button", { name: "从文件导入" }));
    expect(
      await screen.findByText(/提示词导入遇到问题：无法确认提示词是否已导入/),
    ).toHaveTextContent("先刷新管理列表核对结果");
    expect(document.body).not.toHaveTextContent("private-");
  });

  it("keeps a missing import-file failure visible without inventing a record", async () => {
    const { ports } = statefulPorts();
    ports.prompts.importFromFile = vi.fn(async () => {
      throw "提示词文件不存在，未导入。请先确认目标应用已创建提示词文件。";
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByText("Claude Code 还没有提示词");

    await user.click(screen.getByRole("button", { name: "从文件导入" }));

    expect(
      await screen.findByText(
        "提示词导入遇到问题：提示词文件不存在，未导入。请先确认目标应用已创建提示词文件。",
      ),
    ).toBeVisible();
    expect(screen.queryByText("提示词文件不存在")).not.toBeInTheDocument();
    expect(screen.getByText("Claude Code 还没有提示词")).toBeVisible();
    expect(
      screen.queryByText("提示词已从文件导入", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it("locks duplicate submissions until the authoritative reread completes", async () => {
    let resolveWrite!: () => void;
    const pendingWrite = new Promise<void>((resolve) => {
      resolveWrite = resolve;
    });
    const { ports } = statefulPorts({
      claude: [prompt("existing", "Existing", true)],
    });
    ports.prompts.upsert = vi.fn(() => pendingWrite);
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Existing" });

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", { name: "编辑 Existing" });
    const save = within(dialog).getByRole("button", { name: "保存" });

    await user.click(save);
    expect(
      within(dialog).getByRole("button", { name: "保存中…" }),
    ).toBeDisabled();
    fireEvent.click(within(dialog).getByRole("button", { name: "保存中…" }));
    expect(ports.prompts.upsert).toHaveBeenCalledTimes(1);
    resolveWrite();
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
  });

  it("keeps cached data and reports uncertainty when a post-write refresh fails", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("existing", "Existing", true)],
    });
    let wrote = false;
    const baseUpsert = ports.prompts.upsert;
    ports.prompts.upsert = vi.fn(async (targetApp, value) => {
      await baseUpsert(targetApp, value);
      wrote = true;
    });
    ports.prompts.getAll = vi.fn(async () => {
      if (!wrote) return [prompt("existing", "Existing", true)];
      throw new Error("refresh unavailable");
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Existing" });

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", { name: "编辑 Existing" });
    await user.click(within(dialog).getByRole("button", { name: "保存" }));

    expect(
      await screen.findByText(
        /写入可能已完成，但状态刷新失败。已保留上一次成功读取的数据/,
        undefined,
        {
          timeout: 5_000,
        },
      ),
    ).toBeVisible();
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(screen.getAllByText("Existing").length).toBeGreaterThan(0);
    expect(screen.queryByText("提示词已保存")).not.toBeInTheDocument();
  });

  it("does not show success or replace the draft after a failed save", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("existing", "Existing", true)],
    });
    ports.prompts.upsert = vi.fn(async () => {
      throw new Error("save rejected");
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Existing" });

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", { name: "编辑 Existing" });
    const name = within(dialog).getByRole("textbox", { name: "名称" });
    await user.clear(name);
    await user.type(name, "Changed");
    await user.click(within(dialog).getByRole("button", { name: "保存" }));

    expect(
      await within(dialog).findByText("提示词保存失败：请稍后重试。"),
    ).toBeVisible();
    expect(screen.queryByText("save rejected")).not.toBeInTheDocument();
    expect(name).toHaveValue("Changed");
    expect(
      screen.queryByText("提示词已保存", { exact: true }),
    ).not.toBeInTheDocument();
  });

  it("uses the shared confirm dialog before discarding unsaved edits in the editor dialog", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("claude-one", "Claude rule")],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Claude rule" });

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", {
      name: "编辑 Claude rule",
    });
    await user.type(
      within(dialog).getByRole("textbox", { name: "描述" }),
      " dirty",
    );

    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    const confirm = await screen.findByRole("dialog", {
      name: "放弃未保存的提示词更改",
    });
    await user.click(within(confirm).getByRole("button", { name: "取消" }));
    await waitFor(() => expect(confirm).not.toBeInTheDocument());
    expect(within(dialog).getByRole("textbox", { name: "描述" })).toHaveValue(
      "Claude rule description dirty",
    );

    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    const secondConfirm = await screen.findByRole("dialog", {
      name: "放弃未保存的提示词更改",
    });
    await user.click(
      within(secondConfirm).getByRole("button", { name: "确认" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
  });

  it("blocks route navigation with the same dirty-state confirmation", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("existing", "Existing")],
    });
    const router = renderPrompts(ports, { showNavigationControl: true });
    const user = userEvent.setup();
    await screen.findByRole("heading", { name: "Existing" });

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const editorDialog = await screen.findByRole("dialog", {
      name: "编辑 Existing",
    });
    await user.type(
      within(editorDialog).getByRole("textbox", { name: "内容" }),
      " dirty",
    );

    const navButton = document.querySelector<HTMLButtonElement>(
      'button[aria-label="打开记忆测试目标"]',
    );
    expect(navButton).not.toBeNull();
    fireEvent.click(navButton!);
    const confirm = await screen.findByRole("dialog", {
      name: "放弃未保存的提示词更改",
    });
    await user.click(within(confirm).getByRole("button", { name: "取消" }));
    await waitFor(() => expect(confirm).not.toBeInTheDocument());
    expect(router.state.location.pathname).toBe("/prompts");

    fireEvent.click(navButton!);
    const secondConfirm = await screen.findByRole("dialog", {
      name: "放弃未保存的提示词更改",
    });
    await user.click(
      within(secondConfirm).getByRole("button", { name: "确认" }),
    );
    expect(
      await screen.findByRole("heading", { name: "记忆目标页" }),
    ).toBeVisible();
    await waitFor(() => expect(secondConfirm).not.toBeInTheDocument());
  });

  it("distinguishes browser native-only, real empty data, and read errors", async () => {
    const nativePorts = createBrowserFeaturePorts();
    renderPrompts(nativePorts);
    expect(
      await screen.findByText("请使用 FyAgent 桌面应用", undefined, {
        timeout: 5_000,
      }),
    ).toBeVisible();
    expect(screen.queryByText(/Claude rule|示例/)).not.toBeInTheDocument();
    cleanup();

    const empty = statefulPorts();
    renderPrompts(empty.ports);
    expect(await screen.findByText("Claude Code 还没有提示词")).toBeVisible();
    cleanup();

    const failing = statefulPorts();
    failing.ports.prompts.getAll = vi.fn(async () => {
      throw new Error("database unavailable");
    });
    renderPrompts(failing.ports);
    expect(
      await screen.findByText("无法加载 Claude Code 提示词", undefined, {
        timeout: 5_000,
      }),
    ).toBeVisible();
    expect(screen.getByText("请稍后重试。")).toBeVisible();
    expect(screen.queryByText("database unavailable")).not.toBeInTheDocument();
  });

  it("preserves an untouched multi-line description when the body changes", async () => {
    const original = { ...prompt("rule", "Rule"), description: "一行\n两行" };
    const { ports, stores } = statefulPorts({ claude: [original] });
    const user = userEvent.setup();
    renderPrompts(ports);
    await user.click(await screen.findByRole("button", { name: "编辑" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "编辑 Rule" }),
    );
    expect(dialog.getByRole("textbox", { name: "描述" })).toHaveValue(
      "一行 两行",
    );
    await user.type(dialog.getByRole("textbox", { name: "内容" }), " updated");
    await user.click(dialog.getByRole("button", { name: "仅保存草稿" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(stores.claude[0].description).toBe(original.description);
  });

  it("blocks enabling a prompt with empty body via button, Enter, and Ctrl+Enter and blocks saving empty drafts", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("active", "Active prompt", true)],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Active prompt" });

    await user.click(screen.getByRole("button", { name: "新建提示词" }));
    const dialog = await screen.findByRole("dialog", {
      name: "新建 Claude Code 提示词",
    });
    const nameInput = within(dialog).getByRole("textbox", { name: "名称" });
    await user.type(nameInput, "只有名称没有正文");

    const enableBtn = within(dialog).getByRole("button", {
      name: "保存并启用",
    });
    const draftBtn = within(dialog).getByRole("button", {
      name: "仅保存草稿",
    });
    expect(enableBtn).toBeDisabled();
    expect(draftBtn).toBeDisabled();
    const body = within(dialog).getByRole("textbox", { name: "内容" });
    expect(body).toHaveAccessibleDescription(/请填写正文/);
    expect(
      within(dialog).getByRole("textbox", { name: "描述" }),
    ).toBeInstanceOf(HTMLInputElement);
    expect(enableBtn).toHaveAccessibleDescription(/覆盖.*不.*追加/);
    expect(draftBtn).toHaveAccessibleDescription(/草稿.*不.*当前/);
    const selectAll = within(dialog).getByRole("button", { name: "全选" });
    await user.click(selectAll);
    expect(
      within(dialog).getByRole("button", { name: "仅保留当前" }),
    ).toHaveFocus();
    await user.click(selectAll);

    // Pressing Enter in Name or Ctrl+Enter must NOT enable the empty prompt
    await user.type(nameInput, "{Enter}");
    await user.keyboard("{Control>}{Enter}{/Control}");
    expect(ports.prompts.upsert).not.toHaveBeenCalled();
    expect(ports.prompts.enable).not.toHaveBeenCalled();

    expect(body).toHaveFocus();
    fireEvent.change(body, { target: { value: "  \n\t" } });
    await user.click(draftBtn);
    await user.keyboard("{Meta>}{Enter}{/Meta}");
    expect(ports.prompts.upsert).not.toHaveBeenCalled();
    expect(draftBtn).toBeDisabled();
    fireEvent.change(body, { target: { value: "有效内容" } });
    fireEvent.keyDown(body, { key: "Enter", ctrlKey: true, isComposing: true });
    expect(ports.prompts.upsert).not.toHaveBeenCalled();
    expect(draftBtn).toBeEnabled();
    await user.click(draftBtn);
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(ports.prompts.upsert).toHaveBeenCalledWith(
      "claude",
      expect.objectContaining({
        name: "只有名称没有正文",
        content: "有效内容",
        enabled: false,
      }),
    );
    expect(ports.prompts.enable).not.toHaveBeenCalled();
  });

  it("offers draft-safe cross-target saving when editing an enabled prompt across other apps (P1-6)", async () => {
    const { ports, stores } = statefulPorts({
      claude: [prompt("claude-active", "Claude Active", true)],
      codex: [prompt("codex-active", "Codex Active", true)],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Claude Active" });

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", {
      name: "编辑 Claude Active",
    });
    // Initially only current enabled app is checked -> shows single "保存" button
    expect(within(dialog).getByRole("button", { name: "保存" })).toBeVisible();
    expect(
      within(dialog).queryByRole("button", { name: /草稿/ }),
    ).not.toBeInTheDocument();

    // Uncheck Claude Code and check Codex -> must NOT hide draft option or pretend it's a harmless "保存"
    await user.click(
      within(dialog).getByRole("checkbox", { name: "Claude Code" }),
    );
    await user.click(within(dialog).getByRole("checkbox", { name: "Codex" }));
    expect(
      within(dialog).getByRole("button", { name: "仅保存草稿" }),
    ).toBeVisible();
    expect(
      within(dialog).getByRole("button", { name: "保存并启用" }),
    ).toBeVisible();

    await user.click(
      within(dialog).getByRole("button", { name: "仅保存草稿" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    // Codex's active prompt must remain enabled; synced copy must be a draft!
    expect(
      stores.codex.find((item) => item.id === "codex-active")?.enabled,
    ).toBe(true);
    const copiedDraft = stores.codex.find((item) => item.id !== "codex-active");
    expect(copiedDraft?.enabled).toBe(false);
    expect(ports.prompts.enable).not.toHaveBeenCalled();
  });

  it("checks live enabled state before saving so a stale open snapshot does not re-enable prompt A over B (P1-7)", async () => {
    const { ports, stores } = statefulPorts({
      claude: [
        prompt("prompt-a", "Prompt A", true),
        prompt("prompt-b", "Prompt B", false),
      ],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Prompt A" });

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", {
      name: "编辑 Prompt A",
    });
    await user.type(
      within(dialog).getByRole("textbox", { name: "内容" }),
      " updated",
    );

    // Simulate another action switching active prompt to B while A's dialog is open
    stores.claude = stores.claude.map((item) => ({
      ...item,
      enabled: item.id === "prompt-b",
    }));

    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    expect(ports.prompts.upsert).toHaveBeenCalledWith(
      "claude",
      expect.objectContaining({
        id: "prompt-a",
        enabled: false,
      }),
    );
    expect(ports.prompts.enable).not.toHaveBeenCalled();
    expect(stores.claude.find((item) => item.id === "prompt-b")?.enabled).toBe(
      true,
    );
    expect(stores.claude.find((item) => item.id === "prompt-a")?.enabled).toBe(
      false,
    );
  });

  it("reuses generated IDs and refreshes partially written targets on retry without creating duplicate drafts (P2-1)", async () => {
    const { ports, stores } = statefulPorts({
      claude: [prompt("existing", "Existing")],
      codex: [],
    });
    let codexEnableAttempts = 0;
    const baseEnable = ports.prompts.enable;
    ports.prompts.enable = vi.fn(async (targetApp, id) => {
      if (targetApp === "codex") {
        codexEnableAttempts += 1;
        if (codexEnableAttempts === 1) {
          throw new Error("codex enable busy");
        }
      }
      return baseEnable(targetApp, id);
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Existing" });

    await user.click(screen.getByRole("button", { name: "新建提示词" }));
    const dialog = await screen.findByRole("dialog", {
      name: "新建 Claude Code 提示词",
    });
    await user.type(
      within(dialog).getByRole("textbox", { name: "名称" }),
      "跨端规范",
    );
    await user.type(
      within(dialog).getByRole("textbox", { name: "内容" }),
      "统一编码规范正文",
    );
    await user.click(within(dialog).getByRole("checkbox", { name: "Codex" }));

    await user.click(
      within(dialog).getByRole("button", { name: "保存并启用" }),
    );
    expect(await within(dialog).findByText(/部分软件同步失败/)).toBeVisible();
    // Codex had upsert succeed before enable failed -> must already be refreshed
    expect(stores.codex).toHaveLength(1);
    const firstCodexId = stores.codex[0].id;
    const claudeCallsAfterFirstAttempt = vi
      .mocked(ports.prompts.upsert)
      .mock.calls.filter(([target]) => target === "claude").length;

    // Retry: must skip already-succeeded Claude and reuse firstCodexId for Codex
    await user.click(
      within(dialog).getByRole("button", { name: "保存并启用" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    const claudeCallsAfterRetry = vi
      .mocked(ports.prompts.upsert)
      .mock.calls.filter(([target]) => target === "claude").length;
    expect(claudeCallsAfterRetry).toBe(claudeCallsAfterFirstAttempt);
    expect(stores.codex).toHaveLength(1);
    expect(stores.codex[0].id).toBe(firstCodexId);
    expect(stores.codex[0].enabled).toBe(true);
  });

  it("#495 keeps an already-enabled target enabled when a partial enable failure is retried as 仅保存草稿", async () => {
    const { ports, stores } = statefulPorts({
      claude: [prompt("existing", "Existing")],
      codex: [],
    });
    const baseEnable = ports.prompts.enable;
    ports.prompts.enable = vi.fn(async (targetApp, id) => {
      if (targetApp === "codex") throw new Error("codex enable busy");
      return baseEnable(targetApp, id);
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Existing" });

    await user.click(screen.getByRole("button", { name: "新建提示词" }));
    const dialog = await screen.findByRole("dialog", {
      name: "新建 Claude Code 提示词",
    });
    await user.type(
      within(dialog).getByRole("textbox", { name: "名称" }),
      "跨端规范",
    );
    await user.type(
      within(dialog).getByRole("textbox", { name: "内容" }),
      "统一编码规范正文",
    );
    await user.click(within(dialog).getByRole("checkbox", { name: "Codex" }));
    await user.click(
      within(dialog).getByRole("button", { name: "保存并启用" }),
    );
    expect(await within(dialog).findByText(/部分软件同步失败/)).toBeVisible();
    const claudeCopy = stores.claude.find((item) => item.name === "跨端规范");
    expect(claudeCopy?.enabled).toBe(true);
    const claudeUpsertsBefore = vi
      .mocked(ports.prompts.upsert)
      .mock.calls.filter(([target]) => target === "claude").length;

    // Lazy retry: keep both targets checked and only save the failed one as a draft.
    await user.click(
      within(dialog).getByRole("button", { name: "仅保存草稿" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    expect(
      stores.claude.find((item) => item.id === claudeCopy?.id)?.enabled,
    ).toBe(true);
    expect(
      vi
        .mocked(ports.prompts.upsert)
        .mock.calls.filter(([target]) => target === "claude"),
    ).toHaveLength(claudeUpsertsBefore);
    expect(stores.codex).toHaveLength(1);
    expect(stores.codex[0].enabled).toBe(false);
  });

  it("#495 updates content AND preserves enabled state on an already-enabled target when draft is edited before retrying as 仅保存草稿", async () => {
    const { ports, stores } = statefulPorts({
      claude: [prompt("existing", "Existing")],
      codex: [],
    });
    const baseEnable = ports.prompts.enable;
    ports.prompts.enable = vi.fn(async (targetApp, id) => {
      if (targetApp === "codex") throw new Error("codex enable busy");
      return baseEnable(targetApp, id);
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Existing" });

    await user.click(screen.getByRole("button", { name: "新建提示词" }));
    const dialog = await screen.findByRole("dialog", {
      name: "新建 Claude Code 提示词",
    });
    const nameInput = within(dialog).getByRole("textbox", { name: "名称" });
    const contentInput = within(dialog).getByRole("textbox", { name: "内容" });
    await user.type(nameInput, "跨端规范");
    await user.type(contentInput, "初版正文 v1");
    await user.click(within(dialog).getByRole("checkbox", { name: "Codex" }));
    await user.click(
      within(dialog).getByRole("button", { name: "保存并启用" }),
    );
    expect(await within(dialog).findByText(/部分软件同步失败/)).toBeVisible();
    const claudeCopy = stores.claude.find((item) => item.name === "跨端规范");
    expect(claudeCopy?.enabled).toBe(true);
    expect(claudeCopy?.content).toBe("初版正文 v1");

    // User edits title & content after Claude succeeded, then clicks 仅保存草稿.
    await user.clear(nameInput);
    await user.type(nameInput, "跨端规范 v2");
    await user.clear(contentInput);
    await user.type(contentInput, "修订正文 v2");
    await user.click(
      within(dialog).getByRole("button", { name: "仅保存草稿" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    // Claude must have updated v2 content, ZERO duplicates, AND remain enabled: true!
    const claudeEntries = stores.claude.filter(
      (item) => item.id !== "existing",
    );
    expect(claudeEntries).toHaveLength(1);
    expect(claudeEntries[0]).toMatchObject({
      id: claudeCopy?.id,
      name: "跨端规范 v2",
      content: "修订正文 v2",
      enabled: true,
    });
    // Codex gets the updated v2 content saved as a draft.
    expect(stores.codex).toHaveLength(1);
    expect(stores.codex[0]).toMatchObject({
      name: "跨端规范 v2",
      content: "修订正文 v2",
      enabled: false,
    });
  });

  it("treats sync-target changes as unsaved changes on Esc and restores focus into editor on discard cancel (P2-2 & P2-3)", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("claude-one", "Claude rule")],
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Claude rule" });

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", {
      name: "编辑 Claude rule",
    });
    // Change ONLY sync targets (no text edits!) -> must still count as dirty
    await user.click(within(dialog).getByRole("checkbox", { name: "Codex" }));
    const body = within(dialog).getByRole("textbox", { name: "内容" });
    await user.click(body);
    expect(body).toHaveFocus();

    await user.keyboard("{Escape}");
    const confirm = await screen.findByRole("dialog", {
      name: "放弃未保存的提示词更改",
    });
    await user.click(within(confirm).getByRole("button", { name: "取消" }));
    await waitFor(() => expect(confirm).not.toBeInTheDocument());

    // Focus must return to body textarea inside PromptEditorDialog (not document.body)
    await waitFor(() => expect(body).toHaveFocus());
    await user.keyboard("继续输入");
    expect(body).toHaveValue("Claude rule content继续输入");
  });

  it("aborts save and preserves draft if pre-save live enabled check fails (Astra #13)", async () => {
    const { ports, stores } = statefulPorts({
      claude: [
        prompt("prompt-a", "Prompt A", true),
        prompt("prompt-b", "Prompt B", false),
      ],
    });
    const baseGetAll = ports.prompts.getAll;
    let failLiveCheck = false;
    ports.prompts.getAll = vi.fn(async (targetApp) => {
      if (failLiveCheck && targetApp === "claude") {
        throw new Error("live state check failed");
      }
      return baseGetAll(targetApp);
    });
    const user = userEvent.setup();
    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Prompt A" });

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = await screen.findByRole("dialog", {
      name: "编辑 Prompt A",
    });
    const body = within(dialog).getByRole("textbox", { name: "内容" });
    await user.type(body, " edited");

    // Another operation switches active prompt to B, and pre-save check throws.
    stores.claude = stores.claude.map((item) => ({
      ...item,
      enabled: item.id === "prompt-b",
    }));
    failLiveCheck = true;

    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    expect(
      await within(dialog).findByText("无法确认当前启用状态，请稍后重试保存。"),
    ).toBeVisible();
    expect(ports.prompts.upsert).not.toHaveBeenCalled();
    expect(ports.prompts.enable).not.toHaveBeenCalled();
    expect(body).toHaveValue("Prompt A content edited");

    // Retry succeeds cleanly once live check recovers and respects B staying enabled.
    failLiveCheck = false;
    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(ports.prompts.upsert).toHaveBeenCalledWith(
      "claude",
      expect.objectContaining({
        id: "prompt-a",
        content: "Prompt A content edited",
        enabled: false,
      }),
    );
    expect(stores.claude.find((item) => item.id === "prompt-b")?.enabled).toBe(
      true,
    );
  });

  it("omits pill count badges while libraries are loading to avoid horizontal layout shift", async () => {
    const { ports } = statefulPorts({
      claude: [prompt("claude-one", "Claude rule", true)],
    });
    const baseGetAll = ports.prompts.getAll;
    let resolveCodex!: (items: ManagedPrompt[]) => void;
    ports.prompts.getAll = vi.fn((targetApp) => {
      if (targetApp === "codex") {
        return new Promise<ManagedPrompt[]>((resolve) => {
          resolveCodex = resolve;
        });
      }
      return baseGetAll(targetApp);
    });

    renderPrompts(ports);
    await screen.findByRole("heading", { name: "Claude rule" });

    const codexPill = screen.getByTestId("prompt-app-codex");
    expect(codexPill.querySelector(".fy-prompts-app-pill-count")).toBeNull();
    expect(within(codexPill).queryByText(/读取中|条已启用/)).toBeNull();

    await act(async () => {
      resolveCodex([prompt("codex-one", "Codex rule", true)]);
    });
    expect(await within(codexPill).findByText("1")).toBeVisible();
  });
});
