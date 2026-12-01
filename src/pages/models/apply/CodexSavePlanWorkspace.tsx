import type { ProviderQuickSetupRequest } from "../../../shared/features/models";
import { useFeatures } from "../../../shared/features/provider";
import {
  SavePlanWorkspace,
  type SavePlanWorkspaceProps,
} from "./SavePlanWorkspace";

export function CodexSavePlanWorkspace(
  props: SavePlanWorkspaceProps<ProviderQuickSetupRequest>,
) {
  const { ports } = useFeatures();
  return (
    <SavePlanWorkspace
      {...props}
      create={(request) =>
        ports.changePlans.createCodexProviderUpsertPlan(request)
      }
      label="保存 Codex Provider"
      title="保存并设为当前配置"
      description="本地配置与备份含明文 API Key，请勿分享；确认后会自动备份并应用。"
    />
  );
}
