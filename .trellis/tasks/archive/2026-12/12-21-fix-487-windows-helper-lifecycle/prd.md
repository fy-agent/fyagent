# 修复 Windows 提权 Helper 准入后失败永久 park 死锁、子进程忽略 cancel 与管理员判定失效（#487）

## Goal & User Value
消除 Windows 平台下 `run_unpinned_tool_helper` 准入后异常触发永久 `thread::park()` 导致的全局 `CLI_LIFECYCLE_WRITER` 死锁与前端 IPC 假死，补齐 `fyagent-user-helper` 子进程对取消信号的即时响应，并修复 Win32 `CheckTokenMembership` 主令牌误用导致的管理员身份恒假等生命周期缺陷。

## Requirements & Architecture Guardrails
- **R1（消除无句柄工具链路永久 park 死锁）**：无包固定句柄的 `run_unpinned_tool_helper` 在准入后发生管道断开、崩溃或超时时，在确保子进程终止或回收后清理门控状态并向调用方返回确定性错误，不再永久挂起工作线程；对齐 Grok helper 超时上限并将重叠 I/O 等待毫秒上限钳制至 `u32::MAX - 1`。
- **R2（子进程监听取消事件）**：`fyagent-user-helper` 执行 Claude/Grok CLI 子进程时透传取消句柄，使用 `WaitForMultipleObjects` 监听取消与进程句柄，收到取消后立即回收子进程树并按期退出。
- **R3（修复 Win32 管理员令牌判定）**：`windows_runtime/native.rs` 以 `TOKEN_QUERY | TOKEN_DUPLICATE` 打开当前进程令牌并经 `DuplicateToken(..., SecurityIdentification, ...)` 构造模拟令牌后再调用 `CheckTokenMembership`。
- **R4（Grok 镜像重试边界、预检顺序与脚本下载加固）**：仅在 `grok_tool_execution_failed` 时继续尝试下一镜像源，保留 `helper_launch_pending` 等不确定语义；补齐 Grok 损坏安装标志、只读观测超时映射、Claude Native 无 Node 预检顺序及 macOS 官方安装脚本 443 端口逐跳重定向与流式大小上限校验。

## Acceptance Criteria
- [ ] `run_unpinned_tool_helper` 准入后超时/崩溃不再永久 `thread::park()`，`CLI_LIFECYCLE_WRITER` 可正常释放且后续 CLI 操作可继续执行。
- [ ] `fyagent-user-helper` 只读探测或安装在收到取消信号后可及时终止子进程并退出，不误升级为永久隔离。
- [ ] `CheckTokenMembership` 使用模拟令牌正确返回当前进程本地管理员身份事实。
- [ ] Grok 镜像循环不吞没非源执行类错误，Claude Native 预检与 Grok 脚本流式限流回归测试全部通过。
