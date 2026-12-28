import { useId, useRef } from "react";

import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type { DialogOriginRef } from "../../ui/dialogOrigin";
import { usePersistentVisibility } from "../../ui/PersistentSurface";
import { InlineNotice, Spinner } from "../../ui/primitives";
import type {
  DatabaseRecoveryPort,
  DatabaseRestoreOutcome,
} from "../database-recovery";
import { useDatabaseRecoverySession } from "./useDatabaseRecoverySession";

import "./database-recovery.css";

function formatBackupTimestamp(createdAt: string): string {
  if (!createdAt) return "时间未知";
  const date = new Date(createdAt);
  if (Number.isNaN(date.getTime())) return "时间未知";
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  const hours = String(date.getHours()).padStart(2, "0");
  const minutes = String(date.getMinutes()).padStart(2, "0");
  const seconds = String(date.getSeconds()).padStart(2, "0");
  return `${year}-${month}-${day} ${hours}:${minutes}:${seconds}`;
}

function formatBackupSize(sizeBytes: number): string {
  if (!Number.isFinite(sizeBytes) || sizeBytes < 0) return "大小未知";
  if (sizeBytes < 1024) return `${sizeBytes} B`;
  if (sizeBytes < 1024 * 1024) {
    const kb = sizeBytes / 1024;
    return `${kb >= 100 ? Math.round(kb) : Number(kb.toFixed(1))} KB`;
  }
  if (sizeBytes < 1024 * 1024 * 1024) {
    const mb = sizeBytes / (1024 * 1024);
    return `${mb >= 100 ? Math.round(mb) : Number(mb.toFixed(2))} MB`;
  }
  const gb = sizeBytes / (1024 * 1024 * 1024);
  return `${Number(gb.toFixed(2))} GB`;
}

function resultCopy(outcome: DatabaseRestoreOutcome): string {
  if (outcome.publication === "unknown") {
    return "无法确认数据库是否已替换。请保留现有数据库和备份，可检查当前数据库，勿重复恢复。";
  }
  if (outcome.resultCode === "restored") {
    return "数据库已恢复并完成读取检查。请重新打开相关页面核对配置与记录。";
  }
  if (
    outcome.resultCode === "readbackFailed" ||
    outcome.resultCode === "workerLost"
  ) {
    return "数据库已替换，但读取检查未完成。请保留恢复前备份并检查当前数据库，勿重复恢复。";
  }
  if (outcome.resultCode === "precheckFailed") {
    return "备份文件未通过安全预检，已阻止恢复，当前数据库未被替换。请换选其他备份或刷新后重试。";
  }
  if (
    outcome.resultCode === "safetyBackupFailed" ||
    outcome.resultCode === "archiveFailed"
  ) {
    return "恢复前备份或目录写入失败，当前数据库未被替换。请检查磁盘空间和权限后重试。";
  }
  return "恢复未完成，当前数据库未被替换。检查磁盘空间与版本兼容性后可重试一次。";
}

/** The composition owner must retain this controlled component across closes. */
export function DatabaseRecoveryDialog({
  open,
  originRef,
  onClose,
  port,
}: {
  open: boolean;
  originRef: DialogOriginRef | undefined;
  onClose: () => void;
  port: DatabaseRecoveryPort;
}) {
  const visible = usePersistentVisibility();
  const session = useDatabaseRecoverySession(port, open && visible);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const selectionId = useId();
  const close = () => {
    session.revoke();
    onClose();
  };

  return (
    <Dialog
      open={open}
      originRef={originRef}
      initialFocusRef={cancelRef}
      onOpenChange={(next) => {
        if (!next) close();
      }}
      title="本机备份与恢复"
      description="用所选 .db 备份替换当前本机数据库；替换前会自动备份现有数据库。"
      size="comfortable"
      presentationKey={
        session.restoring
          ? "restoring"
          : session.outcome || session.unconfirmed
            ? "result"
            : "select"
      }
      actions={
        <>
          <Button ref={cancelRef} onClick={close}>
            关闭
          </Button>
          <Button
            disabled={session.loading || session.restoring}
            onClick={() => void session.refresh()}
          >
            刷新备份
          </Button>
          {(session.outcome || session.unconfirmed) && !session.restoring && (
            <Button
              disabled={session.checking}
              onClick={() => void session.checkReadability()}
            >
              {session.checking ? "正在检查…" : "检查当前数据库"}
            </Button>
          )}
          {!session.writesBlocked && !session.retryExhausted && (
            <Button
              className="fy-control-button-primary"
              disabled={!session.canRestore}
              onClick={() => void session.restore()}
            >
              {session.restoring
                ? "正在恢复…"
                : session.outcome
                  ? "重试恢复"
                  : "确认恢复"}
            </Button>
          )}
        </>
      }
    >
      <div className="fy-database-recovery">
        {session.loading && <Spinner label="正在读取本机备份" />}
        {session.listError && (
          <InlineNotice tone="warning">
            无法读取本机备份列表，请刷新后检查。
          </InlineNotice>
        )}
        {!session.loading &&
          !session.listError &&
          session.backups.length === 0 && <p>没有可用的本机 .db 备份。</p>}
        {session.backups.length > 0 && (
          <fieldset
            className="fy-database-recovery-list"
            disabled={
              session.loading ||
              session.restoring ||
              session.writesBlocked ||
              session.retryExhausted
            }
          >
            <legend>选择本机 .db 备份</legend>
            {session.backups.map((entry) => (
              <label
                className="fy-database-recovery-option"
                key={entry.filename}
              >
                <input
                  type="radio"
                  name={selectionId}
                  checked={session.selected === entry.filename}
                  onChange={() => session.select(entry.filename)}
                />
                <span>
                  <code>{entry.filename}</code>
                  <small>
                    {formatBackupTimestamp(entry.createdAt)} ·{" "}
                    {formatBackupSize(entry.sizeBytes)}
                  </small>
                </span>
              </label>
            ))}
          </fieldset>
        )}
        {session.selected && !session.writesBlocked && !session.restoring && (
          <p>
            确认后将恢复 <code>{session.selected}</code>
            ；原副本会保留。若包含本机加密凭据，迁移到其他设备后需重新登录；旧版明文密钥仍需妥善保管，请勿分享
            .db 备份。
          </p>
        )}
        {session.restoring && (
          <InlineNotice>
            正在恢复 <code>{session.operationFilename}</code>
            。关闭对话不会取消已经开始的恢复。
          </InlineNotice>
        )}
        {session.outcome && (
          <InlineNotice
            tone={
              session.outcome.resultCode === "restored" &&
              session.outcome.warnings.length === 0
                ? "info"
                : "warning"
            }
          >
            <p>{resultCopy(session.outcome)}</p>
            <p>
              所选副本：<code>{session.operationFilename}</code>
            </p>
            {session.outcome.safetyBackupFilename && (
              <p>
                恢复前备份：<code>{session.outcome.safetyBackupFilename}</code>
              </p>
            )}
            {session.outcome.warnings.includes("reauthenticationRequired") && (
              <p>
                有些账号的登录状态无法核实，已暂停使用。请到「账号与认证」重新登录。
              </p>
            )}
            {session.outcome.warnings.includes("projectionFailed") && (
              <p>数据库已恢复，但部分应用配置写入未完成，请检查各应用配置。</p>
            )}
            {session.outcome.warnings.includes("retentionFailed") && (
              <p>
                旧备份清理未完成，恢复前备份已保留。请保留这些文件并检查备份目录。
              </p>
            )}
          </InlineNotice>
        )}
        {session.unconfirmed && !session.restoring && (
          <InlineNotice tone="warning">
            无法确认数据库是否已替换。请保留现有数据库和备份，可检查当前数据库，勿重复恢复。
          </InlineNotice>
        )}
        {session.retryExhausted &&
          session.outcome?.publication === "notCommitted" && (
            <p>
              本次重试已用完。请保留现有数据库和备份，处理问题后重启应用再检查。
            </p>
          )}
        {session.writesBlocked &&
          !session.restoring &&
          session.outcome?.resultCode !== "restored" && (
            <p>
              刷新仅重新读取备份列表，不会再次替换数据库；列表可读不能确认数据库内容已恢复。
            </p>
          )}
        {session.readability && (
          <InlineNotice
            tone={session.readability.state === "readable" ? "info" : "warning"}
          >
            {session.readability.state === "readable"
              ? "当前数据库可读取。此检查不能确认它已恢复为所选副本，原恢复结果仍保留。"
              : "无法确认当前数据库可读取。请保留数据库和备份，检查磁盘与权限后再试。"}
          </InlineNotice>
        )}
        <details className="fy-database-recovery-types">
          <summary>恢复前说明与限制</summary>
          <ul className="fy-database-recovery-notes">
            <li>
              <strong>私有 .db 备份</strong>
              ：完整保存本机数据库，可能含登录凭据，请勿分享；若包含本机加密凭据，迁移到其他设备后需重新登录，旧版明文密钥仍需妥善保管。
            </li>
            <li>
              <strong>换机迁移</strong>
              ：如需将配置带到新电脑，请使用顶部「环境迁移与远程推送」导出换机迁移包。
            </li>
          </ul>
        </details>
      </div>
    </Dialog>
  );
}
