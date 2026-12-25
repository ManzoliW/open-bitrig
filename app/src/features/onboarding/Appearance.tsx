import { useState } from "react";
import { Monitor, Moon, Sun } from "lucide-react";
import { RadioGroup as Radio } from "radix-ui";
import { RadioGroup } from "@/components/ui/radio-group";
import { setTheme, themePreference, type ThemePreference } from "../toolbar/theme";

const appearances = [
  ["system", "System", Monitor],
  ["light", "Light", Sun],
  ["dark", "Dark", Moon],
] as const;

export function Appearance() {
  const [value, setValue] = useState(themePreference);
  function change(next: ThemePreference) {
    setTheme(next);
    setValue(next);
    window.dispatchEvent(new Event("rig:theme-changed"));
  }
  return (
    <RadioGroup aria-label="Appearance" orientation="horizontal" value={value}
      onValueChange={next => change(next as ThemePreference)}
      className="flex gap-1 rounded-[var(--radius-lg)] bg-muted p-1">
      {appearances.map(([id, label, Icon]) => (
        <Radio.Item key={id} value={id} data-slot="appearance" title={label} aria-label={label}
          className="flex size-8 items-center justify-center rounded-[var(--radius-control)] text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring data-[state=checked]:bg-background data-[state=checked]:text-foreground data-[state=checked]:shadow-sm">
          <Icon size={15} aria-hidden />
        </Radio.Item>
      ))}
    </RadioGroup>
  );
}
