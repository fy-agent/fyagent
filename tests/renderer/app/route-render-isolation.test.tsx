import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { expect, it, vi } from "vitest";
import { PersistentPrimaryOutlet } from "@/app/PersistentPrimaryOutlet";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

const { renders } = vi.hoisted(() => ({ renders: { skills: 0 } }));
vi.mock("@/shared/platform/useFrontendReady", () => ({
  useFrontendReady: () => undefined,
}));
vi.mock("@/app/primaryPages", () => ({
  primaryPages: {
    agents: () => <div>Agents</div>,
    auth: () => <div>Auth</div>,
    skills: () => {
      renders.skills += 1;
      return <div>Skills content</div>;
    },
  },
}));

it("does not rerender an already hidden page just because another route changes", async () => {
  const user = userEvent.setup();
  const router = createMemoryRouter(
    [{ path: "*", element: <PersistentPrimaryOutlet /> }],
    {
      initialEntries: ["/connections/capabilities/skills"],
    },
  );
  render(
    <FeatureProvider ports={createBrowserFeaturePorts()}>
      <RouterProvider router={router} />
    </FeatureProvider>,
  );
  const nav = within(
    screen.getByRole("navigation", { name: "连接与能力分区" }),
  );
  const skills = screen.getByText("Skills content");
  expect(skills).toBeVisible();
  await user.click(nav.getByRole("link", { name: "软件列表" }));
  expect(await screen.findByText("Agents")).toBeVisible();
  expect(skills).not.toBeVisible();
  const hiddenCount = renders.skills;
  await user.click(nav.getByRole("link", { name: "来源与账号" }));
  expect(await screen.findByText("Auth")).toBeVisible();
  expect(renders.skills).toBe(hiddenCount);
  expect(screen.getByText("Skills content")).toBe(skills);
  expect(skills).not.toBeVisible();
});
