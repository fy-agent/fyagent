# 约定

Rust 在 agent_catalog 维护版本化静态行。渲染端使用生成的只读投影，保留原有 IPC 校验，运行状态独立查询。按稳定标识关联 Project、Session、Context、Action、Artifact。Persona、Capture、MemoryItem、Capability、CredentialRef 各自管理权限和生命周期。上下文只含受限版本引用。

投递服务四阶段为 inspect、prepare、deliver、queryReceipt。投递前重验目标、草稿和授权。数据库先记录请求，再调用适配器，断连只读原回执。配置保存、目标采用、任务送达和完成分别依赖写后回读、加载版本、目标确认和成果或人工确认。超时和时间流逝不能补齐证明。
