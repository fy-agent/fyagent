import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import {
  ExportPreviewDialog,
  type ExportTargetItem,
} from "@/pages/sessions/components/ExportPreviewDialog";
import {
  getParentDirectory,
  migratableSessionSchema,
  type MigratableSession,
} from "@/shared/features/session-migration";
import { sessionPackageSample } from "./samples";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

const targets: ExportTargetItem[] = [
  {
    providerId: "codex",
    sourcePath: "/isolated/session.jsonl",
    sessionId: "session-a",
    title: "会话 A",
  },
];

function previewSession(): MigratableSession {
  const raw = structuredClone(sessionPackageSample());
  return migratableSessionSchema.parse(
    (raw.sessions as Array<Record<string, unknown>>)[0],
  );
}

function orderedUserPreview(): MigratableSession {
  const raw = structuredClone(sessionPackageSample());
  const session = (raw.sessions as Array<Record<string, unknown>>)[0];
  session.messages = [
    { seq: 0, kind: "userText", text: "A：未获得答复。" },
    { seq: 1, kind: "userText", text: "B：重新提问。" },
    { seq: 2, kind: "assistantFinal", text: "B 的最终答复。" },
    { seq: 3, kind: "userText", text: "C：尾部未完成。" },
  ];
  const extraction = session.extraction as Record<string, unknown>;
  extraction.openUserMessages = [0, 3];
  return migratableSessionSchema.parse(session);
}

function dialogProps(
  onPreviewSession: (
    providerId: string,
    sourcePath: string,
  ) => Promise<MigratableSession>,
) {
  return {
    open: true,
    onOpenChange: vi.fn(),
    targets,
    onPreviewSession,
    onExport: vi.fn(async (_items, targetPath: string) => ({
      path: targetPath,
      sessionCount: 1,
      byteLen: 128,
      packageFileDigest: "a".repeat(64),
    })),
    onPickExportPath: vi.fn(async () => "/tmp/export.json"),
    originRef: undefined,
  };
}

describe("session export preview behavior", () => {
  it("retries the frozen source selection after extraction refusal without saving or restoring", async () => {
    const user = userEvent.setup();
    const preview = vi
      .fn<
        (providerId: string, sourcePath: string) => Promise<MigratableSession>
      >()
      .mockRejectedValueOnce({
        code: "finalAnswerIndeterminate",
        detail: { reason: "SECRET" },
      })
      .mockResolvedValueOnce(previewSession());
    const props = dialogProps(preview);
    render(<ExportPreviewDialog {...props} />);
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("导出内容未通过格式或完整性校验");
    expect(alert).toHaveTextContent("会话提取");
    expect(alert).toHaveTextContent("未调用目标恢复，未写入目标会话");
    expect(screen.queryByText(/导出被安全阻断|合规审查/u)).toBeNull();
    expect(alert).not.toHaveTextContent("SECRET");
    expect(props.onExport).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "重新读取与提取" }));
    await screen.findByText(/用户原始提示词/u);
    expect(preview.mock.calls).toEqual([
      ["codex", "/isolated/session.jsonl"],
      ["codex", "/isolated/session.jsonl"],
    ]);
    expect(props.onExport).not.toHaveBeenCalled();
  });

  it("displays saved file location and copy controls after export completes", async () => {
    const user = userEvent.setup();
    const props = dialogProps(async () => previewSession());
    render(<ExportPreviewDialog {...props} />);

    const dialog = await screen.findByRole("dialog");
    await waitFor(() =>
      expect(
        within(dialog).getByRole("button", { name: "选择保存位置" }),
      ).toBeEnabled(),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "选择保存位置" }),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "确认导出迁移包" }),
    );

    expect(
      await within(dialog).findByText("会话包导出完成", { exact: true }),
    ).toBeVisible();
    expect(
      within(dialog).getByText("/tmp/export.json", { exact: true }),
    ).toBeVisible();
    expect(within(dialog).getByText("/tmp", { exact: true })).toBeVisible();
    expect(
      within(dialog).getByRole("button", { name: "复制文件路径" }),
    ).toBeVisible();
    expect(
      within(dialog).getByRole("button", { name: "复制所在目录" }),
    ).toBeVisible();
  });

  it("leaves ready state immediately when preview validation re-enters", async () => {
    const user = userEvent.setup();
    const initialPreview = vi.fn(async () => previewSession());
    const initialProps = dialogProps(initialPreview);
    const view = render(<ExportPreviewDialog {...initialProps} />);

    const dialog = await screen.findByRole("dialog");
    await waitFor(() =>
      expect(
        within(dialog).getByRole("button", { name: "选择保存位置" }),
      ).toBeEnabled(),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "选择保存位置" }),
    );
    expect(
      within(dialog).getByRole("button", { name: "确认导出迁移包" }),
    ).toBeEnabled();

    const revalidation = deferred<MigratableSession>();
    const nextProps = {
      ...initialProps,
      onPreviewSession: vi.fn(() => revalidation.promise),
    };
    view.rerender(<ExportPreviewDialog {...nextProps} />);

    await waitFor(() =>
      expect(
        within(dialog).getByRole("button", { name: "确认导出迁移包" }),
      ).toBeDisabled(),
    );
    expect(within(dialog).getAllByText(/正在读取/u).length).toBeGreaterThan(0);
    expect(initialProps.onExport).not.toHaveBeenCalled();
  });

  it("ignores a superseded extraction response after the new selection is ready", async () => {
    const user = userEvent.setup();
    const stale = deferred<MigratableSession>();
    const current = previewSession();
    current.messages[0].text = "当前选择的提问";
    const preview = vi.fn(async (_providerId: string, sourcePath: string) =>
      sourcePath === targets[0].sourcePath ? stale.promise : current,
    );
    const props = dialogProps(preview);
    const view = render(<ExportPreviewDialog {...props} />);
    await waitFor(() => expect(preview).toHaveBeenCalledTimes(1));

    const nextTargets = [
      {
        ...targets[0],
        sourcePath: "/isolated/current.jsonl",
        sessionId: "session-current",
      },
    ];
    view.rerender(<ExportPreviewDialog {...props} targets={nextTargets} />);
    await screen.findByText(/当前选择的提问/u);
    await user.click(screen.getByRole("button", { name: "选择保存位置" }));
    expect(
      screen.getByRole("button", { name: "确认导出迁移包" }),
    ).toBeEnabled();

    const old = previewSession();
    old.messages[0].text = "过期选择的提问";
    await act(async () => {
      stale.resolve(old);
    });

    expect(screen.getByText(/当前选择的提问/u)).toBeVisible();
    expect(screen.queryByText(/过期选择的提问/u)).toBeNull();
    expect(
      screen.getByRole("button", { name: "确认导出迁移包" }),
    ).toBeEnabled();
    expect(props.onExport).not.toHaveBeenCalled();
  });

  it("previews consecutive users as ordered messages with incomplete state", async () => {
    render(
      <ExportPreviewDialog
        {...dialogProps(async () => orderedUserPreview())}
      />,
    );

    const dialog = await screen.findByRole("dialog");
    const preview = await waitFor(() => {
      const element = dialog.querySelector(".fy-pure-text-box");
      expect(element).not.toBeNull();
      expect(element?.textContent).toContain("A：未获得答复。");
      return element as HTMLElement;
    });
    const text = preview.textContent ?? "";

    const bodies = [
      "A：未获得答复。",
      "B：重新提问。",
      "B 的最终答复。",
      "C：尾部未完成。",
    ];
    expect(bodies.map((body) => text.indexOf(body))).toEqual(
      [...bodies.map((body) => text.indexOf(body))].sort((a, b) => a - b),
    );
    for (const body of bodies) {
      expect(text.split(body)).toHaveLength(2);
    }
    expect(text.match(/未完成/gu)?.length ?? 0).toBeGreaterThanOrEqual(2);
  });

  it("computes root parent directories accurately and renders them on completion", async () => {
    expect(getParentDirectory("D:\\package.json")).toBe("D:\\");
    expect(getParentDirectory("D:/package.json")).toBe("D:/");
    expect(getParentDirectory("/package.json")).toBe("/");
    expect(getParentDirectory("/tmp/export.json")).toBe("/tmp");
    expect(getParentDirectory("D:\\exports\\package.json")).toBe("D:\\exports");

    const user = userEvent.setup();
    const props = {
      ...dialogProps(async () => previewSession()),
      onPickExportPath: vi.fn(async () => "D:\\package.json"),
    };
    render(<ExportPreviewDialog {...props} />);

    const dialog = await screen.findByRole("dialog");
    await waitFor(() =>
      expect(
        within(dialog).getByRole("button", { name: "选择保存位置" }),
      ).toBeEnabled(),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "选择保存位置" }),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "确认导出迁移包" }),
    );

    expect(
      await within(dialog).findByText("D:\\package.json", { exact: true }),
    ).toBeVisible();
    expect(within(dialog).getByText("D:\\", { exact: true })).toBeVisible();
  });

  it("offers default filename hint and last-directory shortcut button", async () => {
    const user = userEvent.setup();
    const props = {
      ...dialogProps(async () => previewSession()),
      defaultExportDir: "/Users/alice/Exports",
    };
    render(<ExportPreviewDialog {...props} />);

    const dialog = await screen.findByRole("dialog");
    const shortcutBtn = await within(dialog).findByRole("button", {
      name: /沿用上次导出目录（\/Users\/alice\/Exports）/u,
    });
    await user.click(shortcutBtn);

    const input = within(dialog).getByLabelText(
      "保存文件路径 (.json)：",
    ) as HTMLInputElement;
    expect(input.value).toMatch(
      /^\/Users\/alice\/Exports\/fyagent-session-codex-\d{4}-\d{2}-\d{2}\.json$/u,
    );
    expect(
      within(dialog).getByRole("button", { name: "确认导出迁移包" }),
    ).toBeEnabled();
  });

  it.each([
    [
      "会话中没有可提取的完整问答，需要一条用户提问和随后的最终回复。",
      /会话中没有可提取的完整问答/u,
    ],
    [
      "JSONL 第 12 行格式错误，请检查 JSON 语法或重复字段。",
      /第 12 行格式错误/u,
    ],
    [
      "无法读取 JSONL 第 7 行：/private/secret/raw-os-error",
      /第 7 行，请检查文件编码与完整性/u,
    ],
  ])(
    "surfaces safe specific extraction failure details for %s without leaking raw secrets",
    async (backendReason, expectedPattern) => {
      const preview = vi.fn(async () => {
        throw {
          code: "sourceUnreadable",
          detail: { provider_id: "codex", reason: backendReason },
        };
      });
      render(<ExportPreviewDialog {...dialogProps(preview)} />);

      const alert = await screen.findByRole("alert");
      expect(alert).toHaveTextContent(expectedPattern);
      expect(alert).not.toHaveTextContent("raw-os-error");
      expect(alert).not.toHaveTextContent("/private/secret");
    },
  );

  it("shows a lightweight non-blocking compatibility badge only for unverified Codex CLI versions", async () => {
    const user = userEvent.setup();
    const buildCodexPreview = (cliVersion: string) => {
      const session = previewSession();
      session.origin.cliVersion = cliVersion;
      session.extraction.ruleVerifiedVersions = ["=0.154.0", "=0.166.0"];
      return session;
    };

    const verifiedView = render(
      <ExportPreviewDialog
        {...dialogProps(async () => buildCodexPreview("0.166.0"))}
      />,
    );
    const verifiedDialog = await screen.findByRole("dialog");
    await waitFor(() =>
      expect(
        within(verifiedDialog).getByRole("button", { name: "选择保存位置" }),
      ).toBeEnabled(),
    );
    expect(
      within(verifiedDialog).queryByText(/兼容模式提取|已按兼容规则提取/u),
    ).toBeNull();
    verifiedView.unmount();

    const tolerantProps = dialogProps(async () => buildCodexPreview("0.180.0"));
    render(<ExportPreviewDialog {...tolerantProps} />);
    const tolerantDialog = await screen.findByRole("dialog");
    expect(
      await within(tolerantDialog).findByText("兼容模式提取（CLI v0.180.0）", {
        exact: true,
      }),
    ).toBeVisible();
    await user.click(
      within(tolerantDialog).getByRole("button", { name: "选择保存位置" }),
    );
    expect(
      within(tolerantDialog).getByRole("button", { name: "确认导出迁移包" }),
    ).toBeEnabled();
  });
});
