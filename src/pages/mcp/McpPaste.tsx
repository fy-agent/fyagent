import { useEffect, useRef, useState } from "react";

import { errorMessage } from "../../shared/features/helpers";
import { Button } from "../../shared/ui/Button";
import { Checkbox, InlineNotice } from "../../shared/ui/primitives";
import { mcpImpact } from "./mcpImpact";
import {
  parseMcpJsonSnippets,
  type ParsedMcpJsonSnippet,
} from "./parseMcpJsonSnippet";

export type McpImportItem = ParsedMcpJsonSnippet & { selected: boolean };

export function McpPaste({
  busy,
  entries,
  onChange,
  onPending,
}: {
  busy: boolean;
  entries: readonly McpImportItem[];
  onChange: (entries: McpImportItem[]) => void;
  onPending: (pending: boolean) => void;
}) {
  const raw = useRef("");
  useEffect(
    () => () => {
      raw.current = "";
    },
    [],
  );
  const [ready, setReady] = useState(false);
  const [error, setError] = useState("");
  function stage(text: string) {
    raw.current = text;
    const filled = !!text.trim();
    setReady(filled);
    onPending(filled);
    setError("");
  }
  function parse() {
    const input = raw.current;
    stage("");
    try {
      const parsed = parseMcpJsonSnippets(input);
      onChange(
        parsed.map((entry) => ({ ...entry, selected: parsed.length === 1 })),
      );
    } catch (caught) {
      // Do not save a pre-existing manual draft after rejecting pasted input.
      onPending(true);
      setError(errorMessage(caught));
    }
  }
  return (
    <section
      className="fy-mcp-quick-paste fy-feature-form-span"
      aria-label="粘贴 JSON 配置"
    >
      {entries.length ? (
        <>
          <div className="fy-mcp-quick-paste-head">
            <strong>
              共 {entries.length} 个服务，已选{" "}
              {entries.filter((entry) => entry.selected).length} 个
            </strong>
            <Button type="button" disabled={busy} onClick={() => onChange([])}>
              重新粘贴
            </Button>
          </div>
          {entries.map((entry, index) => (
            <label className="fy-feature-check" key={index}>
              <Checkbox
                label={`选择服务 ${index + 1}`}
                disabled={busy}
                checked={entry.selected}
                onCheckedChange={(selected) =>
                  onChange(
                    entries.map((item, i) =>
                      i === index ? { ...item, selected } : item,
                    ),
                  )
                }
              />
              <span>
                服务 {index + 1} · {mcpImpact(entry.spec)}
                {entry.extraKeys.length > 0 &&
                  ` · 另含快速配置不支持的字段：${entry.extraKeys.join("、")}，将原样保存`}
              </span>
            </label>
          ))}
        </>
      ) : (
        <>
          <div className="fy-mcp-quick-paste-head">
            <label
              className="fy-control-field fy-mcp-quick-paste-label"
              htmlFor="fy-mcp-quick-paste-input"
            >
              粘贴 JSON 配置
            </label>
            {(ready || error) && (
              <Button type="button" disabled={busy} onClick={() => stage("")}>
                清除粘贴
              </Button>
            )}
            <Button type="button" disabled={busy || !ready} onClick={parse}>
              解析并预览
            </Button>
          </div>
          <textarea
            id="fy-mcp-quick-paste-input"
            className="fy-control-textarea fy-mcp-quick-paste-input"
            aria-label="粘贴 MCP JSON 配置"
            placeholder={
              ready
                ? "内容已隐藏。请解析并预览，或重新粘贴。"
                : "粘贴单个服务或 mcpServers 配置。仅在本机解析，保存前不会写入。"
            }
            rows={2}
            spellCheck={false}
            autoComplete="off"
            disabled={busy}
            value=""
            onPaste={(event) => {
              event.preventDefault();
              stage(event.clipboardData.getData("text/plain"));
            }}
            onChange={(event) => stage(event.currentTarget.value)}
          />
          {error && <InlineNotice tone="error">{error}</InlineNotice>}
        </>
      )}
    </section>
  );
}
