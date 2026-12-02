//! The built-in notifications as a separate pass (`Renderer::frame_notifications`): what the HTML
//! renderer lays over a theme. Compiled as `overlay::render::notif_tests` (see the `#[path]`
//! there), so it can reach the renderer's private fields. Needs an EGL device; skipped where there
//! is none, like the 3D tests.

use std::sync::Arc;

use egui_glow::glow::{self, HasContext};

use super::{offscreen_target, Renderer};
use crate::config::{HudCell, OverlayConfig};
use crate::overlay::snapshot::{HudSnapshot, NotifGroup, NotifKind, Notification};

pub const SIZE: [u32; 2] = [1280, 720];

/// A visible snapshot with one notification that has been showing for a second (fully faded in).
pub fn snap_with_toast(cfg: OverlayConfig, now: f64) -> HudSnapshot {
    let n = Notification { id: 1, group: NotifGroup::GearboxMode, text: "Gearbox mode: Race".into(), kind: NotifKind::Info, created: now - 1.0, born: now - 1.0 };
    HudSnapshot { visible: true, connected: true, cfg: Arc::new(OverlayConfig { fade: false, ..cfg }), notifications: vec![n], built_at: now, ..Default::default() }
}

/// `[r, g, b, a]` per pixel (premultiplied), top row first.
fn pixels(r: &Renderer) -> Vec<[u8; 4]> {
    r.painter.read_screen_rgba(SIZE).pixels.iter().map(|c| c.to_array()).collect()
}

fn lit(p: &[[u8; 4]]) -> usize {
    p.iter().filter(|c| c[3] != 0).count()
}

fn free(gl: &glow::Context, fbo: glow::Framebuffer, rb: glow::Renderbuffer) {
    // SAFETY: made on this context, the painter is gone.
    unsafe {
        gl.delete_framebuffer(fbo);
        gl.delete_renderbuffer(rb);
    }
}

/// The pass draws the toast at its anchor, once, with the user's settings, and nothing when the
/// notifications are off, the HUD is faded out or none is alive.
#[test]
fn the_notification_pass_draws_the_toast_and_follows_the_settings() {
    let Ok(headless) = super::super::gl::Headless::new() else {
        eprintln!("SKIP: no EGL device");
        return;
    };
    let gl = headless.glow.clone();
    let (fbo, rb) = offscreen_target(&gl, SIZE).unwrap();
    let mut r = Renderer::new(gl.clone(), None).unwrap();
    let now = 100.0;
    let clear = Some([0.0; 4]);
    let w = SIZE[0] as usize;

    let snap = snap_with_toast(OverlayConfig::default(), now);
    assert!(r.frame_notifications(SIZE, &snap, now, 1.0, clear), "a live toast asks for more frames");
    let on = pixels(&r);
    assert!(lit(&on) > 500, "the toast is on the surface ({} lit pixels)", lit(&on));
    // The default anchor is the dead centre: nothing in the top 100 rows, something around the middle.
    assert!(on[..w * 100].iter().all(|c| c[3] == 0), "nothing at the top");
    let mid = SIZE[1] as usize / 2;
    assert!(on[(mid - 10) * w..(mid + 60) * w].iter().any(|c| c[3] != 0), "at the anchor (centre)");

    // The anchor setting moves it (top left).
    let moved = snap_with_toast(OverlayConfig { notif_cell: HudCell::TopLeft, ..Default::default() }, now);
    r.frame_notifications(SIZE, &moved, now, 1.0, clear);
    let p = pixels(&r);
    assert!(p[..w * 100].iter().any(|c| c[3] != 0), "top-left anchor: drawn at the top");
    assert!(lit(&p) > 500);

    // Off in the settings: nothing, and no frames wanted for it.
    let off = snap_with_toast(OverlayConfig { notif_on: false, ..Default::default() }, now);
    assert!(!r.frame_notifications(SIZE, &off, now, 1.0, clear));
    assert_eq!(lit(&pixels(&r)), 0, "notif_on = false draws nothing");

    // Hidden HUD (fade 0): `None` = no pass at all, the surface keeps what it had; with a clear
    // the toast is invisible.
    r.frame_notifications(SIZE, &snap, now, 1.0, clear);
    r.frame_notifications(SIZE, &snap, now, 0.0, None);
    assert!(lit(&pixels(&r)) > 500, "fade 0 with `None` leaves the surface as it was (no pass)");
    r.frame_notifications(SIZE, &snap, now, 0.0, clear);
    assert_eq!(lit(&pixels(&r)), 0, "fade 0 draws an invisible toast");

    // Expired: not alive.
    assert!(!r.frame_notifications(SIZE, &snap, now + 10.0, 1.0, clear));

    drop(r);
    free(&gl, fbo, rb);
}

/// The built-in HUD (the fallback of a theme that cannot be used) draws the toast with the same
/// code: with every module off, its frame is pixel-identical to the notification pass, so a
/// renderer switch shows the same single toast, never two.
#[test]
fn the_internal_hud_draws_the_same_single_toast() {
    let Ok(headless) = super::super::gl::Headless::new() else {
        eprintln!("SKIP: no EGL device");
        return;
    };
    let gl = headless.glow.clone();
    let (fbo, rb) = offscreen_target(&gl, SIZE).unwrap();
    let mut r = Renderer::new(gl.clone(), None).unwrap();
    let now = 100.0;
    let cfg = OverlayConfig { minimap_on: false, cluster_on: false, race_on: false, drift_on: false, ..Default::default() };
    let snap = snap_with_toast(cfg, now);

    r.frame_at(SIZE, Some(&snap), false, now, [0.0; 4]);
    let internal = pixels(&r);
    r.frame_notifications(SIZE, &snap, now, 1.0, Some([0.0; 4]));
    let pass = pixels(&r);
    assert!(lit(&pass) > 500);
    assert_eq!(internal, pass, "the Internal HUD and the notification pass draw the same pixels");

    drop(r);
    free(&gl, fbo, rb);
}
