use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpStream, ToSocketAddrs};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SYSTEM_BIN_DIRS: &[&str] = &["/usr/sbin", "/usr/bin", "/sbin", "/bin"];
const WIFI_POWERSAVE_CONF: &str = "/etc/NetworkManager/conf.d/zz-tuxtune-wifi-powersave.conf";
const LEGACY_WIFI_POWERSAVE_CONF: &str = "/etc/NetworkManager/conf.d/default-wifi-powersave-on.conf";
const APT_PROXY_CONF: &str = "/etc/apt/apt.conf.d/99-tuxtune-proxy.conf";
const BASHRC_MARKER_START: &str = "# >>> TuxTune Proxy >>>";
const BASHRC_MARKER_END: &str = "# <<< TuxTune Proxy <<<";

static PKEXEC_LOCK: Mutex<()> = Mutex::new(());

fn resolve_bin(name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name.contains('/') || name.contains("..") {
        return Err(format!("Invalid system binary name: '{name}'"));
    }

    for dir in SYSTEM_BIN_DIRS {
        let candidate = Path::new(dir).join(name);
        let Ok(meta) = fs::metadata(&candidate) else {
            continue;
        };
        if meta.is_file()
            && meta.uid() == 0
            && (meta.mode() & 0o111) != 0
            && (meta.mode() & 0o022) == 0
        {
            return Ok(candidate);
        }
    }

    Err(format!(
        "Required system tool '{name}' was not found in trusted system directories."
    ))
}

fn acquire_pkexec_lock() -> Result<MutexGuard<'static, ()>, String> {
    match PKEXEC_LOCK.try_lock() {
        Ok(guard) => Ok(guard),
        Err(TryLockError::Poisoned(poisoned)) => Ok(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => Err(
            "Another administrator action is already in progress. Please finish or cancel it first."
                .to_string(),
        ),
    }
}

fn run_output(result: io::Result<Output>, context: &str) -> Result<String, String> {
    let output = result.map_err(|err| format!("{context}: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if output.status.success() {
        Ok(stdout)
    } else if !stderr.is_empty() {
        Err(stderr)
    } else if !stdout.is_empty() {
        Err(stdout)
    } else {
        Err(format!("{context} failed with status {}", output.status))
    }
}

fn run_pkexec_output(result: io::Result<Output>, context: &str) -> Result<String, String> {
    let output = result.map_err(|err| format!("{context}: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if output.status.success() {
        return Ok(stdout);
    }

    match output.status.code() {
        Some(126) => Err("Authentication cancelled".to_string()),
        Some(127) => {
            Err("Not authorized (or administrator tool could not be launched)".to_string())
        }
        _ if !stderr.is_empty() => Err(stderr),
        _ if !stdout.is_empty() => Err(stdout),
        _ => Err(format!("{context} failed with status {}", output.status)),
    }
}

fn is_valid_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone, PartialEq)]
struct ActiveConnection {
    name: String,
    uuid: String,
    conn_type: String,
    device: String,
}

fn is_virtual_network_interface(conn_type: &str, device: &str) -> bool {
    let t = conn_type.trim().to_ascii_lowercase();
    if matches!(
        t.as_str(),
        "loopback" | "bridge" | "tun" | "tap" | "veth" | "bond" | "dummy" | "wireguard"
    ) {
        return true;
    }
    let d = device.trim();
    d == "lo"
        || d.starts_with("docker")
        || d.starts_with("br-")
        || d.starts_with("veth")
        || d.starts_with("virbr")
        || d.starts_with("tun")
        || d.starts_with("tap")
}

fn select_active_connection(
    nmcli_output: &str,
    default_iface: Option<&str>,
) -> Option<ActiveConnection> {
    let mut default_physical: Option<ActiveConnection> = None;
    let mut any_physical: Option<ActiveConnection> = None;
    let mut other_non_virtual: Option<ActiveConnection> = None;

    for line in nmcli_output.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        let fields = split_nmcli_terse_line(trimmed);
        if fields.len() < 4 {
            continue;
        }
        let name = fields[0].trim();
        let uuid = fields[1].trim();
        let conn_type = fields[2].trim();
        let device = fields[3].trim();
        if !is_valid_uuid(uuid) || is_virtual_network_interface(conn_type, device) {
            continue;
        }
        let conn = ActiveConnection {
            name: name.to_string(),
            uuid: uuid.to_string(),
            conn_type: conn_type.to_string(),
            device: device.to_string(),
        };
        let is_physical = conn_type == "802-11-wireless" || conn_type == "802-3-ethernet";
        if is_physical {
            if let Some(def) = default_iface {
                if device == def {
                    default_physical = Some(conn);
                    break;
                }
            }
            if any_physical.is_none() {
                any_physical = Some(conn);
            }
        } else if other_non_virtual.is_none() {
            other_non_virtual = Some(conn);
        }
    }

    default_physical.or(any_physical).or(other_non_virtual)
}

fn read_wifi_profile_ssid(uuid: &str) -> Option<String> {
    if !is_valid_uuid(uuid) {
        return None;
    }
    let out = run_readonly_stdout(
        "nmcli",
        &[
            "-t",
            "-e",
            "yes",
            "-f",
            "802-11-wireless.ssid",
            "connection",
            "show",
            "uuid",
            uuid,
        ],
    )?;
    for line in out.lines() {
        let fields = split_nmcli_terse_line(line.trim_end_matches('\r'));
        if fields.len() >= 2 && fields[0].trim() == "802-11-wireless.ssid" {
            let ssid = fields[1..].join(":");
            let trimmed = ssid.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn get_active_connection() -> Result<ActiveConnection, String> {
    let default_iface = run_readonly_stdout("ip", &["-4", "route", "show"])
        .as_deref()
        .and_then(parse_default_route_iface);
    let nmcli = resolve_bin("nmcli")?;
    let output = run_output(
        Command::new(nmcli)
            .env("LC_ALL", "C")
            .arg("-t")
            .arg("-e")
            .arg("yes")
            .arg("-f")
            .arg("NAME,UUID,TYPE,DEVICE")
            .arg("connection")
            .arg("show")
            .arg("--active")
            .output(),
        "nmcli connection show --active",
    )?;

    select_active_connection(&output, default_iface.as_deref())
        .ok_or_else(|| "No active NetworkManager connection found.".to_string())
}

#[tauri::command]
pub async fn get_tcp_bbr_status() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_tcp_bbr_status_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_tcp_bbr_status_impl() -> Result<String, String> {
    let sysctl = resolve_bin("sysctl")?;
    run_output(
        Command::new(sysctl)
            .arg("-n")
            .arg("net.ipv4.tcp_congestion_control")
            .output(),
        "sysctl -n net.ipv4.tcp_congestion_control",
    )
}

#[tauri::command]
pub async fn set_tcp_bbr(enabled: bool) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_tcp_bbr_impl(enabled))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_tcp_bbr_impl(enabled: bool) -> Result<String, String> {
    // Rollback: pkexec sh -c "rm -f /etc/sysctl.d/99-tuxtune-bbr.conf && sysctl -w net.ipv4.tcp_congestion_control=cubic"
    // Strictly hardcoded POSIX dash-compatible scripts with zero user-supplied input interpolated.
    let _guard = acquire_pkexec_lock()?;
    let pkexec = resolve_bin("pkexec")?;
    let sh = resolve_bin("sh")?;

    let (script, label) = if enabled {
        (
            concat!(
                "set -eu\n",
                "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
                "LC_ALL=C\n",
                "export PATH LC_ALL\n",
                "unset IFS\n",
                "tmp=\"\"\n",
                "cleanup() {\n",
                "  rc=$?\n",
                "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
                "  exit \"$rc\"\n",
                "}\n",
                "trap cleanup EXIT\n",
                "trap 'exit 129' HUP\n",
                "trap 'exit 130' INT\n",
                "trap 'exit 143' TERM\n",
                "for tool in modprobe sysctl mktemp chmod sync mv rm; do\n",
                "  command -v \"$tool\" >/dev/null 2>&1 || exit 2\n",
                "done\n",
                "modprobe tcp_bbr\n",
                "conf=\"/etc/sysctl.d/99-tuxtune-bbr.conf\"\n",
                "tmp=\"$(mktemp /etc/sysctl.d/.tuxtune.XXXXXX)\"\n",
                "printf 'net.core.default_qdisc=fq\\nnet.ipv4.tcp_congestion_control=bbr\\n' > \"$tmp\"\n",
                "chmod 0644 \"$tmp\"\n",
                "sync \"$tmp\"\n",
                "mv -f \"$tmp\" \"$conf\"\n",
                "tmp=\"\"\n",
                "sysctl -p \"$conf\"\n",
            ),
            "pkexec (enable BBR)",
        )
    } else {
        (
            concat!(
                "set -eu\n",
                "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
                "LC_ALL=C\n",
                "export PATH LC_ALL\n",
                "unset IFS\n",
                "tmp=\"\"\n",
                "cleanup() {\n",
                "  rc=$?\n",
                "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
                "  exit \"$rc\"\n",
                "}\n",
                "trap cleanup EXIT\n",
                "trap 'exit 129' HUP\n",
                "trap 'exit 130' INT\n",
                "trap 'exit 143' TERM\n",
                "for tool in rm sysctl; do\n",
                "  command -v \"$tool\" >/dev/null 2>&1 || exit 2\n",
                "done\n",
                "rm -f /etc/sysctl.d/99-tuxtune-bbr.conf\n",
                "sysctl -w net.ipv4.tcp_congestion_control=cubic\n",
            ),
            "pkexec (disable BBR)",
        )
    };

    let output = run_pkexec_output(
        Command::new(pkexec)
            .arg(sh)
            .arg("-c")
            .arg(script)
            .output(),
        label,
    )?;

    if output.is_empty() {
        Ok(if enabled { "bbr" } else { "cubic" }.to_string())
    } else {
        Ok(output)
    }
}

#[tauri::command]
pub async fn get_proxy_mode() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_proxy_mode_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_proxy_mode_impl() -> Result<String, String> {
    let gsettings = resolve_bin("gsettings")?;
    let raw = run_output(
        Command::new(gsettings)
            .arg("get")
            .arg("org.gnome.system.proxy")
            .arg("mode")
            .output(),
        "gsettings get org.gnome.system.proxy mode",
    )?;

    Ok(raw.trim().trim_matches('\'').to_string())
}

#[tauri::command]
pub async fn set_proxy_mode(mode: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_proxy_mode_impl(mode))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_proxy_mode_impl(mode: String) -> Result<String, String> {
    let validated = match mode.as_str() {
        "none" | "manual" => mode.as_str(),
        _ => return Err(format!("Invalid proxy mode '{mode}'. Allowed: none, manual.")),
    };

    let gsettings = resolve_bin("gsettings")?;
    let output = run_output(
        Command::new(gsettings)
            .arg("set")
            .arg("org.gnome.system.proxy")
            .arg("mode")
            .arg(validated)
            .output(),
        &format!("gsettings set org.gnome.system.proxy mode {validated}"),
    )?;

    if output.is_empty() {
        Ok(validated.to_string())
    } else {
        Ok(output)
    }
}

fn read_gsettings_string(schema: &str, key: &str) -> Result<String, String> {
    let gsettings = resolve_bin("gsettings")?;
    let raw = run_output(
        Command::new(gsettings)
            .arg("get")
            .arg(schema)
            .arg(key)
            .output(),
        &format!("gsettings get {schema} {key}"),
    )?;
    Ok(raw.trim().trim_matches('\'').to_string())
}

fn read_gsettings_port(schema: &str, key: &str) -> Result<u16, String> {
    let raw = read_gsettings_string(schema, key)?;
    raw.parse::<u16>()
        .map_err(|err| format!("Invalid port value '{raw}' from {schema} {key}: {err}"))
}

fn set_gsettings_value(schema: &str, key: &str, value: &str) -> Result<(), String> {
    let gsettings = resolve_bin("gsettings")?;
    run_output(
        Command::new(gsettings)
            .arg("set")
            .arg(schema)
            .arg(key)
            .arg(value)
            .output(),
        &format!("gsettings set {schema} {key} {value}"),
    )?;
    Ok(())
}

fn parse_gsettings_string_array(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    let without_type = trimmed
        .strip_prefix("@as")
        .map(str::trim)
        .unwrap_or(trimmed);
    let inner = without_type
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(without_type)
        .trim();

    if inner.is_empty() {
        return Vec::new();
    }

    inner
        .split(',')
        .map(|item| item.trim().trim_matches('\'').trim_matches('"').trim())
        .filter(|item| !item.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn validate_ignore_hosts(entries: &[String]) -> Result<Vec<String>, String> {
    let mut validated = Vec::new();
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('-')
            || trimmed.len() > 253
            || !trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '*' | '/'))
        {
            return Err(format!(
                "Invalid bypass address '{trimmed}'. Use hostnames, IPs, CIDRs, or wildcards without spaces or quotes."
            ));
        }
        validated.push(trimmed.to_string());
    }
    Ok(validated)
}

#[tauri::command]
pub async fn get_proxy_config() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_proxy_config_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_proxy_config_impl() -> Result<String, String> {
    let http_host = read_gsettings_string("org.gnome.system.proxy.http", "host")?;
    let http_port = read_gsettings_port("org.gnome.system.proxy.http", "port")?;
    let https_host = read_gsettings_string("org.gnome.system.proxy.https", "host")?;
    let https_port = read_gsettings_port("org.gnome.system.proxy.https", "port")?;
    let gsettings = resolve_bin("gsettings")?;
    let ignore_hosts_raw = run_output(
        Command::new(gsettings)
            .arg("get")
            .arg("org.gnome.system.proxy")
            .arg("ignore-hosts")
            .output(),
        "gsettings get org.gnome.system.proxy ignore-hosts",
    )?;
    let ignore_hosts = parse_gsettings_string_array(&ignore_hosts_raw);

    let host = if !http_host.is_empty() {
        http_host
    } else {
        https_host
    };
    let port = if http_port != 0 {
        http_port
    } else {
        https_port
    };

    Ok(serde_json::json!({
        "host": host,
        "port": port,
        "ignoreHosts": ignore_hosts,
    })
    .to_string())
}

fn validate_proxy_target(host: &str, port: u16) -> Result<&str, String> {
    let trimmed_host = host.trim();
    if trimmed_host.is_empty()
        || trimmed_host.starts_with('-')
        || trimmed_host.len() > 253
        || !trimmed_host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
    {
        return Err(
            "Invalid proxy address. Enter a valid hostname or IP without spaces.".to_string(),
        );
    }

    if port == 0 {
        return Err("Invalid proxy port. Enter a port between 1 and 65535.".to_string());
    }

    Ok(trimmed_host)
}

#[tauri::command]
pub async fn set_proxy_config(host: String,
    port: u16,
    ignore_hosts: Vec<String>,) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_proxy_config_impl(host, port, ignore_hosts))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_proxy_config_impl(
    host: String,
    port: u16,
    ignore_hosts: Vec<String>,
) -> Result<String, String> {
    let trimmed_host = validate_proxy_target(&host, port)?;
    let validated_ignore = validate_ignore_hosts(&ignore_hosts)?;
    let gvariant_array = if validated_ignore.is_empty() {
        "@as []".to_string()
    } else {
        format!(
            "[{}]",
            validated_ignore
                .iter()
                .map(|s| format!("'{s}'"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    let port_str = port.to_string();
    set_gsettings_value("org.gnome.system.proxy.http", "host", trimmed_host)?;
    set_gsettings_value("org.gnome.system.proxy.http", "port", &port_str)?;
    set_gsettings_value("org.gnome.system.proxy.https", "host", trimmed_host)?;
    set_gsettings_value("org.gnome.system.proxy.https", "port", &port_str)?;
    set_gsettings_value("org.gnome.system.proxy", "ignore-hosts", &gvariant_array)?;
    set_gsettings_value("org.gnome.system.proxy", "mode", "manual")?;

    Ok(format!(
        "{trimmed_host}:{port} (bypass: {})",
        if validated_ignore.is_empty() {
            "none".to_string()
        } else {
            validated_ignore.join(", ")
        }
    ))
}

#[tauri::command]
pub async fn test_proxy_connection(host: String, port: u16) -> Result<String, String> {
    let host_owned = validate_proxy_target(&host, port)?.to_string();

    tauri::async_runtime::spawn_blocking(move || {
        let addrs = (host_owned.as_str(), port)
            .to_socket_addrs()
            .map_err(|err| format!("Not responding: could not resolve {host_owned}:{port}: {err}"))?;

        let timeout = Duration::from_secs(2);
        let mut last_err: Option<io::Error> = None;

        for addr in addrs {
            match TcpStream::connect_timeout(&addr, timeout) {
                Ok(_) => return Ok(format!("Reachable ({addr})")),
                Err(err) => last_err = Some(err),
            }
        }

        match last_err {
            Some(err) => Err(format!("Not responding: {err}")),
            None => Err(format!(
                "Not responding: no addresses found for {host_owned}:{port}"
            )),
        }
    })
    .await
    .map_err(|err| format!("Not responding: connection check failed: {err}"))?
}

fn home_dir() -> Result<PathBuf, String> {
    let home = env::var("HOME")
        .map_err(|_| "Could not determine HOME directory.".to_string())?;
    if home.is_empty() {
        return Err("HOME directory is empty.".to_string());
    }
    Ok(PathBuf::from(home))
}

fn validate_cli_proxy_host(host: &str) -> Result<String, String> {
    let trimmed = host.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.len() > 253
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
    {
        return Err(
            "Invalid proxy address. Use a valid hostname, IPv4, or bracketed IPv6 address."
                .to_string(),
        );
    }

    let formatted = if trimmed.contains(':')
        && !(trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        format!("[{trimmed}]")
    } else {
        trimmed.to_string()
    };

    Ok(formatted)
}

fn write_user_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Invalid configuration file path.".to_string())?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = parent.join(format!(".tuxtune.{}.{}", std::process::id(), nanos));

    let write_res = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Could not write {}: {err}", path.display()));
    }

    Ok(())
}

#[tauri::command]
pub async fn get_cli_proxy_status() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_cli_proxy_status_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_cli_proxy_status_impl() -> Result<String, String> {
    let apt_enabled = Path::new(APT_PROXY_CONF).exists();
    let terminal_enabled = home_dir()?
        .join(".config")
        .join("tuxtune")
        .join("proxy.env")
        .exists();

    Ok(serde_json::json!({
        "aptEnabled": apt_enabled,
        "terminalEnabled": terminal_enabled,
    })
    .to_string())
}

#[tauri::command]
pub async fn set_cli_proxy(enabled: bool,
    host: String,
    port: u16,
    ignore_hosts: Vec<String>,) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_cli_proxy_impl(enabled, host, port, ignore_hosts))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_cli_proxy_impl(
    enabled: bool,
    host: String,
    port: u16,
    ignore_hosts: Vec<String>,
) -> Result<String, String> {
    // Rollback: pkexec rm -f /etc/apt/apt.conf.d/99-tuxtune-proxy.conf && rm -f "$HOME/.config/tuxtune/proxy.env"
    let home = home_dir()?;
    let env_dir = home.join(".config").join("tuxtune");
    let env_path = env_dir.join("proxy.env");
    let bashrc_path = home.join(".bashrc");

    if !enabled {
        // Remove APT config first so a cancelled pkexec leaves terminal state intact.
        {
            let _guard = acquire_pkexec_lock()?;
            let pkexec = resolve_bin("pkexec")?;
            let rm = resolve_bin("rm")?;
            run_pkexec_output(
                Command::new(pkexec)
                    .arg(rm)
                    .arg("-f")
                    .arg(APT_PROXY_CONF)
                    .output(),
                "pkexec (remove APT proxy config)",
            )?;
        }

        match fs::remove_file(&env_path) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(format!("Could not remove proxy.env: {err}")),
        }

        return Ok("APT and new terminal proxy disabled".to_string());
    }

    let url_host = validate_cli_proxy_host(&host)?;
    if port == 0 {
        return Err("Invalid proxy port. Enter a port between 1 and 65535.".to_string());
    }
    let validated_ignore = validate_ignore_hosts(&ignore_hosts)?;

    // APT direct bypass syntax accepts plain hostnames/IPv4 addresses (skip CIDR, wildcards, IPv6 colons).
    let apt_bypass: Vec<&str> = validated_ignore
        .iter()
        .map(String::as_str)
        .filter(|entry| !entry.contains('/') && !entry.contains('*') && !entry.contains(':'))
        .collect();

    // Strictly static POSIX dash-compatible script; validated values are passed exclusively as positional arguments.
    let script = concat!(
        "set -eu\n",
        "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
        "LC_ALL=C\n",
        "export PATH LC_ALL\n",
        "unset IFS\n",
        "tmp=\"\"\n",
        "cleanup() {\n",
        "  rc=$?\n",
        "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
        "  exit \"$rc\"\n",
        "}\n",
        "trap cleanup EXIT\n",
        "trap 'exit 129' HUP\n",
        "trap 'exit 130' INT\n",
        "trap 'exit 143' TERM\n",
        "for tool in mktemp chmod sync mv rm; do\n",
        "  command -v \"$tool\" >/dev/null 2>&1 || exit 2\n",
        "done\n",
        "host=\"$1\"\n",
        "port=\"$2\"\n",
        "shift 2\n",
        "conf=\"/etc/apt/apt.conf.d/99-tuxtune-proxy.conf\"\n",
        "tmp=\"$(mktemp /etc/apt/apt.conf.d/.tuxtune.XXXXXX)\"\n",
        "{\n",
        "  printf 'Acquire::http::Proxy \"http://%s:%s/\";\\n' \"$host\" \"$port\"\n",
        "  printf 'Acquire::https::Proxy \"http://%s:%s/\";\\n' \"$host\" \"$port\"\n",
        "  for bypass in \"$@\"; do\n",
        "    printf 'Acquire::http::Proxy::%s \"DIRECT\";\\n' \"$bypass\"\n",
        "    printf 'Acquire::https::Proxy::%s \"DIRECT\";\\n' \"$bypass\"\n",
        "  done\n",
        "} > \"$tmp\"\n",
        "chmod 0644 \"$tmp\"\n",
        "sync \"$tmp\"\n",
        "mv -f \"$tmp\" \"$conf\"\n",
        "tmp=\"\"\n",
    );

    let port_str = port.to_string();
    {
        let _guard = acquire_pkexec_lock()?;
        let pkexec = resolve_bin("pkexec")?;
        let sh = resolve_bin("sh")?;
        let mut cmd = Command::new(pkexec);
        cmd.arg(sh)
            .arg("-c")
            .arg(script)
            .arg("_")
            .arg(&url_host)
            .arg(&port_str);
        for entry in &apt_bypass {
            cmd.arg(entry);
        }

        run_pkexec_output(cmd.output(), "pkexec (update APT proxy config)")?;
    }

    // Only write user files after pkexec succeeds so cancelling doesn't leave half-applied state.
    fs::create_dir_all(&env_dir)
        .map_err(|err| format!("Could not create ~/.config/tuxtune: {err}"))?;
    fs::set_permissions(&env_dir, fs::Permissions::from_mode(0o700))
        .map_err(|err| format!("Could not secure ~/.config/tuxtune permissions: {err}"))?;

    let proxy_url = format!("http://{url_host}:{port}");
    let no_proxy = validated_ignore.join(",");
    let env_content = format!(
        "export http_proxy='{proxy_url}'\n\
export https_proxy='{proxy_url}'\n\
export HTTP_PROXY='{proxy_url}'\n\
export HTTPS_PROXY='{proxy_url}'\n\
export no_proxy='{no_proxy}'\n\
export NO_PROXY='{no_proxy}'\n"
    );
    write_user_file_atomic(&env_path, &env_content)?;

    let existing_bashrc = match fs::read_to_string(&bashrc_path) {
        Ok(content) => content,
        Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("Could not read ~/.bashrc: {err}")),
    };

    if !existing_bashrc.contains(BASHRC_MARKER_START) {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&bashrc_path)
            .map_err(|err| format!("Could not open ~/.bashrc for appending: {err}"))?;

        let prefix = if existing_bashrc.is_empty() || existing_bashrc.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let block = format!(
            "{prefix}\n{BASHRC_MARKER_START}\n\
[ -f \"$HOME/.config/tuxtune/proxy.env\" ] && . \"$HOME/.config/tuxtune/proxy.env\"\n\
{BASHRC_MARKER_END}\n"
        );
        file.write_all(block.as_bytes())
            .map_err(|err| format!("Could not append to ~/.bashrc: {err}"))?;
    }

    Ok(format!("APT and new terminal proxy enabled ({proxy_url})"))
}

#[tauri::command]
pub async fn get_dns_profile() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_dns_profile_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_dns_profile_impl() -> Result<String, String> {
    let conn = match get_active_connection() {
        Ok(c) => c,
        Err(msg) if msg == "No active NetworkManager connection found." => {
            return Ok(serde_json::json!({
                "profile": "none",
                "connection": "",
                "dns": "",
            })
            .to_string());
        }
        Err(err) => return Err(err),
    };

    let nmcli = resolve_bin("nmcli")?;
    let output = run_output(
        Command::new(nmcli)
            .arg("-t")
            .arg("-f")
            .arg("ipv4.dns,ipv4.ignore-auto-dns")
            .arg("connection")
            .arg("show")
            .arg("uuid")
            .arg(&conn.uuid)
            .output(),
        &format!("nmcli connection show uuid {}", conn.uuid),
    )?;

    let mut dns_servers: Vec<&str> = Vec::new();
    let mut ignore_auto_dns = "no";

    for line in output.lines() {
        if let Some(value) = line.strip_prefix("ipv4.dns:") {
            dns_servers = value
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .collect();
        } else if let Some(value) = line.strip_prefix("ipv4.ignore-auto-dns:") {
            ignore_auto_dns = value.trim();
        }
    }

    let profile = if dns_servers.is_empty() && ignore_auto_dns != "yes" {
        "default"
    } else if dns_servers == ["1.1.1.1", "1.0.0.1"] {
        "cloudflare"
    } else if dns_servers == ["8.8.8.8", "8.8.4.4"] {
        "google"
    } else {
        "custom"
    };

    let dns_str = dns_servers.join(", ");

    let pretty_dns_name = if conn.conn_type == "802-11-wireless" {
        read_wifi_profile_ssid(&conn.uuid).unwrap_or_else(|| conn.name.clone())
    } else {
        conn.name.clone()
    };

    Ok(serde_json::json!({
        "profile": profile,
        "connection": pretty_dns_name,
        "dns": dns_str,
    })
    .to_string())
}

#[tauri::command]
pub async fn set_dns_profile(profile: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_dns_profile_impl(profile))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_dns_profile_impl(profile: String) -> Result<String, String> {
    // Rollback: nmcli connection modify uuid <uuid> ipv4.dns "" ipv4.ignore-auto-dns no && nmcli connection up uuid <uuid>
    let (dns_arg, ignore_auto_dns) = match profile.as_str() {
        "default" => ("", "no"),
        "cloudflare" => ("1.1.1.1 1.0.0.1", "yes"),
        "google" => ("8.8.8.8 8.8.4.4", "yes"),
        _ => {
            return Err(format!(
                "Invalid DNS profile '{profile}'. Allowed: default, cloudflare, google."
            ))
        }
    };

    let conn = get_active_connection()?;
    let nmcli = resolve_bin("nmcli")?;

    run_output(
        Command::new(&nmcli)
            .arg("connection")
            .arg("modify")
            .arg("uuid")
            .arg(&conn.uuid)
            .arg("ipv4.dns")
            .arg(dns_arg)
            .arg("ipv4.ignore-auto-dns")
            .arg(ignore_auto_dns)
            .output(),
        &format!("nmcli connection modify uuid {}", conn.uuid),
    )?;

    let up_out = run_output(
        Command::new(&nmcli)
            .arg("connection")
            .arg("up")
            .arg("uuid")
            .arg(&conn.uuid)
            .output(),
        &format!("nmcli connection up uuid {}", conn.uuid),
    )?;

    if up_out.is_empty() {
        Ok(format!("Applied '{profile}' DNS to '{}'", conn.name))
    } else {
        Ok(up_out)
    }
}

#[tauri::command]
pub async fn set_custom_dns(primary: String, secondary: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_custom_dns_impl(primary, secondary))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_custom_dns_impl(primary: String, secondary: String) -> Result<String, String> {
    // Rollback: nmcli connection modify uuid <uuid> ipv4.dns "" ipv4.ignore-auto-dns no && nmcli connection up uuid <uuid>
    let primary_trimmed = primary.trim();
    if primary_trimmed.is_empty() {
        return Err("Enter a primary DNS IPv4 address (e.g., 9.9.9.9).".to_string());
    }
    let primary_ip = primary_trimmed
        .parse::<Ipv4Addr>()
        .map_err(|_| format!("'{primary_trimmed}' is not a valid IPv4 address."))?;

    let secondary_trimmed = secondary.trim();
    let dns_arg = if secondary_trimmed.is_empty() {
        primary_ip.to_string()
    } else {
        let secondary_ip = secondary_trimmed
            .parse::<Ipv4Addr>()
            .map_err(|_| format!("'{secondary_trimmed}' is not a valid IPv4 address."))?;
        format!("{primary_ip} {secondary_ip}")
    };

    let conn = get_active_connection()?;
    let nmcli = resolve_bin("nmcli")?;

    run_output(
        Command::new(&nmcli)
            .arg("connection")
            .arg("modify")
            .arg("uuid")
            .arg(&conn.uuid)
            .arg("ipv4.dns")
            .arg(&dns_arg)
            .arg("ipv4.ignore-auto-dns")
            .arg("yes")
            .output(),
        &format!("nmcli connection modify uuid {}", conn.uuid),
    )?;

    let up_out = run_output(
        Command::new(&nmcli)
            .arg("connection")
            .arg("up")
            .arg("uuid")
            .arg(&conn.uuid)
            .output(),
        &format!("nmcli connection up uuid {}", conn.uuid),
    )?;

    if up_out.is_empty() {
        Ok(format!("Applied custom DNS ({dns_arg}) to '{}'", conn.name))
    } else {
        Ok(up_out)
    }
}

fn get_iw_powersave_fallback() -> String {
    let Ok(iw) = resolve_bin("iw") else {
        return "default".to_string();
    };
    let Ok(dev_output) = Command::new(&iw).arg("dev").output() else {
        return "default".to_string();
    };
    if !dev_output.status.success() {
        return "default".to_string();
    }

    let dev_stdout = String::from_utf8_lossy(&dev_output.stdout);
    let iface = dev_stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("Interface "))
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && !name.starts_with('-')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        });

    let Some(iface) = iface else {
        return "default".to_string();
    };

    let Ok(ps_output) = Command::new(&iw)
        .arg("dev")
        .arg(iface)
        .arg("get")
        .arg("power_save")
        .output()
    else {
        return "default".to_string();
    };
    if !ps_output.status.success() {
        return "default".to_string();
    }

    let ps_stdout = String::from_utf8_lossy(&ps_output.stdout).to_ascii_lowercase();
    if ps_stdout.contains("power save: on") {
        "enabled".to_string()
    } else if ps_stdout.contains("power save: off") {
        "disabled".to_string()
    } else {
        "default".to_string()
    }
}

#[tauri::command]
pub async fn flush_dns_cache() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || flush_dns_cache_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn flush_dns_cache_impl() -> Result<String, String> {
    let Ok(resolvectl) = resolve_bin("resolvectl") else {
        return Err("DNS cache flush isn't available on this system.".to_string());
    };
    let output = match Command::new(resolvectl).arg("flush-caches").output() {
        Ok(out) => out,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err("DNS cache flush isn't available on this system.".to_string());
        }
        Err(err) => {
            return Err(format!("Could not flush DNS cache: {err}"));
        }
    };

    if output.status.success() {
        return Ok("DNS cache flushed".to_string());
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("permission")
        || lower.contains("access denied")
        || lower.contains("interactive authentication")
        || lower.contains("not authorized")
    {
        Err("Permission denied while flushing the DNS cache.".to_string())
    } else if !stderr.is_empty() {
        Err(stderr)
    } else {
        Err("Could not flush the DNS cache.".to_string())
    }
}

fn parse_wifi_powersave_conf(contents: &str) -> String {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            if key.trim() == "wifi.powersave" {
                return match value.trim() {
                    "3" => "enabled",
                    "2" => "disabled",
                    _ => "unknown",
                }
                .to_string();
            }
        }
    }
    "unknown".to_string()
}

#[tauri::command]
pub async fn get_wifi_powersave() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_wifi_powersave_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_wifi_powersave_impl() -> Result<String, String> {
    match fs::read_to_string(WIFI_POWERSAVE_CONF) {
        Ok(data) => return Ok(parse_wifi_powersave_conf(&data)),
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(format!("Failed to read {WIFI_POWERSAVE_CONF}: {err}")),
    }

    match fs::read_to_string(LEGACY_WIFI_POWERSAVE_CONF) {
        Ok(data) => Ok(parse_wifi_powersave_conf(&data)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(get_iw_powersave_fallback()),
        Err(err) => Err(format!("Failed to read {LEGACY_WIFI_POWERSAVE_CONF}: {err}")),
    }
}

#[tauri::command]
pub async fn set_wifi_powersave(enabled: bool) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_wifi_powersave_impl(enabled))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_wifi_powersave_impl(enabled: bool) -> Result<String, String> {
    // Rollback: pkexec sh -c "rm -f /etc/NetworkManager/conf.d/zz-tuxtune-wifi-powersave.conf && systemctl reload NetworkManager"
    // Strictly hardcoded POSIX dash-compatible scripts with zero user-supplied input interpolated.
    let _guard = acquire_pkexec_lock()?;
    let pkexec = resolve_bin("pkexec")?;
    let sh = resolve_bin("sh")?;

    let script = if enabled {
        concat!(
            "set -eu\n",
            "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
            "LC_ALL=C\n",
            "export PATH LC_ALL\n",
            "unset IFS\n",
            "tmp=\"\"\n",
            "cleanup() {\n",
            "  rc=$?\n",
            "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
            "  exit \"$rc\"\n",
            "}\n",
            "trap cleanup EXIT\n",
            "trap 'exit 129' HUP\n",
            "trap 'exit 130' INT\n",
            "trap 'exit 143' TERM\n",
            "for tool in mktemp chmod sync mv rm systemctl; do\n",
            "  command -v \"$tool\" >/dev/null 2>&1 || exit 2\n",
            "done\n",
            "conf=\"/etc/NetworkManager/conf.d/zz-tuxtune-wifi-powersave.conf\"\n",
            "tmp=\"$(mktemp /etc/NetworkManager/conf.d/.tuxtune.XXXXXX)\"\n",
            "printf '[connection]\\nwifi.powersave = 3\\n' > \"$tmp\"\n",
            "chmod 0644 \"$tmp\"\n",
            "sync \"$tmp\"\n",
            "mv -f \"$tmp\" \"$conf\"\n",
            "tmp=\"\"\n",
            "systemctl reload NetworkManager\n",
        )
    } else {
        concat!(
            "set -eu\n",
            "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
            "LC_ALL=C\n",
            "export PATH LC_ALL\n",
            "unset IFS\n",
            "tmp=\"\"\n",
            "cleanup() {\n",
            "  rc=$?\n",
            "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
            "  exit \"$rc\"\n",
            "}\n",
            "trap cleanup EXIT\n",
            "trap 'exit 129' HUP\n",
            "trap 'exit 130' INT\n",
            "trap 'exit 143' TERM\n",
            "for tool in mktemp chmod sync mv rm systemctl; do\n",
            "  command -v \"$tool\" >/dev/null 2>&1 || exit 2\n",
            "done\n",
            "conf=\"/etc/NetworkManager/conf.d/zz-tuxtune-wifi-powersave.conf\"\n",
            "tmp=\"$(mktemp /etc/NetworkManager/conf.d/.tuxtune.XXXXXX)\"\n",
            "printf '[connection]\\nwifi.powersave = 2\\n' > \"$tmp\"\n",
            "chmod 0644 \"$tmp\"\n",
            "sync \"$tmp\"\n",
            "mv -f \"$tmp\" \"$conf\"\n",
            "tmp=\"\"\n",
            "systemctl reload NetworkManager\n",
        )
    };

    let output = run_pkexec_output(
        Command::new(pkexec)
            .arg(sh)
            .arg("-c")
            .arg(script)
            .output(),
        "pkexec (update Wi-Fi power saving)",
    )?;

    let (value, state) = if enabled {
        ("3", "enabled")
    } else {
        ("2", "disabled")
    };
    if output.is_empty() {
        Ok(format!(
            "wifi.powersave = {value} ({state}); NetworkManager reloaded"
        ))
    } else {
        Ok(output)
    }
}

fn is_valid_iface_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 15 || bytes[0] == b'-' {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_valid_phy_name(name: &str) -> bool {
    match name.strip_prefix("phy") {
        Some(digits) => !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
        None => false,
    }
}

fn run_readonly_cmd(bin: &str, args: &[&str]) -> Option<Output> {
    let path = resolve_bin(bin).ok()?;
    let mut cmd = Command::new(path);
    cmd.env("LC_ALL", "C");
    for arg in args {
        cmd.arg(arg);
    }
    cmd.output().ok()
}

fn run_readonly_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let output = run_readonly_cmd(bin, args)?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        None
    }
}

fn split_nmcli_terse_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                current.push(next);
            } else {
                current.push('\\');
            }
        } else if c == ':' {
            fields.push(current);
            current = String::new();
        } else {
            current.push(c);
        }
    }
    fields.push(current);
    fields
}

#[derive(Debug, Clone, Default)]
struct IwDevEntry {
    phy: String,
    interface: String,
    iface_type: String,
    channel: Option<u32>,
    freq_mhz: Option<u32>,
    width: Option<String>,
}

fn parse_iw_dev(output: &str) -> Vec<IwDevEntry> {
    let mut entries = Vec::new();
    let mut current_phy = String::new();
    let mut current: Option<IwDevEntry> = None;

    for raw_line in output.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("phy#") {
            if let Some(entry) = current.take() {
                if is_valid_iface_name(&entry.interface) && is_valid_phy_name(&entry.phy) {
                    entries.push(entry);
                }
            }
            let digits = rest.split_whitespace().next().unwrap_or("");
            let phy = format!("phy{digits}");
            current_phy = if is_valid_phy_name(&phy) {
                phy
            } else {
                String::new()
            };
        } else if let Some(rest) = trimmed.strip_prefix("Interface ") {
            if let Some(entry) = current.take() {
                if is_valid_iface_name(&entry.interface) && is_valid_phy_name(&entry.phy) {
                    entries.push(entry);
                }
            }
            let iface = rest.split_whitespace().next().unwrap_or("");
            if is_valid_iface_name(iface) && !current_phy.is_empty() {
                current = Some(IwDevEntry {
                    phy: current_phy.clone(),
                    interface: iface.to_string(),
                    ..Default::default()
                });
            }
        } else if let Some(entry) = current.as_mut() {
            if let Some(rest) = trimmed.strip_prefix("type ") {
                entry.iface_type = rest.trim().to_string();
            } else if let Some(rest) = trimmed.strip_prefix("channel ") {
                let mut tokens = rest.split_whitespace();
                if let Some(ch_str) = tokens.next() {
                    entry.channel = ch_str.parse::<u32>().ok();
                }
                if let Some(freq_tok) = rest.split('(').nth(1) {
                    let num_str = freq_tok.split_whitespace().next().unwrap_or("");
                    if let Ok(freq_f) = num_str.parse::<f64>() {
                        if freq_f.is_finite() && freq_f > 0.0 {
                            entry.freq_mhz = Some(freq_f.round() as u32);
                        }
                    }
                }
                if let Some(width_part) = rest.split("width:").nth(1) {
                    let width_val = width_part
                        .split(',')
                        .next()
                        .unwrap_or("")
                        .trim();
                    if !width_val.is_empty() {
                        entry.width = Some(width_val.to_string());
                    }
                }
            }
        }
    }

    if let Some(entry) = current.take() {
        if is_valid_iface_name(&entry.interface) && is_valid_phy_name(&entry.phy) {
            entries.push(entry);
        }
    }

    entries
}

#[derive(Debug, Clone, Default)]
struct RegDomainInfo {
    global: Option<String>,
    per_phy: HashMap<String, String>,
}

fn parse_iw_reg_get(output: &str) -> RegDomainInfo {
    let mut info = RegDomainInfo::default();
    let mut current_phy: Option<String> = None;

    for raw_line in output.lines() {
        let trimmed = raw_line.trim();
        if trimmed == "global" {
            current_phy = None;
        } else if let Some(rest) = trimmed.strip_prefix("phy#") {
            let digits = rest.split_whitespace().next().unwrap_or("");
            let phy = format!("phy{digits}");
            current_phy = if is_valid_phy_name(&phy) {
                Some(phy)
            } else {
                None
            };
        } else if let Some(rest) = trimmed.strip_prefix("country ") {
            let code = rest.split(':').next().unwrap_or("").trim();
            if !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric()) {
                if let Some(phy) = current_phy.as_ref() {
                    info.per_phy.insert(phy.clone(), code.to_string());
                } else {
                    info.global = Some(code.to_string());
                }
            }
        }
    }

    info
}

#[derive(Debug, Clone)]
struct ChannelInfo {
    freq_mhz: u32,
    channel: Option<u32>,
    band: &'static str,
    ap_allowed: bool,
    blocked_reason: Option<&'static str>,
}

#[derive(Debug, Clone, Default)]
struct PhyCapabilities {
    supports_ap: bool,
    supports_ap_sta: bool,
    max_concurrent_channels: Option<u32>,
    supports_p2p_go_concurrent: bool,
    channels: Vec<ChannelInfo>,
}

fn split_top_level_commas(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&input[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
}

fn evaluate_combo_block(block: &str, caps: &mut PhyCapabilities) {
    let mut has_managed = false;
    let mut has_ap = false;
    let mut has_p2p_go = false;
    let mut max_channels: Option<u32> = None;

    let parts_source = if let Some((_, rest)) = block.split_once("valid") {
        rest
    } else {
        block
    };

    for raw_part in split_top_level_commas(parts_source) {
        let part = raw_part.trim();
        if let Some(rest) = part.strip_prefix("#channels") {
            let after_le = rest
                .trim()
                .strip_prefix("<=")
                .or_else(|| rest.trim().strip_prefix('='))
                .unwrap_or("");
            if let Some(tok) = after_le.split_whitespace().next() {
                max_channels = tok.parse::<u32>().ok();
            }
        } else if let Some((modes_part, count_part)) = part.rsplit_once("<=") {
            let count = count_part
                .split_whitespace()
                .next()
                .and_then(|t| t.parse::<u32>().ok())
                .unwrap_or(0);
            if count >= 1 {
                let inner = modes_part
                    .trim()
                    .trim_start_matches('#')
                    .trim()
                    .trim_start_matches('{')
                    .trim_end_matches('}');
                for mode in inner.split(|c: char| c.is_whitespace() || c == '/' || c == ',') {
                    match mode.trim() {
                        "managed" => has_managed = true,
                        "AP" => has_ap = true,
                        "P2P-GO" => has_p2p_go = true,
                        _ => {}
                    }
                }
            }
        }
    }

    if has_managed && has_ap {
        caps.supports_ap_sta = true;
        if let Some(n) = max_channels {
            caps.max_concurrent_channels = Some(
                caps.max_concurrent_channels
                    .map_or(n, |prev| prev.max(n)),
            );
        }
    }
    if has_managed && has_p2p_go {
        caps.supports_p2p_go_concurrent = true;
    }
}

fn parse_freq_line(line: &str) -> Option<ChannelInfo> {
    let after_star = line.trim().strip_prefix('*')?.trim();
    let num_str = after_star.split_whitespace().next()?;
    let freq_f = num_str.parse::<f64>().ok()?;
    if !freq_f.is_finite() || freq_f <= 0.0 {
        return None;
    }
    let freq_mhz = freq_f.round() as u32;
    let band = if (2400..=2500).contains(&freq_mhz) {
        "2.4ghz"
    } else if (4900..=5900).contains(&freq_mhz) {
        "5ghz"
    } else if (5925..=7125).contains(&freq_mhz) {
        "6ghz"
    } else {
        "other"
    };

    let channel = after_star
        .split('[')
        .nth(1)
        .and_then(|s| s.split(']').next())
        .and_then(|s| s.trim().parse::<u32>().ok());

    let lower = after_star.to_ascii_lowercase();
    let blocked_reason = if lower.contains("(disabled)") {
        Some("disabled")
    } else if lower.contains("(radar detection)") {
        Some("dfs")
    } else if lower.contains("(no ir)") {
        Some("no_ir")
    } else {
        None
    };

    Some(ChannelInfo {
        freq_mhz,
        channel,
        band,
        ap_allowed: blocked_reason.is_none(),
        blocked_reason,
    })
}

fn parse_iw_phy_info(output: &str) -> PhyCapabilities {
    #[derive(PartialEq, Eq)]
    enum Section {
        None,
        Modes,
        Combos,
        Frequencies,
    }

    let mut caps = PhyCapabilities::default();
    let mut section = Section::None;
    let mut section_indent = 0usize;
    let mut combo_indent = 0usize;
    let mut combo_buf = String::new();

    let flush_combo = |buf: &mut String, caps: &mut PhyCapabilities| {
        if !buf.is_empty() {
            evaluate_combo_block(buf, caps);
            buf.clear();
        }
    };

    for raw_line in output.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start().len();

        if trimmed.starts_with("Supported interface modes:") {
            flush_combo(&mut combo_buf, &mut caps);
            section = Section::Modes;
            section_indent = indent;
            continue;
        }
        if trimmed.starts_with("valid interface combinations:") {
            flush_combo(&mut combo_buf, &mut caps);
            section = Section::Combos;
            section_indent = indent;
            combo_indent = 0;
            continue;
        }
        if trimmed == "Frequencies:" {
            flush_combo(&mut combo_buf, &mut caps);
            section = Section::Frequencies;
            section_indent = indent;
            continue;
        }

        if section != Section::None && indent <= section_indent {
            flush_combo(&mut combo_buf, &mut caps);
            section = Section::None;
        }

        match section {
            Section::Modes => {
                if let Some(mode) = trimmed.strip_prefix('*') {
                    if mode.trim() == "AP" {
                        caps.supports_ap = true;
                    }
                }
            }
            Section::Combos => {
                if trimmed.starts_with('*') {
                    flush_combo(&mut combo_buf, &mut caps);
                    combo_indent = indent;
                    combo_buf.push_str(trimmed.trim_start_matches('*').trim());
                } else if !combo_buf.is_empty() && indent > combo_indent {
                    combo_buf.push(' ');
                    combo_buf.push_str(trimmed);
                } else if !combo_buf.is_empty() && indent == combo_indent {
                    combo_buf.push(' ');
                    combo_buf.push_str(trimmed);
                }
            }
            Section::Frequencies => {
                if let Some(ch) = parse_freq_line(trimmed) {
                    caps.channels.push(ch);
                }
            }
            Section::None => {}
        }
    }

    flush_combo(&mut combo_buf, &mut caps);
    caps
}

fn parse_default_route_iface(route_output: &str) -> Option<String> {
    for line in route_output.lines() {
        let mut tokens = line.split_whitespace();
        if tokens.next() != Some("default") {
            continue;
        }
        while let Some(tok) = tokens.next() {
            if tok == "dev" {
                if let Some(iface) = tokens.next() {
                    if is_valid_iface_name(iface) {
                        return Some(iface.to_string());
                    }
                }
            }
        }
    }
    None
}

fn ipv4_cidr_range(cidr: &str) -> Option<(u32, u32)> {
    let (ip_str, prefix_len) = match cidr.split_once('/') {
        Some((ip, p)) => (ip, p.parse::<u32>().ok()?),
        None => (cidr, 32),
    };
    if prefix_len > 32 {
        return None;
    }
    let ip = ip_str.parse::<Ipv4Addr>().ok()?;
    let addr = u32::from(ip);
    let mask = if prefix_len == 0 {
        0
    } else {
        u32::MAX << (32 - prefix_len)
    };
    let start = addr & mask;
    let end = start | !mask;
    Some((start, end))
}

fn pick_suggested_subnet(route_output: &str) -> Option<String> {
    let mut used_ranges = Vec::new();
    for line in route_output.lines() {
        let Some(first) = line.split_whitespace().next() else {
            continue;
        };
        if first == "default" {
            continue;
        }
        if let Some(range) = ipv4_cidr_range(first) {
            used_ranges.push(range);
        }
    }

    for octet in 0..=20u8 {
        let candidate = format!("10.42.{octet}.0/24");
        let Some((cand_start, cand_end)) = ipv4_cidr_range(&candidate) else {
            continue;
        };
        let overlaps = used_ranges
            .iter()
            .any(|&(start, end)| cand_start <= end && start <= cand_end);
        if !overlaps {
            return Some(candidate);
        }
    }

    None
}

fn check_getent_entry(database: &str, key: &str) -> bool {
    run_readonly_cmd("getent", &[database, key])
        .map(|out| out.status.success())
        .unwrap_or(false)
}

fn query_service_state(unit: &str) -> String {
    let Some(output) = run_readonly_cmd("systemctl", &["is-active", unit]) else {
        return "unavailable".to_string();
    };
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !stdout.is_empty() {
        stdout
    } else {
        match output.status.code() {
            Some(3) => "inactive".to_string(),
            Some(4) => "not-found".to_string(),
            _ => "unknown".to_string(),
        }
    }
}

fn discover_upstream_dns(default_iface: Option<&str>) -> Vec<String> {
    let mut servers: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let push_if_valid = |token: &str, servers: &mut Vec<String>, seen: &mut HashSet<String>| {
        let cleaned = token.trim().trim_matches(|c: char| c == ',' || c == ';');
        let cleaned = cleaned.split('%').next().unwrap_or(cleaned);
        if let Ok(ip) = cleaned.parse::<Ipv4Addr>() {
            if !ip.is_loopback() && !ip.is_unspecified() {
                let s = ip.to_string();
                if seen.insert(s.clone()) {
                    servers.push(s);
                }
            }
        }
    };

    if let Some(output) = run_readonly_stdout("resolvectl", &["status"]) {
        let mut in_dns_list = false;
        for line in output.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed
                .strip_prefix("Current DNS Server:")
                .or_else(|| trimmed.strip_prefix("DNS Servers:"))
            {
                in_dns_list = trimmed.starts_with("DNS Servers:");
                for tok in rest.split_whitespace() {
                    push_if_valid(tok, &mut servers, &mut seen);
                }
            } else if in_dns_list && !trimmed.contains(':') {
                let mut found_ip = false;
                for tok in trimmed.split_whitespace() {
                    let before = servers.len();
                    push_if_valid(tok, &mut servers, &mut seen);
                    if servers.len() > before || tok.parse::<Ipv4Addr>().is_ok() {
                        found_ip = true;
                    }
                }
                if !found_ip {
                    in_dns_list = false;
                }
            } else {
                in_dns_list = false;
            }
        }
    }

    if servers.is_empty() {
        if let Some(iface) = default_iface {
            if is_valid_iface_name(iface) {
                if let Some(output) =
                    run_readonly_stdout("nmcli", &["-t", "-f", "IP4.DNS", "device", "show", iface])
                {
                    for line in output.lines() {
                        let fields = split_nmcli_terse_line(line.trim());
                        if fields.len() >= 2 {
                            push_if_valid(&fields[1], &mut servers, &mut seen);
                        }
                    }
                }
            }
        }
    }

    servers
}

fn read_ufw_config_enabled() -> Option<bool> {
    let contents = fs::read_to_string("/etc/ufw/ufw.conf").ok()?;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            if key.trim() == "ENABLED" {
                let val = value.trim().to_ascii_lowercase();
                if val == "yes" {
                    return Some(true);
                }
                if val == "no" {
                    return Some(false);
                }
            }
        }
    }
    None
}

#[tauri::command]
pub async fn get_hotspot_capabilities() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_hotspot_capabilities_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_hotspot_capabilities_impl() -> Result<String, String> {
    // Strictly read-only, unprivileged capability probe: zero pkexec, zero system mutations.
    let has_iw = resolve_bin("iw").is_ok();
    let has_hostapd = resolve_bin("hostapd").is_ok();
    let has_dnsmasq = resolve_bin("dnsmasq").is_ok();
    let has_nft = resolve_bin("nft").is_ok();
    let has_iptables = resolve_bin("iptables").is_ok();
    let has_ip = resolve_bin("ip").is_ok();
    let has_nmcli = resolve_bin("nmcli").is_ok();
    let has_systemd_run = resolve_bin("systemd-run").is_ok();
    let has_resolvectl = resolve_bin("resolvectl").is_ok();
    let has_getent = resolve_bin("getent").is_ok();

    let dnsmasq_user = has_getent && check_getent_entry("passwd", "dnsmasq");
    let dnsmasq_group = has_getent && check_getent_entry("group", "dnsmasq");
    let nobody_user = has_getent && check_getent_entry("passwd", "nobody");
    let nogroup_group = has_getent && check_getent_entry("group", "nogroup");

    let reg_info = run_readonly_stdout("iw", &["reg", "get"])
        .map(|s| parse_iw_reg_get(&s))
        .unwrap_or_default();

    let dev_entries = run_readonly_stdout("iw", &["dev"])
        .map(|s| parse_iw_dev(&s))
        .unwrap_or_default();

    let mut phy_caps_map: HashMap<String, PhyCapabilities> = HashMap::new();
    for entry in &dev_entries {
        if entry.iface_type == "P2P-device" {
            continue;
        }
        if !phy_caps_map.contains_key(&entry.phy) && is_valid_phy_name(&entry.phy) {
            let caps = run_readonly_stdout("iw", &["phy", &entry.phy, "info"])
                .map(|s| parse_iw_phy_info(&s))
                .unwrap_or_default();
            phy_caps_map.insert(entry.phy.clone(), caps);
        }
    }

    let mut adapters_json = Vec::new();
    let mut ap_capable_phys: HashSet<String> = HashSet::new();
    let mut ap_sta_phys: HashSet<String> = HashSet::new();
    let mut all_wifi_phys: HashSet<String> = HashSet::new();
    let mut any_reg_domain_unset = false;
    let mut blocked_sta_reason: Option<&'static str> = None;
    let mut blocked_sta_freq: Option<u32> = None;
    let mut single_card_max_ch_is_one = false;
    let mut any_usable_channels = false;

    for entry in &dev_entries {
        if entry.iface_type == "P2P-device" {
            continue;
        }
        all_wifi_phys.insert(entry.phy.clone());
        let caps = phy_caps_map.get(&entry.phy).cloned().unwrap_or_default();
        if caps.supports_ap {
            ap_capable_phys.insert(entry.phy.clone());
        }
        if caps.supports_ap_sta {
            ap_sta_phys.insert(entry.phy.clone());
        }

        let usable_24 = caps
            .channels
            .iter()
            .filter(|c| c.band == "2.4ghz" && c.ap_allowed)
            .count();
        let usable_5 = caps
            .channels
            .iter()
            .filter(|c| c.band == "5ghz" && c.ap_allowed)
            .count();
        if usable_24 > 0 || usable_5 > 0 {
            any_usable_channels = true;
        }

        let current_channel_blocked_reason = entry.freq_mhz.and_then(|freq| {
            caps.channels
                .iter()
                .find(|c| c.freq_mhz == freq)
                .and_then(|c| c.blocked_reason)
        });

        let reg_domain = reg_info
            .per_phy
            .get(&entry.phy)
            .cloned()
            .or_else(|| reg_info.global.clone());
        if reg_domain.as_deref() == Some("00") {
            any_reg_domain_unset = true;
        }

        if caps.supports_ap_sta
            && current_channel_blocked_reason.is_some()
            && caps.max_concurrent_channels == Some(1)
        {
            blocked_sta_reason = current_channel_blocked_reason;
            blocked_sta_freq = entry.freq_mhz;
            single_card_max_ch_is_one = true;
        }

        let bands_json: Vec<serde_json::Value> = caps
            .channels
            .iter()
            .map(|c| {
                serde_json::json!({
                    "freqMhz": c.freq_mhz,
                    "channel": c.channel,
                    "band": c.band,
                    "apAllowed": c.ap_allowed,
                    "blockedReason": c.blocked_reason,
                })
            })
            .collect();

        adapters_json.push(serde_json::json!({
            "phy": entry.phy,
            "interface": entry.interface,
            "type": entry.iface_type,
            "channel": entry.channel,
            "freqMhz": entry.freq_mhz,
            "width": entry.width,
            "supportsAp": caps.supports_ap,
            "supportsApSta": caps.supports_ap_sta,
            "maxConcurrentChannels": caps.max_concurrent_channels,
            "supportsP2pGoConcurrent": caps.supports_p2p_go_concurrent,
            "usable24GhzCount": usable_24,
            "usable5GhzCount": usable_5,
            "currentChannelBlockedReason": current_channel_blocked_reason,
            "regDomain": reg_domain,
            "bands": bands_json,
        }));
    }

    let route_output = run_readonly_stdout("ip", &["-4", "route", "show"]).unwrap_or_default();
    let default_interface = parse_default_route_iface(&route_output);
    let suggested_subnet = pick_suggested_subnet(&route_output);

    let mut has_ethernet_upstream = false;
    let mut nmcli_wifi_count = 0usize;
    let mut has_nmcli_device_data = false;
    if let Some(dev_status) =
        run_readonly_stdout("nmcli", &["-t", "-f", "DEVICE,TYPE,STATE", "device", "status"])
    {
        has_nmcli_device_data = true;
        for line in dev_status.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let fields = split_nmcli_terse_line(trimmed);
            if fields.len() < 3 {
                continue;
            }
            let dev_type = fields[1].as_str();
            let dev_state = fields[2].as_str();
            if dev_type == "ethernet" && dev_state.starts_with("connected") {
                has_ethernet_upstream = true;
            } else if dev_type == "wifi" {
                nmcli_wifi_count += 1;
            }
        }
    }

    let wifi_adapter_count = if has_nmcli_device_data && nmcli_wifi_count > 0 {
        nmcli_wifi_count.max(all_wifi_phys.len())
    } else {
        all_wifi_phys.len()
    };

    let virtual_if_exists = Path::new("/sys/class/net/ttap0").exists();
    let upstream_dns = discover_upstream_dns(default_interface.as_deref());

    let ip_forward = fs::read_to_string("/proc/sys/net/ipv4/ip_forward")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| s == "0" || s == "1");
    let ipv6_available = Path::new("/sys/class/net/lo").exists() && Path::new("/proc/sys/net/ipv6").exists();
    let nm_state = query_service_state("NetworkManager.service");
    let resolved_state = query_service_state("systemd-resolved.service");
    let ufw_state = query_service_state("ufw.service");
    let firewalld_state = query_service_state("firewalld.service");
    let docker_state = query_service_state("docker.service");
    let docker_bridge_present = Path::new("/sys/class/net/docker0").exists();
    let ufw_config_enabled = read_ufw_config_enabled();
    let ufw_service_active = ufw_state == "active";
    let ufw_effective_state = match ufw_config_enabled {
        Some(true) => "enabled_in_config",
        Some(false) => "disabled",
        None => "unknown",
    };

    let mut missing_required: Vec<String> = Vec::new();
    for (present, name) in [
        (has_iw, "iw"),
        (has_hostapd, "hostapd"),
        (has_dnsmasq, "dnsmasq"),
        (has_ip, "ip"),
        (has_nmcli, "nmcli"),
    ] {
        if !present {
            missing_required.push(name.to_string());
        }
    }
    if !has_nft && !has_iptables {
        missing_required.push("nft or iptables".to_string());
    }

    let has_any_ap = !ap_capable_phys.is_empty();
    let has_dual_adapter =
        (has_ethernet_upstream && has_any_ap) || (wifi_adapter_count >= 2 && has_any_ap);

    let mode = if has_dual_adapter {
        "dual_adapter"
    } else if !ap_sta_phys.is_empty() && blocked_sta_reason.is_some() && single_card_max_ch_is_one {
        "single_card_channel_blocked"
    } else if !ap_sta_phys.is_empty() && (any_usable_channels || blocked_sta_reason.is_none()) {
        "single_card_ap_sta"
    } else {
        "unsupported_hardware"
    };

    let ready_to_start =
        matches!(mode, "dual_adapter" | "single_card_ap_sta") && missing_required.is_empty();

    let mut warnings: Vec<String> = Vec::new();
    for pkg in &missing_required {
        warnings.push(format!("{pkg} is not installed yet."));
    }
    if mode == "single_card_channel_blocked" {
        let reason_label = match blocked_sta_reason {
            Some("no_ir") => "no IR",
            Some("dfs") => "DFS / radar detection",
            Some("disabled") => "disabled",
            _ => "restricted",
        };
        let band_label = blocked_sta_freq
            .map(|f| if f >= 4900 { "5 GHz" } else { "2.4 GHz" })
            .unwrap_or("current");
        warnings.push(format!(
            "Current {band_label} channel is restricted ({reason_label}). Switching Wi-Fi to 2.4 GHz or using a second adapter/Ethernet will allow sharing."
        ));
    }
    if any_reg_domain_unset || (adapters_json.is_empty() && reg_info.global.as_deref() == Some("00")) {
        warnings.push(
            "Regulatory domain is unset (00), which can restrict 5 GHz hotspot channels."
                .to_string(),
        );
    }
    if docker_state == "active" || docker_bridge_present {
        warnings.push(
            "Docker is active; TuxTune will isolate forwarding rules when hotspot starts."
                .to_string(),
        );
    }
    if ufw_effective_state == "enabled_in_config" {
        warnings.push(
            "UFW appears enabled; TuxTune will add scoped runtime rules while the hotspot is active."
                .to_string(),
        );
    }
    if firewalld_state == "active" {
        warnings.push(
            "firewalld is active; forwarding rules will be scoped when hotspot starts."
                .to_string(),
        );
    }
    if upstream_dns.is_empty() {
        warnings.push(
            "No non-loopback upstream DNS detected; manual DNS selection may be needed."
                .to_string(),
        );
    }
    if virtual_if_exists {
        warnings.push(
            "A network interface named ttap0 already exists and will not be overwritten."
                .to_string(),
        );
    }

    let summary = if mode == "unsupported_hardware" {
        "No hotspot-capable Wi-Fi adapter was detected on this system."
    } else if mode == "single_card_channel_blocked" {
        "Your Wi-Fi card supports sharing, but its current channel cannot host a hotspot."
    } else if !missing_required.is_empty() {
        "Hardware supports a hotspot, but required system packages are missing."
    } else if mode == "dual_adapter" {
        "Ready for dual-adapter hotspot sharing."
    } else {
        "Ready for single-card Wi-Fi sharing (AP + STA)."
    };

    Ok(serde_json::json!({
        "dependencies": {
            "iw": has_iw,
            "hostapd": has_hostapd,
            "dnsmasq": has_dnsmasq,
            "nft": has_nft,
            "iptables": has_iptables,
            "ip": has_ip,
            "nmcli": has_nmcli,
            "systemdRun": has_systemd_run,
            "resolvectl": has_resolvectl,
            "getent": has_getent,
            "dnsmasqUser": dnsmasq_user,
            "dnsmasqGroup": dnsmasq_group,
            "nobodyUser": nobody_user,
            "nogroupGroup": nogroup_group,
        },
        "adapters": adapters_json,
        "upstream": {
            "defaultInterface": default_interface,
            "suggestedSubnet": suggested_subnet,
            "hasEthernetUpstream": has_ethernet_upstream,
            "wifiAdapterCount": wifi_adapter_count,
            "virtualIfExists": virtual_if_exists,
            "upstreamDns": upstream_dns,
        },
        "system": {
            "ipForward": ip_forward,
            "ipv6Available": ipv6_available,
            "services": {
                "networkManager": nm_state,
                "systemdResolved": resolved_state,
                "ufw": ufw_state,
                "firewalld": firewalld_state,
                "docker": docker_state,
            },
            "ufwState": ufw_effective_state,
            "ufwServiceActive": ufw_service_active,
            "dockerBridgePresent": docker_bridge_present,
            "ufwConfigEnabled": ufw_config_enabled,
            "firewallStateNote": "Unprivileged probe only; active nftables/iptables rules are verified with root when starting the hotspot.",
        },
        "readiness": {
            "missingRequired": missing_required,
            "mode": mode,
            "readyToStart": ready_to_start,
            "warnings": warnings,
            "summary": summary,
        },
    })
    .to_string())
}

fn hex_encode_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn validate_and_encode_ssid(ssid: &str) -> Result<String, String> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err("Network name (SSID) must be 1 to 32 bytes.".to_string());
    }
    if ssid.chars().any(|c| c.is_control()) {
        return Err("Network name (SSID) cannot contain control characters.".to_string());
    }
    Ok(hex_encode_lower(ssid.as_bytes()))
}

fn derive_wpa2_psk(ssid: &str, passphrase: &str) -> Result<String, String> {
    if passphrase.len() == 64 && passphrase.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(passphrase.to_ascii_lowercase());
    }
    if !(8..=63).contains(&passphrase.len())
        || !passphrase.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        return Err(
            "Password must be 8–63 printable ASCII characters (or 64 hex digits).".to_string(),
        );
    }

    let mut derived = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(passphrase.as_bytes(), ssid.as_bytes(), 4096, &mut derived);
    Ok(hex_encode_lower(&derived))
}

fn validate_hotspot_subnet(
    subnet: &str,
    route_output: &str,
) -> Result<(String, String, String, String), String> {
    let trimmed = subnet.trim();
    let Some((ip_str, prefix_str)) = trimmed.split_once('/') else {
        return Err("Subnet must be an IPv4 /24 CIDR (e.g., 10.42.0.0/24).".to_string());
    };
    if prefix_str != "24" {
        return Err("Only /24 subnets are supported for hotspot sharing.".to_string());
    }
    let ip = ip_str
        .parse::<Ipv4Addr>()
        .map_err(|_| "Invalid IPv4 subnet address.".to_string())?;
    let octets = ip.octets();
    if octets[3] != 0 {
        return Err("Subnet address must end in .0/24.".to_string());
    }

    let is_rfc1918 = octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168);
    if !is_rfc1918 {
        return Err("Hotspot subnet must be inside a private RFC1918 range.".to_string());
    }

    let (cand_start, cand_end) = ipv4_cidr_range(trimmed)
        .ok_or_else(|| "Invalid subnet CIDR.".to_string())?;
    for line in route_output.lines() {
        let Some(first) = line.split_whitespace().next() else {
            continue;
        };
        if first == "default" {
            continue;
        }
        if let Some((start, end)) = ipv4_cidr_range(first) {
            if cand_start <= end && start <= cand_end {
                return Err(format!(
                    "Subnet {trimmed} conflicts with existing route {first}."
                ));
            }
        }
    }

    let base = format!("{}.{}.{}", octets[0], octets[1], octets[2]);
    Ok((
        format!("{base}.0/24"),
        format!("{base}.1"),
        format!("{base}.10"),
        format!("{base}.200"),
    ))
}

fn parse_hotspot_clients(station_dump: &str, neigh_output: &str) -> Vec<serde_json::Value> {
    let mut ip_by_mac: HashMap<String, String> = HashMap::new();
    for line in neigh_output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() >= 3 {
            if let Ok(ip) = tokens[0].parse::<Ipv4Addr>() {
                if let Some(pos) = tokens.iter().position(|&t| t == "lladdr") {
                    if let Some(mac) = tokens.get(pos + 1) {
                        ip_by_mac.insert(mac.to_ascii_lowercase(), ip.to_string());
                    }
                }
            }
        }
    }

    let mut clients = Vec::new();
    let mut current_mac: Option<String> = None;
    let mut signal_dbm: Option<i32> = None;
    let mut rx_bytes: Option<u64> = None;
    let mut tx_bytes: Option<u64> = None;

    let flush = |clients: &mut Vec<serde_json::Value>,
                 mac: &mut Option<String>,
                 sig: &mut Option<i32>,
                 rx: &mut Option<u64>,
                 tx: &mut Option<u64>| {
        if let Some(m) = mac.take() {
            let ip = ip_by_mac.get(&m).cloned();
            clients.push(serde_json::json!({
                "mac": m,
                "ip": ip,
                "signalDbm": sig.take(),
                "rxBytes": rx.take(),
                "txBytes": tx.take(),
            }));
        }
    };

    for raw_line in station_dump.lines() {
        let trimmed = raw_line.trim();
        if let Some(rest) = trimmed.strip_prefix("Station ") {
            flush(
                &mut clients,
                &mut current_mac,
                &mut signal_dbm,
                &mut rx_bytes,
                &mut tx_bytes,
            );
            if let Some(mac) = rest.split_whitespace().next() {
                current_mac = Some(mac.to_ascii_lowercase());
            }
        } else if current_mac.is_some() {
            if let Some(rest) = trimmed.strip_prefix("rx bytes:") {
                rx_bytes = rest.trim().parse::<u64>().ok();
            } else if let Some(rest) = trimmed.strip_prefix("tx bytes:") {
                tx_bytes = rest.trim().parse::<u64>().ok();
            } else if let Some(rest) = trimmed.strip_prefix("signal:") {
                signal_dbm = rest
                    .split_whitespace()
                    .next()
                    .and_then(|t| t.parse::<i32>().ok());
            }
        }
    }

    flush(
        &mut clients,
        &mut current_mac,
        &mut signal_dbm,
        &mut rx_bytes,
        &mut tx_bytes,
    );
    clients
}

fn parse_iw_ap_info(output: &str) -> (Option<String>, Option<u32>, Option<u32>) {
    let mut ssid = None;
    let mut channel = None;
    let mut freq_mhz = None;
    for raw_line in output.lines() {
        let trimmed = raw_line.trim();
        if let Some(rest) = trimmed.strip_prefix("ssid ") {
            ssid = Some(rest.trim().to_string());
        } else if let Some(rest) = trimmed.strip_prefix("channel ") {
            if let Some(ch) = rest.split_whitespace().next() {
                channel = ch.parse::<u32>().ok();
            }
            if let Some(freq_part) = rest.split('(').nth(1) {
                let num = freq_part.split_whitespace().next().unwrap_or("");
                if let Ok(f) = num.parse::<f64>() {
                    if f.is_finite() && f > 0.0 {
                        freq_mhz = Some(f.round() as u32);
                    }
                }
            }
        }
    }
    (ssid, channel, freq_mhz)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn start_hotspot(ssid: String,
    passphrase: String,
    ap_phy: String,
    upstream_iface: String,
    sta_iface: Option<String>,
    channel: Option<u16>,
    band: Option<String>,
    subnet: String,
    ap_isolate: bool,
    allow_lan: bool,) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || start_hotspot_impl(ssid, passphrase, ap_phy, upstream_iface, sta_iface, channel, band, subnet, ap_isolate, allow_lan))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

#[allow(clippy::too_many_arguments)]
fn start_hotspot_impl(
    ssid: String,
    passphrase: String,
    ap_phy: String,
    upstream_iface: String,
    sta_iface: Option<String>,
    channel: Option<u16>,
    band: Option<String>,
    subnet: String,
    ap_isolate: bool,
    allow_lan: bool,
) -> Result<String, String> {
    let ssid_hex = validate_and_encode_ssid(&ssid)?;
    let wpa_psk = derive_wpa2_psk(&ssid, &passphrase)?;

    if !is_valid_phy_name(&ap_phy) {
        return Err("Invalid wireless adapter identifier.".to_string());
    }
    if !is_valid_iface_name(&upstream_iface) {
        return Err("Invalid upstream interface name.".to_string());
    }
    let sta_clean = match sta_iface {
        Some(ref s) if !s.trim().is_empty() => {
            let trimmed = s.trim();
            if !is_valid_iface_name(trimmed) {
                return Err("Invalid client Wi-Fi interface name.".to_string());
            }
            trimmed.to_string()
        }
        _ => String::new(),
    };

    let route_output = run_readonly_stdout("ip", &["-4", "route", "show"]).unwrap_or_default();
    let (subnet_norm, ap_ip, dhcp_start, dhcp_end) =
        validate_hotspot_subnet(&subnet, &route_output)?;

    // Validate band & channel against the selected phy's AP-allowed frequency list.
    let phy_info_out = run_readonly_stdout("iw", &["phy", &ap_phy, "info"])
        .ok_or_else(|| format!("Could not read capabilities for {ap_phy}."))?;
    let phy_caps = parse_iw_phy_info(&phy_info_out);
    if !phy_caps.supports_ap {
        return Err(format!("{ap_phy} does not support AP / Hotspot mode."));
    }

    let reg_info = run_readonly_stdout("iw", &["reg", "get"])
        .map(|s| parse_iw_reg_get(&s))
        .unwrap_or_default();
    let country_code = reg_info
        .per_phy
        .get(&ap_phy)
        .or(reg_info.global.as_ref())
        .filter(|cc| cc.len() == 2 && cc.as_str() != "00" && cc.bytes().all(|b| b.is_ascii_alphabetic()))
        .map(|cc| cc.to_ascii_uppercase())
        .unwrap_or_default();

    let requested_band = match band.as_deref().map(str::trim) {
        Some("") | None => None,
        Some("bg") => Some("bg"),
        Some("a") => Some("a"),
        Some(_) => return Err("Invalid band. Allowed values: bg (2.4 GHz), a (5 GHz).".to_string()),
    };

    let sta_current_freq = if !sta_clean.is_empty() {
        run_readonly_stdout("iw", &["dev"])
            .map(|s| parse_iw_dev(&s))
            .unwrap_or_default()
            .into_iter()
            .find(|e| e.interface == sta_clean)
            .and_then(|e| e.freq_mhz)
    } else {
        None
    };

    let (chosen_hw_mode, chosen_channel) = if let Some(ch) = channel {
        let Some(info) = phy_caps.channels.iter().find(|c| c.channel == Some(ch as u32)) else {
            return Err(format!("Channel {ch} is not supported by {ap_phy}."));
        };
        if !info.ap_allowed {
            let reason = info.blocked_reason.unwrap_or("restricted");
            return Err(format!(
                "Channel {ch} cannot be used for a hotspot ({reason})."
            ));
        }
        let derived_mode = match info.band {
            "2.4ghz" => "g",
            "5ghz" => "a",
            _ => return Err(format!("Channel {ch} is not in a supported band.")),
        };
        if let Some(req) = requested_band {
            if (req == "bg" && derived_mode != "g") || (req == "a" && derived_mode != "a") {
                return Err(format!("Channel {ch} does not match the selected band."));
            }
        }
        (derived_mode, ch as u32)
    } else {
        let prefer_band = match requested_band {
            Some("a") => "5ghz",
            _ => "2.4ghz",
        };
        // If single-card mode is active on an AP-allowed channel, match that channel first.
        let matching_sta = sta_current_freq.and_then(|freq| {
            phy_caps
                .channels
                .iter()
                .find(|c| c.freq_mhz == freq && c.ap_allowed && c.channel.is_some())
        });
        let picked = if requested_band.is_none() && matching_sta.is_some() {
            matching_sta
        } else {
            phy_caps
                .channels
                .iter()
                .find(|c| c.band == prefer_band && c.ap_allowed && c.channel == Some(6))
                .or_else(|| {
                    phy_caps
                        .channels
                        .iter()
                        .find(|c| c.band == prefer_band && c.ap_allowed && c.channel == Some(1))
                })
                .or_else(|| {
                    phy_caps
                        .channels
                        .iter()
                        .find(|c| c.band == prefer_band && c.ap_allowed && c.channel.is_some())
                })
                .or_else(|| {
                    phy_caps
                        .channels
                        .iter()
                        .find(|c| (c.band == "2.4ghz" || c.band == "5ghz") && c.ap_allowed && c.channel.is_some())
                })
        };
        let Some(info) = picked else {
            return Err("No AP-allowed channel is available on this adapter.".to_string());
        };
        let hw = if info.band == "5ghz" { "a" } else { "g" };
        (hw, info.channel.unwrap())
    };

    // Resolve required binaries up front from fixed root-owned system directories.
    let pkexec = resolve_bin("pkexec")?;
    let sh = resolve_bin("sh")?;
    for required in ["systemctl", "systemd-run", "iw", "ip", "nmcli", "hostapd", "dnsmasq", "getent", "rm", "mktemp", "chmod", "sync", "mv"] {
        resolve_bin(required)?;
    }

    let ap_isolate_str = if ap_isolate { "1" } else { "0" };
    let allow_lan_str = if allow_lan { "1" } else { "0" };
    let channel_str = chosen_channel.to_string();

    let _guard = acquire_pkexec_lock()?;

    // Strictly static POSIX dash-compatible script; secret wpa_psk arrives ONLY via stdin.
    let script = concat!(
        "set -eu\n",
        "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
        "LC_ALL=C\n",
        "export PATH LC_ALL\n",
        "unset IFS\n",
        "tmp=\"\"\n",
        "cleanup_boot() {\n",
        "  rc=$?\n",
        "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
        "  exit \"$rc\"\n",
        "}\n",
        "trap cleanup_boot EXIT\n",
        "trap 'exit 129' HUP\n",
        "trap 'exit 130' INT\n",
        "trap 'exit 143' TERM\n",
        "for tool in mkdir chown chmod rm mktemp sync mv iw ip nmcli hostapd dnsmasq systemctl systemd-run getent sleep kill cat grep sed sort; do\n",
        "  command -v \"$tool\" >/dev/null 2>&1 || { printf 'Missing required tool: %s\\n' \"$tool\" >&2; exit 2; }\n",
        "done\n",
        "SSID_HEX=\"$1\"\n",
        "AP_PHY=\"$2\"\n",
        "UPSTREAM_IF=\"$3\"\n",
        "STA_IF=\"$4\"\n",
        "HW_MODE=\"$5\"\n",
        "CHANNEL=\"$6\"\n",
        "COUNTRY_CODE=\"$7\"\n",
        "AP_SUBNET=\"$8\"\n",
        "AP_IP=\"$9\"\n",
        "shift 9\n",
        "DHCP_START=\"$1\"\n",
        "DHCP_END=\"$2\"\n",
        "AP_ISOLATE=\"$3\"\n",
        "ALLOW_LAN=\"$4\"\n",
        "IFS= read -r wpa_psk || { printf 'Missing PSK on stdin\\n' >&2; exit 2; }\n",
        "case \"$wpa_psk\" in\n",
        "  *[!0-9a-f]*|'') printf 'Invalid PSK format\\n' >&2; exit 2 ;;\n",
        "esac\n",
        "if [ \"${#wpa_psk}\" -ne 64 ]; then printf 'Invalid PSK length\\n' >&2; exit 2; fi\n",
        "RUN_DIR=\"/run/tuxtune\"\n",
        "if [ -L \"$RUN_DIR\" ]; then printf '/run/tuxtune must not be a symlink\\n' >&2; exit 2; fi\n",
        "umask 077\n",
        "mkdir -p \"$RUN_DIR\"\n",
        "chown 0:0 \"$RUN_DIR\"\n",
        "chmod 0700 \"$RUN_DIR\"\n",
        "if [ -e /sys/class/net/ttap0 ]; then printf 'Interface ttap0 already exists\\n' >&2; exit 2; fi\n",
        "systemctl reset-failed tuxtune-hotspot.service 2>/dev/null || true\n",
        "ORIG_IP_FWD=\"$(cat /proc/sys/net/ipv4/ip_forward 2>/dev/null || printf '0')\"\n",
        "case \"$ORIG_IP_FWD\" in 0|1) ;; *) ORIG_IP_FWD=0 ;; esac\n",
        "ORIG_STA_PS=\"\"\n",
        "if [ -n \"$STA_IF\" ]; then\n",
        "  ps_raw=\"$(iw dev \"$STA_IF\" get power_save 2>/dev/null || true)\"\n",
        "  case \"$ps_raw\" in\n",
        "    *'Power save: on'*) ORIG_STA_PS=\"on\" ;;\n",
        "    *'Power save: off'*) ORIG_STA_PS=\"off\" ;;\n",
        "  esac\n",
        "fi\n",
        "UPSTREAM_DNS=\"\"\n",
        "add_dns() {\n",
        "  cand=\"$1\"\n",
        "  case \"$cand\" in\n",
        "    127.*|0.0.0.0|'') return ;;\n",
        "    *[!0-9.]*) return ;;\n",
        "  esac\n",
        "  case \" $UPSTREAM_DNS \" in\n",
        "    *\" $cand \"*) return ;;\n",
        "  esac\n",
        "  if [ -z \"$UPSTREAM_DNS\" ]; then UPSTREAM_DNS=\"$cand\"; else UPSTREAM_DNS=\"$UPSTREAM_DNS $cand\"; fi\n",
        "}\n",
        "if command -v resolvectl >/dev/null 2>&1; then\n",
        "  for tok in $(resolvectl status 2>/dev/null | grep -E 'Current DNS Server:|DNS Servers:' | sed 's/.*://'); do\n",
        "    add_dns \"$tok\"\n",
        "  done\n",
        "fi\n",
        "if [ -z \"$UPSTREAM_DNS\" ]; then\n",
        "  for line in $(nmcli -t -f IP4.DNS device show \"$UPSTREAM_IF\" 2>/dev/null || true); do\n",
        "    add_dns \"${line#*:}\"\n",
        "  done\n",
        "fi\n",
        "if [ -z \"$UPSTREAM_DNS\" ]; then printf 'No non-loopback upstream DNS servers found\\n' >&2; exit 2; fi\n",
        "FW_BACKEND=\"iptables\"\n",
        "if command -v nft >/dev/null 2>&1; then FW_BACKEND=\"nft\"; fi\n",
        "{\n",
        "  printf \"AP_IF='ttap0'\\n\"\n",
        "  printf \"AP_PHY='%s'\\n\" \"$AP_PHY\"\n",
        "  printf \"UPSTREAM_IF='%s'\\n\" \"$UPSTREAM_IF\"\n",
        "  printf \"STA_IF='%s'\\n\" \"$STA_IF\"\n",
        "  printf \"AP_SUBNET='%s'\\n\" \"$AP_SUBNET\"\n",
        "  printf \"AP_IP='%s'\\n\" \"$AP_IP\"\n",
        "  printf \"DHCP_START='%s'\\n\" \"$DHCP_START\"\n",
        "  printf \"DHCP_END='%s'\\n\" \"$DHCP_END\"\n",
        "  printf \"ALLOW_LAN='%s'\\n\" \"$ALLOW_LAN\"\n",
        "  printf \"UPSTREAM_DNS='%s'\\n\" \"$UPSTREAM_DNS\"\n",
        "  printf \"ORIG_IP_FWD='%s'\\n\" \"$ORIG_IP_FWD\"\n",
        "  printf \"ORIG_STA_PS='%s'\\n\" \"$ORIG_STA_PS\"\n",
        "  printf \"FW_BACKEND='%s'\\n\" \"$FW_BACKEND\"\n",
        "  printf \"CREATED_NM_CONF='0'\\n\"\n",
        "  printf \"CREATED_AP='0'\\n\"\n",
        "} > \"$RUN_DIR/state.env\"\n",
        "chmod 0600 \"$RUN_DIR/state.env\"\n",
        "{\n",
        "  printf 'interface=ttap0\\n'\n",
        "  printf 'driver=nl80211\\n'\n",
        "  printf 'ssid2=%s\\n' \"$SSID_HEX\"\n",
        "  printf 'hw_mode=%s\\n' \"$HW_MODE\"\n",
        "  printf 'channel=%s\\n' \"$CHANNEL\"\n",
        "  if [ -n \"$COUNTRY_CODE\" ]; then printf 'country_code=%s\\n' \"$COUNTRY_CODE\"; fi\n",
        "  printf 'wmm_enabled=1\\n'\n",
        "  printf 'ieee80211n=1\\n'\n",
        "  printf 'wpa=2\\n'\n",
        "  printf 'wpa_key_mgmt=WPA-PSK\\n'\n",
        "  printf 'rsn_pairwise=CCMP\\n'\n",
        "  printf 'wpa_psk=%s\\n' \"$wpa_psk\"\n",
        "  printf 'ap_isolate=%s\\n' \"$AP_ISOLATE\"\n",
        "} > \"$RUN_DIR/hostapd.conf\"\n",
        "chmod 0600 \"$RUN_DIR/hostapd.conf\"\n",
        "unset wpa_psk\n",
        "cat <<'EOF' > \"$RUN_DIR/cleanup.sh\"\n",
        "#!/bin/sh\n",
        "set -u\n",
        "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
        "LC_ALL=C\n",
        "export PATH LC_ALL\n",
        "unset IFS\n",
        "RUN_DIR=\"/run/tuxtune\"\n",
        "rm -f \"$RUN_DIR/hostapd.conf\" \"$RUN_DIR/hostapd.log\"\n",
        "if [ -f \"$RUN_DIR/state.env\" ]; then\n",
        "  . \"$RUN_DIR/state.env\"\n",
        "fi\n",
        "for pidfile in \"$RUN_DIR/dnsmasq.pid\" \"$RUN_DIR/hostapd.pid\"; do\n",
        "  if [ -f \"$pidfile\" ]; then\n",
        "    pid=\"$(cat \"$pidfile\" 2>/dev/null || true)\"\n",
        "    case \"$pid\" in ''|*[!0-9]*) ;; *)\n",
        "      kill -TERM \"$pid\" 2>/dev/null || true\n",
        "      i=0\n",
        "      while kill -0 \"$pid\" 2>/dev/null && [ \"$i\" -lt 10 ]; do sleep 0.1; i=$((i+1)); done\n",
        "      kill -KILL \"$pid\" 2>/dev/null || true\n",
        "    ;; esac\n",
        "  fi\n",
        "done\n",
        "if command -v nft >/dev/null 2>&1; then\n",
        "  nft delete table inet tuxtune_hotspot 2>/dev/null || true\n",
        "fi\n",
        "for ipt in /usr/sbin/iptables /usr/sbin/iptables-legacy; do\n",
        "  [ -x \"$ipt\" ] || continue\n",
        "  for spec in 'filter:INPUT' 'filter:FORWARD' 'filter:DOCKER-USER' 'nat:POSTROUTING'; do\n",
        "    tbl=\"${spec%%:*}\"\n",
        "    chain=\"${spec#*:}\"\n",
        "    nums=\"$(\"$ipt\" -t \"$tbl\" -L \"$chain\" --line-numbers -n 2>/dev/null | grep 'tuxtune-hotspot' | sed 's/ .*//' | sort -rn || true)\"\n",
        "    for num in $nums; do\n",
        "      case \"$num\" in ''|*[!0-9]*) continue ;; esac\n",
        "      \"$ipt\" -t \"$tbl\" -D \"$chain\" \"$num\" 2>/dev/null || true\n",
        "    done\n",
        "  done\n",
        "  \"$ipt\" -t filter -F TUXTUNE_HS_IN 2>/dev/null || true\n",
        "  \"$ipt\" -t filter -X TUXTUNE_HS_IN 2>/dev/null || true\n",
        "  \"$ipt\" -t filter -F TUXTUNE_HS_FWD 2>/dev/null || true\n",
        "  \"$ipt\" -t filter -X TUXTUNE_HS_FWD 2>/dev/null || true\n",
        "done\n",
        "if [ \"${CREATED_AP:-0}\" = \"1\" ] && [ -e /sys/class/net/ttap0 ]; then\n",
        "  iw dev ttap0 del 2>/dev/null || true\n",
        "fi\n",
        "if [ \"${CREATED_NM_CONF:-0}\" = \"1\" ]; then\n",
        "  rm -f /run/NetworkManager/conf.d/zz-tuxtune-unmanaged.conf\n",
        "  nmcli general reload conf 2>/dev/null || true\n",
        "fi\n",
        "if [ -n \"${ORIG_IP_FWD:-}\" ] && [ -w /proc/sys/net/ipv4/ip_forward ]; then\n",
        "  printf '%s' \"$ORIG_IP_FWD\" > /proc/sys/net/ipv4/ip_forward 2>/dev/null || true\n",
        "fi\n",
        "if [ -n \"${STA_IF:-}\" ] && [ -n \"${ORIG_STA_PS:-}\" ]; then\n",
        "  iw dev \"$STA_IF\" set power_save \"$ORIG_STA_PS\" 2>/dev/null || true\n",
        "fi\n",
        "rm -f \"$RUN_DIR/dnsmasq.pid\" \"$RUN_DIR/hostapd.pid\" \"$RUN_DIR/status\" \"$RUN_DIR/state.env\"\n",
        "rm -f /run/tuxtune/run.sh /run/tuxtune/cleanup.sh\n",
        "exit 0\n",
        "EOF\n",
        "chmod 0700 \"$RUN_DIR/cleanup.sh\"\n",
        "cat <<'EOF' > \"$RUN_DIR/run.sh\"\n",
        "#!/bin/sh\n",
        "set -eu\n",
        "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
        "LC_ALL=C\n",
        "export PATH LC_ALL\n",
        "unset IFS\n",
        "RUN_DIR=\"/run/tuxtune\"\n",
        "tmp=\"\"\n",
        ". \"$RUN_DIR/state.env\"\n",
        "fail() {\n",
        "  printf 'failed:%s\\n' \"$1\" > \"$RUN_DIR/status\"\n",
        "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
        "  exit 1\n",
        "}\n",
        "trap 'if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi' EXIT\n",
        "set_state_flag() {\n",
        "  key=\"$1\"; val=\"$2\"\n",
        "  sed -i \"s/^${key}=.*/${key}='${val}'/\" \"$RUN_DIR/state.env\"\n",
        "}\n",
        "umask 077\n",
        "mkdir -p /run/NetworkManager/conf.d\n",
        "tmp=\"$(mktemp /run/NetworkManager/conf.d/.tuxtune.XXXXXX)\"\n",
        "printf '[keyfile]\\nunmanaged-devices=interface-name:ttap0\\n' > \"$tmp\"\n",
        "chmod 0644 \"$tmp\"\n",
        "sync \"$tmp\"\n",
        "mv -f \"$tmp\" /run/NetworkManager/conf.d/zz-tuxtune-unmanaged.conf\n",
        "tmp=\"\"\n",
        "set_state_flag CREATED_NM_CONF 1\n",
        "nmcli general reload conf 2>/dev/null || systemctl reload NetworkManager 2>/dev/null || true\n",
        "if ! iw phy \"$AP_PHY\" interface add ttap0 type __ap; then\n",
        "  fail \"Could not create virtual hotspot interface\"\n",
        "fi\n",
        "set_state_flag CREATED_AP 1\n",
        "if [ -n \"$STA_IF\" ] && [ -r \"/sys/class/net/$STA_IF/address\" ] && [ -r /sys/class/net/ttap0/address ]; then\n",
        "  sta_mac=\"$(cat \"/sys/class/net/$STA_IF/address\")\"\n",
        "  ap_mac=\"$(cat /sys/class/net/ttap0/address)\"\n",
        "  if [ \"$sta_mac\" = \"$ap_mac\" ]; then\n",
        "    b1=\"$(( (0x${ap_mac%%:*} | 0x02) & 0xfe ))\"\n",
        "    rest=\"${ap_mac#*:}\"\n",
        "    mid=\"${rest%:*}\"\n",
        "    last=\"$(( 0x${ap_mac##*:} ^ 0x02 ))\"\n",
        "    new_mac=\"$(printf '%02x:%s:%02x' \"$b1\" \"$mid\" \"$last\")\"\n",
        "    ip link set ttap0 address \"$new_mac\" || true\n",
        "  fi\n",
        "fi\n",
        "nmcli device set ttap0 managed no 2>/dev/null || true\n",
        "if [ -w /proc/sys/net/ipv6/conf/ttap0/disable_ipv6 ]; then\n",
        "  printf '1' > /proc/sys/net/ipv6/conf/ttap0/disable_ipv6 2>/dev/null || true\n",
        "fi\n",
        "if [ -n \"$STA_IF\" ]; then\n",
        "  iw dev \"$STA_IF\" set power_save off 2>/dev/null || true\n",
        "fi\n",
        ": > \"$RUN_DIR/hostapd.log\"\n",
        "chmod 0600 \"$RUN_DIR/hostapd.log\"\n",
        "hostapd -t \"$RUN_DIR/hostapd.conf\" > \"$RUN_DIR/hostapd.log\" 2>&1 &\n",
        "hp_pid=$!\n",
        "printf '%s\\n' \"$hp_pid\" > \"$RUN_DIR/hostapd.pid\"\n",
        "ready_ap=0\n",
        "i=0\n",
        "while [ \"$i\" -lt 120 ]; do\n",
        "  if ! kill -0 \"$hp_pid\" 2>/dev/null; then\n",
        "    fail \"hostapd exited before enabling AP\"\n",
        "  fi\n",
        "  if grep -q 'AP-ENABLED' \"$RUN_DIR/hostapd.log\" 2>/dev/null; then\n",
        "    ready_ap=1\n",
        "    break\n",
        "  fi\n",
        "  sleep 0.1\n",
        "  i=$((i+1))\n",
        "done\n",
        "if [ \"$ready_ap\" -ne 1 ]; then\n",
        "  fail \"Timed out waiting for hotspot radio to start\"\n",
        "fi\n",
        "ip addr replace \"${AP_IP}/24\" dev ttap0 || fail \"Could not assign IP to ttap0\"\n",
        "ip link set ttap0 up || fail \"Could not bring up ttap0\"\n",
        "ip -4 addr show dev ttap0 | grep -q \"$AP_IP\" || fail \"Hotspot IP verification failed\"\n",
        "printf '1' > /proc/sys/net/ipv4/ip_forward || fail \"Could not enable IPv4 forwarding\"\n",
        "if [ \"$FW_BACKEND\" = \"nft\" ]; then\n",
        "  nft delete table inet tuxtune_hotspot 2>/dev/null || true\n",
        "  lan_rules=''\n",
        "  if [ \"$ALLOW_LAN\" != \"1\" ]; then\n",
        "    lan_rules='ip daddr { 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16, 100.64.0.0/10 } drop'\n",
        "  fi\n",
        "  nft -f - <<NFTEOF || fail \"Could not apply nftables isolation rules\"\n",
        "table inet tuxtune_hotspot {\n",
        "  chain tt_input {\n",
        "    ct state established,related accept\n",
        "    udp dport 67 accept\n",
        "    udp dport 53 accept\n",
        "    tcp dport 53 accept\n",
        "    ip protocol icmp icmp type { echo-request, destination-unreachable, time-exceeded, parameter-problem } accept\n",
        "    drop\n",
        "  }\n",
        "  chain tt_forward {\n",
        "    tcp flags syn tcp option maxseg size set rt mtu\n",
        "    iifname \"ttap0\" $lan_rules\n",
        "    iifname \"ttap0\" oifname \"$UPSTREAM_IF\" accept\n",
        "    iifname \"$UPSTREAM_IF\" oifname \"ttap0\" ct state established,related accept\n",
        "    drop\n",
        "  }\n",
        "  chain input {\n",
        "    type filter hook input priority 0; policy accept;\n",
        "    iifname \"ttap0\" jump tt_input\n",
        "  }\n",
        "  chain forward {\n",
        "    type filter hook forward priority 0; policy accept;\n",
        "    iifname \"ttap0\" jump tt_forward\n",
        "    oifname \"ttap0\" jump tt_forward\n",
        "  }\n",
        "  chain postrouting {\n",
        "    type nat hook postrouting priority srcnat; policy accept;\n",
        "    ip saddr $AP_SUBNET oifname \"$UPSTREAM_IF\" masquerade\n",
        "  }\n",
        "}\n",
        "NFTEOF\n",
        "else\n",
        "  ipt=/usr/sbin/iptables\n",
        "  [ -x \"$ipt\" ] || fail \"Neither nft nor iptables is available\"\n",
        "  \"$ipt\" -N TUXTUNE_HS_IN 2>/dev/null || \"$ipt\" -F TUXTUNE_HS_IN\n",
        "  \"$ipt\" -A TUXTUNE_HS_IN -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT\n",
        "  \"$ipt\" -A TUXTUNE_HS_IN -p udp --dport 67 -j ACCEPT\n",
        "  \"$ipt\" -A TUXTUNE_HS_IN -p udp --dport 53 -j ACCEPT\n",
        "  \"$ipt\" -A TUXTUNE_HS_IN -p tcp --dport 53 -j ACCEPT\n",
        "  \"$ipt\" -A TUXTUNE_HS_IN -p icmp -j ACCEPT\n",
        "  \"$ipt\" -A TUXTUNE_HS_IN -j DROP\n",
        "  \"$ipt\" -I INPUT 1 -i ttap0 -m comment --comment tuxtune-hotspot -j TUXTUNE_HS_IN\n",
        "  \"$ipt\" -N TUXTUNE_HS_FWD 2>/dev/null || \"$ipt\" -F TUXTUNE_HS_FWD\n",
        "  \"$ipt\" -A TUXTUNE_HS_FWD -p tcp --tcp-flags SYN,RST SYN -j TCPMSS --clamp-mss-to-pmtu\n",
        "  if [ \"$ALLOW_LAN\" != \"1\" ]; then\n",
        "    for net in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10; do\n",
        "      \"$ipt\" -A TUXTUNE_HS_FWD -i ttap0 -d \"$net\" -j DROP\n",
        "    done\n",
        "  fi\n",
        "  \"$ipt\" -A TUXTUNE_HS_FWD -i ttap0 -o \"$UPSTREAM_IF\" -j ACCEPT\n",
        "  \"$ipt\" -A TUXTUNE_HS_FWD -i \"$UPSTREAM_IF\" -o ttap0 -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT\n",
        "  \"$ipt\" -A TUXTUNE_HS_FWD -j DROP\n",
        "  \"$ipt\" -I FORWARD 1 -i ttap0 -m comment --comment tuxtune-hotspot -j TUXTUNE_HS_FWD\n",
        "  \"$ipt\" -I FORWARD 1 -o ttap0 -m comment --comment tuxtune-hotspot -j TUXTUNE_HS_FWD\n",
        "  \"$ipt\" -t nat -I POSTROUTING 1 -s \"$AP_SUBNET\" -o \"$UPSTREAM_IF\" -m comment --comment tuxtune-hotspot -j MASQUERADE\n",
        "fi\n",
        "for ipt in /usr/sbin/iptables /usr/sbin/iptables-legacy; do\n",
        "  [ -x \"$ipt\" ] || continue\n",
        "  if \"$ipt\" -L DOCKER-USER -n >/dev/null 2>&1; then\n",
        "    \"$ipt\" -I DOCKER-USER 1 -i \"$UPSTREAM_IF\" -o ttap0 -m conntrack --ctstate ESTABLISHED,RELATED -m comment --comment tuxtune-hotspot -j ACCEPT 2>/dev/null || true\n",
        "    \"$ipt\" -I DOCKER-USER 1 -i ttap0 -o \"$UPSTREAM_IF\" -m comment --comment tuxtune-hotspot -j ACCEPT 2>/dev/null || true\n",
        "  fi\n",
        "  in_hdr=\"$(\"$ipt\" -S INPUT 2>/dev/null | sed -n '1p' || true)\"\n",
        "  if [ \"$in_hdr\" = \"-P INPUT DROP\" ] || [ \"$in_hdr\" = \"-P INPUT REJECT\" ] || \"$ipt\" -L ufw-before-input -n >/dev/null 2>&1; then\n",
        "    \"$ipt\" -I INPUT 1 -i ttap0 -p icmp -m comment --comment tuxtune-hotspot -j ACCEPT 2>/dev/null || true\n",
        "    \"$ipt\" -I INPUT 1 -i ttap0 -p tcp --dport 53 -m comment --comment tuxtune-hotspot -j ACCEPT 2>/dev/null || true\n",
        "    \"$ipt\" -I INPUT 1 -i ttap0 -p udp --dport 53 -m comment --comment tuxtune-hotspot -j ACCEPT 2>/dev/null || true\n",
        "    \"$ipt\" -I INPUT 1 -i ttap0 -p udp --dport 67 -m comment --comment tuxtune-hotspot -j ACCEPT 2>/dev/null || true\n",
        "    \"$ipt\" -I INPUT 1 -i ttap0 -m conntrack --ctstate ESTABLISHED,RELATED -m comment --comment tuxtune-hotspot -j ACCEPT 2>/dev/null || true\n",
        "  fi\n",
        "  fwd_hdr=\"$(\"$ipt\" -S FORWARD 2>/dev/null | sed -n '1p' || true)\"\n",
        "  if [ \"$fwd_hdr\" = \"-P FORWARD DROP\" ] || [ \"$fwd_hdr\" = \"-P FORWARD REJECT\" ] || \"$ipt\" -L ufw-before-forward -n >/dev/null 2>&1; then\n",
        "    \"$ipt\" -I FORWARD 1 -i \"$UPSTREAM_IF\" -o ttap0 -m conntrack --ctstate ESTABLISHED,RELATED -m comment --comment tuxtune-hotspot -j ACCEPT 2>/dev/null || true\n",
        "    \"$ipt\" -I FORWARD 1 -i ttap0 -o \"$UPSTREAM_IF\" -m comment --comment tuxtune-hotspot -j ACCEPT 2>/dev/null || true\n",
        "  fi\n",
        "done\n",
        "DNS_USER=\"\"\n",
        "DNS_GROUP=\"\"\n",
        "if getent passwd dnsmasq >/dev/null 2>&1; then DNS_USER=\"dnsmasq\"; elif getent passwd nobody >/dev/null 2>&1; then DNS_USER=\"nobody\"; fi\n",
        "if getent group dnsmasq >/dev/null 2>&1; then DNS_GROUP=\"dnsmasq\"; elif getent group nogroup >/dev/null 2>&1; then DNS_GROUP=\"nogroup\"; fi\n",
        "set -- --no-daemon --conf-file=/dev/null --interface=ttap0 --listen-address=\"$AP_IP\" --bind-interfaces --except-interface=lo --stop-dns-rebind --no-resolv --dhcp-range=\"${DHCP_START},${DHCP_END},255.255.255.0,12h\" --dhcp-option=\"option:router,${AP_IP}\" --dhcp-option=\"option:dns-server,${AP_IP}\" --leasefile-ro --pid-file=\"$RUN_DIR/dnsmasq.pid\"\n",
        "if [ -n \"$DNS_USER\" ]; then set -- \"$@\" --user=\"$DNS_USER\"; fi\n",
        "if [ -n \"$DNS_GROUP\" ]; then set -- \"$@\" --group=\"$DNS_GROUP\"; fi\n",
        "for srv in $UPSTREAM_DNS; do set -- \"$@\" --server=\"$srv\"; done\n",
        "dnsmasq \"$@\" >/dev/null 2>&1 &\n",
        "dm_pid=$!\n",
        "printf '%s\\n' \"$dm_pid\" > \"$RUN_DIR/dnsmasq.pid\"\n",
        "sleep 0.3\n",
        "if ! kill -0 \"$dm_pid\" 2>/dev/null; then fail \"dnsmasq failed to start\"; fi\n",
        "printf 'ready\\n' > \"$RUN_DIR/status\"\n",
        "while kill -0 \"$hp_pid\" 2>/dev/null && kill -0 \"$dm_pid\" 2>/dev/null; do\n",
        "  sleep 1\n",
        "done\n",
        "exit 1\n",
        "EOF\n",
        "chmod 0700 \"$RUN_DIR/run.sh\"\n",
        "rm -f \"$RUN_DIR/status\"\n",
        "systemd-run --unit=tuxtune-hotspot --property=KillMode=control-group --property=ExecStopPost=\"$RUN_DIR/cleanup.sh\" \"$RUN_DIR/run.sh\" >/dev/null\n",
        "i=0\n",
        "while [ \"$i\" -lt 150 ]; do\n",
        "  if [ -f \"$RUN_DIR/status\" ]; then\n",
        "    st=\"$(cat \"$RUN_DIR/status\" 2>/dev/null || true)\"\n",
        "    if [ \"$st\" = \"ready\" ]; then\n",
        "      exit 0\n",
        "    fi\n",
        "    systemctl stop tuxtune-hotspot.service 2>/dev/null || true\n",
        "    printf '%s\\n' \"${st#failed:}\" >&2\n",
        "    exit 1\n",
        "  fi\n",
        "  sleep 0.1\n",
        "  i=$((i+1))\n",
        "done\n",
        "systemctl stop tuxtune-hotspot.service 2>/dev/null || true\n",
        "printf 'Timed out starting hotspot\\n' >&2\n",
        "exit 1\n",
    );

    let mut child = Command::new(pkexec)
        .arg(sh)
        .arg("-c")
        .arg(script)
        .arg("_")
        .arg(&ssid_hex)
        .arg(&ap_phy)
        .arg(&upstream_iface)
        .arg(&sta_clean)
        .arg(chosen_hw_mode)
        .arg(&channel_str)
        .arg(&country_code)
        .arg(&subnet_norm)
        .arg(&ap_ip)
        .arg(&dhcp_start)
        .arg(&dhcp_end)
        .arg(ap_isolate_str)
        .arg(allow_lan_str)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("pkexec (start hotspot): {err}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let mut psk_line = String::with_capacity(65);
        psk_line.push_str(&wpa_psk);
        psk_line.push('\n');
        let write_res = stdin.write_all(psk_line.as_bytes());
        drop(stdin);
        if let Err(err) = write_res {
            let _ = child.wait();
            return Err(format!("Failed sending hotspot credentials: {err}"));
        }
    } else {
        let _ = child.wait();
        return Err("Failed to open stdin for pkexec.".to_string());
    }

    run_pkexec_output(child.wait_with_output(), "pkexec (start hotspot)")?;

    Ok(format!(
        "Hotspot started on channel {chosen_channel} ({subnet_norm})"
    ))
}

#[tauri::command]
pub async fn stop_hotspot() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || stop_hotspot_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn stop_hotspot_impl() -> Result<String, String> {
    let _guard = acquire_pkexec_lock()?;
    let pkexec = resolve_bin("pkexec")?;
    let sh = resolve_bin("sh")?;

    let script = concat!(
        "set -eu\n",
        "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
        "LC_ALL=C\n",
        "export PATH LC_ALL\n",
        "unset IFS\n",
        "systemctl stop tuxtune-hotspot.service 2>/dev/null || true\n",
        "systemctl reset-failed tuxtune-hotspot.service 2>/dev/null || true\n",
        "if [ ! -L /run/tuxtune/cleanup.sh ] && [ -f /run/tuxtune/cleanup.sh ] && [ -x /run/tuxtune/cleanup.sh ]; then\n",
        "  /run/tuxtune/cleanup.sh || true\n",
        "fi\n",
    );

    run_pkexec_output(
        Command::new(pkexec)
            .arg(sh)
            .arg("-c")
            .arg(script)
            .output(),
        "pkexec (stop hotspot)",
    )?;

    Ok("Hotspot stopped".to_string())
}

#[tauri::command]
pub async fn get_hotspot_status() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_hotspot_status_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_hotspot_status_impl() -> Result<String, String> {
    // Strictly unprivileged, read-only, never reads /run/tuxtune/.
    let service_state = query_service_state("tuxtune-hotspot.service");
    let active = service_state == "active" && Path::new("/sys/class/net/ttap0").exists();

    if !active {
        return Ok(serde_json::json!({
            "active": false,
            "serviceState": service_state,
            "interface": "ttap0",
            "ssid": null,
            "channel": null,
            "freqMhz": null,
            "clients": [],
        })
        .to_string());
    }

    let (ssid, channel, freq_mhz) = run_readonly_stdout("iw", &["dev", "ttap0", "info"])
        .map(|s| parse_iw_ap_info(&s))
        .unwrap_or((None, None, None));

    let station_dump =
        run_readonly_stdout("iw", &["dev", "ttap0", "station", "dump"]).unwrap_or_default();
    let neigh_out =
        run_readonly_stdout("ip", &["neigh", "show", "dev", "ttap0"]).unwrap_or_default();
    let clients = parse_hotspot_clients(&station_dump, &neigh_out);

    Ok(serde_json::json!({
        "active": true,
        "serviceState": service_state,
        "interface": "ttap0",
        "ssid": ssid,
        "channel": channel,
        "freqMhz": freq_mhz,
        "clients": clients,
    })
    .to_string())
}

fn read_sysfs_capped(path: &Path, max_bytes: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
    let s = String::from_utf8_lossy(&buf);
    let trimmed = s.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn is_valid_sysfs_entry_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

fn cmp_natural(a: &str, b: &str) -> Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let (mut i, mut j) = (0usize, 0usize);

    while i < ab.len() && j < bb.len() {
        let a_digit = ab[i].is_ascii_digit();
        let b_digit = bb[j].is_ascii_digit();
        if a_digit && b_digit {
            let a_start = i;
            let b_start = j;
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let a_num_s = std::str::from_utf8(&ab[a_start..i]).unwrap_or("0");
            let b_num_s = std::str::from_utf8(&bb[b_start..j]).unwrap_or("0");
            let a_num = a_num_s.trim_start_matches('0');
            let b_num = b_num_s.trim_start_matches('0');
            let ord = a_num.len().cmp(&b_num.len()).then_with(|| a_num.cmp(b_num));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ord = ab[i].cmp(&bb[j]);
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }

    ab.len().cmp(&bb.len())
}

fn list_sysfs_entries(dir: &Path) -> Vec<String> {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<String> = read_dir
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| is_valid_sysfs_entry_name(name))
        .collect();
    entries.sort_by(|a, b| cmp_natural(a, b));
    entries
}

fn is_runtime_suspended(status: Option<&str>) -> bool {
    matches!(status, Some("suspended") | Some("suspending") | Some("resuming"))
}

fn is_device_suspended(dir: &Path) -> bool {
    let status = read_sysfs_capped(&dir.join("device/power/runtime_status"), 64);
    is_runtime_suspended(status.as_deref())
}

fn map_gpu_vendor(vendor_id: Option<&str>) -> &'static str {
    let Some(raw) = vendor_id else {
        return "Unknown";
    };
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "0x8086" => "Intel",
        "0x1002" => "AMD",
        "0x10de" => "NVIDIA",
        "0x1af4" => "VirtIO",
        "0x15ad" => "VMware",
        "0x1b36" => "QEMU",
        _ => "Other",
    }
}

fn parse_powerprofilesctl_list(output: &str) -> (Vec<String>, Option<String>) {
    let mut profiles = Vec::new();
    let mut active = None;

    for raw_line in output.lines() {
        if raw_line.trim().is_empty() {
            continue;
        }
        let leading_spaces = raw_line.len() - raw_line.trim_start_matches(' ').len();
        if leading_spaces > 2 || raw_line.starts_with('\t') {
            continue;
        }
        let mut s = raw_line.trim_start_matches(' ');
        let is_active = if let Some(rest) = s.strip_prefix("* ") {
            s = rest;
            true
        } else {
            false
        };
        let Some(slug) = s.trim_end().strip_suffix(':') else {
            continue;
        };
        if slug.is_empty()
            || !slug
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            continue;
        }
        if is_active {
            active = Some(slug.to_string());
        }
        profiles.push(slug.to_string());
    }

    (profiles, active)
}

fn compute_battery_health(full: Option<i64>, full_design: Option<i64>) -> Option<f64> {
    let (f, d) = (full?, full_design?);
    if f <= 0 || d <= 0 {
        return None;
    }
    let pct = (f as f64) / (d as f64) * 100.0;
    if !pct.is_finite() || !(0.0..=150.0).contains(&pct) {
        return None;
    }
    Some((pct * 10.0).round() / 10.0)
}

fn compute_power_draw_watts(
    power_now: Option<i64>,
    current_now: Option<i64>,
    voltage_now: Option<i64>,
) -> Option<f64> {
    if let Some(p) = power_now {
        let w = (p.unsigned_abs() as f64) / 1_000_000.0;
        if w.is_finite() {
            return Some((w * 100.0).round() / 100.0);
        }
    }
    if let (Some(c), Some(v)) = (current_now, voltage_now) {
        let w = (c.unsigned_abs() as f64) * (v.unsigned_abs() as f64) / 1_000_000_000_000.0;
        if w.is_finite() {
            return Some((w * 100.0).round() / 100.0);
        }
    }
    None
}

fn normalize_pci_bus_id(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let mut parts = lower.splitn(2, ':');
    let domain = parts.next().unwrap_or("");
    let Some(rest) = parts.next() else {
        return lower;
    };
    let domain_trimmed = domain.trim_start_matches('0');
    let domain_norm = if domain_trimmed.is_empty() {
        "0"
    } else {
        domain_trimmed
    };
    format!("{domain_norm}:{rest}")
}

fn parse_nvidia_float(field: &str) -> Option<f64> {
    let trimmed = field.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("[N/A]")
        || trimmed.eq_ignore_ascii_case("[Not Supported]")
        || trimmed.eq_ignore_ascii_case("N/A")
    {
        return None;
    }
    let val = trimmed.parse::<f64>().ok()?;
    if val.is_finite() {
        Some((val * 10.0).round() / 10.0)
    } else {
        None
    }
}

fn parse_nvidia_smi_csv(output: &str) -> Vec<serde_json::Value> {
    let mut rows = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if cols.len() < 7 {
            continue;
        }
        let bus_id = normalize_pci_bus_id(cols[0]);
        let name = if cols[1].is_empty() || cols[1].eq_ignore_ascii_case("[N/A]") {
            None
        } else {
            Some(cols[1].to_string())
        };
        rows.push(serde_json::json!({
            "pciBusId": bus_id,
            "name": name,
            "tempC": parse_nvidia_float(cols[2]),
            "powerDrawWatts": parse_nvidia_float(cols[3]),
            "memoryUsedMib": parse_nvidia_float(cols[4]),
            "memoryTotalMib": parse_nvidia_float(cols[5]),
            "utilizationPercent": parse_nvidia_float(cols[6]),
        }));
    }
    rows
}

#[tauri::command]
pub async fn get_power_capabilities() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_power_capabilities_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_power_capabilities_impl() -> Result<String, String> {
    // Strictly read-only, unprivileged capability probe: zero pkexec, zero system mutations.
    const SYSFS_CAP: usize = 4096;

    // 1. Power daemons & conflict detection
    let ppd_state = query_service_state("power-profiles-daemon.service");
    let tuned_state = query_service_state("tuned.service");
    let tuned_ppd_state = query_service_state("tuned-ppd.service");
    let tlp_state = query_service_state("tlp.service");
    let auto_cpufreq_state = query_service_state("auto-cpufreq.service");
    let thermald_state = query_service_state("thermald.service");
    let nvidia_powerd_state = query_service_state("nvidia-powerd.service");

    let has_powerprofilesctl = resolve_bin("powerprofilesctl").is_ok();
    let has_tlp = resolve_bin("tlp").is_ok();

    let mut available_profiles: Vec<String> = Vec::new();
    let mut active_profile: Option<String> = None;

    // D-Bus activation guard: only query powerprofilesctl if PPD or tuned-ppd is already active.
    let ppd_or_tuned_active = ppd_state == "active" || tuned_ppd_state == "active";
    if has_powerprofilesctl && ppd_or_tuned_active {
        if let Some(list_out) = run_readonly_stdout("powerprofilesctl", &["list"]) {
            let (profiles, active_from_list) = parse_powerprofilesctl_list(&list_out);
            available_profiles = profiles;
            active_profile = active_from_list;
        }
        if let Some(get_out) = run_readonly_stdout("powerprofilesctl", &["get"]) {
            let trimmed = get_out.trim();
            if !trimmed.is_empty()
                && trimmed
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                active_profile = Some(trimmed.to_string());
            }
        }
    }

    let mut conflicts: Vec<String> = Vec::new();
    let has_ppd_family =
        ppd_state == "active" || tuned_state == "active" || tuned_ppd_state == "active";
    if tlp_state == "active" && has_ppd_family {
        conflicts.push(
            "TLP and power-profiles-daemon/tuned are both active and may override each other's settings."
                .to_string(),
        );
    }
    if auto_cpufreq_state == "active" && has_ppd_family {
        conflicts.push(
            "auto-cpufreq and power-profiles-daemon/tuned are both active and may conflict."
                .to_string(),
        );
    }

    let platform_profile =
        read_sysfs_capped(Path::new("/sys/firmware/acpi/platform_profile"), SYSFS_CAP);
    let platform_profile_choices: Vec<String> =
        read_sysfs_capped(Path::new("/sys/firmware/acpi/platform_profile_choices"), SYSFS_CAP)
            .map(|s| s.split_whitespace().map(ToString::to_string).collect())
            .unwrap_or_default();

    // 2. CPU scaling & governor
    let cpu_root = Path::new("/sys/devices/system/cpu");
    let cpu_dirs: Vec<String> = list_sysfs_entries(cpu_root)
        .into_iter()
        .filter(|name| {
            name.strip_prefix("cpu")
                .map(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
                .unwrap_or(false)
        })
        .collect();
    let logical_cpu_count = cpu_dirs.len();

    let mut scaling_driver: Option<String> = None;
    let mut scaling_governor: Option<String> = None;
    let mut available_governors: Vec<String> = Vec::new();
    let mut epp: Option<String> = None;
    let mut available_epps: Vec<String> = Vec::new();
    let mut governors_in_use_set: BTreeSet<String> = BTreeSet::new();
    let mut sampled_first = false;

    for cpu_name in &cpu_dirs {
        let cpufreq_dir = cpu_root.join(cpu_name).join("cpufreq");
        if !cpufreq_dir.exists() {
            continue;
        }
        if let Some(gov) = read_sysfs_capped(&cpufreq_dir.join("scaling_governor"), SYSFS_CAP) {
            governors_in_use_set.insert(gov.clone());
            if !sampled_first {
                scaling_governor = Some(gov);
            }
        }
        if !sampled_first {
            scaling_driver = read_sysfs_capped(&cpufreq_dir.join("scaling_driver"), SYSFS_CAP);
            available_governors =
                read_sysfs_capped(&cpufreq_dir.join("scaling_available_governors"), SYSFS_CAP)
                    .map(|s| s.split_whitespace().map(ToString::to_string).collect())
                    .unwrap_or_default();
            epp = read_sysfs_capped(&cpufreq_dir.join("energy_performance_preference"), SYSFS_CAP);
            available_epps = read_sysfs_capped(
                &cpufreq_dir.join("energy_performance_available_preferences"),
                SYSFS_CAP,
            )
            .map(|s| s.split_whitespace().map(ToString::to_string).collect())
            .unwrap_or_default();
            sampled_first = true;
        }
    }
    let governors_in_use: Vec<String> = governors_in_use_set.into_iter().collect();

    let (turbo_supported, turbo_enabled, turbo_source) =
        if let Some(v) = read_sysfs_capped(Path::new("/sys/devices/system/cpu/intel_pstate/no_turbo"), 32) {
            match v.as_str() {
                "0" => (true, Some(true), Some("intel_pstate/no_turbo")),
                "1" => (true, Some(false), Some("intel_pstate/no_turbo")),
                _ => (false, None, None),
            }
        } else if let Some(v) = read_sysfs_capped(Path::new("/sys/devices/system/cpu/cpufreq/boost"), 32) {
            match v.as_str() {
                "1" => (true, Some(true), Some("cpufreq/boost")),
                "0" => (true, Some(false), Some("cpufreq/boost")),
                _ => (false, None, None),
            }
        } else {
            let mut found = (false, None, None);
            let cpufreq_root = Path::new("/sys/devices/system/cpu/cpufreq");
            for name in list_sysfs_entries(cpufreq_root) {
                let is_policy = name
                    .strip_prefix("policy")
                    .map(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
                    .unwrap_or(false);
                if !is_policy {
                    continue;
                }
                if let Some(v) = read_sysfs_capped(&cpufreq_root.join(&name).join("boost"), 32) {
                    if v == "1" {
                        found = (true, Some(true), Some("cpufreq/policy/boost"));
                        break;
                    } else if v == "0" {
                        found = (true, Some(false), Some("cpufreq/policy/boost"));
                        break;
                    }
                }
            }
            found
        };

    // 3. Power supply, battery health & charge limits
    let ps_root = Path::new("/sys/class/power_supply");
    let mut mains_count = 0usize;
    let mut any_ac_online = false;
    let mut batteries_json: Vec<serde_json::Value> = Vec::new();
    let mut any_battery_charge_limit = false;
    let mut low_battery_health_warning = false;

    for entry in list_sysfs_entries(ps_root) {
        let dir = ps_root.join(&entry);
        let Some(ps_type) = read_sysfs_capped(&dir.join("type"), 64) else {
            continue;
        };
        if ps_type == "Mains" {
            mains_count += 1;
            if read_sysfs_capped(&dir.join("online"), 16).as_deref() == Some("1") {
                any_ac_online = true;
            }
        } else if ps_type == "Battery" {
            let scope = read_sysfs_capped(&dir.join("scope"), 64);
            if scope.as_deref() == Some("Device") {
                continue;
            }
            let manufacturer = read_sysfs_capped(&dir.join("manufacturer"), SYSFS_CAP);
            let model_name = read_sysfs_capped(&dir.join("model_name"), SYSFS_CAP);
            let status = read_sysfs_capped(&dir.join("status"), 64);
            let capacity = read_sysfs_capped(&dir.join("capacity"), 32)
                .and_then(|s| s.parse::<i64>().ok())
                .map(|v| v.clamp(0, 100) as u8);
            let cycle_count = read_sysfs_capped(&dir.join("cycle_count"), 32)
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|&v| v >= 0);

            let energy_full = read_sysfs_capped(&dir.join("energy_full"), 64)
                .and_then(|s| s.parse::<i64>().ok());
            let energy_full_design = read_sysfs_capped(&dir.join("energy_full_design"), 64)
                .and_then(|s| s.parse::<i64>().ok());
            let energy_now = read_sysfs_capped(&dir.join("energy_now"), 64)
                .and_then(|s| s.parse::<i64>().ok());

            let (capacity_full, capacity_full_design, capacity_now, capacity_unit) =
                if energy_full.is_some() || energy_full_design.is_some() || energy_now.is_some() {
                    (energy_full, energy_full_design, energy_now, Some("uWh"))
                } else {
                    let charge_full = read_sysfs_capped(&dir.join("charge_full"), 64)
                        .and_then(|s| s.parse::<i64>().ok());
                    let charge_full_design = read_sysfs_capped(&dir.join("charge_full_design"), 64)
                        .and_then(|s| s.parse::<i64>().ok());
                    let charge_now = read_sysfs_capped(&dir.join("charge_now"), 64)
                        .and_then(|s| s.parse::<i64>().ok());
                    if charge_full.is_some() || charge_full_design.is_some() || charge_now.is_some()
                    {
                        (charge_full, charge_full_design, charge_now, Some("uAh"))
                    } else {
                        (None, None, None, None)
                    }
                };

            let health_percent = compute_battery_health(capacity_full, capacity_full_design);
            if health_percent.is_some_and(|h| h < 80.0) {
                low_battery_health_warning = true;
            }

            let power_now = read_sysfs_capped(&dir.join("power_now"), 64)
                .and_then(|s| s.parse::<i64>().ok());
            let current_now = read_sysfs_capped(&dir.join("current_now"), 64)
                .and_then(|s| s.parse::<i64>().ok());
            let voltage_now = read_sysfs_capped(&dir.join("voltage_now"), 64)
                .and_then(|s| s.parse::<i64>().ok());
            let power_draw_watts = compute_power_draw_watts(power_now, current_now, voltage_now);

            let read_threshold = |filename: &str| -> (Option<u8>, Option<String>) {
                let p = dir.join(filename);
                match read_sysfs_capped(&p, 32).and_then(|s| s.parse::<i64>().ok()) {
                    Some(v) if (0..=100).contains(&v) => {
                        (Some(v as u8), Some(p.to_string_lossy().into_owned()))
                    }
                    _ => (None, None),
                }
            };

            let (start_val, start_path) = {
                let (a, ap) = read_threshold("charge_control_start_threshold");
                if a.is_some() {
                    (a, ap)
                } else {
                    read_threshold("charge_start_threshold")
                }
            };
            let (end_val, end_path) = {
                let (a, ap) = read_threshold("charge_control_end_threshold");
                if a.is_some() {
                    (a, ap)
                } else {
                    read_threshold("charge_stop_threshold")
                }
            };
            let charge_limit_supported = start_val.is_some() || end_val.is_some();
            if charge_limit_supported {
                any_battery_charge_limit = true;
            }

            batteries_json.push(serde_json::json!({
                "name": entry,
                "manufacturer": manufacturer,
                "modelName": model_name,
                "status": status,
                "capacity": capacity,
                "cycleCount": cycle_count,
                "capacityFull": capacity_full,
                "capacityFullDesign": capacity_full_design,
                "capacityNow": capacity_now,
                "capacityUnit": capacity_unit,
                "healthPercent": health_percent,
                "powerDrawWatts": power_draw_watts,
                "chargeLimit": {
                    "supported": charge_limit_supported,
                    "startThreshold": start_val,
                    "endThreshold": end_val,
                    "startControlNode": start_path,
                    "endControlNode": end_path,
                },
            }));
        }
    }

    let ac_online = if mains_count > 0 {
        Some(any_ac_online)
    } else {
        None
    };

    // Platform-wide IdeaPad conservation mode (separate from per-battery thresholds).
    let ideapad_root = Path::new("/sys/bus/platform/drivers/ideapad_acpi");
    let mut conservation_supported = false;
    let mut conservation_value: Option<bool> = None;
    let mut conservation_node: Option<String> = None;
    for entry in list_sysfs_entries(ideapad_root) {
        if matches!(entry.as_str(), "bind" | "unbind" | "uevent" | "module") {
            continue;
        }
        let node = ideapad_root.join(&entry).join("conservation_mode");
        if let Some(v) = read_sysfs_capped(&node, 16) {
            if v == "0" || v == "1" {
                conservation_supported = true;
                conservation_value = Some(v == "1");
                conservation_node = Some(node.to_string_lossy().into_owned());
                break;
            }
        }
    }

    // 4. GPU topology & tools
    let drm_root = Path::new("/sys/class/drm");
    let mut gpus_json: Vec<serde_json::Value> = Vec::new();
    let mut nvidia_bound_count = 0usize;
    let mut any_nvidia_suspended = false;

    for entry in list_sysfs_entries(drm_root) {
        let is_card = entry
            .strip_prefix("card")
            .map(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(false);
        if !is_card {
            continue;
        }
        let dev_dir = drm_root.join(&entry).join("device");
        let vendor_id = read_sysfs_capped(&dev_dir.join("vendor"), 32);
        let vendor = map_gpu_vendor(vendor_id.as_deref());
        let device_id = read_sysfs_capped(&dev_dir.join("device"), 32);
        let uevent = read_sysfs_capped(&dev_dir.join("uevent"), SYSFS_CAP).unwrap_or_default();
        let mut driver: Option<String> = None;
        let mut pci_slot: Option<String> = None;
        for line in uevent.lines() {
            if let Some(v) = line.strip_prefix("DRIVER=") {
                if !v.trim().is_empty() {
                    driver = Some(v.trim().to_string());
                }
            } else if let Some(v) = line.strip_prefix("PCI_SLOT_NAME=") {
                if !v.trim().is_empty() {
                    pci_slot = Some(v.trim().to_string());
                }
            }
        }
        let boot_vga = read_sysfs_capped(&dev_dir.join("boot_vga"), 16).as_deref() == Some("1");
        let runtime_status = read_sysfs_capped(&dev_dir.join("power/runtime_status"), 64);
        let amd_dpm_level =
            read_sysfs_capped(&dev_dir.join("power_dpm_force_performance_level"), 64);

        if vendor == "NVIDIA" && driver.as_deref() == Some("nvidia") {
            nvidia_bound_count += 1;
            if is_runtime_suspended(runtime_status.as_deref()) {
                any_nvidia_suspended = true;
            }
        }

        let normalized_slot = pci_slot.as_deref().map(normalize_pci_bus_id);
        gpus_json.push(serde_json::json!({
            "card": entry,
            "vendor": vendor,
            "vendorId": vendor_id,
            "deviceId": device_id,
            "driver": driver,
            "pciSlot": pci_slot,
            "pciSlotNormalized": normalized_slot,
            "bootVga": boot_vga,
            "runtimeStatus": runtime_status,
            "amdDpmLevel": amd_dpm_level,
        }));
    }

    let has_nvidia_smi = resolve_bin("nvidia-smi").is_ok();
    let has_prime_select = resolve_bin("prime-select").is_ok();
    let has_switcherooctl = resolve_bin("switcherooctl").is_ok();
    let has_supergfxctl = resolve_bin("supergfxctl").is_ok();
    let has_envycontrol = resolve_bin("envycontrol").is_ok();

    let prime_mode = if has_prime_select {
        run_readonly_stdout("prime-select", &["query"])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    // Strict battery safeguard before invoking nvidia-smi.
    let mut nvidia_stats: Vec<serde_json::Value> = Vec::new();
    let mut nvidia_query_skipped_reason: Option<String> = None;
    if has_nvidia_smi {
        if nvidia_bound_count == 0 {
            nvidia_query_skipped_reason =
                Some("Proprietary NVIDIA driver is not bound".to_string());
        } else if any_nvidia_suspended {
            nvidia_query_skipped_reason = Some("GPU is suspended to save power".to_string());
        } else if let Some(out) = run_readonly_cmd(
            "nvidia-smi",
            &[
                "--query-gpu=pci.bus_id,name,temperature.gpu,power.draw,memory.used,memory.total,utilization.gpu",
                "--format=csv,noheader,nounits",
            ],
        ) {
            if out.status.success() {
                let csv = String::from_utf8_lossy(&out.stdout);
                let parsed = parse_nvidia_smi_csv(&csv);
                if parsed.is_empty() {
                    nvidia_query_skipped_reason =
                        Some("nvidia-smi returned no GPU metrics".to_string());
                } else {
                    nvidia_stats = parsed;
                }
            } else {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let stdout = String::from_utf8_lossy(&out.stdout);
                let first_line = stderr
                    .lines()
                    .chain(stdout.lines())
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("nvidia-smi query failed");
                let capped: String = first_line.chars().take(120).collect();
                nvidia_query_skipped_reason = Some(capped);
            }
        } else {
            nvidia_query_skipped_reason = Some("Could not run nvidia-smi".to_string());
        }
    }

    // 5. Thermals & fans (capped at 20 per list; skip suspended devices & <= 0°C stubs)
    const MAX_SENSORS: usize = 20;
    let mut thermal_zones_json: Vec<serde_json::Value> = Vec::new();
    let tz_root = Path::new("/sys/class/thermal");
    for entry in list_sysfs_entries(tz_root) {
        if !entry.starts_with("thermal_zone") || thermal_zones_json.len() >= MAX_SENSORS {
            continue;
        }
        let dir = tz_root.join(&entry);
        if is_device_suspended(&dir) {
            continue;
        }
        let Some(temp_raw) =
            read_sysfs_capped(&dir.join("temp"), 32).and_then(|s| s.parse::<i64>().ok())
        else {
            continue;
        };
        let temp_c = (temp_raw as f64) / 1000.0;
        if !temp_c.is_finite() || !(1.0..=150.0).contains(&temp_c) {
            continue;
        }
        let zone_type = read_sysfs_capped(&dir.join("type"), 64);
        thermal_zones_json.push(serde_json::json!({
            "zone": entry,
            "type": zone_type,
            "tempC": (temp_c * 10.0).round() / 10.0,
        }));
    }

    let mut raw_hwmon_temps: Vec<(Option<String>, String, String, Option<String>, f64)> =
        Vec::new();
    let mut raw_hwmon_fans: Vec<(Option<String>, String, String, Option<String>, i64)> = Vec::new();
    let hwmon_root = Path::new("/sys/class/hwmon");
    for hw_entry in list_sysfs_entries(hwmon_root) {
        if !hw_entry.starts_with("hwmon") {
            continue;
        }
        let hw_dir = hwmon_root.join(&hw_entry);
        if is_device_suspended(&hw_dir) {
            continue;
        }
        let chip_name = read_sysfs_capped(&hw_dir.join("name"), 64);
        let children = list_sysfs_entries(&hw_dir);
        for child in children {
            if raw_hwmon_temps.len() < MAX_SENSORS
                && child.starts_with("temp")
                && child.ends_with("_input")
            {
                let prefix = child.trim_end_matches("_input");
                if let Some(raw) =
                    read_sysfs_capped(&hw_dir.join(&child), 32).and_then(|s| s.parse::<i64>().ok())
                {
                    let temp_c = (raw as f64) / 1000.0;
                    if temp_c.is_finite() && (1.0..=150.0).contains(&temp_c) {
                        let label = read_sysfs_capped(&hw_dir.join(format!("{prefix}_label")), 64);
                        raw_hwmon_temps.push((
                            chip_name.clone(),
                            hw_entry.clone(),
                            prefix.to_string(),
                            label,
                            (temp_c * 10.0).round() / 10.0,
                        ));
                    }
                }
            } else if raw_hwmon_fans.len() < MAX_SENSORS
                && child.starts_with("fan")
                && child.ends_with("_input")
            {
                let prefix = child.trim_end_matches("_input");
                if let Some(rpm) =
                    read_sysfs_capped(&hw_dir.join(&child), 32).and_then(|s| s.parse::<i64>().ok())
                {
                    if (0..=25_000).contains(&rpm) {
                        let label = read_sysfs_capped(&hw_dir.join(format!("{prefix}_label")), 64);
                        raw_hwmon_fans.push((
                            chip_name.clone(),
                            hw_entry.clone(),
                            prefix.to_string(),
                            label,
                            rpm,
                        ));
                    }
                }
            }
        }
    }

    let hwmon_temp_labels = disambiguate_hwmon_labels(&raw_hwmon_temps);
    let hwmon_temps_json: Vec<serde_json::Value> = raw_hwmon_temps
        .into_iter()
        .zip(hwmon_temp_labels)
        .map(|((chip, hwmon, sensor, _, temp_c), label)| {
            serde_json::json!({
                "chip": chip,
                "hwmon": hwmon,
                "sensor": sensor,
                "label": label,
                "tempC": temp_c,
            })
        })
        .collect();

    let hwmon_fan_labels = disambiguate_hwmon_labels(&raw_hwmon_fans);
    let hwmon_fans_json: Vec<serde_json::Value> = raw_hwmon_fans
        .into_iter()
        .zip(hwmon_fan_labels)
        .map(|((chip, hwmon, sensor, _, rpm), label)| {
            serde_json::json!({
                "chip": chip,
                "hwmon": hwmon,
                "sensor": sensor,
                "label": label,
                "rpm": rpm,
            })
        })
        .collect();

    // 6. Readiness & plain-language summary
    let can_switch_power_profile = !available_profiles.is_empty() && conflicts.is_empty();
    let can_set_charge_limit = any_battery_charge_limit || conservation_supported;
    let can_switch_gpu_mode = has_prime_select || has_supergfxctl || has_envycontrol;

    let mut warnings: Vec<String> = conflicts.clone();
    if low_battery_health_warning {
        warnings.push(
            "One or more system batteries report health below 80% of original capacity."
                .to_string(),
        );
    }
    if any_nvidia_suspended && has_nvidia_smi {
        warnings.push(
            "NVIDIA GPU is currently suspended to save power; live telemetry was skipped."
                .to_string(),
        );
    }

    let has_battery = !batteries_json.is_empty();
    let gpu_count = gpus_json.len();
    let summary = if !conflicts.is_empty() {
        "Multiple power managers appear active; resolve conflicts before switching profiles."
    } else if has_battery && gpu_count >= 2 {
        "Hybrid GPU laptop detected with live power and battery telemetry."
    } else if has_battery {
        "Laptop power, battery health, and GPU capabilities detected."
    } else {
        "Desktop/VM power and GPU capabilities detected (no system battery)."
    };

    Ok(serde_json::json!({
        "daemons": {
            "services": {
                "powerProfilesDaemon": ppd_state,
                "tuned": tuned_state,
                "tunedPpd": tuned_ppd_state,
                "tlp": tlp_state,
                "autoCpufreq": auto_cpufreq_state,
                "thermald": thermald_state,
                "nvidiaPowerd": nvidia_powerd_state,
            },
            "tools": {
                "powerprofilesctl": has_powerprofilesctl,
                "tlp": has_tlp,
            },
            "tlpNote": if tlp_state == "active" { Some("tlp.service is typically a oneshot unit") } else { None },
            "activeProfile": active_profile,
            "availableProfiles": available_profiles,
            "platformProfile": platform_profile,
            "platformProfileChoices": platform_profile_choices,
            "conflicts": conflicts,
        },
        "cpu": {
            "logicalCpuCount": logical_cpu_count,
            "scalingDriver": scaling_driver,
            "scalingGovernor": scaling_governor,
            "availableGovernors": available_governors,
            "governorsInUse": governors_in_use,
            "epp": epp,
            "availableEpps": available_epps,
            "turboSupported": turbo_supported,
            "turboEnabled": turbo_enabled,
            "turboSource": turbo_source,
        },
        "powerSupply": {
            "acOnline": ac_online,
            "hasBattery": has_battery,
            "batteries": batteries_json,
            "platformConservationMode": {
                "supported": conservation_supported,
                "value": conservation_value,
                "controlNode": conservation_node,
            },
        },
        "gpus": gpus_json,
        "gpuTools": {
            "nvidiaSmi": has_nvidia_smi,
            "primeSelect": has_prime_select,
            "switcherooctl": has_switcherooctl,
            "supergfxctl": has_supergfxctl,
            "envycontrol": has_envycontrol,
            "primeMode": prime_mode,
            "nvidiaStats": nvidia_stats,
            "nvidiaQuerySkippedReason": nvidia_query_skipped_reason,
        },
        "thermals": {
            "thermalZones": thermal_zones_json,
            "hwmonTemps": hwmon_temps_json,
            "fans": hwmon_fans_json,
        },
        "readiness": {
            "canSwitchPowerProfile": can_switch_power_profile,
            "canSetChargeLimit": can_set_charge_limit,
            "canSwitchGpuMode": can_switch_gpu_mode,
            "warnings": warnings,
            "summary": summary,
        },
    })
    .to_string())
}

fn format_hwmon_label(chip: Option<&str>, raw_label: Option<&str>, sensor: &str) -> String {
    let chip_s = chip.map(str::trim).filter(|s| !s.is_empty());
    let label_s = raw_label.map(str::trim).filter(|s| !s.is_empty());
    match (chip_s, label_s) {
        (Some(c), Some(l)) => {
            let lower = l.to_ascii_lowercase();
            let is_generic = lower == "composite"
                || lower.starts_with("sensor ")
                || lower.starts_with("temp")
                || lower.starts_with("fan");
            if is_generic {
                format!("{c} {l}")
            } else {
                l.to_string()
            }
        }
        (Some(c), None) => format!("{c} {sensor}"),
        (None, Some(l)) => l.to_string(),
        (None, None) => sensor.to_string(),
    }
}

fn disambiguate_hwmon_labels<T>(
    items: &[(Option<String>, String, String, Option<String>, T)],
) -> Vec<String> {
    let base: Vec<String> = items
        .iter()
        .map(|(chip, _, sensor, label, _)| {
            format_hwmon_label(chip.as_deref(), label.as_deref(), sensor)
        })
        .collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for lbl in &base {
        *counts.entry(lbl.as_str()).or_insert(0) += 1;
    }
    base.iter()
        .zip(items.iter())
        .map(|(lbl, (_, _, sensor, _, _))| {
            if counts.get(lbl.as_str()).copied().unwrap_or(0) > 1 && !lbl.contains(sensor.as_str())
            {
                format!("{lbl} ({sensor})")
            } else {
                lbl.clone()
            }
        })
        .collect()
}

fn validate_power_profile_slug(profile: &str) -> Result<&str, String> {
    let trimmed = profile.trim();
    if trimmed.is_empty()
        || trimmed.len() > 32
        || trimmed.starts_with('-')
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("Invalid power profile name.".to_string());
    }
    Ok(trimmed)
}

#[tauri::command]
pub async fn set_power_profile(profile: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_power_profile_impl(profile))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_power_profile_impl(profile: String) -> Result<String, String> {
    let valid_profile = validate_power_profile_slug(&profile)?;

    let ppd_state = query_service_state("power-profiles-daemon.service");
    let tuned_ppd_state = query_service_state("tuned-ppd.service");
    if ppd_state != "active" && tuned_ppd_state != "active" {
        return Err(
            "No compatible power profile service (power-profiles-daemon or tuned-ppd) is active."
                .to_string(),
        );
    }

    let tlp_state = query_service_state("tlp.service");
    let auto_cpufreq_state = query_service_state("auto-cpufreq.service");
    if tlp_state == "active" || auto_cpufreq_state == "active" {
        return Err(
            "A competing power manager (TLP or auto-cpufreq) is active. Disable it before switching profiles."
                .to_string(),
        );
    }

    let list_out = run_readonly_stdout("powerprofilesctl", &["list"])
        .ok_or_else(|| "Could not read available power profiles.".to_string())?;
    let (available_profiles, _) = parse_powerprofilesctl_list(&list_out);
    if !available_profiles.iter().any(|p| p == valid_profile) {
        return Err(format!(
            "Power profile '{valid_profile}' is not available on this system."
        ));
    }

    let ppctl = resolve_bin("powerprofilesctl")?;
    let out = run_output(
        Command::new(ppctl)
            .env("LC_ALL", "C")
            .arg("set")
            .arg(valid_profile)
            .output(),
        &format!("powerprofilesctl set {valid_profile}"),
    )
    .map_err(|err| {
        let govs = read_cpu_governors_in_use();
        maybe_append_epp_ebusy_hint(err, &govs)
    })?;

    if out.is_empty() {
        Ok(format!("Switched power profile to '{valid_profile}'"))
    } else {
        Ok(out)
    }
}

fn read_cpu_governors_in_use() -> Vec<String> {
    let cpu_root = Path::new("/sys/devices/system/cpu");
    let mut set: BTreeSet<String> = BTreeSet::new();
    for name in list_sysfs_entries(cpu_root) {
        let is_cpu = name
            .strip_prefix("cpu")
            .map(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(false);
        if !is_cpu {
            continue;
        }
        if let Some(gov) = read_sysfs_capped(&cpu_root.join(name).join("cpufreq/scaling_governor"), 64) {
            set.insert(gov);
        }
    }
    set.into_iter().collect()
}

fn maybe_append_epp_ebusy_hint(err: String, governors: &[String]) -> String {
    let mentions_epp = err.contains("energy_performance_preference");
    let mentions_busy = err.contains("Device or resource busy") || err.contains("Code26");
    let locked_perf = governors.iter().any(|g| g == "performance");
    if mentions_epp && mentions_busy && locked_perf {
        format!(
            "{err}\nHint: The CPU scaling governor is currently locked to 'performance', which makes intel_pstate reject EPP changes with 'Device or resource busy'. Set the governor to 'powersave' (or disable any conflicting power script/service) so power-profiles-daemon can switch profiles."
        )
    } else {
        err
    }
}

#[tauri::command]
pub async fn get_power_telemetry(include_nvidia: bool) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_power_telemetry_impl(include_nvidia))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_power_telemetry_impl(include_nvidia: bool) -> Result<String, String> {
    // Pure /sys read-only telemetry (zero subprocess spawns unless include_nvidia is true
    // AND an NVIDIA card bound to `nvidia` is strictly `active`).
    const SYSFS_CAP: usize = 4096;
    const MAX_SENSORS: usize = 20;

    let platform_profile =
        read_sysfs_capped(Path::new("/sys/firmware/acpi/platform_profile"), SYSFS_CAP);

    // CPU telemetry
    let cpu_root = Path::new("/sys/devices/system/cpu");
    let cpu_dirs: Vec<String> = list_sysfs_entries(cpu_root)
        .into_iter()
        .filter(|name| {
            name.strip_prefix("cpu")
                .map(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
                .unwrap_or(false)
        })
        .collect();
    let mut scaling_governor: Option<String> = None;
    let mut epp: Option<String> = None;
    let mut gov_set: BTreeSet<String> = BTreeSet::new();
    let mut sampled_first = false;
    for cpu_name in &cpu_dirs {
        let cpufreq_dir = cpu_root.join(cpu_name).join("cpufreq");
        if !cpufreq_dir.exists() {
            continue;
        }
        if let Some(gov) = read_sysfs_capped(&cpufreq_dir.join("scaling_governor"), 64) {
            gov_set.insert(gov.clone());
            if !sampled_first {
                scaling_governor = Some(gov);
            }
        }
        if !sampled_first {
            epp = read_sysfs_capped(&cpufreq_dir.join("energy_performance_preference"), 64);
            sampled_first = true;
        }
    }
    let governors_in_use: Vec<String> = gov_set.into_iter().collect();
    let turbo_enabled = find_cpu_boost_node().and_then(|(node, source)| {
        let v = read_sysfs_capped(&node, 32)?;
        if source == "intel_pstate/no_turbo" {
            match v.as_str() {
                "0" => Some(true),
                "1" => Some(false),
                _ => None,
            }
        } else {
            match v.as_str() {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            }
        }
    });

    // Battery & AC telemetry
    let ps_root = Path::new("/sys/class/power_supply");
    let mut mains_count = 0usize;
    let mut any_ac_online = false;
    let mut batteries_json: Vec<serde_json::Value> = Vec::new();
    for entry in list_sysfs_entries(ps_root) {
        let dir = ps_root.join(&entry);
        let Some(ps_type) = read_sysfs_capped(&dir.join("type"), 64) else {
            continue;
        };
        if ps_type == "Mains" {
            mains_count += 1;
            if read_sysfs_capped(&dir.join("online"), 16).as_deref() == Some("1") {
                any_ac_online = true;
            }
        } else if ps_type == "Battery" {
            let scope = read_sysfs_capped(&dir.join("scope"), 64);
            if scope.as_deref() == Some("Device") {
                continue;
            }
            let status = read_sysfs_capped(&dir.join("status"), 64);
            let capacity = read_sysfs_capped(&dir.join("capacity"), 32)
                .and_then(|s| s.parse::<i64>().ok())
                .map(|v| v.clamp(0, 100) as u8);
            let cycle_count = read_sysfs_capped(&dir.join("cycle_count"), 32)
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|&v| v >= 0);
            let power_now = read_sysfs_capped(&dir.join("power_now"), 64)
                .and_then(|s| s.parse::<i64>().ok());
            let current_now = read_sysfs_capped(&dir.join("current_now"), 64)
                .and_then(|s| s.parse::<i64>().ok());
            let voltage_now = read_sysfs_capped(&dir.join("voltage_now"), 64)
                .and_then(|s| s.parse::<i64>().ok());
            let power_draw_watts = compute_power_draw_watts(power_now, current_now, voltage_now);
            batteries_json.push(serde_json::json!({
                "name": entry,
                "status": status,
                "capacity": capacity,
                "cycleCount": cycle_count,
                "powerDrawWatts": power_draw_watts,
            }));
        }
    }
    let ac_online = if mains_count > 0 {
        Some(any_ac_online)
    } else {
        None
    };

    // GPU runtime status telemetry (no subprocesses)
    let drm_root = Path::new("/sys/class/drm");
    let mut gpus_json: Vec<serde_json::Value> = Vec::new();
    let mut has_active_nvidia = false;
    let mut nvidia_bound_count = 0usize;
    for entry in list_sysfs_entries(drm_root) {
        let is_card = entry
            .strip_prefix("card")
            .map(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(false);
        if !is_card {
            continue;
        }
        let dev_dir = drm_root.join(&entry).join("device");
        let vendor = map_gpu_vendor(read_sysfs_capped(&dev_dir.join("vendor"), 32).as_deref());
        let uevent = read_sysfs_capped(&dev_dir.join("uevent"), SYSFS_CAP).unwrap_or_default();
        let mut driver: Option<String> = None;
        let mut pci_slot: Option<String> = None;
        for line in uevent.lines() {
            if let Some(v) = line.strip_prefix("DRIVER=") {
                if !v.trim().is_empty() {
                    driver = Some(v.trim().to_string());
                }
            } else if let Some(v) = line.strip_prefix("PCI_SLOT_NAME=") {
                if !v.trim().is_empty() {
                    pci_slot = Some(v.trim().to_string());
                }
            }
        }
        let runtime_status = read_sysfs_capped(&dev_dir.join("power/runtime_status"), 64);
        let amd_dpm_level =
            read_sysfs_capped(&dev_dir.join("power_dpm_force_performance_level"), 64);
        if vendor == "NVIDIA" && driver.as_deref() == Some("nvidia") {
            nvidia_bound_count += 1;
            if runtime_status.as_deref() == Some("active") {
                has_active_nvidia = true;
            }
        }
        gpus_json.push(serde_json::json!({
            "card": entry,
            "vendor": vendor,
            "driver": driver,
            "pciSlotNormalized": pci_slot.as_deref().map(normalize_pci_bus_id),
            "runtimeStatus": runtime_status,
            "amdDpmLevel": amd_dpm_level,
        }));
    }

    // Optional nvidia-smi telemetry: ONLY when explicitly requested AND strictly `active`.
    let mut nvidia_queried = false;
    let mut nvidia_stats: Vec<serde_json::Value> = Vec::new();
    let mut nvidia_query_skipped_reason: Option<String> = None;
    if include_nvidia {
        if resolve_bin("nvidia-smi").is_err() {
            nvidia_query_skipped_reason = Some("nvidia-smi is not available".to_string());
        } else if nvidia_bound_count == 0 {
            nvidia_query_skipped_reason =
                Some("Proprietary NVIDIA driver is not bound".to_string());
        } else if !has_active_nvidia {
            nvidia_query_skipped_reason = Some("GPU is not active (suspended)".to_string());
        } else if let Some(out) = run_readonly_cmd(
            "nvidia-smi",
            &[
                "--query-gpu=pci.bus_id,name,temperature.gpu,power.draw,memory.used,memory.total,utilization.gpu",
                "--format=csv,noheader,nounits",
            ],
        ) {
            nvidia_queried = true;
            if out.status.success() {
                let csv = String::from_utf8_lossy(&out.stdout);
                let parsed = parse_nvidia_smi_csv(&csv);
                if parsed.is_empty() {
                    nvidia_query_skipped_reason =
                        Some("nvidia-smi returned no GPU metrics".to_string());
                } else {
                    nvidia_stats = parsed;
                }
            } else {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let stdout = String::from_utf8_lossy(&out.stdout);
                let first_line = stderr
                    .lines()
                    .chain(stdout.lines())
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("nvidia-smi query failed");
                nvidia_query_skipped_reason = Some(first_line.chars().take(120).collect());
            }
        } else {
            nvidia_query_skipped_reason = Some("Could not run nvidia-smi".to_string());
        }
    }

    // Thermals & fans (skip suspended devices & <= 0°C stubs)
    let mut thermal_zones_json: Vec<serde_json::Value> = Vec::new();
    let tz_root = Path::new("/sys/class/thermal");
    for entry in list_sysfs_entries(tz_root) {
        if !entry.starts_with("thermal_zone") || thermal_zones_json.len() >= MAX_SENSORS {
            continue;
        }
        let dir = tz_root.join(&entry);
        if is_device_suspended(&dir) {
            continue;
        }
        let Some(temp_raw) =
            read_sysfs_capped(&dir.join("temp"), 32).and_then(|s| s.parse::<i64>().ok())
        else {
            continue;
        };
        let temp_c = (temp_raw as f64) / 1000.0;
        if !temp_c.is_finite() || !(1.0..=150.0).contains(&temp_c) {
            continue;
        }
        let zone_type = read_sysfs_capped(&dir.join("type"), 64);
        thermal_zones_json.push(serde_json::json!({
            "zone": entry,
            "type": zone_type,
            "tempC": (temp_c * 10.0).round() / 10.0,
        }));
    }

    let mut raw_hwmon_temps: Vec<(Option<String>, String, String, Option<String>, f64)> =
        Vec::new();
    let mut raw_hwmon_fans: Vec<(Option<String>, String, String, Option<String>, i64)> = Vec::new();
    let hwmon_root = Path::new("/sys/class/hwmon");
    for hw_entry in list_sysfs_entries(hwmon_root) {
        if !hw_entry.starts_with("hwmon") {
            continue;
        }
        let hw_dir = hwmon_root.join(&hw_entry);
        if is_device_suspended(&hw_dir) {
            continue;
        }
        let chip_name = read_sysfs_capped(&hw_dir.join("name"), 64);
        for child in list_sysfs_entries(&hw_dir) {
            if raw_hwmon_temps.len() < MAX_SENSORS
                && child.starts_with("temp")
                && child.ends_with("_input")
            {
                let prefix = child.trim_end_matches("_input");
                if let Some(raw) =
                    read_sysfs_capped(&hw_dir.join(&child), 32).and_then(|s| s.parse::<i64>().ok())
                {
                    let temp_c = (raw as f64) / 1000.0;
                    if temp_c.is_finite() && (1.0..=150.0).contains(&temp_c) {
                        let label = read_sysfs_capped(&hw_dir.join(format!("{prefix}_label")), 64);
                        raw_hwmon_temps.push((
                            chip_name.clone(),
                            hw_entry.clone(),
                            prefix.to_string(),
                            label,
                            (temp_c * 10.0).round() / 10.0,
                        ));
                    }
                }
            } else if raw_hwmon_fans.len() < MAX_SENSORS
                && child.starts_with("fan")
                && child.ends_with("_input")
            {
                let prefix = child.trim_end_matches("_input");
                if let Some(rpm) =
                    read_sysfs_capped(&hw_dir.join(&child), 32).and_then(|s| s.parse::<i64>().ok())
                {
                    if (0..=25_000).contains(&rpm) {
                        let label = read_sysfs_capped(&hw_dir.join(format!("{prefix}_label")), 64);
                        raw_hwmon_fans.push((
                            chip_name.clone(),
                            hw_entry.clone(),
                            prefix.to_string(),
                            label,
                            rpm,
                        ));
                    }
                }
            }
        }
    }

    let temp_labels = disambiguate_hwmon_labels(&raw_hwmon_temps);
    let hwmon_temps_json: Vec<serde_json::Value> = raw_hwmon_temps
        .into_iter()
        .zip(temp_labels)
        .map(|((chip, hwmon, sensor, _, temp_c), label)| {
            serde_json::json!({
                "chip": chip,
                "hwmon": hwmon,
                "sensor": sensor,
                "label": label,
                "tempC": temp_c,
            })
        })
        .collect();

    let fan_labels = disambiguate_hwmon_labels(&raw_hwmon_fans);
    let hwmon_fans_json: Vec<serde_json::Value> = raw_hwmon_fans
        .into_iter()
        .zip(fan_labels)
        .map(|((chip, hwmon, sensor, _, rpm), label)| {
            serde_json::json!({
                "chip": chip,
                "hwmon": hwmon,
                "sensor": sensor,
                "label": label,
                "rpm": rpm,
            })
        })
        .collect();

    Ok(serde_json::json!({
        "platformProfile": platform_profile,
        "cpu": {
            "scalingGovernor": scaling_governor,
            "governorsInUse": governors_in_use,
            "epp": epp,
            "turboEnabled": turbo_enabled,
        },
        "powerSupply": {
            "acOnline": ac_online,
            "batteries": batteries_json,
        },
        "gpus": gpus_json,
        "nvidiaQueried": nvidia_queried,
        "nvidiaStats": nvidia_stats,
        "nvidiaQuerySkippedReason": nvidia_query_skipped_reason,
        "thermals": {
            "thermalZones": thermal_zones_json,
            "hwmonTemps": hwmon_temps_json,
            "fans": hwmon_fans_json,
        },
    })
    .to_string())
}

fn validate_battery_name(battery: &str) -> Result<&str, String> {
    let trimmed = battery.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.contains('/')
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err("Invalid battery identifier.".to_string());
    }
    Ok(trimmed)
}

fn charge_limit_write_order(
    new_start: Option<u8>,
    new_end: u8,
    cur_end: Option<u8>,
) -> Result<&'static str, String> {
    if !(40..=100).contains(&new_end) {
        return Err("Stop threshold must be between 40% and 100%.".to_string());
    }
    let Some(s) = new_start else {
        return Ok("end_only");
    };
    if s > 99 || s >= new_end {
        return Err("Start threshold must be lower than Stop threshold (0–99%).".to_string());
    }
    match cur_end {
        Some(ce) if s >= ce => Ok("end_then_start"),
        _ => Ok("start_then_end"),
    }
}

#[tauri::command]
pub async fn set_battery_charge_limit(battery: String,
    start: Option<u8>,
    end: u8,) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_battery_charge_limit_impl(battery, start, end))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_battery_charge_limit_impl(
    battery: String,
    start: Option<u8>,
    end: u8,
) -> Result<String, String> {
    let bat_name = validate_battery_name(&battery)?;
    let bat_dir = Path::new("/sys/class/power_supply").join(bat_name);
    if !bat_dir.exists() {
        return Err(format!("Battery '{bat_name}' was not found."));
    }
    let ps_type = read_sysfs_capped(&bat_dir.join("type"), 64);
    let scope = read_sysfs_capped(&bat_dir.join("scope"), 64);
    if ps_type.as_deref() != Some("Battery") || scope.as_deref() == Some("Device") {
        return Err(format!("'{bat_name}' is not a system battery."));
    }

    let find_node = |a: &str, b: &str| -> Option<PathBuf> {
        let pa = bat_dir.join(a);
        if read_sysfs_capped(&pa, 32)
            .and_then(|s| s.parse::<i64>().ok())
            .is_some_and(|v| (0..=100).contains(&v))
        {
            return Some(pa);
        }
        let pb = bat_dir.join(b);
        if read_sysfs_capped(&pb, 32)
            .and_then(|s| s.parse::<i64>().ok())
            .is_some_and(|v| (0..=100).contains(&v))
        {
            return Some(pb);
        }
        None
    };

    let end_node = find_node("charge_control_end_threshold", "charge_stop_threshold")
        .ok_or_else(|| format!("Battery '{bat_name}' does not support a stop charge limit."))?;
    let start_node = find_node("charge_control_start_threshold", "charge_start_threshold");

    if start.is_some() && start_node.is_none() {
        return Err(format!(
            "Battery '{bat_name}' only supports a stop charge limit."
        ));
    }

    let cur_end = read_sysfs_capped(&end_node, 32)
        .and_then(|s| s.parse::<u8>().ok())
        .filter(|&v| v <= 100);
    let order = charge_limit_write_order(start, end, cur_end)?;

    let _guard = acquire_pkexec_lock()?;
    let pkexec = resolve_bin("pkexec")?;
    let sh = resolve_bin("sh")?;

    let script = concat!(
        "set -eu\n",
        "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
        "LC_ALL=C\n",
        "export PATH LC_ALL\n",
        "unset IFS\n",
        "tmp=\"\"\n",
        "cleanup() {\n",
        "  rc=$?\n",
        "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
        "  exit \"$rc\"\n",
        "}\n",
        "trap cleanup EXIT\n",
        "trap 'exit 129' HUP\n",
        "trap 'exit 130' INT\n",
        "trap 'exit 143' TERM\n",
        "ORDER=\"$1\"\n",
        "END_PATH=\"$2\"\n",
        "END_VAL=\"$3\"\n",
        "START_PATH=\"$4\"\n",
        "START_VAL=\"$5\"\n",
        "[ -f \"$END_PATH\" ] && [ ! -L \"$END_PATH\" ] || exit 2\n",
        "if [ \"$ORDER\" = \"end_only\" ]; then\n",
        "  printf '%s\\n' \"$END_VAL\" > \"$END_PATH\"\n",
        "elif [ \"$ORDER\" = \"end_then_start\" ]; then\n",
        "  [ -f \"$START_PATH\" ] && [ ! -L \"$START_PATH\" ] || exit 2\n",
        "  printf '%s\\n' \"$END_VAL\" > \"$END_PATH\"\n",
        "  printf '%s\\n' \"$START_VAL\" > \"$START_PATH\"\n",
        "elif [ \"$ORDER\" = \"start_then_end\" ]; then\n",
        "  [ -f \"$START_PATH\" ] && [ ! -L \"$START_PATH\" ] || exit 2\n",
        "  printf '%s\\n' \"$START_VAL\" > \"$START_PATH\"\n",
        "  printf '%s\\n' \"$END_VAL\" > \"$END_PATH\"\n",
        "else\n",
        "  exit 2\n",
        "fi\n",
    );

    let end_path_s = end_node.to_string_lossy().into_owned();
    let end_val_s = end.to_string();
    let start_path_s = start_node
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let start_val_s = start.map(|v| v.to_string()).unwrap_or_default();

    run_pkexec_output(
        Command::new(pkexec)
            .arg(sh)
            .arg("-c")
            .arg(script)
            .arg("_")
            .arg(order)
            .arg(&end_path_s)
            .arg(&end_val_s)
            .arg(&start_path_s)
            .arg(&start_val_s)
            .output(),
        "pkexec (set battery charge limit)",
    )?;

    Ok(match start {
        Some(s) => format!("Charge limit set to {s}%–{end}% on {bat_name}"),
        None => format!("Charge stop limit set to {end}% on {bat_name}"),
    })
}

fn find_ideapad_conservation_node() -> Option<PathBuf> {
    let ideapad_root = Path::new("/sys/bus/platform/drivers/ideapad_acpi");
    for entry in list_sysfs_entries(ideapad_root) {
        if matches!(entry.as_str(), "bind" | "unbind" | "uevent" | "module") {
            continue;
        }
        let node = ideapad_root.join(&entry).join("conservation_mode");
        if let Some(v) = read_sysfs_capped(&node, 16) {
            if v == "0" || v == "1" {
                return Some(node);
            }
        }
    }
    None
}

#[tauri::command]
pub async fn set_conservation_mode(enabled: bool) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_conservation_mode_impl(enabled))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_conservation_mode_impl(enabled: bool) -> Result<String, String> {
    let node = find_ideapad_conservation_node()
        .ok_or_else(|| "Battery conservation mode is not available on this system.".to_string())?;
    let val = if enabled { "1" } else { "0" };

    let _guard = acquire_pkexec_lock()?;
    let pkexec = resolve_bin("pkexec")?;
    let sh = resolve_bin("sh")?;

    let script = concat!(
        "set -eu\n",
        "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
        "LC_ALL=C\n",
        "export PATH LC_ALL\n",
        "unset IFS\n",
        "tmp=\"\"\n",
        "cleanup() {\n",
        "  rc=$?\n",
        "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
        "  exit \"$rc\"\n",
        "}\n",
        "trap cleanup EXIT\n",
        "trap 'exit 129' HUP\n",
        "trap 'exit 130' INT\n",
        "trap 'exit 143' TERM\n",
        "NODE=\"$1\"\n",
        "VAL=\"$2\"\n",
        "[ -f \"$NODE\" ] && [ ! -L \"$NODE\" ] || exit 2\n",
        "case \"$VAL\" in 0|1) ;; *) exit 2 ;; esac\n",
        "printf '%s\\n' \"$VAL\" > \"$NODE\"\n",
    );

    let node_s = node.to_string_lossy().into_owned();
    run_pkexec_output(
        Command::new(pkexec)
            .arg(sh)
            .arg("-c")
            .arg(script)
            .arg("_")
            .arg(&node_s)
            .arg(val)
            .output(),
        "pkexec (set battery conservation mode)",
    )?;

    Ok(if enabled {
        "Conservation mode turned on"
    } else {
        "Conservation mode turned off"
    }
    .to_string())
}

fn find_cpu_boost_node() -> Option<(PathBuf, &'static str)> {
    let intel_node = Path::new("/sys/devices/system/cpu/intel_pstate/no_turbo");
    if read_sysfs_capped(intel_node, 32).is_some_and(|v| v == "0" || v == "1") {
        return Some((intel_node.to_path_buf(), "intel_pstate/no_turbo"));
    }
    let cpufreq_boost = Path::new("/sys/devices/system/cpu/cpufreq/boost");
    if read_sysfs_capped(cpufreq_boost, 32).is_some_and(|v| v == "0" || v == "1") {
        return Some((cpufreq_boost.to_path_buf(), "cpufreq/boost"));
    }
    let cpufreq_root = Path::new("/sys/devices/system/cpu/cpufreq");
    for name in list_sysfs_entries(cpufreq_root) {
        let is_policy = name
            .strip_prefix("policy")
            .map(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(false);
        if !is_policy {
            continue;
        }
        let policy_boost = cpufreq_root.join(&name).join("boost");
        if read_sysfs_capped(&policy_boost, 32).is_some_and(|v| v == "0" || v == "1") {
            return Some((policy_boost, "cpufreq/policy/boost"));
        }
    }
    None
}

fn cpu_boost_write_value(source: &str, enabled: bool) -> &'static str {
    if source == "intel_pstate/no_turbo" {
        if enabled {
            "0"
        } else {
            "1"
        }
    } else if enabled {
        "1"
    } else {
        "0"
    }
}

#[tauri::command]
pub async fn set_cpu_boost(enabled: bool) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_cpu_boost_impl(enabled))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_cpu_boost_impl(enabled: bool) -> Result<String, String> {
    let (node, source) = find_cpu_boost_node()
        .ok_or_else(|| "CPU boost control is not available on this system.".to_string())?;
    let val = cpu_boost_write_value(source, enabled);

    let _guard = acquire_pkexec_lock()?;
    let pkexec = resolve_bin("pkexec")?;
    let sh = resolve_bin("sh")?;

    let script = concat!(
        "set -eu\n",
        "PATH=/usr/sbin:/usr/bin:/sbin:/bin\n",
        "LC_ALL=C\n",
        "export PATH LC_ALL\n",
        "unset IFS\n",
        "tmp=\"\"\n",
        "cleanup() {\n",
        "  rc=$?\n",
        "  if [ -n \"$tmp\" ]; then rm -f \"$tmp\"; fi\n",
        "  exit \"$rc\"\n",
        "}\n",
        "trap cleanup EXIT\n",
        "trap 'exit 129' HUP\n",
        "trap 'exit 130' INT\n",
        "trap 'exit 143' TERM\n",
        "NODE=\"$1\"\n",
        "VAL=\"$2\"\n",
        "[ -f \"$NODE\" ] && [ ! -L \"$NODE\" ] || exit 2\n",
        "case \"$VAL\" in 0|1) ;; *) exit 2 ;; esac\n",
        "printf '%s\\n' \"$VAL\" > \"$NODE\"\n",
    );

    let node_s = node.to_string_lossy().into_owned();
    run_pkexec_output(
        Command::new(pkexec)
            .arg(sh)
            .arg("-c")
            .arg(script)
            .arg("_")
            .arg(&node_s)
            .arg(val)
            .output(),
        "pkexec (set CPU boost)",
    )?;

    Ok(if enabled {
        "CPU boost enabled"
    } else {
        "CPU boost disabled"
    }
    .to_string())
}

fn validate_gpu_mode(mode: &str) -> Result<&str, String> {
    match mode.trim() {
        "intel" => Ok("intel"),
        "on-demand" => Ok("on-demand"),
        "nvidia" => Ok("nvidia"),
        _ => Err("Invalid GPU mode. Allowed: intel, on-demand, nvidia.".to_string()),
    }
}

#[tauri::command]
pub async fn set_gpu_mode(mode: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_gpu_mode_impl(mode))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_gpu_mode_impl(mode: String) -> Result<String, String> {
    let valid_mode = validate_gpu_mode(&mode)?;
    let prime_select = resolve_bin("prime-select")
        .map_err(|_| "GPU mode switching (prime-select) is not available on this system.".to_string())?;

    let _guard = acquire_pkexec_lock()?;
    let pkexec = resolve_bin("pkexec")?;

    run_pkexec_output(
        Command::new(pkexec)
            .arg(prime_select)
            .arg(valid_mode)
            .output(),
        "pkexec (switch GPU mode)",
    )?;

    Ok(format!(
        "GPU mode set to '{valid_mode}'. Restart your computer to apply the change."
    ))
}

// ---------------------------------------------------------------------------
// Dashboard (strictly read-only, unprivileged, zero nvidia-smi calls)
// ---------------------------------------------------------------------------

static PREV_CPU_TICKS: Mutex<Option<(u64, u64)>> = Mutex::new(None);

fn parse_os_release(content: &str) -> String {
    let mut pretty: Option<String> = None;
    let mut name: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let mut cleaned = val.trim();
        if cleaned.len() >= 2
            && ((cleaned.starts_with('"') && cleaned.ends_with('"'))
                || (cleaned.starts_with('\'') && cleaned.ends_with('\'')))
        {
            cleaned = &cleaned[1..cleaned.len() - 1];
        }
        let cleaned: String = cleaned
            .chars()
            .filter(|c| !c.is_control())
            .take(128)
            .collect();
        let cleaned = cleaned.trim().to_string();
        if cleaned.is_empty() {
            continue;
        }
        if key == "PRETTY_NAME" && pretty.is_none() {
            pretty = Some(cleaned);
        } else if key == "NAME" && name.is_none() {
            name = Some(cleaned);
        }
    }

    pretty.or(name).unwrap_or_else(|| "Linux".to_string())
}

fn read_cpu_model_bounded(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file.take(65_536));
    for line in reader.lines().take(256) {
        let Ok(line) = line else {
            break;
        };
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key == "model name" || key == "Processor" || key == "Hardware" {
            let cleaned: String = val
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(128)
                .collect();
            let cleaned = cleaned.trim().to_string();
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        }
    }
    None
}

fn read_sanitized_env(name: &str, max_len: usize) -> Option<String> {
    let raw = env::var(name).ok()?;
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect();
    let trimmed = cleaned.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn parse_proc_uptime(content: &str) -> Option<u64> {
    let first = content.split_whitespace().next()?;
    let secs = first.parse::<f64>().ok()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    Some(secs as u64)
}

fn parse_proc_stat_cpu(content: &str) -> Option<(u64, u64)> {
    let line = content.lines().find(|l| l.starts_with("cpu "))?;
    let mut vals: [u64; 8] = [0; 8];
    let mut count = 0usize;
    for tok in line.split_whitespace().skip(1).take(8) {
        let parsed = tok.parse::<u64>().ok()?;
        vals[count] = parsed;
        count += 1;
    }
    if count < 4 {
        return None;
    }
    let idle_all = vals[3].saturating_add(vals[4]);
    let total = vals
        .iter()
        .fold(0u64, |acc, &v| acc.saturating_add(v));
    Some((idle_all, total))
}

fn compute_cpu_percent(prev: Option<(u64, u64)>, curr: (u64, u64)) -> Option<f64> {
    let (prev_idle, prev_total) = prev?;
    if curr.1 < prev_total || curr.0 < prev_idle {
        return None;
    }
    let total_delta = curr.1 - prev_total;
    if total_delta == 0 {
        return None;
    }
    let idle_delta = (curr.0 - prev_idle).min(total_delta);
    let busy = total_delta - idle_delta;
    let pct = (busy as f64 / total_delta as f64 * 100.0).clamp(0.0, 100.0);
    Some((pct * 10.0).round() / 10.0)
}

fn sample_cpu_percent() -> Option<f64> {
    let content = read_sysfs_capped(Path::new("/proc/stat"), 4096)?;
    let curr = parse_proc_stat_cpu(&content)?;
    let mut guard = PREV_CPU_TICKS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let prev = *guard;
    *guard = Some(curr);
    compute_cpu_percent(prev, curr)
}

fn parse_proc_loadavg(content: &str) -> Option<[f64; 3]> {
    let mut parts = content.split_whitespace();
    let mut out = [0.0f64; 3];
    for slot in &mut out {
        let val = parts.next()?.parse::<f64>().ok()?;
        if !val.is_finite() || val < 0.0 {
            return None;
        }
        *slot = (val * 100.0).round() / 100.0;
    }
    Some(out)
}

#[derive(Debug, PartialEq)]
struct MemInfo {
    mem_total_kib: u64,
    mem_available_kib: u64,
    mem_used_kib: u64,
    mem_percent: Option<f64>,
    swap_total_kib: u64,
    swap_free_kib: u64,
    swap_used_kib: u64,
    swap_percent: Option<f64>,
}

fn parse_proc_meminfo(content: &str) -> MemInfo {
    let mut mem_total: u64 = 0;
    let mut mem_available: Option<u64> = None;
    let mut mem_free: u64 = 0;
    let mut buffers: u64 = 0;
    let mut cached: u64 = 0;
    let mut swap_total: u64 = 0;
    let mut swap_free: u64 = 0;

    for line in content.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let Some(num) = rest
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        match key.trim() {
            "MemTotal" => mem_total = num,
            "MemAvailable" => mem_available = Some(num),
            "MemFree" => mem_free = num,
            "Buffers" => buffers = num,
            "Cached" => cached = num,
            "SwapTotal" => swap_total = num,
            "SwapFree" => swap_free = num,
            _ => {}
        }
    }

    let mem_avail = mem_available
        .unwrap_or_else(|| mem_free.saturating_add(buffers).saturating_add(cached));
    let mem_used = mem_total.saturating_sub(mem_avail);
    let mem_percent = if mem_total == 0 {
        None
    } else {
        let pct = (mem_used as f64 / mem_total as f64 * 100.0).clamp(0.0, 100.0);
        Some((pct * 10.0).round() / 10.0)
    };

    let swap_used = swap_total.saturating_sub(swap_free);
    let swap_percent = if swap_total == 0 {
        None
    } else {
        let pct = (swap_used as f64 / swap_total as f64 * 100.0).clamp(0.0, 100.0);
        Some((pct * 10.0).round() / 10.0)
    };

    MemInfo {
        mem_total_kib: mem_total,
        mem_available_kib: mem_avail,
        mem_used_kib: mem_used,
        mem_percent,
        swap_total_kib: swap_total,
        swap_free_kib: swap_free,
        swap_used_kib: swap_used,
        swap_percent,
    }
}

fn meminfo_to_json(mem: &MemInfo) -> serde_json::Value {
    serde_json::json!({
        "memTotalKib": mem.mem_total_kib,
        "memAvailableKib": mem.mem_available_kib,
        "memUsedKib": mem.mem_used_kib,
        "memPercent": mem.mem_percent,
        "swapTotalKib": mem.swap_total_kib,
        "swapFreeKib": mem.swap_free_kib,
        "swapUsedKib": mem.swap_used_kib,
        "swapPercent": mem.swap_percent,
    })
}

fn compute_disk_percent(used: u64, available: u64) -> Option<f64> {
    let denom = (used as u128).saturating_add(available as u128);
    if denom == 0 {
        return None;
    }
    let pct = (used as f64 / denom as f64 * 100.0).clamp(0.0, 100.0);
    Some((pct * 10.0).round() / 10.0)
}

fn parse_df_posix_bytes(output: &str, mount_label: &str) -> Option<serde_json::Value> {
    let data_line = output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .nth(1)?;
    let tokens: Vec<&str> = data_line.split_whitespace().collect();
    if tokens.len() < 5 {
        return None;
    }
    let pct_idx = tokens.iter().rposition(|t| t.ends_with('%'))?;
    if pct_idx < 3 {
        return None;
    }
    let total = tokens[pct_idx - 3].parse::<u64>().ok()?;
    let used = tokens[pct_idx - 2].parse::<u64>().ok()?;
    let available = tokens[pct_idx - 1].parse::<u64>().ok()?;
    let percent = compute_disk_percent(used, available);
    Some(serde_json::json!({
        "mount": mount_label,
        "totalBytes": total,
        "usedBytes": used,
        "availableBytes": available,
        "percent": percent,
    }))
}

fn read_disks_via_df() -> Vec<serde_json::Value> {
    let mut mounts = vec!["/"];
    if let (Ok(root_meta), Ok(home_meta)) = (fs::metadata("/"), fs::metadata("/home")) {
        if home_meta.dev() != root_meta.dev() {
            mounts.push("/home");
        }
    }

    let mut disks = Vec::new();
    for mount in mounts {
        if let Some(out) = run_readonly_stdout("df", &["-P", "-B1", mount]) {
            if let Some(entry) = parse_df_posix_bytes(&out, mount) {
                disks.push(entry);
            }
        }
    }
    disks
}

fn count_logical_cpus() -> usize {
    let cpu_root = Path::new("/sys/devices/system/cpu");
    list_sysfs_entries(cpu_root)
        .into_iter()
        .filter(|name| {
            name.strip_prefix("cpu")
                .map(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
                .unwrap_or(false)
        })
        .count()
}

fn read_peak_temp_c() -> Option<f64> {
    let mut peak: Option<f64> = None;

    let tz_root = Path::new("/sys/class/thermal");
    for entry in list_sysfs_entries(tz_root) {
        if !entry.starts_with("thermal_zone") {
            continue;
        }
        let dir = tz_root.join(&entry);
        if is_device_suspended(&dir) {
            continue;
        }
        if let Some(raw) =
            read_sysfs_capped(&dir.join("temp"), 32).and_then(|s| s.parse::<i64>().ok())
        {
            let temp_c = (raw as f64) / 1000.0;
            if temp_c.is_finite() && (1.0..=150.0).contains(&temp_c) {
                peak = Some(match peak {
                    Some(prev) => prev.max(temp_c),
                    None => temp_c,
                });
            }
        }
    }

    let hwmon_root = Path::new("/sys/class/hwmon");
    for hw_entry in list_sysfs_entries(hwmon_root) {
        if !hw_entry.starts_with("hwmon") {
            continue;
        }
        let hw_dir = hwmon_root.join(&hw_entry);
        if is_device_suspended(&hw_dir) {
            continue;
        }
        for child in list_sysfs_entries(&hw_dir) {
            if child.starts_with("temp") && child.ends_with("_input") {
                if let Some(raw) = read_sysfs_capped(&hw_dir.join(&child), 32)
                    .and_then(|s| s.parse::<i64>().ok())
                {
                    let temp_c = (raw as f64) / 1000.0;
                    if temp_c.is_finite() && (1.0..=150.0).contains(&temp_c) {
                        peak = Some(match peak {
                            Some(prev) => prev.max(temp_c),
                            None => temp_c,
                        });
                    }
                }
            }
        }
    }

    peak.map(|v| (v * 10.0).round() / 10.0)
}

fn read_dashboard_power_sysfs() -> serde_json::Value {
    const SYSFS_CAP: usize = 4096;

    let platform_profile =
        read_sysfs_capped(Path::new("/sys/firmware/acpi/platform_profile"), SYSFS_CAP);
    let governors_in_use = read_cpu_governors_in_use();
    let turbo_enabled = find_cpu_boost_node().and_then(|(node, source)| {
        let v = read_sysfs_capped(&node, 32)?;
        if source == "intel_pstate/no_turbo" {
            match v.as_str() {
                "0" => Some(true),
                "1" => Some(false),
                _ => None,
            }
        } else {
            match v.as_str() {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            }
        }
    });

    let ps_root = Path::new("/sys/class/power_supply");
    let mut mains_count = 0usize;
    let mut any_ac_online = false;
    let mut has_battery = false;
    let mut primary_battery: Option<serde_json::Value> = None;

    for entry in list_sysfs_entries(ps_root) {
        let dir = ps_root.join(&entry);
        let Some(ps_type) = read_sysfs_capped(&dir.join("type"), 64) else {
            continue;
        };
        if ps_type == "Mains" {
            mains_count += 1;
            if read_sysfs_capped(&dir.join("online"), 16).as_deref() == Some("1") {
                any_ac_online = true;
            }
        } else if ps_type == "Battery" {
            let scope = read_sysfs_capped(&dir.join("scope"), 64);
            if scope.as_deref() == Some("Device") {
                continue;
            }
            has_battery = true;
            if primary_battery.is_none() {
                let status = read_sysfs_capped(&dir.join("status"), 64);
                let capacity = read_sysfs_capped(&dir.join("capacity"), 32)
                    .and_then(|s| s.parse::<i64>().ok())
                    .map(|v| v.clamp(0, 100) as u8);
                let energy_full = read_sysfs_capped(&dir.join("energy_full"), 64)
                    .and_then(|s| s.parse::<i64>().ok());
                let energy_full_design = read_sysfs_capped(&dir.join("energy_full_design"), 64)
                    .and_then(|s| s.parse::<i64>().ok());
                let charge_full = read_sysfs_capped(&dir.join("charge_full"), 64)
                    .and_then(|s| s.parse::<i64>().ok());
                let charge_full_design = read_sysfs_capped(&dir.join("charge_full_design"), 64)
                    .and_then(|s| s.parse::<i64>().ok());
                let health_percent = if energy_full.is_some() && energy_full_design.is_some() {
                    compute_battery_health(energy_full, energy_full_design)
                } else {
                    compute_battery_health(charge_full, charge_full_design)
                };
                let power_now = read_sysfs_capped(&dir.join("power_now"), 64)
                    .and_then(|s| s.parse::<i64>().ok());
                let current_now = read_sysfs_capped(&dir.join("current_now"), 64)
                    .and_then(|s| s.parse::<i64>().ok());
                let voltage_now = read_sysfs_capped(&dir.join("voltage_now"), 64)
                    .and_then(|s| s.parse::<i64>().ok());
                let power_draw_watts = compute_power_draw_watts(power_now, current_now, voltage_now);

                primary_battery = Some(serde_json::json!({
                    "name": entry,
                    "status": status,
                    "capacity": capacity,
                    "healthPercent": health_percent,
                    "powerDrawWatts": power_draw_watts,
                }));
            }
        }
    }

    let ac_online = if mains_count > 0 {
        Some(any_ac_online)
    } else {
        None
    };

    let drm_root = Path::new("/sys/class/drm");
    let mut gpus: Vec<serde_json::Value> = Vec::new();
    for entry in list_sysfs_entries(drm_root) {
        let is_card = entry
            .strip_prefix("card")
            .map(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(false);
        if !is_card {
            continue;
        }
        let dev_dir = drm_root.join(&entry).join("device");
        let vendor = map_gpu_vendor(read_sysfs_capped(&dev_dir.join("vendor"), 32).as_deref());
        let uevent = read_sysfs_capped(&dev_dir.join("uevent"), SYSFS_CAP).unwrap_or_default();
        let driver = uevent.lines().find_map(|line| {
            let v = line.strip_prefix("DRIVER=")?.trim();
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        });
        let runtime_status = read_sysfs_capped(&dev_dir.join("power/runtime_status"), 64);
        gpus.push(serde_json::json!({
            "card": entry,
            "vendor": vendor,
            "driver": driver,
            "runtimeStatus": runtime_status,
        }));
    }

    let peak_temp_c = read_peak_temp_c();

    serde_json::json!({
        "acOnline": ac_online,
        "hasBattery": has_battery,
        "primaryBattery": primary_battery,
        "platformProfile": platform_profile,
        "governorsInUse": governors_in_use,
        "turboEnabled": turbo_enabled,
        "peakTempC": peak_temp_c,
        "gpus": gpus,
    })
}

#[tauri::command]
pub async fn get_dashboard_overview() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_dashboard_overview_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_dashboard_overview_impl() -> Result<String, String> {
    let distro = read_sysfs_capped(Path::new("/etc/os-release"), 8192)
        .map(|c| parse_os_release(&c))
        .unwrap_or_else(|| "Linux".to_string());
    let kernel = read_sysfs_capped(Path::new("/proc/sys/kernel/osrelease"), 256);
    let hostname = read_sysfs_capped(Path::new("/proc/sys/kernel/hostname"), 256);
    let cpu_model = read_cpu_model_bounded(Path::new("/proc/cpuinfo"));
    let desktop = read_sanitized_env("XDG_CURRENT_DESKTOP", 64);
    let session_type = read_sanitized_env("XDG_SESSION_TYPE", 32);
    let uptime_seconds =
        read_sysfs_capped(Path::new("/proc/uptime"), 128).and_then(|c| parse_proc_uptime(&c));

    let logical_cpu_count = count_logical_cpus();
    let cpu_percent = sample_cpu_percent();
    let load_avg =
        read_sysfs_capped(Path::new("/proc/loadavg"), 128).and_then(|c| parse_proc_loadavg(&c));
    let mem_info = read_sysfs_capped(Path::new("/proc/meminfo"), 16_384)
        .map(|c| parse_proc_meminfo(&c))
        .unwrap_or(MemInfo {
            mem_total_kib: 0,
            mem_available_kib: 0,
            mem_used_kib: 0,
            mem_percent: None,
            swap_total_kib: 0,
            swap_free_kib: 0,
            swap_used_kib: 0,
            swap_percent: None,
        });
    let disks = read_disks_via_df();

    let bbr_enabled = read_sysfs_capped(
        Path::new("/proc/sys/net/ipv4/tcp_congestion_control"),
        64,
    )
    .map(|v| v == "bbr")
    .unwrap_or(false);
    let wifi_powersave = get_wifi_powersave_impl().unwrap_or_else(|_| "unknown".to_string());
    // Report boolean only — never expose proxy URLs or credentials on Dashboard.
    let proxy_enabled = get_proxy_mode_impl()
        .map(|m| !m.is_empty() && m != "none")
        .unwrap_or(false);
    let (active_connection, dns_mode) = match get_dns_profile_impl()
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
    {
        Some(val) => {
            let conn = val["connection"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let mode = val["profile"]
                .as_str()
                .unwrap_or("none")
                .to_string();
            (conn, mode)
        }
        None => (None, "none".to_string()),
    };
    let active_connection = match get_active_connection() {
        Ok(c) if c.conn_type == "802-11-wireless" => {
            read_wifi_profile_ssid(&c.uuid).or(active_connection)
        }
        _ => active_connection,
    };
    let hotspot_active = query_service_state("tuxtune-hotspot.service") == "active";

    let mut power = read_dashboard_power_sysfs();
    let ppd_active = query_service_state("power-profiles-daemon.service") == "active";
    let tuned_ppd_active = query_service_state("tuned-ppd.service") == "active";
    let tuned_active = query_service_state("tuned.service") == "active";
    let tlp_active = query_service_state("tlp.service") == "active";
    let auto_cpufreq_active = query_service_state("auto-cpufreq.service") == "active";

    // D-Bus activation guard: only invoke powerprofilesctl when a daemon is already active.
    let active_profile = if ppd_active || tuned_ppd_active {
        run_readonly_stdout("powerprofilesctl", &["get"])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let has_ppd_or_tuned = ppd_active || tuned_active || tuned_ppd_active;
    let daemon_conflict_count = usize::from(tlp_active && has_ppd_or_tuned)
        + usize::from(auto_cpufreq_active && has_ppd_or_tuned);
    let prime_mode = run_readonly_stdout("prime-select", &["query"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if let Some(obj) = power.as_object_mut() {
        obj.insert("activeProfile".to_string(), serde_json::json!(active_profile));
        obj.insert(
            "daemonConflictCount".to_string(),
            serde_json::json!(daemon_conflict_count),
        );
        obj.insert("primeMode".to_string(), serde_json::json!(prime_mode));
    }

    Ok(serde_json::json!({
        "host": {
            "distro": distro,
            "kernel": kernel,
            "hostname": hostname,
            "arch": env::consts::ARCH,
            "cpuModel": cpu_model,
            "desktop": desktop,
            "sessionType": session_type,
            "uptimeSeconds": uptime_seconds,
        },
        "resources": {
            "logicalCpuCount": logical_cpu_count,
            "cpuPercent": cpu_percent,
            "loadAvg": load_avg,
            "memory": meminfo_to_json(&mem_info),
            "disks": disks,
        },
        "network": {
            "bbrEnabled": bbr_enabled,
            "wifiPowersave": wifi_powersave,
            "proxyEnabled": proxy_enabled,
            "activeConnection": active_connection,
            "dnsMode": dns_mode,
            "hotspotActive": hotspot_active,
        },
        "power": power,
    })
    .to_string())
}

#[tauri::command]
pub async fn get_dashboard_telemetry() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_dashboard_telemetry_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_dashboard_telemetry_impl() -> Result<String, String> {
    // Strictly pure /proc + /sys reads — zero subprocess spawns.
    let uptime_seconds =
        read_sysfs_capped(Path::new("/proc/uptime"), 128).and_then(|c| parse_proc_uptime(&c));
    let logical_cpu_count = count_logical_cpus();
    let cpu_percent = sample_cpu_percent();
    let load_avg =
        read_sysfs_capped(Path::new("/proc/loadavg"), 128).and_then(|c| parse_proc_loadavg(&c));
    let mem_info = read_sysfs_capped(Path::new("/proc/meminfo"), 16_384)
        .map(|c| parse_proc_meminfo(&c))
        .unwrap_or(MemInfo {
            mem_total_kib: 0,
            mem_available_kib: 0,
            mem_used_kib: 0,
            mem_percent: None,
            swap_total_kib: 0,
            swap_free_kib: 0,
            swap_used_kib: 0,
            swap_percent: None,
        });
    let power = read_dashboard_power_sysfs();

    Ok(serde_json::json!({
        "uptimeSeconds": uptime_seconds,
        "resources": {
            "logicalCpuCount": logical_cpu_count,
            "cpuPercent": cpu_percent,
            "loadAvg": load_avg,
            "memory": meminfo_to_json(&mem_info),
        },
        "power": power,
    })
    .to_string())
}

// ---------------------------------------------------------------------------
// Snapshots (strict validated JSON export, preview & safe restore)
// ---------------------------------------------------------------------------

const MAX_SNAPSHOT_BYTES: usize = 64 * 1024;
const SNAPSHOT_SCHEMA_VERSION: u32 = 1;

const ALLOWED_SNAPSHOT_KEYS: &[&str] = &[
    "network.tcpBbr",
    "network.wifiPowersave",
    "network.dns",
    "network.systemProxy",
    "power.profile",
    "power.cpuBoost",
    "power.batteryChargeLimit",
    "power.conservationMode",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct TuxTuneSnapshot {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    #[serde(rename = "exportedAt", default, skip_serializing_if = "Option::is_none")]
    exported_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metadata: Option<SnapshotMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    network: Option<SnapshotNetwork>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    power: Option<SnapshotPower>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct SnapshotMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    distro: Option<String>,
    /// Informational only — never automatically applied during restore.
    #[serde(rename = "primeMode", default, skip_serializing_if = "Option::is_none")]
    prime_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct SnapshotNetwork {
    #[serde(rename = "tcpBbr", default, skip_serializing_if = "Option::is_none")]
    tcp_bbr: Option<bool>,
    #[serde(rename = "wifiPowersave", default, skip_serializing_if = "Option::is_none")]
    wifi_powersave: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dns: Option<SnapshotDns>,
    #[serde(rename = "systemProxy", default, skip_serializing_if = "Option::is_none")]
    system_proxy: Option<SnapshotProxy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct SnapshotDns {
    mode: String,
    #[serde(rename = "customServers", default)]
    custom_servers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct SnapshotProxy {
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(rename = "ignoreHosts", default)]
    ignore_hosts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct SnapshotPower {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    #[serde(rename = "cpuBoost", default, skip_serializing_if = "Option::is_none")]
    cpu_boost: Option<bool>,
    #[serde(
        rename = "batteryChargeLimit",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    battery_charge_limit: Option<SnapshotChargeLimit>,
    #[serde(
        rename = "conservationMode",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    conservation_mode: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct SnapshotChargeLimit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start: Option<u8>,
    end: u8,
}

fn utc_timestamp_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let secs_of_day = secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil-from-days algorithm (UTC, pure integer math).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn validate_snapshot(snap: &TuxTuneSnapshot) -> Result<(), String> {
    if snap.schema_version != SNAPSHOT_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported snapshot schemaVersion {} (expected {SNAPSHOT_SCHEMA_VERSION}).",
            snap.schema_version
        ));
    }

    if let Some(ref ts) = snap.exported_at {
        if ts.len() > 64 || ts.chars().any(|c| c.is_control()) {
            return Err("Invalid exportedAt timestamp in snapshot.".to_string());
        }
    }

    if let Some(ref meta) = snap.metadata {
        if let Some(ref distro) = meta.distro {
            if distro.len() > 128 || distro.chars().any(|c| c.is_control()) {
                return Err("Invalid metadata.distro value in snapshot.".to_string());
            }
        }
        if let Some(ref prime) = meta.prime_mode {
            if prime.is_empty()
                || prime.len() > 32
                || prime.starts_with('-')
                || !prime
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err("Invalid metadata.primeMode value in snapshot.".to_string());
            }
        }
    }

    if let Some(ref net) = snap.network {
        if let Some(ref ws) = net.wifi_powersave {
            match ws.as_str() {
                "enabled" | "disabled" => {}
                _ => {
                    return Err(format!(
                        "Invalid network.wifiPowersave value '{ws}'. Allowed: enabled, disabled."
                    ));
                }
            }
        }

        if let Some(ref dns) = net.dns {
            match dns.mode.as_str() {
                "automatic" | "cloudflare" | "google" | "custom" => {}
                _ => {
                    return Err(format!(
                        "Invalid network.dns.mode '{}'. Allowed: automatic, cloudflare, google, custom.",
                        dns.mode
                    ));
                }
            }
            if dns.custom_servers.len() > 4 {
                return Err("network.dns.customServers may contain at most 4 entries.".to_string());
            }
            for server in &dns.custom_servers {
                let s = server.trim();
                if s.is_empty() || s.parse::<Ipv4Addr>().is_err() {
                    return Err(format!(
                        "Invalid IPv4 DNS server '{s}' in network.dns.customServers."
                    ));
                }
            }
            if dns.mode == "custom" {
                if dns.custom_servers.is_empty() || dns.custom_servers.len() > 2 {
                    return Err(
                        "Custom DNS snapshots must specify 1 or 2 valid IPv4 servers.".to_string(),
                    );
                }
            } else if !dns.custom_servers.is_empty() {
                return Err(
                    "network.dns.customServers must be empty unless mode is 'custom'.".to_string(),
                );
            }
        }

        if let Some(ref proxy) = net.system_proxy {
            if proxy.ignore_hosts.len() > 32 {
                return Err(
                    "network.systemProxy.ignoreHosts may contain at most 32 entries.".to_string(),
                );
            }
            validate_ignore_hosts(&proxy.ignore_hosts)?;
            if proxy.enabled {
                let host = proxy
                    .host
                    .as_deref()
                    .ok_or_else(|| "Enabled systemProxy snapshot is missing host.".to_string())?;
                let port = proxy
                    .port
                    .ok_or_else(|| "Enabled systemProxy snapshot is missing port.".to_string())?;
                validate_proxy_target(host, port)?;
            } else if let Some(ref host) = proxy.host {
                if !host.trim().is_empty() {
                    validate_proxy_target(host, proxy.port.unwrap_or(8080))?;
                }
            }
        }
    }

    if let Some(ref power) = snap.power {
        if let Some(ref profile) = power.profile {
            validate_power_profile_slug(profile)?;
        }
        if let Some(ref limit) = power.battery_charge_limit {
            charge_limit_write_order(limit.start, limit.end, Some(100))?;
        }
    }

    Ok(())
}

fn parse_and_validate_snapshot(bytes: &[u8]) -> Result<TuxTuneSnapshot, String> {
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err("Snapshot file exceeds the 64 KiB size limit.".to_string());
    }
    let snap: TuxTuneSnapshot = serde_json::from_slice(bytes)
        .map_err(|err| format!("Invalid snapshot JSON format: {err}"))?;
    validate_snapshot(&snap)?;
    Ok(snap)
}

fn read_snapshot_file_safe(path: &Path) -> Result<Vec<u8>, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|err| format!("Failed to open snapshot file safely: {err}"))?;

    let meta = file
        .metadata()
        .map_err(|err| format!("Failed to inspect snapshot file metadata: {err}"))?;
    if !meta.is_file() {
        return Err("Selected path is not a regular file.".to_string());
    }

    let mut buf = Vec::new();
    file.take((MAX_SNAPSHOT_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("Failed to read snapshot file: {err}"))?;
    if buf.len() > MAX_SNAPSHOT_BYTES {
        return Err("Snapshot file exceeds the 64 KiB size limit.".to_string());
    }
    Ok(buf)
}

fn write_snapshot_file_atomic(dest: &Path, content: &str) -> Result<(), String> {
    if content.len() > MAX_SNAPSHOT_BYTES {
        return Err("Snapshot payload exceeds the 64 KiB size limit.".to_string());
    }

    if let Ok(meta) = fs::symlink_metadata(dest) {
        if meta.file_type().is_symlink() {
            return Err("Refusing to overwrite a symbolic link.".to_string());
        }
        if meta.is_dir() {
            return Err("Destination path is a directory.".to_string());
        }
    }

    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "Destination path has no valid parent directory.".to_string())?;
    if !parent.is_dir() {
        return Err("Destination parent directory does not exist.".to_string());
    }

    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = parent.join(format!(".tuxtune-snapshot.{pid}.{nanos}.tmp"));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp_path)
        .map_err(|err| format!("Failed to create temporary snapshot file: {err}"))?;

    let write_res = file
        .write_all(content.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to write snapshot file: {err}"));
    }

    if let Err(err) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to save snapshot file: {err}"));
    }

    Ok(())
}

fn open_native_file_dialog(save: bool) -> Result<Option<PathBuf>, String> {
    if let Ok(zenity) = resolve_bin("zenity") {
        let mut cmd = Command::new(zenity);
        cmd.arg("--file-selection");
        if save {
            cmd.arg("--save")
                .arg("--title=Export TuxTune Snapshot")
                .arg("--filename=tuxtune-snapshot.json");
        } else {
            cmd.arg("--title=Import TuxTune Snapshot");
        }
        cmd.arg("--file-filter=JSON files (*.json) | *.json");

        let out = cmd
            .output()
            .map_err(|err| format!("Failed to launch file dialog (zenity): {err}"))?;
        return match out.status.code() {
            Some(0) => {
                let raw = String::from_utf8_lossy(&out.stdout);
                let trimmed = raw.trim_end_matches(&['\r', '\n'][..]);
                if trimmed.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(PathBuf::from(trimmed)))
                }
            }
            Some(1) | Some(5) => Ok(None),
            _ => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let msg = stderr.trim();
                if msg.is_empty() {
                    Err("File dialog exited unexpectedly.".to_string())
                } else {
                    Err(format!("File dialog error: {msg}"))
                }
            }
        };
    }

    if let Ok(kdialog) = resolve_bin("kdialog") {
        let home = env::var("HOME").unwrap_or_else(|_| "/".to_string());
        let mut cmd = Command::new(kdialog);
        if save {
            let default_path = Path::new(&home)
                .join("tuxtune-snapshot.json")
                .to_string_lossy()
                .to_string();
            cmd.arg("--getsavefilename")
                .arg(default_path)
                .arg("JSON files (*.json)")
                .arg("--title")
                .arg("Export TuxTune Snapshot");
        } else {
            cmd.arg("--getopenfilename")
                .arg(home)
                .arg("JSON files (*.json)")
                .arg("--title")
                .arg("Import TuxTune Snapshot");
        }

        let out = cmd
            .output()
            .map_err(|err| format!("Failed to launch file dialog (kdialog): {err}"))?;
        return match out.status.code() {
            Some(0) => {
                let raw = String::from_utf8_lossy(&out.stdout);
                let trimmed = raw.trim_end_matches(&['\r', '\n'][..]);
                if trimmed.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(PathBuf::from(trimmed)))
                }
            }
            Some(1) => Ok(None),
            _ => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let msg = stderr.trim();
                if msg.is_empty() {
                    Err("File dialog exited unexpectedly.".to_string())
                } else {
                    Err(format!("File dialog error: {msg}"))
                }
            }
        };
    }

    Err("No native file dialog tool found (install zenity or kdialog).".to_string())
}

struct HostBatteryThresholdInfo {
    battery_name: String,
    has_start: bool,
    start: Option<u8>,
    end: Option<u8>,
}

fn find_first_threshold_battery() -> Option<HostBatteryThresholdInfo> {
    let ps_root = Path::new("/sys/class/power_supply");
    for entry in list_sysfs_entries(ps_root) {
        let dir = ps_root.join(&entry);
        let Some(ps_type) = read_sysfs_capped(&dir.join("type"), 64) else {
            continue;
        };
        if ps_type != "Battery" {
            continue;
        }
        if read_sysfs_capped(&dir.join("scope"), 64).as_deref() == Some("Device") {
            continue;
        }

        let end = read_sysfs_capped(&dir.join("charge_control_end_threshold"), 32)
            .or_else(|| read_sysfs_capped(&dir.join("charge_stop_threshold"), 32))
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|&v| v <= 100);
        if end.is_none() {
            continue;
        }

        let start_node_exists = dir.join("charge_control_start_threshold").is_file()
            || dir.join("charge_start_threshold").is_file();
        let start = read_sysfs_capped(&dir.join("charge_control_start_threshold"), 32)
            .or_else(|| read_sysfs_capped(&dir.join("charge_start_threshold"), 32))
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|&v| v <= 100);

        return Some(HostBatteryThresholdInfo {
            battery_name: entry,
            has_start: start_node_exists && start.is_some(),
            start,
            end,
        });
    }
    None
}

fn read_current_cpu_boost() -> Option<bool> {
    let (node, source) = find_cpu_boost_node()?;
    let v = read_sysfs_capped(&node, 32)?;
    if source == "intel_pstate/no_turbo" {
        match v.as_str() {
            "0" => Some(true),
            "1" => Some(false),
            _ => None,
        }
    } else {
        match v.as_str() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        }
    }
}

fn read_current_conservation_mode() -> Option<bool> {
    let node = find_ideapad_conservation_node()?;
    match read_sysfs_capped(&node, 16)?.as_str() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn read_current_power_profile_info() -> (Option<String>, Vec<String>, bool, bool) {
    let ppd_active = query_service_state("power-profiles-daemon.service") == "active";
    let tuned_ppd_active = query_service_state("tuned-ppd.service") == "active";
    let tuned_active = query_service_state("tuned.service") == "active";
    let tlp_active = query_service_state("tlp.service") == "active";
    let auto_cpufreq_active = query_service_state("auto-cpufreq.service") == "active";

    let manager_active = ppd_active || tuned_ppd_active;
    let has_conflict =
        (tlp_active || auto_cpufreq_active) && (ppd_active || tuned_active || tuned_ppd_active);

    // D-Bus activation guard: only run powerprofilesctl when a daemon is already active.
    if !manager_active {
        return (None, Vec::new(), false, has_conflict);
    }

    let (profiles, active_from_list) = run_readonly_stdout("powerprofilesctl", &["list"])
        .map(|out| parse_powerprofilesctl_list(&out))
        .unwrap_or_default();
    let active = active_from_list.or_else(|| {
        run_readonly_stdout("powerprofilesctl", &["get"])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    });

    (active, profiles, true, has_conflict)
}

fn collect_current_snapshot() -> TuxTuneSnapshot {
    let distro = read_sysfs_capped(Path::new("/etc/os-release"), 8192).map(|c| parse_os_release(&c));
    let prime_mode = run_readonly_stdout("prime-select", &["query"])
        .map(|s| s.trim().to_string())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 32
                && !s.starts_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });

    let tcp_bbr = read_sysfs_capped(
        Path::new("/proc/sys/net/ipv4/tcp_congestion_control"),
        64,
    )
    .map(|v| v == "bbr");

    let wifi_powersave = get_wifi_powersave_impl()
        .ok()
        .and_then(|v| match v.as_str() {
            "enabled" | "disabled" => Some(v),
            _ => None,
        });

    let dns = get_dns_profile_impl()
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|val| {
            let profile = val["profile"].as_str()?;
            match profile {
                "default" => Some(SnapshotDns {
                    mode: "automatic".to_string(),
                    custom_servers: Vec::new(),
                }),
                "cloudflare" => Some(SnapshotDns {
                    mode: "cloudflare".to_string(),
                    custom_servers: Vec::new(),
                }),
                "google" => Some(SnapshotDns {
                    mode: "google".to_string(),
                    custom_servers: Vec::new(),
                }),
                "custom" => {
                    let servers: Vec<String> = val["dns"]
                        .as_str()
                        .unwrap_or("")
                        .split(',')
                        .map(str::trim)
                        .filter(|s| s.parse::<Ipv4Addr>().is_ok())
                        .take(2)
                        .map(ToString::to_string)
                        .collect();
                    if servers.is_empty() {
                        None
                    } else {
                        Some(SnapshotDns {
                            mode: "custom".to_string(),
                            custom_servers: servers,
                        })
                    }
                }
                _ => None,
            }
        });

    let system_proxy = get_proxy_mode_impl().ok().and_then(|mode| {
        let cfg = get_proxy_config_impl()
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
        let raw_ignore: Vec<String> = cfg
            .as_ref()
            .and_then(|v| v["ignoreHosts"].as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(ToString::to_string))
                    .take(32)
                    .collect()
            })
            .unwrap_or_default();
        let ignore_hosts = validate_ignore_hosts(&raw_ignore).unwrap_or_default();

        if mode == "manual" {
            let host = cfg
                .as_ref()
                .and_then(|v| v["host"].as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let port = cfg
                .as_ref()
                .and_then(|v| v["port"].as_u64())
                .and_then(|p| u16::try_from(p).ok())
                .unwrap_or(0);
            if validate_proxy_target(&host, port).is_ok() {
                Some(SnapshotProxy {
                    enabled: true,
                    host: Some(host),
                    port: Some(port),
                    ignore_hosts,
                })
            } else {
                None
            }
        } else {
            Some(SnapshotProxy {
                enabled: false,
                host: None,
                port: None,
                ignore_hosts,
            })
        }
    });

    let (active_profile, _, _, _) = read_current_power_profile_info();
    let cpu_boost = read_current_cpu_boost();
    let battery_charge_limit = find_first_threshold_battery().and_then(|info| {
        let end = info.end?;
        if (40..=100).contains(&end) {
            let start = info.start.filter(|&s| s <= 99 && s < end);
            Some(SnapshotChargeLimit { start, end })
        } else {
            None
        }
    });
    let conservation_mode = read_current_conservation_mode();

    TuxTuneSnapshot {
        schema_version: SNAPSHOT_SCHEMA_VERSION,
        exported_at: Some(utc_timestamp_iso8601()),
        metadata: Some(SnapshotMetadata { distro, prime_mode }),
        network: Some(SnapshotNetwork {
            tcp_bbr,
            wifi_powersave,
            dns,
            system_proxy,
        }),
        power: Some(SnapshotPower {
            profile: active_profile,
            cpu_boost,
            battery_charge_limit,
            conservation_mode,
        }),
    }
}

fn format_dns_summary(dns: &SnapshotDns) -> String {
    match dns.mode.as_str() {
        "automatic" => "Automatic".to_string(),
        "cloudflare" => "Cloudflare".to_string(),
        "google" => "Google".to_string(),
        "custom" => format!("Custom ({})", dns.custom_servers.join(", ")),
        other => other.to_string(),
    }
}

fn format_proxy_summary(proxy: &SnapshotProxy) -> String {
    if !proxy.enabled {
        return "Off".to_string();
    }
    match (proxy.host.as_deref(), proxy.port) {
        (Some(h), Some(p)) => format!("Manual ({h}:{p})"),
        _ => "Manual".to_string(),
    }
}

fn format_charge_limit_summary(limit: &SnapshotChargeLimit) -> String {
    match limit.start {
        Some(s) => format!("{s}% – {}%", limit.end),
        None => format!("Stop at {}%", limit.end),
    }
}

fn build_snapshot_diff(snap: &TuxTuneSnapshot) -> Vec<serde_json::Value> {
    let current = collect_current_snapshot();
    let mut changes: Vec<serde_json::Value> = Vec::new();

    if let Some(ref net) = snap.network {
        if let Some(target_bbr) = net.tcp_bbr {
            let cur_bbr = current.network.as_ref().and_then(|n| n.tcp_bbr);
            let supported = Path::new("/proc/sys/net/ipv4/tcp_congestion_control").exists();
            changes.push(serde_json::json!({
                "key": "network.tcpBbr",
                "label": "Faster Internet (BBR)",
                "current": cur_bbr.map(|b| if b { "Active" } else { "Standard" }).unwrap_or("Unknown"),
                "target": if target_bbr { "Active" } else { "Standard" },
                "differs": cur_bbr != Some(target_bbr),
                "supported": supported,
                "reason": if supported { serde_json::Value::Null } else { serde_json::json!("TCP congestion control sysctl is unavailable on this system.") },
                "requiresAdmin": true,
            }));
        }

        if let Some(ref target_ws) = net.wifi_powersave {
            let cur_ws = current
                .network
                .as_ref()
                .and_then(|n| n.wifi_powersave.as_deref());
            let supported = resolve_bin("nmcli").is_ok();
            let fmt = |v: &str| match v {
                "enabled" => "On",
                "disabled" => "Off",
                _ => "Unknown",
            };
            changes.push(serde_json::json!({
                "key": "network.wifiPowersave",
                "label": "Wi-Fi Battery Saver",
                "current": cur_ws.map(fmt).unwrap_or("Default / Unknown"),
                "target": fmt(target_ws),
                "differs": cur_ws != Some(target_ws.as_str()),
                "supported": supported,
                "reason": if supported { serde_json::Value::Null } else { serde_json::json!("NetworkManager (nmcli) is not available.") },
                "requiresAdmin": true,
            }));
        }

        if let Some(ref target_dns) = net.dns {
            let cur_dns = current.network.as_ref().and_then(|n| n.dns.as_ref());
            let supported = get_active_connection().is_ok();
            let differs = cur_dns != Some(target_dns);
            changes.push(serde_json::json!({
                "key": "network.dns",
                "label": "DNS Provider",
                "current": cur_dns.map(format_dns_summary).unwrap_or_else(|| "Offline / Unknown".to_string()),
                "target": format_dns_summary(target_dns),
                "differs": differs,
                "supported": supported,
                "reason": if supported { serde_json::Value::Null } else { serde_json::json!("No active NetworkManager connection to update.") },
                "requiresAdmin": false,
            }));
        }

        if let Some(ref target_proxy) = net.system_proxy {
            let cur_proxy = current
                .network
                .as_ref()
                .and_then(|n| n.system_proxy.as_ref());
            let supported = resolve_bin("gsettings").is_ok();
            let differs = cur_proxy != Some(target_proxy);
            changes.push(serde_json::json!({
                "key": "network.systemProxy",
                "label": "System Proxy",
                "current": cur_proxy.map(format_proxy_summary).unwrap_or_else(|| "Unknown".to_string()),
                "target": format_proxy_summary(target_proxy),
                "differs": differs,
                "supported": supported,
                "reason": if supported { serde_json::Value::Null } else { serde_json::json!("GNOME settings (gsettings) is not available.") },
                "requiresAdmin": false,
            }));
        }
    }

    if let Some(ref power) = snap.power {
        if let Some(ref target_profile) = power.profile {
            let (cur_profile, available_profiles, manager_active, has_conflict) =
                read_current_power_profile_info();
            let (supported, reason) = if !manager_active {
                (
                    false,
                    Some("No active power-profiles-daemon or tuned-ppd service.".to_string()),
                )
            } else if has_conflict {
                (
                    false,
                    Some("Competing power managers are active on this system.".to_string()),
                )
            } else if !available_profiles.contains(target_profile) {
                (
                    false,
                    Some(format!(
                        "Profile '{target_profile}' is not available on this system."
                    )),
                )
            } else {
                (true, None)
            };
            changes.push(serde_json::json!({
                "key": "power.profile",
                "label": "Power Profile",
                "current": cur_profile.as_deref().unwrap_or("Unavailable"),
                "target": target_profile,
                "differs": cur_profile.as_deref() != Some(target_profile.as_str()),
                "supported": supported,
                "reason": reason,
                "requiresAdmin": false,
            }));
        }

        if let Some(target_boost) = power.cpu_boost {
            let cur_boost = read_current_cpu_boost();
            let supported = find_cpu_boost_node().is_some();
            changes.push(serde_json::json!({
                "key": "power.cpuBoost",
                "label": "CPU Boost / Turbo",
                "current": cur_boost.map(|b| if b { "Enabled" } else { "Disabled" }).unwrap_or("Unavailable"),
                "target": if target_boost { "Enabled" } else { "Disabled" },
                "differs": cur_boost != Some(target_boost),
                "supported": supported,
                "reason": if supported { serde_json::Value::Null } else { serde_json::json!("CPU boost control is not exposed on this hardware.") },
                "requiresAdmin": true,
            }));
        }

        if let Some(ref target_limit) = power.battery_charge_limit {
            let bat = find_first_threshold_battery();
            let (supported, reason, cur_label, differs) = match bat {
                None => (
                    false,
                    Some("No battery with configurable charge limits was detected.".to_string()),
                    "Not supported".to_string(),
                    false,
                ),
                Some(info) => {
                    let cur_limit = info.end.map(|end| SnapshotChargeLimit {
                        start: info.start,
                        end,
                    });
                    let cur_str = cur_limit
                        .as_ref()
                        .map(format_charge_limit_summary)
                        .unwrap_or_else(|| "Unknown".to_string());
                    if target_limit.start.is_some() && !info.has_start {
                        (
                            false,
                            Some("This battery only supports a stop threshold (no start threshold).".to_string()),
                            cur_str,
                            cur_limit.as_ref() != Some(target_limit),
                        )
                    } else {
                        (
                            true,
                            None,
                            cur_str,
                            cur_limit.as_ref() != Some(target_limit),
                        )
                    }
                }
            };
            changes.push(serde_json::json!({
                "key": "power.batteryChargeLimit",
                "label": "Battery Charge Limit",
                "current": cur_label,
                "target": format_charge_limit_summary(target_limit),
                "differs": differs,
                "supported": supported,
                "reason": reason,
                "requiresAdmin": true,
            }));
        }

        if let Some(target_cons) = power.conservation_mode {
            let cur_cons = read_current_conservation_mode();
            let supported = find_ideapad_conservation_node().is_some();
            changes.push(serde_json::json!({
                "key": "power.conservationMode",
                "label": "Conservation Mode",
                "current": cur_cons.map(|b| if b { "On" } else { "Off" }).unwrap_or("Not supported"),
                "target": if target_cons { "On" } else { "Off" },
                "differs": cur_cons != Some(target_cons),
                "supported": supported,
                "reason": if supported { serde_json::Value::Null } else { serde_json::json!("Conservation mode is not supported on this hardware.") },
                "requiresAdmin": true,
            }));
        }
    }

    changes
}

fn snapshot_key_meta(key: &str) -> (&'static str, bool) {
    match key {
        "network.tcpBbr" => ("Faster Internet (BBR)", true),
        "network.wifiPowersave" => ("Wi-Fi Battery Saver", true),
        "network.dns" => ("DNS Provider", false),
        "network.systemProxy" => ("System Proxy", false),
        "power.profile" => ("Power Profile", false),
        "power.cpuBoost" => ("CPU Boost / Turbo", true),
        "power.batteryChargeLimit" => ("Battery Charge Limit", true),
        "power.conservationMode" => ("Conservation Mode", true),
        _ => ("Setting", false),
    }
}

#[tauri::command]
pub async fn get_snapshot_preview() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_snapshot_preview_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_snapshot_preview_impl() -> Result<String, String> {
    let snap = collect_current_snapshot();
    validate_snapshot(&snap)?;
    serde_json::to_string_pretty(&snap)
        .map_err(|err| format!("Failed to serialize snapshot preview: {err}"))
}

#[tauri::command]
pub async fn export_snapshot() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let snap = collect_current_snapshot();
        validate_snapshot(&snap)?;
        let pretty = serde_json::to_string_pretty(&snap)
            .map_err(|err| format!("Failed to serialize snapshot: {err}"))?;
        let Some(path) = open_native_file_dialog(true)? else {
            return Ok(serde_json::json!({ "cancelled": true }).to_string());
        };
        write_snapshot_file_atomic(&path, &pretty)?;
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "tuxtune-snapshot.json".to_string());
        Ok(serde_json::json!({
            "cancelled": false,
            "filename": filename,
            "schemaVersion": SNAPSHOT_SCHEMA_VERSION,
        })
        .to_string())
    })
    .await
    .map_err(|err| format!("Snapshot export task failed: {err}"))?
}

#[tauri::command]
pub async fn import_snapshot_preview() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = open_native_file_dialog(false)? else {
            return Ok(serde_json::json!({ "cancelled": true }).to_string());
        };
        let bytes = read_snapshot_file_safe(&path)?;
        let snap = parse_and_validate_snapshot(&bytes)?;
        let changes = build_snapshot_diff(&snap);
        let snapshot_json = serde_json::to_string(&snap)
            .map_err(|err| format!("Failed to serialize validated snapshot: {err}"))?;
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "snapshot.json".to_string());

        Ok(serde_json::json!({
            "cancelled": false,
            "filename": filename,
            "snapshotJson": snapshot_json,
            "snapshot": snap,
            "changes": changes,
        })
        .to_string())
    })
    .await
    .map_err(|err| format!("Snapshot import task failed: {err}"))?
}

#[tauri::command]
pub async fn apply_snapshot(snapshot_json: String,
    selected_keys: Vec<String>,) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || apply_snapshot_impl(snapshot_json, selected_keys))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn apply_snapshot_impl(
    snapshot_json: String,
    selected_keys: Vec<String>,
) -> Result<String, String> {
    if snapshot_json.len() > MAX_SNAPSHOT_BYTES {
        return Err("Snapshot payload exceeds the 64 KiB size limit.".to_string());
    }
    if selected_keys.len() > 16 {
        return Err("Too many snapshot keys requested.".to_string());
    }

    let snap = parse_and_validate_snapshot(snapshot_json.as_bytes())?;

    let mut deduped: Vec<String> = Vec::new();
    for key in selected_keys {
        if !ALLOWED_SNAPSHOT_KEYS.contains(&key.as_str()) {
            return Err(format!("Unsupported snapshot setting key '{key}'."));
        }
        if !deduped.contains(&key) {
            deduped.push(key);
        }
    }

    // Apply non-privileged settings first, then privileged (pkexec) settings.
    let mut non_priv_keys = Vec::new();
    let mut priv_keys = Vec::new();
    for key in deduped {
        let (_, requires_admin) = snapshot_key_meta(&key);
        if requires_admin {
            priv_keys.push(key);
        } else {
            non_priv_keys.push(key);
        }
    }

    let mut applied: Vec<serde_json::Value> = Vec::new();
    let mut skipped: Vec<serde_json::Value> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();
    let mut cancelled: Vec<serde_json::Value> = Vec::new();
    let mut auth_cancelled = false;

    for key in non_priv_keys.into_iter().chain(priv_keys.into_iter()) {
        let (label, requires_admin) = snapshot_key_meta(&key);
        if requires_admin && auth_cancelled {
            cancelled.push(serde_json::json!({
                "key": key,
                "label": label,
                "message": "Skipped after administrator authentication was cancelled.",
            }));
            continue;
        }

        let outcome: Result<Option<String>, String> = match key.as_str() {
            "network.dns" => {
                let Some(dns) = snap.network.as_ref().and_then(|n| n.dns.as_ref()) else {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Not present in snapshot."
                    }));
                    continue;
                };
                if get_active_connection().is_err() {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "No active NetworkManager connection."
                    }));
                    continue;
                }
                let res = match dns.mode.as_str() {
                    "automatic" => set_dns_profile_impl("default".to_string()),
                    "cloudflare" => set_dns_profile_impl("cloudflare".to_string()),
                    "google" => set_dns_profile_impl("google".to_string()),
                    "custom" => {
                        let primary = dns.custom_servers.first().cloned().unwrap_or_default();
                        let secondary = dns.custom_servers.get(1).cloned().unwrap_or_default();
                        set_custom_dns_impl(primary, secondary)
                    }
                    _ => Err("Unsupported DNS mode.".to_string()),
                };
                res.map(|_| Some(format!("Set to {}", format_dns_summary(dns))))
            }
            "network.systemProxy" => {
                let Some(proxy) = snap
                    .network
                    .as_ref()
                    .and_then(|n| n.system_proxy.as_ref())
                else {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Not present in snapshot."
                    }));
                    continue;
                };
                if resolve_bin("gsettings").is_err() {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "gsettings is not available."
                    }));
                    continue;
                }
                let res = if proxy.enabled {
                    let host = proxy.host.clone().unwrap_or_default();
                    let port = proxy.port.unwrap_or(0);
                    set_proxy_config_impl(host, port, proxy.ignore_hosts.clone())
                } else {
                    set_proxy_mode_impl("none".to_string())
                };
                res.map(|_| Some(format!("Set to {}", format_proxy_summary(proxy))))
            }
            "power.profile" => {
                let Some(profile) = snap.power.as_ref().and_then(|p| p.profile.as_ref()) else {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Not present in snapshot."
                    }));
                    continue;
                };
                let (_, available, manager_active, has_conflict) =
                    read_current_power_profile_info();
                if !manager_active || has_conflict || !available.contains(profile) {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Profile is not supported on this system right now."
                    }));
                    continue;
                }
                set_power_profile_impl(profile.clone())
                    .map(|_| Some(format!("Set to {profile}")))
            }
            "network.tcpBbr" => {
                let Some(enabled) = snap.network.as_ref().and_then(|n| n.tcp_bbr) else {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Not present in snapshot."
                    }));
                    continue;
                };
                set_tcp_bbr_impl(enabled).map(|_| {
                    Some(if enabled {
                        "Enabled BBR".to_string()
                    } else {
                        "Restored standard (cubic)".to_string()
                    })
                })
            }
            "network.wifiPowersave" => {
                let Some(ws) = snap
                    .network
                    .as_ref()
                    .and_then(|n| n.wifi_powersave.as_deref())
                else {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Not present in snapshot."
                    }));
                    continue;
                };
                if resolve_bin("nmcli").is_err() {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "NetworkManager (nmcli) is not available."
                    }));
                    continue;
                }
                let enabled = ws == "enabled";
                set_wifi_powersave_impl(enabled).map(|_| {
                    Some(if enabled {
                        "Turned On".to_string()
                    } else {
                        "Turned Off".to_string()
                    })
                })
            }
            "power.cpuBoost" => {
                let Some(enabled) = snap.power.as_ref().and_then(|p| p.cpu_boost) else {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Not present in snapshot."
                    }));
                    continue;
                };
                if find_cpu_boost_node().is_none() {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "CPU boost control is not exposed on this hardware."
                    }));
                    continue;
                }
                set_cpu_boost_impl(enabled).map(|_| {
                    Some(if enabled {
                        "Enabled CPU boost".to_string()
                    } else {
                        "Disabled CPU boost".to_string()
                    })
                })
            }
            "power.batteryChargeLimit" => {
                let Some(limit) = snap
                    .power
                    .as_ref()
                    .and_then(|p| p.battery_charge_limit.as_ref())
                else {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Not present in snapshot."
                    }));
                    continue;
                };
                let Some(bat) = find_first_threshold_battery() else {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "No compatible battery charge-limit node found."
                    }));
                    continue;
                };
                if limit.start.is_some() && !bat.has_start {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Battery only supports a stop threshold."
                    }));
                    continue;
                }
                set_battery_charge_limit_impl(bat.battery_name, limit.start, limit.end)
                    .map(|_| Some(format!("Set to {}", format_charge_limit_summary(limit))))
            }
            "power.conservationMode" => {
                let Some(enabled) = snap.power.as_ref().and_then(|p| p.conservation_mode) else {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Not present in snapshot."
                    }));
                    continue;
                };
                if find_ideapad_conservation_node().is_none() {
                    skipped.push(serde_json::json!({
                        "key": key, "label": label, "message": "Conservation mode is not supported on this hardware."
                    }));
                    continue;
                }
                set_conservation_mode_impl(enabled).map(|_| {
                    Some(if enabled {
                        "Turned On".to_string()
                    } else {
                        "Turned Off".to_string()
                    })
                })
            }
            _ => continue,
        };

        match outcome {
            Ok(msg) => applied.push(serde_json::json!({
                "key": key,
                "label": label,
                "message": msg.unwrap_or_else(|| "Applied".to_string()),
            })),
            Err(err) if requires_admin && err.contains("Authentication cancelled") => {
                auth_cancelled = true;
                cancelled.push(serde_json::json!({
                    "key": key,
                    "label": label,
                    "message": err,
                }));
            }
            Err(err) => failed.push(serde_json::json!({
                "key": key,
                "label": label,
                "message": err,
            })),
        }
    }

    Ok(serde_json::json!({
        "applied": applied,
        "skipped": skipped,
        "failed": failed,
        "cancelled": cancelled,
    })
    .to_string())
}

// ---------------------------------------------------------------------------
// Unprivileged nmcli Wi-Fi Networks Manager (zero secrets logged/exported)
// ---------------------------------------------------------------------------

const MAX_WIFI_NETWORKS: usize = 40;

#[derive(Debug, Clone, Serialize, PartialEq)]
struct WifiNetworkEntry {
    ssid: String,
    bssid: String,
    signal: u8,
    security: String,
    channel: Option<u32>,
    #[serde(rename = "freqMhz")]
    freq_mhz: Option<u32>,
    device: String,
    active: bool,
    saved: bool,
    autoconnect: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
struct SavedWifiProfile {
    uuid: String,
    name: String,
    autoconnect: bool,
}

fn is_nmcli_password_required_error(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("802-11-wireless-security.psk")
        || lower.contains("passwd-file")
        || lower.contains("secrets were required")
        || lower.contains("no secrets")
}

fn is_nmcli_key_mgmt_missing_error(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("key-mgmt: property is missing")
        || (lower.contains("802-11-wireless-security.key-mgmt") && lower.contains("missing"))
}

fn is_nmcli_wrong_password_error(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("secrets were required")
        || lower.contains("no secrets")
        || lower.contains("802-11-wireless-security.psk")
        || lower.contains("wrong password")
        || lower.contains("authentication")
}

fn find_wifi_profiles_by_ssid(ssid: &str) -> Vec<SavedWifiProfile> {
    list_saved_wifi_profiles()
        .into_iter()
        .filter(|p| p.name == ssid || read_wifi_profile_ssid(&p.uuid).as_deref() == Some(ssid))
        .collect()
}

fn detect_wifi_key_mgmt(ssid: &str) -> &'static str {
    if let Some(out) = run_readonly_stdout(
        "nmcli",
        &["-t", "-e", "yes", "-f", "SSID,SECURITY", "device", "wifi", "list", "--rescan", "no"],
    ) {
        for line in out.lines() {
            let fields = split_nmcli_terse_line(line.trim_end_matches('\r'));
            if fields.len() >= 2 && fields[0] == ssid {
                let sec = fields[1].to_ascii_uppercase();
                if sec.contains("WPA3") && !sec.contains("WPA2") && !sec.contains("WPA1") {
                    return "sae";
                }
            }
        }
    }
    "wpa-psk"
}

fn parse_saved_wifi_profiles(output: &str) -> Vec<SavedWifiProfile> {
    let mut profiles = Vec::new();
    for line in output.lines() {
        let fields = split_nmcli_terse_line(line.trim_end_matches('\r'));
        if fields.len() < 4 {
            continue;
        }
        let uuid = fields[0].trim();
        let name = fields[1].clone();
        let conn_type = fields[2].trim();
        let autoconnect = fields[3].trim().eq_ignore_ascii_case("yes");
        if conn_type == "802-11-wireless" && is_valid_uuid(uuid) {
            profiles.push(SavedWifiProfile {
                uuid: uuid.to_string(),
                name,
                autoconnect,
            });
        }
    }
    profiles
}

fn validate_wifi_ssid(ssid: &str) -> Result<&str, String> {
    if ssid.is_empty() {
        return Err("Network name (SSID) cannot be empty.".to_string());
    }
    if ssid.len() > 32 {
        return Err("Network name (SSID) must be 32 bytes or fewer.".to_string());
    }
    if ssid.chars().any(|c| c == '\0' || c == '\r' || c == '\n' || c.is_control()) {
        return Err("Network name (SSID) contains invalid control characters.".to_string());
    }
    Ok(ssid)
}

fn validate_wifi_password(password: &str) -> Result<&str, String> {
    if password
        .chars()
        .any(|c| c == '\0' || c == '\r' || c == '\n' || c.is_control())
    {
        return Err("Wi-Fi password contains invalid control characters.".to_string());
    }
    let is_raw_hex = password.len() == 64 && password.bytes().all(|b| b.is_ascii_hexdigit());
    let is_passphrase = (8..=63).contains(&password.len());
    if !is_passphrase && !is_raw_hex {
        return Err(
            "Wi-Fi password must be 8–63 characters (or 64 hex digits).".to_string(),
        );
    }
    Ok(password)
}

fn redact_secret(text: &str, secret: Option<&str>) -> String {
    match secret {
        Some(s) if !s.is_empty() => text.replace(s, "[REDACTED]"),
        _ => text.to_string(),
    }
}

fn parse_nmcli_wifi_list(
    output: &str,
    saved_map: &HashMap<String, bool>,
) -> Vec<WifiNetworkEntry> {
    let mut by_ssid: HashMap<String, WifiNetworkEntry> = HashMap::new();

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let fields = split_nmcli_terse_line(line);
        if fields.len() < 8 {
            continue;
        }
        let ssid = fields[1].clone();
        if ssid.trim().is_empty() {
            continue;
        }
        let active = fields[0].trim() == "*";
        let bssid = fields[2].trim().to_string();
        let signal = fields[3].trim().parse::<u8>().unwrap_or(0).min(100);
        let security = fields[4].trim().to_string();
        let channel = fields[5].trim().parse::<u32>().ok();
        let freq_mhz = fields[6]
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<u32>().ok());
        let device = fields[7].trim().to_string();
        let autoconnect = saved_map.get(&ssid).copied();
        let saved = autoconnect.is_some();

        let entry = WifiNetworkEntry {
            ssid: ssid.clone(),
            bssid,
            signal,
            security,
            channel,
            freq_mhz,
            device,
            active,
            saved,
            autoconnect,
        };

        match by_ssid.get(&ssid) {
            Some(existing) => {
                let replace = (entry.active && !existing.active)
                    || (entry.active == existing.active && entry.signal > existing.signal);
                if replace {
                    by_ssid.insert(ssid, entry);
                }
            }
            None => {
                by_ssid.insert(ssid, entry);
            }
        }
    }

    let mut entries: Vec<WifiNetworkEntry> = by_ssid.into_values().collect();
    entries.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| b.signal.cmp(&a.signal))
            .then_with(|| a.ssid.cmp(&b.ssid))
    });
    entries.truncate(MAX_WIFI_NETWORKS);
    entries
}

fn list_saved_wifi_profiles() -> Vec<SavedWifiProfile> {
    let Some(output) = run_readonly_stdout(
        "nmcli",
        &[
            "-t",
            "-e",
            "yes",
            "-f",
            "UUID,NAME,TYPE,AUTOCONNECT",
            "connection",
            "show",
        ],
    ) else {
        return Vec::new();
    };
    parse_saved_wifi_profiles(&output)
}

fn find_wifi_device() -> Option<String> {
    let output = run_readonly_stdout(
        "nmcli",
        &["-t", "-e", "yes", "-f", "DEVICE,TYPE,STATE", "device", "status"],
    )?;

    let mut fallback: Option<String> = None;
    for line in output.lines() {
        let fields = split_nmcli_terse_line(line.trim_end_matches('\r'));
        if fields.len() < 3 {
            continue;
        }
        let dev = fields[0].trim();
        let dev_type = fields[1].trim();
        let state = fields[2].trim();
        if dev_type == "wifi" && is_valid_iface_name(dev) {
            if state == "connected" {
                return Some(dev.to_string());
            }
            if fallback.is_none() {
                fallback = Some(dev.to_string());
            }
        }
    }
    fallback
}

#[tauri::command]
pub async fn list_wifi_networks(rescan: bool) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || list_wifi_networks_impl(rescan))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn list_wifi_networks_impl(rescan: bool) -> Result<String, String> {
    let Ok(nmcli) = resolve_bin("nmcli") else {
        return Ok(serde_json::json!({
            "available": false,
            "wifiEnabled": false,
            "device": serde_json::Value::Null,
            "activeSsid": serde_json::Value::Null,
            "networks": [],
        })
        .to_string());
    };

    let Some(device) = find_wifi_device() else {
        return Ok(serde_json::json!({
            "available": false,
            "wifiEnabled": false,
            "device": serde_json::Value::Null,
            "activeSsid": serde_json::Value::Null,
            "networks": [],
        })
        .to_string());
    };

    let wifi_enabled = run_readonly_stdout("nmcli", &["radio", "wifi"])
        .map(|s| s.trim().eq_ignore_ascii_case("enabled"))
        .unwrap_or(true);

    if !wifi_enabled {
        return Ok(serde_json::json!({
            "available": true,
            "wifiEnabled": false,
            "device": device,
            "activeSsid": serde_json::Value::Null,
            "networks": [],
        })
        .to_string());
    }

    let saved_map: HashMap<String, bool> = list_saved_wifi_profiles()
        .into_iter()
        .map(|p| (p.name, p.autoconnect))
        .collect();

    let rescan_arg = if rescan { "yes" } else { "no" };
    let out = Command::new(nmcli)
        .env("LC_ALL", "C")
        .arg("-t")
        .arg("-e")
        .arg("yes")
        .arg("-f")
        .arg("IN-USE,SSID,BSSID,SIGNAL,SECURITY,CHAN,FREQ,DEVICE")
        .arg("device")
        .arg("wifi")
        .arg("list")
        .arg("--rescan")
        .arg(rescan_arg)
        .output()
        .map_err(|err| format!("Failed to scan Wi-Fi networks: {err}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let msg = stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("Failed to list Wi-Fi networks.");
        return Err(msg.to_string());
    }

    let raw = String::from_utf8_lossy(&out.stdout);
    let networks = parse_nmcli_wifi_list(&raw, &saved_map);
    let active_ssid = networks
        .iter()
        .find(|n| n.active)
        .map(|n| n.ssid.clone());

    Ok(serde_json::json!({
        "available": true,
        "wifiEnabled": true,
        "device": device,
        "activeSsid": active_ssid,
        "networks": networks,
    })
    .to_string())
}

#[tauri::command]
pub async fn connect_wifi_network(ssid: String,
    password: Option<String>,
    hidden: bool,) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || connect_wifi_network_impl(ssid, password, hidden))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn connect_wifi_network_impl(
    ssid: String,
    password: Option<String>,
    hidden: bool,
) -> Result<String, String> {
    let valid_ssid = validate_wifi_ssid(&ssid)?;
    let pw_opt = match password.as_deref() {
        Some(pw) if !pw.is_empty() => Some(validate_wifi_password(pw)?),
        _ => None,
    };

    if query_service_state("tuxtune-hotspot.service") == "active" {
        return Err("Stop the active Wi-Fi Hotspot before joining another network.".to_string());
    }

    let nmcli = resolve_bin("nmcli")?;
    let matching_profiles = find_wifi_profiles_by_ssid(valid_ssid);

    // Path A: No password supplied — activate saved profile by UUID, or connect to open network.
    if pw_opt.is_none() {
        if !hidden {
            if let Some(profile) = matching_profiles.first() {
                let up_out = Command::new(&nmcli)
                    .env("LC_ALL", "C")
                    .arg("connection")
                    .arg("up")
                    .arg("uuid")
                    .arg(&profile.uuid)
                    .output()
                    .map_err(|err| format!("Failed to activate saved Wi-Fi connection: {err}"))?;
                if up_out.status.success() {
                    return Ok(serde_json::json!({
                        "ok": true,
                        "connected": true,
                        "ssid": valid_ssid,
                        "message": format!("Connected to {valid_ssid}"),
                    })
                    .to_string());
                }
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&up_out.stderr),
                    String::from_utf8_lossy(&up_out.stdout)
                );
                if is_nmcli_password_required_error(&combined) {
                    return Ok(serde_json::json!({
                        "ok": false,
                        "needsPassword": true,
                        "ssid": valid_ssid,
                        "error": "Password required for this network. Enter it to connect.",
                    })
                    .to_string());
                }
            }
        }

        let mut cmd = Command::new(&nmcli);
        cmd.env("LC_ALL", "C")
            .arg("device")
            .arg("wifi")
            .arg("connect")
            .arg(valid_ssid);
        if hidden {
            cmd.arg("hidden").arg("yes");
        }
        let out = cmd
            .output()
            .map_err(|err| format!("Failed to connect to Wi-Fi: {err}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let combined = format!("{stderr}\n{stdout}");
            if is_nmcli_password_required_error(&combined) {
                return Ok(serde_json::json!({
                    "ok": false,
                    "needsPassword": true,
                    "ssid": valid_ssid,
                    "error": "Password required for this network. Enter it to connect.",
                })
                .to_string());
            }
            let msg = stderr
                .lines()
                .chain(stdout.lines())
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("Failed to connect to Wi-Fi network.");
            return Err(msg.to_string());
        }

        return Ok(serde_json::json!({
            "ok": true,
            "connected": true,
            "ssid": valid_ssid,
            "message": format!("Connected to {valid_ssid}"),
        })
        .to_string());
    }

    // Path B: Password supplied — explicitly configure key-mgmt + psk via `connection modify`
    // or `connection add` (avoiding `nmcli device wifi connect`'s missing key-mgmt bug).
    let pw = pw_opt.unwrap();
    let key_mgmt = detect_wifi_key_mgmt(valid_ssid);
    let mut should_delete_and_add = matching_profiles.is_empty() || hidden;

    if !hidden {
        if let Some(profile) = matching_profiles.first() {
            let mut mod_cmd = Command::new(&nmcli);
            mod_cmd
                .env("LC_ALL", "C")
                .arg("connection")
                .arg("modify")
                .arg("uuid")
                .arg(&profile.uuid)
                .arg("802-11-wireless-security.key-mgmt")
                .arg(key_mgmt)
                .arg("802-11-wireless-security.psk")
                .arg(pw);

            match mod_cmd.output() {
                Ok(mod_out) if mod_out.status.success() => {
                    let up_out = Command::new(&nmcli)
                        .env("LC_ALL", "C")
                        .arg("connection")
                        .arg("up")
                        .arg("uuid")
                        .arg(&profile.uuid)
                        .output()
                        .map_err(|err| {
                            redact_secret(
                                &format!("Failed to activate Wi-Fi connection: {err}"),
                                pw_opt,
                            )
                        })?;
                    if up_out.status.success() {
                        return Ok(serde_json::json!({
                            "ok": true,
                            "connected": true,
                            "ssid": valid_ssid,
                            "message": format!("Connected to {valid_ssid}"),
                        })
                        .to_string());
                    }
                    let combined = format!(
                        "{}\n{}",
                        String::from_utf8_lossy(&up_out.stderr),
                        String::from_utf8_lossy(&up_out.stdout)
                    );
                    if is_nmcli_key_mgmt_missing_error(&combined) {
                        should_delete_and_add = true;
                    } else if is_nmcli_wrong_password_error(&combined) {
                        return Err(
                            "Incorrect Wi-Fi password or authentication rejected.".to_string(),
                        );
                    } else {
                        let msg = combined
                            .lines()
                            .map(str::trim)
                            .find(|l| !l.is_empty())
                            .unwrap_or("Failed to connect to Wi-Fi network.");
                        return Err(redact_secret(msg, pw_opt));
                    }
                }
                _ => {
                    should_delete_and_add = true;
                }
            }
        }
    }

    if should_delete_and_add {
        for p in &matching_profiles {
            let _ = Command::new(&nmcli)
                .env("LC_ALL", "C")
                .arg("connection")
                .arg("delete")
                .arg("uuid")
                .arg(&p.uuid)
                .output();
        }

        let device = find_wifi_device()
            .ok_or_else(|| "No Wi-Fi adapter detected on this system.".to_string())?;

        let mut add_cmd = Command::new(&nmcli);
        add_cmd
            .env("LC_ALL", "C")
            .arg("connection")
            .arg("add")
            .arg("type")
            .arg("wifi")
            .arg("ifname")
            .arg(&device)
            .arg("con-name")
            .arg(valid_ssid)
            .arg("ssid")
            .arg(valid_ssid)
            .arg("wifi-sec.key-mgmt")
            .arg(key_mgmt)
            .arg("wifi-sec.psk")
            .arg(pw);
        if hidden {
            add_cmd.arg("802-11-wireless.hidden").arg("yes");
        }

        let add_out = add_cmd.output().map_err(|err| {
            redact_secret(&format!("Failed to create Wi-Fi profile: {err}"), pw_opt)
        })?;
        if !add_out.status.success() {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&add_out.stderr),
                String::from_utf8_lossy(&add_out.stdout)
            );
            let msg = combined
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("Failed to create Wi-Fi profile.");
            return Err(redact_secret(msg, pw_opt));
        }

        let created_uuid = find_wifi_profiles_by_ssid(valid_ssid)
            .into_iter()
            .next()
            .map(|p| p.uuid);
        let mut up_cmd = Command::new(&nmcli);
        up_cmd.env("LC_ALL", "C").arg("connection").arg("up");
        if let Some(uuid) = created_uuid {
            up_cmd.arg("uuid").arg(uuid);
        } else {
            up_cmd.arg("id").arg(valid_ssid);
        }

        let up_out = up_cmd.output().map_err(|err| {
            redact_secret(&format!("Failed to activate Wi-Fi connection: {err}"), pw_opt)
        })?;
        if !up_out.status.success() {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&up_out.stderr),
                String::from_utf8_lossy(&up_out.stdout)
            );
            if is_nmcli_wrong_password_error(&combined) {
                return Err("Incorrect Wi-Fi password or authentication rejected.".to_string());
            }
            let msg = combined
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("Failed to connect to Wi-Fi network.");
            return Err(redact_secret(msg, pw_opt));
        }
    }

    Ok(serde_json::json!({
        "ok": true,
        "connected": true,
        "ssid": valid_ssid,
        "message": format!("Connected to {valid_ssid}"),
    })
    .to_string())
}

#[tauri::command]
pub async fn disconnect_wifi_network(device: Option<String>) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || disconnect_wifi_network_impl(device))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn disconnect_wifi_network_impl(device: Option<String>) -> Result<String, String> {
    let target_dev = match device {
        Some(d) => {
            let trimmed = d.trim();
            if !is_valid_iface_name(trimmed) {
                return Err("Invalid wireless interface name.".to_string());
            }
            trimmed.to_string()
        }
        None => find_wifi_device()
            .ok_or_else(|| "No Wi-Fi adapter detected on this system.".to_string())?,
    };

    let nmcli = resolve_bin("nmcli")?;
    let out = Command::new(nmcli)
        .env("LC_ALL", "C")
        .arg("device")
        .arg("disconnect")
        .arg(&target_dev)
        .output()
        .map_err(|err| format!("Failed to disconnect Wi-Fi device: {err}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let msg = stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("Failed to disconnect Wi-Fi network.");
        return Err(msg.to_string());
    }

    Ok(serde_json::json!({
        "disconnected": true,
        "device": target_dev,
    })
    .to_string())
}

#[tauri::command]
pub async fn forget_wifi_network(ssid: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || forget_wifi_network_impl(ssid))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn forget_wifi_network_impl(ssid: String) -> Result<String, String> {
    let valid_ssid = validate_wifi_ssid(&ssid)?;
    let matching_uuids: Vec<String> = list_saved_wifi_profiles()
        .into_iter()
        .filter(|p| p.name == valid_ssid)
        .map(|p| p.uuid)
        .collect();

    if matching_uuids.is_empty() {
        return Err(format!("No saved Wi-Fi profile found for '{valid_ssid}'."));
    }

    let nmcli = resolve_bin("nmcli")?;
    for uuid in matching_uuids {
        let out = Command::new(&nmcli)
            .env("LC_ALL", "C")
            .arg("connection")
            .arg("delete")
            .arg("uuid")
            .arg(&uuid)
            .output()
            .map_err(|err| format!("Failed to remove saved Wi-Fi profile: {err}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let msg = stderr
                .lines()
                .chain(stdout.lines())
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("Failed to forget Wi-Fi network.");
            return Err(msg.to_string());
        }
    }

    Ok(serde_json::json!({
        "forgotten": true,
        "ssid": valid_ssid,
    })
    .to_string())
}

#[tauri::command]
pub async fn set_wifi_radio(enabled: bool) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_wifi_radio_impl(enabled))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_wifi_radio_impl(enabled: bool) -> Result<String, String> {
    let nmcli = resolve_bin("nmcli")?;
    let state_arg = if enabled { "on" } else { "off" };
    let out = Command::new(nmcli)
        .env("LC_ALL", "C")
        .arg("radio")
        .arg("wifi")
        .arg(state_arg)
        .output()
        .map_err(|err| format!("Failed to update Wi-Fi radio: {err}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let msg = stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("Failed to toggle Wi-Fi radio.");
        return Err(msg.to_string());
    }

    Ok(serde_json::json!({
        "ok": true,
        "wifiEnabled": enabled,
    })
    .to_string())
}

#[tauri::command]
pub async fn set_wifi_autoconnect(ssid: String, enabled: bool) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || set_wifi_autoconnect_impl(ssid, enabled))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn set_wifi_autoconnect_impl(ssid: String, enabled: bool) -> Result<String, String> {
    let valid_ssid = validate_wifi_ssid(&ssid)?;
    if valid_ssid.starts_with('-') {
        return Err("Network name (SSID) cannot start with '-'.".to_string());
    }

    let matching_uuids: Vec<String> = list_saved_wifi_profiles()
        .into_iter()
        .filter(|p| p.name == valid_ssid)
        .map(|p| p.uuid)
        .collect();

    if matching_uuids.is_empty() {
        return Err(format!("No saved Wi-Fi profile found for '{valid_ssid}'."));
    }

    let nmcli = resolve_bin("nmcli")?;
    let val = if enabled { "yes" } else { "no" };
    for uuid in matching_uuids {
        let out = Command::new(&nmcli)
            .env("LC_ALL", "C")
            .arg("connection")
            .arg("modify")
            .arg("uuid")
            .arg(&uuid)
            .arg("connection.autoconnect")
            .arg(val)
            .output()
            .map_err(|err| format!("Failed to update auto-connect setting: {err}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let msg = stderr
                .lines()
                .chain(stdout.lines())
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("Failed to update auto-connect setting.");
            return Err(msg.to_string());
        }
    }

    Ok(serde_json::json!({
        "ok": true,
        "ssid": valid_ssid,
        "autoconnect": enabled,
    })
    .to_string())
}

#[tauri::command]
pub async fn get_active_network_details() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || get_active_network_details_impl())
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

fn get_active_network_details_impl() -> Result<String, String> {
    let Some(status_out) = run_readonly_stdout(
        "nmcli",
        &[
            "-t",
            "-e",
            "yes",
            "-f",
            "DEVICE,TYPE,STATE,CONNECTION",
            "device",
            "status",
        ],
    ) else {
        return Ok(serde_json::json!({
            "connected": false,
            "connection": serde_json::Value::Null,
            "device": serde_json::Value::Null,
            "deviceType": serde_json::Value::Null,
            "ipv4": serde_json::Value::Null,
            "cidr": serde_json::Value::Null,
            "gateway": serde_json::Value::Null,
            "dns": [],
        })
        .to_string());
    };

    let default_iface = run_readonly_stdout("ip", &["-4", "route", "show"])
        .as_deref()
        .and_then(parse_default_route_iface);
    let mut chosen: Option<(String, String, String)> = None;
    for line in status_out.lines() {
        let fields = split_nmcli_terse_line(line.trim_end_matches('\r'));
        if fields.len() < 4 {
            continue;
        }
        let dev = fields[0].trim();
        let dev_type = fields[1].trim();
        let state = fields[2].trim();
        let conn = fields[3].trim();
        if state != "connected"
            || !is_valid_iface_name(dev)
            || is_virtual_network_interface(dev_type, dev)
        {
            continue;
        }
        if default_iface.as_deref() == Some(dev) {
            chosen = Some((dev.to_string(), dev_type.to_string(), conn.to_string()));
            break;
        }
        if dev_type == "wifi" {
            chosen = Some((dev.to_string(), dev_type.to_string(), conn.to_string()));
        } else if chosen.is_none() {
            chosen = Some((dev.to_string(), dev_type.to_string(), conn.to_string()));
        }
    }

    let Some((dev, dev_type, conn)) = chosen else {
        return Ok(serde_json::json!({
            "connected": false,
            "connection": serde_json::Value::Null,
            "device": serde_json::Value::Null,
            "deviceType": serde_json::Value::Null,
            "ipv4": serde_json::Value::Null,
            "cidr": serde_json::Value::Null,
            "gateway": serde_json::Value::Null,
            "dns": [],
        })
        .to_string());
    };

    let mut cidr: Option<String> = None;
    let mut ipv4: Option<String> = None;
    let mut gateway: Option<String> = None;
    let mut dns: Vec<String> = Vec::new();
    let mut connection_name = if conn.is_empty() || conn == "--" {
        None
    } else {
        Some(conn)
    };
    if dev_type == "wifi" {
        if let Ok(active_conn) = get_active_connection() {
            if active_conn.conn_type == "802-11-wireless" {
                if let Some(ssid) = read_wifi_profile_ssid(&active_conn.uuid) {
                    connection_name = Some(ssid);
                }
            }
        }
    }

    if let Some(detail_out) = run_readonly_stdout(
        "nmcli",
        &[
            "-t",
            "-e",
            "yes",
            "-f",
            "GENERAL.CONNECTION,IP4.ADDRESS,IP4.GATEWAY,IP4.DNS",
            "device",
            "show",
            &dev,
        ],
    ) {
        for line in detail_out.lines() {
            let fields = split_nmcli_terse_line(line.trim_end_matches('\r'));
            if fields.len() < 2 {
                continue;
            }
            let key = fields[0].trim();
            let val = fields[1..].join(":");
            let val = val.trim();
            if val.is_empty() || val == "--" {
                continue;
            }
            if key == "GENERAL.CONNECTION" {
                connection_name = Some(val.to_string());
            } else if key.starts_with("IP4.ADDRESS") && cidr.is_none() {
                cidr = Some(val.to_string());
                ipv4 = Some(val.split('/').next().unwrap_or(val).to_string());
            } else if key.starts_with("IP4.GATEWAY") && gateway.is_none() {
                gateway = Some(val.to_string());
            } else if key.starts_with("IP4.DNS") && !dns.iter().any(|d| d == val) {
                dns.push(val.to_string());
            }
        }
    }

    Ok(serde_json::json!({
        "connected": true,
        "connection": connection_name,
        "device": dev,
        "deviceType": dev_type,
        "ipv4": ipv4,
        "cidr": cidr,
        "gateway": gateway,
        "dns": dns,
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_epp_ebusy_hint_only_when_relevant() {
        let err = "Failed to activate CPU driver 'intel_pstate': Error calling StartServiceByName: GDBus.Error:org.gtk.GDBus.UnmappedGError.Quark._g_2dio_2derror_2dquark.Code26: Failed to write 'energy_performance_preference': Device or resource busy".to_string();
        let with_hint = maybe_append_epp_ebusy_hint(err.clone(), &["performance".to_string()]);
        assert!(with_hint.contains("Hint: The CPU scaling governor is currently locked to 'performance'"));

        let no_hint_gov = maybe_append_epp_ebusy_hint(err.clone(), &["powersave".to_string()]);
        assert!(!no_hint_gov.contains("Hint:"));

        let no_hint_err = maybe_append_epp_ebusy_hint("unrelated error".to_string(), &["performance".to_string()]);
        assert!(!no_hint_err.contains("Hint:"));
    }

    #[test]
    fn telemetry_returns_valid_json_without_nvidia() {
        let raw = get_power_telemetry_impl(false).expect("telemetry must succeed");
        let val: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(val["nvidiaQueried"], false);
        assert!(val.get("cpu").is_some());
        assert!(val.get("powerSupply").is_some());
        assert!(val.get("gpus").is_some());
        assert!(val.get("thermals").is_some());
    }

    #[test]
    fn validates_charge_limit_ordering_and_bounds() {
        assert_eq!(
            charge_limit_write_order(Some(85), 90, Some(80)),
            Ok("end_then_start")
        );
        assert_eq!(
            charge_limit_write_order(Some(50), 60, Some(80)),
            Ok("start_then_end")
        );
        assert_eq!(charge_limit_write_order(None, 80, Some(100)), Ok("end_only"));
        assert!(charge_limit_write_order(Some(80), 80, Some(100)).is_err());
        assert!(charge_limit_write_order(Some(85), 80, Some(100)).is_err());
        assert!(charge_limit_write_order(None, 39, Some(100)).is_err());
    }

    #[test]
    fn maps_cpu_boost_values() {
        assert_eq!(cpu_boost_write_value("intel_pstate/no_turbo", true), "0");
        assert_eq!(cpu_boost_write_value("intel_pstate/no_turbo", false), "1");
        assert_eq!(cpu_boost_write_value("cpufreq/boost", true), "1");
        assert_eq!(cpu_boost_write_value("cpufreq/boost", false), "0");
        assert_eq!(cpu_boost_write_value("cpufreq/policy/boost", true), "1");
    }

    #[test]
    fn disambiguates_hwmon_labels() {
        let items = vec![
            (
                Some("thinkpad".to_string()),
                "hwmon3".to_string(),
                "fan1".to_string(),
                None,
                0i64,
            ),
            (
                Some("thinkpad".to_string()),
                "hwmon3".to_string(),
                "fan2".to_string(),
                None,
                1200i64,
            ),
            (
                Some("nvme".to_string()),
                "hwmon1".to_string(),
                "temp1".to_string(),
                Some("Composite".to_string()),
                42.0f64 as i64,
            ),
        ];
        let labels = disambiguate_hwmon_labels(&items);
        assert_eq!(labels, vec!["thinkpad fan1", "thinkpad fan2", "nvme Composite"]);

        let dup_items = vec![
            (
                Some("coretemp".to_string()),
                "hwmon4".to_string(),
                "temp2".to_string(),
                Some("Core 0".to_string()),
                45i64,
            ),
            (
                Some("coretemp".to_string()),
                "hwmon4".to_string(),
                "temp3".to_string(),
                Some("Core 0".to_string()),
                46i64,
            ),
        ];
        let dup_labels = disambiguate_hwmon_labels(&dup_items);
        assert_eq!(dup_labels, vec!["Core 0 (temp2)", "Core 0 (temp3)"]);
    }

    #[test]
    fn validates_gpu_mode_allowlist() {
        assert_eq!(validate_gpu_mode("intel"), Ok("intel"));
        assert_eq!(validate_gpu_mode("on-demand"), Ok("on-demand"));
        assert_eq!(validate_gpu_mode("nvidia"), Ok("nvidia"));
        assert!(validate_gpu_mode("-v").is_err());
        assert!(validate_gpu_mode("auto").is_err());
        assert!(validate_gpu_mode("nvidia;id").is_err());
    }

    #[test]
    fn maps_gpu_vendor_ids() {
        assert_eq!(map_gpu_vendor(Some("0x8086")), "Intel");
        assert_eq!(map_gpu_vendor(Some("0x1002")), "AMD");
        assert_eq!(map_gpu_vendor(Some("0x10DE")), "NVIDIA");
        assert_eq!(map_gpu_vendor(Some("0x1af4")), "VirtIO");
        assert_eq!(map_gpu_vendor(Some("0x15ad")), "VMware");
        assert_eq!(map_gpu_vendor(Some("0x1b36")), "QEMU");
        assert_eq!(map_gpu_vendor(Some("0x9999")), "Other");
        assert_eq!(map_gpu_vendor(None), "Unknown");
    }

    #[test]
    fn computes_battery_health_and_power_draw_safely() {
        assert_eq!(compute_battery_health(Some(42_000_000), Some(50_000_000)), Some(84.0));
        assert_eq!(compute_battery_health(Some(51_000_000), Some(50_000_000)), Some(102.0));
        assert_eq!(compute_battery_health(Some(42_000), Some(0)), None);
        assert_eq!(compute_battery_health(Some(250_000), Some(100_000)), None);

        assert_eq!(compute_power_draw_watts(Some(-12_345_000), None, None), Some(12.35));
        // Large uA * uV product that would overflow i64 if multiplied before casting to f64
        let draw = compute_power_draw_watts(None, Some(4_000_000), Some(12_000_000));
        assert_eq!(draw, Some(48.0));
        let huge = compute_power_draw_watts(None, Some(2_000_000_000), Some(20_000_000_000));
        assert!(huge.is_some());
    }

    #[test]
    fn parses_powerprofilesctl_list_strictly() {
        let sample = r#"
  performance:
    CpuDriver:	intel_pstate
    Degraded:   no

* balanced:
    CpuDriver:	intel_pstate
    PlatformDriver:	placeholder
    Driver:     placeholder

  power-saver:
    CpuDriver:	intel_pstate
"#;
        let (profiles, active) = parse_powerprofilesctl_list(sample);
        assert_eq!(profiles, vec!["performance", "balanced", "power-saver"]);
        assert_eq!(active.as_deref(), Some("balanced"));
    }

    #[test]
    fn parses_nvidia_smi_csv_and_normalizes_bus_id() {
        assert_eq!(normalize_pci_bus_id("00000000:01:00.0"), "0:01:00.0");
        assert_eq!(normalize_pci_bus_id("0000:01:00.0"), "0:01:00.0");
        let csv = "00000000:01:00.0, NVIDIA GeForce RTX 4060, 45, [N/A], 512, 8188, [Not Supported]\n";
        let rows = parse_nvidia_smi_csv(csv);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["pciBusId"], "0:01:00.0");
        assert_eq!(rows[0]["tempC"], 45.0);
        assert!(rows[0]["powerDrawWatts"].is_null());
        assert!(rows[0]["utilizationPercent"].is_null());
    }

    #[test]
    fn validates_sysfs_entry_names() {
        assert!(!is_valid_sysfs_entry_name(""));
        assert!(!is_valid_sysfs_entry_name("."));
        assert!(!is_valid_sysfs_entry_name(".."));
        assert!(!is_valid_sysfs_entry_name("a/b"));
        assert!(is_valid_sysfs_entry_name("BAT0"));
        assert!(is_valid_sysfs_entry_name("VPC2004:00"));
        assert!(is_valid_sysfs_entry_name("card0"));
    }

    #[test]
    fn power_probe_returns_valid_json() {
        let raw = get_power_capabilities_impl().expect("power probe must succeed");
        let val: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert!(val.get("daemons").is_some());
        assert!(val.get("cpu").is_some());
        assert!(val.get("powerSupply").is_some());
        assert!(val.get("gpus").is_some());
        assert!(val.get("gpuTools").is_some());
        assert!(val.get("thermals").is_some());
        assert!(val.get("readiness").is_some());
    }

    #[test]
    fn derives_wpa2_psk_ieee_vector_and_hex_passthrough() {
        let psk = derive_wpa2_psk("IEEE", "password").expect("derivation should succeed");
        assert_eq!(
            psk,
            "f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e"
        );

        let raw_upper = "F42C6FC52DF0EBEF9EBB4B90B38A5F902E83FE1B135A70E23AED762E9710A12E";
        assert_eq!(
            derive_wpa2_psk("MySSID", raw_upper).expect("hex passthrough"),
            "f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e"
        );
    }

    #[test]
    fn validates_ssid_passphrase_uuid_and_subnet() {
        assert_eq!(
            validate_and_encode_ssid("Hi").expect("valid ssid"),
            "4869"
        );
        assert!(validate_and_encode_ssid("").is_err());
        assert!(validate_and_encode_ssid("bad\nname").is_err());
        assert!(validate_and_encode_ssid("a".repeat(33).as_str()).is_err());

        assert!(derive_wpa2_psk("Test", "short").is_err());
        assert!(derive_wpa2_psk("Test", "bad\x7fchar").is_err());

        assert!(is_valid_uuid("550e8400-e29b-41d4-a716-446655440000"));
        assert!(!is_valid_uuid("not-a-uuid"));

        let routes = "default via 192.168.1.1 dev eth0\n10.42.0.0/24 dev br0\n";
        assert!(validate_hotspot_subnet("10.42.0.0/24", routes).is_err());
        assert!(validate_hotspot_subnet("8.8.8.0/24", routes).is_err());
        let (norm, ap_ip, start, end) =
            validate_hotspot_subnet("10.42.5.0/24", routes).expect("valid subnet");
        assert_eq!(norm, "10.42.5.0/24");
        assert_eq!(ap_ip, "10.42.5.1");
        assert_eq!(start, "10.42.5.10");
        assert_eq!(end, "10.42.5.200");
    }

    #[test]
    fn parses_station_dump_and_neighbors() {
        let station_dump = r#"
Station aa:bb:cc:dd:ee:01 (on ttap0)
	rx bytes:	12345
	tx bytes:	67890
	signal:  	-48 [-50, -52] dBm
"#;
        let neigh = "10.42.0.15 lladdr aa:bb:cc:dd:ee:01 REACHABLE\n";
        let clients = parse_hotspot_clients(station_dump, neigh);
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0]["mac"], "aa:bb:cc:dd:ee:01");
        assert_eq!(clients[0]["ip"], "10.42.0.15");
        assert_eq!(clients[0]["signalDbm"], -48);
        assert_eq!(clients[0]["rxBytes"], 12345);
        assert_eq!(clients[0]["txBytes"], 67890);
    }

    #[test]
    fn parses_iw_dev_and_ignores_p2p_later() {
        let sample = r#"
phy#0
	Unnamed/non-netdev interface
		wdev 0x2
		type P2P-device
	Interface wlp0s20f3
		ifindex 3
		type managed
		channel 36 (5180.0 MHz), width: 80 MHz, center1: 5210 MHz
"#;
        let entries = parse_iw_dev(sample);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].phy, "phy0");
        assert_eq!(entries[0].interface, "wlp0s20f3");
        assert_eq!(entries[0].iface_type, "managed");
        assert_eq!(entries[0].channel, Some(36));
        assert_eq!(entries[0].freq_mhz, Some(5180));
        assert_eq!(entries[0].width.as_deref(), Some("80 MHz"));
    }

    #[test]
    fn parses_iw_phy_info_multiline_combos_and_frequencies() {
        let sample = r#"
Wiphy phy0
	Supported interface modes:
		 * managed
		 * AP
		 * P2P-GO
	Band 1:
		Frequencies:
			* 2412 MHz [1] (22.0 dBm)
			* 2472.0 MHz [13] (22.0 dBm) (no IR)
	Band 2:
		Frequencies:
			* 5180.0 MHz [36] (22.0 dBm) (no IR)
			* 5260 MHz [52] (22.0 dBm) (radar detection)
			* 5825 MHz [165] (disabled)
	valid interface combinations:
		 * #{ managed } <= 1, #{ AP, P2P-client } <= 1,
		   total <= 2, #channels <= 1
		 * #{ managed } <= 1, #{ P2P-GO } <= 1,
		   total <= 2, #channels <= 2
"#;
        let caps = parse_iw_phy_info(sample);
        assert!(caps.supports_ap);
        assert!(caps.supports_ap_sta);
        assert_eq!(caps.max_concurrent_channels, Some(1));
        assert!(caps.supports_p2p_go_concurrent);
        assert_eq!(caps.channels.len(), 5);
        assert!(caps.channels[0].ap_allowed);
        assert_eq!(caps.channels[1].blocked_reason, Some("no_ir"));
        assert_eq!(caps.channels[2].blocked_reason, Some("no_ir"));
        assert_eq!(caps.channels[3].blocked_reason, Some("dfs"));
        assert_eq!(caps.channels[4].blocked_reason, Some("disabled"));
    }

    #[test]
    fn parses_reg_domain_and_suggested_subnet() {
        let reg = "global\ncountry 00: DFS-UNSET\nphy#0 (self-managed)\ncountry MA: DFS-UNSET\n";
        let parsed = parse_iw_reg_get(reg);
        assert_eq!(parsed.global.as_deref(), Some("00"));
        assert_eq!(parsed.per_phy.get("phy0").map(String::as_str), Some("MA"));

        let routes = "default via 192.168.1.1 dev wlp0s20f3\n10.42.0.0/24 dev br0\n";
        assert_eq!(
            pick_suggested_subnet(routes).as_deref(),
            Some("10.42.1.0/24")
        );
    }

    #[test]
    fn probe_returns_valid_json() {
        let raw = get_hotspot_capabilities_impl().expect("probe must succeed");
        let val: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert!(val.get("dependencies").is_some());
        assert!(val.get("adapters").is_some());
        assert!(val.get("upstream").is_some());
        assert!(val.get("system").is_some());
        assert!(val.get("readiness").is_some());
        assert!(val["system"]["firewallStateNote"].is_string());
    }

    #[test]
    fn parses_os_release_safely() {
        let with_pretty = "# comment\n\nNAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n";
        assert_eq!(parse_os_release(with_pretty), "Ubuntu 24.04.1 LTS");

        let only_name = "NAME='Debian GNU/Linux'\n";
        assert_eq!(parse_os_release(only_name), "Debian GNU/Linux");

        assert_eq!(parse_os_release("# empty\n"), "Linux");
    }

    #[test]
    fn parses_proc_meminfo_and_fallbacks() {
        let normal = "\
MemTotal:       16384000 kB
MemFree:         2000000 kB
MemAvailable:    8192000 kB
Buffers:          500000 kB
Cached:          3000000 kB
SwapTotal:       4096000 kB
SwapFree:        3072000 kB
";
        let m = parse_proc_meminfo(normal);
        assert_eq!(m.mem_total_kib, 16_384_000);
        assert_eq!(m.mem_available_kib, 8_192_000);
        assert_eq!(m.mem_used_kib, 8_192_000);
        assert_eq!(m.mem_percent, Some(50.0));
        assert_eq!(m.swap_used_kib, 1_024_000);
        assert_eq!(m.swap_percent, Some(25.0));

        let no_avail = "\
MemTotal:       10000000 kB
MemFree:         1000000 kB
Buffers:          500000 kB
Cached:          2500000 kB
SwapTotal:             0 kB
SwapFree:              0 kB
";
        let m2 = parse_proc_meminfo(no_avail);
        assert_eq!(m2.mem_available_kib, 4_000_000);
        assert_eq!(m2.mem_used_kib, 6_000_000);
        assert_eq!(m2.mem_percent, Some(60.0));
        assert_eq!(m2.swap_percent, None);
    }

    #[test]
    fn computes_cpu_percent_deltas_safely() {
        assert_eq!(compute_cpu_percent(None, (100, 200)), None);
        assert_eq!(compute_cpu_percent(Some((100, 200)), (100, 200)), None);
        // Counter reset / underflow protection
        assert_eq!(compute_cpu_percent(Some((500, 1000)), (100, 200)), None);
        // 75 busy out of 100 total ticks -> 75.0%
        assert_eq!(compute_cpu_percent(Some((100, 200)), (125, 300)), Some(75.0));
    }

    #[test]
    fn parses_proc_uptime_values() {
        assert_eq!(parse_proc_uptime("12345.67 98765.43\n"), Some(12345));
        assert_eq!(parse_proc_uptime("-5.0 1.0"), None);
        assert_eq!(parse_proc_uptime("not-a-number"), None);
    }

    #[test]
    fn computes_disk_percent_matching_df() {
        assert_eq!(compute_disk_percent(0, 0), None);
        assert_eq!(compute_disk_percent(250, 750), Some(25.0));
        assert_eq!(compute_disk_percent(1, 2), Some(33.3));

        let df_out = "Filesystem     1B-blocks        Used   Available Capacity Mounted on\n/dev/nvme0n1p2 100000000 25000000 75000000 25% /\n";
        let parsed = parse_df_posix_bytes(df_out, "/").expect("df line should parse");
        assert_eq!(parsed["mount"], "/");
        assert_eq!(parsed["totalBytes"], 100_000_000u64);
        assert_eq!(parsed["usedBytes"], 25_000_000u64);
        assert_eq!(parsed["availableBytes"], 75_000_000u64);
        assert_eq!(parsed["percent"], 25.0);
    }

    #[test]
    fn dashboard_commands_smoke() {
        let ov_raw = get_dashboard_overview_impl().expect("overview must succeed");
        let ov: serde_json::Value = serde_json::from_str(&ov_raw).expect("valid overview json");
        assert!(ov.get("host").is_some());
        assert!(ov.get("resources").is_some());
        assert!(ov.get("network").is_some());
        assert!(ov.get("power").is_some());

        let tel_raw = get_dashboard_telemetry_impl().expect("telemetry must succeed");
        let tel: serde_json::Value = serde_json::from_str(&tel_raw).expect("valid telemetry json");
        assert!(tel.get("uptimeSeconds").is_some());
        assert!(tel.get("resources").is_some());
        assert!(tel.get("power").is_some());
        assert!(tel["resources"].get("disks").is_none());
    }

    #[test]
    fn snapshot_rejects_unknown_fields() {
        let root_extra = r#"{"schemaVersion":1,"exec":"id"}"#;
        assert!(parse_and_validate_snapshot(root_extra.as_bytes()).is_err());

        let nested_extra = r#"{"schemaVersion":1,"network":{"passphrase":"secret"}}"#;
        assert!(parse_and_validate_snapshot(nested_extra.as_bytes()).is_err());
    }

    #[test]
    fn snapshot_rejects_invalid_schema_version() {
        let v0 = r#"{"schemaVersion":0}"#;
        assert!(parse_and_validate_snapshot(v0.as_bytes()).is_err());

        let v2 = r#"{"schemaVersion":2}"#;
        assert!(parse_and_validate_snapshot(v2.as_bytes()).is_err());
    }

    #[test]
    fn snapshot_rejects_oversized_payload() {
        let big = vec![b' '; MAX_SNAPSHOT_BYTES + 1];
        assert!(parse_and_validate_snapshot(&big).is_err());
    }

    #[test]
    fn snapshot_rejects_invalid_field_values() {
        let bad_profile = r#"{"schemaVersion":1,"power":{"profile":"-performance"}}"#;
        assert!(parse_and_validate_snapshot(bad_profile.as_bytes()).is_err());

        let bad_dns =
            r#"{"schemaVersion":1,"network":{"dns":{"mode":"custom","customServers":["999.1.1.1"]}}}"#;
        assert!(parse_and_validate_snapshot(bad_dns.as_bytes()).is_err());

        let bad_limit_order =
            r#"{"schemaVersion":1,"power":{"batteryChargeLimit":{"start":80,"end":80}}}"#;
        assert!(parse_and_validate_snapshot(bad_limit_order.as_bytes()).is_err());

        let bad_limit_low =
            r#"{"schemaVersion":1,"power":{"batteryChargeLimit":{"end":35}}}"#;
        assert!(parse_and_validate_snapshot(bad_limit_low.as_bytes()).is_err());

        let bad_ws = r#"{"schemaVersion":1,"network":{"wifiPowersave":"auto"}}"#;
        assert!(parse_and_validate_snapshot(bad_ws.as_bytes()).is_err());

        let bad_proxy_creds =
            r#"{"schemaVersion":1,"network":{"systemProxy":{"enabled":true,"host":"user:pass@proxy.local","port":8080}}}"#;
        assert!(parse_and_validate_snapshot(bad_proxy_creds.as_bytes()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_safe_reader_rejects_fifo_without_blocking() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = env::temp_dir().join(format!("tuxtune-snap-fifo-test-{pid}-{nanos}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        let fifo = dir.join("test.fifo");
        let c_path = CString::new(fifo.as_os_str().as_bytes()).expect("valid c string");

        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "libc::mkfifo failed");

        let result = read_snapshot_file_safe(&fifo);
        let _ = fs::remove_dir_all(&dir);
        assert!(result.is_err(), "FIFO must be rejected without blocking");
    }

    #[test]
    fn snapshot_preview_excludes_secrets() {
        let raw = get_snapshot_preview_impl().expect("snapshot preview must succeed");
        let val: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(val["schemaVersion"], 1);
        let lower = raw.to_lowercase();
        assert!(!lower.contains("passphrase"));
        assert!(!lower.contains("wpa_psk"));
        assert!(!lower.contains("password"));
    }

    #[test]
    fn parses_nmcli_wifi_list_with_escapes_and_skips_hidden() {
        let sample = "\
 : :AA\\:BB\\:CC\\:DD\\:EE\\:01:40:WPA2:1:2412 MHz:wlp0s20f3
 :Cafe\\:5G:AA\\:BB\\:CC\\:DD\\:EE\\:02:72:WPA2 WPA3:36:5180 MHz:wlp0s20f3
*:Home\\\\Net:AA\\:BB\\:CC\\:DD\\:EE\\:03:64:WPA2:6:2437 MHz:wlp0s20f3
";
        let saved: HashMap<String, bool> = [("Home\\Net".to_string(), true)]
            .into_iter()
            .collect();
        let parsed = parse_nmcli_wifi_list(sample, &saved);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].ssid, "Home\\Net");
        assert!(parsed[0].active);
        assert!(parsed[0].saved);
        assert_eq!(parsed[0].autoconnect, Some(true));
        assert_eq!(parsed[0].bssid, "AA:BB:CC:DD:EE:03");
        assert_eq!(parsed[1].ssid, "Cafe:5G");
        assert_eq!(parsed[1].bssid, "AA:BB:CC:DD:EE:02");
        assert_eq!(parsed[1].freq_mhz, Some(5180));
        assert!(!parsed[1].saved);
        assert_eq!(parsed[1].autoconnect, None);
    }

    #[test]
    fn deduplicates_and_sorts_wifi_networks() {
        let sample = "\
 :Office:11\\:22\\:33\\:44\\:55\\:01:45:WPA2:1:2412 MHz:wlp0s20f3
 :Office:11\\:22\\:33\\:44\\:55\\:02:82:WPA2:36:5180 MHz:wlp0s20f3
*:WeakActive:11\\:22\\:33\\:44\\:55\\:03:30:WPA2:6:2437 MHz:wlp0s20f3
 :WeakActive:11\\:22\\:33\\:44\\:55\\:04:95:WPA2:11:2462 MHz:wlp0s20f3
 :OpenNet:11\\:22\\:33\\:44\\:55\\:05:55::1:2412 MHz:wlp0s20f3
";
        let saved: HashMap<String, bool> = [("Office".to_string(), false)]
            .into_iter()
            .collect();
        let parsed = parse_nmcli_wifi_list(sample, &saved);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].ssid, "WeakActive");
        assert!(parsed[0].active);
        assert_eq!(parsed[0].signal, 30);
        assert_eq!(parsed[1].ssid, "Office");
        assert_eq!(parsed[1].signal, 82);
        assert!(parsed[1].saved);
        assert_eq!(parsed[1].autoconnect, Some(false));
        assert_eq!(parsed[2].ssid, "OpenNet");
        assert_eq!(parsed[2].signal, 55);
    }

    #[test]
    fn detects_nmcli_password_required_errors() {
        assert!(is_nmcli_password_required_error(
            "Warning: password for '802-11-wireless-security.psk' not given in 'passwd-file' and nmcli cannot ask without '--ask'"
        ));
        assert!(is_nmcli_password_required_error(
            "Error: Connection activation failed: Secrets were required, but not provided."
        ));
        assert!(is_nmcli_password_required_error("No secrets provided"));
        assert!(!is_nmcli_password_required_error("Connection timed out"));
    }

    #[test]
    fn detects_nmcli_key_mgmt_missing_errors() {
        assert!(is_nmcli_key_mgmt_missing_error(
            "Error: 802-11-wireless-security.key-mgmt: property is missing."
        ));
        assert!(is_nmcli_key_mgmt_missing_error(
            "Connection invalid: key-mgmt: property is missing"
        ));
        assert!(!is_nmcli_key_mgmt_missing_error("Connection timed out"));
    }

    #[test]
    fn parses_saved_wifi_profiles_with_autoconnect() {
        let sample = "\
11111111-2222-3333-4444-555555555555:Cafe\\:5G:802-11-wireless:yes
aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee:HomeNet:802-11-wireless:no
99999999-8888-7777-6666-555555555555:Wired connection 1:802-3-ethernet:yes
not-a-uuid:Broken:802-11-wireless:yes
";
        let profiles = parse_saved_wifi_profiles(sample);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].name, "Cafe:5G");
        assert!(profiles[0].autoconnect);
        assert_eq!(profiles[1].name, "HomeNet");
        assert!(!profiles[1].autoconnect);
    }

    #[test]
    fn validates_wifi_ssid_and_password_strictly() {
        assert!(validate_wifi_ssid("").is_err());
        assert!(validate_wifi_ssid(&"a".repeat(33)).is_err());
        assert!(validate_wifi_ssid("bad\0ssid").is_err());
        assert!(validate_wifi_ssid("bad\nssid").is_err());
        assert!(validate_wifi_ssid("Café: Home_5G").is_ok());

        assert!(validate_wifi_password("short").is_err());
        assert!(validate_wifi_password("bad\npassword").is_err());
        assert!(validate_wifi_password("bad\0password").is_err());
        assert!(validate_wifi_password("correct-horse").is_ok());
        assert!(validate_wifi_password(&"a".repeat(64)).is_ok());

        let leaked = "Error: invalid password 'super-secret-pw' for network";
        assert_eq!(
            redact_secret(leaked, Some("super-secret-pw")),
            "Error: invalid password '[REDACTED]' for network"
        );
    }

    #[test]
    fn skips_docker_bridges_and_virtual_interfaces_for_active_connection() {
        let sample = "\
lo:11111111-1111-1111-1111-111111111111:loopback:lo
br-dfb1a592eeb7:22222222-2222-2222-2222-222222222222:bridge:br-dfb1a592eeb7
docker0:33333333-3333-3333-3333-333333333333:bridge:docker0
veth12345:44444444-4444-4444-4444-444444444444:veth:veth12345
TP-Link_F272:55555555-5555-5555-5555-555555555555:802-11-wireless:wlp82s0
";
        let with_default = select_active_connection(sample, Some("wlp82s0"))
            .expect("must select Wi-Fi connection");
        assert_eq!(with_default.name, "TP-Link_F272");
        assert_eq!(with_default.device, "wlp82s0");
        assert_eq!(with_default.conn_type, "802-11-wireless");

        let without_default = select_active_connection(sample, None)
            .expect("must select Wi-Fi without default route hint");
        assert_eq!(without_default.name, "TP-Link_F272");
        assert_eq!(without_default.device, "wlp82s0");

        let virtual_only = "\
lo:11111111-1111-1111-1111-111111111111:loopback:lo
br-dfb1a592eeb7:22222222-2222-2222-2222-222222222222:bridge:br-dfb1a592eeb7
docker0:33333333-3333-3333-3333-333333333333:bridge:docker0
veth12345:44444444-4444-4444-4444-444444444444:veth:veth12345
";
        assert!(select_active_connection(virtual_only, None).is_none());
    }
}
