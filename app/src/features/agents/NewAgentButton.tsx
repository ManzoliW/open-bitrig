// The sidebar's "+ Agent" button for a project. The dialog it opens is
// loaded on first use (shell/lazy.ts).

import { Suspense, useState } from "react";
import { NewAgentDialog } from "../../shell/lazy";

/** "+ Agent" for a project; opens the dialog with that project chosen. */
export function NewAgentButton({ repo }: { repo: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button className="link" onClick={() => setOpen(true)}>
        + Agent
      </button>
      {open && (
        <Suspense fallback={null}>
          <NewAgentDialog repo={repo} onClose={() => setOpen(false)} />
        </Suspense>
      )}
    </>
  );
}
