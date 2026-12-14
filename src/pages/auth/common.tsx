import { GithubLogoIcon } from "@phosphor-icons/react/dist/csr/GithubLogo";
import { useRef, type ReactNode } from "react";

import {
  getAgentBrand,
  type AgentBrandAsset,
} from "../../shared/assets/agents";
import fyagentMarkUrl from "../../shared/assets/fyagent-y-mark-transparent-128.png";
import { resolveModelVendorIcon } from "../../shared/assets/models";
import type {
  ManagedAuthConsumer,
  ManagedAuthProvider,
  ManagedAuthReasonCode,
} from "../../shared/features/managed-auth";
import { BrandIconFrame } from "../../shared/ui/catalog";
import { SelectionLens } from "../../shared/ui/SelectionLens";
import { usePressFeedback } from "../../shared/ui/usePressFeedback";
import { Badge } from "../../shared/ui/primitives";
import {
  accountHealthPresentation,
  managedAuthProviderLabel,
  uniqueManagedAuthReasonCopies,
  type AuthTone,
} from "./presentation";

const FYAGENT_PROXY_BRAND: AgentBrandAsset = {
  iconUrl: fyagentMarkUrl,
  list: {
    opticalScale: 0.9,
    background: "transparent",
    corner: "none",
  },
  detail: {
    opticalScale: 0.9,
    background: "transparent",
    corner: "none",
  },
};

function consumerBrandAsset(consumer: ManagedAuthConsumer): AgentBrandAsset {
  switch (consumer) {
    case "codex":
      return getAgentBrand("codex");
    case "grokbuild":
      return getAgentBrand("grokbuild");
    case "opencode":
      return getAgentBrand("opencode");
    case "fyagent_proxy":
      return FYAGENT_PROXY_BRAND;
  }
}

export function ConsumerBrandMark({
  consumer,
  size = "list",
}: {
  consumer: ManagedAuthConsumer;
  size?: "list" | "detail";
}) {
  return <BrandIconFrame asset={consumerBrandAsset(consumer)} size={size} />;
}

export function ProviderMark({
  provider,
  size = "list",
}: {
  provider: ManagedAuthProvider;
  size?: "list" | "detail";
}) {
  const label = managedAuthProviderLabel(provider);
  if (provider === "github_copilot") {
    return (
      <span className="fy-auth-provider-mark" data-size={size} aria-hidden>
        <GithubLogoIcon weight="fill" />
      </span>
    );
  }
  const iconUrl = resolveModelVendorIcon(
    provider === "openai" ? "gpt" : "grok",
    label,
  );
  return (
    <span className="fy-auth-provider-mark" data-size={size} aria-hidden>
      <img src={iconUrl} alt="" />
    </span>
  );
}

export function StatusBadge({
  label,
  tone,
}: {
  label: string;
  tone: AuthTone;
}) {
  return <Badge tone={tone}>{label}</Badge>;
}

export function AccountHealthBadge({
  health,
}: {
  health: Parameters<typeof accountHealthPresentation>[0];
}) {
  const presentation = accountHealthPresentation(health);
  return <StatusBadge {...presentation} />;
}

export function AuthListItem({
  selected,
  label,
  summary,
  leading,
  trailing,
  onSelect,
  testId,
}: {
  selected: boolean;
  label: string;
  summary: ReactNode;
  leading: ReactNode;
  trailing?: ReactNode;
  onSelect: () => void;
  testId?: string;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  const labelRef = useRef<HTMLSpanElement>(null);
  usePressFeedback(ref, false, labelRef);
  return (
    <div role="listitem">
      <button
        ref={ref}
        type="button"
        className="fy-auth-list-item"
        aria-current={selected ? "true" : undefined}
        aria-label={
          typeof summary === "string" ? `${label}，${summary}` : label
        }
        onClick={onSelect}
        data-testid={testId}
      >
        <SelectionLens active={selected} />
        {leading}
        <span ref={labelRef} className="fy-auth-list-item-copy">
          <strong title={label}>{label}</strong>
          <span>{summary}</span>
        </span>
        {trailing ? (
          <span className="fy-auth-list-item-trailing">{trailing}</span>
        ) : null}
      </button>
    </div>
  );
}

export function DefinitionRow({
  label,
  children,
}: {
  label: string;
  children: ReactNode;
}) {
  return (
    <>
      <dt>{label}</dt>
      <dd>{children}</dd>
    </>
  );
}

export function ReasonList({ reasons }: { reasons: ManagedAuthReasonCode[] }) {
  const copies = uniqueManagedAuthReasonCopies(reasons);
  if (copies.length === 0) return null;
  return (
    <ul className="fy-auth-reason-list">
      {copies.map((copy) => (
        <li key={copy}>{copy}</li>
      ))}
    </ul>
  );
}
