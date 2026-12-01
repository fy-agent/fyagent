import { invoke } from "@tauri-apps/api/core";
import {
  quotaChannels,
  quotaReading,
  sessionSync,
  sessionUsage,
  usageDashboard,
  usageDayBreakdown,
  type UsageQuotaPort,
} from "../../../features/usage-quota";

export function createUsageQuotaPort(): UsageQuotaPort {
  return {
    dashboard: async ({ days, appType, model }) =>
      usageDashboard.parse(
        await invoke<unknown>("get_usage_dashboard", { days, appType, model }),
      ),
    dayBreakdown: async ({ date, appType, model }) =>
      usageDayBreakdown.parse(
        await invoke<unknown>("get_usage_day_breakdown", {
          date,
          appType,
          model,
        }),
      ),
    session: async (appType, sessionId) =>
      sessionUsage.parse(
        await invoke<unknown>("get_session_usage_summary", {
          appType,
          sessionId,
        }),
      ),
    sync: async () =>
      sessionSync.parse(await invoke<unknown>("sync_session_usage")),
    listQuotaChannels: async () =>
      quotaChannels.parse(await invoke<unknown>("list_usage_quota_channels")),
    quota: async ({ kind, appType, providerId }) =>
      quotaReading.parse(
        await invoke<unknown>("get_usage_quota_channel", {
          channel: { kind, appType, providerId },
        }),
      ),
  };
}
