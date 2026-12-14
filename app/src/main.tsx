import { createRoot } from "react-dom/client";
import { App } from "./App";
import { applySavedTheme } from "./features/toolbar/theme";
import "./styles.css";

// Here, not in the (lazily loaded) toolbar, so the connection screen is
// already in the saved theme.
applySavedTheme();

// No StrictMode: its doubled effects would open two rigd connections.
createRoot(document.getElementById("root")!).render(<App />);
