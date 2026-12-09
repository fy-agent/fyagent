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
| 「包导入」     | Migration package validated                                                         |
| 「目标写入」   | Target local storage write completed; review the result if failed or pending check  |
| 「目标读回」   | Local target session history checked                                                |
| 「实机闭环」   | Tracks opening the target app, checking after restart, and continuing conversations |

Use 「重试同一恢复」 only when every selected session in the same request to the same target has not been written to the target location and the interface allows retry; sessions already imported or awaiting verification are not imported again. If results are missing, incomplete, or still pending verification, use 「重新核对导入结果」 and inspect the target session list first to avoid duplicate imports. Refresh failed reads and retain the package and target files while resolving the issue.

[Back to manual](README.md)
