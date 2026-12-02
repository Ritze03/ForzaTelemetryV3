# ForzaTelemetryV3 — Documentation

Docs for the FH6 UDP telemetry dashboard. Start with **[Architecture Overview](architecture/overview.md)**
to navigate the codebase, or jump to a feature below.

Docs cross-link with `[[wikilinks]]` (Obsidian) and relative paths (GitHub). The
authoritative project rules live in the repo-root `CLAUDE.md`; this folder is the
reference behind it.

## architecture/ — how the code fits together

The navigation reference — read these to move around the source efficiently.

- [Overview](architecture/overview.md) — big picture, threading model, data flow (UDP → parse → state → UI), the frame loop, a full module map, and a "where to look for X" cheat-sheet. **Start here.**
- [Networking & Listeners](architecture/networking.md) — the UDP receive path, the hand-wired listener pattern, the 5 event listeners, and the synthetic-keypress output.
- [State & Configuration](architecture/state-and-config.md) — where runtime state lives, the `config.json` load→mutate→save lifecycle, the serde migration gotcha, and `LAYOUT_KEYS` vs `MINISETTINGS_KEYS`.
- [UI Architecture](architecture/ui-architecture.md) — tab structure & dispatch, the Graphite theme + helpers, the mini-settings popup, and the i18n flow.

## features/ — what the app does

- [Dashboard](features/dashboard.md) — the draggable widget grid, Edit Mode, and every available widget.
- [Minimap](features/minimap.md) — seasonal map rendering, north-up/heading-up, trails, waypoints.
- [In-game HUD Overlay](features/overlay.md) — the click-through HUD over FH6 (Wayland layer-shell, X11 / XWayland, Windows experimental): widgets, race/drift detection, visibility, monitor detection, the Overlay tab (General, Notifications and the Renderer page: built-in HUD pages or the HTML theme's Theme, Test mode, System pages), and the overlay thread's architecture.
- [HTML themes (the feature reference)](features/themes.md) — how the HTML theme renderer works, for people who work on the app: the `forza-web` helper (Chromium offscreen), its control protocol and shared-memory picture, host and supervisor, overlay pacing / hide / fallback, the data frame and data on request, theme settings and the settings page, the minimap for themes, the Chromium runtime, the sandbox and request blocking, the test mode and `--screenshot`, Windows, measurements and known limits. Theme *authors* read [themes/](themes/README.md) instead.
- [Navigation](features/navigation.md) — routing core (`src/nav/`): route graph from the nav roads + road types, road-type filters, faster-roads/more-curves cost model, snapping, A*; the runtime (listener-thread tracker, `nav-route` worker, off-route / race / arrival / shared-destination rules, `nav::view()`); the drawing on the maps; the Viewer's navigation sidebar (layout, the N key), the mouse scheme (left marker, middle route, right menu; D108), config bridge, co-op sharing UI.
- [features/onboarding.md](features/onboarding.md) — first-run setup guide (I17/D33): steps, first-run flag and why existing users don't see it, re-open from Setup, Forza Data Out screenshot
- [Co-Op](features/coop.md) — shared telemetry over a cloudflared tunnel; remote players on the map.
- [Backfire](features/backfire.md) — synthetic anti-lag / throttle-blip.
- [Automatic Gearbox](features/gearbox.md) — DSG-style auto-shifter with per-car calibration.
- [Power Curve](features/power-curve.md) — live RPM vs power/torque, captured on full-throttle runs.
- [Engine Swaps](features/engine-swaps.md) — display-only reference table from `engines.csv`.
- [Debug](features/debug.md) — the Debug tab: raw packet fields (left) and values derived from them, incl. car make/model (right).
- [Presets & Mini-Settings](features/presets.md) — the config-overlay mechanism, `KEY_GROUPS`, and bundled presets.
- [Profile Manager](features/profiles.md) — named full-config snapshots, continuous save, selective export/import.
- [Settings](features/settings.md) — network, units, display, profiles (the Settings tab).
- [Map tab](features/map-tab.md) — the Map tab: the full-size viewer (pan / zoom / follow, reset when driving again), and its settings mode with the Minimap, Dashboard map & Viewer and Map data pages.
- [Map editor](features/map-editor.md) — the Map tab → Map data page (was Setup → Map data): opening the road-type editor from the app, start modes (Current / Raw), Save / override / reset / rebuild rules, contributing.
- [Hotkeys](features/hotkeys.md) — rebindable global + in-app shortcuts, evdev/GetAsyncKeyState capture, window-focus detection.
- [Gamepad](features/gamepad.md) — controller bindings for the global actions + the right-stick vector; evdev (xpad/xone/xpadneo) and XInput backends, why the physical pad.
- [Hotkeys — Design Spec](features/hotkeys-design.md) — the design record + rationale behind the hotkeys feature (why evdev, why not a compositor API, the focus-gate rules).

## themes/ — the manual for people who write overlay themes

Self-contained: a theme author needs only this folder. Start at the README, then read the pages in this order.

- [README](themes/README.md) — what a theme is and cannot do, the pages below, the shortest path, the words used, conventions.
- [Getting started](themes/getting-started.md) — builds one theme from an empty folder: overlay page, settings page, minimap, data on request, installing and using it.
- [Theme folders and `theme.json`](themes/manifest.md) — the folder layout, every `theme.json` field, installing a theme and every reason an install is refused.
- [The `forza` script API](themes/api.md) — everything a page can use (data, data on request, `forza.call`, settings, the settings page, the minimap), version history, errors, timing, limits, and what is blocked and why.
- [The data a theme receives](themes/data.md) — every field of the data object and of the data on request: type, unit, meaning, when it is `null`, update rate, coordinates, a real sample. (Tied to the code by tests.)
- [Testing a theme without the game](themes/testing.md) — `--test-overlay`, `--screenshot`, the fake game second by second, reload on save, console output, exit codes, how it differs from the game, Windows.
- [Recipes](themes/recipes.md) — eleven small complete themes (speedometer, shift light, lap timer, drift score, pause, units, notifications, co-op list, minimap frame, settings colour, route ahead) and ideas for free roam.
- [Limits and performance](themes/limits.md) — every size, rate and time-out, what is blocked and why, what a theme costs and how to keep it cheap.
- [Troubleshooting and questions](themes/troubleshooting.md) — symptoms and what to do about them, and what happens when a page throws, hangs or loses its helper ("When things break").

## protocol/ — the wire format

- [FH6 Data Out Packet Format](protocol/forza-fh6-packet-format.md) — the 324-byte little-endian struct, field by field.

## ui/ — how to build consistent UI

- [Styling Guide](ui/STYLING-GUIDE.md) — cards/categories, control rows, reserved spinner widths, the `theme::` helpers.

## game-data/ — reverse-engineered FH6 game files

- [FH6 Game Files](game-data/fh6-game-files.md) — the data catalogue (what is readable, exact vs approximate, loadable from a user install or creator-dump only), encryption status, and the formats: map imagery (`.swatchbin` BC1 tiles), road graph (`Brio_00.nav`), POIs (trigger zones, locators, `GameObjs.xml`), GeoChunk/PGZP, exact race starts (`RVAN`), race lines (`.owt` layout), speed-limit signs, exact race names + types (`ObjectModelGame.zip`), the seasonal-playlist verdict, open items, the live-game probe, dead ends, and why we read at runtime instead of bundling. Scripts: [`tools/fh6-extract/`](../tools/fh6-extract/README.md).
- [FH6 Terrain](game-data/fh6-terrain.md) — terrain elevation (`burG` models in GeoChunk0, 0.17 m vs roads) and surface-id collision meshes (`.phys`); the 54-id surface table with each name marked confirmed in-game / seen / reasoned.
- [FH6 Map Tooling](game-data/fh6-map-tooling.md) — the road editor v2 and its `fh6-road-types` v2 format (new types, user points, split / move), the 2D vanilla-style road preview and the 3D terrain preview, with the why behind the design choices (road height node vs terrain, thickness, hole filling).
- [FH6 Cars, Names, Regions and Icons](game-data/fh6-cars-names-icons.md) — `CarOrdinal` → make/model from the install alone, landmark and region names in 24 languages, region outlines, and the game's own map icons (BC7 swatchbins, atlas sheets, POI category → icon).

## claude-instructions/ — mandatory rules for agents

- [Working with the Docs](claude-instructions/documentation.md) — read before you touch, update after you change, record the *why*, and the `@` force-load convention. Linked from the repo-root `CLAUDE.md`.
- [Changelog Maintenance](claude-instructions/changelog.md) — how to keep the user-facing `CHANGELOG.md` current (dated blocks, plain language).
- [Documentation Version Policy](claude-instructions/documentation-version-policy.md) — date-based: no version numbers on docs or changelog blocks.

## meta/

- [Terminology](meta/TERMINOLOGY.md) — project vocabulary. Keep it current as terms appear.
- [Project Notes](meta/project-notes.md) — cross-cutting domain facts (shift indicator, presets rule, FPS limiter) and what's deliberately not in V3.
- [What's New](meta/whats-new.md) — the `unattended-testing` branch feature summary. (User-facing release notes are in the repo-root `CHANGELOG.md`.)

## superpowers/specs/ — design records

- [Profile Manager — Design](superpowers/specs/2026-07-16-profile-manager-design.md) — the original design of the Profile Manager (see [Profile Manager](features/profiles.md) for what shipped).
- [Profile panel redesign — Design](superpowers/specs/2026-07-16-profile-panel-redesign-design.md) — the later redesign of the Settings tab's profile panel.
