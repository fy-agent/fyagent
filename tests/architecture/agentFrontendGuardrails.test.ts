import fs from "node:fs";
import path from "node:path";
import { ESLint } from "eslint";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import {
  auditExactCountRatchet,
  countOccurrences,
  type RatchetEntry,
} from "./support/ratchet";
import {
  auditTauriHandlerPermissionClosure,
  loadRepositoryTauriAclInput,
  resolveWorkspaceTransferSubsystemCommands,
} from "./support/tauriAcl";

const repositoryRoot = path.resolve(process.cwd());

/**
 * Cross-platform repo-relative POSIX path normalizer.
 * TypeScript normalizes `SourceFile.fileName` to POSIX `/` even on Windows,
 * whereas Node `path.join` uses `\`. Detecting Windows drive-letter roots from
 * the path syntax keeps the helper deterministic across macOS and Windows.
 */
export function toRepoPosixPath(
  filePath: string,
  repoRoot: string = repositoryRoot,
  caseInsensitive?: boolean,
): string | null {
  const normFile = filePath.replace(/\\/gu, "/");
  const normRoot = repoRoot.replace(/\\/gu, "/").replace(/\/+$/u, "");
  const rootPrefix = `${normRoot}/`;
  const ignoreCase = caseInsensitive ?? /^[A-Za-z]:\//u.test(normRoot);

  if (ignoreCase) {
    if (!normFile.toLowerCase().startsWith(rootPrefix.toLowerCase())) {
      return null;
    }
    return normFile.slice(rootPrefix.length);
  }

  if (!normFile.startsWith(rootPrefix)) {
    return null;
  }
  return normFile.slice(rootPrefix.length);
}

function normalizePathKey(filePath: string): string {
  const posix = path.resolve(filePath).replace(/\\/gu, "/");
  return /^[A-Za-z]:\//u.test(posix) ? posix.toLowerCase() : posix;
}

const LEGACY_TYPED_TAURI_INVOKE_FIXED_KEYS = [
  "src/shared/platform/tauri/feature-ports/changeSnapshots.ts::batch_toggle_mcp_app",
  "src/shared/platform/tauri/feature-ports/changeSnapshots.ts::batch_toggle_skill_app",
  "src/shared/platform/tauri/feature-ports/changeSnapshots.ts::list_change_snapshots",
  "src/shared/platform/tauri/feature-ports/changeSnapshots.ts::undo_change_snapshot",
  "src/shared/platform/tauri/feature-ports/models.ts::apply_provider_quick_setup_with_result",
  "src/shared/platform/tauri/feature-ports/models.ts::fetch_workbuddy_models",
  "src/shared/platform/tauri/feature-ports/models.ts::get_workbuddy_model_ids",
  "src/shared/platform/tauri/feature-ports/models.ts::get_workbuddy_status",
  "src/shared/platform/tauri/feature-ports/models.ts::save_workbuddy_models",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::add_provider_with_result",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::adopt_codex_stack_catalog",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::set_proxy_stack_member",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::switch_provider_with_result",
  "src/shared/platform/tauri/feature-ports/providerAggregation.ts::update_provider_with_result",
  "src/shared/platform/tauri/feature-ports/simple.ts::add_skill_repo",
  "src/shared/platform/tauri/feature-ports/simple.ts::check_skill_updates",
  "src/shared/platform/tauri/feature-ports/simple.ts::delete_mcp_server",
  "src/shared/platform/tauri/feature-ports/simple.ts::delete_skill_backup",
  "src/shared/platform/tauri/feature-ports/simple.ts::discover_available_skills_page",
  "src/shared/platform/tauri/feature-ports/simple.ts::get_mcp_servers",
  "src/shared/platform/tauri/feature-ports/simple.ts::get_settings",
  "src/shared/platform/tauri/feature-ports/simple.ts::get_skill_backups",
  "src/shared/platform/tauri/feature-ports/simple.ts::get_skill_repos",
  "src/shared/platform/tauri/feature-ports/simple.ts::import_skills_from_apps",
  "src/shared/platform/tauri/feature-ports/simple.ts::install_skill_unified",
  "src/shared/platform/tauri/feature-ports/simple.ts::install_skillhub",
  "src/shared/platform/tauri/feature-ports/simple.ts::install_skills_from_zip",
  "src/shared/platform/tauri/feature-ports/simple.ts::migrate_skill_storage",
  "src/shared/platform/tauri/feature-ports/simple.ts::open_zip_file_dialog",
  "src/shared/platform/tauri/feature-ports/simple.ts::remove_skill_repo",
  "src/shared/platform/tauri/feature-ports/simple.ts::restore_skill_backup",
  "src/shared/platform/tauri/feature-ports/simple.ts::save_settings",
  "src/shared/platform/tauri/feature-ports/simple.ts::search_skillhub",
  "src/shared/platform/tauri/feature-ports/simple.ts::toggle_skill_app",
  "src/shared/platform/tauri/feature-ports/simple.ts::uninstall_skill_unified",
  "src/shared/platform/tauri/feature-ports/simple.ts::update_skill",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::apply_ssh_config_push",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::apply_workspace_pack_import",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::delete_ssh_push_profile",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::export_workspace_pack",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::inspect_workspace_pack",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::list_ssh_hosts",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::list_ssh_push_profiles",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::pick_workspace_pack_export_path",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::pick_workspace_pack_file",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::preview_ssh_config_push",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::preview_workspace_pack_export",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::save_ssh_push_profile",
  "src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::test_ssh_target",
] as const;

const LEGACY_INLINE_QUERY_KEY_RATCHET: readonly RatchetEntry[] = [
  {
    key: 'src/domain/configuration/modelsDev.ts::queryOptions::["models-dev"]',
    count: 1,
    category: "legacy-domain-query",
    reason:
      "modelsDev still holds a legacy TanStack queryOptions helper inside src/domain",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::useQuery::["sessions-list"]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::useQuery::["sessions-attempts"]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::useQuery::["sessions-local-probes"]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::useQuery::[ "session-detail", selectedSession?.providerId, selectedSession?.sourcePath, selectedSession?.sessionId, ]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::queryClient.invalidateQueries::["sessions-list"]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::queryClient.invalidateQueries::["session-detail"]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::queryClient.cancelQueries::["sessions-attempts"]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::queryClient.fetchQuery::["sessions-attempts"]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::queryClient.cancelQueries::["sessions-local-probes"]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/pages/sessions/Page.tsx::queryClient.invalidateQueries::[ "session-detail", selectedSession.providerId, selectedSession.sourcePath, selectedSession.sessionId, ]',
    count: 1,
    category: "legacy-page-query",
    reason: "Pending migration of sessions page keys into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/shared/features/useAppVersion.ts::useQuery::["fyagent", "app-version"]',
    count: 1,
    category: "legacy-shared-query",
    reason: "Pending migration into featureKeys",
    trackingIssue: "#440",
  },
  {
    key: 'src/shared/features/queries.ts::useQuery::[ ...featureKeys.skillDiscovery, query, repo ?? "all", status, page, ]',
    count: 1,
    category: "factory-prefix-spread",
    reason: "Composes featureKeys.skillDiscovery prefix inside query owner",
  },
  {
    key: 'src/shared/features/queries.ts::useQuery::[ ...featureKeys.skillDiscovery, "skillhub", query, category, page, ]',
    count: 1,
    category: "factory-prefix-spread",
    reason: "Composes featureKeys.skillDiscovery prefix inside query owner",
  },
  {
    key: 'src/shared/features/queries.ts::useQuery::[...featureKeys.skillDiscovery, "skills-sh", query, page]',
    count: 1,
    category: "factory-prefix-spread",
    reason: "Composes featureKeys.skillDiscovery prefix inside query owner",
  },
];

interface TauriInvokeViolation {
  location: string;
  reason: string;
}

/**
 * Walks upward through nested parentheses, `await`, non-null `!`, and chained
 * `as` / `<T>` assertions (e.g., `(await invoke<unknown>(...)) as unknown as DTO`
 * or `(await invoke<unknown>(...))! as DTO`). Deliberately does NOT treat
 * `satisfies` as a forced cast, since `satisfies` preserves narrowed types.
 */
function inspectSurroundingCastChain(
  startNode: ts.Node,
  checker: ts.TypeChecker,
): { hasUnsafeCast: boolean; outerNode: ts.Node | undefined } {
  let cursor: ts.Node | undefined = startNode.parent;
  let hasUnsafeCast = false;

  while (cursor) {
    if (
      ts.isParenthesizedExpression(cursor) ||
      ts.isAwaitExpression(cursor) ||
      ts.isNonNullExpression(cursor) ||
      ts.isSatisfiesExpression(cursor)
    ) {
      cursor = cursor.parent;
      continue;
    }
    if (ts.isAsExpression(cursor) || ts.isTypeAssertionExpression(cursor)) {
      const targetType = checker.typeToString(
        checker.getTypeFromTypeNode(cursor.type),
      );
      if (targetType !== "unknown" && targetType !== "void") {
        hasUnsafeCast = true;
      }
      cursor = cursor.parent;
      continue;
    }
    break;
  }
  return { hasUnsafeCast, outerNode: cursor };
}

function hasUnsafeDownstreamCastOnSymbol(
  targetSymbol: ts.Symbol,
  declNameNode: ts.Node,
  container: ts.Node,
  checker: ts.TypeChecker,
  depth: number,
  visitedSymbols: Set<ts.Symbol>,
): boolean {
  if (depth > 4 || visitedSymbols.has(targetSymbol)) return false;
  visitedSymbols.add(targetSymbol);

  let foundUnsafeCast = false;
  const inspect = (n: ts.Node): void => {
    if (foundUnsafeCast) return;
    if (ts.isIdentifier(n) && n !== declNameNode) {
      const sym = checker.getSymbolAtLocation(n);
      if (sym === targetSymbol) {
        const { hasUnsafeCast, outerNode } = inspectSurroundingCastChain(
          n,
          checker,
        );
        if (hasUnsafeCast) {
          foundUnsafeCast = true;
          return;
        }
        // Follow immutable alias chain: `const x = raw; return x as DTO;`
        if (
          outerNode &&
          ts.isVariableDeclaration(outerNode) &&
          ts.isIdentifier(outerNode.name)
        ) {
          const aliasSym = checker.getSymbolAtLocation(outerNode.name);
          if (
            aliasSym &&
            hasUnsafeDownstreamCastOnSymbol(
              aliasSym,
              outerNode.name,
              container,
              checker,
              depth + 1,
              visitedSymbols,
            )
          ) {
            foundUnsafeCast = true;
            return;
          }
        }
      }
    }
    ts.forEachChild(n, inspect);
  };
  inspect(container);
  return foundUnsafeCast;
}

function hasUnsafeDownstreamCastOnVariable(
  varDecl: ts.VariableDeclaration,
  checker: ts.TypeChecker,
): boolean {
  if (!ts.isIdentifier(varDecl.name)) return false;
  const targetSymbol = checker.getSymbolAtLocation(varDecl.name);
  if (!targetSymbol) return false;

  let container: ts.Node | undefined = varDecl.parent;
  while (
    container &&
    !ts.isBlock(container) &&
    !ts.isSourceFile(container) &&
    !ts.isFunctionLike(container)
  ) {
    container = container.parent;
  }
  if (!container) return false;

  return hasUnsafeDownstreamCastOnSymbol(
    targetSymbol,
    varDecl.name,
    container,
    checker,
    0,
    new Set(),
  );
}

function hasUnsafeThenCallbackCast(
  invokeCall: ts.CallExpression,
  checker: ts.TypeChecker,
): boolean {
  let expr: ts.Node = invokeCall;
  while (
    expr.parent &&
    (ts.isParenthesizedExpression(expr.parent) ||
      ts.isNonNullExpression(expr.parent))
  ) {
    expr = expr.parent;
  }
  const propAccess = expr.parent;
  if (
    !propAccess ||
    !ts.isPropertyAccessExpression(propAccess) ||
    propAccess.name.text !== "then" ||
    !ts.isCallExpression(propAccess.parent)
  ) {
    return false;
  }
  const callback = propAccess.parent.arguments[0];
  if (
    !callback ||
    (!ts.isArrowFunction(callback) && !ts.isFunctionExpression(callback))
  ) {
    return false;
  }
  const firstParam = callback.parameters[0];
  if (!firstParam || !ts.isIdentifier(firstParam.name)) return false;
  const paramSym = checker.getSymbolAtLocation(firstParam.name);
  if (!paramSym) return false;

  return hasUnsafeDownstreamCastOnSymbol(
    paramSym,
    firstParam.name,
    callback.body,
    checker,
    0,
    new Set(),
  );
}

function isTauriInvokeCall(
  node: ts.CallExpression,
  checker: ts.TypeChecker,
): boolean {
  const symbol = checker.getSymbolAtLocation(node.expression);
  const resolvedSymbol =
    symbol && symbol.flags & ts.SymbolFlags.Alias
      ? checker.getAliasedSymbol(symbol)
      : symbol;
  const symDeclFile =
    resolvedSymbol?.declarations?.[0]?.getSourceFile()?.fileName ?? "";
  if (
    symDeclFile.includes("@tauri-apps/api") &&
    resolvedSymbol?.getName() === "invoke"
  ) {
    return true;
  }

  const signature = checker.getResolvedSignature(node);
  const sigDecl = signature?.declaration;
  const sigFile = sigDecl?.getSourceFile()?.fileName ?? "";
  if (
    sigFile.includes("@tauri-apps/api") &&
    sigDecl &&
    (ts.isFunctionDeclaration(sigDecl) || ts.isMethodSignature(sigDecl)) &&
    sigDecl.name?.getText() === "invoke"
  ) {
    return true;
  }
  return false;
}

function analyzeFrontendTypeCheckerProgram(
  program: ts.Program,
  registeredHandlers: ReadonlySet<string>,
): {
  scannedSrcFiles: string[];
  totalInvokeCalls: number;
  observedTypedInvokeKeys: string[];
  observedInlineQueryKeys: string[];
  structuralViolations: TauriInvokeViolation[];
} {
  const checker = program.getTypeChecker();
  const scannedSrcFiles: string[] = [];
  let totalInvokeCalls = 0;
  const observedTypedInvokeKeys: string[] = [];
  const observedInlineQueryKeys: string[] = [];
  const structuralViolations: TauriInvokeViolation[] = [];

  const unwrapQueryKeyExpr = (node: ts.Expression): ts.Expression => {
    let cur = node;
    while (
      ts.isAsExpression(cur) ||
      ts.isTypeAssertionExpression(cur) ||
      ts.isNonNullExpression(cur) ||
      ts.isSatisfiesExpression(cur) ||
      ts.isParenthesizedExpression(cur)
    ) {
      cur = cur.expression;
    }
    return cur;
  };

  for (const sourceFile of program.getSourceFiles()) {
    if (sourceFile.isDeclarationFile) continue;
    const relPath = toRepoPosixPath(sourceFile.fileName);
    if (!relPath || !relPath.startsWith("src/")) continue;

    scannedSrcFiles.push(relPath);

    const visit = (node: ts.Node): void => {
      if (ts.isPropertyAssignment(node)) {
        let keyName: string | null = null;
        if (ts.isIdentifier(node.name) || ts.isStringLiteralLike(node.name)) {
          keyName = node.name.text;
        } else if (ts.isComputedPropertyName(node.name)) {
          if (ts.isStringLiteralLike(node.name.expression)) {
            keyName = node.name.expression.text;
          } else {
            const keyType = checker.getTypeAtLocation(node.name.expression);
            if (keyType.isStringLiteral()) {
              keyName = keyType.value;
            }
          }
        }
        if (keyName === "queryKey") {
          const val = unwrapQueryKeyExpr(node.initializer);
          if (ts.isArrayLiteralExpression(val)) {
            let api = "<object>";
            let parent: ts.Node | undefined = node.parent;
            while (parent) {
              if (ts.isCallExpression(parent)) {
                api = parent.expression
                  .getText(sourceFile)
                  .replace(/\s+/gu, "");
                break;
              }
              parent = parent.parent;
            }
            const normalizedExpr = val
              .getText(sourceFile)
              .replace(/\s+/gu, " ");
            observedInlineQueryKeys.push(
              `${relPath}::${api}::${normalizedExpr}`,
            );
          }
        }
      }

      if (ts.isCallExpression(node) && isTauriInvokeCall(node, checker)) {
        totalInvokeCalls += 1;
        const line =
          sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile))
            .line + 1;
        const location = `${relPath}:${line}`;

        if (!relPath.startsWith("src/shared/platform/tauri/")) {
          structuralViolations.push({
            location,
            reason: "invoke call escaped src/shared/platform/tauri/**",
          });
        }

        const firstArg = node.arguments[0];
        if (!firstArg || !ts.isStringLiteralLike(firstArg)) {
          structuralViolations.push({
            location,
            reason: "invoke command name must be a static string literal",
          });
        } else {
          const commandName = firstArg.text;
          if (!registeredHandlers.has(commandName)) {
            structuralViolations.push({
              location,
              reason: `invoke command "${commandName}" is not registered in src-tauri/src/lib.rs generate_handler!`,
            });
          }

          const signature = checker.getResolvedSignature(node);
          const returnType = signature
            ? checker.getReturnTypeOfSignature(signature)
            : checker.getTypeAtLocation(node);
          const awaitedType = checker.getAwaitedType(returnType) ?? returnType;
          const awaitedName = checker.typeToString(awaitedType);

          const { hasUnsafeCast, outerNode } = inspectSurroundingCastChain(
            node,
            checker,
          );
          const localVarCast = Boolean(
            outerNode &&
              ts.isVariableDeclaration(outerNode) &&
              hasUnsafeDownstreamCastOnVariable(outerNode, checker),
          );
          const thenCast = hasUnsafeThenCallbackCast(node, checker);

          if (
            (awaitedName !== "unknown" && awaitedName !== "void") ||
            hasUnsafeCast ||
            localVarCast ||
            thenCast
          ) {
            observedTypedInvokeKeys.push(`${relPath}::${commandName}`);
          }
        }
      }

      ts.forEachChild(node, visit);
    };

    visit(sourceFile);
  }

  return {
    scannedSrcFiles,
    totalInvokeCalls,
    observedTypedInvokeKeys,
    observedInlineQueryKeys,
    structuralViolations,
  };
}

describe("Portable frontend guardrails: ESLint matrix, UserFacingError safety, and TypeChecker boundaries", () => {
  it("normalizes Windows, macOS, mixed-separator, and out-of-repo paths cleanly", () => {
    expect(toRepoPosixPath("C:/a/fyagent/src/main.tsx", "C:\\a\\fyagent")).toBe(
      "src/main.tsx",
    );
    expect(
      toRepoPosixPath(
        "c:/a/fyagent/src/shared/platform/tauri/foo.ts",
        "C:\\a\\fyagent\\",
      ),
    ).toBe("src/shared/platform/tauri/foo.ts");
    expect(
      toRepoPosixPath("D:/a/fyagent/src/main.tsx", "C:\\a\\fyagent"),
    ).toBeNull();
    expect(
      toRepoPosixPath("C:/a/fyagent-other/src/main.tsx", "C:\\a\\fyagent"),
    ).toBeNull();
    expect(
      toRepoPosixPath("/Users/dev/fyagent/src/main.tsx", "/Users/dev/fyagent"),
    ).toBe("src/main.tsx");
    expect(
      toRepoPosixPath(
        "/Users/dev/fyagent-other/src/main.tsx",
        "/Users/dev/fyagent",
      ),
    ).toBeNull();
  });

  it("verifies ESLint bucket matrix and exact single-violation positive/negative probes", async () => {
    const pkg = JSON.parse(
      fs.readFileSync(path.join(repositoryRoot, "package.json"), "utf8"),
    ) as { scripts: Record<string, string> };
    expect(pkg.scripts.lint).toContain("eslint src");

    const eslint = new ESLint({ cwd: repositoryRoot });

    // Config-matrix check across every ESLint bucket
    const bucketChecks: Array<{
      file: string;
      forbidAllUserFacing: boolean;
      allowTauriRuntime: boolean;
      inlineQueryKeyLevel: string | number;
    }> = [
      {
        file: "src/pages/mcp/Page.tsx",
        forbidAllUserFacing: false,
        allowTauriRuntime: false,
        inlineQueryKeyLevel: 2,
      },
      {
        file: "src/shared/platform/tauri/feature-ports/simple.ts",
        forbidAllUserFacing: true,
        allowTauriRuntime: false,
        inlineQueryKeyLevel: 2,
      },
      {
        file: "src/shared/platform/browser/createBrowserFeaturePorts.ts",
        forbidAllUserFacing: true,
        allowTauriRuntime: false,
        inlineQueryKeyLevel: 2,
      },
      {
        file: "src/shared/platform/runtime.ts",
        forbidAllUserFacing: true,
        allowTauriRuntime: true,
        inlineQueryKeyLevel: 2,
      },
      {
        file: "src/shared/platform/shortcuts.ts",
        forbidAllUserFacing: true,
        allowTauriRuntime: true,
        inlineQueryKeyLevel: 2,
      },
      {
        file: "src/shared/platform/tauri/fileDrop.ts",
        forbidAllUserFacing: true,
        allowTauriRuntime: true,
        inlineQueryKeyLevel: 2,
      },
      {
        file: "src/shared/features/queries.ts",
        forbidAllUserFacing: false,
        allowTauriRuntime: false,
        inlineQueryKeyLevel: 0,
      },
      {
        file: "src/pages/sessions/Page.tsx",
        forbidAllUserFacing: false,
        allowTauriRuntime: false,
        inlineQueryKeyLevel: 0,
      },
    ];

    for (const check of bucketChecks) {
      const cfg = (await eslint.calculateConfigForFile(
        path.join(repositoryRoot, check.file),
      )) as { rules?: Record<string, unknown[]> };
      const ufeRule =
        cfg.rules?.["fyagent-guardrails/no-unsafe-user-facing-error"];
      const tauriRule =
        cfg.rules?.["fyagent-guardrails/no-tauri-global-escape"];
      const queryKeyRule =
        cfg.rules?.["fyagent-guardrails/no-inline-query-key"];
      expect(ufeRule?.[1], check.file).toEqual({
        forbidAll: check.forbidAllUserFacing,
      });
      expect(tauriRule?.[1], check.file).toEqual({
        allowRuntimeDetection: check.allowTauriRuntime,
      });
      expect(queryKeyRule?.[0], check.file).toBe(check.inlineQueryKeyLevel);
    }

    // Independent single-violation negative probes (asserting EXACT error count === 1)
    const negativeProbes: Array<{
      label: string;
      filePath: string;
      code: string;
      expectedRule: string;
      expectedMessagePart: string;
      expectedCount?: number;
    }> = [
      {
        label: "JSX dangerouslySetInnerHTML",
        filePath: "src/pages/agents/Probe.tsx",
        code: "export function P({ html }: { html: string }) { return <div dangerouslySetInnerHTML={{ __html: html }} />; }\n",
        expectedRule: "no-restricted-syntax",
        expectedMessagePart: "dangerouslySetInnerHTML",
      },
      {
        label: "spread object dangerouslySetInnerHTML bypass",
        filePath: "src/pages/agents/ProbeSpread.tsx",
        code: "export function P({ html }: { html: string }) { return <div {...{ dangerouslySetInnerHTML: { __html: html } }} />; }\n",
        expectedRule: "no-restricted-syntax",
        expectedMessagePart: "dangerouslySetInnerHTML",
      },
      {
        label: "template-computed innerHTML assignment",
        filePath: "src/shared/ui/ProbeHtml.ts",
        code: "export function inject(el: HTMLElement, raw: string) { el[`innerHTML`] = raw; }\n",
        expectedRule: "no-restricted-syntax",
        expectedMessagePart: "innerHTML",
      },
      {
        label: "insertAdjacentHTML via .call",
        filePath: "src/shared/ui/ProbeAdj.ts",
        code: 'export function inject(el: HTMLElement, raw: string) { el.insertAdjacentHTML.call(el, "beforeend", raw); }\n',
        expectedRule: "no-restricted-syntax",
        expectedMessagePart: "insertAdjacentHTML",
      },
      {
        label: "window.document.write bypass",
        filePath: "src/shared/ui/ProbeDoc.ts",
        code: "export function writeHtml(raw: string) { window.document.write(raw); }\n",
        expectedRule: "no-restricted-syntax",
        expectedMessagePart: "document.write",
      },
      {
        label:
          "4th quadrant w['__TAURI_INTERNALS__'].invoke inside runtime owner",
        filePath: "src/shared/platform/runtime.ts",
        code: 'export const callRaw = (w: { __TAURI_INTERNALS__: { invoke: (c: string) => unknown } }) => w["__TAURI_INTERNALS__"].invoke("get_settings");\n',
        expectedRule: "fyagent-guardrails/no-tauri-global-escape",
        expectedMessagePart: "invoke",
      },
      {
        label: "TSNonNull w.__TAURI_INTERNALS__!.invoke bypass",
        filePath: "src/shared/platform/runtime.ts",
        code: 'export const callRaw = (w: { __TAURI_INTERNALS__?: { invoke: (c: string) => unknown } }) => w.__TAURI_INTERNALS__!.invoke("get_settings");\n',
        expectedRule: "fyagent-guardrails/no-tauri-global-escape",
        expectedMessagePart: "invoke",
        expectedCount: 2, // catches BOTH non-presence forwarding AND .invoke
      },
      {
        label:
          "local alias const t = w.__TAURI_INTERNALS__; t.invoke(...) in runtime.ts",
        filePath: "src/shared/platform/runtime.ts",
        code: 'export const callRaw = (w: { __TAURI_INTERNALS__: { invoke: (c: string) => unknown } }) => { const t = w.__TAURI_INTERNALS__; return t.invoke("get_settings"); };\n',
        expectedRule: "fyagent-guardrails/no-tauri-global-escape",
        expectedMessagePart: "invoke",
        expectedCount: 2, // catches BOTH aliasing __TAURI_INTERNALS__ AND t.invoke
      },
      {
        label: "static string key indirection w[key].invoke in page",
        filePath: "src/pages/models/ProbeTauriKey.ts",
        code: 'export const callRaw = (w: Record<string, { invoke: (c: string) => unknown }>) => { const key = "__TAURI_INTERNALS__"; return w[key].invoke("get_settings"); };\n',
        expectedRule: "fyagent-guardrails/no-tauri-global-escape",
        expectedMessagePart: "invoke",
        expectedCount: 2, // catches BOTH w[key] access AND .invoke
      },
      {
        label: "destructured __TAURI_INTERNALS__ in runtime.ts owner rejected",
        filePath: "src/shared/platform/runtime.ts",
        code: 'export const callRaw = (w: { __TAURI_INTERNALS__: { invoke: (c: string) => unknown } }) => { const { __TAURI_INTERNALS__: t } = w; return t.invoke("get_settings"); };\n',
        expectedRule: "fyagent-guardrails/no-tauri-global-escape",
        expectedMessagePart: "destructure global Tauri",
      },
      {
        label:
          "static computed-key destructured __TAURI_INTERNALS__ in runtime.ts owner rejected",
        filePath: "src/shared/platform/runtime.ts",
        code: 'export const callRaw = (w: { __TAURI_INTERNALS__?: { invoke: (c: string) => unknown } }) => { const key = "__TAURI_INTERNALS__"; const { [key]: t } = w; return t?.invoke("get_settings"); };\n',
        expectedRule: "fyagent-guardrails/no-tauri-global-escape",
        expectedMessagePart: "destructure global Tauri",
      },
      {
        label: "Reflect.get __TAURI_INTERNALS__ in runtime.ts owner rejected",
        filePath: "src/shared/platform/runtime.ts",
        code: 'export const callRaw = () => Reflect.get(window, "__TAURI_INTERNALS__");\n',
        expectedRule: "fyagent-guardrails/no-tauri-global-escape",
        expectedMessagePart: "Reflect.get",
      },
      {
        label: "destructured __TAURI_INTERNALS__ in page",
        filePath: "src/pages/models/ProbeTauriDestr.ts",
        code: "export const peek = (w: { __TAURI_INTERNALS__?: unknown }) => { const { __TAURI_INTERNALS__: t } = w; return t; };\n",
        expectedRule: "fyagent-guardrails/no-tauri-global-escape",
        expectedMessagePart: "destructure global Tauri",
      },
      {
        label: "Object.hasOwn __TAURI_INTERNALS__ in non-owner platform file",
        filePath: "src/shared/platform/browser/ProbeTauri.ts",
        code: 'export const hasNative = (w: object) => Object.hasOwn(w, "__TAURI_INTERNALS__");\n',
        expectedRule: "fyagent-guardrails/no-tauri-global-escape",
        expectedMessagePart: "Global Tauri runtime",
      },
      {
        label: "queryKey with as const assertion",
        filePath: "src/pages/skills/ProbeAsConstKey.ts",
        code: 'export const opts = { queryKey: ["fyagent", "skills"] as const };\n',
        expectedRule: "fyagent-guardrails/no-inline-query-key",
        expectedMessagePart: "featureKeys",
      },
      {
        label: "quoted string queryKey array literal",
        filePath: "src/pages/skills/ProbeQuotedKey.ts",
        code: 'export const opts = { "queryKey": ["fyagent", "skills"] };\n',
        expectedRule: "fyagent-guardrails/no-inline-query-key",
        expectedMessagePart: "featureKeys",
      },
      {
        label: "non-null asserted queryKey array literal",
        filePath: "src/pages/skills/ProbeNonNullKey.ts",
        code: 'export const opts = { queryKey: ["fyagent", "skills"]! };\n',
        expectedRule: "fyagent-guardrails/no-inline-query-key",
        expectedMessagePart: "featureKeys",
      },
      {
        label: "angle-bracket asserted queryKey array literal",
        filePath: "src/pages/skills/ProbeAngleKey.ts",
        code: 'export const opts = { queryKey: <string[]>["fyagent", "skills"] };\n',
        expectedRule: "fyagent-guardrails/no-inline-query-key",
        expectedMessagePart: "featureKeys",
      },
      {
        label: "nested asserted queryKey array literal",
        filePath: "src/pages/mcp/ProbeNestedKey.ts",
        code: 'export const opts = { queryKey: (["fyagent", "mcp"] as const) satisfies readonly string[] };\n',
        expectedRule: "fyagent-guardrails/no-inline-query-key",
        expectedMessagePart: "featureKeys",
      },
      {
        label: "@ts-ignore ban",
        filePath: "src/domain/ProbeTs.ts",
        code: "// @ts-ignore\nexport const broken: string = 123;\n",
        expectedRule: "@typescript-eslint/ban-ts-comment",
        expectedMessagePart: "@ts-ignore",
      },
      {
        label: "platform named import of UserFacingError",
        filePath: "src/shared/platform/tauri/feature-ports/ProbeImport.ts",
        code: 'import { UserFacingError } from "../../../features/helpers";\nexport const marker = typeof UserFacingError;\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "never import UserFacingError",
      },
      {
        label:
          "platform namespace member UserFacingError construction (exact single error)",
        filePath: "src/shared/platform/tauri/feature-ports/ProbeNs.ts",
        code: 'import * as helpers from "../../../features/helpers";\nexport const fail = () => new helpers.UserFacingError("x");\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "never construct UserFacingError",
      },
      {
        label: "platform namespace destructuring UserFacingError bypass",
        filePath: "src/shared/platform/tauri/feature-ports/ProbeNsDestr.ts",
        code: 'import * as helpers from "../../../features/helpers";\nexport const fail = () => { const { UserFacingError: E } = helpers; return new E("raw"); };\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "src/shared/platform/**",
        expectedCount: 2, // catches BOTH destructuring AND constructing E
      },
      {
        label: "catch (failure) arbitrary name raw message forwarding",
        filePath: "src/pages/mcp/ProbeCatch.ts",
        code: 'import { UserFacingError } from "../../shared/features/helpers";\nexport function run(fn: () => void) { try { fn(); } catch (failure) { throw new UserFacingError((failure as Error).message); } }\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "Never wrap raw error",
      },
      {
        label: "tautological [msg].includes(msg) bypass rejected",
        filePath: "src/pages/mcp/ProbeFakeAllowlist.ts",
        code: 'import { UserFacingError } from "../../shared/features/helpers";\nexport function wrap(err: Error) { const msg = err.message; if ([msg].includes(msg)) throw new UserFacingError(msg); }\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "Never wrap raw error",
      },
      {
        label: "local fake sanitizeError identity function rejected",
        filePath: "src/pages/mcp/ProbeFakeSanitizer.ts",
        code: 'import { UserFacingError } from "../../shared/features/helpers";\nconst sanitizeError = (s: string) => s;\nexport const wrap = (err: Error) => new UserFacingError(sanitizeError(err.message));\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "Never wrap raw error",
      },
      {
        label:
          "non-error-sanitizer domain export sanitizeSnippet(err.message) rejected",
        filePath: "src/pages/mcp/ProbeSanitizeSnippet.ts",
        code: 'import { sanitizeSnippet } from "../../domain/configuration/serialization/providerConfigStructural";\nimport { UserFacingError } from "../../shared/features/helpers";\nexport const wrap = (err: Error) => new UserFacingError(String(sanitizeSnippet(err.message)));\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "Never wrap raw error",
      },
      {
        label: "method chain err.message.trim() rejected",
        filePath: "src/pages/mcp/ProbeTrim.ts",
        code: 'import { UserFacingError } from "../../shared/features/helpers";\nexport const wrap = (err: Error) => new UserFacingError(err.message.trim());\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "Never wrap raw error",
      },
      {
        label:
          "destructured namespace UserFacingError alias wrapping raw error",
        filePath: "src/pages/mcp/ProbeDestrWrap.ts",
        code: 'import * as h from "../../shared/features/helpers";\nexport const wrap = (err: Error) => { const { UserFacingError: E } = h; return new E(err.message); };\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "Never wrap raw error",
      },
      {
        label: "aliased UserFacingError with computed err['message']",
        filePath: "src/pages/prompts/ProbeAlias.ts",
        code: 'import { UserFacingError as UFE } from "../../shared/features/helpers";\nexport const wrap = (err: Record<string, string>) => new UFE(err["message"]);\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "Never wrap raw error",
      },
      {
        label: "namespace helpers.UserFacingError wrapping String(err)",
        filePath: "src/pages/prompts/ProbeNsWrap.ts",
        code: 'import * as helpers from "../../shared/features/helpers";\nexport const wrap = (err: unknown) => new helpers.UserFacingError(String(err));\n',
        expectedRule: "fyagent-guardrails/no-unsafe-user-facing-error",
        expectedMessagePart: "Never wrap raw error",
      },
    ];

    for (const probe of negativeProbes) {
      const [result] = await eslint.lintText(probe.code, {
        filePath: path.join(repositoryRoot, probe.filePath),
      });
      const errors = result.messages.filter((m) => m.severity === 2);
      expect(errors.length, `${probe.label} exact diagnostic count`).toBe(
        probe.expectedCount ?? 1,
      );
      expect(
        errors.some(
          (m) =>
            m.ruleId === probe.expectedRule &&
            m.message.includes(probe.expectedMessagePart),
        ),
        `${probe.label} diagnostic text: ${JSON.stringify(errors)}`,
      ).toBe(true);
    }

    // Positive valid-code probes: must produce 0 errors!
    const positiveProbes: Array<{
      label: string;
      filePath: string;
      code: string;
    }> = [
      {
        label: "validated domain object validation.message",
        filePath: "src/pages/mcp/ValidMessage.ts",
        code: 'import { UserFacingError } from "../../shared/features/helpers";\nexport const check = (validation: { message: string }) => new UserFacingError(validation.message);\n',
      },
      {
        label: "numeric String(count) formatting in UserFacingError",
        filePath: "src/pages/mcp/ValidStringCount.ts",
        code: 'import { UserFacingError } from "../../shared/features/helpers";\nexport const limit = (count: number) => new UserFacingError(`最多 ${String(count)} 项`);\n',
      },
      {
        label: "imported reviewed sanitizer from shared/features/helpers",
        filePath: "src/pages/mcp/ValidSanitizer.ts",
        code: 'import { UserFacingError, sanitizeMcpConfigurationError } from "../../shared/features/helpers";\nexport const wrap = (err: Error) => new UserFacingError(sanitizeMcpConfigurationError(err));\n',
      },
      {
        label: "static literal allowlist guard (Prompts import pattern)",
        filePath: "src/pages/prompts/ValidAllowlist.ts",
        code: 'import { UserFacingError } from "../../shared/features/helpers";\nexport function run(fn: () => void) { try { fn(); } catch (err) { const message = err instanceof Error ? err.message : ""; const allowed = ["文件不存在"]; if (allowed.includes(message)) throw new UserFacingError(message); } }\n',
      },
      {
        label: "presence detection allowed inside runtime.ts owner",
        filePath: "src/shared/platform/runtime.ts",
        code: "export const isNative = (scope: { __TAURI_INTERNALS__?: unknown }) => typeof scope.__TAURI_INTERNALS__ === 'object' && scope.__TAURI_INTERNALS__ !== null;\n",
      },
    ];

    for (const probe of positiveProbes) {
      const [result] = await eslint.lintText(probe.code, {
        filePath: path.join(repositoryRoot, probe.filePath),
      });
      const errors = result.messages
        .filter((m) => m.severity === 2)
        .map((m) => `${m.ruleId}: ${m.message}`);
      expect(errors, probe.label).toEqual([]);
    }
  }, 20_000);

  it("enforces TypeChecker invoke unknown-boundary and exact legacy queryKey ratchets with single batched overlay", () => {
    const aclAudit = auditTauriHandlerPermissionClosure(
      loadRepositoryTauriAclInput(repositoryRoot),
    );
    const registeredHandlers = new Set(aclAudit.registeredHandlers);
    expect(registeredHandlers.has("get_settings")).toBe(true);
    expect(registeredHandlers.size).toBeGreaterThanOrEqual(200);

    const subsystemCommands =
      resolveWorkspaceTransferSubsystemCommands(aclAudit);
    const typedInvokeRatchet: RatchetEntry[] = [
      ...LEGACY_TYPED_TAURI_INVOKE_FIXED_KEYS.map((key) => ({
        key,
        count: 1,
        category: "legacy-typed-invoke",
        reason: "Pending runtime unknown-decoder migration",
        trackingIssue: "#440",
      })),
      ...subsystemCommands.map((cmd) => ({
        key: `src/shared/platform/tauri/feature-ports/workspaceTransfer.ts::${cmd}`,
        count: 1,
        category: "legacy-typed-invoke",
        reason:
          "Derived from allow-workspace-transfer remainder; pending unknown-decoder migration",
        trackingIssue: "#440",
      })),
    ];

    const configPath = ts.findConfigFile(
      repositoryRoot,
      ts.sys.fileExists,
      "tsconfig.json",
    );
    expect(configPath).toBeDefined();
    const configFile = ts.readConfigFile(configPath!, ts.sys.readFile);
    const parsedConfig = ts.parseJsonConfigFileContent(
      configFile.config,
      ts.sys,
      path.dirname(configPath!),
    );

    const baseProgram = ts.createProgram(
      parsedConfig.fileNames,
      parsedConfig.options,
    );
    const cleanAudit = analyzeFrontendTypeCheckerProgram(
      baseProgram,
      registeredHandlers,
    );

    expect(cleanAudit.scannedSrcFiles).toContain("src/main.tsx");
    expect(cleanAudit.scannedSrcFiles).toContain(
      "src/shared/features/queries.ts",
    );
    expect(cleanAudit.scannedSrcFiles.length).toBeGreaterThanOrEqual(150);
    expect(cleanAudit.totalInvokeCalls).toBeGreaterThanOrEqual(100);
    expect(cleanAudit.structuralViolations).toEqual([]);

    const invokeRatchetResult = auditExactCountRatchet(
      countOccurrences(cleanAudit.observedTypedInvokeKeys),
      typedInvokeRatchet,
      "LEGACY_TYPED_TAURI_INVOKE_RATCHET",
    );
    expect(invokeRatchetResult.violations).toEqual([]);
    expect(invokeRatchetResult.observedTotal).toBe(52);

    const queryKeyRatchetResult = auditExactCountRatchet(
      countOccurrences(cleanAudit.observedInlineQueryKeys),
      LEGACY_INLINE_QUERY_KEY_RATCHET,
      "LEGACY_INLINE_QUERY_KEY_RATCHET",
    );
    expect(queryKeyRatchetResult.violations).toEqual([]);
    expect(queryKeyRatchetResult.observedTotal).toBe(15);

    // Single batched overlay Program testing all negative & positive TypeChecker probes
    const virtualSources = new Map<string, string>([
      [
        "src/shared/platform/tauri/feature-ports/__probeExplicit.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport const load = () => invoke<{ ok: boolean }>("get_agent_catalog");\n',
      ],
      [
        "src/shared/platform/tauri/feature-ports/__probeImplicit.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport async function load(): Promise<{ ok: boolean }> { return invoke("get_agent_catalog"); }\n',
      ],
      [
        "src/shared/platform/tauri/feature-ports/__probeNestedParenCast.ts",
        'import { invoke as callHost } from "@tauri-apps/api/core";\nexport async function load() { return (await (callHost<unknown>("get_agent_catalog"))) as { ok: boolean }; }\n',
      ],
      [
        "src/shared/platform/tauri/feature-ports/__probeDoubleCast.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport async function load() { return (await invoke<unknown>("get_agent_catalog")) as unknown as { ok: boolean }; }\n',
      ],
      [
        "src/shared/platform/tauri/feature-ports/__probeSatisfiesThenCast.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport async function load() { return ((await invoke<unknown>("get_agent_catalog")) satisfies unknown) as { ok: boolean }; }\n',
      ],
      [
        "src/shared/platform/tauri/feature-ports/__probeNonNullCast.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport async function load() { return (await invoke<unknown>("get_agent_catalog"))! as { ok: boolean }; }\n',
      ],
      [
        "src/shared/platform/tauri/feature-ports/__probeLocalAlias.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport const load = () => { const call = invoke; return call<{ ok: boolean }>("get_agent_catalog"); };\n',
      ],
      [
        "src/shared/platform/tauri/feature-ports/__probeVarDoubleCast.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport async function load() { const raw = await invoke<unknown>("get_agent_catalog"); const x = raw; return x as unknown as { ok: boolean }; }\n',
      ],
      [
        "src/shared/platform/tauri/feature-ports/__probeThenCast.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport const load = () => invoke<unknown>("get_agent_catalog").then((x) => x as { ok: boolean });\n',
      ],
      [
        "src/shared/platform/tauri/feature-ports/__probeValidNarrowedSatisfies.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport async function load() { const raw = await invoke<unknown>("get_agent_catalog"); return typeof raw === "string" ? (raw satisfies string) : ""; }\n',
      ],
      [
        "src/pages/agents/__probeEscape.ts",
        'import { invoke } from "@tauri-apps/api/core";\nexport const bad = () => invoke<unknown>("unregistered_ghost_command");\n',
      ],
      [
        "src/pages/agents/__probeInlineQueryKeyBypass.ts",
        'const dynamicKey = "queryKey";\nexport const a = { queryKey: ["x"]! };\nexport const b = { queryKey: <string[]>["y"] };\nexport const c = { [dynamicKey]: ["z"] };\n',
      ],
    ]);

    const overlayByNormPath = new Map<string, { abs: string; text: string }>();
    for (const [rel, text] of virtualSources.entries()) {
      const abs = path.join(repositoryRoot, rel);
      overlayByNormPath.set(normalizePathKey(abs), { abs, text });
    }

    const baseHost = ts.createCompilerHost(parsedConfig.options);
    const origGetSourceFile = baseHost.getSourceFile.bind(baseHost);
    baseHost.getSourceFile = (
      fileName,
      languageVersion,
      onError,
      shouldCreateNewSourceFile,
    ) => {
      const hit = overlayByNormPath.get(normalizePathKey(fileName));
      if (hit) {
        return ts.createSourceFile(fileName, hit.text, languageVersion, true);
      }
      return origGetSourceFile(
        fileName,
        languageVersion,
        onError,
        shouldCreateNewSourceFile,
      );
    };
    baseHost.fileExists = (fileName) =>
      overlayByNormPath.has(normalizePathKey(fileName)) ||
      ts.sys.fileExists(fileName);
    baseHost.readFile = (fileName) =>
      overlayByNormPath.get(normalizePathKey(fileName))?.text ??
      ts.sys.readFile(fileName);

    const existingNorm = new Set(
      parsedConfig.fileNames.map((f) => normalizePathKey(f)),
    );
    const extraFiles = [...overlayByNormPath.entries()]
      .filter(([norm]) => !existingNorm.has(norm))
      .map(([, entry]) => entry.abs);

    const mutatedProgram = ts.createProgram(
      [...parsedConfig.fileNames, ...extraFiles],
      parsedConfig.options,
      baseHost,
      baseProgram,
    );

    // Ensure every virtual probe file compiles cleanly with 0 TypeScript semantic errors
    for (const [rel] of virtualSources.entries()) {
      const sf = mutatedProgram.getSourceFile(path.join(repositoryRoot, rel));
      expect(sf, `overlay loaded ${rel}`).toBeDefined();
      const diags = mutatedProgram.getSemanticDiagnostics(sf!);
      expect(
        diags.map((d) => ts.flattenDiagnosticMessageText(d.messageText, "\n")),
        `semantic diagnostics for ${rel}`,
      ).toEqual([]);
    }

    const mutatedAudit = analyzeFrontendTypeCheckerProgram(
      mutatedProgram,
      registeredHandlers,
    );

    const observedSet = new Set(mutatedAudit.observedTypedInvokeKeys);
    for (const expectedKey of [
      "src/shared/platform/tauri/feature-ports/__probeExplicit.ts::get_agent_catalog",
      "src/shared/platform/tauri/feature-ports/__probeImplicit.ts::get_agent_catalog",
      "src/shared/platform/tauri/feature-ports/__probeNestedParenCast.ts::get_agent_catalog",
      "src/shared/platform/tauri/feature-ports/__probeDoubleCast.ts::get_agent_catalog",
      "src/shared/platform/tauri/feature-ports/__probeSatisfiesThenCast.ts::get_agent_catalog",
      "src/shared/platform/tauri/feature-ports/__probeNonNullCast.ts::get_agent_catalog",
      "src/shared/platform/tauri/feature-ports/__probeLocalAlias.ts::get_agent_catalog",
      "src/shared/platform/tauri/feature-ports/__probeVarDoubleCast.ts::get_agent_catalog",
      "src/shared/platform/tauri/feature-ports/__probeThenCast.ts::get_agent_catalog",
    ]) {
      expect(observedSet.has(expectedKey), expectedKey).toBe(true);
    }

    // Positive probe: narrowed `raw satisfies string` must NOT be flagged!
    expect(
      observedSet.has(
        "src/shared/platform/tauri/feature-ports/__probeValidNarrowedSatisfies.ts::get_agent_catalog",
      ),
    ).toBe(false);

    // Inline queryKey non-null, angle-bracket, and const-key bypasses caught in TS AST scanner too
    const probeQueryKeys = mutatedAudit.observedInlineQueryKeys.filter((k) =>
      k.startsWith("src/pages/agents/__probeInlineQueryKeyBypass.ts::"),
    );
    expect(probeQueryKeys).toHaveLength(3);

    // Structural escape + unregistered command probe
    const escapeViolations = mutatedAudit.structuralViolations.filter((v) =>
      v.location.startsWith("src/pages/agents/__probeEscape.ts:"),
    );
    expect(escapeViolations.length).toBe(2);

    // Bidirectional ratchet self-test: stale entry must fail loudly!
    const staleCheck = auditExactCountRatchet(
      new Map([["a::cmd", 1]]),
      [
        { key: "a::cmd", count: 1, reason: "active" },
        { key: "b::removed_cmd", count: 1, reason: "stale" },
      ],
      "stale-probe",
    );
    expect(staleCheck.stale).toHaveLength(1);
    expect(staleCheck.violations).toHaveLength(1);
  }, 20_000);
});
