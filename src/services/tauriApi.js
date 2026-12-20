import { invoke } from "@tauri-apps/api/core";

export function getTcpBbrStatus() {
  return invoke("get_tcp_bbr_status");
}

export function setTcpBbr(enabled) {
  return invoke("set_tcp_bbr", { enabled });
}

export function getProxyMode() {
  return invoke("get_proxy_mode");
}

export function setProxyMode(mode) {
  return invoke("set_proxy_mode", { mode });
}

export async function getProxyConfig() {
  const raw = await invoke("get_proxy_config");
  const parsed = JSON.parse(raw);
  return {
    host: parsed.host ?? "",
    port: parsed.port ?? 0,
    ignoreHosts: Array.isArray(parsed.ignoreHosts) ? parsed.ignoreHosts : [],
  };
}

export function setProxyConfig(host, port, ignoreHosts = []) {
  return invoke("set_proxy_config", { host, port, ignoreHosts });
}

export function testProxyConnection(host, port) {
  return invoke("test_proxy_connection", { host, port });
}

export async function getCliProxyStatus() {
  const raw = await invoke("get_cli_proxy_status");
  const parsed = JSON.parse(raw);
  return {
    aptEnabled: Boolean(parsed.aptEnabled),
    terminalEnabled: Boolean(parsed.terminalEnabled),
  };
}

export function setCliProxy(enabled, host, port, ignoreHosts = []) {
  return invoke("set_cli_proxy", { enabled, host, port, ignoreHosts });
}

export async function getDnsProfile() {
  const raw = await invoke("get_dns_profile");
  const parsed = JSON.parse(raw);
  return {
    profile: parsed.profile ?? "none",
    connection: parsed.connection ?? "",
    dns: parsed.dns ?? "",
  };
}

export function setDnsProfile(profile) {
  return invoke("set_dns_profile", { profile });
}

export function setCustomDns(primary, secondary = "") {
  return invoke("set_custom_dns", { primary, secondary });
}

export function flushDnsCache() {
  return invoke("flush_dns_cache");
}

export function getWifiPowersave() {
  return invoke("get_wifi_powersave");
}

export function setWifiPowersave(enabled) {
  return invoke("set_wifi_powersave", { enabled });
}

export async function getHotspotCapabilities() {
  const raw = await invoke("get_hotspot_capabilities");
  return JSON.parse(raw);
}

export function startHotspot(params) {
  return invoke("start_hotspot", params);
}

export function stopHotspot() {
  return invoke("stop_hotspot");
}

export async function getHotspotStatus() {
  const raw = await invoke("get_hotspot_status");
  return JSON.parse(raw);
}

export async function getPowerCapabilities() {
  const raw = await invoke("get_power_capabilities");
  return JSON.parse(raw);
}

export async function getPowerTelemetry(includeNvidia = false) {
  const raw = await invoke("get_power_telemetry", { includeNvidia });
  return JSON.parse(raw);
}

export function setPowerProfile(profile) {
  return invoke("set_power_profile", { profile });
}

export function setBatteryChargeLimit(battery, start, end) {
  return invoke("set_battery_charge_limit", {
    battery,
    start: start ?? null,
    end,
  });
}

export function setConservationMode(enabled) {
  return invoke("set_conservation_mode", { enabled });
}

export function setCpuBoost(enabled) {
  return invoke("set_cpu_boost", { enabled });
}

export function setGpuMode(mode) {
  return invoke("set_gpu_mode", { mode });
}

export async function getDashboardOverview() {
  const raw = await invoke("get_dashboard_overview");
  return JSON.parse(raw);
}

export async function getDashboardTelemetry() {
  const raw = await invoke("get_dashboard_telemetry");
  return JSON.parse(raw);
}

export async function getSnapshotPreview() {
  const raw = await invoke("get_snapshot_preview");
  return JSON.parse(raw);
}

export async function exportSnapshot() {
  const raw = await invoke("export_snapshot");
  return JSON.parse(raw);
}

export async function importSnapshotPreview() {
  const raw = await invoke("import_snapshot_preview");
  return JSON.parse(raw);
}

export async function applySnapshot(snapshotJson, selectedKeys) {
  const raw = await invoke("apply_snapshot", { snapshotJson, selectedKeys });
  return JSON.parse(raw);
}

export async function listWifiNetworks(rescan = false) {
  const raw = await invoke("list_wifi_networks", { rescan });
  return JSON.parse(raw);
}

export async function connectWifiNetwork(
  ssid,
  password = null,
  hidden = false
) {
  const raw = await invoke("connect_wifi_network", {
    ssid,
    password: password || null,
    hidden,
  });
  return JSON.parse(raw);
}

export async function disconnectWifiNetwork(device = null) {
  const raw = await invoke("disconnect_wifi_network", { device });
  return JSON.parse(raw);
}

export async function forgetWifiNetwork(ssid) {
  const raw = await invoke("forget_wifi_network", { ssid });
  return JSON.parse(raw);
}

export async function setWifiRadio(enabled) {
  const raw = await invoke("set_wifi_radio", { enabled });
  return JSON.parse(raw);
}

export async function setWifiAutoconnect(ssid, enabled) {
  const raw = await invoke("set_wifi_autoconnect", { ssid, enabled });
  return JSON.parse(raw);
}

export async function getActiveNetworkDetails() {
  const raw = await invoke("get_active_network_details");
  return JSON.parse(raw);
}
