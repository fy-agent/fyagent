import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "react-router-dom";

import { getAgentBrand } from "../../shared/assets/agents";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  useAgentInstallationInventory,
} from "../../shared/features/queries";
import type { FeaturePorts } from "../../shared/features/ports";
import type {
  AgentCatalogEntry,
  AgentCatalogId,
} from "../../shared/features/types";
import { useFrontendReady } from "../../shared/platform/useFrontendReady";
import { Button, PressableButton } from "../../shared/ui/Button";
import { BrandIconFrame } from "../../shared/ui/catalog";
import { Dialog } from "../../shared/ui/Dialog";
import { InlineNotice } from "../../shared/ui/primitives";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { usePersistentSearchParams } from "../../shared/ui/usePersistentSearchParams";
import {
  firstUseRecommendations,
  GUIDE_PURPOSES,
  type GuidePurpose,
} from "./firstUseRecommendations";
import "./FirstUseGuide.css";

export type AgentConfigIntent = "keep" | "replace" | "inspect";

export interface AgentConfigureRequest {
  agentId: AgentCatalogId;
  intent: AgentConfigIntent;
  existingSummary?: string;
}

export type FirstUseGuideConfigureHandler = (
  request: AgentConfigureRequest,
) => void;

export interface FirstUseGuideProps {
  entries: readonly AgentCatalogEntry[];
  onConfigure?: FirstUseGuideConfigureHandler;
}

type DismissalState = "idle" | "pending" | "error";

export type AgentConfigInspection =
  | { status: "configured"; summary: string }
  | { status: "empty" }
  | { status: "unknown"; message?: string };

interface ExistingConfigState {
  entry: AgentCatalogEntry;
  status: "configured" | "unknown";
  summary?: string;
  message?: string;
}

async function checkExistingAgentConfiguration(
  ports: FeaturePorts,
  agentId: AgentCatalogId,
): Promise<AgentConfigInspection> {
  try {
    if (
      agentId === "codex" ||
      agentId === "claude-code" ||
      agentId === "grokbuild"
    ) {
      const app = agentId === "claude-code" ? "claude" : agentId;
      const summary = await ports.providers.getSummary(app);
      const live = summary.live;
      if (!live || live.target !== app || live.state === "unreadable") {
        return {
          status: "unknown",
          message: "无法读取实际配置文件，请重试或进入软件详情查看。",
        };
      }
      if (live.state === "configured") {
        const details = [
          live.connection.modelId ? `模型：${live.connection.modelId}` : null,
          live.connection.baseUrl
            ? `服务地址：${live.connection.baseUrl}`
            : null,
        ].filter(Boolean);
        return {
          status: "configured",
          summary: details.join("；") || "实际配置文件中已有连接设置",
        };
      }
    } else if (agentId === "workbuddy") {
      const modelIds = await ports.workbuddy.getModelIds();
      if (modelIds?.ids && modelIds.ids.length > 0) {
        return {
          status: "configured",
          summary: `实际配置文件：已配置 ${modelIds.ids.length} 个模型`,
        };
      }
    } else if (agentId === "opencode") {
      const snapshot = await ports.opencodeModels.getSnapshot();
      if (snapshot?.exists && snapshot.providers?.length > 0) {
        return {
          status: "configured",
          summary: `实际配置文件：已配置 ${snapshot.providers.length} 个模型提供商`,
        };
      }
    } else if (agentId === "omp") {
      const config = await ports.ompModels.readConfig();
      if (config.providers.length > 0) {
        return {
          status: "configured",
          summary: `实际配置文件：已配置 ${config.providers.length} 个模型提供商`,
        };
      }
    }
    return { status: "empty" };
  } catch {
    return {
      status: "unknown",
      message: "读取当前配置失败，请重试或进入软件详情查看。",
    };
  }
}

function GuideInstallStatus({ agentId }: { agentId: AgentCatalogId }) {
  const inventory = useAgentInstallationInventory(agentId);
  const data = inventory.data;
  if (inventory.isPending) return <span>正在检查安装状态…</span>;
  if (!inventory.isError && data?.agentId === agentId) {
    if (data.state === "single" || data.state === "multiple")
      return <span>已安装</span>;
    if (data.state === "not_observed" && data.candidates.length === 0)
      return <span>未检测到安装</span>;
  }
  return <span>安装状态未确认</span>;
}

export function FirstUseGuide({ entries, onConfigure }: FirstUseGuideProps) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const visible = usePersistentVisibility();
  const { setSearchParams } = usePersistentSearchParams();
  useFrontendReady();
  const [purpose, setPurpose] = useState<GuidePurpose | null>(null);
  const [checkingAgentId, setCheckingAgentId] = useState<AgentCatalogId | null>(
    null,
  );
  const [existingConfigState, setExistingConfigState] =
    useState<ExistingConfigState | null>(null);
  const selectingRef = useRef(false);
  const originRef = useRef<HTMLElement | null>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const guideId = useId();
  const [keyboardStep, setKeyboardStep] = useState(false);
  const dismissalRef = useRef<DismissalState>("idle");
  const [dismissal, setDismissal] = useState<DismissalState>("idle");
  const isPending = dismissal === "pending" || checkingAgentId !== null;
  const mounted = useRef(true);
  const visibleRef = useRef(visible);
  const recommendations = purpose
    ? firstUseRecommendations(entries, purpose)
    : [];

  useEffect(() => {
    if (visible) headingRef.current?.focus({ preventScroll: true });
  }, [purpose, visible]);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    visibleRef.current = visible;
    if (visible) setDismissal(dismissalRef.current);
  }, [visible]);

  const publishDismissal = (nextState: DismissalState) => {
    dismissalRef.current = nextState;
    if (mounted.current && visibleRef.current) setDismissal(nextState);
  };

  const dismiss = async () => {
    if (
      !mounted.current ||
      !visibleRef.current ||
      dismissalRef.current === "pending"
    )
      return;
    setExistingConfigState(null);
    publishDismissal("pending");
    try {
      await queryClient.cancelQueries({ queryKey: featureKeys.firstUseGuide });
      const state = await ports.settings.dismissFirstUseGuide();
      // Native persistence remains authoritative even if this route is hidden.
      queryClient.setQueryData(featureKeys.firstUseGuide, state);
      publishDismissal("idle");
    } catch {
      // Reconcile a hidden failure on return without updating a hidden page.
      publishDismissal("error");
    }
  };

  const handleQuickGoal = async (destination: string) => {
    if (
      selectingRef.current ||
      !mounted.current ||
      !visibleRef.current ||
      dismissalRef.current === "pending"
    ) {
      return;
    }
    selectingRef.current = true;
    setExistingConfigState(null);
    publishDismissal("pending");
    try {
      await queryClient.cancelQueries({ queryKey: featureKeys.firstUseGuide });
      const state = await ports.settings.dismissFirstUseGuide();
      const shouldNavigate = mounted.current && visibleRef.current;
      publishDismissal("idle");
      if (shouldNavigate) {
        navigate(destination);
      }
      queryClient.setQueryData(featureKeys.firstUseGuide, state);
    } catch {
      publishDismissal("error");
    } finally {
      selectingRef.current = false;
    }
  };

  const enterAgent = useCallback(
    async (
      agentId: AgentCatalogId,
      intent: AgentConfigIntent,
      existingSummary?: string,
    ) => {
      if (
        !mounted.current ||
        !visibleRef.current ||
        (dismissalRef.current as DismissalState) === "pending"
      ) {
        return;
      }
      if (intent === "keep") {
        publishDismissal("pending");
        try {
          await queryClient.cancelQueries({
            queryKey: featureKeys.firstUseGuide,
          });
          const state = await ports.settings.dismissFirstUseGuide();
          const shouldContinue = mounted.current && visibleRef.current;
          publishDismissal("idle");
          if (shouldContinue) {
            if (onConfigure) {
              onConfigure({
                agentId,
                intent,
                existingSummary,
              });
            } else {
              setSearchParams({ target: agentId, section: "models", intent });
            }
          }
          queryClient.setQueryData(featureKeys.firstUseGuide, state);
          return;
        } catch {
          publishDismissal("error");
          return;
        }
      }
      if (onConfigure) {
        onConfigure({
          agentId,
          intent,
          existingSummary,
        });
      } else {
        setSearchParams(
          intent === "inspect"
            ? { target: agentId }
            : { target: agentId, section: "models", intent },
        );
      }
    },
    [onConfigure, ports.settings, queryClient, setSearchParams],
  );

  const handleSelectAgent = async (entry: AgentCatalogEntry) => {
    // Synchronous admission check against double-click or invalid lifecycle state
    if (
      selectingRef.current ||
      !mounted.current ||
      !visibleRef.current ||
      (dismissalRef.current as DismissalState) === "pending" ||
      checkingAgentId !== null
    ) {
      return;
    }
    selectingRef.current = true;
    setCheckingAgentId(entry.id);

    try {
      const result = await checkExistingAgentConfiguration(ports, entry.id);

      // Lifecycle check after asynchronous inspection
      if (
        !mounted.current ||
        !visibleRef.current ||
        (dismissalRef.current as DismissalState) === "pending"
      ) {
        return;
      }

      if (result.status === "configured") {
        setExistingConfigState({
          entry,
          status: "configured",
          summary: result.summary,
        });
        return;
      }

      if (result.status === "unknown") {
        setExistingConfigState({
          entry,
          status: "unknown",
          message: result.message,
        });
        return;
      }

      await enterAgent(entry.id, "replace");
    } finally {
      selectingRef.current = false;
      if (mounted.current) setCheckingAgentId(null);
    }
  };

  return (
    <section
      className="fy-first-use-guide"
      data-step={purpose ? "recommendations" : "purpose"}
      aria-label="首次使用引导"
      aria-busy={isPending}
    >
      <h1
        ref={headingRef}
        tabIndex={-1}
        data-fy-pointer-return={keyboardStep ? undefined : "true"}
      >
        {purpose ? "推荐你从这些软件开始" : "你主要想用 AI 做什么？"}
      </h1>
      {purpose ? (
        <div className="fy-first-use-recommendations">
          {recommendations.map(({ entry, reason, badge }) => (
            <article
              key={entry.id}
              className="fy-first-use-recommendation"
              data-agent-id={entry.id}
              aria-labelledby={`${guideId}-${entry.id}`}
            >
              <BrandIconFrame asset={getAgentBrand(entry.id)} size="detail" />
              <div className="fy-first-use-recommendation-content">
                <h2 id={`${guideId}-${entry.id}`}>{entry.displayName}</h2>
                <p className="fy-first-use-recommendation-reason">{reason}</p>
                <div
                  id={`${guideId}-${entry.id}-hint`}
                  className="fy-first-use-preset-hint"
                >
                  <span className="fy-first-use-preset-category">{badge}</span>
                  {purpose === "office" && recommendations.length === 1 && (
                    <span>可以从整理表格或起草会议纪要开始</span>
                  )}
                  {purpose === "coding" && (
                    <GuideInstallStatus agentId={entry.id} />
                  )}
                </div>
              </div>
              <div className="fy-first-use-recommendation-action">
                <Button
                  className={
                    recommendations.length === 1
                      ? "fy-first-use-entry-btn fy-control-button-primary"
                      : "fy-first-use-entry-btn"
                  }
                  aria-describedby={`${guideId}-${entry.id} ${guideId}-${entry.id}-hint`}
                  disabled={isPending || !visible}
                  onClick={(event) => {
                    originRef.current = event.currentTarget;
                    void handleSelectAgent(entry);
                  }}
                >
                  开始配置
                </Button>
              </div>
            </article>
          ))}
          {recommendations.length === 0 ? (
            <p>可在软件目录中查看全部软件。</p>
          ) : null}
        </div>
      ) : (
        <>
          <div
            className="fy-first-use-choices"
            role="group"
            aria-label="使用用途"
          >
            {GUIDE_PURPOSES.map((option) => (
              <PressableButton
                key={option.id}
                className="fy-first-use-choice"
                aria-label={option.label}
                disabled={isPending || !visible}
                onClick={(event) => {
                  setKeyboardStep(event.detail === 0);
                  setPurpose(option.id);
                }}
              >
                <strong>{option.label}</strong>
                <span>{option.description}</span>
              </PressableButton>
            ))}
          </div>
          <div
            className="fy-first-use-quick-goals"
            role="group"
            aria-label="从一个小目标开始"
          >
            <p className="fy-first-use-section-label">从一个小目标开始</p>
            <div className="fy-first-use-quick-goal-list">
              {entries.some((entry) => entry.id === "codex") ? (
                <PressableButton
                  className="fy-first-use-quick-goal"
                  aria-label="查看 Codex 配置"
                  disabled={isPending || !visible}
                  onClick={() =>
                    void handleQuickGoal("/agents?target=codex&section=models")
                  }
                >
                  <strong>查看 Codex 配置</strong>
                  <span>查看当前生效模型、认证状态与 Skills / MCP</span>
                </PressableButton>
              ) : null}
              <PressableButton
                className="fy-first-use-quick-goal"
                aria-label="同步已有 Skills 到其他工具"
                disabled={isPending || !visible}
                onClick={() => void handleQuickGoal("/skills")}
              >
                <strong>同步已有 Skills 到其他工具</strong>
                <span>将已安装的 Skills 快捷启用到多款 AI 软件</span>
              </PressableButton>
            </div>
          </div>
        </>
      )}
      {dismissal === "error" ? (
        <InlineNotice tone="error">暂时无法保存引导状态，请重试。</InlineNotice>
      ) : null}
      <footer className="fy-first-use-actions">
        <div className="fy-first-use-completion">
          {purpose ? (
            <Button
              disabled={isPending || !visible}
              onClick={(event) => {
                setKeyboardStep(event.detail === 0);
                setPurpose(null);
              }}
            >
              重新选择
            </Button>
          ) : null}
          <Button
            className={
              !purpose
                ? "fy-first-use-skip"
                : recommendations.length === 1
                  ? undefined
                  : "fy-control-button-primary"
            }
            disabled={isPending || !visible}
            onClick={() => void dismiss()}
          >
            {dismissal === "pending" ? "正在保存…" : "查看全部软件"}
          </Button>
        </div>
      </footer>

      <Dialog
        open={existingConfigState !== null}
        onOpenChange={(open) => {
          if (!open) setExistingConfigState(null);
        }}
        title={
          existingConfigState?.status === "unknown"
            ? `无法确认 ${existingConfigState?.entry.displayName ?? ""} 配置状态`
            : `确认 ${existingConfigState?.entry.displayName ?? ""} 配置方式`
        }
        originRef={originRef}
        actions={
          existingConfigState ? (
            <div className="fy-first-use-dialog-actions">
              <Button onClick={() => setExistingConfigState(null)}>取消</Button>
              {existingConfigState.status === "unknown" ? (
                <>
                  <Button
                    onClick={() => {
                      const entry = existingConfigState.entry;
                      setExistingConfigState(null);
                      void handleSelectAgent(entry);
                    }}
                  >
                    重试
                  </Button>
                  <Button
                    className="fy-control-button-primary"
                    onClick={() => {
                      const state = existingConfigState;
                      setExistingConfigState(null);
                      void enterAgent(state.entry.id, "inspect");
                    }}
                  >
                    进入软件详情查看
                  </Button>
                </>
              ) : (
                <>
                  <Button
                    onClick={() => {
                      const state = existingConfigState;
                      setExistingConfigState(null);
                      void enterAgent(state.entry.id, "replace", state.summary);
                    }}
                  >
                    替换现有配置
                  </Button>
                  <Button
                    className="fy-control-button-primary"
                    onClick={() => {
                      const state = existingConfigState;
                      setExistingConfigState(null);
                      void enterAgent(state.entry.id, "keep", state.summary);
                    }}
                  >
                    保留现有配置
                  </Button>
                </>
              )}
            </div>
          ) : undefined
        }
      >
        {existingConfigState ? (
          existingConfigState.status === "unknown" ? (
            <div className="fy-first-use-existing-config-content">
              <p>
                暂时无法读取 {existingConfigState.entry.displayName}{" "}
                的配置状态。
              </p>
              {existingConfigState.message ? (
                <p className="fy-first-use-keep-notice">
                  原因：{existingConfigState.message}
                </p>
              ) : null}
            </div>
          ) : (
            <div className="fy-first-use-existing-config-content">
              <p>
                已检测到 {existingConfigState.entry.displayName} 的现有配置
                {existingConfigState.summary
                  ? `（${existingConfigState.summary}）`
                  : ""}
                ，要保留还是重新配置？
              </p>
            </div>
          )
        ) : null}
      </Dialog>
    </section>
  );
}
