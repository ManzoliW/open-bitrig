import type { ReactNode } from "react";

// Simulator details and actions belong to the preview, not the panel tabs.
export function PreviewHeader({ children }: { children: ReactNode }) {
  return <header className="pv-header">{children}</header>;
}
