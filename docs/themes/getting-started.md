# Getting started: your first theme

This page builds one complete theme from an empty folder, a **trip computer** that shows speed,
gear and the car's peak power, in five small steps, and then installs it and uses it in the app.
Every file on this page was run exactly as written. When you have worked through it you know the
whole workflow; the other pages are the reference for each part.

You need a terminal and the app (`forza-telemetry`). You do **not** need the game, Node.js or any
build tool: a theme is plain HTML, CSS and JavaScript, and the app plays a fake game for you.

## Before you start: the Chromium runtime

Themes are drawn by Chromium, the engine of the Chrome browser. The app does not contain it,
because most people never use themes. It is a one-time download of about 340 MB (about 320 MB on
disk) into the app's data folder, and you start it from the app:

1. Open the app, go to the **Overlay** tab and pick **Renderer** in the selector at the top.
2. Click the **HTML theme** choice. The download starts; the **System** page shows it and, when it
   ends, says *The Chromium runtime is installed.* (The built-in HUD keeps working while the
   download runs.)

Without the runtime, `--screenshot` and `--test-overlay` stop with
`the Chromium runtime is not installed` and exit code 1. The helper program `forza-web` ships next
to the app; there is nothing to download for it.

The runtime can only be downloaded from the app's window. On a machine that has no desktop (a server, a
container, a build job) or where you built the app from source, point the environment variables at
what you have instead: `FORZA_WEB_RUNTIME` at a folder that holds the runtime's files, `FORZA_WEB_BIN`
at the `forza-web` helper, and `FORZA_DATA_DIR` at a data folder of your own. They are listed in
[the environment variables](testing.md#environment-variables).

## Step 1: the smallest useful theme

Make a folder `trip` with these four files.

`theme.json` says what the theme is and which page draws the overlay:

```json
{
  "id": "trip",
  "name": "Trip computer",
  "version": "1.0",
  "author": "Your name",
  "pages": { "overlay": "index.html" },
  "data": []
}
```

`index.html` is the overlay page. It only holds the elements; the look is in `style.css` and the
behaviour in `trip.js`:

```html
<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Trip computer</title>
  <link rel="stylesheet" href="style.css">
</head>
<body>
  <main class="panel">
    <div class="cell"><span id="speed" class="big">0</span><span id="unit" class="label">km/h</span></div>
    <div class="cell"><span id="gear" class="big">N</span><span class="label">gear</span></div>
  </main>
  <script src="trip.js"></script>
</body>
</html>
```

`style.css`. **The page background must stay transparent**: the game is visible wherever your page
paints nothing.

```css
/* The page background must stay transparent: the game shows through everywhere the page paints nothing. */
html, body {
  margin: 0;
  background: transparent;
  font-family: sans-serif;
  color: #ffffff;
}

.panel {
  position: absolute;
  left: 40px;
  bottom: 40px;
  display: flex;
  gap: 24px;
  padding: 12px 24px;
  background: rgba(16, 18, 24, 0.75);
  border-radius: 12px;
}

.cell {
  display: flex;
  flex-direction: column;
  align-items: center;
  min-width: 90px;
}

.big {
  font-size: 36px;
  font-weight: bold;
  font-variant-numeric: tabular-nums;
}

.label {
  font-size: 13px;
  color: #a0a8b8;
}
```

`trip.js` reads the data object. Every field can be `null` or missing (menus, a game that has not
sent anything yet), so every read has a fallback:

```js
// Draw one data object. Every field can be null or missing (menus, a game that has not sent
// anything yet), so each read has a fallback.
function render(d) {
  document.getElementById("speed").textContent = Math.round(d?.extras?.speed ?? 0);
  document.getElementById("unit").textContent = d?.units?.speed ?? "km/h";
  document.getElementById("gear").textContent = d?.extras?.gear ?? "N";
}

render(forza.data);   // the latest object, or null before the first one: draws the fallbacks
forza.onData(render); // and every new one, about 60 times a second
```

Take one picture of it, with no window and no game:

```
$ forza-telemetry --screenshot shot.png --theme ./trip
Wrote shot.png (1920x1080, theme "trip", scenario all, at 50.0 s)
```

`shot.png` is a PNG with transparency: your panel on a transparent picture, the size of a
1920 x 1080 screen. Some image viewers show the transparent part as black or as a chessboard. The
command also prints a few lines about the helper to the terminal (`theme: page loaded (status
200)` and what your page wrote to its console); the line starting with `Wrote` is the result.
Which moment of the fake game is in the picture is chosen with `--scenario` and `--at`, see
[Testing](testing.md).

## Step 2: see it live and edit it

```
forza-telemetry --test-overlay ./trip
```

The app opens as usual and shows your theme on the **overlay** (a transparent window on top of
everything that lets clicks through) with the fake game's data: speed and gear changing. The
terminal stays open and prints what your page writes to its console.

Now change something, for example the `36px` of `.big` in `style.css`, and save. About a second
later the page reloads by itself:

```
theme: files changed, reloading
theme: page loaded (status 200)
```

Add `console.log("data", forza.data);` to the end of `trip.js` to see the whole data object in
the terminal, or `console.log(Object.keys(forza.data));` for just its top-level names. If you
break `theme.json`, the app says so and keeps showing the last working version until you fix it:

```
theme: the theme is not valid: theme.json is not valid: EOF while parsing a value at line 2 column 0; what is shown stays until it is fixed
```

Stop the test mode by closing the window or pressing Ctrl+C. Nothing was saved: the test mode
writes no setting, profile or theme data.

Every field the data object can hold is in [the data page](data.md). The fake game is the same on
every run; its parts are described second by second in [Testing](testing.md#the-fake-game-second-by-second).

## Step 3: settings and a settings page

A theme can keep **settings**: the user's choices, such as a colour. The app saves them for you,
per theme, and keeps every page of the theme up to date, live. To let the user change them
inside the app, the theme gets a second page, the **settings page**.

Change `theme.json`: add `"settings": "settings.html"` to `pages`, and bump the version.

```json
{
  "id": "trip",
  "name": "Trip computer",
  "version": "1.1",
  "author": "Your name",
  "pages": { "overlay": "index.html", "settings": "settings.html" },
  "data": []
}
```

In `index.html`, give the gear cell an id so the script can hide it:

```html
    <div class="cell" id="gear-cell"><span id="gear" class="big">N</span><span class="label">gear</span></div>
```

In `style.css`, let the big numbers use an `--accent` colour (with a default), and add a class that
hides a cell. Change the `.big` rule's last line and add the last rule:

```css
.big {
  font-size: 36px;
  font-weight: bold;
  font-variant-numeric: tabular-nums;
  color: var(--accent, #ffffff); /* the "accent" setting, set by trip.js */
}

.cell.hidden {
  display: none;
}
```

`trip.js` now applies the settings. **The saved settings hold only what the user changed, so the
defaults live in your page**:

```js
function render(d) {
  document.getElementById("speed").textContent = Math.round(d?.extras?.speed ?? 0);
  document.getElementById("unit").textContent = d?.units?.speed ?? "km/h";
  document.getElementById("gear").textContent = d?.extras?.gear ?? "N";
}

// The saved settings hold only what the user changed, so the defaults live here.
function applySettings(values) {
  document.documentElement.style.setProperty("--accent", values.accent ?? "#ffffff");
  document.getElementById("gear-cell").classList.toggle("hidden", values.showGear === false);
}

applySettings(forza.settings.values);   // already filled when this script runs: no flash of the default
forza.settings.onChange(applySettings); // called after every change, from the settings page or by hand

render(forza.data);
forza.onData(render);
```

`forza.settings.values` is already filled when your first script runs, so the first picture has the
right colour. `forza.settings.onChange` runs after every change, whoever made it.

`settings.html` is a normal page that reads and writes the same settings with
`forza.settings.set`. It has two rules of its own: it paints its own background, because the app
shows it inside its dark window, and it uses plain buttons for the colours as the quick way (a colour
picker, `<input type="color">`, works too). The
[API page](api.md#on-the-settings-page) lists what does and does not work on this page.

```html
<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Trip computer settings</title>
  <style>
    /* The app shows this page in its own dark window, so the page paints its own background. */
    html, body { margin: 0; background: #191c1f; color: #e7e9ec; font: 14px sans-serif; }
    main { padding: 14px 20px; }
    .swatches { display: flex; flex-wrap: wrap; gap: 8px; margin: 8px 0 12px; }
    .swatches button { width: 32px; height: 32px; border: 2px solid #34393f; border-radius: 50%; cursor: pointer; }
    .swatches button[aria-pressed="true"] { border-color: #ffffff; }
    label { display: block; margin: 10px 0; }
    :focus-visible { outline: 2px solid #5b8bf0; outline-offset: 2px; }
  </style>
</head>
<body>
  <main>
    <div>Number colour</div>
    <div class="swatches" id="swatches"></div>
    <label><input id="showGear" type="checkbox"> Show the gear</label>
    <button id="reset" type="button">Reset to defaults</button>
  </main>
  <script>
    const COLOURS = ["#ffffff", "#5b8bf0", "#4cc9d8", "#3fc380", "#f5c542", "#f08c3c", "#e5534b", "#c678dd"];
    const swatches = document.getElementById("swatches");
    const showGear = document.getElementById("showGear");

    // The colours are plain buttons: one click, no popup (an <input type="color"> works too).
    for (const colour of COLOURS) {
      const b = document.createElement("button");
      b.type = "button";
      b.style.background = colour;
      b.dataset.colour = colour;
      b.setAttribute("aria-label", colour);
      b.addEventListener("click", () => forza.settings.set("accent", colour));
      swatches.appendChild(b);
    }
    showGear.addEventListener("change", () => forza.settings.set("showGear", showGear.checked));
    document.getElementById("reset").addEventListener("click", () => forza.settings.reset());

    function show(values) {
      const accent = values.accent ?? "#ffffff";
      for (const b of swatches.children) b.setAttribute("aria-pressed", String(b.dataset.colour === accent));
      showGear.checked = values.showGear !== false;
    }
    show(forza.settings.values);
    forza.settings.onChange(show);
  </script>
</body>
</html>
```

Try your settings without touching the saved ones, with a settings file of your own (a JSON object,
the same shape as the saved file):

```json
{ "accent": "#f5c542", "showGear": false }
```

```
forza-telemetry --screenshot shot.png --theme ./trip --settings yellow.json
```

The speed is yellow and the gear cell is gone. In the test mode, `--settings yellow.json` does the
same live, and editing the file while the overlay runs changes the overlay within a second.
Without `--settings`, a screenshot starts with no settings (your defaults), so the same command
gives the same picture on every machine.

The settings page itself is shown in the app: see [Use it in the app](#use-it-in-the-app) below.
There is no way to see it as the app shows it without a display (a screenshot draws the overlay
page only); [Testing](testing.md#your-settings-page-in-the-app) says what you can do instead.

## Step 4: the minimap

The app has its own minimap (the satellite image, roads, points of interest, the navigation
route, co-op players). A theme does not get its picture; it **asks the app to draw it** at a
place on the page. The easiest way is to keep the map on an element, so its position and rounded
corners come from your CSS.

In `index.html`, add an element before `<main>`:

```html
  <div id="map"></div>
```

In `style.css`, say where it is. It has no background of its own, only a frame:

```css
/* Where the app draws its minimap: the element has no background of its own, only a frame. */
#map {
  position: absolute;
  left: 40px;
  top: 40px;
  width: 300px;
  height: 200px;
  box-sizing: border-box;
  border: 4px solid rgba(255, 255, 255, 0.6);
  border-radius: 24px;
}
```

In `trip.js`, add this before the last two lines:

```js
// The app's minimap, drawn under the page where #map is (its position and its rounded corners
// are read from the element). The map's own settings: flat view, 300 m from the car to the edge.
forza.minimap.follow(document.getElementById("map"), {
  layer: "below",
  settings: { view: "flat", zoom: 300 },
});
```

`layer: "below"` puts the map under your page, so the frame above it tints the map's edge. Everything
you leave out of `settings` is the user's own minimap setting.

**The screenshot has no minimap**: the picture is made from your page alone, so the command
prints a note and the rectangle stays as your page left it (here: only the frame):

```
note: the page placed the app's minimap at x 40, y 40, 300 x 200. The screenshot has no minimap: the app draws it on the overlay, not the page, so that area shows only what the page itself painted there.
```

The test mode draws the app's map with fake data: the car drives along the roads of a small built-in
sample map (no satellite image), with a navigation route and three co-op players. Start it with
`--real-map` to get the real island and its roads instead (the game must be installed; without it
the sample is used). See [the minimap API](api.md#the-minimap).
Without a display there is no way to see the app's minimap: a screenshot shows your frame and the
note above, nothing more.

## Step 5: one kind of data on request

The data object has what changes with every packet. Big or rarely changing data (the roads, points
of interest, race lines, the shape of the navigation route, the power curve of the car) is **not**
in it. A theme **asks** for what it wants in `theme.json`, gets each kind **once** after the page
has loaded, and again only when it changed. Here the theme asks for the power curve and shows the
highest power in it.

`theme.json`: add `"powerCurves"` to `data` (and bump the version):

```json
{
  "id": "trip",
  "name": "Trip computer",
  "version": "1.2",
  "author": "Your name",
  "pages": { "overlay": "index.html", "settings": "settings.html" },
  "data": ["powerCurves"]
}
```

In `index.html`, add a cell after the gear cell:

```html
    <div class="cell"><span id="peak" class="big">-</span><span class="label">peak PS</span></div>
```

In `trip.js`, add this before the last two lines:

```js
// Data on request: the app measured this car's power at full throttle and sends the curve once
// (and again when it grows or the car changes), not with every data object. It is null until it
// has arrived, and for ever when theme.json does not list "powerCurves".
function showPeak(curve) {
  const peak = curve && curve.power.length ? Math.max(...curve.power) : null;
  document.getElementById("peak").textContent = peak === null ? "-" : Math.round(peak);
}
showPeak(forza.powerCurves);
forza.onRequested("powerCurves", showPeak);
```

A kind the manifest does not list is `null` for ever, so a typo in `theme.json` shows up as a
read-out that never fills. In the test mode and in screenshots every kind is a small built-in
**sample** (`"source": "sample"`), the same on every machine; `--real-map` gives the user's real
game data instead. What each kind holds is in [the data page](data.md#data-on-request).

The finished `trip.js`, as the whole file:

```js
function render(d) {
  document.getElementById("speed").textContent = Math.round(d?.extras?.speed ?? 0);
  document.getElementById("unit").textContent = d?.units?.speed ?? "km/h";
  document.getElementById("gear").textContent = d?.extras?.gear ?? "N";
}

// The saved settings hold only what the user changed, so the defaults live here.
function applySettings(values) {
  document.documentElement.style.setProperty("--accent", values.accent ?? "#ffffff");
  document.getElementById("gear-cell").classList.toggle("hidden", values.showGear === false);
}

applySettings(forza.settings.values);   // already filled when this script runs: no flash of the default
forza.settings.onChange(applySettings); // called after every change, from the settings page or by hand

// The app's minimap, drawn under the page where #map is (its position and its rounded corners
// are read from the element). The map's own settings: flat view, 300 m from the car to the edge.
forza.minimap.follow(document.getElementById("map"), {
  layer: "below",
  settings: { view: "flat", zoom: 300 },
});

// Data on request: the app measured this car's power at full throttle and sends the curve once
// (and again when it grows or the car changes), not with every data object. It is null until it
// has arrived, and for ever when theme.json does not list "powerCurves".
function showPeak(curve) {
  const peak = curve && curve.power.length ? Math.max(...curve.power) : null;
  document.getElementById("peak").textContent = peak === null ? "-" : Math.round(peak);
}
showPeak(forza.powerCurves);
forza.onRequested("powerCurves", showPeak);

render(forza.data);
forza.onData(render);
```

Take the picture again:

```
forza-telemetry --screenshot shot.png --theme ./trip
```

## Install it

The test mode runs a folder as it is. To use the theme in the game, install it: the app checks it
and copies it into its themes folder. In the app, press **Install from folder…** on the Overlay tab
(Renderer, Theme page) and pick the folder (**Install theme…** picks a `.zip` of it); the card says
`Installed: <name> <version>` and the theme is selected. Or from a terminal:

```
$ forza-telemetry --install-theme ./trip
Installed theme "trip" in /home/you/.local/share/ForzaTelemetryV3/themes/trip
```

Installing again replaces the installed copy (`Updated theme "trip" in ...`, in the app `Updated: …`); the saved
settings are kept in a place of their own and are never touched. A `.zip` of the folder works the
same way (`theme.json` at its top or inside one top-level folder). If the theme is refused, the
message names the file or field at fault and the old install stays; every case is listed in
[Theme folders](manifest.md#when-an-install-is-refused). You can also copy the folder into the
themes folder by hand, also into a subfolder of it (the app's **Open themes folder** button opens it).

## Use it in the app

Go to the **Overlay** tab and pick **Renderer** in the selector at the top. At the top of that page
are two large choices, **Built-in HUD** and **HTML theme**; the one in use is marked *In use*, and a
click on the other switches to it. While a theme is in use, none of the built-in HUD's modules is
drawn, except the minimap a theme asks for, and the app shows only the pages that belong to the
theme: **Theme** and **System**. They are:

- **Theme** page, **Theme**: a list of the installed themes with name, version and author. Pick yours. A theme whose
  `theme.json` is not valid is greyed out and its error is shown. **Refresh** reads the list again.
  Directly below the list is the per-theme network switch, next.
- **Allow network access** (Theme page): off by default. While it is off, the theme can only load its own
  files. When it is on, the theme can reach the internet and sees your game data, including co-op
  player names. It never reaches this computer or the local network. Changing the switch restarts
  the theme. A theme is somebody else's JavaScript, so this is the user's decision for each theme;
  the details are in [Limits and performance](limits.md#what-is-blocked-and-why).
- **Theme settings** (Theme page): your settings page (when the theme has one), drawn inside the app. Click it to
  use mouse and keyboard with it; Esc or a click outside gives the keys back to the app. A change is
  saved and reaches the running overlay at once. It works without the game.
- **System** page, **Chromium runtime**: the download, its state, and **Remove runtime**.
- **Test mode** (Theme page, the card right of the theme list): a scenario list and **Start test mode**, which starts a second window of the app
  with the fake game, the same as `--test-overlay <id>` (a theme chosen by id is not reloaded when
  its files change; run the folder from a terminal for that).

The overlay itself shows the theme **while the game is driving** (and, if the user chose that
setting, while the game is the focused window). The app starts the theme when the game sends data;
until then the page says *The theme starts when the game sends data.* If anything goes wrong (the
page does not load, the helper keeps stopping), the built-in HUD is drawn instead and the page
says why.

## Where next

- [Recipes](recipes.md): small complete themes to start from.
- [The data page](data.md): every field, with units and when it is `null`.
- [The API page](api.md): everything on `forza`, including errors and limits.
- [Troubleshooting](troubleshooting.md) when something does not look right.
- The three themes the app ships: `example` (live values, five settings and a settings page),
  `example-minimap` (a frame around the minimap) and `example-data` (a map and a power curve drawn on
  canvases). Run them by id: `forza-telemetry --test-overlay example`. To read their files, look in
  the themes folder of your own machine, `<app data>/themes/<id>/` (for example
  `~/.local/share/ForzaTelemetryV3/themes/example/` on Linux); the app puts them there when you open
  the Overlay tab's Renderer, Theme page and no theme is installed yet. If you had installed a theme of your own
  before that, they are not there (see [the shipped themes](manifest.md#the-shipped-themes)), and the
  source repository has them under `assets/themes/`.
