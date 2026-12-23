import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useLocation, useNavigate } from "react-router-dom";
import type { ProviderApiFormFill } from "../../shared/features/controls/ProviderApiFields";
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
import { ConfigPackButton } from "../../shared/features/config-pack-ui/ConfigPackButton";
import type { PortableProvider } from "../../domain/config-pack";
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

const ModelHealthDialog = lazy(() =>
  import("./ModelHealthDialog").then((mod) => ({
    default: mod.ModelHealthDialog,
  })),
);

const CredentialVaultDialog = lazy(() =>
  import("./CredentialVaultDialog").then((mod) => ({
    default: mod.CredentialVaultDialog,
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
  importedForm,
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
  importedForm: {
    app: "claude" | "codex";
    sequence: number;
    form: ProviderApiFormFill;
  } | null;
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
          key={`${target}:${importedForm?.app === target ? importedForm.sequence : 0}`}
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
          initialForm={
            importedForm?.app === target ? importedForm.form : undefined
          }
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
  const sourceSetupWideTriggerRef = useRef<HTMLButtonElement | null>(null);
  const sourceSetupCompactTriggerRef = useRef<HTMLButtonElement | null>(null);
  const [batchDrawerOpen, setBatchDrawerOpen] = useState(false);
  const [batchDrawerSeed, setBatchDrawerSeed] = useState<{
    key: number;
    draft: Partial<SaveCustomGatewayTemplateRequest> | null;
    openTemplateEditor?: boolean;
    entryHint?: "api-key" | "gateway";
  }>({ key: 0, draft: null });
  const batchButtonOriginRef = useRef<HTMLElement | null>(null);
  const [healthDialogOpen, setHealthDialogOpen] = useState(false);
  const healthButtonOriginRef = useRef<HTMLElement | null>(null);
  const [configPackOpen, setConfigPackOpen] = useState(false);
  const configPackOriginRef = useRef<HTMLElement | null>(null);
  const [vaultDialogOpen, setVaultDialogOpen] = useState(false);
  const [vaultDialogSession, setVaultDialogSession] = useState(0);
  const vaultButtonOriginRef = useRef<HTMLElement | null>(null);
  const batchWideTriggerRef = useRef<HTMLButtonElement | null>(null);
  const healthWideTriggerRef = useRef<HTMLButtonElement | null>(null);
  const configPackWideTriggerRef = useRef<HTMLButtonElement | null>(null);
  const vaultWideTriggerRef = useRef<HTMLButtonElement | null>(null);
  const compactLayout = useCompactFeatureLayout();
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const moreMenuRef = useRef<HTMLDivElement | null>(null);
  const moreMenuTriggerRef = useRef<HTMLButtonElement | null>(null);
  const moreMenuItemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const focusFirstMenuItemRef = useRef(false);
  useLayoutEffect(() => {
    if (moreMenuOpen && focusFirstMenuItemRef.current) {
      moreMenuItemRefs.current[0]?.focus();
    }
    focusFirstMenuItemRef.current = false;
  }, [moreMenuOpen]);
  const [importedForm, setImportedForm] = useState<{
    app: "claude" | "codex";
    sequence: number;
    form: ProviderApiFormFill;
  } | null>(null);
  const fillImportedForm = (provider: Readonly<PortableProvider>) => {
    setImportedForm((current) => ({
      app: provider.app,
      sequence: (current?.sequence ?? 0) + 1,
      form: {
        name: provider.name,
        connection: {
          baseUrl: provider.endpoint,
          modelId: provider.model,
          protocol: provider.wireApi ?? "anthropic",
        },
      },
    }));
    setSearchParams({ target: provider.app });
  };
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

  if (!compactLayout && moreMenuOpen) {
    setMoreMenuOpen(false);
  }

  useLayoutEffect(() => {
    sourceSetupOriginRef.current = compactLayout
      ? sourceSetupCompactTriggerRef.current
      : sourceSetupWideTriggerRef.current;
    batchButtonOriginRef.current = compactLayout
      ? moreMenuTriggerRef.current
      : batchWideTriggerRef.current;
    healthButtonOriginRef.current = compactLayout
      ? moreMenuTriggerRef.current
      : healthWideTriggerRef.current;
    configPackOriginRef.current = compactLayout
      ? moreMenuTriggerRef.current
      : configPackWideTriggerRef.current;
    vaultButtonOriginRef.current = compactLayout
      ? moreMenuTriggerRef.current
      : vaultWideTriggerRef.current;
  }, [compactLayout]);

  useEffect(() => {
    if (!moreMenuOpen) return;
    const handlePointerDown = (event: PointerEvent) => {
      if (!moreMenuRef.current?.contains(event.target as Node)) {
        setMoreMenuOpen(false);
      }
    };
    const handleFocusIn = (event: FocusEvent) => {
      if (!moreMenuRef.current?.contains(event.target as Node)) {
        setMoreMenuOpen(false);
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setMoreMenuOpen(false);
        moreMenuTriggerRef.current?.focus();
      }
    };
    document.addEventListener("pointerdown", handlePointerDown);
    document.addEventListener("focusin", handleFocusIn);
    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("pointerdown", handlePointerDown);
      document.removeEventListener("focusin", handleFocusIn);
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [moreMenuOpen]);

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

  const openHealthDialog = (origin: HTMLElement | null) => {
    healthButtonOriginRef.current = origin;
    setHealthDialogOpen(true);
  };

  const openConfigPack = (origin: HTMLElement | null) => {
    configPackOriginRef.current = origin;
    setConfigPackOpen(true);
  };

  const openVaultDialog = (origin: HTMLElement | null) => {
    vaultButtonOriginRef.current = origin;
    setVaultDialogSession((prev) => prev + 1);
    setVaultDialogOpen(true);
  };

  const selectTarget = (candidate: ModelTarget) => {
    if (importedForm && candidate !== importedForm.app) {
      setImportedForm(null);
    }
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
      <header className="fy-models-page-heading">
        <h1>模型管理</h1>
        {compactLayout ? (
          <div className="fy-models-compact-actions">
            <Button
              ref={sourceSetupCompactTriggerRef}
              className="fy-control-button-primary fy-models-compact-primary"
              onClick={(e) => openSourceSetup(e.currentTarget)}
            >
              新增来源
            </Button>
            <div className="fy-models-more-menu-wrap" ref={moreMenuRef}>
              <Button
                ref={moreMenuTriggerRef}
                className="fy-models-more-trigger"
                aria-haspopup="menu"
                aria-expanded={moreMenuOpen}
                aria-controls="models-more-actions-menu"
                onClick={() => setMoreMenuOpen((prev) => !prev)}
                onKeyDown={(event) => {
                  if (event.key === "ArrowDown") {
                    event.preventDefault();
                    if (moreMenuOpen) {
                      moreMenuItemRefs.current[0]?.focus();
                    } else {
                      focusFirstMenuItemRef.current = true;
                      setMoreMenuOpen(true);
                    }
                  }
                }}
              >
                更多 ▾
              </Button>
              {moreMenuOpen ? (
                <div
                  id="models-more-actions-menu"
                  role="menu"
                  aria-label="模型管理更多工具"
                  className="fy-models-more-menu"
                  onKeyDown={(event) => {
                    const items = moreMenuItemRefs.current.filter(
                      (node): node is HTMLButtonElement => node !== null,
                    );
                    if (items.length === 0) return;
                    const currentIndex = items.indexOf(
                      document.activeElement as HTMLButtonElement,
                    );
                    if (event.key === "ArrowDown") {
                      event.preventDefault();
                      items[
                        (currentIndex + 1 + items.length) % items.length
                      ]?.focus();
                    } else if (event.key === "ArrowUp") {
                      event.preventDefault();
                      items[
                        (currentIndex - 1 + items.length) % items.length
                      ]?.focus();
                    } else if (event.key === "Home") {
                      event.preventDefault();
                      items[0]?.focus();
                    } else if (event.key === "End") {
                      event.preventDefault();
                      items[items.length - 1]?.focus();
                    } else if (event.key === "Tab") {
                      moreMenuTriggerRef.current?.focus();
                      setMoreMenuOpen(false);
                    }
                  }}
                >
                  <button
                    ref={(node) => {
                      moreMenuItemRefs.current[0] = node;
                    }}
                    type="button"
                    role="menuitem"
                    tabIndex={-1}
                    className="fy-models-more-menu-item"
                    onClick={() => {
                      setMoreMenuOpen(false);
                      openBatchDrawer(moreMenuTriggerRef.current);
                    }}
                  >
                    一键配置主流大模型
                  </button>
                  <button
                    ref={(node) => {
                      moreMenuItemRefs.current[1] = node;
                    }}
                    type="button"
                    role="menuitem"
                    tabIndex={-1}
                    className="fy-models-more-menu-item"
                    onClick={() => {
                      setMoreMenuOpen(false);
                      openHealthDialog(moreMenuTriggerRef.current);
                    }}
                  >
                    全端体检与克隆
                  </button>
                  <button
                    ref={(node) => {
                      moreMenuItemRefs.current[2] = node;
                    }}
                    type="button"
                    role="menuitem"
                    tabIndex={-1}
                    className="fy-models-more-menu-item"
                    onClick={() => {
                      setMoreMenuOpen(false);
                      openConfigPack(moreMenuTriggerRef.current);
                    }}
                  >
                    导入 / 导出连接
                  </button>
                  <button
                    ref={(node) => {
                      moreMenuItemRefs.current[3] = node;
                    }}
                    type="button"
                    role="menuitem"
                    tabIndex={-1}
                    className="fy-models-more-menu-item"
                    onClick={() => {
                      setMoreMenuOpen(false);
                      openVaultDialog(moreMenuTriggerRef.current);
                    }}
                  >
                    加密凭据仓
                  </button>
                </div>
              ) : null}
            </div>
          </div>
        ) : (
          <div className="fy-models-heading-actions">
            <Button
              ref={sourceSetupWideTriggerRef}
              className="fy-control-button-primary"
              onClick={(e) => openSourceSetup(e.currentTarget)}
            >
              新增来源
            </Button>
            <Button
              ref={batchWideTriggerRef}
              onClick={(e) => openBatchDrawer(e.currentTarget)}
            >
              一键配置主流大模型
            </Button>
            <Button
              ref={healthWideTriggerRef}
              onClick={(e) => openHealthDialog(e.currentTarget)}
            >
              全端体检与克隆
            </Button>
            <Button
              ref={configPackWideTriggerRef}
              onClick={(e) => openConfigPack(e.currentTarget)}
            >
              导入 / 导出连接
            </Button>
            <Button
              ref={vaultWideTriggerRef}
              onClick={(e) => openVaultDialog(e.currentTarget)}
            >
              加密凭据仓
            </Button>
          </div>
        )}
      </header>
      <ConfigPackButton
        hideTrigger
        open={configPackOpen}
        onOpenChange={setConfigPackOpen}
        originRef={configPackOriginRef}
        onFillModelForm={fillImportedForm}
      />
      {compactLayout ? (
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
      {healthDialogOpen ? (
        <Suspense fallback={null}>
          <ModelHealthDialog
            open={healthDialogOpen}
            originRef={healthButtonOriginRef}
            onOpenChange={setHealthDialogOpen}
            blockedTargets={blockedWrites}
            onBlockTargets={blockTargets}
            onRecoverTargets={recoverTargets}
            onSaveAsTemplate={(draft) => {
              if (batchApplyingRef.current) return;
              setBatchDrawerSeed((prev) => ({ key: prev.key + 1, draft }));
              setBatchDrawerOpen(true);
            }}
          />
        </Suspense>
      ) : null}
      {vaultDialogOpen ? (
        <Suspense fallback={null}>
          <CredentialVaultDialog
            key={vaultDialogSession}
            open={vaultDialogOpen}
            originRef={vaultButtonOriginRef}
            onOpenChange={setVaultDialogOpen}
          />
        </Suspense>
      ) : null}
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
              key={importedForm?.app === target ? importedForm.sequence : 0}
              target={target}
              active={visible}
              blockedWrites={blockedWrites}
              onPendingPlan={onPendingPlan}
              onBlockTarget={blockTarget}
              onRecoverTarget={recoverTarget}
              importedForm={importedForm}
            />
          </Suspense>
        </div>
      </CatalogMasterDetail>
    </div>
  );
}
