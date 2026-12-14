import {
  AGENT_DISPLAY_ORDER,
  directoryEntry,
} from "../../shared/features/directory";
import type {
  AgentCatalogEntry,
  AgentCatalogId,
} from "../../shared/features/types";

export type GuidePurpose = "office" | "coding" | "both";

export const GUIDE_PURPOSES: readonly {
  id: GuidePurpose;
  label: string;
  description: string;
}[] = [
  { id: "office", label: "日常办公", description: "文档、表格与资料整理" },
  { id: "coding", label: "编程开发", description: "写代码、修问题与测试" },
  { id: "both", label: "两者都用", description: "办公与开发都会用" },
];

const reasons: Record<AgentCatalogId, string> = {
  qoderwork: "整理文件、处理数据与生成文档（仅支持官方模型）",
  "trae-work": "文档、演示稿与资料调研（仅支持官方模型）",
  workbuddy: "桌面办公全能助手，支持接入自有第三方模型与 Skills",
  grokbuild: "终端编码工具，支持接入自定义 Provider 与 MCP",
  codex: "支持桌面端与终端编码开发，可一键接入主流大模型",
  "claude-code": "在终端中理解、修改和测试代码，支持第三方兼容网关",
  opencode: "开源多端编码工具，支持同时连接多个自定义模型 Provider",
  omp: "轻量命令行编程助手，支持接入自定义模型与切换默认模型",
};

export interface FirstUseOfficialCliCommand {
  readonly command: string;
  readonly prerequisite: string;
}

/**
 * Exhaustive closed mapping of verified official CLI install commands (#467 handoff).
 * Never carries URLs: official download URLs come strictly from native catalog officialLinks.
 */
export const FIRST_USE_OFFICIAL_CLI_COMMANDS: Readonly<
  Record<AgentCatalogId, FirstUseOfficialCliCommand | null>
> = {
  qoderwork: null,
  "trae-work": null,
  workbuddy: null,
  codex: null,
  opencode: null,
  omp: null,
  "claude-code": {
    command: "npm install -g @anthropic-ai/claude-code",
    prerequisite: "需要本机已安装 Node.js 22 或更高版本",
  },
  grokbuild: {
    command: "npm install -g @xai-official/grok",
    prerequisite: "需要本机已安装 Node.js 与 npm",
  },
};

export function firstUseRecommendations(
  entries: readonly AgentCatalogEntry[],
  purpose: GuidePurpose,
) {
  const order = AGENT_DISPLAY_ORDER.filter((id) =>
    directoryEntry(id).guide.some((item) => item === purpose),
  );
  return order.flatMap((id) => {
    const entry = entries.find((candidate) => candidate.id === id);
    if (!entry) return [];
    return [
      {
        entry,
        reason: reasons[entry.id],
        badge: "可接入自有模型",
      },
    ];
  });
}
