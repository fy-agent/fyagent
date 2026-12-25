import {
  navigationItems,
  softwareDestinationFromReturn,
} from "../../shared/config/navigation";
import { PRODUCT_DIRECTORY } from "../../shared/features/directory";
import type { ShellDialogKind } from "./shellState";

export interface CommandPaletteAction {
  readonly id: string;
  readonly title: string;
  readonly group: string;
  readonly keywords: readonly string[];
  readonly kind: "route" | "dialog";
  readonly destination?: string;
  readonly dialogKind?: ShellDialogKind;
  readonly initialSection?: "diagnostics";
}

/** Extension point reserved for #515 vetted local command providers. */
export interface CommandPaletteExtensionPoint {
  readonly extraActions?: readonly CommandPaletteAction[];
}

const SECRET_LIKE_PATTERNS: readonly RegExp[] = [
  /\bsk-(?:proj-|live-|test-|ant-)?[a-z0-9_-]{12,}/i,
  /\b(?:ghp|gho|ghu|ghs|ghr)_[a-z0-9]{16,}/i,
  /\bxai-[a-z0-9_-]{12,}/i,
  /\bAIza[0-9A-Za-z_-]{20,}/,
  /\bBearer\s+[A-Za-z0-9._-]{16,}/i,
  /-----BEGIN\s+[A-Z ]*PRIVATE\s+KEY-----/i,
  /^[A-Za-z0-9+/_=-]{28,}$/,
];

export function looksLikeSecretPlaintext(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed) return false;
  return SECRET_LIKE_PATTERNS.some((pattern) => pattern.test(trimmed));
}

function buildLocalCommandCatalog(): readonly CommandPaletteAction[] {
  const pageActions: CommandPaletteAction[] = navigationItems
    .filter((item) => item.id !== "agents")
    .map((item) => ({
      id: `route:${item.id}`,
      title:
        item.id === "sessions"
          ? "工作台 · 会话"
          : item.id === "prompts"
            ? "数字人格"
            : `${item.sectionLabel} · ${item.label}`,
      group: "页面导航",
      keywords: [
        item.label,
        item.sectionLabel,
        item.id,
        item.path,
        item.legacyPath,
      ],
      kind: "route",
      destination:
        item.id === "prompts"
          ? "/knowledge/instructions?view=persona"
          : item.path,
    }));

  // Reuse #504 single software registry (PRODUCT_DIRECTORY) — never a second software table.
  const softwareActions: CommandPaletteAction[] = PRODUCT_DIRECTORY.map(
    (entry) => ({
      id: `software:${entry.agentId}`,
      title: `${entry.displayName} · 软件配置`,
      group: "AI 软件（目录）",
      keywords: [
        entry.displayName,
        entry.agentId,
        entry.variantId,
        entry.modelTarget,
      ],
      kind: "route",
      destination: softwareDestinationFromReturn(entry.agentId, "models"),
    }),
  );

  const shellActions: CommandPaletteAction[] = [
    {
      id: "dialog:system-safety",
      title: "系统与安全",
      group: "系统工具",
      keywords: ["系统", "安全", "主题", "外观", "无障碍"],
      kind: "dialog",
      dialogKind: "system-safety",
    },
    {
      id: "dialog:usage-quota",
      title: "Token 用量与套餐额度",
      group: "系统工具",
      keywords: ["用量", "额度", "token", "统计"],
      kind: "dialog",
      dialogKind: "usage-quota",
    },
    {
      id: "dialog:change-history",
      title: "变更历史",
      group: "系统工具",
      keywords: ["变更", "历史", "撤销", "备份"],
      kind: "dialog",
      dialogKind: "change-history",
    },
    {
      id: "dialog:workspace-transfer",
      title: "换机迁移与同步",
      group: "系统工具",
      keywords: ["迁移", "导出", "导入", "同步"],
      kind: "dialog",
      dialogKind: "workspace-transfer",
    },
    {
      id: "dialog:database-recovery",
      title: "本机备份与恢复",
      group: "系统工具",
      keywords: ["备份", "恢复", "数据库"],
      kind: "dialog",
      dialogKind: "database-recovery",
    },
    {
      id: "dialog:about",
      title: "关于 FyAgent",
      group: "系统工具",
      keywords: ["关于", "版本", "更新", "许可"],
      kind: "dialog",
      dialogKind: "about",
    },
    {
      id: "dialog:state-diagnostics",
      title: "状态诊断",
      group: "系统工具",
      keywords: ["诊断", "体检", "排障", "diagnostics"],
      kind: "dialog",
      dialogKind: "system-safety",
      initialSection: "diagnostics",
    },
  ];

  return [...pageActions, ...softwareActions, ...shellActions];
}

export const LOCAL_COMMAND_CATALOG = buildLocalCommandCatalog();
