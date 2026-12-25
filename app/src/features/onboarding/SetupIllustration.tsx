import { GitBranch, Laptop, Smartphone, Terminal } from "lucide-react";
import mark from "../../../icon.svg";

/** A small wiring diagram of the path from a terminal to a running app. */
export function SetupIllustration({ complete }: { complete: boolean }) {
  return (
    <div className="setup-diagram" aria-hidden>
      <svg viewBox="0 0 480 168" fill="none">
        <g stroke="currentColor" strokeWidth="1.25">
          <path d="M100 48h30c35 0 16 36 52 36h24m-90 36h14c35 0 16-36 52-36" />
          <path d="M380 48h-30c-35 0-16 36-52 36h-24m90 36h-14c-35 0-16-36-52-36" />
          <path d="M32 48h36m-16 72h30m366-72h-36m16 72h-30" strokeDasharray="3 4" opacity=".65" />
          <path d="M149 16v8m-4-4h8m178 124v8m-4-4h8" />
        </g>
        <g fill="var(--bg)" stroke="currentColor" strokeWidth="1.5">
          <circle cx="182" cy="84" r="3" /><circle cx="298" cy="84" r="3" />
        </g>
        {([[Terminal, 80, 48], [GitBranch, 96, 120], [Smartphone, 400, 48], [Laptop, 384, 120]] as const).map(([Icon, x, y]) => (
          <g key={x} transform={`translate(${x} ${y})`}>
            <rect x="-20" y="-20" width="40" height="40" rx="12" fill="var(--panel)" stroke="var(--line)" />
            <Icon x="-10" y="-10" size={20} strokeWidth={1.65} color="var(--muted)" />
          </g>
        ))}
      </svg>
      {complete ? (
        <svg viewBox="0 0 80 80" className="setup-check" fill="none">
          <circle cx="40" cy="40" r="34" fill="currentColor" fillOpacity=".08" stroke="currentColor" strokeOpacity=".25" />
          <path d="m26 41 10 10 19-22" stroke="currentColor" strokeWidth="4" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ) : <img src={mark} alt="" />}
    </div>
  );
}
