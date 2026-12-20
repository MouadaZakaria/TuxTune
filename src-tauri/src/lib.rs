mod commands;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            commands::get_tcp_bbr_status,
            commands::set_tcp_bbr,
            commands::get_proxy_mode,
            commands::set_proxy_mode,
            commands::get_proxy_config,
            commands::set_proxy_config,
            commands::test_proxy_connection,
            commands::get_cli_proxy_status,
            commands::set_cli_proxy,
            commands::get_dns_profile,
            commands::set_dns_profile,
            commands::set_custom_dns,
            commands::flush_dns_cache,
            commands::get_wifi_powersave,
            commands::set_wifi_powersave,
            commands::get_hotspot_capabilities,
            commands::start_hotspot,
            commands::stop_hotspot,
            commands::get_hotspot_status,
            commands::get_power_capabilities,
            commands::get_power_telemetry,
            commands::set_power_profile,
            commands::set_battery_charge_limit,
            commands::set_conservation_mode,
            commands::set_cpu_boost,
            commands::set_gpu_mode,
            commands::get_dashboard_overview,
            commands::get_dashboard_telemetry,
            commands::get_snapshot_preview,
            commands::export_snapshot,
            commands::import_snapshot_preview,
            commands::apply_snapshot,
            commands::list_wifi_networks,
            commands::connect_wifi_network,
            commands::disconnect_wifi_network,
            commands::forget_wifi_network,
            commands::set_wifi_radio,
            commands::set_wifi_autoconnect,
            commands::get_active_network_details,
        ])
        .run(tauri::generate_context!())
        .expect("error while running TuxTune");
}
