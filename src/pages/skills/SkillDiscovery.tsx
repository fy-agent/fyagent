import { useEffect, useId, useMemo, useRef, useState } from "react";

import { classNames } from "../../shared/design-system/classNames";
import {
  errorMessage,
  isDiscoverableInstalled,
  skillInstallDestination,
} from "../../shared/features/helpers";
import {
  useCuratedSkillScenes,
  useInstalledSkills,
  useSkillHubSearch,
  useSkillsShSearch,
} from "../../shared/features/queries";
import type {
  CuratedSkillScene,
  NativeSkillTargetId,
  PreviewSkillRequest,
} from "../../shared/features/skill-discovery";
import {
  SKILL_DISCOVERY_PAGE_SIZE,
  SKILL_TARGET_IDS,
  SKILLHUB_CATEGORY_ALL,
  SKILLHUB_CATEGORY_TABS,
  type SkillHubCategoryFilter,
  type SkillTargetId,
} from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import { AnimatePresence } from "../../shared/ui/motion";
import {
  captureDialogOrigin,
  type DialogOriginRef,
} from "../../shared/ui/dialogOrigin";
import { useDialogState } from "../../shared/ui/useDialogState";
import {
  Badge,
  EmptyState,
  InlineNotice,
  Spinner,
} from "../../shared/ui/primitives";
import { InstallTargetDialog } from "../../shared/features/controls/InstallTargetDialog";
import { ExternalLinkButton } from "../../shared/features/controls/ExternalLinkButton";
import { FeaturePagination } from "../../shared/ui/FeaturePagination";
import { FeatureSearch } from "../../shared/ui/FeatureSearch";
import { FeatureTabs } from "../../shared/ui/FeatureTabs";
import {
  SkillPreviewDialog,
  type SkillPreviewTarget,
} from "./SkillPreviewDialog";
import {
  CURATED_SCENE_ALL,
  CURATED_SCENE_TAGS,
  isMarketSkill,
  nativeSkillTargetLabel,
  skillCardBody,
  skillDocsAction,
  skillHubCategoryLabel,
  skillInstallDirectoryName,
  type DiscoverySkill,
  type SkillDiscoverySource,
} from "./skillsShared";

function CompatibleAppBadges({
  apps,
}: {
  apps: readonly NativeSkillTargetId[] | undefined;
}) {
  if (!apps?.length) return null;
  return (
    <div className="fy-discovery-badge-row" aria-label="适用 Agent">
      {apps.map((app) => (
        <Badge key={app} tone="neutral">
          {nativeSkillTargetLabel(app)}
        </Badge>
      ))}
    </div>
  );
}

function curatedToDiscoverySkill(scene: CuratedSkillScene): DiscoverySkill {
  return {
    ...scene.installSpec,
    name: scene.name,
    description: scene.summary,
    source: "curated",
    compatibleApps: scene.compatibleApps,
  };
}

function buildCuratedPreviewTarget(
  scene: CuratedSkillScene,
): SkillPreviewTarget {
  return {
    key: `curated:${scene.id}`,
    title: scene.name,
    fallbackBody:
      scene.previewMarkdown.trim() || scene.summary.trim() || undefined,
    fallbackSourceType: "curated",
    fallbackTrustLevel: "curated",
    fallbackAuthor: scene.author,
    fallbackVersion: scene.installSpec.repoBranch,
    fallbackSourceRepo: scene.sourceRepo,
    fallbackSourceUrl: scene.sourceUrl,
    fallbackCompatibleApps: scene.compatibleApps,
    sceneTag: scene.sceneTag,
    request: { sourceType: "curated", id: scene.id },
    installable: curatedToDiscoverySkill(scene),
  };
}

function buildDiscoveryPreviewTarget(
  skill: DiscoverySkill,
): SkillPreviewTarget {
  const description = skill.description.trim() || undefined;
  if (isMarketSkill(skill)) {
    const slug = skill.slug ?? skill.repoName;
    const request: PreviewSkillRequest = {
      sourceType: "skillhub",
      slug,
      name: skill.name,
      summary: description,
      author: skill.ownerName || undefined,
      version: skill.version || undefined,
      compatibleApps: skill.compatibleApps?.length
        ? skill.compatibleApps
        : undefined,
    };
    return {
      key: `skillhub:${skill.key}`,
      title: skill.name,
      descriptionMeta: [
        "Skill 市场",
        skillHubCategoryLabel(skill.category),
        skill.slug ?? skill.repoName,
        skill.ownerName,
        skill.version
          ? /^\d/.test(skill.version)
            ? `v${skill.version}`
            : skill.version
          : null,
        typeof skill.installs === "number"
          ? `${skill.installs.toLocaleString()} 次安装`
          : null,
      ]
        .filter(Boolean)
        .join(" · "),
      fallbackBody: description,
      fallbackSourceType: "skillhub",
      fallbackTrustLevel: "community",
      fallbackAuthor: skill.ownerName ?? null,
      fallbackVersion: skill.version ?? null,
      fallbackSourceUrl: skill.homepageUrl ?? skill.readmeUrl ?? null,
      fallbackCompatibleApps: skill.compatibleApps,
      request,
      installable: skill,
    };
  }

  const repoUrl = `https://github.com/${skill.repoOwner}/${skill.repoName}`;
  const isSkillsSh = skill.source === "skills_sh";
  const request: PreviewSkillRequest = isSkillsSh
    ? {
        sourceType: "skills_sh",
        repoUrl,
        branch: skill.repoBranch || undefined,
        directory: skill.directory,
        name: skill.name,
        summary: description,
        compatibleApps: skill.compatibleApps?.length
          ? skill.compatibleApps
          : undefined,
      }
    : {
        sourceType: "github",
        repoUrl,
        branch: skill.repoBranch || undefined,
        directory: skill.directory || undefined,
        name: skill.name,
        summary: description,
      };

  return {
    key: `${isSkillsSh ? "skills_sh" : "github"}:${skill.key}`,
    title: skill.name,
    fallbackBody: description,
    fallbackSourceType: isSkillsSh ? "skills_sh" : "github",
    fallbackTrustLevel: "community",
    fallbackAuthor: skill.repoOwner,
    fallbackVersion:
      skill.repoBranch && skill.repoBranch !== "HEAD" ? skill.repoBranch : null,
    fallbackSourceRepo: `${skill.repoOwner}/${skill.repoName}`,
    fallbackSourceUrl: skill.readmeUrl ?? repoUrl,
    fallbackCompatibleApps: skill.compatibleApps,
    request,
    installable: skill,
  };
}

function CuratedSceneCard({
  originRef,
  busy,
  installDisabled,
  isInstalled,
  scene,
  onInstall,
  onOpenPreview,
}: {
  originRef?: DialogOriginRef;
  busy: boolean;
  installDisabled: boolean;
  isInstalled: boolean;
  scene: CuratedSkillScene;
  onInstall: (skill: DiscoverySkill) => void;
  onOpenPreview: (scene: CuratedSkillScene) => void;
}) {
  return (
    <article className="fy-feature-card fy-discovery-card fy-discovery-curated-card">
      <header className="fy-feature-card-meta">
        <h3>
          <button
            type="button"
            className="fy-discovery-title-trigger"
            onClick={(event) => {
              if (originRef)
                captureDialogOrigin(originRef, event.currentTarget);
              onOpenPreview(scene);
            }}
          >
            {scene.name}
          </button>
        </h3>
        <div className="fy-discovery-badge-row">
          <Badge tone="accent">精选</Badge>
          <Badge tone="neutral">{scene.sceneTag}</Badge>
          {isInstalled && <Badge tone="accent">已安装</Badge>}
        </div>
      </header>
      <p className="fy-feature-card-body fy-discovery-card-summary">
        {scene.summary}
      </p>
      <p className="fy-feature-card-note">
        {scene.sourceRepo} · {scene.author}
      </p>
      <CompatibleAppBadges apps={scene.compatibleApps} />
      <footer>
        <Button
          className="fy-control-button-primary"
          disabled={busy || installDisabled || isInstalled}
          onClick={() => onInstall(curatedToDiscoverySkill(scene))}
          dialogOriginRef={originRef}
        >
          {isInstalled ? "已安装" : "安装"}
        </Button>
        <Button
          dialogOriginRef={originRef}
          onClick={() => onOpenPreview(scene)}
        >
          预览
        </Button>
        <ExternalLinkButton url={scene.sourceUrl}>源码</ExternalLinkButton>
      </footer>
    </article>
  );
}

function DiscoveryCard({
  originRef,
  busy,
  installDisabled,
  isInstalled,
  skill,
  onInstall,
  onOpenDetail,
}: {
  originRef?: DialogOriginRef;
  busy: boolean;
  installDisabled: boolean;
  isInstalled: boolean;
  skill: DiscoverySkill;
  onInstall: (skill: DiscoverySkill) => void;
  onOpenDetail: (skill: DiscoverySkill) => void;
}) {
  const body = skillCardBody(skill);
  const docs = skillDocsAction(skill);
  const market = isMarketSkill(skill);
  const sourceBadge =
    skill.source === "skills_sh" ? "skills.sh" : market ? "SkillHub" : "GitHub";
  const meta = market
    ? [
        skillHubCategoryLabel(skill.category),
        skill.version
          ? /^\d/.test(skill.version)
            ? `v${skill.version}`
            : skill.version
          : null,
        skill.ownerName,
      ]
        .filter(Boolean)
        .join(" · ")
    : [
        `${skill.repoOwner}/${skill.repoName}`,
        typeof skill.installs === "number" && skill.installs > 0
          ? `${skill.installs.toLocaleString()} 次安装`
          : null,
      ]
        .filter(Boolean)
        .join(" · ");

  return (
    <article className="fy-feature-card fy-discovery-card">
      <header className="fy-feature-card-meta">
        <h3>
          <button
            type="button"
            className="fy-discovery-title-trigger"
            onClick={(event) => {
              if (originRef)
                captureDialogOrigin(originRef, event.currentTarget);
              onOpenDetail(skill);
            }}
          >
            {skill.name}
          </button>
        </h3>
        <div className="fy-discovery-badge-row">
          <Badge tone="neutral">{sourceBadge}</Badge>
          {isInstalled && <Badge tone="accent">已安装</Badge>}
        </div>
      </header>
      {body ? (
        <p className="fy-feature-card-body fy-discovery-card-summary">{body}</p>
      ) : null}
      {meta ? <p className="fy-feature-card-note">{meta}</p> : null}
      <CompatibleAppBadges apps={skill.compatibleApps} />
      <footer>
        <Button
          className="fy-control-button-primary"
          disabled={busy || installDisabled || isInstalled}
          onClick={() => onInstall(skill)}
          dialogOriginRef={originRef}
        >
          {isInstalled ? "已安装" : "安装"}
        </Button>
        <Button dialogOriginRef={originRef} onClick={() => onOpenDetail(skill)}>
          详情
        </Button>
        {docs ? (
          <ExternalLinkButton url={docs.url}>{docs.label}</ExternalLinkButton>
        ) : null}
      </footer>
    </article>
  );
}

export function SkillDiscovery({
  busy,
  defaultTarget,
  onInstall,
}: {
  busy: boolean;
  defaultTarget: SkillTargetId;
  onInstall: (skill: DiscoverySkill, targets: SkillTargetId[]) => Promise<void>;
}) {
  const originRef = useRef<HTMLElement | null>(null);
  const [source, setSource] = useState<SkillDiscoverySource>("skillhub");
  const [sceneFilter, setSceneFilter] = useState<string>(CURATED_SCENE_ALL);
  const [agentFilter, setAgentFilter] = useState<NativeSkillTargetId | "all">(
    "all",
  );
  const [search, setSearch] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const [category, setCategory] = useState<SkillHubCategoryFilter>(
    SKILLHUB_CATEGORY_ALL,
  );
  const [page, setPage] = useState(1);
  const [previewTarget, setPreviewTarget, previewKey] =
    useDialogState<SkillPreviewTarget>();
  const [pendingSkill, setPendingSkill, installKey] =
    useDialogState<DiscoverySkill>();
  const resultsTop = useRef<HTMLDivElement>(null);
  const searchId = useId();

  useEffect(() => {
    const timer = window.setTimeout(() => {
      setDebouncedSearch(search);
    }, 300);
    return () => window.clearTimeout(timer);
  }, [search]);

  const trimmedSearch = search.trim();
  const discoveryQuery = debouncedSearch.trim();
  const skillsShInputReady = Array.from(trimmedSearch).length >= 2;
  const skillsShQueryReady = Array.from(discoveryQuery).length >= 2;
  const skillsShWaitingForQuery = source === "skills_sh" && !skillsShInputReady;
  const pendingDebouncedSearch =
    trimmedSearch !== discoveryQuery && Array.from(trimmedSearch).length >= 2;
  const curatedQueryText = trimmedSearch.toLocaleLowerCase();
  const installed = useInstalledSkills();
  const curatedQuery = useCuratedSkillScenes(true);
  const market = useSkillHubSearch(
    discoveryQuery,
    page,
    category,
    source === "skillhub",
  );
  const skillsSh = useSkillsShSearch(
    discoveryQuery,
    1,
    source === "skills_sh" && skillsShQueryReady,
  );

  const installedItems = useMemo(() => installed.data ?? [], [installed.data]);
  const installedLoading = installed.data === undefined;
  const curatedScenes = useMemo(
    () => curatedQuery.data ?? [],
    [curatedQuery.data],
  );
  const sceneTags = useMemo(() => {
    const tags: string[] = [...CURATED_SCENE_TAGS];
    for (const scene of curatedScenes) {
      if (!tags.includes(scene.sceneTag)) tags.push(scene.sceneTag);
    }
    return tags;
  }, [curatedScenes]);
  const availableCuratedAgents = useMemo<NativeSkillTargetId[]>(() => {
    const seen = new Set<NativeSkillTargetId>();
    for (const scene of curatedScenes) {
      for (const app of scene.compatibleApps) {
        seen.add(app);
      }
    }
    const ordered: NativeSkillTargetId[] = [];
    for (const id of SKILL_TARGET_IDS) {
      if (seen.has(id)) {
        ordered.push(id);
        seen.delete(id);
      }
    }
    for (const remaining of seen) {
      ordered.push(remaining);
    }
    return ordered;
  }, [curatedScenes]);
  const visibleCuratedScenes = useMemo(
    () =>
      curatedScenes.filter((scene) => {
        if (
          sceneFilter !== CURATED_SCENE_ALL &&
          scene.sceneTag !== sceneFilter
        ) {
          return false;
        }
        if (
          agentFilter !== "all" &&
          !scene.compatibleApps.includes(agentFilter)
        ) {
          return false;
        }
        if (curatedQueryText) {
          const hay = [
            scene.name,
            scene.summary,
            scene.sceneTag,
            scene.author,
            scene.sourceRepo,
            scene.installSpec.name,
            scene.installSpec.directory,
            ...scene.compatibleApps,
            ...scene.compatibleApps.map(nativeSkillTargetLabel),
          ]
            .join(" ")
            .toLocaleLowerCase();
          if (!hay.includes(curatedQueryText)) return false;
        }
        return true;
      }),
    [curatedScenes, sceneFilter, agentFilter, curatedQueryText],
  );

  const activeSourceQuery = source === "skillhub" ? market : skillsSh;
  const skills: DiscoverySkill[] = useMemo(() => {
    if (source === "skillhub") {
      return (market.data?.skills ?? []).map((item) => ({
        ...item,
        source: "skillhub" as const,
      }));
    }
    if (!skillsShQueryReady) return [];
    return (skillsSh.data?.skills ?? []).map((item) => ({
      ...item,
      description: "",
      source: "skills_sh" as const,
    }));
  }, [source, skillsShQueryReady, market.data?.skills, skillsSh.data?.skills]);

  const totalCount =
    source === "skillhub"
      ? (market.data?.totalCount ?? skills.length)
      : (skillsSh.data?.totalCount ?? skills.length);
  const totalPages = Math.max(
    1,
    Math.ceil(totalCount / SKILL_DISCOVERY_PAGE_SIZE),
  );
  const currentPage = Math.min(page, totalPages);
  const goToPage = (next: number) => {
    setPage(next);
    resultsTop.current?.scrollIntoView?.({ block: "start" });
  };

  const installedUnavailable = installed.error && installed.data === undefined;
  const firstMarketError =
    !skillsShWaitingForQuery &&
    activeSourceQuery.data === undefined &&
    activeSourceQuery.isError;
  const pendingSkillInstalled = pendingSkill
    ? isDiscoverableInstalled(pendingSkill, installedItems)
    : false;
  const hasCuratedFilter =
    sceneFilter !== CURATED_SCENE_ALL ||
    agentFilter !== "all" ||
    Boolean(curatedQueryText);

  return (
    <section className="fy-feature-workspace" ref={resultsTop}>
      {installed.error && installed.data !== undefined && (
        <InlineNotice tone="error">
          已安装 Skills 刷新失败，正在显示上一次成功数据：
          {errorMessage(installed.error)}
        </InlineNotice>
      )}
      {installedUnavailable ? (
        <EmptyState
          title="无法加载已安装 Skills"
          description={errorMessage(installed.error)}
          actions={
            <Button onClick={() => void installed.refetch()}>重试</Button>
          }
        />
      ) : (
        <div className="fy-feature-discovery-scroll">
          <div className="fy-feature-toolbar fy-discovery-top-search">
            <FeatureSearch
              id={searchId}
              ariaLabel="搜索 Skill 市场"
              placeholder={
                source === "skillhub"
                  ? "搜索精选或 Skill 市场名称、用途"
                  : "搜索精选或 skills.sh 仓库、Skill 名称"
              }
              value={search}
              onValueChange={(value) => {
                setSearch(value);
                setPage(1);
              }}
            />
          </div>

          {firstMarketError && (
            <InlineNotice tone="error">
              Skill 市场加载失败。{errorMessage(activeSourceQuery.error)}
              <Button
                disabled={activeSourceQuery.isFetching}
                onClick={() => {
                  // Retrying removes the notice. Keep keyboard focus in this view.
                  document
                    .getElementById(searchId)
                    ?.focus({ preventScroll: true });
                  void activeSourceQuery.refetch({ cancelRefetch: false });
                }}
              >
                重试
              </Button>
            </InlineNotice>
          )}

          {curatedScenes.length > 0 && (
            <section className="fy-discovery-curated" aria-label="任务场景精选">
              <div className="fy-discovery-section-head">
                <h2 className="fy-discovery-section-title">场景精选</h2>
                <div
                  className="fy-discovery-scene-pills"
                  role="group"
                  aria-label="任务场景筛选"
                >
                  {sceneTags.map((tag) => (
                    <Button
                      key={tag}
                      className={classNames(
                        "fy-discovery-scene-pill",
                        sceneFilter === tag && "fy-discovery-scene-pill-active",
                      )}
                      aria-pressed={sceneFilter === tag}
                      onClick={() => setSceneFilter(tag)}
                    >
                      {tag}
                    </Button>
                  ))}
                </div>
              </div>
              {availableCuratedAgents.length > 0 && (
                <div
                  className="fy-discovery-agent-filters"
                  role="group"
                  aria-label="适用 Agent 筛选"
                >
                  <span className="fy-discovery-filter-label">适用 Agent</span>
                  <Button
                    className={classNames(
                      "fy-discovery-scene-pill",
                      agentFilter === "all" && "fy-discovery-scene-pill-active",
                    )}
                    aria-pressed={agentFilter === "all"}
                    onClick={() => setAgentFilter("all")}
                  >
                    全部 Agent
                  </Button>
                  {availableCuratedAgents.map((app) => (
                    <Button
                      key={app}
                      className={classNames(
                        "fy-discovery-scene-pill",
                        agentFilter === app && "fy-discovery-scene-pill-active",
                      )}
                      aria-pressed={agentFilter === app}
                      onClick={() =>
                        setAgentFilter((current) =>
                          current === app ? "all" : app,
                        )
                      }
                    >
                      {nativeSkillTargetLabel(app)}
                    </Button>
                  ))}
                </div>
              )}
              {visibleCuratedScenes.length === 0 ? (
                <div className="fy-discovery-curated-empty">
                  <p className="fy-feature-description">
                    当前筛选条件下暂无匹配的精选 Skill。
                  </p>
                  {hasCuratedFilter && (
                    <Button
                      onClick={() => {
                        setSceneFilter(CURATED_SCENE_ALL);
                        setAgentFilter("all");
                        setSearch("");
                        setPage(1);
                      }}
                    >
                      重置精选筛选
                    </Button>
                  )}
                </div>
              ) : (
                <div className="fy-feature-grid fy-discovery-curated-grid">
                  {visibleCuratedScenes.map((scene) => (
                    <CuratedSceneCard
                      key={scene.id}
                      originRef={originRef}
                      busy={busy}
                      installDisabled={installedLoading}
                      isInstalled={isDiscoverableInstalled(
                        scene.installSpec,
                        installedItems,
                      )}
                      scene={scene}
                      onInstall={setPendingSkill}
                      onOpenPreview={(next) =>
                        setPreviewTarget(buildCuratedPreviewTarget(next))
                      }
                    />
                  ))}
                </div>
              )}
            </section>
          )}

          <section className="fy-discovery-market" aria-label="可发现 Skills">
            <div className="fy-feature-toolbar fy-discovery-search-toolbar">
              <div
                className="fy-view-mode-switch fy-discovery-source-switch"
                role="group"
                aria-label="发现来源切换"
              >
                <Button
                  className={classNames(
                    "fy-view-mode-button",
                    source === "skillhub" && "fy-view-mode-button-active",
                  )}
                  aria-pressed={source === "skillhub"}
                  onClick={() => {
                    setSource("skillhub");
                    setPage(1);
                  }}
                >
                  SkillHub
                </Button>
                <Button
                  className={classNames(
                    "fy-view-mode-button",
                    source === "skills_sh" && "fy-view-mode-button-active",
                  )}
                  aria-pressed={source === "skills_sh"}
                  onClick={() => {
                    setSource("skills_sh");
                    setPage(1);
                  }}
                >
                  skills.sh
                </Button>
              </div>
              {source === "skillhub" && (
                <FeatureTabs
                  id="skills-discovery-categories"
                  label="分类筛选"
                  value={category}
                  onChange={(value) => {
                    setCategory(value);
                    setPage(1);
                  }}
                  options={SKILLHUB_CATEGORY_TABS}
                />
              )}
            </div>

            {!skillsShWaitingForQuery &&
              activeSourceQuery.error &&
              activeSourceQuery.data !== undefined && (
                <InlineNotice tone="error">
                  Skill 市场刷新失败，正在显示上一次成功数据：
                  {errorMessage(activeSourceQuery.error)}
                </InlineNotice>
              )}

            {firstMarketError ? null : (installed.data === undefined &&
                installed.isPending) ||
              (!skillsShWaitingForQuery &&
                ((activeSourceQuery.data === undefined &&
                  activeSourceQuery.isPending) ||
                  (pendingDebouncedSearch && skills.length === 0))) ? (
              <EmptyState title="正在加载发现内容">
                <Spinner />
              </EmptyState>
            ) : skills.length === 0 ? (
              <EmptyState
                title="没有发现结果"
                description={
                  skillsShWaitingForQuery
                    ? "输入至少 2 个字符搜索 skills.sh（例如 review、frontend），或切换到 SkillHub 浏览分类。"
                    : "试试其他关键词或分类。"
                }
              />
            ) : (
              <div className="fy-feature-grid">
                {skills.map((skill) => (
                  <DiscoveryCard
                    originRef={originRef}
                    key={skill.key}
                    busy={busy}
                    installDisabled={installedLoading}
                    isInstalled={isDiscoverableInstalled(skill, installedItems)}
                    skill={skill}
                    onInstall={setPendingSkill}
                    onOpenDetail={(next) =>
                      setPreviewTarget(buildDiscoveryPreviewTarget(next))
                    }
                  />
                ))}
              </div>
            )}

            {source === "skillhub" ? (
              <FeaturePagination
                page={currentPage}
                totalPages={totalPages}
                ariaLabel="Skill 市场分页"
                onPageChange={goToPage}
              />
            ) : skills.length > 0 ? (
              <p className="fy-feature-description" role="status">
                已显示 {skills.length} 条 skills.sh
                结果；需要更精准的结果时可补充关键词。
              </p>
            ) : null}
          </section>
        </div>
      )}

      <AnimatePresence>
        {previewTarget ? (
          <SkillPreviewDialog
            key={previewKey}
            originRef={originRef}
            target={previewTarget}
            busy={busy}
            installDisabled={installedLoading}
            isInstalled={isDiscoverableInstalled(
              previewTarget.installable,
              installedItems,
            )}
            onClose={() => setPreviewTarget(null)}
            onInstall={(skill) => {
              setPreviewTarget(null);
              setPendingSkill(skill);
            }}
          />
        ) : null}
      </AnimatePresence>

      <AnimatePresence>
        {pendingSkill ? (
          <InstallTargetDialog
            key={installKey}
            originRef={originRef}
            title={`安装 ${pendingSkill.name}`}
            busy={busy || installedLoading || pendingSkillInstalled}
            defaultTarget={defaultTarget}
            compatibleApps={
              pendingSkill.compatibleApps?.length
                ? pendingSkill.compatibleApps.filter(
                    (id): id is SkillTargetId =>
                      SKILL_TARGET_IDS.includes(id as SkillTargetId),
                  )
                : undefined
            }
            pathForTarget={(target) =>
              skillInstallDestination(
                target,
                skillInstallDirectoryName(pendingSkill),
              )
            }
            onCancel={() => setPendingSkill(null)}
            onConfirm={(targets) => {
              const skill = pendingSkill;
              if (installedLoading || pendingSkillInstalled) return;
              setPendingSkill(null);
              void onInstall(skill, targets);
            }}
          />
        ) : null}
      </AnimatePresence>
    </section>
  );
}
