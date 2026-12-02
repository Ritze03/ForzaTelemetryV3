# The `forza` script API

Every overlay page gets one global object, **`forza`**, before any of its own scripts run. This
page lists all of it. API version: **1.1** (`forza.version`).

```
forza.version                         "1.1"
forza.data                            the latest data object (null before the first)
forza.onData(callback)                called for each new data object; returns unsubscribe()
forza.call(name, payload)             send a message to the app; a Promise of the answer
forza.minimap.set(placement)          put the app's minimap on your page; a Promise
forza.minimap.clear()                 take it away; a Promise
forza.minimap.follow(element, opts)   keep it on a page element; returns stop()
```

`forza` is frozen: it cannot be replaced or extended, and nothing else the app uses is reachable
from the page. Version 1.1 only **added** `forza.minimap`; a theme written for 1.0 works
unchanged.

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

## `forza.call(name, payload)`

Sends `{name, payload}` to the app and returns a Promise of the app's answer. The Promise is
**rejected** when the app answers with an error, when there is no answer within 30 seconds, when
the message is over 256 KiB, when the payload is nested more than **126 levels** deep (rejected
at once with `the message could not be read: nested too deep (at most 126 levels)`), or when
`name` is not a non-empty text. At most **500 calls a
second** get through; the rest are rejected at once with `rate limited: too many forza.call
messages`. Calls with the names `minimap.set` and `minimap.clear` are the minimap's (below);
**any other name is answered with the error `unknown call`**. Add `.catch(() => {})` to a call
whose answer you do not use, or its rejection is printed in the console.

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
takes care of itself. It is **kept** while the overlay is hidden and shown again. The app never
remembers a placement for the next page: a page that stops asking has no map.

### In the test mode

`forza-telemetry --test-overlay ./my-theme` draws the real minimap at your rectangle, with fake
data: the car is at about x -8540, z 6738, there is a navigation route and there are three
co-op players, so every layer has something to show. Edit `layer`, `zoom` or `view` and save: the
page reloads and the map follows. The user's own settings still apply to what you leave out. See
[testing](testing.md).

### In a screenshot

`--screenshot` makes the picture **from your page alone**, so it has **no minimap**: the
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

The app ships a fuller one, **`example-minimap`**: it is installed with the app (pick it on the
Overlay tab's Theme page) and its source is in the repository at `assets/themes/example-minimap/`
(a frame over the map, a read-out, and a `LAYER` constant that switches `"below"` and `"above"`).
Try it with `forza-telemetry --test-overlay example-minimap`.

Without `follow`, the same with `set`:

```js
forza.minimap.set({ x: 40, y: 40, width: 320, height: 220, radius: 28, layer: "below" })
  .catch((e) => console.error(e.message));
```
