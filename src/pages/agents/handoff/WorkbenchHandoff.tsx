import {
  type ClipboardEvent,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { directoryEntry } from "../../../shared/features/directory";
import {
  HANDOFF_TARGETS,
  currentApproval,
  handoffError,
  handoffScope,
  matchesHandoff,
  matchesDraft,
  type Draft,
  type Gap,
  type HandoffPacket,
  type HandoffRequest,
  type HandoffTarget,
  type Preview,
  type WorkbenchHandoffPort,
} from "../../../shared/features/workbench-handoff";
import { Button } from "../../../shared/ui/Button";
import { usePersistentVisibility } from "../../../shared/ui/PersistentSurface";
import { Checkbox, InlineNotice } from "../../../shared/ui/primitives";
import "./handoff.css";

interface Props {
  scope: string;
  active: boolean;
  port: WorkbenchHandoffPort;
  onPreparingChange?: (preparing: boolean) => void;
}

const fields = [
  ["goal", "交接目标"],
  ["nextStep", "下一步"],
  ["confirmedDecisions", "已确认事项"],
  ["openQuestions", "待解决的问题"],
  ["touchedFiles", "涉及文件"],
] as const;
const reasons: Record<Gap, string> = {
  invalid: "请检查输入内容。文件请填写项目内的相对路径。",
  tooLarge: "内容过多，请精简要点或减少引用。",
  sensitive: "请移除敏感信息、完整对话和本机路径，再重新检查。",
  missingGoal: "请填写交接目标。",
  missingNextStep: "请填写下一步。",
  missingRule: "请勾选必需的规则。若列表中没有，请先核对目标软件的使用权限。",
  ruleUnavailable:
    "规则已不可用，或团队未允许向此软件交接。请核对权限，或改选其他软件。",
  ruleConflict: "选中的规则有冲突，请取消冲突的可选项，或先修改规则。",
  artifactUnavailable: "部分成果已不可用，请清除选择并重新检查。",
  billingUnclear: "计费账号未确认，请先核对目标软件的账号。",
  expired: "本次检查已过期，请重新检查。",
  stale: "交接内容或目标已变化，请重新检查。",
};
const scopes = { team: "团队", project: "项目", personal: "个人" };
type Edits = Record<keyof HandoffPacket, string>;
const initial: Edits = {
  goal: "",
  nextStep: "",
  confirmedDecisions: "",
  openQuestions: "",
  touchedFiles: "",
};
const lines = (s: string) => s.split(/\r?\n/).filter((part) => !!part.trim());
type Selection = { artifactIds: string[]; ruleIds: string[] };
const empty: Selection = { artifactIds: [], ruleIds: [] };
function request(
  targetAgent: HandoffTarget,
  form: Edits,
  selection: Selection,
): HandoffRequest {
  return {
    targetAgent,
    input: {
      packet: {
        goal: form.goal,
        confirmedDecisions: lines(form.confirmedDecisions),
        openQuestions: lines(form.openQuestions),
        touchedFiles: lines(form.touchedFiles),
        nextStep: form.nextStep,
      },
      ...selection,
    },
  };
}

type Status =
  | { kind: "editing" | "checking" | "preparing" }
  | { kind: "checked"; serial: number; request: HandoffRequest }
  | { kind: "failed"; error: Gap | null; uncertain: boolean }
  | { kind: "ready"; draft: Draft };

export function WorkbenchHandoff({ active, ...editor }: Props) {
  const visible = usePersistentVisibility();
  if (!active || !visible) return null;
  if (!handoffScope.safeParse(editor.scope).success)
    return <InlineNotice tone="warning">请先选择当前项目。</InlineNotice>;
  return <Editor key={editor.scope} {...editor} />;
}

function Editor({ scope, port, onPreparingChange }: Omit<Props, "active">) {
  const [target, setTarget] = useState<HandoffTarget | null>(null);
  const [forms, setForms] = useState<
    Partial<Record<HandoffTarget | "unspecified", Edits>>
  >({});
  const formFor = (id: HandoffTarget | null) =>
    forms[id ?? "unspecified"] ?? forms.unspecified ?? initial;
  const form = formFor(target);
  function setForm(next: Edits) {
    setForms({ ...forms, [target ?? "unspecified"]: next });
  }
  const [selection, setSelection] = useState(empty);
  const [view, setView] = useState<Preview | null>(null);
  const [status, setStatus] = useState<Status>({ kind: "editing" });
  const serial = useRef(0);
  const output = useRef<HTMLTextAreaElement>(null);
  const recipient = useRef<HTMLSelectElement>(null);
  const focusRecipient = useRef(false);
  const [owner, setOwner] = useState(port);
  if (owner !== port) {
    setOwner(port);
    setTarget(null);
    setForms({});
    setView(null);
    setSelection(empty);
    setStatus({ kind: "editing" });
  }
  const preparing = status.kind === "preparing";
  useLayoutEffect(() => {
    if (!preparing || !onPreparingChange) return;
    onPreparingChange(true);
    return () => onPreparingChange(false);
  }, [preparing, onPreparingChange]);
  useLayoutEffect(
    () => () => {
      serial.current++;
    },
    [port],
  );
  function invalidate(next: Status) {
    serial.current++;
    setStatus(next);
  }
  const failed = useCallback((error: unknown, uncertain = false) => {
    serial.current++;
    const code = handoffError(error);
    if (code === "expired" || uncertain) setSelection(empty);
    setView(null);
    setStatus({ kind: "failed", error: code, uncertain });
  }, []);
  useEffect(() => {
    const pending = status.kind === "checking" || preparing;
    const deadline = view?.expiresAtMs;
    if (!pending && !deadline) return;
    const limit = Math.min(
      pending ? 30_000 : Infinity,
      deadline === undefined ? Infinity : deadline - Date.now(),
    );
    const current = serial.current;
    const stop = () => {
      if (current !== serial.current) return;
      if (status.kind === "ready") focusRecipient.current = true;
      failed(
        view && !currentApproval(view) ? "expired" : "unavailable",
        preparing,
      );
    };
    // A suspended webview can resume after the wall-clock deadline before
    // its pending timers have run.
    const recheck = () => {
      if (view && !currentApproval(view)) stop();
    };
    const timer = setTimeout(stop, Math.max(0, limit));
    window.addEventListener("focus", recheck);
    window.addEventListener("pageshow", recheck);
    document.addEventListener("visibilitychange", recheck);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("focus", recheck);
      window.removeEventListener("pageshow", recheck);
      document.removeEventListener("visibilitychange", recheck);
    };
  }, [failed, preparing, status, view]);
  useLayoutEffect(() => {
    if (status.kind === "ready") output.current?.focus();
    else if (focusRecipient.current) {
      focusRecipient.current = false;
      recipient.current?.focus();
    }
  }, [status]);

  async function inspect(next: HandoffRequest) {
    const current = ++serial.current;
    setView(null);
    setStatus({ kind: "checking" });
    try {
      const result = await port.preview(scope, next);
      if (serial.current !== current) return;
      if (!currentApproval(result)) return failed("expired");
      if (!matchesHandoff(next, result)) return failed("stale");
      setView(result);
      setStatus({ kind: "checked", serial: current, request: next });
    } catch (error) {
      if (serial.current === current) failed(error);
    }
  }
  function changeTarget(value: string) {
    const next = HANDOFF_TARGETS.find((t) => t === value) ?? null;
    setTarget(next);
    setSelection(empty);
    setView(null);
    invalidate({ kind: "editing" });
    if (next) void inspect(request(next, formFor(next), empty));
  }
  function restore(packet: HandoffPacket) {
    setForm({
      goal: packet.goal,
      nextStep: packet.nextStep,
      confirmedDecisions: packet.confirmedDecisions.join("\n"),
      openQuestions: packet.openQuestions.join("\n"),
      touchedFiles: packet.touchedFiles.join("\n"),
    });
    setSelection(empty);
    setView(null);
    invalidate({ kind: "editing" });
  }
  function choose(group: keyof Selection, id: string, checked: boolean) {
    const ids = selection[group];
    setSelection({
      ...selection,
      [group]: checked ? [...ids, id] : ids.filter((key) => key !== id),
    });
    invalidate({ kind: "editing" });
  }
  async function prepare() {
    if (
      status.kind !== "checked" ||
      status.serial !== serial.current ||
      !view ||
      view.gaps.length
    )
      return;
    if (!currentApproval(view)) return failed("expired");
    const current = ++serial.current;
    setStatus({ kind: "preparing" });
    const { contextManifestDigest, grantGeneration, expiresAtMs } = view;
    try {
      const draft = await port.prepare(scope, {
        ...status.request,
        approval: { contextManifestDigest, grantGeneration, expiresAtMs },
      });
      if (current !== serial.current) return;
      if (!currentApproval(view)) return failed("expired", true);
      if (!matchesDraft(status.request.input, draft, view))
        return failed("stale", true);
      setStatus({ kind: "ready", draft });
    } catch (error) {
      const code = handoffError(error);
      if (current === serial.current)
        failed(error, !code || code === "stale" || code === "expired");
    }
  }

  const name = target ? directoryEntry(target).displayName : "";
  const ready = status.kind === "ready";
  const busy = status.kind === "checking" || preparing;
  const checked = status.kind === "checked" && !!view;
  const previous = view?.previousPacket;
  const references = useMemo(() => {
    const counts = new Map<string, number>();
    const rows = (view?.artifacts ?? []).map(({ id, title }) => {
      const short = id.slice(0, 8);
      counts.set(short, (counts.get(short) ?? 0) + 1);
      return { id, title, short };
    });
    return rows.map(({ id, title, short }) => ({
      id,
      label: `${title} · ${counts.get(short) === 1 ? short : id}`,
    }));
  }, [view]);
  function guardCopy(event: ClipboardEvent) {
    if (view && currentApproval(view)) return;
    event.preventDefault();
    if (ready) focusRecipient.current = true;
    failed("expired", preparing);
  }
  const billing =
    view &&
    (view.verifyBilling ? (
      <InlineNotice tone="warning">
        请在 {name} 中自行核对模型和计费账号。
      </InlineNotice>
    ) : (
      <p>
        {name} · {view.model} · {view.billingDisclosure}
      </p>
    ));
  return (
    <div className="fy-workbench-handoff">
      <label hidden={ready}>
        交接给
        <select
          className="fy-control-select"
          ref={recipient}
          value={target ?? ""}
          disabled={preparing}
          onChange={(e) => changeTarget(e.currentTarget.value)}
        >
          <option value="">请选择目标软件</option>
          {HANDOFF_TARGETS.map((id) => (
            <option key={id} value={id}>
              {directoryEntry(id).displayName}
            </option>
          ))}
        </select>
      </label>
      {status.kind === "ready" ? (
        <>
          <p role="status">
            {status.draft.manualPasteOnly
              ? "已生成交接包，请人工粘贴续聊。"
              : "已生成交接包，尚未发送。"}
          </p>
          {billing}
          <textarea
            className="fy-control-textarea"
            rows={9}
            ref={output}
            aria-label="交接包"
            readOnly
            onCopyCapture={guardCopy}
            value={status.draft.content}
          />
          <div className="fy-handoff-actions">
            <Button
              onClick={() => {
                if (!view || !currentApproval(view)) return failed("expired");
                output.current?.focus();
                output.current?.select();
              }}
            >
              选中全文
            </Button>
            <Button
              onClick={() => {
                focusRecipient.current = true;
                setView(null);
                setSelection(empty);
                invalidate({ kind: "editing" });
              }}
            >
              返回编辑
            </Button>
          </div>
        </>
      ) : (
        <>
          <p>
            来源为本地工作台。只交接填写的要点和勾选的内容，原对话不会自动带入。
          </p>
          {previous && (
            <>
              <p>
                生成交接包会替换 {name}{" "}
                上次的交接草稿。恢复上次要点会替换当前填写的内容，请重新勾选并检查。
              </p>
              <div className="fy-handoff-actions">
                <Button disabled={busy} onClick={() => restore(previous)}>
                  恢复上次要点
                </Button>
              </div>
            </>
          )}
          <div className="fy-handoff-fields">
            {fields.map(([key, label]) => (
              <label key={key}>
                {label}
                <textarea
                  className="fy-control-textarea"
                  rows={2}
                  value={form[key]}
                  disabled={preparing}
                  required={key === "goal" || key === "nextStep"}
                  placeholder={
                    key === "touchedFiles"
                      ? "每行一个相对路径，例如 docs/说明.md"
                      : key === "confirmedDecisions" || key === "openQuestions"
                        ? "每行一项，选填"
                        : undefined
                  }
                  onChange={(e) => {
                    setForm({ ...form, [key]: e.currentTarget.value });
                    invalidate({ kind: "editing" });
                  }}
                />
              </label>
            ))}
          </div>
          {view && view.rules.length > 0 && (
            <fieldset onCopyCapture={guardCopy}>
              <legend>规则与记忆</legend>
              {view.rules.map((item) => (
                <label key={item.id}>
                  <Checkbox
                    disabled={preparing}
                    checked={selection.ruleIds.includes(item.id)}
                    onCheckedChange={(checked) =>
                      choose("ruleIds", item.id, checked)
                    }
                  />
                  <span>
                    {scopes[item.scope]}
                    {item.required ? "（必需）" : ""} · {item.text}
                  </span>
                </label>
              ))}
            </fieldset>
          )}
          {references.length > 0 && (
            <fieldset onCopyCapture={guardCopy}>
              <legend>已确认的成果引用</legend>
              {references.map((item) => (
                <label key={item.id}>
                  <Checkbox
                    disabled={preparing}
                    checked={selection.artifactIds.includes(item.id)}
                    onCheckedChange={(checked) =>
                      choose("artifactIds", item.id, checked)
                    }
                  />
                  <span>{item.label}</span>
                </label>
              ))}
            </fieldset>
          )}
          {checked && (
            <>
              {billing}
              {view.gaps.length > 0 ? (
                <InlineNotice tone="warning">
                  {view.gaps.map((code) => (
                    <p key={code}>{reasons[code]}</p>
                  ))}
                </InlineNotice>
              ) : (
                <p role="status">
                  {view.manualPasteOnly ? "生成后请手动粘贴到" : "准备交接给"}{" "}
                  {name}。本次检查有效至{" "}
                  {new Date(view.expiresAtMs).toLocaleTimeString("zh-CN")}。
                </p>
              )}
            </>
          )}
          {busy && (
            <p role="status">
              {status.kind === "checking"
                ? "正在核对交接内容…"
                : "正在生成交接包…"}
            </p>
          )}
          {status.kind === "failed" && (
            <InlineNotice tone="error">
              {status.uncertain &&
                status.error === "expired" &&
                "本次检查已过期。"}
              {status.uncertain
                ? "暂时无法确认交接草稿是否已保存。请重新打开交接窗口，选择同一软件核对上次要点，再重新检查。"
                : status.error
                  ? reasons[status.error]
                  : "暂时无法核对交接内容，请重新检查。"}
            </InlineNotice>
          )}
          <div className="fy-handoff-actions">
            <Button
              disabled={!target || busy}
              onClick={() => {
                if (target) void inspect(request(target, form, selection));
              }}
            >
              检查交接内容
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={!checked || view.gaps.length > 0}
              onClick={() => void prepare()}
            >
              确认生成交接包
            </Button>
            {selection.artifactIds.length + selection.ruleIds.length > 0 && (
              <Button
                disabled={preparing}
                onClick={() => {
                  setSelection(empty);
                  invalidate({ kind: "editing" });
                }}
              >
                清除选择
              </Button>
            )}
          </div>
        </>
      )}
    </div>
  );
}
