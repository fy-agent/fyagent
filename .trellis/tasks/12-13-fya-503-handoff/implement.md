# 实施与验收

1. 抽出原生运行态查询以外的真实投影路径，用 SQLite 触发器分别制造报错、零行和中断。先跑原行为并记录失败。
2. 收紧写前准入，落实单写、冻结、受控恢复以及读回。覆盖旧文件未变、新文件已写和外部漂移。
3. 运行 cargo test --manifest-path src-tauri/Cargo.toml --lib codex_handoff，然后扩大到 managed_auth 与仓库检查。独立只读复核后按父任务验证两端候选。出现不确定写入或双重刷新，停止放行。
