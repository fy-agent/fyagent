import type { ReactNode } from "react";

import { ShellContext, useShellController } from "./shellState";

export function ShellProvider({ children }: { children: ReactNode }) {
  const value = useShellController();
  return (
    <ShellContext.Provider value={value}>{children}</ShellContext.Provider>
  );
}
