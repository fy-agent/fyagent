import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { ToolCatalogPanel } from "@/pages/mcp/tool-catalog";
import type {
  ToolCatalogBudget,
  ToolCatalogPort,
  ToolCatalogProbeReport,
  ToolCatalogResponse,
} from "@/shared/features/tool-catalog";

const SCOPE_A = "123e4567-e89b-12d3-a456-426614174000";
const SCOPE_B = "223e4567-e89b-12d3-a456-426614174000";
const TOKEN_1 = "323e4567-e89b-12d3-a456-426614174000";
const TOKEN_2 = "423e4567-e89b-12d3-a456-426614174000";
const SERVER_A = "local-docs-mcp";
const SERVER_B = "local-search-mcp";

function makeReport(
  overrides: Partial<ToolCatalogProbeReport> = {},
): ToolCatalogProbeReport {
  return {
    targetId: SERVER_A,
    sourceDigest: "a".repeat(64),
    toolNamesDigest: "b".repeat(64),
    toolCount: 6,
    paginationComplete: true,
    schemaDigest: "c".repeat(64),
    estimatedTokens: 1600,
    schemaBytes: 1600,
    estimatorVersion: "mcp-utf8-byte-upper-v1",
    verifiedAt: 1764000000000,
    unknownReason: null,
    ...overrides,
  };
}

function makeBudget(
  overrides: Partial<ToolCatalogBudget> = {},
): ToolCatalogBudget {
  return {
    single: 1600,
    project: {
      estimatedTokens: 3200,
      limit: 10000,
      status: "within",
    },
    global: {
      estimatedTokens: 6400,
      limit: 20000,
      status: "within",
    },
    ...overrides,
  };
}

function makeResponse(
  overrides: Partial<ToolCatalogResponse> = {},
): ToolCatalogResponse {
  return {
    scope: SCOPE_A,
    serverId: SERVER_A,
    token: TOKEN_1,
    sourceKind: "http",
    supportsCatalog: true,
    destination: "https://catalog.example.org",
    state: "verified",
    report: makeReport(),
    budget: makeBudget(),
    ...overrides,
  };
}

interface MockToolCatalogPort extends ToolCatalogPort {
  read: ReturnType<typeof vi.fn<ToolCatalogPort["read"]>>;
  probe: ReturnType<typeof vi.fn<ToolCatalogPort["probe"]>>;
}

function createMockPort(
  overrides: Partial<MockToolCatalogPort> = {},
): MockToolCatalogPort {
  return {
    readDrift: vi.fn<ToolCatalogPort["readDrift"]>(async () => new Map()),
    read: vi.fn<ToolCatalogPort["read"]>(async () => makeResponse()),
    probe: vi.fn<ToolCatalogPort["probe"]>(async () =>
      makeResponse({ token: null }),
    ),
    ...overrides,
  };
}

describe("ToolCatalogPanel", () => {
  it("starts collapsed without calling read or probe, reads locally on expand, and shows verified within-budget details without internal leaks", async () => {
    const user = userEvent.setup();
    const port = createMockPort();

    const { container } = render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    const toggle = screen.getByRole("button", { name: "工具目录与用量" });
    expect(toggle.tagName).toBe("BUTTON");
    expect(toggle).toHaveAttribute("tabindex", "0");
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(port.read).not.toHaveBeenCalled();
    expect(port.probe).not.toHaveBeenCalled();

    await user.click(toggle);

    expect(port.read).toHaveBeenCalledTimes(1);
    expect(port.read).toHaveBeenCalledWith(SCOPE_A, SERVER_A);
    expect(port.probe).not.toHaveBeenCalled();

    await screen.findByText("6 个");
    expect(screen.getByText("1,600 Token")).toBeVisible();
    expect(screen.getByText(/3,200 \/ 10,000 Token/)).toBeVisible();
    expect(screen.getByText(/6,400 \/ 20,000 Token/)).toBeVisible();
    expect(screen.getByText("完整")).toBeVisible();
    expect(screen.getByText(/UTF-8 字节保守估算/)).toBeVisible();
    expect(screen.getByText(/计费以服务为准/)).toBeVisible();
    expect(screen.getByText(/本机已分配的服务/)).toBeVisible();
    expect(screen.getByText(/不能执行任何工具/)).toBeVisible();
    expect(screen.getByText(/不附带本机环境/)).toBeVisible();
    expect(screen.getByText(/未验证第三方软件自主读取和执行/)).toBeVisible();

    // Every rendered button is a native button with tabIndex=0
    for (const button of container.querySelectorAll("button")) {
      expect(button.getAttribute("tabindex")).toBe("0");
    }

    // Must never echo internal enums, digests, token, scope UUID, or estimator version
    const visibleText = container.textContent ?? "";
    expect(visibleText).not.toContain(TOKEN_1);
    expect(visibleText).not.toContain(SCOPE_A);
    expect(visibleText).not.toContain("a".repeat(16));
    expect(visibleText).not.toContain("b".repeat(16));
    expect(visibleText).not.toContain("c".repeat(16));
    expect(visibleText).not.toContain("mcp-utf8-byte-upper-v1");
    expect(visibleText).not.toMatch(
      /\b(stdio|http|sse|unknown|verified|unverified|within|requires_confirmation|approval_required)\b/,
    );
  });

  it("shows 80% warning and 100% requires-confirmation budget notices", async () => {
    const user = userEvent.setup();
    const port = createMockPort({
      read: vi
        .fn<ToolCatalogPort["read"]>()
        .mockResolvedValueOnce(
          makeResponse({
            budget: makeBudget({
              single: 8000,
              project: {
                estimatedTokens: 8000,
                limit: 10000,
                status: "warning",
              },
              global: {
                estimatedTokens: 9000,
                limit: 20000,
                status: "within",
              },
            }),
          }),
        )
        .mockResolvedValueOnce(
          makeResponse({
            budget: makeBudget({
              single: 10500,
              project: {
                estimatedTokens: 10500,
                limit: 10000,
                status: "requires_confirmation",
              },
              global: {
                estimatedTokens: 20000,
                limit: 20000,
                status: "requires_confirmation",
              },
            }),
          }),
        ),
    });

    render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));
    expect(await screen.findByText(/预算已达到 80% 提醒阈值/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "重新读取" }));
    expect(
      await screen.findByText(/预算已达到 100% 上限.*另行确认/),
    ).toBeVisible();

    // Opening confirmation at 100% budget shows explicit separate-confirmation warning
    await user.click(screen.getByRole("button", { name: "检查工具目录" }));
    expect(
      screen.getByText(/当前预算已达到 100% 上限，请另行确认/),
    ).toBeVisible();
  });

  it("displays genuine zero only for a verified empty catalog", async () => {
    const user = userEvent.setup();
    const port = createMockPort({
      read: vi.fn<ToolCatalogPort["read"]>(async () =>
        makeResponse({
          report: makeReport({
            toolCount: 0,
            estimatedTokens: 0,
            schemaBytes: 2,
          }),
          budget: {
            single: 0,
            project: { estimatedTokens: 0, limit: 10000, status: "within" },
            global: { estimatedTokens: 0, limit: 20000, status: "within" },
          },
        }),
      ),
    });

    render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));
    expect(await screen.findByText("0 个")).toBeVisible();
    expect(screen.getByText("0 Token")).toBeVisible();
    expect(screen.queryByText(/未知用量不按 0 计算/)).not.toBeInTheDocument();
  });

  it("never displays or counts unknown catalog metrics as zero, and hides raw reason or digest text", async () => {
    const user = userEvent.setup();
    const port = createMockPort({
      read: vi.fn<ToolCatalogPort["read"]>(async () =>
        makeResponse({
          state: "unknown",
          report: makeReport({
            toolNamesDigest: null,
            toolCount: null,
            paginationComplete: false,
            schemaDigest: null,
            estimatedTokens: null,
            schemaBytes: null,
            unknownReason: "limit_exceeded",
          }),
          budget: {
            single: null,
            project: {
              estimatedTokens: null,
              limit: 10000,
              status: "unknown",
            },
            global: {
              estimatedTokens: null,
              limit: 20000,
              status: "unknown",
            },
          },
        }),
      ),
    });

    const { container } = render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));

    expect(await screen.findByText(/未知用量不按 0 计算/)).toBeVisible();
    expect(screen.getByText(/超出检查上限/)).toBeVisible();

    const text = container.textContent ?? "";
    expect(text).not.toMatch(/(?<![\d,])0 个/);
    expect(text).not.toMatch(/(?<![\d,])0 Token/);
    expect(text).not.toMatch(/(?<![\d,])0 \/ /);
    expect(text).not.toMatch(/(?<![\d,])0%/);
    expect(text).not.toContain("limit_exceeded");
    expect(text).not.toContain("a".repeat(16));

    const singleLabel = screen.getByText("单项说明 Token");
    expect(singleLabel.nextElementSibling).toHaveTextContent("未知");
    const countLabel = screen.getByText("工具数量");
    expect(countLabel.nextElementSibling).toHaveTextContent("未知");
  });

  it("treats unknown state with an unverified historical report as unknown without claiming complete pagination, known count, or verified cost while preserving timeout and verified states", async () => {
    const user = userEvent.setup();
    const unknownBudget: ToolCatalogBudget = {
      single: null,
      project: {
        estimatedTokens: null,
        limit: 10000,
        status: "unknown",
      },
      global: {
        estimatedTokens: null,
        limit: 20000,
        status: "unknown",
      },
    };
    const port = createMockPort({
      read: vi
        .fn<ToolCatalogPort["read"]>()
        .mockResolvedValueOnce(
          makeResponse({
            state: "unknown",
            report: makeReport({
              toolCount: 6,
              paginationComplete: true,
              estimatedTokens: 1600,
              schemaBytes: 1600,
              estimatorVersion: "mcp-utf8-byte-upper-v0",
              verifiedAt: 1764000000000,
              unknownReason: null,
            }),
            budget: unknownBudget,
          }),
        )
        .mockResolvedValueOnce(
          makeResponse({
            state: "unknown",
            report: makeReport({
              toolCount: 0,
              paginationComplete: true,
              estimatedTokens: 0,
              schemaBytes: 2,
              verifiedAt: 4102444800000,
              unknownReason: null,
            }),
            budget: unknownBudget,
          }),
        )
        .mockResolvedValueOnce(
          makeResponse({
            state: "unknown",
            report: makeReport({
              toolNamesDigest: null,
              toolCount: null,
              paginationComplete: false,
              schemaDigest: null,
              estimatedTokens: null,
              schemaBytes: null,
              unknownReason: "timeout",
            }),
            budget: unknownBudget,
          }),
        )
        .mockResolvedValueOnce(makeResponse()),
    });

    const { container } = render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));

    expect(await screen.findByText("状态未知")).toBeVisible();
    expect(screen.getByText(/未知用量不按 0 计算/)).toBeVisible();
    expect(screen.queryByText("已核实")).not.toBeInTheDocument();
    expect(screen.queryByText(/已过期/)).not.toBeInTheDocument();
    expect(
      screen.getByText("最近核实时间").nextElementSibling,
    ).toHaveTextContent("未知");
    expect(
      screen.getByText("分页是否完整").nextElementSibling,
    ).toHaveTextContent("未知");
    expect(screen.queryByText("完整")).not.toBeInTheDocument();
    expect(screen.getByText("工具数量").nextElementSibling).toHaveTextContent(
      "未知",
    );
    expect(screen.queryByText("6 个")).not.toBeInTheDocument();
    expect(
      screen.getByText("单项说明 Token").nextElementSibling,
    ).toHaveTextContent("未知");
    expect(screen.queryByText("1,600 Token")).not.toBeInTheDocument();
    expect(screen.queryByText("正常")).not.toBeInTheDocument();

    const unsupportedEstimatorText = container.textContent ?? "";
    expect(unsupportedEstimatorText).not.toMatch(/(?<![\d,])0 个/);
    expect(unsupportedEstimatorText).not.toMatch(/(?<![\d,])0 Token/);
    expect(unsupportedEstimatorText).not.toMatch(/(?<![\d,])0 \/ /);
    expect(unsupportedEstimatorText).not.toMatch(/(?<![\d,])0%/);
    expect(unsupportedEstimatorText).not.toContain("mcp-utf8-byte-upper-v0");

    // Abnormal future timestamp with historical empty report remains unknown and never counts as zero
    await user.click(screen.getByRole("button", { name: "重新读取" }));
    await waitFor(() => {
      expect(port.read).toHaveBeenCalledTimes(2);
      expect(screen.getByRole("button", { name: "重新读取" })).toBeEnabled();
    });
    expect(screen.getByText("状态未知")).toBeVisible();
    expect(screen.getByText(/未知用量不按 0 计算/)).toBeVisible();
    expect(screen.queryByText("已核实")).not.toBeInTheDocument();
    expect(
      screen.getByText("最近核实时间").nextElementSibling,
    ).toHaveTextContent("未知");
    expect(
      screen.getByText("分页是否完整").nextElementSibling,
    ).toHaveTextContent("未知");
    expect(screen.getByText("工具数量").nextElementSibling).toHaveTextContent(
      "未知",
    );
    expect(
      screen.getByText("单项说明 Token").nextElementSibling,
    ).toHaveTextContent("未知");

    const abnormalTimeText = container.textContent ?? "";
    expect(abnormalTimeText).not.toContain("2100");
    expect(abnormalTimeText).not.toMatch(/(?<![\d,])0 个/);
    expect(abnormalTimeText).not.toMatch(/(?<![\d,])0 Token/);
    expect(abnormalTimeText).not.toMatch(/(?<![\d,])0 \/ /);
    expect(abnormalTimeText).not.toMatch(/(?<![\d,])0%/);

    // Explicit timeout notice and incomplete pagination preserved
    await user.click(screen.getByRole("button", { name: "重新读取" }));
    expect(
      await screen.findByText(
        "等待服务响应超时，目前无法核实工具目录。请稍后重试。",
      ),
    ).toBeVisible();
    expect(screen.getByText("状态未知")).toBeVisible();
    expect(
      screen.getByText("分页是否完整").nextElementSibling,
    ).toHaveTextContent("不完整");
    expect(screen.getByText("工具数量").nextElementSibling).toHaveTextContent(
      "未知",
    );
    expect(
      screen.getByText("单项说明 Token").nextElementSibling,
    ).toHaveTextContent("未知");
    expect(container.textContent ?? "").not.toContain("timeout");

    // Normal verified state preserved
    await user.click(screen.getByRole("button", { name: "重新读取" }));
    expect(await screen.findByText("已核实")).toBeVisible();
    expect(
      screen.getByText("分页是否完整").nextElementSibling,
    ).toHaveTextContent("完整");
    expect(screen.getByText("工具数量").nextElementSibling).toHaveTextContent(
      "6 个",
    );
    expect(
      screen.getByText("单项说明 Token").nextElementSibling,
    ).toHaveTextContent("1,600 Token");
    expect(
      screen.getByText("最近核实时间").nextElementSibling,
    ).not.toHaveTextContent("未知");
    expect(screen.getByText(/3,200 \/ 10,000 Token/)).toBeVisible();
  });

  it("prominently warns that old approval cannot be reused for expired, source_changed, and schema_changed states", async () => {
    const user = userEvent.setup();
    const port = createMockPort({
      read: vi
        .fn<ToolCatalogPort["read"]>()
        .mockResolvedValueOnce(
          makeResponse({
            state: "expired",
            report: makeReport(),
            budget: {
              single: null,
              project: {
                estimatedTokens: null,
                limit: 10000,
                status: "unknown",
              },
              global: {
                estimatedTokens: null,
                limit: 20000,
                status: "unknown",
              },
            },
          }),
        )
        .mockResolvedValueOnce(
          makeResponse({
            state: "source_changed",
            report: makeReport({
              unknownReason: "approval_changed",
              paginationComplete: false,
              toolCount: null,
              estimatedTokens: null,
              schemaBytes: null,
              toolNamesDigest: null,
              schemaDigest: null,
            }),
            budget: {
              single: null,
              project: {
                estimatedTokens: null,
                limit: 10000,
                status: "unknown",
              },
              global: {
                estimatedTokens: null,
                limit: 20000,
                status: "unknown",
              },
            },
          }),
        )
        .mockResolvedValueOnce(
          makeResponse({
            state: "schema_changed",
            report: makeReport({
              toolCount: 9,
              estimatedTokens: 2400,
              schemaBytes: 2400,
            }),
            budget: makeBudget({ single: 2400 }),
          }),
        ),
    });

    const { container } = render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));
    expect(await screen.findByText(/已过期.*旧批准不能沿用/)).toBeVisible();
    // Expired single budget is null -> never shown as 0 Token
    expect(
      screen.getByText("单项说明 Token").nextElementSibling,
    ).toHaveTextContent("未知");
    expect(container.textContent ?? "").not.toMatch(/(?<![\d,])0 Token/);

    await user.click(screen.getByRole("button", { name: "重新读取" }));
    expect(await screen.findByText(/来源已改变.*旧批准不能沿用/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "重新读取" }));
    expect(await screen.findByText(/定义已改变.*旧批准不能沿用/)).toBeVisible();
  });

  it("rejects a cross-target report returned by a port without rendering foreign metrics", async () => {
    const user = userEvent.setup();
    const port = createMockPort({
      read: vi.fn<ToolCatalogPort["read"]>(async () =>
        makeResponse({
          report: makeReport({ targetId: SERVER_B, toolCount: 77 }),
          budget: makeBudget({ single: 7700 }),
        }),
      ),
    });

    render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));
    expect(await screen.findByRole("alert")).toBeVisible();
    expect(screen.queryByText("77 个")).not.toBeInTheDocument();
    expect(screen.queryByText("7,700 Token")).not.toBeInTheDocument();
  });

  it("hides probe action for unsupported sources", async () => {
    const user = userEvent.setup();
    const port = createMockPort({
      read: vi.fn<ToolCatalogPort["read"]>(async () =>
        makeResponse({
          token: null,
          sourceKind: "stdio",
          supportsCatalog: false,
          destination: null,
          state: "unverified",
          report: null,
          budget: {
            single: null,
            project: { estimatedTokens: null, limit: 10000, status: "unknown" },
            global: { estimatedTokens: null, limit: 20000, status: "unknown" },
          },
        }),
      ),
    });

    render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));
    expect(await screen.findByText("不支持")).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "检查工具目录" }),
    ).not.toBeInTheDocument();
  });

  it("requires explicit confirmation before probing and blocks duplicate rapid clicks", async () => {
    const user = userEvent.setup();
    let resolveProbe!: (value: ToolCatalogResponse) => void;
    const port = createMockPort({
      read: vi.fn<ToolCatalogPort["read"]>(async () =>
        makeResponse({
          state: "unverified",
          report: null,
          budget: {
            single: null,
            project: { estimatedTokens: null, limit: 10000, status: "unknown" },
            global: { estimatedTokens: null, limit: 20000, status: "unknown" },
          },
        }),
      ),
      probe: vi.fn<ToolCatalogPort["probe"]>(
        () =>
          new Promise<ToolCatalogResponse>((resolve) => {
            resolveProbe = resolve;
          }),
      ),
    });

    render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));
    const checkButton = await screen.findByRole("button", {
      name: "检查工具目录",
    });

    // Clicking 检查工具目录 opens confirmation without calling probe
    await user.click(checkButton);
    expect(port.probe).not.toHaveBeenCalled();

    const confirmButton = screen.getByRole("button", { name: "确认检查目录" });
    expect(screen.getByText("https://catalog.example.org")).toBeVisible();
    expect(confirmButton).toHaveAttribute("tabindex", "0");

    // Rapid duplicate clicks only invoke probe once
    await Promise.all([user.click(confirmButton), user.click(confirmButton)]);
    expect(port.probe).toHaveBeenCalledTimes(1);
    expect(port.probe).toHaveBeenCalledWith(SCOPE_A, {
      serverId: SERVER_A,
      token: TOKEN_1,
      explicitConsent: true,
    });

    resolveProbe(
      makeResponse({
        token: null,
        state: "verified",
        report: makeReport({
          toolCount: 11,
          estimatedTokens: 2800,
          schemaBytes: 2800,
        }),
        budget: makeBudget({ single: 2800 }),
      }),
    );

    expect(await screen.findByText("11 个")).toBeVisible();
    expect(screen.getByText("2,800 Token")).toBeVisible();
  });

  it("handles read and probe failures safely without raw error leaks, auto-retry, fake success, or stale token reuse", async () => {
    const user = userEvent.setup();
    const rawSecretError = new Error(
      "http://127.0.0.1:9123/mcp Authorization: Bearer secret-xyz approval_required",
    );
    const port = createMockPort({
      read: vi
        .fn<ToolCatalogPort["read"]>()
        .mockRejectedValueOnce(rawSecretError)
        .mockResolvedValueOnce(
          makeResponse({
            token: TOKEN_1,
            state: "unverified",
            report: null,
            budget: {
              single: null,
              project: {
                estimatedTokens: null,
                limit: 10000,
                status: "unknown",
              },
              global: {
                estimatedTokens: null,
                limit: 20000,
                status: "unknown",
              },
            },
          }),
        ),
      probe: vi
        .fn<ToolCatalogPort["probe"]>()
        .mockRejectedValueOnce(rawSecretError),
    });

    const { container } = render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));
    expect(await screen.findByRole("alert")).toBeVisible();
    expect(port.read).toHaveBeenCalledTimes(1);
    expect(container.textContent ?? "").not.toContain("127.0.0.1");
    expect(container.textContent ?? "").not.toContain("secret-xyz");
    expect(container.textContent ?? "").not.toContain("approval_required");

    // Manual retry succeeds locally
    await user.click(screen.getByRole("button", { name: "重新读取" }));
    const checkButton = await screen.findByRole("button", {
      name: "检查工具目录",
    });
    await user.click(checkButton);
    await user.click(screen.getByRole("button", { name: "确认检查目录" }));

    expect(await screen.findByRole("alert")).toBeVisible();
    // Never auto-retries probe or read
    expect(port.probe).toHaveBeenCalledTimes(1);
    expect(port.read).toHaveBeenCalledTimes(2);
    // Consumed/failed token cannot be reused without re-reading
    expect(
      screen.queryByRole("button", { name: "检查工具目录" }),
    ).not.toBeInTheDocument();
    expect(container.textContent ?? "").not.toContain("secret-xyz");
    expect(container.textContent ?? "").not.toContain("已核实");
  });

  it("discards late responses and revokes old confirmation/token when switching server, scope, or becoming inactive", async () => {
    const user = userEvent.setup();
    let resolveProbeA!: (value: ToolCatalogResponse) => void;
    const port = createMockPort({
      read: vi
        .fn<ToolCatalogPort["read"]>()
        .mockResolvedValueOnce(makeResponse({ token: TOKEN_1 }))
        .mockResolvedValueOnce(
          makeResponse({
            scope: SCOPE_A,
            serverId: SERVER_B,
            token: TOKEN_2,
            report: makeReport({
              targetId: SERVER_B,
              toolCount: 2,
              estimatedTokens: 500,
              schemaBytes: 500,
            }),
            budget: makeBudget({ single: 500 }),
          }),
        ),
      probe: vi.fn<ToolCatalogPort["probe"]>(
        () =>
          new Promise<ToolCatalogResponse>((resolve) => {
            resolveProbeA = resolve;
          }),
      ),
    });

    const { rerender } = render(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_A}
        active={true}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));
    await user.click(
      await screen.findByRole("button", { name: "检查工具目录" }),
    );
    await user.click(screen.getByRole("button", { name: "确认检查目录" }));
    expect(port.probe).toHaveBeenCalledTimes(1);

    // Switch server while probe A is still in flight
    rerender(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_A}
        serverId={SERVER_B}
        active={true}
      />,
    );

    // Panel resets to collapsed and discards late probe A response
    expect(
      screen.getByRole("button", { name: "工具目录与用量" }),
    ).toHaveAttribute("aria-expanded", "false");

    resolveProbeA(
      makeResponse({
        scope: SCOPE_A,
        serverId: SERVER_A,
        token: null,
        report: makeReport({ targetId: SERVER_A, toolCount: 99 }),
        budget: makeBudget({ single: 9900 }),
      }),
    );

    await user.click(screen.getByRole("button", { name: "工具目录与用量" }));
    expect(await screen.findByText("2 个")).toBeVisible();
    expect(screen.queryByText("99 个")).not.toBeInTheDocument();

    // Open confirmation on SERVER_B, then flip active=false and switch scope
    await user.click(screen.getByRole("button", { name: "检查工具目录" }));
    expect(screen.getByRole("button", { name: "确认检查目录" })).toBeVisible();

    rerender(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_B}
        serverId={SERVER_B}
        active={false}
      />,
    );

    expect(
      screen.queryByRole("button", { name: "确认检查目录" }),
    ).not.toBeInTheDocument();

    // Becoming active again starts collapsed with zero stale confirmation or token reuse
    rerender(
      <ToolCatalogPanel
        port={port}
        scope={SCOPE_B}
        serverId={SERVER_B}
        active={true}
      />,
    );
    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "工具目录与用量" }),
      ).toHaveAttribute("aria-expanded", "false");
    });
    expect(port.probe).toHaveBeenCalledTimes(1);
  });

  it("supports keyboard activation via Enter on native buttons and ignores late read responses after collapsing", async () => {
    const previousPointerEvent = globalThis.PointerEvent;
    if (typeof globalThis.PointerEvent === "undefined") {
      Object.defineProperty(globalThis, "PointerEvent", {
        value: MouseEvent,
        configurable: true,
        writable: true,
      });
    }
    try {
      const user = userEvent.setup();
      let resolveLateRead!: (value: ToolCatalogResponse) => void;
      const port = createMockPort({
        read: vi
          .fn<ToolCatalogPort["read"]>()
          .mockImplementationOnce(
            () =>
              new Promise<ToolCatalogResponse>((resolve) => {
                resolveLateRead = resolve;
              }),
          )
          .mockResolvedValueOnce(makeResponse()),
      });

      render(
        <ToolCatalogPanel
          port={port}
          scope={SCOPE_A}
          serverId={SERVER_A}
          active={true}
        />,
      );

      const toggle = screen.getByRole("button", { name: "工具目录与用量" });
      toggle.focus();
      await user.keyboard("{Enter}");
      expect(port.read).toHaveBeenCalledTimes(1);

      // Collapse before read finishes, then resolve late read
      await user.keyboard("{Enter}");
      expect(toggle).toHaveAttribute("aria-expanded", "false");

      resolveLateRead(
        makeResponse({
          report: makeReport({ toolCount: 55 }),
          budget: makeBudget({ single: 5500 }),
        }),
      );

      await waitFor(() => {
        expect(screen.queryByText("55 个")).not.toBeInTheDocument();
      });

      // Expand again via keyboard Space -> gets fresh read
      await user.keyboard(" ");
      expect(await screen.findByText("6 个")).toBeVisible();
      expect(screen.queryByText("55 个")).not.toBeInTheDocument();
    } finally {
      if (previousPointerEvent === undefined) {
        Reflect.deleteProperty(globalThis, "PointerEvent");
      } else {
        Object.defineProperty(globalThis, "PointerEvent", {
          value: previousPointerEvent,
          configurable: true,
          writable: true,
        });
      }
    }
  });
});
