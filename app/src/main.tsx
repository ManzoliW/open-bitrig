import { createRoot } from "react-dom/client";
import { isTauri } from "@tauri-apps/api/core";
import { App } from "./App";
import { JoinPage } from "./features/org/JoinPage";
import { applySavedTheme } from "./features/toolbar/theme";
import "./styles.css";

// Here, not in the (lazily loaded) toolbar, so the connection screen is
// already in the saved theme.
applySavedTheme();

// No StrictMode: its doubled effects would open two rigd connections.
// An invite's link opens /join on the hub (docs/decisions/025).
const joining = !isTauri() && location.pathname === "/join";
createRoot(document.getElementById("root")!).render(joining ? <JoinPage /> : <App />);
