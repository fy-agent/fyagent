import { useNavigate } from "react-router-dom";
import { LightningIcon } from "@phosphor-icons/react/dist/csr/Lightning";
import { PlusIcon } from "@phosphor-icons/react/dist/csr/Plus";
import { getAgentIcon, type AgentIconId } from "../../shared/assets/agents";
import {
  useManagedAuthOverview,
  useOmpConfig,
  useOpenCodeModelSnapshot,
  useProviderSummary,
  useTraeWorkModelIds,
  useWorkBuddyStatus,
} from "../../shared/features/queries";
import { Button } from "../../shared/ui/Button";
import { enqueueSourceSetupHandoff } from "./SourceSetupDialog";
import { MODEL_TARGETS, type ModelTarget } from "./quickSetup";

const providers = {
  openai: "OpenAI",
  xai: "xAI",
  github_copilot: "GitHub Copilot",
};

export function ModelsOverview({
  labels,
  icons,
  onSelect,
  onBatch,
}: {
  labels: Record<ModelTarget, string>;
  icons: Readonly<Record<ModelTarget, AgentIconId>>;
  onSelect: (target: ModelTarget) => void;
  onBatch: (element: HTMLElement) => void;
}) {
  const navigate = useNavigate();
  const auth = useManagedAuthOverview();
  const codex = useProviderSummary("codex");
  const claude = useProviderSummary("claude");
  const grok = useProviderSummary("grokbuild");
  const opencode = useOpenCodeModelSnapshot();
  const omp = useOmpConfig();
  const buddy = useWorkBuddyStatus();
  const trae = useTraeWorkModelIds();
  const stateLabel = (
    query: { isPending: boolean; isError: boolean },
    value?: string | null,
  ) =>
    query.isError
      ? "读取失败"
      : query.isPending
        ? "正在读取…"
        : value || "未设置";
  const provider = (query: typeof codex) => {
    const live = query.data?.live;
    if (live?.state === "unreadable") return "读取失败";
    if (live?.state === "configured")
      return live.connection.modelId || "使用软件默认模型";
    return stateLabel(
      query,
      live ? null : query.data?.providers[query.data.currentId]?.modelId,
    );
  };
  const values: Record<ModelTarget, string> = {
    codex: provider(codex),
    claude: provider(claude),
    grokbuild: provider(grok),
    omp: stateLabel(omp, omp.data?.defaultModel),
    opencode: stateLabel(opencode, opencode.data?.selectedModel),
    workbuddy: stateLabel(
      buddy,
      buddy.data?.modelCount ? `已配置 ${buddy.data.modelCount} 个模型` : null,
    ),
    trae: stateLabel(
      trae,
      trae.data?.modelIds.length
        ? trae.data.modelIds.join("、")
        : "使用官方模型",
    ),
    qoderwork: "使用官方模型",
  };
  const accounts = auth.data?.accounts ?? [];
  const openAccounts = () =>
    navigate("/connections/sources/auth?view=accounts");
  const addAccount = () => {
    const token = enqueueSourceSetupHandoff({
      kind: "official-login",
      consumer: null,
      provider: null,
    });
    navigate("/connections/sources/auth?view=accounts", {
      state: { sourceSetupToken: token },
    });
  };
  const rank = (target: ModelTarget) => {
    if (target === "qoderwork" || target === "trae") return 2;
    if (["未设置", "正在读取…", "读取失败"].includes(values[target])) return 1;
    return 0;
  };
  const ordered = [...MODEL_TARGETS].sort((a, b) => rank(a) - rank(b));
  return (
    <div className="fy-model-overview" data-testid="models-overview">
      <section>
        <header>
          <h1>软件使用的模型</h1>
          <Button
            className="fy-control-button-primary"
            onClick={(e) => onBatch(e.currentTarget)}
          >
            <LightningIcon size={16} />
            一键配置主流大模型
          </Button>
        </header>
        <div className="fy-model-table">
          {ordered.map((target) => {
            const connection = auth.data?.connections.find(
              (c) => c.consumer === target && c.accountId,
            );
            return (
              <button
                type="button"
                key={target}
                className="fy-model-line"
                data-testid={`model-target-${target}`}
                onClick={() => onSelect(target)}
              >
                <strong>
                  <img
                    alt=""
                    src={getAgentIcon(icons[target])}
                    width="22"
                    height="22"
                  />
                  {labels[target]}
                </strong>
                <span title={values[target]}>{values[target]}</span>
                <small>
                  {connection?.pendingRestart
                    ? "重启后生效"
                    : connection?.provider
                      ? providers[connection.provider]
                      : ""}
                </small>
                <span>
                  {target === "qoderwork" || target === "trae"
                    ? "查看"
                    : values[target] === "未设置"
                      ? "配置"
                      : "管理"}
                </span>
              </button>
            );
          })}
        </div>
      </section>
      <section>
        <header>
          <h2>账号</h2>
          <div>
            <Button className="fy-control-button-ghost" onClick={openAccounts}>
              管理账号
            </Button>
            <Button onClick={addAccount}>
              <PlusIcon size={16} />
              添加账号
            </Button>
          </div>
        </header>
        <div className="fy-model-table">
          {accounts.length ? (
            accounts.map((a) => (
              <button
                type="button"
                key={a.accountId}
                className="fy-model-line"
                onClick={() =>
                  navigate(
                    `/connections/sources/auth?view=accounts&account=${encodeURIComponent(a.accountId)}`,
                  )
                }
              >
                <strong>{providers[a.provider]}</strong>
                <span>{a.displayName || a.login}</span>
                <small>{a.isDefault ? "默认账号" : a.planSummary}</small>
                <span>管理</span>
              </button>
            ))
          ) : (
            <p>
              {auth.isError
                ? "暂时无法读取账号，请在「管理账号」中重试。"
                : auth.isPending
                  ? "正在读取账号…"
                  : "可添加 OpenAI、xAI 或 GitHub Copilot 账号。"}
            </p>
          )}
        </div>
      </section>
    </div>
  );
}
