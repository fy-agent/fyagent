import { CHANGE_PLAN_CONTRACT_VERSION } from "../change-plans";
import type { ChangePlanThreeLineSummaryModel } from "../change-plans-ui/view-model";
import { directoryEntry } from "../directory";
import {
  STATE_DIAGNOSTICS_LAYERS,
  type StateDiagnosticsLayerKey,
  type StateDiagnosticsSnapshot,
} from "../state-diagnostics";
import { DIAGNOSTICS_LAYER_META } from "./presentation";

// A mounted, advisory order. No planId, executable digest, credentials or
// request body can be passed from this preview to the native apply port.
export interface DiagnosticRepairOrder {
  readonly schemaVersion: typeof CHANGE_PLAN_CONTRACT_VERSION;
  readonly origin: "diagnostic";
  readonly orderId: string;
  readonly status: "awaiting_confirmation";
  readonly evidence: StateDiagnosticsSnapshot;
  readonly humanSummary: ChangePlanThreeLineSummaryModel;
  readonly steps: readonly {
    readonly layer: StateDiagnosticsLayerKey;
    readonly title: string;
    readonly suggestion: string;
  }[];
}

function suggestion(
  snapshot: StateDiagnosticsSnapshot,
  layer: StateDiagnosticsLayerKey,
): string | undefined {
  const { status, evidence } = snapshot[layer];
  switch (layer) {
    case "database":
      if (status !== "error") return;
      if (evidence === "binding_missing")
        return "到“模型配置”核对原有来源，再到“账号与认证”的“软件连接”确认是否需要重新关联。";
      if (evidence === "invalid_record")
        return "先在“模型配置”核对原有来源。若记录损坏，请到“本机备份与恢复”核对可用备份后再决定是否恢复。";
      return;
    case "configuration":
      if (status === "error" && evidence === "invalid_file")
        return "请保留原文件，先检查格式。可到“变更历史”核对上次改动，暂勿覆盖。";
      if (
        status !== "drift" ||
        snapshot.database.status !== "normal" ||
        snapshot.database.evidence !== "source_present"
      )
        return;
      if (evidence === "fields_changed")
        return "到“模型配置”对照已保存的来源与外部修改。先保留原文件，逐项核对后再决定如何合并。";
      if (evidence === "file_missing")
        return "到“模型配置”核对原有来源和目标软件，确认文件确实缺失后再重新写入配置。";
      return;
    case "credentials":
      if (status === "locked" && evidence === "vault_locked")
        return "先解锁本机凭据仓，然后重新检查。";
      if (status === "expired" && evidence === "credential_expired")
        return "到“账号与认证”核对原账号，确认后重新登录。";
      if (
        status === "error" &&
        (evidence === "credential_missing" ||
          evidence === "credential_revoked" ||
          evidence === "binding_missing")
      )
        return "到“账号与认证”核对原账号和软件连接，确认后重新关联。使用密钥时请在“模型配置”核对原有来源。";
      return;
    case "adoption":
      if (status === "unknown" && evidence === "pending_reload") {
        const name = directoryEntry(snapshot.agentId).displayName;
        return `核对配置并保存手头的工作，退出后重新打开 ${name}，再在软件中检查实际使用的来源。`;
      }
  }
}

export function canPreviewRepair(snapshot: StateDiagnosticsSnapshot): boolean {
  return (
    (snapshot.agentId === "codex" || snapshot.agentId === "opencode") &&
    !STATE_DIAGNOSTICS_LAYERS.some(
      (key) => snapshot[key].evidence === "state_changed",
    ) &&
    STATE_DIAGNOSTICS_LAYERS.some(
      (key) => suggestion(snapshot, key) !== undefined,
    )
  );
}

export function reviewRepair(
  previous: StateDiagnosticsSnapshot,
  latest: StateDiagnosticsSnapshot,
  orderId: string,
): DiagnosticRepairOrder | null {
  if (
    previous.agentId !== latest.agentId ||
    previous.evidenceRevision !== latest.evidenceRevision ||
    STATE_DIAGNOSTICS_LAYERS.some(
      (key) =>
        previous[key].status !== latest[key].status ||
        previous[key].evidence !== latest[key].evidence,
    ) ||
    !canPreviewRepair(latest)
  )
    return null;

  return {
    schemaVersion: CHANGE_PLAN_CONTRACT_VERSION,
    orderId,
    status: "awaiting_confirmation",
    origin: "diagnostic",
    evidence: latest,
    humanSummary: {
      adoptionNote: latest.evidenceRevision
        ? "本次仅预览，未写入任何更改。请到对应入口核对后再确认。"
        : "本次仅核对了状态，无法确认具体版本，未写入任何更改。请到对应入口核对后再确认。",
      rows: [
        {
          key: "affected_software",
          label: "影响哪些软件",
          value: directoryEntry(latest.agentId).displayName,
        },
        {
          key: "permission_scope",
          label: "将开放哪些权限",
          value: "预览不会授予权限、刷新凭据或登录账号。",
        },
        {
          key: "billing_source",
          label: "将走哪份计费来源",
          value: "预览不产生费用。实际使用时的计费来源尚未核实。",
          verificationStatus: "unverified",
        },
      ],
    },
    steps: DIAGNOSTICS_LAYER_META.flatMap(({ key, title }) => {
      const next = suggestion(latest, key);
      return next ? [{ layer: key, title, suggestion: next }] : [];
    }),
  };
}
