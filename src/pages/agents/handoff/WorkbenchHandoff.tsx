import {
  useCallback,
  useEffect,
  useLayoutEffect,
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
  ruleUnavailable: "部分规则已不可用，请清除选择并重新检查。",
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
  | { kind: "failed"; error: Gap | null }
  | { kind: "ready"; draft: Draft };

export function WorkbenchHandoff({ scope, active, port }: Props) {
  const visible = usePersistentVisibility();
  if (!active || !visible) return null;
  if (!handoffScope.safeParse(scope).success)
    return <InlineNotice tone="warning">请先选择当前项目。</InlineNotice>;
  return <Editor key={scope} scope={scope} port={port} />;
}

function Editor({ scope, port }: Pick<Props, "scope" | "port">) {
  const [target, setTarget] = useState<HandoffTarget | null>(null);
  const [form, setForm] = useState(initial);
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
    setView(null);
    setSelection(empty);
    setStatus({ kind: "editing" });
  }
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
  const failed = useCallback((error: unknown) => {
    serial.current++;
    setView(null);
    setStatus({ kind: "failed", error: handoffError(error) });
  }, []);
  useEffect(() => {
    if (status.kind === "ready" || status.kind === "failed") return;
    const pending = status.kind === "checking" || status.kind === "preparing";
    const deadline =
      view && status.kind !== "checking" ? view.expiresAtMs : undefined;
    if (!pending && !deadline) return;
    const limit = Math.min(
      pending ? 30_000 : Infinity,
      deadline === undefined ? Infinity : deadline - Date.now(),
    );
    const current = serial.current;
    const timer = setTimeout(
      () => {
        if (current !== serial.current) return;
        failed(deadline && Date.now() >= deadline ? "expired" : "unavailable");
      },
      Math.max(0, limit),
    );
    return () => clearTimeout(timer);
  }, [failed, status, view]);
  useLayoutEffect(() => {
    if (status.kind === "ready") output.current?.focus();
    else if (focusRecipient.current) {
      focusRecipient.current = false;
      recipient.current?.focus();
    }
  }, [status]);

  async function inspect(next: HandoffRequest) {
    const current = ++serial.current;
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
    if (next) void inspect(request(next, form, empty));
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
      if (!currentApproval(view)) return failed("expired");
      if (!matchesDraft(status.request.input, draft, view))
        return failed("stale");
      setStatus({ kind: "ready", draft });
    } catch (error) {
      if (current === serial.current) failed(error);
    }
  }

  const name = target ? directoryEntry(target).displayName : "";
  const ready = status.kind === "ready";
  const busy = status.kind === "checking" || status.kind === "preparing";
  const checked = status.kind === "checked" && !!view;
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
            value={status.draft.content}
          />
          <div className="fy-handoff-actions">
            <Button
              onClick={() => {
                output.current?.focus();
                output.current?.select();
              }}
            >
              选中全文
            </Button>
            <Button
              onClick={() => {
                focusRecipient.current = true;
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
          <div className="fy-handoff-fields">
            {fields.map(([key, label]) => (
              <label key={key}>
                {label}
                <textarea
                  className="fy-control-textarea"
                  rows={2}
                  value={form[key]}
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
            <fieldset>
              <legend>规则与记忆</legend>
              {view.rules.map((item) => (
                <label key={item.id}>
                  <Checkbox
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
          {view && view.artifacts.length > 0 && (
            <fieldset>
              <legend>已确认的成果引用</legend>
              {view.artifacts.map((item) => (
                <label key={item.id}>
                  <Checkbox
                    checked={selection.artifactIds.includes(item.id)}
                    onCheckedChange={(checked) =>
                      choose("artifactIds", item.id, checked)
                    }
                  />
                  <span>{item.title}</span>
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
              {status.error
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
