# 🏁 Forza Telemetry V3

A live dashboard for **Forza Horizon 6**. Flip one switch in the game and watch your car's
every move in real time — speed, power, tyres, a live map of the world, and a whole lot more.

> No mods, nothing to install inside the game. Everything you see is built from the data
> Forza sends out while you drive. Just turn it on — see [Getting started](#-getting-started).

---

## 🎛️ Dashboard

![Dashboard](docs/screenshots/dashboard.png)

The heart of the app: a grid of live tiles — speed, gear, RPM, pedal inputs, tyre
temperatures, suspension, G-forces, a boost gauge, a power graph, and a satellite **map
showing exactly where you are** in the world.

Drag tiles around, resize them, hide the ones you don't care about. Make it look however
you like.

### 🔧 Make it yours — Mini Settings

![Mini Settings](docs/screenshots/mini-settings.png)

This is where Forza Telemetry V3 really shines. Behind the little **cog** hides a settings
panel for *everything* — every tile, every colour, every readout has its own options. Grid
size, units, what's shown and what's hidden… tune it once and the dashboard is truly yours.

---

## 📈 Power Curve

![Power Curve](docs/screenshots/power-curve.png)

Floor it in a straight line and your **power and torque curves draw themselves** as the revs
climb. Save one as a reference, change a part or a tune, and instantly see the difference.

---

## 👥 Co-Op

![Co-Op](docs/screenshots/coop.png)

Drive together. **Host a session**, share the simple code it hands you (something like
`fastest-owns-nato-bikini`), and everyone shows up live on each other's map — names, colours
and trails included. No accounts, no fiddly setup.

---

## 🔥 Backfire

![Backfire](docs/screenshots/backfire.png)

Pops, bangs and anti-lag on the overrun. Pick when it fires (by RPM) and how punchy it is.

---

## ⚙️ Automatic Gearbox

![Automatic Gearbox](docs/screenshots/gearbox.png)

A smart auto-shifter that changes gears for you — choose **Street**, **Sport** or **Race**,
and it learns each car so the shifts land right where you want them.

---

## In-game overlay and themes

A small, click-through **HUD drawn over the game**: RPM, gear and speed, a minimap, race position
and lap (or a drift counter). It works on Linux (Wayland and X11) and, experimentally, on Windows.
Want a different look? An overlay can also be drawn by a **theme**: a folder of ordinary web files
(HTML, CSS, JavaScript) that gets the live game data. Themes run in a locked-down browser, cannot
reach the internet unless you allow it for that theme, and can be tried without the game through a
built-in test mode. Writing one: [docs/themes/](docs/themes/README.md).

---

## 🔎 Engine Swaps

![Engine Swaps](docs/screenshots/engine-swaps.png)

A quick reference of every engine swap in Forza Horizon 6 — what it is, which car it comes
from, and how much power it makes. Search and browse.

---

## 🚦 Getting started

**Easiest way to install:** grab the **[Forza Telemetry V3 Launcher](https://github.com/Ritze03/ForzaTelemetryV3Launcher)**.
It downloads the app for you and **keeps it up to date automatically** — one click and
you're always on the latest version.

**Linux**: run `ritz-get install ForzaTelemetryV3` (or, without ritz-get, clone this repo and
run `./install.sh --install`; `./install.sh --remove` uninstalls it again), then start
`ForzaTelemetryV3`. The installer also builds the helper that the overlay themes need; for
that it needs `cmake`, `ninja` and a C++ compiler (`g++`) on your machine, about 5 GB of disk
and a one-time 340 MB download during the install. Without them the app installs anyway, just
without themes (install the three tools and update the app, and the themes work). The [Launcher](https://github.com/Ritze03/ForzaTelemetryV3Launcher)
(`ForzaTelemetryV3Launcher`) is the alternative that builds and updates the app for you.
Global hotkeys, the automatic gearbox and backfire read and send key presses through
`/dev/input`, so add yourself to the `input` group once (`sudo usermod -aG input $USER`,
then log in again).

Then, to feed it data:

1. In Forza Horizon 6, open **Settings → HUD and Gameplay → Data Out**.
2. Turn it **On**.
3. Enter the IP address and port shown in Forza Telemetry V3.
4. Start driving — the dashboard comes alive. 🏎️

## 🐧 Platforms, support & feedback

- **Linux first.** This is a Linux-first project; Windows will most likely get the features later.
- **Tested on Arch + Hyprland (wlroots) and Fedora + GNOME** — both are fully supported.
- **Other window managers / compositors** can easily be added through **custom commands** (the *Custom* method under Window Detection in the Setup tab).
- **Feature requests and bug reports:** open a GitHub issue, free form.

---

<sub>Curious about the internals? Full technical documentation lives in <a href="docs/README.md"><code>docs/</code></a>.</sub>
