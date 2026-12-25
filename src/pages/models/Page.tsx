import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { ModelsOverview } from "./ModelsOverview";
import { getAgentBrand, type AgentIconId } from "../../shared/assets/agents";
import {
  agentReturnDescriptorFromManagementSearch,
  appendAgentReturnToPath,
} from "../../shared/features/agent-navigation";
import { useCompactFeatureLayout } from "../../shared/features/responsive";
import {
  isOfficialOnlyModelTarget,
  type BatchTargetOutcome,
} from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import {
  CatalogList,
  CatalogListItem,
  CatalogMasterDetail,
  CatalogRail,
} from "../../shared/ui/catalog";
import {
  usePersistentSearchParams,
  useStickyVisibleValue,
} from "../../shared/ui/usePersistentSearchParams";
import { useVisibleFocus } from "../../shared/ui/useVisibleFocus";
import {
  MODEL_TARGETS,
  parseExplicitModelTarget,
  type ModelTarget,
} from "./quickSetup";
import type { SaveCustomGatewayTemplateRequest } from "../../domain/configuration/presets/desktopPresetTemplates";
import type {
  BlockedModelTargetId,
  BlockedWriteMap,
  BlockedWriteRecord,
} from "./writeReceipts";
import {
  SingleSourceCreateDialog,
  SourceSetupDialog,
  consumeSourceSetupHandoff,
  enqueueSourceSetupHandoff,
  readSourceSetupToken,
  type SingleSourceOptions,
} from "./SourceSetupDialog";
import "./Page.css";

const OmpModelsPanel = lazy(() =>
  import("./OmpModelsPanel").then((mod) => ({ default: mod.OmpModelsPanel })),
);

const OpenCodeModelsPanel = lazy(() =>
  import("./OpenCodeModelsPanel").then((mod) => ({
    default: mod.OpenCodeModelsPanel,
  })),
);

const ProviderPanel = lazy(() =>
  import("./ProviderPanel").then((mod) => ({ default: mod.ProviderPanel })),
);

const QoderModelsPanel = lazy(() =>
  import("./QoderModelsPanel").then((mod) => ({
    default: mod.QoderModelsPanel,
  })),
);

const TraeModelsPanel = lazy(() =>
  import("./TraeModelsPanel").then((mod) => ({ default: mod.TraeModelsPanel })),
);

const WorkBuddyPanel = lazy(() =>
  import("./WorkBuddyPanel").then((mod) => ({ default: mod.WorkBuddyPanel })),
);

const PresetBatchDrawer = lazy(() =>
  import("./PresetBatchDrawer").then((mod) => ({
    default: mod.PresetBatchDrawer,
  })),
);

const TARGET_LABELS: Record<ModelTarget, string> = {
  qoderwork: "QoderWork CN",
  trae: "TRAE Work CN",
  workbuddy: "WorkBuddy",
  grokbuild: "Grok Build",
  codex: "Codex",
  claude: "Claude Code",
  opencode: "OpenCode",
  omp: "Oh My Pi (omp)",
};

const TARGET_ICON_IDS: Readonly<Record<ModelTarget, AgentIconId>> = {
  qoderwork: "qoderwork",
  trae: "trae-work",
  workbuddy: "workbuddy",
  grokbuild: "grokbuild",
  codex: "codex",
  claude: "claude-code",
  opencode: "opencode",
  omp: "omp",
};

function ModelsTargetPanel({
  target,
  active,
  blockedWrites,
  onPendingPlan,
  onBlockTarget,
  onRecoverTarget,
}: {
  target: ModelTarget;
  active: boolean;
  blockedWrites: BlockedWriteMap;
  onPendingPlan: (owner: BlockedWriteRecord, pending: boolean) => void;
  onBlockTarget: (
    app: BlockedModelTargetId,
    record?: Omit<BlockedWriteRecord, "target">,
  ) => void;
  onRecoverTarget: (app: BlockedModelTargetId) => void;
}) {
  // The panel owning a submitted plan can still observe it. A replacement
  // panel and the other configuration entry points must wait for its result.
  const [owner] = useState<BlockedWriteRecord | null>(() =>
    target === "codex" || target === "workbuddy"
      ? { target, outcome: "unknown" }
      : null,
  );
  const onPlanWriting = useCallback(
    (pending: boolean) => {
      if (owner) onPendingPlan(owner, pending);
    },
    [onPendingPlan, owner],
  );
  switch (target) {
    case "workbuddy":
      return (
        <WorkBuddyPanel
          active={active}
          writesBlocked={Boolean(
            blockedWrites.workbuddy && blockedWrites.workbuddy !== owner,
          )}
          blockedRecord={
            blockedWrites.workbuddy === owner
              ? undefined
              : blockedWrites.workbuddy
          }
          onPlanWriting={onPlanWriting}
          onBlockWrites={(record) => onBlockTarget("workbuddy", record)}
          onRecoverWrites={() => onRecoverTarget("workbuddy")}
        />
      );
    case "codex":
    case "claude":
    case "grokbuild":
      return (
        <ProviderPanel
          key={target}
          app={target}
          active={active}
          writesBlocked={Boolean(
            blockedWrites[target] && blockedWrites[target] !== owner,
          )}
          blockedRecord={
            blockedWrites[target] === owner ? undefined : blockedWrites[target]
          }
          onPlanWriting={onPlanWriting}
          onBlockWrites={(app, record) => onBlockTarget(app, record)}
          onRecoverWrites={(app) => onRecoverTarget(app)}
        />
      );
    case "qoderwork":
      return <QoderModelsPanel />;
    case "trae":
      return <TraeModelsPanel active={active} />;
    case "opencode":
      return (
        <OpenCodeModelsPanel
          active={active}
          writesBlocked={Boolean(blockedWrites.opencode)}
          blockedRecord={blockedWrites.opencode}
          onBlockWrites={(record) => onBlockTarget("opencode", record)}
          onRecoverWrites={() => onRecoverTarget("opencode")}
        />
      );
    case "omp":
      return (
        <OmpModelsPanel
          active={active}
          writesBlocked={Boolean(blockedWrites.omp)}
          blockedRecord={blockedWrites.omp}
          onBlockWrites={(record) => onBlockTarget("omp", record)}
          onRecoverWrites={() => onRecoverTarget("omp")}
        />
      );
  }
}

export function ModelsPage() {
  const visibleFocus = useVisibleFocus();
  const pageMountedRef = useRef(true);
  useEffect(() => {
    pageMountedRef.current = true;
    return () => {
      pageMountedRef.current = false;
    };
  }, []);
  const location = useLocation();
  const navigate = useNavigate();
  const { visible, searchParams, setSearchParams } =
    usePersistentSearchParams();
  const [unconfirmedWrites, setBlockedWrites] = useState<BlockedWriteMap>({});
  const [pendingPlans, setPendingPlans] = useState<BlockedWriteMap>({});
  const blockedWrites = useMemo(
    () => ({ ...pendingPlans, ...unconfirmedWrites }),
    [pendingPlans, unconfirmedWrites],
  );
  const onPendingPlan = useCallback(
    (owner: BlockedWriteRecord, pending: boolean) => {
      if (!pageMountedRef.current) return;
      setPendingPlans((current) => {
        if (pending) return { ...current, [owner.target]: owner };
        if (current[owner.target] !== owner) return current;
        const next = { ...current };
        delete next[owner.target];
        return next;
      });
    },
    [],
  );
  const currentBlocksRef = useRef<BlockedWriteMap>({});
  const [unresolvedBatchOutcomes, setUnresolvedBatchOutcomes] = useState<
    BatchTargetOutcome[]
  >([]);
  const batchApplyingRef = useRef(false);
  const [singleSourceCreate, setSingleSourceCreate] = useState<
    (SingleSourceOptions & { key: string }) | null
  >(null);
  const singleSourceApplyingRef = useRef(false);
  const [sourceSetupOpen, setSourceSetupOpen] = useState(false);
  const sourceSetupOriginRef = useRef<HTMLElement | null>(null);
  const [batchDrawerOpen, setBatchDrawerOpen] = useState(false);
  const [batchDrawerSeed, setBatchDrawerSeed] = useState<{
    key: number;
    draft: Partial<SaveCustomGatewayTemplateRequest> | null;
    openTemplateEditor?: boolean;
    entryHint?: "api-key" | "gateway";
  }>({ key: 0, draft: null });
  const batchButtonOriginRef = useRef<HTMLElement | null>(null);
  const compactLayout = useCompactFeatureLayout();
  const rawTarget = searchParams.get("target");
  const target = useStickyVisibleValue(
    visible,
    parseExplicitModelTarget(rawTarget),
    "claude",
  );
  const targets = useMemo(() => MODEL_TARGETS, []);

  const blockTargets = useCallback((records: readonly BlockedWriteRecord[]) => {
    if (!pageMountedRef.current || records.length === 0) return;
    const next = { ...currentBlocksRef.current };
    for (const record of records) {
      const existing = next[record.target];
      // A late indeterminate reply must never downgrade known rollback damage.
      if (
        existing?.outcome === "rollback_failed" &&
        record.outcome === "unknown"
      )
        continue;
      next[record.target] = record;
    }
    currentBlocksRef.current = next;
    setBlockedWrites(next);
  }, []);

  const blockTarget = useCallback(
    (
      app: BlockedModelTargetId,
      record?: Omit<BlockedWriteRecord, "target">,
    ) => {
      blockTargets([
        {
          target: app,
          outcome: record?.outcome ?? "unknown",
          ...(record?.stage ? { stage: record.stage } : {}),
          ...(record?.reason ? { reason: record.reason } : {}),
          ...(record?.beforeRevision
            ? { beforeRevision: record.beforeRevision }
            : {}),
          ...(record?.paths ? { paths: record.paths } : {}),
        },
      ]);
    },
    [blockTargets],
  );

  const recoverTargets = useCallback(
    (recovered: readonly BlockedModelTargetId[]) => {
      if (!pageMountedRef.current || recovered.length === 0) return;
      const next = { ...currentBlocksRef.current };
      const matching = recovered.filter(
        (target) =>
          blockedWrites[target] && blockedWrites[target] === next[target],
      );
      if (!matching.length) return;
      for (const item of matching) delete next[item];
      currentBlocksRef.current = next;
      setBlockedWrites(next);
      setUnresolvedBatchOutcomes((current) =>
        current.filter((item) => !matching.includes(item.target)),
      );
    },
    [blockedWrites],
  );

  const recoverTarget = useCallback(
    (app: BlockedModelTargetId) => {
      recoverTargets([app]);
    },
    [recoverTargets],
  );

  const openSourceSetup = (origin: HTMLElement | null) => {
    sourceSetupOriginRef.current = origin;
    setSourceSetupOpen(true);
  };

  const openBatchDrawer = useCallback(
    (
      origin: HTMLElement | null,
      options?: {
        draft?: Partial<SaveCustomGatewayTemplateRequest> | null;
        openTemplateEditor?: boolean;
        entryHint?: "api-key" | "gateway";
      },
    ) => {
      if (batchApplyingRef.current) {
        setBatchDrawerOpen(true);
        return;
      }
      batchButtonOriginRef.current = origin;
      setBatchDrawerSeed((prev) => ({
        key: prev.key + 1,
        draft: options?.draft ?? null,
        openTemplateEditor: options?.openTemplateEditor ?? false,
        entryHint: options?.entryHint,
      }));
      setBatchDrawerOpen(true);
    },
    [],
  );

  const openSingleSource = useCallback((options: SingleSourceOptions) => {
    setSourceSetupOpen(false);
    if (singleSourceApplyingRef.current) return;
    setSingleSourceCreate({
      ...options,
      key: crypto.randomUUID().replace(/-/g, ""),
    });
  }, []);

  useEffect(() => {
    if (!visible) return;
    const token = readSourceSetupToken(location.state);
    if (token === null) return;
    // Consume only after the destination survives mounting and remains visible.
    let cancelled = false;
    queueMicrotask(() => {
      if (cancelled) return;
      const handoff = consumeSourceSetupHandoff(token, [
        "api-key-batch",
        "gateway-template",
        "single-source",
      ]);
      if (!handoff) return;
      if (handoff.kind === "single-source") {
        openSingleSource(handoff.options);
        return;
      }
      openBatchDrawer(sourceSetupOriginRef.current, {
        draft: null,
        openTemplateEditor: handoff.kind === "gateway-template",
        entryHint: handoff.kind === "gateway-template" ? "gateway" : "api-key",
      });
    });
    return () => {
      cancelled = true;
    };
  }, [location.state, openBatchDrawer, openSingleSource, visible]);

  const selectTarget = (candidate: ModelTarget) => {
    setSearchParams(
      (current) => {
        const next = new URLSearchParams(current);
        next.set("target", candidate);
        return next;
      },
      { replace: true },
    );
  };

  return (
    <div
      className="fy-feature-page fy-split-page fy-catalog-page fy-models-page"
      {...visibleFocus}
      data-testid="models-page"
      data-compact-layout={compactLayout ? "true" : "false"}
      aria-label="模型"
    >
      {!parseExplicitModelTarget(rawTarget) ? (
        <ModelsOverview
          labels={TARGET_LABELS}
          icons={TARGET_ICON_IDS}
          onSelect={selectTarget}
          onBatch={openBatchDrawer}
        />
      ) : (
        <header className="fy-models-page-heading">
          <Button
            className="fy-control-button-ghost"
            onClick={() => setSearchParams({})}
          >
            返回模型与账号
          </Button>
          <div className="fy-models-heading-actions">
            <Button onClick={(e) => openSourceSetup(e.currentTarget)}>
              新增来源
            </Button>
            <Button
              className="fy-control-button-primary"
              onClick={(e) => openBatchDrawer(e.currentTarget)}
            >
              一键配置主流大模型
            </Button>
          </div>
        </header>
      )}
      {compactLayout && parseExplicitModelTarget(rawTarget) ? (
        <div
          className="fy-models-compact-target-bar"
          data-testid="models-compact-target-bar"
        >
          <label
            className="fy-models-compact-target-label"
            htmlFor="models-compact-target-select"
          >
            选择应用
          </label>
          <select
            id="models-compact-target-select"
            aria-label="选择应用"
            className="fy-control-select fy-models-compact-target-select"
            value={target}
            onChange={(event) => {
              const nextTarget = parseExplicitModelTarget(event.target.value);
              if (nextTarget) selectTarget(nextTarget);
            }}
          >
            {targets.map((candidate) => (
              <option key={candidate} value={candidate}>
                {TARGET_LABELS[candidate]}
                {isOfficialOnlyModelTarget(candidate)
                  ? "（仅支持官方模型）"
                  : ""}
              </option>
            ))}
          </select>
        </div>
      ) : null}
      <SourceSetupDialog
        open={sourceSetupOpen}
        originRef={sourceSetupOriginRef}
        onOpenChange={setSourceSetupOpen}
        currentModelTarget={target}
        onOpenOfficialLogin={({ consumer, provider }) => {
          setSourceSetupOpen(false);
          const token = enqueueSourceSetupHandoff({
            kind: "official-login",
            consumer,
            provider,
          });
          const basePath = consumer
            ? `/connections/sources/auth?consumer=${encodeURIComponent(consumer)}&view=connections`
            : "/connections/sources/auth?view=accounts";
          const descriptor = agentReturnDescriptorFromManagementSearch(
            location.search,
          );
          navigate(
            descriptor
              ? appendAgentReturnToPath(basePath, descriptor)
              : basePath,
            { state: { sourceSetupToken: token } },
          );
        }}
        onOpenApiKeyBatch={() => {
          setSourceSetupOpen(false);
          openBatchDrawer(sourceSetupOriginRef.current, {
            draft: null,
            openTemplateEditor: false,
            entryHint: "api-key",
          });
        }}
        onOpenCustomGatewayTemplate={() => {
          setSourceSetupOpen(false);
          openBatchDrawer(sourceSetupOriginRef.current, {
            draft: null,
            openTemplateEditor: true,
            entryHint: "gateway",
          });
        }}
        onOpenSingleSourceCreate={openSingleSource}
        onOpenModelTarget={(nextTarget) => {
          setSourceSetupOpen(false);
          selectTarget(nextTarget);
        }}
        onOpenSoftwarePage={(destination) => {
          setSourceSetupOpen(false);
          navigate(destination);
        }}
      />
      {singleSourceCreate ? (
        <SingleSourceCreateDialog
          key={singleSourceCreate.key}
          open
          sessionKey={singleSourceCreate.key}
          target={singleSourceCreate.target}
          kind={singleSourceCreate.kind}
          originRef={sourceSetupOriginRef}
          blockedTargets={blockedWrites}
          onBlockTargets={blockTargets}
          onApplyingChange={(nextApplying) => {
            singleSourceApplyingRef.current = nextApplying;
          }}
          onOpenChange={(next) => {
            if (!next && singleSourceApplyingRef.current) return;
            if (!next) setSingleSourceCreate(null);
          }}
        />
      ) : null}
      {batchDrawerOpen ? (
        <Suspense fallback={null}>
          <PresetBatchDrawer
            key={batchDrawerSeed.key}
            open={batchDrawerOpen}
            originRef={batchButtonOriginRef}
            onOpenChange={(next) => {
              if (!next && batchApplyingRef.current) return;
              setBatchDrawerOpen(next);
            }}
            initialTemplateDraft={batchDrawerSeed.draft}
            initialOpenTemplateEditor={batchDrawerSeed.openTemplateEditor}
            sourceEntryHint={batchDrawerSeed.entryHint}
            blockedTargets={blockedWrites}
            initialUnresolvedOutcomes={unresolvedBatchOutcomes}
            onUnresolvedOutcomesChange={(nextOutcomes) => {
              if (!pageMountedRef.current) return;
              setUnresolvedBatchOutcomes([...nextOutcomes]);
            }}
            onApplyingChange={(nextApplying) => {
              batchApplyingRef.current = nextApplying;
            }}
            onBlockTargets={blockTargets}
            onRecoverTargets={recoverTargets}
          />
        </Suspense>
      ) : null}
      {parseExplicitModelTarget(rawTarget) && (
        <CatalogMasterDetail forceStacked={compactLayout}>
          <CatalogRail as="aside" ariaLabel="模型配置目标" title="选择应用">
            <CatalogList>
              {targets.map((candidate) => {
                const officialOnly = isOfficialOnlyModelTarget(candidate);
                return (
                  <CatalogListItem
                    key={candidate}
                    asset={getAgentBrand(TARGET_ICON_IDS[candidate])}
                    label={TARGET_LABELS[candidate]}
                    summary={officialOnly ? "仅支持官方模型" : undefined}
                    muted={officialOnly}
                    selected={candidate === target}
                    testId={`model-target-${candidate}`}
                    onSelect={() => selectTarget(candidate)}
                  />
                );
              })}
            </CatalogList>
          </CatalogRail>
          <div className="fy-models-target-stack">
            <Suspense key={target} fallback={null}>
              <ModelsTargetPanel
                target={target}
                active={visible}
                blockedWrites={blockedWrites}
                onPendingPlan={onPendingPlan}
                onBlockTarget={blockTarget}
                onRecoverTarget={recoverTarget}
              />
            </Suspense>
          </div>
        </CatalogMasterDetail>
      )}
    </div>
  );
}
