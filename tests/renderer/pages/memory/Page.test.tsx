import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import {
  createMemoryRouter,
  RouterProvider,
  useNavigate,
} from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { MemoryPage } from "@/pages/memory/Page";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import { PrimaryBlockerProvider } from "@/shared/ui/PrimaryBlocker";
import type {
  DailyMemoryFileInfo,
  DailyMemorySearchResult,
  HermesMemoryLimits,
  MemoryDocumentId,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

const DOCUMENT_IDS: readonly MemoryDocumentId[] = [
  "openclaw-memory",
  "openclaw-user",
  "hermes-memory",
  "hermes-user",
];

type MemoryStores = {
  documents: Record<MemoryDocumentId, string | null>;
  daily: Record<string, string>;
  limits: HermesMemoryLimits;
};

function statefulMemoryPorts(
  initialDocuments: Partial<Record<MemoryDocumentId, string | null>> = {},
  initialDaily: Record<string, string> = {},
) {
  const stores: MemoryStores = {
    documents: {
      "openclaw-memory": initialDocuments["openclaw-memory"] ?? null,
      "openclaw-user": initialDocuments["openclaw-user"] ?? null,
      "hermes-memory": initialDocuments["hermes-memory"] ?? "",
      "hermes-user": initialDocuments["hermes-user"] ?? "",
    },
    daily: { ...initialDaily },
    limits: {
      memory: 4_000,
      user: 2_000,
      memoryEnabled: true,
      userEnabled: false,
    },
  };
  const ports = createBrowserFeaturePorts();

  ports.memory.readDocument = vi.fn(
    async (id: MemoryDocumentId) => stores.documents[id],
  );
  ports.memory.writeDocument = vi.fn(
    async (id: MemoryDocumentId, content: string) => {
      stores.documents[id] = content;
    },
  );
  ports.memory.getHermesLimits = vi.fn(async () => ({ ...stores.limits }));
  ports.memory.setHermesEnabled = vi.fn(async (kind, enabled) => {
    if (kind === "memory") stores.limits.memoryEnabled = enabled;
    else stores.limits.userEnabled = enabled;
  });
  ports.memory.listDailyFiles = vi.fn(
    async (): Promise<DailyMemoryFileInfo[]> =>
      Object.entries(stores.daily)
        .sort(([left], [right]) => right.localeCompare(left))
        .map(([filename, content]) => ({
          filename,
          date: filename.slice(0, 10),
          sizeBytes: content.length,
          modifiedAt: 1_700_000_000_000,
          preview: content.slice(0, 40),
        })),
  );
  ports.memory.readDailyFile = vi.fn(async (filename: string) =>
    Object.prototype.hasOwnProperty.call(stores.daily, filename)
      ? stores.daily[filename]
      : null,
  );
  ports.memory.writeDailyFile = vi.fn(
    async (filename: string, content: string) => {
      stores.daily[filename] = content;
    },
  );
  ports.memory.deleteDailyFile = vi.fn(async (filename: string) => {
    delete stores.daily[filename];
  });
  ports.memory.searchDailyFiles = vi.fn(
    async (query: string): Promise<DailyMemorySearchResult[]> =>
      Object.entries(stores.daily)
        .filter(([, content]) => content.includes(query))
        .map(([filename, content]) => ({
          filename,
          date: filename.slice(0, 10),
          sizeBytes: content.length,
          modifiedAt: 1_700_000_000_000,
          snippet: content,
          matchCount: content.split(query).length - 1,
        })),
  );
  ports.memory.openOpenClawDirectory = vi.fn(async () => undefined);

  return { ports, stores };
}

function MemoryRouteFixture({
  showNavigationControl,
  onQueryClient,
}: {
  showNavigationControl: boolean;
  onQueryClient?: (client: QueryClient) => void;
}) {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  useEffect(() => {
    onQueryClient?.(queryClient);
  }, [onQueryClient, queryClient]);
  return (
    <PrimaryBlockerProvider>
      {showNavigationControl ? (
        <button
          type="button"
          aria-label="打开其他测试页面"
          style={{
            position: "absolute",
            width: 1,
            height: 1,
            overflow: "hidden",
          }}
          onClick={() => void navigate("/other")}
        >
          打开其他测试页面
        </button>
      ) : null}
      <MemoryPage />
    </PrimaryBlockerProvider>
  );
}

function renderMemory(
  ports: FeaturePorts,
  {
    showNavigationControl = false,
    onQueryClient,
  }: {
    showNavigationControl?: boolean;
    onQueryClient?: (client: QueryClient) => void;
  } = {},
) {
  const router = createMemoryRouter(
    [
      {
        path: "/memory",
        element: (
          <MemoryRouteFixture
            showNavigationControl={showNavigationControl}
            onQueryClient={onQueryClient}
          />
        ),
      },
      { path: "/other", element: <main>其他页面</main> },
    ],
    { initialEntries: ["/memory"] },
  );
  render(
    <FeatureProvider ports={ports}>
      <RouterProvider router={router} />
    </FeatureProvider>,
  );
  return router;
}

function localTodayFilename(): string {
  const today = new Date();
  return `${today.getFullYear()}-${String(today.getMonth() + 1).padStart(
    2,
    "0",
  )}-${String(today.getDate()).padStart(2, "0")}.md`;
}

function renderRefreshableMemory(ports: FeaturePorts) {
  let queryClient: QueryClient | undefined;
  renderMemory(ports, {
    onQueryClient: (client) => {
      queryClient = client;
    },
  });
  return async (filename: string) => {
    if (!queryClient) throw new Error("Memory query client is not mounted");
    const client = queryClient;
    await act(async () => {
      await client.refetchQueries({
        queryKey: featureKeys.dailyMemoryFiles,
        exact: true,
      });
      await client.refetchQueries({
        queryKey: featureKeys.dailyMemoryFile(filename),
        exact: true,
      });
    });
  };
}

const DAILY_DATE_CASES = [
  { label: "today", filename: localTodayFilename(), dateLabel: "今天" },
  { label: "past", filename: "2000-01-02.md", dateLabel: "2000-01-02" },
  { label: "future", filename: "2999-12-30.md", dateLabel: "2999-12-30" },
] as const;

async function confirmDialog(
  _user: ReturnType<typeof userEvent.setup>,
  title: string | RegExp,
) {
  const dialog = await screen.findByRole("dialog", { name: title });
  await act(async () => {
    fireEvent.click(within(dialog).getByRole("button", { name: "确认" }));
    await new Promise((resolve) => window.setTimeout(resolve, 0));
  });
  // Exit revokes accessibility before Radix removes its focus-trapped portal.
  // Do not start typing into the destination during that remaining lifetime.
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
}

async function cancelDialog(
  _user: ReturnType<typeof userEvent.setup>,
  title: string | RegExp,
) {
  const dialog = await screen.findByRole("dialog", { name: title });
  await act(async () => {
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    await new Promise((resolve) => window.setTimeout(resolve, 0));
  });
  await waitFor(() =>
    expect(
      screen.queryByRole("dialog", { name: title }),
    ).not.toBeInTheDocument(),
  );
}

describe("MemoryPage native business management", () => {
  it("loads and switches among exactly four fixed long-term resources", async () => {
    const { ports } = statefulMemoryPorts({
      "openclaw-memory": "openclaw memory",
      "openclaw-user": "openclaw user",
      "hermes-memory": "hermes memory",
      "hermes-user": "hermes user",
    });
    const user = userEvent.setup();
    renderMemory(ports);

    const page = screen.getByTestId("memory-page");
    const pageHeader = page.querySelector<HTMLElement>(
      ":scope > .fy-feature-header",
    );
    expect(pageHeader).not.toBeNull();
    expect(
      within(pageHeader!).getByRole("heading", {
        level: 1,
        name: "记忆",
      }),
    ).toBeVisible();
    expect(
      within(pageHeader!).getByText(/仅适用于 OpenClaw 和 Hermes/),
    ).toBeVisible();
    const resources = await screen.findByRole("region", {
      name: "长期记忆资源",
    });
    expect(within(resources).getAllByRole("button")).toHaveLength(4);
    expect(within(resources).getAllByText("MEMORY.md")).toHaveLength(2);
    expect(within(resources).getAllByText("USER.md")).toHaveLength(2);
    expect(screen.getByRole("textbox", { name: "记忆内容" })).toHaveValue(
      "openclaw memory",
    );
    expect(screen.getByRole("textbox", { name: "记忆内容" })).toBeVisible();
    const editor = screen.getByRole("region", { name: "长期记忆编辑器" });
    const editorHead = editor.querySelector<HTMLElement>(
      ".fy-memory-editor-head",
    );
    expect(editorHead).not.toBeNull();
    expect(
      within(editorHead!).getByRole("button", {
        name: "打开 OpenClaw 工作区",
      }),
    ).toBeVisible();
    expect(
      within(editorHead!).getByRole("button", { name: "复制记忆内容" }),
    ).toBeVisible();
    expect(
      within(editorHead!).getByRole("button", { name: "保存" }),
    ).toBeVisible();
    expect(screen.getByTitle("workspace/MEMORY.md")).toHaveClass(
      "fy-memory-resource-path",
    );
    expect(
      screen.queryByRole("button", { name: "复制路径" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByText("记忆信息")).not.toBeInTheDocument();
    expect(screen.queryByText("使用说明")).not.toBeInTheDocument();

    const selections: ReadonlyArray<[RegExp, MemoryDocumentId, string]> = [
      [/OpenClaw · USER\.md/, "openclaw-user", "openclaw user"],
      [/Hermes · MEMORY\.md/, "hermes-memory", "hermes memory"],
      [/Hermes · USER\.md/, "hermes-user", "hermes user"],
    ];
    for (const [name, id, content] of selections) {
      const currentResources = await screen.findByRole("region", {
        name: "长期记忆资源",
      });
      await user.click(within(currentResources).getByRole("button", { name }));
      await waitFor(() =>
        expect(screen.getByRole("textbox", { name: "记忆内容" })).toHaveValue(
          content,
        ),
      );
      expect(ports.memory.readDocument).toHaveBeenCalledWith(id);
    }
    expect(ports.memory.readDocument).toHaveBeenCalledWith(DOCUMENT_IDS[0]);
    expect(document.body.textContent).not.toMatch(
      /前端原型|会话记录|重新扫描本机|同步预览|提炼草稿|修订 r\d+|待执行同步任务/,
    );
  });

  it("copies the current long-term and daily memory drafts instead of their paths", async () => {
    const { ports } = statefulMemoryPorts(
      { "openclaw-memory": "long-term baseline" },
      { "2026-08-26.md": "daily baseline" },
    );
    const user = userEvent.setup();
    renderMemory(ports);
    const writeText = vi.spyOn(navigator.clipboard, "writeText");

    const longTermEditor = await screen.findByRole("textbox", {
      name: "记忆内容",
    });
    await waitFor(() =>
      expect(longTermEditor).toHaveValue("long-term baseline"),
    );
    await user.type(longTermEditor, " + local draft");
    await user.click(screen.getByRole("button", { name: "复制记忆内容" }));
    expect(writeText).toHaveBeenLastCalledWith(
      "long-term baseline + local draft",
    );

    await user.click(screen.getByRole("tab", { name: "每日记忆" }));
    await confirmDialog(user, /放弃未保存的更改/);
    const dailyEditor = await screen.findByRole("textbox", {
      name: "每日记忆内容",
    });
    await waitFor(() => expect(dailyEditor).toHaveValue("daily baseline"));
    expect(dailyEditor).toBeEnabled();
    await user.type(dailyEditor, " + local draft");
    await user.click(screen.getByRole("button", { name: "复制每日记忆内容" }));
    expect(writeText).toHaveBeenLastCalledWith("daily baseline + local draft");
    expect(writeText).not.toHaveBeenCalledWith("workspace/MEMORY.md");
  });

  it("keeps a missing OpenClaw document absent until explicit save", async () => {
    const { ports, stores } = statefulMemoryPorts({
      "openclaw-memory": null,
    });
    const user = userEvent.setup();
    renderMemory(ports);

    expect(
      await screen.findByText("此内容尚未创建。点击“保存”后即可创建。"),
    ).toBeVisible();
    expect(ports.memory.writeDocument).not.toHaveBeenCalled();
    const editor = screen.getByRole("textbox", { name: "记忆内容" });
    expect(editor).toHaveValue("");
    const save = screen.getByRole("button", { name: "保存" });
    const copy = screen.getByRole("button", { name: "复制记忆内容" });
    expect(save).toBeDisabled();
    expect(copy).toBeDisabled();
    await user.click(save);
    expect(ports.memory.writeDocument).not.toHaveBeenCalled();
    await user.type(editor, "本机记录");
    expect(copy).toBeEnabled();
    await user.click(save);
    await waitFor(() =>
      expect(ports.memory.writeDocument).toHaveBeenCalledWith(
        "openclaw-memory",
        "本机记录",
      ),
    );
    expect(stores.documents["openclaw-memory"]).toBe("本机记录");
    expect(
      await screen.findByText("OpenClaw · MEMORY.md 已保存"),
    ).toBeVisible();
    expect(
      screen.queryByText("此内容尚未创建。点击“保存”后即可创建。"),
    ).not.toBeInTheDocument();
  });

  it("shows real Hermes content, limits, independent toggle state, and a saveable over-limit warning", async () => {
    const { ports, stores } = statefulMemoryPorts({
      "openclaw-memory": "OpenClaw",
      "hermes-memory": "123456",
    });
    stores.limits.memory = 5;
    stores.limits.memoryEnabled = true;
    const user = userEvent.setup();
    renderMemory(ports);
    const resources = await screen.findByRole("region", {
      name: "长期记忆资源",
    });

    expect(screen.queryByRole("switch")).not.toBeInTheDocument();
    await user.click(
      within(resources).getByRole("button", { name: /Hermes · MEMORY\.md/ }),
    );
    expect(
      await screen.findByRole("textbox", { name: "记忆内容" }),
    ).toHaveValue("123456");
    expect(
      within(screen.getByRole("region", { name: "长期记忆编辑器" })).getByRole(
        "status",
      ),
    ).toHaveTextContent(/超过 Hermes 的\s*5\s*字符上限/);
    expect(screen.getByText(/6 \/ 5/)).toBeVisible();

    const toggle = screen.getByRole("switch", {
      name: "在 Hermes 中停用 Hermes · MEMORY.md",
    });
    expect(toggle).toBeChecked();
    await user.click(toggle);
    await waitFor(() =>
      expect(ports.memory.setHermesEnabled).toHaveBeenCalledWith(
        "memory",
        false,
      ),
    );
    expect(
      await screen.findByRole("switch", {
        name: "在 Hermes 中启用 Hermes · MEMORY.md",
      }),
    ).not.toBeChecked();

    await user.type(screen.getByRole("textbox", { name: "记忆内容" }), "7");
    await user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(stores.documents["hermes-memory"]).toBe("1234567"),
    );
    expect(await screen.findByText("Hermes · MEMORY.md 已保存")).toBeVisible();

    await user.click(
      within(
        await screen.findByRole("region", { name: "长期记忆资源" }),
      ).getByRole("button", { name: /Hermes · USER\.md/ }),
    );
    const userToggle = await screen.findByRole("switch", {
      name: "在 Hermes 中启用 Hermes · USER.md",
    });
    expect(userToggle).not.toBeChecked();
    await user.click(userToggle);
    await waitFor(() =>
      expect(ports.memory.setHermesEnabled).toHaveBeenCalledWith("user", true),
    );
    expect(stores.limits.memoryEnabled).toBe(false);
    expect(stores.limits.userEnabled).toBe(true);
  });

  it("uses the authoritative long-term reread after save", async () => {
    const { ports } = statefulMemoryPorts({
      "openclaw-memory": "baseline",
    });
    ports.memory.writeDocument = vi.fn(async () => undefined);
    let reads = 0;
    ports.memory.readDocument = vi.fn(async () => {
      reads += 1;
      return reads === 1 ? "baseline" : "native normalized";
    });
    const user = userEvent.setup();
    renderMemory(ports);
    const editor = await screen.findByRole("textbox", { name: "记忆内容" });

    await user.clear(editor);
    await user.type(editor, "local draft");
    await user.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(editor).toHaveValue("native normalized"));
    expect(ports.memory.readDocument).toHaveBeenCalledTimes(2);
    expect(screen.getByText("OpenClaw · MEMORY.md 已保存")).toBeVisible();
  });

  it("reports a write failure without replacing the dirty long-term draft", async () => {
    const { ports } = statefulMemoryPorts({
      "openclaw-memory": "baseline",
    });
    ports.memory.writeDocument = vi.fn(async () => {
      throw new Error("save rejected");
    });
    const user = userEvent.setup();
    renderMemory(ports);
    const editor = await screen.findByRole("textbox", { name: "记忆内容" });

    await user.type(editor, " dirty");
    await user.click(screen.getByRole("button", { name: "保存" }));

    expect(
      await screen.findByText("保存长期记忆失败：请稍后重试。"),
    ).toBeVisible();
    expect(screen.queryByText("save rejected")).not.toBeInTheDocument();
    expect(editor).toHaveValue("baseline dirty");
    expect(screen.getByText("未保存")).toBeVisible();
    expect(
      screen.queryByText("OpenClaw · MEMORY.md 已保存"),
    ).not.toBeInTheDocument();
  });

  it("retains the prior baseline and warns when the post-write refresh fails", async () => {
    const { ports } = statefulMemoryPorts({
      "openclaw-memory": "baseline",
    });
    let reads = 0;
    ports.memory.readDocument = vi.fn(async () => {
      reads += 1;
      if (reads === 1) return "baseline";
      throw new Error("refresh unavailable");
    });
    const user = userEvent.setup();
    renderMemory(ports);
    const editor = await screen.findByRole("textbox", { name: "记忆内容" });

    await user.type(editor, " dirty");
    await user.click(screen.getByRole("button", { name: "保存" }));

    expect(
      await screen.findByText(
        "写入可能已完成，但状态刷新失败：请稍后重试。",
        undefined,
        { timeout: 5_000 },
      ),
    ).toBeVisible();
    expect(editor).toHaveValue("baseline dirty");
    expect(screen.getByText("未保存")).toBeVisible();
    expect(
      screen.queryByText("OpenClaw · MEMORY.md 已保存"),
    ).not.toBeInTheDocument();
  });

  it("locks duplicate long-term saves until the write and reread finish", async () => {
    let resolveWrite!: () => void;
    const pendingWrite = new Promise<void>((resolve) => {
      resolveWrite = resolve;
    });
    const { ports } = statefulMemoryPorts({
      "openclaw-memory": "baseline",
    });
    ports.memory.writeDocument = vi.fn(() => pendingWrite);
    const user = userEvent.setup();
    renderMemory(ports);
    const editor = await screen.findByRole("textbox", { name: "记忆内容" });

    await user.type(editor, " dirty");
    await user.click(screen.getByRole("button", { name: "保存" }));
    const pending = screen.getByRole("button", { name: "保存中…" });
    expect(pending).toBeDisabled();
    fireEvent.click(pending);
    expect(ports.memory.writeDocument).toHaveBeenCalledTimes(1);

    resolveWrite();
    expect(
      await screen.findByText("OpenClaw · MEMORY.md 已保存"),
    ).toBeVisible();
  });

  it("lists, reads, debounced-searches, creates, saves, deletes, and opens daily memory", async () => {
    const today = localTodayFilename();
    const { ports, stores } = statefulMemoryPorts(
      { "openclaw-memory": "baseline" },
      {
        "2026-08-13.md": "ordinary daily note",
        "2026-08-12.md": "needle appears twice: needle",
      },
    );
    const user = userEvent.setup();
    renderMemory(ports);
    await screen.findByRole("textbox", { name: "记忆内容" });
    await user.click(screen.getByRole("tab", { name: "每日记忆" }));

    expect(
      await screen.findByRole("textbox", { name: "每日记忆内容" }),
    ).toHaveValue("ordinary daily note");
    expect(ports.memory.readDailyFile).toHaveBeenCalledWith("2026-08-13.md");
    await user.click(screen.getByRole("button", { name: "打开记忆目录" }));
    expect(ports.memory.openOpenClawDirectory).toHaveBeenCalledWith("memory");

    const search = screen.getByRole("searchbox", { name: "搜索每日记忆" });
    await user.type(search, "needle");
    expect(ports.memory.searchDailyFiles).not.toHaveBeenCalled();
    await new Promise((resolve) => window.setTimeout(resolve, 150));
    expect(ports.memory.searchDailyFiles).not.toHaveBeenCalled();
    await waitFor(
      () =>
        expect(ports.memory.searchDailyFiles).toHaveBeenCalledWith("needle"),
      { timeout: 1_500 },
    );
    expect(await screen.findByText(/2 处匹配/)).toBeVisible();
    await user.clear(search);
    await user.type(search, "no matching memory");
    expect(
      await screen.findByText("没有匹配的每日记忆", undefined, {
        timeout: 1_500,
      }),
    ).toBeVisible();
    await user.clear(search);

    await user.click(screen.getByRole("button", { name: "记录今日内容" }));
    expect(await screen.findByRole("heading", { name: today })).toBeVisible();
    expect(
      screen.getByText("今天的记录尚未创建。点击“保存”后即可创建。"),
    ).toBeVisible();
    expect(ports.memory.writeDailyFile).not.toHaveBeenCalled();

    const editor = screen.getByRole("textbox", { name: "每日记忆内容" });
    await user.type(editor, "today content");
    await user.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(ports.memory.writeDailyFile).toHaveBeenCalledWith(
        today,
        "today content",
      ),
    );
    expect(stores.daily[today]).toBe("today content");
    expect(await screen.findByText(`${today} 已保存`)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "删除" }));
    await confirmDialog(user, `删除 ${today}？`);
    await waitFor(() =>
      expect(ports.memory.deleteDailyFile).toHaveBeenCalledWith(today),
    );
    expect(stores.daily[today]).toBeUndefined();
    expect(await screen.findByText(`${today} 已删除`)).toBeVisible();
  });

  it.each(DAILY_DATE_CASES)(
    "names the selected $label date when its listed file reads as missing and saves only that date",
    async ({ filename, dateLabel }) => {
      const otherFile = "9999-12-31.md";
      const { ports, stores } = statefulMemoryPorts(
        { "openclaw-memory": "memory" },
        { [filename]: "removed before read", [otherFile]: "other record" },
      );
      const staleList = await ports.memory.listDailyFiles();
      delete stores.daily[filename];
      ports.memory.listDailyFiles = vi.fn(async () => staleList);
      const user = userEvent.setup();
      renderMemory(ports);
      await screen.findByRole("textbox", { name: "记忆内容" });
      await user.click(screen.getByRole("tab", { name: "每日记忆" }));
      await screen.findByRole("textbox", { name: "每日记忆内容" });
      await user.click(
        within(screen.getByRole("region", { name: "每日记忆列表" })).getByRole(
          "button",
          { name: new RegExp(filename.replace(".", "\\.")) },
        ),
      );

      expect(
        await screen.findByRole("heading", { name: filename }),
      ).toBeVisible();
      expect(
        screen.getByText(`${dateLabel}的记录尚未创建。点击“保存”后即可创建。`),
      ).toBeVisible();
      expect(ports.memory.readDailyFile).toHaveBeenCalledWith(filename);
      expect(stores.daily[filename]).toBeUndefined();
      expect(ports.memory.writeDailyFile).not.toHaveBeenCalled();
      expect(ports.memory.writeDocument).not.toHaveBeenCalled();
      expect(ports.memory.deleteDailyFile).not.toHaveBeenCalled();
      expect(
        screen.queryByRole("button", { name: "删除" }),
      ).not.toBeInTheDocument();
      const editor = screen.getByRole("textbox", { name: "每日记忆内容" });
      expect(editor).toHaveValue("");
      await user.type(editor, "selected date draft");
      expect(stores.daily[filename]).toBeUndefined();
      expect(ports.memory.writeDailyFile).not.toHaveBeenCalled();

      await user.click(screen.getByRole("button", { name: "保存" }));
      expect(await screen.findByText(`${filename} 已保存`)).toBeVisible();
      expect(ports.memory.writeDailyFile).toHaveBeenCalledExactlyOnceWith(
        filename,
        "selected date draft",
      );
      expect(stores.daily).toEqual({
        [filename]: "selected date draft",
        [otherFile]: "other record",
      });
      expect(editor).toHaveValue("selected date draft");
      expect(screen.queryByText(/的记录尚未创建/)).not.toBeInTheDocument();
    },
  );

  it.each(DAILY_DATE_CASES)(
    "reads an existing selected $label record without a missing notice or implicit write",
    async ({ filename }) => {
      const otherFile = "9999-12-31.md";
      const { ports, stores } = statefulMemoryPorts(
        { "openclaw-memory": "memory" },
        { [filename]: "selected record", [otherFile]: "other record" },
      );
      const user = userEvent.setup();
      renderMemory(ports);
      await screen.findByRole("textbox", { name: "记忆内容" });
      await user.click(screen.getByRole("tab", { name: "每日记忆" }));
      await screen.findByRole("textbox", { name: "每日记忆内容" });
      await user.click(
        within(screen.getByRole("region", { name: "每日记忆列表" })).getByRole(
          "button",
          { name: new RegExp(filename.replace(".", "\\.")) },
        ),
      );

      expect(
        await screen.findByRole("heading", { name: filename }),
      ).toBeVisible();
      const editor = screen.getByRole("textbox", { name: "每日记忆内容" });
      expect(editor).toHaveValue("selected record");
      expect(screen.queryByText(/的记录尚未创建/)).not.toBeInTheDocument();
      expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
      expect(screen.getByRole("button", { name: "删除" })).toBeEnabled();
      expect(ports.memory.writeDailyFile).not.toHaveBeenCalled();
      expect(ports.memory.deleteDailyFile).not.toHaveBeenCalled();

      await user.type(editor, " edited");
      await user.click(screen.getByRole("button", { name: "保存" }));
      expect(await screen.findByText(`${filename} 已保存`)).toBeVisible();
      expect(ports.memory.writeDailyFile).toHaveBeenCalledExactlyOnceWith(
        filename,
        "selected record edited",
      );
      expect(stores.daily[otherFile]).toBe("other record");
    },
  );

  it.each([
    { selection: "automatic", emptyList: false },
    { selection: "automatic", emptyList: true },
    { selection: "explicit", emptyList: false },
    { selection: "explicit", emptyList: true },
  ] as const)(
    "preserves the $selection date and dirty editor after external deletion (empty list: $emptyList)",
    async ({ selection, emptyList }) => {
      const newerFile = "2999-12-30.md";
      const olderFile = "2000-01-02.md";
      const filename = selection === "automatic" ? newerFile : olderFile;
      const { ports, stores } = statefulMemoryPorts(
        { "openclaw-memory": "memory" },
        { [newerFile]: "newer record", [olderFile]: "older record" },
      );
      const refetchDaily = renderRefreshableMemory(ports);
      const user = userEvent.setup();
      await screen.findByRole("textbox", { name: "记忆内容" });
      await user.click(screen.getByRole("tab", { name: "每日记忆" }));
      await screen.findByRole("textbox", { name: "每日记忆内容" });
      if (selection === "explicit") {
        await user.click(
          within(
            screen.getByRole("region", { name: "每日记忆列表" }),
          ).getByRole("button", { name: /2000-01-02\.md/ }),
        );
        await screen.findByRole("heading", { name: filename });
      }
      const editor = screen.getByRole("textbox", { name: "每日记忆内容" });
      const draft = `${stores.daily[filename]} + unsaved draft`;
      await user.type(editor, " + unsaved draft");
      expect(editor).toHaveValue(draft);
      delete stores.daily[filename];
      if (emptyList) {
        delete stores.daily[newerFile];
        delete stores.daily[olderFile];
      }
      const survivingRecords = { ...stores.daily };
      await refetchDaily(filename);

      expect(
        await screen.findByText(
          `${filename.slice(0, 10)}的记录尚未创建。点击“保存”后即可创建。`,
        ),
      ).toBeVisible();

      expect(screen.getByRole("heading", { name: filename })).toBeVisible();
      expect(screen.getByRole("textbox", { name: "每日记忆内容" })).toBe(
        editor,
      );
      expect(editor).toHaveValue(draft);
      expect(screen.getByText("未保存")).toBeVisible();
      expect(
        screen.queryByText("今天的记录尚未创建。点击“保存”后即可创建。"),
      ).not.toBeInTheDocument();
      expect(screen.queryByText("还没有每日记忆")).not.toBeInTheDocument();
      expect(ports.memory.writeDailyFile).not.toHaveBeenCalled();
      expect(ports.memory.deleteDailyFile).not.toHaveBeenCalled();
      expect(ports.memory.readDailyFile).not.toHaveBeenCalledWith(
        localTodayFilename(),
      );
      expect(stores.daily[filename]).toBeUndefined();

      await user.click(screen.getByRole("button", { name: "保存" }));
      expect(await screen.findByText(`${filename} 已保存`)).toBeVisible();
      expect(ports.memory.writeDailyFile).toHaveBeenCalledExactlyOnceWith(
        filename,
        draft,
      );
      expect(stores.daily).toEqual({ ...survivingRecords, [filename]: draft });
      expect(editor).toHaveValue(draft);
      expect(screen.queryByText("未保存")).not.toBeInTheDocument();
      expect(screen.queryByText(/的记录尚未创建/)).not.toBeInTheDocument();
    },
  );

  it("updates the missing state after an external recreation while retaining the local draft", async () => {
    const filename = localTodayFilename();
    const { ports, stores } = statefulMemoryPorts({
      "openclaw-memory": "memory",
    });
    const refetchDaily = renderRefreshableMemory(ports);
    const user = userEvent.setup();
    await screen.findByRole("textbox", { name: "记忆内容" });
    await user.click(screen.getByRole("tab", { name: "每日记忆" }));
    await screen.findByText("还没有每日记忆");
    await user.click(screen.getByRole("button", { name: "记录今日内容" }));
    const editor = await screen.findByRole("textbox", { name: "每日记忆内容" });
    await user.type(editor, "local draft");
    stores.daily[filename] = "externally created record";
    await refetchDaily(filename);
    await waitFor(() =>
      expect(screen.queryByText(/的记录尚未创建/)).not.toBeInTheDocument(),
    );

    expect(screen.getByRole("textbox", { name: "每日记忆内容" })).toBe(editor);
    expect(editor).toHaveValue("local draft");
    expect(screen.queryByText(/的记录尚未创建/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "删除" })).toBeEnabled();
    expect(screen.getByText("未保存")).toBeVisible();
    expect(ports.memory.writeDailyFile).not.toHaveBeenCalled();
    expect(stores.daily[filename]).toBe("externally created record");

    await user.click(screen.getByRole("button", { name: "保存" }));
    expect(await screen.findByText(`${filename} 已保存`)).toBeVisible();
    expect(ports.memory.writeDailyFile).toHaveBeenCalledExactlyOnceWith(
      filename,
      "local draft",
    );
    expect(stores.daily[filename]).toBe("local draft");
  });

  it("guards dirty long-term document and tab changes with the shared dialog", async () => {
    const diagnostics = vi.spyOn(console, "error");
    const { ports } = statefulMemoryPorts({
      "openclaw-memory": "memory",
      "openclaw-user": "user",
    });
    const user = userEvent.setup();
    renderMemory(ports);
    const editor = await screen.findByRole("textbox", { name: "记忆内容" });
    await user.type(editor, " dirty");

    let resources = screen.getByRole("region", { name: "长期记忆资源" });
    await user.click(
      within(resources).getByRole("button", { name: /OpenClaw · USER\.md/ }),
    );
    await cancelDialog(user, "放弃未保存的更改？");
    expect(editor).toHaveValue("memory dirty");

    resources = screen.getByRole("region", { name: "长期记忆资源" });
    await user.click(
      within(resources).getByRole("button", { name: /OpenClaw · USER\.md/ }),
    );
    await confirmDialog(user, "放弃未保存的更改？");
    const userEditor = await screen.findByRole("textbox", { name: "记忆内容" });
    expect(userEditor).toHaveValue("user");

    await user.type(userEditor, " dirty");
    await user.click(screen.getByRole("tab", { name: "每日记忆" }));
    await cancelDialog(user, "放弃未保存的更改？");
    expect(
      screen.getByRole("tab", { name: "长期记忆", selected: true }),
    ).toBeVisible();
    await user.click(screen.getByRole("tab", { name: "每日记忆" }));
    await confirmDialog(user, "放弃未保存的更改？");
    expect(
      await screen.findByRole("tab", { name: "每日记忆", selected: true }),
    ).toBeVisible();
    expect(diagnostics.mock.calls.flat().map(String).join(" ")).not.toMatch(
      /not configured to support act|not wrapped in act/,
    );
  });

  it("guards dirty daily file changes", async () => {
    const { ports } = statefulMemoryPorts(
      { "openclaw-memory": "memory" },
      {
        "2026-08-13.md": "newer",
        "2026-08-12.md": "older",
      },
    );
    const user = userEvent.setup();
    renderMemory(ports);
    await screen.findByRole("textbox", { name: "记忆内容" });
    await user.click(screen.getByRole("tab", { name: "每日记忆" }));
    let editor = await screen.findByRole("textbox", { name: "每日记忆内容" });
    await user.type(editor, " dirty");

    const list = screen.getByRole("region", { name: "每日记忆列表" });
    await user.click(
      within(list).getByRole("button", { name: /2026-08-12\.md/ }),
    );
    await cancelDialog(user, "放弃未保存的更改？");
    expect(editor).toHaveValue("newer dirty");

    await user.click(
      within(screen.getByRole("region", { name: "每日记忆列表" })).getByRole(
        "button",
        { name: /2026-08-12\.md/ },
      ),
    );
    await confirmDialog(user, "放弃未保存的更改？");
    editor = await screen.findByRole("textbox", { name: "每日记忆内容" });
    expect(editor).toHaveValue("older");
  });

  it("cancels dirty route navigation with the shared dialog", async () => {
    const { ports } = statefulMemoryPorts({
      "openclaw-memory": "memory",
    });
    const user = userEvent.setup();
    const router = renderMemory(ports, { showNavigationControl: true });
    const editor = await screen.findByRole("textbox", { name: "记忆内容" });
    await user.type(editor, " dirty");

    await user.click(screen.getByRole("button", { name: "打开其他测试页面" }));
    await cancelDialog(user, "放弃未保存的更改？");
    expect(router.state.location.pathname).toBe("/memory");
  });

  it("confirms dirty route navigation with the shared dialog", async () => {
    const { ports } = statefulMemoryPorts({
      "openclaw-memory": "memory",
    });
    const user = userEvent.setup();
    const router = renderMemory(ports, { showNavigationControl: true });
    const editor = await screen.findByRole("textbox", { name: "记忆内容" });
    await user.type(editor, " dirty");

    await user.click(screen.getByRole("button", { name: "打开其他测试页面" }));
    await confirmDialog(user, "放弃未保存的更改？");
    expect(await screen.findByText("其他页面")).toBeVisible();
    expect(router.state.location.pathname).toBe("/other");
  });

  it("renders a truthful browser native-only state without seeded memory", async () => {
    renderMemory(createBrowserFeaturePorts());

    expect(
      await screen.findByText("需要 FyAgent 桌面应用", undefined, {
        timeout: 5_000,
      }),
    ).toBeVisible();
    expect(document.body.textContent).not.toMatch(
      /示例会话|模拟扫描|同步任务|提炼草稿|Codex · 记忆/,
    );
  });

  it("shows long-term loading before rendering authoritative content", async () => {
    let resolveRead!: (content: string | null) => void;
    const pendingRead = new Promise<string | null>((resolve) => {
      resolveRead = resolve;
    });
    const { ports } = statefulMemoryPorts();
    ports.memory.readDocument = vi.fn(() => pendingRead);
    renderMemory(ports);

    expect(screen.getByText("正在加载长期记忆")).toBeVisible();
    resolveRead("loaded");
    expect(
      await screen.findByRole("textbox", { name: "记忆内容" }),
    ).toHaveValue("loaded");
  });

  it("distinguishes a real long-term read error from native-only mode", async () => {
    const { ports } = statefulMemoryPorts();
    ports.memory.readDocument = vi.fn(async () => {
      throw new Error("workspace unreadable");
    });
    renderMemory(ports);

    expect(
      await screen.findByText("无法加载长期记忆", undefined, {
        timeout: 5_000,
      }),
    ).toBeVisible();
    expect(screen.getByText("请稍后重试。")).toBeVisible();
    expect(screen.queryByText("workspace unreadable")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重试" })).toBeVisible();
    expect(screen.queryByText("需要 FyAgent 桌面应用")).not.toBeInTheDocument();
  });

  it("opens today's draft from an empty daily list", async () => {
    const { ports } = statefulMemoryPorts({
      "openclaw-memory": "memory",
    });
    ports.memory.listDailyFiles = vi.fn(async () => []);
    const user = userEvent.setup();
    renderMemory(ports);
    await screen.findByRole("textbox", { name: "记忆内容" });
    await user.click(screen.getByRole("tab", { name: "每日记忆" }));
    expect(await screen.findByText("还没有每日记忆")).toBeVisible();
    expect(
      screen.queryByRole("searchbox", { name: "搜索每日记忆" }),
    ).not.toBeInTheDocument();
    const record = screen.getByRole("button", { name: "记录今日内容" });
    record.focus();
    vi.stubGlobal("PointerEvent", MouseEvent);
    try {
      await user.keyboard("{Enter}");
    } finally {
      vi.unstubAllGlobals();
    }
    expect(
      await screen.findByRole("heading", { name: localTodayFilename() }),
    ).toBeVisible();
    const editor = screen.getByRole("textbox", { name: "每日记忆内容" });
    expect(editor).toHaveValue("");
    expect(editor).toHaveFocus();
    const save = screen.getByRole("button", { name: "保存" });
    const copy = screen.getByRole("button", { name: "复制每日记忆内容" });
    expect(save).toBeDisabled();
    expect(copy).toBeDisabled();
    await user.type(editor, "记录");
    expect(save).toBeEnabled();
    expect(copy).toBeEnabled();
    await user.clear(editor);
    expect(copy).toBeDisabled();
    expect(save).toBeDisabled();
    expect(ports.memory.writeDailyFile).not.toHaveBeenCalled();
  });

  it("shows native operation errors for daily search and directory open", async () => {
    const { ports } = statefulMemoryPorts(
      { "openclaw-memory": "memory" },
      { "2026-08-13.md": "daily" },
    );
    ports.memory.searchDailyFiles = vi.fn(async () => {
      throw new Error("search unavailable");
    });
    ports.memory.openOpenClawDirectory = vi.fn(async () => {
      throw new Error("open rejected");
    });
    const user = userEvent.setup();
    renderMemory(ports);
    await screen.findByRole("textbox", { name: "记忆内容" });
    await user.click(screen.getByRole("tab", { name: "每日记忆" }));
    await screen.findByRole("textbox", { name: "每日记忆内容" });

    await user.click(screen.getByRole("button", { name: "打开记忆目录" }));
    expect(await screen.findByText("无法打开目录：请稍后重试。")).toBeVisible();
    expect(screen.queryByText("open rejected")).not.toBeInTheDocument();
    await user.type(
      screen.getByRole("searchbox", { name: "搜索每日记忆" }),
      "missing",
    );
    expect(
      await screen.findByText("搜索失败：请稍后重试。", undefined, {
        timeout: 5_000,
      }),
    ).toBeVisible();
  });
});

it("loads the workbench inbox for the current project on demand and guards a new capture", async () => {
  const { ports } = statefulMemoryPorts();
  const scope = "c0000000-a001-8000-a000-000000000001";
  const row = { id: "p", name: "当前项目" };
  ports.projectHome.read = vi.fn(async () => ({
    scope,
    current: { ...row, revision: "1", seats: [], items: [] },
    projects: [row],
  }));
  ports.workbenchMemory.read = vi.fn(async () => ({
    scope,
    revision: null,
    captures: [],
    items: [],
    cleanupPending: 0,
  }));
  renderMemory(ports);
  const user = userEvent.setup();
  expect(ports.workbenchMemory.read).not.toHaveBeenCalled();
  await user.click(screen.getByRole("tab", { name: "工作台记忆" }));
  const box = await screen.findByRole("textbox", { name: "待审记忆正文" });
  expect(ports.workbenchMemory.read).toHaveBeenCalledWith(scope);
  await user.type(box, "排版要求");
  await user.click(screen.getByRole("tab", { name: "每日记忆" }));
  expect(await screen.findByText("放弃未保存的更改？")).toBeVisible();
  await user.click(screen.getByRole("button", { name: "取消" }));
  expect(box).toHaveValue("排版要求");
});
