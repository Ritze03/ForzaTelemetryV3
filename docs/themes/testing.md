# Testing a theme without the game

You can build and check a theme without Forza running. The app has a **test mode** that plays
a fake game and shows your theme on the overlay, and a **screenshot** command that saves one
picture of your theme to a PNG file. Both use the same data as the real game (see
[the data a theme receives](data.md)), so a theme that works here works with the game.

Two commands, both run from a terminal:

```
forza-telemetry --test-overlay [theme]       live: the overlay on your screen, fake game
forza-telemetry --screenshot shot.png        one picture to a file, no window
```

`forza-telemetry --help` lists every option.

## `--test-overlay`: see your theme live

```
forza-telemetry --test-overlay ./my-theme
forza-telemetry --test-overlay my-theme-id --scenario race
forza-telemetry --test-overlay                 # the built-in example theme
forza-telemetry --test-overlay example-minimap # the built-in theme that places the minimap
```

- **`theme`** is either the **id of an installed theme**, or the **path of a theme folder**
  (anything that contains a `/`, or is `.` or `..`). With no theme, the example
  theme is used. The three themes the app ships, `example`, `example-minimap` and `example-data`, can be run by
  their id even when they are not installed. A folder is run **as it is**: nothing is installed or copied into the app's
  themes folder.
- The app opens as usual, plus the overlay with your theme, shown at once. You do not need the
  game, and the app does not listen for the game's data: the fake game replaces it.
- **Your changes show up by themselves.** The app looks at the theme folder about once a second.
  When a file in it changes, the page reloads. If `theme.json` is broken or the page is gone,
  the app says so and keeps showing the last working version until you fix it; then it reloads.
  (Only a theme run by path is watched. An installed theme is not.)
- **Messages from your page appear in the terminal**: everything the page prints with
  `console.log`, `console.warn` and `console.error`, script errors, requests that were blocked
  and every page load. Example:

  ```
  theme: page loaded (status 200)
  theme: files changed, reloading
  theme: theme console [warning] a warning (extra.js:1)
  theme: theme console [error] Uncaught ReferenceError: undefinedFunction is not defined (extra.js:1)
  ```
- **The minimap works here**, with fake data: if your page places the app's minimap
  (see [the `forza` API](api.md#the-minimap)), the real minimap is drawn where you put it,
  below or above your page, with your map settings. The car is at about x -8540, z 6738, there is
  a fake navigation route and there are three fake co-op players, so you can see all the layers.
  Change `layer`, `zoom`, `view` and save: the page reloads and the map follows. Without a Forza
  install on the machine there is no satellite image or roads (see
  [no game install](api.md#without-a-game-install)); the frame, compass, route and players still
  show.
- **Nothing you do in the app is saved** while it runs in test mode: no settings, config, profile
  or theme data are written, and the overlay choice stays as it was. The overlay shows your theme for
  this run only. *Caches may be written:* when your theme uses the minimap, or the app draws its own
  map, the app builds its map caches in the app data folder (`map_cache/`, about 1 GiB, and
  `map_editor/`) the way a normal start does; they are rebuilt whenever they are missing and hold
  no settings.
- **Your theme's own settings work here, read-only** (see [the `forza` API](api.md#settings)).
  The saved settings file of the theme is read, and followed: edit
  `<app data>/theme-settings/<id>.json` by hand and the page changes within about a second.
  What your page sets with `forza.settings.set` takes effect (on every page of the run) but is
  **kept in memory only**, so trying a theme never changes what a user saved. To try values of
  your own without touching the saved file, **`--settings <FILE.json>`** replaces it for the run:
  `forza-telemetry --test-overlay ./my-theme --settings try.json`. The file must exist and hold a
  JSON object; it is read and followed, and never written. Edit it while the overlay runs to
  watch the page follow.
- **Nothing reaches the game or other players**: the fake data does not press keys (no
  backfire, no automatic gearbox) and is not sent to a co-op room.
- Stop it by closing the app window or pressing Ctrl+C in the terminal.

The overlay is shown like the real one: on top of everything, clicks go through, and it
hides itself when the game is not in front. In test mode it is kept visible, so you can work
in another window.

## Your settings page in the app

If `theme.json` names a `pages.settings`, the app shows that page in the Overlay tab, on the Theme
page, in the card **Theme settings** (select your theme first). It is the same Chromium that draws
your overlay page, so what you see is what the browser does, not a mock-up. You can try it without the
game and with either renderer; edit your files, then reload the card by switching to another Overlay
page and back (the page is stopped a moment after the card leaves the screen and started again).

- **Size:** as wide as the card (the width of the window minus the margins; plan for 240 to 1300 CSS
  px) and **as high as your content**: the card follows the height your page reports, at least 120 px
  and at most about 70 % of the window (240 px at least); a taller page scrolls inside the card. It
  starts at 360 px and settles within a moment. Do not give `html` or `body` `height: 100%` or
  `min-height: 100vh`: a page that fills its view cannot say how high its content is, and the card
  then keeps the height it has. Design for the width: flexible grids or a media query (the example has
  two columns of settings from 900 px, one below, and puts its labels above the controls under 340 px).
- **Works:** mouse (hover, click, double click, drag, wheel), typing including umlauts and Unicode,
  Tab and Shift+Tab inside the page, arrow keys, Ctrl+A / C / X / V, text fields, checkboxes, radio
  buttons, ranges, buttons, `:hover` and `:focus-visible` styles, `forza.settings` with live updates
  to the overlay. The pointer shape you set in CSS is shown.
- **Keyboard:** the page only gets keys after a click inside it, and gives them back on Esc, a click
  outside or when the window loses focus (Esc never reaches your page). While it has the keys the app
  draws an accent ring around it. Give your controls a `:focus-visible` style so keyboard users see
  where they are.
- **Does not work:** drag and drop, input methods (IME, composed characters from a dead key may not
  arrive), popups drawn outside the page (`<select>` lists, `<datalist>`, the pickers of
  `<input type="date">` / `time` / `datetime-local`, the colour picker of `<input type="color">`:
  use buttons with the active one marked, radio buttons, or a text field that checks its value; see
  [the list in the settings API](api.md#on-the-settings-page)), tooltips from `title`, JavaScript
  dialogs (`alert`, `confirm`, `prompt`), file choosers (`<input type="file">`), downloads,
  `window.open`, `window.close`, printing, the context menu, fullscreen and pointer lock. All of
  these are silently refused.
- **The wheel** over your page scrolls your page while it can scroll that way (also a scrolling
  element inside it) and the app's own page otherwise: a page that fits, or one that is at its top or
  bottom, does not stop the app's page from scrolling. Nothing to do on your side. To see both in a
  small window, make the page taller than the maximum (a tall `div`) and turn the wheel over the card.
- `forza.data` is `null` here. Anything else works as on the overlay page; a network request is only
  allowed when the user ticked *Allow network access* for your theme, and the card says so when your
  page tried.

To check your page without clicking, `--test-overlay` shows the overlay next to the app while you
change a setting in the card: the overlay follows within about a second.

## `--scenario`: pick what the fake game does

The fake game is a looping script. `--scenario <name>` plays one part of it; without it, the
whole loop plays (`all`).

| Name | Length | What happens |
|---|---|---|
| `all` | 120 s, repeating | The four parts below one after another: freeroam, race, drift, pause. |
| `freeroam` | 30 s | Driving with acceleration, braking and gear changes. No race (`packet.racePosition` is 0). The route guidance runs. |
| `race` | 48 s | A three-lap race: countdown, lap times, position changing up and down, a gearbox and a backfire notification. |
| `drift` | 30 s | A drift event: the drift score rises in bursts and stops. |
| `pause` | 12 s | The game paused (menu), then a loading screen, then driving again. |

Besides the packet, the script also fills in the parts that are not in the game's packet:
notifications (gearbox mode, calibration, backfire), the navigation status and a few co-op
teammates, so every field in [the data page](data.md) has a value somewhere in the script.

The script is the same on every run. The same scenario at the same second always produces the
same values.

`--scenario` works with `--test-overlay` and `--screenshot` only. An unknown name stops with a
message listing the names.

## `--screenshot`: one picture to a file

```
forza-telemetry --screenshot shot.png
forza-telemetry --screenshot shot.png --theme ./my-theme --scenario race --at 20
forza-telemetry --screenshot big.png --size 3840x2160
```

- **`--screenshot <file.png>`** draws one frame of your theme and writes it as a PNG **with
  transparency**: where your page is transparent, the picture is transparent. The file name must
  end in `.png` and its folder must exist.
- **`--theme <theme>`**: the theme, written like the one after `--test-overlay` (installed id, or
  folder path). Default: the example theme.
- **`--scenario <name>`** and **`--at <seconds>`**: which part of the fake game, and how many
  seconds into it. Without `--at`, a moment where something is going on is used (a race in
  progress, a drift scoring, and so on). `--at` counts from the start of the scenario; with
  `all`, it counts over the whole 120-second loop.
- **`--size <WIDTHxHEIGHT>`**: the size of the picture in pixels, default `1920x1080`. Your page
  is laid out at that size, as if the screen had it.
- It opens **no window and needs no display**: it works over SSH, in a container and in a build
  job. It prints one line when done (`Wrote shot.png (1920x1080, theme "…", scenario all, at
  50.0 s)`) and exits with 0.
- **The same command gives the same picture**, byte for byte, as long as your page draws the same
  thing for the same data. This makes screenshots good for comparing before and after a change.
  The picture is taken once your page has had the data and has stopped repainting.
- **Animations:** a page that never stops repainting (a CSS animation that loops, for example)
  gets one warning, and the picture is a moment of the animation, so it is not reproducible. Use
  `animation-play-state: paused` or let your theme's animation depend only on the data if you want
  identical pictures.
- **`--settings <FILE.json>`** starts the page with the settings in that file (a JSON object, as
  saved in `theme-settings/<id>.json`) instead of none, so you can make one picture per state of
  your settings: `forza-telemetry --screenshot a.png --theme ./my-theme --settings accent-red.json`.
  Without it the page starts with **no settings** (your defaults, what a new user sees), whatever
  the user has saved; the real settings file is never read or written by a screenshot.
  *Why no saved settings:* the same command must give the same picture on every machine.
- **The minimap is not in the picture.** The picture is made from your page alone; the app draws
  the minimap on the overlay, not in the page. When your page placed the minimap, the command
  prints one note, for example `note: the page placed the app's minimap at x 40, y 40, 320 x 220.
  The screenshot has no minimap: ...`, and **the rectangle stays as your page left it** (transparent
  where the page paints nothing there). Look at the placement with `--test-overlay`.
  *Why:* making a second map renderer for screenshots would mean two that can differ; the overlay's
  is the one that counts.
- Like the test mode, it **saves no setting, config or theme data** (a minimap in the picture may
  build the same map caches as the test mode). It prints your
  page's `console` messages to the terminal too.

## Data on request in the test mode and in screenshots

A theme that lists roads, points of interest, race lines, a route or a power curve in `data`
([manifest](manifest.md)) gets them here too, without the game: **always the built-in sample**,
and `"source": "sample"` in each says so. The sample is a small made-up map around the fake car
(about a dozen roads of every type, nine points of interest, one race line that is the fake
track), the fake game's navigation route, and the fake car's power curve. It is the same on every
machine, so a screenshot of your theme is the same everywhere.

- **`--real-map`** (with `--test-overlay` or `--screenshot`) gives the theme the user's **real
  game data** for `roads`, `pois` and `raceLines` instead (`"source": "game"`; the app must have
  the game installed, and the first read takes a few seconds). Use it to check that a
  theme copes with the size of the real thing: about 1 500 road lines (40 000 points), 5 600 points of interest and 176 race lines (3.7 MB of text). The
  route and the power curve stay the fake ones. Without an install the lists are empty and
  `"source"` is `"none"`.
- The fake route changes while the scenario plays (free roam: a route from 1 s, gone at 13 s,
  another one from a teammate at 16 s), so a theme can watch `forza.route` change. The race
  lines' `data.race.route` follows the fake car on the sample race line.
- `--screenshot` sends the kinds before the data frame, so they are all in the picture.
- The shipped theme `example-data` shows all five:
  `forza-telemetry --screenshot map.png --theme example-data --scenario freeroam --at 3`.

*Why the sample by default:* a theme author needs the same picture on every machine and must be
able to work without the game; the real data is big and differs from machine to machine. It also
keeps the shipped example's screenshot unchanged.

## On Windows (experimental)

The flags work in a console on Windows too: `forza-telemetry.exe --help`, `--install-theme`,
`--test-overlay`, `--screenshot` (the app is a window program, so it joins the console it was
started from to print; if you start it from a shortcut there is nothing to print to). The
`--test-overlay` and `--screenshot` flags need the `forza-web.exe` helper next to the app and the
Chromium runtime (the Theme page installs it); Windows support is **untested**, so expect rough
edges and tell us what you see. Details: `docs/features/themes.md`, "Windows (I19)".

## When something goes wrong

Every problem prints one clear line, and nothing is left half-done: no partly written PNG, no
helper process left running.

| Exit code | Meaning |
|---|---|
| `0` | Done. |
| `1` | The job failed: the theme could not be found or is not valid, the Chromium runtime is missing, the picture could not be taken, the file could not be written. The message says which. |
| `2` | The command line is wrong: an unknown option or scenario, a missing or empty value, or options that do not go together. |

Examples of what you get:

```
$ forza-telemetry --test-overlay no-such-theme
Cannot start the test mode: no theme with the id "no-such-theme" is installed; to run a folder give its path (./my-theme), or install it with --install-theme
$ forza-telemetry --test-overlay=
--test-overlay: the theme is empty (give an installed theme's id or a theme folder, or leave it out for the example)
$ forza-telemetry --screenshot shot.png --theme=
--theme: the theme is empty (give an installed theme's id or a theme folder)
$ forza-telemetry --test-overlay ./my-theme        # no Chromium runtime installed
Cannot start the test mode: the Chromium runtime is not installed (no complete install in /home/you/.local/share/ForzaTelemetryV3/web-runtime); install it on the Overlay tab's Theme page
$ forza-telemetry --scenario nonsense --test-overlay
unknown scenario "nonsense" (one of: all, freeroam, race, drift, pause)
$ forza-telemetry --scenario race
--scenario needs --test-overlay or --screenshot
$ forza-telemetry --screenshot shot.txt
the screenshot file must end in .png (got "shot.txt")
```

Things that do not go together: `--test-overlay` with `--screenshot`; `--at` or `--size` without
`--screenshot`; `--settings` without `--test-overlay` or `--screenshot`; `--install-theme` with
anything else.

## Good to know

- Test mode and screenshots need the **same Chromium runtime as the overlay** does when it shows a
  theme (and the `forza-web` helper program next to the app). `--test-overlay` checks for both
  **before the window opens**: if either is missing it prints what is missing and exits with 1.
  *Why:* you asked to test a theme, and the normal overlay would quietly show the built-in HUD
  instead (one line in the log), which looks like a theme that does not work. `--screenshot` fails
  with the same kind of message when it starts the helper (exit 1). A runtime folder that is only
  half unpacked counts as not installed, like on the Theme page; a folder you name yourself with
  `FORZA_WEB_RUNTIME` is taken as it is (it only needs a `libcef.so`). If the helper fails later, while the
  test mode is running (it stops three times in a row, say), the overlay does fall back to the
  built-in HUD, as it does in normal use, and prints one line saying why.
- Test mode still uses the game's **files** if they are found (for the map), and may create its
  caches (the map and the car names) in the app's data folder, the way a normal start does. It
  writes no settings and no profiles.
- The **overlay** in test mode is the real overlay (same window, same drawing), so it needs a
  Wayland or X11 desktop, like the overlay does. For work without a desktop, use `--screenshot`.
- A theme folder is read as it is on disk. The checks that **installing** does (no symbolic links,
  size limit) are not done for a folder run by path; install it
  (`--install-theme ./my-theme`, see [theme folders](manifest.md)) to run them.
