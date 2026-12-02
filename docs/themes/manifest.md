# Theme folders and `theme.json`

A **theme** is a folder of HTML, CSS, JavaScript and assets that draws the in-game overlay
(the HUD) instead of the app's built-in one. This page explains what the folder looks like,
what goes into `theme.json`, how to install a theme, and when an install is refused.

The app ships three small themes that work and are deliberately plain: **`example`**, and
**`example-minimap`**, which also places the app's minimap (see `api.md`, "The minimap"), and
**`example-data`**, which asks for the roads, points of interest, race lines, route and power
curve and draws them (see `data.md`, "Data on request"). Their sources are in the repository at
`assets/themes/example/`, `assets/themes/example-minimap/` and `assets/themes/example-data/`;
read them next to this page.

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
- The page background must be transparent (`background: transparent` on `html` and `body`),
  or the game is hidden behind it.
- The whole theme must be smaller than **256 MiB** unpacked and hold at most **10000 files and
  folders** (in a zip, every entry counts). *Why the count:* the size alone lets 60000 tiny files
  through, which takes 235 MB on disk (a block per file) and a long time to unpack and to watch
  for changes in the test mode.

## `theme.json`

```json
{
  "id": "example",
  "name": "Example theme",
  "version": "1.1",
  "author": "Your name",
  "pages": {
    "overlay": "index.html",
    "settings": "settings.html"
  },
  "data": ["route", "powerCurves"]
}
```

| Field | Required | Rules |
|---|---|---|
| `id` | yes | 1 to 64 characters, only `a-z`, `0-9`, `-` and `_`, and the first character must be a letter or digit. It is the name of the folder the theme is installed into, so it cannot be changed without making it a different theme. |
| `name` | yes | Text shown to the user. Must not be empty. |
| `version` | yes | Text, for example `"1.0"`. The app does not interpret it. |
| `author` | no | Text. May be empty or left out. |
| `pages` | yes | An object with the pages below. |
| `pages.overlay` | yes | Path of the overlay page (an HTML file) inside the theme. |
| `pages.settings` | no | Path of the theme's own settings page (an HTML file) inside the theme: a normal page that reads and changes the theme's [settings](api.md#settings) through `forza.settings`, and is meant to be shown in the app's Overlay tab. It gets the same `forza` object as the overlay page (without the minimap calls), and **the same settings object**: a change made on it reaches the running overlay at once. Leave it out when the theme has no settings, or when the user is meant to edit the file by hand. The app shows this page in a card of the Overlay tab's Theme page, see [Your settings page in the app](testing.md#your-settings-page-in-the-app). |
| `data` | no | A list of extra data the theme asks for: `roads`, `pois`, `raceLines`, `route`, `powerCurves` (spelled exactly so, upper and lower case). Any other value is an error, and so is a name that is not text. A theme without `data` gets none of it. Each kind is sent only to a theme that lists it, once after the page loaded and again only when it changed; what is in each is in [Data on request](data.md#data-on-request), how a page reads it in [the script API](api.md#data-on-request). The names are the same as the page's `forza.roads`, `forza.pois`, `forza.raceLines`, `forza.route`, `forza.powerCurves`. A theme with an empty list or none costs the app nothing: it does not even load the map for it. The shipped `example-data` theme asks for all five. |

Paths in `pages` must be **relative to the theme folder**, must **not** start with `/`, must
**not** contain `..`, and must point to a file that exists in the theme.

Fields that are not listed here are **ignored**, so a theme written for a newer version of the
app still installs in an older one.

## Installing a theme

Install from a folder or a `.zip` on your own computer (web addresses are not supported):

```sh
forza-telemetry --install-theme path/to/my-theme
forza-telemetry --install-theme path/to/my-theme.zip
```

The command checks the theme first, copies it, prints where it went, and exits without opening
the app's window. It exits with `0` on success and with a non-zero code when it refuses; the
reason is printed as an error message. Installing a theme with the same `id` again **replaces**
the old install. If the new one is refused, the old one stays as it was.

For a `.zip`, `theme.json` may be at the top of the zip or inside **one** top-level folder
(what most zip tools make when you zip a folder). A `__MACOSX` folder in the zip is ignored.

Run `forza-telemetry --help` to list all flags.

## Where things live

| What | Where |
|---|---|
| Installed themes | `<app data>/themes/<id>/` |
| A theme's saved settings | `<app data>/theme-settings/<id>.json` |

`<app data>` is the app's data folder: `~/.local/share/ForzaTelemetryV3` on Linux and
`%APPDATA%\ForzaTelemetryV3` on Windows. For testing you can point the app at another folder
with the environment variable `FORZA_DATA_DIR`.

Settings are kept **apart** from the theme on purpose: installing a newer version of a theme
replaces the theme folder but never touches its settings (nor does reinstalling the same
version). Do not store settings inside your theme folder: the app's `forza.settings` is the way
(see [the API](api.md#settings)). The file is one JSON object, `{ "accent": "#ff8800", ... }`; the
user may edit it by hand while the overlay runs.

## When an install is refused

The message names the field or file at fault. These cases are refused:

| Case | Message says, in short |
|---|---|
| The folder has no `theme.json` | `there is no theme.json in the theme folder` |
| `theme.json` is not valid JSON, or a field has the wrong kind of value | `theme.json is not valid: …` |
| A required field is missing | `"id" is missing` (and so on) |
| `id` breaks the rules above | `"id" may only contain a-z, 0-9, "-" and "_"` / `must be 1 to 64 characters long` / `must start with a letter or a digit` |
| `name` is empty | `"name" must not be empty` |
| A page path is absolute, contains `..`, or is empty | `"pages.overlay" must not contain ".."` |
| A page file does not exist in the theme | `"pages.overlay" points to "index.html", which is not a file in the theme` |
| `data` has an unknown value (also an old spelling such as `race_lines`) | `"data" has the unknown value "weather" (known: …)` |
| The folder or zip contains a symbolic link | `… is a symbolic link; themes must not contain symbolic links` |
| A zip entry would end up outside the theme folder (an absolute path, or one using `..`) | `the zip entry "…" would end up outside the theme folder` |
| A zip has no `theme.json` at its top or inside a single top-level folder | `the zip has no theme.json at its top level or inside a single top-level folder` |
| The file is neither a folder nor a valid zip | `… is neither a theme folder nor a valid .zip file` |
| The theme is larger than 256 MiB unpacked | `the theme is larger than 256 MiB when unpacked, which is the limit` |
| The theme has more than 10000 files and folders | `the theme has more than 10000 files and folders, which is the limit` |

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
