// The per-project form to build or run (folder, scheme, destination,
// configuration, target).

import { useId, useState } from "react";
import type { FormEvent } from "react";
import { NativeSelect, NativeSelectOption } from "../../components/ui/native-select";
import type { BuildChoice } from "../../shell/store";
import { targetName } from "../../lib/targets";
import "./build.css";

export function BuildForm({
  targets,
  onBuild,
  onRun,
  onDone,
}: {
  targets: string[];
  onBuild: (folder: string, options: BuildChoice) => Promise<boolean>;
  onRun: (folder: string, options: BuildChoice) => Promise<boolean>;
  onDone: () => void;
}) {
  const [folder, setFolder] = useState("");
  const [scheme, setScheme] = useState("");
  const [destination, setDestination] = useState("");
  const [configuration, setConfiguration] = useState("Debug");
  const [target, setTarget] = useState("");
  const [busy, setBusy] = useState(false);
  const destinationId = useId();
  const configurationId = useId();
  const targetId = useId();
  // Android picks a Gradle module, not a scheme, and has no Mac build.
  const android = target.startsWith("android-") && targets.includes(target);
  const start = async (action: typeof onBuild) => {
    setBusy(true);
    const ok = await action(folder, {
      scheme,
      destination: android ? "" : destination,
      configuration,
      target: targets.includes(target) ? target : "",
    });
    setBusy(false);
    if (ok) onDone();
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    void start(onBuild);
  };
  return (
    <form className="spawn" onSubmit={(e) => void submit(e)}>
      <label>
        Folder
        <input
          value={folder}
          placeholder="with the .xcodeproj or gradlew, e.g. examples/HelloRig"
          onChange={(e) => setFolder(e.target.value)}
          spellCheck={false}
        />
      </label>
      <label>
        {android ? "Module" : "Scheme"}
        <input
          value={scheme}
          placeholder={android ? "automatic (the app module)" : "automatic"}
          onChange={(e) => setScheme(e.target.value)}
          spellCheck={false}
        />
      </label>
      {!android && (
        <div className="build-select-field">
          <label htmlFor={destinationId}>Destination</label>
          <NativeSelect id={destinationId} value={destination} onChange={(e) => setDestination(e.target.value)}>
            <NativeSelectOption value="">Automatic</NativeSelectOption>
            <NativeSelectOption value="ios">iOS Simulator</NativeSelectOption>
            <NativeSelectOption value="macos">macOS</NativeSelectOption>
          </NativeSelect>
        </div>
      )}
      <div className="build-select-field">
        <label htmlFor={configurationId}>Configuration</label>
        <NativeSelect id={configurationId} value={configuration} onChange={(e) => setConfiguration(e.target.value)}>
          <NativeSelectOption>Debug</NativeSelectOption>
          <NativeSelectOption>Release</NativeSelectOption>
        </NativeSelect>
      </div>
      <div className="build-select-field">
        <label htmlFor={targetId}>Target</label>
        <NativeSelect id={targetId} value={target} onChange={(e) => setTarget(e.target.value)}>
          <NativeSelectOption value="">Automatic</NativeSelectOption>
          {targets.map((t) => (
            <NativeSelectOption key={t} value={t}>
              {targetName(t)}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </div>
      <div className="form-actions">
        {!android && (
          <button type="submit" disabled={busy}>
            {busy ? "Starting…" : "Build on the Mac"}
          </button>
        )}
        <button
          type="button"
          disabled={busy}
          title="Build for the target (an iOS simulator or an Android emulator), install and launch, and show its screen"
          onClick={() => void start(onRun)}
        >
          Run
        </button>
      </div>
    </form>
  );
}
