import { act, render, screen } from "@testing-library/react";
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
  const skills = screen.getByText("Skills content");
  expect(skills).toBeVisible();
  await act(() => router.navigate("/connections/software?target=codex"));
  expect(await screen.findByText("Agents")).toBeVisible();
  expect(skills).not.toBeVisible();
  const hiddenCount = renders.skills;
  await act(() => router.navigate("/connections/sources/auth"));
  expect(await screen.findByText("Auth")).toBeVisible();
  expect(renders.skills).toBe(hiddenCount);
  expect(screen.getByText("Skills content")).toBe(skills);
  expect(skills).not.toBeVisible();
});
