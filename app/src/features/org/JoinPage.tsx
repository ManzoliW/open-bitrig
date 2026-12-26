// `<public_url>/join#<code>`: the page an invite opens. It trades the code
// for a member token, keeps it, and goes to the workspace.

import { useState, type FormEvent } from "react";
import { rpcUrl, saveToken } from "../../lib/connection";
import { claimInvite, readInvite } from "./invite";

export function JoinPage() {
  const [invite] = useState(() => {
    const found = readInvite(location.hash);
    // The code is a secret: keep it out of the address bar and the history.
    history.replaceState(null, "", location.pathname);
    return found;
  });
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!invite) {
    return (
      <div className="centered">
        <h2>This invite link is not complete</h2>
        <p className="muted">Open the whole link again, or ask whoever sent it for a new one.</p>
      </div>
    );
  }

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim() || busy) return;
    setBusy(true);
    setError(null);
    try {
      const claimed = await claimInvite(rpcUrl(), invite.secret, name.trim());
      saveToken(claimed.token);
      location.replace("/");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  };

  return (
    <div className="centered">
      <h2>Join the hub at {location.host}</h2>
      <p className="muted">
        Members share this hub's projects and builds. What they run there runs as the hub's own user, so
        treat this like an account on that computer. This browser stays signed in.
      </p>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <form onSubmit={(e) => void submit(e)} className="row">
        <input
          autoFocus
          aria-label="Your name"
          placeholder="Your name, as others will see it"
          autoComplete="name"
          maxLength={60}
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
        <button type="submit" disabled={!name.trim() || busy}>
          {busy ? "Joining…" : "Join"}
        </button>
      </form>
    </div>
  );
}
