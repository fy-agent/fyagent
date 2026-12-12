# 交接顺序

在已有 Codex 写锁下复核存储模式、连接版本和两份凭据。切出只吸收最新材料，保持原生持有，切入在写前停止本机刷新。交接记录只包含不透明标识、版本与文件指纹。离开临界区前根据文件回读和条件更新结果提交归属与连接，无法证实时禁止刷新。启动只重对账，不重放写文件或网络请求。已撤销、凭据变化或第三方修改均须保留现场。

范围为 managed_auth 中 login、service、repository、消费者投影与专属交接模块，数据库操作归 database/dao/managed_auth。保持 IPC、其他消费端和业务库格式兼容。

## Restored state and removal

A business backup holds no proof that a rotating grant remains current. The native credential store owns a separate, non-importable namespace. It binds the installation, subject, handle, owner, generation, state and monotonically increasing epoch. The renderer cannot construct an authority key. Missing authority requires fresh authorization. An interrupted exchange remains fenced after process death. A Codex handoff may resume only its original operation after checking both live files and the prior credential lineage.

Removal binds every affected grant and connection shown during review. Persist every tombstone before deleting local credentials. If the system vault cannot persist a tombstone, retain the row for retry after unlock, including previously unavailable or incomplete accounts. A stale SQLite row alone cannot prove that a secret never existed. Report local cleanup separately from native logout and upstream revocation.
