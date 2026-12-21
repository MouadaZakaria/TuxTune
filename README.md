# TuxTune

A fast, tactile desktop control center for Ubuntu — built with **Tauri v2**, **Rust**, and **React**.

TuxTune brings everyday system tuning into one clean interface: Wi-Fi management, DNS & routing controls, single-card Wi-Fi hotspot sharing, power profiles, battery charge limits, hybrid GPU telemetry, and validated settings snapshots.

![TuxTune Cream Theme](docs/screenshots/cream-dashboard.png)

## Features

- **Dashboard:** Live CPU, RAM, swap, storage, host info, and quick status summaries.
- **Network (3 organized tabs):**
  - **Wi-Fi:** Scan, filter (All / Saved), connect/disconnect, forget, auto-connect toggle, radio on/off, hidden networks, and inline password prompts.
  - **Routing & DNS:** DNS Provider switcher (Automatic / Cloudflare / Google / Custom), System Proxy, TCP BBR, Wi-Fi power saving, and Flush DNS Cache.
  - **Hotspot:** Single-card Wi-Fi hotspot sharing with QR code and Docker firewall isolation notice.
- **Power & GPU:** `power-profiles-daemon` switching, CPU Boost toggle, battery health & charge thresholds, hybrid GPU topology & PRIME mode, and live thermals/fan RPMs.
- **Snapshots:** Export and import non-secret settings as validated JSON (`schemaVersion: 1`) with a diff preview before applying.
- **3 Built-in Themes:** **Cream** (High Noon field manual), **Gruvbox** (retro dark), and **Slate** (classic dark navy).

## Themes

| Gruvbox | Slate |
| --- | --- |
| ![TuxTune Gruvbox](docs/screenshots/gruvbox-dashboard.png) | ![TuxTune Slate](docs/screenshots/slate-dashboard.png) |

## Security Model

TuxTune is designed to be transparent and unprivileged-first:

- Privileged actions run **only** on demand via `pkexec` (never running the UI as root).
- Commands execute via direct argument arrays with resolved binary paths — no shell interpolation.
- Snapshots and activity logs **never** store or print Wi-Fi passwords, hotspot credentials, or proxy secrets.
- Imported snapshot JSON files are strictly validated (known fields only, `schemaVersion` check, payload size limit).
- Zero remote fonts, trackers, or external scripts.

## Installation (Ubuntu `.deb`)

Download the latest `.deb` from the [Releases](https://github.com/MouadaZakaria/TuxTune/releases) page, then install it:

```bash
sudo apt install ./TuxTune_0.1.0_amd64.deb
```

Launch **TuxTune** from the Ubuntu application menu (or run `tuxtune`).

To uninstall:

```bash
sudo apt remove tux-tune
```

## Build from Source

```bash
npm install
npm run tauri build
```

Run Rust unit tests:

```bash
cd src-tauri && cargo test
```

## Support

TuxTune is free to use. If it saves you time or you enjoy the design, you can support ongoing development here:

- [Support on Ko-fi](https://ko-fi.com/MouadaZakaria)

## License

MIT — see [LICENSE](LICENSE) for details.

![Downloads](https://img.shields.io/github/downloads/MouadaZakaria/TuxTune/total)
