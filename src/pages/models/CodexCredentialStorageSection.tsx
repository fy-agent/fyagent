import type {
  CredentialVaultNativeState,
  CredentialVaultStatus,
} from "../../shared/features/credential-vault";
import {
  VaultRecovery,
  type VaultRecoveryAction,
} from "../../shared/features/controls/VaultRecovery";
import { Button } from "../../shared/ui/Button";
import { Badge, Checkbox, InlineNotice } from "../../shared/ui/primitives";

export interface CodexCredentialStorageSectionProps {
  readonly vaultStatus: CredentialVaultStatus | null;
  readonly nativeUnavailable: boolean;
  readonly recoveryDismissed: boolean;
  readonly recoveryNative: CredentialVaultNativeState;
  readonly recoveryHasExisting: boolean;
  readonly recoveryRequiresDisk: boolean;
  readonly isSessionActive: boolean;
  readonly isLocalVaultSelected: boolean;
  readonly plaintextConfirmed: boolean;
  readonly canSaveOnly: boolean;
  readonly saveOnlyBusy: boolean;
  readonly saveOnlyDisabledReason: string | null;
  readonly controlsDisabled: boolean;
  readonly endSessionDisabled?: boolean;
  readonly onRecoveryAction: (action: VaultRecoveryAction) => Promise<void>;
  readonly onCancelRecovery: () => void;
  readonly onReopenRecovery: () => void;
  readonly onEndSession: () => void;
  readonly onPlaintextConfirmedChange: (checked: boolean) => void;
  readonly onSaveOnly: () => void;
}

export function CodexCredentialStorageSection({
  vaultStatus,
  nativeUnavailable,
  recoveryDismissed,
  recoveryNative,
  recoveryHasExisting,
  recoveryRequiresDisk,
  isSessionActive,
  isLocalVaultSelected,
  plaintextConfirmed,
  canSaveOnly,
  saveOnlyBusy,
  saveOnlyDisabledReason,
  controlsDisabled,
  endSessionDisabled = controlsDisabled,
  onRecoveryAction,
  onCancelRecovery,
  onReopenRecovery,
  onEndSession,
  onPlaintextConfirmedChange,
  onSaveOnly,
}: CodexCredentialStorageSectionProps) {
  if ((!nativeUnavailable && !recoveryRequiresDisk) || !vaultStatus) {
    return null;
  }

  if (isSessionActive) {
    return (
      <div className="fy-models-form-wide">
        <section
          className="fy-feature-card"
          aria-label="临时试用密钥状态"
          data-testid="codex-session-only-card"
          style={{ display: "grid", gap: "var(--fy-space-sm)" }}
        >
          <div className="fy-feature-card-meta">
            <h3
              style={{
                margin: 0,
                fontSize: "var(--fy-font-control)",
                color: "var(--fy-text)",
              }}
            >
              仅本次运行试用中
            </h3>
            <Badge tone="accent">仅驻留内存</Badge>
          </div>
          <p className="fy-models-muted" style={{ margin: 0 }}>
            临时密钥仅留在当前进程内存中，不会写入磁盘或更改
            Codex。只可用于「拉取模型」和「试调当前草稿」，修改服务地址、填写新密钥、离开页面或退出后会自动清除。
          </p>
          <div className="fy-feature-actions">
            <Button
              disabled={endSessionDisabled}
              onClick={() => onEndSession()}
            >
              结束临时试用
            </Button>
            <Button
              disabled={endSessionDisabled}
              onClick={() => onReopenRecovery()}
            >
              选择密钥保存方式
            </Button>
          </div>
        </section>
      </div>
    );
  }

  if (isLocalVaultSelected) {
    return (
      <div className="fy-models-form-wide">
        <section
          className="fy-feature-card"
          aria-label="本地加密仓保存选项"
          data-testid="codex-local-vault-consent"
          style={{ display: "grid", gap: "var(--fy-space-sm)" }}
        >
          <div className="fy-feature-card-meta">
            <h3
              style={{
                margin: 0,
                fontSize: "var(--fy-font-control)",
                color: "var(--fy-text)",
              }}
            >
              已选择本地加密仓
            </h3>
            <Badge tone="accent">本地加密仓</Badge>
          </div>
          <label
            className="fy-models-checkbox-row"
            style={{
              cursor:
                controlsDisabled || saveOnlyBusy ? "not-allowed" : "pointer",
            }}
          >
            <Checkbox
              checked={plaintextConfirmed}
              disabled={controlsDisabled || saveOnlyBusy}
              label="允许 Codex 在本机配置文件中保存明文密钥"
              onCheckedChange={(checked) =>
                onPlaintextConfirmedChange(checked === true)
              }
            />
            <span>允许 Codex 在本机配置文件中保存明文密钥</span>
          </label>
          <p className="fy-models-muted" style={{ margin: 0 }}>
            勾选上方确认后，「保存并设为当前配置」会先生成变更预览，不会自动写入。
            {canSaveOnly
              ? "如不希望写入明文，可点击「仅保存到 FyAgent」。"
              : null}
          </p>
          {saveOnlyDisabledReason ? (
            <p className="fy-models-muted" style={{ margin: 0 }}>
              {saveOnlyDisabledReason}
            </p>
          ) : null}
          <div className="fy-feature-actions">
            <Button disabled={!canSaveOnly} onClick={() => onSaveOnly()}>
              {saveOnlyBusy ? "保存中…" : "仅保存到 FyAgent"}
            </Button>
            <Button
              disabled={controlsDisabled || saveOnlyBusy}
              onClick={() => onReopenRecovery()}
            >
              选择密钥保存方式
            </Button>
          </div>
        </section>
      </div>
    );
  }

  if (recoveryDismissed) {
    return (
      <div className="fy-models-form-wide">
        <InlineNotice tone="warning">
          <div className="fy-models-save-feedback-body">
            <p>
              已取消选择保存方式，当前草稿已保留。保存前请先选择密钥保存方式。
            </p>
            <div className="fy-models-actions">
              <Button
                disabled={controlsDisabled}
                onClick={() => onReopenRecovery()}
              >
                选择密钥保存方式
              </Button>
            </div>
          </div>
        </InlineNotice>
      </div>
    );
  }

  return (
    <div className="fy-models-form-wide">
      <VaultRecovery
        native={recoveryNative}
        localBound={recoveryRequiresDisk}
        hasExisting={recoveryHasExisting}
        requiresDisk={recoveryRequiresDisk}
        vault={vaultStatus.vault}
        onCancel={() => onCancelRecovery()}
        onAction={onRecoveryAction}
      />
    </div>
  );
}
