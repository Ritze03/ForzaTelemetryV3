# Global Hotkeys — Design Spec

**Date:** 2026-07-16
**Status:** Implemented (this is the design record + rationale; for current behaviour see [[hotkeys]])
**Feature:** Rebindable hotkeys that work while the *game* is focused (not just the
telemetry app), on Windows, Linux/X11, and Linux/Wayland — plus a shared window-focus
detector reused to gate synthetic input.

---

## 1. Goal & motivation

Today the app's "hotkeys" (`F10`, `F11`, `Ctrl+S`, `Ctrl+E`) go through `ctx.input(...)`,
so they only fire while the **telemetry window** is focused. In Forza the *game* holds
focus, so none of them work while driving.

We want:

- **Global hotkeys** that fire while Forza is focused — default `G` = toggle Automatic
  Gearbox, `B` = toggle Backfire.
- **App-focused hotkeys** that stay UI-only — `Ctrl+S` (mini-settings), `Ctrl+E`
  (dashboard edit) — but are now **rebindable** instead of hardcoded.
- A **rebind UI** in the big Settings tab: click a button, press a key, done. Modifier
  combos supported.
- **Cross-platform**, including **Wayland**, without per-compositor global-shortcut APIs.

Bonus, requested during design: reuse the same window-focus detection to **gate synthetic
input** (backfire/DSG keypresses) so alt-tabbing out of the game doesn't spray keys into
other apps.

## 2. Non-goals

- **Consuming** the key (blocking it from the game). We *observe* only — the game still
  receives the key. Users pick keys the game doesn't use for driving (G, B are safe).
- Perfect focus detection on every Wayland compositor. We ship Hyprland + MangoWM + niri + X11 + GNOME (via
  the Window Calls extension) + a Custom command escape hatch; others fall back to the
  Custom option (D101: the telemetry-live gate no longer exists, see below).
- Hot-plugged keyboards mid-session on Linux (enumerated at startup only).
- `F10` map-orientation hotkey — **removed** (the mini-settings checkbox remains).
- `F11` fullscreen — stays hardcoded (Windows-only, not requested for rebinding).

## 3. Key insight: why Wayland isn't the wall it looks like

Wayland deliberately blocks apps from grabbing global keys *and* from querying the focused
window — the same security model breaks the two obvious approaches (global-shortcut grab,
foreground-window query).

We sidestep both:

- **Capture:** we already depend on `evdev` and already require `input`-group /
  `/dev/uinput` access for synthetic keypresses (`input.rs`). The same access lets us
  **read** `/dev/input/event*`, which sits *below* the display server — so it works
  identically on X11, Wayland, and console. This reads, it doesn't grab, so Wayland's
  restriction doesn't apply. No new dependency, no new permission, no D-Bus/portal.
- **Where they fire:** *(D101 supersedes the original design, which fired when the game **or**
  our own window was focused and took "game focused" from telemetry-is-live or a window-focus
  method.)* Global hotkeys fire only while the game window is focused, per the user-chosen
  window-focus method (fail-open on a query error); our own window and third apps are ignored.
  The method is the only thing that knows; see section 7.

## 4. Architecture overview

```
                       ┌────────────────────────┐
  keyboard ──────────► │  Capture backend       │  (src/hotkeys.rs)
  (all keys)           │  Linux: evdev read     │
                       │  Windows: GetAsyncKey  │
                       └───────────┬────────────┘
                                   │ matched HotkeyAction only
                                   ▼  mpsc channel
  ┌─────────────────────────────────────────────────────────────┐
  │  app.rs update():                                             │
  │   • app-focused actions  ← ctx.input (egui, focused only)     │
  │   • global actions       ← hotkeys.try_recv() + focus gate    │
  └─────────────────────────────────────────────────────────────┘
                                   ▲
                                   │ cached "game focused?" AtomicBool
                       ┌───────────┴────────────┐
                       │  FocusDetector poll     │  (src/focus.rs)
                       │  Hyprland / X11 /       │  polled at N Hz
                       │  GNOME / Custom         │
                       │  Windows: GetForeground │
                       └───────────┬────────────┘
                                   │ same cached bool
                                   ▼
                       InputSender focus gate (input.rs)
                       suppresses backfire/DSG keys when not focused
```

Mirrors the existing thread+channel pattern (`network.rs`, `input.rs`): background
producer, a single consumer via `try_recv`, no shared-state locking on app state.
*(Implemented: the consumer is the **listener thread**, `src/listeners/worker.rs`, not the
main thread — global hotkeys have to work while a minimized/occluded window is getting no
frames. See [[overview]].)*

## 5. Config model (`src/config.rs`)

```rust
/// A bindable action. `scope` is fixed per action, not user-editable.
enum HotkeyAction {
    ToggleGearbox,   // Global   — flips config.dsg_enabled
    ToggleBackfire,  // Global   — flips config.backfire_enabled
    MiniSettings,    // AppFocused — flips page_settings_open
    DashboardEdit,   // AppFocused — flips config.dashboard_edit_mode (Dashboard tab only)
    // (also ResetCalibration = "Clear RPM calibration", Global, F; ClearGearMap, Global, no default)
    HideHud,         // Global, H — toggles the listener's runtime hud_hidden (not config);
                     // ignored while the overlay is disabled. See features/overlay.md
}

enum HotkeyScope { Global, AppFocused }   // returned by HotkeyAction::scope(); decides the path

/// Canonical, serde-stable key identity. Own enum (do NOT depend on egui's serde
/// feature). Covers the bindable subset: letters, digits, F1–F12, and a few named
/// keys. Maps to egui::Key / evdev::Key / Windows VK via tables in hotkeys.rs.
enum HotKey { A, B, /* … */ Key0, /* … */ F1, /* … */ Space, Esc, /* … */ }

struct HotkeyBinding { ctrl: bool, alt: bool, shift: bool, sup: bool, key: HotKey }

enum FocusMethod { Hyprland, X11, Custom, Gnome, Mango, Niri } // how the detector reads the active window;
                                                     // append only: serde names are stored
                                                     // (Windows ignores: uses GetForegroundWindow)

struct HotkeyConfig {
    #[serde(default)] bindings: HashMap<HotkeyAction, HotkeyBinding>, // defaults G, B, Ctrl+S, Ctrl+E
    // gate_mode (TelemetryLive | WindowFocus) was removed in D101; old configs still load.
    #[serde(default)] focus_method: FocusMethod,     // default: detected from desktop on a fresh config (see settings.md); serde-missing = Hyprland
    #[serde(default)] custom_cmd: String,            // for FocusMethod::Custom
    #[serde(default)] game_match: String,            // substring, default "Forza"; Detect fills it
    #[serde(default)] input_focus_gate: bool,        // gate synthetic input on focus; default OFF
    #[serde(default)] focus_poll_hz: f32,            // shared poll rate, default 4.0, range 1–20
    #[serde(default)] unbound: Vec<HotkeyAction>,     // deliberately cleared ("Not set"); stops
                                                     // inject_missing_hotkeys re-adding the default.
                                                     // Edit via HotkeyConfig::bind / unbind only
}
```

Nested in `AppConfig` under `#[serde(default)]`. `AppConfig` does **not** use
`deny_unknown_fields`, and nothing is removed from existing structs, so old `config.json`
files load unchanged (defaults fill the new block). No migration needed.

## 6. Capture backend (`src/hotkeys.rs`)

`HotkeyListener` spawns the platform backend, shares the current bindings via
`Arc<Mutex<Vec<(Combo, HotkeyAction)>>>` (updated on every rebind), and exposes:

- the matched-action `Receiver` — *(implemented: `HotkeyListener::new` returns it, and the
  listener thread drains it once per loop instead of the frame loop doing so)*.
- `status() -> HotkeyStatus` (`Ok` / `NoPermission` / `NoDevice` / `Unsupported`) — drives
  the settings status light.
- `set_bindings(&[…])` — push updated global bindings after a rebind.

**Only global-scope actions are registered with the backend.** App-focused actions never
touch it.

### Linux — evdev read
- Enumerate `/dev/input/event*`, keep devices whose supported keys look like a keyboard.
- One blocking reader thread per keyboard device (typically 1–3). Track modifier state from
  *that device's own* events; on a non-modifier key-down, build the combo and match against
  the shared list. **Match only** — non-matching keys are dropped in-thread immediately,
  never stored, never sent, never logged.
- `status = Ok` if ≥1 keyboard opened; `NoPermission` if opens fail (user not in `input`
  group); `NoDevice` if none found.
- Enumerated at startup; hot-plugged keyboards need an app restart (documented limitation).

### Windows — GetAsyncKeyState poll
- One thread: `loop { for each bound combo, read its VKs, detect the rising edge (track
  previous state per combo), send on match; sleep ~8 ms }`.
- Reads global physical key state regardless of focus; non-consuming by nature (game still
  gets the key). More robust over fullscreen than a hook, and simpler (no `SetWindowsHookEx`,
  no message pump).
- **Better privacy story than a hook:** only ever queries the specific VKs we've bound —
  never observes any other key.
- `windows-sys` with `Win32_UI_Input_KeyboardAndMouse` (+ `…WindowsAndMessaging` for the
  focus detector's `GetForegroundWindow`).

Tradeoff: polling can miss a key tapped *and* released between two ~8 ms polls — faster than
a human hotkey tap, so a non-issue.

## 7. Focus detection (`src/focus.rs`)

One `FocusDetector` + **one poll thread** at `focus_poll_hz`, caching "is the game focused?"
in an `Arc<AtomicBool>` (plus an `AtomicU8` status for the light). Two consumers read the
same cached bool. The thread only runs when a consumer needs it (a global hotkey or enabled pad
binding exists (D101, practically always), the input gate is on, or the HUD overlay is enabled
— its focus-only option and its monitor detection need a real answer, and an idle detector
fails open). The same thread
also runs the overlay's monitor detection, acting only on a *confirmed* focused game, never
the fail-open answer (see `docs/features/overlay.md`).

**Methods** — each returns the active window's identifier string; `game_match` (substring,
case-insensitive) decides the match:
- **Hyprland:** `hyprctl activewindow -j`, read `class`/`title`.
- **MangoWM:** `mmsg get focusing-client` (one JSON line), `"{appid} {title}"`
  (`focus::parse_mango_client`). No focused window (empty / field-less output) → `""` = not
  focused, not an error; `mmsg` missing, a stale socket (`connect: No such file or
  directory`) or non-JSON output are errors, so they fail open. *Why `focusing-client`:* it
  is the one query that answers "what has focus" directly, with the app id (the gamescope
  class) and the title in the shape the Hyprland arm already returns, so `game_match` and the
  Detect button work unchanged; `mmsg` reads `MANGO_INSTANCE_SIGNATURE` from the environment.
- **niri:** `niri msg --json focused-window` (one JSON line), `"{app_id} {title}"`
  (`focus::parse_niri_window`). niri prints `null` when no window is focused (an empty
  workspace) → `""` = not focused, not an error; `niri` missing, no socket (`NIRI_SOCKET`
  unset) or non-JSON output are errors, so they fail open. *Why `--json`:* the plain output is
  a human-readable block whose layout may change between niri releases; the JSON fields are
  niri's IPC types. FH6 under Proton reports `app_id` `forzahorizon6.exe` and title
  `Forza Horizon 6`, so the default `game_match` works unchanged.
- **X11:** `xprop -root _NET_ACTIVE_WINDOW` → window id → `xprop -id … WM_CLASS`/`_NET_WM_NAME`.
- **GNOME:** `gdbus call --session --timeout 1 --dest org.gnome.Shell --object-path
  /org/gnome/Shell/Extensions/Windows --method org.gnome.Shell.Extensions.Windows.List`, run
  directly (no shell). Needs the **Window Calls** extension
  (`window-calls@domandoman.xyz`, extensions.gnome.org/extension/4724). `List()` returns a
  JSON array of windows; the one with `focus: true` yields `"{wm_class} {wm_class_instance}
  {title}"` (FH6 under Proton is probably `steam_app_<appid>` / "Forza Horizon 6", unverified).
  No focused window (e.g. the overview) → `""` = not focused, not an error. gdbus failures
  (not GNOME: `ServiceUnknown`; extension missing/disabled: `UnknownMethod` / no such object)
  are errors carrying gdbus's stderr, so they fail open and the Settings **Test** preview
  shows the reason. Parsed by the pure `parse_gnome_list`.
  - *Why the extension:* GNOME on Wayland has no built-in focused-window API; `Shell.Eval`
    has been restricted since GNOME 41, and xdotool/wmctrl only see XWayland windows.
  - *Why not `gdbus … | sed … | jq`:* gdbus prints a GVariant `(s)` tuple, `('[…]',)`, but
    as soon as any window title contains `'` GLib switches to `"` delimiters and escapes
    every inner `"` as `\"` (and doubles backslashes), which breaks a sed strip. We strip
    the tuple, unescape the GVariant string properly, then parse with `serde_json`.
  - *Why gdbus, not `busctl --json`:* gdbus ships with GLib, so it is always present on
    GNOME; busctl would add a systemd dependency. Use `List` only: the extension's
    `Details`/`GetTitle` throw on a bad id (upstream typo).
- **Custom:** run `custom_cmd`; its stdout is the active-window identifier. Escape hatch for
  GameScope, unusual compositors, etc.
- **Windows:** `GetForegroundWindow` → `GetWindowTextW` (no method dropdown; used always).

**Fail-open:** if the tool is missing or the command errors (status ≠ `Ok`), the detector
reports "focused/allowed" so input and hotkeys keep working, and the settings light goes
**red** so the failure is visible rather than silently blocking the feature.

### Consumer 1 — global hotkey gate (listener thread)
*Changed in D101.* Global hotkeys fire **only while the game window is focused** per the
detector; our own window and third apps are ignored. (The original design fired in our own
window too, and had a `TelemetryLive` mode — `telemetry.is_connected` — that could not exclude a
third app while data still flowed; both are gone. *Why:* the user wants hotkeys recognised only
when the game window is active. The `gate_mode` setting that chose between the two modes was
removed.) On each global action received
(`our_window_focused` / `wants_keyboard_input` are still pushed over from the UI each frame):

```rust
// app::global_hotkey_allowed; game_focused = FocusDetector::hotkeys_ok()
let allow = game_focused && !(our_window_focused && wants_text);
```

`hotkeys_ok()` is fail-open on a query error, and false for our own window (whose title
contains the default match "Forza"; see [[hotkeys]] "Focus detection"). The text-field guard
stays as a safety net so `G` typed into a field of ours never toggles the gearbox, for a
detector that can't tell our window from the game's. Fail-open is deliberate: a user whose
compositor has no working method keeps their hotkeys (and sees the red status in Setup).

### Consumer 2 — synthetic input gate (`input.rs`)
`InputSender` gains an optional focus gate (`Arc<AtomicBool>` clone + `input_focus_gate`
flag). When the flag is on and the cached focus is false, `press`/`hold` become no-ops, so
backfire/DSG don't inject keys into whatever else is focused. **Default off** (preserves
today's behaviour; opt-in).

## 8. Rebind & focus UI (Settings tab → new "HOTKEYS" category)

- **Two labelled subsections** so global binds are visually distinct:
  - **Global (while in-game):** Toggle Gearbox, Toggle Backfire.
  - **In-app:** Mini-settings, Dashboard edit.
- Each row: `action name | current combo ("Ctrl + E") | [Rebind]`. Click Rebind → row shows
  "Press a key…", captures the next non-modifier key + held modifiers from **egui input**
  (the app is focused during rebind, so no backend involved), Esc cancels. Several actions
  may share one combo (all fire; no conflict warning, see [[hotkeys]]).
  - *Update (overlay work):* **Backspace clears** a binding ("Not set"). The capture for
    every rebind button (Setup → Hotkey and the Overlay tab's Hide HUD row) is one
    `ForzaApp::capture_rebind` in `app.rs`, run before the tabs; see [[hotkeys]].
- **Detection settings:**
  - *(`Gate mode` dropdown removed in D101; the rows below are always shown.)*
  - (Linux) `Method` dropdown (Hyprland / MangoWM / niri / X11 / GNOME / Custom). For GNOME,
    a hint naming the Window Calls extension plus an "Active window" **Test** button showing
    the query result (or gdbus's error). For Custom, a command text field with a **live preview** — "Active window: X — matches ✓/✗" — refreshed
    on a "Test" click and while the page is open (at the poll rate).
  - `Game match` text field (default "Forza") + **Detect** button: 3-second countdown, then
    one active-window query auto-fills the field (handles GameScope/opaque titles).
  - `Input focus gate` toggle + `Poll rate` slider (1–20 Hz, default 4).
- **Status light** (🟢/🔴) from `HotkeyListener::status()` / detector status, with help text:
  *"Reading hotkeys needs your user in the `input` group: `sudo usermod -aG input $USER`,
  then re-login."*

## 9. Main-thread wiring (`src/app.rs`)

Replace the hardcoded `F10`/`Ctrl+S`/`Ctrl+E` block (and delete the `F10` handler):
- App-focused actions: match their configured `HotkeyBinding` against `ctx.input(...)`
  (egui only delivers keys while focused → inherently UI-only).
- Global actions: drain `hotkeys.try_recv()`, run the gate per action, then flip
  `config.dsg_enabled` / `config.backfire_enabled`.
- `F11` fullscreen: unchanged.

## 10. Privacy & security

- `input`-group access = the ability to read all input. We only ever **match configured
  combos** and never persist, transmit, or log any other keystroke. Stated in the module
  docs. Linux drops non-matches in the reader thread; Windows only queries bound VKs.
- The green/red status light makes the `input`-group requirement honest and visible.

## 11. Known limitations (documented, not engineered around)

1. **Observe-only:** a bound key still reaches the game. Fine for G/B; a footgun only if you
   bind a real driving key. Noted in UI help, not policed.
2. **Two physical keyboards:** modifiers tracked per-device, so Ctrl on keyboard A + E on
   keyboard B won't combine. Negligible.
3. **Focus poll staleness:** hotkey/input gating reads a bool up to `1/Hz` old (~250 ms at
   4 Hz). Acceptable.
4. **Fail-open on detection failure:** input/hotkeys keep working when detection is
   unavailable; the red light is the signal.
5. **Hot-plug:** new keyboards need an app restart (Linux).

## 12. Future (easy additions, out of scope now)

- Sway (`swaymsg -t get_tree`) and other compositors as extra `FocusMethod` branches.
- udev monitor for keyboard hot-plug.
- Optional key consumption where the platform allows it.

## 13. Testing

- Unit: `HotKey` ↔ egui/evdev/VK mapping round-trips; combo match logic; config
  serde-default round-trip (old config without the hotkey block loads).
- Manual (user, on request — no unprompted app launch): rebind each action; G/B toggle while
  Forza focused; nothing toggles while typing in our app; Detect fills `game_match`; input
  gate suppresses backfire when alt-tabbed; status light reflects `input`-group membership.

## 14. Touched files

- New: `src/hotkeys.rs`, `src/focus.rs`, `docs/features/hotkeys.md`.
- Changed: `config.rs` (HotkeyConfig + enums), `app.rs` (wiring, delete F10 handler),
  `input.rs` (focus gate), `ui/settings.rs` (HOTKEYS category), `i18n.rs`
  (strings), `main.rs` (`mod hotkeys; mod focus;`), `Cargo.toml` (`windows-sys` on Windows),
  `CHANGELOG.md`, `docs/architecture/overview.md` (module map + hotkey step).
