import { LayoutDashboard, Network, Zap, History } from "lucide-react";
import tuxtuneLogo from "../assets/tuxtune-logo.png";

const NAV_ITEMS = [
  { id: "dashboard", label: "Dashboard", icon: LayoutDashboard },
  { id: "network", label: "Network", icon: Network },
  { id: "power", label: "Power & GPU", icon: Zap },
  { id: "snapshots", label: "Snapshots", icon: History },
];

const THEME_OPTIONS = [
  { id: "gruvbox", label: "Gruvbox" },
  { id: "high-noon", label: "Cream" },
  { id: "classic", label: "Slate" },
];

export default function Sidebar({
  activeTab,
  onSelectTab,
  theme,
  onChangeTheme,
}) {
  return (
    <aside className="flex w-60 shrink-0 flex-col border-r border-[var(--hn-rule)] bg-[var(--hn-sidebar)] text-[var(--hn-ink)]">
      <div className="hn-double-rule flex items-center gap-3 px-5 py-4">
        <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full bg-[var(--hn-card)] p-0.5 shadow-[var(--hn-btn-shadow)] ring-2 ring-[var(--hn-border-hard)]">
          <img
            src={tuxtuneLogo}
            alt="TuxTune"
            className="h-full w-full rounded-full object-contain"
          />
        </div>
        <div className="min-w-0">
          <h1 className="font-display text-lg font-bold leading-tight tracking-tight text-[var(--hn-ink)]">
            TuxTune
          </h1>
          <p className="font-ledger text-[10px] font-medium uppercase tracking-[0.14em] text-[var(--hn-walnut)]">
            Field Control Center
          </p>
        </div>
      </div>

      <div className="flex items-center gap-2 px-4 pt-3 pb-1 text-[var(--hn-walnut)]">
        <span className="h-px flex-1 bg-[var(--hn-rule)]" />
        <span className="text-[10px] leading-none" aria-hidden="true">
          ✦
        </span>
        <span className="h-px flex-1 bg-[var(--hn-rule)]" />
      </div>

      <nav className="flex-1 space-y-1.5 p-3" aria-label="Primary navigation">
        {NAV_ITEMS.map(({ id, label, icon: Icon }) => {
          const isActive = activeTab === id;
          return (
            <button
              key={id}
              type="button"
              onClick={() => onSelectTab(id)}
              className={`hn-btn-press flex w-full items-center gap-3 rounded-md px-3 py-2.5 text-sm transition-colors ${
                isActive
                  ? "border border-[var(--hn-border-hard)] border-l-4 border-l-[var(--hn-rust)] bg-[var(--hn-card)] font-semibold text-[var(--hn-ink)] shadow-[var(--hn-btn-shadow)]"
                  : "border border-transparent font-medium text-[var(--hn-secondary)] hover:bg-[var(--hn-inset)] hover:text-[var(--hn-ink)]"
              }`}
            >
              <Icon
                className={`h-4 w-4 shrink-0 ${
                  isActive
                    ? "text-[var(--hn-rust)]"
                    : "text-[var(--hn-walnut)]"
                }`}
              />
              <span>{label}</span>
            </button>
          );
        })}
      </nav>

      <div className="space-y-3 border-t border-[var(--hn-rule)] px-4 py-3">
        <div className="space-y-1.5">
          <p className="font-ledger text-[10px] uppercase tracking-[0.14em] text-[var(--hn-walnut)]">
            Appearance
          </p>
          <div
            role="group"
            aria-label="Appearance theme"
            className="grid grid-cols-3 gap-1 rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-well)] p-1"
          >
            {THEME_OPTIONS.map(({ id, label }) => {
              const active = theme === id;
              return (
                <button
                  key={id}
                  type="button"
                  aria-pressed={active}
                  onClick={() => onChangeTheme?.(id)}
                  className={`rounded-sm border px-1.5 py-1 text-xs font-medium transition-colors ${
                    active
                      ? "border-[var(--hn-border-hard)] bg-[var(--hn-card)] text-[var(--hn-ink)] shadow-[var(--hn-btn-shadow)]"
                      : "border-transparent text-[var(--hn-walnut)] hover:text-[var(--hn-ink)]"
                  }`}
                >
                  {label}
                </button>
              );
            })}
          </div>
        </div>

        <p className="font-ledger text-[10px] uppercase tracking-[0.14em] text-[var(--hn-walnut)]">
          ✦ ED. V1.0 · LINUX
        </p>
      </div>
    </aside>
  );
}
