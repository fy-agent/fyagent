import { useId, useState, type ReactNode } from "react";

import { ExternalLinkButton } from "../../shared/features/controls/ExternalLinkButton";
import { isNativeOnlyError } from "../../shared/features/helpers";
import { useSkillDiscoveryPreview } from "../../shared/features/queries";
import type {
  NativeSkillTargetId,
  PreviewSkillRequest,
  SkillPreview,
} from "../../shared/features/skill-discovery";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Badge, InlineNotice, Spinner } from "../../shared/ui/primitives";
import {
  nativeSkillTargetLabel,
  parseSafeMarkdownBlocks,
  skillSourceLabel,
  type DiscoverySkill,
} from "./skillsShared";

export interface SkillPreviewTarget {
  readonly key: string;
  readonly title: string;
  readonly descriptionMeta?: string;
  readonly fallbackBody?: string;
  readonly fallbackSourceType: SkillPreview["sourceType"];
  readonly fallbackTrustLevel: SkillPreview["trustLevel"];
  readonly fallbackAuthor?: string | null;
  readonly fallbackVersion?: string | null;
  readonly fallbackSourceRepo?: string | null;
  readonly fallbackSourceUrl?: string | null;
  readonly fallbackCompatibleApps?: readonly NativeSkillTargetId[];
  readonly sceneTag?: string;
  readonly request: PreviewSkillRequest;
  readonly installable: DiscoverySkill;
}

const PREVIEW_FILE_LIST_LIMIT = 64;

function formatPreviewVersion(version: string): string {
  const trimmed = version.trim();
  if (!trimmed) return "";
  if (/^\d/.test(trimmed)) return `v${trimmed}`;
  if (/^v\d/i.test(trimmed)) return `v${trimmed.slice(1)}`;
  return trimmed;
}

function renderInlineCodeSpans(text: string): ReactNode[] {
  const parts = text.split("`");
  if (parts.length < 3) return [text];
  // If there is an odd number of backticks, keep the final unpaired backtick literal.
  const normalized =
    parts.length % 2 === 0
      ? [
          ...parts.slice(0, -2),
          `${parts[parts.length - 2]}\`${parts[parts.length - 1]}`,
        ]
      : parts;
  const nodes: ReactNode[] = [];
  normalized.forEach((segment, index) => {
    if (index % 2 === 1) {
      if (segment) {
        nodes.push(
          <code key={index} className="fy-discovery-preview-inline-code">
            {segment}
          </code>,
        );
      } else {
        nodes.push("``");
      }
    } else if (segment) {
      nodes.push(segment);
    }
  });
  return nodes.length > 0 ? nodes : [text];
}

function SafeMarkdownPreview({ content }: { content: string }) {
  const blocks = parseSafeMarkdownBlocks(content);
  if (blocks.length === 0) return null;

  return (
    <div className="fy-discovery-preview-markdown">
      {blocks.map((block, index) => {
        switch (block.kind) {
          case "heading":
            return block.level <= 2 ? (
              <h4 key={index} className="fy-discovery-preview-md-h">
                {renderInlineCodeSpans(block.text)}
              </h4>
            ) : (
              <h5 key={index} className="fy-discovery-preview-md-sub">
                {renderInlineCodeSpans(block.text)}
              </h5>
            );
          case "code":
            return (
              <pre key={index} className="fy-discovery-preview-code">
                <code>{block.code}</code>
              </pre>
            );
          case "ul":
            return (
              <ul key={index} className="fy-discovery-preview-list">
                {block.items.map((item, itemIndex) => (
                  <li key={itemIndex}>{renderInlineCodeSpans(item)}</li>
                ))}
              </ul>
            );
          case "ol":
            return (
              <ol key={index} className="fy-discovery-preview-list">
                {block.items.map((item, itemIndex) => (
                  <li key={itemIndex}>{renderInlineCodeSpans(item)}</li>
                ))}
              </ol>
            );
          case "paragraph":
            return (
              <p key={index} className="fy-discovery-preview-paragraph">
                {renderInlineCodeSpans(block.text)}
              </p>
            );
        }
      })}
    </div>
  );
}

function PreviewSafety({
  safety,
  summary,
}: {
  safety: SkillPreview["safety"];
  summary: string;
}) {
  const tree = safety?.coverage === "tree";
  const detected =
    safety?.scripts === "detected" || safety?.nestedSkills === "detected";
  const finding = (value: string | undefined) =>
    value === "detected"
      ? "已发现"
      : tree && value === "not_listed"
        ? "目录中未发现"
        : "未知";
  return (
    <section className="fy-discovery-preview-section" aria-label="安全摘要">
      <h4>安全摘要</h4>
      <dl className="fy-discovery-preview-facts">
        <div>
          <dt>用途</dt>
          <dd>{summary || "未提供说明"}</dd>
        </div>
        <div>
          <dt>作者声明访问的数据</dt>
          <dd>{safety?.declaredData || "未知，请向作者核实"}</dd>
        </div>
        <div>
          <dt>可执行脚本</dt>
          <dd>{finding(safety?.scripts)}</dd>
        </div>
        <div>
          <dt>嵌套 Skill 引用</dt>
          <dd>{finding(safety?.nestedSkills)}</dd>
        </div>
        <div>
          <dt>来源 SHA-256</dt>
          <dd>{safety?.sourceDigest || "未知"}</dd>
        </div>
        <div>
          <dt>说明原文 SHA-256</dt>
          <dd>{safety?.documentDigest || "未知"}</dd>
        </div>
        <div>
          <dt>目录清单与说明 SHA-256</dt>
          <dd>{safety?.contentDigest || "未知，未取得完整目录"}</dd>
        </div>
      </dl>
      <p className="fy-feature-description">
        {tree
          ? "已核对该版本的完整文件清单和 SKILL.md。目录摘要依据文件路径和版本记录生成，未逐个读取文件。"
          : "仅列出本次预览发现的内容，其他文件仍需核对。"}
        {detected ? "首次运行脚本或调用嵌套 Skill 前，需再次确认。" : ""}
      </p>
    </section>
  );
}

function DocumentDisclosure({ content }: { content: string }) {
  const [expanded, setExpanded] = useState(false);
  const bodyId = useId();
  return (
    <section className="fy-discovery-preview-doc" aria-label="SKILL.md 预览">
      <Button
        aria-controls={bodyId}
        aria-expanded={expanded}
        onClick={() => setExpanded(!expanded)}
      >
        SKILL.md 预览
        <span aria-hidden="true">{expanded ? "收起" : "展开"}</span>
      </Button>
      <div id={bodyId} hidden={!expanded}>
        {expanded && <SafeMarkdownPreview content={content} />}
      </div>
    </section>
  );
}

export function SkillPreviewDialog({
  originRef,
  target,
  busy,
  installDisabled = false,
  isInstalled,
  onClose,
  onInstall,
}: {
  originRef: DialogOriginRef;
  target: SkillPreviewTarget;
  busy: boolean;
  installDisabled?: boolean;
  isInstalled: boolean;
  onClose: () => void;
  onInstall: (skill: DiscoverySkill) => void;
}) {
  const previewQuery = useSkillDiscoveryPreview(target.request, true);
  const preview = previewQuery.data;

  const title = preview?.name || target.title;
  const trustLevel = preview?.trustLevel ?? target.fallbackTrustLevel;
  const sourceType = preview?.sourceType ?? target.fallbackSourceType;
  const sourceRepo = preview?.sourceRepo ?? target.fallbackSourceRepo ?? null;
  const sourceUrl = preview?.sourceUrl || target.fallbackSourceUrl || null;
  const author = preview?.author ?? target.fallbackAuthor ?? null;
  const version = preview?.version ?? target.fallbackVersion ?? null;
  const compatibleApps = preview
    ? preview.compatibleApps
    : (target.fallbackCompatibleApps ?? []);
  const files = preview?.files ?? [];

  const headerDescription =
    target.descriptionMeta ||
    [
      skillSourceLabel(sourceType),
      sourceRepo,
      author && author !== sourceRepo ? author : null,
      version ? formatPreviewVersion(version) : null,
    ]
      .filter(Boolean)
      .join(" · ") ||
    undefined;

  const markdown = preview?.previewMarkdown?.trim() || "";
  const summary = preview?.summary?.trim() || target.fallbackBody?.trim() || "";
  const hasDisplayContent = Boolean(markdown || summary);
  const isFull = preview?.contentStatus === "full" && Boolean(markdown);
  const fetchFailed = Boolean(
    previewQuery.error && !isNativeOnlyError(previewQuery.error),
  );
  const noticeText = !hasDisplayContent
    ? fetchFailed || (preview && !isFull)
      ? "未能加载文档内容"
      : null
    : (preview?.notice ??
      (preview && preview.contentStatus === "summary"
        ? "未能拉取完整 SKILL.md，仅展示摘要"
        : fetchFailed
          ? "未能拉取完整 SKILL.md，仅展示摘要"
          : null));

  return (
    <Dialog
      originRef={originRef}
      size="wide"
      open
      title={title}
      description={headerDescription}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      actions={
        <>
          <Button onClick={onClose}>关闭</Button>
          <Button
            className="fy-control-button-primary"
            disabled={busy || installDisabled || isInstalled}
            onClick={() =>
              onInstall({
                ...target.installable,
                compatibleApps:
                  compatibleApps.length > 0
                    ? [...compatibleApps]
                    : target.installable.compatibleApps,
              })
            }
          >
            {isInstalled ? "已安装" : "安装"}
          </Button>
        </>
      }
    >
      <div className="fy-discovery-preview-body">
        <PreviewSafety
          summary={isFull && summary === markdown ? "" : summary}
          safety={
            previewQuery.isFetching || previewQuery.isError
              ? undefined
              : preview?.safety
          }
        />
        <div className="fy-discovery-preview-meta">
          <div className="fy-discovery-badge-row">
            <Badge tone={trustLevel === "curated" ? "accent" : "neutral"}>
              {trustLevel === "curated" ? "精选" : "社区"}
            </Badge>
            <Badge tone="neutral">{skillSourceLabel(sourceType)}</Badge>
            {target.sceneTag ? (
              <Badge tone="neutral">{target.sceneTag}</Badge>
            ) : null}
            {isInstalled ? <Badge tone="accent">已安装</Badge> : null}
          </div>
          {sourceUrl ? (
            <ExternalLinkButton url={sourceUrl}>查看来源</ExternalLinkButton>
          ) : null}
        </div>

        {(author || version || sourceRepo) && (
          <dl className="fy-discovery-preview-facts">
            {author ? (
              <div>
                <dt>作者</dt>
                <dd>{author}</dd>
              </div>
            ) : null}
            {version ? (
              <div>
                <dt>版本 / 分支</dt>
                <dd>{version}</dd>
              </div>
            ) : null}
            {sourceRepo ? (
              <div>
                <dt>来源仓库</dt>
                <dd className="fy-feature-code">{sourceRepo}</dd>
              </div>
            ) : null}
          </dl>
        )}

        {compatibleApps.length > 0 && (
          <div className="fy-discovery-preview-section" aria-label="适用 Agent">
            <h4>适用 Agent</h4>
            <div className="fy-discovery-badge-row">
              {compatibleApps.map((app) => (
                <Badge key={app} tone="neutral">
                  {nativeSkillTargetLabel(app)}
                </Badge>
              ))}
            </div>
          </div>
        )}

        {previewQuery.isPending && (
          <div className="fy-discovery-preview-loading">
            <Spinner label="正在加载 Skill 预览" />
            <span>正在读取安装前内容预览…</span>
          </div>
        )}

        {noticeText ? (
          <InlineNotice tone="warning">{noticeText}</InlineNotice>
        ) : null}

        {files.length > 0 && (
          <section
            className="fy-discovery-preview-section"
            aria-label="已发现文件"
          >
            <h4>
              {files.length >= PREVIEW_FILE_LIST_LIMIT
                ? `已发现文件（已展示 ${files.length} 项上限，可能未含全部）`
                : `已发现文件（${files.length} 项，可能未含全部）`}
            </h4>
            <ul className="fy-discovery-preview-files">
              {files.map((file) => (
                <li key={file} className="fy-feature-code">
                  {file}
                </li>
              ))}
            </ul>
          </section>
        )}

        {isFull ? (
          <DocumentDisclosure
            key={preview.safety?.documentDigest ?? target.key}
            content={markdown}
          />
        ) : hasDisplayContent ? (
          <section className="fy-discovery-preview-doc" aria-label="内容摘要">
            <h4>内容摘要</h4>
            <SafeMarkdownPreview content={markdown || summary} />
          </section>
        ) : !previewQuery.isPending ? (
          <p className="fy-feature-description">
            {noticeText
              ? "请通过「查看来源」在原仓库核对文档后再决定是否安装。"
              : "未能加载文档内容，当前条目未提供可展示的正文或摘要。"}
          </p>
        ) : null}
      </div>
    </Dialog>
  );
}
