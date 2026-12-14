import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { OmpModelsPanel } from "@/pages/models/OmpModelsPanel";
import { OpenCodeModelsPanel } from "@/pages/models/OpenCodeModelsPanel";
import type { BlockedWriteRecord } from "@/pages/models/writeReceipts";
import { OmpPortError, type OmpSaveRequest } from "@/shared/features/omp";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import { WriteReceiptCommandError } from "@/shared/features/write-receipts";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";

type Target = "omp" | "opencode";
const confirm = "我已核对文件，解除限制";

function failed(target: Target): BlockedWriteRecord {
  return {
    target,
    outcome: "rollback_failed",
    beforeRevision: target === "omp" ? "A|config" : "A",
  };
}

async function panel(target: Target, initial?: BlockedWriteRecord) {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  const read = vi.fn(async () => "B");
  const recover = vi.fn();
  const block = vi.fn<(record?: Omit<BlockedWriteRecord, "target">) => void>();
  let client!: QueryClient;
  function Probe() {
    client = useQueryClient();
    return null;
  }
  const snapshot = () =>
    client.getQueryData(
      target === "omp"
        ? featureKeys.ompConfig
        : featureKeys.openCodeModelSnapshot,
    );
  ports.ompModels.readConfig = async () => ({
    profile: "default",
    modelsPath: "sample/models.yml",
    configPath: "sample/config.yml",
    modelsRevision: await read(),
    configRevision: "config",
    providers: [],
    defaultModel: null,
    modelsFileStatus: "ok",
    configFileStatus: "ok",
  });
  ports.opencodeModels.getSnapshot = async () => ({
    path: "sample/opencode.json",
    backupPath: "sample/opencode.json.backup",
    exists: true,
    providers: [
      { id: "sample", name: "Sample", editable: true, modelIds: ["sample"] },
    ],
    revision: await read(),
  });
  const view = (record?: BlockedWriteRecord) => {
    const props = {
      active: true,
      writesBlocked: Boolean(record),
      blockedRecord: record,
      onBlockWrites: block,
      onRecoverWrites: recover,
    };
    return (
      <MemoryRouter>
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ports}>
            <Probe />
            {target === "omp" ? (
              <OmpModelsPanel {...props} />
            ) : (
              <OpenCodeModelsPanel {...props} />
            )}
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>
    );
  };
  const { rerender } = render(view(initial));
  if (target === "omp")
    await screen.findByPlaceholderText("例如 fyagent-deepseek");
  else await screen.findByLabelText("供应商");
  const click = (name: string) =>
    user.click(screen.getByRole("button", { name }));
  const setRecord = (record?: BlockedWriteRecord) => rerender(view(record));
  const delayRead = () => {
    let resume!: (revision: string) => void;
    const pending = new Promise<string>((resolve) => {
      resume = resolve;
    });
    read.mockReturnValueOnce(pending);
    return (revision: string) => act(async () => resume(revision));
  };
  return { ports, click, read, recover, block, setRecord, delayRead, snapshot };
}

describe.each(["omp", "opencode"] as const)("%s 单点恢复", (target) => {
  it("批量带来的限制可在单点核对，核对后再改必须重新检查，确认新版本才解锁", async () => {
    const { click, read, recover } = await panel(target, failed(target));
    await click("重新检查");
    read.mockResolvedValue("C");
    await click(confirm);
    expect(recover).not.toHaveBeenCalled();
    expect(screen.getByText(/核对后配置又有改动/)).toBeVisible();
    expect(screen.queryByRole("button", { name: confirm })).toBeNull();
    await click("重新检查");
    await click(confirm);
    expect(recover).toHaveBeenCalledTimes(1);
  });

  it("确认前已恢复到原始版本可直接解除限制", async () => {
    const { click, read, recover } = await panel(target, failed(target));
    await click("重新检查");
    read.mockResolvedValue("A");
    await click(confirm);
    expect(recover).toHaveBeenCalledTimes(1);
  });

  it("同一目标的新记录不沿用旧确认，迟到的确认不能解除新限制", async () => {
    const { click, recover, setRecord, delayRead } = await panel(
      target,
      failed(target),
    );
    await click("重新检查");
    expect(screen.getByRole("button", { name: confirm })).toBeVisible();
    setRecord(failed(target));
    expect(screen.queryByRole("button", { name: confirm })).toBeNull();
    await click("重新检查");
    const resume = delayRead();
    await click(confirm);
    setRecord(failed(target));
    await resume("B");
    expect(recover).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: confirm })).toBeNull();
    expect(screen.getByRole("button", { name: "重新检查" })).toBeEnabled();
  });

  it("未知结果读失败仍禁写，旧检查晚回不解除新记录", async () => {
    const { click, read, recover, setRecord, delayRead, snapshot } =
      await panel(target, {
        target,
        outcome: "unknown",
      });
    read.mockRejectedValueOnce(new Error("synthetic read failure"));
    await click("重新检查");
    expect(screen.getByText(/重新读取该应用配置失败/)).toBeVisible();
    expect(recover).not.toHaveBeenCalled();
    const resume = delayRead();
    await click("重新检查");
    setRecord(failed(target));
    const current = snapshot();
    expect(current).toBeDefined();
    await resume("obsolete");
    expect(recover).not.toHaveBeenCalled();
    expect(snapshot()).toBe(current);
    expect(screen.queryByText(/重新读取该应用配置失败/)).toBeNull();
    read.mockResolvedValue("A");
    await click("重新检查");
    expect(recover).toHaveBeenCalledTimes(1);
  });
});

it("omp 普通重新读取晚回时保留刚收到的批量限制", async () => {
  const { click, delayRead, setRecord, recover } = await panel("omp");
  const resume = delayRead();
  await click("重新读取");
  setRecord(failed("omp"));
  await resume("A");
  expect(recover).not.toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "请先重新检查" })).toBeDisabled();
});

function prepareOmp(ports: ReturnType<typeof createBrowserFeaturePorts>) {
  ports.ompModels.previewSave = async ({ provider }) => ({
    profile: "default",
    modelsPath: "sample/models.yml",
    configPath: "sample/config.yml",
    planId: "sample-plan",
    planDigest: "sample-digest",
    changedFiles: ["models"],
    defaultModel: null,
    warnings: [],
    provider: {
      id: provider.id,
      api: provider.api,
      baseUrl: provider.baseUrl,
      auth: "apiKey",
      hasApiKey: true,
      hasCommandKey: false,
      models: [{ id: "sample", name: null }],
    },
  });
  ports.ompModels.applySave = async () => {
    throw new OmpPortError("unknown", {
      targetId: "omp",
      stage: "Rollback",
      reason: "rollback_failed",
      outcome: "rollback_failed",
      beforeRevision: "B|config",
    });
  };
  function fill(placeholder: string | RegExp, value: string) {
    const field = screen.getByPlaceholderText(placeholder);
    fireEvent.change(field, { target: { value } });
    return field;
  }
  fill("例如 fyagent-deepseek", "sample");
  fill("https://api.deepseek.com/v1", "https://sample.invalid");
  fill("例如 DEEPSEEK_API_KEY", "SAMPLE_KEY");
  fireEvent.keyDown(fill(/输入模型 ID/, "sample"), { key: "Enter" });
}

it("omp 单点保存失败交给父级，批量解除后不再恢复旧记录和旧提示", async () => {
  const { click, ports, block, setRecord } = await panel("omp");
  prepareOmp(ports);
  await click("保存并应用");
  await waitFor(() => expect(block).toHaveBeenCalledTimes(1));
  const record = block.mock.calls[0]?.[0];
  if (!record) throw new Error("缺少失败回执");
  setRecord({ target: "omp", ...record });
  expect(screen.getByText("恢复失败")).toBeVisible();
  setRecord({ target: "omp", outcome: "unknown" });
  expect(screen.getByText("结果待确认")).toBeVisible();
  setRecord();
  expect(screen.queryByTestId("omp-write-outcome")).toBeNull();
  expect(screen.queryByText(/恢复原配置未完成/)).toBeNull();
  expect(screen.getByRole("button", { name: "保存并应用" })).toBeEnabled();
});

it.each(["omp", "opencode"] as const)(
  "%s 等待预览或覆盖许可时出现新限制，即使后来解除也不再提交旧请求",
  async (target) => {
    const { click, ports, setRecord } = await panel(target);
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => {
      finish = resolve;
    });
    if (target === "omp") {
      prepareOmp(ports);
      const preview = ports.ompModels.previewSave;
      ports.ompModels.previewSave = vi.fn(async (request: OmpSaveRequest) => {
        await pending;
        return preview(request);
      });
      vi.spyOn(ports.ompModels, "applySave");
    } else {
      ports.opencodeModels.saveModels = vi.fn(async () => {
        await pending;
        return {
          state: "overwrite_confirmation_required" as const,
          token: "synthetic",
          existingIds: ["sample"],
        };
      });
      fireEvent.change(screen.getByLabelText("自定义模型 ID"), {
        target: { value: "new-model" },
      });
    }
    await click("保存并应用");
    const started =
      target === "omp"
        ? ports.ompModels.previewSave
        : ports.opencodeModels.saveModels;
    expect(started).toHaveBeenCalledTimes(1);
    setRecord(failed(target));
    setRecord();
    await act(async () => finish());
    expect(started).toHaveBeenCalledTimes(1);
    if (target === "omp")
      expect(ports.ompModels.applySave).not.toHaveBeenCalled();
  },
);

it("OpenCode 删除未能恢复时仍保留原版本，不能降为未知后绕过核对", async () => {
  const { ports, click, block, setRecord } = await panel("opencode");
  ports.opencodeModels.saveModels = async () => {
    throw new WriteReceiptCommandError({
      receipt: {
        targetId: "opencode",
        outcome: "rollback_failed",
        stage: "Rollback",
        reason: "external_change",
        beforeRevision: "B",
      },
    });
  };
  fireEvent.click(
    screen.getByRole("button", { name: /当前已有的第三方模型 ID/ }),
  );
  await click("移除模型 sample");
  await click("确认删除");
  expect(block).toHaveBeenCalledWith(
    expect.objectContaining({
      outcome: "rollback_failed",
      beforeRevision: "B",
      reason: "external_change",
    }),
  );
  const record = block.mock.calls[0]?.[0];
  if (!record) throw new Error("缺少失败回执");
  setRecord({ target: "opencode", ...record });
  expect(await screen.findByText("保存失败，且恢复原配置未完成")).toBeVisible();
  setRecord();
  expect(screen.queryByText("保存失败，且恢复原配置未完成")).toBeNull();
});
it("500B OpenCode 确认时实际文件由 json 换成优先级更高的同内容 jsonc，不能给另一个文件解锁", async () => {
  const { click, ports, recover, read } = await panel("opencode", {
    ...failed("opencode"),
    paths: ["sample/opencode.json"],
  });
  await click("重新检查");
  const first = ports.opencodeModels.getSnapshot;
  ports.opencodeModels.getSnapshot = async () => ({
    ...(await first()),
    path: "sample/opencode.jsonc",
  });
  const count = read.mock.calls.length;
  await click(confirm);
  expect(read.mock.calls.length).toBeGreaterThan(count);
  expect(recover).not.toHaveBeenCalled();
  expect(screen.queryByRole("button", { name: confirm })).toBeNull();
});

it("500B OpenCode 当前 jsonc 只与旧 json 保存前字节相同，不能证明原 json 已恢复", async () => {
  const { click, ports, recover, read } = await panel("opencode", {
    ...failed("opencode"),
    paths: ["sample/opencode.json"],
  });
  const first = ports.opencodeModels.getSnapshot;
  read.mockResolvedValue("A");
  ports.opencodeModels.getSnapshot = async () => ({
    ...(await first()),
    path: "sample/opencode.jsonc",
  });
  await click("重新检查");
  expect(recover).not.toHaveBeenCalled();
});

it.each(["omp", "opencode"] as const)(
  "500B %s 已发出的单项提交结果迟到，不能把较新的恢复失败降级为普通待核对",
  async (target) => {
    const { click, ports, setRecord, block } = await panel(target);
    let rejectWrite!: () => void;
    const deferred = new Promise<never>((_, reject) => {
      rejectWrite = () => reject(new Error("synthetic lost response"));
    });
    const started = vi.fn(() => deferred);
    if (target === "omp") {
      prepareOmp(ports);
      ports.ompModels.applySave = started;
    } else {
      ports.opencodeModels.saveModels = started;
      fireEvent.change(screen.getByLabelText("自定义模型 ID"), {
        target: { value: "new-model" },
      });
    }
    await click("保存并应用");
    await waitFor(() => expect(started).toHaveBeenCalledTimes(1));
    setRecord(failed(target));
    await act(async () => rejectWrite());
    await waitFor(() =>
      expect(
        screen
          .getAllByRole("button", { name: "重新检查" })
          .some((node) => !node.hasAttribute("disabled")),
      ).toBe(true),
    );
    expect(block.mock.calls.map(([record]) => record?.outcome)).not.toContain(
      "unknown",
    );
  },
);
describe.each(["omp", "opencode"] as const)("500 late %s", (target) => {
  it.each([false, true])(
    "rollback_failed remains actionable when an unknown intervenes = %s",
    async (intervenes) => {
      const { click, ports, read, setRecord, block, recover } =
        await panel(target);
      let rejectWrite!: (error: Error) => void;
      const pending = new Promise<never>((_, reject) => {
        rejectWrite = reject;
      });
      const started = vi.fn(() => pending);
      if (target === "omp") {
        prepareOmp(ports);
        ports.ompModels.applySave = started;
      } else {
        ports.opencodeModels.saveModels = started;
        fireEvent.change(screen.getByLabelText("自定义模型 ID"), {
          target: { value: "new-model" },
        });
      }
      await click("保存并应用");
      await waitFor(() => expect(started).toHaveBeenCalledOnce());
      if (intervenes)
        setRecord({
          target,
          outcome: "unknown",
          paths:
            target === "omp"
              ? ["sample/models.yml", "sample/config.yml"]
              : ["sample/opencode.json"],
        });
      const receipt = {
        targetId: target,
        stage: "Rollback",
        reason: "rollback_failed",
        outcome: "rollback_failed",
        beforeRevision: target === "omp" ? "B|config" : "B",
      } as const;
      read.mockResolvedValue("C");
      await act(async () =>
        rejectWrite(
          target === "omp"
            ? new OmpPortError("unknown", receipt)
            : new WriteReceiptCommandError({ receipt }),
        ),
      );
      const record = block.mock.calls[0]?.[0];
      if (record) setRecord({ target, ...record });
      const check = () =>
        screen
          .getAllByRole("button", { name: "重新检查" })
          .find((el) => !el.hasAttribute("disabled"));
      await waitFor(() => expect(check()).toBeDefined());
      await userEvent.setup().click(check()!);
      expect(recover).not.toHaveBeenCalled();
      expect(record?.outcome).toBe("rollback_failed");
      expect(screen.getAllByRole("button", { name: confirm })[0]).toBeEnabled();
    },
  );
});
