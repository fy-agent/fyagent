# 投递适配器一致性测试

套件沿用 [delivery_contract](../../src-tauri/src/services/delivery_contract/mod.rs) 的 `DeliveryAdapter`、`DeliveryService` 和 [SQLite 回执账本](../../src-tauri/src/database/dao/delivery.rs)。`inspect → prepare → deliver → query_receipt` 与生产调用共用同一条路径。测试只在临时目录建账，使用合成目标、授权摘要和成果。进程内重建服务及适配器模拟重启，保留原账本和模拟目标的外部状态。

## 运行

在仓库根目录执行第一条命令验证套件，第二条连同已有契约回归一起运行。单线程能避免并行用例争用投递线程上限。

```sh
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib -- delivery_contract::conformance:: --test-threads=1
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib -- delivery_contract:: --test-threads=1
```

## 接入已有适配器

[夹具](../../src-tauri/src/services/delivery_contract/conformance.rs) 中的 `Simulated` 是可运行的参考实现。给新适配器增加测试时，在 `delivery_contract/conformance/` 添加一个子模块，并在 `conformance.rs` 中声明。让该模块的 `mount` 函数接收 `Control`，返回待测的 `DeliveryAdapter`。仅替换目标的传输和观察接口，保留适配器自身的目标复核、请求与回执解析。按实际能力运行[对应场景](../../src-tauri/src/services/delivery_contract/conformance/scenarios.rs)。例如，支持原生任务回执的实现可以这样调用已有场景。

```rust
use super::*;

#[test]
fn native_tasks() {
    scenarios::receipt_order(mount);
    scenarios::interrupted(mount);
    scenarios::binding(mount);
}
```

同一 `Control` 可能多次挂载，每次都构造新的适配器。模拟目标要独立记录收到的动作，不可根据预期结果回填计数。

- 检查和准备阶段只读 `current`、`capabilities` 和 `online`。保留原始能力字段 `can_send`、`has_receipt`、`can_cancel`、`supports_dedup` 与 `target_version`。
- 到达真实写入边界时记录 `attempts`，消费一次 `switch_at_commit` 切换目标。适配器应在此处核实目标、授权和截止时间。目标仅将实际写入记入 `writes`。用 `response` 控制写后证明，允许写入后丢失回执。
- 只读查询在 `queries` 记录原动作，按 `reply` 返回带原始绑定的证据。保持外来回执的原绑定，禁止用当前请求改写。服务停用时不返回新证明。最终状态由投递服务根据证据与独立授权判定。

## 覆盖和边界

| 场景 | 验证结果 |
| --- | --- |
| `configuration` | 同版写后回读仅能证明已保存，目标明确加载对应版本才能证明已采用。逆序、重复或旧版回执不能倒退或越级。 |
| `receipt_order` | 目标接收只能证明已送达。终态须能独立核验成果，适配器自行声明用户确认无效。覆盖终态先到、迟到、重启和明确拒绝。拒绝单列失败。 |
| `interrupted` | 回执丢失、停服或超时后保留结果未知。无论目标是否去重，重启后重提相同动作只查询，不重投。换适配器版本不得借用旧键。 |
| `binding` | 目标、项目、版本、草稿、授权或能力变化须阻止写入。A 的回执不能给 B 使用，同一键不能改投 B。 |
| `paste_only` | 仅粘贴目标声明 `can_send=false`。派发返回 `Unsupported`，不写入，不建投递记录。宿主的实际填稿须单独验证，公共契约没有填稿成功回执。 |
| `unreceipted` | 可发送但 `has_receipt=false` 的目标不能宣称已送达。只有独立的本地用户确认能将该任务记为已完成。 |

上述命令验证合成目标与公共契约。生产适配器需要分别接入并跑全量既有目标回归，保留实际目标和版本的验证结果后方可注册。套件不会修改生产注册表。最低支持版本和动作版本的检查只负责拒绝不兼容请求，按适配器版本切换或一键回退仍需宿主实现并单独验收。
