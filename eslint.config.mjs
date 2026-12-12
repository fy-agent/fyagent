import path from "node:path";
import js from "@eslint/js";
import reactHooks from "eslint-plugin-react-hooks";
import reactRefresh from "eslint-plugin-react-refresh";
import globals from "globals";
import tseslint from "typescript-eslint";

const files = [
  "src/**/*.{ts,tsx}",
  "tests/renderer/**/*.{ts,tsx}",
  "tests/browser/**/*.{ts,tsx}",
  "tests/demo/**/*.{ts,tsx}",
  "config/**/*.ts",
];
const patterns = [
  {
    group: [
      "@/v2/**",
      "@/v3/**",
      "@/App",
      "@/components/**",
      "@/hooks/**",
      "@/lib/**",
      "@/i18n/**",
      "@/index.css",
    ],
    message:
      "Use the single renderer's domain, shared, page or widget owner; retired generation imports are not compatibility APIs.",
  },
];
const imports = {
  paths: [
    { name: "lucide-react", message: "Use the adopted Phosphor Icons." },
    { name: "glasscn-ui", message: "Use the shared Radix/material adapter." },
  ],
  patterns,
};

const TAURI_GLOBAL_RE = /^__TAURI(?:_INTERNALS|_IPC)?__$/u;
const RAW_ERROR_IDENT_RE =
  /^(?:err|error|rawError|hostError|cause|ex|exception|e)$/iu;
const APPROVED_ERROR_SANITIZERS = new Map([
  [
    "src/shared/features/helpers",
    new Set(["errorMessage", "sanitizeMcpConfigurationError"]),
  ],
  ["src/shared/features/skills", new Set(["skillUpdateErrorMessage"])],
]);

function resolveRepoModuleKey(importerFilename, specifier) {
  if (typeof specifier !== "string") return null;
  const clean = specifier.split(/[?#]/u, 1)[0].replace(/\.[cm]?[jt]sx?$/u, "");
  let resolved;
  if (clean.startsWith("@/")) {
    resolved = `src/${clean.slice(2)}`;
  } else if (clean.startsWith(".")) {
    const abs = path.resolve(path.dirname(importerFilename), clean);
    resolved = path.relative(process.cwd(), abs).split(path.sep).join("/");
  } else {
    return null;
  }
  return resolved.replace(/\/index$/u, "");
}

function unwrapTsAndChain(node) {
  let current = node;
  while (current) {
    if (
      current.type === "ChainExpression" ||
      current.type === "TSAsExpression" ||
      current.type === "TSNonNullExpression" ||
      current.type === "TSSatisfiesExpression" ||
      current.type === "TSTypeAssertion"
    ) {
      current = current.expression;
    } else {
      break;
    }
  }
  return current;
}

/**
 * Extracts ONLY a provable static string literal (string Literal or 0-expression
 * TemplateLiteral). Never treats an Identifier as a static string.
 */
function getStaticStringLiteral(node) {
  const unwrapped = unwrapTsAndChain(node);
  if (!unwrapped) return null;
  if (unwrapped.type === "Literal" && typeof unwrapped.value === "string") {
    return unwrapped.value;
  }
  if (
    unwrapped.type === "TemplateLiteral" &&
    unwrapped.expressions.length === 0 &&
    unwrapped.quasis.length === 1
  ) {
    return unwrapped.quasis[0].value.cooked ?? unwrapped.quasis[0].value.raw;
  }
  return null;
}

function getPropertyKeyName(node, computed, scope = null) {
  if (!node) return null;
  if (!computed) {
    if (node.type === "Identifier") return node.name;
    return getStaticStringLiteral(node);
  }
  return scope
    ? resolveStaticStringExpr(node, scope)
    : getStaticStringLiteral(node);
}

function resolveVariableInScope(scope, identName) {
  let current = scope;
  while (current) {
    const found = current.set.get(identName);
    if (found) return found;
    current = current.upper;
  }
  return null;
}

function resolveStaticStringExpr(node, scope, depth = 0, visited = new Set()) {
  if (!node || depth > 3) return null;
  const literal = getStaticStringLiteral(node);
  if (literal !== null) return literal;
  const unwrapped = unwrapTsAndChain(node);
  if (unwrapped?.type === "Identifier" && scope) {
    const variable = resolveVariableInScope(scope, unwrapped.name);
    if (!variable || visited.has(variable)) return null;
    visited.add(variable);
    if (variable.defs.length !== 1) return null;
    const def = variable.defs[0];
    if (
      def.type === "Variable" &&
      def.parent?.kind === "const" &&
      def.node?.init
    ) {
      return resolveStaticStringExpr(def.node.init, scope, depth + 1, visited);
    }
  }
  return null;
}

function getMemberPropertyName(memberNode, scope) {
  if (!memberNode || memberNode.type !== "MemberExpression") return null;
  if (!memberNode.computed) {
    return memberNode.property.type === "Identifier"
      ? memberNode.property.name
      : null;
  }
  return resolveStaticStringExpr(memberNode.property, scope);
}

function isTauriGlobalExpr(node, scope, depth = 0, visited = new Set()) {
  if (!node || depth > 3) return false;
  const unwrapped = unwrapTsAndChain(node);
  if (!unwrapped) return false;
  if (unwrapped.type === "Identifier") {
    if (TAURI_GLOBAL_RE.test(unwrapped.name)) return true;
    if (scope) {
      const variable = resolveVariableInScope(scope, unwrapped.name);
      if (variable && !visited.has(variable)) {
        visited.add(variable);
        for (const def of variable.defs) {
          if (def.type === "Variable" && def.node?.init) {
            if (isTauriGlobalExpr(def.node.init, scope, depth + 1, visited)) {
              return true;
            }
          }
        }
      }
    }
    return false;
  }
  if (unwrapped.type === "MemberExpression") {
    const prop = getMemberPropertyName(unwrapped, scope);
    return prop !== null && TAURI_GLOBAL_RE.test(prop);
  }
  return false;
}

function isTypeOnlyPosition(node) {
  let current = node;
  while (current && current.parent) {
    const parent = current.parent;
    if (
      parent.type.startsWith("TS") &&
      parent.type !== "TSAsExpression" &&
      parent.type !== "TSNonNullExpression" &&
      parent.type !== "TSSatisfiesExpression" &&
      parent.type !== "TSTypeAssertion"
    ) {
      return true;
    }
    if (
      (parent.type === "Property" ||
        parent.type === "PropertyDefinition" ||
        parent.type === "MethodDefinition") &&
      parent.key === current &&
      !parent.computed &&
      parent.parent?.type !== "ObjectPattern"
    ) {
      return true;
    }
    if (
      parent.type === "MemberExpression" &&
      parent.property === current &&
      !parent.computed
    ) {
      return true;
    }
    current = parent;
  }
  return false;
}

function isAllowedRuntimePresenceProbe(memberNode) {
  const parent = memberNode.parent;
  if (!parent) return false;
  // `typeof scope.__TAURI_INTERNALS__`
  if (parent.type === "UnaryExpression" && parent.operator === "typeof") {
    return true;
  }
  // `scope.__TAURI_INTERNALS__ !== null`, `=== null`, `!== undefined`, `=== undefined`
  if (
    parent.type === "BinaryExpression" &&
    (parent.operator === "===" ||
      parent.operator === "!==" ||
      parent.operator === "==" ||
      parent.operator === "!=")
  ) {
    const other = parent.left === memberNode ? parent.right : parent.left;
    if (
      (other.type === "Literal" && other.value === null) ||
      (other.type === "Identifier" && other.name === "undefined")
    ) {
      return true;
    }
  }
  // `!scope.__TAURI_INTERNALS__` or `Boolean(scope.__TAURI_INTERNALS__)`
  if (parent.type === "UnaryExpression" && parent.operator === "!") {
    return true;
  }
  if (
    parent.type === "CallExpression" &&
    parent.callee.type === "Identifier" &&
    parent.callee.name === "Boolean" &&
    parent.arguments.length === 1 &&
    parent.arguments[0] === memberNode
  ) {
    return true;
  }
  return false;
}

const fyagentGuardrailsPlugin = {
  rules: {
    "no-unsafe-user-facing-error": {
      meta: {
        type: "problem",
        schema: [
          {
            type: "object",
            properties: {
              forbidAll: { type: "boolean" },
            },
            additionalProperties: false,
          },
        ],
      },
      create(context) {
        const forbidAll = Boolean(context.options[0]?.forbidAll);
        const sourceCode = context.sourceCode;
        const userFacingLocalNames = new Set(["UserFacingError"]);
        const userFacingNamespaces = new Set();

        function isUserFacingCtor(
          callee,
          scope,
          depth = 0,
          visited = new Set(),
        ) {
          if (!callee || depth > 3) return false;
          const unwrapped = unwrapTsAndChain(callee);
          if (!unwrapped) return false;
          if (unwrapped.type === "Identifier") {
            if (userFacingLocalNames.has(unwrapped.name)) return true;
            if (scope) {
              const variable = resolveVariableInScope(scope, unwrapped.name);
              if (variable && !visited.has(variable)) {
                visited.add(variable);
                for (const def of variable.defs) {
                  if (def.type === "Variable" && def.node?.init) {
                    if (def.node.id?.type === "ObjectPattern") {
                      for (const prop of def.node.id.properties) {
                        if (
                          prop.type === "Property" &&
                          prop.value?.type === "Identifier" &&
                          prop.value.name === unwrapped.name &&
                          getPropertyKeyName(
                            prop.key,
                            prop.computed,
                            variable.scope ?? scope,
                          ) === "UserFacingError"
                        ) {
                          return true;
                        }
                      }
                    } else if (
                      isUserFacingCtor(def.node.init, scope, depth + 1, visited)
                    ) {
                      return true;
                    }
                  }
                }
              }
            }
            return false;
          }
          if (unwrapped.type === "MemberExpression") {
            const prop = getMemberPropertyName(unwrapped, scope);
            if (prop !== "UserFacingError") return false;
            const obj = unwrapTsAndChain(unwrapped.object);
            if (
              obj?.type === "Identifier" &&
              userFacingNamespaces.has(obj.name)
            ) {
              return true;
            }
            return true;
          }
          return false;
        }

        function isApprovedSanitizerCall(callNode, scope) {
          const callee = unwrapTsAndChain(callNode.callee);
          if (!callee) return false;

          if (callee.type === "Identifier") {
            const variable = resolveVariableInScope(scope, callee.name);
            if (!variable) return false;
            return variable.defs.some((def) => {
              if (
                def.type !== "ImportBinding" ||
                def.node.type !== "ImportSpecifier"
              ) {
                return false;
              }
              const moduleKey = resolveRepoModuleKey(
                context.filename,
                def.parent?.source?.value,
              );
              const allowedExports = moduleKey
                ? APPROVED_ERROR_SANITIZERS.get(moduleKey)
                : undefined;
              if (!allowedExports) return false;
              const importedName = getPropertyKeyName(def.node.imported, false);
              return importedName !== null && allowedExports.has(importedName);
            });
          }

          if (callee.type === "MemberExpression") {
            const prop = getMemberPropertyName(callee, scope);
            const obj = unwrapTsAndChain(callee.object);
            if (!prop || obj?.type !== "Identifier") return false;
            const variable = resolveVariableInScope(scope, obj.name);
            if (!variable) return false;
            return variable.defs.some((def) => {
              if (
                def.type !== "ImportBinding" ||
                def.node.type !== "ImportNamespaceSpecifier"
              ) {
                return false;
              }
              const moduleKey = resolveRepoModuleKey(
                context.filename,
                def.parent?.source?.value,
              );
              const allowedExports = moduleKey
                ? APPROVED_ERROR_SANITIZERS.get(moduleKey)
                : undefined;
              return Boolean(allowedExports?.has(prop));
            });
          }

          return false;
        }

        function isRawErrorBinding(identNode, scope, depth, visited) {
          if (depth > 3) return false;
          const variable = resolveVariableInScope(scope, identNode.name);
          if (variable) {
            if (visited.has(variable)) return false;
            visited.add(variable);

            for (const def of variable.defs) {
              if (
                def.type === "CatchClause" ||
                (def.type === "Parameter" && def.node?.type === "CatchClause")
              ) {
                return true;
              }
              if (def.type === "Parameter") {
                if (RAW_ERROR_IDENT_RE.test(identNode.name)) {
                  return true;
                }
              }
              if (def.type === "Variable" && def.node?.init) {
                const initNode = def.node.init;
                if (def.node.id?.type === "ObjectPattern") {
                  for (const prop of def.node.id.properties) {
                    if (
                      prop.type === "Property" &&
                      prop.value?.type === "Identifier" &&
                      prop.value.name === identNode.name
                    ) {
                      const keyName = getPropertyKeyName(
                        prop.key,
                        prop.computed,
                        variable.scope ?? scope,
                      );
                      if (
                        keyName === "message" &&
                        isRawErrorSource(initNode, scope, depth + 1, visited)
                      ) {
                        return true;
                      }
                    }
                  }
                } else if (
                  isTaintedErrorValue(initNode, scope, depth + 1, visited)
                ) {
                  return true;
                }
              }
            }
            return false;
          }
          return RAW_ERROR_IDENT_RE.test(identNode.name);
        }

        function isRawErrorSource(expr, scope, depth, visited) {
          const unwrapped = unwrapTsAndChain(expr);
          if (!unwrapped) return false;
          if (unwrapped.type === "Identifier") {
            return isRawErrorBinding(unwrapped, scope, depth, visited);
          }
          return false;
        }

        function isTaintedErrorValue(expr, scope, depth, visited) {
          if (!expr || depth > 4) return false;
          const unwrapped = unwrapTsAndChain(expr);
          if (!unwrapped) return false;

          if (unwrapped.type === "Identifier") {
            return isRawErrorBinding(unwrapped, scope, depth, visited);
          }
          if (unwrapped.type === "MemberExpression") {
            const prop = getMemberPropertyName(unwrapped, scope);
            if (
              prop === "message" &&
              isRawErrorSource(unwrapped.object, scope, depth + 1, visited)
            ) {
              return true;
            }
            return false;
          }
          if (unwrapped.type === "CallExpression") {
            if (isApprovedSanitizerCall(unwrapped, scope)) {
              return false;
            }
            const callee = unwrapTsAndChain(unwrapped.callee);
            if (callee?.type === "Identifier" && callee.name === "String") {
              return unwrapped.arguments.some((arg) =>
                isTaintedErrorValue(arg, scope, depth + 1, visited),
              );
            }
            if (callee?.type === "MemberExpression") {
              const method = getMemberPropertyName(callee, scope);
              if (
                method === "toString" &&
                isRawErrorSource(callee.object, scope, depth + 1, visited)
              ) {
                return true;
              }
              // Propagate taint across string/method receivers like `err.message.trim()`
              if (
                isTaintedErrorValue(callee.object, scope, depth + 1, visited)
              ) {
                return true;
              }
            }
            return unwrapped.arguments.some((arg) =>
              isTaintedErrorValue(arg, scope, depth + 1, visited),
            );
          }
          if (unwrapped.type === "TemplateLiteral") {
            return unwrapped.expressions.some((sub) =>
              isTaintedErrorValue(sub, scope, depth + 1, visited),
            );
          }
          if (
            unwrapped.type === "BinaryExpression" ||
            unwrapped.type === "LogicalExpression"
          ) {
            return (
              isTaintedErrorValue(unwrapped.left, scope, depth + 1, visited) ||
              isTaintedErrorValue(unwrapped.right, scope, depth + 1, visited)
            );
          }
          if (unwrapped.type === "ConditionalExpression") {
            return (
              isTaintedErrorValue(
                unwrapped.consequent,
                scope,
                depth + 1,
                visited,
              ) ||
              isTaintedErrorValue(
                unwrapped.alternate,
                scope,
                depth + 1,
                visited,
              )
            );
          }
          return false;
        }

        function isStaticStringCollectionExpr(expr, scope, depth) {
          if (!expr || depth > 2) return false;
          const unwrapped = unwrapTsAndChain(expr);
          if (!unwrapped) return false;
          if (unwrapped.type === "ArrayExpression") {
            return (
              unwrapped.elements.length > 0 &&
              unwrapped.elements.every(
                (el) =>
                  el !== null &&
                  el.type !== "SpreadElement" &&
                  getStaticStringLiteral(el) !== null,
              )
            );
          }
          if (
            unwrapped.type === "NewExpression" &&
            unwrapTsAndChain(unwrapped.callee)?.type === "Identifier" &&
            unwrapTsAndChain(unwrapped.callee).name === "Set" &&
            unwrapped.arguments.length === 1
          ) {
            return isStaticStringCollectionExpr(
              unwrapped.arguments[0],
              scope,
              depth + 1,
            );
          }
          if (unwrapped.type === "Identifier") {
            const variable = resolveVariableInScope(scope, unwrapped.name);
            if (!variable || variable.defs.length !== 1) return false;
            const def = variable.defs[0];
            return Boolean(
              def.type === "Variable" &&
                def.parent?.kind === "const" &&
                def.node?.init &&
                isStaticStringCollectionExpr(def.node.init, scope, depth + 1),
            );
          }
          return false;
        }

        function testGuardsIdentWithStaticAllowlist(
          testNode,
          identName,
          scope,
        ) {
          const unwrapped = unwrapTsAndChain(testNode);
          if (!unwrapped) return false;
          if (
            unwrapped.type === "LogicalExpression" &&
            unwrapped.operator === "&&"
          ) {
            return (
              testGuardsIdentWithStaticAllowlist(
                unwrapped.left,
                identName,
                scope,
              ) ||
              testGuardsIdentWithStaticAllowlist(
                unwrapped.right,
                identName,
                scope,
              )
            );
          }
          if (unwrapped.type === "CallExpression") {
            const callee = unwrapTsAndChain(unwrapped.callee);
            if (callee?.type === "MemberExpression") {
              const method = getMemberPropertyName(callee, scope);
              if (
                (method === "includes" || method === "has") &&
                unwrapped.arguments.length === 1
              ) {
                const arg = unwrapTsAndChain(unwrapped.arguments[0]);
                if (
                  arg?.type === "Identifier" &&
                  arg.name === identName &&
                  isStaticStringCollectionExpr(callee.object, scope, 0)
                ) {
                  return true;
                }
              }
            }
          }
          return false;
        }

        function isGuardedByStaticAllowlist(argNode, newExprNode, scope) {
          const unwrapped = unwrapTsAndChain(argNode);
          if (unwrapped?.type !== "Identifier") return false;
          let current = newExprNode;
          while (current && current.parent) {
            const parent = current.parent;
            if (
              parent.type === "IfStatement" &&
              parent.consequent === current &&
              testGuardsIdentWithStaticAllowlist(
                parent.test,
                unwrapped.name,
                scope,
              )
            ) {
              return true;
            }
            if (
              parent.type === "ConditionalExpression" &&
              parent.consequent === current &&
              testGuardsIdentWithStaticAllowlist(
                parent.test,
                unwrapped.name,
                scope,
              )
            ) {
              return true;
            }
            current = parent;
          }
          return false;
        }

        return {
          ImportSpecifier(node) {
            const importedName = getPropertyKeyName(node.imported, false);
            if (importedName !== "UserFacingError") return;
            userFacingLocalNames.add(node.local.name);
            if (forbidAll) {
              context.report({
                node,
                message:
                  "Transport adapters under src/shared/platform/** must never import UserFacingError; error sanitization belongs at the feature/UI boundary.",
              });
            }
          },
          ImportNamespaceSpecifier(node) {
            userFacingNamespaces.add(node.local.name);
          },
          ExportSpecifier(node) {
            if (!forbidAll) return;
            const localName = getPropertyKeyName(node.local, false);
            const exportedName = getPropertyKeyName(node.exported, false);
            if (
              localName === "UserFacingError" ||
              exportedName === "UserFacingError"
            ) {
              context.report({
                node,
                message:
                  "Transport adapters under src/shared/platform/** must never re-export UserFacingError.",
              });
            }
          },
          ObjectPattern(node) {
            if (!forbidAll) return;
            const scope = sourceCode.getScope(node);
            for (const prop of node.properties) {
              if (
                prop.type === "Property" &&
                getPropertyKeyName(prop.key, prop.computed, scope) ===
                  "UserFacingError"
              ) {
                context.report({
                  node: prop,
                  message:
                    "Transport adapters under src/shared/platform/** must never destructure UserFacingError; native/host errors are untrusted transport data.",
                });
              }
            }
          },
          MemberExpression(node) {
            if (!forbidAll) return;
            const scope = sourceCode.getScope(node);
            if (getMemberPropertyName(node, scope) !== "UserFacingError") {
              return;
            }
            // Avoid double-reporting when `new helpers.UserFacingError(...)` is already reported by NewExpression.
            if (
              node.parent?.type === "NewExpression" &&
              node.parent.callee === node
            ) {
              return;
            }
            context.report({
              node,
              message:
                "Transport adapters under src/shared/platform/** must never reference UserFacingError; native/host errors are untrusted transport data.",
            });
          },
          NewExpression(node) {
            const scope = sourceCode.getScope(node);
            if (!isUserFacingCtor(node.callee, scope)) return;
            if (forbidAll) {
              context.report({
                node,
                message:
                  "Transport adapters under src/shared/platform/** must never construct UserFacingError; native/host errors are untrusted transport data.",
              });
              return;
            }
            for (const arg of node.arguments) {
              if (isGuardedByStaticAllowlist(arg, node, scope)) {
                continue;
              }
              if (isTaintedErrorValue(arg, scope, 0, new Set())) {
                context.report({
                  node: arg,
                  message:
                    "Never wrap raw error objects or Error.message inside UserFacingError; compose validated local display text or pass through an approved domain sanitizer.",
                });
              }
            }
          },
        };
      },
    },
    "no-tauri-global-escape": {
      meta: {
        type: "problem",
        schema: [
          {
            type: "object",
            properties: {
              allowRuntimeDetection: { type: "boolean" },
            },
            additionalProperties: false,
          },
        ],
      },
      create(context) {
        const allowRuntimeDetection = Boolean(
          context.options[0]?.allowRuntimeDetection,
        );
        const sourceCode = context.sourceCode;

        return {
          MemberExpression(node) {
            const scope = sourceCode.getScope(node);
            const prop = getMemberPropertyName(node, scope);
            if (prop === "invoke" && isTauriGlobalExpr(node.object, scope)) {
              context.report({
                node,
                message:
                  "Use @tauri-apps/api/core invoke inside src/shared/platform/tauri adapters, never global __TAURI_INTERNALS__.invoke.",
              });
              return;
            }
            if (prop !== null && TAURI_GLOBAL_RE.test(prop)) {
              if (!allowRuntimeDetection) {
                context.report({
                  node,
                  message:
                    "Global Tauri runtime internals belong strictly inside reviewed runtime-detection owners (src/shared/platform/{runtime,shortcuts,tauri/fileDrop}.ts).",
                });
                return;
              }
              // Even inside runtime-detection owners, forbid passing/aliasing __TAURI_INTERNALS__ as a value;
              // allow only presence/type probes (typeof, === null, !== null, !, Boolean()).
              if (
                !isAllowedRuntimePresenceProbe(node) &&
                !(
                  node.parent?.type === "MemberExpression" &&
                  node.parent.object === node &&
                  getMemberPropertyName(node.parent, scope) === "invoke"
                )
              ) {
                context.report({
                  node,
                  message:
                    "Runtime-detection owners may only inspect __TAURI_INTERNALS__ via typeof / in / null-presence checks, never alias or forward the internal runtime object.",
                });
              }
            }
          },
          VariableDeclarator(node) {
            const scope = sourceCode.getScope(node);
            if (
              node.id.type === "ObjectPattern" &&
              isTauriGlobalExpr(node.init, scope)
            ) {
              for (const prop of node.id.properties) {
                if (prop.type === "Property") {
                  const keyName = getPropertyKeyName(
                    prop.key,
                    prop.computed,
                    scope,
                  );
                  if (keyName === "invoke") {
                    context.report({
                      node: prop,
                      message:
                        "Never destructure invoke from global __TAURI_INTERNALS__; use @tauri-apps/api/core invoke inside src/shared/platform/tauri adapters.",
                    });
                  }
                }
              }
            }
          },
          ObjectPattern(node) {
            const scope = sourceCode.getScope(node);
            for (const prop of node.properties) {
              if (prop.type === "Property") {
                const keyName = getPropertyKeyName(
                  prop.key,
                  prop.computed,
                  scope,
                );
                if (keyName !== null && TAURI_GLOBAL_RE.test(keyName)) {
                  context.report({
                    node: prop,
                    message:
                      "Never destructure global Tauri runtime internals; runtime-detection owners may only inspect presence via typeof / in / null checks.",
                  });
                }
              }
            }
          },
          BinaryExpression(node) {
            if (allowRuntimeDetection || node.operator !== "in") return;
            const scope = sourceCode.getScope(node);
            const leftKey = resolveStaticStringExpr(node.left, scope);
            if (leftKey !== null && TAURI_GLOBAL_RE.test(leftKey)) {
              context.report({
                node,
                message:
                  "Global Tauri runtime detection belongs strictly inside reviewed runtime-detection owners.",
              });
            }
          },
          CallExpression(node) {
            const scope = sourceCode.getScope(node);
            const callee = unwrapTsAndChain(node.callee);
            if (callee?.type === "MemberExpression") {
              const obj = unwrapTsAndChain(callee.object);
              const method = getMemberPropertyName(callee, scope);
              if (
                obj?.type === "Identifier" &&
                (obj.name === "Object" || obj.name === "Reflect") &&
                (method === "hasOwn" || method === "has" || method === "get") &&
                node.arguments.length >= 2
              ) {
                const keyArg = resolveStaticStringExpr(
                  node.arguments[1],
                  scope,
                );
                if (keyArg !== null && TAURI_GLOBAL_RE.test(keyArg)) {
                  if (!allowRuntimeDetection || method === "get") {
                    context.report({
                      node,
                      message:
                        method === "get"
                          ? "Never extract global Tauri runtime internals via Reflect.get."
                          : "Global Tauri runtime inspection belongs strictly inside reviewed runtime-detection owners.",
                    });
                  }
                }
              }
            }
          },
          Identifier(node) {
            if (allowRuntimeDetection) return;
            if (!TAURI_GLOBAL_RE.test(node.name)) return;
            if (isTypeOnlyPosition(node)) return;
            if (
              node.parent?.type === "Property" &&
              node.parent.key === node &&
              !node.parent.computed &&
              node.parent.parent?.type === "ObjectPattern"
            ) {
              return;
            }
            context.report({
              node,
              message:
                "Global Tauri runtime internals belong strictly inside reviewed runtime-detection owners.",
            });
          },
        };
      },
    },
    "no-inline-query-key": {
      meta: {
        type: "problem",
        schema: [],
      },
      create(context) {
        const sourceCode = context.sourceCode;
        return {
          Property(node) {
            if (node.parent?.type === "ObjectPattern") return;
            const scope = sourceCode.getScope(node);
            const keyName = getPropertyKeyName(node.key, node.computed, scope);
            if (keyName !== "queryKey") return;
            const value = unwrapTsAndChain(node.value);
            if (value?.type === "ArrayExpression") {
              context.report({
                node,
                message:
                  "Use the shared featureKeys factory from src/shared/features/queries.ts instead of inline queryKey array literals.",
              });
            }
          },
        };
      },
    },
  },
};

const baseRestrictedSyntax = [
  {
    selector: 'JSXAttribute[name.name="dangerouslySetInnerHTML"]',
    message:
      "Render untrusted or user strings as text; raw HTML injection via dangerouslySetInnerHTML is forbidden.",
  },
  {
    selector:
      'Property[computed=false][key.name="dangerouslySetInnerHTML"], Property[key.value="dangerouslySetInnerHTML"]',
    message:
      "Render untrusted or user strings as text; dangerouslySetInnerHTML props/spreads are forbidden.",
  },
  {
    selector:
      'AssignmentExpression[left.type="MemberExpression"][left.computed=false][left.property.name=/^(innerHTML|outerHTML)$/]',
    message: "Direct DOM HTML assignment (innerHTML/outerHTML) is forbidden.",
  },
  {
    selector:
      'AssignmentExpression[left.type="MemberExpression"][left.computed=true][left.property.value=/^(innerHTML|outerHTML)$/]',
    message: "Computed DOM HTML assignment (innerHTML/outerHTML) is forbidden.",
  },
  {
    selector:
      'AssignmentExpression[left.type="MemberExpression"][left.computed=true][left.property.type="TemplateLiteral"][left.property.expressions.length=0][left.property.quasis.0.value.raw=/^(innerHTML|outerHTML)$/]',
    message:
      "Template-computed DOM HTML assignment (innerHTML/outerHTML) is forbidden.",
  },
  {
    selector:
      'MemberExpression[computed=false][property.name="insertAdjacentHTML"]',
    message: "DOM insertAdjacentHTML injection is forbidden.",
  },
  {
    selector:
      'MemberExpression[computed=true][property.value="insertAdjacentHTML"]',
    message: "Computed DOM insertAdjacentHTML injection is forbidden.",
  },
  {
    selector:
      'MemberExpression[computed=true][property.type="TemplateLiteral"][property.expressions.length=0][property.quasis.0.value.raw="insertAdjacentHTML"]',
    message: "Template-computed DOM insertAdjacentHTML injection is forbidden.",
  },
  {
    selector:
      'CallExpression[callee.type="MemberExpression"][callee.object.name="document"][callee.computed=false][callee.property.name=/^(write|writeln)$/]',
    message: "document.write/writeln is forbidden.",
  },
  {
    selector:
      'CallExpression[callee.type="MemberExpression"][callee.object.name="document"][callee.computed=true][callee.property.value=/^(write|writeln)$/]',
    message: "Computed document.write/writeln is forbidden.",
  },
  {
    selector:
      'CallExpression[callee.type="MemberExpression"][callee.object.type="MemberExpression"][callee.object.property.name="document"][callee.computed=false][callee.property.name=/^(write|writeln)$/]',
    message: "window/globalThis.document.write/writeln is forbidden.",
  },
  {
    selector:
      'CallExpression[callee.type="MemberExpression"][callee.object.type="MemberExpression"][callee.object.property.name="document"][callee.computed=true][callee.property.value=/^(write|writeln)$/]',
    message: "Computed window/globalThis.document.write/writeln is forbidden.",
  },
];

const tauriRuntimeDetectionOwners = [
  "src/shared/platform/runtime.ts",
  "src/shared/platform/shortcuts.ts",
  "src/shared/platform/tauri/fileDrop.ts",
];

const queryKeyFactoryAndLegacyFiles = [
  "src/shared/features/queries.ts",
  "src/domain/configuration/modelsDev.ts",
  "src/pages/sessions/Page.tsx",
  "src/shared/features/useAppVersion.ts",
];

const strictSrcRules = {
  "no-eval": "error",
  "no-implied-eval": "error",
  "no-new-func": "error",
  "@typescript-eslint/ban-ts-comment": [
    "error",
    {
      "ts-ignore": true,
      "ts-nocheck": true,
      "ts-check": false,
      "ts-expect-error": "allow-with-description",
      minimumDescriptionLength: 10,
    },
  ],
};

export default [
  {
    ignores: [
      "dist/**",
      "node_modules/**",
      "playwright-report/**",
      "test-results/**",
      ".worktrees/**",
    ],
  },
  { ...js.configs.recommended, files },
  {
    ...js.configs.recommended,
    files: ["config/**/*.cjs"],
    languageOptions: { sourceType: "commonjs", globals: globals.node },
  },
  ...tseslint.configs.recommended.map((config) => ({ ...config, files })),
  {
    files,
    languageOptions: {
      ecmaVersion: "latest",
      sourceType: "module",
      globals: { ...globals.browser, ...globals.node },
    },
  },
  { ...reactHooks.configs.flat.recommended, files },
  { ...reactRefresh.configs.vite, files: ["src/{dev,pages,widgets}/**/*.tsx"] },
  {
    files: ["src/**/*.{ts,tsx}"],
    plugins: {
      "fyagent-guardrails": fyagentGuardrailsPlugin,
    },
    rules: {
      ...strictSrcRules,
      "no-restricted-imports": ["error", imports],
      "no-restricted-syntax": ["error", ...baseRestrictedSyntax],
      "fyagent-guardrails/no-unsafe-user-facing-error": [
        "error",
        { forbidAll: false },
      ],
      "fyagent-guardrails/no-tauri-global-escape": [
        "error",
        { allowRuntimeDetection: false },
      ],
      "fyagent-guardrails/no-inline-query-key": "error",
    },
  },
  {
    files: ["src/shared/platform/**/*.{ts,tsx}"],
    rules: {
      "fyagent-guardrails/no-unsafe-user-facing-error": [
        "error",
        { forbidAll: true },
      ],
    },
  },
  {
    files: tauriRuntimeDetectionOwners,
    rules: {
      "fyagent-guardrails/no-tauri-global-escape": [
        "error",
        { allowRuntimeDetection: true },
      ],
    },
  },
  {
    files: queryKeyFactoryAndLegacyFiles,
    ignores: ["src/shared/platform/**/*.{ts,tsx}"],
    rules: {
      "fyagent-guardrails/no-inline-query-key": "off",
    },
  },
  {
    files: ["src/**/*.{ts,tsx}"],
    ignores: ["src/shared/platform/tauri/**/*.{ts,tsx}"],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          ...imports,
          patterns: [
            ...patterns,
            {
              group: ["@tauri-apps/*", "@tauri-apps/**"],
              message: "Tauri imports belong to shared/platform/tauri only.",
            },
          ],
        },
      ],
    },
  },
];
