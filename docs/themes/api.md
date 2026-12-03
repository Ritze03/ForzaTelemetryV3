# The `forza` script API

This page covers everything a theme page can call: the global object **`forza`**, with its data,
the data on request, calls to the app, the theme's settings and settings page, and the minimap,
and then the errors you can get, the timing, the limits, and what a page cannot do and why. The
data's fields are on [the data page](data.md); how to run a theme is on [the testing page](testing.md).

Every page of a theme gets one global object, **`forza`**, before any of its own scripts run.
API version: **1.3** (`forza.version`). A **Promise** below is the browser's ordinary Promise:
use `.then` or `await`, and `.catch` for a refused call.

```
forza.version                         "1.3"
forza.data                            the latest data object (null before the first)
forza.onData(callback)                called for each new data object; returns unsubscribe()
forza.roads  forza.pois  forza.raceLines  forza.route  forza.powerCurves
                                      data on request (theme.json "data"); null until it arrived
forza.onRequested(kind, callback)     called for each delivery of a kind; returns unsubscribe()
forza.call(name, payload)             send a message to the app; a Promise of the answer
forza.minimap.set(placement)          put the app's minimap on your page; a Promise
forza.minimap.clear()                 take it away; a Promise
forza.minimap.follow(element, opts)   keep it on a page element; returns stop()
forza.settings.values                 the theme's saved settings (a frozen object)
forza.settings.set(name, value)       save a setting (or an object of them); a Promise
forza.settings.remove(name)           delete a setting (or a list of them); a Promise
forza.settings.reset()                delete all of them; a Promise
forza.settings.onChange(callback)     called after every change; returns unsubscribe()
```

`forza` is frozen: it cannot be replaced or extended (`window.forza = …` does nothing), and
nothing else the app uses is reachable from the page.

## Version history

The version only grows by **adding**; a theme written for an older version works unchanged on a
newer app. To use a member that is newer than the oldest app you want to support, check
`forza.version` (a text such as `"1.3"`) or the member itself (`forza.settings` is `undefined`
before 1.2).

| Version | Added |
|---|---|
| 1.0 | `forza.version`, `forza.data`, `forza.onData`, `forza.call`. |
| 1.1 | `forza.minimap` (`set`, `clear`, `follow`): the app draws its minimap where the page says. |
| 1.2 | `forza.settings` (`values`, `set`, `remove`, `reset`, `onChange`) and the theme's settings page (`pages.settings`). |
| 1.3 | Data on request: `theme.json` `"data"`, `forza.roads`, `forza.pois`, `forza.raceLines`, `forza.route`, `forza.powerCurves` and `forza.onRequested`; and the data object's fields `race`, `nav.routeRev` and `nav.progress`. |

The data object has its own version, `v` (currently `1`), which changes only when something that
exists changes in a way that could break a theme; new fields do not change it.

## `forza.data` and `forza.onData`

`forza.data` is the object of [the data a theme receives](data.md), about 60 times a second while
the game runs. `forza.onData(callback)` calls `callback(data)` for every new object from now on
(not for the current one: read `forza.data` first) and returns a function that stops it. A
callback that throws is reported in the console and does not stop the others. A page that was
loaded after data had arrived (or was reloaded) starts with `forza.data` already set.

```js
function render(d) { speed.textContent = Math.round(d?.extras?.speed ?? 0); }
render(forza.data);
forza.onData(render);
```

## Data on request

Big or rarely changing data is not in `forza.data`. A theme lists what it wants in
[`theme.json`](manifest.md#themejson) (`"data": ["roads", "route"]`) and gets each kind **once**
after the page has loaded, and again **only when its content changed** (a new route, the game
data read again, a longer power curve). After the page reloads it gets everything again, once.
What each kind holds is in [Data on request](data.md#data-on-request).

- **`forza.roads`, `forza.pois`, `forza.raceLines`, `forza.route`, `forza.powerCurves`**: the
  latest delivery of that kind (a frozen object), or `null` until it arrived. A kind that the
  manifest does not list stays `null` **for ever**: the app does not send it, and no call
  returns it.
- **`forza.onRequested(kind, callback)`**: calls `callback(value)` for every delivery from now
  on (not for the current one: read `forza.<kind>` first) and returns a function that stops it.
  `kind` must be one of the five names, else it throws a `TypeError`. A callback that throws is
  reported in the console and does not stop the others.
- Do not expect a delivery with every frame: keep what you got and draw from it. Draw again when
  a kind arrives, because the kinds arrive some time after the first `forza.data` and in no fixed
  order.
- Use `forza.data.nav.routeRev` and `forza.data.nav.progress` to draw how far the car is along
  `forza.route`, and `forza.data.race.route` to know which of `forza.raceLines.items` the car is
  in.

```js
const canvas = document.querySelector("canvas"), ctx = canvas.getContext("2d");
function draw(d) {
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  if (!forza.route?.points || !d) return;
  ctx.beginPath();
  const p = forza.route.points;                  // [x0, z0, x1, z1, ...] in metres
  for (let i = 0; i < p.length; i += 2) {
    const x = canvas.width / 2 + (p[i] - d.packet.positionX) * 0.25;   // the car in the middle
    const y = canvas.height / 2 - (p[i + 1] - d.packet.positionZ) * 0.25;
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  }
  ctx.strokeStyle = "#ff4fd8"; ctx.lineWidth = 4; ctx.stroke();
}
forza.onData(draw);                              // 60 times a second
forza.onRequested("route", () => draw(forza.data));
```

The shipped theme `example-data` (`forza-telemetry --test-overlay example-data`) draws a map with
the roads, points of interest, race lines and route, and the power curve, from all five kinds.

## `forza.call(name, payload)`

Sends `{name, payload}` to the app and returns a Promise of the app's answer. The Promise is
**rejected** when the app answers with an error, when there is no answer within 30 seconds, when
the message is over 256 KiB, when the payload is nested more than **126 levels** deep (rejected
at once with `the message could not be read: nested too deep (at most 126 levels)`), or when
`name` is not a non-empty text. At most **500 calls a
second** get through; the rest are rejected at once with `rate limited: too many forza.call
messages`. Calls with the names `minimap.set` and `minimap.clear` are the minimap's, and
`settings.set`, `settings.remove` and `settings.reset` are the settings' (both below; use the
`forza.minimap` and `forza.settings` functions, which check what you pass before it is sent);
**any other name is answered with the error `unknown call`**. Add `.catch(() => {})` to a call
whose answer you do not use, or its rejection is printed in the console.

## Settings

A theme can keep **its own settings**: one JSON object the user's choices live in (an accent
colour, a switch, a size). The app saves it for you, per theme, in its own file; it is **the same
object for every page of the theme** (the overlay page and the theme's settings page, see
[manifest](manifest.md) `pages.settings`), and the app keeps every page current, live.

```js
forza.settings.values                 // { accent: "#ff8800", showGear: false }; {} when nothing is saved
forza.settings.values.accent ?? "#ffffff"   // your own default for a setting that is not there
```

- **`forza.settings.values`** is the current object, **frozen**, and replaced as a whole on every
  change (do not keep a reference and expect it to change; read `forza.settings.values` again).
  It holds what the user saved and **nothing else**: **defaults belong in your page** (`?? 13`),
  so a theme update that adds a setting needs no migration, and `reset()` simply deletes the
  names. It is already filled when your first script runs, so the first paint can use it (a page
  that sets its colour in a script at the top of `<body>` never shows the default for a frame).
- **`forza.settings.set(name, value)`** saves one setting; **`set({ a: 1, b: 2 })`** saves
  several in one step. `value` is anything JSON can hold (text, number, `true` / `false`, `null`,
  an array, an object). It is **merged** into the saved object (other names stay). The Promise
  resolves with **`{ changed: [names] }`** (names whose value really changed; setting what is
  already there changes nothing and resolves with `{ changed: [] }`), **after `forza.settings.values`
  has been updated** in your page, so `await forza.settings.set("n", 5)` followed by
  `forza.settings.values.n` reads 5. It is rejected with an `Error` when the app refuses the value
  (the limits below), and with a `TypeError` when the arguments are wrong (not a name and a
  value, an array, `undefined`, a function: JSON cannot hold those; use `remove` to delete).
- **`forza.settings.remove(name)`** / **`remove(["a", "b"])`** deletes settings; the same
  Promise. **`forza.settings.reset()`** deletes all of them (your defaults apply again).
- **`forza.settings.onChange(callback)`** calls `callback(values, changed)` after every change,
  whoever made it: this page, another page of the theme, or the file edited by hand, with
  `values` the new object and `changed` the list of names that changed (set, changed or
  removed). It is **not** called for the values the page started with (read `forza.settings.values`
  once for those) and **not** when an update changes nothing. It returns a function that stops
  it. A callback that throws is reported in the console and does not stop the others.

```js
function apply(values) {
  document.documentElement.style.setProperty("--accent", values.accent ?? "#ffffff");
}
apply(forza.settings.values);          // the first paint
forza.settings.onChange(apply);        // and every change after
```

**Setting a slider or a colour many times is fine**: calls are cheap, the app keeps only the
newest value and writes the file a few times a second at most (see [Limits](#limits-and-errors)).
Do not call `set` for something that is not the user's choice (a counter that changes with the
game: that is what `forza.data` is for).

### On the settings page

The page named by `pages.settings` is shown inside the app (Overlay tab, Theme page, the card
**Theme settings**); see [Your settings page in the app](testing.md#your-settings-page-in-the-app)
for what works there. There is no way to see it as the app shows it without a display; the same
section says what to do for layout work. It gets the same `forza` object with these differences:
`forza.minimap.*` is refused, and **`forza.data` is `null` and `onData` is never called** (the page is a form; show your own
sample values if you want a preview).

**Size and layout of the page.** The page is as wide as the card in the app: anything from 240 CSS px
to a very wide window (1200 px and more is common), so design it responsively: a media query or a
flexible grid, for example one column of setting rows below about 900 px and two columns above, with
the label and its control kept together in a row (the example theme does this). **The card follows
your page's height**: it is as high as your content, at least 120 px and at most about 70 % of the
window (never less than 240 px); beyond that the page scrolls inside the card. So:

* let the page be as high as its content. Do not give `html` or `body` a `height` or `min-height` of
  100 % or `100vh`: a page that fills its view says "as high as the view", which the card cannot tell
  from "exactly fits", and it then keeps the height it has (it never grows from it). Your page's
  background still fills the card: set it on `html` or `body` (it paints the whole view);
* a page whose content gets taller when its view does (`min-height: calc(100vh + 10px)`) is followed
  a few steps and then left alone; do not do that;
* the card height can depend on the width (a grid that wraps gets taller), not the other way round;
* **the wheel:** a turn over your page scrolls your page when it can scroll that way; when it cannot
  (the page does not scroll, or is at its top or bottom) the turn scrolls the app's own page, so a
  settings page that fits needs no care. A scrolling element inside your page (`overflow: auto`,
  a `<textarea>`) works the same way: it takes the turns until it is at its end.

**Drop-down lists and pickers.** The page is drawn into a picture by a Chromium that has no window,
and the app lays the lists of `<select>`, the colour chooser of `<input type="color">` and the date
picker over that picture, so they work. Two limits: the list can **never leave the picture of the
card**, so on a short card it is shortened or opens upwards instead of hanging out over the window
(keep a `<select>` away from a page that is only a line or two high, or use buttons), and the
keyboard only reaches the page after a click in it (Esc gives the keys back and also closes an open
list).

**Controls that do not work on this page.** Everything else the browser would open **outside the
page** is never shown, and the click does nothing:

| Do not use | Use instead |
|---|---|
| `<datalist>` (the suggestion list of a text field; the field itself works) | a `<select>`, radio buttons, or a row of buttons |
| `<input type="file">`, drag and drop | a text field for a name or path; there is no way to pick a file |
| `alert`, `confirm`, `prompt`, `window.open`, `window.print`, downloads | text on the page itself |
| the `title` tooltip, the context menu | a visible hint line under the control |

Text fields, checkboxes, radio buttons, ranges, buttons and plain number fields all work, and so do
`:hover` and `:focus-visible` styles. The example theme follows this list. Details and the rest of
what works: [Your settings page in the app](testing.md#your-settings-page-in-the-app).

### Where the settings live

`<app data>/theme-settings/<theme id>.json`, **one file per theme, written by the app and
readable by anyone**. The user can edit it by hand or copy it between machines; **a running
overlay follows the edit within about a second**, with no restart. The file is **not** part of
the theme, so installing, updating or reinstalling a theme never touches it, and it is **not**
part of the app's `config.json`, a profile or a preset. The page reaches **only its own
theme's** settings: nothing in the API takes a theme name, and a `theme` member in a call is an
error. Uninstalling a theme does not delete its file (the user may install it again).

A file that is not valid (a hand edit gone wrong) is read as empty and **kept aside** as
`<theme id>.json.broken-<seconds>` before the app saves over it, so nothing the user wrote is lost;
the app keeps the **newest three** of these per theme and deletes older ones. A `.tmp-<number>`
file next to the settings is a save that was cut short (the app was killed); the app removes it
the next time it loads that theme's settings.

### Limits and errors

The app checks every call; the page is someone else's JavaScript. Nothing is changed when a call
is refused, and the Promise rejects with the message.

| Limit | Value |
|---|---|
| the whole object, as JSON without spaces | 256 KiB (also the size of one `forza.call`, so a single `set` can use it all) |
| names (top-level keys) | 512 |
| one name | 128 bytes, not empty, no control characters, and not `__proto__` |
| nesting inside one value | 32 levels of arrays and objects |
| a call, as sent | 256 KiB and 126 levels (`forza.call`'s own limits, checked first) |

A name is only a name: `../x`, `a/b` or `C:\x` are stored as that text and **never become a
path**. `constructor`, `toString` and the like are ordinary names, and a setting can never change
what `Object.prototype` or `forza.settings.values` inherit. The messages say what is wrong, for
example `too many settings: 602 (at most 512)`, `the value of "deep" is nested deeper than 32
levels`, `"__proto__" is not allowed as a setting's name`, `settings.set: unknown member "theme"
(allowed: values)`.

### Several changes at once, and the order

Changes from one page arrive in order, and the app's answer to a `set` comes after every earlier
one. A change from two places in the same second (two pages, or a page and a hand edit) is
merged **by name**: a name changed in one place and not the other keeps both changes; the same
name changed in both ends with the later write. Updates are delivered newest-wins: a page that
is busy sees the newest object, not every step in between (`changed` of that one call lists
everything that differs from what the page had before).

### In the test mode

`forza-telemetry --test-overlay ./my-theme` shows your theme with a **real settings store that is
read-only**: the saved file of that theme is read and followed (edit it, the page follows within
a second), and `set` / `remove` / `reset` from your page work **in memory for that run** and
reach every page of the run, but **nothing is written to the file**, so trying a theme never
changes what the user saved. Start it with a settings file of your own to try values without
touching the saved ones:

```
forza-telemetry --test-overlay ./my-theme --settings try.json
```

`--settings FILE.json` replaces the saved file for the run (it must exist and be a JSON object);
it is read and followed like the saved one and never written. See [testing](testing.md).

### In a screenshot

`--screenshot` starts from **no settings** (your defaults, as a new user sees them) unless you
pass `--settings FILE.json`; changes your page makes live in memory and the file is never
written. `--settings` is the way to draw a picture of each state of your settings.

### A complete small example

`theme.json`:

```json
{ "id": "my-settings", "name": "My settings", "version": "1.0",
  "pages": { "overlay": "index.html", "settings": "settings.html" }, "data": [] }
```

`index.html` (the overlay: a speed read-out in the user's accent colour):

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #speed { position: absolute; left: 40px; bottom: 40px; font: bold 64px sans-serif;
             color: var(--accent, #ffffff); }
  </style>
</head>
<body>
  <div id="speed">0</div>
  <script>
    // Your defaults live here, not in the saved object.
    const DEFAULTS = { accent: "#ffffff", size: 64 };
    const speed = document.getElementById("speed");

    function apply(values) {
      const accent = values.accent ?? DEFAULTS.accent;
      const size = values.size ?? DEFAULTS.size;
      speed.style.setProperty("--accent", accent);
      speed.style.fontSize = size + "px";
    }
    apply(forza.settings.values);            // first paint, already with the saved values
    forza.settings.onChange(apply);          // live, from the settings page or a hand edit

    forza.onData((d) => { speed.textContent = Math.round(d?.extras?.speed ?? 0); });
  </script>
</body>
</html>
```

`settings.html` (what the user sees on the Overlay tab's Theme page; a normal page):

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    body { margin: 16px; font: 14px sans-serif; color: #eee; background: #222; }
    label { display: block; margin: 12px 0; }
  </style>
</head>
<body>
  <label>Accent colour <input id="accent" type="text" maxlength="7" placeholder="#rrggbb"></label>
  <label>Size <input id="size" type="range" min="24" max="120"></label>
  <button id="reset">Reset</button>
  <script>
    const DEFAULTS = { accent: "#ffffff", size: 64 };
    const accent = document.getElementById("accent");
    const size = document.getElementById("size");

    function show(values) {
      accent.value = values.accent ?? DEFAULTS.accent;
      size.value = values.size ?? DEFAULTS.size;
    }
    show(forza.settings.values);
    forza.settings.onChange(show);           // the overlay or a hand edit changed something

    // A text field with a check lets the user type any colour (an input type="color" works too).
    // An invalid value is simply not saved.
    accent.addEventListener("input", () => {
      if (/^#([0-9a-f]{3}|[0-9a-f]{6})$/i.test(accent.value)) forza.settings.set("accent", accent.value);
    });
    size.addEventListener("input", () => forza.settings.set("size", Number(size.value)));
    document.getElementById("reset").addEventListener("click", () => forza.settings.reset());
  </script>
</body>
</html>
```

Dragging the slider calls `set` for every step; the overlay follows each one, and the app writes
the file only a few times a second. (The shipped `example` theme, whose files are [on your
machine](manifest.md#the-shipped-themes), does the same with five settings, a row of colour swatches (plain buttons) next to the hex field, and puts the
defaults in a `defaults.js` that both pages load, so they cannot drift apart.)

## The minimap

The app has its own minimap (the one the built-in HUD shows): the satellite image, roads, points
of interest, race lines, the navigation route, co-op players, a compass, in a flat, tilted or 3D
view. A theme can **ask for it** where it wants it. The app draws it; **the page does not receive
the picture**.

```js
forza.minimap.set({ x: 40, y: 40, width: 320, height: 220 });
```

That is the whole minimum: a rectangle in CSS pixels of the page (the page is as big as the
screen it is shown on, so these are screen pixels; the top left is 0, 0). Everything else follows
the user's own minimap settings from the Map tab.

### What a theme can and cannot do

You **can** say where the map goes, its shape and corner radius, whether it is under or over
your page, and a chosen set of its settings (view, zoom, layers, frame, ...).

You **cannot**:

- **Get the map's picture, its satellite image, terrain, icons or any file path** of the user's
  game install, or the co-op join code. *Why:* the game's files belong to the user's install and
  are not for a theme to copy, and handing the picture into the page would cost a copy per
  frame. The page only says where.
- **Build your own map** from the game's data. The only map there is, is the app's.
- **Click the map.** The overlay lets mouse clicks through to the game, as for the rest of the
  page.
- Place **more than one** minimap: a new `set` replaces the old one.
- Use a built-in HUD module besides the minimap. With a theme, **only the minimap** the theme
  asks for is drawn of the built-in HUD; the Drive cluster, the Race block and the rest are your
  page's to draw.

### `forza.minimap.set(placement)`

Returns a Promise. Resolved with `{ ok: true }` (and `warnings: [...]` when something was
changed or ignored, see "Clamping"), rejected with an `Error` whose message says what is wrong
with *your* input. **Nothing but that comes back**; the app never returns map data. The same
warnings are printed with `console.warn`. A call per frame is fine (the app keeps the newest
one); a rectangle change is the cheap case, a change of anything else is applied at most four
times a second.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `x`, `y` | number | **required** | Top left corner of the rectangle, CSS px. Kept within ±32768. |
| `width`, `height` | number | **required** | Size, CSS px. Must be greater than 0; kept within 20 to 2000. |
| `shape` | `"rounded"` \| `"circle"` | `"rounded"` | A rounded rectangle, or a circle: the biggest circle centred in the rectangle (a rectangle that is not square leaves the rest empty). |
| `radius` | number | the user's | Corner radius of a rounded rectangle, CSS px (0 to 2000; more than half the shorter side is the same as half). Ignored for a circle. |
| `layer` | `"below"` \| `"above"` | `"below"` | Under or over your page's picture. See "Below and above". |
| `settings` | object | `{}` | The map's own settings, below. Everything you leave out is the user's own setting. |

`settings`:

| Field | Type | Default | Meaning |
|---|---|---|---|
| `view` | `"flat"` \| `"tilted"` \| `"3d"` | the user's | Top-down; the same in perspective; or with the terrain's height shown (needs the game's map data). |
| `angle` | number | the user's | Camera angle of `tilted` and `3d`, degrees. Kept within 5 to 80. |
| `zoom` | number | the user's | Metres from the car to the edge of the map, driving **and** stopped. Kept within 50 to 6000. |
| `zoomStopped` | number | the user's | The same while the car stands still (after `zoom` if both are given). Same range. |
| `rotation` | `"heading"` \| `"north"` | the user's | The map turns with the car, or north is up. |
| `layers` | object | the user's | Switches, all `true` / `false`: `image` (satellite), `roads`, `pois`, `raceLines`, `route` (the navigation route), `players` (co-op players), `trails` (their trails), `markers` (co-op markers), `compass`. A switch you leave out is the user's. |
| `poiCategories` | list of text | the user's | Which points of interest are shown: at most 64 of the names below. |
| `border` | `{ width, color, opacity }` | the user's | The map's frame: width in px (0 to 200), colour `"#rgb"` or `"#rrggbb"`, opacity 0 to 1. Each part is optional. |
| `background` | `{ color, opacity }` | the user's | The plate behind the map. |
| `opacity` | number 0 to 1 | `1` | The whole minimap, multiplied with the overlay's fade. |

Point-of-interest names: `race_pin`, `touge_event`, `landmark`, `barn_find`, `barn_find_hint`,
`car_meet`, `drag_meet`, `drag_meet_finish`, `estate`, `estate_entrance`, `fast_travel`,
`festival_site`, `house`, `aftermarket_spot`, `aftermarket_board`, `horizon_job`, `horizon_story`,
`job_activation`, `story_activation`, `special_event`, `rush_event`, `showcase`, `treasure_car`,
`upsell`, `pinata`, `eliminator_spawn`, `parking_area`, `creature_zone`, `flag_rush_flag`,
`treasure_chest_board`, `treasure_chest`, `treasure_chest_current`, `xp_board`, `mascot`,
`speed_trap`, `speed_zone`, `trailblazer`, `drift_zone`, `danger_sign`.

**Your settings sit on top of the user's, they do not replace them.** A theme that only says
`{ zoom: 300 }` gets the user's view, layers and frame, with that zoom. If you want a map that
looks the same for everyone, say the settings you care about. Nothing a theme sets is saved to the
user's settings.

#### Clamping, refusing and warnings

- A number outside its range is **clamped and reported**: `width 1e9 is outside 20 to 2000,
  using 2000` (in `warnings`, and in the console). The call still succeeds, so a layout that
  briefly gives a huge or tiny size does not make the map disappear.
- A key the app does not know is **ignored and reported** (`unknown key "colour" is ignored`),
  so a typo is visible and a theme written for a newer app still works.
- What cannot be made sense of is **refused**, the Promise is rejected, and **the map stays as it
  was**: a missing `x`, `y`, `width` or `height`; a size of 0 or less; text where a number is
  expected; a name that is not one of the allowed ones; a list over 64 items. Examples:

  ```
  x must be a number, got null (NaN and Infinity arrive as null)
  width must be greater than 0, got -5
  shape must be one of "rounded", "circle", got "hexagon"
  settings.poiCategories has 10000 items, at most 64 are allowed
  settings.border.color must be a colour like "#1a2b3c" (#rgb or #rrggbb), got "red"
  ```

  A `NaN` or `Infinity` cannot be sent: JSON turns it into `null`, and the message says so.

### Below and above

The minimap and your page are two pictures on the same screen. `layer` says which is on top:

- **`"below"`** (the default): the map is drawn first, your page over it. Where your page is
  transparent, the map shows through; where your page paints (a frame, a label, a speed read-out
  over the map), it covers the map. This is the usual choice: draw the decoration yourself.
- **`"above"`**: your page first, the map over it. The map covers what your page painted in its
  rectangle (so give it no background there); its own frame is the map's, and what is outside the
  rounded shape (the corners, or outside the circle) shows your page.

The map fades in and out with the overlay exactly as your page does, and keeps its place when the
overlay is hidden and shown.

### `forza.minimap.clear()`

Takes the map away. Returns a Promise of `{ ok: true }` (also when there was none).

### `forza.minimap.follow(element, options)`

Keeps the map on a page element, so the layout is CSS: the element's rectangle and its **CSS
`border-radius`** are read every frame and sent when they changed. `options` is the rest of a
placement (`shape`, `layer`, `settings`, and `radius` to override the CSS one). Returns a
function `stop()` that stops following and removes the map. A refused placement is printed with
`console.error`. A circle is `{ shape: "circle" }` on a square element.

```js
const stop = forza.minimap.follow(document.getElementById("map"), { layer: "below" });
```

An element that moves with a CSS animation or transform is followed (the rectangle is the one the
browser reports, `getBoundingClientRect`).

### When the placement is dropped

A placement belongs to the **loaded page**. It is gone, and your page must place it again, when:

- the page **reloads** or navigates (in test mode, saving a file of the theme reloads it);
- the **helper restarts** (it is restarted by the app if it stops);
- the **theme or the renderer is changed** by the user.

Place it in a script that runs at the start of the page, as in the example below, and every case
takes care of itself (the rest of what a restart means for a page is in [When things
break](troubleshooting.md#when-things-break)). It is **kept** while the overlay is hidden and shown
again. The app never
remembers a placement for the next page: a page that stops asking has no map.

### In the test mode

`forza-telemetry --test-overlay ./my-theme` draws the real minimap at your rectangle, with fake
data: the car drives along the roads of a built-in sample map (or, with `--real-map`, a route over
the real ones), there is a navigation route and there are three co-op players, so every layer
has something to show. Edit `layer`, `zoom` or `view` and save: the
page reloads and the map follows. The user's own settings still apply to what you leave out. See
[testing](testing.md).

### In a screenshot

There is no way to see the app's minimap without a display. `--screenshot` makes the picture **from
your page alone**, so it has **no minimap**: the
command prints one note (`note: the page placed the app's minimap at x 40, y 40, 320 x 220. ...`)
and the rectangle shows only what your page painted there (transparent, if nothing). Look at the
real thing with `--test-overlay`. [Testing](testing.md) says why.

### Without a game install

The map's satellite image, roads and points of interest come from the user's Forza Horizon 6
install. Where the app finds no install (or the map data cannot be read), the minimap still
draws: **without the satellite image, roads and points of interest**; what is left is the map's
frame and plate, the compass, the navigation route and the co-op players, over what is behind
it. `view: "3d"` has no terrain then either. The app writes one line to its log and the calls
still answer `{ ok: true }`. Design the frame so that it still looks right with the map empty.

### A complete minimal example

`index.html`:

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #map {
      position: absolute; left: 40px; top: 40px; width: 320px; height: 220px;
      box-sizing: border-box; border: 6px solid rgba(255, 176, 46, 0.6); border-radius: 28px;
    }
  </style>
</head>
<body>
  <div id="map"></div>
  <script>
    // The app draws its minimap under this element (layer "below"), so the border above
    // tints the map's edge. "settings" is optional: here the map is flat, 300 m to the edge.
    forza.minimap.follow(document.getElementById("map"), {
      layer: "below",
      settings: { view: "flat", zoom: 300 },
    });
  </script>
</body>
</html>
```

`theme.json`:

```json
{ "id": "my-minimap", "name": "My minimap", "version": "1.0",
  "pages": { "overlay": "index.html" }, "data": [] }
```

The app ships a fuller one, **`example-minimap`** (a frame over the map, a read-out, and a `LAYER`
constant that switches `"below"` and `"above"`). Try it with `forza-telemetry --test-overlay
example-minimap`; its files are in `<app data>/themes/example-minimap/`, see [where to find the shipped
themes](manifest.md#the-shipped-themes).

Without `follow`, the same with `set`:

```js
forza.minimap.set({ x: 40, y: 40, width: 320, height: 220, radius: 28, layer: "below" })
  .catch((e) => console.error(e.message));
```


## Errors

What can go wrong in a call, and what you see. Nothing a page does can crash the app: every
refusal is an `Error` in your page or a line in the console. What happens to a page that throws, hangs
or loses its helper is on one page: [When things break](troubleshooting.md#when-things-break).

| Where | When | You get |
|---|---|---|
| `forza.onData(cb)` | `cb` is not a function | throws `TypeError: forza.onData: callback must be a function` |
| `forza.onRequested(kind, cb)` | `kind` is not one of the five names | throws `TypeError: forza.onRequested: the kind must be one of roads, pois, raceLines, route, powerCurves` |
| | `cb` is not a function | throws `TypeError: forza.onRequested: callback must be a function` |
| a callback you gave to `onData`, `onRequested` or `settings.onChange` | it throws | the error is printed with `console.error`; the other callbacks still run |
| `forza.call(name, payload)` | `name` is not a non-empty text | the Promise rejects with `TypeError: forza.call: name must be a non-empty string` |
| | the payload cannot be turned into JSON (a cycle, a `BigInt`) | rejects with the error `JSON.stringify` threw |
| | the message is over 256 KiB | rejects with `RangeError: forza.call: message too big (limit 256 KiB)` |
| | nested over 126 levels | rejects with `the message could not be read: nested too deep (at most 126 levels)` |
| | more than 500 calls in a second | rejects at once with `rate limited: too many forza.call messages` |
| | no answer within 30 s | rejects with `Error: forza.call: no answer from the app` |
| | a `name` the app does not know | rejects with `unknown call` |
| `forza.minimap.set(placement)` | the placement is wrong | rejects with an `Error` that says what is wrong (see [Clamping, refusing and warnings](#clamping-refusing-and-warnings)); the map stays as it was |
| `forza.minimap.follow(el, opts)` | `el` is not an element | throws `TypeError: forza.minimap.follow: the first argument must be a DOM element` |
| | the placement is refused later | printed with `console.error`; following goes on |
| `forza.settings.set(…)` | no value, or a value JSON cannot hold (`undefined`, a function, a symbol) | rejects with a `TypeError` (`forza.settings.set(name, value): the value is missing`, `forza.settings.set: the value of "x" is undefined, which JSON cannot hold (use remove() to delete a setting)`) |
| | not a name and a value, nor an object | rejects with `TypeError: forza.settings.set: pass (name, value) or an object of name: value pairs` |
| | over a limit | rejects with an `Error` that names the limit, see [Limits and errors](#limits-and-errors) |
| `forza.settings.remove(x)` | `x` is not a text or a list of texts | rejects with `TypeError: forza.settings.remove: pass a name or a list of names (strings)` |
| `forza.settings.onChange(cb)` | `cb` is not a function | throws `TypeError: forza.settings.onChange: callback must be a function` |

A rejected Promise that nobody handles is printed in the console as an uncaught error. Add
`.catch(() => {})` to a call whose answer you do not use, or `.catch(console.error)` while you
are working on it.

## Timing and order

- **Data object rate.** One per telemetry packet, about **60 a second** while the game is driving.
  There are none in menus, while the game is paused or loading, and none when the HUD is hidden.
  The last object stays in `forza.data`; `hud.connected` becomes `false` two seconds after the
  last packet.
- **The page may see fewer than the app sends.** The app sends every packet; the helper keeps
  **only the newest** one it has not yet delivered, and delivers the next one only after the page
  has taken the previous one (it waits at most one second). A page whose callback is slow therefore
  skips objects, never queues them: when you see time jump, that is why. Measured: a burst of
  3000 frames delivered 29, in order, the last one included.
- **Callbacks run on the page's main thread**, once per delivered object, in the order they were
  registered, before the browser draws the next frame.
- **First data.** `forza.data` is `null` until the first object arrives; a page that is reloaded
  after data had arrived starts with the latest one. `forza.settings.values` is already filled when
  your first script runs.
- **Data on request** arrives once after the page has loaded (in the test mode, within a fraction of
  a second), in no fixed order, and not necessarily after the first data object; draw again when a
  kind arrives. See [Data on request](#data-on-request).
- **Latency.** From the packet to the picture on screen: **5 to 14 ms** in the middle (1080p, a
  small theme, a debug build of the app), set by where the packet falls in the helper's own 60 Hz
  frame. The picture is made at most once per packet, never per monitor refresh: a page that
  ignores the data and does not animate produces no new picture.
- **While the overlay is hidden** (the Hide HUD key, a paused game, a game that is not in front if
  the user chose that) the page is **paused**: `requestAnimationFrame` stops, nothing is drawn and
  data objects are discarded, not kept. After it is shown again the first picture is held back for
  about 50 ms until the first new data object has been handled, so the page never shows values that
  are seconds old. Do not run work that must keep going while hidden; recompute from the data.
- **Fading.** The app fades the whole picture in and out itself (about 160 ms in), so a theme does
  not need its own fade for the overlay to appear and disappear.
- **Page size.** Your page is laid out at the size of the screen the overlay is on (for example
  1920 x 1080 CSS pixels; `devicePixelRatio` is 1). The page is resized when the screen's size
  changes. Pictures up to 7680 x 4320 are supported.
- **Clocks.** `forza.data.time` is the app's clock and only differences mean something; ages
  (`…AgeSeconds`) are "seconds ago". `performance.now()` and `Date` are the browser's.

## Limits

The numbers in one place; the reasons and the rest of the limits are in [Limits and
performance](limits.md).

| What | Limit |
|---|---|
| One `forza.call` message | 256 KiB, nested at most 126 levels, 500 calls a second, 30 s to answer |
| The settings object (as JSON) | 256 KiB, 512 names, a name at most 128 bytes, a value nested at most 32 levels |
| Minimap placement | `x` and `y` within ±32768, `width` and `height` 20 to 2000, `zoom` 50 to 6000, `angle` 5 to 80, `poiCategories` at most 64 names; out of range numbers are clamped and reported |
| Console lines that reach the terminal | 200 a second; the rest are dropped without a message |
| One theme | 256 MiB, 10000 files and folders; one served file at most 64 MiB |

## What the page cannot do, and why

A theme is JavaScript that someone else wrote, running on the user's computer next to a game. The
app therefore gives the page a **web browser with the doors locked**, and the user decides which
doors open. These are fixed by the app; a theme cannot ask for more.

| The page cannot | What happens | Why |
|---|---|---|
| Load anything from the network (`http:`, `https:`, `ws:`, `wss:`), unless the user allows it for this theme | The request fails (`Failed to fetch`, or a broken image) and the console says it violates the Content Security Policy. With the permission, only addresses outside this computer and the local network work; a refused one is printed as a `blocked` line. | The data object holds the user's driving and co-op player names. |
| Reach this computer or the local network (`127.0.0.1`, `localhost`, `192.168.x.x`, names such as `router`) | Refused, also with the network allowed. | A page must not probe the user's network. |
| Read files (`file:`) or anything outside the theme folder | Refused. | The only files that exist for the page are the theme's. |
| Leave its own address (a link, `location = …`, a form post, a redirect) | The navigation is refused. | An overlay that shows a web page, or a form that posts to a server, is never wanted. |
| Open windows or tabs (`window.open`, `target=_blank`) | Cancelled; `window.open` returns `null`. | Nothing may appear over the user's game. |
| Close itself (`window.close()`) | Does nothing. | The helper owns the page's life. |
| Show dialogs (`alert`, `confirm`, `prompt`) | Suppressed: `alert` returns `undefined`, `confirm` `false`, `prompt` `null`. | There is nobody to click them. |
| Download files, show a file chooser, print | Refused. | No window to show them in. |
| Ask for the camera, microphone, location or notifications | Denied. | A HUD needs none of them. |
| Use WebRTC or WebTransport | `RTCPeerConnection`, `RTCDataChannel`, `WebTransport` do not exist (`undefined`). | They send data to any address without the request checks seeing it. |
| Go full screen or lock the pointer | `requestFullscreen` and `requestPointerLock` do not exist. | The overlay is the screen. |
| Take clicks or keys on the overlay | Nothing arrives. | The overlay lets mouse and keyboard through to the game. (The settings page in the app does get them.) |
| Use WebGL, WebGPU | `getContext("webgl")` returns `null`. | The helper runs Chromium without the graphics card so it does not compete with the game. Use Canvas 2D, SVG and CSS. |
| Get the minimap's picture, the satellite image, terrain, icons, game file paths, room or join codes | Never sent. | They belong to the user's install and the co-op room. |

Everything that is refused leaves a trace in the page's console, which the test mode prints in your
terminal. A request to the network while the network is off ends with `Refused to connect because it
violates the document's Content Security Policy`; an attempt to leave the page's address prints
`theme blocked <address> (the page may not navigate away from the theme)`; a missing file prints
`helper reports not-found: forza-theme://theme/<path>: no such file`.

**The sandbox.** Besides the locked doors, the page runs in Chromium's own **sandbox** wherever the
system allows it (on Linux through user namespaces): even a flaw in the browser would find itself in
an empty room without network and without files. The app's Theme page shows an amber line when a
system cannot provide the sandbox and the theme runs without it (on Windows it does not provide it
yet, so the line is always there; the blocking rules above still hold). The sandbox and the blocking are
the app's job and need nothing from your theme.
