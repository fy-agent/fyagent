import { errorMessage } from "../../shared/features/helpers";
import {
  MANAGED_AUTH_QUOTA_WINDOW_IDS,
  codexExternalLogin,
  parseManagedAuthCommandError,
  type ManagedAuthAccountQuota,
  type ManagedAuthAccountSummary,
  type ManagedAuthConnectionAction,
  type ManagedAuthConnectionState,
  type ManagedAuthConnectionSummary,
  type ManagedAuthConsumer,
  type ManagedAuthCredentialManager,
  type ManagedAuthHealth,
  type ManagedAuthLoginSessionSnapshot,
  type ManagedAuthLoginStage,
  type ManagedAuthProvider,
  type ManagedAuthProviderSummary,
  type ManagedAuthQuotaWindow,
  type ManagedAuthQuotaWindowId,
  type ManagedAuthReasonCode,
  type ManagedAuthRequestMode,
} from "../../shared/features/managed-auth";

export type AuthTone = "neutral" | "accent" | "warning";

const providerLabels: Record<ManagedAuthProvider, string> = {
  openai: "OpenAI",
  xai: "xAI",
  github_copilot: "GitHub Copilot",
};

const consumerLabels: Record<ManagedAuthConsumer, string> = {
  codex: "Codex",
  grokbuild: "Grok Build",
  opencode: "OpenCode Desktop",
  fyagent_proxy: "FyAgent Local Proxy",
};

const managerLabels: Record<ManagedAuthCredentialManager, string> = {
  fyagent: "由 FyAgent 自动续期",
  codex: "由 Codex 自动续期",
  grokbuild: "由 Grok Build 自动续期",
  opencode: "由 OpenCode 自动续期",
  unavailable: "暂时无法确认续期方式",
};

const reasonCopies: Record<ManagedAuthReasonCode, string> = {
  native_only: "此状态只能在 FyAgent 桌面应用中读取。",
  observer_unavailable: "暂时无法读取最新状态，请稍后重试。",
  opencode_store_busy: "登录数据正被占用。请关闭 OpenCode 后重试。",
  opencode_store_read_only: "登录数据只读。请检查 OpenCode 的文件权限后重试。",
  opencode_store_unsupported:
    "暂不支持此版本的登录数据。请在 OpenCode 中管理登录。",
  opencode_store_corrupt:
    "无法识别登录数据。请在 OpenCode 中检查账号后再刷新。",
  opencode_store_ambiguous:
    "无法确定要使用的登录记录。请先在 OpenCode 中确认账号。",
  refresh_outcome_unknown:
    "还无法确认上次续期的结果，已暂停重试。请先检查账号状态，必要时重新登录。",
  refresh_paused: "未能连接服务，稍后会再试。网络恢复后也可以解除本地暂停。",
  refresh_rate_limited: "服务暂时限制了请求频率，请稍后再试。",
  operation_conflict: "已有账号操作正在进行，请先完成或取消。",
  requires_reauth: "登录凭据已失效，需要重新登录。",
  migration_blocked: "旧账号数据尚未完成安全迁移。",
  secret_unavailable: "系统凭据库暂时不可用。",
  credential_too_large: "凭据太长，超过可安全保存的上限，无法保存。",
  connection_unavailable: "暂时无法确认软件连接状态。",
  native_projection_unavailable:
    "请在对应软件内通过官方入口完成登录；此处保存的账号仅用于记录与切换参考。",
  target_selection_required: "检测到多个安装实例，请先选择要管理的软件。",
  target_changed: "软件安装状态已变化，请刷新后重试。",
  pending_restart: "凭据已更新，软件需要重新启动后才能使用。",
  codex_exit_required: "请先完全退出 Codex，账号尚未切换。退出后重新预览。",
  external_change_detected:
    "检测到软件在 FyAgent 外部修改了登录信息，请刷新确认。",
  provider_not_supported: "此官方账号暂时不能连接到目标软件。",
  callback_unavailable: "本地回调不可用，可以改用设备码登录。",
  device_code_expired: "设备码已过期，请生成新的设备码。",
  identity_mismatch: "登录的不是原账号，请返回后单独添加。",
  partial_completion: "账号已保存，但仍有软件连接需要处理。",
  cancelled: "登录已取消。",
  timed_out: "等待官方登录结果超时。",
  login_failed: "官方登录未完成，请重试。",
  invalid_response: "无法识别返回的账号状态，请更新 FyAgent 后重试。",
};

export function managedAuthProviderLabel(
  provider: ManagedAuthProvider,
): string {
  return providerLabels[provider];
}

export function managedAuthConsumerLabel(
  consumer: ManagedAuthConsumer,
): string {
  return consumerLabels[consumer];
}

export function managedAuthManagerLabel(
  manager: ManagedAuthCredentialManager,
): string {
  return managerLabels[manager];
}

export function managedAuthReasonCopy(
  reason: ManagedAuthReasonCode | null,
): string | null {
  return reason === null ? null : reasonCopies[reason];
}

export function managedAuthCommandErrorCopy(error: unknown): string {
  const reason = parseManagedAuthCommandError(error);
  return reason === null ? errorMessage(error) : reasonCopies[reason];
}

export function uniqueManagedAuthReasonCopies(
  reasons: ManagedAuthReasonCode[],
): string[] {
  const copies: string[] = [];
  const seen = new Set<string>();
  for (const reason of reasons) {
    const copy = managedAuthReasonCopy(reason);
    if (copy === null || seen.has(copy)) continue;
    seen.add(copy);
    copies.push(copy);
  }
  return copies;
}

export function accountHealthPresentation(health: ManagedAuthHealth): {
  label: string;
  tone: AuthTone;
} {
  switch (health) {
    case "ready":
      return { label: "正常", tone: "accent" };
    case "checking":
      return { label: "正在确认", tone: "neutral" };
    case "requires_reauth":
      return { label: "需要重新登录", tone: "warning" };
    case "migration_blocked":
      return { label: "需要完成迁移", tone: "warning" };
    case "unavailable":
      return { label: "状态不可用", tone: "warning" };
  }
}

export function connectionStatusPresentation(
  state: ManagedAuthConnectionState,
  reasonCodes: readonly ManagedAuthReasonCode[] = [],
  accountId?: string | null,
): { label: string; tone: AuthTone } {
  if (reasonCodes.includes("native_projection_unavailable")) {
    if (state === "requires_reauth") {
      return { label: "需要重新登录", tone: "warning" };
    }
    if (state === "pending_restart") {
      return { label: "等待重启", tone: "warning" };
    }
    if (state === "unavailable") {
      return { label: "状态不可用", tone: "warning" };
    }
    if (state === "checking") {
      return { label: "正在确认", tone: "neutral" };
    }
    if (accountId === null) {
      return { label: "未连接", tone: "neutral" };
    }
    if (state === "connected") {
      return { label: "账号已保存", tone: "warning" };
    }
  }
  switch (state) {
    case "connected":
      return { label: "已连接", tone: "accent" };
    case "disconnected":
      return { label: "未连接", tone: "neutral" };
    case "checking":
      return { label: "正在确认", tone: "neutral" };
    case "requires_reauth":
      return { label: "需要重新登录", tone: "warning" };
    case "pending_restart":
      return { label: "等待重启", tone: "warning" };
    case "unavailable":
      return { label: "状态不可用", tone: "warning" };
  }
}

export function normalizeManagedAuthProviderDisplayName(label: string): string {
  const normalized = label.trim().toLowerCase();
  switch (normalized) {
    case "openai":
      return providerLabels.openai;
    case "xai":
      return providerLabels.xai;
    case "github_copilot":
    case "github-copilot":
    case "github copilot":
      return providerLabels.github_copilot;
    default:
      return label;
  }
}

export function requestModeLabel(
  mode: ManagedAuthRequestMode,
  providerLabel: string | null,
): string {
  if (mode === "unknown") return "暂时无法确认";
  if (providerLabel) {
    return normalizeManagedAuthProviderDisplayName(providerLabel);
  }
  switch (mode) {
    case "official_subscription":
      return "官方订阅";
    case "third_party_api":
      return "第三方 API";
    case "provider_connections":
      return "Provider 连接";
    case "none":
      return "未配置";
  }
}

export function formatAuthenticatedAt(value: string | null): string {
  if (!value) return "暂时没有记录";
  const date = new Date(value);
  if (!Number.isFinite(date.getTime())) return "暂时没有记录";
  return new Intl.DateTimeFormat("zh-CN", {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date);
}

export function parseVerifiedTimestampMs(
  value: string | number | null | undefined,
): number | null {
  if (typeof value === "number") {
    return Number.isFinite(value) && value > 0 ? value : null;
  }
  if (typeof value === "string" && value.trim()) {
    const parsed = Date.parse(value);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
  }
  return null;
}

export function formatVerifiedAt(
  value: string | number | null | undefined,
): string {
  const timestampMs = parseVerifiedTimestampMs(value);
  if (timestampMs === null) {
    return "尚未核验";
  }
  const date = new Date(timestampMs);
  const now = new Date();
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();
  return new Intl.DateTimeFormat(
    "zh-CN",
    sameDay
      ? {
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
          hour12: false,
        }
      : {
          dateStyle: "short",
          timeStyle: "medium",
          hour12: false,
        },
  ).format(date);
}

const quotaWindowLabels: Record<
  (typeof MANAGED_AUTH_QUOTA_WINDOW_IDS)[number],
  string
> = {
  five_hour: "5 小时",
  seven_day: "7 天",
  seven_day_fable: "7 天 Fable",
  seven_day_opus: "7 天 Opus",
  seven_day_sonnet: "7 天 Sonnet",
  "30_day": "30 天",
  weekly_limit: "每周",
  monthly: "每月",
  credits: "额度",
};

export function managedAuthQuotaWindowLabel(
  windowId: ManagedAuthQuotaWindowId,
): string {
  if ((MANAGED_AUTH_QUOTA_WINDOW_IDS as readonly string[]).includes(windowId)) {
    return quotaWindowLabels[
      windowId as (typeof MANAGED_AUTH_QUOTA_WINDOW_IDS)[number]
    ];
  }
  if (windowId.endsWith("_hour")) return `${windowId.slice(0, -5)} 小时`;
  if (windowId.endsWith("_day")) return `${windowId.slice(0, -4)} 天`;
  return windowId;
}

export function formatManagedAuthQuotaWindow(
  window: ManagedAuthQuotaWindow,
): string {
  const reset = window.resetsAt
    ? `，${formatAuthenticatedAt(window.resetsAt)} 重置`
    : "";
  return `${managedAuthQuotaWindowLabel(window.windowId)}剩余 ${window.remainingPercent}%${reset}`;
}

export function accountQuotaCopy({
  quota,
  pending,
  reason,
  compact = false,
}: {
  quota: ManagedAuthAccountQuota | null;
  pending: boolean;
  reason: ManagedAuthReasonCode | null;
  compact?: boolean;
}): string {
  if (quota?.status === "available" || quota?.status === "stale") {
    const stale =
      quota.status === "stale" ||
      reason !== null ||
      Date.now() - Date.parse(quota.checkedAt) >= 900_000;
    const windows = compact
      ? quota.windows
          .slice(0, 3)
          .map((window) =>
            formatManagedAuthQuotaWindow({ ...window, resetsAt: null }),
          )
          .join(" · ")
      : quota.windows.map(formatManagedAuthQuotaWindow).join("；");
    return stale ? `已过时 · ${windows}` : windows;
  }
  if (quota?.status === "native_refresh_required") {
    return "请重新登录以读取额度";
  }
  if (quota?.status === "requires_reauth" || reason === "requires_reauth") {
    return "登录已失效，请重新登录。";
  }
  if (pending && quota === null) return "正在读取额度";
  if (
    quota?.reasonCode === "refresh_rate_limited" ||
    reason === "refresh_rate_limited"
  ) {
    return "查询频繁，请稍后再试";
  }
  return "暂不可查";
}

const accountHealthRank: Record<ManagedAuthHealth, number> = {
  requires_reauth: 0,
  migration_blocked: 1,
  unavailable: 2,
  checking: 3,
  ready: 4,
};

export function sortManagedAuthAccounts(
  accounts: ManagedAuthAccountSummary[],
  connections: ManagedAuthConnectionSummary[],
  preferredConsumer: ManagedAuthConsumer | null,
): ManagedAuthAccountSummary[] {
  const preferredAccountIds = new Set(
    preferredConsumer === null
      ? []
      : connections
          .filter(
            (connection) =>
              connection.consumer === preferredConsumer &&
              connection.accountId !== null,
          )
          .map((connection) => connection.accountId as string),
  );
  return accounts.slice().sort((left, right) => {
    const health =
      accountHealthRank[left.health] - accountHealthRank[right.health];
    if (health !== 0) return health;
    const preferred =
      Number(preferredAccountIds.has(right.accountId)) -
      Number(preferredAccountIds.has(left.accountId));
    if (preferred !== 0) return preferred;
    const defaults = Number(right.isDefault) - Number(left.isDefault);
    if (defaults !== 0) return defaults;
    const leftTime = left.lastAuthenticatedAt
      ? Date.parse(left.lastAuthenticatedAt)
      : 0;
    const rightTime = right.lastAuthenticatedAt
      ? Date.parse(right.lastAuthenticatedAt)
      : 0;
    if (leftTime !== rightTime) return rightTime - leftTime;
    return left.login.localeCompare(right.login);
  });
}

export function loginStagePresentation(stage: ManagedAuthLoginStage): {
  title: string;
  description?: string;
} {
  switch (stage) {
    case "preparing":
      return {
        title: "正在准备官方登录",
      };
    case "opening_browser":
      return {
        title: "正在打开官方登录页",
        description: "请在浏览器中继续。",
      };
    case "awaiting_user":
      return {
        title: "等待你完成官方登录",
        description: "此窗口可以暂时关闭，登录会在后台继续。",
      };
    case "exchanging_code":
      return {
        title: "正在确认官方登录",
      };
    case "awaiting_confirmation":
      return {
        title: "请核对登录账号",
        description: "请在 3 分钟内确认，超时后需要重新登录。",
      };
    case "saving_account":
      return {
        title: "正在保存账号",
      };
    case "connecting_consumer":
      return {
        title: "正在连接软件",
      };
    case "verifying":
      return {
        title: "正在检查账号保存结果",
      };
    case "completed":
      return {
        title: "账号已保存",
        description: "账号已保存，可在软件连接中使用。",
      };
    case "partial":
      return {
        title: "账号已保存",
        description: "仍有软件连接需要处理。",
      };
    case "failed":
      return {
        title: "登录未完成",
        description: "请重新登录。",
      };
    case "cancelled":
      return {
        title: "登录已取消",
      };
    case "expired":
      return {
        title: "登录已过期",
        description: "请重新发起登录。",
      };
  }
}

export function connectionPhaseCopy(
  connection: ManagedAuthConnectionSummary,
  account?: ManagedAuthAccountSummary | null,
): {
  title: string;
  next: string;
  explainedReason?: ManagedAuthReasonCode;
} {
  const storeIssue = connection.reasonCodes.find((reason) =>
    reason.startsWith("opencode_store_"),
  );
  if (connection.consumer === "opencode" && storeIssue) {
    return {
      title: "暂时无法确认 OpenCode 登录状态",
      next: reasonCopies[storeIssue],
    };
  }
  const name = managedAuthConsumerLabel(connection.consumer);
  const nativeOfficial = connection.requestMode === "official_subscription";
  const forwarded =
    connection.requestMode === "third_party_api" ||
    connection.requestMode === "provider_connections";
  const source = connection.requestProviderLabel
    ? normalizeManagedAuthProviderDisplayName(connection.requestProviderLabel)
    : "第三方 API";
  const nativeProjectionUnavailable = connection.reasonCodes.includes(
    "native_projection_unavailable",
  );

  // Five-dimensional independent evaluation:
  // 1) connection/account credential health, 2) pending restart,
  // 3) checking/unavailable, 4) account presence + native projection capability,
  // 5) live connection.
  if (connection.authStatus === "requires_reauth") {
    return {
      title: "需要重新登录",
      next: "请重新登录此账号后刷新连接。",
    };
  }
  if (
    connection.pendingRestart ||
    connection.authStatus === "pending_restart"
  ) {
    if (connection.consumer === "codex" && nativeOfficial) {
      return {
        title: "配置已写入，等待重启",
        next: "请完全退出并重新打开 Codex，重启后将使用此官方账号生效。",
      };
    }
    if (connection.consumer === "codex" && forwarded) {
      return {
        title: "配置已写入，等待重启",
        next: `当前使用第三方转发（${source}），请完全退出并重新打开 Codex 使配置生效。`,
      };
    }
    return {
      title: "配置已写入，等待重启",
      next: `请完全退出并重新打开 ${name} 使配置生效。`,
    };
  }
  if (connection.authStatus === "checking") {
    return {
      title: "正在读取连接",
      next: "正在读取连接状态…",
    };
  }
  if (connection.authStatus === "unavailable") {
    return {
      title: "状态不可用",
      next: "点击「刷新状态」重新核验连接。",
    };
  }
  if (nativeProjectionUnavailable) {
    if (connection.accountId === null) {
      return {
        title: "未连接",
        next: `请在 ${name} 应用内完成官方登录。`,
      };
    }
    if (account?.health === "requires_reauth") {
      return {
        title: "需要重新登录",
        next: "此账号的登录凭据已失效，请重新登录。",
      };
    }
    if (account?.health === "migration_blocked") {
      return {
        title: "需要完成迁移",
        next: "旧账号数据尚未完成安全迁移，请先完成迁移。",
      };
    }
    if (account?.health === "checking") {
      return {
        title: "正在确认",
        next: "正在读取账号状态…",
      };
    }
    if (account?.health === "unavailable") {
      return {
        title: "状态待核对",
        next: "点击「刷新状态」重新检查账号与连接状态。",
      };
    }
    return {
      title: "已保存账号，暂不支持自动同步",
      explainedReason: "native_projection_unavailable",
      next: `请在 ${name} 应用内完成官方登录；当前账号仅保存在 FyAgent 中。`,
    };
  }
  if (connection.authStatus === "connected") {
    if (connection.consumer === "codex" && nativeOfficial) {
      return {
        title: "已生效",
        next: "Codex 已使用此官方账号；如界面未刷新，请重新打开 Codex。",
      };
    }
    if (connection.consumer === "codex" && forwarded) {
      return {
        title: connection.officialSessionPreserved
          ? `当前请求走 ${source}（官方登录已保留）`
          : `当前请求走 ${source}`,
        next: "",
      };
    }
    if (connection.consumer === "fyagent_proxy") {
      return {
        title: "本机转发已接通",
        next: "订阅账号正通过 FyAgent 本机代理转发，请保持 FyAgent 运行。",
      };
    }
    return {
      title: "已生效",
      next: `${name} 已连接此账号。`,
    };
  }
  if (connection.authStatus === "disconnected") {
    const external = codexExternalLogin(connection);
    if (external === "retained") {
      return {
        title: "当前登录仅保留在 Codex 中",
        next: connection.allowedActions.includes("reapply_account")
          ? "FyAgent 未导入该账号。你仍可改用已保存的账号。"
          : "",
        explainedReason: "native_only",
      };
    }
    if (external === "changed") {
      return {
        title: "Codex 登录已在外部变更",
        next: "请核对当前登录，再决定是否更改关联。",
        explainedReason: "external_change_detected",
      };
    }
    if (
      connection.accountId !== null &&
      account?.health === "requires_reauth"
    ) {
      return {
        title: "需要重新登录",
        next: "此账号的登录凭据已失效，请重新登录。",
      };
    }
    return {
      title: connection.accountId ? "账号已保存，尚未连接" : "尚未连接",
      next: connection.accountId
        ? `点击「连接账号」即可绑定到 ${name}。`
        : `请先登录官方账号，再连接到 ${name}。`,
    };
  }
  return {
    title: "状态待核对",
    next: "点击「刷新状态」重新核验连接。",
  };
}

export function connectionActionLabel(
  action: ManagedAuthConnectionAction,
  connection?: Partial<
    Pick<
      ManagedAuthConnectionSummary,
      "authStatus" | "consumer" | "accountId" | "reasonCodes"
    >
  >,
): string {
  switch (action) {
    case "connect_account":
      return "连接账号";
    case "switch_account":
      return "切换账号";
    case "adopt_external":
      return "采用外部登录";
    case "reapply_account":
      return "重新应用所选账号";
    case "disconnect":
      return connection?.authStatus === "disconnected"
        ? "恢复第三方模型来源"
        : "断开";
    case "refresh":
      return connection?.reasonCodes?.includes("refresh_paused")
        ? "解除本地暂停"
        : "刷新状态";
    case "restart":
      return "立即重启";
    case "open_consumer":
      return connection?.consumer === "grokbuild" &&
        connection.accountId === null &&
        connection.reasonCodes?.includes("native_projection_unavailable")
        ? "打开 Grok Build"
        : "打开软件";
    case "switch_to_official":
      return "切回官方";
  }
}

export function accountPageConnectionActionLabel(
  action: ManagedAuthConnectionAction,
  connection?: Pick<ManagedAuthConnectionSummary, "authStatus">,
): string {
  switch (action) {
    case "connect_account":
      return "用此账号连接";
    case "switch_account":
      return "切换到此账号";
    case "switch_to_official":
      return "切回官方";
    default:
      return connectionActionLabel(action, connection);
  }
}

const ACCOUNT_PAGE_CONNECTION_ACTIONS: ManagedAuthConnectionAction[] = [
  "switch_to_official",
  "connect_account",
  "switch_account",
  "disconnect",
];

export function accountPageConnectionActions(
  connection: ManagedAuthConnectionSummary,
  accountId: string,
): ManagedAuthConnectionAction[] {
  const actions = ACCOUNT_PAGE_CONNECTION_ACTIONS.filter((action) => {
    if (!connection.allowedActions.includes(action)) return false;
    if (action === "switch_to_official") {
      return connection.accountId === accountId;
    }
    if (
      connection.accountId === accountId &&
      connection.authStatus === "disconnected"
    ) {
      return (
        action === "connect_account" ||
        action === "switch_account" ||
        action === "disconnect"
      );
    }
    return connection.accountId !== accountId;
  });
  return actions;
}

export function linkedConnectionsForAccount(
  account: ManagedAuthAccountSummary,
  connections: ManagedAuthConnectionSummary[],
): ManagedAuthConnectionSummary[] {
  return connections.filter(
    (connection) =>
      connection.accountId === account.accountId &&
      connection.authStatus !== "disconnected" &&
      !connection.reasonCodes.includes("native_projection_unavailable"),
  );
}

export function connectableConnectionsForAccount(
  account: ManagedAuthAccountSummary,
  connections: ManagedAuthConnectionSummary[],
): ManagedAuthConnectionSummary[] {
  if (account.health !== "ready") return [];
  return connections.filter((connection) => {
    if (connection.provider !== account.provider) return false;
    if (connection.reasonCodes.includes("native_projection_unavailable"))
      return false;
    const alreadyLive =
      connection.accountId === account.accountId &&
      connection.authStatus !== "disconnected";
    if (alreadyLive) return false;
    return (
      connection.allowedActions.includes("connect_account") ||
      connection.allowedActions.includes("switch_account")
    );
  });
}

export function loginRequiredConnectionsForAccount(
  account: ManagedAuthAccountSummary,
  connections: ManagedAuthConnectionSummary[],
  providers: ManagedAuthProviderSummary[],
): ManagedAuthConnectionSummary[] {
  if (account.health !== "ready") return [];
  const provider = providers.find((item) => item.provider === account.provider);
  if (!provider?.available) return [];
  const connectableIds = new Set(
    connectableConnectionsForAccount(account, connections).map(
      (connection) => connection.connectionId,
    ),
  );
  return connections.filter((connection) => {
    if (connection.provider !== account.provider) return false;
    if (!provider.consumers.includes(connection.consumer)) return false;
    if (codexExternalLogin(connection)) return false;
    if (
      connection.authStatus !== "disconnected" ||
      connection.reasonCodes.some(
        (reason) =>
          reason === "native_projection_unavailable" ||
          reason === "observer_unavailable" ||
          reason === "connection_unavailable",
      )
    )
      return false;
    if (connection.accountId !== null) return false;
    if (connectableIds.has(connection.connectionId)) return false;
    return true;
  });
}

export type LoginOverviewVerificationState =
  | { status: "idle" }
  | { status: "checking" }
  | { status: "confirmed"; accountId: string }
  | { status: "pending_verification"; accountId: string; message?: string };

export function loginSessionHeading(
  session: ManagedAuthLoginSessionSnapshot,
  verificationState: LoginOverviewVerificationState = { status: "idle" },
): {
  title: string;
  description?: string;
} {
  if (session.stage === "completed" || session.stage === "partial") {
    if (verificationState.status === "checking") {
      return {
        title: "正在核验账号状态",
        description: "正在检查账号列表，确认本次登录结果…",
      };
    }
    if (verificationState.status === "confirmed") {
      return loginStagePresentation(session.stage);
    }
    return {
      title: "账号状态待核验",
      description:
        verificationState.status === "pending_verification" &&
        verificationState.message
          ? verificationState.message
          : "登录流程已结束，但暂未在账号列表中确认此账号。请点击「重新核验」刷新状态。",
    };
  }
  return loginStagePresentation(session.stage);
}

export function loginSessionTargetCopy(
  session: ManagedAuthLoginSessionSnapshot,
  verificationState: LoginOverviewVerificationState = { status: "idle" },
): string {
  const consumerName = session.consumer
    ? managedAuthConsumerLabel(session.consumer)
    : null;

  if (session.review)
    return consumerName ? `登录用途为 ${consumerName}` : "仅保存账号";
  if (session.purpose === "reauthenticate") {
    if (!session.terminal) {
      return "正在更新原账号的登录凭据";
    }
    if (session.stage === "cancelled") {
      return "已取消重新登录，原账号未更改";
    }
    if (session.stage === "failed" || session.stage === "expired") {
      return "重新登录结果待核对，请刷新账号列表。";
    }
    if (verificationState.status === "checking") {
      return "正在核验原账号更新结果";
    }
    if (verificationState.status === "confirmed") {
      return "原账号凭据已更新";
    }
    return "原账号状态待核验，不会自动更改软件连接";
  }

  if (consumerName) {
    if (!session.terminal) {
      return `将用于 ${consumerName}；授权完成后需单独确认文件更改`;
    }
    if (session.stage === "cancelled") {
      return `已取消登录，未保存用于 ${consumerName} 的账号`;
    }
    if (session.stage === "failed") {
      return `暂时无法确认 ${consumerName} 的账号是否已保存，请刷新账号列表。`;
    }
    if (session.stage === "expired") {
      return `登录已过期，未保存用于 ${consumerName} 的账号`;
    }
    if (verificationState.status === "checking") {
      return `正在核验用于 ${consumerName} 的账号保存结果`;
    }
    if (verificationState.status === "confirmed") {
      return `已保存用于 ${consumerName} 的账号；连接前需在确认窗口检查更改`;
    }
    return `账号待核验，不会自动应用到 ${consumerName}`;
  }

  if (!session.terminal) {
    return "仅保存账号";
  }
  if (session.stage === "cancelled") {
    return "已取消登录，未保存账号";
  }
  if (session.stage === "failed") {
    return "暂时无法确认账号是否已保存，请刷新账号列表。";
  }
  if (session.stage === "expired") {
    return "登录已过期，未保存账号";
  }
  if (verificationState.status === "checking") {
    return "正在核验账号保存结果";
  }
  if (verificationState.status === "confirmed") {
    return "仅保存账号";
  }
  return "账号状态待核验";
}

export function sessionSummary(
  session: ManagedAuthLoginSessionSnapshot,
  verificationState?: LoginOverviewVerificationState,
): string {
  const stage = loginSessionHeading(session, verificationState);
  const reason = managedAuthReasonCopy(session.reasonCode);
  return reason ? `${stage.title}：${reason}` : stage.title;
}
