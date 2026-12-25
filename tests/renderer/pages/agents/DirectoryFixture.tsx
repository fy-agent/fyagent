import { useSearchParams } from "react-router-dom";
import { AgentDirectory } from "@/pages/agents/AgentDirectory";
import { AgentsPage } from "@/pages/agents/Page";
import { useAgentDirectoryScan } from "@/pages/agents/useAgentDirectoryScan";
import { useAgentCatalog } from "@/shared/features/queries";
import { usePersistentVisibility } from "@/shared/ui/PersistentSurface";

// The standalone directory no longer has a public route. Exercise the real
// installation controls and their readback independently of the desktop shell.
export function DirectoryFixture() {
  const [query, setQuery] = useSearchParams();
  const visible = usePersistentVisibility();
  const catalog = useAgentCatalog();
  const target = query.get("target");
  const scan = useAgentDirectoryScan({
    autoStart: true,
    active: visible && !target,
  });
  if (target) return <AgentsPage />;
  if (!catalog.data) return null;
  return (
    <AgentDirectory
      entries={catalog.data.agents}
      scanController={scan}
      onConfigure={(agentId) =>
        setQuery({ target: agentId, section: "models" })
      }
    />
  );
}
