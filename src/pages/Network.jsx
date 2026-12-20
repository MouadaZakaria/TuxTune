import { useCallback, useEffect, useState } from "react";
import {
  Activity,
  ChevronDown,
  ChevronUp,
  Eraser,
  Eye,
  EyeOff,
  Globe,
  Loader2,
  Lock,
  Plus,
  QrCode,
  Radio,
  RefreshCw,
  Search,
  ShieldCheck,
  SlidersHorizontal,
  Trash2,
  Unlock,
  Wifi,
  WifiOff,
} from "lucide-react";
import { QRCodeSVG } from "qrcode.react";
import ToggleCard from "../components/ToggleCard";
import {
  connectWifiNetwork,
  disconnectWifiNetwork,
  flushDnsCache,
  forgetWifiNetwork,
  getActiveNetworkDetails,
  getCliProxyStatus,
  getDnsProfile,
  getHotspotCapabilities,
  getHotspotStatus,
  getProxyConfig,
  getProxyMode,
  getTcpBbrStatus,
  getWifiPowersave,
  listWifiNetworks,
  setCliProxy,
  setCustomDns,
  setDnsProfile,
  setProxyConfig,
  setProxyMode,
  setTcpBbr,
  setWifiAutoconnect,
  setWifiPowersave,
  setWifiRadio,
  startHotspot,
  stopHotspot,
  testProxyConnection,
} from "../services/tauriApi";

const isValidIpv4 = (value) => {
  const parts = value.split(".");
  if (parts.length !== 4) return false;
  return parts.every((part) => {
    if (!/^\d{1,3}$/.test(part)) return false;
    if (part.length > 1 && part.startsWith("0")) return false;
    const num = Number.parseInt(part, 10);
    return num >= 0 && num <= 255;
  });
};

const parseDnsList = (dnsString) => {
  if (!dnsString) return [];
  return dnsString
    .split(/[,\s]+/)
    .map((item) => item.trim())
    .filter(Boolean);
};

const parseBypassList = (text) =>
  text
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);

const formatBypassList = (list) =>
  Array.isArray(list) ? list.join(", ") : "";

const escapeWifiQrField = (value) =>
  String(value).replace(/([\\;,:"])/g, "\\$1");

const isStandardWpaPassphrase = (value) =>
  value.length >= 8 &&
  value.length <= 63 &&
  /^[\x20-\x7e]+$/.test(value);

const DNS_OPTIONS = [
  { id: "default", label: "Automatic", detail: "From your router" },
  { id: "cloudflare", label: "Cloudflare", detail: "Fast & private" },
  { id: "google", label: "Google", detail: "Reliable & fast" },
  { id: "custom", label: "Custom", detail: "Set your own DNS" },
];

const DNS_LABELS = {
  default: "Automatic",
  cloudflare: "Cloudflare",
  google: "Google",
  custom: "Custom",
};

const formatBandPill = (freqMhz) => {
  if (!freqMhz) return null;
  if (freqMhz >= 5925) return "6 GHz";
  if (freqMhz >= 4900) return "5 GHz";
  return "2.4 GHz";
};

const NETWORK_SUBTABS = [
  { id: "wifi", label: "Wi-Fi", icon: Wifi },
  { id: "routing", label: "Routing & DNS", icon: SlidersHorizontal },
  { id: "hotspot", label: "Hotspot", icon: Radio },
];

export default function Network({ onLog }) {
  const [subTab, setSubTab] = useState("wifi");
  const [bbrAlgo, setBbrAlgo] = useState(null);
  const [dnsInfo, setDnsInfo] = useState(null);
  const [customDnsOpen, setCustomDnsOpen] = useState(false);
  const [customPrimary, setCustomPrimary] = useState("");
  const [customSecondary, setCustomSecondary] = useState("");
  const [wifiPowersave, setWifiPowersaveState] = useState(null);
  const [proxyMode, setProxyModeState] = useState(null);
  const [proxyHost, setProxyHost] = useState("");
  const [proxyPort, setProxyPort] = useState("");
  const [proxyIgnoreHosts, setProxyIgnoreHosts] = useState("");
  const [savedProxyHost, setSavedProxyHost] = useState("");
  const [savedProxyPort, setSavedProxyPort] = useState("");
  const [savedProxyIgnoreHosts, setSavedProxyIgnoreHosts] = useState("");
  const [proxyTestStatus, setProxyTestStatus] = useState(null);
  const [cliProxyStatus, setCliProxyStatus] = useState(null);
  const [hotspotCaps, setHotspotCaps] = useState(null);
  const [hotspotStatus, setHotspotStatus] = useState(null);
  const [hotspotDetailsOpen, setHotspotDetailsOpen] = useState(false);
  const [hotspotSsid, setHotspotSsid] = useState("TuxTune-Hotspot");
  const [hotspotPassword, setHotspotPassword] = useState("");
  const [hotspotShowPw, setHotspotShowPw] = useState(false);
  const [hotspotUpstream, setHotspotUpstream] = useState("");
  const [hotspotIsolate, setHotspotIsolate] = useState(true);
  const [hotspotAllowLan, setHotspotAllowLan] = useState(false);
  const [activeHotspotPassphrase, setActiveHotspotPassphrase] = useState(null);
  const [hotspotShowQr, setHotspotShowQr] = useState(false);
  const [wifiState, setWifiState] = useState(null);
  const [activeNetDetails, setActiveNetDetails] = useState(null);
  const [wifiSearch, setWifiSearch] = useState("");
  const [wifiFilter, setWifiFilter] = useState("all");
  const [wifiBusyKey, setWifiBusyKey] = useState(null);
  const [wifiJoinSsid, setWifiJoinSsid] = useState(null);
  const [wifiJoinPassword, setWifiJoinPassword] = useState("");
  const [wifiJoinShowPw, setWifiJoinShowPw] = useState(false);
  const [wifiJoinHint, setWifiJoinHint] = useState(null);
  const [wifiHiddenOpen, setWifiHiddenOpen] = useState(false);
  const [wifiHiddenSsid, setWifiHiddenSsid] = useState("");
  const [wifiHiddenPassword, setWifiHiddenPassword] = useState("");
  const [wifiHiddenShowPw, setWifiHiddenShowPw] = useState(false);

  const [loading, setLoading] = useState({
    all: false,
    bbr: false,
    dns: false,
    flushDns: false,
    wifi: false,
    wifiList: false,
    wifiRadio: false,
    proxy: false,
    proxyConfig: false,
    proxyTest: false,
    cliProxy: false,
    hotspot: false,
  });

  const setLoadingFlag = (key, value) => {
    setLoading((prev) => ({ ...prev, [key]: value }));
  };

  const formatError = (err) => (typeof err === "string" ? err : String(err));

  const loadAll = useCallback(
    async ({ notify = false } = {}) => {
      setLoading((prev) => ({ ...prev, all: true }));

      const tasks = [
        {
          command: "sysctl -n net.ipv4.tcp_congestion_control",
          run: getTcpBbrStatus,
          apply: setBbrAlgo,
        },
        {
          command:
            "nmcli -t -f ipv4.dns,ipv4.ignore-auto-dns connection show <active>",
          run: getDnsProfile,
          apply: (info) => {
            setDnsInfo(info);
            if (info.profile === "custom") {
              const ips = parseDnsList(info.dns);
              setCustomPrimary(ips[0] ?? "");
              setCustomSecondary(ips[1] ?? "");
              setCustomDnsOpen(true);
            } else {
              setCustomDnsOpen(false);
            }
          },
          formatOutput: (info) =>
            info.profile === "none"
              ? "No active connection"
              : `${info.connection}: ${info.profile}${
                  info.dns ? ` (${info.dns})` : ""
                }`,
        },
        {
          command:
            "read /etc/NetworkManager/conf.d/zz-tuxtune-wifi-powersave.conf",
          run: getWifiPowersave,
          apply: setWifiPowersaveState,
        },
        {
          command: "gsettings get org.gnome.system.proxy mode",
          run: getProxyMode,
          apply: setProxyModeState,
        },
        {
          command:
            "gsettings get org.gnome.system.proxy.{http,https} host/port & ignore-hosts",
          run: getProxyConfig,
          apply: (cfg) => {
            const host = cfg.host ?? "";
            const port = cfg.port ? String(cfg.port) : "";
            const bypass = formatBypassList(cfg.ignoreHosts);
            setProxyHost(host);
            setProxyPort(port);
            setProxyIgnoreHosts(bypass);
            setSavedProxyHost(host);
            setSavedProxyPort(port);
            setSavedProxyIgnoreHosts(bypass);
            setProxyTestStatus(null);
          },
          formatOutput: (cfg) =>
            `${cfg.host || "(none)"}:${cfg.port || 0} · bypass: ${
              cfg.ignoreHosts?.length ? cfg.ignoreHosts.join(", ") : "none"
            }`,
        },
        {
          command:
            "test -f /etc/apt/apt.conf.d/99-tuxtune-proxy.conf && test -f ~/.config/tuxtune/proxy.env",
          run: getCliProxyStatus,
          apply: setCliProxyStatus,
          formatOutput: (status) =>
            `apt: ${status.aptEnabled ? "on" : "off"}, terminal: ${
              status.terminalEnabled ? "on" : "off"
            }`,
        },
        {
          command: "hotspot capability probe (read-only)",
          run: getHotspotCapabilities,
          apply: (caps) => {
            setHotspotCaps(caps);
            if (caps?.upstream?.defaultInterface) {
              setHotspotUpstream(
                (prev) => prev || caps.upstream.defaultInterface
              );
            }
          },
          formatOutput: (caps) => {
            const mode = caps?.readiness?.mode ?? "unknown";
            const ready = caps?.readiness?.readyToStart ? "ready" : "not ready";
            const missing = caps?.readiness?.missingRequired ?? [];
            const missingPart =
              missing.length > 0 ? ` · missing: ${missing.join(", ")}` : "";
            return `mode: ${mode} (${ready})${missingPart}`;
          },
        },
        {
          command: "hotspot status check (read-only)",
          run: getHotspotStatus,
          apply: (status) => {
            setHotspotStatus(status);
            if (!status?.active) {
              setActiveHotspotPassphrase(null);
              setHotspotShowQr(false);
            }
          },
          formatOutput: (status) =>
            status?.active
              ? `active (${status.ssid ?? "hotspot"}, ${
                  status.clients?.length ?? 0
                } client(s))`
              : `inactive (${status?.serviceState ?? "unknown"})`,
        },
        {
          command: "nmcli device wifi list --rescan no",
          run: () => listWifiNetworks(false),
          apply: setWifiState,
          formatOutput: (res) =>
            res?.available
              ? `${res.networks?.length ?? 0} network(s) on ${res.device}`
              : "No Wi-Fi adapter detected",
        },
        {
          command: "nmcli device show (active connection details)",
          run: getActiveNetworkDetails,
          apply: setActiveNetDetails,
          formatOutput: (d) =>
            d?.connected
              ? `${d.connection ?? d.device}: ${d.cidr ?? d.ipv4 ?? "no IPv4"}`
              : "Not connected",
        },
      ];

      let hadError = false;

      await Promise.allSettled(
        tasks.map(async ({ command, run, apply, formatOutput }) => {
          try {
            const result = await run();
            apply(result);
            onLog({
              command,
              status: "success",
              output: formatOutput ? formatOutput(result) : result,
            });
          } catch (err) {
            hadError = true;
            onLog({ command, status: "error", output: formatError(err) });
          }
        })
      );

      if (notify) {
        onLog({
          command: "Refresh network settings",
          status: hadError ? "error" : "success",
          output: hadError
            ? "One or more settings could not be read."
            : "All settings are up to date.",
          feedbackMessage: hadError
            ? "Some settings couldn't be refreshed"
            : "Settings refreshed",
        });
      }

      setLoading((prev) => ({ ...prev, all: false }));
    },
    [onLog]
  );

  useEffect(() => {
    loadAll({ notify: false });
  }, [loadAll]);

  useEffect(() => {
    return () => {
      setActiveHotspotPassphrase(null);
      setHotspotShowQr(false);
    };
  }, []);

  useEffect(() => {
    if (!hotspotStatus?.active) return undefined;
    const timer = setInterval(async () => {
      try {
        const next = await getHotspotStatus();
        setHotspotStatus(next);
        if (!next?.active) {
          setActiveHotspotPassphrase(null);
          setHotspotShowQr(false);
        }
      } catch {
        // Keep last known status during transient poll failures.
      }
    }, 5000);
    return () => clearInterval(timer);
  }, [hotspotStatus?.active]);

  const handleToggleBbr = async (enabled) => {
    const algo = enabled ? "bbr" : "cubic";
    const command = enabled ? "pkexec (enable BBR)" : "pkexec (disable BBR)";
    setLoadingFlag("bbr", true);
    try {
      const output = await setTcpBbr(enabled);
      onLog({
        command,
        status: "success",
        output: output || algo,
        feedbackMessage: enabled
          ? "Faster Internet Speeds turned on"
          : "Faster Internet Speeds set to Standard",
      });
      const current = await getTcpBbrStatus();
      setBbrAlgo(current);
    } catch (err) {
      onLog({
        command,
        status: "error",
        output: formatError(err),
        feedbackMessage: "Couldn't update Faster Internet Speeds",
      });
    } finally {
      setLoadingFlag("bbr", false);
    }
  };

  const handleSelectDns = async (profile) => {
    if (profile === "custom") {
      if (dnsInfo?.profile === "custom") {
        const ips = parseDnsList(dnsInfo.dns);
        setCustomPrimary(ips[0] ?? "");
        setCustomSecondary(ips[1] ?? "");
      }
      setCustomDnsOpen(true);
      return;
    }

    const dnsArgs =
      profile === "cloudflare"
        ? "1.1.1.1 1.0.0.1"
        : profile === "google"
        ? "8.8.8.8 8.8.4.4"
        : '""';
    const ignoreAuto = profile === "default" ? "no" : "yes";
    const command = `nmcli connection modify <active> ipv4.dns ${dnsArgs} ipv4.ignore-auto-dns ${ignoreAuto} && nmcli connection up <active>`;
    const label = DNS_LABELS[profile] ?? profile;

    setCustomDnsOpen(false);
    setLoadingFlag("dns", true);
    onLog({
      status: "pending",
      feedbackMessage: "Switching DNS… connection may pause for 1–2 seconds",
    });
    try {
      const output = await setDnsProfile(profile);
      onLog({
        command,
        status: "success",
        output: output || profile,
        feedbackMessage: `DNS switched to ${label}`,
      });
      const current = await getDnsProfile();
      setDnsInfo(current);
      if (current.profile === "custom") {
        const ips = parseDnsList(current.dns);
        setCustomPrimary(ips[0] ?? "");
        setCustomSecondary(ips[1] ?? "");
        setCustomDnsOpen(true);
      }
    } catch (err) {
      onLog({
        command,
        status: "error",
        output: formatError(err),
        feedbackMessage: `Couldn't switch DNS to ${label}`,
      });
    } finally {
      setLoadingFlag("dns", false);
    }
  };

  const trimmedCustomPrimary = customPrimary.trim();
  const trimmedCustomSecondary = customSecondary.trim();
  const isCustomDnsValid =
    trimmedCustomPrimary.length > 0 &&
    isValidIpv4(trimmedCustomPrimary) &&
    (trimmedCustomSecondary.length === 0 ||
      isValidIpv4(trimmedCustomSecondary));
  const activeCustomIps =
    dnsInfo?.profile === "custom" ? parseDnsList(dnsInfo.dns) : [];
  const isCustomDnsChanged =
    dnsInfo?.profile !== "custom" ||
    trimmedCustomPrimary !== (activeCustomIps[0] ?? "") ||
    trimmedCustomSecondary !== (activeCustomIps[1] ?? "");

  const handleApplyCustomDns = async (event) => {
    event.preventDefault();
    if (!isCustomDnsValid || !isCustomDnsChanged) {
      return;
    }

    const dnsArg = trimmedCustomSecondary
      ? `${trimmedCustomPrimary} ${trimmedCustomSecondary}`
      : trimmedCustomPrimary;
    const command = `nmcli connection modify <active> ipv4.dns "${dnsArg}" ipv4.ignore-auto-dns yes && nmcli connection up <active>`;

    setLoadingFlag("dns", true);
    onLog({
      status: "pending",
      feedbackMessage: "Switching DNS… connection may pause for 1–2 seconds",
    });
    try {
      const output = await setCustomDns(
        trimmedCustomPrimary,
        trimmedCustomSecondary
      );
      onLog({
        command,
        status: "success",
        output: output || dnsArg,
        feedbackMessage: "DNS switched to Custom",
      });
      const current = await getDnsProfile();
      setDnsInfo(current);
      if (current.profile === "custom") {
        const ips = parseDnsList(current.dns);
        setCustomPrimary(ips[0] ?? "");
        setCustomSecondary(ips[1] ?? "");
        setCustomDnsOpen(true);
      } else {
        setCustomDnsOpen(false);
      }
    } catch (err) {
      onLog({
        command,
        status: "error",
        output: formatError(err),
        feedbackMessage: formatError(err) || "Couldn't apply custom DNS",
      });
    } finally {
      setLoadingFlag("dns", false);
    }
  };

  const handleFlushDnsCache = async () => {
    const command = "resolvectl flush-caches";
    setLoadingFlag("flushDns", true);
    try {
      const output = await flushDnsCache();
      onLog({
        command,
        status: "success",
        output,
        feedbackMessage: "DNS cache flushed",
      });
    } catch (err) {
      const message = formatError(err);
      onLog({
        command,
        status: "error",
        output: message,
        feedbackMessage: message,
      });
    } finally {
      setLoadingFlag("flushDns", false);
    }
  };

  const handleToggleWifi = async (enabled) => {
    const command = enabled
      ? "pkexec (enable Wi-Fi power saving)"
      : "pkexec (disable Wi-Fi power saving)";
    setLoadingFlag("wifi", true);
    try {
      const output = await setWifiPowersave(enabled);
      onLog({
        command,
        status: "success",
        output,
        feedbackMessage: enabled
          ? "Wi-Fi Battery Saver turned on"
          : "Wi-Fi Battery Saver turned off",
      });
      const current = await getWifiPowersave();
      setWifiPowersaveState(current);
    } catch (err) {
      onLog({
        command,
        status: "error",
        output: formatError(err),
        feedbackMessage: "Couldn't update Wi-Fi Battery Saver",
      });
    } finally {
      setLoadingFlag("wifi", false);
    }
  };

  const handleToggleProxy = async (enabled) => {
    const mode = enabled ? "manual" : "none";
    const command = `gsettings set org.gnome.system.proxy mode ${mode}`;
    setLoadingFlag("proxy", true);
    try {
      const output = await setProxyMode(mode);
      onLog({
        command,
        status: "success",
        output: output || mode,
        feedbackMessage: enabled
          ? "System Proxy set to Manual"
          : "System Proxy turned off",
      });
      const current = await getProxyMode();
      setProxyModeState(current);
    } catch (err) {
      onLog({
        command,
        status: "error",
        output: formatError(err),
        feedbackMessage: "Couldn't update System Proxy",
      });
    } finally {
      setLoadingFlag("proxy", false);
    }
  };

  const trimmedProxyHost = proxyHost.trim();
  const parsedProxyPort = /^\d+$/.test(proxyPort)
    ? Number.parseInt(proxyPort, 10)
    : NaN;
  const parsedIgnoreHosts = parseBypassList(proxyIgnoreHosts);
  const normalizedIgnoreHosts = parsedIgnoreHosts.join(", ");
  const normalizedSavedIgnoreHosts = parseBypassList(
    savedProxyIgnoreHosts
  ).join(", ");
  const isProxyInputValid =
    trimmedProxyHost.length > 0 &&
    Number.isInteger(parsedProxyPort) &&
    parsedProxyPort >= 1 &&
    parsedProxyPort <= 65535;
  const hasUnsavedProxyChanges =
    trimmedProxyHost !== savedProxyHost.trim() ||
    proxyPort !== savedProxyPort ||
    normalizedIgnoreHosts !== normalizedSavedIgnoreHosts;

  const handleSaveProxyConfig = async (event) => {
    event.preventDefault();
    if (!isProxyInputValid || !hasUnsavedProxyChanges) {
      return;
    }

    const command = `gsettings set org.gnome.system.proxy.{http,https} ${trimmedProxyHost}:${parsedProxyPort} & ignore-hosts=[${parsedIgnoreHosts.join(
      ", "
    )}] && mode manual`;
    setLoadingFlag("proxyConfig", true);
    try {
      const output = await setProxyConfig(
        trimmedProxyHost,
        parsedProxyPort,
        parsedIgnoreHosts
      );
      onLog({
        command,
        status: "success",
        output,
        feedbackMessage: "Proxy saved",
      });
      const [mode, cfg] = await Promise.all([
        getProxyMode(),
        getProxyConfig(),
      ]);
      setProxyModeState(mode);
      const host = cfg.host ?? "";
      const port = cfg.port ? String(cfg.port) : "";
      const bypass = formatBypassList(cfg.ignoreHosts);
      setProxyHost(host);
      setProxyPort(port);
      setProxyIgnoreHosts(bypass);
      setSavedProxyHost(host);
      setSavedProxyPort(port);
      setSavedProxyIgnoreHosts(bypass);
    } catch (err) {
      onLog({
        command,
        status: "error",
        output: formatError(err),
        feedbackMessage: "Couldn't save proxy settings",
      });
    } finally {
      setLoadingFlag("proxyConfig", false);
    }
  };

  const handleTestProxy = async () => {
    if (!isProxyInputValid) {
      return;
    }

    const command = `tcp connect ${trimmedProxyHost}:${parsedProxyPort} (timeout 2s)`;
    setLoadingFlag("proxyTest", true);
    setProxyTestStatus(null);
    try {
      const output = await testProxyConnection(
        trimmedProxyHost,
        parsedProxyPort
      );
      setProxyTestStatus("reachable");
      onLog({
        command,
        status: "success",
        output,
        feedbackMessage: "Proxy is reachable",
      });
    } catch (err) {
      setProxyTestStatus("unreachable");
      onLog({
        command,
        status: "error",
        output: formatError(err),
        feedbackMessage: "Proxy is not responding",
      });
    } finally {
      setLoadingFlag("proxyTest", false);
    }
  };

  const handleToggleCliProxy = async (enabled) => {
    if (enabled && !isProxyInputValid) {
      onLog({
        status: "error",
        feedbackMessage: "Enter a valid proxy address and port first",
      });
      return;
    }

    const command = enabled
      ? `pkexec (update APT proxy config) & write ~/.config/tuxtune/proxy.env`
      : `pkexec (remove APT proxy config) & remove ~/.config/tuxtune/proxy.env`;

    setLoadingFlag("cliProxy", true);
    try {
      const output = await setCliProxy(
        enabled,
        enabled ? trimmedProxyHost : "",
        enabled ? parsedProxyPort : 0,
        enabled ? parsedIgnoreHosts : []
      );
      onLog({
        command,
        status: "success",
        output,
        feedbackMessage: enabled
          ? "APT & new terminals proxy turned on"
          : "APT & new terminals proxy turned off",
      });
      const current = await getCliProxyStatus();
      setCliProxyStatus(current);
    } catch (err) {
      const message = formatError(err);
      onLog({
        command,
        status: "error",
        output: message,
        feedbackMessage: enabled
          ? "Couldn't turn on APT & terminal proxy"
          : "Couldn't turn off APT & terminal proxy",
      });
    } finally {
      setLoadingFlag("cliProxy", false);
    }
  };

  const cliProxyEnabled = Boolean(
    cliProxyStatus?.aptEnabled || cliProxyStatus?.terminalEnabled
  );

  const hotspotActive = Boolean(hotspotStatus?.active);
  const hotspotAdapters = hotspotCaps?.adapters ?? [];
  const apAdapter =
    hotspotAdapters.find((a) => a.supportsApSta) ??
    hotspotAdapters.find((a) => a.supportsAp) ??
    null;
  const hotspotUpstreamOptions = Array.from(
    new Set(
      [
        hotspotCaps?.upstream?.defaultInterface,
        ...hotspotAdapters.map((a) => a.interface),
      ].filter(Boolean)
    )
  );
  const selectedHotspotUpstream =
    hotspotUpstream ||
    hotspotCaps?.upstream?.defaultInterface ||
    hotspotUpstreamOptions[0] ||
    "";
  const isHotspotSsidValid =
    hotspotSsid.length >= 1 && new TextEncoder().encode(hotspotSsid).length <= 32;
  const isHotspotPwValid =
    (/^[0-9a-fA-F]{64}$/.test(hotspotPassword) ||
      (hotspotPassword.length >= 8 &&
        hotspotPassword.length <= 63 &&
        /^[\x20-\x7e]+$/.test(hotspotPassword)));
  const canStartHotspot =
    Boolean(hotspotCaps?.readiness?.readyToStart) &&
    Boolean(apAdapter?.phy) &&
    Boolean(selectedHotspotUpstream) &&
    Boolean(hotspotCaps?.upstream?.suggestedSubnet) &&
    isHotspotSsidValid &&
    isHotspotPwValid &&
    !loading.hotspot &&
    !loading.all;

  const handleStartHotspot = async (event) => {
    event.preventDefault();
    if (!canStartHotspot) return;

    const staIface =
      apAdapter && selectedHotspotUpstream === apAdapter.interface
        ? apAdapter.interface
        : null;
    const command = `pkexec (start hotspot "${hotspotSsid}" on ${apAdapter.phy}, password: [REDACTED])`;
    setLoadingFlag("hotspot", true);
    try {
      const output = await startHotspot({
        ssid: hotspotSsid,
        passphrase: hotspotPassword,
        apPhy: apAdapter.phy,
        upstreamIface: selectedHotspotUpstream,
        staIface,
        channel: null,
        band: null,
        subnet: hotspotCaps.upstream.suggestedSubnet,
        apIsolate: hotspotIsolate,
        allowLan: hotspotAllowLan,
      });
      onLog({
        command,
        status: "success",
        output,
        feedbackMessage: "Hotspot started",
      });
      const [caps, status] = await Promise.all([
        getHotspotCapabilities(),
        getHotspotStatus(),
      ]);
      setHotspotCaps(caps);
      setHotspotStatus(status);
      setHotspotShowQr(false);
      if (status?.active && isStandardWpaPassphrase(hotspotPassword)) {
        setActiveHotspotPassphrase(hotspotPassword);
      } else {
        setActiveHotspotPassphrase(null);
      }
    } catch (err) {
      const message = formatError(err);
      onLog({
        command,
        status: "error",
        output: message,
        feedbackMessage: message || "Couldn't start hotspot",
      });
    } finally {
      setLoadingFlag("hotspot", false);
    }
  };

  const handleStopHotspot = async () => {
    const command = "pkexec (stop hotspot)";
    setLoadingFlag("hotspot", true);
    setActiveHotspotPassphrase(null);
    setHotspotShowQr(false);
    try {
      const output = await stopHotspot();
      onLog({
        command,
        status: "success",
        output,
        feedbackMessage: "Hotspot stopped",
      });
      const [caps, status] = await Promise.all([
        getHotspotCapabilities(),
        getHotspotStatus(),
      ]);
      setHotspotCaps(caps);
      setHotspotStatus(status);
      if (!status?.active) {
        setActiveHotspotPassphrase(null);
        setHotspotShowQr(false);
      }
    } catch (err) {
      const message = formatError(err);
      onLog({
        command,
        status: "error",
        output: message,
        feedbackMessage: message || "Couldn't stop hotspot",
      });
    } finally {
      setLoadingFlag("hotspot", false);
    }
  };

  const refreshWifiAndDns = async () => {
    const [wifiRes, dnsRes, detailsRes] = await Promise.allSettled([
      listWifiNetworks(false),
      getDnsProfile(),
      getActiveNetworkDetails(),
    ]);
    if (wifiRes.status === "fulfilled") setWifiState(wifiRes.value);
    if (dnsRes.status === "fulfilled") setDnsInfo(dnsRes.value);
    if (detailsRes.status === "fulfilled")
      setActiveNetDetails(detailsRes.value);
  };

  const handleRefreshActiveTab = async () => {
    setLoadingFlag("all", true);
    try {
      if (subTab === "wifi") {
        await refreshWifiAndDns();
        onLog({
          command: "Refresh Wi-Fi tab",
          status: "success",
          output: "Refreshed Wi-Fi networks and active connection details.",
          feedbackMessage: "Wi-Fi status refreshed",
        });
      } else if (subTab === "hotspot") {
        const [capsRes, statusRes] = await Promise.allSettled([
          getHotspotCapabilities(),
          getHotspotStatus(),
        ]);
        if (capsRes.status === "fulfilled") setHotspotCaps(capsRes.value);
        if (statusRes.status === "fulfilled") {
          setHotspotStatus(statusRes.value);
          if (!statusRes.value?.active) {
            setActiveHotspotPassphrase(null);
            setHotspotShowQr(false);
          }
        }
        onLog({
          command: "Refresh Hotspot tab",
          status: "success",
          output: "Refreshed hotspot capabilities and status.",
          feedbackMessage: "Hotspot status refreshed",
        });
      } else {
        await loadAll({ notify: true });
        return;
      }
    } catch (err) {
      onLog({
        command: `Refresh ${subTab} tab`,
        status: "error",
        output: formatError(err),
        feedbackMessage: "Some settings couldn't be refreshed",
      });
    } finally {
      setLoadingFlag("all", false);
    }
  };

  const handleToggleWifiRadio = async (enabled) => {
    const command = `nmcli radio wifi ${enabled ? "on" : "off"}`;
    setLoadingFlag("wifiRadio", true);
    try {
      await setWifiRadio(enabled);
      onLog({
        command,
        status: "success",
        output: enabled ? "Wi-Fi radio enabled." : "Wi-Fi radio disabled.",
        feedbackMessage: enabled ? "Wi-Fi turned on" : "Wi-Fi turned off",
      });
      await refreshWifiAndDns();
    } catch (err) {
      const msg = formatError(err);
      onLog({
        command,
        status: "error",
        output: msg,
        feedbackMessage: msg || "Couldn't toggle Wi-Fi radio",
      });
    } finally {
      setLoadingFlag("wifiRadio", false);
    }
  };

  const handleToggleAutoconnect = async (ssid, enabled) => {
    const command = `nmcli connection modify "${ssid}" connection.autoconnect ${enabled ? "yes" : "no"}`;
    setWifiBusyKey(`auto:${ssid}`);
    try {
      await setWifiAutoconnect(ssid, enabled);
      setWifiState((prev) => {
        if (!prev) return prev;
        return {
          ...prev,
          networks: (prev.networks ?? []).map((n) =>
            n.ssid === ssid ? { ...n, autoconnect: enabled } : n
          ),
        };
      });
      onLog({
        command,
        status: "success",
        output: `Auto-connect ${enabled ? "enabled" : "disabled"} for ${ssid}.`,
        feedbackMessage: `Auto-connect ${enabled ? "on" : "off"} for ${ssid}`,
      });
    } catch (err) {
      const msg = formatError(err);
      onLog({
        command,
        status: "error",
        output: msg,
        feedbackMessage: msg || `Couldn't update auto-connect for ${ssid}`,
      });
    } finally {
      setWifiBusyKey(null);
    }
  };

  const handleScanWifi = async () => {
    const command = "nmcli device wifi list --rescan yes";
    setLoadingFlag("wifiList", true);
    try {
      const res = await listWifiNetworks(true);
      setWifiState(res);
      onLog({
        command,
        status: "success",
        output: res?.available
          ? `Found ${res.networks?.length ?? 0} network(s) on ${res.device}.`
          : "No Wi-Fi adapter detected.",
        feedbackMessage: res?.available ? "Wi-Fi scan complete" : undefined,
      });
    } catch (err) {
      const msg = formatError(err);
      onLog({
        command,
        status: "error",
        output: msg,
        feedbackMessage: msg || "Couldn't scan Wi-Fi networks",
      });
    } finally {
      setLoadingFlag("wifiList", false);
    }
  };

  const handleConnectWifi = async (ssid, password = null, hidden = false) => {
    const command = password
      ? `nmcli device wifi connect "${ssid}" password [REDACTED]${hidden ? " hidden yes" : ""}`
      : hidden
      ? `nmcli device wifi connect "${ssid}" hidden yes`
      : `nmcli connection up / connect "${ssid}"`;
    setWifiBusyKey(`connect:${ssid}`);
    try {
      const res = await connectWifiNetwork(ssid, password, hidden);
      if (res?.ok === false && res?.needsPassword) {
        setWifiJoinSsid(ssid);
        setWifiJoinPassword("");
        setWifiJoinShowPw(false);
        setWifiJoinHint(
          res.error || "Password required for this network. Enter it to connect."
        );
        onLog({
          command,
          status: "success",
          output: `Password required for ${ssid}.`,
        });
        return;
      }

      setWifiJoinSsid(null);
      setWifiJoinPassword("");
      setWifiJoinShowPw(false);
      setWifiJoinHint(null);
      if (hidden) {
        setWifiHiddenSsid("");
        setWifiHiddenPassword("");
        setWifiHiddenShowPw(false);
        setWifiHiddenOpen(false);
      }
      onLog({
        command,
        status: "success",
        output: res?.message || `Connected to ${ssid}`,
        feedbackMessage: `Connected to ${ssid}`,
      });
      await refreshWifiAndDns();
    } catch (err) {
      const msg = formatError(err);
      onLog({
        command,
        status: "error",
        output: msg,
        feedbackMessage: msg || `Couldn't connect to ${ssid}`,
      });
    } finally {
      setWifiBusyKey(null);
    }
  };

  const handleDisconnectWifi = async () => {
    const dev = wifiState?.device ?? null;
    const command = `nmcli device disconnect ${dev ?? "<wifi>"}`;
    setWifiBusyKey("disconnect");
    try {
      await disconnectWifiNetwork(dev);
      onLog({
        command,
        status: "success",
        output: `Disconnected ${dev ?? "Wi-Fi"}.`,
        feedbackMessage: "Wi-Fi disconnected",
      });
      await refreshWifiAndDns();
    } catch (err) {
      const msg = formatError(err);
      onLog({
        command,
        status: "error",
        output: msg,
        feedbackMessage: msg || "Couldn't disconnect Wi-Fi",
      });
    } finally {
      setWifiBusyKey(null);
    }
  };

  const handleForgetWifi = async (ssid) => {
    const command = `nmcli connection delete "${ssid}"`;
    setWifiBusyKey(`forget:${ssid}`);
    try {
      await forgetWifiNetwork(ssid);
      onLog({
        command,
        status: "success",
        output: `Removed saved profile for ${ssid}.`,
        feedbackMessage: `Forgot ${ssid}`,
      });
      await refreshWifiAndDns();
    } catch (err) {
      const msg = formatError(err);
      onLog({
        command,
        status: "error",
        output: msg,
        feedbackMessage: msg || `Couldn't forget ${ssid}`,
      });
    } finally {
      setWifiBusyKey(null);
    }
  };

  const isBusy =
    loading.all ||
    loading.bbr ||
    loading.dns ||
    loading.flushDns ||
    loading.wifi ||
    loading.wifiList ||
    loading.wifiRadio ||
    loading.proxy ||
    loading.proxyConfig ||
    loading.proxyTest ||
    loading.cliProxy ||
    loading.hotspot ||
    wifiBusyKey !== null;

  const filteredWifiNetworks = (wifiState?.networks ?? []).filter((net) => {
    if (wifiFilter === "saved" && !net.saved) return false;
    const q = wifiSearch.trim().toLowerCase();
    if (q && !net.ssid.toLowerCase().includes(q)) return false;
    return true;
  });

  const dnsProfile = dnsInfo?.profile ?? null;
  const dnsOffline = dnsProfile === "none";
  const dnsStatusText =
    dnsInfo === null
      ? "Checking..."
      : dnsOffline
      ? "No active connection"
      : dnsInfo.profile === "custom"
      ? `Active: ${dnsInfo.connection} · Custom${
          dnsInfo.dns ? ` (${dnsInfo.dns})` : ""
        }`
      : `Active: ${dnsInfo.connection} · ${
          DNS_LABELS[dnsInfo.profile] ?? dnsInfo.profile
        }`;
  const dnsTooltip =
    dnsInfo === null || dnsOffline
      ? undefined
      : dnsInfo.dns
      ? `Active: ${dnsInfo.connection} · DNS servers: ${dnsInfo.dns}`
      : `Active: ${dnsInfo.connection} · Automatic DNS from router`;

  const wifiStatusLabel =
    wifiPowersave === null
      ? "Checking..."
      : wifiPowersave === "enabled"
      ? "On"
      : wifiPowersave === "disabled"
      ? "Off"
      : wifiPowersave === "default"
      ? "Default"
      : "Unknown";

  const proxyFooterActions =
    proxyMode === "manual" ? (
      <>
        <button
          type="button"
          onClick={handleTestProxy}
          disabled={
            !isProxyInputValid ||
            loading.proxyTest ||
            loading.proxyConfig ||
            loading.all
          }
          className="hn-btn-press hn-btn-secondary inline-flex h-8 items-center justify-center gap-1.5 rounded-md px-3 text-xs font-semibold focus:outline-none focus:ring-2 focus:ring-[var(--hn-rust)]/40 disabled:cursor-not-allowed disabled:opacity-50"
        >
          {loading.proxyTest && (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          )}
          <span>Test</span>
        </button>

        <button
          type="submit"
          form="proxy-config-form"
          disabled={
            !hasUnsavedProxyChanges ||
            !isProxyInputValid ||
            loading.proxyConfig ||
            loading.all
          }
          className={`hn-btn-press inline-flex h-8 items-center justify-center gap-1.5 rounded-md px-3.5 text-xs font-semibold focus:outline-none focus:ring-2 focus:ring-[var(--hn-rust)]/40 disabled:cursor-not-allowed ${
            hasUnsavedProxyChanges && isProxyInputValid
              ? "hn-btn-ochre"
              : "hn-btn-disabled"
          }`}
        >
          {loading.proxyConfig && (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          )}
          <span>Save</span>
        </button>
      </>
    ) : null;

  return (
    <div className="space-y-6">
      <div className="hn-double-rule flex flex-wrap items-end justify-between gap-4 pb-4">
        <div>
          <p className="hn-eyebrow">Line &amp; Radio · No. 02</p>
          <h2 className="font-display mt-0.5 text-2xl font-bold tracking-tight text-[var(--hn-ink)]">
            Network
          </h2>
          <p className="mt-1 text-sm text-[var(--hn-secondary)]">
            Manage Wi-Fi connections, routing &amp; DNS tuning, and hotspot
            sharing.
          </p>
        </div>

        <button
          type="button"
          onClick={handleRefreshActiveTab}
          disabled={isBusy}
          className="hn-btn-press hn-btn-secondary inline-flex items-center gap-2 rounded-md px-3.5 py-2 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-60"
        >
          <RefreshCw
            className={`h-3.5 w-3.5 text-[var(--hn-rust)] ${loading.all ? "animate-spin" : ""}`}
          />
          <span>Refresh</span>
        </button>
      </div>

      {/* 3-Tab Index Bar */}
      <div
        role="tablist"
        aria-label="Network sections"
        className="flex flex-wrap gap-2 border-b border-[var(--hn-rule)] pb-3"
      >
        {NETWORK_SUBTABS.map(({ id, label, icon: Icon }) => {
          const active = subTab === id;
          return (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => setSubTab(id)}
              className={`hn-btn-press inline-flex items-center gap-2 rounded-md px-3.5 py-2 text-xs font-semibold ${
                active
                  ? "border border-[var(--hn-border-hard)] border-b-2 border-b-[var(--hn-rust)] bg-[var(--hn-card)] text-[var(--hn-ink)] shadow-[var(--hn-btn-shadow)]"
                  : "border border-transparent bg-transparent text-[var(--hn-secondary)] hover:bg-[var(--hn-inset)] hover:text-[var(--hn-ink)]"
              }`}
            >
              <Icon
                className={`h-3.5 w-3.5 ${
                  active ? "text-[var(--hn-rust)]" : "text-[var(--hn-walnut)]"
                }`}
              />
              <span>{label}</span>
            </button>
          );
        })}
      </div>

      {/* Sub-Tab 2: Routing & DNS */}
      {subTab === "routing" && (
        <div className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-xs text-[var(--hn-secondary)]">
              System-wide TCP, Wi-Fi power saving, proxy, and DNS controls.
            </p>
            <button
              type="button"
              onClick={handleFlushDnsCache}
              disabled={isBusy}
              className="hn-btn-press hn-btn-secondary inline-flex items-center gap-2 rounded-md px-3 py-1.5 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50"
            >
              <Eraser
                className={`h-3.5 w-3.5 text-[var(--hn-denim)] ${
                  loading.flushDns ? "animate-pulse" : ""
                }`}
              />
              <span>Flush DNS Cache</span>
            </button>
          </div>

          <div className="grid grid-cols-1 items-start gap-4 md:grid-cols-2">
            <ToggleCard
          icon={Activity}
          title="Faster Internet Speeds (BBR)"
          description="Helps web pages and downloads feel smoother on busy or slower networks. Stays after restart."
          requiresAuth
          statusLabel={
            bbrAlgo === null
              ? "Checking..."
              : bbrAlgo === "bbr"
              ? "Active"
              : "Standard"
          }
          checked={bbrAlgo === "bbr"}
          loading={loading.bbr}
          disabled={loading.all || bbrAlgo === null}
          onChange={handleToggleBbr}
        />

        <ToggleCard
          icon={Wifi}
          title="Wi-Fi Battery Saver"
          description="Saves laptop battery when idle. Turn off if your Wi-Fi drops or feels slow. Stays after restart."
          requiresAuth
          statusLabel={wifiStatusLabel}
          checked={wifiPowersave === "enabled"}
          loading={loading.wifi}
          disabled={loading.all || wifiPowersave === null}
          onChange={handleToggleWifi}
        />

        <ToggleCard
          icon={ShieldCheck}
          title="System Proxy"
          description="Routes desktop apps (HTTP & HTTPS) through a custom proxy. Snap and Docker stay separate."
          statusLabel={
            proxyMode === null
              ? "Checking..."
              : proxyMode === "manual"
              ? "Manual"
              : "Off"
          }
          checked={proxyMode === "manual"}
          loading={loading.proxy}
          disabled={loading.all || proxyMode === null}
          onChange={handleToggleProxy}
          footerRight={proxyFooterActions}
        >
          {proxyMode === "manual" ? (
            <div className="space-y-4">
              <form
                id="proxy-config-form"
                onSubmit={handleSaveProxyConfig}
                className="space-y-3 border-t border-[var(--hn-rule)] pt-4"
              >
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-[1fr_6rem]">
                  <label className="space-y-1">
                    <span className="block text-xs font-medium text-[var(--hn-secondary)]">
                      Proxy Address (IP or Hostname)
                    </span>
                    <input
                      type="text"
                      value={proxyHost}
                      onChange={(e) => {
                        setProxyHost(e.target.value);
                        setProxyTestStatus(null);
                      }}
                      placeholder="192.168.49.1"
                      autoComplete="off"
                      disabled={loading.proxyConfig}
                      className="hn-input font-ledger w-full px-3 py-1.5 text-xs disabled:cursor-not-allowed disabled:opacity-60"
                    />
                  </label>

                  <label className="space-y-1">
                    <span className="block text-xs font-medium text-[var(--hn-secondary)]">
                      Port
                    </span>
                    <input
                      type="text"
                      inputMode="numeric"
                      autoComplete="off"
                      maxLength={5}
                      value={proxyPort}
                      onChange={(e) => {
                        const digitsOnly = e.target.value.replace(/\D/g, "");
                        setProxyPort(digitsOnly);
                        setProxyTestStatus(null);
                      }}
                      placeholder="8282"
                      disabled={loading.proxyConfig}
                      className="hn-input font-ledger w-full px-3 py-1.5 text-xs disabled:cursor-not-allowed disabled:opacity-60"
                    />
                  </label>
                </div>

                <label className="block space-y-1">
                  <span className="block text-xs font-medium text-[var(--hn-secondary)]">
                    Bypass addresses
                  </span>
                  <input
                    type="text"
                    value={proxyIgnoreHosts}
                    onChange={(e) => setProxyIgnoreHosts(e.target.value)}
                    placeholder="localhost, 127.0.0.0/8, ::1"
                    autoComplete="off"
                    disabled={loading.proxyConfig}
                    className="hn-input font-ledger w-full px-3 py-1.5 text-xs disabled:cursor-not-allowed disabled:opacity-60"
                  />
                </label>

                {(hasUnsavedProxyChanges || proxyTestStatus !== null) && (
                  <div className="flex flex-wrap items-center gap-2 text-xs">
                    {hasUnsavedProxyChanges && (
                      <span className="font-medium text-[var(--hn-ochre-text)]">
                        Unsaved changes
                      </span>
                    )}
                    {proxyTestStatus === "reachable" && (
                      <span className="hn-pill-sage rounded-sm px-2 py-0.5 font-ledger text-[10.5px] font-semibold uppercase tracking-wide">
                        Reachable
                      </span>
                    )}
                    {proxyTestStatus === "unreachable" && (
                      <span className="hn-pill-crimson rounded-sm px-2 py-0.5 font-ledger text-[10.5px] font-semibold uppercase tracking-wide">
                        Not responding
                      </span>
                    )}
                  </div>
                )}
              </form>

              <div className="flex items-start justify-between gap-4 border-t border-[var(--hn-rule)] pt-3">
                <div className="min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-xs font-semibold text-[var(--hn-ink)]">
                      Also use for APT &amp; new terminals
                    </span>
                    <span
                      className={`inline-flex items-center rounded-sm px-1.5 py-0.5 font-ledger text-[10.5px] font-semibold uppercase tracking-wide ${
                        cliProxyEnabled ? "hn-pill-sage" : "hn-pill-muted"
                      }`}
                    >
                      {cliProxyStatus === null
                        ? "Checking..."
                        : cliProxyEnabled
                        ? "On"
                        : "Off"}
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
                  <p className="text-xs leading-relaxed text-[var(--hn-secondary)]">
                    Applies to package updates right away and to new terminal
                    windows. Open terminals need a restart.
                  </p>
                </div>

                <button
                  type="button"
                  role="switch"
                  aria-checked={cliProxyEnabled}
                  aria-label="Also use for APT & new terminals"
                  disabled={
                    loading.cliProxy ||
                    loading.all ||
                    cliProxyStatus === null ||
                    (!cliProxyEnabled && !isProxyInputValid)
                  }
                  onClick={() => handleToggleCliProxy(!cliProxyEnabled)}
                  className={`relative mt-0.5 inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors focus:outline-none focus:ring-2 focus:ring-[var(--hn-rust)]/50 focus:ring-offset-2 focus:ring-offset-[var(--hn-card)] ${
                    cliProxyEnabled
                      ? "border-[var(--hn-border-hard)] bg-[var(--hn-sage)]"
                      : "border-[var(--hn-border-hard)] bg-[var(--hn-switch-off)]"
                  } ${
                    loading.cliProxy ||
                    loading.all ||
                    cliProxyStatus === null ||
                    (!cliProxyEnabled && !isProxyInputValid)
                      ? "cursor-not-allowed opacity-60"
                      : "cursor-pointer"
                  }`}
                >
                  <span
                    className={`inline-flex h-3.5 w-3.5 transform items-center justify-center rounded-full bg-[var(--hn-switch-knob)] shadow-sm ring-1 ring-[var(--hn-border-hard)] transition-transform ${
                      cliProxyEnabled ? "translate-x-4.5" : "translate-x-0.5"
                    }`}
                  >
                    {loading.cliProxy && (
                      <Loader2 className="h-2.5 w-2.5 animate-spin text-[var(--hn-walnut)]" />
                    )}
                  </span>
                </button>
              </div>
            </div>
          ) : (
            cliProxyEnabled && (
              <div className="hn-callout-ochre flex flex-wrap items-center justify-between gap-2 rounded-md px-3 py-2 text-xs">
                <span className="font-medium">
                  APT &amp; new terminals are still using this proxy.
                </span>
                <button
                  type="button"
                  disabled={loading.cliProxy || loading.all}
                  onClick={() => handleToggleCliProxy(false)}
                  className="hn-btn-press hn-btn-secondary inline-flex h-7 items-center justify-center gap-1.5 rounded px-2.5 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50"
                >
                  {loading.cliProxy && (
                    <Loader2 className="h-3 w-3 animate-spin" />
                  )}
                  <span>Turn off</span>
                </button>
              </div>
            )
          )}
        </ToggleCard>

        <div className="hn-card flex flex-col justify-between p-5 transition-colors hover:border-[var(--hn-border-hard)]">
          <div className="flex items-start justify-between gap-4">
            <div className="flex items-start gap-3">
              <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-denim)]">
                <Globe className="h-4 w-4" />
              </div>
              <div className="space-y-1">
                <div className="flex items-center gap-2">
                  <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                    DNS Provider
                  </h3>
                  {dnsProfile === "custom" && (
                    <span className="hn-pill-ochre rounded-sm px-1.5 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide">
                      Custom
                    </span>
                  )}
                </div>
                <p className="text-xs leading-relaxed text-[var(--hn-secondary)]">
                  Choose who translates website addresses for your connection.
                </p>
              </div>
            </div>
            {loading.dns && (
              <Loader2 className="h-4 w-4 shrink-0 animate-spin text-[var(--hn-rust)]" />
            )}
          </div>

          <div className="mt-4 grid grid-cols-2 gap-2.5">
            {DNS_OPTIONS.map(({ id, label, detail }) => {
              const isActive =
                id === "custom"
                  ? customDnsOpen || dnsProfile === "custom"
                  : !customDnsOpen && dnsProfile === id;
              return (
                <button
                  key={id}
                  type="button"
                  disabled={loading.dns || loading.all || dnsOffline}
                  onClick={() => handleSelectDns(id)}
                  className={`hn-btn-press flex flex-col items-start rounded-md px-3 py-2 text-left disabled:cursor-not-allowed disabled:opacity-50 ${
                    isActive
                      ? "border-2 border-[var(--hn-rust)] bg-[var(--hn-card)] text-[var(--hn-ink)] shadow-[var(--hn-btn-shadow)]"
                      : "border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-secondary)] hover:border-[var(--hn-border-hard)] hover:bg-[var(--hn-card)] hover:text-[var(--hn-ink)]"
                  }`}
                >
                  <span className="text-xs font-semibold">{label}</span>
                  <span
                    className={`mt-0.5 text-xs ${
                      isActive
                        ? "text-[var(--hn-rust)]"
                        : "text-[var(--hn-walnut)]"
                    }`}
                  >
                    {detail}
                  </span>
                </button>
              );
            })}
          </div>

          {customDnsOpen && !dnsOffline && (
            <form
              id="custom-dns-form"
              onSubmit={handleApplyCustomDns}
              className="mt-4 grid grid-cols-1 gap-3 border-t border-[var(--hn-rule)] pt-4 sm:grid-cols-2"
            >
              <label className="space-y-1">
                <span className="block text-xs font-medium text-[var(--hn-secondary)]">
                  Primary DNS
                </span>
                <input
                  type="text"
                  value={customPrimary}
                  onChange={(e) => setCustomPrimary(e.target.value)}
                  placeholder="9.9.9.9"
                  autoComplete="off"
                  disabled={loading.dns || loading.all}
                  className="hn-input font-ledger w-full px-3 py-1.5 text-xs disabled:cursor-not-allowed disabled:opacity-60"
                />
              </label>

              <label className="space-y-1">
                <span className="block text-xs font-medium text-[var(--hn-secondary)]">
                  Secondary DNS (optional)
                </span>
                <input
                  type="text"
                  value={customSecondary}
                  onChange={(e) => setCustomSecondary(e.target.value)}
                  placeholder="149.112.112.112"
                  autoComplete="off"
                  disabled={loading.dns || loading.all}
                  className="hn-input font-ledger w-full px-3 py-1.5 text-xs disabled:cursor-not-allowed disabled:opacity-60"
                />
              </label>
            </form>
          )}

          <div className="mt-4 flex min-w-0 items-center justify-between gap-3 border-t border-[var(--hn-rule)] pt-3">
            <span
              title={dnsTooltip}
              className={`inline-block min-w-0 max-w-full truncate rounded-sm px-2 py-0.5 font-ledger text-xs font-medium ${
                dnsOffline
                  ? "hn-pill-muted"
                  : dnsProfile === "custom"
                  ? "hn-pill-ochre"
                  : dnsProfile && dnsProfile !== "default"
                  ? "hn-pill-denim"
                  : "hn-pill-muted text-[var(--hn-secondary)]"
              }`}
            >
              {dnsStatusText}
            </span>

            {customDnsOpen && !dnsOffline && (
              <button
                type="submit"
                form="custom-dns-form"
                disabled={
                  !isCustomDnsValid ||
                  !isCustomDnsChanged ||
                  loading.dns ||
                  loading.all
                }
                className={`hn-btn-press inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-md px-3.5 text-xs font-semibold focus:outline-none focus:ring-2 focus:ring-[var(--hn-rust)]/40 disabled:cursor-not-allowed ${
                  isCustomDnsValid && isCustomDnsChanged
                    ? "hn-btn-primary"
                    : "hn-btn-disabled"
                }`}
              >
                {loading.dns && (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                )}
                <span>Apply</span>
              </button>
            )}
          </div>
        </div>
          </div>
        </div>
      )}

      {/* Sub-Tab 3: Hotspot */}
      {subTab === "hotspot" && (() => {
        const readiness = hotspotCaps?.readiness;
        const missing = readiness?.missingRequired ?? [];
        const warnings = readiness?.warnings ?? [];
        const adapters = hotspotCaps?.adapters ?? [];
        const upstream = hotspotCaps?.upstream;
        const services = hotspotCaps?.system?.services;
        const ufwState = hotspotCaps?.system?.ufwState ?? "unknown";
        const ufwServiceActive = Boolean(
          hotspotCaps?.system?.ufwServiceActive
        );
        const ufwLabel =
          ufwState === "enabled_in_config"
            ? "enabled (config)"
            : ufwState === "disabled"
            ? ufwServiceActive
              ? "disabled (unit active)"
              : "disabled"
            : "unknown";
        const clients = hotspotStatus?.clients ?? [];
        const activeBandLabel = hotspotStatus?.freqMhz
          ? hotspotStatus.freqMhz >= 4900
            ? "5 GHz"
            : "2.4 GHz"
          : null;

        let pillText = "Checking...";
        let pillClass = "hn-pill-muted";
        if (hotspotActive) {
          pillText = "Active";
          pillClass = "hn-pill-sage";
        } else if (readiness) {
          if (readiness.mode === "unsupported_hardware") {
            pillText = "Not supported";
            pillClass = "hn-pill-crimson";
          } else if (readiness.mode === "single_card_channel_blocked") {
            pillText = "2.4 GHz required";
            pillClass = "hn-pill-ochre";
          } else if (missing.length > 0) {
            pillText = "Needs packages";
            pillClass = "hn-pill-ochre";
          } else if (readiness.mode === "dual_adapter") {
            pillText = "Dual-adapter ready";
            pillClass = "hn-pill-sage";
          } else {
            pillText = "Ready";
            pillClass = "hn-pill-sage";
          }
        }

        return (
          <div className="hn-card p-5 transition-colors hover:border-[var(--hn-border-hard)]">
            <div className="flex flex-wrap items-start justify-between gap-4">
              <div className="flex items-start gap-3">
                <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-rust)]">
                  <Radio className="h-4 w-4" />
                </div>
                <div className="space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                      Wi-Fi Hotspot
                    </h3>
                    <span
                      className={`inline-flex items-center rounded-sm px-2 py-0.5 font-ledger text-xs font-semibold uppercase tracking-wide ${pillClass}`}
                    >
                      {pillText}
                    </span>
                    {!hotspotActive && (
                      <span
                        title="Your Ubuntu password will be requested to start or stop the hotspot"
                        className="inline-flex items-center gap-1 text-xs text-[var(--hn-walnut)]"
                      >
                        <span
                          className="h-1.5 w-1.5 rounded-full bg-[var(--hn-ochre-fill)]"
                          aria-hidden="true"
                        />
                        Asks for password
                      </span>
                    )}
                  </div>
                  <p className="text-xs leading-relaxed text-[var(--hn-secondary)]">
                    {hotspotActive
                      ? `Sharing as ${
                          hotspotStatus.ssid ?? "hotspot"
                        }${
                          hotspotStatus.channel
                            ? ` · Ch ${hotspotStatus.channel}`
                            : ""
                        }${activeBandLabel ? ` (${activeBandLabel})` : ""}.`
                      : readiness?.summary ??
                        "Checking wireless hardware and required packages..."}
                  </p>
                </div>
              </div>

              <div className="flex flex-wrap items-center gap-2">
                {hotspotActive && (
                  <>
                    <button
                      type="button"
                      onClick={() => setHotspotShowQr((prev) => !prev)}
                      className="hn-btn-press hn-btn-secondary inline-flex h-8 items-center gap-1.5 rounded-md px-3 text-xs font-semibold"
                    >
                      <QrCode className="h-3.5 w-3.5 text-[var(--hn-rust)]" />
                      <span>
                        {hotspotShowQr ? "Hide QR code" : "Show QR code"}
                      </span>
                    </button>

                    <button
                      type="button"
                      disabled={loading.hotspot || loading.all}
                      onClick={handleStopHotspot}
                      className="hn-btn-press hn-btn-danger inline-flex h-8 items-center justify-center gap-1.5 rounded-md px-3.5 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50"
                    >
                      {loading.hotspot && (
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      )}
                      <span>Stop Hotspot</span>
                    </button>
                  </>
                )}

                <button
                  type="button"
                  onClick={() => setHotspotDetailsOpen((prev) => !prev)}
                  className="hn-btn-press hn-btn-secondary inline-flex h-8 items-center gap-1.5 rounded-md px-3 text-xs font-semibold"
                >
                  <span>
                    {hotspotDetailsOpen ? "Hide details" : "Show details"}
                  </span>
                  {hotspotDetailsOpen ? (
                    <ChevronUp className="h-3.5 w-3.5" />
                  ) : (
                    <ChevronDown className="h-3.5 w-3.5" />
                  )}
                </button>
              </div>
            </div>

            {hotspotActive ? (
              <div className="mt-4 space-y-3 border-t border-[var(--hn-rule)] pt-4">
                {hotspotShowQr && (
                  <div className="hn-well p-4">
                    {activeHotspotPassphrase && hotspotStatus?.ssid ? (
                      <div className="flex flex-wrap items-center gap-4">
                        <div className="inline-block rounded-lg border-2 border-[var(--hn-border-hard)] bg-white p-3">
                          <QRCodeSVG
                            value={`WIFI:T:WPA;S:${escapeWifiQrField(
                              hotspotStatus.ssid
                            )};P:${escapeWifiQrField(
                              activeHotspotPassphrase
                            )};;`}
                            size={160}
                          />
                        </div>
                        <div className="space-y-1 text-xs">
                          <p className="text-sm font-semibold text-[var(--hn-ink)]">
                            Scan to join {hotspotStatus.ssid}
                          </p>
                          <p className="text-[var(--hn-secondary)]">
                            Point your phone camera at this code to connect
                            without typing the password.
                          </p>
                        </div>
                      </div>
                    ) : (
                      <p className="text-xs text-[var(--hn-secondary)]">
                        QR code is only shown for hotspots started with a
                        standard passphrase during this session (passwords are
                        not saved on disk).
                      </p>
                    )}
                  </div>
                )}

                <div className="hn-well p-3">
                  <div className="font-ledger mb-2 flex items-center justify-between text-xs font-semibold uppercase tracking-wider text-[var(--hn-walnut)]">
                    <span>Connected devices</span>
                    <span>{clients.length}</span>
                  </div>
                  {clients.length === 0 ? (
                    <p className="text-xs text-[var(--hn-walnut)]">
                      No devices connected yet.
                    </p>
                  ) : (
                    <ul className="space-y-1.5 text-xs">
                      {clients.map((client) => (
                        <li
                          key={client.mac}
                          className="flex flex-wrap items-center justify-between gap-2 text-[var(--hn-ink)]"
                        >
                          <span className="font-ledger">
                            {client.ip ?? "Assigning IP…"} · {client.mac}
                          </span>
                          <span className="font-ledger text-[var(--hn-secondary)]">
                            {client.signalDbm != null
                              ? `${client.signalDbm} dBm`
                              : "Signal unknown"}
                          </span>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
                <p className="text-xs text-[var(--hn-walnut)]">
                  If you switch upstream Wi-Fi, VPN, or DNS, stop and restart
                  the hotspot to refresh forwarding and DNS.
                </p>
              </div>
            ) : (
              <form
                onSubmit={handleStartHotspot}
                className="mt-4 space-y-3 border-t border-[var(--hn-rule)] pt-4"
              >
                <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
                  <label className="space-y-1">
                    <span className="block text-xs font-medium text-[var(--hn-secondary)]">
                      Network name (SSID)
                    </span>
                    <input
                      type="text"
                      maxLength={32}
                      value={hotspotSsid}
                      onChange={(e) => setHotspotSsid(e.target.value)}
                      placeholder="TuxTune-Hotspot"
                      autoComplete="off"
                      disabled={loading.hotspot}
                      className="hn-input font-ledger w-full px-3 py-1.5 text-xs disabled:cursor-not-allowed disabled:opacity-60"
                    />
                  </label>

                  <label className="space-y-1">
                    <span className="block text-xs font-medium text-[var(--hn-secondary)]">
                      Password
                    </span>
                    <div className="relative">
                      <input
                        type={hotspotShowPw ? "text" : "password"}
                        value={hotspotPassword}
                        onChange={(e) => setHotspotPassword(e.target.value)}
                        placeholder="8–63 characters"
                        autoComplete="new-password"
                        disabled={loading.hotspot}
                        className="hn-input font-ledger w-full px-3 py-1.5 pr-9 text-xs disabled:cursor-not-allowed disabled:opacity-60"
                      />
                      <button
                        type="button"
                        onClick={() => setHotspotShowPw((prev) => !prev)}
                        aria-label={
                          hotspotShowPw ? "Hide password" : "Show password"
                        }
                        className="absolute inset-y-0 right-0 flex items-center px-2.5 text-[var(--hn-walnut)] hover:text-[var(--hn-ink)]"
                      >
                        {hotspotShowPw ? (
                          <EyeOff className="h-3.5 w-3.5" />
                        ) : (
                          <Eye className="h-3.5 w-3.5" />
                        )}
                      </button>
                    </div>
                  </label>

                  {hotspotUpstreamOptions.length > 1 ? (
                    <label className="space-y-1">
                      <span className="block text-xs font-medium text-[var(--hn-secondary)]">
                        Share from
                      </span>
                      <select
                        value={selectedHotspotUpstream}
                        onChange={(e) => setHotspotUpstream(e.target.value)}
                        disabled={loading.hotspot}
                        className="hn-input font-ledger w-full px-3 py-1.5 text-xs disabled:cursor-not-allowed disabled:opacity-60"
                      >
                        {hotspotUpstreamOptions.map((iface) => (
                          <option key={iface} value={iface}>
                            {iface}
                          </option>
                        ))}
                      </select>
                    </label>
                  ) : (
                    <div className="flex flex-col justify-end pb-1.5 text-xs text-[var(--hn-secondary)]">
                      <span>
                        Share from:{" "}
                        <span className="font-ledger font-semibold text-[var(--hn-ink)]">
                          {selectedHotspotUpstream || "None detected"}
                        </span>
                      </span>
                    </div>
                  )}
                </div>

                <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
                  <div className="flex flex-wrap items-center gap-4 text-xs text-[var(--hn-secondary)]">
                    <label className="inline-flex cursor-pointer items-center gap-2">
                      <input
                        type="checkbox"
                        checked={hotspotIsolate}
                        onChange={(e) => setHotspotIsolate(e.target.checked)}
                        disabled={loading.hotspot}
                        className="h-3.5 w-3.5 rounded accent-[var(--hn-rust)]"
                      />
                      <span>Client isolation</span>
                    </label>

                    <label className="inline-flex cursor-pointer items-center gap-2">
                      <input
                        type="checkbox"
                        checked={hotspotAllowLan}
                        onChange={(e) => setHotspotAllowLan(e.target.checked)}
                        disabled={loading.hotspot}
                        className="h-3.5 w-3.5 rounded accent-[var(--hn-rust)]"
                      />
                      <span>Allow local LAN access</span>
                    </label>
                  </div>

                  <button
                    type="submit"
                    disabled={!canStartHotspot}
                    className={`hn-btn-press inline-flex h-8 items-center justify-center gap-1.5 rounded-md px-4 text-xs font-semibold focus:outline-none focus:ring-2 focus:ring-[var(--hn-rust)]/40 disabled:cursor-not-allowed ${
                      canStartHotspot ? "hn-btn-primary" : "hn-btn-disabled"
                    }`}
                  >
                    {loading.hotspot && (
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    )}
                    <span>Start Hotspot</span>
                  </button>
                </div>

                {!readiness?.readyToStart && readiness?.summary && (
                  <p className="hn-callout-ochre rounded-md px-3 py-1.5 text-xs font-medium">
                    Cannot start yet: {readiness.summary}
                  </p>
                )}
              </form>
            )}

            {warnings.length > 0 && !hotspotActive && (
              <ul className="hn-callout-ochre mt-3 space-y-1 rounded-md px-3 py-2.5 text-xs">
                {warnings.map((warning) => (
                  <li key={warning} className="leading-relaxed">
                    • {warning}
                  </li>
                ))}
              </ul>
            )}

            {hotspotDetailsOpen && hotspotCaps && (
              <div className="mt-4 space-y-3 border-t border-[var(--hn-rule)] pt-4 text-xs text-[var(--hn-secondary)]">
                <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
                  <div className="hn-well space-y-1.5 p-3">
                    <div className="font-ledger text-xs font-semibold uppercase tracking-wider text-[var(--hn-walnut)]">
                      Wireless Adapters
                    </div>
                    {adapters.length === 0 ? (
                      <p className="text-[var(--hn-walnut)]">
                        No Wi-Fi adapters found.
                      </p>
                    ) : (
                      <ul className="space-y-1.5">
                        {adapters.map((adapter) => {
                          const bandLabel = adapter.freqMhz
                            ? adapter.freqMhz >= 4900
                              ? "5 GHz"
                              : "2.4 GHz"
                            : "Disconnected";
                          const chLabel = adapter.channel
                            ? `Ch ${adapter.channel} (${bandLabel})`
                            : bandLabel;
                          return (
                            <li
                              key={`${adapter.phy}-${adapter.interface}`}
                              className="flex flex-wrap items-center justify-between gap-2 text-[var(--hn-ink)]"
                            >
                              <span className="font-ledger font-semibold">
                                {adapter.interface} ({adapter.phy})
                              </span>
                              <span className="font-ledger text-[var(--hn-secondary)]">
                                {adapter.supportsApSta
                                  ? "AP+STA"
                                  : adapter.supportsAp
                                  ? "AP only"
                                  : "No AP"}{" "}
                                · {chLabel}
                                {adapter.regDomain
                                  ? ` · ${adapter.regDomain}`
                                  : ""}
                              </span>
                            </li>
                          );
                        })}
                      </ul>
                    )}
                  </div>

                  <div className="hn-well space-y-1.5 p-3">
                    <div className="font-ledger text-xs font-semibold uppercase tracking-wider text-[var(--hn-walnut)]">
                      System &amp; Network
                    </div>
                    <div className="space-y-1 text-[var(--hn-ink)]">
                      <p>
                        <span className="text-[var(--hn-secondary)]">
                          Missing packages:
                        </span>{" "}
                        {missing.length > 0 ? missing.join(", ") : "None"}
                      </p>
                      <p>
                        <span className="text-[var(--hn-secondary)]">
                          Suggested subnet:
                        </span>{" "}
                        <span className="font-ledger">
                          {upstream?.suggestedSubnet ?? "None available"}
                        </span>
                      </p>
                      <p>
                        <span className="text-[var(--hn-secondary)]">
                          Services:
                        </span>{" "}
                        Docker: {services?.docker ?? "unknown"} · UFW: {ufwLabel}{" "}
                        · resolved: {services?.systemdResolved ?? "unknown"}
                      </p>
                      <p>
                        <span className="text-[var(--hn-secondary)]">
                          Upstream DNS:
                        </span>{" "}
                        <span className="font-ledger">
                          {upstream?.upstreamDns?.length
                            ? upstream.upstreamDns.join(", ")
                            : "None detected"}
                        </span>
                      </p>
                    </div>
                  </div>
                </div>

                <p className="text-xs text-[var(--hn-walnut)]">
                  {hotspotCaps.system?.firewallStateNote}
                </p>
              </div>
            )}
          </div>
        );
      })()}

      {/* Sub-Tab 1: Wi-Fi */}
      {subTab === "wifi" && (
        <div className="space-y-4">
          {/* Active Connection Strip */}
          <div className="hn-card flex flex-wrap items-center justify-between gap-3 border-l-4 border-l-[var(--hn-rust)] px-4 py-3">
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-4 gap-y-1.5 text-xs">
              <div className="flex items-center gap-2 text-sm font-semibold text-[var(--hn-ink)]">
                {activeNetDetails?.connected ? (
                  <Wifi className="h-4 w-4 text-[var(--hn-sage-text)]" />
                ) : (
                  <WifiOff className="h-4 w-4 text-[var(--hn-walnut)]" />
                )}
                <span className="truncate">
                  {activeNetDetails?.connected
                    ? activeNetDetails.connection ||
                      wifiState?.activeSsid ||
                      "Connected"
                    : "Not connected"}
                </span>
              </div>

              {activeNetDetails?.connected && (
                <>
                  <div>
                    <span className="font-ledger text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                      Interface{" "}
                    </span>
                    <span className="font-ledger font-medium text-[var(--hn-ink)]">
                      {activeNetDetails.device}
                    </span>
                  </div>
                  {activeNetDetails.cidr && (
                    <div>
                      <span className="font-ledger text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                        IPv4{" "}
                      </span>
                      <span className="font-ledger font-medium text-[var(--hn-ink)]">
                        {activeNetDetails.cidr}
                      </span>
                    </div>
                  )}
                  {activeNetDetails.gateway && (
                    <div>
                      <span className="font-ledger text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                        Gateway{" "}
                      </span>
                      <span className="font-ledger font-medium text-[var(--hn-ink)]">
                        {activeNetDetails.gateway}
                      </span>
                    </div>
                  )}
                  {activeNetDetails.dns?.length > 0 && (
                    <div className="min-w-0 truncate">
                      <span className="font-ledger text-[10.5px] uppercase tracking-wider text-[var(--hn-walnut)]">
                        DNS{" "}
                      </span>
                      <span className="font-ledger font-medium text-[var(--hn-ink)]">
                        {activeNetDetails.dns.join(", ")}
                      </span>
                    </div>
                  )}
                </>
              )}
            </div>

            {wifiState?.available && (
              <div className="flex shrink-0 items-center gap-2.5">
                <span className="text-xs font-medium text-[var(--hn-secondary)]">
                  Wi-Fi Radio
                </span>
                <button
                  type="button"
                  role="switch"
                  aria-checked={Boolean(wifiState.wifiEnabled)}
                  aria-label="Wi-Fi Radio"
                  disabled={loading.wifiRadio || wifiBusyKey !== null}
                  onClick={() => handleToggleWifiRadio(!wifiState.wifiEnabled)}
                  className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors focus:outline-none focus:ring-2 focus:ring-[var(--hn-rust)]/50 focus:ring-offset-2 focus:ring-offset-[var(--hn-card)] ${
                    wifiState.wifiEnabled
                      ? "border-[var(--hn-border-hard)] bg-[var(--hn-sage)]"
                      : "border-[var(--hn-border-hard)] bg-[var(--hn-switch-off)]"
                  } ${
                    loading.wifiRadio || wifiBusyKey !== null
                      ? "cursor-not-allowed opacity-60"
                      : "cursor-pointer"
                  }`}
                >
                  <span
                    className={`inline-flex h-3.5 w-3.5 transform items-center justify-center rounded-full bg-[var(--hn-switch-knob)] shadow-sm ring-1 ring-[var(--hn-border-hard)] transition-transform ${
                      wifiState.wifiEnabled
                        ? "translate-x-4.5"
                        : "translate-x-0.5"
                    }`}
                  >
                    {loading.wifiRadio && (
                      <Loader2 className="h-2.5 w-2.5 animate-spin text-[var(--hn-walnut)]" />
                    )}
                  </span>
                </button>
              </div>
            )}
          </div>

          {/* Wi-Fi Networks Manager (unprivileged nmcli) */}
          <section className="hn-card p-5 transition-colors hover:border-[var(--hn-border-hard)]">
            <div className="flex flex-wrap items-start justify-between gap-4">
              <div className="flex items-start gap-3">
                <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-inset)] text-[var(--hn-denim)]">
                  <Wifi className="h-4 w-4" />
                </div>
                <div className="space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <h3 className="text-sm font-semibold text-[var(--hn-ink)]">
                      Wi-Fi Networks
                    </h3>
                    {wifiState === null ? (
                      <span className="hn-pill-muted rounded-sm px-2 py-0.5 font-ledger text-xs font-semibold uppercase tracking-wide">
                        Checking...
                      </span>
                    ) : !wifiState.available ? (
                      <span className="hn-pill-muted rounded-sm px-2 py-0.5 font-ledger text-xs font-semibold uppercase tracking-wide">
                        Unavailable
                      </span>
                    ) : !wifiState.wifiEnabled ? (
                      <span className="hn-pill-ochre rounded-sm px-2 py-0.5 font-ledger text-xs font-semibold uppercase tracking-wide">
                        Radio Off
                      </span>
                    ) : wifiState.activeSsid ? (
                      <span className="hn-pill-sage rounded-sm px-2 py-0.5 font-ledger text-xs font-semibold">
                        {wifiState.activeSsid}
                      </span>
                    ) : (
                      <span className="hn-pill-muted rounded-sm px-2 py-0.5 font-ledger text-xs font-semibold uppercase tracking-wide">
                        Not connected
                      </span>
                    )}
                  </div>
                  <p className="text-xs leading-relaxed text-[var(--hn-secondary)]">
                    {wifiState?.available
                      ? `Scan, join, disconnect, or forget networks on ${wifiState.device}.`
                      : "Browse and connect to nearby wireless networks."}
                  </p>
                </div>
              </div>

              <button
                type="button"
                onClick={handleScanWifi}
                disabled={
                  loading.wifiList ||
                  wifiBusyKey !== null ||
                  wifiState?.available === false ||
                  wifiState?.wifiEnabled === false
                }
                className="hn-btn-press hn-btn-secondary inline-flex h-8 items-center gap-1.5 rounded-md px-3 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50"
              >
                <RefreshCw
                  className={`h-3.5 w-3.5 text-[var(--hn-rust)] ${
                    loading.wifiList ? "animate-spin" : ""
                  }`}
                />
                <span>Scan</span>
              </button>
            </div>

            {wifiState?.available && wifiState.wifiEnabled && (
              <div className="mt-4 flex flex-wrap items-center justify-between gap-2 border-t border-[var(--hn-rule)] pt-4">
                <div className="relative min-w-[12rem] flex-1">
                  <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--hn-walnut)]" />
                  <input
                    type="text"
                    value={wifiSearch}
                    onChange={(e) => setWifiSearch(e.target.value)}
                    placeholder="Filter networks by name…"
                    autoComplete="off"
                    className="hn-input w-full py-1.5 pl-8 pr-3 text-xs"
                  />
                </div>

                <div
                  role="group"
                  aria-label="Filter Wi-Fi networks"
                  className="inline-flex items-center rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-well)] p-0.5 text-xs"
                >
                  {[
                    { id: "all", label: "All" },
                    { id: "saved", label: "Saved" },
                  ].map(({ id, label }) => {
                    const active = wifiFilter === id;
                    return (
                      <button
                        key={id}
                        type="button"
                        aria-pressed={active}
                        onClick={() => setWifiFilter(id)}
                        className={`rounded-sm px-2.5 py-1 font-medium transition-colors ${
                          active
                            ? "bg-[var(--hn-card)] text-[var(--hn-ink)] shadow-[var(--hn-btn-shadow)]"
                            : "text-[var(--hn-walnut)] hover:text-[var(--hn-ink)]"
                        }`}
                      >
                        {label}
                      </button>
                    );
                  })}
                </div>
              </div>
            )}

            <div className="mt-3 space-y-3">
              {wifiState === null ? (
                <p className="border-t border-[var(--hn-rule)] pt-4 text-xs text-[var(--hn-walnut)]">
                  Checking wireless networks…
                </p>
              ) : !wifiState.available ? (
                <div className="hn-well flex items-center gap-2.5 px-4 py-5 text-xs text-[var(--hn-walnut)]">
                  <WifiOff className="h-4 w-4 shrink-0" />
                  <span>No Wi-Fi adapter detected.</span>
                </div>
              ) : !wifiState.wifiEnabled ? (
                <div className="hn-well flex items-center justify-between gap-3 px-4 py-5 text-xs text-[var(--hn-secondary)]">
                  <span>Wi-Fi radio is turned off.</span>
                  <button
                    type="button"
                    disabled={loading.wifiRadio}
                    onClick={() => handleToggleWifiRadio(true)}
                    className="hn-btn-press hn-btn-primary inline-flex h-8 items-center rounded-md px-3 text-xs font-semibold"
                  >
                    Turn on Wi-Fi
                  </button>
                </div>
              ) : filteredWifiNetworks.length === 0 ? (
                <p className="hn-well px-4 py-5 text-center text-xs text-[var(--hn-walnut)]">
                  {wifiSearch.trim() || wifiFilter === "saved"
                    ? "No networks match your filter."
                    : "No wireless networks found. Click Scan to search again."}
                </p>
              ) : (
                <div className="max-h-96 divide-y divide-[var(--hn-rule)] overflow-y-auto rounded-md border border-[var(--hn-border-soft)] bg-[var(--hn-well)]">
                  {filteredWifiNetworks.map((net) => {
                    const isSecured = Boolean(
                      net.security && net.security !== "--"
                    );
                    const isRowBusy =
                      wifiBusyKey === `connect:${net.ssid}` ||
                      wifiBusyKey === `forget:${net.ssid}` ||
                      wifiBusyKey === `auto:${net.ssid}` ||
                      (net.active && wifiBusyKey === "disconnect");
                    const promptOpen = wifiJoinSsid === net.ssid;
                    const bandLabel = formatBandPill(net.freqMhz);

                    return (
                      <div
                        key={net.ssid}
                        className="space-y-2.5 px-3.5 py-2.5 text-xs"
                      >
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex min-w-0 flex-1 items-center gap-2.5">
                            <span
                              className="font-ledger flex w-14 shrink-0 items-center gap-1 text-[var(--hn-secondary)]"
                              title={`Signal strength: ${net.signal}%`}
                            >
                              <Wifi
                                className={`h-3.5 w-3.5 shrink-0 ${
                                  net.active
                                    ? "text-[var(--hn-sage-text)]"
                                    : "text-[var(--hn-walnut)]"
                                }`}
                              />
                              <span>{net.signal}%</span>
                            </span>

                            <div className="min-w-0 flex-1">
                              <div className="flex flex-wrap items-center gap-1.5">
                                <span className="truncate font-semibold text-[var(--hn-ink)]">
                                  {net.ssid}
                                </span>
                                {net.active && (
                                  <span className="hn-pill-sage rounded-sm px-1.5 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide">
                                    Connected
                                  </span>
                                )}
                                {!net.active && net.saved && (
                                  <span className="hn-pill-denim rounded-sm px-1.5 py-0.5 font-ledger text-[10px] font-semibold uppercase tracking-wide">
                                    Saved
                                  </span>
                                )}
                                {bandLabel && (
                                  <span className="hn-pill-muted rounded-sm px-1.5 py-0.5 font-ledger text-[10px] font-medium">
                                    {bandLabel}
                                  </span>
                                )}
                              </div>
                              <div className="mt-0.5 flex flex-wrap items-center gap-3 text-xs text-[var(--hn-walnut)]">
                                <span className="inline-flex items-center gap-1">
                                  {isSecured ? (
                                    <Lock className="h-3 w-3 shrink-0" />
                                  ) : (
                                    <Unlock className="h-3 w-3 shrink-0" />
                                  )}
                                  <span>
                                    {isSecured ? net.security : "Open"}
                                  </span>
                                </span>

                                {net.saved && (
                                  <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-[var(--hn-secondary)]">
                                    <input
                                      type="checkbox"
                                      checked={Boolean(net.autoconnect)}
                                      disabled={isRowBusy}
                                      onChange={(e) =>
                                        handleToggleAutoconnect(
                                          net.ssid,
                                          e.target.checked
                                        )
                                      }
                                      className="h-3 w-3 rounded accent-[var(--hn-rust)] disabled:opacity-40"
                                    />
                                    <span>Auto-connect</span>
                                  </label>
                                )}
                              </div>
                            </div>
                          </div>

                          <div className="flex shrink-0 items-center gap-1.5">
                            {net.active ? (
                              <>
                                <button
                                  type="button"
                                  disabled={isRowBusy || wifiBusyKey !== null}
                                  onClick={handleDisconnectWifi}
                                  className="hn-btn-press hn-btn-secondary inline-flex h-7 items-center gap-1 rounded px-2.5 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50"
                                >
                                  {wifiBusyKey === "disconnect" && (
                                    <Loader2 className="h-3 w-3 animate-spin" />
                                  )}
                                  <span>Disconnect</span>
                                </button>
                                {net.saved && (
                                  <button
                                    type="button"
                                    disabled={isRowBusy || wifiBusyKey !== null}
                                    onClick={() => handleForgetWifi(net.ssid)}
                                    title="Forget saved network"
                                    className="inline-flex h-7 items-center gap-1 rounded border border-transparent px-2 text-xs text-[var(--hn-walnut)] transition-colors hover:border-[var(--hn-crimson-border)] hover:bg-[var(--hn-crimson-soft)] hover:text-[var(--hn-crimson-text)] disabled:opacity-50"
                                  >
                                    <Trash2 className="h-3 w-3" />
                                    <span>Forget</span>
                                  </button>
                                )}
                              </>
                            ) : net.saved ? (
                              <>
                                <button
                                  type="button"
                                  disabled={isRowBusy || wifiBusyKey !== null}
                                  onClick={() => {
                                    setWifiJoinHint(null);
                                    handleConnectWifi(net.ssid, null, false);
                                  }}
                                  className="hn-btn-press hn-btn-primary inline-flex h-7 items-center gap-1 rounded px-2.5 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50"
                                >
                                  {wifiBusyKey === `connect:${net.ssid}` && (
                                    <Loader2 className="h-3 w-3 animate-spin" />
                                  )}
                                  <span>Connect</span>
                                </button>
                                <button
                                  type="button"
                                  disabled={isRowBusy || wifiBusyKey !== null}
                                  onClick={() => handleForgetWifi(net.ssid)}
                                  title="Forget saved network"
                                  className="inline-flex h-7 items-center gap-1 rounded border border-transparent px-2 text-xs text-[var(--hn-walnut)] transition-colors hover:border-[var(--hn-crimson-border)] hover:bg-[var(--hn-crimson-soft)] hover:text-[var(--hn-crimson-text)] disabled:opacity-50"
                                >
                                  <Trash2 className="h-3 w-3" />
                                  <span>Forget</span>
                                </button>
                              </>
                            ) : isSecured ? (
                              !promptOpen && (
                                <button
                                  type="button"
                                  disabled={isRowBusy || wifiBusyKey !== null}
                                  onClick={() => {
                                    setWifiJoinHint(null);
                                    setWifiJoinSsid(net.ssid);
                                    setWifiJoinPassword("");
                                    setWifiJoinShowPw(false);
                                  }}
                                  className="hn-btn-press hn-btn-secondary inline-flex h-7 items-center gap-1 rounded px-2.5 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50"
                                >
                                  <span>Connect</span>
                                </button>
                              )
                            ) : (
                              <button
                                type="button"
                                disabled={isRowBusy || wifiBusyKey !== null}
                                onClick={() =>
                                  handleConnectWifi(net.ssid, null, false)
                                }
                                className="hn-btn-press hn-btn-primary inline-flex h-7 items-center gap-1 rounded px-2.5 text-xs font-semibold disabled:cursor-not-allowed disabled:opacity-50"
                              >
                                {wifiBusyKey === `connect:${net.ssid}` && (
                                  <Loader2 className="h-3 w-3 animate-spin" />
                                )}
                                <span>Connect</span>
                              </button>
                            )}
                          </div>
                        </div>

                        {promptOpen && (
                          <div className="space-y-2 border-t border-dotted border-[var(--hn-rule)] pt-2">
                            {wifiJoinHint && (
                              <p className="hn-callout-ochre rounded px-2.5 py-1.5 text-xs">
                                {wifiJoinHint}
                              </p>
                            )}
                            <form
                              onSubmit={(e) => {
                                e.preventDefault();
                                handleConnectWifi(
                                  net.ssid,
                                  wifiJoinPassword,
                                  false
                                );
                              }}
                              className="flex flex-wrap items-center gap-2"
                            >
                              <div className="relative min-w-[12rem] flex-1">
                                <input
                                  type={wifiJoinShowPw ? "text" : "password"}
                                  value={wifiJoinPassword}
                                  onChange={(e) =>
                                    setWifiJoinPassword(e.target.value)
                                  }
                                  placeholder="Enter Wi-Fi password"
                                  autoComplete="new-password"
                                  disabled={isRowBusy}
                                  className="hn-input font-ledger w-full px-3 py-1.5 pr-9 text-xs disabled:opacity-60"
                                />
                                <button
                                  type="button"
                                  onClick={() => setWifiJoinShowPw((p) => !p)}
                                  aria-label={
                                    wifiJoinShowPw
                                      ? "Hide password"
                                      : "Show password"
                                  }
                                  className="absolute inset-y-0 right-0 flex items-center px-2.5 text-[var(--hn-walnut)] hover:text-[var(--hn-ink)]"
                                >
                                  {wifiJoinShowPw ? (
                                    <EyeOff className="h-3.5 w-3.5" />
                                  ) : (
                                    <Eye className="h-3.5 w-3.5" />
                                  )}
                                </button>
                              </div>

                              <button
                                type="submit"
                                disabled={
                                  wifiJoinPassword.length < 8 || isRowBusy
                                }
                                className={`hn-btn-press inline-flex h-8 items-center gap-1.5 rounded-md px-3 text-xs font-semibold disabled:cursor-not-allowed ${
                                  wifiJoinPassword.length >= 8 && !isRowBusy
                                    ? "hn-btn-primary"
                                    : "hn-btn-disabled"
                                }`}
                              >
                                {isRowBusy && (
                                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                                )}
                                <span>Join</span>
                              </button>

                              <button
                                type="button"
                                onClick={() => {
                                  setWifiJoinSsid(null);
                                  setWifiJoinPassword("");
                                  setWifiJoinShowPw(false);
                                  setWifiJoinHint(null);
                                }}
                                className="hn-btn-press hn-btn-secondary inline-flex h-8 items-center rounded-md px-3 text-xs font-semibold"
                              >
                                Cancel
                              </button>
                            </form>
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}

              {wifiState?.available && wifiState.wifiEnabled && (
                <div className="border-t border-[var(--hn-rule)] pt-3">
                  <button
                    type="button"
                    onClick={() => setWifiHiddenOpen((prev) => !prev)}
                    className="inline-flex items-center gap-1.5 text-xs font-semibold text-[var(--hn-secondary)] transition-colors hover:text-[var(--hn-ink)]"
                  >
                    <Plus className="h-3.5 w-3.5 text-[var(--hn-rust)]" />
                    <span>Join hidden network</span>
                    {wifiHiddenOpen ? (
                      <ChevronUp className="h-3.5 w-3.5" />
                    ) : (
                      <ChevronDown className="h-3.5 w-3.5" />
                    )}
                  </button>

                  {wifiHiddenOpen && (
                    <form
                      onSubmit={(e) => {
                        e.preventDefault();
                        if (!wifiHiddenSsid.trim()) return;
                        handleConnectWifi(
                          wifiHiddenSsid.trim(),
                          wifiHiddenPassword || null,
                          true
                        );
                      }}
                      className="mt-3 grid grid-cols-1 gap-2.5 sm:grid-cols-[1fr_1fr_auto]"
                    >
                      <input
                        type="text"
                        maxLength={32}
                        value={wifiHiddenSsid}
                        onChange={(e) => setWifiHiddenSsid(e.target.value)}
                        placeholder="Hidden network name (SSID)"
                        autoComplete="off"
                        disabled={wifiBusyKey !== null}
                        className="hn-input font-ledger px-3 py-1.5 text-xs disabled:opacity-60"
                      />
                      <div className="relative">
                        <input
                          type={wifiHiddenShowPw ? "text" : "password"}
                          value={wifiHiddenPassword}
                          onChange={(e) =>
                            setWifiHiddenPassword(e.target.value)
                          }
                          placeholder="Password (optional)"
                          autoComplete="new-password"
                          disabled={wifiBusyKey !== null}
                          className="hn-input font-ledger w-full px-3 py-1.5 pr-9 text-xs disabled:opacity-60"
                        />
                        <button
                          type="button"
                          onClick={() => setWifiHiddenShowPw((p) => !p)}
                          aria-label={
                            wifiHiddenShowPw ? "Hide password" : "Show password"
                          }
                          className="absolute inset-y-0 right-0 flex items-center px-2.5 text-[var(--hn-walnut)] hover:text-[var(--hn-ink)]"
                        >
                          {wifiHiddenShowPw ? (
                            <EyeOff className="h-3.5 w-3.5" />
                          ) : (
                            <Eye className="h-3.5 w-3.5" />
                          )}
                        </button>
                      </div>
                      <button
                        type="submit"
                        disabled={
                          !wifiHiddenSsid.trim() ||
                          (wifiHiddenPassword.length > 0 &&
                            wifiHiddenPassword.length < 8) ||
                          wifiBusyKey !== null
                        }
                        className={`hn-btn-press inline-flex h-8 items-center justify-center gap-1.5 rounded-md px-3.5 text-xs font-semibold disabled:cursor-not-allowed ${
                          wifiHiddenSsid.trim() &&
                          (wifiHiddenPassword.length === 0 ||
                            wifiHiddenPassword.length >= 8) &&
                          wifiBusyKey === null
                            ? "hn-btn-primary"
                            : "hn-btn-disabled"
                        }`}
                      >
                        {wifiBusyKey === `connect:${wifiHiddenSsid.trim()}` && (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" />
                        )}
                        <span>Join</span>
                      </button>
                    </form>
                  )}
                </div>
              )}
            </div>
          </section>
        </div>
      )}
    </div>
  );
}
