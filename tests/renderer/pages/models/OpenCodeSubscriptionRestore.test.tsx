import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode, useState, type ReactNode } from "react";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { OpenCodeModelsPanel } from "@/pages/models/OpenCodeModelsPanel";
import { OpenCodeSubscriptionRestore } from "@/pages/models/OpenCodeSubscriptionRestore";
import type { OpenCodeProviderSnapshot } from "@/shared/features/models";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import { managedAuthOverviewFixture } from "../../fixtures/managedAuth";

const managedProvider = {
  editable: true,
  id: "fyagent-openai-opencode-fixture",
  name: "ChatGPT subscription",
  modelIds: ["subscription-only-model"],
};
const apiProvider = {
  editable: true,
  id: "ordinary-api",
  name: "Ordinary API",
  modelIds: ["ordinary-api-model"],
};
const writeTargets = [
  {
    path: "~/.config/opencode/opencode.json",
    backupPath: "~/.config/opencode/opencode.json.backup",
    exists: true,
  },
];

function snapshot(providers: OpenCodeProviderSnapshot[] = []) {
  return {
    providers,
    selectedModel: null,
    revision: "restored-revision",
    ...writeTargets[0],
  };
}

function deferred<T>() {
  let resolve: (value: T) => void = () => {
    throw new Error("Deferred value is not initialized");
  };
  let reject: (reason: unknown) => void = () => {
    throw new Error("Deferred value is not initialized");
  };
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function configuredPorts() {
  const ports = createBrowserFeaturePorts();
  ports.opencodeModels.restoreManagedProxy = vi.fn(async () => undefined);
  ports.opencodeModels.getSnapshot = vi.fn(async () => snapshot([apiProvider]));
  ports.opencodeModels.saveModels = vi.fn();
  ports.managedAuth.getOverview = vi.fn(async () =>
    managedAuthOverviewFixture(),
  );
  return ports;
}

function renderWithPorts(
  children: ReactNode,
  ports: FeaturePorts,
  queries = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  }),
) {
  const view = render(
    <StrictMode>
      <MemoryRouter>
        <TooltipProvider>
          <FeatureProvider ports={ports}>
            <QueryClientProvider client={queries}>
              {children}
            </QueryClientProvider>
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>
    </StrictMode>,
  );
  return { ...view, queries };
}

function renderRestore(ports: FeaturePorts, allowWrite = true) {
  const onBegin = vi.fn(() => allowWrite);
  const onEnd = vi.fn();
  const onUnconfirmed = vi.fn();
  const onRestored = vi.fn();
  function Harness() {
    const [blocked, setBlocked] = useState(false);
    return (
      <OpenCodeSubscriptionRestore
        disabled={blocked}
        writeTargets={writeTargets}
        onBeginWrite={onBegin}
        onEndWrite={onEnd}
        onRestored={onRestored}
        onUnconfirmed={() => {
          onUnconfirmed();
          setBlocked(true);
        }}
      />
    );
  }
  return {
    ...renderWithPorts(<Harness />, ports),
    onBegin,
    onEnd,
    onUnconfirmed,
    onRestored,
  };
}

async function confirmRestore(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole("button", { name: "恢复之前的模型配置" }));
  await user.click(
    within(await screen.findByRole("dialog")).getByRole("button", {
      name: "确认恢复",
    }),
  );
}

describe("OpenCode subscription restoration", () => {
  it("discloses the target and makes no restore or read call before confirmation", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const { onBegin } = renderRestore(ports);
    await user.click(
      screen.getByRole("button", { name: "恢复之前的模型配置" }),
    );
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText(writeTargets[0].path)).toBeVisible();
    expect(within(dialog).getByText(writeTargets[0].backupPath)).toBeVisible();
    expect(
      within(dialog).getByText(/恢复完成后，请重新打开 OpenCode/),
    ).toBeVisible();
    expect(dialog).toHaveTextContent(
      "退出仅解除本机转发与配置，不等于在服务商侧撤销账号授权",
    );
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(ports.opencodeModels.restoreManagedProxy).not.toHaveBeenCalled();
    expect(ports.opencodeModels.getSnapshot).not.toHaveBeenCalled();
    expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
    expect(onBegin).not.toHaveBeenCalled();
  });

  it("restores through the dedicated port and waits for fresh reads from both owners", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const native = deferred<void>();
    const overview = deferred<ReturnType<typeof managedAuthOverviewFixture>>();
    ports.opencodeModels.restoreManagedProxy = vi.fn(() => native.promise);
    ports.managedAuth.getOverview = vi.fn(() => overview.promise);
    const { queries, onBegin, onEnd, onUnconfirmed, onRestored } =
      renderRestore(ports);
    queries.setQueryData(
      featureKeys.openCodeModelSnapshot,
      snapshot([managedProvider]),
    );
    queries.setQueryData(
      featureKeys.managedAuthOverview,
      managedAuthOverviewFixture(),
    );
    await confirmRestore(user);
    expect(
      ports.opencodeModels.restoreManagedProxy,
    ).toHaveBeenCalledExactlyOnceWith();
    expect(onBegin).toHaveBeenCalledOnce();
    expect(ports.opencodeModels.getSnapshot).not.toHaveBeenCalled();
    expect(onEnd).not.toHaveBeenCalled();
    await act(async () => native.resolve());
    await waitFor(() =>
      expect(ports.managedAuth.getOverview).toHaveBeenCalledOnce(),
    );
    expect(ports.opencodeModels.getSnapshot).toHaveBeenCalledOnce();
    expect(onEnd).not.toHaveBeenCalled();
    expect(onRestored).not.toHaveBeenCalled();
    await act(async () => overview.resolve(managedAuthOverviewFixture()));
    await waitFor(() => expect(onEnd).toHaveBeenCalledOnce());
    expect(queries.getQueryData(featureKeys.openCodeModelSnapshot)).toEqual(
      snapshot([apiProvider]),
    );
    expect(onUnconfirmed).not.toHaveBeenCalled();
    expect(onRestored).toHaveBeenCalledOnce();
    expect(ports.opencodeModels.saveModels).not.toHaveBeenCalled();
  });

  it.each(["openai", "xai"])(
    "blocks writes when the %s managed projection remains after restore",
    async (source) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      ports.opencodeModels.getSnapshot = vi.fn(async () =>
        snapshot([
          { ...managedProvider, id: `fyagent-${source}-opencode-fixture` },
        ]),
      );
      const { onEnd, onUnconfirmed } = renderRestore(ports);
      await confirmRestore(user);
      await waitFor(() => expect(onUnconfirmed).toHaveBeenCalledOnce());
      expect(onEnd).toHaveBeenCalledOnce();
      expect(
        screen.getByRole("button", { name: "恢复之前的模型配置" }),
      ).toBeDisabled();
    },
  );

  it.each(["configuration", "overview"])(
    "blocks writes if the %s readback fails",
    async (owner) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      if (owner === "configuration") {
        ports.opencodeModels.getSnapshot = vi
          .fn()
          .mockRejectedValue(new Error("fixture read failed"));
      } else {
        ports.managedAuth.getOverview = vi
          .fn()
          .mockRejectedValue(new Error("fixture read failed"));
      }
      const { onEnd, onUnconfirmed } = renderRestore(ports);
      await confirmRestore(user);
      await waitFor(() => expect(onUnconfirmed).toHaveBeenCalledOnce());
      expect(ports.opencodeModels.restoreManagedProxy).toHaveBeenCalledOnce();
      expect(ports.opencodeModels.getSnapshot).toHaveBeenCalledOnce();
      expect(ports.managedAuth.getOverview).toHaveBeenCalledOnce();
      expect(onEnd).toHaveBeenCalledOnce();
      expect(screen.getByText(/未能确认原配置已恢复/)).toBeVisible();
      expect(screen.getByText(writeTargets[0].path)).toBeVisible();
      expect(screen.getByText(writeTargets[0].backupPath)).toBeVisible();
      expect(
        screen.getByRole("button", { name: "恢复之前的模型配置" }),
      ).toBeDisabled();
    },
  );

  it("still notifies the parent when an in-flight native restore fails after unmount", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const native = deferred<void>();
    ports.opencodeModels.restoreManagedProxy = vi.fn(() => native.promise);
    const { unmount, onEnd, onUnconfirmed } = renderRestore(ports);
    await confirmRestore(user);
    unmount();
    await act(async () => native.reject(new Error("fixture native failure")));
    await waitFor(() => expect(onUnconfirmed).toHaveBeenCalledOnce());
    expect(onEnd).toHaveBeenCalledOnce();
    expect(ports.opencodeModels.getSnapshot).not.toHaveBeenCalled();
    expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
  });

  it("does not enter the writer when another operation owns the parent lock", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const { onBegin, onEnd, onUnconfirmed } = renderRestore(ports, false);
    await confirmRestore(user);
    expect(onBegin).toHaveBeenCalledOnce();
    expect(ports.opencodeModels.restoreManagedProxy).not.toHaveBeenCalled();
    expect(onEnd).not.toHaveBeenCalled();
    expect(onUnconfirmed).not.toHaveBeenCalled();
  });

  it("still blocks the parent if overview fails after restored configuration unmounts the control", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const overview = deferred<ReturnType<typeof managedAuthOverviewFixture>>();
    ports.managedAuth.getOverview = vi.fn(() => overview.promise);
    const { unmount, onEnd, onUnconfirmed, onRestored } = renderRestore(ports);
    await confirmRestore(user);
    await waitFor(() =>
      expect(ports.opencodeModels.getSnapshot).toHaveBeenCalledOnce(),
    );
    // The Panel removes this control as soon as its snapshot has no managed
    // provider; the second owner read can still be pending at that point.
    unmount();
    await act(async () =>
      overview.reject(new Error("fixture overview failure")),
    );
    await waitFor(() => expect(onUnconfirmed).toHaveBeenCalledOnce());
    expect(onEnd).toHaveBeenCalledOnce();
    expect(onRestored).not.toHaveBeenCalled();
  });

  it.each([false, true])(
    "excludes managed models from API Key editing and blocks saving (ordinary provider present: %s)",
    async (withApiProvider) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      ports.opencodeModels.getSnapshot = vi.fn(async () =>
        snapshot(
          withApiProvider ? [managedProvider, apiProvider] : [managedProvider],
        ),
      );
      renderWithPorts(
        <OpenCodeModelsPanel
          active
          writesBlocked={false}
          onBlockWrites={vi.fn()}
        />,
        ports,
      );
      expect(
        await screen.findByRole("button", { name: "恢复之前的模型配置" }),
      ).toBeEnabled();
      expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();
      expect(screen.getByLabelText("供应商名称")).toHaveValue(
        withApiProvider ? apiProvider.name : "",
      );
      expect(
        within(screen.getByLabelText("供应商")).queryByRole("option", {
          name: managedProvider.name,
        }),
      ).not.toBeInTheDocument();
      const existing = screen.getByTestId("opencode-model-ids");
      await user.click(within(existing).getByRole("button"));
      expect(
        within(existing).queryByText(managedProvider.modelIds[0]),
      ).not.toBeInTheDocument();
      if (withApiProvider) {
        expect(
          within(existing).getByText(apiProvider.modelIds[0]),
        ).toBeVisible();
      } else {
        expect(
          within(existing).getByText("还没有找到已配置的模型 ID"),
        ).toBeVisible();
      }
      expect(ports.opencodeModels.saveModels).not.toHaveBeenCalled();
    },
  );

  it.each([false, true])(
    "allows only ordinary editing with native ownership evidence (existing: %s)",
    async (existing) => {
      const ports = configuredPorts();
      const owner = { ...managedProvider, editable: false };
      ports.opencodeModels.getSnapshot = vi.fn(async () => ({
        ...snapshot(existing ? [owner, apiProvider] : [owner]),
        canEditProviders: true,
      }));
      renderWithPorts(
        <OpenCodeModelsPanel
          active
          writesBlocked={false}
          onBlockWrites={vi.fn()}
        />,
        ports,
      );
      expect(
        await screen.findByRole("button", { name: "恢复之前的模型配置" }),
      ).toBeEnabled();
      expect(screen.getByRole("button", { name: "保存并应用" })).toBeEnabled();
      expect(screen.getByLabelText("供应商名称")).toHaveValue(
        existing ? apiProvider.name : "",
      );
      expect(
        within(screen.getByLabelText("供应商")).queryByRole("option", {
          name: owner.name,
        }),
      ).not.toBeInTheDocument();
      expect(ports.opencodeModels.restoreManagedProxy).not.toHaveBeenCalled();
    },
  );

  it("restores subscription ownership before editing an exact API provider while keeping builtin models read-only", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const builtinProvider = {
      id: "builtin",
      name: "Builtin",
      modelIds: ["builtin-model"],
      editable: false,
    };
    const secondApiProvider = { ...apiProvider, id: "second-api-exact-id" };
    const restoredProviders = [builtinProvider, apiProvider, secondApiProvider];
    let current: ReturnType<typeof snapshot> = {
      ...snapshot([managedProvider, ...restoredProviders]),
      revision: "managed-revision",
    };
    ports.opencodeModels.getSnapshot = vi.fn(async () => current);
    ports.opencodeModels.restoreManagedProxy = vi.fn(async () => {
      current = snapshot(restoredProviders);
    });
    ports.opencodeModels.saveModels = vi.fn(async () => {
      current = {
        ...snapshot([
          builtinProvider,
          apiProvider,
          {
            ...secondApiProvider,
            modelIds: [...secondApiProvider.modelIds, "new-model"],
          },
        ]),
        revision: "saved-revision",
      };
      return {
        state: "saved" as const,
        revision: "saved-revision",
        modelCount: 2,
        createdEntries: 1,
        updatedEntries: 0,
      };
    });
    const onBlockWrites = vi.fn();
    renderWithPorts(
      <OpenCodeModelsPanel
        active
        writesBlocked={false}
        onBlockWrites={onBlockWrites}
      />,
      ports,
    );
    await waitFor(() =>
      expect(screen.getByLabelText("供应商")).toHaveValue(
        `existing:${apiProvider.id}`,
      ),
    );
    expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();
    await user.selectOptions(
      screen.getByLabelText("供应商"),
      "existing:builtin",
    );
    expect(screen.queryByLabelText("服务地址")).not.toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: /当前已有的第三方模型 ID/ }),
    );
    expect(screen.getByText("builtin-model")).toBeVisible();
    expect(
      screen.getByRole("button", { name: "移除模型 builtin-model" }),
    ).toBeDisabled();
    await confirmRestore(user);
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "恢复之前的模型配置" }),
      ).not.toBeInTheDocument(),
    );
    await user.selectOptions(
      screen.getByLabelText("供应商"),
      `existing:${secondApiProvider.id}`,
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "保存并应用" })).toBeEnabled(),
    );
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://fixture.invalid/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "fixture-key");
    await user.type(screen.getByLabelText("自定义模型 ID"), "new-model");
    await user.click(screen.getByRole("button", { name: "填入" }));
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await waitFor(() =>
      expect(ports.opencodeModels.saveModels).toHaveBeenCalledExactlyOnceWith(
        {
          providerId: secondApiProvider.id,
          providerName: apiProvider.name,
          baseUrl: "https://fixture.invalid/v1",
          apiKey: "fixture-key",
          selectedModelIds: ["new-model"],
          removedModelIds: [],
          expectedRevision: "restored-revision",
        },
        expect.objectContaining({
          operationId: expect.any(String),
          requestDigest: expect.any(String),
          targetId: "opencode",
          expectedRevision: "restored-revision",
        }),
      ),
    );
    await waitFor(() =>
      expect(screen.getByLabelText("API Key")).toHaveValue(""),
    );
    expect(onBlockWrites).not.toHaveBeenCalled();
  });
});

it("OpenCode 独立退出遇到配置冲突，不尝试整体恢复或覆盖普通模型", async () => {
  const user = userEvent.setup();
  const ports = configuredPorts();
  ports.experimentalSubscriptions.disconnect = vi.fn(async () => ({
    disconnected: true,
    restored: false,
  }));
  const { onBegin, onEnd, onUnconfirmed, onRestored } = renderRestore(ports);
  await user.click(
    await screen.findByRole("button", { name: "退出 OpenCode 实验性订阅" }),
  );
  await user.click(
    await screen.findByRole("button", { name: "确认退出并恢复" }),
  );
  expect(await screen.findByText(/已停止.*原配置未恢复/)).toHaveTextContent(
    "OpenCode",
  );
  expect(
    ports.experimentalSubscriptions.disconnect,
  ).toHaveBeenCalledExactlyOnceWith("opencode");
  expect(onBegin).toHaveBeenCalledOnce();
  expect(onEnd).toHaveBeenCalledOnce();
  expect(onUnconfirmed).toHaveBeenCalledOnce();
  expect(onRestored).not.toHaveBeenCalled();
  expect(ports.opencodeModels.restoreManagedProxy).not.toHaveBeenCalled();
  expect(ports.opencodeModels.saveModels).not.toHaveBeenCalled();
});

it("OpenCode 主动查看已绑定条目时可暂停，暂停不调用旧恢复流程", async () => {
  const user = userEvent.setup();
  const ports = configuredPorts();
  let paused = false;
  ports.experimentalSubscriptions.listBindings = vi.fn<
    typeof ports.experimentalSubscriptions.listBindings
  >(async () => [
    {
      target: "opencode",
      provider: "xai",
      status: paused ? "paused" : "active",
    },
  ]);
  ports.experimentalSubscriptions.pause = vi.fn(async () => {
    paused = true;
    return { paused: true };
  });
  renderRestore(ports);
  expect(ports.experimentalSubscriptions.listBindings).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "管理 OpenCode 订阅" }));
  await user.click(
    await screen.findByRole("button", { name: "暂停 OpenCode 实验性订阅" }),
  );
  expect(await screen.findByText(/OpenCode.*已被暂停并阻断转发/)).toBeVisible();
  expect(
    screen.getByRole("button", { name: "退出 OpenCode 实验性订阅" }),
  ).toBeEnabled();
  expect(ports.experimentalSubscriptions.pause).toHaveBeenCalledExactlyOnceWith(
    "opencode",
  );
  expect(ports.opencodeModels.restoreManagedProxy).not.toHaveBeenCalled();
  expect(ports.opencodeModels.saveModels).not.toHaveBeenCalled();
  expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
});

it.each(["success", "read-error"] as const)(
  "退出成功后刷新当前 OpenCode 页面，读回 %s 均不重发写入",
  async (mode) => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    let disconnected = false;
    ports.experimentalSubscriptions.disconnect = vi.fn(async () => {
      disconnected = true;
      return { disconnected: true, restored: true };
    });
    ports.opencodeModels.getSnapshot = vi.fn(async () => {
      if (!disconnected)
        return {
          ...snapshot([managedProvider, apiProvider]),
          revision: "managed",
          canEditProviders: true,
        };
      if (mode === "read-error") throw new Error("PRIVATE-READ");
      return snapshot([apiProvider]);
    });
    renderWithPorts(
      <OpenCodeModelsPanel
        active
        writesBlocked={false}
        onBlockWrites={vi.fn()}
      />,
      ports,
    );
    await user.click(
      await screen.findByRole("button", { name: "退出 OpenCode 实验性订阅" }),
    );
    await user.click(
      await screen.findByRole("button", { name: "确认退出并恢复" }),
    );
    expect(
      await screen.findByText(/已退出 OpenCode 实验性订阅并恢复原配置/),
    ).toBeVisible();
    await waitFor(() =>
      expect(ports.opencodeModels.getSnapshot).toHaveBeenCalledTimes(2),
    );
    if (mode === "success") {
      await waitFor(() =>
        expect(
          screen.queryByRole("button", { name: "退出 OpenCode 实验性订阅" }),
        ).toBeNull(),
      );
      expect(screen.getByLabelText("供应商名称")).toHaveValue(apiProvider.name);
    } else {
      expect(
        await screen.findByText(/暂时无法读取 OpenCode 配置/),
      ).toBeVisible();
      expect(
        screen.getByRole("button", { name: "退出 OpenCode 实验性订阅" }),
      ).toBeDisabled();
      expect(document.body).not.toHaveTextContent("PRIVATE-READ");
    }
    expect(
      ports.experimentalSubscriptions.disconnect,
    ).toHaveBeenCalledExactlyOnceWith("opencode");
    expect(ports.opencodeModels.restoreManagedProxy).not.toHaveBeenCalled();
    expect(ports.opencodeModels.saveModels).not.toHaveBeenCalled();
  },
);
