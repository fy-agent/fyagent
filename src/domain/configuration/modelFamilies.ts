const KNOWN_TYPE_ORDER = [
  "gpt",
  "claude",
  "gemini",
  "grok",
  "deepseek",
  "qwen",
  "kimi",
  "glm",
  "llama",
  "mistral",
  "doubao",
  "minimax",
  "command",
  "image",
] as const;

const KNOWN_TYPE_INDEX = new Map<string, number>(
  KNOWN_TYPE_ORDER.map((type, index) => [type, index]),
);

const TYPE_MATCHERS: ReadonlyArray<{
  type: (typeof KNOWN_TYPE_ORDER)[number];
  pattern: RegExp;
}> = [
  {
    type: "image",
    pattern:
      /^(gpt-image(?:[-._]|$)|dall-e(?:[-._]|$)|imagen(?:[-._]|$)|flux(?:[-._]|$)|.*-image(?:[-._]|$))/i,
  },
  { type: "gpt", pattern: /^(gpt|chatgpt|o[1-9](?:\b|[-._]))/i },
  { type: "claude", pattern: /^claude/i },
  { type: "gemini", pattern: /^gemini/i },
  { type: "grok", pattern: /^grok/i },
  { type: "deepseek", pattern: /^deepseek/i },
  { type: "qwen", pattern: /^qwen/i },
  { type: "kimi", pattern: /^(kimi|moonshot)/i },
  { type: "glm", pattern: /^(glm|chatglm)/i },
  { type: "llama", pattern: /^llama/i },
  { type: "mistral", pattern: /^(mistral|mixtral|codestral|pixtral)/i },
  { type: "doubao", pattern: /^(doubao|ep-)/i },
  { type: "minimax", pattern: /^minimax/i },
  { type: "command", pattern: /^command/i },
];

export type ModelIdGroup = {
  type: string;
  ids: string[];
};

function modelLeaf(modelId: string): string {
  const separator = modelId.lastIndexOf("/");
  return separator === -1 ? modelId : modelId.slice(separator + 1);
}

export function classifyModelType(modelId: string): string {
  const trimmed = modelId.trim();
  if (!trimmed) return "other";
  const leaf = modelLeaf(trimmed);
  for (const { type, pattern } of TYPE_MATCHERS) {
    if (pattern.test(leaf) || pattern.test(trimmed)) return type;
  }
  const token = leaf.match(/^[A-Za-z][A-Za-z0-9]*/u);
  return token ? token[0].toLocaleLowerCase("en-US") : "other";
}

function compareModelTypes(left: string, right: string): number {
  const leftIndex = KNOWN_TYPE_INDEX.get(left);
  const rightIndex = KNOWN_TYPE_INDEX.get(right);
  if (leftIndex !== undefined && rightIndex !== undefined) {
    return leftIndex - rightIndex;
  }
  if (leftIndex !== undefined) return -1;
  if (rightIndex !== undefined) return 1;
  if (left === "other") return 1;
  if (right === "other") return -1;
  return left.localeCompare(right, "en-US");
}

export function groupModelIds(ids: readonly string[]): ModelIdGroup[] {
  const groups = new Map<string, string[]>();
  const seen = new Set<string>();

  for (const raw of ids) {
    const id = raw.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const type = classifyModelType(id);
    const current = groups.get(type);
    if (current) current.push(id);
    else groups.set(type, [id]);
  }

  return [...groups.entries()]
    .sort(([left], [right]) => compareModelTypes(left, right))
    .map(([type, groupedIds]) => ({ type, ids: groupedIds }));
}
