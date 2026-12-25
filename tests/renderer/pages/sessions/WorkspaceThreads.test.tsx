import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { SessionRows } from "@/pages/sessions/components/SessionRows";
import { SessionReader } from "@/pages/sessions/components/SessionReader";
import {
  sessionMessageSchema,
  type SessionMeta,
} from "@/shared/features/session-migration";

const sample: SessionMeta = {
  providerId: "codex",
  sessionId: "session-a",
  title: "核对首页",
  projectDir: "/work/app",
  lastActiveAt: new Date(new Date().getFullYear(), 11, 4, 11).getTime(),
  totalTokens: 150000,
};

describe("workspace local sessions", () => {
  it("keeps same-name directories separate, lists the Agent, date and reported usage, and collapses each project independently", async () => {
    const user = userEvent.setup();
    const select = vi.fn();
    render(
      <SessionRows
        sessions={[
          sample,
          {
            ...sample,
            sessionId: "b",
            providerId: "gemini",
            title: "校对文案",
            totalTokens: undefined,
          },
          {
            ...sample,
            sessionId: "c",
            projectDir: "/second/app",
            title: "另一份工程",
          },
        ]}
        onSelect={select}
      />,
    );
    const group = within(screen.getByRole("region", { name: "/work/app" }));
    expect(group.getByRole("img", { name: "Codex" })).toBeVisible();
    expect(group.getByRole("img", { name: /Gemini/ })).toBeVisible();
    expect(group.getAllByText("12月4日")).toHaveLength(2);
    expect(group.getByText("150.0K tokens")).toBeVisible();
    expect(group.getByTitle("软件未记录用量")).toHaveTextContent("—");
    await user.click(group.getByRole("button", { expanded: true }));
    expect(group.queryByText("核对首页")).toBeNull();
    expect(screen.getByText("另一份工程")).toBeVisible();
    expect(select).not.toHaveBeenCalled();
  });

  it("shows only conversation text when a strict preview is unavailable and keeps file references inert", async () => {
    const user = userEvent.setup();
    const messages = [
      { role: "user", content: "注入的指令", injected: true },
      { role: "user", content: "检查进度" },
      {
        role: "assistant",
        blocks: [
          {
            type: "tool_call",
            rawName: "run",
            title: "内部命令",
            diff: { files: [{ path: "/work/app/one.ts" }] },
          },
          { type: "tool_result", preview: "内部日志" },
          { type: "thinking", text: "内部思考" },
          { type: "text", text: "完成 [记录](/work/app/summary%20file.md)" },
        ],
      },
    ].map((item) => sessionMessageSchema.parse(item));
    render(
      <SessionReader
        session={sample}
        preview={null}
        messages={messages}
        loading={false}
        readError={null}
        retry={vi.fn()}
      />,
    );
    expect(screen.getByText("检查进度")).toBeVisible();
    expect(screen.getByText("记录")).toBeVisible();
    expect(
      screen.queryByText(/注入的指令|内部命令|内部日志|内部思考/),
    ).toBeNull();
    expect(screen.queryByRole("link")).toBeNull();
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(
      screen.queryByRole("button", { name: /继续|恢复到|回复/ }),
    ).toBeNull();
    await user.click(screen.getByRole("button", { name: /本地文件/ }));
    expect(screen.getByText("/work/app/one.ts")).toBeVisible();
    expect(screen.getByText("/work/app/summary file.md")).toBeVisible();
    expect(screen.getByText(/迁移时不含文件内容/)).toBeVisible();
  });
});
