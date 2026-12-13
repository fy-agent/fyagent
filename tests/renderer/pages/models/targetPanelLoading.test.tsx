import { fireEvent, render, screen } from "@testing-library/react";
import { act } from "react";
import { MemoryRouter } from "react-router-dom";
import { expect, it, vi } from "vitest";

import { ModelsPage } from "@/pages/models/Page";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";

const provider = vi.hoisted(() => ({ loads: 0, render: vi.fn() }));

vi.mock("@/pages/models/ProviderPanel", () => {
  provider.loads += 1;
  return {
    ProviderPanel: ({ app }: { app: string }) => {
      provider.render(app);
      return <div>{app} panel</div>;
    },
  };
});

it("loads the provider group only on demand and ignores a late panel after switching back", async () => {
  render(
    <MemoryRouter initialEntries={["/models?target=qoderwork"]}>
      <TooltipProvider>
        <FeatureProvider ports={createBrowserFeaturePorts()}>
          <ModelsPage />
        </FeatureProvider>
      </TooltipProvider>
    </MemoryRouter>,
  );

  const qoder = { name: "QoderWork CN 模型设置" };
  expect(await screen.findByRole("region", qoder)).toBeVisible();
  expect(provider.loads).toBe(0);

  fireEvent.click(screen.getByTestId("model-target-codex"));
  fireEvent.click(screen.getByTestId("model-target-qoderwork"));
  await act(() => vi.dynamicImportSettled());

  expect(provider.loads).toBe(1);
  expect(provider.render).not.toHaveBeenCalled();
  expect(screen.getByRole("region", qoder)).toBeVisible();

  fireEvent.click(screen.getByTestId("model-target-claude"));
  expect(await screen.findByText("claude panel")).toBeVisible();
  expect(provider.loads).toBe(1);
});
