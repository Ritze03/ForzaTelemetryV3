# Theme folders and `theme.json`

This page covers the **folder** a theme lives in, the **`theme.json`** file that describes it,
which files the app serves to your pages and how, how to **install** a theme, and every reason an
install is refused. A **theme** is a folder of HTML, CSS, JavaScript and assets that draws the
in-game overlay (the HUD) instead of the app's built-in one; the **overlay page** is the page that
draws it, and the optional **settings page** is a second page the app shows in its Overlay tab so
the user can change the theme's settings.

The app ships three small themes that work and are deliberately plain: **`example`** (live values,
five settings and a settings page), **`example-minimap`** (also places the app's minimap, see
[the API](api.md#the-minimap)) and **`example-data`** (asks for the roads, points of interest, race
lines, route and power curve and draws them, see [the data page](data.md#data-on-request)). Run any of
them with `forza-telemetry --test-overlay <name>`, and read their files next to this page: where to
find them on your machine is under [the shipped themes](#the-shipped-themes) below.

## Folder layout

```
my-theme/
  theme.json        required, at the top of the folder
  index.html        the overlay page (any name; set in theme.json)
  settings.html     optional settings page
  style.css         your own files, in any folders you like
  script.js
  fonts/ images/ …
```

Rules for what is inside:

- `theme.json` must sit at the **root** of the folder.
- Everything the pages use must be inside the folder. Themes have **no network access by
  default**: do not use a CDN, web fonts from the internet or any other outside address. Put
  fonts, images and scripts into the folder and refer to them by relative path.
- **No symbolic links.** An install is refused if the folder (or zip) contains one.
- The page background must be transparent (`background: transparent` on `html` and `body`, which
  is also the browser's default), or the game is hidden behind it.
- The whole theme must be smaller than **256 MiB** unpacked and hold at most **10000 files and
  folders** (in a zip, every entry counts). *Why the count:* the size alone lets 60000 tiny files
  through, which takes 235 MB on disk (a block per file) and a long time to unpack and to watch
  for changes in the test mode.

## `theme.json`

A complete example, using every field:

```json
{
  "id": "trip",
  "name": "Trip computer",
  "version": "1.2",
  "author": "Your name",
  "pages": {
    "overlay": "index.html",
    "settings": "settings.html"
  },
  "data": ["powerCurves"]
}
```

The smallest valid file has no `author`, no `pages.settings` and no `data`:

```json
{ "id": "tiny", "name": "Tiny", "version": "1", "pages": { "overlay": "index.html" } }
```

| Field | Required | Rules |
|---|---|---|
| `id` | yes | 1 to 64 characters, only `a-z` (lower case), `0-9`, `-` and `_`, and the first character must be a letter or digit. It is the name of the folder the theme is installed into, so it cannot be changed without making it a different theme. |
| `name` | yes | Text shown to the user. Must not be empty. |
| `version` | yes | Text, for example `"1.0"`. The app shows it in the theme list and does not interpret it. |
| `author` | no | Text. May be empty or left out. Shown in the theme list. |
| `pages` | yes | An object with the pages below. |
| `pages.overlay` | yes | Path of the overlay page (an HTML file) inside the theme. |
| `pages.settings` | no | Path of the theme's own settings page (an HTML file) inside the theme: a normal page that reads and changes the theme's [settings](api.md#settings) through `forza.settings`, and is meant to be shown in the app's Overlay tab. It gets the same `forza` object as the overlay page (without the minimap calls), and **the same settings object**: a change made on it reaches the running overlay at once. Leave it out when the theme has no settings, or when the user is meant to edit the file by hand. The app shows this page in a card of the Overlay tab's Theme page, see [Your settings page in the app](testing.md#your-settings-page-in-the-app). |
| `data` | no | A list of extra data the theme asks for: `roads`, `pois`, `raceLines`, `route`, `powerCurves` (spelled exactly so, upper and lower case). Any other value is an error, and so is a name that is not text. A theme without `data` gets none of it. Each kind is sent only to a theme that lists it, once after the page loaded and again only when it changed; what is in each is in [Data on request](data.md#data-on-request), how a page reads it in [the script API](api.md#data-on-request). The names are the same as the page's `forza.roads`, `forza.pois`, `forza.raceLines`, `forza.route`, `forza.powerCurves`. A theme with an empty list or none costs the app nothing: it does not even load the map for it. |

Paths in `pages` must be **relative to the theme folder**, must **not** start with `/`, must
**not** contain `..`, must name a file, and must point to a file that exists in the theme.

Fields that are not listed here are **ignored**, so a theme written for a newer version of the
app still installs in an older one.

## Which files are served, and how

Your pages are not opened from the disk as `file:` addresses. The app serves the theme folder to
the page under its own address, `forza-theme://theme/`, so `index.html` is
`forza-theme://theme/index.html` and a relative `style.css` or `sub/pic.png` just works. What that
means for you:

- **Only files inside the folder** are served. A path that climbs out (`..`, also written as
  `%2e%2e`), a backslash, a colon in a name, or a link that leads out of the folder is a 404.
  (File names with a `:` or `\` cannot be used.)
- **Names are case-sensitive on Linux**: `DATA.JSON` is not `data.json` there. Use the exact
  spelling and lower case everywhere.
- A query string or fragment (`data.json?x=1`, `#top`) is ignored when finding the file.
- A missing file is a 404, printed once as `helper reports not-found: forza-theme://theme/… : no
  such file` in the app's log (and in the terminal in the test mode).
- **One file may be at most 64 MiB**; a bigger one is a 404 (`file too big`).
- The file's type comes from its **extension**, not from its content. These are known:
  `html htm` (HTML), `js mjs` (JavaScript), `css`, `json map`, `svg`, `png`, `jpg jpeg`, `gif`, `webp`,
  `avif`, `ico`, `woff woff2 ttf otf` (fonts), `txt`, `xml`, `wasm`, `mp3`, `ogg oga`, `wav`, `mp4`, `webm`.
  Any other extension is served as an unknown binary type, which a script or a style sheet will not
  accept: name scripts `.js` or `.mjs` and style sheets `.css`. Text types (`html`, `js`, `css`, `json`,
  `svg`, `txt`, `xml`) are read as **UTF-8**.
- Files are never cached (`Cache-Control: no-store`), so an edited file is always the new one.
- Ordinary web features that work with these files, all checked: relative links, `<script
  type="module">` with `import`, `fetch()` of your own JSON, images and SVG, CSS `url()`, web
  workers started from a file of the theme, `localStorage` and IndexedDB (kept only while the
  overlay runs: the browser's profile is deleted when the helper stops, so use
  `forza.settings` for anything that must stay).
- What does not work, and why, is in [Limits and performance](limits.md).

## Installing a theme

In the app, open the Overlay tab, Renderer, **Theme** page and press **Install theme…** to pick a
`.zip` file, or **Install from folder…** to pick a folder. The theme is checked, copied, selected, and
the card says `Installed: <name> <version>` (or `Updated: …` when you had the same `id` installed
before). If it is refused, the card says why, and nothing changes. The file dialog is your desktop's
own; on Linux it needs a desktop portal that offers a file chooser (`xdg-desktop-portal-gtk` or
`-kde`; the plain wlroots portal does not) or `zenity`. On X11 and on Windows you can also drop
the `.zip` or the folder on the app's window while the Theme page is open (a native Wayland window
does not receive file drops).

The same from the command line, on your own computer (web addresses are not supported):

```sh
forza-telemetry --install-theme path/to/my-theme
forza-telemetry --install-theme path/to/my-theme.zip
```

The command checks the theme first, copies it, prints where it went, and exits without opening
the app's window:

```
Installed theme "trip" in /home/you/.local/share/ForzaTelemetryV3/themes/trip
```

It exits with `0` on success and with `1` when it refuses (the reason is printed as an error
message), or `2` when the command line is wrong. Installing a theme with the same `id` again
**replaces** the old install and says `Updated theme "trip" in …`. If the new one is refused, the
old one stays as it was.

For a `.zip`, `theme.json` may be at the top of the zip or inside **one** top-level folder
(what most zip tools make when you zip a folder). A `__MACOSX` folder in the zip is ignored.

`--install-theme` cannot be combined with other options. You can also copy a theme folder into the
themes folder by hand; the Overlay tab's Theme page has an **Open themes folder** button and a
**Refresh** button that reads the list again. The folder may also sit inside a subfolder of the
themes folder (`themes/my-pack/trip/theme.json`, up to four levels deep): a folder with a
`theme.json` is a theme (its own subfolders are not searched), a folder without one is searched for
themes. The folder that holds the `theme.json` must still be named like its `id`. If two folders
have the same name the one nearest the top is used and the other is listed as unusable.

Run `forza-telemetry --help` to list all flags. A theme **run by path** with `--test-overlay` or
`--screenshot` is read as it is on disk and **not** checked for symbolic links and the size limits;
install it once to run those checks.

## Where things live

| What | Where |
|---|---|
| Installed themes | `<app data>/themes/<id>/`, or `<app data>/themes/<any folders>/<id>/` |
| A theme's saved settings | `<app data>/theme-settings/<id>.json` |
| The Chromium runtime | `<app data>/web-runtime/` |

`<app data>` is the app's data folder: `~/.local/share/ForzaTelemetryV3` on Linux and
`%APPDATA%\ForzaTelemetryV3` on Windows. For testing you can point the app at another folder
with the environment variable `FORZA_DATA_DIR`.

### The shipped themes

`example`, `example-minimap` and `example-data` are part of the app. **To run them** you need
nothing: `forza-telemetry --test-overlay example` (or `--screenshot`) uses a copy that is unpacked for
the run and deleted when it ends. **To read or copy their files**, find them in the themes folder:

- `<app data>/themes/example/`, `<app data>/themes/example-minimap/` and
  `<app data>/themes/example-data/`, where `<app data>` is `~/.local/share/ForzaTelemetryV3` on Linux
  (`$XDG_DATA_HOME/ForzaTelemetryV3` when that variable is set) and `%APPDATA%\ForzaTelemetryV3` on
  Windows, or the folder in `FORZA_DATA_DIR` if you set it. The Overlay tab's **Open themes folder**
  button opens it.
- The app installs the three **when you open the Overlay tab's Renderer page with the HTML theme chosen (the Theme page) and no theme at all is
  installed**, so a fresh install has them after that first visit. **Known limit:** if a theme is
  installed already (one of your own, say), the app does not install them, and the folders above are
  not there. Then the only copy is in the app's source repository at `assets/themes/example/`,
  `assets/themes/example-minimap/` and `assets/themes/example-data/`. Installing a theme of
  your own does not remove them once they are installed.

Settings are kept **apart** from the theme on purpose: installing a newer version of a theme
replaces the theme folder but never touches its settings (nor does reinstalling the same
version). Do not store settings inside your theme folder: the app's `forza.settings` is the way
(see [the API](api.md#settings)). The file is one JSON object, `{ "accent": "#ff8800", ... }`; the
user may edit it by hand while the overlay runs. Uninstalling is deleting the folder in `themes/`;
the settings file stays in case the theme is installed again.

## When an install is refused

The command prints `Cannot install "<path>": ` and then the reason; nothing is installed and an
older install of the same `id` stays. The messages come in the **app's language** (English or
German, the one chosen in the app); the English texts are:

| Case | Message |
|---|---|
| The folder has no `theme.json` | `there is no theme.json in the theme folder` |
| `theme.json` is not valid JSON, or a field has the wrong kind of value | `theme.json is not valid: <what the parser says>` |
| A required field is missing | `theme.json: "id" is missing` (the same for `name`, `version`, `pages`, `pages.overlay`) |
| `id` breaks the rules above | `theme.json: "id" may only contain a-z, 0-9, "-" and "_" (found 'B')` / `… must be 1 to 64 characters long (it is 70)` / `… must start with a letter or a digit` |
| `name` is empty | `theme.json: "name" must not be empty` |
| A page path is absolute, contains `..`, or is empty | `theme.json: "pages.overlay" must not contain ".." ("../index.html")` / `… must be a path inside the theme, not an absolute one ("/index.html")` / `… must not be empty` / `… must name a file (".")` |
| A page file does not exist in the theme | `theme.json: "pages.overlay" points to "index.html", which is not a file in the theme` |
| A page path leads outside the folder (through a link) | `theme.json: "pages.overlay" points to "…", which leads outside the theme folder` |
| `data` has an unknown value (also an old spelling such as `race_lines`) | `theme.json: "data" has the unknown value "weather" (known: roads, pois, raceLines, route, powerCurves)` |
| The folder or zip contains a symbolic link | `"passwd" is a symbolic link; themes must not contain symbolic links` |
| A zip entry would end up outside the theme folder (an absolute path, or one using `..`) | `the zip entry "…" would end up outside the theme folder` |
| A zip has no `theme.json` at its top or inside a single top-level folder | `the zip has no theme.json at its top level or inside a single top-level folder` |
| The path does not exist | `cannot read "…": No such file or directory (os error 2)` |
| The file is neither a folder nor a valid zip | `"…" is neither a theme folder nor a valid .zip file (invalid Zip archive: …)` |
| The theme is larger than 256 MiB unpacked | `the theme is larger than 256 MiB when unpacked, which is the limit` |
| The theme has more than 10000 files and folders | `the theme has more than 10000 files and folders, which is the limit` |

The Theme page greys out an installed theme whose `theme.json` is no longer valid and shows the same
reason; `--test-overlay` and `--screenshot` print it with a different first part
(`Cannot start the test mode: …`, `Cannot take the screenshot: …`).

## Why it is built this way

- **A folder named by `id`**: one place per theme, easy to find, replace and delete by hand.
  The strict `id` characters make it safe as a folder name on every system.
- **Settings outside the theme folder**: an update must not wipe what the user configured.
- **Refusing unsafe paths and links instead of repairing them**: an installed theme can only
  ever contain files inside its own folder, so installing one cannot overwrite anything else.
- **Unknown fields ignored, unknown `data` values refused**: ignoring extra fields lets
  themes move ahead of the app; a misspelt `data` entry would silently give the theme nothing,
  so it is better to say so at install time.
- **`data` names are `camelCase`, like every other name a theme sees**, and they are the page's
  member names (`raceLines` is `forza.raceLines`), so there is one spelling to learn.
- **The manifest on disk is the one that counts.** A theme run by path in the test mode is read
  again whenever its files change: adding or removing a `data` entry starts the page's helper
  again with the new list. A page cannot widen its own list; nothing the page sends is able to
  ask for a kind.
- **The app serves the folder under its own address instead of opening files**: a page that is
  opened from a `file:` address could read the whole disk; this way the only files that exist for
  it are the theme's.
