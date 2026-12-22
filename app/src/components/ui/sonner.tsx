import { Toaster as Sonner } from "sonner";
import "./sonner.css";

/** App-wide shadcn/Sonner notifications using the active theme tokens. */
export function Toaster() {
  return <Sonner position="bottom-right" closeButton expand visibleToasts={4} className="app-toaster" />;
}
