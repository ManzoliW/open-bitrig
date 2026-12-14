// The right-hand pane: the screen of the newest run that has one, live while
// it runs.

import { sortedJobs } from "../../lib/jobs";
import { useWorkspace } from "../../shell/store";
import { SimScreen } from "./SimScreen";

export function PreviewPane() {
  const { client, jobs } = useWorkspace();
  const run = sortedJobs(jobs).find((j) => j.info.kind === "run" && j.info.simulator);
  const sim = run?.info.simulator;
  return (
    <section className="preview" aria-label="Preview">
      {run && sim ? (
        <SimScreen
          key={run.info.id}
          client={client}
          udid={sim.udid}
          name={`${sim.name} (${sim.runtime})`}
          live={run.info.status === "running"}
        />
      ) : (
        <div className="preview-empty muted">Run an app to see its screen here.</div>
      )}
    </section>
  );
}
