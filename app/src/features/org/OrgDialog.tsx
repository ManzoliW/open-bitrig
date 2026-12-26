// The organization's members and machines. Each caller sees what they may
// do; rigd decides again on every call (docs/decisions/025).

import { useCallback, useEffect, useState } from "react";
import { Button } from "../../components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "../../components/ui/dialog";
import { NativeSelect, NativeSelectOption } from "../../components/ui/native-select";
import { errorText } from "../../lib/rpc";
import { useWorkspace } from "../../shell/store";
import type { InviteCreated } from "../../proto/InviteCreated";
import type { Machine } from "../../proto/Machine";
import type { Member } from "../../proto/Member";
import type { OrgInfo } from "../../proto/OrgInfo";
import type { Role } from "../../proto/Role";
import type { Sharing } from "../../proto/Sharing";
import { accessText, mayRemoveMachine, mayRemoveMember, sharingText } from "./rights";
import "./org.css";

export default function OrgDialog() {
  const ws = useWorkspace();
  return (
    <Dialog open={ws.orgOpen} onOpenChange={ws.setOrgOpen}>
      <DialogContent className="org-dialog">
        <DialogHeader>
          <DialogTitle className="m-0">{ws.org?.org ?? "Organization"}</DialogTitle>
          <DialogDescription className="m-0">
            {ws.org?.me ? `You are ${ws.org.me.name}.` : "Members and machines of this hub."}
          </DialogDescription>
        </DialogHeader>
        {ws.org && <Panel org={ws.org} />}
      </DialogContent>
    </Dialog>
  );
}

function Panel({ org }: { org: OrgInfo }) {
  const { client, orgRevision } = useWorkspace();
  const [members, setMembers] = useState<Member[] | null>(null);
  const [machines, setMachines] = useState<Machine[]>([]);
  const [invite, setInvite] = useState<InviteCreated | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const [people, list] = await Promise.all([client.call("member.list", null), client.call("machine.list", null)]);
      setMembers(people);
      setMachines(list);
    } catch (e) {
      setError(errorText(e));
    }
  }, [client]);
  // rigd says `org.changed` after every change, this window's too.
  useEffect(() => void load(), [load, orgRevision]);

  const attempt = async (work: () => Promise<unknown>) => {
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(errorText(e));
    }
  };
  const admin = org.role === "admin" || org.role === "owner";
  const me = org.me?.id;
  const here = org.machine;

  return (
    <div className="org-panel">
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      {here?.offline && <p className="muted">Not connected to the hub: {here.offline}</p>}

      <section aria-labelledby="org-members">
        <h3 id="org-members">Members</h3>
        <ul>
          {members?.map((m) => (
            <li key={m.id}>
              <span className="org-name">
                {m.name}
                {m.id === me && <span className="muted"> (you)</span>}
              </span>
              {org.role === "owner" ? (
                <NativeSelect
                  size="sm"
                  aria-label={`Role of ${m.name}`}
                  value={m.role}
                  onChange={(e) =>
                    void attempt(() => client.call("member.role", { member: m.id, role: e.target.value as Role }))
                  }
                >
                  <NativeSelectOption value="member">member</NativeSelectOption>
                  <NativeSelectOption value="admin">admin</NativeSelectOption>
                  <NativeSelectOption value="owner">owner</NativeSelectOption>
                </NativeSelect>
              ) : (
                <span className="muted">{m.role}</span>
              )}
              {mayRemoveMember(org, m) && (
                <Remove
                  what={m.name}
                  onRemove={() => attempt(() => client.call("member.remove", { member: m.id }))}
                />
              )}
            </li>
          ))}
        </ul>
        <div className="org-actions">
          {admin && (
            <Button
              size="sm"
              onClick={() => void attempt(async () => setInvite(await client.call("invite.create", {})))}
            >
              Invite someone
            </Button>
          )}
          <Button
            size="sm"
            variant="outline"
            onClick={() => void attempt(async () => setInvite(await client.call("invite.create", { device: true })))}
          >
            Sign in on another device
          </Button>
        </div>
        {invite && <InviteLink invite={invite} />}
      </section>

      <section aria-labelledby="org-machines">
        <h3 id="org-machines">Machines</h3>
        {machines.length === 0 && (
          <p className="muted">
            None yet. Run <code>rig join</code> with an invite on a computer to add it.
          </p>
        )}
        <ul>
          {machines.map((m) => (
            <li key={m.id}>
              <span className={`dot ${m.info ? "running" : "exited"}`} aria-hidden="true" />
              <span className="org-name">
                {m.name}
                <span className="muted">
                  {" "}
                  {m.info ? "online" : "offline"} · {m.owner.name}'s · {accessText(m)}
                </span>
              </span>
              {mayRemoveMachine(org, m) && (
                <Remove
                  what={m.name}
                  onRemove={() => attempt(() => client.call("machine.remove", { machine: m.id }))}
                />
              )}
              {m.requests.map((r) => (
                <span key={r.id} className="org-request">
                  {r.name} asks to use it.{" "}
                  {here?.id === m.id ? (
                    <Button
                      size="sm"
                      variant="outline"
                      onClick={() =>
                        void attempt(() => client.call("machine.allow", { member: r.id, allow: true }))
                      }
                    >
                      Allow
                    </Button>
                  ) : (
                    <>
                      Allow it there: <code>rig machine allow {r.id}</code>
                    </>
                  )}
                </span>
              ))}
            </li>
          ))}
        </ul>
        {here && (
          <label className="org-share">
            Who may run code on this machine
            <NativeSelect
              size="sm"
              value={here.sharing}
              onChange={(e) =>
                void attempt(() => client.call("machine.share", { sharing: e.target.value as Sharing }))
              }
            >
              {(["private", "ask", "org"] as const).map((s) => (
                <NativeSelectOption key={s} value={s}>
                  {sharingText(s)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </label>
        )}
      </section>
    </div>
  );
}

/** Removing closes connections at once, so it takes a second click. */
function Remove({ what, onRemove }: { what: string; onRemove: () => Promise<void> }) {
  const [sure, setSure] = useState(false);
  return (
    <Button
      size="sm"
      variant={sure ? "destructive" : "ghost"}
      aria-label={sure ? `Really remove ${what}` : `Remove ${what}`}
      onBlur={() => setSure(false)}
      onClick={() => {
        if (!sure) setSure(true);
        else void onRemove().then(() => setSure(false));
      }}
    >
      {sure ? "Really remove?" : "Remove"}
    </Button>
  );
}

function InviteLink({ invite }: { invite: InviteCreated }) {
  const [copied, setCopied] = useState(false);
  const what = invite.url ? "link" : "command";
  const text = invite.url ?? `rig join ${invite.code}`;
  return (
    <div className="org-invite">
      <p>
        {invite.invite.device_of
          ? `This ${what} signs in as you. Use it on your other device; do not give it to anyone.`
          : `Send this ${what} privately to one person. Members can run code on the hub as its own user, so invite only people you trust with that.`}
      </p>
      <input readOnly aria-label={`Invite ${what}`} value={text} onFocus={(e) => e.target.select()} />
      <Button
        size="sm"
        variant="outline"
        onClick={() =>
          void navigator.clipboard.writeText(text).then(
            () => setCopied(true),
            () => {},
          )
        }
      >
        {copied ? "Copied" : "Copy"}
      </Button>
      <p className="muted">
        {invite.url ? (
          <>
            For a computer with rig: <code>rig join</code> takes the same link.
          </>
        ) : (
          "For a computer with rig. A link for browsers needs a domain on the hub."
        )}
      </p>
    </div>
  );
}
