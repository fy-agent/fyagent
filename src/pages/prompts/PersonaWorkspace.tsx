import { useQuery } from "@tanstack/react-query";
import { useCallback, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { useActiveProject } from "../../shared/features/active-project";
import { useFeatures } from "../../shared/features/provider";
import { featureKeys, usePromptLibraries } from "../../shared/features/queries";
import {
  PROMPT_APP_IDS,
  type PromptAppId,
} from "../../shared/features/directory";
import {
  PERSONA_APP_LABELS,
  effectivePersonaDocUsage,
  formatPersonaSource,
  personaErrorMessage,
  type PersonaDoc,
  type PersonaScope,
  type PersonaState,
} from "../../shared/features/persona";
import { Button } from "../../shared/ui/Button";
import { AnimatePresence } from "../../shared/ui/motion";
import { PopoverPrimitive } from "../../shared/ui/vendor";
import { useDialogState } from "../../shared/ui/useDialogState";
import { captureDialogOrigin } from "../../shared/ui/dialogOrigin";
import {
  type PersonaDialog,
  type PersonaIntent,
  type PersonaPromptCandidate,
} from "./PersonaDialog";
import { PersonaHome } from "./PersonaHome";
import { usePersonaCapabilities } from "./PersonaCapabilities";
import { usePersonaMemories } from "./PersonaMemories";
import type { CatalogEntry } from "./persona-catalog";

interface WorkspaceProps {
  editor: typeof PersonaDialog;
  visible: boolean;
  appLabels: Record<PromptAppId, string>;
}

function useLibrary(scope: PersonaScope, project: string, visible: boolean) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.persona(project, scope),
    queryFn: () => ports.persona.read({ scope }),
    enabled: visible,
    retry: false,
    gcTime: 0,
    refetchOnWindowFocus: false,
  });
}

export function PersonaWorkspace(props: WorkspaceProps) {
  const project = useActiveProject(props.visible);
  if (project.isLoading)
    return (
      <div className="fy-feature-route-loading" role="status">
        正在读取数字人格
      </div>
    );
  const identity = project.data?.scope ?? "local";
  return <Catalog key={identity} {...props} project={identity} />;
}

function Catalog({
  editor: PersonaEditor,
  visible,
  appLabels,
  project,
}: WorkspaceProps & { project: string }) {
  const { notify } = useFeatures();
  const personal = useLibrary("personal", project, visible);
  const scoped = useLibrary("project", project, visible);
  const capabilities = usePersonaCapabilities(visible);
  const memories = usePersonaMemories(visible);
  const prompts = usePromptLibraries();
  const [intent, setIntent, sessionKey] = useDialogState<PersonaIntent>();
  const origin = useRef<HTMLElement | null>(null);
  const [receipts, setReceipts] = useState<
    Partial<Record<PersonaScope, string>>
  >({});
  const updateReceipt = useCallback(
    (scope: PersonaScope, receipt: string | null) => {
      setReceipts((current) => ({ ...current, [scope]: receipt ?? undefined }));
    },
    [],
  );
  const refreshLibrary = () => {
    void personal.refetch();
    void scoped.refetch();
  };
  const open = (request: PersonaIntent) => {
    if (document.activeElement instanceof HTMLElement)
      captureDialogOrigin(origin, document.activeElement);
    setIntent(request);
  };
  const copy = async (doc: PersonaDoc) => {
    try {
      await navigator.clipboard.writeText(doc.body);
      notify({ title: "已复制正文，可以粘贴给助手。", tone: "success" });
    } catch {
      notify({ title: "请展开条目，选中正文后手动复制。", tone: "error" });
    }
  };
  const entries: CatalogEntry[] = [];
  const candidates: PersonaPromptCandidate[] = [];
  const documents = new Map<string, { doc: PersonaDoc; scope: PersonaScope }>();
  const addDocuments = (state: PersonaState | undefined) => {
    if (!state) return;
    const { scope } = state;
    for (const doc of state.documents) {
      const id = scope + ":" + doc.id;
      documents.set(id, { doc, scope });
      const manual = doc.usage === "manual";
      const published =
        state.lastPublished?.find((item) => item.id === doc.id)?.targets ?? [];
      const awaiting = doc.targets.filter((app) => !published.includes(app));
      const recorded = published.length
        ? "本版本写入记录 · " +
          published.map((app) => PERSONA_APP_LABELS[app]).join("、") +
          "。"
        : "";
      const planned = awaiting.length
        ? "已选、待核对 · " +
          awaiting.map((app) => PERSONA_APP_LABELS[app]).join("、") +
          "。"
        : "";
      entries.push({
        id,
        kind: doc.category ?? (scope === "project" ? "rule" : "instruction"),
        title: doc.title,
        body: doc.body,
        source: formatPersonaSource(doc.source),
        scope,
        state: published.length ? "assigned" : "kept",
        targets: published,
        usage: effectivePersonaDocUsage(doc),
        condition: doc.condition,
        selectable: !manual,
        detail: (
          <p className="fy-persona-source-detail">
            第 {doc.version} 版 ·{" "}
            {manual
              ? "需要时复制给助手，不会自动写入。"
              : doc.targets.length
                ? recorded + planned + "点“预览写入”可检查当前文件。"
                : "只保存在芙柚里。选好软件后可预览写入。"}
          </p>
        ),
        actions: (
          <>
            {manual ? (
              <Button key="copy" onClick={() => void copy(doc)}>
                复制正文
              </Button>
            ) : doc.targets.length ? (
              <Button
                key="preview"
                dialogOriginRef={origin}
                onClick={() =>
                  setIntent({ kind: "preview", scope, targets: doc.targets })
                }
              >
                预览写入
              </Button>
            ) : (
              <Button
                key="assign"
                dialogOriginRef={origin}
                onClick={() =>
                  setIntent({ kind: "assign", scope, ids: [doc.id] })
                }
              >
                选 Agent
              </Button>
            )}
            <Button
              key="edit"
              dialogOriginRef={origin}
              onClick={() => setIntent({ kind: "edit", scope, id: doc.id })}
            >
              编辑
            </Button>
            {!manual && (
              <Button key="copy" onClick={() => void copy(doc)}>
                复制正文
              </Button>
            )}
          </>
        ),
      });
    }
  };
  addDocuments(personal.data);
  addDocuments(scoped.data);
  for (const [index, app] of PROMPT_APP_IDS.entries()) {
    for (const prompt of prompts[index]?.data ?? []) {
      const candidate = { app, appLabel: appLabels[app], prompt };
      candidates.push(candidate);
      entries.push({
        id: `prompt:${app}:${prompt.id}`,
        kind: "instruction",
        title: prompt.name,
        body: prompt.content,
        source: appLabels[app],
        scope: "shared",
        usage: prompt.enabled ? "always" : "manual",
        targets: prompt.enabled ? [app] : [],
        state: prompt.enabled ? "assigned" : "review",
        detail: (
          <p className="fy-persona-source-detail">
            来自原指令库。保留为独立文档后，原指令不会跟着修改。
          </p>
        ),
        actions: (
          <>
            <Button
              dialogOriginRef={origin}
              onClick={() =>
                setIntent({ kind: "import", scope: "personal", candidate })
              }
            >
              保留为文档
            </Button>
            <Link to={"/knowledge/instructions?target=" + app}>原指令库</Link>
          </>
        ),
      });
    }
  }
  entries.push(...memories.entries, ...capabilities.entries);
  const assign = (ids: string[]) => {
    const chosen = ids.map((id) => documents.get(id));
    const scope = chosen[0]?.scope;
    if (
      !scope ||
      chosen.some(
        (item) => item?.scope !== scope || item.doc.usage === "manual",
      )
    )
      return;
    open({
      kind: "assign",
      scope,
      ids: chosen.flatMap((item) => (item ? [item.doc.id] : [])),
    });
  };
  const errors = [
    ...[personal, scoped].map((q) =>
      q.error ? personaErrorMessage(q.error) : null,
    ),
    prompts.some((p) => p.isError) ? "部分指令暂时无法读取。" : null,
    memories.error,
    capabilities.error,
  ];
  const toolbar = (
    <div className="fy-persona-catalog-tools">
      {memories.create}
      <Button
        dialogOriginRef={origin}
        onClick={() => setIntent({ kind: "manage", scope: "personal" })}
      >
        文档与写入
      </Button>
      <PopoverPrimitive.Root>
        <PopoverPrimitive.Trigger asChild>
          <Button>更多管理</Button>
        </PopoverPrimitive.Trigger>
        <PopoverPrimitive.Portal>
          <PopoverPrimitive.Content
            className="fy-feature-menu-popover fy-persona-links"
            align="end"
            sideOffset={6}
            aria-label="更多管理"
          >
            <PopoverPrimitive.Close asChild>
              <Button onClick={() => open({ kind: "new", scope: "project" })}>
                新增项目规则
              </Button>
            </PopoverPrimitive.Close>
            <Link to="/knowledge/instructions">指令库与模板</Link>
            <Link to="/knowledge/memory">记忆与项目规则</Link>
            <Link to="/connections/capabilities/skills">技能管理与导入</Link>
            <Link to="/connections/capabilities/mcp">工具管理与诊断</Link>
          </PopoverPrimitive.Content>
        </PopoverPrimitive.Portal>
      </PopoverPrimitive.Root>
    </div>
  );
  return (
    <>
      <PersonaHome
        entries={entries}
        loading={
          personal.isLoading ||
          scoped.isLoading ||
          capabilities.loading ||
          memories.loading ||
          prompts.some((p) => p.isLoading)
        }
        busy={!!intent}
        error={[...new Set(errors.filter(Boolean))].join(" ")}
        toolbar={toolbar}
        overlay={
          <>
            {capabilities.overlay}
            {memories.overlay}
          </>
        }
        onRefresh={() => {
          refreshLibrary();
          capabilities.refresh();
          memories.refresh();
          for (const q of prompts) void q.refetch();
        }}
        onAssign={assign}
        onNew={() => open({ kind: "new", scope: "personal" })}
      />
      <AnimatePresence>
        {intent && (
          <PersonaEditor
            key={sessionKey}
            open
            initial={intent}
            originRef={origin}
            promptCandidates={candidates}
            lastReceipts={receipts}
            onReceiptChange={updateReceipt}
            onClose={() => {
              setIntent(null);
              refreshLibrary();
            }}
          />
        )}
      </AnimatePresence>
    </>
  );
}
