# 数字人格的本地文本写入

`commands/workbench.rs` 只接收来源标识、确认过的正文、目标枚举、范围、版本和不透明操作凭据。项目目录由原生选择器确认。应用自身、凭证、Skills 和 MCP 的管理仍由原有模块负责。

## 版本与确认

`persona_read` 读取当前个人或项目的版本、文档及最近可撤回记录。`persona_save` 校验来源、版本和已删除标识，按创建顺序保存到工作台的加密存储并回读。保存不会修改目标文件。提示词只有在用户挑选并确认后才成为独立文档。既有记忆的授权和清理继续由工作台负责。

`persona_preview` 根据当前软件、实例和根目录解析实际路径，按物理文件合并有效条目。预览只显示受管区的前后内容。缺少应用时显示未完成，只提供安装环境的文字说明。复查后仍须明确确认。无可写项时不发写入凭据。

`persona_apply` 消费一次性凭据，重新检查活动范围、版本、实例、目录和受管正文。使用项目规则的原子发布能力，另设 `fuyu:persona` 区段。每个文件分别记录来源版本、发布前状态和回读结果。保留未管理字节、原有规则与换行。遇到外部改动返回冲突。回读通过只代表文件已更新。

`persona_undo` 只针对匹配的发布记录和文件。保留手写内容，不把已删除的文档加回芙柚。整份提示词恢复和导入必须识别已发布的区段。配置内容和路径不得进入日志。

## 入口与边界

- [Codex](https://developers.openai.com/codex/guides/agents-md/) 按配置目录及项目规则优先级查看覆盖文件。受信任项目才能参与项目配置合并。
- [OpenCode](https://opencode.ai/docs/instructions/) 解析配置目录和项目根规则。禁用项目配置时不可假装已写入。
- [Oh My Pi](https://github.com/can1357/oh-my-pi/blob/main/docs/context-files.md) 使用当前配置档案的 agent 目录及项目来源优先级。保留已有项目规则的来源，空项目优先使用 .omp/AGENTS.md。

对应检查见 `services/workbench/persona/tests.rs`、三个解析器的单测、`tests/renderer/platform/persona.test.ts` 和 `PersonaDialog.test.tsx`。
