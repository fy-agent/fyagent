import { replaceEqualDeep } from "@tanstack/react-query";
import type { McpServer } from "../../shared/features/mcp";
import type { McpPort } from "../../shared/features/ports";
import { MCP_TARGET_IDS } from "../../shared/features/directory";

const label = (v: string) => v.trim().normalize("NFKC").toLowerCase();

export function sameSavedServer(
  server: McpServer,
  actual?: McpServer,
): boolean {
  return (
    !!actual &&
    actual.id === server.id &&
    actual.name === server.name &&
    replaceEqualDeep(server.server, actual.server) === server.server &&
    MCP_TARGET_IDS.every(
      (id) => Boolean(server.apps[id]) === Boolean(actual.apps[id]),
    ) &&
    (["description", "docs", "homepage"] as const).every(
      (key) => (actual[key] ?? "") === (server[key] ?? ""),
    ) &&
    JSON.stringify(actual.tags ?? []) === JSON.stringify(server.tags ?? [])
  );
}
export async function saveNewServers(
  port: McpPort,
  servers: readonly McpServer[],
  confirmedIds: string[],
) {
  const existing = Object.values(await port.getAll());
  const ids = new Set(existing.map((item) => label(item.id)));
  const names = new Set(existing.map((item) => label(item.name)));
  for (const server of servers) {
    const id = label(server.id),
      name = label(server.name);
    if (!id || !name || ids.has(id) || names.has(name))
      throw new Error("已有同名服务，请核对后再添加");
    ids.add(id);
    names.add(name);
  }
  for (const server of servers) {
    await port.create(server);
    const observed = (await port.getAll())[server.id];
    if (!sameSavedServer(server, observed))
      throw new Error("无法核对保存结果，请先检查管理列表");
    confirmedIds.push(server.id);
  }
}
