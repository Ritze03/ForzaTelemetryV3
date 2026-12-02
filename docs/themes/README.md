# Writing themes for the in-game overlay

This is the manual for **theme authors**: people who want to change how the in-game overlay
looks. It starts with what a theme is and which page to read next. Everything you need to build,
test and install a theme is in this folder; you do not need the app's source code.

## What a theme is

The app can draw a heads-up display (the **HUD**, also called the **overlay**) on top of the game:
speed, gear, lap times, a minimap and so on. By default it draws its own, the **built-in HUD**.
With the renderer set to **HTML theme** it draws yours instead: a **theme**, which is a folder of
ordinary web files (HTML, CSS, JavaScript, images, fonts). The app loads your page in a
web browser engine (Chromium) that has no window, takes the finished picture, and lays it over
the game. Where your page is transparent, the game shows through. The overlay does not take
mouse clicks or keys, so a theme is something to look at.

Your page gets the game's data from one JavaScript object, **`forza`**: a new **data object**
about 60 times a second while the game runs (speed, rpm, gear, lap times, positions, notifications,
navigation status, co-op players, session statistics), a few big sets of data **on request** (roads,
points of interest, race lines, the shape of the navigation route, the power curve), and a way to
keep your own **settings** and show a **settings page** inside the app. A theme can also ask the
app to draw its own **minimap** at a place on your page.

You can build and check all of it **without the game**: the app has a **test mode** that plays a
fake game and shows your theme live, and a **screenshot** command that writes one picture of your
theme to a file without opening any window.

## What a theme cannot do

- It cannot reach the network unless the user switches that on for the theme, and even then not
  this computer or the local network.
- It cannot read any file except the ones in its own folder.
- It cannot take clicks or keys on the overlay, open windows or dialogs, or play in full screen.
- It cannot get the minimap's picture, the satellite image, the game files' paths or the co-op
  room's codes: the app draws the minimap itself where you say.

The complete list, with the reasons, is in [Limits and performance](limits.md).

## The pages

Read them in this order the first time, then use them as reference.

| Page | What it covers | Read it when |
|---|---|---|
| [Getting started](getting-started.md) | Builds one theme from an empty folder: the overlay page, a settings page, the minimap, one kind of data on request, installing it, using it in the app. | You have never made a theme. |
| [Theme folders and `theme.json`](manifest.md) | The folder layout, every field of `theme.json`, installing, and every reason an install is refused. | You are setting up a theme, or an install failed. |
| [The `forza` script API](api.md) | Everything the page can call: data, data on request, calls, settings, the settings page, the minimap; version history, errors, timing, limits, what is blocked and why. | You write the script. |
| [The data a theme receives](data.md) | Every field of the data object and of the data on request: type, unit, meaning, when it is `null`, update rate, the coordinate system, and a real sample. | You need to know what a value means. |
| [Testing a theme without the game](testing.md) | The test mode, the screenshot command, the fake game second by second, reloading, console output, exit codes, how it differs from the real game. | You want to see or check your theme. |
| [Recipes](recipes.md) | Eleven small, complete themes: speedometer, shift light, lap timer, drift score, hiding while paused, units, notifications, co-op list, minimap frame, settings-driven colour, route ahead; and ideas for free roam. | You want a starting point. |
| [Limits and performance](limits.md) | Sizes, rates and timeouts in one place, what is blocked and why, how to keep a theme light. | Something is refused, or the overlay is slow. |
| [Troubleshooting and questions](troubleshooting.md) | Symptoms and what to do about them, and what happens when a page throws, hangs or loses its helper. | Something does not work. |

## The shortest path

```
mkdir my-theme                                    # add theme.json and index.html (see Getting started)
forza-telemetry --screenshot shot.png --theme ./my-theme    # one picture, no window, no game
forza-telemetry --test-overlay ./my-theme         # live on your screen, fake game, reloads on save
forza-telemetry --install-theme ./my-theme        # install it; then pick it in the app
```

(Instead of the last command you can press **Install theme…** on the Overlay tab, Renderer, Theme
page and pick the folder's `.zip`, or **Install from folder…** and pick the folder itself.)

The command is `forza-telemetry` on Linux and `forza-telemetry.exe` on Windows. Support for HTML
themes on Windows is **experimental**; see [Testing](testing.md#on-windows-experimental).
`forza-telemetry --help` lists every option.

## Words used in these pages

| Term | Meaning |
|---|---|
| **Theme** | A folder with a `theme.json` and the web files of a HUD. Not the colour scheme of the app's own windows. |
| **Overlay page** | The page that draws the HUD (`pages.overlay` in `theme.json`). |
| **Settings page** | An optional second page (`pages.settings`) that the app shows in its Overlay tab so the user can change the theme's settings. |
| **Data object** | The JSON object `forza.data` holds: one per telemetry packet. [Data](data.md). |
| **Data on request** | Roads, points of interest, race lines, the route and the power curve: sent once to a theme whose `theme.json` lists them, not with every packet. |
| **Settings** | A small JSON object of the user's choices that the app saves per theme and keeps current in every page of it. [API](api.md#settings). |
| **Placement** | The rectangle, shape and settings a page gives the app so it can draw its minimap there. [API](api.md#the-minimap). |
| **Test mode** | `--test-overlay`: the app with a fake game and your theme on the overlay. |
| **Chromium runtime** | The browser files themes need. The app downloads them once (about 340 MB) the first time a theme is switched on. |
| **Helper** | `forza-web`, the small program next to the app that runs Chromium for the overlay and for the settings page. |

## Conventions

- **Names** in the data object, the manifest and the API are `camelCase` (`currentEngineRpm`,
  `raceLines`). Text values that name a state are `camelCase` too (`"waitingForCar"`).
- **Missing values are `null`**, never a made-up number. Check for `null` before you calculate.
- **Units** follow the user's choice for the values in `extras` and `session`; the `packet` keeps the
  game's own units (metres per second, watts, degrees Fahrenheit, PSI).
- **Coordinates** are the game's world metres: `x` east, `z` north, `y` up.
- **API version**: this manual describes version **1.3** (`forza.version`). A theme written for an
  older version keeps working; new versions only add.
