import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { FeatureProvider } from "@/shared/features/provider";
import type { FeatureSettings } from "@/shared/features/settings";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { SystemSafetyDialog } from "@/widgets/app-shell/SystemSafetyDialog";

const label = "Codex 经验建议与自动带入";

function openSettings(initial: FeatureSettings, native = true) {
  vi.stubGlobal("isTauri", native);
  const ports = createBrowserFeaturePorts();
  let stored = initial;
  const get = vi.fn(async () => stored);
  const save = vi.fn(async (next: FeatureSettings) => {
    stored = next;
    return true;
  });
  render(
    <FeatureProvider
      ports={{ ...ports, settings: { ...ports.settings, get, save } }}
    >
      <SystemSafetyDialog
        open
        onOpenChange={vi.fn()}
        originRef={{ current: null }}
        onOpenChildDialog={vi.fn()}
      />
    </FeatureProvider>,
  );
  return { get, save, user: userEvent.setup() };
}

afterEach(() => vi.unstubAllGlobals());

it.each([
  [{}, true],
  [{ codexExperienceEnabled: false }, false],
] as const)(
  "reads the effective Codex preference and keeps fresh unrelated settings (%j)",
  async (initial, checked) => {
    const { get, save, user } = openSettings(initial);
    const toggle = await screen.findByRole("switch", { name: label, checked });
    expect(save).not.toHaveBeenCalled();
    get.mockResolvedValueOnce({ ...initial, skillSyncMethod: "copy" });
    await user.click(toggle);
    await waitFor(() =>
      expect(toggle).toHaveAttribute("aria-checked", String(!checked)),
    );
    expect(save).toHaveBeenCalledTimes(1);
    expect(save).toHaveBeenCalledWith({
      skillSyncMethod: "copy",
      codexExperienceEnabled: !checked,
    });
    expect(get).toHaveBeenCalledTimes(3);
  },
);

it.each([true, false])(
  "withholds the switch on an unconfirmed write (save result %s)",
  async (result) => {
    const { save, user } = openSettings({ codexExperienceEnabled: true });
    save.mockResolvedValueOnce(result);
    await user.click(await screen.findByRole("switch", { name: label }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "无法确认开关状态",
    );
    expect(screen.queryByRole("switch")).toBeNull();
    await user.click(screen.getByRole("button", { name: "重新读取" }));
    expect(
      await screen.findByRole("switch", { name: label, checked: true }),
    ).toBeEnabled();
    expect(save).toHaveBeenCalledTimes(1);
  },
);

it("does not offer a native-only preference in browser preview", () => {
  const { get } = openSettings({}, false);
  expect(screen.queryByText(label)).toBeNull();
  expect(get).not.toHaveBeenCalled();
});
