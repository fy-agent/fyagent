export interface ProviderOpenGuide {
  channel: string;
  instructions: string;
  nextStepHint: string;
}

const PROVIDER_STARTUP_GUIDES: Record<string, ProviderOpenGuide> = {
  codex: {
    channel: "Codex CLI / Codex Desktop 会话通道",
    instructions:
      "Codex 采用隔离 CODEX_HOME 机制。恢复后会话记录已写入本地存储，可在目标终端通过官方 resume 命令唤起，或在桌面端历史抽屉中查看。",
    nextStepHint:
      "打开 Codex 桌面端历史抽屉，或在目标目录终端运行 resume 命令继续对话。",
  },
  opencode: {
    channel: "OpenCode SQLite 本地存储",
    instructions:
      "OpenCode 会话数据位于其本地 SQLite 数据库中。恢复成功后，直接启动 OpenCode 即可在其会话侧栏中定位并继续对话。",
    nextStepHint: "打开 OpenCode，在左侧会话列表中找到该会话即可继续对话。",
  },
  hermes: {
    channel: "Hermes CLI SQLite 会话账本",
    instructions:
      "Hermes 会话保存在本地 SQLite 数据库中。恢复完成后可在终端运行 hermes 并接续已有会话 ID。",
    nextStepHint: "在终端启动 Hermes 并续接该会话 ID 即可继续对话。",
  },
  gemini: {
    channel: "Gemini CLI 本地存储",
    instructions:
      "Gemini CLI 采用本地 JSON 会话记录。恢复至目标设备配置目录后即可在官方 CLI 中续聊。",
    nextStepHint: "打开 Gemini CLI 即可在本地会话记录中继续对话。",
  },
  claude: {
    channel: "Claude Code 本地配置与转录目录",
    instructions:
      "Claude Code 采用本地转录存储。恢复后在对应工作区拉起 claude 命令即可接续上下文。",
    nextStepHint: "在目标工作区终端运行 claude 命令即可继续对话。",
  },
  grokbuild: {
    channel: "Grok Build 本地配置",
    instructions:
      "恢复数据已写入 Grok Build 本地存储。可在对应工程中启动 Grok Build查看。",
    nextStepHint: "在目标工程目录启动 Grok Build即可继续对话。",
  },
  openclaw: {
    channel: "OpenClaw 任务通道",
    instructions:
      "OpenClaw 会话以结构化任务形式落盘。写入目标工作区后通过 openclaw resume 接续。",
    nextStepHint: "在目标工作区终端运行 openclaw resume 即可继续对话。",
  },
};

export function getProviderOpenGuide(providerId: string): ProviderOpenGuide {
  return (
    PROVIDER_STARTUP_GUIDES[providerId] ?? {
      channel: "对应软件原生通道",
      instructions: "请通过目标客户端官方入口查看会话列表并进行下一轮续聊。",
      nextStepHint: "打开目标软件并在会话列表中找到该记录即可继续对话。",
    }
  );
}
