import { useEffect, useRef, useState } from "react";
import { Settings } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { IconTooltip } from "@/components/ui/icon-tooltip";
import { Switch } from "@/components/ui/switch";
import { hasOpenModal } from "@/ui/modal";
import { setNotificationsEnabled, useNotificationsEnabled } from "../agents/desktopNotify";
import { FeedbackSettings } from "../providers/FeedbackSettings";
import { Appearance } from "./Appearance";
import { useMacSetup } from "./SetupGate";

export function MacSettings() {
  const setup = useMacSetup();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const notifications = useNotificationsEnabled();
  const available = !!setup;
  useEffect(() => {
    if (!available) return;
    function onKey(event: KeyboardEvent) {
      if (event.metaKey && event.key === "," && !hasOpenModal()) {
        event.preventDefault();
        trigger.current?.click();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [available]);
  if (!setup) return null;
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <IconTooltip label="Settings (⌘,)"><DialogTrigger asChild>
        <button ref={trigger} className="tb-button tb-icon panel-toggle" aria-label="Settings" aria-keyshortcuts="Meta+,">
          <Settings size={16} aria-hidden />
        </button>
      </DialogTrigger></IconTooltip>
      <DialogContent className="max-h-[calc(100dvh-5rem)] overflow-y-auto border-border [&_p]:m-0 [&_.border-t]:border-border">
        <DialogHeader>
          <DialogTitle className="m-0">Settings</DialogTitle>
          <DialogDescription>Preferences for OpenBitRig on this Mac.</DialogDescription>
        </DialogHeader>
        <div className="flex items-center justify-between gap-4">
          <span>Appearance</span><Appearance />
        </div>
        <div className="flex items-center justify-between gap-4">
          <div>
            <p>Agent notifications</p>
            <p className="text-sm text-muted-foreground">When an agent needs you, if macOS allows it.</p>
          </div>
          <Switch aria-label="Agent notifications" checked={notifications} onCheckedChange={setNotificationsEnabled} />
        </div>
        <FeedbackSettings />
        <div className="flex items-center justify-between gap-4 border-t pt-4">
          <div><p>Mac and agents</p><p className="text-sm text-muted-foreground">Review tools, permissions and your default agent.</p></div>
          <Button variant="outline" onClick={() => { setOpen(false); setup.reopen(); }}>Reopen setup</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
