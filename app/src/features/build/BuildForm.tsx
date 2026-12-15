// The per-project form to build or run (folder, scheme, destination,
// configuration, target).

import { useState } from "react";
import type { FormEvent } from "react";
import type { BuildChoice } from "../../shell/store";
import { targetName } from "../../lib/targets";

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
        <label>
          Destination
          <select value={destination} onChange={(e) => setDestination(e.target.value)}>
            <option value="">Automatic</option>
            <option value="ios">iOS Simulator</option>
            <option value="macos">macOS</option>
          </select>
        </label>
      )}
      <label>
        Configuration
        <select value={configuration} onChange={(e) => setConfiguration(e.target.value)}>
          <option>Debug</option>
          <option>Release</option>
        </select>
      </label>
      <label>
        Target
        <select value={target} onChange={(e) => setTarget(e.target.value)}>
          <option value="">Automatic</option>
          {targets.map((t) => (
            <option key={t} value={t}>
              {targetName(t)}
            </option>
          ))}
        </select>
      </label>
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
