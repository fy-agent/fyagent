export interface FirstUseSampleDemo {
  readonly id: string;
  readonly kind: "sample_demo";
  readonly badge: "示例演示";
  readonly title: string;
  readonly samplePrompt: string;
  readonly sampleOutput: string;
}

/**
 * Non-sensitive local sample demos (#510 AC-5A/5E).
 * Never calls a model, never overwrites user draft text, and is strictly excluded from KPI rates.
 */
export const FIRST_USE_SAMPLE_DEMOS: readonly FirstUseSampleDemo[] = [
  {
    id: "meeting-notes",
    kind: "sample_demo",
    badge: "示例演示",
    title: "整理会议纪要为行动项",
    samplePrompt:
      "把今天的产品同步记录整理成 3 条待办，写明负责人和截止时间（脱敏示例）。",
    sampleOutput:
      "【示例输出】\n1. 确认首开文案与状态说明 — 负责人：产品组 — 本周三前\n2. 核对官方下载引导链接清单 — 负责人：客户端组 — 本周四前\n3. 回归离线草稿恢复路径 — 负责人：测试组 — 本周五前",
  },
  {
    id: "polish-notice",
    kind: "sample_demo",
    badge: "示例演示",
    title: "把口语草稿改成简明通知",
    samplePrompt:
      "下周二晚上系统要维护半小时，帮我写成一版礼貌清楚的公告（脱敏示例）。",
    sampleOutput:
      "【示例输出】\n各位同事：系统计划于下周二 22:00–22:30 进行例行维护，期间暂不支持提交变更，请提前保存当前工作。感谢配合。",
  },
  {
    id: "debug-summary",
    kind: "sample_demo",
    badge: "示例演示",
    title: "归纳日志报错的排查顺序",
    samplePrompt:
      "本地端口被占用导致启动失败，给我 3 步最快的定位与处理建议（脱敏示例）。",
    sampleOutput:
      "【示例输出】\n1. 先确认目标端口是否已有旧进程残留；\n2. 如属旧实例未退出，优先正常停止该进程；\n3. 若需并行运行，改为指定空闲端口后重新启动。",
  },
] as const;
