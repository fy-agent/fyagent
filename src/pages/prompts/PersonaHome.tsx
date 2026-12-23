import {
  Fragment,
  isValidElement,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { ArchiveIcon } from "@phosphor-icons/react/dist/csr/Archive";
import { ArrowRightIcon } from "@phosphor-icons/react/dist/csr/ArrowRight";
import { ArrowsClockwiseIcon } from "@phosphor-icons/react/dist/csr/ArrowsClockwise";
import { BookOpenIcon } from "@phosphor-icons/react/dist/csr/BookOpen";
import { CaretDownIcon } from "@phosphor-icons/react/dist/csr/CaretDown";
import { CaretRightIcon } from "@phosphor-icons/react/dist/csr/CaretRight";
import { CaretUpIcon } from "@phosphor-icons/react/dist/csr/CaretUp";
import { CheckCircleIcon } from "@phosphor-icons/react/dist/csr/CheckCircle";
import { CheckSquareIcon } from "@phosphor-icons/react/dist/csr/CheckSquare";
import { CompassIcon } from "@phosphor-icons/react/dist/csr/Compass";
import { DotsThreeIcon } from "@phosphor-icons/react/dist/csr/DotsThree";
import { FileTextIcon } from "@phosphor-icons/react/dist/csr/FileText";
import { FolderOpenIcon } from "@phosphor-icons/react/dist/csr/FolderOpen";
import { FunnelIcon } from "@phosphor-icons/react/dist/csr/Funnel";
import { GitDiffIcon } from "@phosphor-icons/react/dist/csr/GitDiff";
import { LockIcon } from "@phosphor-icons/react/dist/csr/Lock";
import { MagnifyingGlassIcon } from "@phosphor-icons/react/dist/csr/MagnifyingGlass";
import { PlugsIcon } from "@phosphor-icons/react/dist/csr/Plugs";
import { PlusIcon } from "@phosphor-icons/react/dist/csr/Plus";
import { PuzzlePieceIcon } from "@phosphor-icons/react/dist/csr/PuzzlePiece";
import { SidebarSimpleIcon } from "@phosphor-icons/react/dist/csr/SidebarSimple";
import { SparkleIcon } from "@phosphor-icons/react/dist/csr/Sparkle";
import { StackIcon } from "@phosphor-icons/react/dist/csr/Stack";
import { TrayIcon } from "@phosphor-icons/react/dist/csr/Tray";
import { UserIcon } from "@phosphor-icons/react/dist/csr/User";
import { WarningCircleIcon } from "@phosphor-icons/react/dist/csr/WarningCircle";
import { WrenchIcon } from "@phosphor-icons/react/dist/csr/Wrench";
import { XIcon } from "@phosphor-icons/react/dist/csr/X";

import { agentIconById } from "../../shared/assets/agents";
import { promptAppIconById } from "../../shared/assets/apps";
import { classNames } from "../../shared/design-system/classNames";
import { PERSONA_SCOPE_LABELS } from "../../shared/features/persona";
import { Button } from "../../shared/ui/Button";
import { Checkbox } from "../../shared/ui/Checkbox";
import { Dialog } from "../../shared/ui/Dialog";
import { captureDialogOrigin } from "../../shared/ui/dialogOrigin";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { Spinner } from "../../shared/ui/primitives";
import { useDialogState } from "../../shared/ui/useDialogState";
import mascotUrl from "./g10-guide.webp";
import type {
  CatalogEntry,
  CatalogKind,
  CatalogMode,
  PersonaHomeProps,
} from "./persona-catalog";

import "./persona-home.css";

type CatalogState = CatalogEntry["state"];
type EntryScope = CatalogEntry["scope"];
type NavView = "all" | CatalogKind | CatalogState;
type UsageFilter = "all" | CatalogMode;
type IconComponent = typeof StackIcon;

interface BrandMeta {
  readonly key: string;
  readonly label: string;
  readonly iconUrl: string;
  readonly invertInDark?: boolean;
}

const BRAND_DIRECTORY: Readonly<Record<string, BrandMeta>> = {
  codex: {
    key: "codex",
    label: "Codex",
    iconUrl: agentIconById.codex,
    invertInDark: true,
  },
  opencode: {
    key: "opencode",
    label: "OpenCode",
    iconUrl: agentIconById.opencode,
    invertInDark: true,
  },
  omp: {
    key: "omp",
    label: "Oh My Pi (omp)",
    iconUrl: agentIconById.omp,
    invertInDark: true,
  },
  claude: {
    key: "claude",
    label: "Claude Code",
    iconUrl: agentIconById["claude-code"],
  },
  "claude-code": {
    key: "claude-code",
    label: "Claude Code",
    iconUrl: agentIconById["claude-code"],
  },
  gemini: {
    key: "gemini",
    label: "Gemini",
    iconUrl: promptAppIconById.gemini,
  },
  grokbuild: {
    key: "grokbuild",
    label: "Grok Build",
    iconUrl: agentIconById.grokbuild,
    invertInDark: true,
  },
  grok: {
    key: "grok",
    label: "Grok Build",
    iconUrl: agentIconById.grokbuild,
    invertInDark: true,
  },
  openclaw: {
    key: "openclaw",
    label: "OpenClaw",
    iconUrl: promptAppIconById.openclaw,
  },
  hermes: {
    key: "hermes",
    label: "Hermes",
    iconUrl: promptAppIconById.hermes,
  },
  workbuddy: {
    key: "workbuddy",
    label: "WorkBuddy",
    iconUrl: agentIconById.workbuddy,
  },
  qoderwork: {
    key: "qoderwork",
    label: "QoderWork",
    iconUrl: agentIconById.qoderwork,
  },
  "trae-work": {
    key: "trae-work",
    label: "Trae Work",
    iconUrl: agentIconById["trae-work"],
  },
};

const KIND_ITEMS: ReadonlyArray<{
  readonly id: CatalogKind;
  readonly label: string;
  readonly icon: IconComponent;
}> = [
  { id: "instruction", label: "指令", icon: FileTextIcon },
  { id: "role", label: "角色设定", icon: UserIcon },
  { id: "method", label: "工作方式", icon: CompassIcon },
  { id: "rule", label: "项目规则", icon: FolderOpenIcon },
  { id: "memory", label: "长期记忆", icon: BookOpenIcon },
  { id: "skill", label: "技能", icon: PuzzlePieceIcon },
  { id: "tool", label: "工具", icon: WrenchIcon },
];

const STATE_ITEMS: ReadonlyArray<{
  readonly id: CatalogState;
  readonly label: string;
  readonly icon: IconComponent;
}> = [
  { id: "review", label: "待核对", icon: GitDiffIcon },
  { id: "kept", label: "已保留", icon: CheckCircleIcon },
  { id: "assigned", label: "已分配", icon: PlugsIcon },
  { id: "shelved", label: "已搁置", icon: ArchiveIcon },
];

const KIND_LABELS: Readonly<Record<CatalogKind, string>> = {
  instruction: "指令",
  role: "角色设定",
  method: "工作方式",
  rule: "项目规则",
  memory: "长期记忆",
  skill: "技能",
  tool: "工具",
};

const STATE_LABELS: Readonly<Record<CatalogState, string>> = {
  review: "待核对",
  kept: "已保留",
  assigned: "已分配",
  shelved: "已搁置",
};

const SCOPE_LABELS: Readonly<Record<EntryScope, string>> = {
  personal: PERSONA_SCOPE_LABELS.personal,
  project: PERSONA_SCOPE_LABELS.project,
  shared: "共享",
};

const SCOPE_ORDER: readonly EntryScope[] = ["personal", "project", "shared"];

const USAGE_ITEMS: ReadonlyArray<{
  readonly id: UsageFilter;
  readonly label: string;
}> = [
  { id: "all", label: "全部" },
  { id: "always", label: "始终使用" },
  { id: "conditional", label: "按需使用" },
  { id: "manual", label: "主动选择" },
];

const USAGE_LABELS: Readonly<Record<CatalogMode, string>> = {
  always: "始终使用",
  conditional: "按需使用",
  manual: "主动选择",
};

const USAGE_HINTS: Readonly<Record<CatalogMode, string>> = {
  always: "写入后可在接收软件的新会话中检查效果。",
  conditional: "点开一条，看什么时候用、什么时候跳过。由接收方判断当前任务。",
  manual: "明确选用才处理。技能安装与工具授权由原软件完成。",
};

const VIEW_LABELS: Readonly<Record<NavView, string>> = {
  all: "全部内容",
  ...KIND_LABELS,
  ...STATE_LABELS,
};

function isCatalogKind(view: NavView): view is CatalogKind {
  return view in KIND_LABELS;
}

function isCatalogState(view: NavView): view is CatalogState {
  return view in STATE_LABELS;
}

function resolveBrand(token: string): BrandMeta | null {
  const normalized = token.trim().toLowerCase();
  if (!normalized) return null;
  if (Object.prototype.hasOwnProperty.call(BRAND_DIRECTORY, normalized)) {
    return BRAND_DIRECTORY[normalized];
  }
  const compact = normalized.replace(/[\s_]+/g, "-");
  if (Object.prototype.hasOwnProperty.call(BRAND_DIRECTORY, compact)) {
    return BRAND_DIRECTORY[compact];
  }
  if (normalized.startsWith("prompt:")) {
    return resolveBrand(normalized.slice("prompt:".length));
  }
  return null;
}

function formatTargetLabel(target: string): string {
  return resolveBrand(target)?.label ?? target;
}

function formatSourceLabel(source: string): string {
  const trimmed = source.trim();
  if (!trimmed) return "本机来源";
  if (trimmed === "manual") return "手动创建";
  if (trimmed === "memory") return "长期记忆";
  if (trimmed === "persona") return "数字人格";
  if (trimmed.startsWith("prompt:")) {
    const app = trimmed.slice("prompt:".length).trim();
    const brand = resolveBrand(app);
    return brand ? `${brand.label} 提示词` : "已有提示词";
  }
  const direct = resolveBrand(trimmed);
  return direct ? direct.label : trimmed;
}

function extractEntryBrands(entry: CatalogEntry): BrandMeta[] {
  const seen = new Set<string>();
  const brands: BrandMeta[] = [];
  const push = (token: string) => {
    const brand = resolveBrand(token);
    if (!brand || seen.has(brand.label)) return;
    seen.add(brand.label);
    brands.push(brand);
  };
  for (const target of entry.targets) {
    push(target);
  }
  push(entry.source);
  return brands.slice(0, 3);
}

function matchesView(entry: CatalogEntry, view: NavView): boolean {
  if (view === "all") return true;
  if (isCatalogKind(view)) return entry.kind === view;
  return entry.state === view;
}

function matchesScopeFilter(entry: CatalogEntry, scopeFilter: string): boolean {
  if (!scopeFilter) return true;
  if (scopeFilter.startsWith("scope:")) {
    return entry.scope === scopeFilter.slice("scope:".length);
  }
  if (scopeFilter.startsWith("source:")) {
    return entry.source === scopeFilter.slice("source:".length);
  }
  if (scopeFilter.startsWith("target:")) {
    return entry.targets.includes(scopeFilter.slice("target:".length));
  }
  return true;
}

function matchesSearch(entry: CatalogEntry, rawQuery: string): boolean {
  const query = rawQuery.trim().toLowerCase();
  if (!query) return true;
  const fields = [
    entry.id,
    entry.title,
    entry.body,
    entry.source,
    formatSourceLabel(entry.source),
    KIND_LABELS[entry.kind],
    SCOPE_LABELS[entry.scope],
    USAGE_LABELS[entry.usage],
    STATE_LABELS[entry.state],
    entry.condition ?? "",
    ...entry.targets,
    ...entry.targets.map(formatTargetLabel),
  ];
  return fields.some((field) => field.toLowerCase().includes(query));
}

function flattenReactNodes(
  node: ReactNode,
  out: ReactNode[] = [],
): ReactNode[] {
  if (node === null || node === undefined || typeof node === "boolean") {
    return out;
  }
  if (Array.isArray(node)) {
    for (const item of node) {
      flattenReactNodes(item, out);
    }
    return out;
  }
  if (
    isValidElement<{ children?: ReactNode }>(node) &&
    node.type === Fragment
  ) {
    flattenReactNodes(node.props.children, out);
    return out;
  }
  out.push(node);
  return out;
}

interface PartitionedActions {
  readonly inline: ReactNode;
  readonly overflow: ReactNode;
  readonly overflowCount: number;
  readonly moveWholeToExpanded: boolean;
}

function partitionActions(actions: ReactNode): PartitionedActions {
  const nodes = flattenReactNodes(actions);
  if (nodes.length === 0) {
    return {
      inline: null,
      overflow: null,
      overflowCount: 0,
      moveWholeToExpanded: false,
    };
  }
  if (nodes.length > 2) {
    return {
      inline: nodes[0],
      overflow: nodes.slice(1),
      overflowCount: nodes.length - 1,
      moveWholeToExpanded: false,
    };
  }
  if (nodes.length === 1) {
    const single = nodes[0];
    if (
      isValidElement<{ children?: ReactNode }>(single) &&
      typeof single.type === "string" &&
      single.type !== "button" &&
      single.type !== "a"
    ) {
      const innerCount = flattenReactNodes(single.props.children).length;
      if (innerCount > 2) {
        return {
          inline: single,
          overflow: null,
          overflowCount: 0,
          moveWholeToExpanded: true,
        };
      }
    }
  }
  return {
    inline: actions,
    overflow: null,
    overflowCount: 0,
    moveWholeToExpanded: false,
  };
}

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
}

function SkyBackdrop() {
  const gradientId = useId();
  return (
    <div className="fy-ph-sky" aria-hidden="true">
      <svg
        className="fy-ph-sky-svg"
        viewBox="0 0 320 160"
        preserveAspectRatio="xMaxYMid slice"
        fill="none"
      >
        <defs>
          <radialGradient
            id={gradientId}
            cx="78%"
            cy="24%"
            r="68%"
            gradientUnits="objectBoundingBox"
          >
            <stop offset="0%" stopColor="#ffffff" stopOpacity="0.92" />
            <stop offset="55%" stopColor="#dff0ff" stopOpacity="0.45" />
            <stop offset="100%" stopColor="#b8dcff" stopOpacity="0" />
          </radialGradient>
        </defs>
        <rect width="320" height="160" fill={`url(#${gradientId})`} />
        <path
          d="M-24 118C34 92 92 126 154 102C212 80 264 96 340 72V168H-24V118Z"
          fill="#ffffff"
          fillOpacity="0.46"
        />
        <path
          d="M12 42C72 22 128 52 192 34C238 21 282 28 332 14"
          stroke="#ffffff"
          strokeOpacity="0.65"
          strokeWidth="1.5"
        />
        <circle cx="52" cy="28" r="2.2" fill="#ffffff" fillOpacity="0.85" />
        <circle cx="118" cy="18" r="1.5" fill="#ffffff" fillOpacity="0.7" />
        <circle cx="164" cy="46" r="1.8" fill="#ffffff" fillOpacity="0.72" />
      </svg>
    </div>
  );
}

interface RailContentProps {
  readonly view: NavView;
  readonly counts: Readonly<Record<NavView, number>>;
  readonly inDrawer?: boolean;
  readonly onSelectView: (next: NavView) => void;
  readonly onOpenGuide: (trigger: HTMLElement) => void;
}

function RailContent({
  view,
  counts,
  inDrawer = false,
  onSelectView,
  onOpenGuide,
}: RailContentProps) {
  const renderNavRow = (
    id: NavView,
    label: string,
    Icon: IconComponent,
    count: number,
  ) => (
    <button
      key={id}
      type="button"
      className="fy-ph-railrow"
      data-view={id}
      aria-current={view === id ? "page" : undefined}
      onClick={() => onSelectView(id)}
    >
      <Icon size={17} className="fy-ph-railrow-icon" aria-hidden={true} />
      <span className="fy-ph-railrow-label">{label}</span>
      <span
        className="fy-ph-railrow-count"
        data-zero={count === 0 ? "true" : "false"}
      >
        {count}
      </span>
    </button>
  );

  return (
    <aside
      className={classNames(
        "fy-ph-rail",
        inDrawer ? "fy-ph-rail-in-drawer" : "fy-ph-rail-desktop",
      )}
      aria-label="数字人格导航"
    >
      <div className="fy-ph-railart">
        <SkyBackdrop />
        <div className="fy-ph-railart-copy">
          <h2 className="fy-ph-railart-title">芙柚</h2>
          <button
            type="button"
            className="fy-ph-link fy-ph-guide-link"
            onClick={(event) => onOpenGuide(event.currentTarget)}
          >
            整理依据
            <CaretRightIcon size={13} aria-hidden={true} />
          </button>
        </div>
        <img className="fy-ph-mascot" src={mascotUrl} alt="" />
      </div>

      <nav className="fy-ph-railgroup" aria-label="内容分类">
        {renderNavRow("all", "全部内容", StackIcon, counts.all)}
        {KIND_ITEMS.map((item) =>
          renderNavRow(item.id, item.label, item.icon, counts[item.id]),
        )}
      </nav>

      <nav className="fy-ph-railgroup" aria-label="处理状态">
        {STATE_ITEMS.map((item) =>
          renderNavRow(item.id, item.label, item.icon, counts[item.id]),
        )}
      </nav>

      <div className="fy-ph-railbottom">
        <LockIcon size={14} aria-hidden={true} />
        <span>仅在本机统一管理</span>
      </div>
    </aside>
  );
}

interface EntryRowProps {
  readonly entry: CatalogEntry;
  readonly view: NavView;
  readonly multi: boolean;
  readonly expanded: boolean;
  readonly picked: boolean;
  readonly canPick: boolean;
  readonly lockedScope: EntryScope | null;
  readonly onToggleExpand: () => void;
  readonly onTogglePick: () => void;
}

function EntryRow({
  entry,
  view,
  multi,
  expanded,
  picked,
  canPick,
  lockedScope,
  onToggleExpand,
  onTogglePick,
}: EntryRowProps) {
  const brands = useMemo(() => extractEntryBrands(entry), [entry]);
  const partitioned = useMemo(
    () => partitionActions(entry.actions),
    [entry.actions],
  );

  const trimmedTitle = entry.title.trim();
  const trimmedBody = entry.body.trim();
  const headline = trimmedTitle || trimmedBody || entry.id;
  const hasDistinctBody =
    trimmedBody.length > 0 && trimmedBody !== trimmedTitle;
  const targetSummary =
    entry.targets.length === 0
      ? ""
      : entry.targets.length <= 2
        ? `已分配 ${entry.targets.map(formatTargetLabel).join("、")}`
        : `已分配 ${entry.targets.length} 款`;

  const metaParts = [
    formatSourceLabel(entry.source),
    view === entry.kind ? "" : KIND_LABELS[entry.kind],
    SCOPE_LABELS[entry.scope],
    USAGE_LABELS[entry.usage],
    targetSummary,
  ].filter(Boolean);

  const showStateTag =
    (entry.state === "review" && view !== "review") ||
    (entry.state === "shelved" && view !== "shelved");

  const scopeMismatch =
    entry.selectable === true &&
    lockedScope !== null &&
    entry.scope !== lockedScope;

  const checkboxTitle = !entry.selectable
    ? "该条目不支持批量分配"
    : scopeMismatch
      ? `仅可同时选择「${SCOPE_LABELS[lockedScope]}」范围的条目`
      : `选择 ${headline}`;

  const renderInlineActions =
    !multi &&
    (partitioned.inline !== null || partitioned.overflowCount > 0) &&
    !(expanded && partitioned.moveWholeToExpanded);

  const renderExpandedActions =
    !multi &&
    expanded &&
    (partitioned.overflow !== null || partitioned.moveWholeToExpanded);

  return (
    <div
      className="fy-ph-entry"
      data-entry-id={entry.id}
      data-scope={entry.scope}
      data-expanded={expanded ? "true" : "false"}
      data-picked={picked ? "true" : "false"}
    >
      <div className="fy-ph-line" data-multi={multi ? "true" : "false"}>
        {multi && (
          <div className="fy-ph-check-wrap" title={checkboxTitle}>
            {entry.selectable ? (
              <Checkbox
                checked={picked}
                disabled={!canPick}
                aria-label={`选择 ${headline}`}
                onCheckedChange={onTogglePick}
              />
            ) : (
              <span
                className="fy-ph-check-locked"
                aria-hidden="true"
                title="该条目不支持多选，请单独操作"
              />
            )}
          </div>
        )}

        <button
          type="button"
          className="fy-ph-summary"
          aria-expanded={expanded}
          onClick={() => {
            if (multi && canPick) {
              onTogglePick();
            } else {
              onToggleExpand();
            }
          }}
        >
          <span className="fy-ph-meta">
            {brands.length > 0 && (
              <span className="fy-ph-marks" aria-hidden="true">
                {brands.map((brand) => (
                  <img
                    key={brand.key}
                    src={brand.iconUrl}
                    alt=""
                    className={classNames(
                      "fy-ph-brand",
                      brand.invertInDark && "fy-ph-brand-invert",
                    )}
                  />
                ))}
              </span>
            )}
            <span className="fy-ph-metalabel">{metaParts.join(" · ")}</span>
            {showStateTag && (
              <span className="fy-ph-state-tag" data-state={entry.state}>
                {STATE_LABELS[entry.state]}
              </span>
            )}
            {expanded ? (
              <CaretUpIcon
                size={14}
                className="fy-ph-chevron"
                aria-hidden={true}
              />
            ) : (
              <CaretDownIcon
                size={14}
                className="fy-ph-chevron"
                aria-hidden={true}
              />
            )}
          </span>

          <span className="fy-ph-title">{headline}</span>

          {!expanded && hasDistinctBody && (
            <span className="fy-ph-preview">{trimmedBody}</span>
          )}
        </button>

        {renderInlineActions && (
          <div
            className="fy-ph-acts"
            onClick={(event) => event.stopPropagation()}
          >
            {partitioned.inline}
            {(partitioned.overflowCount > 0 ||
              partitioned.moveWholeToExpanded) && (
              <button
                type="button"
                className="fy-ph-iconbtn"
                aria-expanded={expanded}
                aria-label={
                  expanded
                    ? `收起 ${headline} 详情与操作`
                    : `展开 ${headline} 更多操作与详情`
                }
                title={
                  expanded
                    ? "收起详情"
                    : partitioned.overflowCount > 0
                      ? `展开其余 ${partitioned.overflowCount} 项操作与详情`
                      : "展开查看完整操作与详情"
                }
                onClick={onToggleExpand}
              >
                <DotsThreeIcon size={18} aria-hidden={true} />
              </button>
            )}
          </div>
        )}
      </div>

      {expanded && (
        <div className="fy-ph-more">
          {hasDistinctBody && <p className="fy-ph-more-body">{entry.body}</p>}

          <dl className="fy-ph-fit">
            <dt>使用方式</dt>
            <dd>{USAGE_LABELS[entry.usage]}</dd>
            {entry.condition && (
              <>
                <dt>适用条件</dt>
                <dd>{entry.condition}</dd>
              </>
            )}
            <dt>适用范围</dt>
            <dd>{SCOPE_LABELS[entry.scope]}</dd>
            <dt>当前状态</dt>
            <dd>{STATE_LABELS[entry.state]}</dd>
            <dt>数据来源</dt>
            <dd>{formatSourceLabel(entry.source)}</dd>
            {entry.targets.length > 0 && (
              <>
                <dt>已分配至</dt>
                <dd>
                  <span className="fy-ph-target-list">
                    {entry.targets.map((target) => {
                      const brand = resolveBrand(target);
                      return (
                        <span key={target} className="fy-ph-target-chip">
                          {brand && (
                            <img
                              src={brand.iconUrl}
                              alt=""
                              aria-hidden="true"
                              className={classNames(
                                "fy-ph-brand",
                                brand.invertInDark && "fy-ph-brand-invert",
                              )}
                            />
                          )}
                          <span>{formatTargetLabel(target)}</span>
                        </span>
                      );
                    })}
                  </span>
                </dd>
              </>
            )}
          </dl>

          {entry.detail !== undefined && entry.detail !== null && (
            <div className="fy-ph-detail">{entry.detail}</div>
          )}

          {renderExpandedActions && (
            <div
              className="fy-ph-more-actions"
              onClick={(event) => event.stopPropagation()}
            >
              {partitioned.moveWholeToExpanded
                ? partitioned.inline
                : partitioned.overflow}
            </div>
          )}

          <div className="fy-ph-fine">
            {entry.id} · {KIND_LABELS[entry.kind]} · {SCOPE_LABELS[entry.scope]}
          </div>
        </div>
      )}
    </div>
  );
}

export function PersonaHome({
  entries,
  loading,
  error,
  toolbar,
  overlay,
  onRefresh,
  onNew,
  onAssign,
  busy,
}: PersonaHomeProps) {
  const visible = usePersistentVisibility();
  const [view, setView] = useState<NavView>("all");
  const [query, setQuery] = useState("");
  const [scopeFilter, setScopeFilter] = useState("");
  const [usageFilter, setUsageFilter] = useState<UsageFilter>("all");
  const [multi, setMulti] = useState(false);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({});
  const [guideOpen, setGuideOpen, guideDialogKey] = useDialogState<true>();
  const [drawerOpen, setDrawerOpen, drawerDialogKey] = useDialogState<true>();

  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const guideOriginRef = useRef<HTMLElement | null>(null);
  const drawerOriginRef = useRef<HTMLElement | null>(null);

  const counts = useMemo<Record<NavView, number>>(() => {
    const next: Record<NavView, number> = {
      all: entries.length,
      instruction: 0,
      role: 0,
      method: 0,
      rule: 0,
      memory: 0,
      skill: 0,
      tool: 0,
      review: 0,
      kept: 0,
      assigned: 0,
      shelved: 0,
    };
    for (const entry of entries) {
      next[entry.kind] += 1;
      next[entry.state] += 1;
    }
    return next;
  }, [entries]);

  const baseEntries = useMemo(
    () => entries.filter((entry) => matchesView(entry, view)),
    [entries, view],
  );

  const filterOptions = useMemo(() => {
    const scopeCounts: Record<EntryScope, number> = {
      personal: 0,
      project: 0,
      shared: 0,
    };
    const sourceCounts = new Map<string, number>();
    const targetCounts = new Map<string, number>();

    for (const entry of baseEntries) {
      scopeCounts[entry.scope] += 1;
      sourceCounts.set(entry.source, (sourceCounts.get(entry.source) ?? 0) + 1);
      for (const target of entry.targets) {
        targetCounts.set(target, (targetCounts.get(target) ?? 0) + 1);
      }
    }

    const sources = Array.from(sourceCounts.entries()).map(([raw, count]) => ({
      value: `source:${raw}`,
      label: formatSourceLabel(raw),
      count,
    }));
    const targets = Array.from(targetCounts.entries()).map(([raw, count]) => ({
      value: `target:${raw}`,
      label: formatTargetLabel(raw),
      count,
    }));

    return { scopeCounts, sources, targets };
  }, [baseEntries]);

  const effectiveScopeFilter = useMemo(() => {
    if (!scopeFilter) return "";
    if (scopeFilter.startsWith("scope:")) {
      const key = scopeFilter.slice("scope:".length);
      return SCOPE_ORDER.includes(key as EntryScope) ? scopeFilter : "";
    }
    if (
      filterOptions.sources.some((option) => option.value === scopeFilter) ||
      filterOptions.targets.some((option) => option.value === scopeFilter)
    ) {
      return scopeFilter;
    }
    return "";
  }, [scopeFilter, filterOptions]);

  const scopedAndSearched = useMemo(
    () =>
      baseEntries.filter(
        (entry) =>
          matchesScopeFilter(entry, effectiveScopeFilter) &&
          matchesSearch(entry, query),
      ),
    [baseEntries, effectiveScopeFilter, query],
  );

  const usageCounts = useMemo<Record<UsageFilter, number>>(() => {
    const next: Record<UsageFilter, number> = {
      all: scopedAndSearched.length,
      always: 0,
      conditional: 0,
      manual: 0,
    };
    for (const entry of scopedAndSearched) {
      next[entry.usage] += 1;
    }
    return next;
  }, [scopedAndSearched]);

  const visibleEntries = useMemo(
    () =>
      usageFilter === "all"
        ? scopedAndSearched
        : scopedAndSearched.filter((entry) => entry.usage === usageFilter),
    [scopedAndSearched, usageFilter],
  );

  const selectableEntries = useMemo(
    () => visibleEntries.filter((entry) => entry.selectable === true),
    [visibleEntries],
  );

  const selectableById = useMemo(
    () => new Map(selectableEntries.map((entry) => [entry.id, entry])),
    [selectableEntries],
  );

  const { activeSelectedIds, lockedScope } = useMemo(() => {
    let scope: EntryScope | null = null;
    const valid: string[] = [];
    for (const id of selectedIds) {
      const entry = selectableById.get(id);
      if (!entry) continue;
      if (scope === null) {
        scope = entry.scope;
      }
      if (entry.scope === scope) {
        valid.push(id);
      }
    }
    return { activeSelectedIds: valid, lockedScope: scope };
  }, [selectedIds, selectableById]);

  const distinctSelectableScopes = useMemo(() => {
    const scopes = new Set<EntryScope>();
    for (const entry of selectableEntries) {
      scopes.add(entry.scope);
    }
    return Array.from(scopes);
  }, [selectableEntries]);

  const selectAllScope: EntryScope | null =
    lockedScope ?? selectableEntries[0]?.scope ?? null;

  const selectAllEligible = useMemo(
    () =>
      selectAllScope === null
        ? []
        : selectableEntries.filter((entry) => entry.scope === selectAllScope),
    [selectableEntries, selectAllScope],
  );

  const allInScopeSelected =
    selectAllEligible.length > 0 &&
    activeSelectedIds.length === selectAllEligible.length;
  const partiallySelected =
    activeSelectedIds.length > 0 &&
    activeSelectedIds.length < selectAllEligible.length;

  useLayoutEffect(() => {
    const scroller = scrollRef.current;
    if (scroller && typeof scroller.scrollTo === "function") {
      scroller.scrollTo({ top: 0 });
    }
  }, [view, query, effectiveScopeFilter, usageFilter, multi]);

  useEffect(() => {
    if (!visible) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.repeat) return;
      const hasOpenModal =
        document.querySelector(
          '[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"]',
        ) !== null;
      if (hasOpenModal) return;

      if (
        (event.metaKey || event.ctrlKey) &&
        !event.altKey &&
        !event.shiftKey &&
        event.key.toLowerCase() === "k"
      ) {
        event.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
        return;
      }

      if (
        event.key === "/" &&
        !event.metaKey &&
        !event.ctrlKey &&
        !event.altKey &&
        !isEditableElement(event.target)
      ) {
        event.preventDefault();
        searchInputRef.current?.focus();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [visible]);

  const handleSelectView = useCallback(
    (nextView: NavView) => {
      setView(nextView);
      setSelectedIds([]);
      setDrawerOpen(null);
    },
    [setDrawerOpen],
  );

  const handleOpenGuide = useCallback(
    (trigger: HTMLElement) => {
      captureDialogOrigin(guideOriginRef, trigger);
      setDrawerOpen(null);
      setGuideOpen(true);
    },
    [setDrawerOpen, setGuideOpen],
  );

  const handleToggleMulti = useCallback(() => {
    setMulti((current) => !current);
    setSelectedIds([]);
  }, []);

  const handleTogglePick = useCallback(
    (entry: CatalogEntry) => {
      if (entry.selectable !== true) return;
      setSelectedIds((current) => {
        if (current.includes(entry.id)) {
          return current.filter((id) => id !== entry.id);
        }
        const firstExisting = current
          .map((id) => selectableById.get(id))
          .find((item): item is CatalogEntry => item !== undefined);
        if (firstExisting && firstExisting.scope !== entry.scope) {
          return current;
        }
        return [...current, entry.id];
      });
    },
    [selectableById],
  );

  const handleToggleSelectAll = useCallback(() => {
    if (allInScopeSelected) {
      setSelectedIds([]);
      return;
    }
    setSelectedIds(selectAllEligible.map((entry) => entry.id));
  }, [allInScopeSelected, selectAllEligible]);

  const handleToggleExpand = useCallback((id: string) => {
    setExpandedIds((current) => ({ ...current, [id]: !current[id] }));
  }, []);

  const handleClearFilters = useCallback(() => {
    setQuery("");
    setScopeFilter("");
    setUsageFilter("all");
    setSelectedIds([]);
  }, []);

  const handleAssignClick = useCallback(() => {
    if (busy || activeSelectedIds.length === 0) return;
    onAssign(activeSelectedIds);
  }, [busy, activeSelectedIds, onAssign]);

  const hasActiveFilters =
    query.trim().length > 0 ||
    effectiveScopeFilter.length > 0 ||
    usageFilter !== "all";
  const hasToolbar =
    toolbar !== null && toolbar !== undefined && toolbar !== false;
  const nonSelectableCount = visibleEntries.length - selectableEntries.length;

  const emptyStateCopy = useMemo(() => {
    if (error && entries.length === 0) {
      return {
        title: "暂时未能读取数字人格内容",
        description: error,
        mode: "error" as const,
      };
    }
    if (entries.length === 0) {
      return {
        title: "还没有数字人格内容",
        description:
          "先写一条希望助手遵守的要求，或从“更多管理”导入技能和工具。",
        mode: "empty-all" as const,
      };
    }
    if (hasActiveFilters) {
      return {
        title: "没有符合条件的内容",
        description: "可以清除当前搜索关键词、范围或使用方式筛选后重新查看。",
        mode: "filtered" as const,
      };
    }
    if (isCatalogState(view)) {
      const stateDescriptions: Record<CatalogState, [string, string]> = {
        review: [
          "当前没有待核对的内容",
          "当多端来源存在不同写法或等待确认时，会集中出现在这里。",
        ],
        kept: [
          "还没有已保留的内容",
          "在全部内容中保留需要的条目后，会在这里统一汇总。",
        ],
        assigned: [
          "还没有已分配的内容",
          "写入文档或分配技能、工具后，可在这里查看记录。",
        ],
        shelved: [
          "没有已搁置的内容",
          "暂不启用的条目搁置后会保留在这里，随时可以重新启用。",
        ],
      };
      const [title, description] = stateDescriptions[view];
      return { title, description, mode: "empty-view" as const };
    }
    if (isCatalogKind(view)) {
      return {
        title: `还没有「${KIND_LABELS[view]}」条目`,
        description: "可以新建一条内容，或切换到全部内容查看其他类别。",
        mode: "empty-view" as const,
      };
    }
    return {
      title: "暂无可展示的内容",
      description: "尝试刷新列表或新建一条数字人格内容。",
      mode: "empty-all" as const,
    };
  }, [error, entries.length, hasActiveFilters, view]);

  const multiHint = useMemo(() => {
    if (selectableEntries.length === 0) {
      return "当前列表没有可多选分配的条目";
    }
    if (lockedScope !== null) {
      const base = `已选 ${activeSelectedIds.length} / ${selectAllEligible.length} 条 · 仅限「${SCOPE_LABELS[lockedScope]}」范围`;
      return nonSelectableCount > 0
        ? `${base}，另有 ${nonSelectableCount} 条请单独处理`
        : base;
    }
    if (distinctSelectableScopes.length > 1) {
      const scopeNames = distinctSelectableScopes
        .map((scope) => SCOPE_LABELS[scope])
        .join("、");
      return `可多选 ${selectableEntries.length} 条（含${scopeNames}范围，每次仅可同范围批量分配）`;
    }
    const onlyScope = distinctSelectableScopes[0];
    const base = `可多选 ${selectableEntries.length} 条「${SCOPE_LABELS[onlyScope]}」范围条目`;
    return nonSelectableCount > 0
      ? `${base}，其余 ${nonSelectableCount} 条请单独处理`
      : base;
  }, [
    selectableEntries.length,
    lockedScope,
    activeSelectedIds.length,
    selectAllEligible.length,
    nonSelectableCount,
    distinctSelectableScopes,
  ]);

  return (
    <div
      className="fy-persona-home"
      data-testid="persona-home"
      aria-busy={loading || busy || undefined}
    >
      <RailContent
        view={view}
        counts={counts}
        onSelectView={handleSelectView}
        onOpenGuide={handleOpenGuide}
      />

      <section className="fy-ph-main" aria-label={VIEW_LABELS[view]}>
        <div className="fy-ph-mobilebar">
          <button
            type="button"
            className="fy-ph-mobile-trigger"
            onClick={(event) => {
              captureDialogOrigin(drawerOriginRef, event.currentTarget);
              setDrawerOpen(true);
            }}
          >
            <SidebarSimpleIcon size={17} aria-hidden={true} />
            <span>{VIEW_LABELS[view]}</span>
            <span className="fy-ph-mobile-count">{counts[view]}</span>
            <CaretDownIcon size={14} aria-hidden={true} />
          </button>
          <button
            type="button"
            className="fy-ph-link"
            onClick={(event) => handleOpenGuide(event.currentTarget)}
          >
            整理依据
          </button>
        </div>

        <div className="fy-ph-tools">
          <label className="fy-ph-search">
            <MagnifyingGlassIcon
              size={16}
              className="fy-ph-search-icon"
              aria-hidden={true}
            />
            <input
              ref={searchInputRef}
              type="search"
              className="fy-ph-search-input"
              aria-label="搜索数字人格内容"
              placeholder="搜索正文、来源或编号"
              value={query}
              onChange={(event) => {
                setQuery(event.target.value);
                setSelectedIds([]);
              }}
              onKeyDown={(event) => {
                if (event.key === "Escape" && query) {
                  event.stopPropagation();
                  setQuery("");
                  setSelectedIds([]);
                }
              }}
            />
            {query ? (
              <button
                type="button"
                className="fy-ph-iconbtn fy-ph-search-clear"
                aria-label="清空搜索"
                title="清空搜索"
                onClick={() => {
                  setQuery("");
                  setSelectedIds([]);
                  searchInputRef.current?.focus();
                }}
              >
                <XIcon size={14} aria-hidden={true} />
              </button>
            ) : (
              <kbd className="fy-ph-kbd" aria-hidden="true">
                ⌘ K
              </kbd>
            )}
          </label>

          <div className="fy-ph-tools-right">
            <label className="fy-ph-pick-scope">
              <FunnelIcon
                size={15}
                className="fy-ph-pick-icon fy-ph-pick-icon-leading"
                aria-hidden={true}
              />
              <select
                className="fy-ph-select"
                aria-label="筛选范围与来源"
                value={effectiveScopeFilter}
                onChange={(event) => {
                  setScopeFilter(event.target.value);
                  setSelectedIds([]);
                }}
              >
                <option value="">全部范围</option>
                <optgroup label="按适用范围">
                  {SCOPE_ORDER.map((scope) => (
                    <option key={scope} value={`scope:${scope}`}>
                      {SCOPE_LABELS[scope]} · {filterOptions.scopeCounts[scope]}
                    </option>
                  ))}
                </optgroup>
                {filterOptions.sources.length > 0 && (
                  <optgroup label="按数据来源">
                    {filterOptions.sources.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label} · {option.count}
                      </option>
                    ))}
                  </optgroup>
                )}
                {filterOptions.targets.length > 0 && (
                  <optgroup label="按已分配软件">
                    {filterOptions.targets.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label} · {option.count}
                      </option>
                    ))}
                  </optgroup>
                )}
              </select>
              <CaretDownIcon
                size={13}
                className="fy-ph-pick-icon fy-ph-pick-icon-trailing"
                aria-hidden={true}
              />
            </label>

            <button
              type="button"
              className="fy-ph-btn fy-ph-batch"
              aria-pressed={multi}
              disabled={!multi && selectableEntries.length === 0}
              title={
                !multi && selectableEntries.length === 0
                  ? "当前列表无可多选分配的条目"
                  : undefined
              }
              onClick={handleToggleMulti}
            >
              {multi ? (
                "退出多选"
              ) : (
                <>
                  <CheckSquareIcon size={15} aria-hidden={true} />
                  多选
                </>
              )}
            </button>

            <span className="fy-ph-tools-sep" aria-hidden="true" />

            <button
              type="button"
              className="fy-ph-btn fy-ph-new-btn"
              disabled={busy}
              onClick={onNew}
            >
              <PlusIcon size={15} aria-hidden={true} />
              新建
            </button>

            <button
              type="button"
              className="fy-ph-iconbtn"
              aria-label="刷新列表"
              title="刷新列表"
              disabled={busy || loading}
              onClick={onRefresh}
            >
              <ArrowsClockwiseIcon
                size={16}
                className={classNames(loading && "fy-ph-spinning")}
                aria-hidden={true}
              />
            </button>
          </div>
        </div>

        {multi && (
          <div className="fy-ph-multitools" role="region" aria-label="批量操作">
            <label className="fy-ph-select-all">
              <Checkbox
                checked={
                  partiallySelected ? "indeterminate" : allInScopeSelected
                }
                disabled={selectAllEligible.length === 0}
                aria-label={
                  selectAllScope
                    ? `全选${SCOPE_LABELS[selectAllScope]}范围可分配条目`
                    : "全选可分配条目"
                }
                onCheckedChange={handleToggleSelectAll}
              />
              <span>全选</span>
            </label>

            <span className="fy-ph-multi-hint">{multiHint}</span>

            {activeSelectedIds.length > 0 && (
              <button
                type="button"
                className="fy-ph-link"
                onClick={() => setSelectedIds([])}
              >
                清空已选
              </button>
            )}

            <span className="fy-ph-space" />

            <button
              type="button"
              className="fy-ph-btn fy-ph-primary"
              disabled={busy || activeSelectedIds.length === 0}
              onClick={handleAssignClick}
            >
              {activeSelectedIds.length > 0
                ? `选 Agent (${activeSelectedIds.length})`
                : "选 Agent"}
            </button>
          </div>
        )}

        {overlay !== null && overlay !== undefined && overlay !== false && (
          <div className="fy-ph-overlay">{overlay}</div>
        )}

        <div className="fy-ph-scroll" ref={scrollRef}>
          <div className="fy-ph-scroll-inner">
            <div className="fy-ph-subbar">
              <div
                className="fy-ph-usebar"
                role="group"
                aria-label="按使用方式筛选"
              >
                {USAGE_ITEMS.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    className="fy-ph-usebtn"
                    aria-pressed={usageFilter === item.id}
                    onClick={() => {
                      setUsageFilter(item.id);
                      setSelectedIds([]);
                    }}
                  >
                    <span>{item.label}</span>
                    <span className="fy-ph-usebtn-count">
                      {usageCounts[item.id]}
                    </span>
                  </button>
                ))}
              </div>

              {hasToolbar && (
                <div className="fy-ph-toolbar-slot">{toolbar}</div>
              )}
            </div>

            {usageFilter !== "all" && (
              <p className="fy-ph-usehint">{USAGE_HINTS[usageFilter]}</p>
            )}

            {error && entries.length > 0 && (
              <div className="fy-ph-error-banner" role="alert">
                <span className="fy-ph-error-banner-text">
                  <WarningCircleIcon size={16} aria-hidden={true} />
                  <span>{error}</span>
                </span>
                <button
                  type="button"
                  className="fy-ph-link"
                  disabled={busy || loading}
                  onClick={onRefresh}
                >
                  重新加载
                </button>
              </div>
            )}

            {loading && entries.length > 0 && (
              <div className="fy-ph-refreshing-note" role="status">
                <Spinner label="正在刷新数字人格内容" />
                <span>正在刷新最新数据…</span>
              </div>
            )}

            {hasActiveFilters && visibleEntries.length > 0 && (
              <div className="fy-ph-finding">
                <span>{visibleEntries.length} 条结果</span>
                <button
                  type="button"
                  className="fy-ph-link"
                  onClick={handleClearFilters}
                >
                  清除筛选
                </button>
              </div>
            )}

            {loading && entries.length === 0 ? (
              <div className="fy-ph-empty" role="status">
                <Spinner label="正在读取数字人格内容" />
                <p className="fy-ph-empty-desc">正在读取本机数字人格内容…</p>
              </div>
            ) : visibleEntries.length > 0 ? (
              <div className="fy-ph-list" role="list">
                {visibleEntries.map((entry) => {
                  const picked = activeSelectedIds.includes(entry.id);
                  const canPick =
                    entry.selectable === true &&
                    (lockedScope === null || entry.scope === lockedScope);
                  return (
                    <div key={entry.id} role="listitem">
                      <EntryRow
                        entry={entry}
                        view={view}
                        multi={multi}
                        expanded={Boolean(expandedIds[entry.id])}
                        picked={picked}
                        canPick={canPick}
                        lockedScope={lockedScope}
                        onToggleExpand={() => handleToggleExpand(entry.id)}
                        onTogglePick={() => handleTogglePick(entry)}
                      />
                    </div>
                  );
                })}
              </div>
            ) : (
              <div className="fy-ph-empty">
                <div className="fy-ph-empty-icon" aria-hidden="true">
                  {emptyStateCopy.mode === "error" ? (
                    <WarningCircleIcon size={24} />
                  ) : emptyStateCopy.mode === "empty-all" ? (
                    <SparkleIcon size={24} />
                  ) : (
                    <TrayIcon size={24} />
                  )}
                </div>
                <h3 className="fy-ph-empty-title">{emptyStateCopy.title}</h3>
                <p className="fy-ph-empty-desc">{emptyStateCopy.description}</p>
                <div className="fy-ph-empty-actions">
                  {emptyStateCopy.mode === "error" && (
                    <button
                      type="button"
                      className="fy-ph-btn fy-ph-primary"
                      disabled={busy || loading}
                      onClick={onRefresh}
                    >
                      重新读取
                    </button>
                  )}
                  {emptyStateCopy.mode === "filtered" && (
                    <>
                      <button
                        type="button"
                        className="fy-ph-btn fy-ph-primary"
                        onClick={handleClearFilters}
                      >
                        清除筛选
                      </button>
                      {view !== "all" && (
                        <button
                          type="button"
                          className="fy-ph-link"
                          onClick={() => {
                            handleClearFilters();
                            setView("all");
                          }}
                        >
                          查看全部内容
                          <ArrowRightIcon size={14} aria-hidden={true} />
                        </button>
                      )}
                    </>
                  )}
                  {emptyStateCopy.mode === "empty-view" && (
                    <>
                      <button
                        type="button"
                        className="fy-ph-btn fy-ph-primary"
                        disabled={busy}
                        onClick={onNew}
                      >
                        <PlusIcon size={15} aria-hidden={true} />
                        新建条目
                      </button>
                      <button
                        type="button"
                        className="fy-ph-link"
                        onClick={() => handleSelectView("all")}
                      >
                        查看全部内容
                        <ArrowRightIcon size={14} aria-hidden={true} />
                      </button>
                    </>
                  )}
                  {emptyStateCopy.mode === "empty-all" && (
                    <>
                      <button
                        type="button"
                        className="fy-ph-btn fy-ph-primary"
                        disabled={busy}
                        onClick={onNew}
                      >
                        <PlusIcon size={15} aria-hidden={true} />
                        新建内容
                      </button>
                      <button
                        type="button"
                        className="fy-ph-btn fy-ph-textbtn"
                        disabled={busy || loading}
                        onClick={onRefresh}
                      >
                        重新读取
                      </button>
                    </>
                  )}
                </div>
              </div>
            )}
          </div>
        </div>
      </section>

      <Dialog
        key={guideDialogKey}
        open={Boolean(guideOpen)}
        onOpenChange={(next) => setGuideOpen(next ? true : null)}
        title="整理依据"
        description="数字人格将跨软件的个人指令、记忆与扩展能力统一归类，只在你确认后按范围写入对应软件。"
        originRef={guideOriginRef}
        actions={
          <Button
            className="fy-control-button-primary"
            onClick={() => setGuideOpen(null)}
          >
            知道了
          </Button>
        }
      >
        <div className="fy-ph-guide-body">
          <dl className="fy-ph-guide-list">
            <dt>始终使用</dt>
            <dd>确认写入后，助手可在新会话读取这条要求。</dd>
            <dt>按需使用</dt>
            <dd>条件和正文一起写入，由接收软件判断当前任务是否适用。</dd>
            <dt>主动选择</dt>
            <dd>需要时复制正文给助手，或手动启用技能与工具。</dd>
            <dt>多选分配</dt>
            <dd>
              每次可选择多条个人文档或多条项目文档。技能、工具和记忆单独管理。
            </dd>
          </dl>
          <p>
            使用“待核对 / 已保留 / 已分配 /
            已搁置”可随时追踪不同条目的当前整理进度。
          </p>
        </div>
      </Dialog>

      <Dialog
        key={drawerDialogKey}
        open={Boolean(drawerOpen)}
        onOpenChange={(next) => setDrawerOpen(next ? true : null)}
        title="选择分类与状态"
        presentation="drawer"
        originRef={drawerOriginRef}
      >
        <RailContent
          view={view}
          counts={counts}
          inDrawer={true}
          onSelectView={handleSelectView}
          onOpenGuide={handleOpenGuide}
        />
      </Dialog>
    </div>
  );
}
