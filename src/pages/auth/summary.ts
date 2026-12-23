import {
  MANAGED_AUTH_CONSUMERS,
  type ManagedAuthAccountSummary,
  type ManagedAuthConnectionSummary,
  type ManagedAuthConsumer,
  type ManagedAuthOverview,
} from "../../shared/features/managed-auth";
import {
  accountHealthPresentation,
  connectionStatusPresentation,
  type AuthTone,
} from "./presentation";

type SummaryState = ManagedAuthConnectionSummary["authStatus"] | "saved";

const CONNECTION_STATE_PRIORITY: SummaryState[] = [
  "requires_reauth",
  "pending_restart",
  "unavailable",
  "checking",
  "saved",
  "disconnected",
];

function connectionSummaryState(
  connection: ManagedAuthConnectionSummary,
  account?: ManagedAuthAccountSummary | null,
): SummaryState {
  if (connection.authStatus === "requires_reauth") {
    return "requires_reauth";
  }
  if (
    connection.pendingRestart ||
    connection.authStatus === "pending_restart"
  ) {
    return "pending_restart";
  }
  if (connection.authStatus === "unavailable") {
    return "unavailable";
  }
  if (connection.authStatus === "checking") {
    return "checking";
  }
  if (connection.reasonCodes.includes("native_projection_unavailable")) {
    if (connection.accountId === null) {
      return "disconnected";
    }
    if (account?.health === "requires_reauth") return "requires_reauth";
    if (
      account?.health === "unavailable" ||
      account?.health === "migration_blocked"
    ) {
      return "unavailable";
    }
    if (account?.health === "checking") return "checking";
    return "saved";
  }
  if (connection.authStatus === "connected") {
    return "connected";
  }
  if (
    connection.authStatus === "disconnected" &&
    connection.accountId !== null
  ) {
    if (account?.health === "requires_reauth") return "requires_reauth";
    return "saved";
  }
  return connection.authStatus;
}

function statePresentation(state: SummaryState) {
  return state === "saved"
    ? { label: "账号已保存", tone: "warning" as const }
    : connectionStatusPresentation(state);
}

export function connectionPresentation(
  connection: ManagedAuthConnectionSummary,
  account?: ManagedAuthAccountSummary | null,
) {
  return statePresentation(connectionSummaryState(connection, account));
}

export function isProxyConsumerVisible(
  overview: Pick<ManagedAuthOverview, "connections" | "activeSessions">,
): boolean {
  if (
    overview.activeSessions.some(
      (session) => !session.terminal && session.consumer === "fyagent_proxy",
    )
  ) {
    return true;
  }
  return overview.connections.some(
    (connection) =>
      connection.consumer === "fyagent_proxy" &&
      (connection.authStatus !== "disconnected" ||
        connection.accountId !== null ||
        connection.requestMode !== "none" ||
        connection.pendingRestart ||
        connection.reasonCodes.length > 0),
  );
}

export function visibleConsumersForOverview(
  overview: Pick<ManagedAuthOverview, "connections" | "activeSessions">,
): ManagedAuthConsumer[] {
  const presentConsumers = new Set(
    overview.connections.map((connection) => connection.consumer),
  );
  const showProxy = isProxyConsumerVisible(overview);
  return MANAGED_AUTH_CONSUMERS.filter((consumer) => {
    if (consumer === "fyagent_proxy") {
      return (
        showProxy &&
        (presentConsumers.has(consumer) ||
          overview.activeSessions.some(
            (s) => !s.terminal && s.consumer === "fyagent_proxy",
          ))
      );
    }
    return presentConsumers.has(consumer);
  });
}

export function summarizeConnections(
  connections: readonly ManagedAuthConnectionSummary[],
  accountsById?: ReadonlyMap<string, ManagedAuthAccountSummary>,
) {
  const total = connections.length;
  const states = connections.map((connection) =>
    connectionSummaryState(
      connection,
      connection.accountId ? accountsById?.get(connection.accountId) : null,
    ),
  );
  const connected = states.filter((state) => state === "connected").length;
  const needsAttention = states.some(
    (state) => statePresentation(state).tone === "warning",
  );
  const countsLabel = `${total} 个连接位置 · ${connected} 个已连接`;
  let label: string;
  let tone: AuthTone = "neutral";
  const remaining = [
    ...new Set(states.filter((state) => state !== "connected")),
  ];
  if (total === 0) {
    label = "暂时没有可管理的连接";
  } else if (connected === total) {
    label = total === 1 ? "已连接" : `已连接 ${connected}/${total}`;
    tone = "accent";
  } else if (connected > 0) {
    label = `部分连接 ${connected}/${total}`;
    tone = needsAttention ? "warning" : "neutral";
  } else {
    const primary =
      CONNECTION_STATE_PRIORITY.find((state) => states.includes(state)) ??
      "unavailable";
    ({ label, tone } = statePresentation(primary));
  }
  const remainingLabels = remaining
    .map((state) => statePresentation(state).label)
    .filter((item) => item !== label);
  const summary =
    remainingLabels.length > 0
      ? `${label} · ${remainingLabels.join("、")}`
      : label;
  return {
    total,
    connected,
    countsLabel,
    summary,
    label,
    tone,
    needsAttention,
  };
}

export function summarizeVisibleSoftware(overview: ManagedAuthOverview) {
  const accountsById = new Map(
    overview.accounts.map((account) => [account.accountId, account]),
  );
  const visibleConsumers = visibleConsumersForOverview(overview);
  const visibleSet = new Set(visibleConsumers);
  const visibleConnections = overview.connections.filter((connection) =>
    visibleSet.has(connection.consumer),
  );
  const consumerSummaries = visibleConsumers.map((consumer) =>
    summarizeConnections(
      visibleConnections.filter(
        (connection) => connection.consumer === consumer,
      ),
      accountsById,
    ),
  );
  const total = visibleConsumers.length;
  const connected = consumerSummaries.filter(
    (item) => item.connected > 0,
  ).length;
  const allVisibleStates = visibleConnections.map((connection) =>
    connectionSummaryState(
      connection,
      connection.accountId ? accountsById.get(connection.accountId) : null,
    ),
  );
  const needsAttention = allVisibleStates.some(
    (state) => statePresentation(state).tone === "warning",
  );
  const countsLabel = `${total} 个软件 · ${connected} 个已连接`;
  let label: string;
  let tone: AuthTone = "neutral";
  if (total === 0) {
    label = "暂时没有可管理的连接";
  } else if (connected === total) {
    label = total === 1 ? "已连接" : `已连接 ${connected}/${total}`;
    tone = "accent";
  } else if (connected > 0) {
    label = `部分连接 ${connected}/${total}`;
    tone = needsAttention ? "warning" : "neutral";
  } else {
    const primary =
      CONNECTION_STATE_PRIORITY.find((state) =>
        allVisibleStates.includes(state),
      ) ?? "unavailable";
    ({ label, tone } = statePresentation(primary));
  }
  return {
    visibleConsumers,
    total,
    connected,
    countsLabel,
    summary: label,
    label,
    tone,
    needsAttention,
  };
}

export function summarizeAuthOverview(overview: ManagedAuthOverview) {
  const accountsById = new Map(
    overview.accounts.map((account) => [account.accountId, account]),
  );
  const connections = summarizeVisibleSoftware(overview);
  const visibleSet = new Set(connections.visibleConsumers);
  const visibleConnections = overview.connections.filter((connection) =>
    visibleSet.has(connection.consumer),
  );
  const accountStates = [
    ...new Set(
      overview.accounts
        .filter((account) => account.health !== "ready")
        .map((account) => account.health),
    ),
  ];
  const accountState = (
    ["requires_reauth", "migration_blocked", "unavailable", "checking"] as const
  ).find((state) => accountStates.includes(state));
  const connectionStates = visibleConnections.map((connection) =>
    connectionSummaryState(
      connection,
      connection.accountId ? accountsById.get(connection.accountId) : null,
    ),
  );
  const connectionState = CONNECTION_STATE_PRIORITY.find(
    (state) => state !== "disconnected" && connectionStates.includes(state),
  );
  const unknownSource = visibleConnections.some(
    (connection) =>
      connection.requestMode === "unknown" &&
      !(
        connection.accountId === null &&
        connection.authStatus === "disconnected" &&
        connection.reasonCodes.includes("native_projection_unavailable")
      ) &&
      (overview.accounts.length > 0 ||
        connection.authStatus !== "disconnected" ||
        connection.accountId !== null),
  );
  const label = accountState
    ? accountHealthPresentation(accountState).label
    : connectionState
      ? statePresentation(connectionState).label
      : unknownSource
        ? "模型来源待确认"
        : overview.accounts.length === 0
          ? "尚未保存账号"
          : connections.label;
  return {
    connections,
    label,
    needsAttention:
      accountStates.length > 0 ||
      connections.needsAttention ||
      unknownSource ||
      overview.reasonCodes.length > 0,
  };
}
