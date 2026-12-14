# In-game HUD overlay

A compact, click-through HUD drawn **over the running game** on Linux (Wayland, X11) and, experimentally, Windows: RPM, gear and
speed, a minimap, and race position/lap (or a drift counter). It replaces FH6's stock HUD
with telemetry you pick. Configured in the **Overlay** tab. The user calls it the
"WSL overlay" / "WLR overlay" (see [[TERMINOLOGY]]): *WSL* here means **wlr-layer-shell**, not
Windows Subsystem for Linux.

Code: `src/overlay/` (runtime: Wayland, EGL, frame pacing, the snapshot type), `src/hud/`
(pure draw code), `src/listeners/hud.rs` + `lap_trace.rs` (the data), `src/ui/overlay_tab.rs`
(settings), `src/minimap.rs` (shared map maths), `OverlayConfig` in `src/config.rs`. The **HTML
Renderer** (a theme draws the HUD instead of `src/hud/`) is `src/overlay/web.rs` (the overlay side),
`src/htmltheme/` (the app's side: theme store, helper host, data, settings, test mode),
`crates/forza-web/` (the Chromium helper) and `src/ui/theme_page.rs` (its page in the Overlay tab);
see [`themes.md`](themes.md), and `docs/themes/` for the people who write themes. The
original plan with every decision (D1–D28) is in `.claude/teamlead/plan/wsl-overlay.md`.

## Platform support

- **Works:** Wayland compositors with `wlr-layer-shell`. Tested on Hyprland (AMD/Mesa, and
  NVIDIA since the [draw-buffer fix](#lifecycle-and-drop-order)); should work on
  others with it, such as Sway and KDE Plasma (untested). It is
  a surface on the `overlay` layer, which sits above fullscreen games.
- **Fallback: X11 / XWayland backend** (`overlay/x11.rs`) for GNOME (Mutter has
  no layer-shell) and native X11 sessions. **Picked automatically, no setup:** a plain
  `cargo run` tries layer-shell first and falls back to X11 (the layer-shell reason is logged:
  `overlay: layer-shell unavailable (<reason>); trying X11`). **Tested on GNOME 50.4** (Nobara 44 /
  Fedora 44 base, GNOME Wayland + XWayland, AMD RX 9070 XT, Mesa 26.2.3, two 1080p monitors
  DP-2/DP-3) — works. Still experimental in the remaining gaps: fractional scaling is untested,
  older Mutter may name outputs `XWAYLAND0…` (see below), and native X11 sessions are untested.
- **Experimental, untested: Windows** (own backend, see [Windows](#windows)).
- **Doesn't:** macOS. When no backend works the overlay reports a *disabled* reason
  instead of failing, shown in the Overlay tab's status line. On other OSes the tab greys out
  Enable overlay and says "The in-game overlay needs Linux (Wayland or X11) or Windows."
  (`overlay_tab::OVERLAY_OS` gates this and the status lines).
- **Backend selection** (`overlay::Backend::from_env`, env var `FORZA_OVERLAY_BACKEND`, a
  developer override only):
  - unset / empty / unknown / `auto` (case-insensitive) = **auto**: layer-shell, then X11. On
    Hyprland the first try succeeds, so it behaves exactly like `wayland`;
  - `wayland`: layer-shell only (then GNOME shows the `NoLayerShell` reason);
  - `x11`: the X11 backend only (needs `DISPLAY`; on GNOME Wayland that's XWayland).

  The dev test pattern (`FORZA_OVERLAY_TEST=1`) spawns through the same selection, so it works
  on GNOME without the variable too.
  - *Why auto by default:* the user wants a plain `cargo run` to just work (or visibly not)
    on any desktop, with no environment variables.
  - *Which error when both fail* (`overlay::auto_error`): the X11 one, since X11 is what could
    have worked there — unless layer-shell *was* present and failed later (connect/EGL), which
    means a layer-shell desktop whose own setup broke, so its error wins; and when neither
    `WAYLAND_DISPLAY` nor `DISPLAY` is set, `NoWayland`, whose text names both variables.
  - **How:** an **override-redirect** window with a **32-bit ARGB visual** (and its own
    colormap; border 0, background None), sized to one XRandR monitor, made click-through by
    an **empty XShape input region** (`shape_rectangles(SET, INPUT, …, [])`; the bounding
    shape stays full so it still draws). Never takes focus (override-redirect windows aren't
    managed). Mapped on show, **destroyed on hide**, like the layer surface.
  - *Why override-redirect + XShape:* Mutter has no layer-shell, and a normal window can't sit
    above a fullscreen game. Mutter keeps override-redirect X windows in its topmost stacking
    layer (above normal and fullscreen windows), and XWayland is always there on GNOME, so an
    OR window is the one surface a GNOME client can put over a fullscreen game. The empty
    *input* shape (not the bounding shape) is X11's equivalent of the empty `wl_region`.
  - EGL runs on the xcb connection (`EGL_EXT_platform_xcb`, Mesa ≥ 21) with the same 8-bit
    RGBA / no-MSAA config filter, narrowed to configs whose native visual is a depth-32
    TrueColor visual (Mesa also offers alpha configs on the 24-bit visual, whose alpha the
    compositor would ignore). `x11rb` is the same version/features winit already builds, so
    no new crate. ponytail: older NVIDIA drivers (before ~560) only support the Xlib platform.
  - **Output names:** the target (Fixed monitor / monitor detection / `FORZA_OVERLAY_OUTPUT`)
    is matched against RandR 1.5 monitor names; no match → the primary monitor → the first.
    On GNOME 50 XWayland reports the real connector names (`DP-2`…), but older Mutter/XWayland
    name them `XWAYLAND0…`, which never match. The backend logs
    `overlay[x11]: outputs: NAME WxH+X+Y (primary), …` at start (and on each RandR change)
    and `overlay[x11]: showing on NAME (no output named "X")` when it falls back. RandR
    screen/output/CRTC change events re-read the list and recreate the window if its monitor
    changed.
  - **Pacing:** no frame callbacks on X11, so every ping draws one frame (packets are ~60 Hz)
    and the same animation timer drives fades without packets; swap interval 0. The window
    also redraws on Expose/MapNotify, because a frame swapped before XWayland/the compositor
    adopted the window can be lost (the static test pattern would stay blank).
  - Known gaps (ponytail): no scale handling (1.0; GNOME without xwayland-native-scaling
    reports 1:1 px), and in a *native* X11 session a game raised later could cover the
    window (no re-raise). The Focus-only option needs a GNOME focus method (Window Calls
    extension); monitor detection's Hyprland default fails on GNOME, so use Fixed monitor.
- *Why layer-shell:* an ordinary window can't sit above a fullscreen game on Hyprland; a
  layer-shell overlay surface can (D1). No crate renders egui into layer-shell (winit has
  no layer-shell support), so the runtime is hand-built on sctk + glutin + egui_glow (all
  already in the dependency tree, no new crates).
- Always **click-through**: an empty input region and no keyboard interactivity, so clicks
  and keys go to the game. The HUD therefore can't be dragged in place; the layout is set
  in the tab.
- Scale factor is fixed at 1.0 (no `set_buffer_scale`); fractional/integer
  scaling is a known ponytail in `overlay/render.rs` and `wayland.rs`. The buffer is the layer
  surface's configured (logical) size and the HUD's own scale is `height / 1080`, so a 4K output
  at compositor scale 1 gets a 3840x2160 buffer and HUD scale 2.0, and at compositor scale 2 a
  1920x1080 buffer the compositor upscales (visible, a little soft). **4K was checked** (board
  #248) on wlroots (sway headless, AMD / Mesa) at 3840x2160 with scale 1, 1.5 and 2 and two
  outputs: the real HUD (fed by `tools/sim.py`) and the test pattern render and show at all of
  them, so size alone is not what hides the HUD.

## Windows

Experimental (D31): written **blind**. Nobody could run Windows while it was built; it compiles
(`cargo check --target x86_64-pc-windows-gnu`, and links) and its test pattern was smoke-tested
under Wine/Hyprland (transparent per-pixel alpha, text, ring), nothing more. Code: `overlay/win32.rs`
(thread, window, handle), `overlay/wgl.rs` (GL), `overlay/monitors.rs` (pure monitor choice),
`overlay/pacing.rs` (shared D17 pacing). The HUD drawing (`src/hud/`), `Renderer`, the snapshot
pipeline, focus-only, pause hiding and the Hide HUD hotkey are the same code as on Linux; the
Windows module is just another surface backend with the same `OverlayHandle` API (`app.rs`'s
`#[cfg(any(linux, windows))]` code drives either).

**HTML themes on Windows (experimental, untested).** `win32.rs` drives the same `WebHub` as the
Linux backends (`overlay/web.rs`), drawing the theme's picture into the offscreen FBO before the
readback, under the same fade; the minimap a theme asks for and the fallback to the built-in HUD
work as on Linux. What is different, and why, is in `docs/features/themes.md`, section 12 (Windows). The
Theme page (Renderer → Theme) says "experimental" on Windows.

**Render path.** `Renderer` (egui + `egui_glow`) draws into an **offscreen FBO** on a private
**WGL context** (a legacy `wglCreateContext` on a hidden 1x1 helper window; drivers return their
newest compatibility profile, enough for egui_glow). Each frame the FBO is read back with
`glReadPixels(GL_BGRA)` straight into a **DIB section** (`CreateDIBSection`, positive height, so
row order matches GL's bottom-up) and presented with `UpdateLayeredWindow(ULW_ALPHA, AC_SRC_ALPHA)`.
egui_glow already blends premultiplied (and keeps destination alpha correct), so the bytes are
exactly the premultiplied BGRA the call wants: no CPU conversion.
- *Why not an OpenGL window surface:* per-pixel alpha through DWM needs a layered window
  (`UpdateLayeredWindow`), and a GL swap chain can't feed one; the alternative is a DXGI
  composition swap chain with `WS_EX_NOREDIRECTIONBITMAP`, which is a lot of new GPU code. This
  path reuses `Renderer` unchanged and adds only ~300 lines of WGL.
- *Cost:* one blocking readback + copy per frame (about 8 MB at 1080p, 33 MB at 4K) at ~60 Hz.
  ponytail: PBO double-buffering or a dirty rectangle if it ever shows up in a profile.
- *Why not `windows-sys` DWM/D3D or `glutin` WGL:* no new crates or features beyond
  `Win32_Graphics_Gdi/OpenGL`, `Win32_System_LibraryLoader`, `Win32_UI_HiDpi`, `Win32_Security`
  on the existing `windows-sys 0.59`, plus a direct `egui_glow` dependency (already built by
  eframe's glow backend on Windows).
- GL needs a real GPU driver (OpenGL 3+); in a VM without one (GDI Generic, GL 1.1) the overlay
  reports "Couldn't set up OpenGL (WGL) for the overlay: OpenGL 1.1 is too old ...".

**Window.** `WS_POPUP` with `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE |
WS_EX_TOOLWINDOW`, covering exactly one monitor's rectangle:
- `LAYERED`: per-pixel alpha. `TRANSPARENT` (plus `WM_NCHITTEST` returning `HTTRANSPARENT`):
  clicks fall through to the game. `NOACTIVATE` (plus `WM_MOUSEACTIVATE` returning
  `MA_NOACTIVATE`, shown with `SWP_NOACTIVATE`): it never takes focus, so the game keeps keyboard
  and pad input and Window Detection still sees the game as the foreground window. `TOPMOST`,
  **re-asserted once a second** since a borderless game may re-raise itself. `TOOLWINDOW`: no
  taskbar button, not in Alt+Tab.
- Created when the HUD becomes visible, shown after its first frame is presented (no empty
  flash), **destroyed when the fade-out ends**, like the Linux surfaces. *Why:* a topmost window over
  a borderless game can cost it the independent-flip/direct-scanout fast path; a hidden HUD must
  have no window at all. The GL context, painter and map texture stay alive.

**Thread and loop.** One `overlay` thread (spawned and waited for like Linux: `OverlayHandle::spawn`
blocks up to 5 s, run from `overlay-start`). `MsgWaitForMultipleObjects` on **one auto-reset
event** plus the window's messages. The event is the listener's `Waker` ping *and* the doorbell
for `OverlayCmd`s (a mutex-guarded queue, `OverlaySender`), so no calloop on Windows. Frames: one
per ping (coalescing); the animation fallback timer (`pacing::next_wake`, also used by Wayland)
is the wait timeout; a 1 s housekeeping tick re-asserts topmost and re-checks the monitor.
Windows' default timer granularity (~15.6 ms) makes the 16 ms animation step coarse when packets
have stopped; ponytail: `timeBeginPeriod(1)` if it looks choppy. Three failed frames in a row
stop the thread (the tab shows "stopped"), like Linux's EGL failures.

**Snapshot reuse.** Identical: `HudSink` writes the `SnapshotSlot`, `Waker::wake` sets the event,
the thread `try_lock`s the slot. Visibility (`HudSnapshot::visible`) is followed exactly as in
`wayland.rs`.

**Monitor.** `EnumDisplayMonitors` + `GetMonitorInfoW`; the overlay thread sets **per-monitor-v2
DPI awareness for itself** (`SetThreadDpiAwarenessContext`), whatever the process default is, so
rectangles are physical pixels and the bitmap is never stretched (a blurry or mis-sized HUD
otherwise). The HUD's own scale is `surface_height / 1080` already, so 1440p/4K need nothing more.
Which monitor (`monitors::pick`, pure, unit-tested): the target name (Overlay tab -> Monitor
Detection -> **Fixed monitor**, or `FORZA_OVERLAY_OUTPUT`) matched case-insensitively against the GDI
device name (`\\.\DISPLAY2`), the name without the prefix (`DISPLAY2`), or a 1-based number
(`2`, the enumeration order, which normally equals Windows' Display settings numbering but isn't
guaranteed); no match, empty or a Linux-style name (`DP-1`) -> the **primary monitor**. The
Hyprland/MangoWM/niri/Custom detection methods don't exist on Windows. Instead `focus::query_monitor` has a
`#[cfg(windows)]` branch returning `overlay::foreground_monitor_name()` (the monitor of the
foreground window, `\\.\DISPLAYn`), run by the focus thread only while the game window is focused,
exactly like Hyprland on Linux. *Why:* it reuses the existing `MonitorMethod::Hyprland` variant (the
"built-in" detector; serde name unchanged, so the default config and profiles shared across OSes
just work, no new enum value or migration) rather than adding an `ActiveWindow` variant. On Windows
the Method combo shows **Active window (built in)** and **Fixed monitor** only; Custom command is
hidden (no `sh`), and a config that has `Custom` is normalised to the built-in method when the tab
is drawn. The Fixed field's Detect button fills in the focused monitor the same way.
**UI (Windows):** the Enable overlay checkbox's tooltip carries the "Borderless or Windowed only,
exclusive fullscreen can't be overlaid" note (a tooltip, not under-option text).
A changed monitor layout recreates the window within a second.

**Limits.**
- **Exclusive fullscreen can't be overlaid.** Only a *borderless/windowed* FH6 works; in exclusive
  fullscreen the game owns the display and no window can be drawn above it. Set the game to
  borderless (FH6's default "Fullscreen" is usually borderless-fullscreen already).
- Anti-cheat/overlay-hostile software, capture software hooks and HDR output are all unverified.
- `FORZA_OVERLAY_BACKEND` does nothing on Windows.

**Testing it on Windows** (for whoever has a machine or VM with a GPU driver):
1. Build: `cargo build --release` (or use a build artifact). Run it with the console variable
   `set FORZA_OVERLAY_TEST=1` first (PowerShell: `$env:FORZA_OVERLAY_TEST=1`): a pill, outlined text
   and a ring appear bottom-centre of the primary monitor without the game. `=2` redraws at
   60 Hz with a counter. `FORZA_OVERLAY_OUTPUT=2` picks monitor 2. Check: it is crisp (no blur) at
   your display scaling, clicks pass through, it's absent from the taskbar and Alt+Tab, typing in
   another window keeps working, and it stays on top of a borderless fullscreen window.
2. Without the variable: Overlay tab -> **Enable overlay** (note: the checkbox is greyed out until
   the tab drops its Linux-only gate), start Forza (borderless), enable Data Out; the HUD should
   show while driving and hide in menus/pause.
3. On a failure the status line shows the reason (`Couldn't set up OpenGL (WGL)...` = driver/GL;
   `Couldn't create the overlay window:` = Win32). Stderr has `overlay: ...` lines (run from a
   console; release builds have no console, debug builds do).
4. Things to look at: colours/transparency (premultiplied alpha), the HUD sitting on the right
   monitor, flicker or a one-frame white/black flash on show, CPU use at 1440p/4K (readback),
   and the Hide HUD hotkey / focus-only behaviour.
5. **The 3D minimap is opt-in on Windows** (K3, K4): the Map tab's View mode *3D* (labelled "3D
   (experimental)" there) is treated as *Tilted* until **Allow 3D on Windows** is ticked on the View
   mode card (`OverlayConfig::map_3d_windows`; `hud::minimap::wants_3d`: `!cfg!(windows) ||
   map_3d_windows`). *Why:* the 3D scene renders into its own FBO inside the paint callback and
   restores the framebuffer binding it read first; the Windows overlay draws into its *own* offscreen
   FBO (`wgl.rs`) and reads it back, a combination nobody could run. For a tester: tick the box, set
   View mode to 3D and check the pill shows terrain with roads, no flicker, and that Hide/Show and a
   switch back to Tilted leave no stale picture; `FORZA_MAP_3D_DEBUG=1` prints a status line per
   second to stderr. The same flag also gates the Dashboard map and the Map-tab viewer
   ([map-tab.md](map-tab.md)).

## Widgets

All drawn in 1920×1080 design px and scaled by `surface_height / 1080 × scale`. The names
(D1a, D3a′, M2′, R1′, X1′) come from the design mockup's round-4 spec sheet
(`.claude/teamlead/plan/wsl-overlay-assets/overlay-mockup-v2.html`). HUD colours are the
mockup's values in `hud::col`, **not** `theme.rs` tokens: they're game-HUD semantics and never
follow the app theme.

### Drive cluster (`hud/cluster.rs`)

RPM, gear and speed in one super-compact widget (D9), in two styles:

Picked in a **Style** dropdown on the Overlay tab, labelled **Pill** / **Halo** (the D1a / D3a′
codes are the mockup's spec names, not shown in the UI). *Why a dropdown:* the user asked
for it; it also avoids the cryptic spec codes in the label.

- **Pill** (D1a) — 184×46 pill with a 16-segment level rev bar.
- **Halo** (D3a′) — 112×112 disc with a thick 24-sector ring on a 260° arc (idle → max). Each
  sector gets thicker with the rpm it stands for (inner radius 47 → 40, outer 52); redline
  is shown by colour only (D14).

Options (Drive Cluster card): style; **Show engine RPM instead of KM/H label** (on by default; D13: the
small unit text is replaced by live rpm digits, the speed value stays); **Update speed only
every 0.5 s** (`speed_hold`); shift flash; gear-change pulse; **Redline at** (`redline_frac`,
default 0.85); **Shift cue before calibration** (`shift_frac`, default 0.93, D21).

- **Shift cue and redline come from the gearbox's RPM calibration** (`listeners/hud.rs:cue_rpms`,
  fed from `worker.rs`). The calibrated value is `dynamic_max_rpm`: the highest rpm seen while
  the engine makes power without handbrake or tyre slip, per car (i.e. the real rev limiter).
  It is counted once `DsgListener::engaged` (first manual upshift, or a restored per-car
  profile), the same moment the DSG starts trusting it. With it: **shift cue =
  `dynamic_max_rpm × dsg_shift_rpm_pct`** (Gearbox → Shift RPM, default 98 %, the DSG's own
  full-throttle "redline upshift" point) and **redline = `redline_frac × dynamic_max_rpm`**.
  Without it (new car, after Clear RPM calibration): redline =
  `redline_frac × engine_max_rpm`, cue = `shift_frac × engine_max_rpm`. *Why:* the user asked
  for the gearbox's reliable max-rpm calibration to drive the cue. It runs whether the
  automatic gearbox is on or off (the max-rpm tracking and the `engaged` detection sit before
  the DSG's `dsg_enabled` gate), so manual drivers get it too. *Why keep `shift_frac` as a
  fallback instead of `dsg_shift_rpm_pct × engine_max_rpm`:* `engine_max_rpm` is the tacho's
  end, usually above the real limiter, so 98 % of it may never be reached and there'd be no
  cue at all before calibration.

- **Drive-mode letter.** While the Automatic Gearbox is switched on, a forward gear is
  prefixed with its drive mode: **D** Street, **S** Sport, **R** Race (e.g. "D4"), drawn a
  little smaller than the gear digit. The mode is `dsg_effective_mode(race_position != 0)`,
  i.e. the one in effect (Race when auto-switched in a race), computed in
  `HudTracker::snapshot` → `HudSnapshot::auto_gear`. *Why "switched on", not
  `DsgListener::engaged`:* engaged only means "has seen the first manual upshift", which the
  user can't see; the switch (G hotkey) is what they toggle and expect confirmed.
  **Reverse stays a plain "R" and neutral "N"**, never prefixed. *Why:* a prefixed reverse
  would read like Race mode.
- **Speed hold.** With `speed_hold` the speed number keeps its value for
  `hud::SPEED_HOLD_SECS` (0.5 s), then takes the live one; gear, rev bar/ring and the rpm
  label stay live. Off by default. *Why:* the user wanted a calmer number. It doesn't keep
  the HUD animating: packets redraw at ~60 Hz anyway, so a due refresh waits for the next one.

### Minimap M2′ (`hud/minimap.rs`)

208×136 pill-framed by default (size, shape and outline are options, [Minimap frame](#minimap-frame-d75)),
heading-up season map with a compass (optional, D12), the **same layers as
the Dashboard map** (roads, race lines, POIs; below) and the **same markers**: the own arrow, co-op teammates, trails and shared waypoints,
all drawn by `hud/map_shared.rs`, the code the Dashboard map widget calls too
([[minimap]] "Shared drawing"). *Why:* the user wanted the HUD map to look like the Dashboard
map ("the same arrow styling with the same co-op colour and the trail behind the player"), and
one implementation can't drift. This replaced the mockup's white car marker and chevron
teammate arrows (the spec sheet's M2′ look), which were the HUD's own.

- **Own arrow:** the Dashboard's triangle (14×~14, black outline), in the player's **co-op
  colour** (Co-Op → Your Identity, `AppConfig::coop_hue`, carried as `HudSnapshot::coop_hue`)
  while a co-op session runs, white otherwise (exactly the Dashboard's rule).
- **Teammates:** arrow in their colour with the name above (labels nudged apart), a pointer
  clamped to the edge with the distance when off the map, grey + pause glyph at the last known
  spot when paused. (The first HUD version skipped off-map and paused teammates.) In the 3D view the
  arrow is the same 3D arrow / sedan as the own car, in their colour (D89, [minimap.md](minimap.md)).
- **Trails:** each player's breadcrumb trail in their colour, fading by age or distance behind
  them, whichever first (`TrailFade`; `minimap::trail_push` records them). Teammates' trails only
  during a co-op session; **your own trail is drawn solo too, in white** (like the arrow), kept
  across a session starting or ending (only its colour changes), and switched off with **Show
  trails** (`coop_trails`) in and out of a session alike. Same as the Dashboard, see [[minimap]]
  "Solo trail" (the Dashboard's trail fade lives on the map's Co-Op sub-tab).
- **Shared waypoints:** the pulsing diamond with the distance (set by clicking the Dashboard map;
  the HUD cannot be clicked, it only shows them).
- **Trail transport:** the overlay thread records trails itself (`CoopLayer` in
  `hud/minimap.rs`, updated by `overlay/render.rs`) from the snapshot's packet (own) and
  `CoopReader::remote_players` (teammates); nothing travels in the snapshot except
  `coop_hue`. *Why not reuse `ForzaApp::minimap_trails`:* the UI thread fills that and its
  loop stops while the game covers the window, i.e. exactly when the HUD is in use. The
  recording rules are the shared `minimap::trail_push`, so both buffers behave alike.
  Zoom eases between **Zoom when driving** / **Zoom when stopped** (defaults 100 / 500 since D107,
  independent of the Dashboard map's unless reused); stopped = under 5 km/h for 1.5 s.
- **Layers (I29b, D61/D62):** `minimap::draw` runs the shared renderer (`maprender`, see
  [[minimap]] "Shared renderer & layers") over a **camera** (`Camera::from_cfg(map_layers.tilt, ...)`:
  flat, or **tilted by default**, 40 deg, perspective 200 px at the pill's height, the car 85 % down):
  `draw_base` (the dimmed satellite, 50 % opacity / brightness / saturation, with the far edge fading
  out) → `draw_layers` (roads by type, jump lines, race lines, gate lines, POIs with the game's icons,
  the current treasure chest) → markers → compass → frame. The markers use the same camera
  (`MapCanvas`), so trails, teammates and waypoints sit on the tilted roads. **Corner clip:** roads,
  race lines and gate lines are cut to the pill outline (`CornerClip { poly: the 0.5 px inset rounded
  outline, safe: the pill shrunk by its radius }`, Cyrus-Beck only for segments outside `safe`; jump
  lines too since D75, they used to poke out), icons
  straddling a corner are clipped to it with their UVs, small markers near a corner are dropped; the
  3 px frame hides the rest. *Why a clip and not a scissor:* a rect scissor lets a road poke out of
  the rounded corner into the transparent surround. **No plate** (`map_plate_opacity` 0): the game
  shows through the dimmed image; a plate, if set, is drawn first and the far edge fades into it.
  Widths are in design px and scaled by the HUD's `s` (the zoom rule runs on `px/m / s`).
- **How the layer data reaches the HUD:** `overlay/render.rs` `Renderer::frame_at` calls
  `maprender::layers()` itself, **only while the minimap is on and a layer toggle is on**
  (`MapLayerConfig::wants_layers`), and hands the result to `Hud::set_layers` /
  `Hud::set_icons`, which store it in `MapAnim` (`minimap::draw`'s signature is fixed: the PNG harness
  and tests call it). *Why the overlay thread polls the store and nothing is forwarded:* the UI frame
  loop stops while the game covers the window, which is when the HUD is used; verified live with the
  Dashboard window hidden (the HUD map kept moving) and with no Dashboard map at all (the HUD alone
  starts the `map-layers` load). One `RaceSel` per map lives in `MapAnim`; "in a race" is the HUD's own
  rule, `race_position != 0`. **Icons:** `IconTex` (`maprender::icontex`) uploads the store's icon
  pixels into the overlay's own `egui::Context` (the Dashboard uploads its own copy; a GL object is
  never shared between the two contexts, only the decoded pixels), 512 x 384 RGBA with mipmaps,
  0.75 MB; dropped again when no layer is on.

#### Minimap in 3D

Phase K (K3, plan D61/D65/D66). The Map tab's **View mode** card (`Flat / Tilted / 3D`, stored as
`map_layers.tilt.{on, relief.on}`, see [map-tab.md](map-tab.md)) can put the HUD minimap in **3D**: the
satellite image draped on the game's height raster, the roads as ribbons at their nav heights with
decks, drawn by the shared GL renderer (`maprender::gl3d`, reference: [[minimap]] "3D renderer").
Default since D107: **3D** (it was Tilted); the view falls back to Tilted by itself while the terrain loads or if the GPU cannot do it, and on Windows until *Allow 3D on Windows* is on.

- **Draw order (`hud/minimap.rs::draw`, 3D branch).** plate (as before) → the 3D scene as one egui
  paint callback over the pill (`gl3d::add_scene`, `corner_radius = Frame::radius * s`, 22 by default, the composite shader does
  the rounded mask and the HUD fade) → the **tint** (`MAP_TINT`, drawn *after* the scene because a
  callback is opaque and a tint under it would be invisible; it also dims the GL roads slightly) →
  POIs (`draw_layers_parts(.., Parts::OVER_3D)`: egui, projected through the relief camera so they
  sit on the terrain, **no occlusion by hills**, v1; the race lines and their marks are in the GL
  scene since D88, hidden by hills and overpasses) → the **cars** (own car and co-op teammates: one
  `gl3d::add_marker` callback, D77 / D89) → the teammates' names and edge pointers and the waypoints
  (`MapCanvas`, same camera) → compass → border. The relief camera is the tilted one plus heights (`Camera::from_cfg_relief`,
  D65): the car arrow sits at the same screen point as in Tilted; the car's height is the telemetry
  `position_y + 1 m` while driving, else the terrain under the car (`minimap::car_height`).
  The in-race focus (D66) is passed along: while the HUD's `RaceSel` has a focus line the scene
  gets a `Focus3d` and mutes / hides the other roads exactly as the 2D map does.
- **Where the 3D state lives.** `Renderer` (`overlay/render.rs`) owns a `Gl3dHandle` (no GL object
  until the first scene callback) and, each frame the Minimap is in 3D, polls `store::terrain()`
  (lazy: the first call starts the load, so a user who never selects 3D pays nothing) and
  `store::road_mesh(layers, terrain)`, and hands `Hud::set_scene3d(Some(Scene3dIn { gl3d, terrain, mesh }))`
  to `MapAnim` (like `set_layers` / `set_icons`: `minimap::draw`'s signature is fixed, the PNG
  harness and tests call it). `Hud::set_scene3d(None)` = the 2D map. `minimap::wants_3d(cfg)` is the
  one switch (`minimap_on`, view mode 3D, not Windows).
- **Staged init, frame pacing.** The renderer spreads its init over three callbacks (programs and
  static buffers, the 15 MB height raster, the road buffers), a few ms each, so the first 3D frame is
  not a 40 ms hitch in the game. `Renderer::frame_at` returns "animating" (so the pacing in
  `overlay/pacing.rs` keeps scheduling frames at ~60 Hz, never per monitor frame) while
  `Gl3dHandle::busy()` (read **after** the paint, i.e. this frame's), while the terrain is still
  loading, and while the road mesh is missing or stale (the `map-mesh` thread). *Why poll with
  frames:* nothing else would wake the overlay for them when no packet flows. A hidden HUD never
  counts: `waiting3d` needs `snap.visible` and `Hud` resets its state (the scene included) once the
  fade-out finished, so a half-initialised scene cannot pin the frame loop and keep the surface up.
- **Fallback.** Until the scene is `Ready`, and for good when it `Failed` (GL too old, shader
  compile, incomplete FBO, a GL error in the first frames, or the slow-GPU guard: > 8 ms for 2 s
  with the scene's 4x multisampling already switched off by the guard, D98),
  `Gl3dHandle::wants_underlay()` is true and the minimap draws today's **tilted 2D map** (the
  relief-less camera, `Parts::ALL`, markers through the 2D camera). The harness asserts the failed
  3D HUD equals the Tilted picture pixel for pixel. The reason is `gl3d::last_failure()` (process
  global, the settings status line reads it; the HUD's context is unreachable from the UI thread).
  *Why a terrain that is still loading, missing or errored also gives the tilted map:*
  `Camera::from_cfg` ignores the relief, and `Renderer` sets no scene then.
- **Lifecycle and drop order.** Leaving 3D (view mode changed, minimap off) calls
  `Gl3dHandle::destroy` with the context current (terrain, road buffers, scene FBO freed; a no-op
  when nothing was created), which also resets a sticky `Failed`, so toggling the mode is the retry.
  `Renderer::drop` destroys it **before** `painter.destroy()` (see
  [Lifecycle and drop order](#lifecycle-and-drop-order)): its GL objects were made through the
  painter's context, which must still be current.
- **Windows: opt-in.** The Windows overlay path (WGL context, offscreen FBO, readback) cannot be
  tested here, and the 3D callback's FBO save/restore is the part most likely to differ, so on
  Windows `wants_3d` needs `OverlayConfig::map_3d_windows` (default false; one flag for the HUD,
  the Dashboard map and the viewer, ticked with **Allow 3D on Windows** on the View mode card, which
  reads "3D (experimental)" on Windows); without it *3D* behaves as *Tilted* there and the card's
  status line says so. *Why one flag:* the untested part is the Windows GL path as a whole, not a
  single map, and one tick is easier for a tester than three. Untested pieces on Windows: the FBO
  restore (`FRAMEBUFFER_BINDING` is read first and put back, which is what the offscreen path
  needs), the compat-profile `#version 330 core` compile, the 8 ms guard on integrated GPUs.
- **Verification** (Linux, headless EGL): `cargo test render_3d_states -- --ignored --nocapture`
  writes `target/hud_png/m2_3d_*` (synthetic terrain: hills, a bridge, race focus, horizon view,
  exaggeration, no roads / no image, co-op, fade 0.5, the failed-renderer fallback),
  `composite_3d_1080p` through the real `Renderer::frame_at` and, with an install,
  `m2_real_*_3d_*` (real terrain, roads, satellite) and a frame-time line. Checks: the pill's
  rounded corners stay clear, the map paints the pill, no GL error, the car arrow above the scene,
  relief / roads / image each change the picture, the fade scales it, the staged init settles,
  leaving 3D frees the renderer, a loading terrain asks for frames without touching GL, a hidden HUD
  never asks. CPU-side tests: `hud/tests.rs` `scene3d::*` (one callback, 2D underlay while not
  Ready, hidden reset, `wants_3d`).
- **Cannot be checked automatically (needs a person):** smoothness while FH6 saturates the GPU (the user's check), Windows, and an
  integrated GPU. `FORZA_MAP_3D_DEBUG=1` prints the renderer's status line once a second to stderr.

#### Minimap frame (D75)

The module's **frame** (shape, size, outline, background) is set on the **Overlay tab → Minimap** page
(`overlay_tab::minimap_card`), not the Map tab: it is the HUD module's look, like the Drive cluster's
style, while the Map tab keeps what the map *shows* (layers, view, zoom; D67). Under it sits the
**Minimap rendering** card (D110, below), whose **Advanced settings…** button jumps to the Map tab's
Minimap page (it was this card's "Map layers…" button until D110). *Why (D75):* the user asked, "In the Overlay
tab, let me change the minimap size (width and height) + edit the outline/background of it. A second
style that is a circle would also be neat."

- **Config** (`OverlayConfig`, all `serde(default)`, defaults = the M2′ pill exactly, so a saved config
  and every default PNG are unchanged): `map_shape` (`RoundedRect` | `Circle`), `map_width` /
  `map_height` (208 / 136 design px, sliders 120-600), `map_corner_radius` (22, rect only, clamped to
  half the shorter side), `map_border_width` (3, 0 = no outline, 0-20), `map_border_color` (RGB
  `12,17,27`) + `map_border_opacity` (0.88), `map_plate_color` (RGB `9,13,21`) + the existing
  `map_plate_opacity` (0). *Why colour + opacity pairs instead of one RGBA:* the plate already was one,
  the egui colour picker round-trips an alpha channel lossily through premultiplied `Color32`, and
  the two controls read the same way. The default frame colour is `rgba(12,17,27,.88)`.
  `OverlayConfig::reset_map_frame` (the card's **Reset frame**) restores exactly these, leaving the
  map layers alone. `map_plate_opacity` is still also on the Map tab's Image card (one field, two
  controls).
- **`hud::minimap::Frame::of(cfg)`** resolves and sanitises it (NaN, absurd sizes 20-2000, a radius
  past half the side, a border past a quarter of it) so a hand-edited file can't reach the renderer;
  `minimap::size(cfg)` is the module's layout footprint. **Circle:** the diameter is `map_width`
  (the height control is hidden, `Frame` is square). *Why the width alone and not `min(w, h)`:* one
  size control, and a height that silently does nothing would confuse; switching shape keeps the
  width the user set.
- **How a circle is drawn.** One code path with the rounded rect, radius = half the size:
  the outline polygon (`prims::rounded_points_n`, 64 segments per quarter for a circle, the usual 12
  otherwise, so default pixels are bit-identical) feeds the plate, the tint, `draw_base`, the vector
  `CornerClip` (`safe` = a square inscribed at 0.68 of the diameter) and the border
  (`prims::rounded_border`, now with a segment count). **Markers** (`map_shared`) keep the painter's
  clip rect (the border-inset bounding box) and, for a circle, additionally cut trails to the circle
  (`clip_segment_circle`) and pin off-map teammates and waypoints to the circle, not the box
  (`draw_*_in(.., round)`; the plain `draw_*` the Dashboard calls are unchanged). The **compass**
  sits where the pill's does, `(border + 15, border + 15)` = `(18, 18)` by default, pulled in along
  the diagonal to stay inside a big corner radius, and on the up-left diagonal of a circle
  (`Frame::compass`; `draw_compass_at`, `draw_compass` keeps the Dashboard's signature).
  **3D:** the composite shader's mask is already a rounded-box SDF, so radius = size / 2 *is* a
  circle: no change to `maprender::gl3d`.
- **Layout footprint.** `hud::modules` passes `minimap::size(cfg)` instead of a constant; `layout.rs`
  already works on sizes, so a bigger map pushes its stack neighbours by exactly its height and keeps
  its margin anchoring (right column: right margin minus width; centre column: centred). The Layout
  card's chips do not scale with the module size (they only show cell and order).
- **PNG states** (`m2_frame_*`, `m2_3d_frame_*`): circle tilted / flat, a 300 x 200 rect (radius 40,
  6 px blue outline, blue plate showing through a half-transparent image), 2D and 3D. The harness checks
  that every pixel more than 1.5 px outside the shape is the backdrop (the map is clipped exactly), that
  the outline ring has its colour all round, and the co-op-coloured own arrow.

**Options (Map tab → Minimap page).** The HUD minimap has the Dashboard map's options.
*Why:* the user wants everything the Dashboard map has on the HUD too. They live in
`OverlayConfig` (`overlay.*`, not the top-level `minimap_*` keys) and are edited on the **Map
tab's Minimap page** together with all the layer settings, see [map-tab.md](map-tab.md). They
used to be in the cog-wheel **Mini-Settings**, tab **Overlay** ("Minimap" and "Co-Op" sections);
D79 moved them (the user: all map settings belong on the Map tab; Mini-Settings -> Overlay keeps
only Notifications), D90 finished the job (nothing map-related is left in Mini-Settings).

| Field | Default | Meaning |
|---|---|---|
| `map_use_dashboard` | off | **Use Dashboard map settings**: all the map fields below follow the Dashboard map and their controls show the Dashboard's values, greyed. |
| `map_north_up` | off | Lock north-up: map fixed, the car arrow turns (`MapView::arrow_angle`). Off = heading-up, arrow fixed apex-up. |
| `map_north_up_when_stopped` | off | Heading-up only: ease to north once stopped. |
| `map_smooth_rotation` | on | Ease rotation; off snaps (ease-to-north still eases). |
| `map_use_movement_dir` | on | Heading-up only: rotate to the velocity direction. |
| `map_look_stick` | on | Rotate the map by the right stick: look relative to the car in north-up and heading-up alike (look-around, see [[minimap]]; the reference heading honours `map_use_movement_dir`). |
| `map_mirror_edges` | on | **Mirror map at edges**: past the image edge the map continues mirrored; off = the plate shows outside the image. |
| `map_plate_opacity` | 0 | The minimap's own plate behind the dimmed image (D62: none, the game shows through); the far edge of a tilted map fades into it. Independent of the global `plate_opacity` (the other modules). Overlay tab → Minimap ("Background opacity") and Map tab → Minimap → Image. |
| `map_shape` | `RoundedRect` | **Shape** (D75): rounded rectangle or circle (diameter = `map_width`). Overlay tab → Minimap. |
| `map_width`, `map_height` | 208, 136 | Frame size in 1080p design px (sliders 120-600), scaled like the other modules; the layout footprint. |
| `map_corner_radius` | 22 | Rounded rect only; clamped to half the shorter side. |
| `map_border_width`, `map_border_color`, `map_border_opacity` | 3 px, `[12,17,27]`, 0.88 | The outline, drawn inside the frame; width 0 = none. |
| `map_plate_color` | `[9,13,21]` | The plate's colour (its opacity is `map_plate_opacity`). |
| `map_layers` | `MapLayerConfig::hud()` | What the map draws besides the markers: `image` (on, 50 / 50 / 50 %), `roads` (on, by type, per-type colour / width / dash / casing), `pois` (on, 32 px, categories, `max_zoom_m` 3000, `near_only` off (D107) + `radius_m` 1000, `gates`), `race_lines` (current race only, 4 px, alpha 1.0, marks), `tilt` (on, `angle_deg` 40, `perspective_px` 200 at the pill's 136 px, `car_y` 0.85, `taper` on, `relief` on with hill shading 1.0 and the sedan: **3D** since D107). Every field `serde(default)`; edited on the Map tab's Minimap page (D63, moved D67). Follows the Dashboard's `minimap_layers` under `map_use_dashboard`. |
| `compass`, `zoom_driving_m`, `zoom_stopped_m` | on / 100 / 500 (D107) | Compass and the two zoom radii. |
| `coop_use_dashboard` | on | **Use Dashboard co-op settings**: the co-op fields below follow the Dashboard and their controls are hidden. |
| `coop_teammates` | on | Draw teammates (and their trails). |
| `coop_trails` | on | Trails behind each player, own included (the own one solo too, white). |
| `coop_trail_fade_secs`, `coop_trail_fade_m` | 10 s / 500 m | Trail fade (Dashboard: Co-Op tab "Tracer fade"). |
| `coop_waypoints` | on | Shared waypoints. |

**The two "use Dashboard settings" checkboxes.** One tick mirrors the Dashboard, separately
for the map view and for co-op. *Why:* the user wanted a single box that reuses all the
Dashboard map settings instead of setting everything twice, individually for the map part and
for the co-op part (so e.g. the map can mirror the Dashboard while the HUD's trails stay its
own). `map_use_dashboard` defaults off (the HUD's own map values) and `coop_use_dashboard` on (co-op follows the Dashboard). **One resolver:**
`OverlayConfig::effective(&AppConfig)` returns the config with the ticked group(s) replaced by
the Dashboard's values (`minimap_*`, `coop_trail_fade_*`; the Dashboard has no
teammate/waypoint/trail switches, so those become `true`). The listener builds the snapshot's
`cfg` from it (`listeners/worker.rs`), so the renderer reads one config and never branches on
the flags. The HUD's own fields are kept untouched underneath, so unticking restores them.

Defaults are the user's own tuned setup (see **Tuned defaults** below), not the HUD's behaviour
before these were settable. `map_mirror_edges` is on (the Dashboard's default; the old HUD
smeared the edge pixel instead, a side effect of the clamped texture). `map_use_movement_dir`
and `map_look_stick` are on. The target yaw is `map_target_yaw` in `hud/minimap.rs`.

**Mirror at edges.** The overlay texture now wraps with `MirroredRepeat` (always; was
`ClampToEdge`), so the fan mesh's UVs past 0..1 show the reflected map. With mirroring off the
pill polygon is clipped to the (rotated) image quad (`clip_convex`, Sutherland-Hodgman) and the
plate shows outside. *Why a clip instead of two texture modes:* switching the wrap mode would
mean re-uploading the 64 MiB image (the CPU copy is dropped after upload); clipping is a few
vertices per frame.

**Not ported:** *Render FPS limit* (the overlay draws on its own wake/frame pacing), *Image
quality / Reload / Rebuild* (the HUD uses the fixed q50 cache file; the two maps share the q50
file only when the Dashboard is at 50 %), *Advanced calibration* (the HUD already reads the
Dashboard's calibration; one source of truth), the F10 north-up hotkey, and the **on-map
player list** and its columns (a 208×136 pill has no room for a table; the names are on the
arrows already).

- The map image is `maprender::draw_base`: a triangle fan over the pill outline with per-vertex UVs
  from `Camera::unproject` + the calibration (affine when flat, so UV interpolation is exact; a
  24 x 24 subdivided plane when tilted), 0.5 px under the frame because meshes aren't feathered.
- The image is the overlay's own **4096² (q50) copy** with trilinear mipmaps, loaded by the
  `hud-map` helper thread (`MapLoader`) and uploaded on the overlay thread; the CPU copy is
  dropped right after upload. See [[minimap]] for the shared loader. Until it arrives the
  map draws over a plain backing. The season is re-checked every 60 s; a failed load (no FH6
  install to read the tiles from) resets the loader so that check retries it.
- *Why its own copy with mipmaps:* the 8192² map minified onto a small rotating pill
  shimmers without mips (the Dashboard map has none and aliases). ~85 MiB of VRAM.
- *Why no RAM cache:* the image lives on disk (`map_cache/<season>_q50.bin`) and in VRAM
  only, so no 64 MiB CPU copy lingers for the app's lifetime.

### Race block R1′ (`hud/race.rs`)

196×46: a position cap (no "P") and the current lap time with "LAP n" (`lap_number + 1`:
FH6 sends it 0-based, D21).

- **Hidden in free roam** (`race_position == 0`); the slot then counts as empty so stacked
  modules close the gap. *Why:* there's no race to show (the stock HUD shows nothing there
  either). Known risk: Rivals/time-attack might also report 0 — unverified.
- **Lap hold:** for 4 s after a lap completes it shows "LAST LAP" with `last_lap`, green if
  that lap set the best.
- **Place-change colour** (D15): green layer on the cap for a place gained, red for a place
  lost; in over 0.15 s, hold to 2.4 s, out by 3.0 s.
- **Lap delta chip** (optional): a small right-aligned pill, green when ahead of your best
  lap, red when behind, hidden during the lap hold. Our own design (the spec sheet has
  none). The delta comes from `listeners/lap_trace.rs` (below).

### Drift counter X1′ (`hud/drift.rs`)

Same size as R1′ and takes R1′'s slot while drifting is detected (D25/D27). Two styles
(`DriftStyle`):

- **Position + Gain** (default) — R1′'s position cap (same place-change colours) on the
  left; on the right the last interval's "+N", counting up from 0 when the window closes and
  holding until the next. A scoring dot left of the "+N" is amber for 1 s after the score
  last rose (`DRIFT_ACTIVE_SECS`); the window's progress bar runs underneath. There's no
  "DRIFT" label in this style (the user asked for it to go).
- **Total** — the spec sheet's X1′: "DRIFT" and the live dot in the cap (the "+N" chip
  replaces them while it shows), the event's total score on the right (counting up).

*Why Position + Gain is the default:* FH6's own drift score UI can't be hidden, so a second
total on screen is redundant (the user's words). Total stays as an option.

Options: style, **Gain chip interval** (1–10 s, default 5), **Progress bar** for the running
window. The slot is empty in drift mode when the drift counter is off, or when score and
best are both 0 (free roam after a drift event: `current_lap` drops to 0 and the classifier
stays in Drift, since flat windows are no evidence).

## Notifications (D26, `hud/notify.rs`, `listeners/notify.rs`)

Short pill messages on the HUD when a setting changes. *Why:* the user wants in-game
feedback when a hotkey flips something (the game covers the app window, so there is nowhere
else to see it).

**Events** (each has its own toggle):

| Message | Toggle (`OverlayConfig`) | Source |
|---|---|---|
| `Gearbox: ON / OFF` | `notif_gearbox_toggle` | G hotkey or the Gearbox tab |
| `Gearbox mode: <mode>` | `notif_gearbox_mode` | mode picker, or the automatic switch to Race in a race and back (the *effective* mode, `dsg_effective_mode`); silent while the gearbox is off |
| `Backfire: ON / OFF` | `notif_backfire` | Backfire hotkey or tab |
| `Calibration started` | `notif_calibration` | the level rule below (driving an uncalibrated car, once per episode), and at once on Clear RPM calibration **and** Clear gear map (hotkey / controller action / tab button) |
| `Shift at redline` (yellow dot, `NotifKind::Hint`) | `notif_calibration` | once per calibration cycle: the box is not calibrated (`!engaged`), gear 1's gear-map entry has data (`DsgListener::gear_redline_speeds[1] > 0`) and, after a reset, a gear-1 sample newer than the reset (`DsgListener::gear1_seq`); tells the user data was collected and now is the time to rev out and shift. Re-arms on every new cycle (see below) |
| `Calibration done: N rpm` | `notif_calibration` | the gearbox engaging (`DsgListener::engaged` false to true: first manual upshift or a restored profile) |

**Calibration started rule** (`Notifier::watch`, level not edge). Announced when the game is
running and not paused (`driving`: `!hud_paused(pkt, pause)` with the experimental flag and the house list, which
includes race-on, and a non-zero car ordinal; `worker.rs:driving_car`) and the car is not
calibrated (`!engaged`), **once per episode** (`Notifier::started_for` = the car it was told
for). A new episode starts on: a car change (different ordinal), the box becoming calibrated
(`engaged`). A reset (Clear RPM calibration or Clear gear map) is not part of the level rule:
`Notifier::calibration_reset` pushes the message **immediately** whatever the driving / paused
state and marks the current car's episode as told (`started_for`), so resuming the same car
does not repeat it. *Why (the old delay):* the reset used to defer to the next drive while
paused, Clear gear map said nothing, and after Clear RPM calibration the kept gear map made
`Shift at redline` fire in the same `watch` pass and overwrite `Calibration started` in the
shared pill, so it was never seen. The worker also polls the socket for 1 ms instead of the
200 ms idle wait while a message is waiting to be published, so it reaches the HUD without a
packet. So: the first car after starting the app announces once you leave the pause
menu (or at once if the app starts mid-drive); pausing and resuming the same car does not
repeat it; a car restored from a saved profile (already `engaged`) says nothing; the app
restarting says it again. *Why a level:* the old rule only fired on a car change (not the
first car) and on explicit resets, so an uncalibrated car you simply started driving got no
message. *Why not tied to the gearbox switch:* calibration (`dynamic_max_rpm`, `engaged`) runs
with the box off too and feeds the HUD's shift cue, the user's wording has no gearbox clause,
and the car-change message was never gated on it; the `notif_calibration` toggle is the
off-switch. Like the shift hint it is not announced retroactively when a toggle is switched
on mid-episode.

**Calibration sequence:** `Calibration started` (reset / level rule) then, after driving, `Shift at redline` (level
check in `Notifier::watch`) then `Calibration done` (`engaged` false to true). *Why gear 1's
entry is the signal:* calibration needs the first pull to redline, which in a normal pull is
gear 1; any sample needs >60 % of the detected redline, so the first non-zero entry is the first
moment there is something to shift on. *Why a level, not an edge, plus a sample counter:* Clear RPM
calibration keeps the gear map, so gear 1 already has data right after it; a bare level would fire at
once and hide `Calibration started`. `DsgListener::gear1_seq` counts gear-1 samples ever taken (never
reset); every `CalibrationStarted` push records the current value (`Notifier::hint_floor`) and the hint
needs `gear1_seq` to advance past it, i.e. the user actually drove (gear 1 pulled past 60 % of the
redline) after the reset. `Notifier::shift_hinted` makes it fire once; it clears when the box engages, when
gear 1's entry empties (car change, Clear gear map) and on every `Event::CalibrationStarted` push. The
first pass (baseline) counts as already told. It shares the `notif_calibration` toggle and is silent
when the toggle is off (and is not announced retroactively when switched on mid-cycle). Clear gear map
while the box is still calibrated gives only `Calibration started`: no uncalibrated stretch, so no hint
or Done.

**Hidden HUD.** Pills only draw while the HUD is visible (paused, game unfocused, Hide HUD), so a
reset done in the pause menu would expire unseen after 2.5 s. `Notifier::hold_unseen` (called every
worker pass with the snapshot's visibility) therefore keeps restarting the life of a **Calibration**
pill pushed while hidden until the HUD is visible, at most 30 s (`HOLD_MAX`) after the push; from the
first visible pass the normal 2.5 s TTL runs. *Why only Calibration and not a general "start TTL when
first shown":* the other pills answer a hotkey pressed in the running game (HUD up); a reset in the pause
menu is the case this fixes, and a delayed "Gearbox: ON" would be stale news. *Why a 30 s cap:* so Hide HUD
for ten minutes does not pop up an old message.

**Groups and replacement.** Every notification has a `NotifGroup` (`overlay/snapshot.rs`):
`Calibration` (Started, Shift at redline, Done), `Gearbox` (ON/OFF), `GearboxMode`,
`Backfire`. Pushing one while a pill of the same group is still showing (younger than
`TTL_SECS`) **replaces that pill in place** (`Notifier::push`): same `id`, so the stack order
and every other pill stay put; new text and dot colour; `created` restarts the 2.5 s life.
So Started, Shift, Done in quick succession is one pill that changes text, and ON then OFF is
one pill saying OFF. Different groups still stack. *Why:* rapid same-type messages (a few
presses of the toggle key, the calibration cycle) piled up as redundant pills; only the
latest state matters. *Why Gearbox and Gearbox mode are two groups:* "ON/OFF" and "mode:
Race" are different facts, and a mode change should not wipe the ON/OFF the user just saw.
An older pill that has already expired (but is still in the 4 s queue) is not reused; the
new one gets its own slot. *Look of a replacement:* just a text swap, no cross-fade, kept
smooth by `Notification::born`: the fade-in start, which the replacement keeps (or backdates by the
pill's current opacity if it was mid fade-out), so the pill neither blinks out nor re-fades
from zero. `alpha(since_born, since_update)` = fade-in from `born`, fade-out from `created`.
The HUD orders the stack by `id` (slot), not by `created`, since a replacement keeps its slot.

Not included: Hide HUD (the HUD, notifications with it, is hidden by that very key), dashboard
edit mode and Mini-Settings (app-window only).

**Transport.** Everything is detected on the **listener thread**: it already receives the
hotkeys and gets the UI's config every frame, so `Notifier::watch` just diffs
`dsg_enabled` / `backfire_enabled` / effective mode / `engaged` once per loop pass. *Why a
diff and not a hook per source:* UI-side toggles, the G key, profile loads and the automatic
race switch all produce one identical message exactly once, and there is no UI to listener
queue. Calibration *start* after a reset can't be diffed (a reset of an uncalibrated box
changes nothing), so the reset sites (hotkey, controller action, tab command: Clear RPM calibration and
Clear gear map) push it explicitly via `Notifier::calibration_reset`; the uncalibrated-car case is the level rule above. The `Notifier` queue (max 8, pruned after 4 s)
is copied into `HudSnapshot::notifications` (`Vec<Notification { id, group, text, kind,
created, born }>`, times on `hud_clock`); a new entry forces a publish even without a packet. Text is
translated when created. The first pass only records a baseline, so starting the app says
nothing. Nothing is queued while the overlay is off.

**Look.** A 38 px plate pill (Drive cluster plate colour and font), a status dot (green on /
done, red off, blue info, yellow hint: `col::AMBER`, the HUD's amber) and the text. Alive for `TTL_SECS` = 2.5 s, 0.15 s fade-in, 0.45 s
fade-out (both restart per replacement, see above); the newest 5 are drawn; the overlay's frame timer runs while any is alive. They
follow the HUD's global fade, so a hidden or paused HUD shows none.

**With either renderer (2026-12-02).** The notifications are drawn by the app's own code
(`hud::notify::draw`) whatever the **Renderer** is. With the **HTML Renderer** they are a last pass
over the theme's picture and over the minimap it placed (`Renderer::frame_notifications`, called at
the end of `WebHub::compose`, `overlay/web.rs`): same plate pill, anchor, scale, margin, plate
opacity, `notif_on` switch and fade as in the Internal HUD, hidden by the same visibility
(`snapshot.visible`: pause, menus, Hide HUD, focus-only). *Why:* the user said "Messages /
Notifications should still show from the internal HUD" while testing the HTML renderer: a message
like "Gearbox mode: Race" is about the app, not about the look of a theme, so it must appear with
every theme and without the theme author doing anything. *Why a pass of its own and not the
`theme_hud`:* the toast needs no eased state; `created` / `born` live in the snapshot, so the
Internal path and the theme path draw the same toast from the same data (a pixel test,
`overlay/notif_tests.rs`, pins that the Internal HUD and the pass give identical pixels). That is
also why a **fallback** (theme cannot be used, built-in HUD shown instead) and the switch back never
restart or double a running toast: only one path draws per frame, and the toast's age is not
state of either. (Only the global fade eases anew on a switch.) The theme still gets the same
messages as data (`hud.notifications`, `docs/themes/data.md`); a theme should not draw them again.
The Windows backend gets this for free, `WebHub::compose` is shared (the framebuffer it draws into
stays bound for the pass, as for the minimap).

**Position** (Overlay tab, Notifications card): a 3×3 anchor picker, `notif_cell`, default
centre; the edge margin is the Layout card's. **Stacking** (`hud::notify::stack_layout`,
pure and unit-tested per anchor; always one vertical column, never side by side):

- top row (incl. top-centre): grows down from the margin, newest on top, older below;
- bottom row: grows up from the margin, newest at the bottom, older above;
- left-centre / right-centre: top to bottom, newest on top, the block centred on the
  vertical middle;
- dead centre: starts at the vertical middle, grows downward, newest on top.

The master switch and per-event toggles are in **Mini-Settings → Overlay → Notifications**
(self-explanatory, no tooltips); the master switch is also the card's Enabled box on the
Overlay tab.

## Race vs drift detection (`listeners/hud.rs`)

FH6 has no drift field. In drift events it puts the **live drift score in `current_lap`**
and the **event high score in `best_lap`**, the fields that hold times in a race (D27; see
[[forza-fh6-packet-format]]). The mode is detected from how `current_lap` moves:

- A lap timer rises at the packet clock's rate: Δ`current_lap` ≈ Δ`timestamp_ms` / 1000.
  A score is flat between drifts, then rises far faster or jumps.
- `ModeClassifier` judges **0.5 s windows** by rate. Within **1 ± 0.15** → race evidence;
  any other rise → drift evidence. **A flat window is no evidence either way**: a score sits
  still between drifts, but so does a frozen timer (countdown, results screen), and free
  roam sends 0. Flat windows neither extend nor break a streak.
- **Hysteresis:** 3 drift windows in a row (1.5 s) to enter Drift, 2 race windows (1 s) to
  go back. *Why asymmetric:* a false Drift swaps the race block away mid-race, while a
  running timer is unambiguous.
- A gap over 0.25 s or a drop over 0.05 restarts the window (hitch, pause, lap wrap, score
  reset); a paused packet keeps the mode.
- The "+N" gain: `DriftWindow` takes the score difference over each back-to-back interval;
  a score drop restarts the window instead of producing a negative chip.
- **Status:** confirmed working well by the user in-game (2026-09-28).

## Lap delta (`listeners/lap_trace.rs`)

Records `(distance into lap, lap time)` per packet (~58 KB per 2-minute lap, capped at
10 min) and promotes a finished lap to "best" if it was recorded from its start and was
faster. Delta = current time − best time at the same distance, interpolated. Rewinds keep
the delta but stop that lap becoming best; a restart, lap skip, car change or drift mode
drops the best. *Why:* the old best may be for another track, and **no delta beats a wrong
delta**.

## Visibility

The listener computes a **target** (`HudSnapshot::visible`, `listeners/hud.rs:visible_target`):

```
visible = enabled && !hud_hidden && (!focus_only || game_focused)
          && a packet within 2 s && not paused for ≥ 0.3 s
```

- **Pause:** hides once the HUD's pause fact has lasted 0.3 s (rides out one-packet blips,
  still clears the screen promptly on the pause menu). Shows immediately again. The fact
  (`listeners/hud.rs:hud_paused`):

  ```
  is_race_on == 0 || engine_max_rpm <= 0 || yaw == pitch == roll == 0.0
  ```

  Plus, when **Setup → Network → "Experimental pause detection"** is on (`experimental_pause_detection`,
  default on, D103), `garage_paused(pkt, houses)` (also in `hud.rs`, pure, returns the house
  and the distance): the car is within **25 m (3D)** of a player-house marker
  (`PoiKind::House`, `GARAGE_RANGE_M`) **and** `hand_brake == 255` **and** `gear == 1`. Nothing
  else is checked (not attitude, not velocity). This replaced D29's rule (`|yaw|, |pitch|,
  |roll| < 0.01` + handbrake 255 + all linear velocity `< 0.01`).
  - *Why (user, 2026-10-10):* "Redo the pause check, to check wether the car is within a
    certain range of a house. The handbrake being at '255' and the gear being at '1'", and
    "25meter should be fine". Garage packets keep `is_race_on = 1` and a normal max rpm, so the
    other terms miss the garage; D29's attitude/velocity guess missed a rotated garage view and
    a car on the turntable, while the position of the car does not depend on either.
  - *Why 25 m, 3D:* the one captured sample (car at -3761.010 / 481.438 / -2952.392 in the
    garage of the house "Futurist", marker at -3770.1 / 481.0 / -2953.2) is **9.1 m** from its
    marker (the markers sit at garage height, so 2D and 3D agree); the 8 houses on the island
    are at least 1.7 km apart, so 25 m can match at most one house and leaves margin for other
    garages. Only `House` is used: `Estate` / `EstateEntrance` cluster 0.4 m apart and the
    `FastTravel` "player_house_*" markers sit 100 m below the garage.
  - *Where the houses come from:* the map layers' POIs (`maprender::store::layers()`, process-wide).
    The listener thread never calls that per packet: `listeners/houses.rs:HousePoller` asks at
    most once a second, only while the setting is on (so with it off nothing is loaded for this),
    copies the 8 `House`s only when the `PoiLayer` pointer changed, and keeps them in an
    `Arc<[House]>` (also published for the Debug tab, `houses::current()`). A `PauseRule { experimental,
    houses }` value is passed to every `hud_paused` caller (`HudTracker::on_packet` stores the
    result for the snapshot, the gearbox's drift classifier in `dsg.rs`, `worker.rs:driving_car`,
    the Debug tab) so they all agree.
  - *Fail closed:* no game install, map data still loading or no houses → empty list → the rule
    never fires, so the HUD cannot hide by mistake. The first ~70 ms after start-up (release)
    the garage is therefore not detected.
  - *Why no extra debounce:* a one-packet match is already ridden out by the HUD's 0.3 s pause
    delay, so `garage_paused` is stateless.
  - *Side effect:* parked on the handbrake in first gear within 25 m of a house (outside the
    garage, in front of the house) also reads as paused. Accepted by the user's rule.
  The same fact drives `paused_since`, `HudSnapshot::paused`, the drift/race classifier's
  pause handling and the drift window stop. HUD only; the gearbox and backfire keep their
  own `is_race_on` rules.
  - *Why max rpm 0, not current rpm:* FH6 sends 0 max rpm while paused or in menus, while the
    current rpm is legitimately 0 for an EV at a standstill (user-confirmed).
  - *Why zero orientation:* loading screens send yaw/pitch/roll all exactly 0
    (user-observed), while the pause menu keeps the car's real rotation. A driven car is
    never exactly 0 on all three axes, so an exact compare has no false positives.
- **No packets for 2 s** → hidden (same 2 s as the rest of the app's "connected").
- **Focus-only** (optional, `overlay.focus_only`): the checkbox lives in the Overlay tab's
  **General** card ("Only when game window is focused"); its tooltip says it uses the Window
  Detection method set in Setup. *Why here (supersedes the old D5 choice to keep it in
  Setup):* the user looked for it on the Overlay tab and didn't find it in Setup. Turning the overlay on enables the focus detector (an
  idle detector fails open, i.e. reports "focused").
- **Hide HUD hotkey** (default **J**, global scope, rebindable in either the Overlay tab or
  Setup → Hotkey; it is the one binding `hotkeys.bindings[HideHud]`). It toggles
  `hud_hidden` on the **listener thread** and is **ignored while the overlay is disabled**;
  enabling the overlay resets it to shown. The Overlay tab shows a warning hint while hidden.
  - *Why listener runtime state, not config:* a config field would be reverted by the UI's
    per-frame config push (the UI isn't even drawn while the game covers it), and a persisted
    hide would look broken after a restart.
  - Note: the key may also be an in-game binding; rebind or clear it (Backspace) if it clashes.
- **Fade:** our own 0.16 s linear fade on show/hide (`hud::anim::FADE_SECS`, per the
  mockup CSS); **Fade on show / hide** off = hard cut. Nothing compositor-specific (no
  Hyprland layer animations or blur, D17). Hyprland's own quick map fade was judged
  acceptable; a `no_anim` layer rule on namespace `forza-telemetry-hud` removes it.
- **A hidden HUD has no mapped surface.** When the fade-out finishes, the layer surface is
  **destroyed**, not left mapped and transparent. *Why:* while an overlay-layer surface is
  mapped on an output, Hyprland disables direct scanout and tearing there, and the user
  observed that it effectively turns VRR off (the game still displays fine). The EGL context,
  painter, fonts and map texture stay alive (surfaceless), so re-showing uploads nothing.
- *Why visibility is decided on the listener thread:* the UI frame loop stops while the game
  covers the window, i.e. the whole time you drive; the listener keeps running.

## Monitor detection (D18)

The overlay is one full-output surface on one monitor, chosen by the **Monitor Detection**
card:

- **Hyprland** (built in, default): `hyprctl activeworkspace`, parsing `… on monitor NAME:`
  from the first line (`focus::parse_hyprland_monitor`).
- **MangoWM** (built in; the default on a fresh config under MangoWM, via
  `config::monitor_method_for_desktop`): `mmsg get all-monitors` (one JSON line), the
  monitor whose own `"active"` flag is true (`focus::parse_mango_monitor`, parsed as JSON:
  every monitor nests `tags[]` objects with `is_active` keys). *Why `all-monitors`'
  `active` and not `focusing-client`'s `monitor`:* it names the focused output even when no
  window has focus, and is a plain flag instead of a field of a window that may not exist.
  A wrong or stale socket (`connect: No such file or directory`) is a failed query.
- **niri** (built in; the default on a fresh config under niri): `niri msg --json
  focused-output`, its `name` (`focus::parse_niri_output`). `null` (no focused output) or a
  missing `niri` / socket is a failed query. *Why `focused-output`:* niri has one focused
  output, and it is the game's while the game is the focused window (the only time this
  runs), so no window → workspace → output lookup is needed.
- **Custom command**: prints a monitor name (first non-blank line).
- **Fixed monitor**: a typed output name; empty = the first output. Its **Detect** button
  fills in the monitor the built-in method of the running desktop (Hyprland, MangoWM or niri)
  reports as focused (the one the app window is on when you click). A text field, not a list, since there's no output-list API on the UI side.

**Chained to focus detection:** Hyprland/MangoWM/niri/Custom are only queried while the Window Detection
method confirms FH6 is the focused window, since only then is the focused monitor the
game's. Monitor detection uses the **real** focus answer, not the fail-open one. When the
answer changes, the overlay recreates its surface on the new output (a layer surface can't
move). A failed query keeps the last known output. Runs on the focus poll thread
(`focus.rs:monitor_tick`), never the UI thread. *Why detect, not assume:* the user's words,
"It shouldn't just assume a monitor".

Status line under the card: green "Game on DP-1" / "HUD pinned to DP-1" (Fixed), **amber**
"Game window not focused, keeping DP-1" (third status-dot state), red on a failed query.

## Tuned defaults (the user's own setup)

Every `OverlayConfig` field defaults to the **user's live config**, not the original mockup
values, so a fresh install (or an old config lacking a key) starts as the user runs it.
*Why:* the user asked for their current settings to be the defaults wherever nothing is
configured yet, for the whole Overlay tab. Where it differs from the former default:

| Field | Default |
|---|---|
| `enabled` (master switch) | **on** (was off) |
| `focus_only` | on (was off) |
| `race_cell` (race / drift slot) | bottom-right (was top-left) |
| `margin_px` | 4 (was 44) |
| `rpm_label` | on (was off) |
| `zoom_driving_m` | 300 (was 500, 1500 before; D62: the HUD map's radius with the layers); 100 since D107 (stopped 500) |
| `map_plate_opacity` | 0 (new: no plate behind the dimmed map) |
| `map_use_movement_dir`, `map_look_stick` | on (were off) |
| `coop_use_dashboard` | on (was off) |
| `notif_gearbox_mode` | off (was on) |
| `notif_cell` | centre (was top-centre) |

All other fields (scale, plate opacity, fade, module toggles, Pill style, shift cues,
`zoom_stopped_m`, `map_north_up*`, drift counter, other notification toggles, ...) already
matched. **Not** taken from the user: the monitor settings (`monitor_method`, `monitor_cmd`,
`monitor_fixed` stay Hyprland / empty / empty: per-machine). The same pass changed the Hide HUD
default key to J and gave Clear gear map the default key F ([[hotkeys]]), and set the
controller default binding Toggle Gearbox = L3 ([[gamepad]]). The defaults live in
`OverlayConfig::default()` (`src/config.rs`), which is what serde's struct-level
`#[serde(default)]` fills missing keys from, so an older config gets them per field; a config
that already stores a value keeps it.

## Layout (D19, D22, D26, D28)

Three placeable modules — **Minimap**, **Drive cluster**, **Race / Drift** (one slot shared by
R1′ and X1′) — each in one cell of a **3×3 screen grid**; there's no free placement.
Cells are relative to the screen edges, so a layout survives a resolution change. Defaults:
map bottom-left, cluster bottom-centre, race/drift bottom-right.

Modules sharing a cell **stack vertically**, in the order Map → cluster → race/drift, from
the screen edge inward (`hud/layout.rs`):

- top row: top-down from the top margin (map highest);
- bottom row: bottom-up from the bottom margin (map lowest);
- middle row: the whole stack centred on the screen's vertical middle, map lowest, growing
  upward (the tab mockup's `column-reverse; justify-content:center`).

Horizontal alignment follows the column. **Edge margin** (`margin_px`, default 4, 0–200)
and **module spacing** (`gap_px`, default 12, 0–60) are user settings in 1080p design px,
scaled with the surface height and the HUD scale like the modules themselves (*Why:* a layout
then keeps its proportions across resolutions and scale). The gap default is the const
`hud::layout::GAP`; the margin default is `OverlayConfig::DEFAULT_MARGIN_PX` (4), which is
*not* the const `hud::layout::MARGIN` (44, the HUD's layout fallback): the defaults are the
user's tuned values (**Tuned defaults**), and the Layout card's Reset restores them.

## The Overlay tab (`src/ui/overlay_tab.rs`)

A settings page, registered after Dashboard (icon `OVERLAY`). **No live preview** and no
"show on monitor": the layout is a one-time setup (D24). It edits `config.overlay` (and the
shared Hide HUD binding);
`ForzaApp::sync_overlay` and the listener's per-frame config push apply every change to the
running HUD, so there's no Apply button.

**Two selectors (D112).** At the top, a three-segment control (`theme::segmented`, the Co-Op
tab's transport control, in a `WELL` frame, `page_selector_with`): **General** | **Notifications**
| **Renderer**. The **Renderer** page starts with one bordered box: two large choices side by side,
**Built-in HUD** and **HTML theme** (the one in use highlighted, with an "In use" / "Not in use"
badge; a click sets `overlay.renderer`, see "The Renderer page"), and directly below them, inside
the same box, a second full-width selector with the pages of the renderer in use only. Below the
box the selected page's cards.

| Selector | Pages | Cards |
|---|---|---|
| top | **General** | General, Monitor Detection (three columns from 1100 px, otherwise two) |
| top | **Notifications** | Notifications, with one faint line: drawn by the app with either renderer, on top of the built-in HUD or of the theme |
| top | **Renderer** | the box, then the page below |
| Built-in HUD in use | **Layout** | Layout (the 3×3 grid, Edge margin, Module spacing, Reset layout) |
| | **Minimap** | Minimap frame (D75: shape, size, corner radius, outline, background, Reset frame) + Minimap rendering (D110: the essential map settings, "Advanced settings…") |
| | **Drive cluster** | Drive Cluster |
| | **Race / Drift** | Race Block, Drift Counter |
| HTML theme in use | **Theme** | Theme (picker, network switch, status, themes folder) left, Test mode right, Theme settings full width below both |
| | **System** | Chromium runtime |

- *Why grouped by renderer (D112), the user's reasons, said 2026-12-02:* "we'll have to rebuild the
  overlay Tab in a way, that makes it more easily understandable. Right now, the internal settings
  are really highlighted, even when the HTML Renderer is selected." With a theme drawing the HUD
  the Minimap, Drive cluster, Race / Drift and Layout pages do nothing, yet they were six equal
  segments next to the theme page, and the renderer choice itself hid on the last one. Their
  structure: "a triple selection at the top with: General, Notifications, Renderer. Then below
  Renderer, the selection for Built-in and HTML theme"; "CHROMIUM RUNTIME should be put under a
  System tab"; the second selector full width inside one box with the choices. **Decision:** a
  click on a choice switches the renderer in use *and* shows its settings; there is no browsing
  of the unused renderer's settings (what is not in use is not shown). *Before D112* the tab was
  one six-segment selector (General, Minimap, Drive cluster, Race / Drift, Notifications, Theme)
  with one tab per HUD module; D63 had put one tab per module because the user asked for "a
  multi-selector ... used as tabs so the user can configure the individual modules on one page".
  (D63 also put all the map settings here; **D67 moved them to the [Map tab](map-tab.md)**:
  "Instead of having the settings for the minimap and the dashboard map in the overlay, we should
  ... create a new [tab] that is only used for configuring those two maps." What stays here is the
  HUD itself, including the Minimap module's on/off, its cell in the Layout card and, since D75,
  its frame.)
- **The Test mode card sits on the Theme page (D112 follow-up, 2026-12-02).** The second selector
  of an HTML theme was Theme | Test mode | System, and the right half of the Theme page was
  empty next to the Theme card. *Why:* picking a theme and trying it belong together (you pick,
  press Start test mode, look), and the empty half was wasted. The user asked how to fill the space
  and agreed to this. The Test mode page is gone, the selector is **Theme | System**; the card is
  unchanged (same title, same controls). A saved page `test` (in the object's `html`, or as an old
  flat string) loads as Theme (`HtmlPage` and `OldOverlayPage` alias, tested by
  `a_saved_test_mode_page_loads_as_the_theme_page`).
- **Renderer names.** The UI says **Built-in HUD** and **HTML theme** (it said Internal and HTML
  Renderer); the config values stay `Internal` / `Html` (`OverlayRenderer`), so saved configs and
  presets are untouched.
- **Remembered across restarts** in the top-level config key `overlay_page`
  (`config::OverlayNav`: the top page, and the page of each renderer's second selector, so
  switching the renderer and back returns to the page you were on; an object `{"page", "builtin",
  "html"}`). It is in `config::EXPORT_EXCLUDE`: where the user last looked is not a setting, so it
  must not travel in presets or profile exports, and keeping it out of the `overlay` object
  keeps `overlay` purely the HUD's settings. `AppConfig::load_profile` keeps the current value
  across a profile switch for the same reason. Switching any page (either selector, or the
  renderer) drops the layout grid's chip selection. **Old saved values still load**: the flat
  string of the six-page selector maps `general` and the older `dashboard_map` (that page moved,
  D67) to General, `notifications` to Notifications, `minimap` / `cluster` / `race` to Renderer
  with that built-in page, `theme` to Renderer on Theme (`OverlayNavRepr`, tested by
  `old_overlay_page_values_load_into_the_new_structure`). A saved sub-page always belongs to its
  renderer (two enums, `BuiltinPage` and `HtmlPage`), so the renderer in use never shows a page
  of the other: it shows its own remembered one, the first page by default.
- **Where other code opens a page:** nothing outside the tab links to a specific Overlay page
  (`OverlayPage` is read by `overlay_tab` and `config` only; the Minimap rendering card's
  button goes to the Map tab; the "Overlay tab, Renderer, System" texts in the helper's error
  reasons are only words).
- **One row or two:** both selectors break into two rows when the longest label (German
  "Benachrichtigungen" in the top one, "Rennen / Drift" in the four-page one) doesn't fit its
  segment, so labels never run into each other at the window minimum (`page_selector_with`,
  generic over the page enum; the Map tab's settings use it too).

### Map settings

Moved to the **Map tab** (D67): the Minimap and Dashboard map pages and the `layers_ui` cards
(Image, Roads, Points of interest, Race lines, View mode) are described in
[map-tab.md](map-tab.md). The HUD minimap's own options (`overlay.map_*`, `map_layers`,
`map_use_dashboard`, `map_plate_opacity`) are unchanged and still stored in the `overlay` key.

**Minimap rendering card (D110)** (`overlay_tab::minimap_rendering_card`, under *Minimap frame* on
the Minimap page): a handful of map settings for a new user, in this order: **View mode**
(Flat / Tilted / 3D, `maprender::ui::view_mode_control`, the same control as the Map tab's card
including the Windows 3D opt-in checkbox and the "3D not available" line), **Zoom when driving /
stopped** (`zoom_rows`), **Lock map north-up**, **Satellite image** + **Opacity**, **Show roads**,
**Show race lines**, **Show points of interest**, then **Co-Op**: **Show co-op teammates** and
**Show trails**, and the **Advanced settings…** button (opens Map tab → Minimap). Every control edits
the *same field* as its Map-tab twin (`overlay.map_layers`, `overlay.map_*`, `overlay.coop_*`), so
there is no sync code. *Show race lines* is a plain on/off over `RaceCfg::mode` (no bool exists):
off = `Off`, on = the mode that was on before it was switched off (egui temp memory, this session),
else the default (`Current`; `race_lines_toggle`). A plain `theme::card`, not `module_card`: the
module's on/off is the frame card's; the card is greyed with the overlay or the module off.

- **Follow flags.** *Use Dashboard map settings* / *Use Dashboard co-op settings* are **not** here
  (they stay on the Map tab). While the first is on, the map rows are greyed and show what the minimap
  really draws (the Dashboard's layers and view, as `map_tab::minimap_page` does) under a faint
  "The map follows the Dashboard map's settings." line; the Co-Op rows likewise show "everything on"
  while *Use Dashboard co-op settings* is on (`OverlayConfig::effective`).
- *Why (D110):* new users only need a handful of map settings on the HUD page; wading through the Map
  tab's full set (road widths, per-category POIs, 3D relief, co-op fades) to turn roads off or zoom
  out was too much. The full set stays on Map tab → Minimap, which the button opens.

### Other cards

- **General:** Enable overlay, the status line (off / starting / running / disabled reason /
  stopped), the Hide HUD binding row, scale (50-200 %), plate opacity (scales plate, halo
  disc and cap), fade, and **Only when game window is focused** (tooltip points to Setup → Window Detection). There's no "hide when
  paused" option: that's automatic. **Scale, plate opacity and fade stay on General although they are about the HUD:** all three also reach an HTML theme, but only through what the app draws itself (`WebHub::compose`): the fade covers the theme's picture, its minimap and the notifications; scale and plate opacity are read by the notifications only (`Renderer::frame_notifications`), a theme sizes and colours its own parts. So none is "built-in only", and each tooltip says what it reaches with a theme (D112).
- **Layout** (Renderer → Built-in HUD → Layout): one shared 3×3 grid; drag a module chip onto a cell, or select one and click a
  cell / use the arrow keys; **Reset layout**. The selection drops after a cell-click move,
  on a press outside the grid, on Esc and on any page switch of the tab (`clear_layout_selection`), so
  stray arrow keys can't move a chip while you're elsewhere; arrow-key moves keep it so you
  can keep stepping. Under the grid: **Edge margin** and **Module spacing** sliders (px at
  1080p); Reset layout resets them too. Chip stacking in the grid reuses
  `hud::layout::layout`, always with the default margin/gap (the grid shows cell and stacking
  order, not spacing; a 0 gap would break its scale trick). A module name wider than its chip
  (narrow window) is cut with "…". The drag-and-drop is hand-rolled because egui's `dnd_drop_zone`
  sizes to its content.
- **Notifications:** Enabled box + the anchor picker (see Notifications), on the Notifications page with one faint line saying the app draws them with either renderer (D111: also on top of a theme).
- **Drive Cluster / Race Block / Drift Counter:** a module on/off toggle plus the
  options listed under Widgets. No style thumbnails (D24).
- **Rebinding:** the Hide HUD button arms the shared `ForzaApp::capture_rebind` (Esc cancels,
  Backspace clears to "Not set"); see [[hotkeys]].

### The Renderer page (`src/ui/overlay_tab.rs`, `src/ui/theme_page.rs`)

The user's entry point to HTML themes ([`themes.md`](themes.md), `docs/themes/`) and, since D112, the
home of everything the built-in HUD draws as well. At its top one **box** (`renderer_box`): the two
choices, and under them the second selector with the pages of the renderer in use only (the table
under "The Overlay tab"). Below the box the selected page's cards, in the page's usual columns
(`overlay_tab::cards_page`) for the built-in pages. The HTML theme's pages (`ThemePage::show`) are
always **two columns**, at every width (they used to get a third from 1100 px), with the page's
card in the left one: **Theme** = the Theme card left and the Test mode card right, and the
**Theme settings** card full width below both (below); **System** = the Chromium runtime card.
*Why two columns:* each page has at most two short cards, a third column would stay
empty; the user asked to put the runtime "under a System tab" (D112). On a system without an HTML
renderer (neither Linux nor Windows) the HTML choice is greyed out with the sentence "The in-game
overlay needs Linux (Wayland or X11) or Windows." as its subline and only the built-in pages
exist. `ThemePage` (a field of `ForzaApp`) holds UI state only; what the controls write is
`overlay.renderer`, `overlay.theme` and `theme_network`, which the running overlay follows like any
other setting (no Apply button).

| Control | Writes / does |
|---|---|
| **Built-in HUD / HTML theme** choice (D10, D112), in the box | `overlay.renderer` (`Internal`, the default, or `Html`; the config values keep their names). Exactly two options, no combined mode. Two selectable cards side by side, each half the width and both the height of the taller one (custom drawn, `overlay_tab::choice_cards`: hover wash, hand cursor, focus ring, Tab / Space / Enter), the one in use with the accent border and fill and an **In use** badge, the other **Not in use**. Sublines: "Minimap, Drive cluster, Race / Drift, placed in a grid" and "A theme draws the HUD: <name> <version>" (read from the theme list by `ThemePage::theme_label`, which lists the folder without installing anything; "<id> (not installed)" when the folder is gone, "No theme is selected." when the id is empty). A click goes through **one** function, `ThemePage::choose_renderer`: it sets `overlay.renderer` and, choosing the HTML theme with a runtime that is not `Ready`, starts the runtime download (below); choosing what is already in use does nothing. **With the HTML theme no built-in HUD module is drawn**, except the minimap a theme asks for with `forza.minimap` (D10, and the built-in **notifications**, drawn on top of everything, see Notifications, [`themes.md`](themes.md) "The minimap for themes"). The theme's minimap choice (rectangle, shape, layers, view) is applied to an in-memory copy of the overlay config and is **never saved** to the user's settings. `render::Renderer` keeps a second `Hud` (`theme_hud`) and `CoopLayer` (`theme_layer`) for that minimap, apart from the built-in path's `hud` / `layer`, so the eased view and trails of the one never leak into the other (only the map image, icons and 3D objects are shared). *Why a click switches the renderer **and** shows its settings, with no browsing of the unused one's:* the user's decision (D112): the settings of the renderer not in use are noise, which was the complaint. |
| **Status line** (Theme card) | One sentence (plus the sandbox line below it) from three sources: the runtime ("downloading ... the built-in HUD is shown meanwhile", "not installed ... shown instead"), the overlay switch, and `ThemeState` from `OverlayHandle::theme_status()` (`Off` = "The theme starts when the game sends data.", `Starting` = "The theme is starting…", running, or "The theme can't be used: <reason>. The built-in HUD is shown instead."; the reason is the supervisor's English text). *Why `Off` says that:* the overlay thread follows the settings (and starts the helper) only once a telemetry packet has made a snapshot, so with the HTML theme chosen and the runtime ready the state stays `Off` until the game sends data; "starting" would be untrue for as long as the game is not running. No new state was needed: `Starting` means a helper is wanted and (being) started. On Windows the Theme card starts with one line saying HTML themes are experimental and untested there (I19, D17). |
| **Theme** picker (a combo box) | `overlay.theme`. Lists `htmltheme::list()` with name, version and author; a theme whose `theme.json` is invalid is greyed, cannot be chosen, and its error is its hover text and shown when it is the stored choice. The list is read again when Renderer → Theme is opened (no frame of it the frame before; `ThemePage::on_open`, called by `ThemePage::show`) and by **Refresh**; no file watching. When nothing is installed the three embedded themes, `example`, `example-minimap` and `example-data`, are installed on the first visit of one of them (`install_example()`; an installed copy is never overwritten by a visit, because the install only runs on an empty list): *why this and not a button:* it is tiny, embedded in the app, and a picker that is empty on a fresh install is a dead end. |
| **Allow network access** (D15), directly below the picker | adds / removes the selected theme's id in `theme_network`, off by default. Explained by the switch's hover tooltip (not a line under it, so the card stays short): while off the theme can only load its own files; when on it can contact the internet and sees the game data, including co-op player names. The overlay thread gets the permission already resolved for the current theme and the supervisor's `Want` includes it, so **changing it restarts the theme** by itself. *Why per theme, right under the picker:* the user's words, "the user select a theme and then right below is a theme-specific switch for it"; a theme is someone else's JavaScript. |
| **Theme settings** card (D5, D13), full width below the Theme card | The selected theme's own settings page (`pages.settings`), drawn by the Chromium helper and shown as a picture with mouse, scroll and typing forwarded to it (`ui/settings_view.rs`, design in [`themes.md`](themes.md) section 7, "The settings page in the Theme page"). A change is saved by the theme's settings store and reaches the running overlay at once. It works without the game, and its helper does not depend on the renderer in use. The helper starts when the card is first drawn and stops 1.5 s after it is not drawn any more (other tab or page, the built-in HUD chosen, other theme); the rule lives in `SettingsView` and does not care how deep the card is nested. States: no settings page / helper missing / runtime missing / downloading / starting / running / failed with **Retry** / the page tried to reach the internet. Under the picture one hint line: "Click the page to use it with mouse and keyboard." or, while it has the keys, "Typing goes to the page. Press Esc or click outside it to use the app's keys again." *Why full width and not in the left column below the Theme card:* a settings page wants room (the left column is 330 px at the window minimum, and the right column would stay empty below a tall card); the page's own layout adapts to its width (the example has two columns of settings from 900 px and one below, its labels go above the controls under 340 px). The page is the width of the card and **as high as its own content** (the page reports its height; 120 px at least, 70 % of the window and at least 240 px at most, beyond which it scrolls inside the card), so a short page leaves no empty area and the whole card fits the window; it starts at 360 px and settles within about a tenth of a second. *Why:* a fixed share of the window left part of the card empty for a short page and pushed its lower end below the window. **The wheel** over the page scrolls the page while it can scroll that way and the tab otherwise (page not scrollable, or at its top / bottom), so the full-width card is never a dead zone for the tab's scrolling. Details and rules: [`themes.md`](themes.md) "Height and wheel (row 288)". |
| **Install theme…** / **Install from folder…** (D113) | First two buttons of the Theme card's button row. **Install theme…** opens the system's file dialog for a `.zip`, **Install from folder…** one for a folder (a native dialog picks files or folders, not both, hence two buttons). The pick goes to `htmltheme::install` (the same checks as `--install-theme`; nothing is weakened or duplicated). On success the list is read again, the new theme is selected (`overlay.theme`; `theme_network` is not touched, so its network access stays off) and one green line says **Installed: <name> <version>**, or **Updated: …** when a theme with that id was replaced (`Installed::replaced`; same as the command line: the old install is swapped for the new one, saved theme settings are kept, a refused new one leaves the old as it was; no confirmation dialog). A refusal shows **The theme could not be installed: <reason>** in the DANGER colour and changes no setting. The line stays until the next install or until the Theme page is opened again. A `.zip` or folder **dropped on the window** while the Theme page is shown installs the same way (first dropped entry with a path): works on X11 and Windows; **winit 0.30 has no file drop on Wayland** (`DroppedFile` exists only in its X11, Windows and macOS backends), so under a native Wayland session nothing arrives and the buttons are the way. The hint under the row says only "Only install themes from people you trust." (a theme is someone else's JavaScript; drops are not mentioned because on Wayland they do not work). *Non-blocking rule:* a file dialog and the copy of a big zip both block, so `ThemePage::start_add` does the dialog and the install on a thread of its own (`theme-add`) and the result comes back over a channel that `ThemePage::show` polls (`poll_add`); the thread requests a repaint when it is done. While it runs both buttons are off (so a second dialog can't open) and a spinner with "Installing a theme…" shows. If the thread dies without a result (a panic in the dialog library) the buttons come back with "The file dialog stopped unexpectedly."; closing the dialog with no pick does nothing. If no portal is installed the dialog never appears and nothing happens (rfd's blocking API reports a closed dialog and a missing portal alike). *Why a GUI install (D113, 2026-12-02), replacing D14's "no file dialog":* the user asked for it ("There should also be a way of installing new themes in the GUI"); D14 had left the app without any file dialog to avoid a dependency, copying into the folder or the command line was the way. *Why rfd with the XDG desktop portal backend:* it is the one new dependency (`rfd` 0.18, `default-features = false, features = ["xdg-portal"]`); on Linux it talks to the desktop's portal over libdbus loaded at run time (zenity as its fallback), so there is no GTK at build or run time, and the dialog is the user's own desktop's (GTK or KDE look). On Windows it is the system dialog. The `wayland` feature (it only exports the app window as the dialog's parent) is left out: the dialog then has no parent window, which costs nothing here. The wlroots portal does not implement the file chooser, so on Sway or Hyprland the user needs `xdg-desktop-portal-gtk` or `-kde` installed (or zenity). Tested by `an_installed_path_is_listed_and_selected_and_a_broken_one_is_refused` (the path-to-outcome step, no dialog); the dialog itself is not unit-tested. Checked once by hand (2026-12-02) in a headless sway with its own session bus and `xdg-desktop-portal-gtk`: the file chooser opened with the title "Install a theme" and the ".zip" filter while `ThemePage::poll_add` kept returning at once; picking a file in it (no input device in that session) and the Wayland drop are not checked. libdbus exits the whole process if the session bus goes away while a dialog is open (its default), which only happens at logout. |
| **Open themes folder** | `htmltheme::themes_dir()` in the system file manager (`map_data::open_folder`, created if missing), for installing by hand: copy the folder there (or into a subfolder of it, D114), then **Refresh**. |
| **Chromium runtime** card | On the **System** page: the runtime and the helper, see below. |
| **Test mode** card | On the **Theme** page, right of the Theme card (it was a page of its own until the D112 follow-up of 2026-12-02): scenario drop-down (All, Free roam, Race, Drift, Pause) and **Start test mode** / **Stop test mode**, see below. |

**The runtime download (D9, D23).** Nothing is downloaded until a theme is switched on, so the app
stays small for people who never use themes (the `cloudflared` pattern). Choosing the HTML theme with
a runtime that `runtime::status()` does not call `Ready` (missing, `Partial`, `WrongVersion`)
starts `runtime::install` on a thread of its own (`runtime-install`); the card shows the phase
(Downloading the runtime / Checking the download / Unpacking / Making it smaller), a progress bar
with the percent (and MB while downloading), and **Cancel**. The size is said before it starts:
about 340 MB download, about 320 MB on disk. The last `Progress` lives in a `Mutex` the UI reads
each frame; the thread asks for a repaint with each report (at most about ten a second). On success
the card says the runtime is installed, says so when `Installed.stripped` is false (no `strip` tool:
the runtime takes about 1.5 GB), and lists `runtime::missing_system_libs` (run on the same thread,
off the UI thread) as "These system libraries are missing: ...". On failure the error is shown
(`error_text`: the sentence translated, the variable parts inserted) with **Retry**; a cancel is a
quiet "The download was cancelled." with the download button again. (A cancel while unpacking keeps the verified archive, so the next try skips the download; a cancel while downloading deletes it: `runtime.rs` design.) **Remove runtime** (System page) is offered
while no test window runs (it uses the runtime), behind the app's inline confirm
(question, red Remove, Cancel). It is there while the HTML theme is in use, the only time the System page exists, and removing the runtime then leaves the choice on HTML theme: the gate below makes the overlay draw the built-in HUD by itself, and the page says the runtime is not installed. *Why not "only while the built-in HUD is in use" as before D112:* the System page is hidden then, so the button could never be reached. With `FORZA_WEB_RUNTIME` set the card says the runtime comes from
that variable and offers no download; when `host::find_helper` fails it says the helper `forza-web`
was not found and that it ships next to the app (there is nothing to download for it).

**Reasons are in the UI's language.** Every reason the app itself builds for the Renderer pages and
the settings card goes through `tr()` with a German value, the variable parts inserted with
`.replace("{name}", ...)` as the install errors do: `host::find_helper` / `find_runtime` and their
reasons, the fallback reasons (`give_up`: page missing, page did not load, "N starts in a row
failed", "the helper stopped", no `ready` in time), the settings card's `PageState::Failed` texts
(`page.rs`), the theme store's `no theme with the id ...` and the `theme.json` errors in the picker
(`manifest.rs`), and the reasons of the example install. *Why app-side only:* what Chromium or the
helper says (`net::ERR_...`, the helper's `sandbox_why`, which is free text and not a stable kind the
app could map) arrives as text in English and is shown as it came, after a translated sentence. The
CLI prints the same texts (`--screenshot`, `--test-overlay`, `--install-theme`), in the app's
language. The Renderer pages' test pictures build their reasons and the author line with the same
functions as the real code (`host::helper_not_found`, `host::page_load_failed`,
`page::page_status_reason`, `detail`), so the German snapshots show what a user sees.

*Why the built-in HUD keeps working, and how a runtime is never half-used:* the helper start
(`host::find_runtime`) takes the default folder only when `runtime::status()` is `Ready`, the same rule
the CLI modes use, but the app also gates the renderer itself so the built-in HUD keeps drawing while
an install runs. `ForzaApp::update` therefore
hands the listener (and so the overlay) `renderer = Internal` instead of `Html` for as long as
`ThemePage::html_allowed()` is false: the runtime is not `Ready` (re-read every 2 s and after an
install or removal) or an install runs. The UI's own setting is restored right after the push, so
the page still shows what the user chose. The moment the install ends the overlay's `want` changes
from Internal to Html, the supervisor starts the helper, and the theme appears **without an app
restart** (the supervisor never retries a given-up `want`, so a stop and start from `app.rs` was not
needed). The gate is off in the test mode (`testmode::active()`; its own start checks the helper and
runtime) and for a runtime named by `FORZA_WEB_RUNTIME`.

**The test mode switch (D16).** Test mode is a process-wide, read-only-config mode chosen at start
(`--test-overlay`, `testmode::start`), so the running app cannot flip into it. The button therefore
**starts a second instance** of the app: `current_exe() --test-overlay <theme id> --scenario <name>`,
tracked as a `Child`. *Why a second process and not a switch inside this one:* the session is a
`OnceLock` that the config guard, the worker, the UDP start and the overlay read once at startup; a
second instance leaves the user's real session (UDP port, config, overlay) alone, and it is exactly
the thing a theme author runs from a terminal. It binds no UDP port and writes no config (read-only
guard), so it cannot fight the running app. The card shows "Test mode is running." with **Stop test
mode** (SIGTERM, which the test mode answers by cleaning up; killed after 4 s if it ignores it), the
child is reaped each frame, a non-zero exit shows one error line, and `ThemePage::shutdown` (from
`on_exit`) stops it with the app. The button needs an installed valid theme, the helper and a
`Ready` runtime. It starts the theme by **id**, so the file-change reload of test mode (path themes
only) does not apply; run `--test-overlay <folder>` for that. The second window is a normal app
window titled "theme test mode"; the overlay it shows is the second instance's own.

**The sandbox line (D24).** Under the status line, only while the theme runs
(`ThemeState::Running { no_sandbox }`) and only when Chromium's sandbox is **off** for the helper,
one amber line: "This theme runs without Chromium's sandbox on this system:" plus the helper's own
reason text (English, capped and cleaned by `host.rs`, shown untranslated like the supervisor's
fallback reasons). With the sandbox on nothing is shown. *Why nothing:* a calm page; the
normal case needs no word, and the unusual one is the one the user may want to act on. *Why carried
in `ThemeState::Running` and not a second shared handle:* `ThemeStatus` is already read by the UI
each frame; the kind is known (`ready`) before the first picture, which is when `Running` is set, so
no extra plumbing through `OverlayOptions` and `WebHub::new` was needed.

**Two HUDs while the test window runs.** The test window (second instance) draws its own overlay,
while this instance's overlay can still be drawing too. While the test runs and `overlay.enabled`
is on, the Test mode card adds one calm hint: the test window draws its own overlay on top of this
one; switch the overlay off on the General page to see only the test. *Why a hint and not
switching this overlay off meanwhile:* a temporary in-memory override has to be restored on every
way the test can end (Stop, crash, the child killed, the app closing) and a missed one would leave
the user's overlay off; a hint can't leave anything behind.

**Layout, tests.** The cards are the usual `theme::card` / `control_row` rows in `theme::columns`
panes; texts wrap, buttons sit in wrapping rows, the progress bar takes the card width. The test
`ui::theme_page::tests::renderer_pages_stay_inside_their_panes_in_both_languages` renders eleven
states (the settings card in its own states with a stand-in for the helper: `SettingsView::fake`, a
placeholder picture; plus a theme without a page and the network hint: built-in HUD in use; runtime
and helper missing after a failed checksum; downloading; installed with a fallback, no `strip` and
missing libraries; running with a test window and network on; running without Chromium's sandbox
with a test window and the overlay on; waiting for the first packet; starting; Windows' experimental
line) on each of the two pages (Theme: the box, the Theme card, the Test mode card and the settings card;
System: the box and one card) at 700, 1000, 1100 and 1235 px in English and German and checks
that every text fits its pane, no card overlaps another and drawing changes no setting; with
`FORZA_UI_SNAPSHOT_DIR=<dir>` it writes the pictures. `overlay_tab::tests::renderer_page_with_the_built_in_hud_stays_inside_its_panes`
does the same for the four built-in pages and also checks that the two choices are equally high and
equally wide. `html_is_allowed_only_on_a_complete_runtime` covers the gate,
`choosing_the_renderer_sets_it` the choice.

**Dev override for the download:** `FORZA_WEB_RUNTIME_DEV=1` together with
`FORZA_WEB_RUNTIME_URL=http://127.0.0.1:PORT/<archive>.tar.bz2` makes `runtime::install` fetch from
that URL (plain `http`) instead of the official server and print one stderr line saying so; the
pinned checksum, size and file list stay in force, so a wrong archive is refused as usual. Without
the DEV flag the URL is ignored (`the_url_override_needs_the_dev_flag`). It exists so the Theme
page can be tried against a local server (`python3 -m http.server`) without 340 MB of traffic.

Overlay settings travel with profiles/presets as one `overlay` key (KeyGroup **Overlay → HUD
Overlay**, appended last so existing group indices don't shift). The Hide HUD binding lives in
`hotkeys`; the Dashboard map's settings are in the **Mini-settings** group (`minimap_layers`,
`minimap_*`).

Tests (`ui::test_render`, see the styling guide): every tab (the Renderer pages too) renders inside its panes at 700,
1000, 1100 and 1235 px and the selector at the window minimum in English and German. (The map
pages' tests moved with them to `ui/map_tab.rs`.)

## Architecture

### Threads

- **overlay** (`overlay/wayland.rs:run`) — its own Wayland connection, a **calloop** event
  loop, sctk layer shell, glutin EGL (`overlay/gl.rs`), its own `egui::Context` and an
  `egui_glow::Painter` (`overlay/render.rs`). One per enabled overlay. With the opt-in X11
  backend the thread body is `overlay/x11.rs:run` instead: same channels and contract, an
  xcb connection (x11rb) whose fd is a calloop source, same `Renderer` and `Gl`.
  - *Why in-process, not a separate binary:* `network.rs` binds the FH6 UDP port without
    `SO_REUSEPORT` and nothing forwards packets, so a second process couldn't receive them.
  - *Why its own thread:* the eframe frame loop stops while the game covers the window; the
    overlay must keep drawing exactly then.
- **overlay-start** — `OverlayHandle::spawn` blocks for up to 5 s (connect, roundtrip, EGL
  init), so `ForzaApp::start_overlay` runs it on this helper and `sync_overlay_thread` polls
  the result each frame. Failures aren't retried until the next off → on, so a missing
  layer-shell costs one probe, not one per frame.
- **overlay-drop** — dropping an `OverlayHandle` sends Shutdown and joins, which waits for the
  current frame; `drop_overlay_async` does it here so the UI never stalls.
- **hud-map** — `hud::minimap::MapLoader` loads the season map (from the install's level-2 tiles, ~60 ms cold, ~35 ms warm) off
  the render thread; the upload happens on the overlay thread.
- Monitor detection runs on the existing **focus** poll thread; the snapshot is built on the
  existing **listener** thread.

### Data flow

```
listener thread (worker.rs)                         overlay thread (wayland.rs)
  HudTracker::on_packet(pkt)  ─┐
  HudTracker::snapshot(...)    ├─ HudSink::publish ─► SnapshotSlot (Arc<Mutex<Option<HudSnapshot>>>)
                               └─ wake() ── calloop ping ──► follow_snapshot → maybe_render
coop.rs CoopReader ───────── remote_players() each HUD frame ──► M2′ teammates, trails
focus thread ── OverlayCmd::SetOutput(name) over a calloop channel ──► recreate surface
```

- `HudSnapshot` (`overlay/snapshot.rs`) carries the packet plus derived values: visibility
  target, redline/shift rpm, race/drift mode, lap delta, drift info, event timestamps (place
  change, lap completed, gear change, pause), `Arc<OverlayConfig>`, speed unit, the
  drive-mode letter and the map calibration. It's platform-neutral, since the listener
  compiles on Windows too.
- **Latest wins:** the listener `lock`s and overwrites; the overlay `try_lock`s and clones,
  keeping its previous copy on a miss (the same pattern as the listener ↔ UI mailboxes).
- The listener publishes on **every packet**, and on any change of the visibility target
  without one (pause timeout, packets stopping, focus, Hide HUD; checked each 200 ms idle
  poll). Attaching a sink forces one publish.
- All event times are seconds on `hud_clock()`, one process-wide monotonic clock shared by
  the listener (stamps) and the overlay (animation "now"), so tests and the PNG harness can
  pin time.
- **Co-op teammates, trails and waypoints** are read by the overlay itself through a
  `CoopReader` (`OverlayOptions::coop`; `in_session`, `remote_players`, `waypoints`), not carried
  in the snapshot, and fed into `CoopLayer` each frame. `CoopReader::remote_players`
  **advances the jitter buffers itself** before reading, because the UI's `coop.tick()`
  stops while the game covers the window (the advance is time-based, so two callers are
  harmless). See [[coop]].

### Frame pacing (D17)

- **One frame per packet** (~60 Hz), woken by the listener's ping; no redraw-rate setting.
  Each frame registers a frame callback before the swap, and a new frame waits for it
  (swap interval 0). A render that ends without a swap (the web test's torn upload,
  `docs/features/themes.md`) requests no callback and leaves the layer dirty, so the next
  wake-up retries.
- **Frame-callback watchdog:** if a committed frame's callback has not arrived after 1.5 s the
  overlay logs it once (`overlay: no wl_surface.frame callback ...`) and stops waiting for
  callbacks (`Overlay::callbacks_dead`): frames then go out on pings and the animation timer,
  with one callback request kept outstanding as a probe; when it arrives, waiting resumes
  (`overlay: frame callbacks are arriving again`). `FORZA_OVERLAY_NO_FRAME_WAIT=1` starts in that
  mode. *Why:* the HUD's first frame after every show is fully transparent by design (fade from
  0), and the next frame is released by the callback. A callback that never comes (a compositor
  that does not consider the surface visible, a driver that swallows it) left the transparent
  frame on screen forever with no message; first seen as an invisible HUD on an NVIDIA / Hyprland
  4K setup (board #248).
- **Plain `eglSwapBuffers`, not `swap_buffers_with_damage(&[])`:** the old call passed
  `n_rects = 0`, which Mesa reads as "everything damaged" but another driver may read as
  "nothing damaged". Full damage was the intent (see the ponytail on `Gl::swap`), so the plain
  swap loses nothing and removes the one driver-dependent bit of the present path. *Why:* NVIDIA
  / egl-wayland was the one stack the HUD had not been seen working on.
- **With an HTML theme the overlay presents once per frame the helper delivers**, which is about
  once per telemetry packet (the helper paints at most 60 times a second), never once per monitor
  refresh. The packet's wake-up sends the data to the helper first and draws nothing; the helper's
  `frame` message wakes the overlay, which uploads the picture and swaps. The show / hide **fade
  still runs on the 16 ms animation timer** (not on packets), so a hide fades out while no packets
  arrive; the quad is drawn with the fade as its alpha. Details and the measured numbers:
  [`themes.md`](themes.md), "Pacing and order".
- A timer runs **only while something animates** and packets have stopped (no ping for
  40 ms): then frames step at 16 ms until the animation settles (e.g. the hide fade on
  pause). Frames are never scheduled at the monitor's rate. *Why:* DP-1 is 280 Hz VRR, and
  extra commits there cause judder.
- Animations are time-based (`hud/anim.rs`), not egui's `animate_*`.
- **Fixed-width digit cells:** numbers are laid out in cells as wide as the widest digit
  (egui has no kerning and Big Shoulders digits aren't tabular). *Why:* no jitter as values
  change. Consequence: numbers with a "1" are wider than in the mockup (accepted).
- **Fonts:** static Big Shoulders Display 800/900 TTFs in `assets/fonts/` (OFL), baked
  offline from the variable font. *Why:* epaint can't select a weight and the variable
  default is Thin. Font sizes are never animated (that would grow the glyph atlas).
- Circle strokes are pulled in half their width because epaint strokes outside the radius
  while the mockup's SVG strokes are centred.

### Lifecycle and drop order

- `ForzaApp::sync_overlay` (each frame) pushes focus/monitor params, then
  `sync_overlay_thread` starts the thread on enable, stops it on disable, collects the spawn
  result, and notices a dead thread (`OverlayStatus::Stopped`). `attach_overlay` hooks the
  listener's `HudSink` and the focus thread's output sink; `detach_overlay` unhooks both
  **before** dropping, so nothing targets a dying overlay.
- The overlay thread starts hidden. On a visible snapshot it creates the layer surface; the
  first configure creates the EGL window surface. On hidden, it keeps drawing the fade-out,
  then destroys the surface.
- **With an HTML theme the same two events drive the helper:** destroying the layer surface on hide
  also **pauses** the helper (it stops painting, 0 % CPU, but stays alive because a start costs
  0.25 to 3 s), and creating the surface **resumes** it. The first picture after a show is held back
  until the first data line sent after the show is 50 ms old (`SETTLE` in `overlay/web.rs`),
  because the helper's first frame after a resume is the page as it was before the hide; the
  fade-in hides the wait. If the theme or the helper cannot run (theme not installed, page missing,
  helper or runtime missing, the helper dying three times in a row) the **built-in HUD is drawn**
  and one log line says why:
  `overlay: theme "<id>" can't be used: <reason>; drawing the built-in HUD instead`. See
  [`themes.md`](themes.md), "Hide, pause, show" and "Fallback summary".
- **Drop order** matters and is structural: EGL window surface (and its `wl_egl_window`)
  before the `wl_surface`; the painter (`Renderer`) before `Gl` (it frees GL objects and
  needs the context current, surfaceless is fine); `Gl` terminates EGL before the Wayland
  connection goes. See the comments on `Live`, `Overlay` and `Gl`.
- **The POI icon texture** (`Renderer::icons`, an `IconTex`) is an `egui` texture in the overlay's
  own context (no GL object of its own: egui_glow frees it with the painter), uploaded the first
  frame a layer is on and the store has icons, replaced when the store hands out new pixels (an
  install change) and dropped when the layers go off. It lives in `Renderer`, so the drop order above
  covers it.
- **The 3D map renderer** (`Renderer::gl3d`, a `Gl3dHandle`; programs, height texture, road buffers,
  scene FBO) is destroyed in `Renderer::drop` **before** `painter.destroy()`, context current, and
  earlier whenever the Minimap leaves 3D. See [Minimap in 3D](#minimap-in-3d).
- **Draw buffer on every bind (NVIDIA).** `Gl::make_current` sets `GL_DRAW_BUFFER` /
  `GL_READ_BUFFER` to `GL_BACK` each time it binds a window surface (Wayland and X11). *Why:*
  the context's first `make_current` is surfaceless, and per the GL spec that leaves both at
  `GL_NONE`; binding a window later does not reset them. Mesa re-initialises them per drawable,
  so AMD/Intel never showed it, but NVIDIA follows the spec: the surface was mapped, swaps and
  frame callbacks ran at 60 Hz, and every frame was drawn into nothing, so the HUD (and the
  `FORZA_OVERLAY_TEST` pattern) stayed fully transparent (found on an RTX 4080 SUPER, driver
  615, Hyprland 0.56; a pixel readback was `[0,0,0,0]` until the fix).
- **EGL failures:** a failed swap/surface creation rebuilds the surface; 3 in a row (lost
  context, GPU reset) stop the thread, which the tab reports as stopped.
- **Disabled reasons** (`overlay::DisabledReason`, translated): no `WAYLAND_DISPLAY`,
  couldn't connect, no layer-shell, EGL failed; for the X11 backend no `DISPLAY` and
  connect/extension failure (SHAPE, RANDR 1.5). The probe orders are pure, unit-tested
  functions (`overlay::capability`, `overlay::capability_x11`); `WAYLAND_DISPLAY` is checked
  before connecting because `connect_to_env` would otherwise fall back to `wayland-0` from an
  X11 session.
- **X11 teardown** follows the same rule: EGL surface → X window (`Live` field order,
  `destroy_window`), painter → `Gl` (`eglTerminate`), and `Gl::_native` holds an `Arc` of the
  xcb connection so it closes last.

### Diagnostics (stderr)

The overlay logs one line per lifecycle step, because a user running from a desktop launcher
sees no errors in the UI when only the surface is wrong: `overlay: EGL <ver>; GL <vendor> /
<renderer> / <version>; config ...` (once, at start), `overlay: outputs: NAME (logical WxH, scale
S, mode WxH), ...`, `overlay: creating the layer surface on NAME ...`, `overlay: configure WxH`,
`overlay: EGL window surface WxH created`, `overlay: first frame committed N ms after ...`, the
compositor closing the surface, no output matching the target (with the list of outputs), and
the frame-callback watchdog. Extra switches for bug reports (env vars, no UI):
- `FORZA_OVERLAY_DEBUG=1`: read each of the first three frames (then every 300th) back before
  the swap and log `frame N: X of Y px not transparent, max alpha A, GL error`. *Why:* separates
  "we render nothing" (alpha 0 everywhere after the first, fade-in, frame; a GL / data problem)
  from "we render and the compositor does not show it" (a present / compositor problem).
- `FORZA_OVERLAY_NO_FRAME_WAIT=1`: never wait for frame callbacks (above).

### Dev and test hooks

- `FORZA_OVERLAY_TEST=1` shows a static test pattern (pill, outlined text, ring) on
  `FORZA_OVERLAY_OUTPUT` (default: first output); `=2` also wakes it at ~60 Hz with a frame
  counter, to check game frametimes under a redrawing overlay. While set, the app doesn't
  start the real HUD (the dev hook wins, so two overlays never fight).
- **The HTML theme renderer** is not a dev hook: it is the setting `overlay.renderer = "Html"` (with
  `overlay.theme`), see [`themes.md`](themes.md). (The spike's switch `FORZA_OVERLAY_WEBTEST=1` was
  removed in step I7; do not look for it.) Its developer variables: `FORZA_WEB_BIN`,
  `FORZA_WEB_RUNTIME`, `FORZA_WEB_FLAGS` (where the helper and the Chromium runtime are, extra
  Chromium switches; described in `themes.md`), `FORZA_OVERLAY_DEBUG=1` (also logs the page's
  `console` and `blocked` lines) and **`FORZA_OVERLAY_THEME_STATS=1|probe`**: one log line every
  5 s with the frames presented and data lines sent per second and the min / median / p95 / max
  microseconds of paint to swap, copy, upload and swap; `probe` also measures packet to swap, and
  needs a page that paints the packet's `time` into its top-left pixel (`themes.md`, `FORZA_OVERLAY_THEME_STATS`).
  `FORZA_OVERLAY_THEME_FINISH=1` adds a `glFinish` after the upload and the draw (true GPU cost,
  changes pipelining). Each helper keeps its Chromium profile in
  `<app data>/web-profile/<app pid>-<n>`, removed when it ends.
- **Theme test mode:** `--test-overlay [theme]` starts the app with a fake game and the overlay
  shown with a theme, and `--screenshot <file.png>` draws one frame of a theme without a display;
  neither needs the game and neither saves any setting. See [`themes.md`](themes.md) ("Test mode")
  and, for theme authors, [`../themes/testing.md`](../themes/testing.md).
- **X11 smoke test:** `cargo test x11_backend_smoke -- --ignored --nocapture` opens the X11
  backend on `$DISPLAY` for ~1 s with the test pattern and checks, from a second connection,
  that the window is override-redirect, viewable, depth 32 with an empty input shape, and
  gone after Hide. Ignored because it opens a window.
- **Offscreen PNG harness:** `cargo test render_spec_states -- --ignored --nocapture` renders
  every widget in its spec states (cruise / redline / shift / pulse, place gained / lost, lap
  hold, drift chip, both drift styles), the minimap with layers (`m2_layers_*`: flat, tilted, with and
  without icons, in a race, north-up, wide, co-op; synthetic roads, race ring, POIs and icons over a
  dark backdrop; checks that the rounded corners stay clear and the layers drew), the frame options
  (`m2_frame_*`, [Minimap frame](#minimap-frame-d75)) and, when an FH6
  install is found, the same with its real data and icons (`m2_real_*`, a visual check only), plus
  1080p composites through the real `Renderer` on a
  headless EGL device into `target/hud_png/`, at pinned time. It lives in `src/hud/png.rs` but
  is compiled as `overlay::render::png` via `#[path]`. *Why:* a binary crate can't expose its
  modules to `examples/`, and the harness needs the private `Renderer` and `gl::Headless`.
- **3D PNG states:** `cargo test render_3d_states -- --ignored --nocapture` (see [Minimap in 3D](#minimap-in-3d)),
  its own headless context with the real gl3d path; `m2_3d_*` (incl. `m2_3d_frame_circle` and
  `m2_3d_frame_rect_300x200`), `composite_3d_1080p`, `m2_real_*_3d_*`.
- Unit tests cover the classifier, drift window, lap trace, visibility target, layout
  stacking, fade/place/count-up curves, gear labels, the frame-pacing helper and the
  capability probe. `cluster_text_scales_with_the_hud` checks that every text pen of both
  clusters (with and without a drive-mode letter) scales exactly with the HUD scale. *Why:* the
  PNG harness and the devs' monitors run at scale 1, so a size mixed up between design and
  screen px only showed in-game at 4K (the auto-gear label sat 5 px high on the pill).

## Deliberately left out

Per-widget colour themes, custom fonts, per-widget opacity, a Race/Drift mode selector
(detection is automatic, D25), a VRR measurement spike (D17). *Why:* nobody asked, each is
easy to add later.
