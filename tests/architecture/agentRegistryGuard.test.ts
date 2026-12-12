import fs from "node:fs";
import path from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import {
  AGENT_CATALOG_IDS,
  AGENT_VARIANT_IDS,
  MCP_TARGET_IDS,
  MODEL_DIRECTORY_IDS,
  PRODUCT_DIRECTORY,
  PROMPT_APP_IDS,
} from "@/shared/features/directory";

const REPO_ROOT = path.resolve(process.cwd());
const SCANNED_ROOTS = [
  "src/pages",
  "src/widgets",
  "src/shared/features/controls",
] as const;
const KNOWN_AGENT_IDS: ReadonlySet<string> = new Set([
  ...AGENT_CATALOG_IDS,
  ...AGENT_VARIANT_IDS,
  ...MCP_TARGET_IDS,
  ...MODEL_DIRECTORY_IDS,
  ...PROMPT_APP_IDS,
]);
const QUERY_METHODS = new Set([
  "getQueryData",
  "setQueryData",
  "getQueriesData",
  "setQueriesData",
  "invalidateQueries",
  "cancelQueries",
  "removeQueries",
  "refetchQueries",
  "fetchQuery",
  "prefetchQuery",
  "ensureQueryData",
]);

function isBusinessComponentFile(relPath: string): boolean {
  const p = relPath.replace(/\\/gu, "/");
  return (
    /\.tsx?$/u.test(p) &&
    !p.endsWith(".d.ts") &&
    SCANNED_ROOTS.some((r) => p.startsWith(`${r}/`)) &&
    !/\.(?:test|spec|fixture|mock)\.tsx?$/iu.test(p) &&
    !/\/(?:__(?:tests|fixtures|mocks)__|fixtures?|mocks?|adapters?)\//iu.test(p)
  );
}

function listBusinessFiles(dir: string): string[] {
  return fs
    .readdirSync(dir, { withFileTypes: true })
    .flatMap((entry) => {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) return listBusinessFiles(full);
      const rel = path.relative(REPO_ROOT, full).replace(/\\/gu, "/");
      return isBusinessComponentFile(rel) ? [rel] : [];
    })
    .sort();
}

function unwrap(expr: ts.Expression): ts.Expression {
  let cur = expr;
  while (
    ts.isParenthesizedExpression(cur) ||
    ts.isAsExpression(cur) ||
    ts.isTypeAssertionExpression(cur) ||
    ts.isSatisfiesExpression(cur) ||
    ts.isNonNullExpression(cur)
  )
    cur = cur.expression;
  return cur;
}

export function auditAgentRegistrySource(
  relPath: string,
  sourceText: string,
): string[] {
  const posix = relPath.replace(/\\/gu, "/");
  if (!isBusinessComponentFile(posix)) return [];
  const sf = ts.createSourceFile(
    posix,
    sourceText,
    ts.ScriptTarget.Latest,
    true,
    posix.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  );
  const scopes: Array<Map<string, ts.Expression | null>> = [];
  const lookupConst = (name: string): ts.Expression | null => {
    for (let i = scopes.length - 1; i >= 0; i -= 1)
      if (scopes[i].has(name)) return scopes[i].get(name) ?? null;
    return null;
  };
  const propKey = (
    name: ts.PropertyName,
    seen = new Set<ts.Node>(),
  ): string | null => {
    if (ts.isIdentifier(name) || ts.isStringLiteralLike(name)) return name.text;
    const n = ts.isComputedPropertyName(name)
      ? deref(name.expression, seen)
      : null;
    return n && ts.isStringLiteralLike(n) ? n.text : null;
  };
  const deref = (
    expr: ts.Expression,
    seen = new Set<ts.Node>(),
  ): ts.Expression => {
    let cur = unwrap(expr);
    while (!seen.has(cur)) {
      if (ts.isIdentifier(cur)) {
        seen.add(cur);
        const init = lookupConst(cur.text);
        if (!init) break;
        cur = unwrap(init);
      } else if (
        ts.isPropertyAccessExpression(cur) ||
        ts.isElementAccessExpression(cur)
      ) {
        const base = deref(cur.expression, new Set(seen));
        const arg = ts.isElementAccessExpression(cur)
          ? deref(cur.argumentExpression, new Set(seen))
          : null;
        const key = ts.isPropertyAccessExpression(cur)
          ? cur.name.text
          : arg && ts.isStringLiteralLike(arg)
            ? arg.text
            : null;
        const hit =
          ts.isObjectLiteralExpression(base) && key
            ? base.properties.find(
                (p): p is ts.PropertyAssignment =>
                  ts.isPropertyAssignment(p) &&
                  propKey(p.name, new Set(seen)) === key,
              )
            : undefined;
        if (!hit) break;
        seen.add(cur);
        cur = unwrap(hit.initializer);
      } else break;
    }
    return cur;
  };
  const agentId = (expr: ts.Expression): string | null => {
    const n = deref(expr);
    return ts.isStringLiteralLike(n) && KNOWN_AGENT_IDS.has(n.text)
      ? n.text
      : null;
  };
  const itemIds = (expr: ts.Expression): string[] => {
    const direct = agentId(expr);
    if (direct) return [direct];
    const n = deref(expr);
    if (ts.isObjectLiteralExpression(n))
      return n.properties.flatMap((p) => {
        const k =
          ts.isPropertyAssignment(p) || ts.isShorthandPropertyAssignment(p)
            ? propKey(p.name)
            : null;
        const v = ts.isPropertyAssignment(p)
          ? agentId(p.initializer)
          : ts.isShorthandPropertyAssignment(p)
            ? agentId(p.name)
            : null;
        return [k && KNOWN_AGENT_IDS.has(k) ? k : null, v].filter(
          (x): x is string => Boolean(x),
        );
      });
    const tuple =
      ts.isArrayLiteralExpression(n) && n.elements.length === 2
        ? agentId(n.elements[0])
        : null;
    return tuple ? [tuple] : [];
  };
  const collectionIds = (
    expr: ts.Expression,
    seen = new Set<ts.Node>(),
  ): Set<string> => {
    const n = deref(expr, seen);
    if (seen.has(n)) return new Set();
    seen.add(n);
    const sub = (e: ts.Expression) => [...collectionIds(e, new Set(seen))];
    if (ts.isArrayLiteralExpression(n))
      return new Set(
        n.elements.flatMap((el) =>
          ts.isOmittedExpression(el)
            ? []
            : ts.isSpreadElement(el)
              ? sub(el.expression)
              : itemIds(el),
        ),
      );
    if (ts.isNewExpression(n) && n.arguments?.[0]) {
      const ctor = deref(n.expression, new Set(seen));
      return ts.isIdentifier(ctor) &&
        (ctor.text === "Set" || ctor.text === "Map")
        ? new Set(sub(n.arguments[0]))
        : new Set();
    }
    if (!ts.isCallExpression(n)) return new Set();
    const callee = unwrap(n.expression);
    if (!ts.isPropertyAccessExpression(callee)) return new Set();
    const [recv, m, arg0] = [
      deref(callee.expression, new Set(seen)),
      callee.name.text,
      n.arguments[0],
    ];
    if (ts.isIdentifier(recv) && recv.text === "Array")
      return new Set(
        m === "from" && arg0
          ? sub(arg0)
          : m === "of"
            ? n.arguments.flatMap((a) => itemIds(a))
            : [],
      );
    if (ts.isIdentifier(recv) && recv.text === "Object" && arg0) {
      if (m === "fromEntries") return new Set(sub(arg0));
      const obj = deref(arg0, new Set(seen));
      if (
        !ts.isObjectLiteralExpression(obj) ||
        !/^(?:keys|entries|values)$/u.test(m)
      )
        return new Set();
      return new Set(
        obj.properties.flatMap((p) => [
          ...(m !== "values" &&
          (ts.isPropertyAssignment(p) || ts.isShorthandPropertyAssignment(p)) &&
          KNOWN_AGENT_IDS.has(propKey(p.name) ?? "")
            ? [propKey(p.name)!]
            : []),
          ...(m !== "keys" && ts.isPropertyAssignment(p)
            ? itemIds(p.initializer)
            : []),
        ]),
      );
    }
    return m === "concat"
      ? new Set([
          ...sub(callee.expression),
          ...n.arguments.flatMap((a) => [...sub(a), ...itemIds(a)]),
        ])
      : new Set();
  };
  const isQueryKey = (node: ts.Node): boolean => {
    for (let cur: ts.Node = node; cur.parent; cur = cur.parent) {
      const p = cur.parent;
      if (
        ts.isPropertyAssignment(p) &&
        p.initializer === cur &&
        /^(?:queryKey|mutationKey)$/u.test(propKey(p.name) ?? "")
      )
        return true;
      if (ts.isCallExpression(p) && p.arguments[0] === cur) {
        const c = unwrap(p.expression);
        if (
          QUERY_METHODS.has(
            ts.isIdentifier(c)
              ? c.text
              : ts.isPropertyAccessExpression(c)
                ? c.name.text
                : "",
          )
        )
          return true;
      }
    }
    return false;
  };
  const violations: string[] = [];
  const visit = (node: ts.Node): void => {
    if (
      ts.isTypeNode(node) ||
      ts.isTypeAliasDeclaration(node) ||
      ts.isInterfaceDeclaration(node)
    )
      return;
    let pushed = false;
    if (ts.isFunctionLike(node)) {
      const frame = new Map<string, ts.Expression | null>();
      for (const p of node.parameters)
        if (ts.isIdentifier(p.name)) frame.set(p.name.text, null);
      scopes.push(frame);
      pushed = true;
    } else if (
      ts.isSourceFile(node) ||
      ts.isBlock(node) ||
      ts.isModuleBlock(node) ||
      ts.isCaseClause(node) ||
      ts.isDefaultClause(node)
    ) {
      const frame = new Map<string, ts.Expression | null>();
      for (const s of node.statements)
        if (ts.isVariableStatement(s)) {
          const isConst = Boolean(s.declarationList.flags & ts.NodeFlags.Const);
          for (const d of s.declarationList.declarations)
            if (ts.isIdentifier(d.name))
              frame.set(d.name.text, isConst ? (d.initializer ?? null) : null);
        }
      scopes.push(frame);
      pushed = true;
    }
    if (
      (ts.isArrayLiteralExpression(node) ||
        ts.isNewExpression(node) ||
        ts.isCallExpression(node)) &&
      !isQueryKey(node)
    ) {
      const ids = [...collectionIds(node)].sort();
      if (ids.length >= 2) {
        violations.push(
          `${posix}:${sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1} hardcoded agent roster [${ids.join(", ")}]`,
        );
        if (pushed) scopes.pop();
        return;
      }
    }
    ts.forEachChild(node, visit);
    if (pushed) scopes.pop();
  };
  visit(sf);
  return violations;
}

describe("#504 AC-1 business component hardcoded agent roster AST guard", () => {
  it("flags inline negative cases and excludes fixtures, adapters, query keys, types, and single IDs", () => {
    const negatives: ReadonlyArray<[string, string]> = [
      [
        "src/pages/agents/Direct.tsx",
        'export const list = ["codex", "claude-code", "opencode"];',
      ],
      [
        "src/widgets/app-shell/AsConst.tsx",
        'export const list = ["qoderwork", "workbuddy"] as const;',
      ],
      [
        "src/shared/features/controls/Satisfies.tsx",
        'export const list = (["codex", "grokbuild"] as const) satisfies readonly string[];',
      ],
      [
        "src/pages/mcp/ObjectEntries.tsx",
        'export const opts = [{ id: "codex", label: "Codex" }, { id: "claude", label: "Claude" }];',
      ],
      [
        "src/pages/models/ObjectKeys.tsx",
        'const m = { codex: "Codex", opencode: "OpenCode" }; export const ids = Object.keys(m);',
      ],
      [
        "src/pages/agents/SetRoster.tsx",
        'export const s = new Set(["qoderwork", "trae-work", "workbuddy"]);',
      ],
      [
        "src/pages/prompts/AliasRoster.tsx",
        'const A = "codex"; const B = { second: "omp" }; const p = [A]; export const all = [...p, B.second];',
      ],
    ];
    for (const [file, code] of negatives)
      expect(auditAgentRegistrySource(file, code), file).not.toEqual([]);

    const positives: ReadonlyArray<[string, string]> = [
      [
        "src/pages/agents/__fixtures__/roster.ts",
        'export const fixture = ["codex", "claude-code"];',
      ],
      [
        "src/pages/agents/Page.test.tsx",
        'export const testTargets = ["codex", "claude-code"];',
      ],
      [
        "src/shared/platform/tauri/feature-ports/agents.ts",
        'export const adapter = ["codex", "claude-code"];',
      ],
      [
        "src/shared/features/directory.ts",
        'export const owner = ["codex", "claude-code"];',
      ],
      [
        "src/pages/sessions/QueryKey.tsx",
        'export const q = { queryKey: ["sessions", "codex", "claude-code"] as const };',
      ],
      [
        "src/widgets/app-shell/QueryCache.tsx",
        'export const run = (qc: { invalidateQueries: (x: unknown) => void }) => qc.invalidateQueries(["fyagent", "codex", "opencode"]);',
      ],
      [
        "src/pages/models/TypesOnly.tsx",
        'export type Union = "codex" | "claude-code"; export type Pair = ["codex", "opencode"];',
      ],
      [
        "src/shared/features/controls/SingleAndRegistry.tsx",
        'import { MCP_TARGET_IDS, PRODUCT_DIRECTORY } from "@/shared/features/directory"; export const one = "codex"; export const fallback = ["claude"]; export const tabs = ["installed", "discovery"] as const; export const set = new Set(MCP_TARGET_IDS); export const names = PRODUCT_DIRECTORY.map((e) => e.displayName);',
      ],
    ];
    for (const [file, code] of positives)
      expect(auditAgentRegistrySource(file, code), file).toEqual([]);
  });

  it("scans non-empty business component files across all target roots with zero hardcoded rosters", () => {
    expect(KNOWN_AGENT_IDS.size).toBeGreaterThanOrEqual(
      PRODUCT_DIRECTORY.length,
    );
    const filesByRoot = SCANNED_ROOTS.map((root) =>
      listBusinessFiles(path.join(REPO_ROOT, root)),
    );
    for (const [i, root] of SCANNED_ROOTS.entries())
      expect(filesByRoot[i].length, `${root} coverage`).toBeGreaterThan(0);
    const violations = filesByRoot
      .flat()
      .flatMap((rel) =>
        auditAgentRegistrySource(
          rel,
          fs.readFileSync(path.join(REPO_ROOT, rel), "utf8"),
        ),
      );
    expect(violations).toEqual([]);
  });
});
