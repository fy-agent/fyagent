import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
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

export type ShellAnchorSlot = "side-safety" | "compact-nav";

export interface ShellContextValue {
  readonly shellMode: ShellLayoutMode;
  readonly activeDialog: ShellDialogKind | null;
  readonly mountedDialogs: ReadonlySet<ShellDialogKind>;
  readonly originRefs: ShellOriginRefs;
  readonly registerShellAnchor: (
    slot: ShellAnchorSlot,
    element: HTMLElement | null,
  ) => void;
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

  const shellAnchors = useRef<Record<ShellAnchorSlot, HTMLElement | null>>({
    "side-safety": null,
    "compact-nav": null,
  });

  const syncDisconnectedReturnTargets = useCallback(
    (fallback: HTMLElement | null) => {
      if (!fallback?.isConnected) return;
      const refs: readonly DialogOriginRef[] = [
        systemSafety,
        about,
        changeHistory,
        databaseRecovery,
        workspaceTransfer,
        usageQuota,
      ];
      for (const ref of refs) {
        if (ref.current && !ref.current.isConnected) {
          ref.returnTarget = fallback;
        }
      }
    },
    [],
  );

  const registerShellAnchor = useCallback(
    (slot: ShellAnchorSlot, element: HTMLElement | null) => {
      shellAnchors.current[slot] = element;
      if (element) {
        syncDisconnectedReturnTargets(element);
      }
    },
    [syncDisconnectedReturnTargets],
  );

  // Tie the menu to compact mode. Updating state during render can lose the
  // next media-query notification when the window returns to its original size.
  useLayoutEffect(() => {
    if (shellMode !== "compact-menu") return;
    return () => {
      setActiveDialog((current) =>
        current === "compact-nav" ? null : current,
      );
    };
  }, [shellMode]);

  useEffect(() => {
    const preferredAnchor =
      shellMode === "compact-menu"
        ? shellAnchors.current["compact-nav"]
        : shellAnchors.current["side-safety"];
    syncDisconnectedReturnTargets(preferredAnchor);
  }, [shellMode, syncDisconnectedReturnTargets]);

  const openDialog = useCallback(
    (kind: ShellDialogKind, origin?: HTMLElement | null) => {
      if (origin !== undefined) {
        const targetRef = originRefs[kind];
        targetRef.current = origin;
        if (targetRef.returnTarget && !targetRef.returnTarget.isConnected) {
          delete targetRef.returnTarget;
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
    [originRefs],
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
      registerShellAnchor,
      openDialog,
      closeDialog,
    }),
    [
      activeDialog,
      closeDialog,
      mountedDialogs,
      openDialog,
      originRefs,
      registerShellAnchor,
      shellMode,
    ],
  );
}

export function useOptionalShellContext(): ShellContextValue | null {
  return useContext(ShellContext);
}
