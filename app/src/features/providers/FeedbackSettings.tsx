import { useSyncExternalStore } from "react";
import { Switch } from "@/components/ui/switch";
import { getFeedbackPreferences, setFeedbackPreferences, subscribeFeedback } from "@/lib/feedback";

/** Persistent options; toggling them does not play a sound or vibration. */
export function FeedbackSettings() {
  const settings = useSyncExternalStore(subscribeFeedback, getFeedbackPreferences, getFeedbackPreferences);
  return <div className="flex flex-col gap-3 border-t pt-3">
    <p className="text-sm font-medium">Interaction feedback</p>
    <div className="flex items-center justify-between gap-4">
      <div><p className="text-sm font-medium">Haptic feedback</p><p className="text-xs text-muted-foreground">Subtle feedback on supported devices.</p></div>
      <Switch aria-label="Haptic feedback" checked={settings.haptics} onCheckedChange={haptics => setFeedbackPreferences({ haptics })} />
    </div>
    <div className="flex items-center justify-between gap-4">
      <div><p className="text-sm font-medium">Interface sounds</p><p className="text-xs text-muted-foreground">Play a quiet sound when selecting an option.</p></div>
      <Switch aria-label="Interface sounds" checked={settings.sounds} onCheckedChange={sounds => setFeedbackPreferences({ sounds })} />
    </div>
  </div>;
}
