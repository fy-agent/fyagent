import { useMemo, useRef, useState, type MouseEvent } from "react";

import type {
  McpCatalogItem,
  McpInstallField,
  McpInstallValues,
} from "./catalog";
import { mcpInstallDestination } from "../../shared/features/helpers";
import { MCP_IMPORT_SOURCES } from "../../shared/features/mcp";
import { currentMcpLaunchPlatform } from "../../shared/features/mcpLaunch";
import { redactMcpArgs, redactMcpUrl } from "../../shared/features/mcpSecurity";
import {
  MCP_TARGETS,
  type McpServer,
  type McpTargetId,
} from "../../shared/features/types";
import { AssignmentPanel } from "../../shared/ui/AssignmentPanel";
import {
  InstallPathDisclosure,
  InstallPathPreview,
  skillTargetLabel,
  useDetectedInstallTargets,
} from "../../shared/features/controls/InstallTargetDialog";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Checkbox, InlineNotice, Input } from "../../shared/ui/primitives";

function isPlaintextRemoteHttpUrl(raw: string | undefined): boolean {
  if (!raw) return false;
  try {
    const parsed = new URL(raw.trim());
    if (parsed.protocol !== "http:") return false;
    const host = parsed.hostname.toLowerCase();
    return (
      host !== "127.0.0.1" &&
      host !== "localhost" &&
      host !== "::1" &&
      host !== "[::1]"
    );
  } catch {
    return false;
  }
}

function emptyValues(fields: readonly McpInstallField[]): McpInstallValues {
  return Object.fromEntries(
    fields.map((field) => [
      field.key,
      field.type === "multi-select"
        ? []
        : field.type === "select"
          ? (field.options?.[0]?.value ?? "")
          : "",
    ]),
  );
}

function requirementLabel(item: McpCatalogItem): string {
  if (item.requirements.includes("node")) return "需要 Node.js / npx";
  if (item.requirements.includes("uv")) return "需要 uv / uvx";
  return "无需本地运行时";
}

function isLowRiskDirectMcp(item: McpCatalogItem, overwrite: boolean): boolean {
  return (
    !overwrite &&
    item.fields.length === 0 &&
    !item.risk &&
    item.privilege !== "write" &&
    item.privilege !== "cloud"
  );
}

function initialTargetsFor(
  defaultTarget: McpTargetId,
  overwrite: boolean,
  existingServer?: McpServer,
): McpTargetId[] {
  if (overwrite && existingServer) {
    const existing = MCP_TARGETS.map((target) => target.id).filter(
      (id) => existingServer.apps[id],
    );
    if (existing.length > 0) return existing;
  }
  return [defaultTarget];
}

export function InstallDialog({
  originRef,
  item,
  busy,
  overwrite,
  existingServer,
  defaultTarget,
  onClose,
  onInstall,
}: {
  item: McpCatalogItem;
  originRef?: DialogOriginRef;
  busy: boolean;
  overwrite: boolean;
  existingServer?: McpServer;
  defaultTarget: McpTargetId;
  onClose: () => void;
  onInstall: (
    values: McpInstallValues,
    apps: readonly McpTargetId[],
    event: MouseEvent<HTMLButtonElement>,
  ) => void;
}) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  const directInstall = isLowRiskDirectMcp(item, overwrite);
  const detectedIds = useDetectedInstallTargets();
  const [userTargets, setUserTargets] = useState<McpTargetId[] | null>(null);
  const userTouchedTargets = userTargets !== null;
  const [values, setValues] = useState(() => emptyValues(item.fields));
  const [error, setError] = useState<string | null>(null);
  const [step, setStep] = useState<"form" | "path">("form");
  const picking = directInstall || step === "form";
  const platform = currentMcpLaunchPlatform();

  const detectedMcpIds = useMemo(
    () =>
      MCP_TARGETS.map((target) => target.id).filter((id) =>
        detectedIds.has(id),
      ),
    [detectedIds],
  );

  const autoTargets = useMemo<McpTargetId[]>(() => {
    if (!overwrite && detectedMcpIds.length > 0) {
      return detectedMcpIds;
    }
    return initialTargetsFor(defaultTarget, overwrite, existingServer);
  }, [defaultTarget, detectedMcpIds, existingServer, overwrite]);

  const chosenTargets = userTargets ?? autoTargets;

  const setField = (key: string, value: string | string[]) => {
    setValues((current) => ({ ...current, [key]: value }));
    setError(null);
  };

  const validateBeforeWrite = (): boolean => {
    if (chosenTargets.length === 0) {
      setError("请至少选择一个目标软件");
      return false;
    }
    const missing = item.fields.find(
      (field) => field.required && fieldValueEmpty(values[field.key]),
    );
    if (missing) {
      setError(`请填写 ${missing.label}`);
      return false;
    }
    try {
      item.build(values, chosenTargets, platform);
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : "安装参数校验失败");
      return false;
    }
    setError(null);
    return true;
  };

  const goToPath = () => {
    if (!validateBeforeWrite()) return;
    // Lock the reviewed target list once entering the confirmation step so
    // late readiness detections cannot append extra clients behind the user's back.
    setUserTargets(chosenTargets);
    setStep("path");
  };

  const previewServer: McpServer | null = useMemo(() => {
    if (picking || chosenTargets.length === 0) return null;
    try {
      return item.build(values, chosenTargets, platform);
    } catch {
      return null;
    }
  }, [picking, item, values, chosenTargets, platform]);

  const removedTargets = MCP_IMPORT_SOURCES.filter(
    ({ id }) =>
      existingServer?.apps[id] && previewServer && !previewServer.apps[id],
  );
  const previewSpec = previewServer?.server;
  const previewEnvKeys = previewSpec?.env ? Object.keys(previewSpec.env) : [];
  const previewHeaderKeys = previewSpec?.headers
    ? Object.keys(previewSpec.headers)
    : [];
  const previewPlaintextHttp = isPlaintextRemoteHttpUrl(previewSpec?.url);

  const submit = (event: MouseEvent<HTMLButtonElement>) => {
    if (directInstall && !validateBeforeWrite()) return;
    try {
      onInstall(values, chosenTargets, event);
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : "安装失败");
    }
  };

  const targetSummary = chosenTargets.map(skillTargetLabel).join("、");

  return (
    <Dialog
      open
      originRef={originRef}
      initialFocusRef={item.fields.length === 0 ? cancelRef : undefined}
      presentationKey={directInstall ? "direct" : step}
      onOpenChange={(next) => {
        if (!next && !busy) onClose();
      }}
      title={overwrite ? `重新配置 ${item.name}` : `安装 ${item.name}`}
      description={
        directInstall
          ? "选择要安装到的软件（可多选）。"
          : picking
            ? item.fields.length > 0
              ? "填写参数并选择安装目标（可多选）。"
              : "选择要安装到的软件（可多选）。下一步确认写入配置。"
            : `将安装到 ${targetSummary}。确认配置后写入。`
      }
      actions={
        directInstall ? (
          <>
            <Button ref={cancelRef} onClick={onClose} disabled={busy}>
              取消
            </Button>
            <Button
              className="fy-control-button-primary"
              onClick={submit}
              disabled={busy || chosenTargets.length === 0}
            >
              {busy ? "安装中…" : "安装"}
            </Button>
          </>
        ) : picking ? (
          <>
            <Button ref={cancelRef} onClick={onClose} disabled={busy}>
              取消
            </Button>
            <Button
              className="fy-control-button-primary"
              onClick={goToPath}
              disabled={busy || chosenTargets.length === 0}
            >
              下一步
            </Button>
          </>
        ) : (
          <>
            <Button disabled={busy} onClick={() => setStep("form")}>
              返回
            </Button>
            <Button
              className="fy-control-button-primary"
              onClick={submit}
              disabled={busy || !previewServer}
            >
              {busy ? "安装中…" : overwrite ? "确认覆盖安装" : "确认安装"}
            </Button>
          </>
        )
      }
    >
      {error && <InlineNotice tone="error">{error}</InlineNotice>}
      {picking ? (
        <>
          <p className="fy-feature-description">
            {requirementLabel(item)} · 认证：{item.authLabel}
          </p>
          {item.risk && <InlineNotice tone="warning">{item.risk}</InlineNotice>}
          <div className="fy-feature-form-grid">
            {item.fields.map((field) => (
              <InstallFieldInput
                key={field.key}
                field={field}
                value={values[field.key]}
                onChange={(value) => setField(field.key, value)}
              />
            ))}
            <div className="fy-feature-form-span">
              {!overwrite &&
                !userTouchedTargets &&
                detectedMcpIds.length > 0 && (
                  <p className="fy-install-target-meta">
                    已默认勾选本机已安装的 {detectedMcpIds.length}{" "}
                    个兼容软件，可按需调整。
                  </p>
                )}
              <AssignmentPanel
                mode="checkbox"
                ariaLabel="安装目标"
                disabled={busy}
                detectedIds={detectedIds}
                onChange={(next) => {
                  setUserTargets(next);
                  setError(null);
                }}
                targets={MCP_TARGETS}
                values={chosenTargets}
              />
              {directInstall && chosenTargets.length > 0 && (
                <div data-testid="mcp-unmanaged-overwrite-warning">
                  <InlineNotice tone="warning">
                    将按 ID「{item.id}」写入所选软件（{targetSummary}
                    ）；若目标配置文件中已有同名未导入
                    MCP，安装将直接替换原配置。如需保留，请先使用「导入现有」。
                  </InlineNotice>
                </div>
              )}
              {directInstall && (
                <InstallPathDisclosure
                  targets={chosenTargets}
                  pathForTarget={(target) =>
                    mcpInstallDestination(target, platform)
                  }
                  note="若已自定义配置目录，将写入对应目录。"
                />
              )}
            </div>
          </div>
        </>
      ) : (
        <div
          className="fy-mcp-install-facts"
          data-testid="mcp-install-facts-preview"
        >
          {previewPlaintextHttp ? (
            <InlineNotice tone="warning">
              将连接明文 HTTP 远程 MCP 地址，认证请求头与传输内容未经 TLS
              加密，请确认网络环境可信或改用 HTTPS。
            </InlineNotice>
          ) : null}
          <InstallPathPreview
            paths={chosenTargets.map((target) => ({
              target,
              path: mcpInstallDestination(target, platform),
            }))}
            note={
              overwrite
                ? "若已自定义配置目录，将写入对应目录。"
                : `若已自定义配置目录，将写入对应目录；若目标软件已有同 ID（${item.id}）未导入配置，确认写入将替换原项。`
            }
          />
          {removedTargets.length > 0 && (
            <section className="fy-feature-info-card" aria-label="将移除的目标">
              <p>以下目标的配置文件将移除该 MCP 服务：</p>
              <ul>
                {removedTargets.map(({ id, label }) => (
                  <li key={id}>
                    {label} · <code>{mcpInstallDestination(id, platform)}</code>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {previewSpec ? (
            <section
              className="fy-feature-info-card"
              aria-label="安装前事实预览"
            >
              <dl className="fy-feature-definition">
                <dt>目标工具</dt>
                <dd>{targetSummary}</dd>
                {previewSpec.command ? (
                  <>
                    <dt>启动命令</dt>
                    <dd>
                      <code className="fy-feature-code">
                        {[
                          previewSpec.command,
                          ...redactMcpArgs(previewSpec.args ?? []),
                        ].join(" ")}
                      </code>
                    </dd>
                  </>
                ) : null}
                {previewSpec.url ? (
                  <>
                    <dt>远程地址</dt>
                    <dd>
                      <code className="fy-feature-code">
                        {redactMcpUrl(previewSpec.url)}
                      </code>
                    </dd>
                  </>
                ) : null}
                <dt>环境变量键名</dt>
                <dd>
                  {previewEnvKeys.length > 0 ? (
                    <>
                      {previewEnvKeys.map((key) => (
                        <code className="fy-feature-code" key={key}>
                          {key}
                        </code>
                      ))}{" "}
                      <span className="fy-mcp-card-note">
                        （仅显示键名，不回显敏感值）
                      </span>
                    </>
                  ) : (
                    "无"
                  )}
                </dd>
                {previewHeaderKeys.length > 0 ? (
                  <>
                    <dt>请求头键名</dt>
                    <dd>
                      {previewHeaderKeys.map((key) => (
                        <code className="fy-feature-code" key={key}>
                          {key}
                        </code>
                      ))}{" "}
                      <span className="fy-mcp-card-note">
                        （仅显示键名，不回显敏感值）
                      </span>
                    </dd>
                  </>
                ) : null}
              </dl>
            </section>
          ) : null}
        </div>
      )}
    </Dialog>
  );
}

function fieldValueEmpty(value: string | string[] | undefined): boolean {
  if (Array.isArray(value)) return value.length === 0;
  return !value?.trim();
}

function InstallFieldInput({
  field,
  value,
  onChange,
}: {
  field: McpInstallField;
  value: string | string[] | undefined;
  onChange: (value: string | string[]) => void;
}) {
  if (field.type === "select") {
    const text = typeof value === "string" ? value : "";
    return (
      <label className="fy-control-field fy-feature-form-span">
        {field.label}
        {field.required ? " *" : ""}
        <select
          className="fy-control-select"
          value={text}
          onChange={(event) => onChange(event.target.value)}
        >
          {(field.options ?? []).map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
        {field.help && (
          <span className="fy-feature-description">{field.help}</span>
        )}
      </label>
    );
  }

  if (field.type === "multi-select") {
    const selected = new Set(Array.isArray(value) ? value : []);
    return (
      <fieldset className="fy-feature-form-span">
        <legend>
          {field.label}
          {field.required ? " *" : ""}
        </legend>
        {field.help && <p className="fy-feature-description">{field.help}</p>}
        <div className="fy-feature-check-grid">
          {(field.options ?? []).map((option) => (
            <label key={option.value} className="fy-feature-check">
              <Checkbox
                checked={selected.has(option.value)}
                onCheckedChange={(checked) => {
                  const next = new Set(selected);
                  if (checked) next.add(option.value);
                  else next.delete(option.value);
                  onChange([...next]);
                }}
                label={option.label}
              />
              {option.label}
            </label>
          ))}
        </div>
      </fieldset>
    );
  }

  if (field.type === "path") {
    const text = Array.isArray(value) ? value.join("\n") : (value ?? "");
    return (
      <label className="fy-control-field fy-feature-form-span">
        {field.label}
        {field.required ? " *" : ""}
        <textarea
          className="fy-control-textarea"
          rows={4}
          placeholder={field.placeholder}
          value={text}
          onChange={(event) => onChange(event.target.value)}
        />
        {field.help && (
          <span className="fy-feature-description">{field.help}</span>
        )}
      </label>
    );
  }

  const text = typeof value === "string" ? value : "";
  return (
    <label className="fy-control-field fy-feature-form-span">
      {field.label}
      {field.required ? " *" : ""}
      <Input
        type={field.type === "password" ? "password" : "text"}
        autoComplete="off"
        placeholder={field.placeholder}
        value={text}
        onChange={(event) => onChange(event.target.value)}
      />
      {field.help && (
        <span className="fy-feature-description">{field.help}</span>
      )}
    </label>
  );
}
