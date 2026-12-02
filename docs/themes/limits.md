# Limits and performance

This page covers **every limit a theme runs into** (sizes, rates, time-outs, ranges), **what is
blocked and why**, what a theme **costs** the user's computer, and how to keep it cheap. It is a
reference: the numbers are the ones the app enforces, each with the place it is described. Read it
when something is refused or slow; the symptoms and fixes are on the [troubleshooting
page](troubleshooting.md).

## All the numbers

### The theme

| What | Limit | When you meet it |
|---|---|---|
| Size of a theme unpacked | 256 MiB | `--install-theme` refuses it |
| Files and folders in a theme | 10 000 (in a zip, every entry counts) | `--install-theme` refuses it |
| One file served to your page | 64 MiB | a bigger file is a 404 (`file too big`) |
| `id` | 1 to 64 characters, `a-z 0-9 - _`, first a letter or digit | install is refused |
| Folder watched for changes (test mode, theme run by path) | 20 000 files and 16 levels deep are looked at | changes below that are not noticed; restart the test mode |

### The page

| What | Limit | What happens past it |
|---|---|---|
| Screen the page is laid out for | up to 7680 x 4320 pixels | that is the size of the picture buffer; `--size` refuses more (exit 2) |
| `forza.call` message | 256 KiB of JSON | the Promise rejects with `RangeError: forza.call: message too big (limit 256 KiB)` |
| `forza.call` nesting | 126 levels | rejects with `the message could not be read: nested too deep (at most 126 levels)` |
| `forza.call` rate | 500 a second | rejects at once with `rate limited: too many forza.call messages` |
| `forza.call` answer | 30 seconds | rejects with `Error: forza.call: no answer from the app` |
| Console lines to the terminal | 200 a second | the rest are dropped, without a message |
| `blocked` lines to the terminal | 50 a second | the rest are dropped |
| A line of console text in the terminal | cut at 300 characters | the end is lost |
| Page problems logged (a missing file, a refused call) | the first 20 per helper start | later ones are counted, not printed |

### Settings

| What | Limit | What happens past it |
|---|---|---|
| The whole settings object, as JSON | 256 KiB | `forza.settings.set` rejects with an `Error` that names the limit |
| Names in it | 512 | the same |
| One name | 128 bytes | the same |
| Nesting of a value | 32 levels | the same |
| Writes to the file | at most 4 a second (the newest value is kept and written) | a slider dragged at 60 Hz costs 4 writes a second; the page still sees every value at once |

### The minimap

The ranges `forza.minimap.set` accepts. A number outside its range is **clamped** (you get a warning
in the Promise's result and in the console), a wrong *kind* of value is an error. See [the
minimap](api.md#the-minimap).

| Field | Range |
|---|---|
| `x`, `y` | within ±32768 |
| `width`, `height` | 20 to 2000 |
| `radius` | 0 to 2000 (a negative one is an error; more than half the shorter side counts as half) |
| `settings.zoom`, `settings.zoomStopped` | 50 to 6000 (metres from the car to the edge of the map) |
| `settings.angle` | 5 to 80 degrees |
| `settings.poiCategories` | at most 64 names |

How often: a call per frame is fine (the app keeps the newest placement); a change that only moves
or resizes the rectangle is the cheap case, and a change of anything else is applied **at most four
times a second**.

### Notifications

The app draws its own notifications (the pills for "Gearbox: ON" and so on) **on top of your
theme**, after your picture and after the minimap you placed. You cannot move, hide or restyle them
from the page: the user's Notifications page decides (on or off, the anchor in the 3x3 grid). They
live 2.5 seconds, at most 5 at a time. The same messages are in `forza.data` as
[`hud.notifications`](data.md#notifications-hudnotifications); a theme should not draw them a second
time unless it has a reason.

### Data and timing

| What | Value |
|---|---|
| Data objects | one per telemetry packet, about 60 a second; the page sees the **newest**, at most one at a time, never a queue |
| Data on request | once after the page loaded, again only when the content changed; the power curve at most every 2 seconds while it grows |
| `hud.connected` | turns `false` 2 seconds after the last packet |
| Co-op teammates in `coop.players` | those whose data arrived within the last 3 seconds |
| Time from a packet to the picture | 5 to 14 ms (1080p, a small theme) |
| Start of the helper to the first picture | about 0.2 to 0.5 s, up to 3 s the very first time after the runtime was installed |
| A helper that does not say it is ready | given up after 15 seconds; three starts in a row that fail make the app show its built-in HUD |
| A helper that runs 60 seconds before it fails | starts the count of three over |

What each of these looks like, and what your page has to redo after a restart, is on one page:
[When things break](troubleshooting.md#when-things-break).

## What is blocked, and why

The page runs in a locked browser; the list of what it cannot do, with the reason for each, is on
[the API page](api.md#what-the-page-cannot-do-and-why). The short version:

- **Only the theme's own files load.** `forza-theme://theme/...` (your folder), `data:` and `blob:`
  addresses the page makes itself, and empty `about:` pages. Everything else is refused: `file:`,
  `ftp:`, `chrome:`, `devtools:`, `view-source:`, other schemes, and other origins' blobs.
- **No network by default.** `http:`, `https:`, `ws:` and `wss:` are refused, **also to this
  computer** (`127.0.0.1`, `localhost`) **and the local network**. Fonts, scripts, images and data
  have to be inside the theme folder. *Why:* the data object holds the driving of the user and the
  names of their co-op teammates; a theme that could reach the internet could send them away.
- **The user can allow the network for one theme.** On the Theme page there is a switch **Allow
  network access** per theme; it is off for every new theme. With it on, the page can reach
  **public addresses only**: everything Chromium itself would fetch is still shut, a connection is
  made only to a host and port **the page asked for**, and an address that is on this computer or on
  the local network (`127.x`, `10.x`, `172.16-31.x`, `192.168.x`, link-local, `localhost`, names
  without a dot such as `router`, and the IPv6 equivalents) is refused **also when a public name
  points at it** (so a name that secretly resolves to `127.0.0.1` does not get through). Your theme
  cannot tell whether the switch is on except by trying: handle a failed `fetch`.
  A theme that works only with the network is a rare choice: the data to show lives on the computer.
- **The page never leaves its address**, with the network or without: no link, `location = …`, form
  post, meta refresh or redirect to another address; the attempt is refused and logged as `theme
  blocked <address> (the page may not navigate away from the theme)`.
- **No windows, dialogs, downloads, file choosers, printing**, and the camera, microphone, location
  and notification requests are denied.
- **No WebRTC and no WebTransport** (the constructors do not exist in the page), so a page cannot
  send data to an address on the side. A web **worker** still has `WebTransport` and
  `WebSocketStream`: with the network off they are refused like everything else, and with it on a
  `WebTransport` was seen to fail.
- **No WebGL or WebGPU.** The helper runs Chromium **without the graphics card** (`disable-gpu`) so
  an overlay never competes with the game for it. `canvas.getContext("webgl")` is `null` (also
  `"webgl2"`). Canvas 2D, SVG, CSS (including transforms, filters and animations) and images all work and
  are drawn in software; a big blurred or filtered area costs more than a plain one.
- **No input.** The overlay lets the mouse and keyboard through to the game, so a page gets no
  clicks or keys. (The settings page in the app does.)
- **The browser's storage is not kept.** `localStorage`, `sessionStorage` and IndexedDB work while
  the overlay runs, but the browser's profile is deleted when the helper stops (every restart of the
  overlay), so use [`forza.settings`](api.md#settings) for anything that must stay.

## What a theme costs

The numbers below were measured with a release build of the app, a 1080p overlay and a theme whose
page redraws every frame (the worst case). A theme that redraws only when the data changes costs
less; a static page costs almost nothing.

| What | Cost |
|---|---|
| The helper's memory | about 350 to 380 MB at 1080p, 400 to 480 MB at 4K, 330 MB for a page that never repaints. It is Chromium. The app itself grows by about 10 MB when a theme asks for the real map. |
| CPU while the page repaints every frame at 60 a second | about 11 % of one core at 1080p, about 21 % at 4K (software drawing). A page that repaints nothing: close to 0.25 %. |
| CPU while the overlay is hidden or paused | 0 %: the page is stopped |
| Disk | the Chromium runtime, one download of about 340 MB (about 1.6 GB unpacked) in the app's data folder, once for all themes |
| One picture, from the page to the screen | about 5 to 14 ms; the app presents one picture per telemetry packet and never more than 60 a second |

### Keeping a theme cheap

- **Draw when the data changes, not by a timer.** Each `forza.onData` call is already at the rate of
  the game. Do not add a `requestAnimationFrame` loop that redraws everything when nothing moved:
  the overlay shows a new picture only when the page painted something new, so a page that changes
  nothing costs nothing.
- **Change as little as possible.** Updating the text of one element, or one CSS variable, is far
  cheaper than rebuilding the page. Do not touch the DOM when a value is the same as the last one.
- **Draw big things once.** Roads, race lines and the like arrive once; draw them into a canvas
  (or an SVG) when they arrive and move or scale that picture; do not walk 180 000 points every
  frame. The shipped `example-data` theme does this.
- **Prefer transforms and opacity** for movement and fading (`transform`, `opacity`): they cost less
  than changing sizes or positions that make the browser lay the page out again.
- **Avoid big blur and shadow areas.** A large `filter: blur()` or `box-shadow` over half the screen
  is drawn in software every time it changes.
- **Keep files small.** A file that is read on every start counts: a 20 MB font or image slows the
  first picture. Compress images, and keep fonts to the letters you use.
- **Do not poll.** There is nothing to ask the app for: all the data arrives on its own. A
  `setInterval` that reads `forza.data` is a worse `onData`.
- **No `console.log` in every frame.** At 60 objects a second it is 60 lines a second, a third of
  the 200 a second that reach the terminal, and it drowns everything else.
- **Test at 4K.** `--screenshot --size 3840x2160` and `--test-overlay` on a big screen show a theme
  that is fine at 1080p and slow at 4K.
