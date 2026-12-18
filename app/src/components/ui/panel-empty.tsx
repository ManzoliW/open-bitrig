import type { ReactNode } from "react";
import type { LucideIcon } from "lucide-react";
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "./empty";
import "./panel-empty.css";

/** Shared empty state for the workspace's side panel. */
export function PanelEmpty({ icon: Icon, title, children, role }: {
  icon: LucideIcon;
  title: string;
  children: ReactNode;
  role?: "status";
}) {
  return <Empty className="panel-empty" role={role}>
    <EmptyHeader className="panel-empty-header">
      <EmptyMedia className="panel-empty-icon" aria-hidden="true"><Icon size={25} strokeWidth={1.5} /></EmptyMedia>
      <EmptyTitle className="panel-empty-title">{title}</EmptyTitle>
      <EmptyDescription className="panel-empty-description">{children}</EmptyDescription>
    </EmptyHeader>
  </Empty>;
}
