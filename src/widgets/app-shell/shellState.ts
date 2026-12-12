import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
} from "react";

import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { useMediaQuery } from "../../shared/ui/useMediaQuery";

export type ShellLayoutMode = "wide" | "icon-rail" | "compact-menu";

export type ShellDialogKind =
  | "system-safety"
  | "command-palette"
  | "project-context"
  | "compact-nav"
  | "about"
  | "change-history"
  | "database-recovery"
  | "workspace-transfer"
  | "usage-quota";

export interface ShellAnomalySignal {
  readonly id: string;
  readonly label: string;
  readonly tone: "warning" | "danger" | "accent";
  readonly onActivate: () => void;
}

export interface ProjectContextOption {
  readonly id: string;
  readonly label: string;
  readonly summary: string;
  readonly active?: boolean;
}

export type ShellOriginRefs = Readonly<
  Record<ShellDialogKind, DialogOriginRef>
>;

export interface ShellContextValue {
  readonly shellMode: ShellLayoutMode;
  readonly activeDialog: ShellDialogKind | null;
  readonly mountedDialogs: ReadonlySet<ShellDialogKind>;
  readonly originRefs: ShellOriginRefs;
  readonly openDialog: (
    kind: ShellDialogKind,
    origin?: HTMLElement | null,
  ) => void;
  readonly closeDialog: (kind?: ShellDialogKind) => void;
}

export const ShellContext = createContext<ShellContextValue | null>(null);

export function useDetectedShellMode(): ShellLayoutMode {
  const isCompactWidth = useMediaQuery("(max-width: 640px)");
  const isCompactHeight = useMediaQuery("(max-height: 420px)");
  const isNarrowWidth = useMediaQuery("(max-width: 1023px)");
  if (isCompactWidth || isCompactHeight) return "compact-menu";
  if (isNarrowWidth) return "icon-rail";
  return "wide";
}

export function useShellController(): ShellContextValue {
  const shellMode = useDetectedShellMode();
  const [activeDialog, setActiveDialog] = useState<ShellDialogKind | null>(
    null,
  );
  const [mountedDialogs, setMountedDialogs] = useState<
    ReadonlySet<ShellDialogKind>
  >(() => new Set());

  const systemSafety = useRef<HTMLElement | null>(null);
  const commandPalette = useRef<HTMLElement | null>(null);
  const projectContext = useRef<HTMLElement | null>(null);
  const compactNav = useRef<HTMLElement | null>(null);
  const about = useRef<HTMLElement | null>(null);
  const changeHistory = useRef<HTMLElement | null>(null);
  const databaseRecovery = useRef<HTMLElement | null>(null);
  const workspaceTransfer = useRef<HTMLElement | null>(null);
  const usageQuota = useRef<HTMLElement | null>(null);

  const originRefs = useMemo<ShellOriginRefs>(
    () => ({
      "system-safety": systemSafety,
      "command-palette": commandPalette,
      "project-context": projectContext,
      "compact-nav": compactNav,
      about,
      "change-history": changeHistory,
      "database-recovery": databaseRecovery,
      "workspace-transfer": workspaceTransfer,
      "usage-quota": usageQuota,
    }),
    [],
  );

  const openDialog = useCallback(
    (kind: ShellDialogKind, origin?: HTMLElement | null) => {
      if (origin !== undefined) {
        switch (kind) {
          case "system-safety":
            systemSafety.current = origin;
            break;
          case "command-palette":
            commandPalette.current = origin;
            break;
          case "project-context":
            projectContext.current = origin;
            break;
          case "compact-nav":
            compactNav.current = origin;
            break;
          case "about":
            about.current = origin;
            break;
          case "change-history":
            changeHistory.current = origin;
            break;
          case "database-recovery":
            databaseRecovery.current = origin;
            break;
          case "workspace-transfer":
            workspaceTransfer.current = origin;
            break;
          case "usage-quota":
            usageQuota.current = origin;
            break;
        }
      }
      setMountedDialogs((current) => {
        if (current.has(kind)) return current;
        const next = new Set(current);
        next.add(kind);
        return next;
      });
      setActiveDialog(kind);
    },
    [],
  );

  const closeDialog = useCallback((kind?: ShellDialogKind) => {
    setActiveDialog((current) => {
      if (kind && current !== kind) return current;
      return null;
    });
  }, []);

  return useMemo<ShellContextValue>(
    () => ({
      shellMode,
      activeDialog,
      mountedDialogs,
      originRefs,
      openDialog,
      closeDialog,
    }),
    [
      activeDialog,
      closeDialog,
      mountedDialogs,
      openDialog,
      originRefs,
      shellMode,
    ],
  );
}

export function useOptionalShellContext(): ShellContextValue | null {
  return useContext(ShellContext);
}
