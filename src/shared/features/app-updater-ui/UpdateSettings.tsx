import { useId, useState } from "react";
import { formatBytes, validateCustomMirrorUrl } from "../../../domain/updater";
import { Button } from "../../ui/Button";
import {
  Collapsible,
  CollapsibleCaret,
  CollapsibleContent,
  CollapsibleTrigger,
} from "../../ui/Collapsible";
import { Input, Switch } from "../../ui/primitives";
import type { UpdateSourceMode, useAppUpdaterController } from "../app-updater";

type Controller = ReturnType<typeof useAppUpdaterController>;
const sourceLabels: Record<UpdateSourceMode, string> = {
  auto: "自动 (gh-proxy 优先)",
  official: "仅官方",
  custom: "自定义 HTTPS",
};

function MirrorSource({
  controller,
  locked,
}: {
  controller: Controller;
  locked: boolean;
}) {
  const { snapshot, savePreferences } = controller;
  const [editing, setEditing] = useState(snapshot.sourceMode === "custom");
  const [address, setAddress] = useState(snapshot.customMirrorUrl ?? "");
  const [saving, setSaving] = useState(false);
  const group = useId();
  const errorId = useId();
  let normalized: string | undefined;
  let error = "";
  if (address !== "") {
    try {
      normalized = validateCustomMirrorUrl(address);
    } catch (failure) {
      error =
        failure instanceof Error
          ? failure.message
          : "请输入有效的公网 HTTPS 地址";
    }
  }
  async function save(
    mode: UpdateSourceMode,
    mirror?: { customUpdateMirrorUrl: string | undefined },
  ) {
    setSaving(true);
    try {
      await savePreferences({ updateSourceMode: mode, ...mirror });
    } finally {
      setSaving(false);
    }
  }
  return (
    <fieldset className="fy-update-source" disabled={locked || saving}>
      <legend>下载源</legend>
      <div className="fy-update-source-options">
        {(Object.keys(sourceLabels) as UpdateSourceMode[]).map((mode) => (
          <label key={mode}>
            <input
              type="radio"
              name={group}
              checked={(editing ? "custom" : snapshot.sourceMode) === mode}
              onChange={() => {
                setEditing(mode === "custom");
                if (mode !== "custom") void save(mode);
              }}
            />
            {sourceLabels[mode]}
          </label>
        ))}
      </div>
      {editing && (
        <div className="fy-update-mirror">
          <Input
            aria-label="自定义镜像地址"
            aria-invalid={Boolean(error)}
            aria-describedby={error ? errorId : undefined}
            type="url"
            value={address}
            placeholder="https://mirror.example.com/"
            onChange={(event) => setAddress(event.target.value)}
          />
          <Button
            disabled={
              Boolean(error) || (!normalized && !snapshot.customMirrorUrl)
            }
            onClick={() => {
              void save(normalized ? "custom" : "auto", {
                customUpdateMirrorUrl: normalized,
              });
            }}
          >
            保存
          </Button>
          {error && (
            <span id={errorId} className="fy-update-error">
              {error}
            </span>
          )}
        </div>
      )}
    </fieldset>
  );
}

export function UpdateSettings({ controller }: { controller: Controller }) {
  const [open, setOpen] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [savingStartup, setSavingStartup] = useState(false);
  const { snapshot, isSupported, savePreferences, clearCache } = controller;
  const locked =
    !isSupported ||
    snapshot.status === "downloading" ||
    snapshot.status === "verifying";
  return (
    <Collapsible
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (next && isSupported) void controller.refreshCache();
      }}
      className="fy-update-settings"
    >
      <CollapsibleTrigger asChild>
        <Button className="fy-control-button-ghost fy-update-disclosure">
          更新源与缓存设置<CollapsibleCaret open={open}>⌄</CollapsibleCaret>
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent open={open}>
        <div className="fy-update-preferences">
          <MirrorSource
            key={JSON.stringify([
              snapshot.sourceMode,
              snapshot.customMirrorUrl,
            ])}
            controller={controller}
            locked={locked}
          />
          <div className="fy-update-row">
            <span>启动时检查更新</span>
            <Switch
              checked={snapshot.startupCheckUpdate}
              label="启动时检查更新"
              disabled={!isSupported || savingStartup}
              onCheckedChange={(startupCheckUpdate) => {
                setSavingStartup(true);
                void savePreferences({ startupCheckUpdate }).finally(() =>
                  setSavingStartup(false),
                );
              }}
            />
          </div>
          <div className="fy-update-row">
            <span>更新缓存：{formatBytes(snapshot.cacheInfo.totalBytes)}</span>
            <Button
              disabled={
                locked ||
                snapshot.status === "checking" ||
                snapshot.cacheInfo.totalBytes === 0 ||
                clearing
              }
              onClick={() => {
                setClearing(true);
                void clearCache().finally(() => setClearing(false));
              }}
            >
              清理更新缓存
            </Button>
          </div>
        </div>
      </CollapsibleContent>
    </Collapsible>
  );
}
