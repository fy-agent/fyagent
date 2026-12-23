import type { ReactNode } from "react";
import type { PersonaScope } from "../../shared/features/persona";
export type CatalogKind =
  | "instruction"
  | "role"
  | "method"
  | "rule"
  | "skill"
  | "tool"
  | "memory";
export type CatalogMode = "always" | "conditional" | "manual";
export interface CatalogEntry {
  id: string;
  kind: CatalogKind;
  title: string;
  body: string;
  source: string;
  scope: PersonaScope | "shared";
  usage: CatalogMode;
  condition?: string;
  targets: string[];
  state: "review" | "kept" | "assigned" | "shelved";
  detail?: ReactNode;
  actions: ReactNode;
  selectable?: boolean;
}
export interface CatalogSource {
  entries: CatalogEntry[];
  loading: boolean;
  error?: string;
  overlay?: ReactNode;
  refresh: () => void;
}
export interface PersonaHomeProps {
  entries: CatalogEntry[];
  loading: boolean;
  error?: string;
  toolbar: ReactNode;
  overlay?: ReactNode;
  onRefresh: () => void;
  onNew: () => void;
  onAssign: (ids: string[]) => void;
  busy: boolean;
}
