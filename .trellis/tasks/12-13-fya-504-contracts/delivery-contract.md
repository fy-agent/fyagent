# 项目与投递接口第一版

工作台及其他客户端适配器共用 Rust 的 `delivery_contract`。入口位于
`src-tauri/src/services/delivery_contract/mod.rs`，对象定义见同目录 `graph.rs`。目标客户端、路径、请求正文、凭据和执行权限均由本机服务解析，界面只持有项目和操作引用。

## 项目与资料

Project 绑定多个目录引用和项目修订号。Session 按实例和会话引用归属，旧会话的 projectId 为空，等待确认。解除目录绑定只去掉引用。Artifact 记录项目、来源操作、位置引用、内容摘要与核验状态。ContextManifest 只引用同一项目中已核实的偏好、记忆、成果和项目规则。每次交接都复核来源与接收方对指定版本的访问权。原始片段须先审阅。执行权限和凭据独立撤回，不能通过清单继承。

## 四个阶段

1. `inspect` 从受信任的本机状态读取目标实例、适配器版本、目标修订、项目、草稿及授权。目标版本类型为 none、window_focus、session_revision 或 document_revision。无版本时 revision 为空。
2. `prepare` 只准备草稿。后端持有不可由界面构造的 Prepared，并绑定 projectId、targetLock、draftId、draftRevision、grantDigest、idempotencyKey 和 kind。授权摘要是本机计算的 32 字节值。
3. `deliver` 先核对同一目标和授权，记录请求并回读，再交给适配器。适配器须在具体操作前再次核对目标与权限。不能发送时保留草稿。网络或进程中断后保留原请求。
4. `queryReceipt` 对应 Rust 的 `query_receipt`。只能查原请求，不能触发发送、粘贴或切换焦点。复用同一幂等键的不同绑定直接报冲突。

适配器逐项声明 `can_send`、`has_receipt`、`can_cancel`、`supports_dedup`、`target_version`。即使声明支持去重，断线也不自动重发。恢复记录单独存放于应用目录的 delivery-v1.sqlite3，普通业务库回退不重放动作。记录仅包含幂等键、绑定摘要和结果。

历史查询仅检查项目读取权限和原请求绑定，即使目标已关闭或焦点变化也能读取终态。投递和外部查询各有 8 秒上限。超时后保留原请求，迟到的工作线程不能回写结果。适配器进入写入阶段前还要检查截止时间。配置与任务都必须具备发送权限，缺少回执能力时可由用户在核对原任务后单独确认。

本机独立权限服务检查成果的位置引用、项目、来源、内容摘要和验证状态。适配器回报用户已确认无法触发完成。用户确认按原动作一次性消费。投递记录库和独立安装标志以随机值配对，任一文件丢失或两者不一致即停止投递。安装标志不包含业务内容。

|场景|预期结果|
|---|---|
|配置写入并读回同一修订|saved|
|配置写过但未验证|outcome_unknown|
|客户端确认加载了同一修订|adopted|
|目标明确接收且支持回执|delivered|
|收到可验证的终态成果或用户明确确认|completed|
|目标明确拒绝|failed|
|断电、回执丢失、错误目标回执|outcome_unknown，只查原操作|
|目标焦点、草稿或适配器能力改变|conflict，未发送|
|授权撤回或项目归属不符|revoked，未发送|
|重复请求或迟到回执|查原回执，已有证据不倒退|

运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib delivery_contract`。测试使用真实 SQLite 临时库和合成适配器。真实客户端的加载、送达及完成证据须分别验证。
