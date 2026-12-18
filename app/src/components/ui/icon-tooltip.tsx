import { useCallback, useState, type ReactElement, type ReactNode } from "react";
import { Tooltip, TooltipContent, TooltipTrigger } from "./tooltip";

/** A tooltip for an icon-only control. The control keeps its accessible name. */
export function IconTooltip({ children, label, disabled = false }: { children: ReactElement; label: ReactNode; disabled?: boolean }) {
  const [container, setContainer] = useState<HTMLElement | null>(null);
  const setTrigger = useCallback((element: HTMLButtonElement | null) => setContainer(element?.closest("dialog") ?? null), []);
  return <Tooltip>
    <TooltipTrigger asChild ref={setTrigger}>{disabled ? <span role="group" aria-disabled="true" aria-label={typeof label === "string" ? label : undefined} tabIndex={0} className="inline-flex rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">{children}</span> : children}</TooltipTrigger>
    <TooltipContent side={container ? "bottom" : "top"} sideOffset={6} container={container} collisionBoundary={container ?? undefined}>{label}</TooltipContent>
  </Tooltip>;
}
