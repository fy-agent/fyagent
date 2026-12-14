import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  VaultRecovery,
  type VaultRecoveryProps,
} from "../../../src/shared/features/controls/VaultRecovery";

type VaultState = VaultRecoveryProps["vault"]["state"];

const vault = (state: VaultState, revision = 1, retryAfterSeconds = 0) => ({
  state,
  revision,
  retryAfterSeconds,
});

const makeProps = (
  overrides: Partial<VaultRecoveryProps> = {},
): VaultRecoveryProps => ({
  native: "unavailable",
  hasExisting: false,
  requiresDisk: false,
  vault: vault("absent", 1),
  onCancel: vi.fn(),
  onAction: vi.fn(() => Promise.resolve()),
  ...overrides,
});

const btn = (name: string | RegExp) => screen.getByRole("button", { name });
const isDisabled = (el: HTMLElement) =>
  el.hasAttribute("disabled") || el.getAttribute("aria-disabled") === "true";
const waitIdle = () =>
  waitFor(() => expect(isDisabled(btn("重试系统钥匙串"))).toBe(false));
const fill = (label: string, value: string) => {
  const input = screen.getByLabelText(label) as HTMLInputElement;
  fireEvent.change(input, { target: { value } });
  return input;
};

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("VaultRecovery", () => {
  it("blocks fallback unless native is unavailable without existing binding", async () => {
    const cases = [
      ["locked", false],
      ["denied", false],
      ["missing", false],
      ["unavailable", true],
    ] as const;
    for (const [native, hasExisting] of cases) {
      const props = makeProps({
        native,
        hasExisting,
        vault: vault("locked", 2),
      });
      render(<VaultRecovery {...props} />);
      expect(screen.queryByRole("button", { name: /本地加密仓/ })).toBeNull();
      expect(screen.queryByRole("button", { name: /仅本次运行/ })).toBeNull();
      const retry = btn("重试系统钥匙串");
      retry.focus();
      expect(document.activeElement).toBe(retry);
      fireEvent.click(retry);
      await waitIdle();
      expect(props.onAction).toHaveBeenCalledWith({ kind: "retryNative" });
      fireEvent.click(btn(/取消/));
      expect(props.onCancel).toHaveBeenCalledTimes(1);
      cleanup();
    }
  });

  it("handles session-only and explains block when requiresDisk is true", async () => {
    const allowed = makeProps({ requiresDisk: false });
    const { rerender } = render(<VaultRecovery {...allowed} />);
    fireEvent.click(btn(/仅本次运行/));
    await waitIdle();
    expect(allowed.onAction).toHaveBeenCalledWith({ kind: "sessionOnly" });

    const blocked = makeProps({ requiresDisk: true });
    rerender(<VaultRecovery {...blocked} />);
    const sessionBtn = btn(/仅本次运行/);
    expect(isDisabled(sessionBtn)).toBe(true);
    expect(screen.getByText(/写入磁盘/)).toBeTruthy();
    fireEvent.click(sessionBtn);
    expect(blocked.onAction).not.toHaveBeenCalled();
  });

  it("enforces create passphrase rules, risk consent, and avoids fake success", async () => {
    const props = makeProps({ vault: vault("absent", 3) });
    render(<VaultRecovery {...props} />);
    fireEvent.click(btn("创建本地加密仓"));

    const riskBox = screen.getByRole("checkbox", { name: /无法找回/ });
    const submit = btn("确认创建本地加密仓");
    fireEvent.click(riskBox);
    const secret = fill("主口令", "short-11chr");
    const confirm = fill("确认主口令", "short-11chr");
    expect(isDisabled(submit)).toBe(true);

    fill("主口令", "correct-horse-battery");
    fill("确认主口令", "different-passphrase");
    expect(isDisabled(submit)).toBe(true);

    fireEvent.click(riskBox);
    fill("确认主口令", "correct-horse-battery");
    expect(isDisabled(submit)).toBe(true);

    fireEvent.click(riskBox);
    expect(isDisabled(submit)).toBe(false);
    fireEvent.click(submit);
    await waitIdle();
    expect(props.onAction).toHaveBeenCalledWith({
      kind: "create",
      revision: 3,
      passphrase: "correct-horse-battery",
      riskAcknowledged: true,
    });
    expect(secret.value).toBe("");
    expect(confirm.value).toBe("");
    expect(screen.queryByText(/创建成功|保存成功|解锁成功/)).toBeNull();
  });

  it("uses unlocked vault and never auto-submits on re-render", async () => {
    const props = makeProps({ vault: vault("unlocked", 7) });
    const { rerender } = render(<VaultRecovery {...props} />);
    rerender(<VaultRecovery {...props} vault={vault("unlocked", 8)} />);
    expect(props.onAction).not.toHaveBeenCalled();

    fireEvent.click(btn("使用本地加密仓"));
    await waitIdle();
    expect(props.onAction).toHaveBeenCalledWith({
      kind: "localVault",
      revision: 8,
    });
  });

  it("disables unlock in cooldown and locks duplicate submissions", async () => {
    let finish: (() => void) | undefined;
    const onAction = vi.fn(
      () =>
        new Promise<void>((r) => {
          finish = r;
        }),
    );
    const props = makeProps({ vault: vault("cooldown", 4, 45), onAction });
    const { rerender } = render(<VaultRecovery {...props} />);
    expect(screen.getByText(/45\s*秒/)).toBeTruthy();
    expect(isDisabled(screen.getByLabelText("主口令"))).toBe(true);
    expect(isDisabled(btn("解锁本地加密仓"))).toBe(true);
    expect(isDisabled(btn("重试系统钥匙串"))).toBe(false);

    const locked: VaultRecoveryProps = { ...props, vault: vault("locked", 5) };
    rerender(<VaultRecovery {...locked} />);
    const unlockBtn = btn("解锁本地加密仓");
    expect(isDisabled(unlockBtn)).toBe(true);
    fill("主口令", "my-vault-passphrase-12");
    rerender(<VaultRecovery {...locked} onCancel={vi.fn()} />);
    expect(onAction).not.toHaveBeenCalled();

    fireEvent.click(unlockBtn);
    fireEvent.click(unlockBtn);
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(onAction).toHaveBeenCalledWith({
      kind: "unlock",
      revision: 5,
      passphrase: "my-vault-passphrase-12",
    });
    finish?.();
    await waitIdle();
  });

  it("hides raw errors, clears passphrase, keeps draft, and leaks no secrets", async () => {
    const spies = (["log", "warn", "error"] as const).map((m) =>
      vi.spyOn(console, m).mockImplementation(() => {}),
    );
    window.localStorage.clear();
    window.sessionStorage.clear();
    const secret = "super-secret-passphrase-42";
    const props = makeProps({
      vault: vault("locked", 6),
      onAction: vi.fn(() => Promise.reject(new Error("RAW_ERR_TOKEN_XYZ_999"))),
    });
    render(<VaultRecovery {...props} />);
    const input = fill("主口令", secret);
    fireEvent.click(btn("解锁本地加密仓"));

    expect(await screen.findByText(/未完成.*保留当前草稿/)).toBeTruthy();
    await waitIdle();
    expect(document.body.textContent).not.toContain("RAW_ERR_TOKEN_XYZ_999");
    expect(document.body.textContent).not.toContain(secret);
    expect(input.value).toBe("");
    expect(props.onCancel).not.toHaveBeenCalled();
    expect(window.location.href).not.toContain(secret);
    expect(window.localStorage.length + window.sessionStorage.length).toBe(0);
    spies.forEach((spy) => expect(spy).not.toHaveBeenCalled());
  });
});
