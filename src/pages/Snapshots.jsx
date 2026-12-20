import { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  FileJson,
  FolderOpen,
  History,
  Info,
  Loader2,
  Play,
  RefreshCw,
  ShieldAlert,
  X,
  XCircle,
} from "lucide-react";
import {
  applySnapshot,
  exportSnapshot,
  getSnapshotPreview,
  importSnapshotPreview,
} from "../services/tauriApi";

const formatProfileLabel = (slug) =>
  slug
    ? slug
        .split("-")
        .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
        .join(" ")
    : "Unavailable";

const formatDns = (dns) => {
  if (!dns) return "Not included";
  switch (dns.mode) {
    case "automatic":
      return "Automatic";
    case "cloudflare":
      return "Cloudflare";
    case "google":
      return "Google";
    case "custom":
      return `Custom (${(dns.customServers ?? []).join(", ")})`;
    default:
      return dns.mode || "Unknown";
  }
};

const formatProxy = (proxy) => {
  if (!proxy) return "Not included";
  if (!proxy.enabled) return "Off";
  return proxy.host && proxy.port
    ? `Manual (${proxy.host}:${proxy.port})`
    : "Manual";
};

const formatChargeLimit = (limit) => {
  if (!limit) return "Not supported / not included";
  return limit.start != null
    ? `${limit.start}% – ${limit.end}%`
    : `Stop at ${limit.end}%`;
};

const formatDiffValue = (key, value) => {
  if (key === "power.profile" && value && value !== "Unavailable") {
    return formatProfileLabel(value);
  }
  return value;
};

function PreviewRow({ label, value }) {
  return (
    <div className="flex items-center justify-between gap-3 py-1.5 text-xs">
      <span className="shrink-0 text-[var(--hn-secondary)]">{label}</span>
      <span
        className="font-ledger min-w-0 truncate text-right font-medium text-[var(--hn-ink)]"
        title={typeof value === "string" ? value : undefined}
      >
        {value}
      </span>
    </div>
  );
}

function OutcomeGroup({ title, items, tone }) {
  if (!items || items.length === 0) return null;
  const styles = {
    applied: "hn-pill-sage",
    skipped: "hn-well text-[var(--hn-secondary)]",
    failed: "hn-callout-crimson",
    cancelled: "hn-callout-ochre",
  };
  const Icon =
    tone === "applied"
      ? CheckCircle2
      : tone === "failed"
        ? XCircle
        : tone === "cancelled"
          ? ShieldAlert
          : Info;

  return (
    <div className={`rounded-md px-3 py-2.5 text-xs ${styles[tone]}`}>
      <div className="font-ledger mb-1.5 flex items-center gap-1.5 text-xs font-semibold uppercase tracking-wide">
        <Icon className="h-3.5 w-3.5 shrink-0" />
        <span>
          {title} ({items.length})
        </span>
      </div>
      <ul className="space-y-1">
        {items.map((item) => (
          <li key={item.key} className="break-words text-xs">
            <span className="font-semibold">{item.label}:</span> {item.message}
          </li>
        ))}
      </ul>
    </div>
  );
}

export default function Snapshots({ onLog }) {
  const [preview, setPreview] = useState(null);
  const [loadingPreview, setLoadingPreview] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [importing, setImporting] = useState(false);
  const [applying, setApplying] = useState(false);
  const [error, setError] = useState(null);
  const [imported, setImported] = useState(null);
  const [selectedKeys, setSelectedKeys] = useState([]);
  const [applyResult, setApplyResult] = useState(null);

  const loadPreview = useCallback(
    async ({ notify = false } = {}) => {
      setLoadingPreview(true);
      setError(null);
      const command = "snapshot preview (read-only)";
      try {
        const data = await getSnapshotPreview();
        setPreview(data);
        onLog?.({
          command,
          status: "success",
          output: `Prepared snapshot schema v${data?.schemaVersion ?? 1} preview.`,
          feedbackMessage: notify ? "Snapshot preview refreshed" : undefined,
        });
      } catch (err) {
        const message = typeof err === "string" ? err : String(err);
        setError(message);
        onLog?.({
          command,
          status: "error",
          output: message,
          feedbackMessage: "Could not load snapshot preview",
        });
      } finally {
        setLoadingPreview(false);
      }
    },
    [onLog]
  );

  useEffect(() => {
    loadPreview();
  }, [loadPreview]);

  const handleExport = async () => {
    setExporting(true);
    setError(null);
    const command = "export snapshot (native dialog)";
    try {
      const res = await exportSnapshot();
      if (res?.cancelled) {
        onLog?.({
          command,
          status: "success",
          output: "Export cancelled.",
          feedbackMessage: "Snapshot export cancelled",
        });
      } else {
        const name = res?.filename || "tuxtune-snapshot.json";
        onLog?.({
          command,
          status: "success",
          output: `Saved ${name} (schema v${res?.schemaVersion ?? 1}).`,
          feedbackMessage: `Snapshot saved to ${name}`,
        });
      }
    } catch (err) {
      const message = typeof err === "string" ? err : String(err);
      setError(message);
      onLog?.({
        command,
        status: "error",
        output: message,
        feedbackMessage: "Could not export snapshot",
      });
    } finally {
      setExporting(false);
    }
  };

  const handleImport = async () => {
    setImporting(true);
    setError(null);
    setApplyResult(null);
    const command = "import snapshot preview (native dialog)";
    try {
      const res = await importSnapshotPreview();
      if (res?.cancelled) {
        onLog?.({
          command,
          status: "success",
          output: "Import cancelled.",
        });
        return;
      }
      setImported(res);
      const defaults = (res?.changes ?? [])
        .filter((item) => item.supported && item.differs)
        .map((item) => item.key);
      setSelectedKeys(defaults);
      const name = res?.filename || "snapshot.json";
      onLog?.({
        command,
        status: "success",
        output: `Validated ${name} (${res?.changes?.length ?? 0} setting(s) compared).`,
        feedbackMessage: `Loaded ${name}`,
      });
    } catch (err) {
      const message = typeof err === "string" ? err : String(err);
      setError(message);
      onLog?.({
        command,
        status: "error",
        output: message,
        feedbackMessage: "Could not import snapshot",
      });
    } finally {
      setImporting(false);
    }
  };

  const toggleKey = (key) => {
    setSelectedKeys((prev) =>
      prev.includes(key) ? prev.filter((k) => k !== key) : [...prev, key]
    );
  };

  const handleClearImport = () => {
    setImported(null);
    setSelectedKeys([]);
    setApplyResult(null);
    setError(null);
  };

  const handleApply = async () => {
    if (!imported?.snapshotJson || selectedKeys.length === 0) return;
    setApplying(true);
    setError(null);
    setApplyResult(null);
    const command = `apply snapshot (${selectedKeys.length} selected)`;
    try {
      const res = await applySnapshot(imported.snapshotJson, selectedKeys);
      setApplyResult(res);
      const appliedCount = res?.applied?.length ?? 0;
      const skippedCount = res?.skipped?.length ?? 0;
      const failedCount = res?.failed?.length ?? 0;
      const cancelledCount = res?.cancelled?.length ?? 0;
      const hasIssues = failedCount > 0 || cancelledCount > 0;
      onLog?.({
        command,
        status: hasIssues ? "error" : "success",
        output: `Applied ${appliedCount}, skipped ${skippedCount}, failed ${failedCount}, cancelled ${cancelledCount}.`,
        feedbackMessage: `Snapshot restore: ${appliedCount} applied${skippedCount ? `, ${skippedCount} skipped` : ""}${failedCount ? `, ${failedCount} failed` : ""}${cancelledCount ? `, ${cancelledCount} cancelled` : ""}`,
      });
      await loadPreview();
      setSelectedKeys([]);
    } catch (err) {
      const message = typeof err === "string" ? err : String(err);
      setError(message);
      onLog?.({
        command,
        status: "error",
        output: message,
        feedbackMessage: "Snapshot restore failed",
      });
    } finally {
      setApplying(false);
    }
  };

  const net = preview?.network;
  const power = preview?.power;
  const meta = preview?.metadata;
  const changes = imported?.changes ?? [];
  const busy = exporting || importing || applying;

  return (
    <div className="space-y-6">
      <div className="hn-double-rule pb-4">
        <p className="hn-eyebrow">Archive Ledger · No. 04</p>
        <h2 className="font-display mt-0.5 text-2xl font-bold tracking-tight text-[var(--hn-ink)]">
          Snapshots
        </h2>
        <p className="mt-1 text-sm text-[var(--hn-secondary)]">
          Export current TuxTune settings or preview and restore a saved JSON
          snapshot.
        </p>
      </div>

      {error && (
        <div className="hn-callout-crimson flex items-start gap-2.5 rounded-md px-4 py-3 text-xs">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <span className="break-words">{error}</span>
        </div>
      )}

      <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-2">
        {/* Export Current Snapshot */}
        <section className="hn-card p-5">
          <div className="mb-4 flex items-start justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <div className="flex h-8 w-8 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-rust)]">
                <FileJson className="h-4 w-4" />
              </div>
              <div>
                <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                  Export Current Snapshot
                </h3>
                <p className="font-ledger text-xs text-[var(--hn-walnut)]">
                  SCHEMA V{preview?.schemaVersion ?? 1} · Non-secret settings
                  only
                </p>
              </div>
            </div>
          </div>

          {!preview && loadingPreview ? (
            <div className="flex items-center justify-center py-10 font-ledger text-xs uppercase tracking-wider text-[var(--hn-walnut)]">
              <Loader2 className="mr-2 h-4 w-4 animate-spin text-[var(--hn-rust)]" />
              Reading current settings…
            </div>
          ) : (
            <div className="divide-y divide-[var(--hn-rule)]">
              <PreviewRow
                label="Faster Internet (BBR)"
                value={
                  net?.tcpBbr == null
                    ? "Unavailable"
                    : net.tcpBbr
                      ? "Active"
                      : "Standard"
                }
              />
              <PreviewRow
                label="Wi-Fi Battery Saver"
                value={
                  net?.wifiPowersave === "enabled"
                    ? "On"
                    : net?.wifiPowersave === "disabled"
                      ? "Off"
                      : "Default / omitted"
                }
              />
              <PreviewRow label="DNS Provider" value={formatDns(net?.dns)} />
              <PreviewRow
                label="System Proxy"
                value={formatProxy(net?.systemProxy)}
              />
              <PreviewRow
                label="Power Profile"
                value={
                  power?.profile
                    ? formatProfileLabel(power.profile)
                    : "Unavailable / omitted"
                }
              />
              <PreviewRow
                label="CPU Boost / Turbo"
                value={
                  power?.cpuBoost == null
                    ? "Not exposed / omitted"
                    : power.cpuBoost
                      ? "Enabled"
                      : "Disabled"
                }
              />
              <PreviewRow
                label="Battery Charge Limit"
                value={formatChargeLimit(power?.batteryChargeLimit)}
              />
              <PreviewRow
                label="Conservation Mode"
                value={
                  power?.conservationMode == null
                    ? "Not supported / omitted"
                    : power.conservationMode
                      ? "On"
                      : "Off"
                }
              />
              {meta?.distro && (
                <PreviewRow label="System (metadata)" value={meta.distro} />
              )}
              {meta?.primeMode && (
                <PreviewRow
                  label="PRIME Mode (read-only)"
                  value={meta.primeMode}
                />
              )}
            </div>
          )}

          <p className="hn-inset mt-4 flex items-start gap-1.5 px-3 py-2 text-xs text-[var(--hn-secondary)]">
            <Info className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--hn-ochre-text)]" />
            <span>
              Hotspot passwords, proxy credentials, and GPU PRIME mode are
              excluded from snapshots.
            </span>
          </p>

          <div className="mt-4 flex flex-wrap items-center justify-end gap-2">
            <button
              type="button"
              onClick={() => loadPreview({ notify: true })}
              disabled={loadingPreview || busy}
              className="hn-btn-press hn-btn-secondary inline-flex items-center gap-1.5 rounded-md px-3 py-2 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-60"
            >
              {loadingPreview ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <RefreshCw className="h-3.5 w-3.5 text-[var(--hn-rust)]" />
              )}
              <span>Refresh Preview</span>
            </button>
            <button
              type="button"
              onClick={handleExport}
              disabled={!preview || busy}
              className={`hn-btn-press inline-flex items-center gap-1.5 rounded-md px-3.5 py-2 text-xs font-semibold disabled:cursor-not-allowed ${
                !preview || busy ? "hn-btn-disabled" : "hn-btn-primary"
              }`}
            >
              {exporting ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Download className="h-3.5 w-3.5" />
              )}
              <span>Export JSON</span>
            </button>
          </div>
        </section>

        {/* Import & Restore Snapshot */}
        <section className="hn-card p-5">
          <div className="mb-4 flex items-start justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <div className="flex h-8 w-8 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-denim)]">
                <History className="h-4 w-4" />
              </div>
              <div>
                <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                  Import &amp; Restore Snapshot
                </h3>
                <p className="text-xs text-[var(--hn-walnut)]">
                  Validated against this computer before applying
                </p>
              </div>
            </div>

            {imported && (
              <button
                type="button"
                onClick={handleClearImport}
                disabled={busy}
                className="inline-flex items-center gap-1 rounded px-2 py-1 text-xs font-medium text-[var(--hn-walnut)] transition-colors hover:bg-[var(--hn-inset)] hover:text-[var(--hn-ink)] disabled:opacity-50"
              >
                <X className="h-3.5 w-3.5" />
                <span>Clear</span>
              </button>
            )}
          </div>

          {!imported ? (
            <div className="flex flex-col items-center justify-center rounded-md border-2 border-dashed border-[var(--hn-rule)] bg-[var(--hn-well)] px-4 py-10 text-center">
              <FolderOpen className="h-7 w-7 text-[var(--hn-ochre-text)]" />
              <p className="mt-3 max-w-xs text-xs text-[var(--hn-secondary)]">
                Choose a saved TuxTune JSON snapshot to inspect changes before
                restoring.
              </p>
              <button
                type="button"
                onClick={handleImport}
                disabled={busy}
                className="hn-btn-press hn-btn-secondary mt-4 inline-flex items-center gap-1.5 rounded-md px-3.5 py-2 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-60"
              >
                {importing ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin text-[var(--hn-rust)]" />
                ) : (
                  <FolderOpen className="h-3.5 w-3.5 text-[var(--hn-rust)]" />
                )}
                <span>Choose JSON File</span>
              </button>
            </div>
          ) : (
            <div className="space-y-4">
              <div className="hn-inset flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs">
                <span
                  className="font-ledger min-w-0 truncate font-medium text-[var(--hn-ink)]"
                  title={imported.filename}
                >
                  {imported.filename}
                </span>
                <span className="hn-pill-muted shrink-0 rounded-sm px-2 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide">
                  Schema v{imported.snapshot?.schemaVersion ?? 1}
                </span>
              </div>

              {changes.length === 0 ? (
                <p className="text-xs text-[var(--hn-walnut)]">
                  This snapshot contains no restorable settings.
                </p>
              ) : (
                <div className="divide-y divide-[var(--hn-rule)] overflow-hidden rounded-md border border-[var(--hn-border-soft)]">
                  {changes.map((item) => {
                    const selectable = Boolean(item.supported && item.differs);
                    const checked = selectedKeys.includes(item.key);
                    return (
                      <label
                        key={item.key}
                        className={`flex items-start gap-3 px-3 py-2.5 text-xs odd:bg-[var(--hn-card)] even:bg-[var(--hn-well)] ${
                          selectable
                            ? "cursor-pointer hover:bg-[var(--hn-inset)]"
                            : "cursor-default opacity-80"
                        }`}
                      >
                        <input
                          type="checkbox"
                          checked={checked}
                          disabled={!selectable || busy}
                          onChange={() => toggleKey(item.key)}
                          className="mt-0.5 h-3.5 w-3.5 rounded accent-[var(--hn-rust)] disabled:opacity-40"
                        />
                        <div className="min-w-0 flex-1 space-y-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="font-semibold text-[var(--hn-ink)]">
                              {item.label}
                            </span>
                            {item.requiresAdmin && item.supported && (
                              <span className="hn-pill-ochre rounded-sm px-1.5 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide">
                                Asks for password
                              </span>
                            )}
                            {!item.supported && (
                              <span className="hn-pill-muted rounded-sm px-1.5 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide">
                                Unsupported
                              </span>
                            )}
                            {item.supported && !item.differs && (
                              <span className="hn-pill-sage rounded-sm px-1.5 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide">
                                Already matches
                              </span>
                            )}
                          </div>
                          <div className="font-ledger flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-[var(--hn-walnut)]">
                            <span>
                              Current:{" "}
                              <span className="text-[var(--hn-secondary)]">
                                {formatDiffValue(item.key, item.current)}
                              </span>
                            </span>
                            <span>→</span>
                            <span>
                              Snapshot:{" "}
                              <span className="font-semibold text-[var(--hn-ink)]">
                                {formatDiffValue(item.key, item.target)}
                              </span>
                            </span>
                          </div>
                          {item.reason && (
                            <p className="text-xs text-[var(--hn-ochre-text)]">
                              {item.reason}
                            </p>
                          )}
                        </div>
                      </label>
                    );
                  })}
                </div>
              )}

              {applyResult && (
                <div className="space-y-2">
                  <OutcomeGroup
                    title="Applied"
                    items={applyResult.applied}
                    tone="applied"
                  />
                  <OutcomeGroup
                    title="Skipped"
                    items={applyResult.skipped}
                    tone="skipped"
                  />
                  <OutcomeGroup
                    title="Cancelled"
                    items={applyResult.cancelled}
                    tone="cancelled"
                  />
                  <OutcomeGroup
                    title="Failed"
                    items={applyResult.failed}
                    tone="failed"
                  />
                </div>
              )}

              <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                <button
                  type="button"
                  onClick={handleImport}
                  disabled={busy}
                  className="hn-btn-press hn-btn-secondary inline-flex items-center gap-1.5 rounded-md px-3 py-2 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-60"
                >
                  {importing ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <FolderOpen className="h-3.5 w-3.5 text-[var(--hn-rust)]" />
                  )}
                  <span>Choose Another</span>
                </button>

                <button
                  type="button"
                  onClick={handleApply}
                  disabled={selectedKeys.length === 0 || busy}
                  className={`hn-btn-press inline-flex items-center gap-1.5 rounded-md px-3.5 py-2 text-xs font-semibold disabled:cursor-not-allowed ${
                    selectedKeys.length === 0 || busy
                      ? "hn-btn-disabled"
                      : "hn-btn-sage"
                  }`}
                >
                  {applying ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <Play className="h-3.5 w-3.5" />
                  )}
                  <span>
                    Apply Selected
                    {selectedKeys.length > 0 ? ` (${selectedKeys.length})` : ""}
                  </span>
                </button>
              </div>
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
