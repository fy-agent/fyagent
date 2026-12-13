# 交接顺序

在已有 Codex 写锁下复核存储模式、连接版本和两份凭据。切出只吸收最新材料，保持原生持有，切入在写前停止本机刷新。交接记录只包含不透明标识、版本与文件指纹。离开临界区前根据文件回读和条件更新结果提交归属与连接，无法证实时禁止刷新。启动只重对账，不重放写文件或网络请求。已撤销、凭据变化或第三方修改均须保留现场。

范围为 managed_auth 中 login、service、repository、消费者投影与专属交接模块，数据库操作归 database/dao/managed_auth。保持 IPC、其他消费端和业务库格式兼容。

## Restored state and removal

A business backup holds no proof that a rotating grant remains current. The native credential store owns a separate, non-importable namespace. It binds the installation, subject, handle, owner, generation, state and monotonically increasing epoch. The renderer cannot construct an authority key. Missing authority requires fresh authorization. An interrupted exchange remains fenced after process death. A Codex handoff may resume only its original operation after checking both live files and the prior credential lineage.

Removal binds every affected grant and connection shown during review. Persist every tombstone before deleting local credentials. If the system vault cannot persist a tombstone, retain the row for retry after unlock, including previously unavailable or incomplete accounts. A stale SQLite row alone cannot prove that a secret never existed. Report local cleanup separately from native logout and upstream revocation.

## 授权归属与中断恢复

默认记录须与请求的服务、用途和使用软件逐一对应。刷新响应携带身份信息时，工作区和成员须与已核对的账号一致。不同或无法核实的身份暂停使用，不能将新令牌记到旧账号。旧文件迁移再次遇到已有记录只允许核对原始授权，密钥丢失时不得用旧文件重建。

本机授权记录先保存下一版本，再写凭据和业务库。重新启动依据实际提交的代次和密钥回读收尾，不能再次发送可能已用过的刷新请求。原生软件交回凭据时，令牌未变只更新相关信息。新令牌只允许同一份授权在未提交时重试。删除时先结束未完成的替换，再核对每个凭据的实际归属。

## OpenCode 的连接记录

原生凭据仓保管目标位置和实际写入内容的校验值。业务库只记随机回执。预览的有效期和凭据归属分别核验，前者失效可以重看，后者不成立则不能解绑或覆盖。文件与 SQLite 共用同一项操作的准备、发布和回读。重启只观察现场并补本地记录，不重发外部写入。断开后重新连接须重新登录，旧刷新凭据不能交回应用使用。

SQLite 首次打开已经关闭的 WAL 数据库可能创建空日志和共享内存文件。保留 SQLite 的锁及已提交日志可见性。只读要求包括不写凭据行、不改主库内容、不产生外部密钥副本、数据库占用时不写旧文件。
