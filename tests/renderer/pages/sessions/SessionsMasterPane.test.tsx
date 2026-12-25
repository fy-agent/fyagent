import { MemoryRouter } from "react-router-dom";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { SessionsMasterPane } from "@/pages/sessions/components/SessionsMasterPane";
import type { SessionMeta } from "@/shared/features/session-migration";

const sampleSession: SessionMeta = {
  providerId: "codex",
  sessionId: "sess-498-1",
  sourcePath: "/tmp/codex/sess-498-1.jsonl",
  title: "键盘勾选回归测试会话",
  summary: "验证 Space 切换导出勾选且不误触发选中会话",
  projectDir: "/workspace/demo",
  lastActiveAt: 1765533600000,
};

describe("SessionsMasterPane keyboard export selection (#498)", () => {
  it("toggles native 4px Checkbox via Space without triggering parent listitem selection", async () => {
    const user = userEvent.setup();
    const onSelectSessionKey = vi.fn();
    const onExport = vi.fn();

    render(
      <MemoryRouter>
        <SessionsMasterPane
          viewMode="sessions"
          onChangeViewMode={vi.fn()}
          sessions={[sampleSession]}
          filteredSessions={[sampleSession]}
          loadingSessions={false}
          sessionsError={false}
          sessionsLoadError={null}
          onRefetchSessions={vi.fn()}
          providerFilter="all"
          onChangeProviderFilter={vi.fn()}
          searchQuery=""
          onChangeSearchQuery={vi.fn()}
          activeStableKey={null}
          onSelectSessionKey={onSelectSessionKey}
          onExport={onExport}
          onImport={vi.fn()}
          attempts={[]}
          attemptsError={false}
          attemptsLoadError={null}
          onRefetchAttempts={vi.fn()}
          activeAttemptId={undefined}
          onSelectAttemptId={vi.fn()}
        />
      </MemoryRouter>,
    );

    await user.click(screen.getByRole("button", { name: "会话迁移" }));
    await user.click(await screen.findByRole("button", { name: /导出会话/ }));
    await user.click(await screen.findByRole("button", { name: /demo/ }));
    const checkbox = await screen.findByRole("checkbox", { name: /选择会话/ });
    checkbox.focus();
    await user.keyboard(" ");
    expect(checkbox).toBeChecked();
    expect(onSelectSessionKey).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "预览导出（1）" }));
    expect(onExport).toHaveBeenCalledWith(
      [sampleSession],
      expect.any(HTMLElement),
    );
    expect(onSelectSessionKey).not.toHaveBeenCalled();
  });
});
