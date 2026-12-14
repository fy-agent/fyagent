import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { WorkbenchTeam } from "@/pages/memory/team";
import type {
  Team,
  TeamPreview,
  WorkbenchTeamPort,
} from "@/shared/features/workbench-team";

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const ORG_1 = "c3333333-3333-4333-8333-33333333333c";
const TOKEN_1 = "d4444444-4444-4444-8444-44444444444d";
const TOKEN_2 = "e5555555-5555-4555-8555-55555555555e";
const RULE_1 = "f6666666-6666-4666-8666-66666666666f";
const RULE_2 = "16666666-6666-4666-8666-666666666661";
const FP_1 = "a1b2c3d4".repeat(8);
const FP_2 = "f0e1d2c3".repeat(8);
const FUTURE_EXPIRY = 1_900_000_000_000;
const UPDATED_EXPIRY = 1_950_000_000_000;

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeEmptyTeam(scope = SCOPE_A): Team {
  return {
    scope,
    state: "none",
    organizationId: null,
    generation: 0,
    fingerprint: null,
    expiresAtMs: null,
    rules: [],
    bans: [],
    drift: "none",
  };
}

function makeActiveTeam(overrides: Partial<Team> = {}): Team {
  return {
    scope: SCOPE_A,
    state: "active",
    organizationId: ORG_1,
    generation: 2,
    fingerprint: FP_1,
    expiresAtMs: FUTURE_EXPIRY,
    rules: [
      {
        id: RULE_1,
        key: "禁止外发敏感源码",
        text: "不得将核心仓库片段粘贴到未授权渠道。",
        required: true,
      },
    ],
    bans: [
      { kind: "app", target: "codex", tool: null },
      { kind: "tool", target: "corp-mcp", tool: "prod_deploy" },
      { kind: "external", target: null, tool: null },
    ],
    drift: "none",
    ...overrides,
  };
}

function createMockPort(initial: Team) {
  const read = vi.fn<WorkbenchTeamPort["read"]>(async () => initial);
  const preview = vi.fn<WorkbenchTeamPort["preview"]>(async () => null);
  const accept = vi.fn<WorkbenchTeamPort["accept"]>(async () => initial);
  const revoke = vi.fn<WorkbenchTeamPort["revoke"]>(async () =>
    makeActiveTeam({
      scope: initial.scope,
      state: "revoked",
      generation: Math.max(1, initial.generation),
      rules: [],
      bans: [],
    }),
  );
  const port: WorkbenchTeamPort = { read, preview, accept, revoke };
  return { port, read, preview, accept, revoke };
}

describe("<WorkbenchTeam />", () => {
  let errorSpy: ReturnType<typeof vi.spyOn>;
  let warnSpy: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
  });

  afterEach(() => {
    errorSpy.mockRestore();
    warnSpy.mockRestore();
  });

  it("does not read while inactive, validates scope, and renders empty state", async () => {
    const { port, read } = createMockPort(makeEmptyTeam());

    const { rerender } = render(
      <WorkbenchTeam scope={SCOPE_A} active={false} port={port} />,
    );
    expect(read).not.toHaveBeenCalled();

    rerender(<WorkbenchTeam scope="bad-scope" active={true} port={port} />);
    expect(read).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent("项目标识无效");

    rerender(<WorkbenchTeam scope={SCOPE_A} active={true} port={port} />);
    await waitFor(() => expect(read).toHaveBeenCalledTimes(1));
    expect(read).toHaveBeenCalledWith(SCOPE_A);

    expect(screen.getByText("未接入团队")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "选择团队规范包" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "主动撤权" }),
    ).not.toBeInTheDocument();
  });

  it("renders active team metadata, read-only rules, translated bans, and drift/expiry notices without raw enums", async () => {
    const { port, read } = createMockPort(makeActiveTeam({ drift: "changed" }));
    render(<WorkbenchTeam scope={SCOPE_A} active={true} port={port} />);

    await waitFor(() => expect(screen.getByText(ORG_1)).toBeInTheDocument());
    expect(screen.getByText("已生效")).toBeInTheDocument();
    expect(screen.getByText("第 2 代")).toBeInTheDocument();
    expect(screen.getByText(FP_1)).toBeInTheDocument();
    expect(screen.getByText("禁止外发敏感源码")).toBeInTheDocument();
    expect(
      screen.getByText("不得将核心仓库片段粘贴到未授权渠道。"),
    ).toBeInTheDocument();
    expect(screen.getByText("必选")).toBeInTheDocument();
    expect(screen.getByText(/Codex/)).toBeInTheDocument();
    expect(screen.getByText(/corp-mcp \/ prod_deploy/)).toBeInTheDocument();
    expect(screen.getByText("禁用外部")).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent(/不一致|漂移/);

    // Avoid exposing raw internal enum tokens in visible copy
    const rootText = screen.getByTestId("workbench-team").textContent ?? "";
    expect(rootText).not.toMatch(
      /\b(active|changed|external|expired|revoked|pending)\b/,
    );

    // Refresh updates local state
    read.mockResolvedValueOnce(makeActiveTeam({ drift: "unknown" }));
    await userEvent.click(screen.getByRole("button", { name: "刷新状态" }));
    await waitFor(() =>
      expect(
        screen.getByText(/暂时无法核实本机团队规范与文件是否一致/),
      ).toBeInTheDocument(),
    );
  });

  it("retains org/generation/fingerprint/original expiry but hides old rules when expired, revoked, or pending", async () => {
    for (const state of ["expired", "revoked", "pending"] as const) {
      const { port } = createMockPort(
        makeActiveTeam({
          state,
          // Even if an upstream/test fixture leaves old rules on the payload, UI must NOT display them
          rules: [
            {
              id: RULE_1,
              key: "旧规范不应显示",
              text: "停权后绝不可继续展示这条旧规范正文。",
              required: true,
            },
          ],
          bans: [],
        }),
      );
      const { unmount } = render(
        <WorkbenchTeam scope={SCOPE_A} active={true} port={port} />,
      );

      await waitFor(() => expect(screen.getByText(ORG_1)).toBeInTheDocument());
      expect(screen.getByText("第 2 代")).toBeInTheDocument();
      expect(screen.getByText(FP_1)).toBeInTheDocument();
      expect(screen.getByText(/原过期时间|原有效期/)).toBeInTheDocument();
      if (state === "pending")
        expect(screen.getByRole("button", { name: "主动撤权" })).toBeEnabled();
      expect(screen.queryByText("旧规范不应显示")).not.toBeInTheDocument();
      expect(
        screen.queryByText("停权后绝不可继续展示这条旧规范正文。"),
      ).not.toBeInTheDocument();
      unmount();
    }
  });

  it("enforces firstTrust manual 64-hex fingerprint entry (no autofill, no copy-confirm, lowercase validation)", async () => {
    const user = userEvent.setup();
    const { port, preview, accept } = createMockPort(makeEmptyTeam());

    const firstPreview: TeamPreview = {
      scope: SCOPE_A,
      token: TOKEN_1,
      firstTrust: true,
      proposed: makeActiveTeam({ generation: 1 }),
    };
    preview.mockResolvedValueOnce(null);
    preview.mockResolvedValueOnce(firstPreview);
    accept.mockResolvedValueOnce(firstPreview.proposed);

    render(<WorkbenchTeam scope={SCOPE_A} active={true} port={port} />);
    await waitFor(() =>
      expect(screen.getByText("未接入团队")).toBeInTheDocument(),
    );

    // 1. User cancels native file picker -> stays quiet in empty state
    await user.click(screen.getByRole("button", { name: "选择团队规范包" }));
    await waitFor(() => expect(preview).toHaveBeenCalledTimes(1));
    expect(screen.getByText("未接入团队")).toBeInTheDocument();
    expect(accept).not.toHaveBeenCalled();

    // 2. User selects a package -> firstTrust preview shown, not applied yet
    await user.click(screen.getByRole("button", { name: "选择团队规范包" }));
    const previewRegion = await screen.findByRole("region", {
      name: "规范包变更预览",
    });
    expect(accept).not.toHaveBeenCalled();
    expect(previewRegion).toHaveTextContent(/其他渠道|独立渠道/);
    expect(previewRegion).toHaveTextContent("禁止外发敏感源码");
    expect(previewRegion).toHaveTextContent(/第 0 代/);
    expect(previewRegion).toHaveTextContent(/第 1 代/);

    // Must NOT auto-fill fingerprint, must NOT provide copy/fill button, must NOT leak raw untrusted fingerprint
    const fpInput = within(previewRegion).getByLabelText(/公钥指纹/);
    expect(fpInput).toHaveValue("");
    expect(
      within(previewRegion).queryByRole("button", { name: /复制|填入/ }),
    ).not.toBeInTheDocument();
    expect(previewRegion).not.toHaveTextContent(FP_1);

    // 3. Invalid or mismatched fingerprint blocks accept
    await user.type(fpInput, "1234");
    await user.click(
      within(previewRegion).getByRole("button", { name: /确认信任并应用/ }),
    );
    expect(accept).not.toHaveBeenCalled();
    expect(within(previewRegion).getByRole("alert")).toHaveTextContent(
      /64 位十六进制/,
    );

    await user.clear(fpInput);
    await user.type(fpInput, FP_2);
    await user.click(
      within(previewRegion).getByRole("button", { name: /确认信任并应用/ }),
    );
    expect(accept).not.toHaveBeenCalled();
    expect(within(previewRegion).getByRole("alert")).toHaveTextContent(
      /不一致/,
    );

    // 4. Uppercase matching 64-hex normalizes to lowercase and submits
    await user.clear(fpInput);
    await user.type(fpInput, FP_1.toUpperCase());
    await user.click(
      within(previewRegion).getByRole("button", { name: /确认信任并应用/ }),
    );

    await waitFor(() => expect(accept).toHaveBeenCalledTimes(1));
    expect(accept).toHaveBeenCalledWith(SCOPE_A, {
      token: TOKEN_1,
      fingerprint: FP_1,
    });
    await waitFor(() => expect(screen.getByText("已生效")).toBeInTheDocument());
  });

  it("shows already-bound fingerprint for subsequent trust updates and revocation packages while still requiring confirmation", async () => {
    const user = userEvent.setup();
    const initial = makeActiveTeam();
    const { port, preview, accept } = createMockPort(initial);

    const updatePreview: TeamPreview = {
      scope: SCOPE_A,
      token: TOKEN_1,
      firstTrust: false,
      proposed: makeActiveTeam({
        generation: 3,
        expiresAtMs: UPDATED_EXPIRY,
        rules: [
          ...initial.rules,
          {
            id: RULE_2,
            key: "保留审阅记录",
            text: "关键修改保留变更摘要。",
            required: false,
          },
        ],
      }),
    };
    preview.mockResolvedValueOnce(updatePreview);
    accept.mockResolvedValueOnce(updatePreview.proposed);

    render(<WorkbenchTeam scope={SCOPE_A} active={true} port={port} />);
    await waitFor(() =>
      expect(screen.getByText("第 2 代")).toBeInTheDocument(),
    );

    await user.click(screen.getByRole("button", { name: "选择新规范包" }));
    const previewRegion = await screen.findByRole("region", {
      name: "规范包变更预览",
    });

    // Shows bound fingerprint, diff (new rule), no manual entry input needed, still requires explicit confirm
    expect(previewRegion).toHaveTextContent(FP_1);
    expect(previewRegion).toHaveTextContent("保留审阅记录");
    expect(previewRegion).toHaveTextContent("新增");
    expect(accept).not.toHaveBeenCalled();

    await user.click(
      within(previewRegion).getByRole("button", { name: /确认更新规范/ }),
    );
    await waitFor(() => expect(accept).toHaveBeenCalledTimes(1));
    expect(accept).toHaveBeenCalledWith(SCOPE_A, {
      token: TOKEN_1,
      fingerprint: FP_1,
    });
    await waitFor(() =>
      expect(screen.getByText("第 3 代")).toBeInTheDocument(),
    );

    // Revocation package (proposed.state === "revoked")
    const revokePkgPreview: TeamPreview = {
      scope: SCOPE_A,
      token: TOKEN_2,
      firstTrust: false,
      proposed: makeActiveTeam({
        state: "revoked",
        generation: 4,
        rules: [],
        bans: [],
      }),
    };
    preview.mockResolvedValueOnce(revokePkgPreview);
    accept.mockResolvedValueOnce(revokePkgPreview.proposed);

    await user.click(screen.getByRole("button", { name: "选择新规范包" }));
    const revokePreviewRegion = await screen.findByRole("region", {
      name: "规范包变更预览",
    });
    expect(revokePreviewRegion).toHaveTextContent(/撤权包|停用/);
    expect(
      within(revokePreviewRegion)
        .getByRole("button", { name: "确认停用团队规范" })
        .closest("form"),
    ).toHaveTextContent(/本机.*所有项目.*无法再次启用/);
    await user.click(
      within(revokePreviewRegion).getByRole("button", {
        name: /确认停用团队规范/,
      }),
    );

    await waitFor(() => expect(accept).toHaveBeenCalledTimes(2));
    expect(accept).toHaveBeenLastCalledWith(SCOPE_A, {
      token: TOKEN_2,
      fingerprint: FP_1,
    });
    await waitFor(() =>
      expect(screen.getByText("已撤权停用")).toBeInTheDocument(),
    );
    expect(screen.queryByText("禁止外发敏感源码")).not.toBeInTheDocument();
  });

  it("requires explicit consent and discloses local scope and upstream admin revocation before user-initiated revoke", async () => {
    const user = userEvent.setup();
    const { port, revoke } = createMockPort(makeActiveTeam());

    render(<WorkbenchTeam scope={SCOPE_A} active={true} port={port} />);
    await waitFor(() => expect(screen.getByText("已生效")).toBeInTheDocument());

    const revokeTrigger = screen.getByRole("button", { name: "主动撤权" });
    await user.click(revokeTrigger);
    expect(revoke).not.toHaveBeenCalled();

    const confirmRegion = screen.getByRole("region", { name: "确认主动撤权" });
    expect(confirmRegion).toHaveTextContent(/仅覆盖 FyAgent 本机工作台/);
    expect(confirmRegion).toHaveTextContent(/所有项目/);
    expect(within(confirmRegion).getByRole("checkbox")).toHaveAccessibleName(
      /本机.*所有项目.*无法再次启用/,
    );
    expect(confirmRegion).toHaveTextContent(/停用.*团队规范.*连接权限/);
    expect(confirmRegion).toHaveTextContent(/不影响.*个人笔记.*指令/);
    expect(confirmRegion).toHaveTextContent(/管理员.*上游撤销长期密钥/);
    expect(confirmRegion).not.toHaveTextContent(/整台机器安全|远端已撤权/);

    const confirmBtn = within(confirmRegion).getByRole("button", {
      name: "确认主动撤权",
    });
    expect(confirmBtn).toBeDisabled();

    // Escape closes revoke confirmation and restores focus to trigger
    fireEvent.keyDown(confirmRegion, { key: "Escape" });
    expect(
      screen.queryByRole("region", { name: "确认主动撤权" }),
    ).not.toBeInTheDocument();
    expect(revokeTrigger).toHaveFocus();

    // Re-open, tick explicit consent, submit
    await user.click(revokeTrigger);
    const reopened = screen.getByRole("region", { name: "确认主动撤权" });
    const checkbox = within(reopened).getByRole("checkbox");
    await user.click(checkbox);
    const submitBtn = within(reopened).getByRole("button", {
      name: "确认主动撤权",
    });
    expect(submitBtn).toBeEnabled();
    await user.click(submitBtn);

    await waitFor(() => expect(revoke).toHaveBeenCalledTimes(1));
    expect(revoke).toHaveBeenCalledWith(SCOPE_A, {
      organizationId: ORG_1,
      generation: 2,
      explicitConsent: true,
    });
    await waitFor(() =>
      expect(screen.getByText("已撤权停用")).toBeInTheDocument(),
    );
    expect(screen.queryByText("禁止外发敏感源码")).not.toBeInTheDocument();
  });

  it("protects against window blur, duplicate requests, late responses, project switch, and raw errors", async () => {
    const user = userEvent.setup();
    const readA1 = createDeferred<Team>();
    const readB1 = createDeferred<Team>();
    const previewDeferred = createDeferred<TeamPreview | null>();
    const read = vi.fn<WorkbenchTeamPort["read"]>();
    const preview = vi.fn<WorkbenchTeamPort["preview"]>();
    const accept = vi.fn<WorkbenchTeamPort["accept"]>();
    const revoke = vi.fn<WorkbenchTeamPort["revoke"]>();
    const port: WorkbenchTeamPort = { read, preview, accept, revoke };

    // 1. Late response + scope switch isolation
    read.mockImplementationOnce(() => readA1.promise);
    read.mockImplementationOnce(() => readB1.promise);

    const { rerender } = render(
      <WorkbenchTeam scope={SCOPE_A} active={true} port={port} />,
    );
    await waitFor(() => expect(read).toHaveBeenCalledWith(SCOPE_A));

    rerender(<WorkbenchTeam scope={SCOPE_B} active={true} port={port} />);
    await waitFor(() => expect(read).toHaveBeenCalledWith(SCOPE_B));

    // Late SCOPE_A response arrives after switching to SCOPE_B -> ignored
    await act(async () => {
      readA1.resolve(makeActiveTeam({ scope: SCOPE_A }));
      await Promise.resolve();
    });
    expect(screen.queryByText(ORG_1)).not.toBeInTheDocument();

    // SCOPE_B resolves cleanly
    await act(async () => {
      readB1.resolve(makeEmptyTeam(SCOPE_B));
      await Promise.resolve();
    });
    await waitFor(() =>
      expect(screen.getByText("未接入团队")).toBeInTheDocument(),
    );

    // 2. Duplicate request guard + window blur during native file picker does NOT kill preview
    preview.mockImplementationOnce(() => previewDeferred.promise);
    const pickBtn = screen.getByRole("button", { name: "选择团队规范包" });
    fireEvent.click(pickBtn);
    fireEvent.click(pickBtn);
    expect(preview).toHaveBeenCalledTimes(1);

    // Native OS file picker blurs the window while preview is in flight -> must NOT discard result
    await act(async () => {
      window.dispatchEvent(new Event("blur"));
      previewDeferred.resolve({
        scope: SCOPE_B,
        token: TOKEN_1,
        firstTrust: true,
        proposed: makeActiveTeam({ scope: SCOPE_B, generation: 1 }),
      });
      await Promise.resolve();
    });
    expect(
      await screen.findByRole("region", { name: "规范包变更预览" }),
    ).toBeInTheDocument();

    // 3. Window blur AFTER preview is open revokes pending preview token
    await act(async () => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(
      screen.queryByRole("region", { name: "规范包变更预览" }),
    ).not.toBeInTheDocument();
    expect(accept).not.toHaveBeenCalled();

    // 4. Raw native error never shown, uncertain write locks mutations until refresh
    preview.mockResolvedValueOnce({
      scope: SCOPE_B,
      token: TOKEN_2,
      firstTrust: false,
      proposed: makeActiveTeam({ scope: SCOPE_B, generation: 1 }),
    });
    accept.mockRejectedValueOnce(new Error("raw-internal-secret-stack"));
    await user.click(screen.getByRole("button", { name: "选择团队规范包" }));
    const region = await screen.findByRole("region", {
      name: "规范包变更预览",
    });
    await user.click(
      within(region).getByRole("button", { name: /确认更新规范|确认应用/ }),
    );
    await waitFor(() => expect(accept).toHaveBeenCalledTimes(1));

    const alert = await screen.findByRole("alert");
    expect(alert).not.toHaveTextContent("raw-internal-secret-stack");
    expect(alert).toHaveTextContent(/刷新/);
    expect(
      screen.getByRole("button", { name: "选择团队规范包" }),
    ).toBeDisabled();

    // Refresh clears the write lock
    read.mockResolvedValueOnce(makeEmptyTeam(SCOPE_B));
    await user.click(screen.getByRole("button", { name: "刷新状态" }));
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "选择团队规范包" }),
      ).toBeEnabled(),
    );
  });

  it("supports keyboard Enter submit, Escape cancel with focus return, and blocks mismatched subsequent fingerprint", async () => {
    const user = userEvent.setup();
    const { port, preview, accept } = createMockPort(makeEmptyTeam());

    // 1. Escape cancels preview and restores focus to file-picker button
    const firstPreview: TeamPreview = {
      scope: SCOPE_A,
      token: TOKEN_1,
      firstTrust: true,
      proposed: makeActiveTeam({
        generation: 1,
        bans: [
          { kind: "all", target: null, tool: null },
          { kind: "source", target: "corp-mcp", tool: null },
        ],
      }),
    };
    preview.mockResolvedValueOnce(firstPreview);
    render(<WorkbenchTeam scope={SCOPE_A} active={true} port={port} />);
    await waitFor(() =>
      expect(screen.getByText("未接入团队")).toBeInTheDocument(),
    );

    const pickBtn = screen.getByRole("button", { name: "选择团队规范包" });
    await user.click(pickBtn);
    const previewRegion = await screen.findByRole("region", {
      name: "规范包变更预览",
    });
    expect(previewRegion).toHaveTextContent("全局禁用");
    expect(previewRegion).toHaveTextContent("禁用来源");

    fireEvent.keyDown(previewRegion, { key: "Escape" });
    expect(
      screen.queryByRole("region", { name: "规范包变更预览" }),
    ).not.toBeInTheDocument();
    expect(pickBtn).toHaveFocus();

    // 2. Keyboard Enter inside fingerprint input submits lowercased hex64
    preview.mockResolvedValueOnce(firstPreview);
    accept.mockResolvedValueOnce(firstPreview.proposed);
    await user.click(pickBtn);
    const reopened = await screen.findByRole("region", {
      name: "规范包变更预览",
    });
    const fpInput = within(reopened).getByLabelText(/公钥指纹/);
    await user.type(fpInput, `${FP_1.toUpperCase()}{Enter}`);
    await waitFor(() => expect(accept).toHaveBeenCalledTimes(1));
    expect(accept).toHaveBeenCalledWith(SCOPE_A, {
      token: TOKEN_1,
      fingerprint: FP_1,
    });

    // 3. Subsequent trust with a DIFFERENT fingerprint than currently bound team is blocked
    preview.mockResolvedValueOnce({
      scope: SCOPE_A,
      token: TOKEN_2,
      firstTrust: false,
      proposed: makeActiveTeam({ generation: 2, fingerprint: FP_2 }),
    });
    await user.click(screen.getByRole("button", { name: "选择新规范包" }));
    const mismatchRegion = await screen.findByRole("region", {
      name: "规范包变更预览",
    });
    expect(within(mismatchRegion).getByRole("alert")).toHaveTextContent(
      /不一致/,
    );
    expect(
      within(mismatchRegion).getByRole("button", { name: "确认更新规范" }),
    ).toBeDisabled();
  });

  it("clears armed revoke confirmation when deactivated or hidden and reports pending revoke cleanup", async () => {
    const user = userEvent.setup();
    const { port, revoke } = createMockPort(makeActiveTeam());

    const { rerender } = render(
      <WorkbenchTeam scope={SCOPE_A} active={true} port={port} />,
    );
    await waitFor(() => expect(screen.getByText("已生效")).toBeInTheDocument());

    await user.click(screen.getByRole("button", { name: "主动撤权" }));
    expect(
      screen.getByRole("region", { name: "确认主动撤权" }),
    ).toBeInTheDocument();

    // Deactivating hides and clears armed revoke confirmation
    rerender(<WorkbenchTeam scope={SCOPE_A} active={false} port={port} />);
    expect(screen.queryByTestId("workbench-team")).not.toBeInTheDocument();

    rerender(<WorkbenchTeam scope={SCOPE_A} active={true} port={port} />);
    await waitFor(() => expect(screen.getByText("已生效")).toBeInTheDocument());
    expect(
      screen.queryByRole("region", { name: "确认主动撤权" }),
    ).not.toBeInTheDocument();

    // Revoke returning state: "pending" prompts refresh without showing old rules
    revoke.mockResolvedValueOnce(
      makeActiveTeam({
        state: "pending",
        rules: [],
        bans: [],
        drift: "unknown",
      }),
    );
    await user.click(screen.getByRole("button", { name: "主动撤权" }));
    const region = screen.getByRole("region", { name: "确认主动撤权" });
    await user.click(within(region).getByRole("checkbox"));
    await user.click(
      within(region).getByRole("button", { name: "确认主动撤权" }),
    );
    await waitFor(() =>
      expect(screen.getByText("清理未核对")).toBeInTheDocument(),
    );
    expect(screen.queryByText("禁止外发敏感源码")).not.toBeInTheDocument();
  });
});

it("expires a displayed publication without requiring a refresh", async () => {
  vi.useFakeTimers();
  try {
    const { port } = createMockPort(
      makeActiveTeam({ expiresAtMs: Date.now() + 1_000 }),
    );
    render(<WorkbenchTeam scope={SCOPE_A} active port={port} />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(screen.getByText("已生效")).toBeInTheDocument();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_001);
    });
    expect(screen.queryByText("已生效")).not.toBeInTheDocument();
    expect(screen.getByText(/已超过有效期/)).toBeInTheDocument();
  } finally {
    vi.useRealTimers();
  }
});

it("hides the old policy while a lost revocation reply is being reconciled", async () => {
  const user = userEvent.setup();
  const { port, revoke } = createMockPort(makeActiveTeam());
  revoke.mockRejectedValueOnce(new Error("pending_verification"));
  render(<WorkbenchTeam scope={SCOPE_A} active port={port} />);
  await user.click(await screen.findByRole("button", { name: "主动撤权" }));
  const region = screen.getByRole("region", { name: "确认主动撤权" });
  await user.click(within(region).getByRole("checkbox"));
  await user.click(
    within(region).getByRole("button", { name: "确认主动撤权" }),
  );
  await waitFor(() =>
    expect(screen.queryByText("已生效")).not.toBeInTheDocument(),
  );
  expect(screen.queryByText("禁止外发敏感源码")).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "刷新状态" })).toBeEnabled();
  expect(revoke).toHaveBeenCalledOnce();
});

it.each(["storage", "scope"] as const)(
  "hides stale policy and cancels armed revocation after a failed refresh (%s)",
  async (reason) => {
    const user = userEvent.setup();
    const { port, read, revoke } = createMockPort(makeActiveTeam());
    render(<WorkbenchTeam scope={SCOPE_A} active port={port} />);
    await user.click(await screen.findByRole("button", { name: "主动撤权" }));
    await user.click(screen.getByRole("checkbox"));
    expect(screen.getByRole("button", { name: "确认主动撤权" })).toBeEnabled();

    if (reason === "scope") {
      read.mockResolvedValueOnce(makeActiveTeam({ scope: SCOPE_B }));
    } else {
      read.mockRejectedValueOnce(new Error("storage"));
    }
    await user.click(screen.getByRole("button", { name: "刷新状态" }));
    expect(screen.queryByText("已生效")).not.toBeInTheDocument();
    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
    expect(screen.queryByText("禁止外发敏感源码")).not.toBeInTheDocument();
    expect(screen.getByText("结果待核对")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "选择团队规范包" }),
    ).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "刷新状态" }));
    expect(await screen.findByText("已生效")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "主动撤权" }));
    expect(screen.getByRole("checkbox")).not.toBeChecked();
    expect(read).toHaveBeenCalledTimes(3);
    expect(revoke).not.toHaveBeenCalled();
  },
);

it("discards an open preview on refresh and ignores a late reply after timeout", async () => {
  const { port, read, preview, accept } = createMockPort(makeActiveTeam());
  preview.mockResolvedValueOnce({
    scope: SCOPE_A,
    token: TOKEN_1,
    firstTrust: false,
    proposed: makeActiveTeam({ generation: 3 }),
  });
  render(<WorkbenchTeam scope={SCOPE_A} active port={port} />);
  await userEvent.click(
    await screen.findByRole("button", { name: "选择新规范包" }),
  );
  expect(await screen.findByText("确认更新规范")).toBeEnabled();

  const late = createDeferred<Team>();
  read.mockReturnValueOnce(late.promise);
  vi.useFakeTimers();
  try {
    fireEvent.click(screen.getByRole("button", { name: "刷新状态" }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_001);
    });
    expect(screen.queryByText("确认更新规范")).not.toBeInTheDocument();
    expect(screen.queryByText("已生效")).not.toBeInTheDocument();
    expect(screen.getByText(/读取本机团队状态超时/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "刷新状态" })).toBeEnabled();
    expect(
      screen.getByRole("button", { name: "选择团队规范包" }),
    ).toBeDisabled();
    await act(async () => late.resolve(makeActiveTeam()));
    expect(screen.getByText("结果待核对")).toBeInTheDocument();
    expect(read).toHaveBeenCalledTimes(2);
    expect(accept).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
