import { PRODUCT_DIRECTORY } from "../../../shared/features/directory";
import {
  extractWorkbenchTeamErrorCode,
  type Team,
  type TeamBan,
  type TeamDrift,
  type TeamRule,
  type TeamState,
  type WorkbenchTeamError,
} from "../../../shared/features/workbench-team";

export interface StateMeta {
  readonly label: string;
  readonly tone: "neutral" | "ok" | "warning" | "danger";
}

export const TEAM_STATE_META: Record<TeamState, StateMeta> = {
  none: { label: "未接入团队", tone: "neutral" },
  active: { label: "已生效", tone: "ok" },
  expired: { label: "已到期停用", tone: "warning" },
  revoked: { label: "已撤权停用", tone: "danger" },
  pending: { label: "清理未核对", tone: "warning" },
};

export const TEAM_DRIFT_MESSAGE: Record<TeamDrift, string | null> = {
  none: null,
  changed:
    "检测到本机团队规范或文件状态发生漂移，与上次记录不一致。请点击「刷新状态」核实本机状态，或重新导入核对后的规范包。",
  unknown:
    "暂时无法核实本机团队规范与文件是否一致。请点击「刷新状态」重新核实，核实前不假定限制已完整同步。",
};

const APP_DISPLAY_NAMES = new Map<string, string>(
  PRODUCT_DIRECTORY.map((entry) => [entry.agentId, entry.displayName]),
);

export function formatTeamTimestamp(ms: number | null): string {
  if (ms === null || !Number.isSafeInteger(ms) || ms <= 0) {
    return "未设置";
  }
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) {
    return "时间未知";
  }
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${String(date.getFullYear())}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function formatTeamBan(ban: TeamBan): {
  readonly badge: string;
  readonly summary: string;
} {
  switch (ban.kind) {
    case "all":
      return {
        badge: "全局禁用",
        summary: "禁止工作台内的全部连接与工具调用",
      };
    case "app": {
      const name =
        (ban.target ? APP_DISPLAY_NAMES.get(ban.target) : undefined) ??
        ban.target ??
        "指定软件";
      return {
        badge: "禁用软件",
        summary: `禁止在 ${name} 中使用受限连接`,
      };
    }
    case "source":
      return {
        badge: "禁用来源",
        summary: `禁止连接来源：${ban.target ?? "指定来源"}`,
      };
    case "tool":
      return {
        badge: "禁用工具",
        summary: `禁止调用工具：${ban.target ?? "来源"} / ${ban.tool ?? "工具"}`,
      };
    case "external":
      return {
        badge: "禁用外部",
        summary: ban.target
          ? `禁止访问外部目标：${ban.target}`
          : "禁止外部扩展连接与外发能力",
      };
  }
}

export function teamBanKey(ban: TeamBan): string {
  return `${ban.kind}\u001f${ban.target ?? ""}\u001f${ban.tool ?? ""}`;
}

export type DiffStatus = "added" | "changed" | "unchanged";

export interface RuleDiffEntry {
  readonly rule: TeamRule;
  readonly status: DiffStatus;
}

export interface RulesDiffSummary {
  readonly entries: readonly RuleDiffEntry[];
  readonly removed: readonly TeamRule[];
  readonly addedCount: number;
  readonly changedCount: number;
  readonly removedCount: number;
}

export function diffTeamRules(
  current: Team | null,
  proposed: Team,
): RulesDiffSummary {
  const activeCurrentRules =
    current && current.state === "active" ? current.rules : [];
  const currentMap = new Map(activeCurrentRules.map((rule) => [rule.id, rule]));
  const proposedIds = new Set(proposed.rules.map((rule) => rule.id));

  let addedCount = 0;
  let changedCount = 0;
  const entries: RuleDiffEntry[] = proposed.rules.map((rule) => {
    const prev = currentMap.get(rule.id);
    if (!prev) {
      addedCount += 1;
      return { rule, status: "added" };
    }
    if (
      prev.key !== rule.key ||
      prev.text !== rule.text ||
      prev.required !== rule.required
    ) {
      changedCount += 1;
      return { rule, status: "changed" };
    }
    return { rule, status: "unchanged" };
  });

  const removed = activeCurrentRules.filter(
    (rule) => !proposedIds.has(rule.id),
  );
  return {
    entries,
    removed,
    addedCount,
    changedCount,
    removedCount: removed.length,
  };
}

export interface BansDiffSummary {
  readonly added: readonly TeamBan[];
  readonly retained: readonly TeamBan[];
  readonly removed: readonly TeamBan[];
}

export function diffTeamBans(
  current: Team | null,
  proposed: Team,
): BansDiffSummary {
  const currentBans = current && current.state !== "none" ? current.bans : [];
  const currentKeys = new Set(currentBans.map(teamBanKey));
  const proposedKeys = new Set(proposed.bans.map(teamBanKey));

  const added: TeamBan[] = [];
  const retained: TeamBan[] = [];
  for (const ban of proposed.bans) {
    if (currentKeys.has(teamBanKey(ban))) {
      retained.push(ban);
    } else {
      added.push(ban);
    }
  }
  const removed = currentBans.filter(
    (ban) => !proposedKeys.has(teamBanKey(ban)),
  );
  return { added, retained, removed };
}

const ERROR_MESSAGES: Record<WorkbenchTeamError, string> = {
  unsafe_input: "提交的信息不符合格式要求，请核对后再试。",
  invalid_package: "所选文件不是有效的团队规范包，请检查文件来源后重试。",
  invalid_signature: "规范包签名校验未通过，已拦截应用，请联系管理员核实。",
  fingerprint_mismatch:
    "输入的公钥指纹与该规范包不一致，已拦截应用，请通过其他渠道重新核实。",
  expired: "所选规范包或预览已过期，请向管理员获取新包并重新选择。",
  rollback: "所选规范包的代次低于或等于当前本机记录，已拒绝回退。",
  stale: "本机团队状态已发生变化，请先点击「刷新状态」重新核实后再试。",
  conflict: "当前团队规范包与本机已绑定组织存在冲突，请先核实或撤权后再试。",
  not_found: "未找到对应的团队规范记录或所选文件，请刷新状态后再试。",
  too_large: "所选团队规范包超出大小限制，请检查文件后再试。",
  unsafe_path: "所选文件路径不符合安全要求，请重新选择本地文件。",
  permission_denied: "没有读取所选文件或更新本机状态的权限，请检查权限后再试。",
  busy: "当前有另一项团队规范操作正在进行，请稍后再试。",
  unavailable: "当前无法打开或解析团队规范包，请在桌面应用中稍后重试。",
  storage: "无法读取或更新本机团队规范记录，请点击「刷新状态」再试。",
  pending_verification:
    "无法核实刚才的操作是否已在 FyAgent 本机工作台生效。已暂停后续变更，请先点击「刷新状态」核实本机状态。",
  invalid_result:
    "返回的数据与当前项目不匹配或不完整，已拦截显示，请点击「刷新状态」重新核实。",
  failed: "本次操作未完成，请刷新状态后重试。",
};

export function describeTeamError(
  error: unknown,
  operation: "read" | "preview" | "accept" | "revoke",
): { readonly message: string; readonly lockWrites: boolean } {
  const code = extractWorkbenchTeamErrorCode(error);
  const mutating = operation === "accept" || operation === "revoke";
  const lockWrites =
    mutating &&
    (code === null ||
      code === "pending_verification" ||
      code === "stale" ||
      code === "storage" ||
      code === "invalid_result");
  const fallback: WorkbenchTeamError =
    operation === "read"
      ? "storage"
      : operation === "preview"
        ? "unavailable"
        : "pending_verification";
  return {
    message: ERROR_MESSAGES[code ?? fallback],
    lockWrites,
  };
}
