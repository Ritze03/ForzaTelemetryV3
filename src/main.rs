#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod coop;
mod engines;
mod focus;
mod gamepad;
mod gamedata;
mod hotkeys;
mod htmltheme;
#[cfg_attr(not(any(target_os = "linux", target_os = "windows")), allow(dead_code))] // drawn only by the overlay (Linux, Windows)
mod hud;
mod i18n;
mod iconcache;
mod icons;
mod input;
mod keymap;
mod labels;
mod listeners;
mod mapedit;
mod maprender;
mod minimap;
mod nav;
mod network;
#[cfg_attr(not(any(target_os = "linux", target_os = "windows")), allow(dead_code))] // the overlay runtime is Linux + Windows
mod overlay;
mod packet;
mod telemetry;
mod theme;
mod ui;

use app::ForzaApp;

fn main() -> eframe::Result<()> {
    // Command-line flags first: the ones that do a job (--install-theme, --help) exit here,
    // before anything opens a window.
    htmltheme::cli::run_or_exit();

    // Dev only: FORZA_OVERLAY_TEST=1 [FORZA_OVERLAY_OUTPUT=DP-1 | DISPLAY2 on Windows]. Held
    // until the window closes.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let _overlay = overlay::spawn_dev_test();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(if htmltheme::testmode::active().is_some() { "Forza Telemetry V3 (theme test mode)" } else { "Forza Telemetry V3" })
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([800.0, 660.0]),
        ..Default::default()
    };

    let result = eframe::run_native(
        "Forza Telemetry V3",
        options,
        Box::new(|cc| Ok(Box::new(ForzaApp::new(cc)))),
    );
    htmltheme::settings::flush_all(); // theme settings changed in the last moments
    htmltheme::testmode::cleanup(); // the example theme unpacked for a test run, if any
    result
}
