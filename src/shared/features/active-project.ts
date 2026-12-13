import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback } from "react";
import type { ProjectHomeView } from "./project-home";
import { detectRuntime } from "../platform/runtime";
import { useFeatures } from "./provider";

const activeKey = ["fyagent", "active-workbench-project"] as const;
function summary(view: ProjectHomeView) {
  return view.current && view.scope
    ? { id: view.current.id, name: view.current.name, scope: view.scope }
    : null;
}

// Do not put result text, pending actions or a restorable grant in the query cache.
export function useActiveProject(load: boolean) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: activeKey,
    queryFn: async () => {
      try {
        return summary(await ports.projectHome.read());
      } catch (error) {
        if (!detectRuntime().isNative) return null;
        throw error;
      }
    },
    enabled: load,
    staleTime: Infinity,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
}
export function usePublishProject() {
  const client = useQueryClient();
  return useCallback(
    (view: ProjectHomeView) => {
      client.setQueryData(activeKey, summary(view));
    },
    [client],
  );
}
