import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";

import {
  errorMessage,
  parseKeyValueLines,
  UserFacingError,
} from "../../shared/features/helpers";
import { mcpPresets } from "../../shared/features/presets";
import {
  createMcpAssignments,
  MCP_TARGETS,
  type McpServer,
  type McpServerSpec,
  type McpTargetId,
} from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Dialog } from "../../shared/ui/Dialog";
import { InlineNotice, Input } from "../../shared/ui/primitives";
import { useVisibleFocus } from "../../shared/ui/useVisibleFocus";
import { AssignmentPanel } from "../../shared/ui/AssignmentPanel";
import { FeatureTabPanel, FeatureTabs } from "../../shared/ui/FeatureTabs";
import { McpPaste, type McpImportItem } from "./McpPaste";
import { DEFAULT_NEW_APPS } from "./constants";
import {
  assertHttpOrHttpsUrl,
  findMcpExtraKeys,
  inferMcpQuickTransport,
  parseMcpJsonSnippet,
  pickMcpQuickFields,
} from "./parseMcpJsonSnippet";

type Mode = "quick" | "advanced";
type ErrorFocusTarget =
  | "id"
  | "name"
  | "command"
  | "url"
  | "advanced"
  | "error";

function normalizeMcpKey(value: string): string {
  return value.trim().normalize("NFKC").toLowerCase();
}

function isFocusableField(field: HTMLElement | null): field is HTMLElement {
  if (!field || !field.isConnected) return false;
  if (
    field.hasAttribute("disabled") ||
    ("disabled" in field && Boolean((field as HTMLInputElement).disabled)) ||
    field.getAttribute("aria-disabled") === "true" ||
    field.closest("[inert], [hidden]")
  ) {
    return false;
  }
  return true;
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function hasUnsafeKeyOrValue(
  key: string,
  value: unknown,
  forbiddenKeyChars: RegExp,
): boolean {
  if (typeof value !== "string") return true;
  return (
    key === "__proto__" ||
    key.trim() === "" ||
    key !== key.trim() ||
    value === "" ||
    value !== value.trim() ||
    forbiddenKeyChars.test(key) ||
    /[\r\n]/.test(value)
  );
}

const QUICK_MODE_LOSSY =
  "配置中有换行、空值、首尾空格或特殊键名，快速配置会改动这些内容。请继续在 JSON 编辑中修改并保存。";

/** Values the quick form would split, trim or drop. */
function hasLossyQuickValues(spec: McpServerSpec): boolean {
  if (
    spec.type !== undefined &&
    spec.type !== "stdio" &&
    spec.type !== "http" &&
    spec.type !== "sse"
  ) {
    return true;
  }
  if (
    (spec.command !== undefined &&
      (typeof spec.command !== "string" || /[\r\n]/.test(spec.command))) ||
    (spec.cwd !== undefined &&
      (typeof spec.cwd !== "string" || /[\r\n]/.test(spec.cwd))) ||
    (spec.url !== undefined &&
      (typeof spec.url !== "string" || /[\r\n]/.test(spec.url)))
  ) {
    return true;
  }
  const hasSpecialArg =
    spec.args !== undefined &&
    (!Array.isArray(spec.args) ||
      spec.args.some(
        (arg) =>
          typeof arg !== "string" || arg.trim() === "" || /[\r\n]/.test(arg),
      ));
  const hasSpecialEnv =
    spec.env !== undefined &&
    (!isPlainRecord(spec.env) ||
      Object.entries(spec.env).some(([key, value]) =>
        hasUnsafeKeyOrValue(key, value, /[\r\n=]/),
      ));
  const hasSpecialHeader =
    spec.headers !== undefined &&
    (!isPlainRecord(spec.headers) ||
      Object.entries(spec.headers).some(([key, value]) =>
        hasUnsafeKeyOrValue(key, value, /[\r\n:=]/),
      ));
  return hasSpecialArg || hasSpecialEnv || hasSpecialHeader;
}

function requiresAdvancedJsonMode(spec: McpServerSpec): boolean {
  return findMcpExtraKeys(spec).length > 0 || hasLossyQuickValues(spec);
}

export function McpEditor({
  creationTarget,
  targetInstallStates = {},
  originRef,
  initial,
  existingIds,
  existingNames,
  busy: externalBusy,
  onClose,
  onSave,
  onSaveMany,
}: {
  originRef?: DialogOriginRef;
  creationTarget?: McpTargetId;
  targetInstallStates?: Readonly<Partial<Record<McpTargetId, boolean>>>;
  initial: McpServer | null;
  existingIds: Set<string>;
  existingNames?: ReadonlySet<string>;
  onSaveMany?: (servers: readonly McpServer[]) => Promise<{
    confirmedIds: string[];
    failed: boolean;
    unavailableTargets?: readonly McpTargetId[];
  }>;
  busy: boolean;
  onClose: () => void;
  onSave: (
    server: McpServer,
    event: MouseEvent<HTMLButtonElement>,
  ) => Promise<string | null | { unavailableTargets: readonly McpTargetId[] }>;
}) {
  const spec = initial?.server ?? {};
  const [id, setId] = useState(initial?.id ?? "");
  const [name, setName] = useState(initial?.name ?? "");
  const [description, setDescription] = useState(initial?.description ?? "");
  const [tags, setTags] = useState((initial?.tags ?? []).join(", "));
  const [homepage, setHomepage] = useState(initial?.homepage ?? "");
  const [docs, setDocs] = useState(initial?.docs ?? "");
  const [transport, setTransport] = useState<"stdio" | "http" | "sse">(() =>
    inferMcpQuickTransport(spec),
  );
  const [command, setCommand] = useState(
    typeof spec.command === "string" ? spec.command : "",
  );
  const [args, setArgs] = useState(
    Array.isArray(spec.args) ? spec.args.join("\n") : "",
  );
  const [cwd, setCwd] = useState(typeof spec.cwd === "string" ? spec.cwd : "");
  const [url, setUrl] = useState(typeof spec.url === "string" ? spec.url : "");
  const [env, setEnv] = useState(
    isPlainRecord(spec.env)
      ? Object.entries(spec.env)
          .map(([key, value]) => `${key}=${value}`)
          .join("\n")
      : "",
  );
  const [headers, setHeaders] = useState(
    isPlainRecord(spec.headers)
      ? Object.entries(spec.headers)
          .map(([key, value]) => `${key}: ${value}`)
          .join("\n")
      : "",
  );
  const [apps, setApps] = useState(() =>
    initial
      ? { ...initial.apps }
      : createMcpAssignments(
          creationTarget && targetInstallStates[creationTarget] === true
            ? [creationTarget]
            : DEFAULT_NEW_APPS,
        ),
  );
  const [unavailable, setUnavailable] = useState<readonly McpTargetId[]>([]);
  const installed = MCP_TARGETS.filter(
    ({ id }) => targetInstallStates[id] === true && !unavailable.includes(id),
  );
  const missing = MCP_TARGETS.filter(
    ({ id }) => targetInstallStates[id] === false,
  );
  const unknown = MCP_TARGETS.filter(
    ({ id }) =>
      targetInstallStates[id] === undefined ||
      (targetInstallStates[id] === true && unavailable.includes(id)),
  );
  const inactive = [...missing, ...unknown];
  const retained = inactive.filter(({ id }) => initial?.apps[id]);
  const blockedChanges = inactive.filter(
    ({ id }) => Boolean(apps[id]) !== Boolean(initial?.apps[id]),
  );
  const [mode, setMode] = useState<Mode>(() =>
    initial && requiresAdvancedJsonMode(spec) ? "advanced" : "quick",
  );
  const [advanced, setAdvanced] = useState(JSON.stringify(spec, null, 2));
  // Extra fields that blocked the last switch to quick mode.
  const [quickBlock, setQuickBlock] = useState<readonly string[] | null>(null);
  const stripRef = useRef<HTMLButtonElement>(null);
  const focusQuickAfterStripRef = useRef(false);
  useEffect(() => {
    if (quickBlock) stripRef.current?.focus();
  }, [quickBlock]);
  useEffect(() => {
    if (mode !== "quick" || !focusQuickAfterStripRef.current) return;
    focusQuickAfterStripRef.current = false;
    const target =
      formRef.current?.querySelector<HTMLElement>(
        '[data-mcp-field="command"], [data-mcp-field="url"]',
      ) ?? null;
    if (isFocusableField(target)) target.focus();
  }, [mode]);
  const advancedExtraKeys = useMemo(() => {
    if (mode !== "advanced") return [];
    try {
      const parsed = parseMcpJsonSnippet(advanced);
      return parsed.id ? [] : parsed.extraKeys;
    } catch {
      return [];
    }
  }, [mode, advanced]);
  const [imports, setImports] = useState<McpImportItem[]>([]);
  const [pendingPaste, setPendingPaste] = useState(false);
  const [saving, setSaving] = useState(false);
  const [closed, setClosed] = useState(false);
  const request = useRef<symbol | null>(null);
  useEffect(
    () => () => {
      request.current = null;
    },
    [],
  );
  const busy = externalBusy || saving;
  const importing = imports.length > 0;
  const unnamed = importing && imports.length === 1 && !imports[0].id;
  const [errors, setErrors] = useState<string[]>([]);
  const formRef = useRef<HTMLDivElement>(null);
  const visibleFocus = useVisibleFocus();
  const errorRef = useRef<HTMLDivElement>(null);
  const errorField = useRef<ErrorFocusTarget>("name");
  const showError = (message: string, target: ErrorFocusTarget) => {
    errorField.current = target;
    setErrors([message]);
  };
  useEffect(() => {
    if (!errors.length || saving) return;
    const findField = (target: ErrorFocusTarget): HTMLElement | null => {
      if (target === "error") return null;
      const field =
        formRef.current?.querySelector<HTMLElement>(
          `[data-mcp-field="${target}"]`,
        ) ?? null;
      return isFocusableField(field) ? field : null;
    };
    const target =
      findField(errorField.current) ??
      (errorField.current !== "error" ? findField("name") : null) ??
      errorRef.current;
    target?.focus();
    if (
      target &&
      target !== errorRef.current &&
      document.activeElement !== target &&
      errorRef.current
    ) {
      errorRef.current.focus();
      errorRef.current.scrollIntoView?.({ block: "nearest" });
      return;
    }
    target?.scrollIntoView?.({ block: "nearest" });
  }, [errors, saving]);
  const [preset, setPreset] = useState("custom");
  const manualIdRef = useRef(false);
  const manualNameRef = useRef(false);
  const original = useRef<McpServer | null>(
    initial ? structuredClone(initial) : null,
  );
  const applyPreset = (presetId: string) => {
    setPreset(presetId);
    if (presetId === "custom") return;
    const value = mcpPresets.find((item) => item.id === presetId);
    if (!value) return;
    manualIdRef.current = false;
    manualNameRef.current = false;
    setId(value.id);
    setName(value.name);
    setDescription("");
    setTags((value.tags ?? []).join(", "));
    setHomepage(value.homepage ?? "");
    setDocs(value.docs ?? "");
    setTransport(inferMcpQuickTransport(value.server));
    setCommand(
      typeof value.server.command === "string" ? value.server.command : "",
    );
    setArgs(
      Array.isArray(value.server.args) ? value.server.args.join("\n") : "",
    );
    setCwd(typeof value.server.cwd === "string" ? value.server.cwd : "");
    setUrl(typeof value.server.url === "string" ? value.server.url : "");
    setEnv("");
    setHeaders("");
    setAdvanced(JSON.stringify(value.server, null, 2));
    setQuickBlock(null);
    setErrors([]);
  };
  const applySpecToQuickForm = (value: McpServerSpec) => {
    setTransport(inferMcpQuickTransport(value));
    setCommand(typeof value.command === "string" ? value.command : "");
    setArgs(Array.isArray(value.args) ? value.args.join("\n") : "");
    setCwd(typeof value.cwd === "string" ? value.cwd : "");
    setUrl(typeof value.url === "string" ? value.url : "");
    setEnv(
      isPlainRecord(value.env)
        ? Object.entries(value.env)
            .map(([key, item]) => `${key}=${item}`)
            .join("\n")
        : "",
    );
    setHeaders(
      isPlainRecord(value.headers)
        ? Object.entries(value.headers)
            .map(([key, item]) => `${key}: ${item}`)
            .join("\n")
        : "",
    );
  };
  const clearDraft = () => {
    applySpecToQuickForm({});
    setAdvanced("");
    setQuickBlock(null);
    setMode("quick");
    setPreset("custom");
    setDescription("");
    setTags("");
    setHomepage("");
    setDocs("");
  };
  const changeImports = (next: McpImportItem[]) => {
    if (!importing && next.length) {
      clearDraft();
      if (!manualIdRef.current) setId("");
      if (!manualNameRef.current) setName("");
    }
    setImports(next);
    setErrors([]);
  };
  const close = () => {
    request.current = null;
    original.current = null;
    clearDraft();
    setImports([]);
    setClosed(true);
    onClose();
  };
  const readAdvanced = () => {
    const parsed = parseMcpJsonSnippet(advanced);
    if (parsed.id)
      throw new UserFacingError("请在此处填写单个服务的配置内容。");
    return parsed.spec;
  };
  const quickSpec = (): McpServerSpec => {
    const envResult = parseKeyValueLines(env, "env");
    const headersResult = parseKeyValueLines(headers, "headers");
    if (envResult.errors.length || headersResult.errors.length)
      throw new UserFacingError(
        [
          ...envResult.errors.map((item) => `环境变量：${item}`),
          ...headersResult.errors.map((item) => `请求头：${item}`),
        ].join("；"),
      );
    if (transport === "stdio") {
      if (!command.trim()) throw new UserFacingError("请填写启动命令。");
      return {
        type: "stdio",
        command: command.trim(),
        ...(args.trim() ? { args: args.split(/\r?\n/).filter(Boolean) } : {}),
        ...(cwd.trim() ? { cwd: cwd.trim() } : {}),
        ...(Object.keys(envResult.value).length
          ? { env: envResult.value }
          : {}),
      };
    }
    if (!url.trim()) throw new UserFacingError("请填写连接地址。");
    assertHttpOrHttpsUrl(url.trim(), "连接地址");
    return {
      type: transport,
      url: url.trim(),
      ...(Object.keys(headersResult.value).length
        ? { headers: headersResult.value }
        : {}),
    };
  };
  // Quick mode shows exactly what it saves: parse the JSON, refuse values the
  // form would alter, and never carry hidden fields into the quick form.
  const readAdvancedForQuick = () => {
    const value = readAdvanced();
    if (hasLossyQuickValues(value)) throw new UserFacingError(QUICK_MODE_LOSSY);
    return value;
  };
  const enterQuick = (value: McpServerSpec) => {
    applySpecToQuickForm(value);
    setQuickBlock(null);
    setMode("quick");
    setErrors([]);
  };
  const stripExtrasAndSwitch = () => {
    try {
      const clean = pickMcpQuickFields(readAdvancedForQuick());
      setAdvanced(JSON.stringify(clean, null, 2));
      focusQuickAfterStripRef.current = true;
      enterQuick(clean);
    } catch (error) {
      setQuickBlock(null);
      showError(errorMessage(error), "advanced");
    }
  };
  const switchMode = (next: Mode) => {
    if (next === mode) return;
    try {
      if (next === "advanced") {
        setAdvanced(JSON.stringify(quickSpec(), null, 2));
        setQuickBlock(null);
        setMode(next);
        setErrors([]);
        return;
      }
      const value = readAdvancedForQuick();
      const extra = findMcpExtraKeys(value);
      if (extra.length) {
        setErrors([]);
        setQuickBlock(extra);
        return;
      }
      enterQuick(value);
    } catch (error) {
      setQuickBlock(null);
      showError(
        errorMessage(error),
        mode === "advanced"
          ? "advanced"
          : transport === "stdio"
            ? "command"
            : "url",
      );
    }
  };
  const save = async (
    servers: McpServer[],
    event: MouseEvent<HTMLButtonElement>,
  ) => {
    if (busy || request.current || !servers.length) return;
    const token = Symbol();
    request.current = token;
    setSaving(true);
    setErrors([]);
    const unconfirmed = "未能确认保存结果，请核对管理列表和目标配置后再重试。";
    const saveErrorTarget: ErrorFocusTarget =
      importing && !unnamed ? "error" : "name";
    const blockAssignment = (targets: readonly McpTargetId[], saved = 0) => {
      setUnavailable(targets);
      const labels = MCP_TARGETS.filter(({ id }) => targets.includes(id))
        .map(({ label }) => label)
        .join("、");
      showError(
        `${saved ? `已确认保存 ${saved} 个服务。` : ""}无法确认 ${labels} 已安装，未保存的草稿已保留。请取消本次分配更改后再保存。`,
        "error",
      );
    };
    try {
      if (blockedChanges.length) {
        blockAssignment(blockedChanges.map(({ id }) => id));
        return;
      }
      if (initial) {
        const failure = await onSave(servers[0], event);
        if (request.current !== token) return;
        if (failure !== null) {
          if (typeof failure === "object" && failure.unavailableTargets?.length)
            blockAssignment(failure.unavailableTargets);
          else showError(unconfirmed, "name");
          return;
        }
      } else {
        if (!onSaveMany) {
          showError(
            "当前无法添加服务，请重新打开页面后再试。",
            saveErrorTarget,
          );
          return;
        }
        const { confirmedIds, failed, unavailableTargets } =
          await onSaveMany(servers);
        if (request.current !== token) return;
        const confirmed = new Set(confirmedIds);
        const saved = servers.filter((server) => confirmed.has(server.id));
        if (
          failed ||
          saved.length !== servers.length ||
          confirmedIds.length !== servers.length
        ) {
          if (saved.length) {
            setImports((items) =>
              items.filter(
                (item) =>
                  !item.selected || !confirmed.has(item.id ?? id.trim()),
              ),
            );
          }
          if (unavailableTargets?.length) {
            blockAssignment(unavailableTargets, saved.length);
            return;
          }
          showError(
            saved.length
              ? `已确认保存 ${saved.length} 个服务，其余结果请在管理列表核对。`
              : unconfirmed,
            saveErrorTarget,
          );
          return;
        }
      }
      close();
    } catch {
      if (request.current === token) showError(unconfirmed, saveErrorTarget);
    } finally {
      if (request.current === token) {
        request.current = null;
        setSaving(false);
      }
    }
  };
  const submit = (event: MouseEvent<HTMLButtonElement>) => {
    if (busy || request.current || pendingPaste) return;
    const trimmedId = id.trim();
    const trimmedName = name.trim();
    const occupied = (list: ReadonlySet<string> | undefined, value: string) => {
      const normalized = normalizeMcpKey(value);
      return (
        !!list && [...list].some((item) => normalizeMcpKey(item) === normalized)
      );
    };
    const isDuplicateId = (candidateId: string) =>
      !initial && occupied(existingIds, candidateId);
    const isDuplicateName = (candidateName: string) =>
      normalizeMcpKey(initial?.name ?? "") !== normalizeMcpKey(candidateName) &&
      occupied(existingNames, candidateName);
    const duplicate = (candidateId: string, candidateName: string) =>
      isDuplicateId(candidateId) || isDuplicateName(candidateName);
    if (!importing || unnamed) {
      if (!trimmedId) {
        showError("ID 为必填项", initial ? "name" : "id");
        return;
      }
      if (!trimmedName) {
        showError("名称为必填项", "name");
        return;
      }
      const idDuplicate = isDuplicateId(trimmedId);
      const nameDuplicate = isDuplicateName(trimmedName);
      if (idDuplicate || nameDuplicate) {
        showError(
          idDuplicate && nameDuplicate
            ? "服务 ID 和名称均已存在，请更换后重试。"
            : idDuplicate
              ? "服务 ID 已存在，请更换后重试。"
              : "服务名称已存在，请更换后重试。",
          idDuplicate ? "id" : "name",
        );
        return;
      }
    }
    if (importing) {
      const selected = imports
        .filter((item) => item.selected)
        .map((item) => ({
          id: item.id ?? trimmedId,
          name: item.name ?? trimmedName,
          server: item.spec,
          apps: { ...apps },
        }));
      const seenIds = new Set<string>();
      const seenNames = new Set<string>();
      const hasConflict = selected.some((item) => {
        const itemId = normalizeMcpKey(item.id);
        const itemName = normalizeMcpKey(item.name);
        if (
          duplicate(item.id, item.name) ||
          seenIds.has(itemId) ||
          seenNames.has(itemName)
        ) {
          return true;
        }
        seenIds.add(itemId);
        seenNames.add(itemName);
        return false;
      });
      if (hasConflict) {
        showError(
          "所选服务的 ID 或名称已存在，请取消勾选重名项或更名后重新粘贴。",
          "error",
        );
        return;
      }
      void save(selected, event);
      return;
    }
    try {
      // Quick mode saves only its visible fields.
      const server = mode === "advanced" ? readAdvanced() : quickSpec();
      void save(
        [
          {
            ...original.current,
            id: initial?.id ?? trimmedId,
            name: trimmedName,
            server,
            apps: { ...(initial?.apps ?? {}), ...apps },
            description: description.trim() || undefined,
            tags: tags
              .split(",")
              .map((item) => item.trim())
              .filter(Boolean),
            homepage: homepage.trim() || undefined,
            docs: docs.trim() || undefined,
          },
        ],
        event,
      );
    } catch (error) {
      showError(
        errorMessage(error),
        mode === "advanced"
          ? "advanced"
          : transport === "stdio"
            ? "command"
            : "url",
      );
    }
  };
  return (
    <Dialog
      originRef={originRef}
      open={!closed}
      onOpenChange={(next) => !next && close()}
      title={initial ? `编辑 ${initial.name}` : "添加 MCP"}
      size="wide"
      actions={
        <div className="fy-mcp-editor-actions">
          {errors.length > 0 && (
            <div ref={errorRef} className="fy-mcp-editor-error" tabIndex={0}>
              <InlineNotice tone="error">{errors.join("；")}</InlineNotice>
            </div>
          )}
          <div className="fy-mcp-editor-buttons">
            <Button onClick={close}>
              {saving ? "退出并在后台继续" : "取消"}
            </Button>
            <Button
              className="fy-control-button-primary"
              onClick={submit}
              disabled={
                busy ||
                pendingPaste ||
                (importing && !imports.some((entry) => entry.selected))
              }
            >
              {busy ? "保存中…" : "保存"}
            </Button>
          </div>
        </div>
      }
    >
      <div
        ref={formRef}
        {...visibleFocus}
        className="fy-feature-form-grid"
        {...(saving ? { inert: "" } : {})}
      >
        {!initial && (
          <McpPaste
            busy={busy}
            entries={imports}
            onChange={changeImports}
            onPending={setPendingPaste}
          />
        )}
        {(!importing || unnamed) && (
          <>
            <label className="fy-control-field">
              ID
              <Input
                data-mcp-field="id"
                value={id}
                onChange={(event) => {
                  manualIdRef.current = event.target.value.trim().length > 0;
                  setId(event.target.value);
                }}
                disabled={Boolean(initial)}
              />
            </label>
            <label className="fy-control-field">
              名称
              <Input
                data-mcp-field="name"
                value={name}
                onChange={(event) => {
                  manualNameRef.current = event.target.value.trim().length > 0;
                  setName(event.target.value);
                }}
              />
            </label>
          </>
        )}
        {!importing && (
          <>
            <FeatureTabs
              id="mcp-editor-mode-tabs"
              className="fy-feature-form-span"
              label="编辑模式"
              value={mode}
              onChange={switchMode}
              options={[
                { id: "quick", label: "快速配置" },
                { id: "advanced", label: "JSON 编辑" },
              ]}
            />
            <FeatureTabPanel
              tabsId="mcp-editor-mode-tabs"
              value="quick"
              layout="flow"
              active={mode === "quick"}
              unmountOnExit
              className="fy-feature-form-tab-panel"
            >
              <>
                <label className="fy-control-field">
                  传输类型
                  <select
                    className="fy-control-select"
                    value={transport}
                    onChange={(event) =>
                      setTransport(event.target.value as typeof transport)
                    }
                  >
                    <option value="stdio">stdio</option>
                    <option value="http">http</option>
                    <option value="sse">sse</option>
                  </select>
                </label>
                {transport === "stdio" ? (
                  <>
                    <label className="fy-control-field">
                      命令
                      <Input
                        data-mcp-field="command"
                        value={command}
                        onChange={(event) => setCommand(event.target.value)}
                      />
                    </label>
                    <label className="fy-control-field fy-feature-form-span">
                      参数（每行一个）
                      <textarea
                        className="fy-control-textarea"
                        rows={4}
                        value={args}
                        onChange={(event) => setArgs(event.target.value)}
                      />
                    </label>
                    <label className="fy-control-field">
                      工作目录
                      <Input
                        value={cwd}
                        onChange={(event) => setCwd(event.target.value)}
                      />
                    </label>
                    <label className="fy-control-field fy-feature-form-span">
                      环境变量（KEY=VALUE）
                      <textarea
                        className="fy-control-textarea"
                        rows={4}
                        value={env}
                        onChange={(event) => setEnv(event.target.value)}
                      />
                    </label>
                  </>
                ) : (
                  <>
                    <label className="fy-control-field fy-feature-form-span">
                      URL
                      <Input
                        data-mcp-field="url"
                        value={url}
                        onChange={(event) => setUrl(event.target.value)}
                      />
                    </label>
                    <label className="fy-control-field fy-feature-form-span">
                      请求头（Name: Value 或 Name=Value）
                      <textarea
                        className="fy-control-textarea"
                        rows={4}
                        value={headers}
                        onChange={(event) => setHeaders(event.target.value)}
                      />
                    </label>
                  </>
                )}
              </>
            </FeatureTabPanel>
            <FeatureTabPanel
              tabsId="mcp-editor-mode-tabs"
              value="advanced"
              layout="flow"
              active={mode === "advanced"}
              unmountOnExit
              className="fy-feature-form-tab-panel"
            >
              <label className="fy-control-field fy-feature-form-span">
                单个服务配置（JSON）
                <textarea
                  className="fy-control-textarea"
                  rows={14}
                  data-mcp-field="advanced"
                  value={advanced}
                  onChange={(event) => {
                    setAdvanced(event.target.value);
                    setQuickBlock(null);
                  }}
                  spellCheck={false}
                />
              </label>
              {quickBlock ? (
                <div className="fy-feature-form-span">
                  <InlineNotice tone="warning">
                    <p>
                      快速配置不支持这些字段：{quickBlock.join("、")}
                      。要保留它们，请继续在 JSON
                      编辑中保存；不需要的话，可移除后切到快速配置。
                    </p>
                    <Button
                      ref={stripRef}
                      disabled={busy}
                      onClick={stripExtrasAndSwitch}
                    >
                      移除额外字段并切到快速配置
                    </Button>
                  </InlineNotice>
                </div>
              ) : (
                advancedExtraKeys.length > 0 && (
                  <div className="fy-feature-form-span">
                    <InlineNotice>
                      此服务含有快速配置不支持的字段：
                      {advancedExtraKeys.join("、")}
                      。请在这里核对后直接保存。
                    </InlineNotice>
                  </div>
                )
              )}
            </FeatureTabPanel>
            <details className="fy-feature-form-span">
              <summary>更多信息</summary>
              <div className="fy-feature-form-grid">
                {!initial && (
                  <label className="fy-control-field">
                    模板
                    <select
                      className="fy-control-select"
                      value={preset}
                      onChange={(event) => applyPreset(event.target.value)}
                    >
                      <option value="custom">自定义</option>
                      {mcpPresets.map((item) => (
                        <option key={item.id} value={item.id}>
                          {item.name}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                <label className="fy-control-field">
                  描述
                  <Input
                    value={description}
                    onChange={(event) => setDescription(event.target.value)}
                  />
                </label>
                <label className="fy-control-field">
                  标签（逗号分隔）
                  <Input
                    value={tags}
                    onChange={(event) => setTags(event.target.value)}
                  />
                </label>
                <label className="fy-control-field">
                  主页
                  <Input
                    value={homepage}
                    onChange={(event) => setHomepage(event.target.value)}
                  />
                </label>
                <label className="fy-control-field">
                  文档
                  <Input
                    value={docs}
                    onChange={(event) => setDocs(event.target.value)}
                  />
                </label>
              </div>
            </details>
          </>
        )}
        <div className="fy-feature-form-span">
          <p className="fy-feature-description">
            {installed.some((target) => apps[target.id])
              ? "保存后仅分配给所选 Agent。"
              : retained.length
                ? "仅更新 MCP 库中的服务。"
                : "仅保存到 MCP 库，尚未分配给任何 Agent。"}
          </p>
          {installed.length > 0 && (
            <AssignmentPanel
              apps={apps}
              disabled={busy}
              labelSuffix="MCP 分配"
              onToggle={(app, enabled) =>
                setApps((current) => ({ ...current, [app]: enabled }))
              }
              targets={installed}
            />
          )}
          {retained.length > 0 && (
            <p className="fy-feature-description">
              保留 {retained.map(({ label }) => label).join("、")}{" "}
              的原有关联，暂不写入这些软件。
            </p>
          )}
          {unknown.length > 0 && (
            <p className="fy-feature-description">
              暂未确认安装状态的软件有{" "}
              {unknown.map(({ label }) => label).join("、")}，可先保存到 MCP
              库。
            </p>
          )}
          {missing.length > 0 && (
            <>
              <details>
                <summary>未安装软件（{missing.length} 个）</summary>
                <p className="fy-feature-description">
                  {missing.map(({ label }) => label).join("、")}
                </p>
              </details>
              <p className="fy-feature-description">
                如需提前配置，请先保存服务，再到分配中选择「仅保存预配置」。
              </p>
            </>
          )}
          {blockedChanges.length > 0 && (
            <Button
              disabled={busy}
              onClick={() => {
                setApps((current) => {
                  const next = { ...current };
                  for (const target of blockedChanges)
                    next[target.id] = Boolean(initial?.apps[target.id]);
                  return next;
                });
                setErrors([]);
              }}
            >
              取消本次分配更改
            </Button>
          )}
        </div>
      </div>
    </Dialog>
  );
}
