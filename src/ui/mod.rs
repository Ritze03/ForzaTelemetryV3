pub mod backfire;
pub mod changelog;
pub mod coop;
pub mod dashboard;
pub mod debug_tab;
pub mod engine_swaps;
pub mod gearbox;
pub mod map_data;
pub mod map_scene;
pub mod map_tab;
pub mod nav_tab;
pub mod onboarding;
pub mod overlay_tab;
pub mod power_curve;
pub mod settings;
#[cfg(target_os = "linux")]
pub mod settings_view;
#[cfg(all(test, target_os = "linux"))]
mod settings_live;
pub mod theme_page;
#[cfg(test)]
pub mod test_render;
