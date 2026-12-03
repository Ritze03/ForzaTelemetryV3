# Troubleshooting and questions

This page covers **what to do when a theme does not work** and answers the questions people ask
most, in the order you meet them: getting the overlay to show a theme, installing it, a page that
draws nothing, data that is missing, files and network, settings, and the messages the app prints.
Each entry names what you see, why it happens and what to do. The first thing to do for any of them
is to run the theme in the test mode and **read the terminal**: see [Testing](testing.md#the-console-what-your-page-prints-and-where).

## The overlay does not show my theme

The Overlay tab's **Theme page** (Renderer, with **HTML theme** chosen) says why in one line under the picker. These are the
lines and what they mean:

| What the page says | What it means, and what to do |
|---|---|
| **The overlay is off. Turn it on on the General page.** | The overlay itself is switched off. |
| **The Chromium runtime is not installed. The built-in HUD is shown instead.** | Themes need Chromium. Click **Download runtime** on the **System** page (about 340 MB, once). Without a network, see "No network for the download" below. |
| **Downloading the runtime. The built-in HUD is shown meanwhile.** | Wait for it to finish; the **System** page shows the steps. |
| **The theme starts when the game sends data.** | The overlay only starts the theme while the game sends data. Start the game (or use the [test mode](testing.md)), then it appears. |
| **The theme is starting…** | Usually a fraction of a second; the first start after installing the runtime can take a few seconds. |
| **The built-in HUD is shown instead.** (after a reason) | The theme failed to run three times in a row (the page would not load, or the helper stopped), or its page is missing. The reason is on the same page and in the app's log. Fix it and switch the theme off and on again. |
| **not installed** next to the theme's name | The chosen theme is not in the themes folder any more. |
| **This theme can't be used:** and a reason | `theme.json` is not valid (the reasons are the [install messages](manifest.md#when-an-install-is-refused)). |
| **The theme helper (forza-web) was not found:** | The helper is the small program that runs Chromium for the themes. It belongs next to the app (the page names the folder it looked in). On Linux the **installer builds it** (`install.sh`, or `ritz-get` install and update), but only when `cmake`, `ninja` and a C++ compiler (`g++` or `gcc-c++`) are installed; without them the app installs and works, and the installer prints a note that the helper was not built. Install those three, then update or reinstall the app: the installer builds the helper (the first time it downloads about 340 MB and needs about 5 GB of disk, and takes a few minutes). If you built the app yourself, build the helper too (`cargo build --release -p forza-web`), or point the environment variable `FORZA_WEB_BIN` at it. |
| **These system libraries are missing:** and a list | Chromium needs those system libraries; install them with your distribution's package manager. |
| **This theme runs without Chromium's sandbox on this system:** and a reason | The theme **does run**. The system does not allow Chromium's safety sandbox (usually because unprivileged user namespaces are switched off), so a bug in Chromium triggered by a page would be less contained. It is a notice for the user, not a problem of your theme. |

If none of these fits, run `forza-telemetry --test-overlay ./my-theme` from a terminal: it checks
the helper and the runtime **before** it opens a window and says exactly what is missing.

### No network for the download

The runtime is a one-time download. If the machine has no network, take the Chromium runtime
(the same version) from another computer and point `FORZA_WEB_RUNTIME` at the folder that holds its
files (`libcef.so` and the others); the app uses it as it is. The Theme page names that variable
when it is set.

## `--test-overlay` or `--screenshot` refuses to start

The message says why. The common ones are `no theme with the id "…" is installed` (write
`./my-theme` for a folder: **a name without a `/` is taken as an installed id**), `the Chromium
runtime is not installed` and `Cannot start the test mode: …`. All messages and exit codes are
listed in [Testing](testing.md#when-something-goes-wrong).

## When things break

What the app does when something goes wrong while a theme runs, from the mildest case to the worst,
and what your page has to do about it. Every case below was tried with the test mode or a
screenshot. Nothing a page does can crash the app.

| What happens | What you see | What the app does | What you do |
|---|---|---|---|
| A **callback throws** (one given to `onData`, `onRequested` or `settings.onChange`) | `theme console [error] Error: boom (forza://api/forza.js:407)` | Prints the error; the other callbacks run as before, and the next object calls this one again. | Fix the bug; guard what can be `null`. |
| A script has an **uncaught error**, or a Promise is rejected and nobody handles it | `theme console [error] Uncaught ReferenceError: x is not defined (index.html:8)`, or `Uncaught (in promise) Error: ...` | Prints it. That script stops at the line, and what ran before it stays (the callbacks it had registered still work); other `<script>` elements and the page go on. | Read the first error line of the terminal: later problems usually follow from it. |
| A page **never returns** (an endless loop) | In the test mode the last log line is yours and nothing follows; the overlay's picture stops changing; one CPU core is busy. `--screenshot` ends with `Cannot take the screenshot: the page did not take the data within 10 s` (exit code 1). | Nothing: it does not stop the page and does not start it again, and the rest of the app works. Saving a fixed file does **not** unstick it (tried: no reload within 12 s). | Stop the test mode and start it again; in the app, switch the renderer to Built-in HUD and back to HTML theme (or restart the app). Keep loops short; use the data callbacks instead of waiting. |
| The **helper stops** (it crashed, was killed, or says nothing within 15 s) | `overlay: theme helper failed (the helper stopped (signal: 9 (SIGKILL))); starting it again in 1 s` | Starts it again after 1 s, then 2 s, and your page loads from scratch. | Nothing, if the page is written as below. |
| The helper stops **three times in a row** | `overlay: theme "<id>" can't be used: ... (3 starts in a row failed); drawing the built-in HUD instead`; the Theme page names the reason | Gives up and draws the built-in HUD. A helper that ran for 60 seconds from its first picture before it failed starts the count over, so a rare crash never ends there. Choosing the theme or the renderer again, or (in the test mode) saving a theme file, clears the count. | Find why it fails (the reason is on the Theme page); fix the theme. |
| The page or `theme.json` is **missing or invalid** | `can't be used: ...` with the reason, at once | No restarts (they could not help): the built-in HUD is drawn. In the test mode a broken file only prints the reason and the last working version stays on screen. | Fix the files. |

**What a restarted page must do again.** A restart loads your page as for the first time, the same as
a reload:

- **All the page's own state is gone**: counters, an animation's progress, anything held in variables
  or in `localStorage` (the browser's storage is deleted when the helper stops). Start from the
  data: `forza.data` already holds the latest object when the script starts, and every kind of
  [data on request](data.md#data-on-request) arrives once again.
- **The minimap placement is gone**: the page must place it again, which a call at the start of the
  page does by itself (see [When the placement is dropped](api.md#when-the-placement-is-dropped)).
  Between the helper stopping and the new page loading no map and nothing else of your theme is
  drawn, never a frozen picture.
- **The theme settings stay.** They live in the app, not in the page: `forza.settings.values` is
  filled again before the first script runs (tried: a helper killed three times, the
  value the settings had was there in every new page). So keep everything the user chose in
  `forza.settings`, and let the page read it at the start.

## My theme is not in the list

- It has to be in the **themes folder**: `<app data>/themes/<id>/theme.json`, or in a subfolder of
  it (`themes/my-pack/<id>/theme.json`; the folder holding `theme.json` is named like the `id`). The Theme page's
  **Open themes folder** button opens it; **Refresh** reads the list again.
- Install it with the Theme page's **Install theme…** (a `.zip`) or **Install from folder…** button,
  or with `forza-telemetry --install-theme ./my-theme`, instead of copying: both check it and tell
  you what is wrong ([the messages](manifest.md#when-an-install-is-refused)).
- The installed folder is named by the theme's `id`, and the command always makes it so.

## Installing is refused

See [the table of install messages](manifest.md#when-an-install-is-refused). The usual causes: no
`theme.json` at the top of the folder (a zip with two levels of folders), a page path with `..` or a
leading `/`, an `id` with capital letters or spaces, a page that is not in the folder, a symbolic
link in the theme, or a theme larger than 256 MiB.

## The page draws nothing, or only black or white

- **A script error.** Open the terminal of the test mode: an error in the first lines stops the rest
  of the script. Typical: `Uncaught ReferenceError`, a typo in an element id (`Cannot set properties
  of null`), a missing file (`helper reports not-found: forza-theme://theme/…`).
- **The page has a background.** The overlay is transparent only where the page is. Set
  `html, body { background: transparent; }` (that is also the browser's default, so a CSS reset or a
  framework may be setting a white or black one). A screenshot saved as a PNG shows the transparency
  when it is opened on a coloured background, and shows black or white where the page paints.
- **The data has not arrived.** `forza.data` is `null` before the first object, so `forza.data.extras`
  throws on the first frame. Read fields with `?.` and `??`, and draw once at the start and on every
  `onData`.
- **`hud.visible` is `false`.** In menus, in a pause, with the Hide HUD key (default J), and when the
  game is not in front (if the user chose that) the HUD is hidden and the whole overlay is faded out
  by the app. A theme that draws nothing then is correct. Use the test mode's `pause` scenario to see.
- **Nothing is where you put it.** The page is laid out at the screen's size (1920 x 1080 on a Full
  HD screen). `position: absolute; left: 40px; bottom: 40px` works as you expect; a `vh`/`vw` unit
  works too. Check with `--screenshot --size 3840x2160` that nothing falls off a bigger screen.
- **A font or image is missing.** It is not in the theme folder, the name is spelled in another case
  (`Logo.PNG` is not `logo.png` on Linux), or it is loaded from the internet, which is blocked.
- **A stylesheet is ignored.** The file's extension decides its type: name it `.css`, scripts `.js`
  or `.mjs`. A `.txt` or an unknown extension is served as a binary and a browser will not use it.

## `forza.roads` (or another kind) stays `null`

- The kind is not in `theme.json`'s `"data"` list. It is not sent, ever, to a theme that does not
  name it. The names are exactly `roads`, `pois`, `raceLines`, `route`, `powerCurves`; a wrong
  spelling (`race_lines`) makes the install fail.
- It has not arrived yet. The kinds are sent once, after the page loaded, in no fixed order: draw
  again in `forza.onRequested(kind, …)` and check for `null`.
- There is no route. `route` is only filled when the user (or a teammate) has set a destination;
  `forza.route.points` is `null` until then.
- The user has no game files: `roads`, `pois` and `raceLines` come with `"source": "none"` and empty
  lists.
- You changed `"data"` while the test mode runs: the helper restarts by itself (watch for
  `files changed, starting the theme again`), so wait a moment.

## `race` is `null`

`forza.data.race` is `null` unless `raceLines` is in `"data"`: the app only works out which race the
car is in when a theme wants the race lines.

## No minimap in the screenshot

A screenshot is made from the page alone. The app draws the minimap on the overlay, so the picture
shows only the frame your page painted, and the command prints a `note:` that says so. Look at the
placement with `--test-overlay`.

## My changes do not show up

- In `--test-overlay` a theme **run by path** is reloaded within about a second of a file change. A
  theme run by **id** (installed) is not watched: reinstall it, or run the folder by path.
- The real overlay reads a theme when it starts it; after reinstalling, to be sure you have the new
  one, switch the renderer to **Built-in HUD** and back to **HTML theme**, or restart the app.
- A page cached by Chromium: not possible, files are never cached.
- The **settings page** in the app: switch to another Overlay page and back to reload the card.
- You edited a file outside the folder you run: `./my-theme` and `my-theme` (an id) are two
  different things.

## Settings

- **They do not stay.** `localStorage` is thrown away whenever the overlay's browser stops. Use
  `forza.settings` (see [the API](api.md#settings)); it keeps them per theme in the app's data folder.
- **`forza.settings.values` is empty (`{}`).** Nothing is saved yet: it holds only what the user
  saved, so defaults belong in your page (`values.size ?? 13`). A theme with another `id` is another
  theme with its own, empty settings.
- **The settings page is blank or has no control that works.** It needs `pages.settings` in
  `theme.json`; the card shows what your page drew. A `<datalist>`'s suggestion list draws outside
  the page and shows nothing: use a `<select>`, buttons or a text field (see [what works on
  the settings page](testing.md#your-settings-page-in-the-app)). A `<select>` list shows, but only
  inside the card's picture.
- **The settings card is too small, or does not grow.** Do not give `html` or `body` `height: 100%`
  or `min-height: 100vh`: a page that fills its view cannot report how high its content is.
- **A setting has no effect on the overlay.** The overlay page has to read it: `forza.settings.values`
  once at the start and `forza.settings.onChange` for later changes. See the recipe [accent
  colour](recipes.md#settings-driven-accent-colour).
- **`forza.settings.set` is rejected.** The message names the limit (256 KiB, 512 names, 128-byte
  names, 32 levels, no `undefined`); see [Limits](limits.md#settings).

## Network and files

- **`Failed to fetch` for a web address.** The network is off for every theme unless the user turns
  on **Allow network access** for it, and even then the local network and this computer stay closed.
  Fonts, libraries and images have to be inside the theme folder; see [Limits](limits.md#what-is-blocked-and-why).
  The terminal says `Refused to connect because it violates the document's Content Security
  Policy`.
- **A link or a form leaves the page.** The page can never navigate away from the theme; the
  terminal says `theme blocked <address> (the page may not navigate away from the theme)`.
- **`Not allowed to load local resource`.** You used a `file:` address. Use a relative path.
- **A 404 for a file that is there.** Names are **case-sensitive** on Linux, a `:` or `\` in a name
  cannot be served, and a path that climbs out of the folder (`../`) is refused. Look for
  `helper reports not-found: forza-theme://theme/<path>: no such file`.
- **A file over 64 MiB** is refused with `file too big`.
- **`WebGL` does not work** (`getContext("webgl")` is `null`): there is no GPU in the overlay's
  browser. Use Canvas 2D, SVG or CSS.
- **`alert()` does nothing.** Dialogs are suppressed. Print to the console instead.

## Messages in the terminal you can ignore

- Lines that start with a process number and a time, with `dbus/bus.cc` or `object_proxy.cc`
  (`Failed to connect to the bus`, `NameHasOwner`): Chromium looks for a desktop service that is not
  there, as in a container or a minimal session. Harmless.
- `Fontconfig error: Cannot load default config file`: no fontconfig on that system; the fonts you
  ship in the theme are still used.
- `The project road-type data is for a different game version than your install` in a line about the
  map layers: a note about the user's game files, not about your theme.

## The messages are in German

The app's own messages (the install and test-mode messages, the Theme page) follow the app's
language, English or German. They mean the same. The English texts are the ones on these pages.

## Questions

**Can I use a framework such as React or Vue, or a bundler?** Yes, if the result is files inside the
theme folder and does not load anything from the internet: ES modules (`<script type="module">`
with `import` of your own files), bundled scripts and CSS all load from the folder. Keep an eye on
size: [limits](limits.md#what-a-theme-costs).

**Can I load a font or a library from a CDN?** No, not by default: the network is off. Copy the file
into the theme and refer to it by a relative path.

**Can my theme take mouse clicks or keys on the overlay?** No: the overlay lets them through to the
game. (Your settings page in the app does get them.)

**Can the theme show a web page or a video from the internet?** No.

**Can it read other game data, such as weather, the car list or other players' cars?** Only what
[the data page](data.md) lists: the game's own packet, the values the app works out, the co-op
teammates, and the five kinds on request.

**Can it write files?** No. `forza.settings` is the one place a theme keeps things.

**Can it draw the app's minimap?** Yes, by placing it: [the minimap](api.md#the-minimap).

**Why does it update at 60 a second and not at my monitor's refresh rate?** The app draws one picture
per telemetry packet, about 60 a second. See [Timing](api.md#timing-and-order).

**Why do I see fewer updates than packets?** The page gets the newest object and skips the ones it
was too busy to take. [Timing](api.md#timing-and-order) says how.

**Does it work on Windows?** Experimental and untested. See [Testing](testing.md#on-windows-experimental).

**How do I ship a theme to someone?** Zip the folder (with `theme.json` at the top or inside one
folder) and give them the file: they press **Install theme…** on the Theme page and pick it (or run
`forza-telemetry --install-theme my-theme.zip`, or copy the folder into their themes folder).
