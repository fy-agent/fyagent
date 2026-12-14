import {
  type QueryClient,
  QueryClientProvider,
  focusManager,
} from "@tanstack/react-query";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

import { FeatureQueryClient } from "./queryReads";
import { AppUpdaterContext } from "./app-updater";
import { createAppUpdaterStore } from "./app-updater-store";
import { createFeaturePorts } from "../platform/features";
import { detectRuntime } from "../platform/runtime";
import { errorMessage } from "./helpers";
import type { FeaturePorts } from "./ports";
import type { SkillTargetId } from "./types";
import { ToastViewport, type ToastMessage } from "../ui/ToastViewport";

interface FeatureContextValue {
  ports: FeaturePorts;
  installTarget: SkillTargetId;
  setInstallTarget: (target: SkillTargetId) => void;
  notify: (message: Omit<ToastMessage, "id">) => number;
  dismissToast: (id: number) => void;
}

export interface OpenExternalOptions {
  errorTitle?: string;
  onOpened?: () => void;
}

interface ExternalOpenContextValue {
  openExternal: (url: string, options?: OpenExternalOptions) => Promise<void>;
  openingUrl: string | null;
}

// Track only editor identities. Draft text stays in the editor that owns it.
const EditingContext = createContext(false);
const ReportEditingContext = createContext<
  ((owner: string, active: boolean) => void) | null
>(null);
export function useProjectEditing() {
  return useContext(EditingContext);
}
export function useReportProjectEditing(owner: string, active: boolean) {
  const report = useContext(ReportEditingContext);
  useEffect(() => {
    if (!report || !active) return;
    report(owner, true);
    return () => report(owner, false);
  }, [owner, active, report]);
}
function ProjectEditingProvider({ children }: { children: ReactNode }) {
  const [owners, setOwners] = useState<readonly string[]>([]);
  const report = useCallback((owner: string, active: boolean) => {
    setOwners((ids) =>
      active
        ? ids.includes(owner)
          ? ids
          : [...ids, owner]
        : ids.filter((id) => id !== owner),
    );
  }, []);
  return (
    <ReportEditingContext.Provider value={report}>
      <EditingContext.Provider value={owners.length > 0}>
        {children}
      </EditingContext.Provider>
    </ReportEditingContext.Provider>
  );
}
const FeatureContext = createContext<FeatureContextValue | null>(null);
const ExternalOpenContext = createContext<ExternalOpenContextValue | null>(
  null,
);

function createFeatureQueryClient(ports: FeaturePorts): QueryClient {
  if (detectRuntime().isNative) {
    // The main WebView stays document.hidden until frontend-ready. TanStack
    // Query otherwise pauses retries on that visibility state and deadlocks
    // the native reveal watchdog.
    focusManager.setFocused(true);
  }
  return new FeatureQueryClient(ports, {
    defaultOptions: {
      queries: { staleTime: 15_000, retry: 1, refetchOnWindowFocus: false },
      mutations: { retry: 0 },
    },
  });
}

export function FeatureProvider({
  children,
  ports: injectedPorts,
}: {
  children: ReactNode;
  ports?: FeaturePorts;
}) {
  const ports = useMemo(
    () => injectedPorts ?? createFeaturePorts(),
    [injectedPorts],
  );
  const updater = useMemo(() => createAppUpdaterStore(ports), [ports]);
  useEffect(() => updater.connect(), [updater]);
  const queryClient = useMemo(() => createFeatureQueryClient(ports), [ports]);
  const [installTarget, setInstallTarget] = useState<SkillTargetId>("claude");
  const [toasts, setToasts] = useState<ToastMessage[]>([]);
  const toastTimers = useRef(new Map<number, number>());
  const dismissToast = useCallback((id: number) => {
    const timer = toastTimers.current.get(id);
    if (timer !== undefined) {
      window.clearTimeout(timer);
      toastTimers.current.delete(id);
    }
    setToasts((current) => current.filter((toast) => toast.id !== id));
  }, []);
  const notify = useCallback((message: Omit<ToastMessage, "id">) => {
    const id = Date.now() + Math.random();
    setToasts((current) => [...current, { ...message, id }]);
    const timer = window.setTimeout(() => {
      toastTimers.current.delete(id);
      setToasts((current) => current.filter((toast) => toast.id !== id));
    }, 4200);
    toastTimers.current.set(id, timer);
    return id;
  }, []);
  useEffect(
    () => () => {
      for (const timer of toastTimers.current.values())
        window.clearTimeout(timer);
      toastTimers.current.clear();
    },
    [],
  );
  const value = useMemo(
    () => ({ ports, installTarget, setInstallTarget, notify, dismissToast }),
    [dismissToast, installTarget, notify, ports],
  );
  const openLock = useRef(false);
  const [openingUrl, setOpeningUrl] = useState<string | null>(null);
  const openExternal = useCallback(
    async (url: string, options?: OpenExternalOptions) => {
      if (openLock.current) return;
      openLock.current = true;
      setOpeningUrl(url);
      try {
        await ports.settings.openExternal(url);
      } catch (error) {
        notify({
          tone: "error",
          title: options?.errorTitle ?? "无法打开链接",
          description: errorMessage(error),
        });
        return;
      } finally {
        openLock.current = false;
        setOpeningUrl(null);
      }
      options?.onOpened?.();
    },
    [notify, ports.settings],
  );
  const openValue = useMemo(
    () => ({ openExternal, openingUrl }),
    [openExternal, openingUrl],
  );

  return (
    <QueryClientProvider client={queryClient}>
      <FeatureContext.Provider value={value}>
        <ExternalOpenContext.Provider value={openValue}>
          <AppUpdaterContext.Provider value={updater}>
            <ProjectEditingProvider>{children}</ProjectEditingProvider>
          </AppUpdaterContext.Provider>
          <ToastViewport messages={toasts} />
        </ExternalOpenContext.Provider>
      </FeatureContext.Provider>
    </QueryClientProvider>
  );
}

export function useOptionalFeatures() {
  return useContext(FeatureContext);
}

export function useFeatures(): FeatureContextValue {
  const context = useOptionalFeatures();
  if (!context)
    throw new Error("useFeatures must be used within FeatureProvider");
  return context;
}

export function useOpenExternal(): ExternalOpenContextValue {
  const context = useContext(ExternalOpenContext);
  if (!context)
    throw new Error("useOpenExternal must be used within FeatureProvider");
  return context;
}

// Only override the task transport. The query client, local notifications
// and native authority continue to belong to the original feature provider.
const TaskScope = createContext<string | null>(null);
export function useTaskScope() {
  return useContext(TaskScope);
}
export function ProjectTaskScope({
  scope,
  children,
}: {
  scope: string | null;
  children: ReactNode;
}) {
  const features = useFeatures();
  const value = useMemo(() => {
    const task = features.ports.workbenchTask;
    if (!scope) return features;
    return {
      ...features,
      ports: { ...features.ports, workbenchTask: task.forProject(scope) },
    };
  }, [features, scope]);
  return (
    <TaskScope.Provider value={scope}>
      <FeatureContext.Provider value={value}>
        {children}
      </FeatureContext.Provider>
    </TaskScope.Provider>
  );
}
