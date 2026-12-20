import { useState } from "react";
import {
  ChevronUp,
  ChevronDown,
  TerminalSquare,
  Trash2,
  CheckCircle2,
  Loader2,
  XCircle,
  X,
} from "lucide-react";

const DRAWER_HEIGHTS = {
  compact: "h-36",
  medium: "h-64",
  tall: "h-[55vh]",
};

export default function ActivityLog({
  logs,
  feedback,
  onClear,
  onDismissFeedback,
}) {
  const [expanded, setExpanded] = useState(false);
  const [drawerSize, setDrawerSize] = useState("medium");

  return (
    <section className="shrink-0 border-t-2 border-[var(--hn-rule)] bg-[var(--hn-sidebar)] text-[var(--hn-ink)]">
      <div className="flex min-h-10 items-center justify-between gap-4 px-6 py-2">
        <div className="flex min-w-0 items-center gap-2 text-xs">
          {feedback ? (
            <>
              {feedback.status === "success" ? (
                <CheckCircle2 className="h-3.5 w-3.5 shrink-0 text-[var(--hn-sage-text)]" />
              ) : feedback.status === "pending" ? (
                <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-[var(--hn-denim)]" />
              ) : (
                <XCircle className="h-3.5 w-3.5 shrink-0 text-[var(--hn-crimson-text)]" />
              )}
              <span
                className={`truncate font-medium ${
                  feedback.status === "error"
                    ? "text-[var(--hn-crimson-text)]"
                    : "text-[var(--hn-ink)]"
                }`}
              >
                {feedback.message}
              </span>
              {feedback.status === "error" && onDismissFeedback && (
                <button
                  type="button"
                  onClick={onDismissFeedback}
                  aria-label="Dismiss error"
                  title="Dismiss"
                  className="inline-flex shrink-0 items-center justify-center rounded p-0.5 text-[var(--hn-crimson-text)] transition-colors hover:bg-[var(--hn-crimson-soft)]"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              )}
            </>
          ) : (
            <span className="font-ledger text-xs uppercase tracking-[0.12em] text-[var(--hn-walnut)]">
              Ledger Ready
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {expanded && (
            <div
              role="group"
              aria-label="Log height"
              className="inline-flex items-center rounded border border-[var(--hn-border-soft)] bg-[var(--hn-well)] p-0.5 text-xs"
            >
              {[
                { id: "compact", label: "Compact" },
                { id: "medium", label: "Medium" },
                { id: "tall", label: "Tall" },
              ].map(({ id, label }) => {
                const active = drawerSize === id;
                return (
                  <button
                    key={id}
                    type="button"
                    onClick={() => setDrawerSize(id)}
                    className={`rounded-sm px-2 py-0.5 font-medium transition-colors ${
                      active
                        ? "bg-[var(--hn-ink)] text-[var(--hn-card)]"
                        : "text-[var(--hn-walnut)] hover:text-[var(--hn-ink)]"
                    }`}
                  >
                    {label}
                  </button>
                );
              })}
            </div>
          )}

          {expanded && logs.length > 0 && (
            <button
              type="button"
              onClick={onClear}
              className="inline-flex items-center gap-1 rounded px-2 py-1 text-xs font-medium text-[var(--hn-walnut)] transition-colors hover:bg-[var(--hn-inset)] hover:text-[var(--hn-ink)]"
            >
              <Trash2 className="h-3.5 w-3.5" />
              <span>Clear</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => setExpanded((prev) => !prev)}
            className="inline-flex items-center gap-1.5 rounded border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] px-2.5 py-1 text-xs font-medium text-[var(--hn-ink)] transition-colors hover:border-[var(--hn-border-hard)] hover:bg-[var(--hn-card)]"
          >
            <TerminalSquare className="h-3.5 w-3.5 text-[var(--hn-rust)]" />
            <span>Technical Details</span>
            {expanded ? (
              <ChevronDown className="h-3.5 w-3.5" />
            ) : (
              <ChevronUp className="h-3.5 w-3.5" />
            )}
          </button>
        </div>
      </div>

      {expanded && (
        <div
          className={`${DRAWER_HEIGHTS[drawerSize]} overflow-y-auto border-t border-[var(--hn-rule)] bg-[var(--hn-drawer)] px-6 py-3`}
        >
          {logs.length === 0 ? (
            <p className="py-3 text-center font-ledger text-xs text-[var(--hn-walnut)]">
              No actions recorded yet.
            </p>
          ) : (
            <ul className="space-y-2">
              {logs.map((entry) => {
                const isSuccess = entry.status === "success";
                return (
                  <li
                    key={entry.id}
                    className="rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-card)] px-3 py-2 text-xs shadow-[var(--hn-btn-shadow)]"
                  >
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <div className="font-ledger flex min-w-0 flex-1 items-start gap-2 text-[var(--hn-ink)]">
                        {isSuccess ? (
                          <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--hn-sage-text)]" />
                        ) : (
                          <XCircle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--hn-crimson-text)]" />
                        )}
                        <span className="min-w-0 whitespace-pre-wrap break-words">
                          {entry.command}
                        </span>
                      </div>
                      <div className="flex items-center gap-2">
                        <span
                          className={`rounded-sm px-1.5 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide ${
                            isSuccess ? "hn-pill-sage" : "hn-pill-crimson"
                          }`}
                        >
                          {entry.status}
                        </span>
                        <span className="font-ledger text-[11px] text-[var(--hn-walnut)]">
                          {entry.timestamp}
                        </span>
                      </div>
                    </div>
                    {entry.output && (
                      <pre className="font-ledger mt-1.5 whitespace-pre-wrap break-words rounded border border-[var(--hn-border-soft)] bg-[var(--hn-well)] px-2.5 py-1.5 text-xs text-[var(--hn-secondary)]">
                        {entry.output}
                      </pre>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}
    </section>
  );
}
