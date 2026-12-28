import fs from "node:fs";
import path from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import {
  maskRustCommentsAndStrings,
  skipBalancedRustDelimiter,
  skipRustToken,
  stripRustTestItems,
} from "../../architecture/support/rustSource";

const repositoryRoot = path.resolve(process.cwd());
const rendererRoot = path.join(repositoryRoot, "src");

const forbiddenFragments = [
  "真实配置回读",
  "真实回读",
  "乐观成功状态",
  "安装准备度",
  "桌面应用接线",
  "零写入预览",
  "计划身份",
  "后端事件序号",
  "真实 Change Plan",
  "真实 Change Job",
  "当前权威状态",
  "受控错误",
  "成功证据",
  "assignment 结果",
  "认证观察器",
  "全局登录布尔值",
  "回读认证状态",
  "可验证结果",
  "配置投影",
  "数据库基线",
  "设备基线",
  "托管写入",
  "补偿步骤",
  "权威回执",
  "恢复回执",
  "写入副作用",
  "不代表外部软件已加载",
  "分配状态不代表连接已验证",
  "不代表连接或实际运行",
  "不代表已验证",
  "尚未确认软件连接",
  "安装来源尚未确认",
  "尚未确认",
  "回读",
  "回执",
  "读回",
  "对账",
  "更新前像",
  "前像恢复",
  "前像已",
  "权威写回",
  "内容 digest",
  "会话投影",
  "对话投影",
  "投影索引",
  "轻量投影",
  "自动投影",
  "投影",
  "前像",
  "乐观更新",
  "未确认完成",
  "未确认安装",
  "未确认本地安装",
  "结果未确认",
  "目标同步未确认",
  "分配未确认",
  "不能确认完成",
  "单次写权限",
  "未用演示数据填充",
] as const;

// Reviewed retired narration, not an authorship detector or a length limit.
const retiredCopy = [
  "正在读取已安装的 Skills",
  "正在读取该应用的提示词",
  "正在获取应用信息",
  "从左侧打开提示词后即可直接阅读和编辑正文。",
  "查看登录状态、软件连接和账号操作。",
  "查看账号连接、当前模型来源和需要处理的状态。",
  "登录状态与软件连接分别管理。",
  "当前搜索条件下没有结果",
  "并创建可恢复备份",
  "硬件精简投影",
  "投影式迁移包",
  "估算体积预算",
  "标记：我已手动续聊",
  "用户自报标记",
  "系统读回核验",
  "尚未在目标工具内验证",
  "不含账号信息的 HTTP(S) 地址",
  "不是 Codex 原生官方登录",
  "顶层 model_provider",
  "[model_providers.*]",
  "登录不会自动连接",
  "保存后仍需逐项预览并确认连接",
];
// Scope the filesystem/parse watchdog to repository sweeps, not fixtures.
const repositoryScanTimeoutMs = 45_000;
const rendererFragments = [...forbiddenFragments, ...retiredCopy];
const manualJargon =
  /\b(?:authoritative\s+(?:read[- ]?back|receipt)|optimistic\s+updates?|read[- ]?back|pre[- ]?image|projections?)\b|再読み取り|読み戻し|読戻し|事前イメージ|楽観(?:的)?更新|射影/iu;
const allowedCopy: Readonly<Record<string, readonly string[]>> = {
  // A vendor tag and domain terms in prompt presets, not FyAgent status copy.
  "src/pages/mcp/catalog.ts": ["对账"],
  "src/pages/prompts/presets.ts": [
    "系统边界图、字段与枚举对照、接口契约、最小适配实现、错误码映射、对账任务和回退说明。明确最终一致的时间窗口与人工处理入口。",
    "验证跨租户隔离、重复/乱序事件、超时后重试、分页漏数、删除同步和权限撤销；用源端与目标端对账核验完整性，不能只看 HTTP 成功。",
    "FDE · 财务对账与票据",
    "对账",
    "确认订单、发票、回款和凭证的合法数据来源、会计期间、币种、含税口径和对账规则。票据识别结果须保留原件定位，遮蔽无关个人信息。",
    "先做只读对账，金额和舍入用十进制定点运算。对一对多、退款、冲红、跨期和手续费形成明确匹配规则；模糊匹配只生成待审候选。记账、开票、付款与税务判断交给授权财务人员。",
    "字段映射、对账规则、可复现差异明细、原始单据引用、复核队列和审计记录。未核对金额不能包装成已确认经营数据。",
    "测试退款/取消、重复关联、跨日时区、迟到数据、空值和行级越权；与签认报表对账，衡量指标差异、错误归因和查询成本。",
  ],
};

type CopyOccurrence = { readonly line: number; readonly text: string };

function listFiles(directory: string, filename: RegExp): string[] {
  return fs
    .readdirSync(directory, { withFileTypes: true })
    .flatMap((entry) => {
      const entryPath = path.join(directory, entry.name);
      if (entry.isDirectory()) return listFiles(entryPath, filename);
      return entry.isFile() && filename.test(entry.name) ? [entryPath] : [];
    })
    .sort();
}

function relativePath(file: string): string {
  return path.relative(repositoryRoot, file).split(path.sep).join("/");
}

function collectRendererCopy(file: string, source: string): CopyOccurrence[] {
  const sourceFile = ts.createSourceFile(
    file,
    source,
    ts.ScriptTarget.Latest,
    true,
  );
  const occurrences: CopyOccurrence[] = [];
  const visit = (node: ts.Node): void => {
    if (
      ts.isStringLiteralLike(node) ||
      ts.isTemplateHead(node) ||
      ts.isTemplateMiddle(node) ||
      ts.isTemplateTail(node) ||
      ts.isJsxText(node)
    ) {
      occurrences.push({
        line:
          sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile))
            .line + 1,
        text: node.text,
      });
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return occurrences;
}

function collectRustCopy(sourceText: string): CopyOccurrence[] {
  if (!/\p{Script=Han}|\\u\{/u.test(sourceText)) return [];
  const normalized = sourceText.replace(/\s+/g, " ");
  if (
    !forbiddenFragments.some((fragment) => normalized.includes(fragment)) &&
    !/\\(?:u\{|x[\da-f]{2}|[nrt]|\r?\n)/iu.test(sourceText)
  )
    return [];
  const source = stripRustTestItems(sourceText);
  const masked = maskRustCommentsAndStrings(source);
  const logs = masked.matchAll(
    /\b(?:log|tracing)\s*::\s*(?:trace|debug|info|warn|error|log|event)\s*!\s*([[({])/g,
  );
  const closeDelimiter: Readonly<Record<string, string>> = {
    "(": ")",
    "[": "]",
    "{": "}",
  };
  const stringStart = /(?:(?:[bc])?r(#*)|[bc]?)"/y;
  const occurrences: CopyOccurrence[] = [];
  let log = logs.next();
  let line = 1;
  for (let start = 0; start < source.length; ) {
    const logOpen = log.done ? -1 : log.value.index + log.value[0].length - 1;
    let end: number;
    if (start === logOpen && !log.done) {
      const open = log.value[1];
      end = skipBalancedRustDelimiter(
        source,
        start,
        open,
        closeDelimiter[open],
      );
      do {
        log = logs.next();
      } while (!log.done && log.value.index < end);
    } else {
      end = skipRustToken(source, start);
      stringStart.lastIndex = start;
      const opening = stringStart.exec(source);
      if (opening) {
        const hashes = opening[1];
        const body =
          hashes !== undefined
            ? source.slice(start + opening[0].length, end - hashes.length - 1)
            : source
                .slice(start + opening[0].length, end - 1)
                .replace(
                  /\\(?:u\{([\da-f_]+)\}|x([\da-f]{2})|\r?\n\s*|.)/gisu,
                  (
                    escape: string,
                    unicode: string | undefined,
                    ascii: string | undefined,
                  ) => {
                    const hex = unicode?.replace(/_/g, "") ?? ascii;
                    if (hex)
                      return String.fromCodePoint(Number.parseInt(hex, 16));
                    if (escape.includes("\n")) return "";
                    return escape === "\\n" ||
                      escape === "\\t" ||
                      escape === "\\r"
                      ? " "
                      : escape.slice(1);
                  },
                );
        if (/\p{Script=Han}/u.test(body))
          occurrences.push({ line, text: body });
      }
    }
    for (let index = start; index < end; index += 1) {
      if (source[index] === "\n") line += 1;
    }
    start = end;
  }
  return occurrences;
}

function inspectCopy(file: string, source: string): string[] {
  const manual = file.startsWith("docs/user-manual/");
  const renderer = file.startsWith("src/");
  const occurrences = file.endsWith(".rs")
    ? collectRustCopy(source)
    : manual
      ? Array.from(
          source.matchAll(/\S[^\r\n]*(?:\r?\n[^\S\r\n]*\S[^\r\n]*)*/g),
          (match) => ({
            line: source.slice(0, match.index).split("\n").length,
            text: match[0],
          }),
        )
      : file.endsWith(".html")
        ? source
            .split(/\r?\n/)
            .map((text, index) => ({ line: index + 1, text }))
        : collectRendererCopy(file, source);
  const fragments = renderer ? rendererFragments : forbiddenFragments;
  return occurrences.flatMap(({ line, text }) => {
    const normalized = text.replace(/\s+/g, " ").trim();
    if (allowedCopy[file]?.includes(normalized)) return [];
    const fragment =
      fragments.find((item) => normalized.includes(item)) ??
      (manual ? manualJargon.exec(normalized)?.[0] : undefined);
    return fragment
      ? [
          `${file}:${line} contains ${JSON.stringify(fragment)} in ${JSON.stringify(normalized)}`,
        ]
      : [];
  });
}

function inspectFile(file: string): string[] {
  return inspectCopy(relativePath(file), fs.readFileSync(file, "utf8"));
}

describe("FyAgent user-facing copy contract", () => {
  it(
    "checks forbidden and retired copy throughout the renderer",
    () => {
      const files = listFiles(rendererRoot, /\.(?:[cm]?[jt]s|[jt]sx|html)$/);
      const pageFamilies = new Set(
        files.map(relativePath).flatMap((file) => {
          const [, directory, family] = file.split("/");
          return directory === "pages" ? [family] : [];
        }),
      );
      expect([...pageFamilies].sort()).toEqual([
        "agents",
        "auth",
        "mcp",
        "memory",
        "models",
        "prompts",
        "sessions",
        "skills",
      ]);
      expect(files.flatMap(inspectFile)).toEqual([]);
    },
    repositoryScanTimeoutMs,
  );

  it(
    "checks production Rust strings",
    () => {
      const rustRoots = [
        path.join(repositoryRoot, "src-tauri/src"),
        path.join(repositoryRoot, "src-tauri/user-helper/src"),
      ];
      const files = rustRoots
        .flatMap((root) => listFiles(root, /\.rs$/))
        .filter(
          (file) =>
            !/(?:^|\/)(?:tests\/|tests\.rs$)|_tests\.rs$/.test(
              relativePath(file),
            ),
        );
      expect(files.flatMap(inspectFile)).toEqual([]);
    },
    repositoryScanTimeoutMs,
  );

  it(
    "checks public manuals in all supported manual languages",
    () => {
      const files = listFiles(
        path.join(repositoryRoot, "docs/user-manual"),
        /\.md$/,
      );
      for (const locale of ["en", "ja", "zh"]) {
        expect(
          files.some((file) =>
            relativePath(file).startsWith(`docs/user-manual/${locale}/`),
          ),
        ).toBe(true);
      }
      expect(files.flatMap(inspectFile)).toEqual([]);
    },
    repositoryScanTimeoutMs,
  );

  it("finds renderer violations in shared and widget copy, including JSX and templates", () => {
    const shared = "src/shared/features/example.tsx";
    const widget = "src/widgets/example.tsx";
    expect(
      inspectCopy(
        shared,
        'const label = <div title="目标读回失败">内容 digest：</div>;',
      ),
    ).toEqual([
      `${shared}:1 contains "读回" in "目标读回失败"`,
      `${shared}:1 contains "内容 digest" in "内容 digest："`,
    ]);
    expect(
      inspectCopy(widget, "const label = `正在读取已安装的 Skills ${query}`;"),
    ).toEqual([
      `${widget}:1 contains "正在读取已安装的 Skills" in "正在读取已安装的 Skills"`,
    ]);
  });

  it("permits the exact business tag and non-Chinese CLI flag without exempting the catalog", () => {
    const catalog = "src/pages/mcp/catalog.ts";
    expect(
      inspectCopy(
        catalog,
        'const tags = ["对账"]; const args = ["--projection"]; const status = "需要对账";',
      ),
    ).toEqual([`${catalog}:1 contains "对账" in "需要对账"`]);
    expect(
      inspectCopy("src/widgets/example.ts", 'const label = "对账";'),
    ).toEqual(['src/widgets/example.ts:1 contains "对账" in "对账"']);
    expect(
      inspectCopy(
        "src-tauri/src/services/skill/bulk_assignment.rs",
        'bail!("Skill 投影已被修改"); bail!("自动投影失败");',
      ),
    ).toEqual([
      'src-tauri/src/services/skill/bulk_assignment.rs:1 contains "投影" in "Skill 投影已被修改"',
      'src-tauri/src/services/skill/bulk_assignment.rs:1 contains "自动投影" in "自动投影失败"',
    ]);
  });

  it("finds ordinary, raw and escaped Rust strings but skips test items, comments and internal logs", () => {
    const file = "src-tauri/src/services/example.rs";
    const source = String.raw`// "读回"
/* nested /* comment */ "前像" */
#[cfg(test)] mod tests { fn fake() { panic!("读回"); } }
fn display() {
    log::warn!("权威回执 {}", format!("{}", "对账"));
    tracing /* reason */ :: debug! { note = r#"回读"# }
    let warning = "更新前像已保留";
    let heading = r##"# 会话投影"##;
    let result = "\u{8bfb}\u{56de}失败";
    let digest_label = "内容\x20digest";
    return Err(format!("乐观更新失败"));
}`;
    expect(inspectCopy(file, source)).toEqual([
      `${file}:7 contains "更新前像" in "更新前像已保留"`,
      `${file}:8 contains "会话投影" in "# 会话投影"`,
      `${file}:9 contains "读回" in "读回失败"`,
      `${file}:10 contains "内容 digest" in "内容 digest"`,
      `${file}:11 contains "乐观更新" in "乐观更新失败"`,
    ]);
  });

  it.each([
    ["zh", "| 目标读回 | 核对会话 |", "读回"],
    ["en", "Wait for authoritative readback.", "authoritative readback"],
    ["en", "Wait for authoritative read\nback.", "authoritative read back"],
    ["ja", "対象の読み戻しが完了します。", "読み戻し"],
    ["ja", "完了は保存状態の再読み取りで確認します。", "再読み取り"],
  ])("finds user-manual jargon in %s Markdown", (locale, text, fragment) => {
    const file = `docs/user-manual/${locale}/nested/example.md`;
    expect(inspectCopy(file, `# Guide\n\n${text}`)).toEqual([
      `${file}:3 contains ${JSON.stringify(fragment)} in ${JSON.stringify(text.replace(/\s+/g, " "))}`,
    ]);
  });
});
