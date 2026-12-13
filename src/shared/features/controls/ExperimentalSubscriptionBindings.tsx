import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useRef, useState, type ReactNode } from "react";

import { Button } from "../../ui/Button";
import { usePersistentVisibility } from "../../ui/PersistentSurface";
import { InlineNotice, Spinner } from "../../ui/primitives";
import {
  EXPERIMENTAL_PROVIDER_LABELS,
  EXPERIMENTAL_TARGET_LABELS,
  type ExperimentalSubscriptionBinding,
  type ExperimentalSubscriptionTarget,
} from "../experimental-subscriptions";
import { useFeatures } from "../provider";

export const bindingKeys = {
  list: ["fyagent", "experimental-subscription-bindings"] as const,
  session: (target: ExperimentalSubscriptionTarget) =>
    ["fyagent", "experimental-exit", target] as const,
};

function describeBinding({
  target,
  provider,
  status,
}: ExperimentalSubscriptionBinding) {
  const label = `${EXPERIMENTAL_TARGET_LABELS[target]} · ${EXPERIMENTAL_PROVIDER_LABELS[provider]}`;
  if (status === "active") return `${label} 已允许本机转发。`;
  if (status === "paused")
    return `${label} 已被暂停并阻断转发。若要恢复使用，请先重新确认风险。`;
  return `${label} 暂时无法确认转发状态。请刷新订阅状态，或直接退出。`;
}

export function ExperimentalSubscriptionBindings({
  target,
  disabled,
  renderExit,
}: {
  target?: ExperimentalSubscriptionTarget;
  disabled: boolean;
  renderExit?: (
    target: ExperimentalSubscriptionTarget | undefined,
    disabled: boolean,
  ) => ReactNode;
}) {
  const { ports } = useFeatures();
  const queries = useQueryClient();
  const surfaceVisible = usePersistentVisibility();
  const [expanded, setExpanded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [warning, setWarning] = useState<string>();
  const lock = useRef(false);
  const enabled = expanded && surfaceVisible && !disabled;
  const bindings = useQuery({
    queryKey: bindingKeys.list,
    queryFn: ports.experimentalSubscriptions.listBindings,
    enabled,
    staleTime: 0,
    networkMode: "always",
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const entries = bindings.isSuccess
    ? bindings.data.filter((item) => !target || item.target === target)
    : [];
  const blocked = disabled || !surfaceVisible || busy;
  const pause = async (entry: ExperimentalSubscriptionBinding) => {
    if (
      !enabled ||
      lock.current ||
      bindings.isFetching ||
      entry.status !== "active"
    )
      return;
    lock.current = true;
    setBusy(true);
    setWarning(undefined);
    try {
      // A lost receipt may still mean the target's consent has been revoked.
      const acknowledged = await ports.experimentalSubscriptions
        .pause(entry.target)
        .then(
          (result) => result.paused,
          () => false,
        );
      queries.setQueryData<number>(
        bindingKeys.session(entry.target),
        (previous = 0) => previous + 1,
      );
      await queries.invalidateQueries({
        queryKey: bindingKeys.list,
        exact: true,
      });
      const readback = queries.getQueryState<ExperimentalSubscriptionBinding[]>(
        bindingKeys.list,
      );
      if (
        !acknowledged ||
        readback?.status !== "success" ||
        readback.isInvalidated ||
        !readback.data?.some(
          (item) =>
            item.target === entry.target &&
            item.provider === entry.provider &&
            item.status === "paused",
        )
      ) {
        setWarning(
          `无法确认 ${EXPERIMENTAL_TARGET_LABELS[entry.target]} 的暂停结果。请刷新订阅状态后再检查。`,
        );
      }
    } finally {
      setBusy(false);
      lock.current = false;
    }
  };

  return (
    <>
      <Button
        aria-expanded={expanded}
        disabled={blocked}
        onClick={() => {
          setExpanded(!expanded);
          setWarning(undefined);
        }}
      >
        {target
          ? `管理 ${EXPERIMENTAL_TARGET_LABELS[target]} 订阅`
          : "管理已有订阅"}
      </Button>
      {expanded && (
        <>
          {warning && <InlineNotice tone="warning">{warning}</InlineNotice>}
          {bindings.isFetching ? (
            <Spinner label="正在核对本机订阅" />
          ) : bindings.isError ? (
            <InlineNotice tone="warning">
              无法读取本机订阅。请刷新订阅状态，或直接退出对应软件的订阅。
            </InlineNotice>
          ) : (
            bindings.isSuccess && (
              <>
                {!entries.length && (
                  <p className="fy-models-muted">
                    {target
                      ? `未发现 ${EXPERIMENTAL_TARGET_LABELS[target]} 的本机实验性订阅。`
                      : "未发现本机实验性订阅。"}
                  </p>
                )}
                {entries.some((item) => item.status === "active") && (
                  <p className="fy-models-muted">
                    暂停只停止所选软件的本机转发，保留现有配置。再次使用时需重新确认风险。
                  </p>
                )}
                {entries.map((entry) => (
                  <div key={entry.target}>
                    <p>{describeBinding(entry)}</p>
                    {entry.status === "active" && (
                      <Button
                        disabled={blocked}
                        onClick={() => void pause(entry)}
                      >
                        暂停 {EXPERIMENTAL_TARGET_LABELS[entry.target]}{" "}
                        实验性订阅
                      </Button>
                    )}
                    {renderExit?.(entry.target, blocked)}
                  </div>
                ))}
              </>
            )
          )}
          <Button
            disabled={blocked || bindings.isFetching}
            onClick={() => {
              setWarning(undefined);
              void bindings.refetch();
            }}
          >
            刷新订阅状态
          </Button>
        </>
      )}
      {(!expanded || !entries.length) && renderExit?.(undefined, blocked)}
    </>
  );
}
