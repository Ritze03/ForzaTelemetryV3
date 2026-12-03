# HTML themes: the feature reference

How the HTML overlay renderer works, for people who work on the app. With `overlay.renderer =
"Html"` the in-game HUD is drawn by a **theme**: a folder of HTML, CSS and JavaScript that a
Chromium (CEF) helper process renders offscreen; the app draws the finished pictures on the overlay
surface it already has. A theme gets the game data through a script API (`forza`), can keep its own
settings and show a settings page inside the app, can place the app's minimap, and can ask for big
data (roads, points of interest, race lines, the route's shape, power curves) once.

**Who reads what.** Theme *authors* read `docs/themes/` (start at `docs/themes/README.md`): it is the
manual for the folder format, the script API, the data and the test mode, and it says nothing about
the internals. This page is the other side: the protocol, the processes, the trust boundaries, the
decisions and their reasons, and the measured numbers. The code is the source of truth; where this
page and the code disagree, trust the code and fix the page.

**Step and decision ids.** Ids such as I7, I13, F286 (build steps) and D9, D15 (decisions of the
plan, `.claude/teamlead/plan/html-overlay-renderer.md`) in headings and notes are provenance: they
say when something was added and which decision it follows. They are not where to look for it; use
the contents list below.

**The rationale is part of the reference.** Every "Why" note stays next to the thing it explains,
and the measured numbers stay with their method (machine, build, window), because the next change
will be judged against them.

The sections:

- [1. Overview: configuration, pieces, build](#1-overview-configuration-pieces-build)
  - [Configuration fields](#configuration-fields)
  - [Pieces](#pieces)
  - [Workspace layout](#workspace-layout)
  - [Build and run](#build-and-run)
  - [The shipped themes](#the-shipped-themes)
- [2. The helper process `forza-web`](#2-the-helper-process-forza-web)
  - [Command line and exit codes](#command-line-and-exit-codes)
  - [The control channel](#the-control-channel)
  - [Shared memory and the picture (architecture)](#shared-memory-and-the-picture-architecture)
  - [Profile directory and single-instance behaviour](#profile-directory-and-single-instance-behaviour)
  - [Serving the theme (the `forza-theme` scheme)](#serving-the-theme-the-forza-theme-scheme)
  - [The `forza` script API, version 1.3 (helper side)](#the-forza-script-api-version-13-helper-side)
  - [What the app has to do (the checklist, with where each point is met)](#what-the-app-has-to-do-the-checklist-with-where-each-point-is-met)
- [3. Host and supervisor](#3-host-and-supervisor)
  - [Finding the helper and the runtime](#finding-the-helper-and-the-runtime)
  - [Host lifecycle](#host-lifecycle)
- [4. Overlay drawing, pacing, hide and show](#4-overlay-drawing-pacing-hide-and-show)
  - [Pacing and order (D17), and why](#pacing-and-order-d17-and-why)
  - [Hide, pause, show](#hide-pause-show)
  - [Resize and GL state](#resize-and-gl-state)
  - [Fallback summary](#fallback-summary)
  - [Proof (headless sway, I7)](#proof-headless-sway-i7)
- [5. The data frame and data on request](#5-the-data-frame-and-data-on-request)
  - [What a theme gets](#what-a-theme-gets)
  - [The numbers, and the wire format](#the-numbers-and-the-wire-format)
  - [When it is sent (rev logic)](#when-it-is-sent-rev-logic)
  - [Where each kind comes from](#where-each-kind-comes-from)
  - [Test mode and screenshots](#test-mode-and-screenshots)
  - [The example theme and the probes](#the-example-theme-and-the-probes)
  - [Proof (I18, headless sway, own data folder, no packets from the game)](#proof-i18-headless-sway-own-data-folder-no-packets-from-the-game)
- [6. Theme settings](#6-theme-settings)
  - [Message flow (settings)](#message-flow-settings)
  - [The handle for the settings page (I16)](#the-handle-for-the-settings-page-i16)
  - [Proof (I15; headless, own data folder)](#proof-i15-headless-own-data-folder)
- [7. The settings page in the Theme page](#7-the-settings-page-in-the-theme-page)
  - [Proof (F286: fixes after an independent check; headless)](#proof-f286-fixes-after-an-independent-check-headless)
- [8. The minimap for themes](#8-the-minimap-for-themes)
  - [Message flow (minimap)](#message-flow-minimap)
  - [The trust boundary: `hud/placement.rs`](#the-trust-boundary-hudplacementrs)
  - [Draw order and GL state](#draw-order-and-gl-state)
  - [Pacing: when is the minimap drawn?](#pacing-when-is-the-minimap-drawn)
  - [State lifetime](#state-lifetime)
  - [Test mode, screenshots, no game install](#test-mode-screenshots-no-game-install)
- [9. The Chromium runtime](#9-the-chromium-runtime)
  - [Delivery (D9) and the helper process (D22)](#delivery-d9-and-the-helper-process-d22)
  - [The download and install (I10, D9, D23)](#the-download-and-install-i10-d9-d23)
- [10. Sandbox and request blocking](#10-sandbox-and-request-blocking)
  - [The sandbox (I23, D24)](#the-sandbox-i23-d24)
  - [Blocking (D15)](#blocking-d15)
- [11. Test mode and screenshot](#11-test-mode-and-screenshot)
  - [Proof (I8)](#proof-i8)
- [12. Windows (experimental, untested)](#12-windows-experimental-untested)
- [13. Measurements and proofs](#13-measurements-and-proofs)
  - [The engine proof (headless sway)](#the-engine-proof-headless-sway)
  - [Method and machine](#method-and-machine)
  - [Latency: CEF paint callback to swap done (microseconds)](#latency-cef-paint-callback-to-swap-done-microseconds)
  - [CPU of the helper (all its processes summed), 40 s, 60 fps, page repaints every frame](#cpu-of-the-helper-all-its-processes-summed-40-s-60-fps-page-repaints-every-frame)
  - [Start-up and memory](#start-up-and-memory)
  - [Runtime size (CEF 158.0.6, Chromium 158.0.8127.89, `linux64_minimal`)](#runtime-size-cef-15806-chromium-1580812789-linux64_minimal)
  - [Verdict on D22 (helper process + shared memory): workable, with margin](#verdict-on-d22-helper-process--shared-memory-workable-with-margin)
- [14. Known limits and open items](#14-known-limits-and-open-items)

## 1. Overview: configuration, pieces, build

In short: the overlay thread owns a `WebHub` and a `Supervisor` (`src/htmltheme/host.rs`, `src/overlay/web.rs`). The supervisor starts the helper `forza-web` (`crates/forza-web/`) for the chosen theme; the app sends it one JSON data line per telemetry packet over its stdin and gets back finished pictures through shared memory, announced by `frame` lines on its stdout. The overlay draws the newest picture, with the HUD's fade, on the surface the built-in HUD would use. The built-in HUD stays the fallback for every failure (section 3), and the app builds, starts and runs without Chromium: the helper is built by `install.sh` as a second, optional step (below) and the runtime is downloaded by the app when a theme is first switched on.

### Configuration fields

| Where | JSON | Meaning |
|---|---|---|
| `OverlayConfig::renderer` (`config.rs`) | `overlay.renderer`: `"Internal"` (default) or `"Html"` | Which renderer draws the HUD. `Internal` never starts a helper. |
| `OverlayConfig::theme` | `overlay.theme`: a theme id, default `"example"` (`DEFAULT_THEME_ID`) | Which installed theme (`<app data>/themes/<id>/`, or the folder of that name in a subfolder, D114). |
| `AppConfig::theme_network` | top-level `theme_network`: array of theme ids | The themes the user allowed to use the network (D15). |

Old configs load unchanged (all three have `serde(default)`; tested in
`theme_settings_default_for_old_configs`).
*Why `theme_network` is its own top-level key and not a field of the overlay:* `renderer` and
`theme` are overlay settings and travel with profiles and the HUD Overlay export like the rest of
the overlay (a profile can choose a theme). The permission to reach the network must **not**:
importing somebody's profile or preset must not be able to let a theme talk to the internet. So it
is in `EXPORT_EXCLUDE` (in no export group, `import_selected` drops it) and `apply_profile_file`
saves it before a profile load and puts it back after (the same pattern as `nav.destination`).
Tests: `theme_network_permission_is_not_in_profiles_or_presets`. The overlay thread receives the
permission already resolved for the current theme (`HudSnapshot::user.theme_network`,
`overlay::snapshot::UserPrefs`), so a theme cannot change it either.

### Pieces

| Piece | Where |
|---|---|
| Helper process: spawn, reader and writer threads, shm and profile creation and removal, reaping, caps on untrusted text | `src/htmltheme/host.rs`, `Host` |
| Lifecycle: start, ready timeout, restart with backoff, fallback, pause / resume | same file, `Supervisor` (owned by the overlay thread) |
| What the theme sees: **the one place** the inputs are gathered | `src/overlay/web.rs`, `Feed::json` |
| Data, texture upload, fade, draw | same file, `WebHub` (+ `GlParts`) |
| Backend glue | `wayland.rs` and `x11.rs`: `on_ping`, `web_sync`, `web_timer`, `web_event`, `maybe_render` |
| State the UI can read | `htmltheme::ThemeState` in a `ThemeStatus` (`OverlayHandle::theme_status()`), written by the overlay thread |

`ThemeState`: `Off` (renderer Internal, or no overlay), `Starting` (helper starting or waiting for a
restart; nothing is drawn), `Running` (the helper delivered a picture), `Fallback(reason)` (the
theme can't be used; the built-in HUD is drawn; the reason is for the user).

**Gathering the inputs.** `Feed::json(snapshot, now)` builds the whole data frame: the packet and
extras, `UserSettings` (`use_mph`, `use_fahrenheit`, `use_bar`, language and the network flag, all
from the snapshot), the HUD state, `nav::view()` and the co-op input (`render::coop_input`, shared
with the built-in HUD). Nothing else reads these. *Why one place:* the test mode (I8) substitutes
fake data by replacing this one function, so a theme cannot tell the difference.

### Workspace layout

| Piece | Where | What it does |
|---|---|---|
| `forza-web` | `crates/forza-web/` | Helper program. CEF (Chromium Embedded Framework, the `cef` crate 158 = Chromium 158) in windowless (offscreen) mode renders a page with a transparent background and publishes every finished frame into shared memory. |
| Wire format | `crates/forza-web/src/proto.rs` | The shared-memory layout and the seqlock. Dependency-free; the app includes the same file by `#[path]`, so the two sides cannot drift and the app needs no `cef` dependency. |
| Test page | `crates/forza-web/src/testpage.html` | Dev mode only (no `--forza-theme-dir`): built into the helper. Transparent body, a solid `#00ff88` block, a half-transparent green block, an rAF frame counter and a moving bar. |
| Host and overlay side | `src/htmltheme/host.rs` (`Host`, `Supervisor`), `src/overlay/web.rs` (`Feed`, `WebHub`), hooks in `src/overlay/{wayland,x11,win32}.rs` | Starts and supervises the helper, builds the data frames, uploads the newest picture into a GL texture and draws it on the overlay surface (sections 3 and 4). The spike's first version of this (`WebLayer`, a raw wake-up byte, a developer switch) was replaced in I7. |

The main crate does **not** depend on `cef`. `cargo build` / `cargo test` at the repo root build
only the app (`default-members = ["."]` in the root `Cargo.toml`) and need no Chromium on the
machine. The workspace has two members: the app and `crates/forza-web`.

Why a workspace with `default-members`: `forza-web` needs the whole CEF distribution at build
time (see section 9), which nobody who only wants the app should have to download. A plain
`cargo build` therefore builds just the app.

**The installer builds the helper too, as a second step that can never fail the install (`install.sh`,
`build_helper`).** After the app is built, linked and installed, `install.sh` builds
`cargo build --release --locked -p forza-web --target-dir build/target` and puts the binary at
`build/forza-web` (through `build/.forza-web.new` and `mv -f`, like the app), which is where the
app looks for it ("next to the exe": `~/.local/bin/ForzaTelemetryV3` is a symlink to
`build/ForzaTelemetryV3`, and `current_exe()` resolves it). Rules:

- It runs only when `cmake`, `ninja` and `c++` are on the `PATH`. They are **not** in `check_tools`
  (a miss there aborts the install with exit 3); a miss here prints one note (what is missing, the
  package names for pacman, dnf and apt, what themes need it) and the install ends with exit 0.
- A failed helper build does the same: one note, exit 0, the app installed. An existing
  `build/forza-web` is kept.
- `CEF_PATH` is the user's if exported, else `build/cef` in the clone. *Why:* the `cef` crate
  downloads the distribution into `$CEF_PATH/158.0.6/` when it is missing, so with a fixed folder
  outside the target dir the download (340 MB) and the unpacking (1.6 GB) happen once, and every
  update (`ritz-get` runs `install.sh` again) finds them. Without it they would land in the target
  dir, which cargo may rebuild.
- An up-to-date helper costs seconds (cargo's own check); only a changed helper crate or a new CEF
  version rebuilds.
- At run time the helper needs nothing else next to it: it is linked with `-rpath $ORIGIN`, but the
  app starts it with `LD_LIBRARY_PATH` set to the runtime folder (section 9), so the bare binary
  alone in `build/` starts (tested: the installed app's `--screenshot` with only `FORZA_WEB_RUNTIME`
  set).

*Why the installer builds it:* nothing else can deliver the helper to a user. There are no prebuilt
releases and `ritz-get` clones the repo and runs `install.sh`, so without this step themes could only
work in a developer checkout (the first real test on an installed app showed "the forza-web helper
was not found"). *Why non-fatal:* the app must never depend on Chromium's build tools; a machine
without cmake or ninja gets the app, and themes the day it gets them (the next update builds the
helper). *Cost* (measured on the dev machine with the distribution already on disk): see "Delivery
through the installer" in section 9. The Theme page's message when the helper is missing says what
to do (`host::helper_not_found`, one place).

Dependencies added: **main crate** (Linux only): `libc` (monotonic clock, one `read`) and
`memmap2` (the shared mapping); both were already in the dependency tree (sctk, wayland-backend),
so nothing new is compiled. `memmap2` over raw `mmap`: less unsafe code. **forza-web**: `cef`
(pinned `=158.0.0`, `default-features = false`), `memmap2`, `libc`.

### Build and run

```sh
# once: the helper (needs the CEF distribution; see section 9). Release: the numbers
# below were measured with it.
export CEF_PATH=$HOME/tmp/forza-cef          # optional; without it the build downloads into target/
cargo build --release -p forza-web           # needs cmake, ninja, a C++ compiler, network (first time)

# the app, as usual (no Chromium involved)
cargo build

# an HTML theme on the overlay (config: overlay.renderer "Html", overlay.theme "<id>")
cargo run -- --install-theme assets/themes/example      # once
```

(The spike's switch `FORZA_OVERLAY_WEBTEST=1` and `FORZA_WEB_URL` were removed in I7, and
`FORZA_OVERLAY_WEBTEST_FINISH` is now `FORZA_OVERLAY_THEME_FINISH=1`: a `glFinish` after the upload
and after the draw, to see their true GPU cost; it changes pipelining. The other variables are in
"Finding the helper and the runtime" (section 3).)

### Installing a theme (D113)

Three ways, all ending in `htmltheme::install_in(base, source)` (`src/htmltheme/mod.rs`), so every
way has the same checks: the **Install theme…** / **Install from folder…** buttons on the Theme page
(a file dialog on a thread of its own, then the install on that thread; the page polls a channel;
see the "Install theme…" row in `overlay.md` for the flow, the non-blocking rule and the why), a
`.zip` or folder **dropped on the window** while the Theme page is shown (X11 and Windows only:
winit 0.30 has no file drop on Wayland), and `--install-theme <folder or .zip>` on the command line.
Copying a folder into `<app data>/themes/` by hand also works (**Refresh**), also into a subfolder of it (D114, below).

What `install_in` does, found by reading it for D113 and unchanged: it validates, copies into a
staging folder next to the themes (`.installing-…`, same filesystem), validates the staged copy and
renames it to `themes/<id>/`. An existing theme with the same id is renamed aside first, replaced,
and the old copy deleted (put back if the swap fails); `Installed::replaced` says it happened (the
UI says "Updated", the command line "Updated theme"). A refusal leaves nothing behind and the old
install as it was. There is no version comparison: installing an older version over a newer one
works. *Zip as a trust boundary:* every entry is checked in a first pass before anything is written:
`enclosed_name()` (no `..` climbing out, no absolute path) plus the entry's raw name for a leading
`/`, `\` or `C:`, symbolic links refused, the entry count capped (10 000), the declared total capped
(256 MiB), and again while writing the bytes actually copied are counted (`Budget`, so a zip that lies
about its sizes is stopped). Folder installs refuse symbolic links and anything that is not a plain
file or folder, with the same caps. The folder name is the manifest `id`, which `check_id` limits to
lower-case letters, digits and `-`/`_`, so a hostile id cannot name a path either. Nothing in the
install runs the theme's JavaScript; it runs only when the theme is chosen and the overlay draws it,
with the network off unless the user switches it on for that id (a new install never does).

### Themes in subfolders of the themes folder (D114, 2026-12-02)

The user asked: "Make the program search subfolders in the theme directory aswell." A theme may
sit in a grouping folder (`themes/my-pack/cool/theme.json`, up to four levels below `themes/`) and
works everywhere a top-level one does: the picker, loading, the overlay, test mode, the settings
page. One scan (`walk` / `theme_dirs` in `htmltheme/mod.rs`, std only) feeds both `list_in` and
`load_in`, so the list and a lookup by id always agree; everything else already takes the `Theme`
(with its `dir`) from `load` / `resolve`, so no other code builds `themes/<id>` itself.

- **A folder with a `theme.json` is a theme and is not entered; a folder without one is a grouping
  folder and is entered.** *Why:* a theme's own subfolders are its assets, and a stray
  `theme.json` in them (a bundled sample, a vendored library) must not turn up as a second theme.
  This changes one thing: a direct child with no `theme.json` used to be listed as an invalid
  theme ("there is no theme.json…"); it is now a grouping folder and, when it holds no theme,
  silently yields nothing.
- **The id rule is unchanged:** the manifest `id` must equal the name of the folder that holds the
  `theme.json`, wherever that folder is. (The saved settings, network permission and `overlay.theme`
  all key on the id alone, so nothing about the path leaks into them.)
- **Duplicate ids: the top level wins, then the first path in sorted order.** The others are listed
  as invalid ("is already used by the theme in …, which is used instead") and cannot be chosen.
  *Why:* two themes behind one id cannot both be what `overlay.theme` means, and a rule that only
  looks at the path order makes the result the same on every start and the same in the list and in
  `load_in` (which tries `themes/<id>` first, as a fast path that is also the top-level-wins rule).
- **Skipped at every level:** folders starting with "." (a half-finished install), plain files, and
  symbolic links to a folder without a `theme.json` of their own (not followed, so a link cannot
  lead the scan out of the themes folder or loop). A symlinked *theme* folder (a developer's
  checkout linked in) still works, as before. The depth cap (`MAX_SCAN_DEPTH` = 4; a direct child is
  level 1) bounds the scan.
- **Install still puts a new theme at the top level, but an existing theme of the same id is
  replaced where it is** (`finish`, via `find_dir`). *Why:* installing an update over a theme the
  user had filed in a pack must not create a second copy that shadows it (top level wins) or that
  the list marks invalid. If a *grouping* folder at the top level already has the new theme's id as
  its name and holds other themes, the install is refused ("the folder … holds other themes and is
  in the way…"): replacing it would delete them.

### The shipped themes

The binary embeds three themes (`include_bytes!` in `htmltheme/mod.rs`):
`example` (`assets/themes/example/`), `example-minimap` (`assets/themes/example-minimap/`, which
places the app's minimap) and `example-data` (`assets/themes/example-data/`, I18: it asks for all
five kinds of data on request and draws a map and a power curve with them). On the Theme page's first
visit with no theme installed, `install_example()` installs all three; an existing install is not touched by a visit. A test checks that the repo folder of
each of the three is exactly what is embedded and installs, and that no embedded file has `http(s)://` in it.

## 2. The helper process `forza-web`

The helper (`crates/forza-web`) has two modes. **Theme mode** (`--forza-theme-dir` given) runs a theme
folder and talks to the app over JSON lines on its stdin and stdout; the app always uses it, and this
section is its contract. **Dev mode** (phase A, the spike's mode: no `--forza-theme-dir`, the built-in
test page or `--forza-url`, one raw byte per frame on stdout) still exists for running the helper by
hand; the app never starts it that way.
*Why two modes and not one protocol:* the first app read raw bytes from the helper's stdout, and the
shipped overlay code had to keep working until the JSON channel replaced it.

### Command line and exit codes

```
forza-web --forza-shm=PATH --forza-size=WxH --forza-profile=DIR
          [--forza-runtime=DIR] [--forza-chromium-flags=a,b=c]
          [--forza-url=URL]                                   (phase A only)
          [--forza-theme-dir=DIR [--forza-page=REL] [--forza-allow-network]
                                 [--forza-report-delivery] [--forza-wait-settings]
                                 [--forza-report-layout]]
```

| Argument | Meaning |
|---|---|
| `--forza-shm`, `--forza-size`, `--forza-profile`, `--forza-runtime`, `--forza-chromium-flags` | As in the spike. Each helper needs its **own** `--forza-profile` folder; the helper removes it on exit. |
| `--forza-theme-dir=DIR` | Turns on theme mode. DIR is the theme folder; it must be an existing folder (else exit code 2). It is canonicalized once at start (symlinks resolved). |
| `--forza-page=REL` | The page to open, relative to DIR. Default `index.html`. An absolute path, `..`, a backslash or NUL is refused at start (exit code 2). A page that does not exist is not an error at start: the helper shows an empty transparent frame, sends `loaded` with status 404 and an `error` of kind `not-found`. |
| `--forza-report-delivery` | A flag without value (I8). The helper sends a `delivered` line after the page has handled a data frame. Used by `--screenshot`; the overlay does not pass it. |
| `--forza-wait-settings` | A flag without value (I15). Before the browser is created, wait up to 5 s for the first `settings` line and hand its text to the render process, so the page has `forza.settings.values` at its first script. Without the line the page starts with `{}` and a warning is printed. The app always passes it. |
| `--forza-report-layout` | A flag without value. The page is a settings page shown in the app: its `forza.js` gets the layout reporter, and the helper passes its reports on as `layout` lines (below). The app passes it for `Page::Settings` only. |
| `--forza-allow-network` | A flag without value. Lets the page use http, https, ws and wss **to addresses outside this machine and the local network**, through the helper's own allow-list proxy; everything else stays blocked ("Blocking (D15)"). The app passes it only for a theme that asked for network access and that the user allowed. |

Exit codes: 0 after `quit`, EOF on stdin or a closed control channel; 2 usage error (bad
argument, theme folder or page); 3 shared memory or profile folder could not be opened; 4 CEF
initialize failed (runtime missing, or no display); 5 the theme scheme, the browser or (with the
network granted) the proxy could not be created. A line on stderr says which. *Why the proxy is
fatal:* without it the granted network would be open, not allow-listed.

**A display connection is needed, unless the platform is headless.** Chromium initializes its
windowing platform even offscreen; without a display and without `ozone-platform=headless` the
helper exits with code 4 (`CEF initialize failed`). **The app always passes
`ozone-platform=headless`** (since I23; `host::chromium_flags`, unless `FORZA_WEB_FLAGS` names a
platform itself), so the helper has no display connection at all in every mode. Started by
hand, pass `--forza-chromium-flags=disable-gpu,ozone-platform=headless`. No window appears
either way. *Why also for the overlay:* with the Wayland platform Chromium leaves the GPU process
without its seccomp filter (see "The sandbox (I23, D24)").

### The control channel

The channel is the helper's **stdin** (app to helper) and **stdout** (helper to app). In theme
mode both carry **JSON lines**: one JSON object per line, UTF-8, `\n` terminated (a `\r` is
ignored). Nothing but protocol lines is ever written to stdout (the helper keeps a private copy
of the original stdout and points fd 1 at stderr, so Chromium's own logging cannot get into the
stream). Every object has a member `"t"`, its type. Unknown members are ignored. A line the
helper cannot parse, an unknown type, or a bad value is answered with an `error` message (kind
`command`) and otherwise ignored; it never ends the helper. stdout is written by a thread of its
own behind a queue of 1024 lines, so a slow app never blocks Chromium; if a write fails (the app
closed its end) the helper shuts down.

In phase A mode (no `--forza-theme-dir`) stdout is **not** a protocol: one raw byte per frame,
non-blocking, no message lines. stdin there accepts `size W H` and `quit`; the JSON commands and
those two plain words are accepted in both modes.

#### App to helper (stdin)

| Line | Meaning |
|---|---|
| `{"t":"data","d":<any JSON>}` | A data frame. `d` is opaque to the helper (normally an object; any JSON value is passed on verbatim) and becomes `forza.data` in the page. See "Ordering, latest wins, ack". |
| `{"t":"resize","w":W,"h":H,"scale":F}` | Resize the view to W x H CSS px (1..=7680 x 1..=4320 for the picture, else an `error` of kind `command`). `scale` (I16, optional, 0.5 to 4, default 1) is the device scale: the picture is ceil(W*F) x ceil(H*F) px. The plain line `size W H` still works. |
| `mouse_move`, `mouse_button`, `mouse_leave`, `wheel`, `key`, `char`, `focus`, `copy` | Input for a settings page shown in the app (I16), see "The settings page in the Theme page" (section 7). |
| `{"t":"settings","rev":N,"s":{...}}` | The theme's settings (I15): `rev` a number, `s` an object, both required. The helper keeps the newest text, delivers it to every page of the browser (`forza.settings`) and again after every page load, and uses it for a page created later. Sent first, before any other command, and again after every change; the app skips steps (newest wins), so a rev may jump. |
| `{"t":"static","k":"<kind>","d":{...}}` | On-request data (I18): `k` is one of `roads`, `pois`, `raceLines`, `route`, `powerCurves` (`ctl::STATIC_KINDS`; any other kind, or a `d` that is not an object, is an `error` of kind `command`), `d` the kind's object, kept as raw text. **Not latest-wins:** every line is delivered, in order with the other commands, to every page of the browser as `forza.msg ["static:<kind>", text]`, also while paused (like `settings`); the page keeps the latest value of each kind. There is no line-length limit on this side (the app's biggest, `raceLines` of the real map, is about 1 MB; see "The data frame and data on request"). The helper does not keep it: a page that loads again has none until the app sends it again, which it does on every `loaded` (the app, not the helper, knows whether a theme asked). |
| `{"t":"pause"}` | The overlay is hidden: stop painting, stop delivering data. |
| `{"t":"resume"}` | The overlay is shown again: paint a fresh frame at once. |
| `{"t":"reload"}` | Reload the page (the theme's files changed). The newest data is in `forza.data` when the new page starts. |
| `{"t":"quit"}` | Exit now (the plain word `quit` also works). Closing stdin does the same. |
| `{"t":"reply","id":N,"ok":true,"result":<JSON>}` or `{"t":"reply","id":N,"ok":false,"error":"text"}` | The answer to the page call with that `id`. `id` and `ok` are required. It is handed to the page, which ignores ids it does not wait for. |

#### Helper to app (stdout)

| Line | When, and fields |
|---|---|
| `{"t":"ready","protocol":1,"api":"1.3","sandbox":"namespace"}` | Once, after CEF started and the browser was created, before the page has loaded. `protocol` is the version of this channel, `api` the script API version (`forza.version`). **`sandbox`** (added in I23, additive): `"namespace"`, `"setuid"` or `"off"`, Chromium's sandbox in this helper; with `"off"` a second member **`sandbox_why`** holds the reason in one sentence (see "The sandbox (I23, D24)"). The app may send commands before `ready`: the pipe holds them and they are handled in order. |
| `{"t":"frame"}` | A new frame is in the shared memory (replaces phase A's raw byte). Coalesced: at most one is queued, so it means "at least one new frame". |
| `{"t":"loading"}` | A main frame starts loading a document (first load, `reload`, a navigation). Added in I13 (additive): what the previous page asked of the app (the minimap's place) is gone. |
| `{"t":"loaded","url":"forza-theme://theme/index.html","status":200}` | A page finished loading (also after `reload`). `status` is the status of the main document (404 for a missing page). |
| `{"t":"call","id":N,"name":"...","payload":<JSON>}` | The page called `forza.call(name, payload)`. `id` is unique per page load. Answer with a `reply`, or ignore it (the page's promise rejects after 30 s). `name` is 1 to 128 bytes, `payload` defaults to `null`, the page's whole message is at most 256 KiB. |
| `{"t":"console","level":"debug"\|"info"\|"warning"\|"error","msg":"...","src":"url","line":N}` | A `console.*` call or a script error of the page (`console.log` arrives as `info`, `console.warn` as `warning`). |
| `{"t":"blocked","url":"...","why":"...","navigation":false}` | A request was refused by the rules in "Blocking". `navigation` is true for a navigation of a frame. With the network granted the proxy reports too, with `url` `proxy:host:port` and `why` `not requested by the page` or `resolves to a local address`. The URL is the page's own text: show it in a problem list, never act on it. |
| `{"t":"error","kind":"...","msg":"..."}` | A problem. `kind`: `command` (bad line from the app), `call` (a page call the helper refused), `not-found` (a theme file or page that does not exist or was refused), `load` (the page failed to load; the helper then shows `about:blank`), `renderer-terminated` (the page's process crashed or was killed: the page is gone, the helper is alive; send `reload`). |
| `{"t":"cursor","c":"pointer"}` / `{"t":"selection","text":"..."}` | I16: the pointer the page asks for (a fixed set of names, only when it changes) / the answer to `copy`. |
| `{"t":"layout","h":N,"up":bool,"down":bool}` | Only with `--forza-report-layout`: the settings page's content height in CSS px (a whole number, 0 to 100000) and whether the wheel can still scroll something under the pointer up / down. Sent when it changes, at most 40 per second (`layouts` budget; no `suppressed` line). The text comes from the page's own script, so it is parsed strictly again (`ctl::layout_line`) and the app validates it a third time. See "Height and wheel". |
| `{"t":"resized","w":W,"h":H}` | The first frame of the new size was published (after `resize`). |
| `{"t":"paused"}` / `{"t":"resumed"}` | `pause` / `resume` took effect. |
| `{"t":"delivered","ns":N}` | Only with `--forza-report-delivery` (I8, the screenshot mode): the page's `onData` callbacks for the data frame sent last have run (the page's `forza.ack` arrived), `ns` on the helper's monotonic clock. |
| `{"t":"suppressed","what":"console"\|"blocked","n":N}` | Rate limit, below: N messages of that kind were left out since the last one that was sent. |

**Rate limits** (a page is not trusted and must not be able to flood the app), per second:
`console` 200 lines; `blocked` plus the `error` kinds `call` and `not-found` together 50;
`call` 500 (a call over the limit is not passed on, its promise is rejected at once with `rate
limited: too many forza.call messages`). Over the limit, messages are dropped and counted; the
next one of that kind that gets through is preceded by a `suppressed` line. Calls over 256 KiB,
with a bad name or with a payload nested deeper than 126 levels never reach the app (`error` of
kind `call`), but the page is answered: the helper sends the refusal as a `reply` with the call's
id (taken from the start of the message, `ctl::call_id`), so the Promise rejects at once.
*Why the depth is checked in the helper:* the app reads each line with serde_json, whose limit
is 127 levels for this line (the payload plus the line's own object), and a line it cannot parse
is dropped without a reply, so the page's Promise would hang until its 30 s timeout. The helper's
`RawValue` accepts any depth, so `ctl::call_line` counts the nesting itself
(`ctl::MAX_PAYLOAD_DEPTH` = 126, iterative, a test keeps it equal to what serde_json reads) rather
than raising the app's limit.

#### Ordering, latest wins, ack

* Lines of one direction are processed in order, with one exception: `data` is held in a one-slot
  mailbox (next point) and `reply` and `reload` go past it.
* **Latest wins.** The helper keeps only the newest `data` line it has not yet delivered; a newer
  one replaces it. Only one frame travels to the page's process at a time: the page's process
  acknowledges each one (internally `forza.ack`) and only then is the newest pending one sent.
  If the page is slow, the frames in between are dropped, never queued. Measured: a burst of
  3000 frames ended on the newest and delivered 29 of them, in order. If no ack comes within 1 s,
  the next frame is sent anyway (a page that was reloaded or crashed must not stall the data).
  The app can write one data line per telemetry packet (about 60 per second) and needs no
  throttling.
* Delivery to the page: `forza.data = d`, then every `onData` callback in registration order, on
  the page's main thread, once per delivered frame (not once per `data` line).
* `data` lines received while paused are **discarded**, not kept. After `resume` the next line is
  delivered normally. *Why:* a hidden overlay shows nothing, and the app sends a current frame
  on show anyway, which is cheaper than keeping a stale one. The newest data survives a `reload`
  (the renderer process keeps it; a crashed page starts without it).

#### Pause, resume, resize

* `pause`: CEF `was_hidden(true)`. Chromium stops its frame scheduling, `requestAnimationFrame`
  stops, no frame is painted and no `frame` line is written. The helper answers `paused`.
  **Measured: 0.00 % of one core for the whole helper tree** (9 processes, 0 frames, the
  shared-memory frame counter unchanged), against 9.4 % while running a page that repaints every
  frame (60.1 frames/s) and 0.25 % for a page that does not repaint.
* `resume`: `was_hidden(false)` plus an invalidation of the whole view, so a fresh frame is painted
  even when the page itself would not repaint (a static page). **Measured: the first new frame
  1 ms after sending `resume`** (2 ms for a static page); 60.0 frames/s again afterwards.
* `resize`: the view size changes, frames of the old size are not published any more (except
  one that was already being painted when the command arrived), and the first frame of the new
  size is published with its own width and height (the slot header carries them; `proto.rs` is
  unchanged). Then `resized` (sent for the frame whose size equals the requested one, never for
  an old-size frame), then the usual `frame`. The app must use each frame's size from the
  header, never assume the requested one. **Measured:** 800x600, 1920x1080, 3840x2160 and back to
  1280x720 each gave a correct first frame after 13 to 31 ms. A `resize` while paused takes
  effect on `resume`. Scale factor is 1, so px = CSS px.

#### Exit behaviour

The helper exits when stdin reaches EOF, on `quit`, when it cannot write to stdout, or when its
browser is closed. It closes the browser first so every Chromium child process ends with it.
**Measured: 0.06 s from closing stdin to the exit of the helper, with all 9 child processes gone**
(the process tree was walked), the profile folder removed and the shared-memory name unlinked;
`quit`: 0.06 s; the app closing the read end of stdout: 0.12 s. If the app is killed the OS closes
the pipes and the same happens. Popups, downloads, dialogs and permission prompts of the page
never keep it alive.

### Shared memory and the picture (architecture)

The shared-memory layout, the seqlock, the helper's frame production and the GL drawing below are
still how it works. What changed in I7: the wake-up is the JSON `frame` line, not a raw byte; the
overlay class is `WebHub`, not `WebLayer`; the app has its own reader thread instead of a calloop
`Generic` source on the pipe; the helper is started from the config, not from a switch.

```
 app process                                          forza-web (browser process) + CEF children
 ------------                                         ------------------------------------------
 overlay thread (calloop)                              CEF UI thread: on_paint(BGRA, premultiplied)
   |  spawn at first configure ------------------->      |  copy into the slot that is not "latest"
   |  stdin  "size W H" / EOF = quit ------------->      |  publish (seqlock), then write 1 byte to stdout
   |<- stdout pipe: 1 byte per frame (calloop Generic, level-triggered)
   |  read newest slot from /dev/shm file  <======== shared memory (mmap, 2 slots, sparse, 8K capacity)
   |  glTexSubImage2D(full frame) -> quad -> swap
```

**Shared memory** (`proto.rs`): a file `/dev/shm/forza-web-<app pid>` of 4096 (header) + 2 slots of
(64 + 7680x4320x4) bytes, sparse, so only touched pages cost memory (about 2 x 33 MB at 4K). The
helper always fills the slot that is not `latest`, bumps the slot's `seq` to odd before and even
after, then publishes `latest` and a frame counter. The reader checks `seq` after its upload and
drops a torn frame (seen once in 8,000 frames at 4K by the spike, once in 2,400 by QC, once in
about 4,500 frames after the fixes). A torn frame is **never drawn**: the overlay's draw (`WebHub`) retries
the upload once at once (a torn read means the helper has published a newer frame meanwhile),
and if that is torn too it returns without drawing, so the caller neither swaps nor requests a
frame callback (the frame-pacing rule of `overlay.md`, "Frame pacing (D17)": a callback is
requested only for a frame that is committed). The layer stays dirty and the helper's next
wake-up presents a good frame. The texture holding the torn upload is also not drawn until a good
frame replaced it (`tex_torn`). `torn` in the stats line counts these reads.
*Seqlock orderings* (the standard rules, each named in a comment in `proto.rs`): the writer
stores `seq` odd, then `fence(Release)` (no data store may become visible before the odd value;
a Release store alone would not guarantee that), then the data, then stores `seq` even with
`Release` (all data is visible before the even value); the reader loads `seq` with `Acquire`
before the data and re-reads it after a `fence(Acquire)`. The first version used a `fetch_add`
for the odd store, which has no such barrier on weakly ordered CPUs (x86 hides it). The pixel
copy itself is a plain memcpy racing with the writer, the usual seqlock caveat: the bytes are
only uploaded after the check, never interpreted.
*Why two slots + seqlock, not a lock:* the copy takes 0.6 ms (1080p) to 2.3 ms (4K); a mutex would
make the overlay thread wait on Chromium's UI thread. *Why a name in /dev/shm:* the helper opens it
by path (no fd inheritance through Chromium's process launcher) and **unlinks the name once both
sides have mapped it**, so a crash of either side leaves nothing behind. The app also unlinks on
drop and when the helper's pipe closes (a helper that died before mapping, e.g. missing runtime).
The app creates the file with `create_new` (`O_EXCL`) + `O_NOFOLLOW` and mode `0600`, because
the name is predictable and `/dev/shm` is a world-writable sticky directory: it never opens a
file or symlink somebody else put there. If the name exists (a leftover of an app with the same
pid that was SIGKILLed before the helper unlinked it) the app removes it once and retries.
*Why not `memfd`:* it would be nicer (no name at all) but the helper would have to inherit the
fd through Chromium's process launcher; the path is less code. *Untested:* a small `/dev/shm`
(containers, Flatpak): the mapping is 2 x 132 MB sparse, so a `/dev/shm` smaller than that may
fail on the first large frame (SIGBUS on a full tmpfs), not at creation.
*Windows (I19):* the transport sits behind `proto::Shm` (`init` / `publish` / `latest` / `pixels` /
`still_valid`); only the creation and mapping (`host.rs`, `proto::win`) and the helper's `main` differ,
see "Windows" (section 12).

**Wake-up (dev mode; in theme mode it is the `frame` line of the control channel, read by the host's reader thread):** the helper's stdout (a pipe). One byte per published frame; the helper writes it
non-blocking, so a slow app never stalls Chromium. The app polls the read end as a calloop
`Generic` source, so the overlay thread sleeps in the event loop it already has and each helper
frame wakes it directly, exactly like the listener's ping does for the HUD (no extra thread). The
helper keeps a private copy of its original stdout and points fd 1 at stderr, so Chromium's own
logging cannot corrupt the byte stream.
*Why stdout/stdin and not an eventfd or socket:* std-only on the app side (`Command` pipes), no fd
inheritance, and EOF on stdin is the "app is gone" signal for the helper.

**Frame pacing:** CEF's `windowless_frame_rate` is 60, so frames arrive at ~60 per second (1201 per
20 s measured) and only when the page repaints. The overlay renders per helper frame, under the
existing rule "a new frame waits for the previous frame callback", swap interval 0; frames are never
scheduled at the monitor's rate. A page that does not repaint costs nothing: the static page
produces 1 to 2 frames in total and 0.0 % CPU in the whole helper tree.

**Drawing:** one RGBA8 texture the size of the surface. The helper's BGRA bytes are uploaded as
`RGBA` and swizzled in the shader (`.bgra`), so no `GL_BGRA` extension is needed (works on desktop
GL 3.3+ and GLES 3). One full-surface triangle strip from `gl_VertexID` (no buffers), blend
`ONE, ONE_MINUS_SRC_ALPHA` over a cleared transparent buffer (premultiplied, as Wayland expects).
The texture is freed with the context current, in `Overlay::drop`, before the painter goes
(the drop order the overlay already requires). Everything touched by `GlParts::draw` is set
explicitly, so the egui painter's leftover state does not matter. `Gl::make_current` (NVIDIA draw
buffer fix) is unchanged and used. The sampler uniform is set once when the program is built, not
per frame. `GlParts::draw` leaves BLEND enabled (`ONE, ONE_MINUS_SRC_ALPHA`), the viewport,
transparent clear colour and the disabled scissor / depth / cull state changed; it does **not**
restore them (the egui painter sets its own before it draws, and a restore needs a state query
per frame). A later phase that draws egui's minimap over or under this quad in the same frame
must set what it needs first; this is stated at the function.

### Profile directory and single-instance behaviour

**What went wrong in the first version** (found by QC). `Settings` set neither `root_cache_path`
nor `cache_path`, and CEF warned: "Please customize CefSettings.root_cache_path ... unintended
process singleton behavior". Observed consequences:

- Every helper used CEF's default profile, `$XDG_CONFIG_HOME/cef_user_data` and
  `$XDG_CACHE_HOME/cef_user_data`, shared by all instances and left behind (about 13 MB: Safe
  Browsing, component caches, `First Run`, `Local State`, `chrome_debug.log`).
- A **second helper started while one was running** printed `Opening in existing browser
  session.` and then failed with `forza-web: CEF initialize failed`; the **first** helper then
  opened a real Chromium window, `chromium-browser 'New Tab - Chromium'` (seen in
  `swaymsg -t get_tree`): the second instance had handed its command line to the first. On a
  real desktop that is a browser window over the user's game.
- After both apps were SIGTERMed, 10 helper processes were still alive 60 s later.
- The helper created an empty `extensions` folder **next to its own binary**, which also needs a
  writable install folder.

**What the helper does now.**

- **Every helper has its own profile folder**, passed in by the app as `--forza-profile=DIR` and
  used for both `root_cache_path` and `cache_path` (a `cache_path` equal to `root_cache_path`
  puts the default profile in that folder). The app picks
  `<app data folder>/web-profile/<app pid>-<n>` (`n` counts helpers started by this process;
  the app data folder is `config::app_data_dir()`, `~/.local/share/ForzaTelemetryV3`, which
  respects `XDG_DATA_HOME` and `FORZA_DATA_DIR`). *Why not `/tmp` or `/dev/shm`:* both are RAM
  (tmpfs); the profile is a few MB but there is no reason to spend RAM on it. *Why per helper,
  not one shared folder:* Chromium's profile lock (`SingletonLock`) lives in the folder, so two
  helpers sharing one is exactly the double-start failure above; distinct folders make the two
  instances independent, and nothing is left in `cef_user_data` any more.
- **The folder is removed when the helper ends:** the helper removes it itself on a clean exit
  (only a folder directly inside a directory named `web-profile`, so a stray argument cannot cost
  files), the app removes it when it drops the web layer or sees the helper gone, and **at every
  spawn the app removes the `web-profile/<pid>-*` folders whose pid is no longer alive**
  (`kill(pid, 0)`), because a SIGKILLed app and helper cannot clean up. A pid that was reused by
  an unrelated process keeps its stale folder until that process ends (disk space only).
- **`on_already_running_app_relaunch` returns true** ("handled, do nothing") and `--no-first-run`
  is set, so even if a second process ever did find a locked profile, no window opens. Belt and
  braces: with distinct profiles the path should never be taken.
- **`--disable-extensions`** makes the empty `extensions` folder next to the binary go away.
  What creates it is most likely Chromium's external-extensions directory (`<exe dir>/extensions`),
  which Chromium creates when it resolves the path at extension-system start-up; that is from
  memory of Chromium's source, not verified. What was verified is the effect: with the switch the
  folder is not created (removed, run, absent), without it it appears next to the helper binary
  (`target/release/extensions`, not next to the runtime folder).
  *Why it is fine to switch extensions off:* nothing in an overlay theme uses them.
- Background work switched off, each by a one-word switch: `--disable-background-networking`
  (Chromium's switch for background requests such as component, Safe Browsing and
  optimisation-guide fetches), `--disable-component-update` (no component updater),
  `--disable-sync`, `--no-default-browser-check`. A theme's own network access is a later phase (off by default
  there); no request blocking is built now. Safe Browsing and the optimisation-guide model
  folders are still created in the profile but stay empty (0 KB).

**Weight of the profile folder, running** (after the fixes, one helper, 8 s): **2.4 MB**, 155
files (`Default` 2.2 MB: the GPU/Dawn caches and a few databases, `GPUPersistentCache` 100 KB,
`segmentation_platform` 96 KB); 2.3 MB with `disable-gpu`. It is gone after the run. Nothing is
written to `XDG_CONFIG_HOME` or `XDG_CACHE_HOME` by the helper (checked with both redirected:
no `cef_user_data`, no `chrome_debug.log`). The switches were set together; only
`--disable-extensions` was isolated.

**Alloy runtime.** CEF 158's header (`cef_types_runtime.h`) says windowless rendering **always
uses Alloy style**; the helper's browser is already Alloy style, and the Chrome-style window
UI is never created. The switch that used to select the old runtime at start-up
(`--disable-chrome-runtime`) is accepted in 158 without any message in the log but **changes
nothing**: the profile had the same size (2400 KiB, 155 files) with and without it, so the
profile content is not decided by the browser style. There is no flag-level way to shrink the profile
further this way; it is not used.

**Double start, result** (headless sway, `XDG_*_HOME` redirected, two apps with
`FORZA_OVERLAY_WEBTEST=1` at once on the same output): both helpers start, both log frames
(first frame 0.41 to 0.60 s), the screenshot shows the page, `swaymsg -t get_tree` lists only
the two apps' own (hidden) windows and the backdrop **before and after**, no Chromium window.
SIGTERM to both apps: all 20 processes (2 apps, 2 helpers, their CEF children) gone after 0.5 s,
no forza file in `/dev/shm`, `web-profile/` empty. SIGKILL to both apps: same, 0.5 s. SIGKILL to
the apps and all their helper processes: the two profile folders stay, and the next app start
logs and removes both.

### Serving the theme (the `forza-theme` scheme)

The page is opened as `forza-theme://theme/<page>`. Theme files are **not** loaded from `file:`
URLs: the helper registers its own scheme (standard, secure, CORS enabled, `fetch` allowed) and
answers requests for it itself from the theme folder. *Why a scheme:* the page then has a real,
secure origin (`forza-theme://theme`), so ES modules, `fetch()` of its own files, web fonts and
`blob:` URLs work as on a web page, while `file:` can stay blocked completely (a `file:` page can
read any file the user can). The helper does not parse `theme.json` or anything else of the
theme: it serves bytes and a MIME type.

**Path rules (a trust boundary: the URL is the page's).** A request is answered only if:

1. the URL is `forza-theme://theme/...` exactly (host `theme`, no user info, no port); anything else
   is refused and reported as `blocked`;
2. the path, percent-decoded, has no `..` segment, no absolute start (`//etc/passwd`), no NUL, no
   backslash and no `:` segment, in any spelling (`%2e%2e`, `..%2f`, `..%5c` included). Query and
   fragment are ignored;
3. the file, after `canonicalize` (which resolves every symlink), lies inside the canonical theme
   folder (`starts_with(root)` by path components, so `/theme-evil` is not inside `/theme`) and is a
   regular file of at most 64 MiB. A symlink inside the theme pointing to another file inside it
   works; one pointing out is refused. A directory is refused (no listing, no implicit
   `index.html`).

Everything refused or missing gets **404 with the body `not found`**, and an `error` of kind
`not-found`: the same answer for "does not exist" and "refused", so the page cannot probe the
file system. Files are read per request with `Cache-Control: no-store`, so a changed file is
picked up by `reload`.

MIME by extension: html/htm `text/html`, js/mjs `text/javascript`, css `text/css`, json/map
`application/json`, svg `image/svg+xml`, png, jpg/jpeg, gif, webp, avif, ico, woff, woff2, ttf,
otf, txt `text/plain`, xml, wasm `application/wasm`, mp3, ogg, wav, mp4, webm; anything else
`application/octet-stream`. Text types are served as **UTF-8**, set as the response's charset
(Chromium ignores a `Content-Type` header given in CEF's header map; without the charset a page
is decoded as windows-1252 and `ü` shows up as `Ã¼`). `X-Content-Type-Options: nosniff` is set.

### The `forza` script API, version 1.3 (helper side)

`assets/theme-api/forza.js`, embedded in the helper with `include_str!` (rebuild the helper after
changing it). It is **one function expression** `(function (send, sendLayout) { ... })`; `sendLayout` is given only to a settings page shown in the app (the layout reporter, section 7).

**Injection.** In CEF's render process (the helper binary started again as `--type=renderer`),
`RenderProcessHandler::on_context_created` runs for every new JavaScript context. For a frame
whose URL is `forza-theme://theme/...` the helper does `V8Context::eval` of the file (the result is
the function), calls it with `send`, a native function the helper creates, and keeps the function
it returns, `deliver(kind, json)`, in Rust. This happens **before any script of the page runs**,
in the page's own context, so `forza` exists at the first line of a module script. The page gets
only `window.forza`: `send` and `deliver` are an argument and a closure variable, not globals
(verified: no `send`, `deliver` or `__forza` on `window`). Other frames (`about:blank`) get no API.

```
forza.version          "1.3"
forza.data             latest data object (the "d" of the app's data line), null before the first
forza.onData(cb)       cb(data) for each data object that arrives from now on; returns unsubscribe()
forza.call(name, p)    send {name, payload} to the app; Promise of the app's reply (its result),
                       rejected on an error reply, after 30 s, over 256 KiB, or for a bad name
forza.minimap.set(o)   place the app's minimap (1.1, see "The minimap for themes"): Promise of
                       {ok:true[,warnings]}, rejected with the reason
forza.minimap.clear()  take it away
forza.minimap.follow(element[, o])   keep it on a DOM element; returns stop()
forza.settings.values  the theme's saved settings (1.2, see "Theme settings"): a frozen object
forza.settings.set(name, value) | set({...})   Promise of {changed:[names]}
forza.settings.remove(name | [names]) / reset()   same Promise
forza.settings.onChange(cb)   cb(values, changedNames) after every change; returns unsubscribe()
forza.roads | pois | raceLines | route | powerCurves   data on request (1.3, see "The data frame and data on request"):
                       the latest delivery of the kind, null until it arrived (null for ever when the
                       manifest did not list it)
forza.onRequested(kind, cb)   cb(value) for each delivery of that kind; returns unsubscribe()
```

Version 1.3 (I18) only **added** the data on request: the helper command `static` (below), the
process message `forza.msg ["static:<kind>", text]` and, in `forza.js`, the five getters and
`onRequested` (`REQUESTABLE`, `requested`, `applyRequested`; `deliver` routes the `static:` names).
Version 1.2 (I15) **added** `forza.settings` (calls `settings.set`, `settings.remove`,
`settings.reset`; the app's push is the `settings` line / `forza.msg ["settings", text]`; the helper's
only changes are that line and the `extra_info` hand-over, both additive). Version 1.1 (I13)
**added** `forza.minimap`; it is built on `forza.call` (`minimap.set`,
`minimap.clear`) and keeps `forza` frozen, `send` and `deliver` private. `follow` reads the
element's rectangle and CSS corner radius with `requestAnimationFrame` and sends only when
they changed. The API also captures `console.warn`, `requestAnimationFrame`,
`cancelAnimationFrame` and `getComputedStyle` before the page runs, like the other functions.

* `forza` is frozen and defined on `globalThis` as non-writable and non-configurable: a theme
  cannot replace it by accident (assigning to it is ignored; in strict mode it throws).
* `onData` does not call back for the current value; read `forza.data` first (a page created after
  data arrived, or after `reload`, starts with `forza.data` already set). A listener that throws
  is logged with `console.error` and does not stop the others.
* The API captures `JSON.parse`, `JSON.stringify`, `setTimeout`, `clearTimeout` and
  `console.error` before the page runs, so a page that replaces them cannot break the API.
* Since I13 the app answers every `forza.call`: `minimap.set` and `minimap.clear` as described
  in "The minimap for themes", `settings.*` as in "Theme settings" (I15), anything else with the error `unknown call` (so a call with another
  name rejects at once instead of after 30 s). Add `.catch(() => {})` when the promise is not
  used, or its rejection is reported in the console.
* **Adding to the API later** (`settings` is the model, I15): add a member to `forza`; for
  something the app pushes into the page, a handler `handlers.<kind>` in `forza.js` and a new
  command type in `ctl.rs` that `browser.rs` forwards as the process message `forza.msg
  [kind, json]` (`reply` is the model). Page to app needs only a new `name` for `forza.call`; the
  helper does not change. Old themes keep working (additive); `forza.version` and `ready.api` (`ctl::API_VERSION`; a test compares it with `forza.js`) are
  where a change is announced.
* The page cannot reach anything of the helper beyond this API. The renderer process is still
  treated as untrusted by the browser process: it re-checks every `call` (size, name, JSON),
  rate limits it, and only forwards text.

### What the app has to do (the checklist, with where each point is met)

1. Start `forza-web` with `--forza-theme-dir=<theme folder>`, `--forza-page=<page from
   theme.json>`, `--forza-allow-network` only for a theme that asked for network access and that
   the user allowed, and a **separate `--forza-profile` per helper**. The app always passes `ozone-platform=headless` (see "Command line and exit codes").
2. Read stdout line by line as JSON. Wake the overlay on `frame`; take the frame's size from the
   slot header. Do not read raw bytes.
3. Send one `data` line per telemetry packet; `resize` when the surface size changes; `pause` on
   hide and `resume` on show; `reload` when the theme's files change; `quit` (or close stdin) on
   exit.
4. Answer `call` with a `reply` (or let it time out); treat `name` and `payload` as input from
   an untrusted page; never act on `console.msg` or `blocked.url`.
5. Show `ready`, `loaded`, `error` (`renderer-terminated`: send `reload` or restart), `blocked`
   and `console` in the theme's problem log; handle `suppressed`.

## 3. Host and supervisor

### Finding the helper and the runtime

`FORZA_WEB_BIN` (a file), else `forza-web` next to the app executable, else
`../release/forza-web` (a dev checkout). The runtime (the CEF files): `FORZA_WEB_RUNTIME` (that
folder as it is; it must contain `libcef.so`, a development folder has no marker), else
`<app data>/web-runtime` (filled by `htmltheme::runtime::install`, see "The runtime download
(I10)"), which must be `runtime::status()` = `Ready` (the `forza-runtime.json` marker, the same
rule as the Theme page, so a half-unpacked folder that only has `libcef.so` is "not installed";
`find_runtime` / `resolve_runtime`); it is put on the helper's `LD_LIBRARY_PATH` and
passed as `--forza-runtime`. Chromium flags: `FORZA_WEB_FLAGS` if set, else `disable-gpu` (the
helper then does not touch the real GPU; this is the default because the game owns it), plus
`ozone-platform=headless` unless `FORZA_WEB_FLAGS` names a platform (I23, see "The sandbox").
`FORZA_WEB_FLAGS=disable-gpu,no-sandbox` is the debugging opt-out from Chromium's sandbox. A missing
helper or runtime is a **fallback**, not a crash. Other variables: `FORZA_OVERLAY_DEBUG=1` also
logs the page's `console` and `blocked` lines; `FORZA_OVERLAY_THEME_STATS=1` logs, every 5 s,
frames and data lines per second and the min / median / p95 / max microseconds of paint to swap,
copy, upload and swap (`=probe` also measures packet to swap: it needs a page that paints the
packet's time, see `docs/themes/data.md` `time`).

### Host lifecycle

1. **Start** when the overlay wants a theme **and** a surface size exists (the first `configure`; the
   helper needs the size). One start = a shm file `/dev/shm/forza-web-<pid>-<n>` (`create_new`,
   `O_NOFOLLOW`, 0600), an own profile folder `<app data>/web-profile/<pid>-<n>`, the helper with
   `--forza-theme-dir`, `--forza-page` (from `theme.json`) and `--forza-allow-network` only when the
   permission above is set. Profile folders of apps that are gone are swept at each start (`remove_stale_profiles`).
   The helper's `ready` line says which Chromium sandbox it got (`Host::sandbox()`,
   `Supervisor::sandbox()`) and the reader logs it, **once per helper start**: `overlay: theme
   helper: Chromium's sandbox is on (namespaces)`, or `... is OFF, the theme runs without it: <why>`.
2. **Events** come from a reader thread (JSON lines, each line capped at 512 KiB and texts at 300
   characters, control characters removed: the page is untrusted) through a calloop channel that
   wakes the overlay. Every event carries the host's generation, so a late event of a dead helper is
   ignored. A `call` from the page is answered at once: `minimap.*` and `settings.*` as in "The
   minimap for themes" and "Theme settings", any other name with `{"ok":false,"error":"unknown call"}`.
3. **Supervision.** No `ready` within 15 s, the helper exiting, or `renderer-terminated`: restart
   after 1 s, then 2 s; the third failure in a row gives up (a run of 60 s of frames resets the
   count). A `load` error or a 404 for the page gives up at once (restarting cannot help).
   Giving up sets `Fallback(reason)` and logs **one line**: `overlay: theme "<id>" can't be used:
   <reason>; drawing the built-in HUD instead`. The same happens for a missing helper, runtime,
   theme or page. Changing the theme or the renderer in the config clears the failure count.
4. **Stop** (renderer back to Internal, theme changed, app exit, drop of the host): `quit`, close
   stdin, wait up to 3 s, then kill; reap the process; remove the profile folder and the shm name.
   Everything is cleaned on `SIGTERM` as well; if the app is `SIGKILL`ed the helper sees EOF on
   its stdin and exits by itself (measured, "Proof" below).
5. **Writing** to the helper never blocks the overlay: a writer thread behind a one-slot "latest
   `data`" and an ordered command queue (capped at 1024; commands go before data).

## 4. Overlay drawing, pacing, hide and show

### Pacing and order (D17), and why

* **One frame per telemetry packet, never per monitor refresh.** The packet path (`on_ping`) does
  not render. It sends the `data` line **first** (so the page can start working at once) and the
  overlay presents when the helper's `frame` line arrives (`web_event`). The helper paints at most
  60 times a second, so presented frames per second equal packets per second (measured 60.0 / 60.0;
  a page that ignores data and does not animate presents nothing, **except** that a page that
  placed the minimap gets it drawn on the packet: see "The minimap for themes", "Pacing").
* The existing rule stays: a new frame waits for the compositor's frame callback of the previous
  one (`frame_pending`), swap interval 0. A frame that was not committed (torn read, nothing new)
  does not request a callback.
* **The fade runs on its own timer** (`ANIM_FRAME` 16 ms), not on packets, exactly as for the
  built-in HUD, so a hide fades out while no packets arrive. `hud::anim::fade_step` gives the alpha;
  the shader multiplies the premultiplied pixels by it, so the picture fades like the HUD does.
* **Why data goes before the wake**: sending after rendering would add a whole helper frame (16 ms)
  to every value. **Latency measured:** packet to presented frame **5 to 14 ms median** (two stable
  phases, about 5 ms and about 13 ms, set by where the packet falls in the helper's own 60 Hz frame;
  p95 under 15 ms), 1080p, the example-like probe theme, debug app build.

### Hide, pause, show

A hidden overlay **destroys its surface** (so Hyprland can leave direct scan-out and VRR; see
`overlay.md`). The same two events drive the helper: surface destroyed = `pause`, surface created =
`resume` (`WebHub::surface_hidden` / `surface_shown`). Paused, the helper process tree uses **0.0 %
CPU** (measured); no stale frame is drawn because there is no surface.
*Why the helper is kept alive and not quit on hide:* a start takes 0.25 to 0.5 s (cold: 3 s) and
the game's HUD hotkey and the "no packets for a while" hide would make every show wait for it; a
paused helper costs memory only (about 375 MB PSS in the measured tree).
*Why the first picture after a show is held back (`SETTLE`, 50 ms):* after `resume` the helper's
first frame is the page **as it was before the hide** (measured: values 4 s old), because it is
painted before the page has seen any new data. The overlay therefore presents nothing until the
first `data` line after the show is 50 ms old (the IPC hop, the page's handler and the helper's
next 60 Hz frame), and the 160 ms fade-in hides that wait. Measured: the first frame after a show
is painted from data 18 ms old (63 ms once), against 4025 ms without the hold. A page that does not
react to data (a static one) shows its resume frame after the hold, which is right for it. The same
hold applies to a freshly started helper.

### Resize and GL state

A surface size change sends `resize`; frames of the old size are not drawn (the slot header has the
size) and the old picture stays until one of the new size arrives. The texture is allocated on the
first frame and again only when the size changes (`ensure_tex`), never per frame. Before drawing,
`GlParts::prepare` binds framebuffer 0 and sets viewport, scissor, depth, cull and the clear
colour itself, so the egui painter's state does not matter; afterwards the built-in HUD and egui
set their own state again (checked: the fallback after a running theme draws the HUD correctly).
The texture is freed with the context current, before the painter (the existing drop order).

### Fallback summary

Theme not installed, page missing, helper or runtime missing, helper dead three times in a row, page
did not load: the built-in HUD is drawn, `ThemeState::Fallback(reason)` is set, one log line is
written. (A system that cannot give Chromium a sandbox is **not** one of these: the theme still
runs, without the sandbox, with its own log line; "The sandbox (I23, D24)".) A helper that is merely restarting shows nothing until its first picture (never a frozen
last frame). `FORZA_OVERLAY_TEST=1|2` (the test card) is unchanged and never starts a helper.

### Proof (headless sway, I7)

Scripts were in `.tl-scratch/i7/` (not committed). All with the example theme over a solid
`#2060c0` backdrop (`imv`), `grim` screenshots, 1920x1080, telemetry from `tools/sim.py`'s packet
builder at 60 packets/s.

| Check | Result |
|---|---|
| Theme drawn, transparent where the page is | backdrop exact (0 levels off) at three far points; panel region `(720,959)-(1200,1040)` is the only non-backdrop area; two screenshots 1 s apart differ inside the panel (live values). Wayland and X11. |
| Frames per second vs packets | 60.0 presented / 60.0 data lines per s (5 s windows, 0 skipped, 0 torn) |
| Hide / show | no packets for 2 s: surface destroyed, screenshot equals the backdrop, helper tree CPU 0.0 %; packets again: surface back, fresh values |
| Fallback, runtime pointing nowhere / theme not installed | built-in HUD pixels drawn, 0 helpers, exactly one log line each |
| `kill -9` of the helper | restarted (new pid) with the picture back after 0.2 s; killed 3 times in a row: fallback line, built-in HUD |
| Output mode change while a theme runs | 1920x1080 to 1280x720 and back: panel re-laid out at each size, panel region correct |
| renderer Internal | no helper process, no profile folder, no shm, ever |
| App exit with `SIGTERM` | no helper, no profile folder, no shm name left. With `SIGKILL` the helper exits itself. |
| CPU at 60 packets/s (example theme, debug app) | helper tree 13.1 % of one core (browser 6.0, renderer 5.6, zygote 1.6); app overlay thread 6.2 % |

*Not tested:* a real game, a real GPU compositor session (Hyprland, GNOME), VRR, scale other than
1, `FORZA_WEB_FLAGS` without `disable-gpu`, `SIGINT` (a background shell job ignores it, so the
harness could not send one).

## 5. The data frame and data on request

**The per-packet frame.** `Feed::json` (`src/overlay/web.rs`) builds one JSON object per telemetry packet from the HUD snapshot, `nav::view()`, the co-op input and the user's unit settings; `src/htmltheme/data.rs` is the pure part (`ThemeInputs` to `ThemeFrame`, no I/O, no clock: `now` is an input, so fake data and screenshots are reproducible). Every field has a row in `docs/themes/data.md`, and `every_field_is_documented` (with the shared helpers of `htmltheme/doc_check.rs`) fails when a field has no row or when the doc names a path nothing sends. The packet is mirrored by hand (`PacketJson`) and not with `derive(Serialize)` on `ForzaPacket`, because that type is shared with the wire code and the co-op relay and the theme contract (camelCase names, raw game units) must not move when it does. Nothing that must never reach a theme has a field (co-op join codes, room codes, addresses, player ids, file paths, the satellite image, terrain, icon atlas; `no_secrets_in_the_frame`). Session stats (maxima and the lowest boost, G-force, sprint times, forced induction) and the car name are collected by the overlay thread from every packet (`listeners/session.rs`), because the app window stops updating while the game covers it. *Why the maxima exist twice* (`SessionTracker` here and `ForzaApp::drain_packets` in `app.rs`): the Dashboard's copy runs on the window's thread, which stops while the game covers the window, so it cannot serve a theme; the listener copy is the 1:1 rule set of the Dashboard's (same thresholds, same reset on a car change) and the two are not shared code. The lowest boost (`session.minBoost`) exists only in the listener copy: no Dashboard widget shows it. It has its own `Option` state (`None` = nothing recorded) because the lowest boost is negative on most cars and `0` would be a real value; the maxima's "0 means nothing" trick does not fit it.

**Values that need the packets before this one** (`extras.gearHeld`, `extras.rpmSmooth`, `src/listeners/smooth.rs`) are kept by `HudTracker` (listener thread: it sees every packet and has the packet's time on the `hud_clock`), stamped on the snapshot as `HudSnapshot::smooth` and read by the pure `Extras::build`. The theme test mode, `--screenshot` and the live overlay all go through the same tracker, so they agree. *Held gear:* the last packet gear in `0..=10`; packets with the game not running (menus, loading screens, which send gear 0) do not change it; a new car (or a car ordinal of 0) resets it to `1`. *Smoothed rpm* is a One Euro filter: a first-order low-pass whose cutoff is `RPM_MIN_CUTOFF_HZ + RPM_BETA * v * v / (v + RPM_SPEED_KNEE)` with `v` = the filtered speed of change in rpm/s (`|.|`), the speed itself low-passed at `RPM_DERIVATIVE_CUTOFF_HZ`, the step is the real time between packets (not an assumed 60 Hz). It takes the raw value as it is for the first packet, after a gap above `RPM_GAP_SECS` and for a new car; a non-finite packet value is ignored (the last output stays), the result is clamped to `>= 0`. The four tuning numbers (`RPM_MIN_CUTOFF_HZ` 0.12, `RPM_BETA` 0.007, `RPM_DERIVATIVE_CUTOFF_HZ` 0.4, `RPM_SPEED_KNEE` 600) are named consts with a comment on what each does, to tune by feel; `RPM_GAP_SECS` is 0.25. *Why the soft knee:* the user found the first version a bit too jumpy but did not want it to lag. With a linear cutoff both were impossible: the jitter's own rate of change (about 140 rpm/s after the derivative low-pass) opened the filter, so calmer noise on a slow ramp only came with 50 rpm or more of extra lag on fast ramps. `v*v/(v+KNEE)` lets jitter-sized rates open the cutoff far less than `v`, and real revs about `v - KNEE`. A hard dead zone was tried and rejected: it sticks on slow revs (315 rpm lag at 300 rpm/s). Nothing caps the output's speed. Measured at 60 Hz (pinned by the tests in `smooth.rs`), old to new: steady +-20 rpm noise 5.5 to 4.0 rpm peak-to-peak; jitter on a 300 rpm/s ramp 37 % lower; a 2000 to 7000 step 89 % after 1 packet, 98.8 % after 2; sustained ramps of 4000 / 8000 / 15000 rpm/s lag 39 / 36 / 34 rpm, flat over the ramp (under one packet). The price: a slow 300 rpm/s ramp trails by about 58 rpm (was about 24), roughly 0.2 s. *Why this and not a fixed average:* strong smoothing is only wanted while the rpm is steady; the same strength lags visibly on a rev or a shift. *Forced induction* (`extras.forcedInduction`) is the rule of `PowerCapture` (`power_capture::is_fi_boost`: boost above `FI_BOOST_THRESHOLD_PSI`, latched per car) run per packet by the session tracker: the `PowerCapture` in `overlay/web.rs` only sees packets while a theme asks for `powerCurves`, and its answer reaches a theme only inside that data. It never looks at the user setting `power_curve_forced_induction`, which only decides whether the app's graphs hide the boost line. It is `None` (`null`) until a race-on packet of the current car came; `Some(false)` means "no boost above the threshold yet", not "naturally aspirated". The rest of this section is the data a theme asks for in its manifest.

Roads, points of interest, race lines, the route's shape and the power curve of the current car,
sent **once** to a theme whose `theme.json` lists the kind in `data`, and again only when its
content changed. Reference for theme authors: `docs/themes/data.md` ("Data on request"),
`docs/themes/api.md` ("Data on request"), `docs/themes/manifest.md` (`data`). Code:
`src/htmltheme/statics.rs` (builders and bookkeeping), `src/overlay/web.rs` (`Feed`, `WebHub::send_statics`),
`src/htmltheme/host.rs` (`Host::send_static`), `crates/forza-web` (`Cmd::Static`), `assets/theme-api/forza.js`.

### What a theme gets

* **Manifest:** `data` is a list of the names `roads`, `pois`, `raceLines`, `route`, `powerCurves`
  (`manifest::DataKind`, spelled like the page's `forza.<kind>` members; the old snake_case
  spellings of the spike are refused). An unknown name is a strict error at install and at every
  load. No `data` = none of it, and the app does not even load the map for that theme.
* **API 1.3:** `forza.roads | pois | raceLines | route | powerCurves` (the latest delivery, `null`
  before it arrived and for ever for a kind not listed) and `forza.onRequested(kind, cb)`.
* **`data.race`** (a new group of the per-packet object, `null` unless `raceLines` is listed) and
  **`data.nav.routeRev` / `data.nav.progress`** (always): they tie each frame to the route and to
  the race line the page holds. *Why in `forza.data`:* the pick of the current race is per-map state
  (`RaceSel`), not data a page could work out from the race lines, and the route's progress changes
  every frame while its shape does not.
* **Content, field by field:** every field has a row in `docs/themes/data.md`; a test per kind
  (`statics::tests::every_field_of_every_kind_is_documented`) fails when a field has no row and when
  the doc names one that no kind has (the shared helpers are in `htmltheme/doc_check.rs`, also used by
  the per-packet frame's tests). Nothing is a blanket `Serialize` of an internal struct: each kind is
  written by hand from the internal type, so a field added to an internal struct reaches no theme
  until someone writes it down.

### The numbers, and the wire format

Points are **flat arrays** `[x0, z0, x1, z1, ...]` with a parallel `heights` list, rounded to
0.1 m (power curves: their own precision). *Why:* a third of the text of `[[x, z], ...]`, faster
to build and to parse, and 10 cm is below what any drawing shows. The writer is integer arithmetic
(`statics::num`): the first version printed floats and took 2.5 times as long.

Real map (the user's game install, `--real-map`; release build; counts from the page, sizes of the
JSON text):

| kind | count | size | built (all three together) |
|---|---|---|---|
| `roads` | 1 506 lines, 39 805 points | 857 KB | |
| `pois` | 5 575 items, 38 categories | 644 KB | |
| `raceLines` | 176 lines, 182 118 points | 3.68 MB | |
| `route` | at most a few hundred points | under 10 KB | negligible |
| `powerCurves` | 72 steps (1000 to 8100 rpm) | 2 KB | negligible |

The three map kinds are built together on the overlay thread: **22 ms** once (**52 to 64 ms**
before the integer writer; the debug build needs 150 ms). One data frame is skipped in that
moment (the stats window shows `skipped 1`, `299 frames presented`, `paint->swap` max 10 ms to 60 ms);
the window after it and every later one is 60.0 frames/s, the same as with the sample, and
`paint->swap` is unchanged (median 0.63 ms). *Why not a worker thread:* one stall of about a frame
and a half at load, never again, does not pay for a thread and a hand-over; if a kind grows, build
the biggest one on its own thread first (`raceLines`).

Delivery (the app queues the line, the writer thread writes it to the helper's stdin, the helper
sends a CEF process message to the renderer, `forza.js` parses it and calls the page's callbacks;
the probe page logs `Date.now()` at the callback, the app logs the epoch time at the queue):
`roads` 12 ms, `pois` 20 ms, `raceLines` 45 ms (3.7 MB), the small kinds 0 to 1 ms. Queueing on
the overlay thread costs 0.2 to 1 ms per kind. **There is no line limit to raise:** the helper
reads stdin with `lines()` and `Cmd::Static` keeps the text raw; the `forza.call` limit of
256 KiB is page to app and does not apply. **No chunking and no simplification:** the numbers
above are what a theme gets; a theme that draws 3.7 MB of race lines every frame is the theme's
problem (the example draws the roads once into a canvas and shifts it).

Memory (PSS, release, headless): the app +10 MB with the real map held (about 220 MB against 212 MB);
the helper tree +15 to +35 MB for a plain page that holds all five real kinds (288 to 312 MB against
269 to 276 MB for one that holds none), and about 375 MB for the drawing example with the real map
(303 to 348 MB with the sample: its canvases and the page's own JSON objects).

### When it is sent (rev logic)

`statics::Statics` remembers **what each kind was sent for**; `WebHub::send_statics` polls it from
`on_packet` (at most every 250 ms, and only when a theme asked for something).

* **Once:** the first poll after the page's `loaded` sends every kind that is ready
  (`WebHub::on_event` calls `Statics::reset` on a `Loaded` below 400 of the current generation).
  The map kinds wait while the first read of the game files runs (`MapState::Loading`); they are
  not sent as an empty list that a second later is replaced.
* **Again only on change:** `roads`, `pois`, `raceLines` follow the map store's `rev` (it moves
  when the season changes or the road types are saved) and the source (`game` / `sample` /
  `none`); `route` follows the line's number and the destination (position, source, setter's name),
  not the car's progress; `powerCurves` follows the car, the boost unit and the numbers, at most
  every 2 s while a curve grows (a pull adds a point per 100 rpm; a theme needs the curve, not each
  step) and at once for another car.
* **After a reload:** the page has nothing, so everything is sent again, once. *Why app-side and
  not a cache in the renderer:* the app knows which kinds the theme asked for and which are
  current; a renderer cache would need the same rules a second time and could redeliver after a
  change. A line in flight at the moment of a reload can arrive twice; the content is the same.
* **Never per frame.** Observed over 130 s in the test mode (fake route: free roam changes it
  every few seconds): `roads`, `pois`, `raceLines`, `powerCurves` once each at load and `route` on each of its
  changes (7 times in the first 70 s: the fake route runs through its states routing, followed,
  cleared, shared, ...); a reload at 70 s (a file edit) sent the five kinds once again, then only
  route changes.
* **Not sent while the HUD is hidden** (`on_packet` returns early); the first packet after the
  show sends what is due. The power curve is **recorded** also while hidden.
* **A kind the manifest did not list is refused at the source:** `Host::send_static` checks the
  list the helper was started with (the `theme.json` read at start; in the test mode the file is
  read again on every change and a changed `data` starts the helper again). No `forza.call` name
  returns data on request (`host::tests::no_call_returns_data_on_request`; the probe theme that
  tries 40 spellings gets `unknown call` for each and `forza.roads` stays `null` and cannot be
  redefined).

### Where each kind comes from

* **Roads, POIs, race lines:** the shared map layers (`maprender::layers()`, the store the maps
  use), **as the app's own maps draw them**. Roads: the chains per type in `ROAD_DRAW_ORDER`
  (bottom to top), then the jump lines; turnarounds are never drawn (D52) and so never sent.
  *Why the drawn set and not the raw nav graph:* a theme draws what the user sees on the app's maps,
  and the nav graph carries internal ids and links a theme cannot use. POIs: every category the
  app knows, without icons (D11: no raw atlas data). `name` is cleaned to `[A-Za-z0-9_ -]` (64
  characters) so no name can carry a path or an address. Race lines carry the class of the race.
* **Route:** `nav::view()` (the same state the data frame uses, read on the overlay thread because the
  UI loop stops while the game covers the window). The destination has a position, its source and
  the setter's name; never a room or join code, never an address.
* **Power curve:** the **current car only.** The app does not keep curves per car or on disk: the
  Power Curve tab records them live on the UI thread (`PowerCapture`), and that thread stops while
  the game covers the window. So the overlay thread feeds a private `PowerCapture` (same rules,
  100 rpm steps, a new car starts a new curve) from every packet. *Why not per car:* there is nothing
  stored to send, and a theme shows the car being driven.
* **`data.race`:** a private `RaceSel` on the map's race lines (the guess the maps use), fed per
  packet, only for a theme that asked for `raceLines`; `certain` is "the selector has one route and
  no left-out stretch".

### Test mode and screenshots

The sample is the default in both: `fake::sample_map()` (the closed loop the fake car drives, in
runs of one road type, plus two cross roads, a diagonal, spurs of every other type, one jump line,
nine POIs beside it and one race line that is the loop, built with the real layer types),
`fake::power_curve()` (the fake car's curve, the same formulas as `driving_packet`), the fake
route (a stretch of the loop, see below). Each says `"source": "sample"`. `--real-map`
(`testmode::set_real_map`) gives `roads`/`pois`/`raceLines` from the game files
(`statics::map_state`). *Why the sample by default:* the same picture on every machine (D19) and
no game needed. The default example screenshot's hash is no longer `691ccb71…` (the other D-numbers
since then changed it, and this one changes the speed, gear and rpm the example prints at 50 s, see
below): the sample asks for nothing from the example, which draws no map.

**One source per run, and the car on its roads (D115).** The fake car's path, the app-drawn
minimap and the data on request all read ONE predicate, `testmode::real_map()`: `--real-map` and
the game data usable, or not. *Why:* the old track (650 m around x -8540, z 6738) lay west of the
island (the real roads span x -8052..6717, the nearest road is more than 300 m away: `snap` is
`None`), so the minimap, which in test mode read the **real** layers whatever the page got, drew
the car in empty sea, and a theme drawing its own roads from `forza.roads` (the sample then) had
the car on one ring road driven six times a loop: road rendering was never really exercised. Now
the course (`fake::course`, a closed `Path` with an arc-length lookup; position, heading as the
tangent over +-2 m, height and the speed in a packet all from it, the speed script integrated
along it, so nothing jumps and heading is the road's) is the sample loop by default, and with
`--real-map` a loop through the real roads: three fixed world coordinates (not node ids: the
2026-11-30 update renumbered the nodes), joined by `RouteGraph::route` with the default filters,
resampled to 2 m, corners rounded (a +-20 m moving average, twice) and refused if the heading
turns round within 30 m (a loop that doubles back) or a jump is on it. No game data, no road near
a place or no such loop: **all three fall back to the sample together** with one log line
(`fake::real_map_fell_back`, which `real_map()` reads; the first `real_map()` call chooses the
course and waits for the loader, so the answer is final from the first read on and the page never
gets real data that the car then does not follow). In the sample run `overlay::render::map_layers`
hands the minimap `fake::sample_layers()` (a finished load of the sample map) and the season's
satellite image is not polled (the sample lies in the sea off the island: the image would show
water under the roads); the minimap draws its plain background. The live overlay (not test mode)
keeps `maprender::layers` and the image. The fake route and shared waypoint are stretches of the
course the car drives in free roam (1-13 s and 16-28 s), and the nav progress is the car's driven
distance, so the minimap's route is the road under the car.
*Heights:* the sample's roads lie at 105 to 111 m (`fake::sample_y`), not at 20 m as first made:
the 3D minimap draws the open sea the sample lies in as flat ground at y 100, so roads at 20 m
were 80 m under it and not seen. The car's `positionY` follows the road. *Speed:* the script's
speed values are now what the car drives; the old 650 m ring held them back by a lateral
acceleration cap (25 m/s^2, still applied by `LAT_MAX`, but the 3.8 km loop's bends rarely reach it),
so a few figures moved: freeroam top speed 276 to 279 km/h, 0 to 100 km/h 3.517 to 3.483 s, race at
20 s 197 to 216 km/h. The phases and times of the scripts, and the lap times (15.55 / 11.52 /
11.93 s), are the same.
The "Start test mode" button (`ui/theme_page.rs`) starts `--test-overlay <theme> --scenario <name>`
without `--real-map` and the card has no switch for it, so a test mode started from the Overlay
tab shows the sample; the real map needs the command line. `--screenshot` sends the kinds before the data
frame (`screenshot::frame_and_statics`), with the script's nav and the race guess for the time of
the picture (`fake::race_guess_at`).

### The example theme and the probes

`assets/themes/example-data/` (id `example-data`, embedded like the other two) lists all five kinds
and draws a map (roads from a canvas drawn once and shifted, race lines, the route from
`nav.progress` on, POIs, the car) and the power curve with the engine's rpm. `FORZA_THEME_STATIC_DUMP=<folder>`
writes every message the app sends to `<folder>/<kind>-<n>.json` (a dev knob, for checking the whole
text); the log line `theme: sent <kind> (...) at <epoch ms>` appears in the test mode and with
`FORZA_OVERLAY_THEME_STATS=1`.

### Proof (I18, headless sway, own data folder, no packets from the game)

* Unit tests: `statics::tests` (builders from fixtures, doc completeness per kind, the never list
  with planted markers, once / on change / reload / 2 s power limit, nothing asked = nothing),
  `ctl::tests::static_command`, `host::tests::no_call_returns_data_on_request`, manifest kinds known
  and unknown.
* 130 s in the test mode: a theme with no `data` got no delivery (7 400 frames counted); one with
  `["route"]` got only `route`; one with all five got each once at load, `route` on its changes, and
  once more after an edit of its script.
* The payloads of the real map (`FORZA_THEME_STATIC_DUMP`) contain no home path, user name,
  host name, `steam`, drive letter, `://` or `.json`.

## 6. Theme settings

A theme keeps its own settings: **one JSON object per theme**, saved by the app
in `<app data>/theme-settings/<id>.json`, the same object for every page of the theme, live in
every running page. The page-side API and the limits are `docs/themes/api.md` ("Settings"); this
section is the app side. Code: `src/htmltheme/settings.rs` (the store), `host.rs` (delivery),
`crates/forza-web` (the `settings` line and the first-paint hand-over), `assets/theme-api/forza.js`
(the page's mirror). The example theme (`assets/themes/example/`) uses it with four settings and a
settings page.

**Decisions and why.**

* **A file of its own, per theme id (D5).** Not in `config.json`, a profile or a preset: those are
  the user's app settings, travel between machines and are merged, and a theme's choices belong to
  the theme (a profile import must not have to know a theme's keys). Not inside the theme folder
  either: installing, updating or reinstalling replaces that folder (`install_*_in` renames the old
  one away) and would take the user's choices with it. A test installs the example three times and
  compares the file byte for byte; another serialises a full `AppConfig` and a profile export and
  looks for a marker.
* **The theme id names the file, nothing else does.** `settings_path_in` validates the id with
  `manifest::check_id` (`a-z 0-9 - _`) before it builds the path. A setting's *name* is data and
  never reaches the file system; `__proto__` is refused as a name and nothing is assigned with
  `obj[name] =` on either side (the page side uses `defineProperty` and parsed JSON).
* **The app owns the truth, the page holds a mirror (D6).** A page does not "write the file".
  `forza.settings.set` is a `forza.call`; `answer_call` (`host.rs`) parses it
  (`settings::parse_call`, strict: an unknown member, such as `theme`, is an error), calls
  `Settings::apply` (validates the **result** against the caps, merges, bumps the revision, marks it
  dirty, notifies) and answers `{"ok":true,"rev":N,"changed":[...]}`. The page cannot name another
  theme because there is nothing to name: the `Settings` handle is the one of the page's own
  `Host` (`Shared.settings`, checked against the theme id in `start_page`).
* **Caps** (`settings.rs` constants): 256 KiB as JSON (equal to one call), 512 keys, 128 bytes
  per key, depth 32. *Why these:* the page is someone else's JavaScript; the caps keep the
  file small enough to read at every poll and to push to every page at every change, and 256 KiB is
  already far more than any settings page needs. A `set` is checked as the merged result, so many
  small calls cannot add up past the cap.
* **Pages never wait for the disk; the overlay thread does no disk I/O.** `apply` only changes
  memory. A thread of the store's own writes the file: the first change after a quiet time at
  once, then **at most one write per 250 ms** (`WRITE_EVERY`) with the newest value, and **once
  more when the last handle is dropped** (`Drop for Settings`), so the last value is on disk after
  a normal quit. *Why coalesce:* a slider dragged at 60 Hz would otherwise be 60 fsyncs a second.
  Measured: a page issuing 1000 `set` a second for 10 s: the helper's budget of 500 calls a second
  lets about half through (the rest reject with `rate limited`), 2.4 writes a second, final value on disk.
* **Atomic saves.** Temp file in the same folder, `fsync`, `rename`: a crash leaves the old file or
  the new one, never half of one. Pretty-printed with a trailing newline, so a person can read and
  edit it.
* **A broken file is not thrown away.** A file that is not a JSON object, is not valid, or is over
  the caps (4x of `MAX_BYTES` is not even read) is read as `{}`, one log line says so, and **before the
  first save over it** it is renamed to `<id>.json.broken-<seconds>`. A hand edit that is invalid
  while the overlay runs is ignored (the running values stay) and kept aside on the next save.
  Only the newest `KEEP_BROKEN` (3) `.broken-*` files of a theme are kept (`prune_broken`, run when
  one is made). *Why 3:* the person may want the last good values back, but a file that breaks again
  and again must not fill the folder. A `.tmp-<pid>` left by a killed save is removed when the theme's
  settings are loaded in disk mode (`remove_stale_temps`; never in test mode, which writes nothing):
  one whose process is gone, or any older than a minute; this process's own and a live other's young
  one stay, because a save takes milliseconds and a live writer may still be using it.
* **Test mode never writes (`config::read_only`).** The file is read and followed; sets live in
  memory for the run. `--screenshot` uses no file at all (`Settings::in_memory`, starting empty).
  `--settings FILE.json` (`cli.rs`, `settings::set_cli_file`) replaces the file for either, read-only.
  *Why:* a theme author trying values must not change what a user saved, and a screenshot must give
  the same picture on every machine.

### Message flow (settings)

```
page A:  forza.settings.set("accent", "#f80")
  -> forza.call "settings.set" {values:{accent:"#f80"}}                  (helper stdout: call line)
  -> host reader thread: answer_call -> settings::parse_call -> Settings::apply
       -> validate + merge + rev+1 + dirty + notify subscribers           (memory only)
       -> {"ok":true,"rev":7,"changed":["accent"]}                         (helper stdin: reply line)
  -> every subscriber (one per Host of the theme, incl. page A's own):
       Outbox::settings(snapshot)   newest wins by rev, at most one line per 33 ms
       -> {"t":"settings","rev":7,"s":{...}}                              (helper stdin)
  -> helper (browser.rs): keeps the newest text, schedules ONE UI task -> forza.msg ["settings", text]
  -> renderer (renderer.rs): LAST_SETTINGS = text; deliver("settings", text) to every context
  -> forza.js: applySettings(rev, obj): freezes the object, diffs per name, resolves the waiting
       Promise of page A's own call (whenApplied), calls onChange(values, changed)
the store's thread (later): write <id>.json atomically (at most every 250 ms, and on the last drop)
```

* **`rev`** is the store's revision, bumped by every change that alters a value. The page ignores a
  line whose `rev` is not newer than the one it has, so an old line can never undo a newer one, and
  a `set` that changed nothing does not bump it (it resolves with `changed: []`).
* **The Promise of a `set` resolves after the page has applied its own change** (`whenApplied`,
  with a 3 s fallback so a lost line cannot hang a page): `await set(...)` followed by
  `forza.settings.values` reads the new value.
* **Newest wins, with a gap of 33 ms.** The outbox holds one settings line per host (a slot, not a
  queue) and the helper holds one text; a page busy for a while skips the steps in between and `changed`
  lists everything that differs from what it had.
* **Pages get the settings before their scripts run** (no flash of the default): the helper waits
  for the first `settings` line (at most 5 s, `SETTINGS_WAIT`; the app sends it before anything else,
  `--forza-wait-settings` tells the helper to wait) and passes the text as `extra_info` of
  `browser_host_create_browser_sync`; the render process reads it in `on_browser_created`
  (`renderer.rs`) and `install()` delivers `settings` **before** `data`. After a reload the page
  gets `LAST_SETTINGS` again. *Why a rev check there:* CEF calls `on_browser_created` again after a
  reload with the **creation-time** `extra_info`, which is older than what the messages have
  delivered; without the check a reloaded page started with the old values (found by the live test,
  `settings_live.rs`). The helper also resends the text when a main frame finishes loading.
* **Cross-process and by hand (about 1 s).** Every store polls its file (`stat`: mtime and size,
  `POLL` = 1 s; one stat a second per theme in use, in the store's own thread) and reads it when it
  changed. The reader merges **by name** against what it last saw: names changed in memory and not
  yet saved (`pending`) keep their in-memory value, every other name takes the file's value, and the result
  goes through the same notify path as a page's change (so `onChange` fires with the right
  `changed`). Measured: a hand edit reached a running overlay page 0.6 to 0.8 s later, with no restart; an
  atomic replace (`mv`) is found the same way (the poll compares the file, not an inode). *Limit:*
  two processes changing the **same name** within a second: the later write wins.

### The handle for the settings page (I16)

I16 shows the theme's `pages.settings` as a second offscreen page inside the Theme page. Everything
the settings side needs is there; I16 adds the Theme page's drawing and the input forwarding.

* **`Settings::shared(id)`** returns the process's one handle of a theme (a registry of `Weak`s: the
  same `Arc` for as long as any `Host` holds it). The overlay's host and the settings page's host
  of the same theme **must** be started with the same `Arc`, which is what makes a slider in the
  settings page move the overlay: `Host::start` (the overlay, used by `WebHub`) already calls it;
  for the settings page call
  `Host::start_page(gen, &theme, Page::Settings, Settings::shared(&theme.manifest.id)?, allow_network, size, tx, false)`.
  `start_page` checks that the handle's id is the theme's id, passes `--forza-page=<pages.settings>`
  and `--forza-wait-settings`, and subscribes the host's outbox before the threads start.
* **On the settings page** `forza.minimap.*` is refused with `forza.minimap works on the overlay
  page only` (a settings page would otherwise move the in-game map). **`forza.data` is `null` there
  and `onData` is never called.** *Why:* feeding it would mean a second 60 Hz data stream into a page
  that is only a form; a settings page that wants a live preview can show its own sample values.
  Every other call works as on the overlay page.
* **Test mode** (`config::read_only`) applies to both pages the same way, because both share the
  handle. Dropping all hosts and handles flushes the file (the store's `Drop`); the app also calls
  `settings::flush_all()` at exit (`main.rs`, next to `testmode::cleanup()`).

### Proof (I15; headless, own data folder)

Unit tests: `settings.rs` (path from the id, round trip, caps, strict call parsing, broken files,
read-only writes nothing, coalescing and last value on drop, an outside edit reaches subscribers,
same-id handles are shared, no leak into `AppConfig` / a profile export), `host.rs` (calls act on the
page's own theme, a `theme` member is an error, a no-op keeps the rev, the settings slot is newest
wins), `cli.rs`, `forza-web` (`ctl.rs` `settings_command`, `renderer.rs` revision parsing, API
version equal in `forza.js` and `ctl::API_VERSION`). Live tests (`settings_live.rs`, `#[ignore]`,
need the helper and a runtime; command in the file's header): two pages of one theme (saved colour
at the first frame of both, never the default colour first; a change from the settings page reaches the
overlay page, `onChange` gets one changed name; a hand edit reaches both in 0.75 s; a page reload keeps
the values; the file has the last value after the drop) and the flood (10 s, 1000 `set`/s attempted,
about 500/s accepted: 2.4 writes/s, the event loop's slowest turn 39 microseconds, final value on disk). A hostile page
(`1 MiB`, 100 000 keys, depth 33 and 200, `__proto__` three ways, path-like names, another theme's id
in the payload) is refused or harmless line by line, see the report of the step.

## 7. The settings page in the Theme page

The Overlay tab's Theme page (Renderer, HTML theme) shows the selected theme's `pages.settings` in a card **Theme
settings**, rendered by the same Chromium helper and forwarded with mouse, scroll and typing. Code:
`src/htmltheme/page.rs` (the runner thread and the `Input` lines), `src/ui/settings_view.rs` (the
card and the egui-to-`Input` translator `Forwarder::translate`), `src/htmltheme/host.rs`
(`start_page_at`, `read_frame`, `send_line`), `crates/forza-web` (the input commands).

**Parts and threads.** `SettingsView` (a field of `ThemePage`) owns a `PageRunner`: a thread of its
own with a calloop loop (the `Host` reports to a calloop `Sender`) that starts and stops the helper,
reads frames out of the shared memory (`Host::read_frame`: seqlock copy, BGRA to RGBA, never blocks)
and forwards input lines. The UI thread only sends commands over a channel, reads a state, and takes
the newest picture from a mutex held for a pointer swap. *Why a thread:* `Host`'s drop waits up to
3 s for the helper, starting resolves files and creates shared memory; none of that may cost a UI
frame. The helper runs on the theme's shared `Settings` handle (`Settings::shared`), so a change in
the page reaches the running overlay (and a second app in `--test-overlay`, by the cross-process poll)
at once.

**Lifecycle (lazy).** The helper starts the first frame the card is drawn with a settings page, a
runtime, the helper binary and no install running. `SettingsView::tick` (every frame, from
`ThemePage::tick`) stops it 1.5 s after the card was last drawn (another tab or Overlay page, or the
theme changed to one without a page); the grace keeps a quick look elsewhere from restarting it.
`ThemePage::shutdown` stops it with the app; the helper also ends by itself when its stdin closes.
Works with either renderer and without the game. Measured: leaving the page, helper count 1 to 0
within 3.5 s; returning, 0 to 1; closing the app leaves no `forza-web` and nothing in `/dev/shm`.

**Size and picture.** The page is as wide as the card's inner width (at least 240 CSS px) and as high as
**its own content** ("Height and wheel" below), at least 120 and at most 70 % of the window
(at least 240 px) beyond which it scrolls inside itself; the picture, CSS px times scale, is capped at
3840 x 2400, one frame at most about 37 MB. A change of width or of the maximum (a window being
dragged) is sent to the helper 150 ms after it stopped changing; a new height from the page's own
report is sent at once. HiDPI:
`resize` carries `scale` (`pixels_per_point`, 0.5 to 4) and the helper reports it as the screen's device
scale factor, so text is sharp; the card draws the texture on the pixel grid (one texel per physical
pixel). The texture is uploaded only when a new frame arrived. Where the page is transparent the
card's field colour shows. A page taller than the maximum scrolls inside the card.

**Height and wheel.** The card is as high as the page's content and the wheel is the tab's
wherever the page cannot use it. Both need to know things only the page knows, so a small script
reports them (the **layout reporter**, at the end of `assets/theme-api/forza.js`):

* *Page to app.* The helper starts with `--forza-report-layout` (the app passes it for
  `Page::Settings` only), puts `forza.layout` into the browser's `extra_info`, and the render
  process then calls `forza.js` with a second argument, `sendLayout` (a native function; only the
  top frame of the settings page gets it, and only `forza.js` holds it: the page has no way to call
  it, it only feels the reports). The reporter sends the text `h,up,down` through it, at most every
  40 ms and only when it changed, after the document loaded, on a `ResizeObserver` of the html and
  body elements, on a window `resize`, on a `scroll` anywhere in the page (capture phase, so a nested
  scroller counts) and on `mouseover` / `mouseout` (the element under the pointer). The browser
  process parses it strictly (`ctl::layout_line`: three comma separated members, a finite height
  clamped to `0..=100000` and rounded up, two flags that are exactly `0` or `1`; anything else is
  dropped), rate limits it (40 per second) and ignores it unless it was started with the flag, then
  writes the line `{"t":"layout","h":N,"up":bool,"down":bool}`. The app reads it again
  (`host::Layout::parse`: all three members present and of the right type, finite height, clamped)
  into `HostEvent::Layout`, which `PageRunner` keeps (`layout()`, newest wins; reset when the page
  restarts).
* *`h`* is `documentElement.scrollHeight` when the page overflows its view, else the html element's own
  box height (`getBoundingClientRect`). *Why not `scrollHeight` alone:* it is never less than the view's
  height, so a short page in a tall view would report the view and never shrink. *Why the html box:*
  with an auto height it is the content's.
* *`up` / `down`* are whether the wheel can still move something under the pointer: the pointer's
  element and its ancestors that scroll (`overflow-y` auto / scroll / overlay with more content than
  box) and the page itself (unless `overflow` is hidden on the viewport), at the top / the bottom or
  not. Chromium gives a turn to the innermost scroller that can move that way and then to its parents,
  so "any of them can". Without a pointer over the page it is the page's own scroll room.

*The height rule* (`settings_view::follow_height`, pure and unit tested; state kept in
`SettingsView::follow`): the card chooses the page's height from each new report.
(1) a report **equal** to the current height says nothing and the height stays (the content either fits
exactly or fills the view, `min-height: 100vh`, and the content cannot be told from the view: this is
what keeps the card and the page from chasing each other; the report is the height rounded up, so
content 0.6 px over the view reports one more and the overflow, which would show a scrollbar, is
followed once). (2) A smaller report shrinks the card to it (at least 120 px). (3) A bigger one grows it
to at most the maximum (70 % of the window, at least 240 px, and the picture cap), and **at most six times
in a row** (the count restarts when a report is equal or smaller, or the width or the maximum
changes): a page whose content follows its view (`min-height: calc(100vh + 10px)`) would otherwise
grow to the maximum one step at a time. The page's height may depend on its width (a wrapped grid),
not on the height we give it: the helper's view is the card's width times the chosen height, and the
number reported is the content's. A height change from a report is sent to the helper at once; the
height of the last card is kept per theme while the card is away, so coming back starts at that size
and not at the default 360 px (no flash of another height). First show: the default 360 px, then
usually one resize within about 100 ms after the page loaded. A new maximum (window resized) re-applies
the last report, debounced like a width change. *Why a report and not measuring from outside:* only
the page knows its layout; the alternatives (a fixed share of the window, as before: part of the
card empty, its lower end below the window for a short page) were what this replaced.

*The wheel rule* (`settings_view::page_takes_wheel`, in `Forwarder::translate`): a wheel turn over
the page goes to the page when it can scroll that way (`dy` > 0, content moves down, needs `up`;
`dy` < 0 needs `down`), else it is **not forwarded and the outer scroll area scrolls** (the app zeroes
its scroll delta only while the page takes the turns: `Forwarder::pass_wheel`). With no report yet,
or a turn with no vertical part, the page gets it. The app decides from the last report, so there is
no round trip per wheel event; the report arrives when the room changes, before the next turn. At
the end of a page the turn passes on at once (no pause as in a browser). Ctrl + wheel over the page is
swallowed (it is a zoom elsewhere). *Why the old rule went:* "the wheel over the page is the page's"
made a page that does not scroll a dead zone, with the card full width (so most of the tab), the tab
could not be scrolled with the pointer over it. Live proof: `ui::settings_live` (a short page reports
its height, has no room, a turn is left to the tab; a tall page is capped, a turn scrolls inside,
at the end the turn down passes on and a turn up is still the page's; a `min-height: 100vh` page
reports the view's height at every size and the rule never grows from it).

**Card states** (`tr()`, German in `i18n.rs`): theme has no settings page; the helper (`forza-web`) is
missing; the runtime is missing; the runtime is downloading; starting (spinner); running (picture, a
hint line, the sandbox warning when it is off); failed (the loader's or helper's own reason) with
**Retry**; the page tried to reach the internet while the theme has no network grant (one hint,
from the helper's first `blocked` line for a web URL; `HostEvent::Blocked`).

**Input (app to helper)**, all validated again in the helper (`ctl::input`), coordinates CSS px from
the page's top left, `m` = CEF modifier flags (`& 0x3FFF`):

| Line | Meaning |
|---|---|
| `{"t":"mouse_move","x","y","m"}` / `{"t":"mouse_leave","m"}` | pointer moved over / left the page |
| `{"t":"mouse_button","x","y","b":"left"\|"middle"\|"right","down","n","m"}` | `n` click count 1 to 3 |
| `{"t":"wheel","x","y","dx","dy","m"}` | CSS px, positive `dy` scrolls towards the top |
| `{"t":"key","down","vk","nat","m"}` | `vk` Windows virtual key, `nat` the platform scancode (0 unknown) |
| `{"t":"char","ch":N,"m"}` | a typed character, code point (a character outside the BMP is sent as the UTF-16 surrogate pair) |
| `{"t":"focus","on"}` | keyboard focus of the page; `false` also releases a held mouse capture and leaves |
| `{"t":"copy"}` | answer with `{"t":"selection","text":"..."}` (capped at 16 KiB chars) |
| `{"t":"resize","w","h","scale"}` | `scale` optional, default 1 |

Helper to app: `{"t":"cursor","c":"default"\|"pointer"\|"text"\|...}` (a fixed set, `ctl::CURSORS`; the
card maps it to an egui cursor icon and applies it only while the pointer is over the page) and
`selection`. `--forza-scale=F` starts the first picture at a scale.

**Focus and security rules** (the page is someone else's JavaScript inside our window):
* The page runs with the same restrictions as the overlay page (own files, the network only with the
  per-theme grant, Chromium's sandbox). The new channel only carries input; every number is
  re-validated, a command queue is capped, nothing the page returns is acted on (cursor names from a
  fixed list, a selection is capped and stripped of control characters).
* Pointer input is forwarded only while the pointer is over the page's rectangle **on the page's own
  egui layer** (a menu on top of it is not "over the page"), or while a button that went down inside
  is held (a slider being dragged keeps working outside; its release is always delivered).
* The keyboard goes to the page only after a click inside it. **Escape**, a click anywhere else,
  another egui widget taking focus, or the window losing focus give the keys back. Escape is never
  forwarded. While the page has focus egui's Tab and arrow navigation is locked to it (so Tab moves
  inside the page), a 2 px accent ring shows the focus and a hint line says how to leave. App
  hotkeys (global ones) are not egui's keys and are not swallowed. *Why click-to-focus:* typing into
  the app must never reach a page by accident, and the ring makes the state visible.
* The wheel over the page is the page's **while it can scroll that way**: the outer scroll area is
  not also moved (`smooth_scroll_delta` is zeroed). *Why:* a double scroll is worse than a stalled
  one. When the page has no room in the turn's direction (it does not scroll, or sits at its top /
  bottom) the turn is the tab's, see "Height and wheel". Ctrl+wheel is dropped (a zoom).
* The helper suppresses everything that would leave the picture: the context menu (disabled),
  JavaScript dialogs, file choosers (`on_file_dialog` cancels), downloads, new windows and printing
  (cancelled), `requestPointerLock` / `requestFullscreen` (removed from `Element.prototype` by the
  hardening script). **Popup widgets are drawn (task 306, 2026-12-03: the fix of "dropdowns in the HUD settings do
  not show up"):** the list of a `<select>`, the colour chooser of `<input type=color>` and the
  date picker (the time / datetime-local pickers take the same path, only the date one was run) are windowless-CEF popups: CEF calls `on_popup_show` /
  `on_popup_size` (the popup's top left in CSS px) and paints them as `PET_POPUP` with a buffer of
  their own, which `on_paint` used to drop, so the click on a select opened nothing. Now the helper
  lays the popup over the page's picture itself (`crates/forza-web/src/popup.rs`, `blit_over`:
  device scale applied, clipped to the picture, source-over alpha). *Why in the helper and not a
  second layer or window:* the app shows one picture and one texture per page, so the shared-memory
  scheme and the protocol stay as they are; the list can never leave the page's picture (the Theme
  settings card), so Chromium flips or shortens a list that would not fit, and a page that is only a
  few lines high gets a list drawn over what is below it, clipped at the card's edge. *How it stays
  cheap:* with no popup open `on_paint` publishes CEF's buffer as before (no copy: the overlay's
  frame path is untouched). When a popup opens, the last published picture (a page without a popup)
  is copied as the "clean page"; every later view paint replaces it, and every view or popup paint
  publishes a composite of the clean page and the newest popup buffer (a popup paint comes without a
  view paint and the other way round, so both are kept). When it closes the clean page goes out at
  once and an `invalidate` is posted to the UI thread: *why posted and not called inside
  `on_popup_show(false)`:* called inside the callback it produced no repaint, and the select kept
  showing its old text until something else repainted. Mouse and wheel events at view coordinates
  need nothing extra, CEF routes them to the open popup (hover lights the row, a click picks it and
  fires `change`). **Escape** is the app's "give the keys back" and so also closes an open list
  without picking. Checked live (`settings_live`, scale 1 and 2): a list opens, hover and a click on
  a row change the select and its `change` reaches `forza.settings`, the list at the bottom edge opens
  upwards inside the picture, Escape closes it; the colour chooser and the date picker are drawn, a
  click in the colour field changes the input. **Not drawn:** the suggestion list of a `<datalist>`
  (Chromium shows it as a browser-side autofill popup, which CEF does not paint), file / colour
  *dialogs* of the OS. Use buttons, radio buttons, ranges, checkboxes and text fields where a list is
  not wanted; the list for theme authors is in `docs/themes/api.md` ("On the settings page"). The
  example's colour is still a row of swatch buttons and a hex text field (before task 306 a colour
  picker made the click do nothing). *Why a hex field next to the swatches:* the swatches are the quick way, the field is the way to any colour; it validates
  `#rgb` / `#rrggbb` and an invalid text is marked and not saved.
* **`window.close()` is a no-op (F286).** A script's close of the only window ended the helper (the
  card then said "the helper stopped"). The hardening script (`renderer::HARDEN_JS`, run in every
  frame's context) defines `close` on `Window.prototype` and on the window itself as an unwritable,
  unconfigurable no-op, so `self.close`, `top.close`, `parent.close`, `iframe.contentWindow.close()`
  (also a fresh iframe) and a prototype call all do nothing; and `WebLifeSpan::do_close` (the
  life-span handler) refuses a close the helper did not ask for (`browser::close` sets
  `CLOSE_ASKED`). *Why both:* the script works in every frame at once and costs nothing; `do_close` is
  the net under it for a variant the script missed. Live proof: `ui::settings_live`
  `window_close_in_a_page_does_not_end_the_helper`.
* Clipboard: egui turns Ctrl+C / X / V into `Copy` / `Cut` / `Paste` events. Paste is typed into the page
  as characters on one line (Enter would otherwise submit): a run of line breaks becomes one space, the
  ends are trimmed, so "one\ntwo" arrives as "one two" (a `<textarea>` gets spaces too: the app cannot
  know what has the focus); Copy and Cut ask the helper for the
  selection and put it on the system clipboard (Cut then sends Backspace).
* **Not supported:** drag and drop, input methods (IME / dead-key composition from the compositor),
  a datalist's suggestion list, multi-line paste (flattened), touch.

**Proof (I16).** `ui::settings_view::tests` (translator: click, drag capture, click counts, focus
rules, Escape, typing with umlauts, shortcuts, paste, wheel, key tables, page size);
`ui::settings_live` (`#[ignore]`, helper and runtime needed; command in the file header): events
go through `Forwarder::translate` and `PageRunner` into a probe page, and the theme's settings
handle and file show the result: hover (`mouseenter` / `mouseleave`), a click on a checkbox, on a
button, on a range (value 50 for a click in the middle), typing "aGr\u00f6\u00dfe \u20ac", Backspace, a paste,
Escape (later typing does not arrive), the wheel (3 lines = 180 px), a wheel outside (no scroll), the
file. In the real app (headless sway, debug build): pictures at 1280 and 800 wide with sharp text,
hover changes the Reset button's colour, a click toggles the checkbox and the file changes, typing
into the Driver name field changes the file, the wheel scrolls a tall probe page to 200 px,
`--test-overlay example` next to the app shows a change within 1 s. CPU (debug, headless, the app
repaints continuously: about 101 % of a core in every state, card or not): helper tree 0.2 % idle with
the card open, 0.4 % with the pointer moving over it, 0 % with the card hidden.

**Proof (height and wheel).** Unit tests: `settings_view::tests` (height rule: short page,
tall page capped, equal report ignored, a one-pixel overflow followed, the `calc(100vh + 10px)` page
followed six steps then left alone, a window change re-applies the last report; the wheel decision and
the translator leaving a turn to the tab; ctrl + wheel swallowed), `ctl` (strict parsing of the
report), `host` (`Layout::parse`), `theme_page` (the card follows reported heights up to 70 % of the
window). Live (`ui::settings_live`, real helper): the reports of a short, a tall and a
`min-height: 100vh` page, and the wheel rule against the real page. Real app in headless sway
(debug build), at 1280 x 900 the whole card is visible without scrolling and ends under the Reset
button (page 306 px high, no empty area); at 1280 x 600 the wheel over the card scrolls the tab (the
page cannot scroll) down to the end of the card; with a tall probe theme the wheel scrolls the page
(card and tab stay where they are) until its end, then the tab; at 700 and 760 px wide the example
is one column with the colour row on one line, no scrollbar in the page (a first version of the
rule treated a report 1 px over the view as "equal" and left a 0.6 px overflow with a scrollbar;
found in this picture, hence the exact-equality rule); a click on a swatch changes `accent` in
`theme-settings/example.json`, typed text changes `driver`, in one input run "ab", Escape, "cd" only
"ab" arrives. The sandbox hint of the card wraps like the Theme card's (seen with the sandbox
forced off, at 700 px and with a long reason in the pane-fit test).

### Proof (F286: fixes after an independent check; headless)

* The example's colour (swatches + hex field, see above): `ui::settings_live`
  `the_example_page_sets_its_colour_by_swatch_and_by_typed_hex` runs the REAL embedded example page: a
  click on the red swatch (found by its colour in the picture) sets `accent` to `#e5534b`, Tab and a
  typed `#0f0` save `#00ff00`, `#0f0x` is not saved, a typed `#ABCDEF` is saved as `#abcdef`;
  `FORZA_LIVE_PNG_DIR=<folder>` also writes pictures (default, active swatch, keyboard focus ring,
  invalid field). The default `--screenshot` of `example` is unchanged (sha256 `691ccb71...`).
* `window.close()`: the same file's `window_close_in_a_page_does_not_end_the_helper` (nine variants,
  then a click still answers) and `htmltheme::settings_live`
  `window_close_on_the_overlay_page_does_not_end_the_helper`. Without the fix the settings card
  failed with "the page failed: the helper stopped" (reproduced with the old helper).
* **`PageRunner::drop` and a hung page:** read and measured. `drop` sends `Quit` and joins the
  runner's thread, which drops the `Host`: `quit` plus closing the helper's stdin, a 3 s wait, then
  `kill`. A page stuck in `while (true) {}` only blocks its own renderer process; the helper's
  browser process still answers `quit`, so the drop took 40 ms
  (`a_hung_page_does_not_hold_up_stopping_the_runner`, which fails above 1.5 s). *No change made:*
  there is no wait on the page. (A helper whose own main loop is stuck would still cost the 3 s
  grace before `kill`, which is the same rule the overlay's host has.)
* Settings-file leftovers (`settings.rs` tests): `only_the_newest_broken_files_are_kept`,
  `keeping_a_file_aside_prunes_and_keeps_the_new_one`,
  `stale_temp_files_are_removed_on_load_and_live_ones_are_not`.

## 8. The minimap for themes

A theme can ask the app to draw **the app's own minimap** (the HUD minimap,
`hud/minimap.rs`, on the shared renderer `maprender`) at a rectangle of its choosing, **below or
above the theme's own picture**. The page-side API and what a theme author needs to know is
`docs/themes/api.md`; this section is the app side.

**Decisions and why.**

* **D12: the theme uses the app's minimap, with its own map settings. It cannot build the map
  itself.** The satellite image, the terrain and the 3D view are big, come from the user's game
  install and cost a GPU pass; a theme that needs a map says where, how it looks and which layers.
* **D19: the theme tells the app where; the picture is not handed into the page.** A page that got
  the map as pixels would also get the raw satellite image (D11: never handed to a theme) and the
  app would pay for a texture upload per frame. The theme only places a rectangle, so the map is
  drawn on the overlay surface by the app, in the same GL context as the page's picture.
* **D10: with the HTML renderer no built-in HUD module is drawn except this minimap and the
  notifications.** The built-in HUD pages (Layout, Minimap, Drive cluster, Race / Drift) are not shown while a theme is in use (D112). **The
  notifications are the one exception (D111, 2026-12-02):** the app draws its own toasts
  ("Gearbox mode: Race", "Backfire: OFF") on top of the theme's picture and of the minimap, with the
  user's Notifications settings, as a last pass of the frame (`WebHub::compose`,
  `Renderer::frame_notifications`). *Why:* the user's request while testing the HTML renderer,
  "Messages/Notifications should still show from the internal HUD": a message is about the app and
  must show with every theme without the theme's author doing anything. The data is **still** in
  `forza.data` (`hud.notifications`, third-party themes may use it; the shipped themes do not draw
  them, so nothing shows twice). A theme that draws them itself shows them a second time: the
  manual says it should not unless it has a reason (`docs/themes/data.md`).
* **D11 stays:** the page sees only `{ok: true}` (plus warnings about its own input) or an error
  about its own input. No pixels, no map data, no file paths, no co-op join codes.

### Message flow (minimap)

```
page   forza.minimap.set({x,y,width,height, shape, radius, layer, settings})        forza.js
         -> forza.call("minimap.set", opts)         (the existing call path: id, 256 KiB, 500/s)
helper   browser process re-checks size / name / rate, forwards {"t":"call",...} on stdout
host     reader thread (htmltheme/host.rs, `answer_call`) -> hud::placement::parse   <- the trust boundary
           ok:  Shared.map (MapSlot).set(rect, style)  -> {"t":"reply","ok":true,"result":{"ok":true[,"warnings":[...]]}}
           err: {"t":"reply","ok":false,"error":"x must be a number, got null (...)"}
         HostEvent::Placement (queued once, only when the slot changed in a way the overlay has to
           look at: first placement, a new style, a clear)
overlay  WebHub (overlay/web.rs) reads the slot at each draw: Supervisor::placement()
           -> map_rect(), merged_cfg(), Renderer::frame_theme_map()  (overlay/render.rs)
           -> hud::Hud::draw_map_only() -> hud::minimap::draw(...)  the built-in minimap's own code
```

The helper does not know the call: it forwards any `forza.call` and the app answers. The only
helper changes are additive: `{"t":"loading"}` (a main frame starts loading: see "State
lifetime") and `ready.api` (the API version, `"1.3"` now). An app that predates the `loading` line would only keep a
placement of the page before a reload until the next `minimap.set`.

### The trust boundary: `hud/placement.rs`

`placement::parse(&serde_json::Value) -> Result<Parsed, String>` is the only place the page's
values are looked at. **Strict struct, finite and clamped numbers, whitelisted enums, bounded
lists.** `x`, `y`, `width` and `height` are required numbers. NaN and Infinity cannot be sent over
JSON (they arrive as `null`), and the message says so. `width`/`height` of 0 or less is refused;
too big or too small is **clamped with a warning** (`width 1e9 is outside 20 to 2000, using
2000`) instead of refused, because a rectangle that changes size with the page's layout should
degrade, not vanish: the clamps are `SIZE_RANGE` 20..2000 px, `POS_LIMIT` ±32768, zoom 50..6000
m, angle 5..80°. Unknown keys are a warning (the page's text is capped in the message), a wrong
type or an unknown enum value is an error that names the field, the allowed values and the value
the page sent. Lists (`poiCategories`) are bounded to 64 items and refused before they are
iterated (a 10 000-item list costs one length check). Colours are `#rgb` / `#rrggbb` only.

**The theme's settings sit on the user's config, they do not replace it** (`Style::apply`): the
page's choice wins for what it set, everything it left out stays the user's value (a theme that
says only `zoom` still gets the user's layers and view mode). The merge is made once per
(style, user config) pair (`merged_cfg`, keyed on `Arc` pointers) and not per frame.

**`MapSlot`** (`Mutex<{current, pending, style_at}>`, one per helper start) holds the placement.
The rectangle is stored as it comes (cheap, per frame: `follow` sends one per frame while the
element moves). The **style** (shape, radius, layer, settings) is held behind an `Arc` that stays
the same while it does not change, and a *changed* style is applied at most every 250 ms
(`STYLE_INTERVAL`, the newest wins), so a page that flips settings every frame costs one config
merge and one 3D-scene rebuild four times a second at most. A moving rectangle never wakes the
overlay by itself: it is read at the next draw.

### Draw order and GL state

The overlay surface has one framebuffer. `WebHub::draw` makes two passes and the one that comes
first clears it:

* `layer: "below"`: `Renderer::frame_theme_map(.., clear = true)` (the minimap, with the clear),
  then the page's quad (`GlParts::draw(.., clear = false)`), which is premultiplied alpha, so the
  page's transparent pixels let the map show through and its opaque frame covers the map's edge.
* `layer: "above"`: the page's quad (clear), then the minimap over it.

The minimap pass is `egui_glow` plus, in the 3D view, the `gl3d` scene (the same code and
`Painter` as the built-in HUD's minimap, in the `Renderer` that exists anyway; `Renderer`
gained a second `Hud` (`theme_hud`) and `CoopLayer` so the theme's minimap and the Internal
path's never share animation state). **State in both directions** (`GlParts::prepare`): before
the quad, framebuffer 0, scissor, depth, stencil, cull face, depth mask, colour mask, blend
equation, active texture and viewport are reset, because `egui_glow` leaves the scissor test on
and the `gl3d` scene can leave the depth mask, the stencil test and the blend equation changed;
the other direction needs nothing (`egui_glow` sets all of its state at the start of its pass and
only needs framebuffer 0 bound, which `prepare` guarantees). `Renderer::paint` got a
`clear: Option<[f32; 4]>` so a pass over an earlier one does not wipe it.

* **The minimap's rectangle** is drawn at the fixed scale 1 (`design px = surface px`, which is
  also what the 20..2000 clamp assumes). **`circle`** is the biggest centred square of the
  rectangle. A rectangle fully off the surface draws nothing; one partly off is clipped by the
  surface.
* **The same fade as the page:** the map's alpha is `fade * settings.opacity`, `fade` being the
  page's own fade (`hud::anim::fade_step`). A hidden overlay (hotkey, game paused) fades both out
  together, and when the fade has ended and the surface is destroyed the placement is kept (the
  page does not know it was hidden); a show draws it again.
* **Not touched:** the built-in renderer. The `Internal` path calls `frame_at` as before: its
  body is the old closure moved verbatim into `feed_map`, the order of calls is unchanged, and
  `paint` gets `Some(clear)` where it used to clear. Proof: `cargo test render_spec_states
  -- --ignored`.

### Pacing: when is the minimap drawn?

The rule of the HTML path stays: **one picture per telemetry packet, presented when the helper's
`frame` line arrives** ("Pacing and order"). The minimap moves with every packet (the car), but a
**static page** (one that does not repaint when data arrives) produces no helper frame, so nothing
would be presented and the map would freeze.

`WebHub` therefore learns from the page, per placement (`Pace`):

* **Default: the page's pictures carry the minimap** (the page changes with data; measured
  frames = packets = 60/s, the map is drawn in the same pass as the picture).
* A packet that is **not followed by a picture within 25 ms** (`MAP_CHECK`; the helper paints
  within about 20 ms of data) switches this placement to **per packet**: the minimap is drawn on
  the packet itself, at most every 8 ms (`MAP_MIN_GAP`), drawing the helper's *last* picture
  under or over it (the texture is kept). A picture that arrives within 25 ms of a packet
  switches back.
* The overlay wakes by the same timers as before (`ANIM_FRAME` for the fade, `pacing::next_wake`
  for easing while no packets come, plus the end of the 25 ms wait), so a map that is still easing
  (the camera catching up, 3D data still loading) keeps frames coming for as long as it needs.

*Why this and not "draw the minimap at every packet always":* with a page that repaints on every
packet that would draw the map twice per packet (once for the packet, once for the helper's
picture), doubling the GPU time of the minimap. *Why not "only with the page's pictures":* a static
page with a map (the first version of most themes) would show a frozen map. Measured (headless
sway, 1080p, debug app build, overlay thread CPU, `FORZA_OVERLAY_THEME_STATS=1`): no minimap 5.4 to
6.6 %; minimap, page repaints on data 9.9 to 10.9 % (60.0 frames/s = 60.0 packets/s); minimap,
static page 6.5 to 7.8 % (60.0 minimap-only draws/s = 60.0 packets/s); minimap, page animated
by CSS 9.9 to 11.1 %.

The stats line has a new count, `minimap-only draws`, for those draws.

### State lifetime

The placement belongs to the **page load**: it is dropped, and the page must place it again, when

* the page **reloads** or navigates (the helper sends `{"t":"loading"}` for every main frame
  that starts loading; `reader` clears the slot and queues `HostEvent::Placement`),
* the theme's **files change** (test mode: that is a reload),
* the **helper restarts** (the slot lives in the host's `Shared`, which is made per helper
  start; between the helper dying and the new page loading no map is drawn),
* the theme or the renderer **changes** (the supervisor stops the host; the slot goes with it).

It is **kept** over hide / show (the surface is destroyed and made again, the page and its slot
live on). `Renderer::theme_map_off()` frees the minimap's GPU objects (3D scene, textures) when
the placement goes away, so a theme that stops placing it leaves nothing behind.

### Test mode, screenshots, no game install

* `--test-overlay`: the minimap is the real one with **fake data** (`htmltheme::fake`): the car on
  the roads of the sample map (or of the real ones with `--real-map`, D115), a fake navigation route
  and three fake co-op players, read-only (nothing
  is written to the user's config or the co-op state; the fake inputs are the same `nav_at` /
  `coop_at` that the data line carries, taken from `Feed::last` so the map and the page agree).
* `--screenshot` renders **the page** and, since D111, the **app's own notifications** over it
  (`screenshot::toasts` -> `overlay::notifications_picture`: the same `Renderer::frame_notifications`
  as the overlay, on a headless EGL device, composed over the page's premultiplied BGRA by
  `over_premultiplied`; nothing is drawn when none is alive at that script time). *Why:* a
  screenshot shows what the game shows, and the game shows the toasts over every theme. *Why not the
  minimap too:* it is a big map pass with data loads, and building a second renderer for the
  screenshot was rejected (it would drift from the real one); the toast is one egui pass with no
  data. Without any EGL device the picture is the page alone and a warning says so (the command
  stays display-free: no Wayland / X connection, no window). The picture may then differ by a few
  anti-aliasing pixels between a GPU and a software rasteriser **at the times a toast is alive**
  (freeroam 2 to 6 s, race about 4 to 6 s and 18 to 20 s ...: `docs/themes/testing.md`); a time without a toast
  is byte-identical as before. When a placement was
  set, one line goes to stderr (`note: the page placed the app's minimap at ...`) and the
  rectangle stays transparent. See `docs/themes/testing.md`.
* **No game install** (or no map data): the minimap degrades visibly but cleanly: the satellite
  image and the roads are not there, so the rectangle shows the map's frame, compass, the
  navigation route and the co-op players over whatever is behind it (the theme's picture
  below, the game above), and the log says `overlay: season map failed to load: no Forza
  Horizon 6 install found`. Nothing crashes and the page gets the same `{ok: true}`.
* **First start:** the map layers and the 3D terrain load in the background (about 2 s and 5 s
  with a warm cache, about 5 s and 12 s on the first start of a new data folder). Until then the
  map shows what is ready (the satellite image, the route, the players), as the built-in minimap
  does.

## 9. The Chromium runtime

How the Chromium files (CEF) get onto the user's machine and how the helper finds them. First the spike's findings on delivery (what the `cef` crate's build does, what is needed at run time, the system libraries), then the download and install the Theme page uses.

### Delivery (D9) and the helper process (D22)

#### What the `cef` crate's build does (tested)

`cef` 158 depends on `cef-dll-sys`, whose `build.rs`:

1. Resolves a CEF directory: `FLATPAK` / `NIX_CEF_BINARY` special cases, else `CEF_PATH` (a
   folder; the distribution is looked for in `$CEF_PATH/158.0.6/cef_linux_x86_64`, **and downloaded
   there if missing**), else its own `OUT_DIR`.
2. **Downloads** the *minimal* distribution from `https://cef-builds.spotifycdn.com` (340 MB) and
   extracts it (1.6 GB). With no `CEF_PATH` it lands in
   `target/<profile>/build/cef-dll-sys-<hash>/out/`, **per profile** (debug and release each get
   their own copy). Tested in a fresh target dir: build 3 min 58 s including the download.
3. **Compiles `libcef_dll_wrapper`** from the distribution's sources with cmake + ninja + a C++
   compiler (all three must be installed).
4. **Links `libcef.so` as a normal shared library** (`-lcef`; `NEEDED libcef.so` in the binary), so
   the file must exist at *link* time.
5. **Copies the runtime files next to the output binary** (`target/<profile>/libcef.so`, `*.pak`,
   `icudtl.dat`, `locales/`, `chrome-sandbox`, swiftshader files; 1.6 GB again).

At run time the binary has `NEEDED libcef.so` and **no rpath**: started from `target/release` it
fails with `error while loading shared libraries: libcef.so: cannot open shared object file`
unless `LD_LIBRARY_PATH` includes that folder (the cef-rs README says to export it). `crates/forza-web/build.rs`
adds `-Wl,-rpath,$ORIGIN`, so a helper with the runtime beside it starts on its own.

#### Can `forza-web` be built once and find the runtime in an arbitrary folder? Yes (tested)

Built once; the binary alone in `~/tmp/forza-d9/bin-only/`, the runtime (the 309 MiB set above, with
the stripped `libcef.so`) in `~/tmp/forza-d9/min3/`, nothing else on the machine. The app starts the
helper with `LD_LIBRARY_PATH=<runtime folder>` and `--forza-runtime=<runtime folder>` (which sets
CEF's `resources_dir_path` and `locales_dir_path`); frames flow and the pixel check passes. The
same helper with no `LD_LIBRARY_PATH` and no rpath hit fails to start (127, as above). CEF's
sub-processes (renderer, GPU, zygote) are the helper executable started again, so they inherit the
environment and find the runtime the same way.

What does **not** go away: the helper must be *linked* against a CEF of exactly the version it
runs with (the crate checks the API hash and pins `158.0.6`), so building the helper needs the full
distribution once, and a runtime download must be the matching version.

#### Verdict on D9

> **D9** The Chromium runtime is downloaded the first time a theme is switched on, into the app data
> folder, with a progress display.

- **Holds for the runtime**, for a prebuilt helper: the helper is a normal binary that can live
  anywhere; the app points it at `<app data>/web-runtime/` through `LD_LIBRARY_PATH` and the two
  path settings. The app itself stays small for everyone who never uses themes, as intended.
- **Does not hold as written for a source build.** Whoever runs `cargo build -p forza-web` has to
  have the distribution at build time (download 340 MB, 1.6 GB on disk per profile, cmake + ninja +
  g++), and the build also puts a second copy beside the binary. `cargo build` / `cargo run` of the
  app alone stays free of all that. A source user who wants themes therefore needs one extra
  documented step (`cargo build --release -p forza-web`, ideally with a shared `CEF_PATH` so the
  download happens once), and the first-use download in the app can then reuse that folder.
- **The download is bigger than it needs to be.** The official archive is 340 MB (324 MiB) and
  contains a 1.4 GB `libcef.so` with debug info. The run-time set stripped and repacked is **111 MiB**
  (tar.zstd) / 309 MiB unpacked. Options: (a) accept 324 MiB / 1.6 GB (then delete everything the
  helper does not need after unpacking: 309 MiB stay); (b) host a repack of the stripped minimal
  set for the pinned CEF version (needs a place to host it and a checksum in the app); (c) strip
  after download (needs `strip`, not guaranteed on a user's machine; or a Rust ELF stripper).
  **Decided by the user after the spike: (c).** See "Runtime delivery decision" below.
- Hence also: the runtime download must be **version-locked** to the helper (a mismatch fails at
  start), and updating the `cef` crate means a new runtime download for everybody.

#### Delivery through the installer

The helper reaches an installed app by the installer building it (`install.sh`, `build_helper`; the
rules and the *Why* are in section 1, "The installer builds the helper too"). What that means for
the build described above:

- `CEF_PATH` is `build/cef` in the clone (or the user's own), so the 340 MB archive (it stays in
  `build/cef/158.0.6/`) and its 1.6 GB unpacked distribution are fetched once; every update finds
  them. Without a fixed `CEF_PATH` the crate would download into the target dir, once per profile.
- Disk, measured: `build/target` 2.9 GB (the app's build 1.3 GB, plus the 1.5 GB copy of
  `libcef.so` and the other runtime files that step 5 above puts next to the helper in
  `target/release`), plus `build/cef` about 1.9 GB (archive and unpacked distribution): **about
  5 GB**. The installed `build/forza-web` itself is 1.2 MB. Only `build/forza-web` is used at run
  time; `target/release/libcef.so` beside the helper's build is not (the app points the helper at the
  runtime in `<app data>/web-runtime` with `LD_LIBRARY_PATH`).
- Time, measured with the distribution already on disk: the clean app build 3 min 06 s, the helper
  19 s (the wrapper library and the copy of the runtime files); a second install with nothing
  changed 0.4 s in all (helper 0.13 s); changing `CEF_PATH` between runs makes the helper build
  rerun (about 11 s, no download). A first install with an empty `build/cef` adds the download and
  unpacking (about 4 minutes in total, section 9 above).
- The helper alone in an empty folder starts: the installed app, with `build/forza-web` as the only
  helper file and only `FORZA_WEB_RUNTIME` set, takes `--screenshot` and the picture is the example
  theme's (same hash as the test mode's reference). Nothing else has to be copied beside it.
- **Version skew.** After a failed helper build the previous `build/forza-web` stays, so a new app can
  meet an old helper. The `ready` line carries `protocol` and `api`, but the app does not check
  them (`host.rs` reads only `sandbox` from it); an old helper that speaks a changed protocol would
  show as the theme failing to run three times and the built-in HUD. *Open:* a check of `protocol`
  against the app's own number would turn that into a clear reason on the Theme page.

#### Runtime delivery decision (made by the user after the spike)

**The runtime download is the official CEF archive, stripped on the user's machine after it is
downloaded. The project hosts no repack.** *Why:* the official archive is 340 MB and unpacks to
1.6 GB only because `libcef.so` carries debug info; stripped, the files the helper needs are
about 310 MB. Not hosting a repack means no place to host and no re-upload per CEF update: the
archive comes from the CEF build server the `cef` crate already uses.

*What stripping needs at run time (a finding of the spike; built in I10, see "The runtime download
(I10)": it tries `strip`, `llvm-strip` and `objcopy` and keeps the unstripped library if none
works):* `strip --strip-unneeded` from binutils is what the spike used (1,493,531,824 to
284,933,280 bytes). On this machine `strip` is `/usr/bin/strip` from the `binutils` package, but
a normal user install does **not** guarantee it: binutils comes with a developer toolchain
(`build-essential`, `base-devel`), not with a desktop. So the app cannot assume it. Options:
(1) use `strip` when found and otherwise fall back to (2) or (3); (2) strip in-process with a
Rust ELF library (the `object` crate has a read/modify/write ELF API, `object::build::elf`;
**not tried**, and `libcef.so` is 1.4 GB, so the memory use of an in-memory rewrite has to be
checked); (3) skip stripping and keep the 1.4 GB file (then the download costs 1.6 GB of disk,
and the cold start reads a bigger file). Deleting the files the helper does not need (the
"Not needed" list above) is plain file removal and works with any of them. A truncated archive
or a failed strip must leave the previous working runtime in place (strip into a new folder,
then rename it over).

#### System libraries (not part of the runtime download)

`libcef.so` links dynamically against system libraries that the CEF archive does **not**
contain. `readelf -d libcef.so | grep NEEDED` on the stripped file (CEF 158.0.6) prints 32
entries; five of them are the C library itself (`libdl.so.2`, `libpthread.so.0`, `libm.so.6`,
`libc.so.6`, `ld-linux-x86-64.so.2`) and are always there. The other 27, exactly:

```
libglib-2.0.so.0     libgobject-2.0.so.0  libgio-2.0.so.0      libnspr4.so
libnss3.so           libnssutil3.so       libsmime3.so         libatk-1.0.so.0
libatk-bridge-2.0.so.0  libatspi.so.0     libdbus-1.so.3       libcups.so.2
libX11.so.6          libXcomposite.so.1   libXdamage.so.1      libXext.so.6
libXfixes.so.3       libXrandr.so.2       libgbm.so.1          libexpat.so.1
libxcb.so.1          libxkbcommon.so.0    libcairo.so.2        libpango-1.0.so.0
libudev.so.1         libasound.so.2       libgcc_s.so.1
```

The helper binary itself needs only `libcef.so` and `libgcc_s.so.1` beyond libc. If one is
missing the dynamic loader stops the helper with exit status 127 ("error while loading shared
libraries"), **even in offscreen mode**: no window is ever opened, but the libraries are
linked anyway. Neither the runtime download nor the app brings them. A minimal Wayland-only
install may lack `libcups`, `libnss3` (with `libnssutil3`, `libsmime3`, `libnspr4`),
`libatk-bridge-2.0` (with `libatspi`) and the X11 libraries (`libX11`, `libXcomposite`,
`libXdamage`, `libXext`, `libXfixes`, `libXrandr`, `libxcb`). **The real feature must check for
them before it starts the helper** (`runtime::missing_system_libs` does this with `ldd`; calling it
is part of the Theme page, I12) (read `libcef.so`'s `NEEDED` list, or `dlopen` each name)
**and tell the user which ones are missing**, with
the package name for the distribution, instead of letting the helper die with a loader message
in a log. Verified here only that all of them resolve on this machine
(Arch based, full desktop); the "may lack" list is an expectation, not a test.

### The download and install (I10, D9, D23)

`src/htmltheme/runtime.rs` installs the Chromium runtime into
`<app data>/web-runtime/` (the folder `host::find_runtime` already looks in). **The Overlay tab's Renderer pages (I12, D112)
call it:** `status`, `install` (on its own thread, with the progress bar),
`remove` and `missing_system_libs`. `FORZA_WEB_RUNTIME` (a folder) still points the helper at a
runtime that was not installed by the app (development). The Renderer choice and the Theme page edit `overlay.renderer`,
`overlay.theme` and `theme_network` (see "The Renderer page" in `docs/features/overlay.md`), and its
test-mode switch starts a second instance of the app with `--test-overlay <id> --scenario <name>`.
`host::find_runtime` is unchanged; the gate that keeps the Html renderer from being used without a
runtime lives in `app.rs` (`ThemePage::html_allowed`, checked where the overlay's renderer is
chosen).

**Development override.** `FORZA_WEB_RUNTIME_DEV=1` together with
`FORZA_WEB_RUNTIME_URL=http://127.0.0.1:PORT/<archive>.tar.bz2` makes `install()` fetch that
archive over plain http from a local server (one stderr line says so). Checksum, size and file list
stay pinned, so only the pinned archive can be installed this way; without the `DEV` flag the URL
variable is ignored. *Why:* the Theme page's download can be tried end to end (progress, cancel,
errors) without the 300 MB going over the network each time.

#### API (what the Theme page builds on)

```rust
htmltheme::runtime::status() -> Status              // Missing | Partial | Ready{version} | WrongVersion{found}
htmltheme::runtime::install(progress: &dyn Fn(Progress), cancel: &AtomicBool)
                                  -> Result<Installed, InstallError>   // BLOCKING: call on your own thread
htmltheme::runtime::remove() -> io::Result<()>      // runtime + every leftover; the helper must not be running
htmltheme::runtime::missing_system_libs(runtime_dir: &Path) -> Vec<String>
htmltheme::runtime::runtime_dir() -> PathBuf        // <app data>/web-runtime
// status / install / remove also as `*_in(base: &Path, ...)` taking the app-data folder (tests)
Progress { phase: Phase, done: u64, total: u64 }    // total 0 = unknown; .fraction() -> Option<f32>
Phase = Downloading | Verifying | Unpacking | Stripping | Done
Installed { version, stripped: bool, size_on_disk: u64 }
InstallError = Cancelled | NoDownloader | Network(String) | DiskFull{needed,free} | ChecksumMismatch{..}
             | Unpack(String) | Io{what,error} | AlreadyRunning      // Display = a full English sentence
```

`install` calls `progress` from its own thread, at most about ten times a second (the UI keeps the
last value in a `Mutex` and reads it each frame), and checks `cancel` about every 100 ms. Phases
arrive in order; `done`/`total` are bytes of the phase (for *Unpacking*: bytes of the compressed
archive read, since the unpacked size is not known; *Stripping* is one step with total 0). Already
`Ready`: returns at once. A second `install` in the same process while one runs is refused
(`AlreadyRunning`); two *app* processes at once are not guarded. Errors are plain English for the
user; the UI passes them through `tr()` as a whole or shows them as detail. **A failed strip is not
an error** (see below): `Installed::stripped` says what happened.

#### Pinned (one block at the top of `runtime.rs`)

| | |
|---|---|
| CEF version | `158.0.6` (the part after `+` in the `cef` entry of `Cargo.lock`: `158.0.0+158.0.6`) |
| URL | `https://cef-builds.spotifycdn.com/cef_binary_158.0.6+g23f1736+chromium-158.0.8127.89_linux64_minimal.tar.bz2` (the CEF build server the `cef` crate itself uses) |
| Size | 339,902,305 bytes (the server's `Content-Length` says the same) |
| SHA-256 | `c0bac72cf0bc15e49940d5e59768c6c83f5a0b883e7ae01b025bf3bb6963db07`, computed from the archive of the spike; that archive's SHA-1 `ec558d6b418d5e31c8ee630f53c3983128d1cbe0` equals the one in the CEF build index (`archive.json` of the unpacked distribution), so the SHA-256 is of the archive the CEF project published |

*Why SHA-256 in the source and not the index's SHA-1:* `sha2` is already a dependency, and a hash
pinned in the source cannot be changed by whoever serves the file (the index comes from the same
host). **Bumping the `cef` crate:** the steps are in the comment above the constants (find the new
`linux64_minimal` archive in `https://cef-builds.spotifycdn.com/index.json`, download it once, fill
in version, URL, size and SHA-256). The unit test `pinned_matches_the_helper` reads `Cargo.lock` and
fails until the pinned version agrees with the `cef` crate the helper is built with. The pins are
the Linux archive; the Windows set (`windows64_minimal`) is in "Windows" (section 12).

#### The flow, and why

1. **State first.** `Ready` = the runtime folder has `forza-runtime.json` (the version marker, written
   **last**, before the folder is renamed into place) with the pinned version, and a `libcef.so`.
   `Partial` = a half download, a staging folder, or a runtime folder with no readable marker.
   `WrongVersion` = a complete runtime of another version (the helper would not start with it; it is
   replaced). *Why a marker and a swap:* the folder `web-runtime` only ever appears by one rename of a
   finished staging folder, so an interrupted install is never mistaken for a good one, and an old
   runtime keeps working until the new one is complete.
2. **Free space** is checked up front on Linux (`statvfs`): remaining download + 1.6 GB.
3. **Download** to `<app data>/web-runtime.part` (never `/tmp`: same file system as the target, and
   `/tmp` is RAM here) with `curl`, resumable (`--continue-at -`; the server sends `Accept-Ranges`).
   *Why `curl`/`wget` and no HTTP crate:* it is the pattern of the `cloudflared` download
   (`coop::ensure_cloudflared`): no new dependency, Windows 10+ ships `curl.exe`, argument vectors
   only (no shell), progress by polling the growing file, kill on cancel. `wget` is the fallback when
   `curl` is not found; neither gives `NoDownloader` ("install curl"). Options: `https` only, also
   after redirects (`--proto =https --proto-redir =https`), at most 5 redirects, a generic
   `User-Agent: forza-telemetry-runtime-installer`, and `--speed-limit 1000 --speed-time 60` so a
   stalled connection fails (and can resume) instead of hanging. A network failure **keeps** the
   `.part` (the next install resumes it); a **cancel deletes** it (the user said no); a server that
   refuses ranges makes one restart from zero.
4. **Verify** the SHA-256 of the whole file **before anything is unpacked**. Mismatch: the file is
   deleted, `ChecksumMismatch`, nothing was unpacked (tested).
5. **Unpack only the needed files**, streaming, in one pass, into `web-runtime.staging/` (the 1.5 GB
   unstripped `libcef.so` is the only big temporary; nothing else of the 1.6 GB is written). Files
   and layout: see below. Every entry's path is checked, written or not: a `..` component, an
   absolute path or a drive prefix aborts with `Unpack` ("would end up outside the runtime folder").
   Entries are never written at their archive path but at the fixed destination of the file list;
   links and folders are never extracted; reading stops once all files are found. Tested with `..`,
   absolute and leading-`..` entries. The `.part` is deleted afterwards (frees 340 MB before the strip
   needs room for its output).
6. **Strip** `libcef.so` (below), write the marker, then swap: `web-runtime` (if any) is renamed to
   `web-runtime.old`, the staging folder to `web-runtime`, the old one removed. If the second rename
   fails the first is undone. On any failure or cancel the staging folder is removed (a drop guard)
   and an existing runtime is untouched. The next install removes stale `.staging` / `.old`.

**The archive tool: the `tar` and `bzip2` crates, not the system `tar`.** Both are pure Rust
(`bzip2` without `bzip2-sys` is `libbz2-rs-sys`), both already in `Cargo.lock` (the helper's build
pulls them in through `cef`), so the app gains two small dependencies and needs no C compiler for
them. Against the system `tar`: GNU `tar` shells out to a `bzip2` binary that a minimal install may
lack, Windows' `tar.exe` (bsdtar) differs from GNU in flags, progress would have to be guessed from
the output size, and a cancel would mean killing a child. In process, the path check is ours,
progress is the compressed bytes read, cancel is a flag in the reader, and the test archives
(including `..` entries) can be built in the test. Cost: about 40 s for the pure Rust decode of
1.6 GB (the system `tar -t` needs 37 s for the same pass).

**Needed files** (from the spike, "Runtime size"), archive path below the top folder to runtime
path: `Release/libcef.so`, `Release/chrome-sandbox` (kept; I23 found it is **not used**: Chromium looks for the setuid
helper next to the *helper executable*, and this copy is not setuid; see "The sandbox (I23, D24)"),
`Release/v8_context_snapshot.bin`, `Resources/icudtl.dat`, `Resources/resources.pak`,
`Resources/chrome_100_percent.pak` (all three flat) and `Resources/locales/en-US.pak` to
`locales/en-US.pak`: the spike's 323,970,822 bytes plus `chrome-sandbox` (32,080) plus the marker
(134). Skipped: `chrome_200_percent.pak`, the other locale files, `libvk_swiftshader.so`,
`vk_swiftshader_icd.json`, `libvulkan.so.1`, `CREDITS.html`, `include/`, `libcef_dll/`, `cmake/`.
*Open:* swiftshader is the software fallback for WebGL on a machine without a usable GPU; with the
default `disable-gpu` flag a theme that uses WebGL may need it (16.5 MB). The spike did not test
WebGL, so it stays out until someone does.

**Strip, and the fallback.** Tried in this order, each as `<tool> --strip-unneeded` writing a new
file next to `libcef.so`: `strip`, `llvm-strip`, `objcopy`. The result is trusted only if the tool
exited 0 and the file starts with the ELF magic and is non-empty and smaller than the original; it
is then renamed over the original (a failing tool never leaves a half-written library). A tool that
is not installed, fails, or produces something else is skipped. **If none works, the unstripped
1.49 GB library stays and the install still succeeds** with `Installed::stripped == false`: the
runtime works the same (1.6 GB on disk, a slower cold start); the UI can say that installing
binutils and reinstalling would save about 1.2 GB. *Why not an error:* a working theme renderer is
worth more than the disk space, and D23 (no repack hosted by us) holds either way. *Why no
in-process ELF stripper:* the user did not want one unless trivial, and it is not (a 1.5 GB file
would have to be rewritten, e.g. with the `object` crate). The marker records `stripped`.

**System libraries** (see "System libraries" above). `missing_system_libs(runtime_dir)` runs `ldd`
on the installed `libcef.so` (`LC_ALL=C`) and returns the names on `=> not found` lines, sorted.
*Why `ldd`:* it uses the real loader's search (ld.so.cache, multiarch folders), which is exactly what
the helper will hit; `dlopen`ing the 27 names would load NSS, CUPS and others into the app itself,
and reading `DT_NEEDED` ourselves resolves nothing. It returns an empty list when it cannot tell
(no `ldd`, no `libcef.so`, not Linux), so the helper's own start failure still applies. It names
libraries, not packages (package names differ per distribution). Verified here: nothing missing on
the full desktop this was built on; the "not found" parsing is unit-tested on sample output only (no
machine lacking the libraries was available).

#### Failure cases (tested with a local HTTP server on 127.0.0.1 unless noted)

| Case | Result |
|---|---|
| Good archive | `Ready`, only the needed files, no `.part` / staging left, phases in order, second install does nothing |
| Wrong checksum | `ChecksumMismatch`, download deleted, nothing unpacked (no `Unpacking` progress) |
| `..` / absolute / leading `..` entry | `Unpack`, nothing outside the folder, staging removed, the verified download kept |
| Archive lacks a needed file | `Unpack("the archive does not contain ...")`, nothing installed |
| Cancel while downloading | `Cancelled`, `.part` deleted, `Missing` |
| Cancel while unpacking | `Cancelled`, staging removed |
| Connection dropped mid-download | `Network(...)`, `.part` kept, `Partial`; the next install sends a `Range` request and finishes |
| Nothing listens | `Network("curl: (7) ...")` (curl's own message) |
| No `curl` / `wget` | `NoDownloader` (tested with an empty downloader list; `wget` alone also tested) |
| Not enough space | `DiskFull{needed, free}` before the download. A disk that fills up mid-way (curl exit 23, a failed write) maps to `DiskFull` too, **not tested** |
| Interrupted install (staging, `.old`, marker-less folder, broken marker) | `Partial`; the next install recovers |
| Another version installed | `WrongVersion`; install replaces it |
| No usable strip tool | install succeeds, `stripped: false` (fake tools, including ones that "succeed" without a valid result) |

#### Measured (this machine, Arch, release build; one real run)

| | |
|---|---|
| Download, real server, 339,902,305 bytes | 16.4 s (about 21 MB/s) |
| Verify (SHA-256 of 340 MB) | 1.2 s |
| Unpack (pure Rust bzip2, 7 files written, 1.49 GB `libcef.so`) | 38 to 42 s |
| Strip (`strip` from binutils) | 0.7 s |
| **Whole install** | **56.7 s** (46.2 s from a local copy of the archive) |
| **Peak disk use** (app-data folder sampled every 0.3 s) | **1.87 GB**: archive 340 MB + unstripped library 1.49 GB + the small files, at the end of unpacking; the up-front check asks for remaining download + 1.6 GB |
| Final size | **324,003,036 bytes** = 323,970,822 (the spike's set) + `chrome-sandbox` 32,080 + marker 134 |
| Against the spike's `min3` | the six shared files are byte-identical (`cmp`), `libcef.so` included (284,933,280 bytes: the same `strip --strip-unneeded`) |
| Proof | `env -i HOME PATH TMPDIR FORZA_DATA_DIR FORZA_WEB_BIN FORZA_WEB_RUNTIME=<installed> forza-telemetry --screenshot shot.png`: PNG sha256 `691ccb71d1b7800fb50d536102c1fce11e10066c922a6b5d50a22d0b933598f0`, the same as with `min3` |

The real run is the ignored test `htmltheme::runtime::tests::real_install`
(`FORZA_RUNTIME_E2E_DIR=<scratch app data> cargo test --release htmltheme::runtime::tests::real_install -- --ignored --nocapture`;
with `FORZA_RUNTIME_E2E_URL=http://...` it takes the pinned archive from a local server instead).

#### Open items of the download

- *(done)* `host::find_runtime` applies the Theme page's readiness rule to the default folder
  (`status()` = `Ready`, so a half-unpacked folder counts as not installed) and takes a folder named by
  `FORZA_WEB_RUNTIME` as it is (it only needs `libcef.so`). The Theme page offers *install* on anything
  but `Ready` and shows the result of `missing_system_libs` after an install.
- **Windows** (I19): has its own pin and file list (see "Windows" (section 12)); no free-space check and no
  strip step there. Untested.
- `chrome-sandbox` is installed but not made setuid (that needs root) and **not used** (I23: the
  namespace sandbox needs no file, and Chromium looks for the setuid one next to the helper, not
  in the runtime). It could be dropped from the file list (32 KB).
- Two app processes installing at once are not guarded.

## 10. Sandbox and request blocking

Two independent layers keep a theme (someone else's JavaScript) away from the machine: Chromium's own **sandbox** (what a bug in Chromium could do) and the helper's **request blocking** (what the page may load or connect to). First the sandbox, then the blocking, with the optional allow-list proxy for a theme the user allowed to use the network.

### The sandbox (I23, D24)

**Chromium's own sandbox is on for every helper**, in the overlay, in
`--test-overlay` and in `--screenshot`, with the network on or off. A theme is someone else's
JavaScript; the sandbox limits what a bug in Chromium's renderer, triggered by a page, could do to
the machine. Where the system cannot provide one the helper runs without it and says so (below).
Code: `crates/forza-web/src/sandbox.rs` (the decision), `main.rs` (`no_sandbox` in `Settings`, the
`ready` line), `src/htmltheme/host.rs` (`Sandbox`, the log line, `Host::sandbox()`, `Host::sandbox_off_reason()`).

**What "on" means here, by mechanism** (all measured on this machine, Arch, kernel 7.3,
`kernel.unprivileged_userns_clone = 1`, `user.max_user_namespaces = 127780`):

- **The namespace sandbox** (Chromium's first choice): no setuid file, no root. Chromium's zygote
  (`--type=zygote`, an exec of the helper binary) is started in a new **user, pid and net namespace**
  and chroots into an empty, unreachable directory (`/proc/<n>/fdinfo`); every process it forks
  (the renderers, one utility process) gets its **own pid namespace** and shares one **net
  namespace that holds only `lo`** (0 bytes, 0 packets), runs with no capabilities, `NoNewPrivs: 1`
  and a **seccomp-bpf filter** (`Seccomp: 2`).
- **seccomp-bpf** only (no namespaces) is also what the **GPU process** gets, and a **second
  zygote** (`--no-zygote-sandbox`, in the host namespaces) forks it. With `disable-gpu` the GPU
  process still exists (software compositing).
- **The setuid `chrome-sandbox`** is Chromium's second choice, used only when the namespace route
  fails. It must sit **next to the helper executable** (Chromium looks in the directory of
  `/proc/self/exe`, or in `CHROME_DEVEL_SANDBOX`), be owned by root and have mode 4755. The file
  in the runtime download (`<app data>/web-runtime/chrome-sandbox`, 0755, the user's) is therefore
  **never used**, and nothing in the app makes anything setuid or asks for root. It is a manual step
  for a system without user namespaces (see "Distribution").

**Which processes, measured** (`/proc/<pid>/status`, `/proc/<pid>/ns/*`; the helper started by the
app in headless sway, runtime laid out like the installed one; process types are told apart by
their threads because forked children keep the zygote's command line):

| Process | `Seccomp` | `NoNewPrivs` | user / pid / net namespace | Sandboxed? |
|---|---|---|---|---|
| browser (`forza-web` itself) | 0 | 0 | the app's | **no, by design**: it is the trusted part (see below) |
| zygote `--no-zygote-sandbox` | 0 | 1 | the app's | no (it only forks GPU and utility processes, which filter themselves) |
| sandboxed zygote and its init | 0 | 1 | own, own, own | namespaces + chroot, no capabilities |
| **renderers** (3 to 4 here) | **2** | 1 | **own / own each / shared empty net** | **yes, fully**; `/proc/<pid>/root` is `/proc/<n>/fdinfo`, `ls /proc/<pid>/root/` fails with `No such process` |
| other utility process from the sandboxed zygote | 2 | 1 | own / own / shared | yes |
| GPU process | 2 | 1 | the app's | seccomp only |
| network service (`--utility-sub-type=network.mojom.NetworkService`) | **0** | 1 | the app's | **no**: Chromium does not sandbox it on Linux by default |

Unsandboxed, for comparison (`no-sandbox`): every process has `Seccomp: 0`, the renderer's
`/proc/<pid>/root` is `/` (listable) and it shares the app's network namespace.

**What a renderer still needs, and does not.** `renderer.rs` (`on_context_created`, the V8
injection of `forza.js`, the process messages) uses only Chromium's IPC, so it is unchanged and
works: the 130 checks of the helper driver pass sandboxed and the page API, data frames, `call`
and `forza.ack` behave as before. The renderer opens **no file and no socket of its own**. Fonts
come through Chromium's font IPC with the browser process (the example screenshot is byte for byte
the same with and without the sandbox, sha256 `691ccb71...`). **The shared-memory file** (`/dev/shm`)
is created by the app and opened, mapped and written **only by the browser process**, which is
never sandboxed; the renderer never sees it. The theme files are served by the browser process
(the `forza-theme` scheme), not read by the renderer.

**The decision, and the fallback** (`sandbox::decide`, browser process, before anything else
starts, because the check forks). Chromium decides in `ZygoteHostImpl::Init`: no `--no-sandbox`:
namespace sandbox if `Credentials::CanCreateProcessInNewUserNS()`, else the setuid one if a
`chrome-sandbox` is found, else **`LOG(FATAL)` "No usable sandbox!" and the helper dies with
SIGTRAP**, which would make the app's supervisor restart it three times and fall back to the
built-in HUD. A person who asked for a theme should get it, so the helper asks the same question
first:

1. `no-sandbox` among the Chromium flags (`FORZA_WEB_FLAGS`): **off**, reason "the no-sandbox flag
   was given". This is the opt-out for debugging
   (`FORZA_WEB_FLAGS=disable-gpu,no-sandbox`; the list *replaces* the default `disable-gpu`).
2. Running as root: **off** (Chromium refuses a sandbox for root and exits).
3. The probe (`probe_userns`): fork a child; in it `unshare(CLONE_NEWUSER)`, write the id maps, then
   what the zygote creates, `unshare(CLONE_NEWNET | CLONE_NEWPID)`, and Chromium's own nested
   `unshare(CLONE_NEWUSER)`. All four succeed: **`namespace`**. The third step is there because
   Ubuntu's AppArmor restriction lets the first `unshare` succeed and takes the capabilities away
   inside the new namespace. Nothing is installed or changed.
4. Else a root-owned, setuid `chrome-sandbox` next to the helper (4755): **`setuid`**.
5. Else **`off`**, with the failing step and the OS error, e.g. `unprivileged user namespaces are
   not available here (unshare(CLONE_NEWUSER): Operation not permitted) and there is no setuid
   chrome-sandbox next to the helper`.

`off` starts Chromium with `no_sandbox` (so the children get `--no-sandbox`). The result goes
three places: the **`ready` line** (`"sandbox":"namespace"|"setuid"|"off"`, plus `sandbox_why` for
`off`; additive, see "Helper to app"); **one log line per helper start** from the app
(`overlay: theme helper: Chromium's sandbox is on (namespaces)` / `... is OFF, the theme runs
without it: <why>`); and the app's state: `Host::sandbox()` / `Supervisor::sandbox()` (the kind) and
`Host::sandbox_off_reason()` (the helper's cleaned, capped reason text, `Some` only for `off`). The
Theme page shows it: when the first picture arrives the supervisor sets
`ThemeState::Running { no_sandbox }` with that reason, and the Theme card prints one amber line
under the status line (Theme card) when it is `Some` (nothing when the sandbox is on); see "The Renderer page" in
`docs/features/overlay.md`. *Why not fall back to the built-in HUD:* the theme is what the user asked
for and the sandbox is an extra layer; the user is told, and can fix the system.

*Tested without root and without touching a system setting:* a helper started under a seccomp
filter that denies `unshare` and `clone` with `CLONE_NEWUSER` (what a container runtime's default
profile does; a small C wrapper, `nouserns`, in the scratch folder) logged the OFF line above, ran
with `--no-sandbox` on every process, rendered the same picture (screenshot sha256 identical; in headless sway the same pixels) and
passed the driver (119 of its 130 checks; the `net` scenario, which sends a real request, ran only
sandboxed). *Not tested:* a real Ubuntu 24.04 AppArmor policy, Flatpak, a real setuid
`chrome-sandbox` (needs root); those paths are the same code as the simulated one, and the
AppArmor check (step 3) is reasoned from Chromium's documentation, not run.

**GPU process and `ozone-platform=headless`.** With the Wayland ozone platform Chromium leaves the
GPU process **without its seccomp filter** (`Seccomp: 0`; with the headless platform it is `2`),
measured with the same flags otherwise. The helper draws offscreen and needs no display, so the
app now always passes `ozone-platform=headless` (`host::chromium_flags`; a platform named in
`FORZA_WEB_FLAGS` wins). Same picture (headless sway, same pixels as with the Wayland platform), no connection to the
compositor; the CPU was not measured again (the spike found no effect of the platform).

**Cost** (helper alone, 1080p and 4K, `disable-gpu`, a page that changes every frame at 60 data
lines/s, 20 s, medians; the machine was busy with other work, so the CPU figures carry about
+-1.5 points of noise):

| | sandbox on (`namespace`) | `no-sandbox` |
|---|---:|---:|
| Start to first frame, 1080p (2 batches of 4 starts, page cache warm) | 201 and 212 ms (138 to 232) | 193 and 128 ms (118 to 196) |
| Same, 4K (3 starts) | 198 ms | 141 ms |
| Helper tree CPU, 1080p (2 batches) | 13.4 and 13.6 % of a core | 16.3 and 12.1 % |
| Helper tree CPU, 4K | 20.7 % | 21.7 % |
| Memory (PSS sum), 1080p / 4K | 330 / 402 MB, 11 processes | 320 / 391 MB, 9 processes |

So the sandbox costs **about 50 to 80 ms of start-up** (the sandboxed zygote and its namespace
set-up), **about 10 MB and two more processes**, and **no CPU that shows above the noise**; the
60 frames per second are unchanged (60.0 in every run).

**What the sandbox does not protect**
- **The browser process** (our Rust code and CEF's browser side): not sandboxed, runs as the user.
  It serves the theme files, enforces the blocking rules, runs the allow-list proxy, writes the
  shared memory and reads the app's stdin. A bug in *it* is not contained; that is why everything a
  renderer sends is still treated as untrusted there (sizes, names, JSON re-checked, rate limits).
- **The network service**, which makes every connection of a granted theme, is not sandboxed by
  Chromium on Linux. `enable-features=NetworkServiceSandbox` was tried: the process then got a
  seccomp filter but ran in a net namespace holding only `lo` (so no network) and was started
  twice; not used.
- **The GPU process** has a seccomp filter but no namespaces.
- **Our proxy and the grant** (D15): the sandbox does not decide what an allowed theme sends to an
  allowed host; **the data we hand the theme** (player names, positions) is the theme's to use.
- The kernel's own attack surface: user namespaces expose more of it, which is why some systems
  turn them off.

**Distribution.** Ubuntu 23.10 and later restrict unprivileged user namespaces by AppArmor
(`kernel.apparmor_restrict_unprivileged_userns = 1`): the helper then runs unsandboxed with the
log line. The fixes are the user's or packager's: an AppArmor profile that grants `userns` to the
installed helper, or a setuid `chrome-sandbox` **next to the helper** (`sudo chown root:root
chrome-sandbox && sudo chmod 4755 chrome-sandbox`, a manual root step the app never does). Older
Debian kernels (`kernel.unprivileged_userns_clone = 0`), `user.max_user_namespaces = 0`, container
runtimes with a default seccomp profile (Docker, Podman, most CI) and Flatpak (its own sandbox
forbids nested user namespaces) all end in the `off` branch. A package that installs the helper
setuid (mode 4755, root) gets the `setuid` kind automatically. The helper's
`/dev/shm` use is unaffected (the browser process owns it).

*Known limits:* the probe is Chromium's own check plus one step, but a system where the probe
passes and Chromium still fails to start its sandbox would end in the supervisor's three tries and
the built-in HUD (nothing was seen here). The kind `setuid` has never run here.

### Blocking (D15)

*The rule:* a theme can load its own files and nothing else; the network is a per-theme grant
(`--forza-allow-network`), and even then only addresses outside this machine and the local
network. It is enforced in the helper **at request-handler level** (CEF `ResourceRequestHandler`,
which sees every network request of the page: `fetch`, XHR, images, CSS, scripts, fonts, workers,
`import()`, iframes) plus navigation of any frame (`on_before_browse`), and, behind the handlers,
by the layers below. Not by a CSP alone (a CSP does not cover every kind of request).

**The top frame never leaves the theme, with the network granted or not.** A navigation of the
overlay page itself (a link, `location = ...`, a form submit, a meta refresh, a redirect) is
refused unless it goes to `forza-theme://theme/...` or `about:blank` (`Policy::check`, `main`).
*Why:* the overlay showing some web page is never wanted, and a form post or a redirect to a
server is the page handing it data. Tested, granted, against a local listener: `location.href`,
`location.replace`, a form `POST`, a meta refresh and a link click each end in a `blocked` line
(`the page may not navigate away from the theme`, `navigation: true`) and 0 requests at the
listener; the page is still at `forza-theme://theme/index.html` afterwards. Iframes may go to
`http:` and `https:` with the grant (see below).

Without `--forza-allow-network`:

| Address | Result |
|---|---|
| `forza-theme://theme/...` | allowed, served as above |
| `data:` | allowed as a sub-resource (image, font, `fetch('data:...')`); a `data:` **navigation** is refused |
| `blob:` | allowed for the page's own blobs (`blob:forza-theme://theme/<uuid>`, from `URL.createObjectURL`); another origin's blob is refused |
| `about:blank`, `about:srcdoc` | allowed (empty iframes) |
| `http:`, `https:`, `ws:`, `wss:` | **refused**, also to `127.0.0.1` and the LAN |
| `file:`, `ftp:`, `chrome:`, `devtools:`, `chrome-extension:`, `view-source:`, any other scheme, `forza-theme://` with another host | **refused** |

Popups (`window.open`, `target=_blank`) are cancelled, downloads refused, permission prompts
(camera, microphone, geolocation, notifications ...) denied, JavaScript dialogs suppressed, with
the network granted or not. Every refusal the handler sees produces a `blocked` message;
refusals made earlier by Chromium itself (`fetch('file:///...')` fails inside the renderer with
`Not allowed to load local resource`, a request a CSP refuses) only show up in `console`.

*Further layers* with the network **off** (defence in depth, each verified on its own by switching
the others off):

* **CSP header** on every response:
  `default-src 'self' data: blob: 'unsafe-inline' 'unsafe-eval'`. Inline scripts and `eval` still
  work (themes are written by hand), any connection to another origin is a violation (measured:
  `fetch`, WebSocket, `WebTransport` and `<img>` to `127.0.0.1` each log one, also inside workers
  made from a file, a `blob:` and a `data:` URL). Not sent with `--forza-allow-network`.
* **Dead proxy**: Chromium starts with `proxy-server=http://127.0.0.1:9` and
  `proxy-bypass-list=<-loopback>` (removes the built-in "localhost is never proxied" rule), so a
  request that got past the handlers still fails at connect time, to loopback too.
  *Measured with the handlers switched off:* every outside request type still failed and the
  local server saw 0 connections.
* **No DNS**: `host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1`, so `<link
  rel=dns-prefetch>` and preconnect cannot carry data in lookups. *Not demonstrated:* a DNS leak
  cannot be observed without privileges; this is there because it is cheap.

*Layers in both modes:*

* **WebRTC and WebTransport removed**: `RTCPeerConnection`, `webkitRTCPeerConnection`,
  `RTCDataChannel` and `WebTransport` are deleted from the global object of every frame (the
  page's `about:blank` and `srcdoc` iframes too), **with the network granted or not**. *Why:*
  WebRTC sends UDP (STUN, and TURN with a username the page chooses) to any address **without any
  request handler, CSP or proxy seeing it**, and WebTransport opens QUIC the same way. A HUD
  theme has no use for either. Chromium's own settings did not stop WebRTC: with the switch
  `force-webrtc-ip-handling-policy=disable_non_proxied_udp`, the preference
  `webrtc.ip_handling_policy=disable_non_proxied_udp` and `webrtc.udp_port_range=1-1` all set, a
  test page whose `RTCPeerConnection` named a local UDP listener as STUN server still got 5 to 11
  20-byte STUN requests through to it. With the constructors deleted the listener received 0
  packets. The deletion runs when the frame's script context is created **and again when its load
  starts**: Chromium installs `RTCDataChannel` and `WebTransport` in between, so a delete at
  context creation alone silently did nothing for them (measured: at context creation
  `'WebTransport' in window` was false, and `typeof WebTransport` was `function` later in the page).
  *What this does not reach:* **web workers**, because CEF has no hook for a worker's script
  context. Measured in a dedicated worker (from a file, a `blob:` and a `data:` URL) and a shared
  worker: `RTCPeerConnection` does not exist there; `WebTransport` and `WebSocketStream` do.
  With the network off, the CSP covers workers (it is inherited by `blob:` and `data:` workers and
  sent with worker files): a `WebTransport` there is refused with `violates the document's
  Content Security Policy`. With the network granted there is no CSP, and measured: a
  `WebTransport` to a local UDP listener from the page's workers sent **0 packets** and failed
  with `Opening handshake failed`. *That failure comes from Chromium (QUIC does not run while a
  proxy is configured), not from this helper*, so a Chromium update that changed it would open UDP
  to anywhere **from workers only**. Not closed; recorded here as the residual.
  `navigator.connection` exists (an object) but only *reads* the connection's estimated type; it
  sends nothing, so it is left alone.
* **Chromium's own background requests are switched off** (next section).

#### What Chromium does by itself

With the network granted and an idle page, the unmodified helper made requests nobody asked for:
`http://clients2.google.com/time/1/current` (the network time check), a request to
`www.google.com/async/folae?...&udm=50` (an AI-mode eligibility check sent at startup) and a
preconnect to `https://www.google.com`, which held a TLS socket open. They go out of the
**browser process**, so no CEF request handler is ever called for them (tried: a
`RequestContextHandler` saw none of them); only the network layer sees them. They are turned
off in `FIXED_SWITCHES` (`crates/forza-web/src/main.rs`) as one switch,
`disable-features=NetworkTimeServiceQuerying,AimServerRequestOnStartupEnabled,PreconnectToSearch`
(several `disable-features` values must be merged into one switch, the helper does that).

| Feature | What it did |
|---|---|
| `NetworkTimeServiceQuerying` | asked `clients2.google.com` for the time (plain http) |
| `AimServerRequestOnStartupEnabled` | the `folae` request with `udm=50` |
| `PreconnectToSearch` | opened a connection to `www.google.com` |

*Why a backstop as well:* those three are the ones that were seen on this Chromium version; a
different version may start others. So the granted network goes through the allow-list proxy
below, which does not depend on knowing the services. Measured with the three features **not**
disabled (proxy only), 60 s idle: the three requests were each refused by the proxy
(`proxy:www.google.com:443 not requested by the page`, and the time check as plain http) and no
socket left the machine. Measured with the final configuration, 60 s idle, granted: 0
`URL_REQUEST_START_JOB`, 0 non-loopback sockets, 0 resolver hosts, 0 `blocked` lines. Before:
4 `URL_REQUEST_START_JOB` (2 real) and 1 `ESTAB` socket to a Google address.

#### With `--forza-allow-network`: the allow-list proxy

*Why a proxy:* the request handlers see what the page asks for. They are never asked about what
Chromium itself fetches, and a CSP is off for a granted theme, so the only place that sees every
connection is the connection. Chromium is pointed at a small proxy that the helper runs itself
(`crates/forza-web/src/proxy.rs`, `127.0.0.1:<port>`, started before CEF; if it cannot start,
the helper exits with code 5 rather than run with an open network).
`proxy-bypass-list=<-loopback>` sends loopback traffic through it too, and
`host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1` means Chromium resolves no name itself
(the proxy does).

* A connection is tunnelled (`CONNECT host:port`; https, wss and ws) or forwarded (plain
  `http:`, one request per connection: the request line is rewritten to the origin form and
  `Connection: close` set, so the next request opens a new connection and is judged again) **only
  if the page asked for that host and port**. The request handlers put the authority of every
  `http`, `https`, `ws` and `wss` URL they let through (navigations, sub-resources, redirect
  targets) into the allow-list **before** Chromium connects. Anything else gets `403` and a
  `blocked` line (`url: "proxy:host:port"`, `why: "not requested by the page"`). The list is
  bounded (4096 authorities; the page chooses them).
* The proxy resolves the name itself and refuses the connection if **any** answer is a local
  address (loopback, `10/8`, `172.16/12`, `192.168/16`, `169.254/16` link-local, `100.64/10`
  shared, `0/8`, `192.0.0.0/24`, `198.18.0.0/15`, multicast and broadcast; IPv6 `::`, `::1`,
  `fc00::/7`, `fe80::/10`, `fec0::/10`, multicast, and an IPv4 address inside an IPv6 one (mapped,
  NAT64, 6to4 `2002::/16`) judged as that IPv4 address; the documentation ranges `192.0.2.0/24`
  and `2001:db8::/32` are not treated as local:
  `theme::is_local_ip`). That check survives **DNS rebinding** (a name that resolves to
  `127.0.0.1`), and it covers every kind of connection: navigations, iframes, form posts, beacons,
  preconnects, WebSockets.
* The handlers refuse local **names** early, with a message the theme author sees: an IP literal
  in a local range, `localhost`, `*.localhost`, `*.local`, and a name with no dot at all
  (`router`, which resolves through the local network's search domain). *Best effort, by
  design:* a name that merely resolves to a local address is only caught by the proxy, after the
  lookup. An address that is local only on the user's network but is in no range above is not
  known to be local.
* The page cannot ask the proxy for anything the handlers refuse: the allow-list is fed by the
  same `Policy::check` that decides, so a refused target never gets in.
* **Iframes** to `http:` and `https:` stay allowed with the grant (they are "the network"), under
  the same rules: a local target is refused, and the iframe's own sub-requests are judged like
  the page's.

**What this leaves open, exactly.** (1) A request Chromium makes **by itself** to a host and port
the page *also* requested is indistinguishable from the page's and passes. (2) The names the page
asked for are looked up by the proxy through the system resolver, so that resolver sees them (and
only them). (3) Workers' `WebTransport`, as written above. (4) Everything the page sends to an
allowed public host is the page's to send: it sees player names and positions in its data (D15's
reason for the switch being off by default).

**Tested** (scripts in `.tl-scratch/fix272/`, not committed; the helper alone, no display; a net
log with `log-net-log` / `net-log-capture-mode=Everything`; `ss -tunap` for the sockets of the
helper's processes; local TCP and UDP listeners standing in for "the outside"):

| Check | Result |
|---|---|
| Granted, idle page, 60 s | 0 requests, 0 non-loopback sockets, 0 `blocked` lines |
| Proxy only (the three features left on), idle, 60 s | the three requests refused by the proxy; 0 non-loopback sockets |
| Granted page that fetches `https://example.com/` | exactly one request, to `https://example.com/`; one external socket (to its address, port 443); 0 `blocked` |
| Granted page that fetches `http://example.com/` | forwarded and answered; 0 `blocked` |
| Granted page, plain `http:`, `ws:`, an iframe and an image to a name that does not exist | each fails (`fetch` with `Failed to fetch`, the WebSocket and the image with an error); 0 non-loopback sockets; 0 `blocked` (they were asked for, so the proxy let them through to the name lookup, which failed) |
| Granted page that tries the local listener every way (`fetch`, WebSocket, beacon, image, stylesheet, favicon link, prefetch, preconnect, iframes made three ways, a form into an iframe, `localhost`, `[::1]`, `192.168.1.1`, workers from a file, a `blob:` and a `data:` URL with `fetch`, WebSocket and `WebTransport`, `WebTransport` and WebSocket from the page, WebRTC) and navigates the top frame six ways | listener: **0 TCP connections, 0 UDP datagrams**; every top-frame navigation refused (`blocked`, `navigation: true`); the page still at its own URL; `RTCPeerConnection`, `RTCDataChannel` and `WebTransport` are `undefined` |
| The same page, network off | listener: 0 connections, 0 datagrams; the workers' `WebTransport` refused by the CSP |

## 11. Test mode and screenshot

For people who write themes (guide: [`../themes/testing.md`](../themes/testing.md)).
Code: `src/htmltheme/{cli,testmode,screenshot,fake}.rs`, hooks in `config.rs`, `app.rs`,
`listeners/worker.rs`, `overlay/web.rs`, `htmltheme/host.rs`.

```
forza-telemetry --test-overlay [THEME] [--scenario NAME]
forza-telemetry --screenshot FILE.png [--theme THEME] [--scenario NAME] [--at SECONDS] [--size WxH]
```

Exit codes: 0 done, 1 the job failed (theme, runtime, picture, file), 2 wrong command line. `THEME` is
an installed id or a folder path (an argument with a `/`, `\`, or `.` / `..` is a path). *Why a
separator and not "a folder of that name exists":* `--test-overlay example` must not change meaning
because the current directory has a folder called `example`. Default theme: the embedded example;
the three embedded themes, `example`, `example-minimap` and `example-data` (`htmltheme::embedded_files`), run by id on a
fresh data dir without being installed, unpacked to `<app data>/web-profile/<pid>-example` for the run (swept with the stale profile folders
if the run is killed). The parser (`htmltheme/cli.rs`, hand-written, no dependency) accepts
`--opt=value`; `--help` anywhere wins; every refusal is a one-line message and exit 2. An empty
value (`--test-overlay=`, `--theme=`) is refused there too, naming the option (`the theme is
empty ...`), exit 2, instead of a confusing lookup of an id with no name (a test in `cli.rs`,
`an_empty_theme_is_refused_directly`).

**Helper and runtime are checked before the window opens** (`cli::check_runtime`, Linux): for
`--test-overlay`, `host::find_helper` and `host::find_runtime` (the same read-only lookups the host
uses; they create nothing) run before the theme is resolved or anything starts. A missing one prints
`Cannot start the test mode: ...` and exits **1**. *Why:* the overlay's normal answer to a missing
helper is a fallback to the built-in HUD with one log line, so a person who asked to test a theme
would see a HUD that is not theirs and think the theme was broken. `--screenshot` has no fallback
and fails with the same kind of message when it starts the helper (exit 1). For the **default**
runtime folder the lookup applies the Theme page's readiness rule (`runtime::status()` = `Ready`,
the `forza-runtime.json` marker), so a folder with only a `libcef.so` (a half unpack) is refused
with `the Chromium runtime is not installed (no complete install in <app data>/web-runtime); install
it on the Overlay tab, Renderer, System`, in both modes, exit 1; an explicit `FORZA_WEB_RUNTIME` folder
only needs `libcef.so`. *Why:* without the marker the CLI would start a helper on a half-unpacked
runtime and fail with a Chromium error nobody can act on. Tested (`host::tests`, and by hand with a
data dir whose `web-runtime/` holds only `libcef.so`): with
`FORZA_WEB_BIN` and `FORZA_WEB_RUNTIME` pointing at nothing, `--test-overlay` exits 1 before any
window (`the Chromium runtime is missing (no libcef.so in ...)` / `FORZA_WEB_BIN=... does not
exist`), with no display variables set, so no window could have opened.

**How the fake game plugs in** (`testmode::Session`, a process-wide `OnceLock`, set once before
anything else starts):

- `fake.rs` is a pure function of script time (see its header). In `--test-overlay`,
  `testmode::Feeder` (thread `fake-feed`, 60 Hz, catches up after a stall, capped) sends
  `fake::frame(scenario, n)` into the normal packet path where the UDP listener's packets would
  go. `App::new` does **not** start the receiver, so the UDP port stays free (checked with
  `ss -ulpn`: a normal start holds the port, test mode holds none). The worker, `HudTracker`,
  snapshot and `WebHub` are the real ones: mode, events, pause and the theme's data frame are
  derived exactly as with the game. The packet's `timestamp_ms` carries the script time, which
  `Feed::json` uses to ask `fake::nav_at` and `fake::coop_at` for the parts that are not in a
  packet (navigation, co-op teammates). Notifications come from `Session::notifications`.
- **The fake engine crosses the shift point.** The fake driver upshifts at 95 % of a gear's top
  speed (`fake::UPSHIFT_AT`), i.e. at about 7790 of 8200 rpm, above the HUD's shift cue for the fake car
  (7626 = 93 % of `engine_max_rpm`, the cue without a gearbox calibration, `listeners::hud::cue_rpms`),
  so a theme's shift light (`rpm >= hud.shiftRpm`) is seen working shortly before every upshift in
  `freeroam`, `race` and `drift` (test `the_engine_crosses_the_shift_point_just_before_every_upshift`).
  *Why:* it used to upshift at 92 % (7544 rpm), 82 rpm short of the cue, so the shift light could
  never come on in a test. The redline (6970 = 85 %) stays *below* the shift cue, as the real
  derivation has it by default; the user can move either, so the manual tells themes to compare with
  each on its own. Changing it changed the default `example` screenshot (`691ccb71…` before, gear 5 at
  6236 rpm in the race at 20 s; `0f1725a9…` now, gear 4 at 7742 rpm); `example-data --scenario freeroam
  --at 3` is unchanged (`0e2358ba…`, it shows no rpm).
  **D111 (2026-12-02) moved both pins again:** the screenshot now also holds the app's own
  notifications, and both moments have one showing (default `example` = race at 20 s, "Backfire: OFF";
  `example-data --scenario freeroam --at 3`, "Gearbox: ON" and "Backfire: ON"). Page alone (still the
  old values, proved by a build with the toast pass off): `0f1725a9…` and `0e2358ba…`; with the
  notifications: `4b873f00…` and `e117c81f…` (sha256, software EGL device here; the toast's edge pixels can differ on another driver).
- *Why the script is not routed through the network:* a socket would need a port, could be
  confused with a real game, and could not be driven at a chosen time for a screenshot.
- The worker skips what has outside effects: `backfire.update` (it presses keys), `dsg.update`
  (it presses shift keys) and `coop.push_local` (it sends to peers) run only when no test
  session is active.
- `Session::apply` forces, **in memory only**, `overlay.enabled`, `renderer = Html`, the theme, and
  `focus_only = false` (the overlay stays visible while the person works in another window).

**No config writes** (`config::set_read_only`, a static `AtomicBool`; thread-local in test builds so
parallel tests do not see it): set by `testmode::start` and by `screenshot::run` **before the
config is loaded**, because `AppConfig::load` writes on a fresh data dir. Early returns in
`AppConfig::save`, `save_car_calibrations`, `backup_bad_file` (a broken file is read, not moved
aside) and the profile copy / rename / delete functions. *Why a guard at the save functions and not
"do not call save":* the UI saves from many places and on exit; one guard cannot be forgotten by a
new call site. A unit test (`read_only_mode_writes_nothing_to_the_data_dir`) runs load, save,
calibrations and the profile operations with the flag on and asserts the data dir stays empty.
*Caveat:* with a game install found, a normal start also fills **game-data caches** in the data
dir (`map_cache/`, `map_editor/cache/`, `car_names_EN.json`) and the helper keeps
`web-profile/<pid>-<n>`; test mode still creates the caches (they are not settings), so the precise
promise to theme authors is: no settings, config or theme data are written, **caches may be**
(`map_cache/` is about 1 GiB; it is built when a theme uses the minimap or the app draws its map).
`config.json` and `profiles/` are never created or changed (proved by sha256, size and mtime, and by absence).

**Reload on change** (`testmode::Watcher`, driven by the supervisor's timer in `host.rs`, no new
dependency): only for a theme given as a path. Polls the folder tree about once a second (mtime,
size and name of at most 20000 files, depth 16; additions and removals count). On a change the
supervisor validates the folder with `htmltheme::resolve` (the same `Manifest::load` as an install):
a broken `theme.json` or a missing page prints `theme: the theme is not valid: ...; what is shown
stays until it is fixed` and nothing reloads; otherwise, if the host runs and the page is the same,
it sends `{"t":"reload"}` (the helper already had it), else it restarts the helper (a new page name
or a new manifest). *Why polling:* inotify needs a dependency and has to cope with editors that
replace files (rename); one scan per second of a theme-sized folder is cheap and is the same code on
every platform.

**Page messages on stderr:** with `testmode::page_log()` (on in both modes) the host prints
`theme: theme console [level] message (file:line)`, `blocked` lines and `theme: page loaded (status N)`;
the same lines `FORZA_OVERLAY_DEBUG=1` adds in a normal run. The console `level` the helper sends is
`debug`, `info`, `warning` or `error`.

**`--screenshot`** (`htmltheme/screenshot.rs`; Linux, and experimentally Windows, section 12): no window, no display variables, no UDP,
no config writes.

- It builds one `ThemeFrame` with `fake::state_at(scenario, at, ..)` (the packets up to `at` replayed
  through the real `HudTracker`, default configs, so no state of the person's setup leaks in) and
  starts one helper with `Host::start_with(.., size, .., screenshot = true)`, driven by its own
  `calloop::EventLoop` (the overlay thread is not used).
- The helper gets `ozone-platform=headless` (Chromium then needs no display at all; since I23 the
  overlay path gets it too) and, new in I8, `--forza-report-delivery`, see below. Chromium's
  sandbox is on here as everywhere (picture unchanged: same sha256 as before I23).
- **Frame rule (what makes the picture deterministic):** send `resize`, then the one `data` line,
  wait for the helper's `delivered` line (the page's `onData` callbacks have run, and the helper's
  `forza.ack` followed them), then take the first `frame` that arrived **after** it and in which the
  page has been quiet for 400 ms (no newer frame), at most 3 s after delivery. A page that still
  repaints after 3 s gets one warning and the picture is a moment of it. The bytes are copied out of
  the shared memory first and the slot's seqlock checked after; a torn copy is taken again with the
  next frame. Premultiplied BGRA is converted to straight RGBA.
  *Why not "sleep N ms":* a fixed sleep is either too short on a loaded machine (a half-drawn
  page) or wastes seconds; waiting for the page's own acknowledgement and for quiet is the
  stop condition that does not depend on the machine's speed.
- The PNG is written to a temp file next to the target and renamed, so a failure never leaves a
  half-written file. Every exit path ends the helper (it also exits by itself when the app dies).
- Default `--at` (`screenshot::default_at`): where something is going on (freeroam 14 s, race 20 s,
  drift 16 s, pause 5 s, the loop at 50 s).

**Helper change (additive, protocol 1 unchanged for the app):** the command-line flag
`--forza-report-delivery` makes the helper answer the page's `forza.ack` (which the script API sends
after the `onData` callbacks of a data frame) with one more line on stdout, `{"t":"delivered","ns":N}`
(`N` from the helper's monotonic clock). Without the flag nothing changes; the app's overlay path
never passes it. A reader that does not know `delivered` ignores it (unknown types are ignored).

*Proofs (headless sway for the overlay; none needed for screenshots):* see "Proof (I8)" below.

### Proof (I8)

Scripts in `.tl-scratch/i8/` (not committed), debug build, helper release build, runtime from the
spike. Overlay checks in headless sway with `grim`; screenshot checks with `WAYLAND_DISPLAY`,
`DISPLAY` and `XDG_RUNTIME_DIR` unset.

| Check | Result |
|---|---|
| `--test-overlay` drawn, values match the script | A probe theme that logs `forza.data` showed, per scenario at the shot times: freeroam speed 144 / 271 / 152 km/h at 5.4 / 13.4 / 21.4 s, no race; race position 4, lap 1 then 2, notifications "Gearbox mode: Race" at 3.5 s and "Backfire: OFF" at 18 s; drift score 1800 at 7.4 s, 5585 at 15.4 s, 0 at 27.4 s; the panel was wider while the drift cell showed (650..1268 px vs 720..1198 px in free roam). |
| UDP not bound | `ss -ulpn`: a normal start holds the configured port; `--test-overlay` holds none |
| Config untouched | `config.json` and `profiles/Default.json` identical (sha256, size, mtime) after a 12 s test run closed through the window, and after a screenshot run; with no `config.json` before, none after either |
| Live reload | A theme folder run by path: editing `style.css` changed the panel colour within 3.5 s; a new script with `console.log`, `console.warn` and an error printed on stderr with file and line; a broken `theme.json` printed the "not valid" line and kept the picture, a change made meanwhile did not show; fixing it brought the change in; a deleted page printed the "not a file" line and the page came back when restored |
| Deterministic | Every scenario at its default time twice: identical files; 800x600, 1280x720, 3840x2160 identical; 6 shots of the race at 33 s under 8 busy processes identical to each other and to an unloaded one; `--at 8` and `--at 16` differ |
| Exit paths | Success, a helper that cannot start, a helper killed (`SIGKILL`) mid-run (exit 1, "the helper stopped unexpectedly", no file) and the app killed: no helper, no `/dev/shm/forza*`, no profile folder, no half-written PNG |

## 12. Windows (experimental, untested)

Decision D17 ( "Windows should be experimental / untested, but implement it"). **Nobody has
run any of this on Windows.** What is checked, and how far:

| Piece | Checked | Not checked |
|---|---|---|
| App (`cargo check` / `build --release --target x86_64-pc-windows-gnu`) | compiles and links; the flags run under Wine (below) | everything that needs a GPU, a desktop or the game |
| Helper `forza-web` (`cargo check -p forza-web --target x86_64-pc-windows-gnu --features cef/dox`) | compiles | **linking** (CEF's wrapper is built with MSVC, so the helper links only for `x86_64-pc-windows-msvc`, never `-gnu`), starting, painting |
| Shared memory, job object, runtime paths, runtime pin | read against the Win32 documentation, pin checked against the CEF build index (SHA-1) and computed (SHA-256) | run |
| The picture on the Win32 overlay (`overlay/win32.rs`, `wgl.rs`, `web.rs`) | compiles | run; the GL target switch, the layered-window readback with a theme |
| Console output of the flags | run under Wine, a console and redirected output (`--help`, `--install-theme` good / bad, a bad flag: exit codes 0 / 0 / 1 / 2 and the right text) | a real `cmd.exe` / PowerShell |

**Why the helper is a plain exe with the sandbox off.** CEF 158 on Windows sandboxes through a
*bootstrap* build (a client DLL that `bootstrap.exe` loads); the helper is a normal executable and
that model is not built. So `sandbox::decide()` answers "off" on Windows with that reason, the helper
says so in its ready line, and the Theme page shows its usual warning. A theme is still a web page
that cannot reach the network unless the user allows it (the helper's request blocking is Chromium
code, not the sandbox), but a Chromium bug would not be contained. *Why not build the bootstrap
model now:* it needs a second DLL target, MSVC, and a Windows machine to test any of it.

**Shared memory.** A named file mapping backed by the page file (`Local\forza-web-<app pid>-<n>`,
`CreateFileMappingW`, which fails if the name exists, then `MapViewOfFile`; the helper opens it by
name from `--forza-shm`). The layout and the seqlock are the Linux ones (`proto.rs`, unchanged); only
the creation and the clock (`QueryPerformanceCounter`) differ. *Why not a file in the temp folder:*
a named mapping needs no cleanup after a crash (the last handle closing frees it), where a file
would stay behind. The mapping is committed (about 265 MB of commit charge, not RAM until touched).

**One process tree.** The helper is put in a *job object* with `KILL_ON_JOB_CLOSE` right after it is
started, so when the app dies (even killed) Windows ends the helper and every Chromium child. This
is the analogue of the helper's parent-death check on Linux. It is created without a window
(`CREATE_NO_WINDOW`); a release helper is a GUI-subsystem exe. Between the spawn and the job
assignment a child could in theory start a child of its own that escapes the job; Chromium's
children are made much later, after the page loads. The helper gets its stdout as a private,
non-inheritable duplicate of the pipe and its own stdout is pointed at stderr, so a stray
`println!` in Chromium code cannot corrupt the control channel (the `dup2` trick on Linux).

**Finding things.** `forza-web.exe` next to the app (`EXE_SUFFIX`), `libcef.dll` in the runtime
folder. The runtime folder goes first on the helper's `PATH`: the analogue of `LD_LIBRARY_PATH`, and
how the loader finds `libcef.dll`'s neighbours (`chrome_elf.dll`, `d3dcompiler_47.dll`). Assumed,
not tested: CEF's `resources_dir_path` also finds `icudtl.dat` and `v8_context_snapshot.bin` in the
same folder, as it does on Linux.

**The runtime download.** `cef_binary_158.0.6+g23f1736+chromium-158.0.8127.89_windows64_minimal.tar.bz2`,
180,965,986 bytes, SHA-256 `1da0b9fe0e915bd41448939f944003d848f8d9e4d15c7d85d7a17cce656b1a9a`
(its SHA-1 `2abb78fcd3b07ea0fb2014e3867a0902f19f1731` equals the one the CEF server publishes next
to it). Kept: `libcef.dll` (302 MB), `chrome_elf.dll`, `d3dcompiler_47.dll`, `v8_context_snapshot.bin`,
`icudtl.dat`, `resources.pak`, `chrome_100_percent.pak`, `locales/en-US.pak`: about 349 MB on disk.
Not kept: the bootstrap executables (see the sandbox), the import library, the software GL and
Vulkan libraries (`vk_swiftshader.dll`, `vulkan-1.dll`, `dxcompiler.dll`: the helper draws in
software with `disable-gpu`), the 200 % pak, other languages and the headers. *No strip step:* the
minimal Windows archive has no debug files, the Linux one needs one for `libcef.so`. The download
tool is the one the Linux path uses (`curl`, which Windows 10 and later ship, and the pure-Rust
`tar` and `bzip2` crates). `pinned_matches_the_helper` checks both platforms' pins (the version, the
file names and the keep-list), so a `cef` bump fails a test until both are refreshed.

**The overlay.** `overlay/win32.rs` owns a `WebHub` like the Linux backends and calls it at the same
points (a packet, a helper wake-up, a draw, the window appearing and going, the fade). Differences,
and why:
- *The target.* The Windows overlay draws into an offscreen FBO and reads it back. `WebHub` used to
  bind framebuffer 0; it now takes the FBO to draw into (`WebHub::set_target`, `None` on Linux).
  Why not a second pass: one more readback per frame.
- *The wake-up.* The helper's reader threads send on a `calloop` channel (their code is shared with
  Linux, where sctk re-exports `calloop`; Windows depends on `calloop` itself, re-exported as
  `htmltheme::calloop`, since its `ping` and `channel` have Windows implementations). The Win32 loop
  waits in `MsgWaitForMultipleObjects`, not in `calloop`, so a small thread runs a one-source
  `calloop` loop that moves each message into a queue and rings the overlay's event
  (`spawn_web_bridge`). Why not port the helper's threads to `std::sync::mpsc`: it would change
  working Linux code for a path nobody can run.
- *The supervisor's clock.* No `calloop` timer: the loop keeps one deadline (`web_at`, from
  `WebHub::next_tick`), next to its animation and tick deadlines.
- *The CPU meter* (`FORZA_OVERLAY_THEME_STATS`) uses `GetThreadTimes`.
- *Fallback.* Exactly the Linux rules: missing helper, missing runtime, a failed start, a helper
  that dies three times: the built-in HUD is drawn and the Theme page says why. The minimap a theme
  asks for is drawn by the same `render.rs` code as on Linux, in the same order (above the
  theme's picture), into the same offscreen target.

**Console output of the flags.** The release app is a GUI-subsystem program (a double click must not
open a console), which has no stdout or stderr. Before `--help`, `--install-theme`, `--screenshot`,
a bad flag print anything, `AttachConsole(ATTACH_PARENT_PROCESS)` joins the console of whoever
started the app and, only where stdout / stderr have no handle, opens `CONOUT$` for them
(`htmltheme/cli.rs`, `console::attach`). A redirect (`> out.txt`) is kept as it is. *Known limit:*
`cmd.exe` does not wait for a GUI-subsystem program, so its prompt can come back before the text,
and `%ERRORLEVEL%` is only reliable with `start /wait`; PowerShell behaves alike. The usual cure is a
second, console-subsystem exe; not done (YAGNI for an experimental path). *Measured under Wine
11.22 (a private prefix, no display):* in a console and with redirected output the texts and exit
codes match Linux; `--screenshot` ends with "the forza-web helper was not found" because no
Windows helper could be linked here.

**What a Windows tester should try first:**
1. `forza-telemetry.exe --help` and `--install-theme <folder>` in a console (text, exit codes).
2. The Overlay tab, Renderer: click HTML theme (the download starts), the "experimental" line on the Theme page, then the System page's *Download runtime* (about 180 MB
   download, 349 MB on disk) and its progress.
3. Put a `forza-web.exe` built with MSVC next to the app, choose HTML theme, `--test-overlay`:
   does a picture appear, and is it transparent and click-through?
4. The overlay on the game (borderless): the picture, the fade on hide / show, the minimap a theme
   asks for, and what happens when `forza-web.exe` is killed (the built-in HUD must take over).
5. Close the app from the task manager: no `forza-web.exe` may stay behind (the job object).

## 13. Measurements and proofs

The record of the engine spike (I1) and its independent check, which answered one question: *can Chromium render a transparent page offscreen on Linux and hand the pixels to the overlay surface the app already has, fast enough, from a separate helper process?* The numbers stay valid for the helper; the spike's own switches (`FORZA_OVERLAY_WEBTEST=1`, the class `WebLayer`, the raw wake-up byte, `FORZA_WEB_URL`) were removed when the real feature replaced them (`WebHub` and the JSON control channel), so read the procedures as history and the numbers as measurements.

**Verdict: the proof holds, with caveats** (runtime size and delivery; the numbers below).

An independent check repeated the proof and the measurements (columns "QC" below) and found
problems in the first version of the spike; they are fixed and described where they belong:
the profile directory and single-instance behaviour ("Profile directory"), torn frames and helper
death ("Process-level behaviour"), the shared-memory file creation ("Shared memory and the picture"),
and several wrong statements in this page (corrected in place).

### The engine proof (headless sway)

Headless sway (`WLR_BACKENDS=headless`), 1920x1080 and 3840x2160, scale 1, backdrop `#ff00ff`
(a fullscreen `imv` window showing a solid image, because `swaybg` is not installed), the
app's own window moved to the scratchpad, `grim` twice one second apart. Pixels read with PIL.
Both sizes, both flag sets (default and `disable-gpu`):

| Check | Position | Expected | Read |
|---|---|---|---|
| Solid block `#00ff88` | (300, 200) | (0, 255, 136) | (0, 255, 136) |
| Transparent area = backdrop | (1500, 800) and (5, 5) | (255, 0, 255) | (255, 0, 255) exactly |
| Half-transparent `rgba(0,255,0,.5)` over magenta | (800, 200) | (128, 128, 128) +-3 | (127, 128, 127) |
| Counter box `#101820` | (110, 360) | (16, 24, 32) | (16, 24, 32) |
| Track `rgba(0,0,0,.6)` over magenta | (500, 490) | (102, 0, 102) | (102, 0, 102) |
| Two screenshots 1 s apart | | differ | differ, bounding box (251,376)-(716,510) = counter and bar only |

The half-transparent block is the premultiplied-alpha check: treated as straight alpha it would
read (128, 64, 128); the right path gives grey. `swaymsg -t get_tree` shows only the backdrop window
and the app's own window: Chromium opens no window (windowless rendering), and nothing was ever
started against the real desktop (`DISPLAY` unset, a separate `XDG_RUNTIME_DIR` for the headless
compositor, app data redirected through `XDG_*_HOME`).

**Independent check (QC), same machine, backdrop `#2060c0`:** the whole screenshot was compared
with an image computed from the test page's CSS (animated counter and track boxes masked): **0
pixels off by more than 3 levels at 1920x1080 and at 3840x2160**, and the one-pixel ring around
the masked boxes is exactly the backdrop. A page with a 1 px border at the viewport edge showed
the page is exactly the output size (nothing cropped or scaled). **Live output mode changes**
1920x1080, 2560x1440, 1280x720, 3840x2160, 1920x1080 (in that order, `swaymsg output ... mode`
while the app ran) recovered every time, with a correct first frame about 0.1 s after the change;
this replaces the earlier "only the plumbing was tested" for resize.
**After the fixes of this page** the proof was run again: 1920x1080 and 3840x2160, default flags
and `disable-gpu`, all four PASS with the QC comparison (0 pixels off, two screenshots differ).

### Method and machine

Machine: Intel Core i9-10900K (20 threads; the processes ran inside a systemd slice that showed
6 CPUs), AMD Radeon RX 7900 XTX, Mesa 26.3.1, kernel 7.3.5, headless sway (sway 1.12) as the
compositor. App built **dev profile** (the time is in the driver and in CEF, the app's own code is a
slice hand-over); helper built `--release`. Chromium's GPU process used the real GPU through Mesa
EGL (`/dev/dri/renderD128`) in the default configuration. A page that repaints **every frame** at
60 fps (the worst case; real HUD themes repaint less).

### Latency: CEF paint callback to swap done (microseconds)

`total` = from the helper's `on_paint` entry (CLOCK_MONOTONIC, same clock in both processes) to
`eglSwapBuffers` returning in the overlay. 4 windows of 600 frames each (2,400 frames) per row;
min = smallest of all, med and p95 = mean over the windows, max = largest of all (the largest values
sit in the first window, while Chromium is still warming up). It ends at the swap: the compositor's
own presentation after the swap is not included, and neither is Chromium's time before it calls
`on_paint`.

| Size, flags | | min | med | p95 | max |
|---|---|---:|---:|---:|---:|
| **1080p**, default | total | 1031 | **1307** | 2506 | 15956 |
| | copy into shm | 560 | 664 | 920 | 2756 |
| | pipe wake-up | 9 | 68 | 160 | 428 |
| | wait for frame callback | 3 | 4 | 478 | 14049 |
| | texture upload (call) | 332 | 464 | 785 | 9590 |
| | draw | 3 | 4 | 5 | 28 |
| | swap | 58 | 70 | 147 | 4197 |
| **1080p**, `disable-gpu` | total | 946 | **1133** | 1803 | 13562 |
| **4K**, default | total | 4073 | **4642** | 5426 | 32525 |
| | copy into shm | 2102 | 2322 | 2711 | 16507 |
| | pipe wake-up | 9 | 242 | 424 | 937 |
| | wait for frame callback | 3 | 3 | 4 | 7881 |
| | texture upload (call) | 1825 | 2027 | 2414 | 12896 |
| | draw | 3 | 4 | 5 | 24 |
| | swap | 52 | 65 | 135 | 3929 |
| **4K**, `disable-gpu` | total | 3712 | **4294** | 5644 | 20060 |
| | copy into shm | 1735 | 2042 | 2715 | 10910 |
| | texture upload (call) | 1828 | 2120 | 2794 | 10690 |

**QC's independent numbers** (paint to presented, microseconds, same page, same helper). QC ran
**while a game was running on the machine**, inside a 6-CPU slice, so these are the harder
conditions and sit above the spike's idle-desktop numbers:

| Size, flags | Spike median | QC median | QC p95 | QC max |
|---|---:|---:|---:|---:|
| 1080p, default | 1307 | **1648** | | |
| 1080p, `disable-gpu` | 1133 | **1422** | | |
| 4K, default | 4642 | **5659** | 7760 | 40375 |
| 4K, `disable-gpu` | 4294 | **4735** | | |

| QC, game running | 1080p default | 1080p `disable-gpu` | 4K default | 4K `disable-gpu` |
|---|---:|---:|---:|---:|
| Helper-tree CPU (% of one core) | 22.0 | 12.6 | 46.4 | 22.2 |
| Overlay thread CPU (% of one core) | 4.3 | | 15.1 | |

Static page: 0.1 % CPU. First frame presented with the files warm: 0.19 s at 1080p, 0.25 s at
4K. After the fixes of this page the spike's own setup gave (idle desktop): 1080p default 1433 µs
median, `disable-gpu` 1125 µs; 4K default 4985 µs, `disable-gpu` 4147 to 4154 µs; overlay thread
11.5 to 12.5 % at 4K `disable-gpu`; first frame 0.24 to 0.54 s from helper start (the window of
the first 600 frames only; one run each, not a re-measurement).

**Timing caveats.** `total` excludes Chromium's own time before it calls the paint callback
(layout, raster, compositing) and the compositor's presentation after the swap: it is the cost
of our transport, not photon latency. The p95 in these tables is the mean of per-window p95s
(each window = 600 frames), not a p95 over all frames. Headless sway almost never delays a frame
callback, so `cbwait` stays near zero here; on a real 60 Hz monitor the frame callback can hold
a frame for up to one refresh (16.7 ms) on top of these numbers.

The splits: *copy* is the helper's memcpy of the whole frame into shared memory (dirty rects are
ignored); *pipe* is helper-copy-done to the overlay's wake-up; *cbwait* is wake-up to the start of
the draw (this is where waiting for the previous frame callback would show; it almost never
does); *upload* is the `glTexSubImage2D` call of the full frame (this is the number asked for:
**0.46 ms at 1080p, 2.0 ms at 4K**, 33 MB per frame, a driver-side copy); *draw* is the quad;
*swap* is `eglSwapBuffers`.

With `FORZA_OVERLAY_WEBTEST_FINISH=1` (a `glFinish` after the upload and after the draw) at 4K:
upload 4.7 ms (min 4.4, p95 5.5) and draw 0.19 ms: the real GPU-side cost of moving 33 MB into the
texture is about 4.7 ms, hidden behind the swap in normal operation. Total with the finishes:
7.9 ms median. So even a frame that changes fully every time fits 4K at 60 fps with a wide margin
(budget 16.7 ms; 4.3 to 4.6 ms used).

Using CEF's dirty rectangles would cut the copy and the upload for partial updates; **not built**
(only worth it if a real theme at 4K shows it in a profile).

### CPU of the helper (all its processes summed), 40 s, 60 fps, page repaints every frame

Percent of one core. The processes of the helper tree are the browser (forza-web itself), the GPU
process, the renderer (Chromium's spare renderer is idle) and idle zygote/utility processes.
With `disable-gpu` a GPU process **still runs** (thread `VizCompositorTh`, forked from the zygote,
so its command line reads `--type=zygote`); it does the software compositing and uses about 1.5
to 2 % of a core. The flag removes the use of the real GPU, not the process. (The first version
of this table wrote "none" for it; the totals were measured over the whole tree and are right.)

| Size, flags | browser | GPU process | renderer | **total** | PSS memory (sum) |
|---|---:|---:|---:|---:|---:|
| 1080p, default (GPU compositing) | 5.9 | 8.6 | 4.7 | **19.2 %** | 378 MB |
| 1080p, `disable-gpu` | 4.4 | about 1.5 to 2 (software compositing, `--type=zygote`) | 5.1 | **11.4 %** | 349 MB |
| 4K, default | 17.8 | 16.9 | 4.8 | **39.4 %** | 478 MB |
| 4K, `disable-gpu` | 13.3 | about 1.5 to 2 (as above) | 5.9 | **21.4 %** | 400 MB |
| static page, either size | | | | 0.0 % | 330 MB |

The browser and renderer columns of the `disable-gpu` rows are the spike's measured values; the
GPU-process share is inside the totals and was not split out in the table.

The app's overlay thread (own CPU clock): about **3.5 % at 1080p and 13 % at 4K** of one core (the
upload call is a memcpy in the driver).

Other flag sets, helper alone, 20 s (percent of one core, total of the tree):

| Flags | 1080p | 4K | Note |
|---|---:|---:|---|
| none | 20.2 | 41.8 | GPU compositing; on_paint then needs a GPU-to-CPU readback of every frame |
| `disable-gpu` | 10.6 | 17.7 | software compositing; the GPU process still runs (1.5 to 2 %) but does not use the real GPU |
| `disable-gpu,disable-software-rasterizer` | 10.8 | 17.4 | same as above |
| `disable-gpu-compositing` | 10.1 | 22.4 | GPU process stays (1.6 to 2 %), compositing in software |
| `ozone-platform=headless` | 22.2 | 41.1 | no effect (offscreen mode never uses the ozone window) |
| `ozone-platform=wayland` | 18.9 | 41.1 | no effect |
| `use-angle=swiftshader,enable-unsafe-swiftshader` | **206.7** | **396.5** | CPU emulation of the GPU: unusable |

**Flags and settings the helper ends up with, and why**

- `Settings.windowless_rendering_enabled = 1`, `WindowInfo.windowless_rendering_enabled = 1`:
  offscreen mode, no window. *Why:* the whole point.
- `Settings.no_sandbox`: **0 since I23** (Chromium's sandbox is on; the spike ran with 1 because
  it was the least work, not because it was safe). It is 1 (and `--no-sandbox` reaches the
  children) only where the system cannot provide a sandbox or when asked for: see "The sandbox
  (I23)" below.
- `Settings.background_color = 0` and `BrowserSettings.background_color = 0` (alpha 0): transparent
  until and unless the page paints a background. The page must also have a transparent
  `html`/`body`. Transparency worked first time with these two.
- `BrowserSettings.windowless_frame_rate = 60`: caps `on_paint` at 60 per second.
- `resources_dir_path`, `locales_dir_path`: set from `--forza-runtime`, so the runtime can sit
  anywhere.
- `Settings.root_cache_path` and `Settings.cache_path`: both the helper's own profile folder
  (`--forza-profile`), see "Profile directory and single-instance behaviour".
- Command line (`FIXED_SWITCHES` in `main.rs`, every helper process, then the user's
  `FORZA_WEB_FLAGS`): `--noerrdialogs`, `--enable-logging=stderr`, `--no-first-run`,
  `--no-default-browser-check`, `--disable-extensions`, `--disable-background-networking`,
  `--disable-component-update`, `--disable-sync`. Nothing GPU related by default. What each does
  is listed in the profile section.
- `RenderHandler.view_rect` returns the surface size, device scale 1; `screen_info` is left to
  CEF. `on_accelerated_paint` is not used (see below).
- **Recommended for the real feature: `--disable-gpu`.** On this machine it halves the helper's
  CPU (19 to 11 %, 39 to 21 %) *and* stops the helper using the real GPU, which is what the
  user wants while a game runs on the same GPU. It does **not** remove the GPU process: that
  process still runs (thread `VizCompositorTh`, forked from the zygote, command line
  `--type=zygote`) and does the software compositing for about 1.5 to 2 % of a core. The price: pages that need WebGL or heavy canvas
  would fall back to software GL, which `use-angle=swiftshader` shows to be very expensive. It is
  an option (`FORZA_WEB_FLAGS=disable-gpu`), not the default of the spike, because the numbers
  above were first taken without it.
- The accelerated path (`on_accelerated_paint`, dmabuf shared textures) was **not tried**: the
  software path costs 4.3 to 4.6 ms at 4K, well inside the budget.

### Start-up and memory

- Helper start to first frame presented: **0.17 to 0.23 s** (page cache warm; QC: 0.19 s at
  1080p, 0.25 s at 4K). The spike measured **3.07 s** once, the very first time after the runtime
  was written (cold 1.4 GB `libcef.so`). **QC could not reproduce that**: after dropping the
  files from the page cache with `posix_fadvise` it measured 0.47 to 0.52 s, but `posix_fadvise`
  is not a true cold start (the disk's own cache, dentries and the kernel's readahead state
  stay), so the real first-run cost is somewhere between the two and not known. With a stripped
  `libcef.so` (285 MB) it should be far shorter than the unstripped case.
- Memory (PSS sum over the 8 processes, shared pages counted once): 350 to 380 MB at 1080p,
  400 to 480 MB at 4K, 330 MB for a static page.
- Without `DBUS_SESSION_BUS_ADDRESS` Chromium logs a stream of `dbus/bus.cc` errors; harmless
  (our headless environment has no session bus), a real session has one.

### Runtime size (CEF 158.0.6, Chromium 158.0.8127.89, `linux64_minimal`)

| What | Size |
|---|---:|
| Download (`cef_binary_..._linux64_minimal.tar.bz2`) | **339,902,305 bytes (324 MiB)** |
| Unpacked (`du -sh`) | **1.6 GB**, of which `libcef.so` 1,493,531,824 bytes (it ships **with debug info, not stripped**) |
| `libcef.so` after `strip --strip-unneeded` | 284,933,280 bytes (the helper works with it) |
| **Files actually needed at run time** (tested one by one) | **323,970,822 bytes (309 MiB)**: stripped `libcef.so` 285 MB, `resources.pak` 26 MB, `icudtl.dat` 11 MB, `v8_context_snapshot.bin` 0.7 MB, `chrome_100_percent.pak` 0.6 MB, `locales/en-US.pak` 0.6 MB |
| That set as `tar` + `zstd -19` | **116,074,661 bytes (111 MiB)** |

Tested subsets (helper alone, runtime in a folder away from the helper binary):

- **Needed:** `libcef.so`, `icudtl.dat`, `resources.pak`, `v8_context_snapshot.bin` (without it:
  `FATAL ... Error loading V8 startup snapshot file`), a `locales/<locale>.pak` (without any: the
  helper dies), `chrome_100_percent.pak` (without it it still runs, with error lines).
- **Not needed:** `chrome_200_percent.pak`, `chrome-sandbox` (for the spike, which ran
  `--no-sandbox`; the I23 sandbox does not use it either, see "The sandbox (I23, D24)"),
  `libvk_swiftshader.so` + `vk_swiftshader_icd.json` + `libvulkan.so.1` (16.5 MB; they are the
  software-GPU fallback, only used when there is no usable GPU or with `use-angle=swiftshader`;
  a machine without a GPU driver would need them), the other 219 locales (51 MB), `CREDITS.html`,
  `include/`, `libcef_dll/`, `cmake/` (build-time only).

### Verdict on D22 (helper process + shared memory): workable, with margin

- The cost of the process boundary is small: copy into shm 0.66 ms (1080p) / 2.3 ms (4K), wake-up
  0.07 to 0.24 ms (median), whole paint-to-swap 1.1 to 1.3 ms at 1080p and 4.3 to 4.6 ms at 4K.
  An in-process Chromium would save the copy, not more.
- The app builds, starts and runs without Chromium; a crashed helper does not take the overlay
  down (below).
- **Process-level behaviour, tested** (`FORZA_OVERLAY_WEBTEST=1`, each in headless sway):

| Case | Result |
|---|---|
| Helper binary missing | one line `overlay: webtest: not started: FORZA_WEB_BIN=... does not exist`; the app keeps running; the HUD test pattern shows instead |
| Helper present, runtime missing | the loader's own line plus `overlay: webtest: helper pipe closed (exit status: 127); no frame was ever shown, the surface stays empty`; app keeps running, shm file removed. (With the helper's `RUNPATH` finding `libcef.so` but no resources the helper aborts instead: `signal: 5 (SIGTRAP)`.) |
| Helper killed with SIGKILL | after the fix: `overlay: webtest: helper pipe closed (signal: 9 (SIGKILL)); the surface is cleared (transparent) from now on`; the app reaps the helper (no zombie: `ps --ppid <app>` is empty), keeps running, and the surface goes transparent (screenshot: one colour, the backdrop's). All Chromium child processes exit by themselves within seconds |
| App killed with SIGKILL | the helper sees EOF on stdin and exits, with its children, in about 0.5 s; nothing left in `/dev/shm`; its profile folder is removed by the helper (the app could not) |
| App SIGTERM | same (the overlay thread's drop does not run, the helper cleans itself up) |
| Helper and app both SIGKILLed | the profile folder `web-profile/<pid>-<n>` stays; the **next app start removes it** (log line `removing the profile folder ... of the dead process N`) |

*Helper death, as first built (QC finding):* `helper_gone()` called `try_wait` right at the pipe's
EOF, which races with the exit: the log said "(still running)" and a SIGKILLed helper stayed a
zombie until the overlay dropped, and the line claimed the last frame stays on screen even when
there never was one. Now, after EOF, the app waits at most 0.5 s for the exit status (5 ms
polls, so the overlay thread is never stalled for long), kills and waits for a helper that
closed its pipe but lives on, and logs the real status. Once the helper is gone the overlay's draw
clears the surface instead of drawing the frozen last frame (a few lines, so it was done then; restarting and the fallback to the built-in HUD came with the supervisor, see "Host lifecycle").

## 14. Known limits and open items

What is not built, not verified, or deliberately left as it is. Items marked *done* are kept for the record.

- **Hide / show: done in I7** (surface destroyed = `pause`, created = `resume`, the first picture
  held back; see "Hide, pause, show"). Tested on Wayland and X11 in headless sway; not on a real
  compositor.
- **Helper death: done in I7** (restart with backoff, three tries, then the built-in HUD; see
  "Host lifecycle").
- **No input on the overlay page**: the surface is click-through, so the overlay's helper gets no mouse or keys
  (the settings page shown in the app does, section 7). The app answers every page `call` that is not a
  `minimap.*` or `settings.*` one with "unknown call".
- **Resize**: done in I7 (`resize` on a surface size change); tested with a theme running by
  switching the headless output 1920x1080 to 1280x720 and back (the panel is at the bottom centre
  of each size, no leftover of the other).
- **X11 backend**: done in I7 and tested in headless sway with its XWayland (picture, transparency,
  hide). Not tested on GNOME / a real X session. **Windows**: wired in I19, experimental and
  untested, see "Windows" (section 12).
- **Multi-output**: the overlay thread owns one `WebHub` and one helper. Two overlay surfaces with
  one theme each are not built. The profile folder naming (`<app pid>-<n>`) already allows more than
  one helper per app.
- **A page that does not react to data** shows its first frame after a show / start only; it is
  not repainted per packet (it has nothing new). Not a bug, but a theme author should know.
- **The helper's CPU is not zero while running**: 13 % of one core for the example theme at 60
  packets/s with `disable-gpu` (debug app); the spike measured 9.4 % for the helper alone.
- **Scale factor / 10-bit outputs**: scale 1 only, like the HUD (`ponytail` in `wayland.rs`).
- **VRR (280 Hz) pacing**: the web path inherits the HUD's rule (a frame per helper frame, 60 per
  second, never per monitor refresh); not tested on a VRR output here (headless sway has none).
- **Real GPU contention under a running game: not measured.** QC's numbers were taken with a game
  running on the machine, but only CPU use and our own latency were recorded, not the game's
  frame times or the GPU time the default configuration takes from it. The default
  configuration's GPU process used 8.6 to 16.9 % of a core (idle desktop); `disable-gpu` stops
  the helper using the real GPU (the GPU process itself stays, software compositing, 1.5 to 2 %).
- **Anti-aliased edges not examined.** The pixel checks cover hard-edged rectangles and
  half-transparent areas (0 pixels off by more than 3 levels). Text and curves with anti-aliased
  edges (a possible premultiplication fringe over a bright backdrop) were not compared.
- **Small `/dev/shm`** (containers, Flatpak): untested; the mapping is 2 x 132 MB sparse.
- Frames are copied in full; CEF's dirty rects and its accelerated (dmabuf) paint are unused.
- `proto::Shm::pixels` hands out a slice of memory the helper may rewrite; torn frames are
  detected after the fact by `still_valid` and never drawn (see "Shared memory"), which is the
  usual seqlock trade (the bytes are never interpreted, only uploaded).
- The first start after a cold disk cache took 3 s once and 0.5 s in QC's cache-dropped test; the overlay shows nothing until the first picture (state `Starting`) and is never blocked by it.
- **Decided since the spike:** the system-library check (`runtime::missing_system_libs`) is called by the Theme
  page after an install; `disable-gpu` is the helper's default Chromium flag (`FORZA_WEB_FLAGS` replaces it);
  the runtime download and the stripping of `libcef.so` on the user's machine are built (I10); the sandbox is
  on (I23). The Theme page shows the sandbox OFF state with the helper's reason but does not yet explain the
  manual setuid step for a system without user namespaces.
