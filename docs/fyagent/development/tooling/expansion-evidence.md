# 按需网关与商店扩容的离线验收

在仓库根目录用项目规定的 Node.js 运行 `scripts/audit/evaluate-expansion.mjs`。它只从标准输入读取一个 JSON 对象，输出汇总到标准输出。不会读取本机业务库、运行任务、创建网关、修改库存或联网。**报告始终返回 `authorized: false`。** 正式申请还需独立核实数据来源与评审记录。

## 运行一个合成示例

以下命令使用虚构的任务和用户。即使数值正好达到网关阈值，退出码也应为 1。

```sh
node scripts/audit/evaluate-expansion.mjs <<'JSON'
{
  "version": 1,
  "kind": "synthetic",
  "gateway": {
    "basis": "measured",
    "taskIds": ["task-a"],
    "measurements": [
      {"taskId":"task-a","mode":"full","tokenizerId":"t1","timingId":"clock1","toolTokens":500,"elapsedMs":400},
      {"taskId":"task-a","mode":"stage1","tokenizerId":"t1","timingId":"clock1","toolTokens":100,"elapsedMs":100},
      {"taskId":"task-a","mode":"lazy","tokenizerId":"t1","timingId":"clock1","toolTokens":70,"elapsedMs":300}
    ],
    "costReview": {"resources":true,"failures":true,"maintenance":true}
  },
  "activity": {
    "timeZone":"UTC",
    "observedThroughMs":1737936000000,
    "completeHistory":true,
    "events":[
      {"type":"real_task_confirmed","requestId":"r1","userId":"u1","projectId":"p","capabilityId":"a","confirmedAtMs":1736121600000},
      {"type":"verified_completion","requestId":"r2","userId":"u1","projectId":"p","capabilityId":"a","confirmedAtMs":1736208000000},
      {"type":"active","userId":"u2","atMs":1737331200000}
    ]
  }
}
JSON
```

预期 `gateway.reductionRate` 为 0.3，`addedP95Ms` 为 200，状态为 `simulation_only`。试点仅 1 人，正式队列分别为 1 人和 0 人，两者都缺乏证据。最近完整周只有 1 位活跃用户，复用率为 0。`nextDay`（2025-01-25 至 2025-01-26）分母为 0、比例为 `null`；`sevenDay`（首确截至 2025-01-19，观测截至 2025-01-26）仅 1 位满 7 日用户且已复用（比例为 1）。示例无法说明产品表现。

Windows PowerShell 可将同一 JSON 保存为 UTF-8 的 `example.json`，从仓库根目录执行 `Get-Content -Raw -Encoding UTF8 example.json | node scripts/audit/evaluate-expansion.mjs`。输入不含命令、文件路径和业务正文。

## 输入与证据边界

- 每份输入只用一种来源。顶层 `kind` 取 `synthetic`（合成）、`sample_demo`（演示，整份排除）或 `real`。后者必须在采集前取得用户明确同意，完成去标识化，再由提供方声明 `consented: true`。脚本无法验真来源、同意记录或成本评审。禁止把演示改标为真实。
- 使用同一批次内稳定、不可反推身份的替代编号。编号仅含英文字母、数字、连字符和下划线，最长 128 字符。禁止提交原始账号、凭据、设备标识、路径、提示词、工具内容或结果正文。报告不回显编号和输入错误内容。
- `gateway` 与 `activity` 可单独提交。缺失的一侧保留未知。字段不符、身份冲突、样本不完整时，该侧停止计算，查看 `reason` 补齐证据。空分母返回 `null`。所有比例按 0 至 1 表达，工具说明增长时降幅可为负。
- `real_task_confirmed` 沿用 [工作台确认事件](../../../../src/shared/features/workbench-task.ts) 的 `requestId` 和 `confirmedAtMs`。只接受经[原生完成校验](../../../../src-tauri/src/services/workbench/delivery.rs)并持久化的用户确认。`verified_completion` 表示提供方已独立核实终态完成回执。仅收到模型输出不能视为完成。二者必须使用同一任务的同一去重键。
- 这是离线投影格式，额外需要替代用户、项目、能力编号和完整活跃记录。首次使用的会话统计和个人工作方法的本机计数都缺少跨用户、跨项目证据。此工具没有新增采集、上传、原生导出或产品放行入口。

## 网关评估（#514 AC-C5）

先固定任务清单、模型和能力版本、分词器及计时起止点，每次独立重复分配独立的 `taskId`。冻结的 `taskIds` 必须覆盖所有测量，每项恰有全量 `full`、按需 `stage1`、懒加载原型 `lazy` 各一条。`tokenizerId`、`timingId` 全组一致。必须按实际请求统计工具说明 Token，耗时为非负毫秒。缺行、整组遗漏、重复、用目录字节估算、任一 Stage 1 分母为零均不能替代有效证据。

降幅为 `1 − Σlazy / Σstage1`，比较未取整的总量，要求至少 30%。耗时按 JSON 原始十进制读入，必须能精确换算成安全整数纳秒。超过纳秒精度或数值范围的记录仅使网关评估证据不足，不做四舍五入。对每个任务先用整数纳秒算 `lazy.elapsedMs − stage1.elapsedMs`，将有符号差值升序排列，取从 1 开始第 `ceil(0.95 × n)` 个，要求不超过 200 ms。例如，从 56.1 ms 到 256.1 ms 的差值恰好符合要求，增加 200.001 ms 则超限。全量仅作对照。还需资源、故障、维护三项成本评审全部明确通过，缺失或未知均不能推荐立项。

## 用户复用口径（#504、#511 与 #514）

`completeHistory: true` 声明输入覆盖至 `observedThroughMs` 的连续活跃和完整历史完成事件，包含判断首次完成所需的更早记录。缺少前史时不得声明完整。时间戳为 Unix 毫秒，不能晚于观测截止。自然日采用明确的业务时区 `timeZone`，每周从周一零时开始。`pilot` 与 `store` 沿用[既有复用窗口](../../../../src-tauri/src/services/workbench/methods.rs)，首次之后至第 168 小时为止（含终点）；`nextDay` 与 `sevenDay` 按本地自然日界限计算。

1. 同一 `requestId` 仅保留最早一次有效完成。用户、项目或能力不一致则拒绝该段记录。按完成时间排序，匿名任务编号仅用于去重。没有使用能力时 `capabilityId` 应为 `null`，涉及多项能力时须事先固定试点考察的主能力，不能拆成多份成功。
2. `weekly` 统计最近完整自然周。分母为去重活跃用户，有效完成也算活跃。`active`、`browse`、`configuration`、`probe` 使用 `userId` 和 `atMs`，仅计活跃。演示 `sample_demo_viewed` 完全排除。分子为本周在同一用户此前已有有效完成记录的同一项目中、跨自然日再次完成的去重人数。不同项目、当日重复和重复回执均不补数。
3. `nextDay`（#511 AC-6C）取 `observedThroughMs` 所在本地日期之前的最后两个完整自然日（`previousDay` 与 `followUpDay`）。分母为在 `previousDay` 完成有效工作的去重用户数；分子为其中在 `followUpDay` 于同一项目再次完成有效工作的去重用户数。分母为 0 时 `rate` 为 `null`。
4. `sevenDay`（#511 AC-6C）以每位用户首次有效完成所在本地自然日的次日起连续 7 个本地自然日为复用窗口，不限项目，当日重复不计。仅首确日不晚于最后完整自然日减 7 天（`firstDayThrough`，对应完整观测截至 `observedThroughDay`）且观察期满 7 个完整自然日的用户进入分母，其中窗口内再次完成有效工作的去重用户数计入分子。分母为 0 时 `rate` 为 `null`。
5. `pilot` 取首次有能力参与的成功任务后已观察满七日的用户。同一能力在窗口内再次成功即可，可以跨项目，也可同日稍后完成。同一毫秒首次成功涉及不同能力时，逐个核对候选。若选哪个能力都会得到相同结论，照常计数。若只有部分候选发生复用，保留已满七日的人数，将复用人数、比例和达标结论标为未知（`ambiguous_first_capability`），不影响周活跃、跨日续作、七日复用、正式队列或网关。至少 30 人，复用率至少 25%，仅供能力发现试点评估。
6. `store` 按用户首个有效任务所在周分组，取周结束后再满七日的最近两个连续自然周，保留空周。每批各需至少 100 人，且各自至少 30% 的人于首个任务后七日内跨日复用已有项目。不可合并两批、挑选更早的好周或用试点替代。未达条件时保持库存，继续安全修复与体验维护。

## 解释输出和复测

`insufficient` 表示证据不足，`below_threshold` 表示未达要求，`simulation_only` 仅说明合成边界计算符合预期。`pilot_only` 只属于试点。`review_required` 表示声明为真实的资料在数值和必要评审字段上满足提交人工复核的条件。任何状态都不能触发产品改动。

退出码 2 表示输入格式或同意声明无效。退出码 1 表示没有提供可复核的完整申请或存在未满足项。仅当所有已提交的正式申请均达到送审条件时返回 0。单独查看 `gateway` 和 `store` 可分别获得结论，`weekly`、`nextDay`、`sevenDay` 与试点均不参与退出码。不要将退出码接入发布或扩容自动化。

```sh
node --throw-deprecation ./node_modules/vitest/vitest.mjs run --config config/vitest.config.ts --maxWorkers=1 --no-file-parallelism tests/expansionEvidence.test.ts
```
