# Codex Windows 接入探针

供 FY-11 的 C1 隔离试验使用。每次启动只检查一次，退出码 0 让 Codex 继续原任务。它不会安装、写配置、注册、提权、联网、写入经验、发送通知或带入上下文。不要把它添加到日常环境。

## 独立构建与检查

在本目录执行，仅使用已经缓存的依赖。Windows 需要已就绪的 MSVC 工具链和 Windows SDK。

```sh
cargo fmt --check
cargo build --offline --locked
cargo test --offline --locked
cargo clippy --offline --locked --all-targets -- -D warnings
```

在已隔离的 Windows 普通用户桌面补跑下列一项。它会用真实的进程与桌面身份，分别检查系统提示条件、空设备拒绝，以及两条合成事件。没有 Explorer、身份不符、进程或桌面已提权时应停下，保留原始结果。

```powershell
cargo test --offline --locked --test protocol windows_desktop_preflight_and_synthetic_pipe -- --ignored --exact
```

仅在操作系统支持且桌面已隔离时，才把 `target\debug\fyagent-codex-probe.exe --observe` 作为待审阅的本机命令候选。真实验收需另核签名、版本、部署位置和重启后的事件来源。此目录不提供自动注册方式。

## 一次运行能说明什么

- `--preflight` 不读标准输入。进程和 Shell 的用户、非零会话、提权状态必须匹配，二者都不能已提权。前后两次快照还要核对 Shell 的窗口和进程。只有通过这些检查才保留系统是否适合提示、本进程是否观察到显式 AppID 的结果。前者为 `null` 表示无法查询，后者为 `false` 也可能只是没有显式设置。两者都无法证明系统允许该应用通知、通知已显示或冷启动回调成功。
- `--observe` 仅在普通 Windows 桌面匹配后读一次管道。只用隔离环境中的无敏感材料。它不会根据输入提供的路径访问项目、会话或其他文件。桌面身份变化时丢弃检查结果。
- `--submit` 在 macOS 或通过普通桌面身份检查的 Windows 上读取一次提交事件，与应用共用解析和输出逻辑。程序不会打开输入中的路径。标准输入无法证明本人身份、账号和授权，因此独立运行时只会输出 `{}`。
- `--replay` 只用于人为构造的输入，跨平台可跑。即使输入和实际事件格式相同，也标为 `synthetic_replay`。

接收一份不超过 64 KiB 的 UTF-8 JSON，检测超限时最多再取一个字节。读取和本机查询共用 750 毫秒的等待上限。标准输出固定为 `{}`，仅在标准错误流给出固定诊断标签。不要合并两路输出。调用方还应设置独立超时，以覆盖进程启动和输出阻塞。缺少诊断、超时或未知字段一律保留未核实状态。

`unverified_submit` 和 `unverified_stop` 只表示事件结构匹配。即使桌面身份一致，也无法从管道证明宿主是 Codex 桌面版、属于哪个 Codex 账号、这句话是否本人输入或目标项目是否可信。带子任务标记、已续写、重复键和非法类型分别有反例。所有路径都不产生业务动作。
