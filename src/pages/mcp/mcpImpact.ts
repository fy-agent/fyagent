import type { McpCatalogItem } from "./catalog";
import type { McpServerSpec } from "../../shared/features/types";

// A command, path or argument can itself contain a credential. Never derive
// preview text from arbitrary executables or rely on recognising secret flags.
const LAUNCHER =
  /^(?:cmd|node|npx|npm|bun|bunx|deno|uv|uvx|python3?|pipx|docker|java|sh|bash|pwsh)(?:\.exe|\.cmd)?$/i;

export function mcpImpact(spec: McpServerSpec): string {
  const file = spec.command?.split(/[\\/]/).pop();
  let destination = file && LAUNCHER.test(file) ? file : "自定义程序（已隐藏）";
  let hidden =
    Object.keys(spec.env ?? {}).length +
    Object.keys(spec.headers ?? {}).length +
    (spec.args?.length ?? 0);
  if (spec.url) {
    try {
      const url = new URL(spec.url);
      destination = url.hostname || "远程主机（已隐藏）";
      hidden +=
        url.searchParams.size +
        [url.username, url.password, url.hash].filter(Boolean).length;
    } catch {
      destination = "远程主机（已隐藏）";
    }
  }
  return `${destination} · 敏感字段 ${hidden} 项`;
}

const WRITE_SCOPE: Record<string, string> = {
  feishu: "可修改飞书文档",
  dingtalk: "可修改钉钉日程与待办",
  yunxiao: "可修改云效项目与流水线",
  playwright: "可操作浏览器页面",
  filesystem: "可修改授权目录中的文件",
  memory: "可修改本地知识图谱",
  "tencent-docs": "可修改腾讯文档与表格",
  tapd: "可修改 TAPD 需求与任务",
  yuque: "可修改语雀知识库文档",
  apifox: "可修改项目 API 文档",
  "chrome-devtools": "可控制本机 Chrome 页面",
  git: "可修改本地 Git 仓库",
  "edgeone-pages": "可向公网发布网页",
  martllm: "可付费生成图片和视频",
  cloudbase: "可修改云数据库并部署应用",
  "aliyun-dms": "可修改数据库记录与表结构",
  "aliyun-rds": "可操作 RDS 实例与账号",
  dbhub: "可修改所连数据库",
  starrocks: "可修改数据仓库与表结构",
};

export function writeScope(item: McpCatalogItem) {
  return item.privilege === "write" || item.privilege === "cloud"
    ? (WRITE_SCOPE[item.id] ?? `可修改 ${item.name} 中的数据`)
    : null;
}

export type RuntimeCheck = { node: boolean; npx: boolean } | null | undefined;

export function requirementLabel(item: McpCatalogItem, check: RuntimeCheck) {
  if (item.requirements.includes("node")) {
    if (check === undefined) return "正在检查本机 Node.js 和 npx…";
    if (!check) return "无法检查本机环境，请自行确认 Node.js 和 npx 是否可用";
    return `${check.node ? "已找到" : "未找到"} Node.js · ${check.npx ? "已找到" : "未找到"} npx`;
  }
  return item.requirements.includes("uv") ? "需要 uv / uvx" : "无需本地运行时";
}
