import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./index.css";

const ALLOWED_THEMES = ["gruvbox", "high-noon", "classic"];

function getInitialTheme() {
  try {
    const saved = window.localStorage.getItem("tuxtune-theme");
    if (saved && ALLOWED_THEMES.includes(saved)) {
      return saved;
    }
  } catch {
    // Ignore storage access errors and fall back to default theme.
  }
  return "gruvbox";
}

document.documentElement.dataset.theme = getInitialTheme();

ReactDOM.createRoot(document.getElementById("root")).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
