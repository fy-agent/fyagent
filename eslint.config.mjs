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
const baseRestrictedSyntax = [
  {
    selector: 'JSXAttribute[name.name="dangerouslySetInnerHTML"]',
    message:
      "Render untrusted or user strings as text; raw HTML injection via dangerouslySetInnerHTML is forbidden.",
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
      'CallExpression[callee.type="MemberExpression"][callee.computed=false][callee.property.name="insertAdjacentHTML"]',
    message: "DOM insertAdjacentHTML injection is forbidden.",
  },
  {
    selector:
      'CallExpression[callee.type="MemberExpression"][callee.computed=true][callee.property.value="insertAdjacentHTML"]',
    message: "Computed DOM insertAdjacentHTML injection is forbidden.",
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
      'CallExpression[callee.type="MemberExpression"][callee.property.name="invoke"][callee.object.property.name=/^__TAURI(_INTERNALS|_IPC)?__$/]',
    message:
      "Use @tauri-apps/api/core invoke inside shared/platform/tauri adapters, never global __TAURI_INTERNALS__.invoke.",
  },
  {
    selector:
      'CallExpression[callee.type="MemberExpression"][callee.property.value="invoke"][callee.object.property.value=/^__TAURI(_INTERNALS|_IPC)?__$/]',
    message:
      "Use @tauri-apps/api/core invoke inside shared/platform/tauri adapters, never computed __TAURI_INTERNALS__['invoke'].",
  },
  {
    selector:
      'CallExpression[callee.type="MemberExpression"][callee.property.value="invoke"][callee.object.property.name=/^__TAURI(_INTERNALS|_IPC)?__$/]',
    message:
      "Use @tauri-apps/api/core invoke inside shared/platform/tauri adapters, never __TAURI_INTERNALS__['invoke'].",
  },
];
const tauriGlobalEscapeSyntax = [
  {
    selector:
      "MemberExpression[computed=false][property.name=/^__TAURI(_INTERNALS|_IPC)?__$/]",
    message:
      "Global Tauri runtime internals belong strictly inside src/shared/platform/**.",
  },
  {
    selector:
      "MemberExpression[computed=true][property.value=/^__TAURI(_INTERNALS|_IPC)?__$/]",
    message:
      "Computed global Tauri runtime internals belong strictly inside src/shared/platform/**.",
  },
  {
    selector:
      'BinaryExpression[operator="in"][left.value=/^__TAURI(_INTERNALS|_IPC)?__$/]',
    message:
      "Global Tauri runtime detection belongs strictly inside src/shared/platform/**.",
  },
];
const inlineQueryKeySyntax = [
  {
    selector:
      'Property[computed=false][key.name="queryKey"][value.type="ArrayExpression"]',
    message:
      "Use the shared featureKeys factory from src/shared/features/queries.ts instead of inline queryKey array literals.",
  },
  {
    selector:
      'Property[computed=true][key.value="queryKey"][value.type="ArrayExpression"]',
    message:
      "Use the shared featureKeys factory from src/shared/features/queries.ts instead of computed inline queryKey array literals.",
  },
  {
    selector:
      'Property[key.name="queryKey"][value.type=/^(TSAsExpression|TSSatisfiesExpression)$/][value.expression.type="ArrayExpression"]',
    message:
      "Use the shared featureKeys factory from src/shared/features/queries.ts instead of asserted inline queryKey array literals.",
  },
  {
    selector:
      'Property[computed=true][key.value="queryKey"][value.type=/^(TSAsExpression|TSSatisfiesExpression)$/][value.expression.type="ArrayExpression"]',
    message:
      "Use the shared featureKeys factory from src/shared/features/queries.ts instead of asserted computed inline queryKey array literals.",
  },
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
    rules: {
      ...strictSrcRules,
      "no-restricted-imports": ["error", imports],
    },
  },
  {
    files: ["src/shared/platform/**/*.{ts,tsx}"],
    rules: {
      "no-restricted-syntax": [
        "error",
        ...baseRestrictedSyntax,
        ...inlineQueryKeySyntax,
      ],
    },
  },
  {
    files: queryKeyFactoryAndLegacyFiles,
    rules: {
      "no-restricted-syntax": [
        "error",
        ...baseRestrictedSyntax,
        ...tauriGlobalEscapeSyntax,
      ],
    },
  },
  {
    files: ["src/**/*.{ts,tsx}"],
    ignores: [
      "src/shared/platform/**/*.{ts,tsx}",
      ...queryKeyFactoryAndLegacyFiles,
    ],
    rules: {
      "no-restricted-syntax": [
        "error",
        ...baseRestrictedSyntax,
        ...tauriGlobalEscapeSyntax,
        ...inlineQueryKeySyntax,
      ],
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
