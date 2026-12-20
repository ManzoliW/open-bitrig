import { useEffect, useRef, useState, type CSSProperties } from "react";
import { Check, ChevronDown, RotateCcw } from "lucide-react";
import { Dialog as DialogPrimitive } from "radix-ui";
import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from "../../components/ui/command";
import { Dialog, DialogPortal, DialogOverlay, DialogDescription, DialogTitle } from "../../components/ui/dialog";
import { searchModels } from "./model-search";
import { ProviderIcon } from "./ProviderIcon";
import { playFeedback } from "@/lib/feedback";
import "./model-controls.css";

export type AvailableModel = {
  id: string;
  display_name: string;
  supported_reasoning_efforts?: string[];
  default_reasoning_effort?: string | null;
};

const claudeModels: AvailableModel[] = [
  { id: "claude:default", display_name: "Claude Code default" },
  { id: "claude:sonnet", display_name: "Claude Sonnet" },
  { id: "claude:opus", display_name: "Claude Opus" },
  { id: "claude:haiku", display_name: "Claude Haiku" },
];
const titleCase = (value: string) => value.charAt(0).toUpperCase() + value.slice(1);
const effortProgress = (index: number, total: number) => ({ "--effort-progress": `${total > 1 ? Math.max(0, Math.min(index, total - 1)) / (total - 1) * 100 : 0}%` }) as CSSProperties;
type Panel = "model" | "effort" | "mode" | null;

/** Each control uses the provider's reported capabilities, never a guessed model or level. */
export function ModelControls({ models, model, effort, plan, planAvailable, onModelChange, onEffortChange, onPlanChange, disabled = false, locked = false, allowClaude = true }: {
  models: AvailableModel[]; model: string; effort: string;
  plan: boolean; planAvailable: boolean; onPlanChange: (plan: boolean) => void;
  onModelChange: (model: string) => void; onEffortChange: (effort: string) => void;
  disabled?: boolean; locked?: boolean; allowClaude?: boolean;
}) {
  const [panel, setPanel] = useState<Panel>(null);
  const [query, setQuery] = useState("");
  const [browseModels, setBrowseModels] = useState(false);
  const [anchor, setAnchor] = useState<{ left: number; width: number; bottom: number }>();
  const modelTrigger = useRef<HTMLButtonElement>(null);
  const lastTrigger = useRef<HTMLButtonElement | null>(null);
  const selected = models.find(item => item.id === model);
  const selectedClaude = claudeModels.find(item => item.id === model);
  const efforts = selected?.supported_reasoning_efforts ?? [];
  const defaultEffort = selected?.default_reasoning_effort;
  const knownDefault = defaultEffort && efforts.includes(defaultEffort) ? defaultEffort : null;
  const activeEffort = efforts.includes(effort) ? effort : knownDefault;
  const [step, setStep] = useState(0);
  useEffect(() => { if (panel === "effort") setStep(Math.max(0, efforts.indexOf(activeEffort ?? ""))); }, [panel, model, effort]);
  const close = () => { setPanel(null); setQuery(""); };
  const position = (trigger: HTMLButtonElement) => {
    const rect = (trigger.closest("form") ?? trigger).getBoundingClientRect();
    const width = Math.min(rect.width, 720, window.innerWidth - 32);
    setAnchor({ left: Math.max(16, Math.min(rect.left + (rect.width - width) / 2, window.innerWidth - width - 16)), width, bottom: Math.max(24, window.innerHeight - rect.bottom + 8) });
  };
  useEffect(() => {
    if (!panel) return;
    const update = () => { if (lastTrigger.current?.isConnected) position(lastTrigger.current); };
    const form = lastTrigger.current?.closest("form");
    const observer = form && typeof ResizeObserver !== "undefined" ? new ResizeObserver(update) : null;
    if (form) observer?.observe(form);
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => { observer?.disconnect(); window.removeEventListener("resize", update); window.removeEventListener("scroll", update, true); };
  }, [panel]);
  const open = (next: Exclude<Panel, null>, trigger: HTMLButtonElement) => {
    lastTrigger.current = trigger;
    position(trigger);
    setQuery(""); setBrowseModels(next === "model"); setPanel(next);
  };
  const all = [...models, ...(allowClaude ? claudeModels : [])];
  const showCurrent = !query.trim();
  const results = (query.trim() || browseModels ? searchModels(all, query) : []).filter(result => !showCurrent || result.model.id !== model);
  const choose = (id: string, nextEffort?: string) => {
    if (locked && !id.startsWith("claude:") && id !== model) return;
    if (id !== model || id.startsWith("claude:")) onModelChange(id);
    if (nextEffort && !id.startsWith("claude:")) onEffortChange(nextEffort);
    playFeedback("selection");
    close();
  };
  return <div className="model-controls">
    <button ref={modelTrigger} type="button" className="model-control" aria-label="Model" disabled={disabled || (locked && !allowClaude)} onClick={event => open("model", event.currentTarget)}>
      <ProviderIcon provider={model.startsWith("claude:") ? "claude" : "codex"} /> <span>{selected?.display_name ?? selectedClaude?.display_name ?? (model || "Choose a model")}</span><ChevronDown aria-hidden="true" size={13}/>
    </button>
    {efforts.length > 0 && <button type="button" className="model-control" aria-label="Reasoning effort" disabled={disabled} onClick={event => open("effort", event.currentTarget)}>
      {activeEffort ? titleCase(activeEffort) : "Current effort"}<ChevronDown aria-hidden="true" size={13}/>
    </button>}
    {planAvailable && selected && <button type="button" className="model-control" aria-label="Conversation mode" disabled={disabled} onClick={event => open("mode", event.currentTarget)}>
      {plan ? "Plan" : "Build"}<ChevronDown aria-hidden="true" size={13}/>
    </button>}
    <Dialog open={panel !== null} onOpenChange={value => { if (!value) close(); }}>
      <DialogPortal><DialogOverlay className="model-picker-overlay" /><DialogPrimitive.Content data-slot="dialog-content" data-panel={panel} className="model-picker" style={anchor ? { ...anchor, maxHeight: `calc(100dvh - ${anchor.bottom + 16}px)` } : undefined} onKeyDown={event => {
        // The dialog opens focused, keeping the selected model out of the query.
        // Typing starts a fresh search; arrow navigation transfers to cmdk.
        if (panel !== "model" || event.target !== event.currentTarget) return;
        const input = event.currentTarget.querySelector<HTMLInputElement>("input[cmdk-input]");
        if (!input) return;
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault(); input.focus();
        } else if ((!event.altKey && (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "v") || event.key === "Dead" || event.key === "Process") {
          // Let paste and input method composition begin in the editor itself.
          input.focus();
        } else if (!event.altKey && !event.ctrlKey && !event.metaKey && event.key.length === 1 && !event.nativeEvent.isComposing) {
          event.preventDefault(); setBrowseModels(false); setQuery(event.key); input.focus();
        }
      }} onOpenAutoFocus={event => {
        if (panel === "model") { event.preventDefault(); (event.currentTarget as HTMLElement).focus(); return; }
        const input = (event.currentTarget as HTMLElement | null)?.querySelector<HTMLElement>(panel === "effort" ? "input[type=range]" : "[data-current-mode=true]");
        if (input) { event.preventDefault(); input.focus(); }
      }} onCloseAutoFocus={event => {
        event.preventDefault();
        // A Claude selection can open its own dialog; do not steal its focus.
        if (document.querySelector('dialog[open], [role="dialog"][data-state="open"]:not(.model-picker)')) return;
        const trigger = lastTrigger.current;
        if (trigger?.isConnected && !trigger.disabled) trigger.focus();
        else if (modelTrigger.current?.isConnected && !modelTrigger.current.disabled) modelTrigger.current.focus();
      }}>
        <DialogTitle className="sr-only">{panel === "model" ? "Choose a model" : panel === "effort" ? "Choose reasoning effort" : "Choose conversation mode"}</DialogTitle>
        <DialogDescription className="sr-only">{panel === "model" ? `Current model: ${selected?.display_name ?? selectedClaude?.display_name ?? "none"}. Type a model or effort to see matching options, or press the down arrow to browse.` : panel === "effort" ? "Use the slider to choose a supported reasoning level." : "Choose how the conversation proceeds using the arrow keys."}</DialogDescription>
        {panel === "model" && <Command label="Choose a model" shouldFilter={false} className="model-picker-command">
          {(query.trim() || browseModels) && <CommandList className="model-picker-list">
            {query.trim() && <CommandEmpty>No matching models or supported effort levels.</CommandEmpty>}
            {results.length > 0 && <CommandGroup heading="Models">
              {results.map(({ model: item, effort: level }) => <CommandItem key={`${item.id}:${level ?? ""}`} value={`${item.id}:${level ?? "model"}`} disabled={locked && !item.id.startsWith("claude:") && item.id !== model} onSelect={() => choose(item.id, level)}>
                <ProviderIcon provider={item.id.startsWith("claude:") ? "claude" : "codex"} /><span className="model-picker-name">{item.display_name}</span>{item.id.startsWith("claude:") && <span className="model-picker-hint">Terminal</span>}{level && <span className="model-picker-hint">{titleCase(level)}</span>}{item.id === model && !level && <Check aria-label="Selected" />}
              </CommandItem>)}
            </CommandGroup>}
          </CommandList>}
          <div className="model-picker-effort-row model-picker-current">
            <ProviderIcon provider={model.startsWith("claude:") ? "claude" : "codex"} />
            <CommandInput placeholder={selected?.display_name ?? selectedClaude?.display_name ?? "Choose a model"} value={query} onValueChange={value => { setQuery(value); setBrowseModels(false); }} aria-label="Choose a model" onKeyDown={event => { if (event.key === "ArrowDown" && !query.trim() && !browseModels) { event.preventDefault(); event.stopPropagation(); setBrowseModels(true); } }} />
            {showCurrent && selected && activeEffort && efforts.length > 0 && <><div className="model-picker-track" style={effortProgress(efforts.indexOf(activeEffort), efforts.length)}><input type="range" min={0} max={efforts.length - 1} step={1} value={efforts.indexOf(activeEffort)} aria-label="Current model reasoning effort" aria-valuetext={titleCase(activeEffort)} onKeyDown={event => { if (["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"].includes(event.key)) event.stopPropagation(); }} onChange={event => { onEffortChange(efforts[Number(event.target.value)]); playFeedback("selection"); }} /><div className="model-picker-ticks" aria-hidden="true">{efforts.map(level => <span key={level} />)}</div></div><strong>{titleCase(activeEffort)}</strong></>}
          </div>
        </Command>}
        {panel === "effort" && efforts.length > 0 && <div className="model-picker-effort">
          <div className="model-picker-effort-row"><ProviderIcon provider="codex" /><span>{selected?.display_name}</span>
          <div className="model-picker-track" style={effortProgress(step, efforts.length)}><input type="range" min={0} max={efforts.length - 1} step={1} value={step} aria-label="Reasoning effort level" aria-valuetext={titleCase(efforts[step] ?? efforts[0])} onChange={event => { const next = Number(event.target.value); setStep(next); onEffortChange(efforts[next]); playFeedback("selection"); }} /><div className="model-picker-ticks" aria-hidden="true">{efforts.map(level => <span key={level} />)}</div></div>
          <strong>{titleCase(efforts[step] ?? efforts[0])}</strong>{knownDefault && effort && <button type="button" className="model-picker-reset" aria-label={`Use default effort (${titleCase(knownDefault)})`} title={`Use default effort (${titleCase(knownDefault)})`} onClick={() => { onEffortChange(""); playFeedback("selection"); }}><RotateCcw size={14} aria-hidden="true" /></button>}</div>
        </div>}
        {panel === "mode" && <div className="model-picker-modes" role="group" aria-label="Conversation modes" onKeyDown={event => {
          if (!["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(event.key)) return;
          event.preventDefault();
          const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>("button"));
          const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
          const forward = event.key === "ArrowDown" || event.key === "ArrowRight";
          buttons[(index + (forward ? 1 : buttons.length - 1)) % buttons.length]?.focus();
          playFeedback("selection");
        }}>
          <button type="button" data-current-mode={!plan} onClick={() => { onPlanChange(false); playFeedback("selection"); close(); }}><span>Build</span><span>Work on your request</span>{!plan && <Check aria-label="Selected" />}</button>
          <button type="button" data-current-mode={plan} onClick={() => { onPlanChange(true); playFeedback("selection"); close(); }}><span>Plan</span><span>Develop a plan with the agent</span>{plan && <Check aria-label="Selected" />}</button>
        </div>}
      </DialogPrimitive.Content></DialogPortal>
    </Dialog>
  </div>;
}
