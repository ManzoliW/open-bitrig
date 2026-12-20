import { useEffect, useRef, useState } from "react";
import { Check, ChevronDown, Folder, SquarePlus } from "lucide-react";
import { Dialog as DialogPrimitive } from "radix-ui";
import { Dialog, DialogDescription, DialogOverlay, DialogPortal, DialogTitle } from "../../components/ui/dialog";
import { playFeedback } from "../../lib/feedback";
import type { Project } from "../../proto/Project";
import "./project-picker.css";

/** Choose a project without changing the draft or creating it until Continue. */
export function ProjectPicker({ projects, value, onChange, disabled, invalid, errorId }: {
  projects: Project[]; value: string; onChange: (value: string) => void;
  disabled?: boolean; invalid?: boolean; errorId?: string;
}) {
  const [open, setOpen] = useState(false);
  const [anchor, setAnchor] = useState<{ left: number; width: number; bottom: number }>();
  const trigger = useRef<HTMLButtonElement>(null);
  const choices = useRef<Array<HTMLButtonElement | null>>([]);
  const entries = [{ path: "", name: "New project" }, ...projects];
  const selected = entries.findIndex(project => project.path === value);
  const selectedName = selected < 0 ? "Project unavailable" : entries[selected].name;
  const position = () => {
    if (!trigger.current) return;
    const rect = (trigger.current.closest("form") ?? trigger.current).getBoundingClientRect();
    const width = Math.min(rect.width, 720, window.innerWidth - 32);
    setAnchor({ left: Math.max(16, Math.min(rect.left + (rect.width - width) / 2, window.innerWidth - width - 16)), width, bottom: Math.max(24, window.innerHeight - rect.bottom + 8) });
  };
  useEffect(() => {
    if (!open) return;
    const form = trigger.current?.closest("form");
    const observer = form && typeof ResizeObserver !== "undefined" ? new ResizeObserver(position) : null;
    if (form) observer?.observe(form);
    window.addEventListener("resize", position);
    window.addEventListener("scroll", position, true);
    return () => { observer?.disconnect(); window.removeEventListener("resize", position); window.removeEventListener("scroll", position, true); };
  }, [open]);
  const select = (path: string) => { onChange(path); playFeedback("selection"); setOpen(false); };
  const move = (event: React.KeyboardEvent, index: number) => {
    let next: number;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") next = (index + 1) % entries.length;
    else if (event.key === "ArrowUp" || event.key === "ArrowLeft") next = (index + entries.length - 1) % entries.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = entries.length - 1;
    else return;
    event.preventDefault();
    choices.current[next]?.focus();
  };
  return <>
    <button ref={trigger} type="button" className="project-picker-trigger" aria-label="Choose a project" data-project-path={value} aria-haspopup="dialog" aria-describedby={errorId} aria-invalid={invalid || undefined} disabled={disabled} onClick={() => { position(); setOpen(true); }}>
      {value ? <Folder size={16} aria-hidden="true" /> : <SquarePlus size={16} aria-hidden="true" />}<span>{selectedName}</span><ChevronDown size={14} aria-hidden="true" />
    </button>
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogPortal><DialogOverlay className="project-picker-overlay" /><DialogPrimitive.Content data-slot="dialog-content" className="project-picker-panel" style={{ ...anchor, maxHeight: anchor ? Math.max(0, window.innerHeight - anchor.bottom - 24) : undefined }} onOpenAutoFocus={event => { event.preventDefault(); choices.current[Math.max(0, selected)]?.focus(); }} onCloseAutoFocus={event => { event.preventDefault(); if (!trigger.current?.disabled) trigger.current?.focus(); }}>
        <DialogTitle className="sr-only">Choose a project</DialogTitle>
        <DialogDescription className="sr-only">Choose an existing project or start a new project.</DialogDescription>
        <div className="project-picker-choices" role="group" aria-label="Projects">
          {entries.map((project, index) => <button key={project.path} ref={node => { choices.current[index] = node; }} type="button" data-project-path={project.path} aria-pressed={project.path === value} className="project-picker-choice" onKeyDown={event => move(event, index)} onClick={() => select(project.path)}>
            {project.path ? <Folder size={17} aria-hidden="true" /> : <SquarePlus size={17} aria-hidden="true" />}<span>{project.name}</span>{project.path === value && <Check size={15} aria-hidden="true" />}
          </button>)}
        </div>
      </DialogPrimitive.Content></DialogPortal>
    </Dialog>
  </>;
}
