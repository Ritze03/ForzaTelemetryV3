# Changelog

All notable user-facing changes, newest first. Categories: **Added** (new
features), **Fixed** (bug/behaviour fixes), **Removed** (things taken out),
**Info** (notes worth knowing).

## 2026-12-14

### Added
- **niri**: the game window and its monitor are now detected on niri.

## 2026-12-03

### Added
- **MangoWM**: the game window and its monitor are now detected on MangoWM.
- **Steadier theme values**: themes now get a calm engine speed that still follows revs
  without lag, a gear that does not flicker to neutral while shifting, whether the car has a
  turbo or supercharger, and the lowest boost (vacuum) of the car.

### Fixed
- **Theme settings dropdowns**: dropdown lists on a theme's settings page now open and can
  be used.
- **Theme test mode roads**: the fake car now drives along roads instead of across empty
  land, so the minimap and a theme's own road drawing can really be tried out.

### Info
- **Theme test mode map**: the test mode now shows a small made-up map by default, with the
  car driving on it; ask for the real map to see the game's own roads under the car.

## 2026-12-02

### Added
- **Themes in subfolders**: themes inside subfolders of the themes folder are found too, so
  you can keep them sorted in folders.
- **Install themes**: a theme can now be installed from the Overlay tab, from a .zip file or a folder.
- **Overlay tab**: the settings are now grouped by who draws the HUD, the built-in HUD or a theme, and only the settings in use are shown.
- **Theme page**: the theme list now sits on its own line below its name, and the note about network access shows when you hover the switch.
- **Test mode**: the test mode now sits on the Theme page, next to the theme list, instead of a page of its own.
- **Theme data**: a theme can ask for the roads, points of interest, race lines, navigation route and power curve.
- **Overlay themes on Windows**: themes also work on Windows, as an untested experiment.
- **Minimap in themes**: a theme can place the app's minimap anywhere on the screen.
- **Theme settings**: a theme can have its own settings page, shown on the Theme page.
- **Stadium track**: the maps show the new stadium circuit and no longer the old one.
- **Notifications with themes**: the app's notifications are shown on top of a theme too.

### Fixed
- **Themes after installing**: the installer now also builds what overlay themes need, so themes work in an installed app.
- **Maps after the game update**: roads are connected at intersections again after the latest game update.

## 2026-12-01

### Added
- **Custom overlay themes**: pick **HTML Renderer** on the new **Theme** page to draw the HUD with a theme, which needs a one-time web engine download and has no network access unless you allow it.
- **Theme test mode**: the Theme page can start a test window that shows a theme with made-up game data, so you need no game.

## [0.7.5] – 2026-11-07

### Fixed
- **Importing invalid JSON no longer creates or switches a profile**: pasting something that is not valid settings JSON now leaves your profiles exactly as they were, and the "Invalid JSON — nothing imported." message is shown in red instead of green.

## [0.7.4] – 2026-11-06

### Fixed
- **Treasure chest of the week**: the map now shows the treasure chest that is actually live this week (chest 019 in this Summer week, then 020, 021 and 022 in the following weeks) instead of one that was not live yet.

## [0.7.3] – 2026-11-03

### Added
- **Minimap rendering card on the Overlay tab** — under *Minimap frame* (Overlay → Minimap) a short card with the map settings most people need: view mode (Flat / Tilted / 3D), zoom when driving / stopped, lock north-up, the satellite image and its opacity, roads, race lines, points of interest, and the co-op teammates and trails. They are the same settings as on the Map tab → Minimap, which the new **Advanced settings…** button (the old *Map layers…* button) opens for everything else. While the minimap follows the Dashboard map's settings, the rows are greyed and show the Dashboard's values.

### Fixed
- **Installer builds with stable when rustup has no default toolchain**: `install.sh` now installs the stable toolchain and builds with it instead of failing with "rustup could not choose a version of cargo to run"; your rustup default stays untouched.
- **Switching between app versions no longer loses settings** — an older version used to throw away every setting it did not know (and reset every value it could not read, such as a new option of a drop-down) the next time it saved, so going back to the newer version found them gone. Settings an older version does not understand now stay in `config.json`, your profiles and the saved gearbox calibrations untouched, and a version that does understand them uses them again. This protects your settings starting with this version: versions released before it still drop them when they save, so if you switch back to one of those, back up your settings folder first.

## [0.7.2] – 2026-10-16

### Added
- **Mouse controls on the Dashboard map and the Map-tab viewer** — **left click** drops your co-op marker (as before), **middle click** routes you to the clicked point, and **right click** opens a menu at the pointer: Set marker here, Navigate here, Clear marker and Clear route (*Clear route for everyone* when the destination is the co-op room's; each only when it applies). Right click no longer clears your marker directly (use the menu), and Shift+click no longer sets the destination (Shift+drag still rotates and tilts the map).
- **Navigation sidebar on the Map tab** — a small location-arrow button in the viewer's bottom right (where *Set destination* was) or the **N** key opens a side panel next to the map with the route status, distance and time, the road types, the faster-roads / more-curves slider and the co-op switches, with a short hint of the mouse controls at its bottom. It remembers whether it was open.

- **Treasure-chest button on the Map-tab viewer** — a small button with the game's chest icon in the bottom right (left of the navigation button) zooms the viewer to this week's treasure chest at a 500 m view radius; *Follow car* takes you back. It only appears while the current treasure chest is actually drawn on the map: with POIs, the *Current treasure chest* category or the viewer's *Allow pan and zoom* switched off, or the chest outside the *Only near the car* radius, there is no button.

### Removed
- **The Navigation tab and the viewer's Set destination / Clear route buttons** — everything the tab had is in the new sidebar on the Map tab; the destination is set with the middle mouse button or the right-click menu, and cleared in the sidebar or the menu.

### Info
- **New default map and navigation settings** — a new install (or a profile without map settings) now starts with the setup the developer uses: all three maps (HUD minimap, Dashboard map, Map-tab viewer) in 3D with the sedan and full hill shading, roads up to 100 px wide, more see-through tunnels, a fully opaque race line, the Dashboard map at 500 m driving / 6 000 m stopped without a render FPS limit and with the co-op player list on, the HUD minimap at 100 m / 500 m with points of interest not limited to the car's surroundings, and the navigation without Dirt roads (Road and Highway only). Your own saved settings are not changed, and *Reset map layers* now returns to these values.

## [0.7.1] – 2026-10-15

### Added
- **Rotate and tilt the map with Shift+drag** — on the Dashboard map, the Map-tab viewer and the Navigation tab's map, hold Shift and drag to turn the camera around the view centre: left / right rotates, up / down tilts (5 to 80 degrees; in the flat view only the rotation applies). It works in Tilted and 3D, also while following your car or a teammate. Plain drag still pans, the wheel still zooms, and Shift+click still sets the destination in the viewer. The compass appears while the map is turned (even if it is switched off in the settings); click it to go back to the configured view. Follow car keeps your rotation. The HUD overlay is not affected.
- **Spectate a teammate on the maps** — in a co-op session, click a player in the list at the top right of the Dashboard map, the Map-tab viewer or the Navigation tab's map and the map follows their car (centre, heading and, in 3D, camera height) the same way it follows yours. The followed player's row is highlighted; click it again or click your own row to come back to your car. If you pan the map away, the **Follow** button (now named after the player) brings you back to them. If they leave the room the map goes back to your car by itself; a paused teammate stays at their last position. Your own marker and the navigation route are unchanged, and the HUD overlay is not affected.

### Fixed
- **HUD overlay: no longer stuck invisible when the compositor never sends a frame callback, and it now logs what it is doing** — if the compositor does not deliver a frame callback within 1.5 s the overlay logs it and keeps drawing instead of waiting forever with a transparent first frame; the buffer swap uses plain `eglSwapBuffers` (full damage) instead of an empty damage list, which some drivers (NVIDIA) may treat as "nothing changed". The overlay now prints one line per step (output size and scale, configure, first frame, closed) to the terminal, plus the GL driver; `FORZA_OVERLAY_DEBUG=1` also reports how many pixels it drew and `FORZA_OVERLAY_NO_FRAME_WAIT=1` skips the callback wait, for diagnosing an invisible HUD.
- **Navigation route follows you the wrong way, covers the whole car, round end in 3D** — driving away from the route (the wrong way), the coloured route now fills the road live as you go instead of catching up in blocks of a road node; it starts 9 m behind your car (car length plus some extra), so the whole car sits on it, on every map (HUD minimap, Dashboard map, Viewer, Navigation tab; flat, tilted and 3D), and in the 3D view its end is rounded, no longer cut off straight.
- **In-game HUD overlay on NVIDIA graphics cards**: the HUD (and the overlay test pattern) stayed completely invisible over the game on NVIDIA GPUs, even with monitor and game detection working. It now shows up.
- **Gear in the HUD's Drive cluster sat too high**: with the automatic gearbox on, the gear and its drive-mode letter (e.g. "D9") were drawn too high in the Pill's gear circle on any screen above 1080p or with a HUD scale other than 1. It is centred again.

## [0.7.0] – 2026-10-09

### Added
- **Car orientation in 3D** — an option in the View mode card tilts your 3D car or arrow (and your teammates') with the pitch and roll the game reports, so it sits on slopes and banks into corners.
- **Navigation**: a new Navigation tab (between Map and Power Curve) routes you from your car to a destination you click on a map. Choose which road types to use (Road, Highway, Dirt, Trail, Cross-country, Jumps; Road, Highway and Dirt are on by default) and a Faster roads / More curves slider; the tab shows the remaining distance and time (in miles when the app is set to mph). Click the tab's map to set the destination; in the Map tab's viewer use the **Set destination** button or Shift+click (a plain click there is still the co-op waypoint, a right click still clears it). Navigation keeps a live route from the car, re-routes when you leave it, pauses in races and follows a co-op teammate's destination. The navigation route is drawn on the HUD minimap, the Dashboard map and the Map-tab viewer (flat, tilted and 3D) as a fuchsia road with a destination pin; hidden during races. It clears itself when you arrive and your destination is remembered across restarts. In a co-op session your destination is shared with the room (also one you had set before joining, unless the room already has one): teammates route to it from their own car with your road types, and anyone can clear it for everyone, also for the player who set it (switch sharing and following off in the tab's Co-Op card). The route's on/off, colour and width are per map on the Map tab (Navigation route card). The game's files do not say which roads are one-way, so on a divided highway the route may use the wrong side.
- **3D map: teammates as 3D cars** — co-op teammates are shown with the same 3D car or arrow as your own car (whichever you picked as Car marker), in their own colour, at their real position and height, so a teammate in a tunnel is down in the tunnel.
- **3D map view**: the HUD minimap, the Dashboard map and the Map-tab viewer can show the island in 3D (Map tab → Minimap / Dashboard map / Viewer → View mode → 3D): terrain relief from your game install with the satellite image draped on it and the roads as ribbons with decks at their real heights, with your arrow, trail, teammates, race lines and points of interest. The HUD minimap keeps its rounded pill. Drag and scroll move and zoom the map with your pointer, and a click for a shared waypoint lands on the hill you point at. While the terrain loads, or if your graphics card can't do it (too old, or too slow), the map draws Tilted by itself and the View mode card says why. Tilted stays the default; 3D is opt-in per map. Experimental on Windows: there it is "3D (experimental)" and needs **Allow 3D on Windows** on the View mode card first.
- **Minimap frame options** (Overlay tab → Minimap): size (width and height), outline (width, colour, opacity), background (colour, opacity), the corner radius, and a round minimap (a circle with one diameter setting). The map, its markers and the 3D view are cut exactly to the chosen shape, and the compass moves inside it; the minimap's footprint in the layout follows its size. The defaults are the old look, so nothing changes until you touch them. "Map layers…" jumps to the Map tab for what the map shows.
- **3D car and trail**: in the 3D map view your car and its trail are drawn in 3D at the car's real position and height. In a tunnel the car stays at the tunnel road instead of floating over the hill, and the trail shows through the hill. Pick a 3D arrow (default) or a small car model in the View mode card.
- **Race routes drawn as a road**: a race is now drawn as a road of its own in the race colour (outline, rounded ends, as wide as a highway) instead of a thin line on top. In 3D it is a real road at the race's own heights: it stays on bridges, shows through hills in tunnels and passes under overpasses, and it works for cross-country races too. Map tab → Race lines → **Race line style** switches back to the old thin line.
- **Race road only**: in a race, "Other roads" (Map tab → Race lines → In a race) can now be set to **Race road only**, which shows nothing of the road network, only the race road.
- **First-run setup guide**: on the first launch a step-by-step guide leads you through the setup: find the game install, check the input permissions (Linux), test window detection, then enter the Data Out values in Forza (with a screenshot, your listen port and a live "packets arriving?" check), and finally a short tour of the Mini-Settings and the hotkeys. You can skip it and re-open it any time from Setup → Getting started. Existing installs do not see it on update.

### Fixed
- **Garage pause detection** — the HUD now hides in your house's garage when the car is within 25 m of the house with the handbrake fully on and first gear selected (Setup → Experimental pause detection). It needs the map data from your game install.
- **3D start / finish lines** — in the 3D map, the start and finish are now drawn as lines across the full width of the race road instead of small posts.
- **Hotkeys only in the game** — global hotkeys now work only while the Forza window is focused (as detected by Setup → Window Detection), not while this app or another window is in front. Controller buttons follow the same rule. If window detection fails or is not set up, the hotkeys still work everywhere (Setup shows a red status). The *Active if* option (Telemetry live / Game window focused) is gone; Mini-settings and Dashboard edit (`Ctrl+S`, `Ctrl+E`) still work in this app's window.
- **Tilted map: no stray lines** — the tilted map view (and, more rarely, the flat one) no longer draws thin stray lines across the map where two roads meet on a gentle bend, e.g. where a highway runs into a tunnel.
- **Navigation route shrinks smoothly** — the route ahead is now drawn from exactly where your car is, live, on the HUD minimap, the Dashboard map, the Map-tab viewer and the Navigation tab (flat, tilted and 3D), instead of vanishing in blocks of about 150 m. After a rewind in the game, the road behind you is marked for navigation again.
- **Smoother map** — the map no longer shimmers or flickers while you drive or turn. In 3D the roads have soft edges instead of crawling pixel steps, dashed roads no longer flicker, and the car, trails and hill edges are anti-aliased (4x multisampling, dropped by itself on a GPU that is too slow for it). On the Dashboard and the Map-tab viewer the flat and tilted map also keeps its detail smooth when zoomed out (the satellite image gets mipmaps and anisotropic filtering there, like on the HUD).
- **Road opacity** — lowering a road type's opacity now makes the whole road see-through instead of just darker: the outline fades with the fill, in the 2D, tilted and 3D map and on the HUD minimap.
- **Co-op: hosting without a tunnel**: when cloudflared stops without giving a join code, the Co-Op tab now says the session is up on your local network only instead of showing "Starting tunnel…" forever.
- **Co-op: joining while the game is not running**: a player who joined a Cloudflare-hosted session before starting Forza was not added to the room and kept reconnecting every 10 seconds until telemetry flowed; joining now completes at once.
- **3D map: race lines stay behind hills** — race lines in every mode, the thin line style and the start / finish marks are now hidden behind hills and overpasses like the roads, instead of showing through them.
- **3D map: hills stay put** — hills and mountain ridges no longer pop or shift while driving; the terrain detail levels now blend smoothly into each other.
- **Jump lines on the HUD minimap** are cut to the minimap's shape like the roads, instead of poking out of a rounded corner.
- **Settings no longer reset completely** when one saved value can't be read (e.g. after switching versions): only that setting goes back to its default (a single unreadable dashboard widget only drops itself), and the old file is kept as `config.json.bad-…`. If `config.json` is unusable as a whole, your settings are restored from your active profile instead of defaults, and that profile's file is backed up too before anything overwrites it. The same goes for profiles and the saved gearbox calibrations (kept as `….bad-…` next to the file); files with broken text encoding are salvaged instead of replaced.
- **Roads can grow wider when zoomed far in**: the road width limit (Map tab → Roads → Maximum width, and the minimum and fixed widths) now goes up to 100 px instead of 30 px, so with the width-follows-zoom rule roads keep growing as you zoom in instead of stopping at the limit. Set the maximum as high as you like to get the behaviour you want; the defaults are unchanged.
- **3D map: dragging and zooming follow the pointer**: dragging and the mouse wheel now move and zoom the map with the pointer, anchored on the terrain under it, with no more jumps or stalls on hills. Waypoint clicks on slopes land exactly, and the Dashboard map's Follow car button no longer overlaps the compass.
- **No more stutter every 2 seconds**: the window no longer stutters for about 150 ms every 2 seconds on systems with many input devices, and the packets-per-second readout in the status bar now stays steady (it used to swing between about 60 and 80 at a constant 70 packets per second). Acceleration and braking test times are also no longer affected by UI hiccups.
- **Race detection waits until it is sure**: the current race is no longer picked at once. It keeps every route that fits where you have driven, shows only the part they share (no finish line yet) up to the fork, and draws the full route with its finish once it is certain (typically about 25 m after the fork). In a multi-lap circuit race the map no longer switches to another route sharing the start line when a new lap begins; once identified, the race stays for the rest of the race.
- **Cleaner map in a race**: with other roads muted or hidden, side roads joining the route no longer leave a short stub, and highways passing above or below the route no longer show as floating pieces (2D and 3D).
- **Roads join cleanly**: a road continuing through a type change or around a corner is one mitred line, dead ends and junctions are rounded, and outlines no longer cut across a junction. In 2D, roads crossing over each other (overpasses, interchange ramps) keep their outline. HUD minimap, Dashboard map and Viewer, 2D and 3D.

### Info
- **Navigation route preference** — "Faster roads" now takes the highway far more reliably, and "More curves" avoids highways and follows whole winding mountain roads (touge passes) much more reliably, not just single bends (the shown ETA stays the real driving time).
- **One race colour.** Sprints and circuits are now drawn in the same colour, set with the single **Race colour** setting (Map tab → Race lines), orange by default instead of the same blue as normal roads. A saved circuit colour at the old default blue is switched to orange automatically, and a colour you chose yourself is kept (the separate sprint colour is gone).
- **The Map tab viewer now uses the Dashboard map's settings**: the viewer and the Dashboard map are drawn with one set of settings (layers, north-up, mirror at edges, compass, allow pan and zoom, zoom radius), so there is a single page for both, **Dashboard map & Viewer**, and "Copy to…" only has the Minimap and that page left. The viewer's own settings from earlier builds are no longer used (your other settings are kept). The viewer's Settings button moved to the bottom right, so it no longer sits on the co-op player list.
- **Map settings only on the Map tab**: Mini-Settings (the cog on the status bar) and the Co-Op tab no longer have any map settings, not even the Dashboard's "Map" module switch (now **Show Dashboard map** on the Map tab → Dashboard map & Viewer). The Dashboard → Map page and the Map and Co-Op sections of the Overlay page are gone; everything is on the Map tab, where most of it already was. Moved there: Render FPS limit and the co-op trail fade and player list (Dashboard map & Viewer page), the co-op options of the HUD minimap (Minimap page), and the image quality, Reload Map, Rebuild Map Cache and calibration (Map data page, new Map image card).
- **Viewer: Follow car only when needed**: the Map tab viewer's Follow car button now only shows while the view is not following your car (after you dragged or zoomed), like on the Dashboard map.

## [0.6.0] – 2026-10-08

### Added
- **Roads, points of interest and race lines on the Dashboard map**: the map now draws the game's roads over the satellite image, each type in its own colour (road blue, highway yellow, off-road orange, trails dashed, tunnels and jump lines too), plus your race: while you are in a race, that race's racing line is drawn (best effort, the game doesn't tell the app which race it is). Zoom in below a 3 km radius to see the points of interest (barn finds, car meets, fast travel, houses, speed traps and zones, XP boards and more) as coloured markers. Everything comes from your own Forza Horizon 6 install and updates within a second when you save or reset road types in the map editor. Without the game installed the map stays as it was. The settings are on the Map tab (Dashboard map).
- **The in-game HUD minimap shows the same roads, points of interest and race lines, tilted by default**: the minimap now draws the Dashboard map's layers over a dimmed satellite image (50 % opacity, brightness and saturation, no plate behind it, so the game shows through), seen at an angle with the far end fading out and distant roads thinning, 300 m around you, turning with your heading. Roads, race lines and markers are cut to the pill's rounded corners, teammates, trails and waypoints follow the tilt, and the map keeps updating while the game covers the app window. The race line shows only while you are in a race. The settings are on the Map tab (Minimap); fresh installs get these defaults, your saved overlay settings are not changed.
- **Points of interest use the game's own icons** on both maps (read from your install, never shipped with the app): speed traps, zones and trailblazers with a line across the road where their gate is, danger signs, barn finds, car meets, houses, fast travel boards and so on, with the current treasure chest drawn bigger. Which chest is "current" is inferred from the weekly Thursday 14:30 UTC rotation and not verified yet. A kind the game has no icon for stays a coloured marker.

- **Overlay tab: module tabs**: a selector at the top of the Overlay tab (General, Drive cluster, Race / Drift, Notifications) shows one module's settings at a time, and it remembers where you were.
- **Map tab**: a new tab (map icon, right after Overlay) with the whole map full size. Drag to pan, scroll to zoom (around the cursor), "Follow car" puts the view back on you, and the cog switches the tab to a full-size settings view with the pages Minimap, Dashboard map, Viewer and Map data (the map editor). The viewer has its own layer settings (roads, points of interest at every zoom level, race lines, image look, tilt) and shows your car, trail and co-op teammates. Every layer setting of a map is laid out the same: satellite image look, roads (width rule and, per road type, visibility, colour, width, dash, opacity and outline), points of interest (icon size, the zoom radius they show at, gate lines and every category with the game's icon next to it), race lines (which ones, width, colours), the tilted view, plus zoom and orientation. The minimap tab greys out its layer settings while "Use Dashboard map settings" is on and shows the Dashboard's values instead. Mini-Settings keeps its quick options.
- **Pan and zoom the Dashboard map and the Map tab viewer**: drag the map to move it and scroll to zoom, then it goes back to following your car, at the configured zoom, as soon as you start driving again (while you are stopped, or no telemetry arrives, your view stays; a short nudge doesn't snap it back). A "Follow car" button brings it back at once. Both can be switched off with **Allow pan and zoom** (Dashboard map: Mini-Settings or the Map tab; viewer: Map tab). Not in the dashboard's layout-edit mode, where dragging moves the module.
- **"Copy to…" on every map settings card**: at the end of each card on the Map tab's Minimap, Dashboard map and Viewer pages (image, tilted view, race lines, roads, points of interest, and the view options) a small **Copy to…** menu overwrites that one card on the Minimap, the Dashboard map, the Viewer or both others with what you see, so a colour you set once doesn't have to be set again on the other maps. The button shows "Copied" for a moment. While the Minimap follows the Dashboard map it can't be copied into (greyed, with the reason); copying from it uses the Dashboard map's values. The view options between the viewer and the other maps cover lock north-up, mirror at edges, compass and Allow pan and zoom (the viewer has no separate driving / stopped zoom).
- **In a race, the other roads fade out**: while a race line is detected ("Current race" mode, you are in a race) the roads away from the race are shown muted (faint white by default) or hidden, and the points of interest are hidden, so the race stands out. Race lines card, section **In a race**: other roads Normal / Muted / Hidden, the muted colour, opacity and width, and whether points of interest are hidden. Outside a race, or when no race line was detected, nothing changes.

### Fixed
- **Tilted map fills its whole area**: in tilted view the HUD minimap and Dashboard map now fill the map area edge to edge; the far fade only appears near the horizon at steep tilts, and far-away POI icons no longer pile up at the top.

### Info
- **Map settings moved**: the Minimap and Dashboard map settings are now on the Map tab (they were on the Overlay tab) and the map editor / Map data card too (it was in Setup). Nothing was lost; the Overlay tab keeps the HUD's own settings, Setup is shorter.
- **New Dashboard map defaults on a fresh install**: north-up, 1.5 km radius driving / 4.5 km stopped and no compass. Your saved settings are not changed.
- **New default map look** (fresh installs): roads by type, zoom, points of interest (a shorter default list, visible up to a 10 km view; on the minimap only nearby ones, 500 m radius, 40 deg tilt, satellite at full opacity). Existing settings are kept.
- **New HUD minimap default on a fresh install**: a 300 m radius while driving (was 500 m). Your saved overlay settings are not changed.

## [0.5.0] – 2026-10-07

### Added
- **Map editor**: Setup → Map data opens the road-type map editor in your browser, built from your own install. Check and fix road types; Save goes straight into the app; Contribute explains how to send your edits back.

### Removed
- **Bundled map images**: the Dashboard map and the HUD minimap now read the maps from your Forza Horizon 6 install instead of four images shipped inside the app, so the app download is about 100 MB smaller. The credits link for the old map images is gone with them.

### Info
- **The maps need your Forza Horizon 6 install**: the Dashboard map shows "Map needs your Forza Horizon 6 install" (set it in Setup → Game Install) when the game can't be found, and it loads by itself once you set the folder or press **Reload Map**; the HUD minimap tries again every minute. Maps already built by an older version keep working without the game.
- **First map load is much faster**: building a season's map takes a fraction of a second instead of a couple of seconds.

## [0.4.3] – 2026-10-06

### Fixed
- **Settings no longer spill out of their boxes when you resize the window**: on the Overlay tab the Drift Counter's *Style* choices were wider than their box, so the box grew into the next column and drew over the Notifications box, and the *Gain chip interval* value went missing. Every column and every box on the Overlay, Setup, Co-Op, Gearbox and Debug tabs now keeps to its own width: controls shrink, wrap or stack onto a second line when space is tight, and nothing draws into a neighbouring box at any window size.

## [0.4.2] – 2026-10-04

### Fixed
- **Settings now save by themselves (Window Detection title, ports, hotkeys, ...)**: most Setup fields, such as the Window Detection *game window title*, the Detect button, ports and sliders, were only written to disk when you closed the Mini-Settings or quit the app cleanly, so the value reset to the old one if the app was closed any other way (killed by a launcher, a compositor close, a crash, SIGTERM). The app now checks once a second and writes any changed setting within about a second, and still saves on a clean exit.
- **Fresh install picks the window-detection method for your desktop (Linux)**: a new config always used *Hyprland* (`hyprctl`), so on GNOME the game-window check failed and the overlay's *Only when game window is focused* never worked until you changed Setup → Window Detection by hand. It now starts as *Hyprland* on Hyprland, *GNOME (Window Calls extension)* on GNOME and *X11* on other X11 sessions (unknown Wayland compositors keep *Hyprland*). Existing saved settings are not changed.
- **Input permissions: the lights now show whether input really works, and recover by themselves (Linux)**: *Key input* was green when `/dev/uinput` merely opened, even if the virtual keyboard could not be created and every Gearbox / Backfire key press was silently dropped, and after you fixed the cause it stayed dead until a restart. It is now green only when the virtual keyboard was created, and the app keeps retrying every 2 s (**Re-check** retries at once). *Hotkeys* keeps its real-keyboard check, which is now **live**: the status refreshes every couple of seconds on every tab (not only while Setup is open), keyboards you plug in, reconnect over Bluetooth or get access to are picked up within a few seconds without clicking Re-check, and a keyboard's "counts as working" state is no longer frozen when it was first opened. If input turns from working to missing during a session, the "input permissions missing" dialog shows once more (not repeatedly); it closes by itself once everything works.
- **Hotkeys on GNOME/Fedora: virtual devices and mouse interfaces no longer count as a working keyboard**: the permission check still went amber ("fine") when something other than your real keyboard was readable, such as ydotool's or a remapper's virtual keyboard or a gaming mouse's key interface, so the "input permissions missing" dialog stayed away while no key press could be read. Only real keyboards count now (virtual devices and mouse/pad interfaces are still read, but ignored for the status), so you get the red status, the dialog and the fix commands. The check also refreshes every couple of seconds while Setup is open, and a key reader that stops (device unplugged, read error) is logged instead of dying silently.
- **Hotkeys on GNOME/Fedora: the permission check no longer shows a false green**: *Setup → Input Permissions* counted any readable input device, so a game controller made it green even when the keyboard could not be read, and the "input permissions missing" dialog never appeared while hotkeys stayed dead. It now checks that a **keyboard** is readable (and that hotkeys actually opened one), shows red with the fix commands otherwise, and **Re-check** reopens keyboards without a restart. Not being a member of the `input` group is now **red** on its own and opens the "input permissions missing" dialog with `sudo usermod -aG input $USER` (there is no amber state any more): without the group a keyboard practically can't be read, and a gaming mouse's key interface can make the keyboard check look fine. If the dialog is a false alarm for your setup, **Don't remind me again** silences it for good.
- **Automatic gearbox: the detected max RPM (redline) is now locked once calibration finishes**: later over-revs (limiter bounce, downshift spikes) kept raising it and moved the shift point. Only **Clear RPM calibration**, switching cars, or loading a saved per-car calibration changes it now. The Debug tab's Calibration checks show the lock ("Redline not locked" row, heading "locked").

## [0.4.1] – 2026-10-02

### Fixed
- **Max RPM now detected on cars with fast rev limiters**: the capture required positive engine power, but such cars report zero power while bouncing off the limiter, so their max RPM was never captured. The check is gone (it only guarded against mis-shifts, which the current calibration protocol makes practically impossible).
- **Forced-induction detection on the Dashboard**: the Power Graph module's boost line ignored *Forced induction detection* and was drawn for every car, so naturally aspirated cars got a flat boost line at 0 plus a boost scale. It now follows the detection like the Power Curve tab and the Boost Graph module do. Detection is also stricter: a car only counts as turbo/supercharged once boost goes above 1 PSI (was 0.05 PSI, too close to an NA engine's near-zero reading at full throttle), it judges the data actually shown rather than a saved reference from another car, and it starts over when you switch cars.
- **Right-stick look-around no longer jolts**: holding the right stick while *North up when stopped* kicked in (or the map snapped back to heading-up as you drove off) made the map jerk toward north and then swing back to where the stick pointed. Now, while you hold the stick, the map stays exactly where the stick points relative to your car, whatever the map's own rotation does underneath; when you let go it eases smoothly (the short way round) to north-up if you are stopped with that option on, or to heading-up. Dashboard map and HUD minimap alike.
- **Right-stick map rotation in north-up**: with the map locked north-up, looking around with the right stick turned the map relative to north (stick right always put east at the top), so the view seemed randomly offset depending on where the car was heading. The stick now always looks relative to your car, like the game camera: right shows what is to the car's right, down looks behind it, in north-up and heading-up alike, on the Dashboard map and the HUD minimap. Releasing the stick still eases back to north.
- **Rebinding no longer triggers the action**: while you are binding a key or controller button (Setup → Hotkey / Controller, Overlay → Hide HUD), no hotkey or controller action fires, and the key or button you just pressed (or its release) stays silent for a moment afterwards. Before, rebinding Backfire to B while it was already on B toggled Backfire.
- **Setup layout**: the Controller card's bind buttons now all line up at the same position and size in every row (before, each row sat a few pixels further right than the one above), the x clear buttons are gone (press Backspace or Delete while binding instead), and the Network card moved above Game Install in the right column.
- **Controller stick deadzone** now defaults to 0.27 (was 0.15), which ignores the drift of worn sticks. Existing settings keep their saved value.
- **HUD Pill gear position**: the gear indicator in the Pill style of the Drive cluster sat 1 px too low and now sits 1 px higher.

### Added
- **In-game HUD overlay on Windows (experimental, untested)**: the HUD can now be drawn over a borderless/windowed Forza on Windows too, not just on Linux. It is a click-through, always-on-top, non-activating transparent window on one monitor, using the same drawing, settings, visibility rules (pause, Window Detection focus, Hide HUD hotkey) and notifications as the Linux overlay. Exclusive fullscreen can't be overlaid, so set the game to borderless. The Overlay tab is enabled on Windows, with a tooltip noting that only Borderless or Windowed works. Monitor Detection defaults to *Active window* there (the monitor the focused game window is on; Hyprland and Custom command are Linux-only). The Fixed monitor field takes `DISPLAY2`, `\\.\DISPLAY2` or just `2` (default: the primary monitor). Written without access to a Windows machine (only smoke-tested under Wine), so expect rough edges; `FORZA_OVERLAY_TEST=1` shows a test pattern without the game.
- **Debug: Calibration checks**: the Debug tab's "Derived from telemetry" card now lists every condition behind RPM calibration, each with a green or red dot, its live value and its threshold: Max RPM capture (race on, power, handbrake, tyre slip per wheel), Calibrated (the first manual upshift that engages the gearbox) and Gear-map sample (speed, RPM vs redline, tyre slip and suspension per wheel, driving straight), plus the max RPM captured so far and the samples and redline speed per gear. If calibration will not work for a car, you can now see which check is failing.
- **Solo trail (white)**: your own trail now also shows on the Dashboard map and the HUD minimap when you are not in a co-op session, in white like your arrow, with the same fade settings (Mini-Settings → Dashboard → Map → Co-Op "Tracer fade"; the HUD's Co-Op trail fade). In a session it turns your co-op colour as before; the trail you already drove is kept when a session starts or ends. On the HUD, **Show trails** switches it off together with the co-op trails.
- **Delete clears a hotkey too**: while rebinding a keyboard hotkey (Setup → Hotkey, Overlay → Hide HUD), **Delete** now clears it to *Not set* just like **Backspace**; Esc still cancels.
- **HUD minimap = Dashboard map**: the in-game minimap now draws like the Dashboard map. Your own arrow uses the Dashboard's arrow in your co-op colour (Co-Op → Your Identity; white outside a session) with your trail behind it, teammates get the same arrows, names, edge pointers, paused-grey and fading trails, and shared waypoints show up too. New options in Mini-Settings → Overlay: **Mirror map at edges**, a Co-Op section (teammates, waypoints, trails, trail fade), and two tick boxes, **Use Dashboard map settings** and **Use Dashboard co-op settings**, that make the HUD use the Dashboard's values for the map view or for co-op (separately) and hide the HUD's own controls for that part.
- **Look around with the right stick**: new option *Rotate with right stick* for the Dashboard map (Mini-Settings → Dashboard → Map) and the HUD minimap (Mini-Settings → Overlay → Minimap), both on by default. While you push the controller's right stick past its deadzone the map turns to look where the stick points relative to your car (up = ahead, right = the car's right, down = looking back); on release it eases back. Works in heading-up and north-up, the compass stays correct, and it works independently of any right-stick button bindings.
- **Controller input**: a new **Controller** card in Setup (below Hotkey). Bind controller buttons to the in-game actions (Toggle Automatic Gearbox, Clear RPM calibration, Clear gear map, Toggle Backfire, Hide HUD): click a row, press the button on your pad (Esc cancels; Backspace or Delete clears the binding). Works with the A/B/X/Y, bumpers, triggers, Back/Start, stick clicks, D-pad and the right stick's four directions. Stick and trigger deadzones are adjustable. Xbox-style pads on Linux (xpad, xone incl. the wireless dongle, xpadneo) and Windows (XInput); pads plugged in later are picked up automatically, and the real pad is read rather than Steam's virtual one so it keeps working while the game is focused. Linux needs the same `input` group access as the hotkeys.
- **Setup: Game Install**: a new card where you set the Forza Horizon 6 install folder (used for car names). *Auto-detect* finds it through Steam (all Steam libraries; on Windows also via the registry), *Detect from running game* reads it from the running game (Linux/Proton and Windows), or type the path yourself. A status light shows whether the folder was found and how many cars it holds.
- **HUD notifications**: short messages on the in-game HUD when something changes: *Gearbox: ON / OFF*, *Gearbox mode: Race* (also on the automatic switch to Race in a race and back), *Backfire: ON / OFF*, *Calibration started* and *Calibration done: N rpm*, with a *Shift at redline* hint (yellow dot) in between as soon as gear 1 has collected (new) gear-map data while the gearbox is still uncalibrated (once per calibration; it tells you to rev out and shift). *Calibration started* shows the moment you Clear RPM calibration or Clear gear map (hotkey, controller or button; also while paused, where it waits until the HUD is back), and whenever you are driving a car that is not calibrated yet (first car after starting the app, a car change), once per car, not on every unpause. *Shift at redline* then only appears once you have actually driven since the reset (new gear-1 data), so the *Calibration started* message is no longer overwritten at once. Each kind of message has its own slot: a new one replaces the one of the same kind that is still showing (the three calibration messages share one pill, Gearbox ON then OFF becomes one pill saying OFF) instead of stacking up. They fade out after about 2.5 s, up to 5 at once, always stacked vertically. Switch the whole thing and each message type on or off in Mini-Settings → Overlay → Notifications, and pick where on the screen they appear (3×3 anchor, default centre) on the Overlay tab.
- **HUD minimap settings in Mini-Settings**: the cog-wheel Mini-Settings gets an **Overlay** tab next to Dashboard with the in-game minimap's view options, like the Dashboard map's: lock north-up (the arrow turns instead of the map), north up when stopped, smooth rotation, use movement direction, compass and the two zoom radii.
- **Input permission check (Linux)**: at startup the app checks that it can read `/dev/input` (hotkeys) and write `/dev/uinput` (Gearbox / Backfire key presses). If not, a dialog shows what is missing and the exact command to fix it (with a Copy button; log out and back in afterwards). The X closes it for this session; *Don't remind me again* silences it. Setup has a new **Input Permissions** category below Window Detection with a status light per item and a *Remind me on startup* checkbox.
- **Debug tab: "Derived from telemetry"**: the Debug tab is now split in two halves. The left keeps the raw packet fields; the right shows what the app derives from them: whether the game counts as paused and which rule fired, the calibrated max RPM, the gearbox's selected / effective mode, the map season, and the car's make and model read from your own FH6 install. Display only for now.
- **Experimental pause detection**: a new checkbox in Setup → Network (on by default). The in-game HUD, and the gearbox's drift detection, now treat the garage as paused: when the car is level, completely motionless and the handbrake is fully on, the HUD hides as it does on the pause menu. Hover the checkbox for details; it may miss a garage view where the car is rotated.
- **Backfire: Limit max. duration**: a new checkbox under *RPM interval* on the Backfire tab. When on, a slider (100-5000 ms, default 1500) caps how long backfire may run continuously; after that it stops even if RPM is still in range, and starts again once you touch the throttle or downshift.
- **Automatic Gearbox: Manual mode**: a new first entry in the Gearbox mode dropdown. In Manual the gearbox never shifts and the in-game HUD shows it exactly as if the gearbox were off. With *Auto Race mode in races* on, it still switches to Race mode in an actual race and goes back to Manual afterwards, so you can drive free roam by hand and use the gearbox only in races.
- **Automatic Gearbox: Disable in drift events**: a new checkbox under *Auto Race mode in races*. While a drift event is detected (the same detection the HUD uses to show the drift counter) the gearbox turns off, HUD included, and comes back when the event ends. It applies with *Auto Race mode in races* on or with Race mode selected.

### Info
- **New defaults for overlay and new features (tuned values)**: everything you have not configured yet now starts with tuned values instead of the old neutral ones. All Overlay settings (overlay on, only when the game window is focused, race / drift block bottom-right, 4 px edge margin, engine RPM in the Drive cluster, minimap zoom 500 m while driving, follow movement direction and right stick, co-op settings from the Dashboard, no *Gearbox mode* notification, notifications in the centre), the right-stick map rotation, Backfire *Limit max. duration* (on, 1500 ms), the Co-Op transport (Trystero; auto-connect stays off), the Hide HUD key (J) and Clear gear map key (F), and the controller binding Toggle Automatic Gearbox = L3. Settings you already saved keep their values; machine-specific ones (monitor selection, install folder, co-op name/colour/room) stay neutral.
- **Clear RPM calibration and Clear gear map are separate hotkeys / controller actions**: the old *Reset RPM Calibration* action is now named **Clear RPM calibration** (your existing binding is kept) and a new **Clear gear map** action sits next to it (default key F, the same as Clear RPM calibration, so one press clears both; rebind it under Setup → Hotkey / Controller). The Automatic Gearbox tab has the two buttons *Clear RPM calibration* and *Clear gear map*.
- **One key or button, several actions**: you can now bind the same keyboard key or controller button to more than one action, and pressing it runs all of them (in the order they are listed in Setup), for example both clears on one button. Before, only one of them ran on a keyboard hotkey, and binding a controller button that another action used took it away from that action. The red "Also bound to ..." note under Overlay → Hide HUD is gone.
- **Dashboard modules fit any cell size**: Session Stats, Position, Co-Op, Boost and the Boost / Power Graph now work like the other modules: they draw inside their own cell and shrink their text to fit instead of needing a minimum size, so nothing overflows or wraps letter by letter in a small cell. Titles cut off with "…" instead of wrapping. Session Stats flows into several columns in a wide, short cell and stacks values under their labels in a narrow one; Co-Op drops the distance and gear columns (then uses two lines per player) when narrow; Position stacks its two blocks when narrow; the graphs switch to the Compact look on their own when the cell is too small for axes.
- **Dashboard Boost Graph matches the Power Graph**: same small blue title (no more big wrapping heading), same axis padding, grid and RPM range, and it follows the same Mini-Settings → Dashboard → Power Graph options: *Compact* (title over the plot, no axes, peak marked with a line and value) and *Show grid*. Without detected boost it shows "No boost detected" instead of an empty chart.
- **Dashboard map compass**: the Dashboard map now uses the same compass as the in-game minimap (disc with a red/white needle pointing north) instead of the old circle with an "N".
- **Overlay: "Only when game window is focused" moved** from Setup → Window Detection to the Overlay tab (General). Hover it for a note that it uses the Window Detection method from Setup. The setting itself is unchanged.
- **Co-Op: Host port moved** from the Setup page to the Co-Op tab, in a Cloudflare card under the Session card (shown while Cloudflare is selected), since only that transport uses it.
- **Co-Op: long room IDs fit**: the Room ID hint shows a full-length example and the shown room code shrinks so the whole ID is visible next to Copy.
- **Overlay: Drive cluster style** is now a dropdown with the entries **Pill** and **Halo** instead of two radio buttons.
- **Status bar connection indicator**: in icon-only mode the packet rate now shows just the number (no "pps"), in the connection icon's colour and right next to the icon. Hovering the icon or the number (or the whole icon + text group with text labels on) shows the connection state and the rate as "N packets per second".
- **Longer Co-Op room IDs**: generated Trystero Room IDs are now 32 characters (8 groups of 4) so shared public rooms practically never collide. Older, shorter IDs keep working.
- **Less clutter under options (Co-Op, Power Graph, Engine Swaps, Acceleration, Deceleration)**: removed the grey intro/explanation lines under options; the useful ones (packet buffer, forced-induction options, Dynamic mode) are now tooltips. The Room ID security warning stays visible.
- **Less clutter under options**: the small grey explanation lines under settings on the Overlay, Gearbox, Backfire and Setup tabs are now tooltips on the setting itself. Warnings and status messages (e.g. a key bound twice, Test results) stay visible.

## [0.4.0] – 2026-09-30

### Added
- **Co-Op: Trystero connection**: a new `Trystero | Cloudflare` switch at the top of the Co-Op session card. Trystero connects players directly peer-to-peer through a shared Room ID (with a Generate button) — no tunnel and no host needed. The last room ID is remembered, and an *Auto-connect on startup* option rejoins it when the app launches. Not yet tested over real networks; if two players can't reach each other (strict NAT), use the Cloudflare option. Credited in Settings → Repository / Credits.
- **Icon-only status bar, left side too**: with *Status bar: show text labels* off, the connection status is now just the plug / no-signal icon (hover for the word) and the Co-Op indicator is just the players icon and the player count. The Co-Op indicator turns yellow only while the Co-Op page shows "Negotiating…" (Trystero) or the session is connecting (Cloudflare), and green otherwise; hover it for the full role, count and status. The text version gets the same yellow while connecting.

## [0.3.0] – 2026-09-28

### Added
- **In-game HUD overlay (Linux)**: a compact HUD drawn right over Forza Horizon 6, replacing the stock one with the telemetry you pick — an RPM / gear / speed cluster in two styles (Pill or Halo), a minimap with a compass and your co-op teammates, your race position with lap time and a lap delta (hidden in free roam), and a drift counter. It switches between the race block and the drift counter by itself when it detects a drift event. Clicks and keys go straight through to the game, it hides when you pause, and it follows the game to whichever monitor it's on. Tested on Hyprland and GNOME; should work on other compositors with wlr-layer-shell such as Sway and KDE Plasma. GNOME and other desktops without layer-shell (and X11 sessions) use a fallback through XWayland, picked automatically with no setup needed.
- **Overlay tab**: a new tab after Dashboard to set up the HUD — turn it on, drag the Minimap, Drive cluster and Race / Drift modules onto a 3×3 screen grid (modules in the same cell stack from the screen edge inward), and set scale, plate opacity, fade and per-module options. Monitor detection is Hyprland (built in), a custom command or a fixed monitor, with a live status line. Changes apply to the running HUD straight away, and the overlay settings travel with your profiles.
- **Hide HUD hotkey**: press **H** (rebindable, on the Overlay tab or in Setup → Hotkey) to hide or show the in-game HUD.
- **Drive mode on the gear**: while the Automatic Gearbox is on, the HUD shows its mode in front of the gear — **D** (Street), **S** (Sport) or **R** (Race), e.g. "D4". Reverse and neutral stay a plain R and N.
- **Drift counter styles**: the default **Position + Gain** shows your place (with the same green/red flash as in races) and the points you scored in the last interval, counting up. **Total** shows the event score instead, which Forza already shows itself.
- **Calmer speed readout**: a Drive Cluster option, *Update speed only every 0.5 s*, holds the speed number between updates while gear and revs stay live.
- **Shift cue from the gearbox's RPM calibration**: the HUD's shift cue now lights at the Automatic Gearbox's own shift point (Gearbox → Shift RPM) on the max rpm it has calibrated for your car, and the redline starts from that calibrated value too. It works with the Automatic Gearbox switched off. Until a car is calibrated (rev out and shift up manually once), the HUD uses the game's max rpm and the new *Shift cue before calibration* setting. The HUD also hides in menus and on loading screens.
- **Edge margin and module spacing**: two new sliders in the Overlay tab's Layout card set the HUD's distance from the screen edges and the space between modules stacked in one cell. Reset layout puts them back to the defaults.
- **Clear a hotkey**: press **Backspace** while rebinding to leave it **Not set**; Esc still cancels.
- **GNOME window detection**: Settings → Window Detection has a new "GNOME (Window Calls extension)" method, so "only when the game is focused" works on GNOME too. It needs the free Window Calls GNOME Shell extension (extensions.gnome.org/extension/4724); the Test button shows the active window, or why detection failed (e.g. the extension isn't installed).
- **Debug tab**: a new tab next to Setup (bug icon) that lists every raw value in the latest telemetry packet, updating live, with a **Copy** button to paste them into a bug report.
- **Window Detection card**: Setup's **Input** card is now called **Window Detection** and has a new *Only when game window is focused* option that hides the in-game HUD while another window is in front. Its status light now shows amber (not red) while the game window simply isn't focused.

### Fixed
- **Co-Op while driving**: your position now keeps reaching teammates while the game window covers the app — previously you only moved on their map while the app itself was visible.

## [0.2.3] – 2026-09-23

### Fixed
- **Backfire & Automatic Gearbox keep working while the window is hidden**: both now run on their own background thread instead of inside the window's redraw loop, so pops and shifts continue when the app is minimized or completely covered by the game — previously they stopped the moment the window stopped being drawn. The **G** / **B** / **Clear RPM calibration** hotkeys work while hidden too, and the toggle state is shown correctly when you come back. Bringing the window back no longer replays the telemetry that piled up while it was hidden.
- **Global hotkeys can't fire from the wrong window**: while the app is hidden, the bare **G** / **B** / **F** keys only act when the *game* is focused — they no longer react to those letters typed into other applications.
- **Status bar reports a stopped Backfire/Gearbox**: if the background thread driving them ever fails, both status-bar indicators now read **Stopped (error)** in red instead of showing a frozen *Active*.

## [0.2.2] – 2026-07-20

### Added
- **Backfire drift detection**: a new **Drift detection** condition (on by default) stops the pop from firing while the car is sliding or spinning up — whenever any wheel's slip ratio goes above 1.1. Turn it off in the Backfire tab's **Conditions** card.

## [0.2.1] – 2026-07-17

### Added
- **Backfire "Online Mode" note**: the Backfire tab's first card is now **General** (was *Activation*) and shows a hint that Backfire only works in Online Mode.

### Fixed
- **Race widget left margin**: the Race view's rows now have the same small left inset as the Sprint view — values no longer sat flush against the widget's left edge.

## [0.2.0] – 2026-07-16

### Added
- **Profile Manager**: a new **PROFILES** card at the top of the Settings tab lets you keep multiple named settings profiles and switch between them — create, duplicate, rename, and delete. A new profile starts from your current settings (on Windows it also defaults to *Game window focused* + *Only send inputs when game focused*). Switching auto-saves the profile you're leaving first, so nothing is ever lost — there's no Save button.
- **Selective export/import**: Export and Import open a large two-pane dialog — on the left you tick exactly what to include by group (Dashboard layout / mini-settings, Settings categories, and tuning tabs), plus the source and destination; on the right a live JSON preview shows exactly what will be written. Copy it to the clipboard, or paste JSON to import — into a new profile *or* over an existing one, overwriting only the settings you ticked. The bundled Ale/Ritze presets are now built-in import sources.
- **Global hotkeys**: rebindable keys that work while the game is focused — default `G` toggles Automatic Gearbox, `B` toggles Backfire — plus rebindable `Ctrl+S` (open mini-settings) / `Ctrl+E` (Dashboard edit mode). Configure them in Settings → Hotkeys, with Telemetry-live or window-focus triggering (Hyprland / X11 / custom command on Linux, with a Detect button to capture the game's window name and a live focus status readout). Optionally suppress backfire/gearbox key injection unless the game is focused. On Linux this needs your user in the `input` group (a status light shows whether it's working).
- **Status-bar Backfire & Gearbox indicators**: the bottom status bar now shows Backfire and Automatic Gearbox state, centered with a divider between them, each with its tab icon and an **Active** / **Deactivated** label (Gearbox also shows **Uncalibrated** while it's enabled but hasn't engaged yet). A *Status bar: show text labels* toggle in the General mini-settings collapses both to icon-only. Hovering either indicator shows a tooltip naming the feature and its current state.
- **Split gearbox reset**: the single *Clear calibration* button is now two — **Clear RPM calibration** (wipes the detected redline + engagement, keeps the per-gear speed map) and **Clear gear map** (wipes the per-gear speeds, keeps the redline). The **Reset RPM Calibration** hotkey (default `F`) now clears only the RPM calibration. Each also updates the saved per-car profile so a car reload can't restore what you cleared.
- **Gearbox calibration from any gear**: the Automatic Gearbox no longer needs a clean 1st-gear pull to engage — it now calibrates and engages on your first manual upshift from *any* gear, so rolling starts and high-gear spawns work. The **Clear calibration** button is now always visible (disabled until there's a calibration to clear).
- **Mini-settings transparency toggle**: the cog-wheel mini-settings window fades translucent when you're not hovering it; a new *Mini-settings fade when not hovered* switch (General page, on by default) lets you turn that off and keep it fully opaque.
- **Curated default settings**: a fresh install (no `config.json` yet) now starts from a well-rounded real-world setup — dashboard layout, units, and tuning — instead of bare defaults. Personal Co-Op fields (name, colour, last join code) stay neutral. Existing configs are untouched.
- **Refreshed tab icons**: Automatic Gearbox now uses a cogs glyph, Engine Swaps an engine glyph, and Backfire a flame (were gamepad/wrench/bolt).

### Fixed
- **Consistent label style (no trailing colons)**: swept every tab and mini-settings page to drop the trailing `:` from field/section labels, which were mixed inconsistently across the UI — Settings, Dashboard, Co-Op, Automatic Gearbox, Backfire, Power Graph, Engines, and the accel/decel trackers now all read colon-free.
- **Backfire RPM labels spelled out**: the RPM Range sliders' `Min` / `Max` now read **Minimum RPM** / **Maximum RPM**.
- **Co-Op label clarity**: the identity fields are now **Player name** / **Player color** (aligned to the two-column row layout), and the pacing slider is **Packet Buffer Size**.
- **Engine Swaps search icon**: the web-lookup search now uses a vehicle-lookup glyph instead of the plain magnifying glass.
- **Race widget auto-fit**: the Race/Sprint widget's *Race* view now scales its rows to fit the cell in both width and height, matching the Sprint view — it previously rendered at fixed sizes and overflowed small widgets.
- **Steady tab bar with the current-page pill**: the Modern top bar's current-tab pill now reserves the width of the longest tab name, so switching tabs no longer nudges the icon tabs sideways.
- **Gearbox viz theming**: the Automatic Gearbox live-view now draws its chrome — borders, bar tracks, dim labels, neutral text — from the shared theme tokens instead of hard-coded greys/whites; the semantic gear-state colours are unchanged.
- **Steadier settings rows**: the host-port spinner is right-pinned and control-row heights are bounded, so right-aligned rows no longer drift toward the panel's vertical middle.
- **Category page top spacing**: the first category card no longer sits with a doubled gap below the tab bar; the top inset now matches the left/right inset on every card-based tab.
- **Centered status-bar cog**: the settings cog in the status bar is now ink-centred in its button, matching the tab-bar icons.
- **Settings scrolling**: the inner scroll panes no longer chain-scroll the outer pane at their edges, and always capture the wheel while hovered.

### Removed
- **Recording**: the telemetry recorder is gone entirely — the Settings tab's Recording card (Record/Stop, Export CSV, delete) and the status-bar REC indicator have been removed, along with the `.ftr` capture and CSV export.
- **Mini-settings *Config* tab**: the dashboard cog's Config sub-tab (Load Preset / Export / Import) is gone — its export/import is now the Settings → Profiles card, and the bundled presets are import sources there.
- **F10 map-orientation hotkey**: removed; use the "Lock map north-up" checkbox in the minimap mini-settings.

### Info
- **Settings tab restyled and reorganised**: cards are regrouped — left column holds **Profiles** and **Hotkey**; right column holds **Repository / Credits** (renamed from *Repository*), **Display**, **Network**, **Co-Op**, and **Input** — with a coloured connection status dot, auto-save, and no more Save button.
- **Styled radio buttons**: one-of-N choices (unit pickers, import target, engine display mode) now use a custom radio that matches the app's accent checkbox — a circle with a white centre dot — and the Display unit rows (km/h · mph, °C · °F, bar · PSI) are column-aligned.
- **Profile actions use dialogs**: New / Duplicate / Rename / Delete open a centered modal (with a name field where relevant, Enter to confirm, Esc to cancel) instead of inline rows, and the redundant active-profile dropdown is gone — the profile list is the single picker.

## [0.1.1] – 2026-07-15

### Added
- **Power Graph widget options**: the dashboard Power Graph widget's mini-settings (Dashboard → Graphs) now expose the full Power Graph tab's capture options too — RPM step size, forced-induction detection, and save-FI-state — so you can tune the widget without opening the Power Graph tab. The mini-settings tab is also renamed from "Power" to "Power Graph".
- **Clearer "waiting for telemetry" screen**: while no data is coming in, the dashboard now spells out the exact Data Out settings to enter in Forza — reminds you to scroll all the way down, and shows Data Out = On, IP Address = 127.0.0.1, and the Port to match your app's listen port — in a tidy card.

### Fixed
- **Aligned control rows**: labels now sit vertically centred against the slider, dropdown, or spinner beside them across the settings and tuning cards, instead of clinging to the top of the row; checkboxes share the same row height, so each label + control reads as one straight band.

## [0.1.0] – 2026-07-13

### Added
- **Consistent card layout**: Backfire, Automatic Gearbox, Co-Op, and the Power Curve titles now share the same bordered cards with blue section titles and a uniform 8px gap between them. Backfire now uses the Gearbox's two-column control rows (label + slider + value) in a left-aligned column, and checkboxes in these cards share one fixed width.
- **Co-Op tidy-up**: the connection status now sits inside the Session card, the name and join-code fields fill the available width, and the colour swatch moved to the right of the hue slider.
- **Engine widget display modes**: choose Current, Max, or Both values per line in the mini-settings, and optionally show the engine type (Electric / cylinder count) underneath.
- **Engine text auto-fit**: the readout scales to fit the widget in both width and height, so it stays readable when the widget is small.
- **G-Force text toggle**: hide the text column so the plot fills the whole widget; when shown, the text scales to fit and the plot keeps priority.
- **Inputs full-width bar style**: an alternative layout where each bar spans the full width with its label and value drawn inside; plus a compact-steering toggle.
- **Boost compact mode**: draw the value inside a vertical bar with the peak above it, using the full width — a tidy, space-saving readout.
- **Power Graph compact style**: a version with no title/legend/axes that annotates peak power, torque, and boost right on the graph — and a show/hide grid-lines toggle for both styles.
- **Adaptive Tires tiles**: the tile view now arranges the four tyres to match the widget shape — a wide row, a 2×2 grid, or a tall column.
- **Tyre bar labels**: rotated Temp/Slip labels in the Bars style so it's clear which half of each bar is which.
- **RPM bar**: a more compact bar with the current/peak values drawn on it and the warning/shift lines colour-coded.
- **Dashboard config export/import**: copy your dashboard layout and mini-settings to/from JSON, with a checkbox to include or skip the mini-settings on each side; plus a preset loader in the mini-settings.
- **Hide widget titles**: a master mini-setting (General) that hides the title on every widget that has one, for a cleaner, denser dashboard.
- **G-Force label toggle**: show or hide the "Current" / "Peak" row labels; the peak readout now matches the orange of the peak marker on the plot.
- **Gearbox reset button**: reset the Automatic Gearbox sliders and numeric values to the default tune in one click — the mode dropdown, toggles, and per-car calibrations are left untouched.
- **Backfire dynamic key-press duration** (on by default): the throttle tap now lasts one game frame, derived from the packet rate, so it adapts to the game's frame rate instead of a fixed length; can be turned off to use a fixed value.
- **Backfire packet-based tap mode**: a second dynamic mode that holds the throttle key until the next packet arrives — an exact one-frame tap rather than an estimate; a safety timeout releases the key if telemetry stops.
- **Map "North up when stopped"**: in heading-up mode, the map now smoothly eases to north when you come to a stop and swings back to your heading as you drive off — timed to the same stop as the zoom-out.
- **Keyboard shortcuts**: Ctrl+S opens the mini-settings for the current tab; Ctrl+E toggles Dashboard edit mode.
- **Top bar styles**: a new General page in the mini-settings lets you pick the top bar look — Modern (app title + current-page pill with centered icon tabs), Simple (icon-only tabs), or Legacy (the full labelled buttons). Modern adds a "Show current tab pill" toggle, and a "High contrast icons" toggle draws the compact tab icons white instead of the accent tone.
- **Suspension invert + end labels** (on by default): the bars now read as ride height (extension up), with rotated Compressed/Extended labels beside them; a mini-setting toggles back to raw compression.
- **What's New viewer**: this changelog, opened from the top-right of the tab bar, with filters for each category.

### Fixed
- **Steady number spinners**: the value boxes in the Automatic Gearbox and Backfire tabs now reserve room for their widest value, so rows no longer shift as digits are added; Backfire percentages always show one decimal, and the Key Press mode dropdown is left-aligned.
- **Steady packet-rate readout**: the packets-per-second display in the status bar reserves a fixed width, so it no longer shifts sideways as the number gains or loses a digit.
- **Consistent widget spacing**: uniform margins across the Boost, Speed Trace, Sprint, and RPM widgets so they line up when placed side by side.
- **Engine layout**: value columns line up across lines, and the text is centred vertically in the widget instead of clinging to the top.
- **Titles**: widget titles render consistently; the Power Graph compact title sits over the graph without stealing space, and "Hide widget titles" now covers it too.

### Removed
- **Separate tyre style**: folded into the single adaptive "Tires" view (was three styles, now Tires + Bars).
- **Duplicate engine-type caption** in the Car widget — it now lives in the Engine widget instead.
- **Load Preset in Setup**: preset loading now lives only in the dashboard mini-settings (it was in both).
- **Forza Motorsport 7 mode**: dropped entirely — the app is now Forza Horizon 6 only, and the game-selection dropdown in Setup is gone.

### Info
- **Presets carry your mini-settings**: exporting a preset or your config now includes the per-widget mini-settings, not just the grid layout.
- **Setup tab**: "Settings" is renamed "Setup" and moved to the far right, next to What's New.
- **Tab order**: reordered to Dashboard, Power Curve, Co-Op, Backfire, Automatic Gearbox, Engine Swaps.
