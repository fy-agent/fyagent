import {
  useIsMutating,
  useMutation,
  useQueryClient,
} from "@tanstack/react-query";
import { Button } from "../../ui/Button";
import { Switch } from "../../ui/primitives";
import { useFeatures } from "../provider";
import { featureKeys, useFeatureSettings } from "../queries";
import type { FeatureSettings } from "../settings";

const label = "Codex 经验建议与自动带入";

function readPreference(settings: FeatureSettings | undefined) {
  if (!settings || typeof settings !== "object" || Array.isArray(settings))
    return undefined;
  const { codexExperienceEnabled = true } = settings;
  return typeof codexExperienceEnabled === "boolean"
    ? codexExperienceEnabled
    : undefined;
}

export function CodexExperiencePreference() {
  const { ports } = useFeatures();
  const client = useQueryClient();
  const settings = useFeatureSettings(true);
  const checked = readPreference(settings.data);
  const saving = useIsMutating({ mutationKey: featureKeys.settings }) > 0;
  const save = useMutation({
    mutationKey: featureKeys.settings,
    mutationFn: async (enabled: boolean) => {
      const latest = await ports.settings.get();
      if (readPreference(latest) === undefined)
        throw new Error("Invalid settings");
      const saved = await ports.settings.save({
        ...latest,
        codexExperienceEnabled: enabled,
      });
      if (saved !== true) throw new Error("Settings write failed");
      await client.cancelQueries({ queryKey: featureKeys.settings });
      const current = await ports.settings.get();
      if (current.codexExperienceEnabled !== enabled)
        throw new Error("Settings readback mismatch");
      client.setQueryData(featureKeys.settings, current);
    },
    onError: () =>
      client.invalidateQueries({
        queryKey: featureKeys.settings,
        refetchType: "none",
      }),
  });
  const failed =
    settings.isError ||
    save.isError ||
    (!settings.isPending && checked === undefined);

  return (
    <section className="fy-system-safety-section">
      <div className="fy-system-safety-head">
        <h3>{label}</h3>
        {failed ? (
          <Button
            tabIndex={0}
            disabled={settings.isFetching}
            onClick={() => void settings.refetch().then(() => save.reset())}
          >
            重新读取
          </Button>
        ) : checked === undefined ? (
          <span role="status">正在读取…</span>
        ) : (
          <Switch
            label={label}
            checked={checked}
            disabled={saving || settings.isFetching}
            onCheckedChange={(next) => save.mutate(next)}
          />
        )}
      </div>
      <p>关闭后不再生成建议或自动带入经验，已保存的内容会保留。</p>
      {failed && <p role="alert">暂时无法确认开关状态，请重新读取。</p>}
    </section>
  );
}
