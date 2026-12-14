import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { FileWriteDisclosure } from "../../shared/features/controls/FileWriteDisclosure";
import { CopyablePath } from "../../shared/features/controls/CopyablePath";
import {
  isManagedOpenCodeProvider,
  type ModelWriteTarget,
} from "../../shared/features/models";
import {
  ExperimentalSubscriptionBindings,
  restoreSubscriptionProxy,
} from "../../shared/features/controls/ExperimentalSubscriptionBindings";
import { ExperimentalSubscriptionExit } from "../../shared/features/controls/ExperimentalSubscriptionSettings";
import { useFeatures } from "../../shared/features/provider";
import { featureKeys } from "../../shared/features/queries";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import { InlineNotice } from "../../shared/ui/primitives";

export function OpenCodeSubscriptionRestore({
  canEditProviders = false,
  disabled,
  writeTargets,
  onBeginWrite,
  onEndWrite,
  onUnconfirmed,
  onRestored,
}: {
  canEditProviders?: boolean;
  disabled: boolean;
  writeTargets: readonly ModelWriteTarget[];
  onBeginWrite: () => boolean;
  onEndWrite: () => void;
  onUnconfirmed: () => void;
  onRestored?: () => void;
}) {
  const { ports } = useFeatures();
  const queries = useQueryClient();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [unconfirmed, setUnconfirmed] = useState(false);
  const lock = useRef(false);
  const mounted = useRef(true);
  const origin = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const restore = async () => {
    if (disabled || busy || lock.current || !onBeginWrite()) return;
    lock.current = true;
    setBusy(true);
    setOpen(false);
    setUnconfirmed(false);
    const markUnconfirmed = () => {
      if (mounted.current) setUnconfirmed(true);
      onUnconfirmed();
    };
    try {
      await restoreSubscriptionProxy(queries, "opencode", () =>
        ports.opencodeModels.restoreManagedProxy(),
      );
      await Promise.all([
        queries.invalidateQueries({
          queryKey: featureKeys.openCodeModelSnapshot,
          refetchType: "none",
        }),
        queries.invalidateQueries({
          queryKey: featureKeys.managedAuthOverview,
          refetchType: "none",
        }),
      ]);
      const [snapshot] = await Promise.all([
        queries.fetchQuery({
          queryKey: featureKeys.openCodeModelSnapshot,
          queryFn: ports.opencodeModels.getSnapshot,
        }),
        queries.fetchQuery({
          queryKey: featureKeys.managedAuthOverview,
          queryFn: ports.managedAuth.getOverview,
        }),
      ]);
      if (snapshot.providers.some((item) => isManagedOpenCodeProvider(item.id)))
        markUnconfirmed();
      else onRestored?.();
    } catch {
      markUnconfirmed();
    } finally {
      // Parent ownership survives unmount/target switches; only local state
      // is guarded. A missing readback must still block further target writes.
      lock.current = false;
      if (mounted.current) {
        setBusy(false);
        setOpen(false);
      }
      onEndWrite();
    }
  };

  return (
    <>
      <InlineNotice tone="info">
        <p>
          {canEditProviders
            ? "OpenCode 已保存订阅配置。你可以继续管理其他供应商的模型。"
            : "暂时无法确认订阅配置，已暂停修改。请核对配置或尝试恢复。"}
        </p>
        <p className="fy-models-muted">
          即使实验开关已关闭、策略已暂停或本机代理已停止，也可直接恢复原有配置；退出仅解除本机转发与配置，不等于在服务商侧撤销账号授权。
        </p>
        <ExperimentalSubscriptionBindings
          target="opencode"
          disabled={disabled || busy || open}
        />
        <ExperimentalSubscriptionExit
          target="opencode"
          disabled={disabled || busy || open}
          onBeginWrite={onBeginWrite}
          onEndWrite={onEndWrite}
          onUnconfirmed={onUnconfirmed}
        >
          {writeTargets.map(({ path }) => (
            <CopyablePath key={path} label="相关配置" value={path} />
          ))}
        </ExperimentalSubscriptionExit>
        <Button
          ref={origin}
          disabled={disabled || busy}
          onClick={() => setOpen(true)}
        >
          恢复之前的模型配置
        </Button>
      </InlineNotice>
      {unconfirmed && (
        <InlineNotice tone="warning">
          <p>
            未能确认原配置已恢复。当前文件或备份可能已有变化；请先退出
            OpenCode，
            对比现有配置和备份，保留后续改动，再重新打开模型页面检查。
          </p>
          {writeTargets.map((target) => (
            <div key={target.path}>
              <CopyablePath label="现有配置" value={target.path} />
              <CopyablePath label="备份位置" value={target.backupPath} />
            </div>
          ))}
        </InlineNotice>
      )}
      <Dialog
        open={open}
        onOpenChange={(nextOpen) => {
          if (!busy) setOpen(nextOpen);
        }}
        originRef={origin}
        initialFocusRef={cancelRef}
        title="恢复 OpenCode 模型配置"
        description="停止为 OpenCode 使用此订阅，恢复原来的默认模型。你后来添加或修改的第三方模型会保留。"
        actions={
          <>
            <Button
              ref={cancelRef}
              disabled={busy}
              onClick={() => setOpen(false)}
            >
              取消
            </Button>
            <Button disabled={disabled || busy} onClick={() => void restore()}>
              确认恢复
            </Button>
          </>
        }
      >
        <FileWriteDisclosure targets={writeTargets} />
        <p>
          恢复完成后，请重新打开 OpenCode 或新建会话，让软件读取恢复后的配置。
        </p>
        <p className="fy-models-muted">
          即使实验开关已关闭、策略已暂停或本机代理已停止，也可直接完成恢复；退出仅解除本机转发与配置，不等于在服务商侧撤销账号授权。
        </p>
      </Dialog>
    </>
  );
}
