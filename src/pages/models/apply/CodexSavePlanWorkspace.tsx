import type { CredentialStorageIntent } from "../../../shared/features/change-plans";
import type { ProviderQuickSetupRequest } from "../../../shared/features/models";
import type {
  HeaderApply,
  HeaderDraft,
  HeaderError,
} from "../../../shared/features/provider-headers";
import { useFeatures } from "../../../shared/features/provider";
import { CodexHeaderSavePreview } from "../CodexHeaderSavePreview";
import {
  SavePlanWorkspace,
  type SavePlanWorkspaceProps,
} from "./SavePlanWorkspace";

export interface CodexSavePlanWorkspaceProps
  extends SavePlanWorkspaceProps<ProviderQuickSetupRequest> {
  readonly requestHeaderDraft?: HeaderDraft | null;
  readonly credentialStorage?: CredentialStorageIntent | null;
  readonly headerApplyBusy?: boolean;
  readonly headerApplyError?: HeaderError | null;
  readonly onRefreshHeaderPreview?: () => void;
  readonly onConfirmWithHeaderApproval?: (
    approval: HeaderApply,
  ) => void | Promise<void>;
  readonly onRecheckUnknownHeaders?: () => void;
}

export function CodexSavePlanWorkspace({
  requestHeaderDraft,
  credentialStorage = null,
  headerApplyBusy = false,
  headerApplyError = null,
  onRefreshHeaderPreview,
  onConfirmWithHeaderApproval,
  onRecheckUnknownHeaders,
  ...props
}: CodexSavePlanWorkspaceProps) {
  const { ports } = useFeatures();
  const headerPreview = props.plan?.requestHeaderPreview;

  if (
    props.active &&
    props.plan &&
    headerPreview &&
    !props.initialJob &&
    requestHeaderDraft &&
    onConfirmWithHeaderApproval &&
    onRefreshHeaderPreview &&
    onRecheckUnknownHeaders
  ) {
    return (
      <CodexHeaderSavePreview
        key={headerPreview.previewId}
        plan={props.plan}
        preview={headerPreview}
        draft={requestHeaderDraft}
        writeTargets={props.writeTargets}
        busy={headerApplyBusy}
        actionsDisabled={props.canApply === false}
        error={headerApplyError}
        onConfirm={onConfirmWithHeaderApproval}
        onRefresh={onRefreshHeaderPreview}
        onRecheckUnknown={onRecheckUnknownHeaders}
        onDismiss={props.onDismiss}
      />
    );
  }

  return (
    <SavePlanWorkspace
      {...props}
      create={(request) =>
        credentialStorage
          ? ports.changePlans.createCodexProviderUpsertPlan(
              request,
              requestHeaderDraft ?? undefined,
              credentialStorage,
            )
          : requestHeaderDraft
            ? ports.changePlans.createCodexProviderUpsertPlan(
                request,
                requestHeaderDraft,
              )
            : ports.changePlans.createCodexProviderUpsertPlan(request)
      }
      label="保存 Codex Provider"
      title="保存并设为当前配置"
      description="本地配置文件与备份包内含明文密钥，请勿分享这些文件。"
      descriptionTone="muted"
    />
  );
}
