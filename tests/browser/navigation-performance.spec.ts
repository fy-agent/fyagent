import { expect, test, type Page } from "@playwright/test";
import { writeFile } from "node:fs/promises";
import {
  featureFixtureCalls,
  installRichTauriFeatureFixture,
} from "./support/features";

import { workbenchBootView } from "./support/workbenchBoot";

const routes = [
  "auth",
  "models",
  "skills",
  "mcp",
  "prompts",
  "memory",
  "sessions",
  "agents",
] as const;

type Route = (typeof routes)[number];
const links: Record<Route, [string, ...string[]]> = {
  auth: ["来源与账号"],
  models: ["模型配置"],
  skills: ["能力与权限审计"],
  mcp: ["MCP 服务"],
  prompts: ["资料与记忆"],
  memory: ["高级资料"],
  sessions: ["工作台", "会话"],
  agents: ["连接与能力"],
};

async function destinationLink(page: Page, route: Route) {
  const navigation = page.getByRole("navigation");
  const [first, ...rest] = links[route];
  let link = navigation.getByRole("link", { name: first, exact: true });
  for (const name of rest) {
    await link.click();
    link = navigation.getByRole("link", { name, exact: true });
  }
  return link;
}

async function installBootFixture(
  page: Page,
  firstUseGuideState: "pending" | "dismissed",
  stall:
    | "read_workbench_project"
    | "get_first_use_guide_state"
    | "get_agent_catalog"
    | null = null,
  project: typeof workbenchBootView | null = null,
) {
  await installRichTauriFeatureFixture(page, { firstUseGuideState });
  await page.addInitScript(
    ({ blocked, project }) => {
      let hold = true;
      const original = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = async (command, payload = {}) => {
        if (hold && command === blocked) {
          window.__FYAGENT_FEATURE_FIXTURE__.calls.push({ command, payload });
          if (command !== "get_agent_catalog") hold = false;
          return new Promise<never>(() => {});
        }
        if (
          command === "read_workbench_project" ||
          command === "get_workbench_draft" ||
          command === "read_workbench_review" ||
          command === "get_workbench_source"
        ) {
          window.__FYAGENT_FEATURE_FIXTURE__.calls.push({ command, payload });
          if (command === "read_workbench_project") {
            return project ?? { projects: [], current: null, scope: null };
          }
          return command === "get_workbench_draft"
            ? { draft: null, revision: null }
            : null;
        }
        if (
          command === "plugin:event|emit" &&
          payload.event === "frontend-deeplink-ready"
        ) {
          const surface = document.querySelector(".fy-first-use-guide")
            ? "task"
            : document.querySelector(".fy-project-home-create-form") ||
                (document.querySelector(".fy-project-home-hero h1") &&
                  document.querySelector(".fy-project-home-seat-card"))
              ? "projects"
              : /暂时无法读取当前项目|暂未读取到项目数据|暂时无法读取软件列表/u.test(
                    document.body.innerText,
                  )
                ? "retry"
                : "loading";
          performance.mark("boot-ready:" + surface);
        }
        return original(command, payload);
      };
    },
    { blocked: stall, project },
  );
}

for (const [state, command, action] of [
  ["pending", "read_workbench_project", "重新读取项目"],
  ["dismissed", "read_workbench_project", "重新读取"],
  ["pending", "get_agent_catalog", "重试"],
  ["pending", "get_first_use_guide_state", null],
] as const) {
  test(`production boots through a stalled ${command} with guide state ${state}`, async ({
    page,
  }) => {
    await installBootFixture(page, state, command);
    await page.goto("/#/workbench");
    await expect
      .poll(
        () =>
          page.evaluate(() =>
            performance
              .getEntriesByType("mark")
              .map(({ name }) => name)
              .filter((name) => name.startsWith("boot-ready:")),
          ),
        { timeout: 12_000 },
      )
      .toEqual([action ? "boot-ready:retry" : "boot-ready:projects"]);
    if (action) {
      const retry = page.getByRole("button", { name: action, exact: true });
      await expect(retry).toBeEnabled();
      if (command === "read_workbench_project") {
        await retry.click();
        if (state === "pending") {
          await expect(
            page.getByRole("heading", { name: "直接开始你的第一件任务" }),
          ).toBeVisible();
        } else {
          await expect(
            page.getByText("还没有项目", { exact: true }),
          ).toBeVisible();
        }
      }
    } else {
      await expect(page.getByText("还没有项目", { exact: true })).toBeVisible();
    }
    const calls = await featureFixtureCalls(page);
    expect(calls.filter((call) => call.command === command)).toHaveLength(
      command === "get_first_use_guide_state" ? 1 : 2,
    );
    expect(
      calls.some((call) => call.command === "dismiss_first_use_guide"),
    ).toBe(false);
  });
}

for (const state of ["pending", "dismissed"] as const) {
  test(`production boots the default project with guide state ${state}`, async ({
    page,
  }) => {
    await installBootFixture(page, state, null, workbenchBootView);
    await page.goto("/#/workbench");
    if (state === "pending") {
      await expect(
        page.getByRole("heading", { name: "直接开始你的第一件任务" }),
      ).toBeVisible();
      for (const command of [
        "get_workbench_draft",
        "read_workbench_review",
        "get_workbench_source",
      ]) {
        await expect
          .poll(async () =>
            (await featureFixtureCalls(page))
              .filter((call) => call.command === command)
              .map((call) => call.payload),
          )
          .toEqual([{ scope: workbenchBootView.scope }]);
      }
    } else {
      await expect(
        page
          .getByRole("region", { name: "项目概览" })
          .getByRole("heading", { level: 1, name: "我的项目", exact: true }),
      ).toBeVisible();
      await expect(
        page
          .getByRole("region", { name: "绑定软件席位" })
          .getByRole("button", { name: /Codex.*未配置模型.*状态待确认/ }),
      ).toBeVisible();
    }
    await expect
      .poll(() =>
        page.evaluate(() =>
          performance
            .getEntriesByType("mark")
            .map(({ name }) => name)
            .filter((name) => name.startsWith("boot-ready:")),
        ),
      )
      .toEqual([
        state === "pending" ? "boot-ready:task" : "boot-ready:projects",
      ]);
  });

  test(`production boots the workbench with guide state ${state}`, async ({
    page,
  }) => {
    const guides: string[] = [];
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    page.on("request", (request) => {
      if (
        request.resourceType() === "script" &&
        /\/FirstUseGuide-[^/]+\.js$/u.test(request.url())
      )
        guides.push(request.url());
    });
    await installBootFixture(page, state);
    await page.goto("/#/workbench");
    if (state === "pending") {
      await expect(
        page.getByRole("heading", { name: "直接开始你的第一件任务" }),
      ).toBeFocused();
    } else {
      await expect(page.getByText("还没有项目", { exact: true })).toBeVisible();
    }
    await expect
      .poll(() =>
        page.evaluate(() =>
          performance
            .getEntriesByType("mark")
            .map(({ name }) => name)
            .filter((name) => name.startsWith("boot-ready:")),
        ),
      )
      .toEqual([
        state === "pending" ? "boot-ready:task" : "boot-ready:projects",
      ]);
    expect(guides).toHaveLength(state === "pending" ? 1 : 0);
    expect(errors).toEqual([]);
  });
}

test("production boots the workbench from retired Health bookmarks with a fallback notice", async ({
  page,
}) => {
  await installBootFixture(page, "dismissed");
  await page.goto("/#/health?agent=codex");
  await expect(page).toHaveURL(/#\/workbench\?fallback=unknown-route$/u);
  await expect(page.getByTestId("workbench-home")).toBeVisible();
  const notice = page.getByTestId("route-fallback-notice");
  await expect(notice).toBeVisible();
  await expect(notice).toContainText(
    "未找到对应的页面地址，已为你回到工作台。",
  );
  const navigation = page.getByRole("navigation", { name: "主导航" });
  await expect(
    navigation.getByRole("link", { name: "工作台", exact: true }),
  ).toHaveAttribute("aria-current", "page");
  await expect(
    page.getByRole("link", { name: "运行状态", exact: true }),
  ).toHaveCount(0);
  await expect(page.getByTestId("health-page")).toHaveCount(0);
  await notice.getByRole("button", { name: "知道了" }).click();
  await expect(notice).toHaveCount(0);
  await expect(page).toHaveURL(/#\/workbench$/u);
  await navigation
    .getByRole("link", { name: "连接与能力", exact: true })
    .click();
  await expect(page).toHaveURL(/#\/connections\/software$/u);
  await expect(page.getByTestId("agents-page")).toBeVisible();
  await expect(page.locator(".fy-agent-directory-card")).toHaveCount(8);
  const calls = await featureFixtureCalls(page);
  expect(calls.some((call) => call.command === "get_agent_health")).toBe(false);
});

test("production boots all eight primary routes without initialization errors", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await installBootFixture(page, "dismissed");
  await page.goto("/#/agents");
  await expect(page.locator(".fy-agent-directory-card")).toHaveCount(8);
  for (const route of routes) {
    const link = await destinationLink(page, route);
    await link.click();
    await expect(link).toHaveAttribute("aria-current", "page");
    await expect(page.getByTestId(`${route}-page`)).toBeVisible();
  }
  await expect(
    page
      .getByTestId("sessions-page")
      .getByText("浏览器会话 Alpha", { exact: true }),
  ).toHaveCount(1);
  const calls = await featureFixtureCalls(page);
  expect(calls.some((call) => call.command === "list_sessions")).toBe(true);
  expect(calls.some((call) => call.command === "list_restore_attempts")).toBe(
    true,
  );
  expect(
    new Set(
      calls
        .filter((call) => call.command === "probe_local_provider")
        .map((call) => call.payload.providerId),
    ).size,
  ).toBe(7);
  expect(errors).toEqual([]);
});

test("production boots the first-use guide on demand and persists completion", async ({
  page,
}) => {
  const errors: string[] = [];
  const scripts: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("request", (request) => {
    if (request.resourceType() === "script") scripts.push(request.url());
  });
  await installBootFixture(page, "pending");
  await page.goto("/#/agents");
  await expect(
    page.getByRole("heading", { name: "直接开始你的第一件任务" }),
  ).toBeFocused();
  const guideScripts = scripts.filter((url) =>
    /\/FirstUseGuide-[^/]+\.js$/u.test(url),
  );
  expect(guideScripts).toHaveLength(1);
  const guide = page.getByRole("region", { name: "首次使用引导" });
  await expect(
    guide.getByRole("button", { name: "重新探测", exact: true }),
  ).toBeEnabled();
  await guide
    .getByRole("button", { name: "查看示例演示", exact: true })
    .click();
  await expect(
    guide
      .getByRole("region", { name: "示例演示预览" })
      .getByRole("heading", { level: 2 }),
  ).toHaveText("非敏感本地示例体验");
  await page.getByRole("button", { name: "查看全部软件" }).click();
  await expect(page.locator(".fy-agent-directory-card")).toHaveCount(8);
  for (const name of ["WorkBuddy", "Codex"]) {
    await expect(
      page
        .locator(".fy-agent-directory-card")
        .getByRole("heading", { name, exact: true }),
    ).toBeVisible();
  }
  expect(
    (await featureFixtureCalls(page)).filter(
      (call) => call.command === "dismiss_first_use_guide",
    ),
  ).toHaveLength(1);
  scripts.length = 0;
  await page.reload();
  await expect(page.locator(".fy-agent-directory-card")).toHaveCount(8);
  expect(scripts.some((url) => guideScripts.includes(url))).toBe(false);
  expect(errors).toEqual([]);
});

for (const cpuRate of [1, 4]) {
  test(`production navigation at ${cpuRate}x CPU cost`, async ({
    page,
  }, info) => {
    await installBootFixture(page, "dismissed");
    const session = await page.context().newCDPSession(page);
    await session.send("Emulation.setCPUThrottlingRate", { rate: cpuRate });
    await page.goto("/#/agents");
    await expect(page.locator(".fy-agent-directory-card")).toHaveCount(8);
    await page.evaluate(() => document.fonts.ready);

    const samples: {
      route: string;
      visit: "first" | "return";
      frameMs: number;
      scriptMs: number;
      layoutMs: number;
    }[] = [];
    await session.send("Performance.enable");
    await session.send("Profiler.enable");
    await session.send("Profiler.start");
    await page.evaluate(() => {
      const scope = window as typeof window & { __perfLongTasks?: number[] };
      scope.__perfLongTasks = [];
      new PerformanceObserver((entries) => {
        for (const entry of entries.getEntries())
          scope.__perfLongTasks?.push(entry.duration);
      }).observe({ type: "longtask" });
    });
    for (let round = 0; round < 7; round += 1) {
      for (const route of routes) {
        // Keep parent navigation and Playwright role resolution out of the CPU sample.
        const destination = await destinationLink(page, route);
        const anchor = await destination.evaluateHandle((link) => {
          if (!(link instanceof HTMLAnchorElement))
            throw new Error("Expected navigation link");
          return link;
        });
        const before = await session.send("Performance.getMetrics");
        // Measure from the synchronous activation of the same semantic NavLink
        // to the next frame after its destination's DOM is visible. Deliberately
        // excludes Playwright/OS input dispatch and does not wait for animation.
        const frameMs = await anchor.evaluate(async (link, target) => {
          const start = performance.now();
          link.click();
          return new Promise<number>((resolve, reject) => {
            const frame = () => {
              const page = document.querySelector<HTMLElement>(
                `[data-testid="${target}-page"]`,
              );
              const selected = link.getAttribute("aria-current") === "page";
              if (
                selected &&
                page &&
                page.getClientRects().length &&
                !page.closest("[hidden]")
              ) {
                requestAnimationFrame(() => resolve(performance.now() - start));
              } else if (performance.now() - start > 10_000) {
                reject(new Error(`Navigation did not settle: ${target}`));
              } else requestAnimationFrame(frame);
            };
            requestAnimationFrame(frame);
          });
        }, route);
        const after = await session.send("Performance.getMetrics");
        await anchor.dispose();
        const delta = (name: string) =>
          1000 *
          ((after.metrics.find((metric) => metric.name === name)?.value ?? 0) -
            (before.metrics.find((metric) => metric.name === name)?.value ??
              0));
        samples.push({
          route,
          visit: round === 0 ? "first" : "return",
          frameMs,
          scriptMs: delta("ScriptDuration"),
          layoutMs: delta("LayoutDuration"),
        });
      }
    }
    const profile = await session.send("Profiler.stop");
    const profilePath = info.outputPath("navigation.cpuprofile");
    await writeFile(profilePath, JSON.stringify(profile.profile));
    await info.attach("navigation.cpuprofile", {
      path: profilePath,
      contentType: "application/json",
    });
    const returns = samples.filter((sample) => sample.visit === "return");
    const ordered = returns
      .map((sample) => sample.frameMs)
      .sort((a, b) => a - b);
    const result = {
      label: process.env.FYAGENT_PERF_LABEL ?? "current",
      cpuRate,
      viewport: page.viewportSize(),
      definition:
        "semantic NavLink activation to frame after visible destination; excludes OS/driver input latency and animation settling",
      count: returns.length,
      longTasks: await page.evaluate(
        () =>
          (window as typeof window & { __perfLongTasks?: number[] })
            .__perfLongTasks ?? [],
      ),
      p50: ordered[Math.ceil(ordered.length * 0.5) - 1],
      p95: ordered[Math.ceil(ordered.length * 0.95) - 1],
      samples,
    };
    console.log("FYAGENT_NAV_PERF", JSON.stringify(result));
    await info.attach("navigation-metrics", {
      body: JSON.stringify(result, null, 2),
      contentType: "application/json",
    });
    expect(returns).toHaveLength(routes.length * 6);
    if (cpuRate === 1) expect(result.p95).toBeLessThanOrEqual(100);
  });
}
