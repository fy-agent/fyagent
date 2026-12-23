# 修复 30 天归档后会话永久双算、回填破坏 cost_complete 不变量与 3 处代理流式用量丢失（#491）

## Goal & User Value
保证跨会话导入与本地代理流式转发场景下的 Token 用量及成本统计持久准确：防止 30 天明细归档清理后历史会话被再次计入，守住 `cost_complete` 完整成本不变量，并消除 Gemini、OpenAI、Anthropic/DeepSeek 与透传 SSE 断尾场景下的流式 Token 丢失。

## Requirements & Architecture Guardrails
- **R1（归档后跨会话持久去重与内存边界）**：Gemini、GrokBuild 与 OpenCode 会话用量导入在单文件事务内统一接入既有 `session_usage_dedup` 持久去重表（不修改 Schema 版本），补充 Gemini 单文件体积保护与 `CODEX_REPLAY_CACHES` 容量上限。
- **R2（回填守住 `cost_complete` 不变量）**：历史成本回填真实读取 `cache_read_reported` 列并复用统一 `is_cost_complete` 判定逻辑，缺模型定价或缓存上报不完整时严禁误标 `cost_complete = 1`。
- **R3（代理流式与 SSE 断尾完整提取）**：修复 Gemini 无 `candidates` 尾块丢弃与缓存字段覆盖、OpenAI 尾部空 `usage: {}` 提前中断、透传 SSE 流结束未调 `take_tail()` 及无界缓冲、Anthropic `message_delta` 零值覆盖 `message_start` 与 DeepSeek `prompt_cache_hit_tokens` 提取。
- **R4（趋势分桶累加、通配符转义与异步 IPC）**：修复 24h 趋势 `bucket_idx == 24` 覆盖第 23 桶、`LIKE` 前缀查询 `%`/`_` 转义、Claude 增量刷新保留已知模型名及 `commands/usage.rs` 8 个同步阻塞命令转为 `async fn + spawn_blocking`。

## Acceptance Criteria
- [ ] 30 天归档删除原始请求明细后再次扫描历史会话文件，聚合表与去重表保持幂等零双算。
- [ ] 回填历史记录时完整保留 `cache_read_reported` 事实且不违规置位 `cost_complete = 1`。
- [ ] Gemini、OpenAI、Anthropic、DeepSeek 与无尾换行透传 SSE 均能准确采集完整 Token 用量且内存有界。
- [ ] 24h 边界桶累加、模型前缀通配符安全转义与异步用量 IPC 单测全部通过。
