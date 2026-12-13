import {
  isValidCheckedAtMs,
  type StateDiagnosticsErrorCode,
  type StateDiagnosticsEvidence,
  type StateDiagnosticsLayer,
  type StateDiagnosticsLayerKey,
  type StateDiagnosticsStatus,
} from "../state-diagnostics";

export type DiagnosticsBadgeTone =
  | "neutral"
  | "accent"
  | "warning"
  | "ok"
  | "danger";

export interface DiagnosticsBadgeMeta {
  readonly label: string;
  readonly tone: DiagnosticsBadgeTone;
}

export interface DiagnosticsLayerMeta {
  readonly key: StateDiagnosticsLayerKey;
  readonly title: string;
  readonly scope: string;
}

export const DIAGNOSTICS_LAYER_META: readonly DiagnosticsLayerMeta[] = [
  {
    key: "database",
    title: "本机记录",
    scope: "FyAgent 本地保存的配置来源与关联记录",
  },
  {
    key: "configuration",
    title: "配置文件",
    scope: "目标软件在磁盘上的配置内容",
  },
  {
    key: "credentials",
    title: "凭据状态",
    scope: "密钥、登录凭据与加密仓可用情况",
  },
  {
    key: "adoption",
    title: "软件生效",
    scope: "目标软件重启与加载状态的本地记录",
  },
] as const;

const STATUS_BADGE_MAP: Readonly<
  Record<StateDiagnosticsStatus, DiagnosticsBadgeMeta>
> = {
  normal: { label: "正常", tone: "ok" },
  error: { label: "异常", tone: "danger" },
  locked: { label: "已锁定", tone: "warning" },
  expired: { label: "已过期", tone: "danger" },
  drift: { label: "已偏离", tone: "warning" },
  unknown: { label: "未知", tone: "neutral" },
  not_applicable: { label: "不适用", tone: "neutral" },
};

const EVIDENCE_COPY_MAP: Readonly<Record<StateDiagnosticsEvidence, string>> = {
  unsupported_target: "该软件当前不支持这项诊断检查。",
  read_failed: "读取本机状态失败，请检查文件权限后重新检查。",
  no_managed_source: "尚未为该软件配置受管来源记录。",
  source_present: "已检测到对应的本地受管记录。",
  invalid_record: "本机数据库中的记录格式损坏，无法正常读取。",
  binding_missing: "缺少与当前配置的关联关系，建议核对后再处理。",
  file_missing: "未找到该软件的目标配置文件。",
  invalid_file: "目标配置文件内容损坏或无法解析，请勿直接覆盖原文件。",
  syntax_only: "仅检查了配置文件语法，未逐项比对字段内容。",
  fields_match: "目标配置文件中的关键字段与本机记录一致。",
  fields_changed: "目标配置文件中的字段已被外部修改，与本机记录不一致。",
  metadata_unavailable: "暂时无法读取配置文件元信息，无法完整比对。",
  credential_missing: "未找到该软件所需的凭据，可能需要重新填写或登录。",
  credential_revoked: "该软件的凭据已被撤销或失效，需要重新授权。",
  vault_locked: "凭据仓当前已锁定，请先解锁后再重新检查。",
  credential_expired: "该软件的凭据已过期，请更新凭据或重新登录。",
  no_managed_credential: "该软件当前无需由 FyAgent 托管凭据。",
  pending_reload:
    "已记录待重启，需重新打开目标软件才能加载最新配置；此处仅表示待重启，不能确认目标软件当前正在使用新配置。",
  no_adoption_proof:
    "仅检查了本机记录与文件，无法直接确认目标软件运行中是否加载了最新配置。",
  state_changed: "检查过程中本机状态发生了变化，请点击“重新检查”获取最新结果。",
};

const ERROR_COPY_MAP: Readonly<Record<StateDiagnosticsErrorCode, string>> = {
  invalid_target: "未识别目标软件，无法读取诊断状态。",
  target_mismatch:
    "返回的诊断结果与当前目标软件不一致，已拦截显示，请点击“重新检查”。",
  invalid_timestamp: "返回的更新时间无效，已拦截显示，请点击“重新检查”。",
  unknown_status: "返回了无法识别的诊断状态，已拦截显示，请点击“重新检查”。",
  unknown_evidence: "返回了无法识别的检查依据，已拦截显示，请点击“重新检查”。",
  invalid_payload: "返回的诊断数据格式无效，已拦截显示，请点击“重新检查”。",
  native_only: "状态诊断仅在 FyAgent 桌面应用中可用。",
  timeout: "检查耗时过长，已停止等待。请点击“重新检查”再试。",
  read_failed: "暂时无法读取该软件的本机诊断状态，请点击“重新检查”再试。",
};

const checkedAtFormatter = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});

export function describeLayerBadge(
  layerKey: StateDiagnosticsLayerKey,
  layer: StateDiagnosticsLayer,
): DiagnosticsBadgeMeta {
  if (
    layerKey === "credentials" &&
    layer.status === "normal" &&
    layer.evidence === "source_present"
  ) {
    return { label: "仅见关联记录", tone: "neutral" };
  }
  if (layerKey === "adoption") {
    if (layer.evidence === "pending_reload") {
      return { label: "待重启", tone: "warning" };
    }
    if (layer.evidence === "no_adoption_proof") {
      return layer.status === "normal" || layer.status === "unknown"
        ? { label: "未直接观测", tone: "neutral" }
        : STATUS_BADGE_MAP[layer.status];
    }
    if (layer.status === "normal") {
      return { label: "仅见本地记录", tone: "neutral" };
    }
  }

  if (
    layerKey === "configuration" &&
    layer.evidence === "syntax_only" &&
    layer.status === "normal"
  ) {
    return { label: "仅检查语法", tone: "warning" };
  }

  return STATUS_BADGE_MAP[layer.status];
}

export function describeLayerEvidence(
  layerKey: StateDiagnosticsLayerKey,
  layer: StateDiagnosticsLayer,
): string {
  if (layerKey === "credentials" && layer.evidence === "metadata_unavailable") {
    return "仅凭本机记录无法确认凭据是否可用。检查不会刷新登录状态。";
  }
  if (layer.evidence === "source_present") {
    if (layerKey === "database") {
      return "本机数据库中存在该软件的受管来源记录。";
    }
    if (layerKey === "credentials") {
      return "已找到凭据关联记录，尚无法确认凭据是否可用。";
    }
  }
  return EVIDENCE_COPY_MAP[layer.evidence];
}

export function describeDiagnosticsError(
  code: StateDiagnosticsErrorCode,
): string {
  return ERROR_COPY_MAP[code];
}

export function formatCheckedAtMs(checkedAtMs: number): string {
  if (!isValidCheckedAtMs(checkedAtMs)) {
    return "时间无效";
  }
  return checkedAtFormatter.format(new Date(checkedAtMs));
}
