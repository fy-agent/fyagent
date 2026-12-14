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
  for (;;) {
    if (
      ts.isParenthesizedExpression(cur) ||
      ts.isAsExpression(cur) ||
      ts.isTypeAssertionExpression(cur) ||
      ts.isSatisfiesExpression(cur) ||
      ts.isNonNullExpression(cur)
    ) {
      cur = cur.expression;
      continue;
    }
    if (
      ts.isCallExpression(cur) &&
      cur.arguments.length === 1 &&
      !ts.isSpreadElement(cur.arguments[0])
    ) {
      const callee = unwrap(cur.expression);
      if (
        ts.isPropertyAccessExpression(callee) &&
        ts.isIdentifier(callee.expression) &&
        callee.expression.text === "Object" &&
        /^(?:freeze|seal)$/u.test(callee.name.text)
      ) {
        cur = cur.arguments[0];
        continue;
      }
    }
    return cur;
  }
}

function isBooleanLiteral(expr: ts.Expression): boolean {
  const n = unwrap(expr);
  return (
    n.kind === ts.SyntaxKind.TrueKeyword ||
    n.kind === ts.SyntaxKind.FalseKeyword
  );
}

function singleBooleanReturn(stmt: ts.Statement): boolean | null {
  if (ts.isReturnStatement(stmt) && stmt.expression) {
    const n = unwrap(stmt.expression);
    if (n.kind === ts.SyntaxKind.TrueKeyword) return true;
    if (n.kind === ts.SyntaxKind.FalseKeyword) return false;
    return null;
  }
  if (ts.isBlock(stmt) && stmt.statements.length === 1)
    return singleBooleanReturn(stmt.statements[0]);
  return null;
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
  type VarRoster = {
    decl: ts.VariableDeclaration;
    ids: Set<string>;
    reported: boolean;
  };
  type ScopeFrame = {
    consts: Map<string, ts.Expression | null>;
    rosters: Map<string, VarRoster | null>;
  };
  const scopeByNode = new Map<ts.Node, ScopeFrame>();
  const lookupConst = (ident: ts.Identifier): ts.Expression | null => {
    for (let cur: ts.Node | undefined = ident.parent; cur; cur = cur.parent) {
      const frame = scopeByNode.get(cur);
      if (frame?.consts.has(ident.text))
        return frame.consts.get(ident.text) ?? null;
    }
    return null;
  };
  const lookupVarRoster = (ident: ts.Identifier): VarRoster | null => {
    for (let cur: ts.Node | undefined = ident.parent; cur; cur = cur.parent) {
      const frame = scopeByNode.get(cur);
      if (frame?.rosters.has(ident.text))
        return frame.rosters.get(ident.text) ?? null;
    }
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
        const init = lookupConst(cur);
        if (!init) break;
        cur = unwrap(init);
      } else if (
        ts.isPropertyAccessExpression(cur) ||
        ts.isElementAccessExpression(cur)
      ) {
        seen.add(cur);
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
  const objectPropIds = (
    obj: ts.ObjectLiteralExpression,
    mode: "keys" | "values" | "entries",
    seen = new Set<ts.Node>(),
  ): string[] => {
    if (seen.has(obj)) return [];
    seen.add(obj);
    return obj.properties.flatMap((p) => {
      if (ts.isSpreadAssignment(p)) {
        const spread = deref(p.expression, new Set(seen));
        return ts.isObjectLiteralExpression(spread)
          ? objectPropIds(spread, mode, new Set(seen))
          : [];
      }
      if (ts.isPropertyAssignment(p)) {
        const k = propKey(p.name, new Set(seen));
        return [
          ...(mode !== "values" && k && KNOWN_AGENT_IDS.has(k) ? [k] : []),
          ...(mode !== "keys" ? itemIds(p.initializer, new Set(seen)) : []),
        ];
      }
      if (ts.isShorthandPropertyAssignment(p)) {
        const k = propKey(p.name, new Set(seen));
        const v = agentId(p.name);
        return [
          ...(mode !== "values" && k && KNOWN_AGENT_IDS.has(k) ? [k] : []),
          ...(mode !== "keys" && v ? [v] : []),
        ];
      }
      return [];
    });
  };
  const booleanMapAllowlistIds = (
    obj: ts.ObjectLiteralExpression,
    seen = new Set<ts.Node>(),
  ): string[] => {
    if (seen.has(obj)) return [];
    seen.add(obj);
    const ids = new Set<string>();
    for (const p of obj.properties) {
      if (ts.isSpreadAssignment(p)) {
        const spread = deref(p.expression, new Set(seen));
        if (ts.isObjectLiteralExpression(spread))
          for (const id of booleanMapAllowlistIds(spread, new Set(seen)))
            ids.add(id);
        continue;
      }
      if (ts.isShorthandPropertyAssignment(p)) {
        const k = propKey(p.name, new Set(seen));
        if (k && KNOWN_AGENT_IDS.has(k)) return [];
        continue;
      }
      if (!ts.isPropertyAssignment(p)) continue;
      const k = propKey(p.name, new Set(seen));
      if (!k || !KNOWN_AGENT_IDS.has(k)) continue;
      if (!isBooleanLiteral(p.initializer)) return [];
      ids.add(k);
    }
    return [...ids].sort();
  };
  const itemIds = (
    expr: ts.Expression,
    seen = new Set<ts.Node>(),
  ): string[] => {
    const direct = agentId(expr);
    if (direct) return [direct];
    const n = deref(expr, new Set(seen));
    if (seen.has(n)) return [];
    if (ts.isObjectLiteralExpression(n))
      return objectPropIds(n, "entries", new Set(seen));
    seen.add(n);
    if (ts.isConditionalExpression(n))
      return [
        ...itemIds(n.whenTrue, new Set(seen)),
        ...itemIds(n.whenFalse, new Set(seen)),
      ];
    if (ts.isBinaryExpression(n)) {
      const op = n.operatorToken.kind;
      if (
        op === ts.SyntaxKind.BarBarToken ||
        op === ts.SyntaxKind.QuestionQuestionToken
      )
        return [
          ...itemIds(n.left, new Set(seen)),
          ...itemIds(n.right, new Set(seen)),
        ];
      if (op === ts.SyntaxKind.AmpersandAmpersandToken)
        return itemIds(n.right, new Set(seen));
    }
    if (ts.isArrayLiteralExpression(n) && n.elements.length >= 1) {
      const first = n.elements[0];
      if (ts.isOmittedExpression(first)) return [];
      return ts.isSpreadElement(first)
        ? [...collectionIds(first.expression, new Set(seen))]
        : itemIds(first, new Set(seen));
    }
    return [];
  };
  const collectionIds = (
    expr: ts.Expression,
    seen = new Set<ts.Node>(),
  ): Set<string> => {
    const raw = unwrap(expr);
    const rosterIds =
      ts.isIdentifier(raw) && !seen.has(raw)
        ? [...(lookupVarRoster(raw)?.ids ?? [])]
        : [];
    const n = deref(expr, seen);
    if (seen.has(n)) return new Set(rosterIds);
    seen.add(n);
    const sub = (e: ts.Expression) => [...collectionIds(e, new Set(seen))];
    const withRoster = (extra: Iterable<string>) =>
      new Set([...rosterIds, ...extra]);
    if (ts.isIdentifier(n)) return new Set(rosterIds);
    if (ts.isConditionalExpression(n))
      return withRoster([...sub(n.whenTrue), ...sub(n.whenFalse)]);
    if (ts.isBinaryExpression(n)) {
      const op = n.operatorToken.kind;
      if (
        op === ts.SyntaxKind.BarBarToken ||
        op === ts.SyntaxKind.QuestionQuestionToken
      )
        return withRoster([...sub(n.left), ...sub(n.right)]);
      if (op === ts.SyntaxKind.AmpersandAmpersandToken)
        return withRoster(sub(n.right));
      return new Set(rosterIds);
    }
    if (ts.isArrayLiteralExpression(n))
      return withRoster(
        n.elements.flatMap((el) =>
          ts.isOmittedExpression(el)
            ? []
            : ts.isSpreadElement(el)
              ? sub(el.expression)
              : itemIds(el, new Set(seen)),
        ),
      );
    if (ts.isNewExpression(n) && n.arguments?.[0]) {
      const ctor = deref(n.expression, new Set(seen));
      return ts.isIdentifier(ctor) &&
        (ctor.text === "Set" || ctor.text === "Map")
        ? withRoster(sub(n.arguments[0]))
        : new Set(rosterIds);
    }
    if (!ts.isCallExpression(n)) return new Set(rosterIds);
    const callee = unwrap(n.expression);
    if (!ts.isPropertyAccessExpression(callee)) return new Set(rosterIds);
    const [recv, m, arg0] = [
      deref(callee.expression, new Set(seen)),
      callee.name.text,
      n.arguments[0],
    ];
    if (ts.isIdentifier(recv) && recv.text === "Array")
      return withRoster(
        m === "from" && arg0
          ? sub(arg0)
          : m === "of"
            ? n.arguments.flatMap((a) =>
                ts.isSpreadElement(a)
                  ? sub(a.expression)
                  : itemIds(a, new Set(seen)),
              )
            : [],
      );
    if (ts.isIdentifier(recv) && recv.text === "Object" && arg0) {
      if (m === "fromEntries") return withRoster(sub(arg0));
      const obj = deref(arg0, new Set(seen));
      if (!ts.isObjectLiteralExpression(obj)) return new Set(rosterIds);
      if (m === "hasOwn")
        return withRoster(objectPropIds(obj, "keys", new Set(seen)));
      if (m === "keys" || m === "entries" || m === "values")
        return withRoster(objectPropIds(obj, m, new Set(seen)));
      return new Set(rosterIds);
    }
    if (m === "concat")
      return withRoster([
        ...sub(callee.expression),
        ...n.arguments.flatMap((a) =>
          ts.isSpreadElement(a)
            ? sub(a.expression)
            : [...sub(a), ...itemIds(a, new Set(seen))],
        ),
      ]);
    if (m === "push" || m === "unshift" || m === "add")
      return withRoster([
        ...sub(callee.expression),
        ...n.arguments.flatMap((a) =>
          ts.isSpreadElement(a) ? sub(a.expression) : itemIds(a, new Set(seen)),
        ),
      ]);
    if (m === "set" && arg0 && !ts.isSpreadElement(arg0))
      return withRoster([
        ...sub(callee.expression),
        ...itemIds(arg0, new Set(seen)),
      ]);
    if (m === "flat") {
      if (ts.isArrayLiteralExpression(recv))
        return withRoster(
          recv.elements.flatMap((el) =>
            ts.isOmittedExpression(el)
              ? []
              : ts.isSpreadElement(el)
                ? sub(el.expression)
                : [...sub(el), ...itemIds(el, new Set(seen))],
          ),
        );
      return withRoster(sub(callee.expression));
    }
    if (
      m === "slice" ||
      m === "filter" ||
      m === "toSorted" ||
      m === "toReversed" ||
      m === "reverse"
    )
      return withRoster(sub(callee.expression));
    return new Set(rosterIds);
  };
  const matchAgentComparison = (
    expr: ts.Expression,
    kind: "eq" | "neq",
  ): { subject: string; id: string } | null => {
    const n = unwrap(expr);
    if (!ts.isBinaryExpression(n)) return null;
    const op = n.operatorToken.kind;
    const matches =
      kind === "eq"
        ? op === ts.SyntaxKind.EqualsEqualsEqualsToken ||
          op === ts.SyntaxKind.EqualsEqualsToken
        : op === ts.SyntaxKind.ExclamationEqualsEqualsToken ||
          op === ts.SyntaxKind.ExclamationEqualsToken;
    if (!matches) return null;
    const leftId = agentId(n.left);
    const rightId = agentId(n.right);
    if (Boolean(leftId) === Boolean(rightId)) return null;
    const id = leftId ?? rightId!;
    const subjectExpr = unwrap(leftId ? n.right : n.left);
    return {
      subject: subjectExpr.getText(sf).replace(/\s+/gu, ""),
      id,
    };
  };
  const collectLogicalBranchIds = (node: ts.BinaryExpression): string[] => {
    const op = node.operatorToken.kind;
    if (
      op !== ts.SyntaxKind.BarBarToken &&
      op !== ts.SyntaxKind.AmpersandAmpersandToken
    )
      return [];
    const kind = op === ts.SyntaxKind.BarBarToken ? "eq" : "neq";
    const bySubject = new Map<string, Set<string>>();
    const collect = (expr: ts.Expression): void => {
      const n = unwrap(expr);
      if (ts.isBinaryExpression(n) && n.operatorToken.kind === op) {
        collect(n.left);
        collect(n.right);
        return;
      }
      const hit = matchAgentComparison(n, kind);
      if (!hit) return;
      const set = bySubject.get(hit.subject) ?? new Set<string>();
      set.add(hit.id);
      bySubject.set(hit.subject, set);
    };
    collect(node);
    let best: string[] = [];
    for (const ids of bySubject.values())
      if (ids.size >= 2 && ids.size > best.length) best = [...ids].sort();
    return best;
  };
  const isBooleanWhitelistContext = (node: ts.BinaryExpression): boolean => {
    let cur: ts.Node = node;
    while (cur.parent) {
      const p = cur.parent;
      if (
        ts.isParenthesizedExpression(p) ||
        (ts.isPrefixUnaryExpression(p) &&
          p.operator === ts.SyntaxKind.ExclamationToken) ||
        (ts.isBinaryExpression(p) &&
          (p.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken ||
            p.operatorToken.kind === ts.SyntaxKind.BarBarToken))
      ) {
        cur = p;
        continue;
      }
      if (ts.isArrowFunction(p) && p.body === cur) return true;
      if (ts.isReturnStatement(p) && p.expression === cur) return true;
      if (ts.isVariableDeclaration(p) && p.initializer === cur) return true;
      if (
        ts.isIfStatement(p) &&
        p.expression === cur &&
        singleBooleanReturn(p.thenStatement) !== null
      )
        return true;
      if (
        ts.isConditionalExpression(p) &&
        p.condition === cur &&
        isBooleanLiteral(p.whenTrue) &&
        isBooleanLiteral(p.whenFalse)
      )
        return true;
      return false;
    }
    return false;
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
  const report = (node: ts.Node, ids: readonly string[]): void => {
    violations.push(
      `${posix}:${sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1} hardcoded agent roster [${ids.join(", ")}]`,
    );
  };
  const visit = (node: ts.Node): void => {
    if (
      ts.isTypeNode(node) ||
      ts.isTypeAliasDeclaration(node) ||
      ts.isInterfaceDeclaration(node)
    )
      return;
    let pushed = false;
    let currentFrame: ScopeFrame | null = null;
    if (ts.isFunctionLike(node)) {
      currentFrame = { consts: new Map(), rosters: new Map() };
      for (const p of node.parameters)
        if (ts.isIdentifier(p.name)) {
          currentFrame.consts.set(p.name.text, null);
          currentFrame.rosters.set(p.name.text, null);
        }
      scopeByNode.set(node, currentFrame);
      pushed = true;
    } else if (
      ts.isSourceFile(node) ||
      ts.isBlock(node) ||
      ts.isModuleBlock(node) ||
      ts.isCaseClause(node) ||
      ts.isDefaultClause(node)
    ) {
      currentFrame = { consts: new Map(), rosters: new Map() };
      for (const s of node.statements)
        if (ts.isVariableStatement(s)) {
          const isConst = Boolean(s.declarationList.flags & ts.NodeFlags.Const);
          for (const d of s.declarationList.declarations)
            if (ts.isIdentifier(d.name)) {
              currentFrame.consts.set(
                d.name.text,
                isConst ? (d.initializer ?? null) : null,
              );
              currentFrame.rosters.set(d.name.text, {
                decl: d,
                ids: new Set(),
                reported: false,
              });
            }
        }
      scopeByNode.set(node, currentFrame);
      pushed = true;
      for (const entry of currentFrame.rosters.values()) {
        if (!entry?.decl.initializer) continue;
        const initIds = collectionIds(entry.decl.initializer);
        for (const id of initIds) entry.ids.add(id);
        if (initIds.size >= 2) entry.reported = true;
      }
      // Flag sibling boolean-returning if-guards comparing the same subject against >= 2 agent IDs
      const siblingIfGuards = new Map<
        string,
        { node: ts.IfStatement; ids: Set<string> }
      >();
      for (const s of node.statements) {
        if (!ts.isIfStatement(s) || s.elseStatement) continue;
        const ret = singleBooleanReturn(s.thenStatement);
        if (ret === null) continue;
        const hit = matchAgentComparison(s.expression, "eq");
        if (!hit) continue;
        const key = `${hit.subject}::${String(ret)}`;
        const bucket = siblingIfGuards.get(key) ?? { node: s, ids: new Set() };
        bucket.ids.add(hit.id);
        siblingIfGuards.set(key, bucket);
      }
      for (const bucket of siblingIfGuards.values())
        if (bucket.ids.size >= 2) report(bucket.node, [...bucket.ids].sort());
    }
    const finishScope = (): void => {
      if (!pushed) return;
      if (currentFrame)
        for (const entry of currentFrame.rosters.values())
          if (entry && !entry.reported && entry.ids.size >= 2)
            report(entry.decl, [...entry.ids].sort());
      scopeByNode.delete(node);
    };
    // Track statement-level mutations and reassignments of local named arrays/Sets/Maps
    let mutatedEntry: VarRoster | null = null;
    if (ts.isCallExpression(node)) {
      const callee = unwrap(node.expression);
      if (
        ts.isPropertyAccessExpression(callee) &&
        ts.isIdentifier(callee.expression)
      ) {
        const entry = lookupVarRoster(callee.expression);
        const m = callee.name.text;
        if (entry && (m === "push" || m === "unshift" || m === "add")) {
          const added = node.arguments.flatMap((a) =>
            ts.isSpreadElement(a)
              ? [...collectionIds(a.expression)]
              : itemIds(a),
          );
          for (const id of added) entry.ids.add(id);
          mutatedEntry = entry;
        } else if (
          entry &&
          m === "set" &&
          node.arguments[0] &&
          !ts.isSpreadElement(node.arguments[0])
        ) {
          for (const id of itemIds(node.arguments[0])) entry.ids.add(id);
          mutatedEntry = entry;
        }
      }
    } else if (
      ts.isBinaryExpression(node) &&
      node.operatorToken.kind === ts.SyntaxKind.EqualsToken &&
      ts.isIdentifier(node.left)
    ) {
      const entry = lookupVarRoster(node.left);
      if (entry) {
        const assigned = collectionIds(node.right);
        for (const id of assigned) entry.ids.add(id);
        const rhs = unwrap(node.right);
        if (
          assigned.size >= 2 &&
          (ts.isArrayLiteralExpression(rhs) ||
            ts.isNewExpression(rhs) ||
            ts.isCallExpression(rhs) ||
            ts.isConditionalExpression(rhs))
        )
          entry.reported = true;
      }
    }
    if (
      (ts.isArrayLiteralExpression(node) ||
        ts.isNewExpression(node) ||
        ts.isCallExpression(node) ||
        ts.isConditionalExpression(node)) &&
      !isQueryKey(node)
    ) {
      const ids = [...collectionIds(node)].sort();
      if (ids.length >= 2) {
        report(node, ids);
        if (mutatedEntry) mutatedEntry.reported = true;
        finishScope();
        return;
      }
    }
    if (ts.isObjectLiteralExpression(node) && !isQueryKey(node)) {
      const ids = booleanMapAllowlistIds(node);
      if (ids.length >= 2) {
        report(node, ids);
        finishScope();
        return;
      }
    }
    if (ts.isBinaryExpression(node) && !isQueryKey(node)) {
      if (node.operatorToken.kind === ts.SyntaxKind.InKeyword) {
        const obj = deref(node.right);
        if (ts.isObjectLiteralExpression(obj)) {
          const ids = [...new Set(objectPropIds(obj, "keys"))].sort();
          if (ids.length >= 2) {
            report(node, ids);
            finishScope();
            return;
          }
        }
      } else if (
        (node.operatorToken.kind === ts.SyntaxKind.BarBarToken ||
          node.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken) &&
        !(
          node.parent &&
          ts.isBinaryExpression(node.parent) &&
          node.parent.operatorToken.kind === node.operatorToken.kind
        ) &&
        isBooleanWhitelistContext(node)
      ) {
        const ids = collectLogicalBranchIds(node);
        if (ids.length >= 2) {
          report(node, ids);
          finishScope();
          return;
        }
      }
    }
    if (
      ts.isIfStatement(node) &&
      !(
        node.parent &&
        ts.isIfStatement(node.parent) &&
        node.parent.elseStatement === node
      )
    ) {
      const byKey = new Map<string, Set<string>>();
      for (
        let cur: ts.Statement | undefined = node;
        cur && ts.isIfStatement(cur);
        cur = cur.elseStatement
      ) {
        const ret = singleBooleanReturn(cur.thenStatement);
        if (ret === null) continue;
        const hit = matchAgentComparison(cur.expression, "eq");
        if (!hit) continue;
        const key = `${hit.subject}::${String(ret)}`;
        const set = byKey.get(key) ?? new Set<string>();
        set.add(hit.id);
        byKey.set(key, set);
      }
      for (const ids of byKey.values()) {
        if (ids.size >= 2) {
          report(node, [...ids].sort());
          finishScope();
          return;
        }
      }
    }
    if (ts.isSwitchStatement(node)) {
      const byBool = new Map<boolean, Set<string>>();
      let pending: string[] = [];
      for (const clause of node.caseBlock.clauses) {
        if (!ts.isCaseClause(clause)) {
          pending = [];
          continue;
        }
        const id = agentId(clause.expression);
        if (id) pending.push(id);
        if (clause.statements.length === 0) continue;
        const ret =
          clause.statements.length === 1
            ? singleBooleanReturn(clause.statements[0])
            : null;
        if (ret !== null) {
          const set = byBool.get(ret) ?? new Set<string>();
          for (const item of pending) set.add(item);
          byBool.set(ret, set);
        }
        pending = [];
      }
      for (const ids of byBool.values()) {
        if (ids.size >= 2) {
          report(node, [...ids].sort());
          finishScope();
          return;
        }
      }
    }
    ts.forEachChild(node, visit);
    finishScope();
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
      [
        "src/pages/agents/FreezeSatisfies.tsx",
        'const BASE = Object.freeze(["codex"] as const satisfies readonly string[]); export const targets = [...BASE, "claude-code"];',
      ],
      [
        "src/pages/models/FreezeObjectKeys.tsx",
        'const LABELS = Object.freeze({ codex: "Codex", opencode: "OpenCode" } as const satisfies Record<string, string>); export const ids = Object.keys(LABELS);',
      ],
      [
        "src/pages/agents/BooleanMapAllowlist.tsx",
        'const ALLOWED = { codex: true, "claude-code": true } as const satisfies Partial<Record<string, boolean>>; export const canUse = (id: string) => Boolean(ALLOWED[id as keyof typeof ALLOWED]);',
      ],
      [
        "src/pages/agents/InOperatorAllowlist.tsx",
        'const SUPPORTED = { qoderwork: "QoderWork", "trae-work": "TRAE Work" } as const; export const isOfficial = (id: string) => id in SUPPORTED;',
      ],
      [
        "src/pages/agents/HasOwnAllowlist.tsx",
        'const SUPPORTED = { codex: "Codex", opencode: "OpenCode" } as const; export const hasTarget = (id: string) => Object.hasOwn(SUPPORTED, id);',
      ],
      [
        "src/pages/mcp/NestedFlatRoster.tsx",
        'const GROUPS = [["codex"], ["claude-code"]] as const satisfies readonly (readonly string[])[]; export const targets = GROUPS.flat();',
      ],
      [
        "src/pages/models/ShorthandObjectValues.tsx",
        'const primary = "codex" as const; const secondary = "opencode" satisfies string; export const ids = Object.values({ primary, secondary });',
      ],
      [
        "src/pages/mcp/SpreadOptionRoster.tsx",
        'const FIRST = { id: "codex" } as const; export const opts = [{ ...FIRST }, { id: "claude-code" }] as const satisfies readonly { id: string }[];',
      ],
      [
        "src/pages/agents/SetChainedAdd.tsx",
        'export const OFFICIAL_SET = new Set<string>().add("qoderwork").add("trae-work");',
      ],
      [
        "src/pages/agents/SetImperativeAdd.tsx",
        'export function getAllowedSet() { const allowed = new Set<string>(); allowed.add("codex"); allowed.add("claude-code"); return allowed; }',
      ],
      [
        "src/pages/agents/LocalArrayPush.tsx",
        'export function getTargets() { const targets: string[] = []; targets.push("codex"); targets.push("claude-code"); return targets; }',
      ],
      [
        "src/pages/agents/LocalArrayMultiPush.tsx",
        'export function getTargets() { const targets: string[] = []; targets.push("codex", "opencode"); return targets; }',
      ],
      [
        "src/pages/agents/LocalLetReassign.tsx",
        'export function getTargets(includeWorkbuddy: boolean) { let targets: string[] = ["codex"]; if (includeWorkbuddy) { targets = [...targets, "workbuddy"]; } return targets; }',
      ],
      [
        "src/pages/agents/LocalLetBranchAssign.tsx",
        'export function getTargets(domestic: boolean) { let targets: string[]; if (domestic) { targets = ["qoderwork"]; } else { targets = ["codex"]; } return targets; }',
      ],
      [
        "src/pages/agents/LocalArraySliceSpread.tsx",
        'const BASE = ["codex"] as const; export const all = [...BASE.slice(), "claude-code"];',
      ],
      [
        "src/pages/agents/LocalMapSet.tsx",
        'export function getTargetMap() { const m = new Map<string, string>(); m.set("codex", "Codex"); m.set("opencode", "OpenCode"); return m; }',
      ],
      [
        "src/pages/agents/ConditionalSpreadRoster.tsx",
        'export const getTargets = (includeClaude: boolean) => ["codex", ...(includeClaude ? ["claude-code"] : [])];',
      ],
      [
        "src/pages/agents/ConditionalElementRoster.tsx",
        'export const getTargets = (preferOpenCode: boolean) => ["codex", preferOpenCode ? "opencode" : "claude-code"];',
      ],
      [
        "src/pages/agents/ConditionalBranchArray.tsx",
        'export const getTargets = (domestic: boolean) => domestic ? (["qoderwork"] as const) : (["codex"] as const);',
      ],
      [
        "src/pages/agents/ConditionalPushRoster.tsx",
        'export function getTargets(includeWorkbuddy: boolean) { const targets: string[] = ["codex"]; if (includeWorkbuddy) { targets.push("workbuddy"); } return targets; }',
      ],
      [
        "src/pages/agents/FilterOrAllowlist.tsx",
        'export const filterSupported = (entries: readonly { agentId: string }[]) => entries.filter((entry) => entry.agentId === "codex" || entry.agentId === "claude-code");',
      ],
      [
        "src/pages/agents/FilterAndDenylist.tsx",
        'export const filterConfigurable = (entries: readonly { agentId: string }[]) => entries.filter((entry) => entry.agentId !== "qoderwork" && entry.agentId !== "trae-work");',
      ],
      [
        "src/pages/agents/IfOrBooleanAllowlist.tsx",
        'export function isOfficialOnly(id: string): boolean { if (id === "qoderwork" || id === "trae-work") return true; return false; }',
      ],
      [
        "src/pages/agents/IfElseIfBooleanAllowlist.tsx",
        'export function isOfficialOnly(id: string): boolean { if (id === "qoderwork") return true; else if (id === "trae-work") return true; return false; }',
      ],
      [
        "src/pages/agents/SwitchBooleanAllowlist.tsx",
        'export function isOfficialOnly(id: string): boolean { switch (id) { case "qoderwork": case "trae-work": return true; default: return false; } }',
      ],
      [
        "src/pages/agents/SiblingIfBooleanAllowlist.tsx",
        'export function isOfficialOnly(id: string): boolean { if (id === "qoderwork") return true; if (id === "trae-work") return true; return false; }',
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
        "src/pages/sessions/QueryKeySatisfies.tsx",
        'export const q = { queryKey: (["sessions", "codex", "claude-code"] as const) satisfies readonly string[] };',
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
      [
        "src/pages/agents/SingleIdBranches.tsx",
        'const ONLY = (["workbuddy"] as const) satisfies readonly string[]; export function check(id: string, extra: boolean) { const s = new Set<string>(); s.add("workbuddy"); const list: string[] = []; if (extra) list.push("workbuddy"); switch (id) { case "workbuddy": return ONLY.includes(id) || s.has(id) || list.includes(id); default: return false; } } export const fallback = (flag: boolean) => flag ? (["codex"] as const) : ([] as const); export function Badge({ id }: { id: string }) { return <button disabled={id === "workbuddy"}>ok</button>; }',
      ],
      [
        "src/pages/agents/NonSoftwareOptions.tsx",
        'const MODES = (["installed", "installable", "pending"] as const) satisfies readonly string[]; const s = new Set<string>().add("light").add("dark"); const allowed = { office: true, coding: true } as const; export const ok = (m: string) => m === "installed" || m === "pending" || m in allowed || s.has(m) || MODES.includes(m); export function isTerminal(stage: string): boolean { switch (stage) { case "verified": case "failed": return true; default: return false; } }',
      ],
      [
        "src/pages/agents/DirectoryProjectionFlow.tsx",
        'import { AGENT_DISPLAY_ORDER, MCP_TARGET_IDS, PRODUCT_DIRECTORY } from "@/shared/features/directory"; export const primary = PRODUCT_DIRECTORY.filter((e) => e.mcp).map((e) => e.agentId) satisfies readonly string[]; export const set = new Set<string>(MCP_TARGET_IDS); export function buildFromDirectory() { const ids: string[] = []; for (const id of AGENT_DISPLAY_ORDER) ids.push(id); return ids; }',
      ],
      [
        "src/pages/agents/CopyMapAndDispatch.tsx",
        'export const REASONS = { codex: "编程助手", opencode: "开源助手" } as const; export const getReason = (id: keyof typeof REASONS) => REASONS[id]; export function actionLabel(id: string) { switch (id) { case "codex": return "管理账号"; case "opencode": return "管理连接"; default: return "管理"; } } export function pickSingle(useClaude: boolean) { return useClaude ? "claude" : "codex"; }',
      ],
    ];
    for (const [file, code] of positives)
      expect(auditAgentRegistrySource(file, code), file).toEqual([]);
  });

  it("handles legal lexical shadowing without recursion or rewriting outer object keys", () => {
    expect(
      auditAgentRegistrySource(
        "src/pages/agents/LexicalShadowSelfAlias.tsx",
        'const c = { k: "a" }; const m = { [c.k]: "x" }; { const c = m; const a = [c.k]; void a; }',
      ),
    ).toEqual([]);
    expect(
      auditAgentRegistrySource(
        "src/pages/agents/LexicalShadowNoKeyRewrite.tsx",
        'const c = { k: "target" }; const m = { [c.k]: "codex" }; export function run() { const c = { k: "other" }; return [m.other, "claude-code"]; }',
      ),
    ).toEqual([]);
    expect(
      auditAgentRegistrySource(
        "src/pages/agents/LexicalShadowOuterKey.tsx",
        'const c = { k: "target" }; const m = { [c.k]: "codex" }; export function run() { const c = { k: "other" }; return [m.target, "claude-code"]; }',
      ),
    ).not.toEqual([]);
    expect(
      auditAgentRegistrySource(
        "src/pages/agents/LexicalShadowAliasHit.tsx",
        'const c = { k: "a" }; const m = { [c.k]: "codex" }; { const c = m; const a = [c.a, "claude-code"]; void a; }',
      ),
    ).not.toEqual([]);
    expect(
      auditAgentRegistrySource(
        "src/pages/agents/ComputedKeySelfCycle.tsx",
        'const m = { [m.k]: "x" }; export const a = [m.k];',
      ),
    ).toEqual([]);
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
