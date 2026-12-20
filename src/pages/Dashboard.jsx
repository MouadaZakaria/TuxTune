import { useCallback, useEffect, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  BatteryCharging,
  Cpu,
  HardDrive,
  Laptop,
  Loader2,
  Monitor,
  Network,
  RefreshCw,
  Thermometer,
} from "lucide-react";
import {
  getDashboardOverview,
  getDashboardTelemetry,
} from "../services/tauriApi";

// Static 21-bucket width lookup (0%–100% in 5% steps) with zero inline CSS props.
const WIDTH_CLASSES = [
  "w-0",
  "w-[5%]",
  "w-[10%]",
  "w-[15%]",
  "w-[20%]",
  "w-[25%]",
  "w-[30%]",
  "w-[35%]",
  "w-[40%]",
  "w-[45%]",
  "w-[50%]",
  "w-[55%]",
  "w-[60%]",
  "w-[65%]",
  "w-[70%]",
  "w-[75%]",
  "w-[80%]",
  "w-[85%]",
  "w-[90%]",
  "w-[95%]",
  "w-full",
];

const percentToWidthClass = (pct) => {
  if (typeof pct !== "number" || !Number.isFinite(pct) || pct <= 0) {
    return WIDTH_CLASSES[0];
  }
  const idx = Math.min(20, Math.max(0, Math.round(pct / 5)));
  return WIDTH_CLASSES[idx];
};

const barToneClass = (pct) => {
  if (typeof pct !== "number" || !Number.isFinite(pct)) {
    return "bg-[var(--hn-walnut)]";
  }
  if (pct >= 90) return "bg-[var(--hn-rust)]";
  if (pct >= 75) return "bg-[var(--hn-ochre-fill)]";
  return "bg-[var(--hn-sage)]";
};

const formatUptime = (seconds) => {
  if (typeof seconds !== "number" || !Number.isFinite(seconds) || seconds < 0) {
    return "—";
  }
  if (seconds < 60) return "< 1m";
  const days = Math.floor(seconds / 86400);
  const hours = Math.floor((seconds % 86400) / 3600);
  const mins = Math.floor((seconds % 3600) / 60);
  if (days > 0) return `${days}d ${hours}h ${mins}m`;
  if (hours > 0) return `${hours}h ${mins}m`;
  return `${mins}m`;
};

const formatGibFromKib = (kib) => {
  if (typeof kib !== "number" || !Number.isFinite(kib)) return "—";
  return `${(kib / (1024 * 1024)).toFixed(1)} GiB`;
};

const formatGibFromBytes = (bytes) => {
  if (typeof bytes !== "number" || !Number.isFinite(bytes)) return "—";
  return `${(bytes / 1024 ** 3).toFixed(1)} GiB`;
};

const formatDnsLabel = (mode) => {
  switch (mode) {
    case "default":
      return "Automatic";
    case "cloudflare":
      return "Cloudflare";
    case "google":
      return "Google";
    case "custom":
      return "Custom";
    case "none":
      return "Offline";
    default:
      return mode || "Unknown";
  }
};

const formatWifiPowersaveLabel = (state) => {
  switch (state) {
    case "on":
    case "enabled":
      return "On";
    case "off":
    case "disabled":
      return "Off";
    case "default":
      return "Default";
    default:
      return "Unknown";
  }
};

const formatProfileLabel = (slug) =>
  slug
    ? slug
        .split("-")
        .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
        .join(" ")
    : "Unavailable";

const formatRuntimePill = (status) => {
  if (status === "active") {
    return { label: "Active", className: "hn-pill-sage" };
  }
  if (
    status === "suspended" ||
    status === "suspending" ||
    status === "resuming"
  ) {
    return { label: "Suspended", className: "hn-pill-ochre" };
  }
  return { label: status || "Unknown", className: "hn-pill-muted" };
};

function MeterBar({ percent, barClass }) {
  const widthClass = percentToWidthClass(percent);
  const tone = barClass || barToneClass(percent);
  return (
    <div className="h-2.5 w-full overflow-hidden rounded-sm border border-[var(--hn-border-soft)] bg-[var(--hn-well)]">
      <div
        className={`h-full rounded-[1px] transition-all duration-300 ${tone} ${widthClass}`}
      />
    </div>
  );
}

function SummaryRow({
  label,
  value,
  valueClass = "text-[var(--hn-ink)]",
  title,
}) {
  return (
    <div className="flex items-center justify-between gap-3 py-1.5 text-xs">
      <span className="shrink-0 text-[var(--hn-secondary)]">{label}</span>
      <span
        className={`font-ledger min-w-0 truncate text-right font-medium ${valueClass}`}
        title={title || (typeof value === "string" ? value : undefined)}
      >
        {value}
      </span>
    </div>
  );
}

export default function Dashboard({ onLog, onNavigate, isActive = true }) {
  const [overview, setOverview] = useState(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(null);
  const [liveEnabled, setLiveEnabled] = useState(true);
  const inFlightRef = useRef(false);
  const quickSampleDoneRef = useRef(false);

  const applyTelemetry = useCallback((tel) => {
    setOverview((prev) => {
      if (!prev) return prev;
      return {
        ...prev,
        host: {
          ...prev.host,
          uptimeSeconds: tel.uptimeSeconds ?? prev.host?.uptimeSeconds,
        },
        resources: {
          ...prev.resources,
          logicalCpuCount:
            tel.resources?.logicalCpuCount ?? prev.resources?.logicalCpuCount,
          cpuPercent: tel.resources?.cpuPercent ?? prev.resources?.cpuPercent,
          loadAvg: tel.resources?.loadAvg ?? prev.resources?.loadAvg,
          memory: tel.resources?.memory ?? prev.resources?.memory,
        },
        power: {
          ...prev.power,
          ...tel.power,
        },
      };
    });
  }, []);

  const loadOverview = useCallback(
    async ({ notify = false } = {}) => {
      setLoading(true);
      setError(null);
      const command = "dashboard overview (read-only)";
      try {
        const result = await getDashboardOverview();
        setOverview(result);
        const cpuCount = result?.resources?.logicalCpuCount ?? 0;
        const diskCount = result?.resources?.disks?.length ?? 0;
        onLog?.({
          command,
          status: "success",
          output: `Loaded ${result?.host?.distro ?? "Linux"} (${cpuCount} CPUs, ${diskCount} disk mount(s)).`,
          feedbackMessage: notify ? "Dashboard refreshed" : undefined,
        });
      } catch (err) {
        const message = typeof err === "string" ? err : String(err);
        setError(message);
        onLog?.({
          command,
          status: "error",
          output: message,
          feedbackMessage: "Could not load dashboard overview",
        });
      } finally {
        setLoading(false);
      }
    },
    [onLog]
  );

  useEffect(() => {
    loadOverview();
  }, [loadOverview]);

  // If the first snapshot had no prior /proc/stat baseline (cpuPercent == null),
  // grab one quick 400ms follow-up sample so CPU % appears promptly even if Live is paused.
  useEffect(() => {
    if (!overview || overview.resources?.cpuPercent != null) return undefined;
    if (quickSampleDoneRef.current) return undefined;

    let cancelled = false;
    const timer = setTimeout(async () => {
      if (cancelled || inFlightRef.current) return;
      quickSampleDoneRef.current = true;
      inFlightRef.current = true;
      try {
        const tel = await getDashboardTelemetry();
        if (!cancelled) applyTelemetry(tel);
      } catch {
        // Ignore transient background sampling error.
      } finally {
        inFlightRef.current = false;
      }
    }, 400);

    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [overview, applyTelemetry]);

  // Pure /proc + /sys telemetry loop (3s chained setTimeout, pauses on document.hidden or inactive tab).
  useEffect(() => {
    if (!liveEnabled || !isActive) return undefined;

    let cancelled = false;
    let timer = null;

    const schedule = (delayMs) => {
      if (cancelled) return;
      if (timer) clearTimeout(timer);
      timer = setTimeout(tick, delayMs);
    };

    const tick = async () => {
      if (cancelled) return;
      if (document.hidden || inFlightRef.current) {
        schedule(3000);
        return;
      }
      inFlightRef.current = true;
      try {
        const tel = await getDashboardTelemetry();
        if (!cancelled) applyTelemetry(tel);
      } catch {
        // Keep last good snapshot silently without spamming ActivityLog.
      } finally {
        inFlightRef.current = false;
        schedule(3000);
      }
    };

    const onVisibilityChange = () => {
      if (!document.hidden && !cancelled) {
        schedule(250);
      }
    };

    document.addEventListener("visibilitychange", onVisibilityChange);
    schedule(250);

    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisibilityChange);
    };
  }, [liveEnabled, isActive, applyTelemetry]);

  const host = overview?.host;
  const res = overview?.resources;
  const mem = res?.memory;
  const disks = res?.disks ?? [];
  const net = overview?.network;
  const power = overview?.power;
  const battery = power?.primaryBattery;
  const gpus = power?.gpus ?? [];
  const conflictCount = power?.daemonConflictCount ?? 0;

  return (
    <div className="space-y-6">
      <div className="hn-double-rule flex flex-wrap items-end justify-between gap-4 pb-4">
        <div>
          <p className="hn-eyebrow">Dispatch · No. 01</p>
          <h2 className="font-display mt-0.5 text-2xl font-bold tracking-tight text-[var(--hn-ink)]">
            Dashboard
          </h2>
          <p className="mt-1 text-sm text-[var(--hn-secondary)]">
            System overview and TuxTune module status
          </p>
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setLiveEnabled((v) => !v)}
            className={`hn-btn-press inline-flex items-center gap-1.5 rounded-md px-3 py-2 font-ledger text-xs font-semibold uppercase tracking-wide ${
              liveEnabled ? "hn-btn-sage" : "hn-btn-secondary"
            }`}
            title="Toggle automatic 3-second resource & sensor updates"
          >
            <Activity className="h-3.5 w-3.5" />
            <span>{liveEnabled ? "Live: On" : "Live: Off"}</span>
          </button>

          <button
            type="button"
            onClick={() => loadOverview({ notify: true })}
            disabled={loading}
            className="hn-btn-press hn-btn-secondary inline-flex items-center gap-1.5 rounded-md px-3 py-2 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-60"
          >
            {loading ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <RefreshCw className="h-3.5 w-3.5 text-[var(--hn-rust)]" />
            )}
            <span>Refresh</span>
          </button>
        </div>
      </div>

      {error && (
        <div className="hn-callout-crimson flex items-start gap-2.5 rounded-md px-4 py-3 text-xs">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <span className="break-words">{error}</span>
        </div>
      )}

      {!overview && loading ? (
        <div className="hn-card flex items-center justify-center py-16 font-ledger text-xs uppercase tracking-wider text-[var(--hn-walnut)]">
          <Loader2 className="mr-2 h-4 w-4 animate-spin text-[var(--hn-rust)]" />
          Reading system overview…
        </div>
      ) : null}

      {overview && (
        <>
          {/* Host Manifest Placard */}
          <div className="hn-card border-l-4 border-l-[var(--hn-ochre-fill)] px-5 py-4">
            <div className="flex flex-wrap items-center gap-x-6 gap-y-2 text-xs">
              <div className="flex items-center gap-2 text-sm font-semibold text-[var(--hn-ink)]">
                <Laptop className="h-4 w-4 text-[var(--hn-rust)]" />
                <span>{host?.distro ?? "Linux"}</span>
              </div>
              <div>
                <span className="font-ledger text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                  Kernel{" "}
                </span>
                <span className="font-ledger font-medium text-[var(--hn-ink)]">
                  {host?.kernel ?? "—"}
                </span>
              </div>
              <div>
                <span className="font-ledger text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                  Host{" "}
                </span>
                <span className="font-ledger font-medium text-[var(--hn-ink)]">
                  {host?.hostname ?? "—"}
                </span>
              </div>
              <div>
                <span className="font-ledger text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                  Arch{" "}
                </span>
                <span className="font-ledger font-medium text-[var(--hn-ink)]">
                  {host?.arch ?? "—"}
                </span>
              </div>
              <div>
                <span className="font-ledger text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                  Uptime{" "}
                </span>
                <span className="font-ledger font-medium text-[var(--hn-ink)]">
                  {formatUptime(host?.uptimeSeconds)}
                </span>
              </div>
              {(host?.desktop || host?.sessionType) && (
                <div>
                  <span className="font-ledger text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                    Session{" "}
                  </span>
                  <span className="font-ledger font-medium text-[var(--hn-ink)]">
                    {[host?.desktop, host?.sessionType]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                </div>
              )}
            </div>
            {host?.cpuModel && (
              <p
                className="font-ledger mt-2.5 truncate border-t border-dotted border-[var(--hn-rule)] pt-2 text-xs text-[var(--hn-secondary)]"
                title={host.cpuModel}
              >
                <span className="text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                  CPU ·{" "}
                </span>
                <span className="text-[var(--hn-ink)]">{host.cpuModel}</span>
              </p>
            )}
          </div>

          {/* 2x2 Summary Grid */}
          <div className="grid grid-cols-1 items-start gap-4 md:grid-cols-2">
            {/* CPU & Memory */}
            <section className="hn-card p-5">
              <div className="mb-4 flex items-center justify-between gap-2">
                <div className="flex items-center gap-2.5">
                  <div className="flex h-8 w-8 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-sage-text)]">
                    <Cpu className="h-4 w-4" />
                  </div>
                  <div>
                    <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                      CPU &amp; Memory
                    </h3>
                    <p className="font-ledger text-xs text-[var(--hn-walnut)]">
                      {res?.logicalCpuCount ?? 0} logical cores
                    </p>
                  </div>
                </div>
                {Array.isArray(res?.loadAvg) && (
                  <span
                    className="hn-pill-muted rounded-sm px-2 py-0.5 font-ledger text-xs font-medium text-[var(--hn-ink)]"
                    title="Load average (1m / 5m / 15m)"
                  >
                    {res.loadAvg.map((v) => v.toFixed(2)).join(" / ")}
                  </span>
                )}
              </div>

              <div className="space-y-4">
                <div>
                  <div className="mb-1.5 flex items-center justify-between text-xs">
                    <span className="text-[var(--hn-secondary)]">
                      CPU usage
                    </span>
                    <span className="font-ledger font-semibold text-[var(--hn-ink)]">
                      {typeof res?.cpuPercent === "number"
                        ? `${res.cpuPercent.toFixed(1)}%`
                        : "Sampling…"}
                    </span>
                  </div>
                  <MeterBar percent={res?.cpuPercent} />
                </div>

                <div>
                  <div className="mb-1.5 flex items-center justify-between text-xs">
                    <span className="text-[var(--hn-secondary)]">
                      Memory (RAM)
                    </span>
                    <span className="font-ledger font-semibold text-[var(--hn-ink)]">
                      {mem?.memTotalKib
                        ? `${formatGibFromKib(mem.memUsedKib)} / ${formatGibFromKib(mem.memTotalKib)} (${mem.memPercent?.toFixed(1) ?? "0.0"}%)`
                        : "—"}
                    </span>
                  </div>
                  <MeterBar percent={mem?.memPercent} />
                </div>

                <div>
                  <div className="mb-1.5 flex items-center justify-between text-xs">
                    <span className="text-[var(--hn-secondary)]">Swap</span>
                    <span className="font-ledger font-semibold text-[var(--hn-ink)]">
                      {mem?.swapTotalKib > 0
                        ? `${formatGibFromKib(mem.swapUsedKib)} / ${formatGibFromKib(mem.swapTotalKib)} (${mem.swapPercent?.toFixed(1) ?? "0.0"}%)`
                        : "No swap configured"}
                    </span>
                  </div>
                  {mem?.swapTotalKib > 0 && (
                    <MeterBar percent={mem.swapPercent} />
                  )}
                </div>
              </div>
            </section>

            {/* Storage */}
            <section className="hn-card p-5">
              <div className="mb-4 flex items-center gap-2.5">
                <div className="flex h-8 w-8 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-denim)]">
                  <HardDrive className="h-4 w-4" />
                </div>
                <div>
                  <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                    Storage
                  </h3>
                  <p className="text-xs text-[var(--hn-walnut)]">
                    Mounted system volumes
                  </p>
                </div>
              </div>

              {disks.length === 0 ? (
                <p className="text-xs text-[var(--hn-walnut)]">
                  Disk usage information is unavailable.
                </p>
              ) : (
                <div className="space-y-4">
                  {disks.map((disk) => (
                    <div key={disk.mount}>
                      <div className="mb-1.5 flex items-center justify-between gap-2 text-xs">
                        <span className="font-ledger font-semibold text-[var(--hn-ink)]">
                          {disk.mount}
                        </span>
                        <span className="font-ledger text-[var(--hn-ink)]">
                          {formatGibFromBytes(disk.usedBytes)} /{" "}
                          {formatGibFromBytes(disk.totalBytes)}
                          {typeof disk.percent === "number"
                            ? ` (${disk.percent.toFixed(1)}%)`
                            : ""}
                        </span>
                      </div>
                      <MeterBar percent={disk.percent} />
                      <p className="font-ledger mt-1 text-xs text-[var(--hn-walnut)]">
                        {formatGibFromBytes(disk.availableBytes)} free
                      </p>
                    </div>
                  ))}
                </div>
              )}
            </section>

            {/* Network Summary */}
            <section className="hn-card p-5">
              <div className="mb-3 flex items-center justify-between gap-2">
                <div className="flex items-center gap-2.5">
                  <div className="flex h-8 w-8 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-rust)]">
                    <Network className="h-4 w-4" />
                  </div>
                  <div>
                    <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                      Network Summary
                    </h3>
                    <p className="text-xs text-[var(--hn-walnut)]">
                      Current connectivity &amp; tuning
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => onNavigate?.("network")}
                  className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-semibold text-[var(--hn-rust)] transition-colors hover:bg-[var(--hn-inset)]"
                >
                  <span>Open Network</span>
                  <ArrowRight className="h-3.5 w-3.5" />
                </button>
              </div>

              <div className="divide-y divide-[var(--hn-rule)]">
                <SummaryRow
                  label="Connection"
                  value={net?.activeConnection || "Disconnected"}
                  valueClass={
                    net?.activeConnection
                      ? "text-[var(--hn-ink)]"
                      : "text-[var(--hn-walnut)]"
                  }
                />
                <SummaryRow
                  label="DNS"
                  value={formatDnsLabel(net?.dnsMode)}
                />
                <SummaryRow
                  label="Faster Internet (BBR)"
                  value={net?.bbrEnabled ? "Active" : "Standard"}
                  valueClass={
                    net?.bbrEnabled
                      ? "text-[var(--hn-sage-text)]"
                      : "text-[var(--hn-secondary)]"
                  }
                />
                <SummaryRow
                  label="Wi-Fi Battery Saver"
                  value={formatWifiPowersaveLabel(net?.wifiPowersave)}
                />
                <SummaryRow
                  label="System Proxy"
                  value={net?.proxyEnabled ? "On" : "Off"}
                  valueClass={
                    net?.proxyEnabled
                      ? "text-[var(--hn-ochre-text)]"
                      : "text-[var(--hn-secondary)]"
                  }
                />
                <SummaryRow
                  label="Hotspot"
                  value={net?.hotspotActive ? "Active" : "Off"}
                  valueClass={
                    net?.hotspotActive
                      ? "text-[var(--hn-sage-text)]"
                      : "text-[var(--hn-secondary)]"
                  }
                />
              </div>
            </section>

            {/* Power & GPU Summary */}
            <section className="hn-card p-5">
              <div className="mb-3 flex items-center justify-between gap-2">
                <div className="flex items-center gap-2.5">
                  <div className="flex h-8 w-8 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-ochre-text)]">
                    <BatteryCharging className="h-4 w-4" />
                  </div>
                  <div>
                    <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                      Power &amp; GPU Summary
                    </h3>
                    <p className="text-xs text-[var(--hn-walnut)]">
                      Profiles, thermals &amp; graphics
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => onNavigate?.("power")}
                  className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs font-semibold text-[var(--hn-rust)] transition-colors hover:bg-[var(--hn-inset)]"
                >
                  <span>Open Power &amp; GPU</span>
                  <ArrowRight className="h-3.5 w-3.5" />
                </button>
              </div>

              {conflictCount > 0 && (
                <div className="hn-callout-ochre mb-2 flex items-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs font-medium">
                  <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                  <span>
                    {conflictCount} competing power manager conflict
                    {conflictCount > 1 ? "s" : ""} detected
                  </span>
                </div>
              )}

              <div className="divide-y divide-[var(--hn-rule)]">
                <SummaryRow
                  label="Active profile"
                  value={formatProfileLabel(power?.activeProfile)}
                />
                <SummaryRow
                  label="Battery"
                  value={
                    power?.hasBattery && battery
                      ? `${battery.capacity != null ? `${battery.capacity}%` : "—"}${battery.status ? ` · ${battery.status}` : ""}${battery.powerDrawWatts != null ? ` (${battery.powerDrawWatts.toFixed(2)} W)` : ""}`
                      : "No battery"
                  }
                />
                <SummaryRow
                  label="Peak temperature"
                  value={
                    typeof power?.peakTempC === "number" ? (
                      <span className="inline-flex items-center gap-1">
                        <Thermometer className="h-3 w-3 text-[var(--hn-walnut)]" />
                        {power.peakTempC.toFixed(1)} °C
                      </span>
                    ) : (
                      "—"
                    )
                  }
                  valueClass={
                    typeof power?.peakTempC === "number" && power.peakTempC >= 85
                      ? "text-[var(--hn-crimson-text)]"
                      : typeof power?.peakTempC === "number" &&
                          power.peakTempC >= 70
                        ? "text-[var(--hn-ochre-text)]"
                        : "text-[var(--hn-ink)]"
                  }
                />
                <SummaryRow
                  label="CPU boost"
                  value={
                    power?.turboEnabled === true
                      ? "Enabled"
                      : power?.turboEnabled === false
                        ? "Disabled"
                        : "Unavailable"
                  }
                />
                {power?.primeMode && (
                  <SummaryRow label="PRIME mode" value={power.primeMode} />
                )}
              </div>

              {gpus.length > 0 && (
                <div className="mt-3 space-y-1.5 border-t border-[var(--hn-rule)] pt-3">
                  <div className="flex items-center gap-1.5 font-ledger text-xs font-semibold uppercase tracking-wider text-[var(--hn-walnut)]">
                    <Monitor className="h-3 w-3" />
                    <span>Graphics</span>
                  </div>
                  {gpus.map((gpu) => {
                    const pill = formatRuntimePill(gpu.runtimeStatus);
                    return (
                      <div
                        key={gpu.card}
                        className="flex items-center justify-between gap-2 text-xs"
                      >
                        <span className="min-w-0 truncate text-[var(--hn-ink)]">
                          {gpu.vendor}
                          {gpu.driver ? ` · ${gpu.driver}` : ""}
                        </span>
                        <span
                          className={`shrink-0 rounded-sm px-2 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide ${pill.className}`}
                        >
                          {pill.label}
                        </span>
                      </div>
                    );
                  })}
                </div>
              )}
            </section>
          </div>
        </>
      )}
    </div>
  );
}
