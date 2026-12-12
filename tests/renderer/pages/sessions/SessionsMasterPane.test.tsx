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
    const onToggleSelectSession = vi.fn();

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
          selectedKeys={new Set()}
          onToggleSelectSession={onToggleSelectSession}
          onSelectAllFiltered={vi.fn()}
          onClearSelection={vi.fn()}
          attempts={[]}
          attemptsError={false}
          attemptsLoadError={null}
          onRefetchAttempts={vi.fn()}
          activeAttemptId={undefined}
          onSelectAttemptId={vi.fn()}
        />
      </MemoryRouter>,
    );

    const checkbox = screen.getByRole("checkbox", {
      name: "勾选以导出",
    }) as HTMLInputElement;
    expect(checkbox.tagName).toBe("INPUT");
    expect(checkbox.type).toBe("checkbox");
    expect(checkbox).toHaveClass("fy-control-checkbox");

    checkbox.focus();
    await user.keyboard(" ");
    expect(onToggleSelectSession).toHaveBeenCalledTimes(1);
    expect(onSelectSessionKey).not.toHaveBeenCalled();

    await user.keyboard("{Enter}");
    expect(onSelectSessionKey).not.toHaveBeenCalled();

    const listItem = screen.getByRole("listitem");
    listItem.focus();
    await user.keyboard("{Enter}");
    expect(onSelectSessionKey).toHaveBeenCalledTimes(1);
  });
});
