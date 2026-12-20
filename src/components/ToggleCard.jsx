import { Loader2 } from "lucide-react";

export default function ToggleCard({
  icon: Icon,
  title,
  description,
  statusLabel,
  requiresAuth = false,
  checked = false,
  loading = false,
  disabled = false,
  onChange,
  footerRight,
  children,
}) {
  const isDisabled = disabled || loading;

  return (
    <div className="hn-card flex flex-col justify-between p-5 transition-colors hover:border-[var(--hn-border-hard)]">
      <div className="flex items-start justify-between gap-4">
        <div className="flex items-start gap-3">
          {Icon && (
            <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-rust)]">
              <Icon className="h-4 w-4" />
            </div>
          )}
          <div className="space-y-1">
            <h3 className="text-sm font-semibold leading-snug text-[var(--hn-ink)]">
              {title}
            </h3>
            <p className="text-xs leading-relaxed text-[var(--hn-secondary)]">
              {description}
            </p>
          </div>
        </div>

        <button
          type="button"
          role="switch"
          aria-checked={checked}
          aria-label={title}
          disabled={isDisabled}
          onClick={() => onChange(!checked)}
          className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full border transition-colors focus:outline-none focus:ring-2 focus:ring-[var(--hn-rust)]/50 focus:ring-offset-2 focus:ring-offset-[var(--hn-card)] ${
            checked
              ? "border-[var(--hn-border-hard)] bg-[var(--hn-sage)]"
              : "border-[var(--hn-border-hard)] bg-[var(--hn-switch-off)]"
          } ${isDisabled ? "cursor-not-allowed opacity-60" : "cursor-pointer"}`}
        >
          <span
            className={`inline-flex h-4 w-4 transform items-center justify-center rounded-full bg-[var(--hn-switch-knob)] shadow-sm ring-1 ring-[var(--hn-border-hard)] transition-transform ${
              checked ? "translate-x-6" : "translate-x-1"
            }`}
          >
            {loading && (
              <Loader2 className="h-3 w-3 animate-spin text-[var(--hn-walnut)]" />
            )}
          </span>
        </button>
      </div>

      {children && <div className="mt-4">{children}</div>}

      <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-[var(--hn-rule)] pt-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <span
            className={`inline-flex shrink-0 items-center rounded-sm px-2 py-0.5 font-ledger text-xs font-semibold uppercase tracking-wide ${
              checked ? "hn-pill-sage" : "hn-pill-muted"
            }`}
          >
            {statusLabel ?? (checked ? "On" : "Off")}
          </span>
          {requiresAuth && (
            <span
              title="Your Ubuntu password will be requested to apply this change"
              className="inline-flex min-w-0 items-center gap-1.5 truncate text-xs text-[var(--hn-walnut)]"
            >
              <span
                className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--hn-ochre-fill)]"
                aria-hidden="true"
              />
              Asks for password
            </span>
          )}
        </div>
        {footerRight && (
          <div className="flex shrink-0 items-center gap-2">{footerRight}</div>
        )}
      </div>
    </div>
  );
}
