import { useCallback, useEffect, useRef, useState } from "react";
import {
  Activity,
  AlertTriangle,
  BatteryCharging,
  ChevronDown,
  ChevronUp,
  Cpu,
  Loader2,
  Monitor,
  RefreshCw,
  Thermometer,
} from "lucide-react";
import {
  getPowerCapabilities,
  getPowerTelemetry,
  setBatteryChargeLimit,
  setConservationMode,
  setCpuBoost,
  setGpuMode,
  setPowerProfile,
} from "../services/tauriApi";

const formatProfileLabel = (slug) =>
  slug
    ? slug
        .split("-")
        .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
        .join(" ")
    : "Unavailable";

const formatDaemonSummary = (services) => {
  if (!services) return "Unknown";
  const active = [];
  if (services.powerProfilesDaemon === "active")
    active.push("power-profiles-daemon");
  if (services.tuned === "active") active.push("tuned");
  if (services.tunedPpd === "active") active.push("tuned-ppd");
  if (services.tlp === "active") active.push("TLP");
  if (services.autoCpufreq === "active") active.push("auto-cpufreq");
  return active.length > 0 ? active.join(", ") : "None active";
};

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

const GPU_MODE_OPTIONS = [
  { id: "intel", label: "Intel" },
  { id: "on-demand", label: "On-Demand" },
  { id: "nvidia", label: "NVIDIA" },
];

export default function Power({ onLog, isActive = true }) {
  const [caps, setCaps] = useState(null);
  const [loading, setLoading] = useState(false);
  const [busyAction, setBusyAction] = useState(null);
  const [error, setError] = useState(null);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [gpuRestartPending, setGpuRestartPending] = useState(false);
  const [limitDrafts, setLimitDrafts] = useState({});
  const [liveEnabled, setLiveEnabled] = useState(true);
  const [liveGpuEnabled, setLiveGpuEnabled] = useState(false);
  const inFlightRef = useRef(false);
  const tickCountRef = useRef(0);
  const liveGpuRef = useRef(false);

  useEffect(() => {
    liveGpuRef.current = liveGpuEnabled;
  }, [liveGpuEnabled]);

  const syncLimitDrafts = (result) => {
    const next = {};
    for (const bat of result?.powerSupply?.batteries ?? []) {
      if (bat.chargeLimit?.supported) {
        next[bat.name] = {
          start:
            bat.chargeLimit.startThreshold != null
              ? String(bat.chargeLimit.startThreshold)
              : "",
          end:
            bat.chargeLimit.endThreshold != null
              ? String(bat.chargeLimit.endThreshold)
              : "",
        };
      }
    }
    setLimitDrafts(next);
  };

  const loadCapabilities = useCallback(
    async ({ notify = false } = {}) => {
      setLoading(true);
      setError(null);
      const command = "power & GPU capability probe (read-only)";
      try {
        const result = await getPowerCapabilities();
        setCaps(result);
        syncLimitDrafts(result);
        const batteryCount = result?.powerSupply?.batteries?.length ?? 0;
        const gpuCount = result?.gpus?.length ?? 0;
        const profile = result?.daemons?.activeProfile ?? "none";
        const conflicts = result?.daemons?.conflicts?.length ?? 0;
        onLog?.({
          command,
          status: "success",
          output: `profile: ${profile} · batteries: ${batteryCount} · gpus: ${gpuCount}${
            conflicts > 0 ? ` · conflicts: ${conflicts}` : ""
          }`,
          feedbackMessage: notify ? "Power & GPU status refreshed" : undefined,
        });
      } catch (err) {
        const message = typeof err === "string" ? err : String(err);
        setError(message);
        onLog?.({
          command,
          status: "error",
          output: message,
          feedbackMessage: notify
            ? "Couldn't refresh Power & GPU status"
            : undefined,
        });
      } finally {
        setLoading(false);
      }
    },
    [onLog]
  );

  useEffect(() => {
    loadCapabilities({ notify: false });
  }, [loadCapabilities]);

  useEffect(() => {
    if (!liveEnabled || !isActive) return undefined;

    let cancelled = false;
    let timerId = null;

    const scheduleNext = () => {
      if (cancelled || document.hidden) return;
      timerId = setTimeout(runTick, 3000);
    };

    const runTick = async () => {
      if (cancelled || document.hidden) return;
      if (inFlightRef.current) {
        scheduleNext();
        return;
      }

      const tick = tickCountRef.current++;
      const includeNvidia = liveGpuRef.current && tick % 2 === 0;
      inFlightRef.current = true;
      try {
        const telemetry = await getPowerTelemetry(includeNvidia);
        if (cancelled) return;
        setCaps((prev) => {
          if (!prev) return prev;

          const batMap = new Map(
            (telemetry.powerSupply?.batteries ?? []).map((b) => [b.name, b])
          );
          const mergedBatteries = (prev.powerSupply?.batteries ?? []).map(
            (bat) => {
              const tBat = batMap.get(bat.name);
              return tBat
                ? {
                    ...bat,
                    status: tBat.status ?? bat.status,
                    capacity: tBat.capacity ?? bat.capacity,
                    cycleCount: tBat.cycleCount ?? bat.cycleCount,
                    powerDrawWatts: tBat.powerDrawWatts,
                  }
                : bat;
            }
          );

          const gpuMap = new Map(
            (telemetry.gpus ?? []).map((g) => [g.card, g])
          );
          const mergedGpus = (prev.gpus ?? []).map((gpu) => {
            const tGpu = gpuMap.get(gpu.card);
            return tGpu
              ? {
                  ...gpu,
                  runtimeStatus: tGpu.runtimeStatus ?? gpu.runtimeStatus,
                  amdDpmLevel: tGpu.amdDpmLevel ?? gpu.amdDpmLevel,
                }
              : gpu;
          });

          const nextGpuTools = telemetry.nvidiaQueried
            ? {
                ...prev.gpuTools,
                nvidiaStats: telemetry.nvidiaStats ?? [],
                nvidiaQuerySkippedReason:
                  telemetry.nvidiaQuerySkippedReason ?? null,
              }
            : includeNvidia && telemetry.nvidiaQuerySkippedReason
            ? {
                ...prev.gpuTools,
                nvidiaQuerySkippedReason: telemetry.nvidiaQuerySkippedReason,
              }
            : prev.gpuTools;

          return {
            ...prev,
            daemons: {
              ...prev.daemons,
              platformProfile:
                telemetry.platformProfile ?? prev.daemons?.platformProfile,
            },
            cpu: {
              ...prev.cpu,
              scalingGovernor:
                telemetry.cpu?.scalingGovernor ?? prev.cpu?.scalingGovernor,
              governorsInUse:
                telemetry.cpu?.governorsInUse ?? prev.cpu?.governorsInUse,
              epp: telemetry.cpu?.epp ?? prev.cpu?.epp,
              turboEnabled:
                telemetry.cpu?.turboEnabled ?? prev.cpu?.turboEnabled,
            },
            powerSupply: {
              ...prev.powerSupply,
              acOnline:
                telemetry.powerSupply?.acOnline ?? prev.powerSupply?.acOnline,
              batteries: mergedBatteries,
            },
            gpus: mergedGpus,
            gpuTools: nextGpuTools,
            thermals: telemetry.thermals ?? prev.thermals,
          };
        });
      } catch {
        // Keep last good snapshot silently without spamming ActivityLog.
      } finally {
        inFlightRef.current = false;
        scheduleNext();
      }
    };

    const handleVisibilityChange = () => {
      if (timerId) {
        clearTimeout(timerId);
        timerId = null;
      }
      if (!document.hidden && !cancelled) {
        scheduleNext();
      }
    };

    document.addEventListener("visibilitychange", handleVisibilityChange);
    scheduleNext();

    return () => {
      cancelled = true;
      if (timerId) clearTimeout(timerId);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [liveEnabled, isActive]);

  const formatError = (err) => (typeof err === "string" ? err : String(err));

  const runAction = async (actionKey, command, fn, successMessage) => {
    setBusyAction(actionKey);
    try {
      const output = await fn();
      onLog?.({
        command,
        status: "success",
        output,
        feedbackMessage: successMessage,
      });
      await loadCapabilities({ notify: false });
      return true;
    } catch (err) {
      const message = formatError(err);
      onLog?.({
        command,
        status: "error",
        output: message,
        feedbackMessage: message,
      });
      return false;
    } finally {
      setBusyAction(null);
    }
  };

  const handleSetProfile = (profile) => {
    runAction(
      `profile:${profile}`,
      `powerprofilesctl set ${profile}`,
      () => setPowerProfile(profile),
      `Power profile set to ${formatProfileLabel(profile)}`
    );
  };

  const handleToggleBoost = (enabled) => {
    runAction(
      "boost",
      "pkexec (set CPU boost)",
      () => setCpuBoost(enabled),
      enabled ? "CPU boost enabled" : "CPU boost disabled"
    );
  };

  const handleToggleConservation = (enabled) => {
    runAction(
      "conservation",
      "pkexec (set battery conservation mode)",
      () => setConservationMode(enabled),
      enabled ? "Conservation mode turned on" : "Conservation mode turned off"
    );
  };

  const handleApplyChargeLimit = (bat, event) => {
    event.preventDefault();
    const draft = limitDrafts[bat.name];
    if (!draft) return;

    const hasStartNode = Boolean(bat.chargeLimit?.startControlNode);
    const parsedEnd = /^\d+$/.test(draft.end)
      ? Number.parseInt(draft.end, 10)
      : NaN;
    const parsedStart =
      hasStartNode && /^\d+$/.test(draft.start)
        ? Number.parseInt(draft.start, 10)
        : hasStartNode
        ? NaN
        : null;

    if (!Number.isInteger(parsedEnd) || parsedEnd < 40 || parsedEnd > 100) {
      onLog?.({
        status: "error",
        feedbackMessage: "Stop threshold must be between 40% and 100%",
      });
      return;
    }
    if (
      hasStartNode &&
      (!Number.isInteger(parsedStart) ||
        parsedStart < 0 ||
        parsedStart > 99 ||
        parsedStart >= parsedEnd)
    ) {
      onLog?.({
        status: "error",
        feedbackMessage: "Start threshold must be lower than Stop threshold",
      });
      return;
    }

    runAction(
      `limit:${bat.name}`,
      "pkexec (set battery charge limit)",
      () => setBatteryChargeLimit(bat.name, parsedStart, parsedEnd),
      hasStartNode
        ? `Charge limit set to ${parsedStart}%–${parsedEnd}%`
        : `Charge stop limit set to ${parsedEnd}%`
    );
  };

  const handleSetGpuMode = async (mode) => {
    const ok = await runAction(
      `gpu:${mode}`,
      `pkexec (switch GPU mode: ${mode})`,
      () => setGpuMode(mode),
      `GPU mode set to ${mode}. Restart to apply.`
    );
    if (ok) {
      setGpuRestartPending(true);
    }
  };

  const daemons = caps?.daemons;
  const cpu = caps?.cpu;
  const powerSupply = caps?.powerSupply;
  const batteries = powerSupply?.batteries ?? [];
  const conservation = powerSupply?.platformConservationMode;
  const gpus = caps?.gpus ?? [];
  const gpuTools = caps?.gpuTools;
  const thermals = caps?.thermals;
  const conflicts = daemons?.conflicts ?? [];
  const warnings = caps?.readiness?.warnings ?? [];

  const canSwitchProfile = Boolean(caps?.readiness?.canSwitchPowerProfile);
  const ppdServiceActive =
    daemons?.services?.powerProfilesDaemon === "active" ||
    daemons?.services?.tunedPpd === "active";
  const isBusy = loading || busyAction !== null;

  const nonConflictWarnings = warnings.filter((w) => !conflicts.includes(w));
  const combinedTemps = [
    ...(thermals?.hwmonTemps ?? []).map((t) => ({
      key: `${t.hwmon}-${t.sensor}`,
      label: t.label || t.chip || t.sensor,
      tempC: t.tempC,
    })),
    ...(thermals?.thermalZones ?? []).map((z) => ({
      key: z.zone,
      label: z.type || z.zone,
      tempC: z.tempC,
    })),
  ].slice(0, 12);
  const fans = thermals?.fans ?? [];

  const nvidiaStats = gpuTools?.nvidiaStats ?? [];
  const matchedBusIds = new Set();
  const findNvidiaStatForGpu = (gpu) => {
    if (!gpu.pciSlotNormalized) return null;
    const match = nvidiaStats.find(
      (s) => s.pciBusId === gpu.pciSlotNormalized
    );
    if (match) matchedBusIds.add(match.pciBusId);
    return match ?? null;
  };

  const hasNvidiaWithSmi =
    Boolean(gpuTools?.nvidiaSmi) &&
    gpus.some((g) => g.vendor === "NVIDIA" && g.driver === "nvidia");

  const detectedGpuTools = gpuTools
    ? [
        gpuTools.nvidiaSmi && "nvidia-smi",
        gpuTools.primeSelect && "prime-select",
        gpuTools.switcherooctl && "switcherooctl",
        gpuTools.supergfxctl && "supergfxctl",
        gpuTools.envycontrol && "envycontrol",
      ].filter(Boolean)
    : [];

  return (
    <div className="space-y-6">
      <div className="hn-double-rule flex flex-wrap items-end justify-between gap-4 pb-4">
        <div>
          <p className="hn-eyebrow">Rig &amp; Thermals · No. 03</p>
          <h2 className="font-display mt-0.5 text-2xl font-bold tracking-tight text-[var(--hn-ink)]">
            Power &amp; GPU
          </h2>
          <p className="mt-1 text-sm text-[var(--hn-secondary)]">
            {caps?.readiness?.summary ??
              "Inspect power profiles, battery health, GPU state, and thermals."}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            aria-pressed={liveEnabled}
            onClick={() => setLiveEnabled((prev) => !prev)}
            title="Live /sys telemetry every 3s (pauses when window is hidden)"
            className={`hn-btn-press inline-flex items-center gap-1.5 rounded-md px-3 py-2 font-ledger text-xs font-semibold uppercase tracking-wide ${
              liveEnabled ? "hn-btn-sage" : "hn-btn-secondary"
            }`}
          >
            <Activity className="h-3.5 w-3.5" />
            <span>Live</span>
          </button>

          {hasNvidiaWithSmi && (
            <button
              type="button"
              aria-pressed={liveGpuEnabled}
              onClick={() => setLiveGpuEnabled((prev) => !prev)}
              title="Polls nvidia-smi every 6s while Active; may keep an idle dGPU awake on some laptops"
              className={`hn-btn-press inline-flex items-center gap-1.5 rounded-md px-3 py-2 font-ledger text-xs font-semibold uppercase tracking-wide ${
                liveGpuEnabled
                  ? "border border-[var(--hn-border-hard)] bg-[var(--hn-denim-bg)] text-[var(--hn-denim-fg)] shadow-[var(--hn-btn-shadow)]"
                  : "hn-btn-secondary"
              }`}
            >
              <Monitor className="h-3.5 w-3.5" />
              <span>Live GPU</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => loadCapabilities({ notify: true })}
            disabled={isBusy}
            className="hn-btn-press hn-btn-secondary inline-flex items-center gap-2 rounded-md px-3.5 py-2 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-60"
          >
            <RefreshCw
              className={`h-3.5 w-3.5 text-[var(--hn-rust)] ${loading ? "animate-spin" : ""}`}
            />
            <span>Refresh</span>
          </button>
        </div>
      </div>

      {error && (
        <div className="hn-callout-crimson rounded-md px-4 py-3 text-xs">
          {error}
        </div>
      )}

      {conflicts.length > 0 && (
        <div className="hn-callout-ochre flex items-start gap-3 rounded-md px-4 py-3 text-xs">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <div className="space-y-1">
            <p className="font-semibold">Competing power managers detected</p>
            <ul className="space-y-0.5">
              {conflicts.map((conflict) => (
                <li key={conflict}>• {conflict}</li>
              ))}
            </ul>
          </div>
        </div>
      )}

      <div className="grid grid-cols-1 items-start gap-4 md:grid-cols-2">
        {/* 1. Power Profile & CPU */}
        <div className="hn-card p-5 transition-colors hover:border-[var(--hn-border-hard)]">
          <div className="flex items-start justify-between gap-3">
            <div className="flex min-w-0 items-start gap-3">
              <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-rust)]">
                <Cpu className="h-4 w-4" />
              </div>
              <div className="min-w-0">
                <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                  Power Profile &amp; CPU
                </h3>
                <p className="font-ledger mt-0.5 truncate text-xs text-[var(--hn-walnut)]">
                  {formatDaemonSummary(daemons?.services)}
                </p>
              </div>
            </div>
            <span className="hn-pill-rust inline-flex shrink-0 items-center rounded-sm px-2 py-0.5 font-ledger text-xs font-semibold uppercase tracking-wide">
              {daemons
                ? daemons.activeProfile
                  ? formatProfileLabel(daemons.activeProfile)
                  : "None"
                : "Checking..."}
            </span>
          </div>

          {daemons?.availableProfiles?.length > 0 && (
            <div className="mt-4 space-y-2 border-t border-[var(--hn-rule)] pt-3">
              <div className="grid grid-cols-3 gap-2">
                {daemons.availableProfiles.map((profile) => {
                  const isActive = daemons.activeProfile === profile;
                  const isSwitching = busyAction === `profile:${profile}`;
                  return (
                    <button
                      key={profile}
                      type="button"
                      disabled={!canSwitchProfile || isBusy}
                      onClick={() => handleSetProfile(profile)}
                      className={`hn-btn-press inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-2 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50 ${
                        isActive
                          ? "hn-btn-primary"
                          : "border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-ink)] hover:border-[var(--hn-border-hard)] hover:bg-[var(--hn-card)]"
                      }`}
                    >
                      {isSwitching && (
                        <Loader2 className="h-3 w-3 animate-spin" />
                      )}
                      <span className="truncate">
                        {formatProfileLabel(profile)}
                      </span>
                    </button>
                  );
                })}
              </div>
              {!canSwitchProfile && (
                <p className="text-xs text-[var(--hn-ochre-text)]">
                  {conflicts.length > 0
                    ? "Resolve competing power managers before switching profiles."
                    : !ppdServiceActive
                    ? "power-profiles-daemon or tuned-ppd is not active."
                    : "Profile switching is currently unavailable."}
                </p>
              )}
            </div>
          )}

          <div className="mt-4 space-y-2 border-t border-[var(--hn-rule)] pt-3 text-xs text-[var(--hn-ink)]">
            {daemons?.platformProfile && (
              <div className="flex flex-wrap justify-between gap-2">
                <span className="text-[var(--hn-secondary)]">
                  Platform profile
                </span>
                <span className="font-ledger font-medium">
                  {formatProfileLabel(daemons.platformProfile)}
                </span>
              </div>
            )}

            <div className="flex flex-wrap justify-between gap-2">
              <span className="text-[var(--hn-secondary)]">Logical CPUs</span>
              <span className="font-ledger font-medium">
                {cpu?.logicalCpuCount ?? "—"}
              </span>
            </div>

            <div className="flex flex-wrap justify-between gap-2">
              <span className="text-[var(--hn-secondary)]">Scaling driver</span>
              <span className="font-ledger font-medium">
                {cpu?.scalingDriver ?? "Not exposed"}
              </span>
            </div>

            <div className="flex flex-wrap justify-between gap-2">
              <span className="text-[var(--hn-secondary)]">Governor</span>
              <span className="font-ledger font-medium">
                {cpu?.governorsInUse?.length
                  ? cpu.governorsInUse.join(", ")
                  : cpu?.scalingGovernor ?? "Not exposed"}
              </span>
            </div>

            {cpu?.epp && (
              <div className="flex flex-wrap justify-between gap-2">
                <span className="text-[var(--hn-secondary)]">
                  Energy preference
                </span>
                <span className="font-ledger font-medium">{cpu.epp}</span>
              </div>
            )}

            {cpu?.turboSupported ? (
              <div className="flex items-start justify-between gap-3 border-t border-[var(--hn-rule)] pt-2.5">
                <div className="space-y-0.5">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-semibold text-[var(--hn-ink)]">
                      CPU Boost / Turbo
                    </span>
                    <span
                      title="Your Ubuntu password will be requested to apply this change"
                      className="inline-flex items-center gap-1 text-xs text-[var(--hn-walnut)]"
                    >
                      <span
                        className="h-1.5 w-1.5 rounded-full bg-[var(--hn-ochre-fill)]"
                        aria-hidden="true"
                      />
                      Asks for password
                    </span>
                  </div>
                  <p className="text-xs text-[var(--hn-secondary)]">
                    Resets on reboot and may be adjusted by power profiles.
                  </p>
                </div>

                <button
                  type="button"
                  role="switch"
                  aria-checked={Boolean(cpu.turboEnabled)}
                  aria-label="CPU Boost / Turbo"
                  disabled={isBusy || cpu.turboEnabled == null}
                  onClick={() => handleToggleBoost(!cpu.turboEnabled)}
                  className={`relative mt-0.5 inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors focus:outline-none focus:ring-2 focus:ring-[var(--hn-rust)]/50 focus:ring-offset-2 focus:ring-offset-[var(--hn-card)] ${
                    cpu.turboEnabled
                      ? "border-[var(--hn-border-hard)] bg-[var(--hn-sage)]"
                      : "border-[var(--hn-border-hard)] bg-[var(--hn-switch-off)]"
                  } ${
                    isBusy ? "cursor-not-allowed opacity-60" : "cursor-pointer"
                  }`}
                >
                  <span
                    className={`inline-flex h-3.5 w-3.5 transform items-center justify-center rounded-full bg-[var(--hn-switch-knob)] shadow-sm ring-1 ring-[var(--hn-border-hard)] transition-transform ${
                      cpu.turboEnabled ? "translate-x-4.5" : "translate-x-0.5"
                    }`}
                  >
                    {busyAction === "boost" && (
                      <Loader2 className="h-2.5 w-2.5 animate-spin text-[var(--hn-walnut)]" />
                    )}
                  </span>
                </button>
              </div>
            ) : (
              <div className="flex flex-wrap justify-between gap-2">
                <span className="text-[var(--hn-secondary)]">
                  CPU boost / turbo
                </span>
                <span className="font-ledger">Not exposed</span>
              </div>
            )}
          </div>
        </div>

        {/* 2. Battery & Charge Limits */}
        <div className="hn-card p-5 transition-colors hover:border-[var(--hn-border-hard)]">
          <div className="flex items-start justify-between gap-3">
            <div className="flex items-start gap-3">
              <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-sage-text)]">
                <BatteryCharging className="h-4 w-4" />
              </div>
              <div>
                <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                  Battery &amp; Charge Limits
                </h3>
                <p className="mt-0.5 text-xs text-[var(--hn-secondary)]">
                  {powerSupply?.acOnline === true
                    ? "Plugged in (AC online)"
                    : powerSupply?.acOnline === false
                    ? "Running on battery"
                    : "Power source status unavailable"}
                </p>
              </div>
            </div>
            {powerSupply?.hasBattery && batteries[0]?.capacity != null && (
              <span className="hn-pill-sage inline-flex shrink-0 items-center rounded-sm px-2 py-0.5 font-ledger text-xs font-semibold">
                {batteries[0].capacity}%
              </span>
            )}
          </div>

          <div className="mt-4 space-y-3 border-t border-[var(--hn-rule)] pt-3 text-xs text-[var(--hn-ink)]">
            {!caps ? (
              <p className="text-[var(--hn-walnut)]">
                Checking power supplies...
              </p>
            ) : !powerSupply?.hasBattery ? (
              <p className="text-[var(--hn-walnut)]">
                No system battery detected.
              </p>
            ) : (
              batteries.map((bat) => {
                const draft = limitDrafts[bat.name] ?? { start: "", end: "" };
                const hasStartNode = Boolean(bat.chargeLimit?.startControlNode);
                const parsedEnd = /^\d+$/.test(draft.end)
                  ? Number.parseInt(draft.end, 10)
                  : NaN;
                const parsedStart =
                  hasStartNode && /^\d+$/.test(draft.start)
                    ? Number.parseInt(draft.start, 10)
                    : null;
                const isValid =
                  Number.isInteger(parsedEnd) &&
                  parsedEnd >= 40 &&
                  parsedEnd <= 100 &&
                  (!hasStartNode ||
                    (Number.isInteger(parsedStart) &&
                      parsedStart >= 0 &&
                      parsedStart <= 99 &&
                      parsedStart < parsedEnd));
                const isChanged =
                  parsedEnd !== bat.chargeLimit?.endThreshold ||
                  (hasStartNode &&
                    parsedStart !== bat.chargeLimit?.startThreshold);

                return (
                  <div key={bat.name} className="space-y-2">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-ledger font-semibold text-[var(--hn-ink)]">
                        {bat.name}
                        {bat.modelName ? ` · ${bat.modelName}` : ""}
                      </span>
                      <span className="font-ledger text-[var(--hn-secondary)]">
                        {bat.status ?? "Unknown"}
                      </span>
                    </div>

                    <div className="flex flex-wrap justify-between gap-2">
                      <span className="text-[var(--hn-secondary)]">Health</span>
                      <span
                        className={`font-ledger ${
                          bat.healthPercent != null && bat.healthPercent < 80
                            ? "font-semibold text-[var(--hn-ochre-text)]"
                            : "font-medium text-[var(--hn-ink)]"
                        }`}
                      >
                        {bat.healthPercent != null
                          ? `${bat.healthPercent.toFixed(1)}%`
                          : "Unavailable"}
                      </span>
                    </div>

                    {bat.cycleCount != null && (
                      <div className="flex flex-wrap justify-between gap-2">
                        <span className="text-[var(--hn-secondary)]">
                          Cycle count
                        </span>
                        <span className="font-ledger font-medium">
                          {bat.cycleCount}
                        </span>
                      </div>
                    )}

                    {bat.powerDrawWatts != null && (
                      <div className="flex flex-wrap justify-between gap-2">
                        <span className="text-[var(--hn-secondary)]">
                          Power draw
                        </span>
                        <span className="font-ledger font-medium">
                          {bat.powerDrawWatts.toFixed(2)} W
                        </span>
                      </div>
                    )}

                    {bat.chargeLimit?.supported ? (
                      <form
                        onSubmit={(e) => handleApplyChargeLimit(bat, e)}
                        className="space-y-2 border-t border-[var(--hn-rule)] pt-2.5"
                      >
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <span className="font-semibold text-[var(--hn-ink)]">
                            Charge limit
                          </span>
                          <span
                            title="Your Ubuntu password will be requested to apply this change"
                            className="inline-flex items-center gap-1 text-xs text-[var(--hn-walnut)]"
                          >
                            <span
                              className="h-1.5 w-1.5 rounded-full bg-[var(--hn-ochre-fill)]"
                              aria-hidden="true"
                            />
                            Asks for password
                          </span>
                        </div>
                        <div className="flex flex-wrap items-end gap-2">
                          {hasStartNode && (
                            <label className="w-24 space-y-1">
                              <span className="block text-xs text-[var(--hn-secondary)]">
                                Start %
                              </span>
                              <input
                                type="text"
                                inputMode="numeric"
                                maxLength={3}
                                autoComplete="off"
                                value={draft.start}
                                onChange={(e) => {
                                  const digits = e.target.value.replace(
                                    /\D/g,
                                    ""
                                  );
                                  setLimitDrafts((prev) => ({
                                    ...prev,
                                    [bat.name]: { ...draft, start: digits },
                                  }));
                                }}
                                disabled={isBusy}
                                className="hn-input font-ledger w-full px-2.5 py-1.5 text-xs disabled:opacity-60"
                              />
                            </label>
                          )}

                          <label className="w-24 space-y-1">
                            <span className="block text-xs text-[var(--hn-secondary)]">
                              Stop %
                            </span>
                            <input
                              type="text"
                              inputMode="numeric"
                              maxLength={3}
                              autoComplete="off"
                              value={draft.end}
                              onChange={(e) => {
                                const digits = e.target.value.replace(
                                  /\D/g,
                                  ""
                                );
                                setLimitDrafts((prev) => ({
                                  ...prev,
                                  [bat.name]: { ...draft, end: digits },
                                }));
                              }}
                              disabled={isBusy}
                              className="hn-input font-ledger w-full px-2.5 py-1.5 text-xs disabled:opacity-60"
                            />
                          </label>

                          <button
                            type="submit"
                            disabled={!isValid || !isChanged || isBusy}
                            className={`hn-btn-press inline-flex h-8 items-center justify-center gap-1.5 rounded-md px-3.5 text-xs font-semibold disabled:cursor-not-allowed ${
                              isValid && isChanged
                                ? "hn-btn-primary"
                                : "hn-btn-disabled"
                            }`}
                          >
                            {busyAction === `limit:${bat.name}` && (
                              <Loader2 className="h-3.5 w-3.5 animate-spin" />
                            )}
                            <span>Apply</span>
                          </button>
                        </div>
                        <p className="text-xs text-[var(--hn-walnut)]">
                          Persistence across reboots depends on laptop firmware.
                        </p>
                      </form>
                    ) : (
                      <div className="flex flex-wrap justify-between gap-2">
                        <span className="text-[var(--hn-secondary)]">
                          Charge limit
                        </span>
                        <span>Not supported</span>
                      </div>
                    )}
                  </div>
                );
              })
            )}

            {conservation?.supported && (
              <div className="flex items-start justify-between gap-3 border-t border-[var(--hn-rule)] pt-2.5">
                <div className="space-y-0.5">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-semibold text-[var(--hn-ink)]">
                      Conservation Mode
                    </span>
                    <span
                      title="Your Ubuntu password will be requested to apply this change"
                      className="inline-flex items-center gap-1 text-xs text-[var(--hn-walnut)]"
                    >
                      <span
                        className="h-1.5 w-1.5 rounded-full bg-[var(--hn-ochre-fill)]"
                        aria-hidden="true"
                      />
                      Asks for password
                    </span>
                  </div>
                  <p className="text-xs text-[var(--hn-secondary)]">
                    Limits battery charge via firmware to reduce wear when
                    plugged in.
                  </p>
                </div>

                <button
                  type="button"
                  role="switch"
                  aria-checked={Boolean(conservation.value)}
                  aria-label="Conservation Mode"
                  disabled={isBusy}
                  onClick={() => handleToggleConservation(!conservation.value)}
                  className={`relative mt-0.5 inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors focus:outline-none focus:ring-2 focus:ring-[var(--hn-rust)]/50 focus:ring-offset-2 focus:ring-offset-[var(--hn-card)] ${
                    conservation.value
                      ? "border-[var(--hn-border-hard)] bg-[var(--hn-sage)]"
                      : "border-[var(--hn-border-hard)] bg-[var(--hn-switch-off)]"
                  } ${
                    isBusy ? "cursor-not-allowed opacity-60" : "cursor-pointer"
                  }`}
                >
                  <span
                    className={`inline-flex h-3.5 w-3.5 transform items-center justify-center rounded-full bg-[var(--hn-switch-knob)] shadow-sm ring-1 ring-[var(--hn-border-hard)] transition-transform ${
                      conservation.value
                        ? "translate-x-4.5"
                        : "translate-x-0.5"
                    }`}
                  >
                    {busyAction === "conservation" && (
                      <Loader2 className="h-2.5 w-2.5 animate-spin text-[var(--hn-walnut)]" />
                    )}
                  </span>
                </button>
              </div>
            )}
          </div>
        </div>

        {/* 3. GPU Topology */}
        <div className="hn-card p-5 transition-colors hover:border-[var(--hn-border-hard)]">
          <div className="flex items-start justify-between gap-3">
            <div className="flex items-start gap-3">
              <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-denim)]">
                <Monitor className="h-4 w-4" />
              </div>
              <div>
                <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                  GPU Topology
                </h3>
                <p className="font-ledger mt-0.5 text-xs text-[var(--hn-walnut)]">
                  {gpuTools?.primeMode
                    ? `PRIME MODE: ${gpuTools.primeMode.toUpperCase()}`
                    : `${gpus.length} graphics device${
                        gpus.length === 1 ? "" : "s"
                      } detected`}
                </p>
              </div>
            </div>
          </div>

          <div className="mt-4 space-y-2.5 border-t border-[var(--hn-rule)] pt-3 text-xs text-[var(--hn-ink)]">
            {!caps ? (
              <p className="text-[var(--hn-walnut)]">
                Checking graphics devices...
              </p>
            ) : gpus.length === 0 ? (
              <p className="text-[var(--hn-walnut)]">
                No DRM graphics cards detected.
              </p>
            ) : (
              gpus.map((gpu) => {
                const pill = formatRuntimePill(gpu.runtimeStatus);
                const stat =
                  gpu.vendor === "NVIDIA" ? findNvidiaStatForGpu(gpu) : null;
                return (
                  <div
                    key={gpu.card}
                    className="hn-well space-y-1.5 px-3 py-2.5"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="min-w-0">
                        <div className="flex flex-wrap items-center gap-1.5 font-semibold text-[var(--hn-ink)]">
                          <span>{gpu.vendor}</span>
                          <span className="font-ledger font-normal text-[var(--hn-walnut)]">
                            ({gpu.card})
                          </span>
                          {gpu.bootVga && (
                            <span className="hn-pill-denim rounded-sm px-1.5 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide">
                              Boot VGA
                            </span>
                          )}
                        </div>
                        <p className="font-ledger mt-0.5 text-xs text-[var(--hn-secondary)]">
                          Driver: {gpu.driver ?? "none"}
                          {gpu.pciSlot ? ` · ${gpu.pciSlot}` : ""}
                        </p>
                      </div>
                      <span
                        className={`inline-flex shrink-0 items-center rounded-sm px-2 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide ${pill.className}`}
                      >
                        {pill.label}
                      </span>
                    </div>

                    {stat && (
                      <div className="font-ledger border-t border-[var(--hn-rule)] pt-1.5 text-xs text-[var(--hn-secondary)]">
                        {stat.name && (
                          <p className="font-semibold text-[var(--hn-ink)]">
                            {stat.name}
                          </p>
                        )}
                        <p className="mt-0.5">
                          Temp:{" "}
                          {stat.tempC != null ? `${stat.tempC}°C` : "N/A"} ·
                          Power:{" "}
                          {stat.powerDrawWatts != null
                            ? `${stat.powerDrawWatts} W`
                            : "N/A"}{" "}
                          · VRAM:{" "}
                          {stat.memoryUsedMib != null &&
                          stat.memoryTotalMib != null
                            ? `${Math.round(stat.memoryUsedMib)} / ${Math.round(
                                stat.memoryTotalMib
                              )} MiB`
                            : "N/A"}{" "}
                          · Util:{" "}
                          {stat.utilizationPercent != null
                            ? `${stat.utilizationPercent}%`
                            : "N/A"}
                        </p>
                      </div>
                    )}
                  </div>
                );
              })
            )}

            {nvidiaStats
              .filter((stat) => !matchedBusIds.has(stat.pciBusId))
              .map((stat) => (
                <div
                  key={stat.pciBusId}
                  className="hn-well font-ledger px-3 py-2 text-xs text-[var(--hn-secondary)]"
                >
                  <p className="font-semibold text-[var(--hn-ink)]">
                    {stat.name ?? stat.pciBusId}
                  </p>
                  <p className="mt-0.5">
                    Temp: {stat.tempC != null ? `${stat.tempC}°C` : "N/A"} ·
                    Power:{" "}
                    {stat.powerDrawWatts != null
                      ? `${stat.powerDrawWatts} W`
                      : "N/A"}{" "}
                    · VRAM:{" "}
                    {stat.memoryUsedMib != null && stat.memoryTotalMib != null
                      ? `${Math.round(stat.memoryUsedMib)} / ${Math.round(
                          stat.memoryTotalMib
                        )} MiB`
                      : "N/A"}{" "}
                    · Util:{" "}
                    {stat.utilizationPercent != null
                      ? `${stat.utilizationPercent}%`
                      : "N/A"}
                  </p>
                </div>
              ))}

            {gpuTools?.nvidiaQuerySkippedReason && (
              <p className="text-xs text-[var(--hn-walnut)]">
                NVIDIA telemetry unavailable: {gpuTools.nvidiaQuerySkippedReason}
                .
              </p>
            )}

            {gpuTools?.primeSelect ? (
              <div className="space-y-2 border-t border-[var(--hn-rule)] pt-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-semibold text-[var(--hn-ink)]">
                    GPU mode (PRIME)
                  </span>
                  <span
                    title="Your Ubuntu password will be requested to apply this change"
                    className="inline-flex items-center gap-1 text-xs text-[var(--hn-walnut)]"
                  >
                    <span
                      className="h-1.5 w-1.5 rounded-full bg-[var(--hn-ochre-fill)]"
                      aria-hidden="true"
                    />
                    Asks for password
                  </span>
                </div>
                <div className="grid grid-cols-3 gap-2">
                  {GPU_MODE_OPTIONS.map(({ id, label }) => {
                    const isActive = gpuTools.primeMode === id;
                    return (
                      <button
                        key={id}
                        type="button"
                        disabled={isBusy}
                        onClick={() => handleSetGpuMode(id)}
                        className={`hn-btn-press inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-2 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50 ${
                          isActive
                            ? "hn-btn-primary"
                            : "border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-ink)] hover:border-[var(--hn-border-hard)] hover:bg-[var(--hn-card)]"
                        }`}
                      >
                        {busyAction === `gpu:${id}` && (
                          <Loader2 className="h-3 w-3 animate-spin" />
                        )}
                        <span>{label}</span>
                      </button>
                    );
                  })}
                </div>
                {gpuRestartPending && (
                  <p className="hn-callout-ochre rounded-md px-2.5 py-1.5 text-xs font-medium">
                    Restart your computer to apply the new GPU mode.
                  </p>
                )}
              </div>
            ) : (
              (gpuTools?.supergfxctl || gpuTools?.envycontrol) && (
                <p className="border-t border-[var(--hn-rule)] pt-2 text-xs text-[var(--hn-walnut)]">
                  Detected{" "}
                  {[
                    gpuTools.supergfxctl && "supergfxctl",
                    gpuTools.envycontrol && "envycontrol",
                  ]
                    .filter(Boolean)
                    .join(" / ")}{" "}
                  (read-only; only prime-select switching is enabled here).
                </p>
              )
            )}
          </div>
        </div>

        {/* 4. Thermals & Fans */}
        <div className="hn-card p-5 transition-colors hover:border-[var(--hn-border-hard)]">
          <div className="flex items-start gap-3">
            <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-ochre-text)]">
              <Thermometer className="h-4 w-4" />
            </div>
            <div>
              <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                Thermals &amp; Fans
              </h3>
              <p className="mt-0.5 text-xs text-[var(--hn-secondary)]">
                {liveEnabled
                  ? "Live readings every 3s (sleeping GPUs skipped)."
                  : "Paused (sleeping GPUs skipped to save battery)."}
              </p>
            </div>
          </div>

          <div className="mt-4 space-y-3 border-t border-[var(--hn-rule)] pt-3 text-xs text-[var(--hn-ink)]">
            {!caps ? (
              <p className="text-[var(--hn-walnut)]">Reading sensors...</p>
            ) : combinedTemps.length === 0 && fans.length === 0 ? (
              <p className="text-[var(--hn-walnut)]">
                No thermal or fan sensors exposed on this system.
              </p>
            ) : (
              <>
                {fans.length > 0 && (
                  <div className="space-y-1.5">
                    <p className="font-ledger text-xs font-semibold uppercase tracking-wider text-[var(--hn-walnut)]">
                      Fans
                    </p>
                    <div className="flex flex-wrap items-center gap-2">
                      {fans.map((fan) => {
                        const fanLabel = fan.label || fan.chip || fan.sensor;
                        return (
                          <div
                            key={`${fan.hwmon}-${fan.sensor}`}
                            title={fanLabel}
                            className="hn-well inline-flex items-center gap-2 px-2.5 py-1 text-xs"
                          >
                            <span className="text-[var(--hn-secondary)]">
                              {fanLabel}
                            </span>
                            <span className="font-ledger shrink-0 font-semibold text-[var(--hn-ink)]">
                              {fan.rpm} RPM
                            </span>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}

                {combinedTemps.length > 0 && (
                  <div
                    className={`space-y-1.5 ${
                      fans.length > 0
                        ? "border-t border-[var(--hn-rule)] pt-2.5"
                        : ""
                    }`}
                  >
                    <p className="font-ledger text-xs font-semibold uppercase tracking-wider text-[var(--hn-walnut)]">
                      Temperatures
                    </p>
                    <div className="divide-y divide-dotted divide-[var(--hn-rule)]">
                      {combinedTemps.map((item) => (
                        <div
                          key={item.key}
                          className="flex min-w-0 items-center justify-between gap-3 py-1"
                        >
                          <span
                            title={item.label}
                            className="min-w-0 flex-1 break-words text-[var(--hn-secondary)]"
                          >
                            {item.label}
                          </span>
                          <span className="font-ledger shrink-0 font-semibold text-[var(--hn-ink)]">
                            {item.tempC.toFixed(1)}°C
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      </div>

      {nonConflictWarnings.length > 0 && (
        <ul className="hn-callout-ochre space-y-1 rounded-md px-4 py-3 text-xs">
          {nonConflictWarnings.map((warning) => (
            <li key={warning}>• {warning}</li>
          ))}
        </ul>
      )}

      {/* Collapsible details */}
      <div className="hn-card overflow-hidden">
        <button
          type="button"
          onClick={() => setDetailsOpen((prev) => !prev)}
          className="flex w-full items-center justify-between px-5 py-3 text-xs font-semibold text-[var(--hn-secondary)] transition-colors hover:bg-[var(--hn-inset)] hover:text-[var(--hn-ink)]"
        >
          <span>{detailsOpen ? "Hide details" : "Show details"}</span>
          {detailsOpen ? (
            <ChevronUp className="h-4 w-4 text-[var(--hn-rust)]" />
          ) : (
            <ChevronDown className="h-4 w-4 text-[var(--hn-rust)]" />
          )}
        </button>

        {detailsOpen && caps && (
          <div className="space-y-4 border-t border-[var(--hn-rule)] bg-[var(--hn-drawer)] px-5 py-4 text-xs text-[var(--hn-secondary)]">
            <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
              <div className="space-y-1">
                <p className="font-ledger text-xs font-semibold uppercase tracking-wider text-[var(--hn-walnut)]">
                  Daemon Services
                </p>
                {Object.entries(daemons?.services ?? {}).map(([key, state]) => (
                  <p key={key} className="flex justify-between gap-2">
                    <span className="text-[var(--hn-secondary)]">{key}</span>
                    <span className="font-ledger font-medium text-[var(--hn-ink)]">
                      {state}
                    </span>
                  </p>
                ))}
                {daemons?.tlpNote && (
                  <p className="pt-1 text-xs text-[var(--hn-walnut)]">
                    {daemons.tlpNote}
                  </p>
                )}
              </div>

              <div className="space-y-1">
                <p className="font-ledger text-xs font-semibold uppercase tracking-wider text-[var(--hn-walnut)]">
                  GPU Switching Tools
                </p>
                <p className="font-ledger text-[var(--hn-ink)]">
                  {detectedGpuTools.length > 0
                    ? detectedGpuTools.join(", ")
                    : "None detected"}
                </p>
                {cpu?.turboSource && (
                  <p className="pt-2 text-xs text-[var(--hn-secondary)]">
                    Boost node:{" "}
                    <span className="font-ledger text-[var(--hn-ink)]">
                      {cpu.turboSource}
                    </span>
                  </p>
                )}
              </div>
            </div>

            <div className="min-w-0 space-y-1.5 border-t border-[var(--hn-rule)] pt-3">
              <p className="font-ledger text-xs font-semibold uppercase tracking-wider text-[var(--hn-walnut)]">
                Charge-Limit Nodes
              </p>
              {batteries.some((b) => b.chargeLimit?.supported) ||
              conservation?.supported ? (
                <div className="hn-well font-ledger space-y-1 break-all px-3 py-2 text-xs text-[var(--hn-ink)]">
                  {batteries.map((bat) => (
                    <div key={bat.name}>
                      {bat.chargeLimit?.startControlNode && (
                        <p>{bat.chargeLimit.startControlNode}</p>
                      )}
                      {bat.chargeLimit?.endControlNode && (
                        <p>{bat.chargeLimit.endControlNode}</p>
                      )}
                    </div>
                  ))}
                  {conservation?.controlNode && (
                    <p>{conservation.controlNode}</p>
                  )}
                </div>
              ) : (
                <p className="text-[var(--hn-walnut)]">
                  No writable thresholds found.
                </p>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
