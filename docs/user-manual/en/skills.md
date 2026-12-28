# Skills

## Install or import

Search in 「发现」, review the Skill, choose a target and confirm. Check 「已安装」 afterward. 「更多 → 从 ZIP 安装」 selects a file before target confirmation.

For 「更多 → 导入本地 Skill」, select unmanaged rows, adjust software switches, then use 「预览导入」 and 「确认导入」 after reviewing the rows and targets. The original source remains in place; linked sources can be read and copied to ordinary directories.

## Assign and recover

To assign one Skill, use the switch for the target app. Under 「批量分配」, filter and select Skills, choose one target and whether to enable or disable them, then preview and confirm. If the source or assignment settings change, preview again. If the operation fails, some changes may already have taken effect. Refresh the assignment list before selecting unfinished items for a new preview.

An import marked 「已入库」 belongs in 「已安装」 for assignment repair, not another import. If insertion is unconfirmed, use 「刷新并查看已安装」 first. Retry only unfinished sources confirmed to remain unmanaged, through a fresh preview.

The details show linked sources and read-only targets. FyAgent does not modify or delete linked directories, including directories accessed through a linked parent. Switches for read-only targets are disabled; other targets remain available. If link protection blocks an update or uninstall, keep the original and use a regular directory. After assigning a Skill, reload it in the target app and check that it is available.

## Updates, backups and storage

「检查更新」 offers individual updates or 「更新全部」. Bulk updates can partially succeed; inspect counts and handle failed items. Read uninstall confirmation; a backup is not guaranteed for every removal. 「更多 → 备份恢复」 restores only an existing listed backup: select a target, then 「恢复」.

Use 「更多 → Skill 设置」 to choose Automatic, Symbolic link, or Copy. Confirm before moving storage. Link protection stops the move before any changes; other file errors may leave some items already moved. Check the results before continuing. The default library is `~/.fyagent/skills/`, the shared library is `~/.agents/skills/`, and uninstall backups are in `~/.fyagent/skill-backups/`.

[Back to manual](README.md)
