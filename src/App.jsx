import { useCallback, useEffect, useRef, useState } from "react";
import Sidebar from "./components/Sidebar";
import ActivityLog from "./components/ActivityLog";
import Dashboard from "./pages/Dashboard";
import Network from "./pages/Network";
import Power from "./pages/Power";
import Snapshots from "./pages/Snapshots";

const ALLOWED_THEMES = ["gruvbox", "high-noon", "classic"];

function readSavedTheme() {
  try {
    const saved = window.localStorage.getItem("tuxtune-theme");
    if (saved && ALLOWED_THEMES.includes(saved)) {
      return saved;
    }
  } catch {
    // Ignore storage access errors and fall back to default.
  }
  return "gruvbox";
}

export default function App() {
  const [activeTab, setActiveTab] = useState("network");
  const [theme, setTheme] = useState(readSavedTheme);
  const [logs, setLogs] = useState([]);
  const [feedback, setFeedback] = useState(null);
  const nextLogId = useRef(1);
  const feedbackTimerRef = useRef(null);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);

  const handleChangeTheme = useCallback((next) => {
    if (!ALLOWED_THEMES.includes(next)) return;
    setTheme(next);
    document.documentElement.dataset.theme = next;
    try {
      window.localStorage.setItem("tuxtune-theme", next);
    } catch {
      // Ignore storage write errors.
    }
  }, []);

  useEffect(() => {
    return () => {
      if (feedbackTimerRef.current) {
        clearTimeout(feedbackTimerRef.current);
      }
    };
  }, []);

  const dismissFeedback = useCallback(() => {
    if (feedbackTimerRef.current) {
      clearTimeout(feedbackTimerRef.current);
      feedbackTimerRef.current = null;
    }
    setFeedback(null);
  }, []);

  const addLog = useCallback(({ command, status, output, feedbackMessage }) => {
    if (command) {
      const entry = {
        id: nextLogId.current++,
        timestamp: new Date().toLocaleTimeString(),
        command,
        status,
        output: output ?? "",
      };
      setLogs((prev) => [entry, ...prev]);
    }
    if (feedbackMessage) {
      if (feedbackTimerRef.current) {
        clearTimeout(feedbackTimerRef.current);
        feedbackTimerRef.current = null;
      }
      setFeedback({ message: feedbackMessage, status });
      if (status === "success") {
        feedbackTimerRef.current = setTimeout(() => {
          setFeedback(null);
          feedbackTimerRef.current = null;
        }, 4000);
      }
    }
  }, []);

  const clearLogs = useCallback(() => {
    setLogs([]);
  }, []);

  return (
    <div className="hn-canvas flex h-screen overflow-hidden text-[var(--hn-ink)]">
      <Sidebar
        activeTab={activeTab}
        onSelectTab={setActiveTab}
        theme={theme}
        onChangeTheme={handleChangeTheme}
      />

      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <main className="min-h-0 flex-1 overflow-y-auto px-8 pt-7 pb-6">
          <div className="mx-auto w-full max-w-6xl">
            <div className={activeTab === "dashboard" ? "" : "hidden"}>
              <Dashboard
                onLog={addLog}
                onNavigate={setActiveTab}
                isActive={activeTab === "dashboard"}
              />
            </div>
            <div className={activeTab === "network" ? "" : "hidden"}>
              <Network onLog={addLog} />
            </div>
            <div className={activeTab === "power" ? "" : "hidden"}>
              <Power onLog={addLog} isActive={activeTab === "power"} />
            </div>
            <div className={activeTab === "snapshots" ? "" : "hidden"}>
              <Snapshots onLog={addLog} />
            </div>
          </div>
        </main>
        <ActivityLog
          logs={logs}
          feedback={feedback}
          onClear={clearLogs}
          onDismissFeedback={dismissFeedback}
        />
      </div>
    </div>
  );
}
