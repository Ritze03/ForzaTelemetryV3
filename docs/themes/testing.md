# Testing a theme without the game

This page covers how to **run and check a theme without Forza running**: the **test mode**
(`--test-overlay`), which plays a fake game and shows your theme on the overlay while you edit it;
the **screenshot** command (`--screenshot`), which saves one picture of your theme to a PNG file
without opening a window; what the **fake game** does second by second; where your page's console
output goes; how your **settings page** looks in the app; every **flag**, **exit code** and
**environment variable**; how to debug; and how the fake game differs from the real one.

Both commands use the same data object as the real game (see [the data a theme
receives](data.md)), so a theme that works here works with the game.

## The flags at a glance

Run from a terminal. `forza-telemetry --help` prints this, word for word:

Forza Telemetry V3

Usage: forza-telemetry [OPTIONS]

Options:
  --install-theme <PATH>  Install an HTML overlay theme from a folder or a .zip file
                          into the app's themes folder, then exit
  --test-overlay [THEME]  Start the app with a fake game instead of the real one and show
                          the overlay with THEME (an installed theme's id, or the path of a
                          theme folder, run as it is and reloaded when its files change;
                          default: example). The UDP port stays free and no setting is saved
  --screenshot <FILE.PNG> Draw one picture of THEME (see --theme) into FILE.PNG and exit.
                          Needs no display
  --theme <THEME>         The theme for --screenshot (same as the one after --test-overlay)
  --scenario <NAME>       The part of the fake game to play, for --test-overlay and
                          --screenshot: all (default), freeroam, race, drift, pause
  --settings <FILE.JSON>  The theme's own settings for this run, for --test-overlay and
                          --screenshot: a JSON object read from FILE.JSON instead of the
                          app's data folder. It is never written; with --test-overlay a
                          change of the file shows in the running theme
  --real-map              Use the real game files' map instead of the built-in sample, for
                          --test-overlay and --screenshot: the data of a theme that asks for
                          roads, POIs or race lines ("data" in its theme.json), the app's
                          minimap, and the route the fake car drives. Needs the game
                          installed (without it the sample is used for all of that); the
                          first read takes a while
  --at <SECONDS>          --screenshot only: the time inside the scenario (default: a
                          mid-point where there is something to see)
  --size <WIDTHxHEIGHT>   --screenshot only: the picture size (default: 1920x1080)
  -h, --help              Show this help and exit

Exit codes: 0 done, 1 the job failed, 2 wrong command line.

| Flag | What it does | Needs |
|---|---|---|
| `--test-overlay [THEME]` | the app plus the overlay with your theme, fake game, live | a Wayland or X11 desktop |
| `--screenshot FILE.png` | one picture to a file, no window | nothing but the Chromium runtime |
| `--theme THEME` | the theme for `--screenshot` | `--screenshot` |
| `--scenario NAME` | which part of the fake game | one of the two above |
| `--at SECONDS` | the moment inside the scenario | `--screenshot` |
| `--size WIDTHxHEIGHT` | the picture's size, default `1920x1080`, up to `7680x4320` | `--screenshot` |
| `--settings FILE.json` | the theme's settings for this run | one of the first two |
| `--real-map` | the user's real game map instead of the built-in sample (data on request, the app's minimap, the route the car drives) | one of the first two, the game installed |
| `--install-theme PATH` | install a theme and exit; see [theme folders](manifest.md#installing-a-theme) | nothing else |

Both commands need the **Chromium runtime** (install it once on the Overlay tab, Renderer, System) and
the `forza-web` helper program that sits next to the app.

## `--test-overlay`: see your theme live

```
forza-telemetry --test-overlay ./my-theme
forza-telemetry --test-overlay my-theme-id --scenario race
forza-telemetry --test-overlay                 # the built-in example theme
forza-telemetry --test-overlay example-minimap # the built-in theme that places the minimap
```

- **`THEME`** is either the **id of an installed theme**, or the **path of a theme folder**
  (anything that contains a `/`, or is `.` or `..`; write `./my-theme`, not `my-theme`, which
  would be taken as an id). With no theme, the example theme is used. The three themes the app
  ships, `example`, `example-minimap` and `example-data`, can be run by their id even when they are
  not installed. A folder is run **as it is**: nothing is installed or copied into the app's themes
  folder.
- The app opens as usual, plus the overlay with your theme, shown at once, with the app's own notifications on top of it (the fake game raises them at the times in the table below). You do not need the
  game, and the app does not listen for the game's data (the UDP port stays free): the fake game
  replaces it.
- **Your changes show up by themselves.** The app looks at the theme folder about once a second.
  When a file in it changes, the page reloads (and the page's console starts again). If `theme.json`
  is broken or the page is gone, the app says so and keeps showing the last working version until
  you fix it; then it reloads. When you add or remove an entry of `"data"` in `theme.json` the
  page's helper is started again with the new list. Only a theme run by path is watched, not an
  installed one.
- **The minimap works here**, with fake data: if your page places the app's minimap (see [the
  `forza` API](api.md#the-minimap)), the real minimap is drawn where you put it, below or above
  your page, with your map settings. **By default it shows the built-in sample map** (see [Data on
  request](#data-on-request-in-the-test-mode-and-in-screenshots)): the fake car drives along its
  roads, so the minimap's road drawing is at work. The sample has no satellite image, so the
  background is plain, and its roads and the car are about 105 to 111 m above the sea (the 3D map
  shows open sea as flat ground at 100 m). There is a fake navigation route and there are three
  fake co-op players, so you can see all the layers. Change `layer`, `zoom`, `view` and save: the
  page reloads and the map follows. To see the real island with the satellite image start with
  `--real-map` (needs the game installed). The Start test mode button on the Theme page starts the
  test mode without `--real-map`, so it shows the sample.
- **Nothing you do in the app is saved** while it runs in test mode: no settings, config, profile
  or theme data are written, and the overlay choice stays as it was. The overlay shows your theme
  for this run only. *Caches may be written:* when your theme uses the minimap, or the app draws
  its own map, the app builds its map caches in the app data folder (`map_cache/`, about 1 GiB, and
  `map_editor/`) the way a normal start does; they are rebuilt whenever they are missing and hold no
  settings. Point `FORZA_DATA_DIR` at a folder of your own to keep all of it away from the real one.
- **Your theme's own settings work here, read-only** (see [the `forza` API](api.md#settings)). The
  saved settings file of the theme is read, and followed: edit
  `<app data>/theme-settings/<id>.json` by hand and the page changes within about a second. What
  your page sets with `forza.settings.set` takes effect (on every page of the run) but is **kept in
  memory only**, so trying a theme never changes what a user saved. To try values of your own
  without touching the saved file, **`--settings <FILE.json>`** replaces it for the run:
  `forza-telemetry --test-overlay ./my-theme --settings try.json`. The file must exist and hold a
  JSON object; it is read and followed, and never written. Edit it while the overlay runs to watch
  the page follow.
- **Nothing reaches the game or other players**: the fake data does not press keys (no backfire, no
  automatic gearbox) and is not sent to a co-op room.
- Stop it by closing the app window or pressing Ctrl+C in the terminal.

The overlay is shown like the real one: on top of everything, clicks go through. In test mode it
is kept visible even when the game is not in front, so you can work in another window.

## The fake game, second by second

The fake game is a looping script of **120 seconds** made of four parts. `--scenario <name>` plays
one part from its own beginning; without it, the whole loop plays (`all`).

| Name | Length | Starts at (in `all`) | Picture without `--at` | What it is |
|---|---|---|---|---|
| `freeroam` | 30 s | 0 s | 14 s | Driving with acceleration, braking and gear changes, no race, the navigation route runs. |
| `race` | 48 s | 30 s | 20 s | A three-lap race with a countdown, lap times, a changing position, notifications. |
| `drift` | 30 s | 78 s | 16 s | A drift event: the drift score rises in bursts and stops. |
| `pause` | 12 s | 108 s | 5 s | The game paused (menu), then a loading screen, then driving again. |
| `all` | 120 s | | 50 s | The four parts one after another, then again. |

**`--at`, and the moment `--screenshot` takes without it.** `--screenshot` without `--at` uses the
time in the column "Picture without `--at`": a moment where something is going on (`all` at 50 s is
the race, 20 s in). `--at` counts from the start of the scenario; with `all` it counts over the whole
120-second loop; a time beyond the end wraps around.

**The script is the same on every run, to the frame**: it makes 60 packets a second from a formula
of the time alone, so the same scenario at the same second always gives the same values. The
`hud` and `session` parts are worked out by the real code from those packets, **replayed from the
start of the scenario** (also for `--at`), so for example a maximum speed is the highest seen so far
in the scenario. A time beyond the scenario's length wraps around (`race` at 60 s is `race` at
12 s).

What stays the same all the time: the car is the **Example Test Coupe** (`car.ordinal` 1731, an S1
all-wheel drive, 8200 rpm limit, a turbo), the user's settings are the defaults (km/h, °C, bar,
English), three made-up co-op teammates (**Player 2**, **Player 3**, **Player 4**) are in the room,
and the car drives along roads: in the sample map (x about -9700 to -7700, z about 6400 to 7400, a loop of
about 3.8 km that the race line follows) or, with `--real-map`, along a fixed route over the real roads (the
heading, speed and height follow the road, and the loop closes without a jump). Only the *place* of the
car depends on the map; the times and speeds in the tables below are the same in both.
The user's redline (`hud.redlineRpm`) is 6970 rpm and the shift point (`hud.shiftRpm`) 7626 rpm in
every scenario. **In `freeroam`, `race` and `drift` the fake driver upshifts at about 7790 rpm, so
the engine goes over the redline and then over the shift point shortly before every upshift**: a
shift light (`rpm >= hud.shiftRpm`) comes on for a moment each time and can be seen working (see
[gear and shift light](recipes.md#gear-and-shift-light)). `pause` only creeps in first gear and has no
upshift. Times below are seconds from the start of the scenario; speeds are in km/h.

### `freeroam` (30 s)

| At | What the data shows |
|---|---|
| 0 s | Standing still, gear 1, 900 rpm. `nav.status` is `"routing"`. `extras.position` is `null`, `packet.racePosition` `0`. |
| 1 s | `nav.status` `"ok"`, `nav.routeRev` `1`: a route of about 464 m (sample map) to a point ahead of the car on its road. The car sets off (22 km/h). |
| 2 s | Notification **Gearbox: ON** (`kind` `"on"`). |
| 3 s | Notification **Backfire: ON** joins it; both are gone by about 6 s. |
| 4 s | 100 km/h reached: `session.sprint.zeroToHundred` becomes `3.483`. |
| 9 to 11 s | Notification **Gearbox mode: Sport** (`kind` `"info"`). |
| 13 s | `nav.status` `"arrived"`, `nav.routeRev` `null`. |
| 14 s | Top speed, 279 km/h. |
| 15 s | `nav.status` `"routing"` for a destination set by a teammate: `nav.sharedBy` is `"Player 2"`. |
| 16 s | `nav.status` `"ok"`, `nav.routeRev` `2` (a route of about 508 m, set by the teammate). The car brakes down to about 50 km/h at 18 s, then accelerates again. |
| 20 to 21 s | Notification **Calibration started** (`"info"`). |
| 22 to 24 s | Notification **Shift at redline**. |
| 25 to 26 s | Notification **Calibration done: 7480 rpm** (`"on"`). |
| 28 s | `nav.status` `"arrived"` again; the car slows down. |

### `race` (48 s)

`nav.status` is `"pausedRace"` the whole time (navigation rests in a race), and `race.route` is
`9001`, the one race line of the sample, once `raceLines` is asked for.

| At | What the data shows |
|---|---|
| 0 to 3 s | The countdown: standing at the start, `extras.currentLapTime` is `null`, `packet.lapNumber` is `0`, `extras.position` 4. |
| 3.2 s | Go. `extras.currentLapTime` runs from 0 (`packet.currentLap` the same). The notification **Gearbox mode: Race** shows at 4 and 5 s. |
| 11 s | Position 3. Then 4 again from 19 s, 3 from 26 s, 2 from 31 s, 3 from 37 s, 2 from 40 s. `hud.events.placeChange` follows. |
| 18 to 20 s | Notification **Backfire: OFF**. |
| 18.55 s | Lap 1 done in 15.55 s: `extras.lap` becomes 2, `extras.lastLapTime` and `extras.bestLapTime` 15.55, `hud.events.lapCompletedAgeSeconds` starts at 0. `hud.lapDelta`, `null` until now (there was no best lap), has a value: about -2 to -3 s in lap 2 (ahead of the best lap), a few tenths positive in lap 3. |
| 30.07 s | Lap 2 done in 11.52 s (the new best): `extras.lap` 3. |
| 42 s | Lap 3 done in 11.93 s. The race is over. |
| 44.2 s | `packet.racePosition` `0`, `extras.position` `null`, `hud.lapDelta` `null`, lap fields reset: back to free roam. |
| 47 s | The car has stopped. |

### `drift` (30 s)

| At | What the data shows |
|---|---|
| 0 s | Standing still; the car starts rolling at once (13 km/h at 1 s). `hud.mode` is `"race"`, `hud.drift` `null`. |
| 4.2 s | First slide. `packet.currentLap` is 64: the score of the event, **not** a time. |
| 5 to 5.5 s | `hud.mode` becomes `"drift"`; `hud.drift` is an object (score 675 at 5.5 s); the `extras` lap times are `null`. Notification **Gearbox: OFF** (5 to 7 s), then **Gearbox mode: Street** (6 to 8 s). |
| 12 s | Score 4175. `hud.drift.best` follows the score while it is a record. |
| 15 s | `extras.position` (the event's standing) goes from 3 to 2, at 19 s to 1. |
| 19 s | Score 10675 (`hud.drift.chip` shows the last gain). |
| 22 to 24 s | Score 11950, steady: the car straightens. |
| 25 s | The event ends: score and best are `0`, `extras.position` is `null`, the car slows to a stop by 30 s. `hud.mode` stays `"drift"` and `hud.drift` stays an object until the next race: at 28 s it is `{score: 0, best: 0, chip: {gain: 5436, ageSeconds: 7.83}}`. A theme tells "event over" by `score` being `0`, see [Drifting now, or over?](data.md#drifting-now-or-over). |

### `pause` (12 s)

| At | What the data shows |
|---|---|
| 0 to 2 s | Pulling away slowly (0, 11, 32 km/h), `hud.mode` `"race"`. |
| 3 s | The game pauses: `hud.paused` is `true`, `packet.isRaceOn` `0`, position, speed and rpm are 0. `hud.visible` is still `true`. |
| 3.5 s | `hud.visible` becomes `false` (the HUD hides itself half a second after a pause). `coop.players[2].paused` turns `true` at about 4 s. |
| 8 s | A loading screen: `extras.gear` is `"R"`, `nav.status` `"waitingForCar"`. |
| 9.5 s | The teammate's pause ends. |
| 9.9 s | Notification **Backfire: OFF**. |
| 10 s | Driving again: `hud.paused` `false`, `hud.visible` `true` (36 km/h at 10.5 s). |

`pause` is the scenario to test **hide and show**: your page must disappear and come back without
leftovers. See also the recipe [show and hide on a pause](recipes.md#show-and-hide-on-a-pause).

## `--screenshot`: one picture to a file

```
forza-telemetry --screenshot shot.png
forza-telemetry --screenshot shot.png --theme ./my-theme --scenario race --at 20
forza-telemetry --screenshot big.png --size 3840x2160
```

- **`--screenshot <file.png>`** draws one frame of your theme and writes it as a PNG **with
  transparency**: where your page is transparent, the picture is transparent (see [looking at the
  picture over a colour](#looking-at-the-picture-over-a-colour)). The file name must end in `.png`
  and its folder must exist.
- **`--theme <theme>`**: the theme, written like the one after `--test-overlay` (installed id, or
  folder path with a `/`). Default: the example theme.
- **`--scenario <name>`** and **`--at <seconds>`**: which part of the fake game, and how many
  seconds into it. The moment used without `--at` is in [the table of the
  scenarios](#the-fake-game-second-by-second).
- **`--size <WIDTHxHEIGHT>`**: the size of the picture in pixels, default `1920x1080`, at most
  `7680x4320`. Your page is laid out at that size, as if the screen had it.
- It opens **no window and needs no display**: it works over SSH, in a container and in a build job.
  It prints one line when done and exits with 0:

  ```
  Wrote shot.png (1920x1080, theme "example", scenario race, at 20.0 s)
  ```
- **The app's own notifications are in the picture** when one is showing at that moment (for
  example `--scenario freeroam --at 3`), drawn on top of your page the way the app draws them over
  every theme (see [Notifications](data.md#notifications-hudnotifications)). A screenshot shows what the game would show.
  They need a graphics device; with none, the picture is your page alone and the command says so on
  the terminal.
- **The same command gives the same picture**, byte for byte, as long as your page draws the same
  thing for the same data (at a moment with a notification showing, the notification's edge pixels
  can differ a little between two machines' graphics drivers). This makes screenshots good for comparing before and after a change. The
  picture is taken once your page has had the data and has stopped repainting.
- **Animations:** a page that never stops repainting (a CSS animation that loops, for example) gets
  one warning, and the picture is a moment of the animation, so it is not reproducible. Use
  `animation-play-state: paused`, or let your theme's animation depend only on the data, if you
  want identical pictures.
- **`--settings <FILE.json>`** starts the page with the settings in that file (a JSON object, as
  saved in `theme-settings/<id>.json`) instead of none, so you can make one picture per state of
  your settings: `forza-telemetry --screenshot a.png --theme ./my-theme --settings accent-red.json`.
  Without it the page starts with **no settings** (your defaults, what a new user sees), whatever
  the user has saved; the real settings file is never read or written by a screenshot. *Why no saved
  settings:* the same command must give the same picture on every machine.
- **The minimap is not in the picture.** There is no way to see the app's minimap without a
  display: a screenshot shows your frame, the notifications and the note below, nothing more, and
  only `--test-overlay` (which needs a desktop) draws the real map. The picture is made from your
  page and the notifications; the app draws the minimap on the overlay, not in the page. When your page placed the minimap, the command prints
  one note, for example `note: the page placed the app's minimap at x 40, y 40, 320 x 220. The
  screenshot has no minimap: the app draws it on the overlay, not the page, so that area shows only
  what the page itself painted there.`, and **the rectangle stays as your page left it**
  (transparent where the page paints nothing there). Look at the placement with `--test-overlay`.
  *Why:* a second map renderer for screenshots would be a second one that can differ; the
  overlay's is the one that counts.
- Like the test mode, it **saves no setting, config or theme data**. It prints your page's console
  messages to the terminal too.

### Looking at the picture over a colour

The PNG is transparent where your page is, and many viewers show that as black, white or a
chessboard. To see how it looks over a game, put it on a colour. With ImageMagick (the command is
`magick`; ImageMagick 6 calls it `convert`):

```
magick shot.png -background '#3a6b4a' -alpha remove -alpha off over-green.png
```

`over-green.png` is the same picture on green, with no transparency left; change the colour as you
like (`'#101418'` is close to a dark road). Without ImageMagick, any web browser does the same:
save this as `over.html` next to `shot.png` and open it.

```html
<body style="margin: 0; background: #3a6b4a"><img src="shot.png"></body>
```

## Data on request in the test mode and in screenshots

A theme that lists roads, points of interest, race lines, a route or a power curve in `data`
([manifest](manifest.md#themejson)) gets them here too, without the game: **the built-in sample by
default**, and `"source": "sample"` in each says so. The sample is a small made-up map (16 road
lines of every type that cross and meet in junctions, nine points of interest,
one race line that is the loop the fake car drives), the fake game's navigation route laid on its
roads, and the fake car's power curve. The fake car **drives along the sample's roads**, so a theme
that draws roads sees them under the car. It is the same on every machine, so a screenshot of your
theme is the same everywhere. What each looks like is shown in [Example
object](data.md#example-object).

**One source per run.** The sample is not only the data on request: without `--real-map` the app's
own minimap in the test mode and the fake car's path use it too, so the car, the minimap and what
your page draws always agree. The sample has no satellite image, no game icons, no terrain (the 3D
view shows flat sea) and no real POIs; its one race line is the loop the car drives. A missing game install does not change that: `--real-map` without the
game falls back **to the sample for all three** (one line in the console says so).

- **`--real-map`** (with `--test-overlay` or `--screenshot`) gives the theme the user's **real game
  data** for `roads`, `pois` and `raceLines` instead (`"source": "game"`; the app must have the game
  installed, and the first read takes a few seconds). Use it to check that a theme copes with the
  size of the real thing: about 1 500 road lines (40 000 points), 5 600 points of interest and 176
  race lines (3.7 MB of text). The fake car then drives a fixed route over the real roads (a loop
  of about 3.9 km of road, off-road and tunnel through the real route graph, with its real heights; the route of the fake
  navigation lies on it) and the app's minimap shows the real map. The power curve stays the fake
  one. **Without a game install the sample is used for everything** (data, minimap, car path),
  decided once at the start with one console line, so `"source"` is `"sample"` and never
  `"none"` in a test run.
- The fake route changes while the scenario plays (see the `freeroam` table), so a theme can watch
  `forza.route` change; `race.route` follows the fake car on the sample race line.
- `--screenshot` sends the kinds before the data frame, so they are all in the picture.
- The shipped theme `example-data` shows all five:
  `forza-telemetry --screenshot map.png --theme example-data --scenario freeroam --at 3`.

*Why the sample by default:* a theme author needs the same picture on every machine and must be
able to work without the game; the real data is big and differs from machine to machine.

## The console: what your page prints, and where

In the test mode and in a screenshot, **everything your page writes to its console** goes to the
terminal (standard error), together with the app's own lines about the theme: script errors,
requests that were blocked, every page load, every reload. Each line from the page starts with
`theme: theme console [level]` and ends with the file and line in brackets:

```
theme: page loaded (status 200)
theme: sent powerCurves (2107 bytes; all due kinds built in 0.1 ms, this one queued in 0.01 ms) at 1796191175547
theme: files changed, reloading
theme: theme console [info] hello from extra.js (extra.js:1)
theme: theme console [warning] a warning (extra.js:2)
theme: theme console [error] an error (extra.js:3)
theme: theme console [error] Uncaught ReferenceError: undefinedFunction is not defined (extra.js:4)
theme: page loaded (status 200)
theme: the theme is not valid: theme.json is not valid: EOF while parsing a value at line 2 column 0; what is shown stays until it is fixed
theme: files changed, starting the theme again
```

`console.log` and `console.info` print as `[info]`, `console.warn` as `[warning]`, `console.error`
and an uncaught exception as `[error]`. The `sent <kind>` lines tell you that data on request was
delivered (they appear after every page load, once per kind). Other lines you can see:

- `helper reports not-found: forza-theme://theme/<path>: no such file`: your page asked for a file
  that is not in the theme.
- `theme blocked <address> (…)`: a request or a navigation your page made was refused, with the
  reason, see [what the page cannot do](api.md#what-the-page-cannot-do-and-why).
- `overlay: theme helper: Chromium's sandbox is on (namespaces)` (or a line that says it is off, and
  why).
- When you start from a terminal inside a minimal desktop or a container, the Chromium helper may
  also print lines that start with a process number and a time, such as `[371114:371159:1202/065935.326585:ERROR:dbus/bus.cc:405] Failed to connect to the bus`. They come from
  Chromium looking for a desktop service that is not there and **can be ignored**.

**Limits of the console.** At most **200 console lines a second** and **50 `blocked` lines a second**
reach the terminal; the rest are dropped without a message, so a page that prints in every frame
does not flood it. A very long line is cut. The same lines go to the app's log in a normal run only
when the environment variable `FORZA_OVERLAY_DEBUG=1` is set; without it a theme's console is not
logged outside the test mode.

## Your settings page in the app

If `theme.json` names a `pages.settings`, the app shows that page in the Overlay tab (Renderer, with the HTML theme chosen), on the Theme
page, in the card **Theme settings** (select your theme first). It is the same Chromium that draws
your overlay page, so what you see is what the browser does, not a mock-up. You can try it without
the game and with either renderer; edit your files, then reload the card by switching to another
Overlay page and back (the page is stopped a moment after the card leaves the screen and started
again).

- **Size:** as wide as the card (the width of the window minus the margins; plan for 240 to 1300 CSS
  px) and **as high as your content**: the card follows the height your page reports, at least 120
  px and at most about 70 % of the window (240 px at least); a taller page scrolls inside the card.
  It starts at 360 px and settles within a moment. Do not give `html` or `body` `height: 100%` or
  `min-height: 100vh`: a page that fills its view cannot say how high its content is, and the card
  then keeps the height it has. Design for the width: flexible grids or a media query (the example
  has two columns of settings from 900 px, one below, and puts its labels above the controls under
  340 px).
- **Works:** mouse (hover, click, double click, drag, wheel), typing including umlauts and Unicode,
  Tab and Shift+Tab inside the page, arrow keys, Ctrl+A / C / X / V, text fields, checkboxes, radio
  buttons, ranges, buttons, `:hover` and `:focus-visible` styles, `forza.settings` with live updates
  to the overlay. The pointer shape you set in CSS is shown.
- **Keyboard:** the page only gets keys after a click inside it, and gives them back on Esc, a click
  outside or when the window loses focus (Esc never reaches your page). While it has the keys the
  app draws an accent ring around it. Give your controls a `:focus-visible` style so keyboard users
  see where they are.
- **Does not work:** drag and drop, input methods (IME, composed characters from a dead key may not
  arrive), the suggestion list of a `<datalist>` (use a `<select>`, buttons with the active one
  marked, radio buttons, or a text field that checks its value; see
  [the list in the settings API](api.md#on-the-settings-page)), tooltips from `title`, JavaScript
  dialogs (`alert`, `confirm`, `prompt`), file choosers (`<input type="file">`), downloads,
  `window.open`, `window.close`, printing, the context menu, fullscreen and pointer lock. All of
  these are silently refused.
- **The wheel** over your page scrolls your page while it can scroll that way (also a scrolling
  element inside it) and the app's own page otherwise: a page that fits, or one that is at its top
  or bottom, does not stop the app's page from scrolling. Nothing to do on your side. To see both
  in a small window, make the page taller than the maximum (a tall `div`) and turn the wheel over
  the card.
- `forza.data` is `null` here. Anything else works as on the overlay page; a network request is
  only allowed when the user ticked *Allow network access* for your theme, and the card says so
  when your page tried.

To check your page without clicking, `--test-overlay` shows the overlay next to the app while you
change a setting in the card: the overlay follows within about a second.

**There is no way to see this page as the app shows it without a display.** `--screenshot` draws the
overlay page only; no flag draws the settings page or the card around it. The card exists only in
the app's window (Overlay tab, Renderer, Theme, with your theme chosen), so for the real look start the
app on a desktop. For layout work without it, the settings page is an ordinary HTML page: open the
file in a normal web browser and resize the window to see how it flows at 240 to 1300 px. Two things
differ there. There is no `forza` object (the app adds it), so nothing can be saved, and a script
that uses `forza` at load stops with a `ReferenceError`. And the browser draws the controls the
app cannot (a `<datalist>`'s suggestions), and a `<select>` list opens there outside the page while
in the app it stays inside the card's picture, so the browser can show more than the app does. Make the
page work without `forza` by asking for it first, as the shipped `example` theme's settings page
does:

```js
if (typeof forza === "undefined") {
  show({});                       // opened in a plain browser: show the defaults, save nothing
} else {
  show(forza.settings.values);    // in the app
  forza.settings.onChange(show);
}
```

## When something goes wrong

Every problem prints one clear line, and nothing is left half-done: no partly written PNG, no
helper process left running.

| Exit code | Meaning |
|---|---|
| `0` | Done. |
| `1` | The job failed: the theme could not be found or is not valid, the Chromium runtime is missing, the picture could not be taken, the file could not be written. The message says which. |
| `2` | The command line is wrong: an unknown option or scenario, a missing or empty value, or options that do not go together. |

Examples of what you get, each run for real:

```
$ forza-telemetry --test-overlay no-such-theme
Cannot start the test mode: no theme with the id "no-such-theme" is installed; to run a folder give its path (./my-theme), or install it with --install-theme
$ forza-telemetry --test-overlay=
--test-overlay: the theme is empty (give an installed theme's id or a theme folder, or leave it out for the example)
$ forza-telemetry --screenshot shot.png --theme=
--theme: the theme is empty (give an installed theme's id or a theme folder)
$ forza-telemetry --test-overlay ./my-theme        # no Chromium runtime installed
Cannot start the test mode: the Chromium runtime is not installed (no complete install in /home/you/.local/share/ForzaTelemetryV3/web-runtime); install it on the Overlay tab, Renderer, System
$ forza-telemetry --scenario nonsense --test-overlay
unknown scenario "nonsense" (one of: all, freeroam, race, drift, pause)
$ forza-telemetry --scenario race
--scenario needs --test-overlay or --screenshot
$ forza-telemetry --screenshot shot.txt
the screenshot file must end in .png (got "shot.txt")
$ forza-telemetry --screenshot shot.png --at -5
--at needs a number of seconds, 0 or more, not "-5"
$ forza-telemetry --screenshot shot.png --size 100
--size needs WIDTHxHEIGHT such as 1920x1080 (1 to 7680 by 1 to 4320), not "100"
$ forza-telemetry --at 5 --test-overlay
--at needs --screenshot
```

Things that do not go together: `--test-overlay` with `--screenshot`; `--at` or `--size` without
`--screenshot`; `--settings` and `--real-map` without `--test-overlay` or `--screenshot`;
`--install-theme` with anything else. More symptoms and fixes are on the [troubleshooting
page](troubleshooting.md).

## Debugging a theme

- **Read the terminal.** In the test mode your `console.log` output and every error of your script
  are there (see [the console](#the-console-what-your-page-prints-and-where)). A theme that shows
  nothing usually has a script error on the first line of output.
- **Print the data.** `console.log(JSON.stringify(forza.data))` in an `onData` callback prints a
  whole object per packet (60 a second, at most 200 lines a second reach the terminal); log only
  when a value changes, or log once after a second.
- **Freeze a moment.** Use `--screenshot --scenario race --at 20` to look at one exact moment over
  and over, and `--settings` to try a state of your settings. The same command gives the same
  picture, so a change in the picture is a change in your theme.
- **See the transparency.** A screenshot keeps the alpha channel: [put it on a
  colour](#looking-at-the-picture-over-a-colour) to see how it looks over the game.
- **Test the odd states.** Run the `pause` scenario for hide and show, the `drift` scenario for the
  drift counter, and read the `null` cases in [the data page](data.md) (`extras.position` is `null`
  in free roam and `hud.lapDelta` without a best lap).
- **Test the real size.** `--size 3840x2160` shows how the page lays out on a 4K screen and
  `--size 1280x720` on a small one.
- **Test with the real map.** `--real-map` loads the real roads, points of interest and race lines
  if the game is installed; it takes a few seconds the first time.

## Environment variables

| Variable | What it does |
|---|---|
| `FORZA_DATA_DIR` | The app's data folder (themes, theme settings, Chromium runtime, caches), instead of the default. Use it for a throw-away folder so tests never touch the real data. |
| `FORZA_WEB_RUNTIME` | A folder that holds the Chromium runtime (`libcef.so` and its files), instead of `<app data>/web-runtime`; taken as it is. |
| `FORZA_WEB_BIN` | The `forza-web` helper program to use, instead of the one next to the app. |
| `FORZA_WEB_FLAGS` | A comma-separated list of Chromium switches that **replaces** the default `disable-gpu`, e.g. `disable-gpu,no-sandbox` to run without the sandbox for a debugging session. |
| `FORZA_OVERLAY_DEBUG` | `1` also logs what a page prints to its console and what was blocked, in a normal run of the app. |

## Good to know

- Test mode and screenshots need the **same Chromium runtime as the overlay** does when it shows a
  theme (and the `forza-web` helper program next to the app). `--test-overlay` checks for both
  **before the window opens**: if either is missing it prints what is missing and exits with 1.
  *Why:* you asked to test a theme, and the normal overlay would quietly show the built-in HUD
  instead (one line in the log), which looks like a theme that does not work. `--screenshot` fails
  with the same kind of message when it starts the helper (exit 1). A runtime folder that is only
  half unpacked counts as not installed, like on the Theme page. If the helper fails later, while
  the test mode is running (it stops three times in a row, say), the overlay does fall back to the
  built-in HUD, as it does in normal use, and prints one line saying why. What happens in that and
  the other cases of a page that breaks is on one page: [When things
  break](troubleshooting.md#when-things-break).
- Test mode still uses the game's **files** if they are found (for the map), and may create its
  caches (the map and the car names) in the app's data folder, the way a normal start does. It
  writes no settings and no profiles.
- The **overlay** in test mode is the real overlay (same window, same drawing), so it needs a
  Wayland or X11 desktop, like the overlay does. For work without a desktop, use `--screenshot`.
- A theme folder is read as it is on disk. The checks that **installing** does (no symbolic links,
  size limit) are not done for a folder run by path; install it (`--install-theme ./my-theme`, see
  [theme folders](manifest.md#installing-a-theme)) to run them.

## How the fake game differs from the real one

Use this list to know what a test cannot tell you.

| In the test | In the real game |
|---|---|
| Packets are made on a timer, exactly 60 a second, without gaps. | Packets come from the game's UDP stream: about 60 a second, but with jitter, bursts and gaps (menus, loading, alt-tab). Do not rely on an even rhythm. |
| One car, the Example Test Coupe, with fixed values (a turbo S1 with 8200 rpm). | Any car: electric cars have `numCylinders` 0 and no boost, cars without forced induction have no boost curve, rpm limits and gear counts differ. |
| User settings are the defaults: km/h, °C, bar, English. | The user may use mph, °F, PSI and German, and has other redline and gearbox settings. Check `units` and `language`. |
| The map is a small sample (`"source": "sample"`, x about -9700 to -7700, z about 6400 to 7400) the car drives on. | The real map is much bigger and the data can be `"none"` without the game's files. |
| Three made-up co-op teammates, always in the room. | `coop.players` is usually empty, and a teammate's position is only fresh for 3 seconds. |
| The hide and show of the overlay follows the scenario (the `pause` part). | The user's Hide HUD key and the focus of the game's window also hide the overlay at any time. |
| `session` numbers come from the scenario only (replayed from its start). | They carry on over the whole session and start over when the user changes the car. |
| The overlay is kept visible even when the game is not in front. | The overlay hides itself when the game is not in front, if the user chose that. |
| Nothing is saved, no key is pressed, nothing is sent to other players. | The app saves settings and presses keys for its automatic gearbox. |
| The data on request is the sample unless `--real-map`. | The real thing, up to 3.7 MB for the race lines. |

## On Windows (experimental)

The flags work in a console on Windows too: `forza-telemetry.exe --help`, `--install-theme`,
`--test-overlay`, `--screenshot` (the app is a window program, so it joins the console it was
started from to print; if you start it from a shortcut there is nothing to print to). The
`--test-overlay` and `--screenshot` flags need the `forza-web.exe` helper next to the app and the
Chromium runtime (the Theme page installs it). Windows support is **untested**: expect rough edges.
The app's developer notes on it are in `docs/features/themes.md`, section "Windows".
