# Sessions

## Browse and export

Choose a software and session, then read the original or Q&A preview. An unsupported source extractor may still allow original-text viewing; restoring an existing package depends on the target version's verified writer capability. 「导出迁移包」 previews selected sessions before choosing an output file.

## Import and restore

1. Use 「导入会话包」 to select and read a migration package.
2. Select snapshots, target software and an absolute local workspace directory; review conflict choices. An unverified/unsupported target writer cannot restore.
3. Review the preview and use 「确认恢复至目标软件」. Wait for this operation; closing a dialog does not cancel an already started write.
4. Inspect the import record and target history check, then open the session in the target app and continue the conversation.

## Status overview

| Displayed item | Meaning                                                                             |
| -------------- | ----------------------------------------------------------------------------------- |
| 「包导入」     | Package validated and import record created                                         |
| 「目标写入」   | Target local storage write completed; review the record if failed or unconfirmed    |
| 「目标读回」   | Local target session history checked                                                |
| 「实机闭环」   | Tracks opening the target app, checking after restart, and continuing conversations |

Use 「重试同一恢复」 only when every selected session is confirmed unchanged for the same restore and the interface allows retry. If results are missing, incomplete, still pending or unknown, use 「查看导入记录」 and inspect the target session list first to avoid duplicate imports. Refresh failed reads and retain the package and target files while resolving the issue.

[Back to manual](README.md)
