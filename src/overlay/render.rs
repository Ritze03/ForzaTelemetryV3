//! One overlay frame: the overlay's own `egui::Context` runs with no input, gets tessellated
//! and painted by `egui_glow` into whatever EGL surface (or FBO) is current. The HUD itself
//! is `crate::hud`; this file owns the GPU side, the fonts and the minimap texture.

use std::f32::consts::PI;
use std::sync::Arc;
use std::time::Instant;

use egui::{Color32, CornerRadius, FontId, Id, LayerId, Order, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use egui_glow::glow;

use super::snapshot::{hud_clock, HudSnapshot};
use crate::coop::CoopReader;
use crate::hud::minimap::{CoopInput, CoopLayer, MapLoader};
use crate::hud::minimap::{self, Scene3dIn};
use crate::hud::{fonts, notify, Hud};
use crate::maprender::data::MapLayers;
use crate::maprender::gl3d::Gl3dHandle;
use crate::maprender::icontex::IconTex;
use crate::maprender::mesh3d::RoadMesh;
use crate::maprender::store::{LayerStatus, TerrainStatus};
use crate::maprender::terrain::Terrain;

pub struct Renderer {
    ctx: egui::Context,
    painter: egui_glow::Painter,
    start: Instant,
    hud: Hud,
    map: MapLoader,
    /// Co-op session handle for M2′, read per frame (never through the UI thread).
    coop: Option<CoopReader>,
    /// What M2′ draws from the session: teammates, trails, waypoints.
    layer: CoopLayer,
    /// The POI icons uploaded into this context's own texture store (no GL object is shared
    /// with the Dashboard's context, only the decoded pixels in `maprender`'s store).
    icons: IconTex,
    /// Where the layer data comes from: the process-wide store; the PNG harness swaps in a
    /// fixed synthetic set (no install needed, deterministic).
    layers_fn: fn() -> crate::maprender::store::Layers,
    /// The shared 3D map renderer's GL objects for this context (the Minimap in 3D mode). Created
    /// empty (no GL until the first scene callback), freed when the Minimap leaves 3D and in
    /// `Drop` **before** the painter, with the context current.
    gl3d: Gl3dHandle,
    /// Where the 3D terrain and road mesh come from: the process-wide store; the PNG harness swaps
    /// in synthetic ones, like `layers_fn`.
    terrain_fn: fn() -> TerrainStatus,
    mesh_fn: fn(&Arc<MapLayers>, &Arc<Terrain>) -> Option<Arc<RoadMesh>>,
    /// Where the navigation route and destination come from (phase L): the process-wide
    /// `nav::view()`, read here on the overlay thread every frame (never through the
    /// `HudSnapshot`: the UI loop stops while the game covers the window); the PNG harness swaps in
    /// a synthetic view, like `layers_fn`.
    nav_fn: fn() -> crate::nav::NavView,
    /// What draws the minimap an HTML theme placed ([`Renderer::frame_theme_map`]): its own HUD
    /// state and co-op layer (eased view, trails), so the built-in HUD's are never touched. The
    /// map image, the icons and the 3D objects above are shared: one season map in the GPU.
    theme_hud: Hud,
    theme_layer: CoopLayer,
}

/// Sample layers or the real ones: only the **theme test mode** without `--real-map` draws the
/// built-in sample map (the same one the theme's data on request and the fake car use, so the
/// car is on the roads the minimap draws); the live overlay and `--real-map` read the process-wide
/// store exactly as always.
fn sample_layers_wanted(test_mode: bool, real_map: bool) -> bool {
    test_mode && !real_map
}

/// Does this process draw the sample map (a test-mode run without `--real-map`, or one that fell
/// back to it)? `real_map()` first chooses the fake car's course (see there), so it is asked in
/// test mode only.
fn sample_run() -> bool {
    let t = crate::htmltheme::testmode::active().is_some();
    sample_layers_wanted(t, t && crate::htmltheme::testmode::real_map())
}

fn map_layers() -> crate::maprender::store::Layers {
    if sample_run() {
        crate::htmltheme::fake::sample_layers()
    } else {
        crate::maprender::layers()
    }
}

impl Renderer {
    /// Needs the GL context current (surfaceless is fine): compiles the shaders.
    pub fn new(gl: Arc<glow::Context>, coop: Option<CoopReader>) -> Result<Self, String> {
        // Dithering on: removes banding in long, faint vertex-colour fades on an 8-bit buffer.
        let painter = egui_glow::Painter::new(gl, "", None, true).map_err(|e| format!("egui_glow: {e}"))?;
        let ctx = egui::Context::default();
        fonts::install(&ctx);
        Ok(Self {
            ctx,
            painter,
            start: Instant::now(),
            hud: Hud::default(),
            map: MapLoader::default(),
            coop,
            layer: CoopLayer::default(),
            icons: IconTex::default(),
            layers_fn: map_layers,
            gl3d: Gl3dHandle::new(),
            terrain_fn: crate::maprender::store::terrain,
            mesh_fn: crate::maprender::store::road_mesh,
            nav_fn: crate::nav::view,
            theme_hud: Hud::default(),
            theme_layer: CoopLayer::default(),
        })
    }

    /// Debug (`FORZA_OVERLAY_DEBUG`): read the frame just drawn (still on the back buffer) and say
    /// how many of its pixels are not fully transparent, with the maximum alpha and any GL error.
    /// Tells "we rendered nothing" apart from "we rendered, the compositor does not show it".
    /// A full-frame readback (33 MB at 4K), so only the first frames and then rarely.
    pub fn alpha_stats(&self, [w, h]: [u32; 2]) -> String {
        use glow::HasContext;
        let gl = self.painter.gl();
        let mut px = vec![0u8; w as usize * h as usize * 4];
        // SAFETY: a plain readback into a buffer of exactly w*h*4 bytes on the current context.
        let err = unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
            gl.get_error()
        };
        let (mut lit, mut max) = (0usize, 0u8);
        for p in px.chunks_exact(4) {
            lit += usize::from(p[3] != 0);
            max = max.max(p[3]);
        }
        format!("{lit} of {} px not transparent, max alpha {max}, GL error 0x{err:x}", w as usize * h as usize)
    }

    /// Draw one frame of `size` physical px. Returns true while an animation still needs
    /// frames without a new packet — including the show/hide fade: once `snapshot.visible`
    /// is false and this returns false, the fade-out is done and the surface can go.
    pub fn frame(&mut self, size: [u32; 2], snapshot: Option<&HudSnapshot>, test_pattern: bool) -> bool {
        self.frame_at(size, snapshot, test_pattern, hud_clock(), [0.0; 4])
    }

    /// [`Self::frame`] at a pinned `now` ([`hud_clock`] seconds) over a premultiplied
    /// `clear` colour (the PNG harness renders over an opaque backdrop).
    fn frame_at(&mut self, size: [u32; 2], snapshot: Option<&HudSnapshot>, test_pattern: bool, now: f64, clear: [f32; 4]) -> bool {
        // The Minimap left 3D (or is off): give the GPU its terrain, road buffers and FBO back
        // (a no-op when nothing was created). Also what makes a failed context retry on the next
        // switch to 3D: `destroy` resets `Failed`. Before `paint`, which borrows the painter.
        let want3d = snapshot.is_some_and(|s| minimap::wants_3d(&s.cfg));
        if snapshot.is_some() && !want3d {
            self.gl3d.destroy(self.painter.gl());
        }
        let (hud, map, coop, layer, icons, layers_fn) = (&mut self.hud, &mut self.map, &self.coop, &mut self.layer, &mut self.icons, self.layers_fn);
        let (gl3d, terrain_fn, mesh_fn, nav_fn) = (&self.gl3d, self.terrain_fn, self.mesh_fn, self.nav_fn);
        // The 3D inputs that are still on their way (terrain loading, road mesh building): poll
        // them with frames, since nothing else would wake the overlay for them.
        let mut waiting3d = false;
        let animating = paint(&self.ctx, &mut self.painter, self.start, size, Some(clear), |ctx, p| {
            if test_pattern {
                draw_test_pattern(p, ctx.content_rect(), ctx.cumulative_pass_nr());
            }
            let Some(snap) = snapshot else {
                hud.set_scene3d(None); // nothing is drawn, so nothing may keep asking for frames
                return false;
            };
            let src = MapSrc { hud: &mut *hud, map: &mut *map, layer: &mut *layer, icons: &mut *icons, layers_fn, gl3d, terrain_fn, mesh_fn };
            let (tex, waiting) = feed_map(src, ctx, snap, now, want3d, coop.as_ref().map(coop_input), nav_fn);
            waiting3d = waiting;
            hud.draw(p, ctx.content_rect(), snap, now, tex, layer)
        });
        // After the paint: the callbacks have run, so `busy` is this frame's (staged init).
        animating || waiting3d || self.hud.scene3d_busy()
    }

    /// Draw **only the minimap** an HTML theme placed, at `m.rect`, under (`clear` = true: the first
    /// pass of the frame, it clears the surface) or over (`clear` = false) the theme's picture, which
    /// the caller draws with its own GL code before or after. The map is the same code as the
    /// HUD's minimap (`hud::minimap::draw` through [`feed_map`]), fed with the theme's config
    /// (`m.snap.cfg`, see `hud::placement`) and the inputs the theme's own data frame was built from
    /// (`m.nav`, `m.coop`: in test mode the fake ones). Needs the context current with the window
    /// surface bound; leaves GL state as `egui_glow` does (the caller resets what it needs).
    pub fn frame_theme_map(&mut self, size: [u32; 2], m: ThemeMap, clear: bool) -> MapOut {
        let want3d = minimap::wants_3d(&m.snap.cfg);
        if !want3d {
            self.gl3d.destroy(self.painter.gl()); // a no-op when nothing was created
        }
        let now = hud_clock();
        let (hud, map, layer, icons, layers_fn) = (&mut self.theme_hud, &mut self.map, &mut self.theme_layer, &mut self.icons, self.layers_fn);
        let (gl3d, terrain_fn, mesh_fn) = (&self.gl3d, self.terrain_fn, self.mesh_fn);
        let mut waiting3d = false;
        let mut easing = false;
        let (snap, rect, alpha) = (m.snap, m.rect, m.alpha);
        let (mut nav, mut coop) = (Some(m.nav), Some(m.coop));
        paint(&self.ctx, &mut self.painter, self.start, size, clear.then_some([0.0; 4]), |ctx, p| {
            let src = MapSrc { hud: &mut *hud, map: &mut *map, layer: &mut *layer, icons: &mut *icons, layers_fn, gl3d, terrain_fn, mesh_fn };
            let nav = nav.take().unwrap_or_default();
            let (tex, waiting) = feed_map(src, ctx, snap, now, want3d, coop.take(), move || nav);
            waiting3d = waiting;
            easing = hud.draw_map_only(p, rect, snap, now, alpha, tex, layer);
        });
        MapOut { busy: easing || waiting3d || self.theme_hud.scene3d_busy() }
    }

    /// Draw **only the built-in notifications** (D26, `hud::notify`) over what the surface already
    /// holds: the HTML theme's picture and its minimap. With the HTML renderer no other built-in
    /// module is drawn, but the toasts still come from here (the user's wish, 2026-12-02), with the
    /// same settings, anchor, scale, look and fade as in the Internal HUD. They are the last pass
    /// of the frame. `fade` is the global HUD alpha (the theme's own fade runs on the same
    /// visibility), `clear` = clear the surface first (`None`: paint over it). Returns true while
    /// any notification is alive, so the caller keeps the frames coming. Nothing is touched (no
    /// egui pass, no GL) while there is nothing to show and `clear` is `None`.
    pub fn frame_notifications(&mut self, size: [u32; 2], snap: &HudSnapshot, now: f64, fade: f32, clear: Option<[f32; 4]>) -> bool {
        let cfg = &*snap.cfg;
        let alive = cfg.notif_on && !notify::live(&snap.notifications, now).is_empty();
        if clear.is_none() && !(alive && fade > 0.0) {
            return alive;
        }
        let s = size[1] as f32 / 1080.0 * cfg.scale.max(0.05);
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(size[0] as f32, size[1] as f32));
        paint(&self.ctx, &mut self.painter, self.start, size, clear, |_, p| {
            notify::draw(p, screen, snap, now, fade, s);
        });
        alive
    }

    /// The theme took its minimap away (or the theme went): give the GPU its 3D objects back and
    /// forget the eased view and the trails of that minimap.
    pub fn theme_map_off(&mut self) {
        self.gl3d.destroy(self.painter.gl());
        self.theme_hud = Hud::default();
        self.theme_layer = CoopLayer::default();
    }
}

/// An RGBA8 renderbuffer of `size` bound as the framebuffer, on the current (surfaceless)
/// context: where the headless draws go. The caller frees both objects.
#[cfg(target_os = "linux")]
pub(super) fn offscreen_target(gl: &glow::Context, size: [u32; 2]) -> Result<(glow::Framebuffer, glow::Renderbuffer), String> {
    use glow::HasContext;
    // SAFETY: plain GL object setup on the current context.
    unsafe {
        let fbo = gl.create_framebuffer()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        let rb = gl.create_renderbuffer()?;
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rb));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, size[0] as i32, size[1] as i32);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(rb));
        if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
            return Err("the offscreen framebuffer is incomplete".into());
        }
        Ok((fbo, rb))
    }
}

/// `--screenshot`: the built-in notifications of `snap` at `now` as one `size` picture of
/// **premultiplied** RGBA (top row first, transparent where nothing is drawn), made with the same
/// [`Renderer::frame_notifications`] the overlay uses, on a headless EGL device (no window, no
/// display). `Ok(None)` = nothing to show (off, or none alive). `Err` = no GL on this machine (the
/// caller says so and goes on without them).
#[cfg(target_os = "linux")]
pub(crate) fn notifications_picture(size: [u32; 2], snap: &HudSnapshot, now: f64) -> Result<Option<Vec<u8>>, String> {
    use glow::HasContext;
    if !snap.cfg.notif_on || notify::live(&snap.notifications, now).is_empty() {
        return Ok(None);
    }
    let headless = super::gl::Headless::new()?;
    let gl = headless.glow.clone();
    let (fbo, rb) = offscreen_target(&gl, size)?;
    // Declared after `headless`, so it drops first (the painter needs the context).
    let mut r = Renderer::new(gl.clone(), None)?;
    r.frame_notifications(size, snap, now, 1.0, Some([0.0; 4]));
    let img = r.painter.read_screen_rgba(size);
    // SAFETY: the objects were made above on this context.
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.delete_framebuffer(fbo);
        gl.delete_renderbuffer(rb);
    }
    Ok(Some(img.pixels.iter().flat_map(|c| c.to_array()).collect()))
}

/// What [`Renderer::frame_theme_map`] draws: the config-carrying snapshot, the rectangle on the
/// surface (px), the alpha of the whole map and the navigation / co-op state to draw.
pub struct ThemeMap<'a> {
    pub snap: &'a HudSnapshot,
    pub rect: Rect,
    pub alpha: f32,
    pub nav: crate::nav::NavView,
    pub coop: CoopInput,
}

/// What a themed minimap pass reports.
pub struct MapOut {
    /// The view still eases, or the 3D inputs are still arriving: more frames are wanted even
    /// when no packet comes.
    pub busy: bool,
}

/// The pieces [`feed_map`] works on (borrowed from the `Renderer`: the built-in HUD's, or the
/// theme's minimap's own `Hud` and co-op layer next to the shared map image, icons and 3D objects).
struct MapSrc<'a> {
    hud: &'a mut Hud,
    map: &'a mut MapLoader,
    layer: &'a mut CoopLayer,
    icons: &'a mut IconTex,
    layers_fn: fn() -> crate::maprender::store::Layers,
    gl3d: &'a Gl3dHandle,
    terrain_fn: fn() -> TerrainStatus,
    mesh_fn: fn(&Arc<MapLayers>, &Arc<Terrain>) -> Option<Arc<RoadMesh>>,
}

/// Everything the minimap needs before it is drawn, from this frame's inputs: the season image,
/// the co-op layer (`coop`), the roads / POIs / race lines (only while a layer is on), the route
/// (`nav`, only while it is shown) and the 3D scene's inputs. Returns the image and whether 3D
/// inputs are still on their way. **The body of what `frame_at` always did**, moved here so the
/// theme's minimap runs the same steps (the order of the calls is unchanged).
fn feed_map(
    s: MapSrc,
    ctx: &egui::Context,
    snap: &HudSnapshot,
    now: f64,
    want3d: bool,
    coop: Option<CoopInput>,
    nav: impl FnOnce() -> crate::nav::NavView,
) -> (Option<minimap::MapTex>, bool) {
    let MapSrc { hud, map, layer, icons, layers_fn, gl3d, terrain_fn, mesh_fn } = s;
    let mut waiting3d = false;
    // The sample roads lie outside the island: the season's satellite image would show open sea
    // under them, so the sample run draws none (a plain background; see `fake::sample_layers`).
    let tex = map.poll(ctx, now, snap.cfg.minimap_on && !sample_run());
    // Co-op layer: teammates, trails, waypoints (empty without a session or with the
    // minimap off). The overlay thread records the trails itself, see `CoopLayer`.
    layer.update(coop, snap, Instant::now());
    // Roads / POIs / race lines from the process-wide store, polled here on the overlay
    // thread (the UI frame loop stops while the game covers the window). Only asked for
    // while the minimap draws a layer, so nothing loads for a user who never enables one.
    let mut layers_status = None;
    let mut layers_data = None;
    if snap.cfg.minimap_on && snap.cfg.map_layers.wants_layers() {
        let l = layers_fn();
        hud.set_icons(icons.ensure(ctx, l.data.as_ref().and_then(|d| d.icons.as_ref())));
        layers_status = Some(l.status);
        layers_data = l.data.clone();
        hud.set_layers(l.data);
    } else {
        hud.set_layers(None);
        hud.set_icons(icons.ensure(ctx, None));
    }
    // The navigation route and destination (phase L): one lock + an `Arc` clone, only while
    // the minimap shows it. The route needs no layer data, so it is read in any case.
    hud.set_nav(if snap.cfg.minimap_on && snap.cfg.map_layers.nav_route.on { nav() } else { Default::default() });
    // 3D: the terrain is requested only now (the store loads it lazily), the mesh needs
    // the layers. Anything missing = the 2D map (tilted: `Camera::from_cfg` ignores the
    // relief) while it loads, which is also the fallback for no install / an error.
    let mut scene = None;
    if want3d {
        match terrain_fn() {
            TerrainStatus::Ready(t) => {
                let mesh = layers_data.as_ref().and_then(|d| mesh_fn(d, &t));
                // A missing or stale mesh (layers or terrain changed) is replaced by the
                // builder thread soon: keep frames coming until it lands.
                waiting3d = snap.visible
                    && match (&layers_data, &mesh) {
                        (Some(d), Some(m)) => (m.rev, m.terrain_rev) != (d.rev, t.rev),
                        (Some(_), None) => true,
                        (None, _) => layers_status == Some(LayerStatus::Loading),
                    };
                scene = Some(Scene3dIn { gl3d: gl3d.clone(), terrain: t, mesh });
            }
            TerrainStatus::Loading => waiting3d = snap.visible,
            TerrainStatus::NoInstall | TerrainStatus::Error(_) => {}
        }
    }
    hud.set_scene3d(scene);
    (tex, waiting3d)
}

/// The session state M2′ draws from (one lock per read; `remote_players` also advances the
/// jitter buffers, as the UI's `tick` stops while the game covers the window).
pub(super) fn coop_input(coop: &CoopReader) -> CoopInput {
    let in_session = coop.in_session();
    CoopInput {
        in_session,
        remotes: if in_session { coop.remote_players() } else { Vec::new() },
        waypoints: if in_session { coop.waypoints().into_iter().map(|(_, x, z, hue)| (x, z, hue)).collect() } else { Vec::new() },
    }
}

/// Run one egui frame over `size` px with `draw` on a background-layer painter, then
/// tessellate and paint it into the current framebuffer. `draw` runs once per egui pass (a
/// discarded pass would re-run it at the same time, so the HUD's dt-based state doesn't move).
fn paint<R: Default>(
    ctx: &egui::Context,
    painter: &mut egui_glow::Painter,
    start: Instant,
    [w, h]: [u32; 2],
    clear: Option<[f32; 4]>,
    mut draw: impl FnMut(&egui::Context, &Painter) -> R,
) -> R {
    let mut raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h as f32))),
        // Must be set or time-based animation never advances.
        time: Some(start.elapsed().as_secs_f64()),
        // Caps a font-atlas rebuild's re-upload well below a 16k-wide texture.
        max_texture_side: Some(painter.max_texture_side().min(8192)),
        ..Default::default()
    };
    // ponytail: scale 1.0 (all target monitors are 1080p @1). Upgrade: feed the output's
    // integer scale here and set_buffer_scale on the wl_surface.
    raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(1.0);

    let mut result = R::default();
    let out = ctx.run(raw, |ctx| {
        let p = ctx.layer_painter(LayerId::new(Order::Background, Id::new("hud")));
        result = draw(ctx, &p);
    });
    let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
    // Premultiplied clear (transparent for the overlay); egui_glow blends premultiplied, as
    // Wayland expects.
    // `None`: paint over what the surface already holds (the theme's minimap over its picture).
    if let Some(clear) = clear {
        painter.clear([w, h], clear);
    }
    painter.paint_and_update_textures([w, h], out.pixels_per_point, &prims, &out.textures_delta);
    result
}

impl Drop for Renderer {
    /// Frees GL objects; needs the context current (surfaceless is fine), which holds because
    /// every owner drops `Renderer` before `Gl`: the `(Renderer, Gl)` tuple in `init`, and
    /// `Overlay`'s field order after its `Drop` has released the window surface.
    fn drop(&mut self) {
        // The 3D objects first: they were made through this painter's context and `destroy` needs
        // it current, which `painter.destroy()` below does not change (it only frees egui's).
        self.gl3d.destroy(self.painter.gl());
        self.painter.destroy(); // idempotent
    }
}

/// Dev pattern (`FORZA_OVERLAY_TEST=1`/`2`): a pill plate, outlined text and a ring, bottom
/// centre, to check the overlay sits above fullscreen FH6 and passes clicks/keys through.
/// The text carries the frame counter (mod 1000, so it fits the pill), so the 60 Hz mode (`2`) visibly redraws.
fn draw_test_pattern(p: &Painter, screen: Rect, frame: u64) {
    // rgba(9,13,21,.68) from the mockup; `from_rgba_unmultiplied` because Color32 is premultiplied.
    let plate = Color32::from_rgba_unmultiplied(9, 13, 21, 173);
    let rim = Color32::from_rgba_unmultiplied(255, 255, 255, 30);

    // Pill plate.
    let pill = Rect::from_center_size(Pos2::new(screen.center().x, screen.bottom() - 70.0), Vec2::new(300.0, 56.0));
    p.rect(pill, CornerRadius::same(28), plate, Stroke::new(1.5, rim), StrokeKind::Inside);

    // Outlined text: one layout, 8 dark offset copies (round outline), then the white fill.
    let galley = p.layout_no_wrap(format!("OVERLAY TEST {:03}", frame % 1000), FontId::proportional(30.0), Color32::WHITE);
    let pos = pill.center() - galley.size() / 2.0;
    let outline = Color32::from_rgba_unmultiplied(0, 0, 0, 153);
    for i in 0..8 {
        let a = i as f32 * PI / 4.0;
        p.galley_with_override_text_color(pos + 2.0 * Vec2::angled(a), galley.clone(), outline);
    }
    p.galley(pos, galley, Color32::WHITE);

    // Ring: disc + rim, then a 260° arc of 24 annular sectors (feathered convex quads), the
    // last quarter in redline red.
    let c = Pos2::new(pill.center().x, pill.top() - 90.0);
    p.circle(c, 56.0, plate, Stroke::new(1.5, rim));
    let (start, sweep, n) = (PI * 0.5 + 50f32.to_radians(), 260f32.to_radians(), 24);
    let step = sweep / n as f32;
    for i in 0..n {
        let (a0, a1) = (start + i as f32 * step + 0.02, start + (i + 1) as f32 * step - 0.02);
        let pt = |r: f32, a: f32| c + r * Vec2::angled(a);
        let col = if i >= n * 3 / 4 { Color32::from_rgb(0xE1, 0x55, 0x54) } else { Color32::WHITE };
        p.add(Shape::convex_polygon(vec![pt(40.0, a0), pt(52.0, a0), pt(52.0, a1), pt(40.0, a1)], col, Stroke::NONE));
    }
}

/// The offscreen PNG harness (`cargo test render_spec_states -- --ignored`). The file lives
/// with the HUD code but is compiled here, as a child of this module, so it can reach the
/// private `Renderer` internals and `gl::Headless` (a binary crate has no `examples/` access).
#[cfg(all(test, target_os = "linux"))]
#[path = "../hud/png.rs"]
mod png;

/// Tests of the built-in notifications as their own pass (what the HTML renderer lays over a theme).
#[cfg(all(test, target_os = "linux"))]
#[path = "notif_tests.rs"]
pub(super) mod notif_tests;

#[cfg(test)]
mod tests {
    use super::sample_layers_wanted;

    /// Only the theme test mode without --real-map draws the sample; the live overlay never does.
    #[test]
    fn the_sample_layers_are_for_the_test_mode_without_real_map_only() {
        assert!(sample_layers_wanted(true, false));
        assert!(!sample_layers_wanted(true, true), "--real-map: the real data");
        assert!(!sample_layers_wanted(false, false), "the live overlay reads the store");
        assert!(!sample_layers_wanted(false, true));
        // This process is no test-mode instance.
        assert!(crate::htmltheme::testmode::active().is_none());
    }
}
