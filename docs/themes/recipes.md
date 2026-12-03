# Recipes

This page covers **eleven small, complete themes** for the things people most often want to draw:
a speedometer, a gear and shift light, a lap timer with a delta, a drift score, a theme that hides
when the game pauses, a units table, a notification list, a co-op list, a minimap frame, a colour
that the user can choose, and a map of the route ahead. Each one is a full overlay page you can
copy into a folder, run and change. Read [Getting started](getting-started.md) first if you have
not built a theme yet, and keep [the data page](data.md) open for the field names.

Every recipe was run exactly as it is printed here, with `--screenshot` on the moment given under
it, and none printed a console error. They are written to be **short and plain**, not pretty:
change the numbers, colours and sizes.

## How to use a recipe

1. Make a folder, put the recipe's file in it as `index.html`, and put this `theme.json` next to
   it (change `id` and `name`; the folder name does not matter):

   ```json
   { "id": "my-recipe", "name": "My recipe", "version": "1.0",
     "pages": { "overlay": "index.html" }, "data": [] }
   ```

   The recipes that need more (a settings page, data on request) show their own `theme.json`.
2. Look at it live: `forza-telemetry --test-overlay ./my-recipe --scenario race`.
3. Or write one picture: `forza-telemetry --screenshot shot.png --theme ./my-recipe --scenario race
   --at 20`. The picture is transparent where your page is, so open it on a coloured background.
   The moment to use is given under each recipe.
4. Install it for real when it is done: press **Install from folder…** on the Overlay tab (Renderer,
   Theme page) and pick `my-recipe`, or run `forza-telemetry --install-theme ./my-recipe`, then choose
   it on that page.

Three habits all recipes share, because they are the ones that go wrong:

- **Draw from the first moment.** Call `render(forza.data)` once, then `forza.onData(render)`. The
  first call may find `forza.data` empty (`null`), so every recipe reads fields with `?.` and `??`.
- **Treat `null` as "no value", not as 0.** `extras.currentLapTime`, `extras.position`,
  `hud.lapDelta`, `hud.drift` and others are `null` when they do not apply. The data page says
  which.
- **Use the app's converted values.** `extras.speed` is already km/h or mph as the user chose, and
  `units.speed` names it. `packet.speed` is metres per second.

## Speedometer

The speed in the user's unit as a big number, with a bar that fills up to 300.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #meter {
      position: absolute; left: 40px; bottom: 40px; width: 260px; padding: 14px 20px;
      font: 14px sans-serif; color: #fff; background: rgba(16, 18, 24, 0.75); border-radius: 14px;
    }
    #speed { font: bold 72px sans-serif; font-variant-numeric: tabular-nums; }
    #bar { height: 8px; margin-top: 8px; background: rgba(255, 255, 255, 0.15); border-radius: 4px; overflow: hidden; }
    #fill { height: 100%; width: 0; background: #4cc9d8; }
  </style>
</head>
<body>
  <div id="meter">
    <span id="speed">0</span> <span id="unit">km/h</span>
    <div id="bar"><div id="fill"></div></div>
  </div>
  <script>
    const FULL_SCALE = 300;                       // the bar is full at this speed, in the user's unit
    function render(d) {
      const speed = d?.extras?.speed ?? 0;        // already km/h or mph, as the user chose
      document.getElementById("speed").textContent = Math.round(speed);
      document.getElementById("unit").textContent = d?.units?.speed ?? "km/h";
      document.getElementById("fill").style.width = Math.min(100, (speed / FULL_SCALE) * 100) + "%";
    }
    render(forza.data);
    forza.onData(render);
  </script>
</body>
</html>
```

- **Uses:** `extras.speed` (in `units.speed`), `units.speed`.
- **Try:** `--scenario race --at 20` shows `197` and a bar about two thirds full.
- **Watch out:** the bar is full at 300 *in the user's unit*, so 300 mph is a very different bar
  from 300 km/h. For a unit-independent scale compare with `session.maxSpeed`.

## Gear and shift light

The gear, a bar of the engine speed that turns red at the redline, and a **SHIFT** label at the
point where the user's gearbox shifts up.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #cluster {
      position: absolute; left: 50%; bottom: 40px; transform: translateX(-50%);
      width: 360px; padding: 12px 18px 16px; text-align: center; font-family: sans-serif; color: #fff;
      background: rgba(16, 18, 24, 0.75); border-radius: 14px;
    }
    #gear { font-size: 84px; font-weight: bold; line-height: 1; }
    #rpmbar { height: 10px; margin-top: 10px; background: rgba(255, 255, 255, 0.15); border-radius: 5px; overflow: hidden; }
    #rpmfill { height: 100%; width: 0; background: #4cc9d8; }
    #cluster.redline #rpmfill { background: #e5534b; }
    #cluster.redline #gear { color: #e5534b; }
    #shift { height: 22px; margin-top: 8px; font-size: 18px; font-weight: bold; letter-spacing: 4px; color: #f5c542; visibility: hidden; }
    #cluster.shift #shift { visibility: visible; }
  </style>
</head>
<body>
  <div id="cluster">
    <div id="gear">1</div>
    <div id="rpmbar"><div id="rpmfill"></div></div>
    <div id="shift">SHIFT</div>
  </div>
  <script>
    function render(d) {
      const rpm = d?.packet?.currentEngineRpm ?? 0;  // raw: for the two comparisons below
      const drawn = d?.extras?.rpmSmooth ?? 0;       // smoothed: for what is drawn
      const max = d?.extras?.maxRpm;                 // null in menus and while paused
      // Two separate settings of the user: compare the rpm with each on its own, never one with the other.
      const redline = d?.hud?.redlineRpm ?? 0;       // the redline: turns the bar and the gear red
      const shift = d?.hud?.shiftRpm ?? 0;           // the shift point: switches the SHIFT label on
      document.getElementById("gear").textContent = d?.extras?.gearHeld ?? "1";   // no flicker to N in a shift
      document.getElementById("rpmfill").style.width = max ? Math.min(100, (drawn / max) * 100) + "%" : "0%";
      const cluster = document.getElementById("cluster");
      cluster.classList.toggle("redline", redline > 0 && rpm >= redline);
      cluster.classList.toggle("shift", shift > 0 && rpm >= shift);
    }
    render(forza.data);
    forza.onData(render);
  </script>
</body>
</html>
```

- **Uses:** `extras.gearHeld` (a text: `"R"` or `"1"` to `"10"`, never `"N"`: the game reports neutral
  for a moment in every shift, which `extras.gear` shows as a flicker), `extras.rpmSmooth` (the
  bar, calm at a steady rpm and still without lag), `packet.currentEngineRpm` (the raw rpm for the
  two comparisons), `extras.maxRpm`, `hud.redlineRpm`, `hud.shiftRpm`.
- **Try:** `--scenario race --at 24` (gear 4, 6451 rpm: blue bar, no label), `--scenario race --at 17`
  (7226 rpm: over the redline of 6970, so red, no label yet) and `--scenario race --at 20` (7742
  rpm: red and **SHIFT**, a moment before the fake driver upshifts). The fake car's redline is 6970
  and its shift point 7626, and in every driving part of the fake game the engine crosses the shift
  point just before each upshift, so the label can be seen working.
- **Watch out:** **the shift light follows `hud.shiftRpm`, the redline colour follows
  `hud.redlineRpm`**; use no other pair. `hud.shiftRpm` is where the user's automatic gearbox shifts
  up at full throttle (and where the app's own HUD flashes its shift cue), so a shift light there
  tells the driver what the app's gearbox would do. `hud.redlineRpm` is where the user wants the
  redline warning to start. They are **two settings of the user**, not two steps of one scale: with
  the defaults the redline comes first (6970, then 7626 here), but the user can move either, so
  compare the rpm with each on its own, as the recipe does, and never assume or compare their order.
  Both are `0` while the game reports no engine data (menus, pause): the `> 0` checks keep the label
  off then. `extras.maxRpm` is `null` in menus, which would make the bar divide by nothing; the
  recipe checks it.

## Lap timer with delta

The current lap time, the lap number, the difference to the best lap and the last and best lap
times. It hides itself outside a race.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #timer {
      position: absolute; right: 40px; top: 40px; min-width: 240px; padding: 12px 18px;
      font: 16px sans-serif; color: #fff; background: rgba(16, 18, 24, 0.75); border-radius: 14px;
    }
    #timer.off { display: none; }
    #lap { font-size: 14px; color: #a0a8b8; }
    #current { font: bold 44px sans-serif; font-variant-numeric: tabular-nums; }
    #delta { font: bold 22px sans-serif; font-variant-numeric: tabular-nums; }
    #delta.ahead { color: #3fc380; }
    #delta.behind { color: #e5534b; }
    .row { display: flex; justify-content: space-between; color: #a0a8b8; font-variant-numeric: tabular-nums; }
  </style>
</head>
<body>
  <div id="timer" class="off">
    <div id="lap">Lap 1</div>
    <div id="current">0:00.000</div>
    <div id="delta"></div>
    <div class="row"><span>last</span><span id="last">-</span></div>
    <div class="row"><span>best</span><span id="best">-</span></div>
  </div>
  <script>
    // seconds -> m:ss.mmm ; null (no value) -> a dash
    function fmt(s) {
      if (s === null || s === undefined) return "-";
      const m = Math.floor(s / 60), r = s - m * 60;
      return m + ":" + (r < 10 ? "0" : "") + r.toFixed(3);
    }
    function render(d) {
      const e = d?.extras;
      // A lap time is null in free roam and in a drift event: hide the whole box then.
      const racing = e?.currentLapTime !== null && e?.currentLapTime !== undefined;
      document.getElementById("timer").classList.toggle("off", !racing);
      if (!racing) return;
      document.getElementById("lap").textContent = "Lap " + e.lap;
      document.getElementById("current").textContent = fmt(e.currentLapTime);
      document.getElementById("last").textContent = fmt(e.lastLapTime);
      document.getElementById("best").textContent = fmt(e.bestLapTime);
      // lapDelta: negative = ahead of the best lap. null without a best lap yet.
      const delta = d.hud.lapDelta, el = document.getElementById("delta");
      el.textContent = delta === null ? "" : (delta <= 0 ? "-" : "+") + Math.abs(delta).toFixed(2);
      el.className = delta === null ? "" : delta <= 0 ? "ahead" : "behind";
    }
    render(forza.data);
    forza.onData(render);
  </script>
</body>
</html>
```

- **Uses:** `extras.lap`, `extras.currentLapTime`, `extras.lastLapTime`, `extras.bestLapTime`,
  `hud.lapDelta`.
- **Try:** `--scenario race --at 20` shows `Lap 2`, `0:01.450`, a green `-2.70` and `0:15.550` for
  last and best. `--scenario freeroam --at 14` shows nothing: the lap times are `null` in free roam.
- **Watch out:** `extras.currentLapTime` is `null` in free roam **and in a drift event** (where the
  lap fields are scores, see the data page), so it also serves as "is there a race". Do not use
  `extras.position` for that: during a race's **countdown** the position is already set (4 in the fake
  race) while `extras.currentLapTime` is still `null`, and the recipe shows nothing until the lap time
  starts. `hud.lapDelta` is
  negative when the driver is ahead of the best lap and `null` on the first lap, when there is no best
  lap yet.

## Drift score

The live score, the event's best score, and the last gain as a "+" number that fades. Nothing shows
outside a drift event.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #drift {
      position: absolute; left: 50%; top: 60px; transform: translateX(-50%); text-align: center;
      font-family: sans-serif; color: #fff; transition: opacity 0.3s;
    }
    #drift.off { opacity: 0; }
    #score { font-size: 64px; font-weight: bold; font-variant-numeric: tabular-nums; text-shadow: 0 2px 8px #000; }
    #best { font-size: 16px; color: #d0d6e2; text-shadow: 0 1px 4px #000; }
    #chip { margin-top: 6px; font-size: 28px; font-weight: bold; color: #f5c542; text-shadow: 0 2px 6px #000; }
  </style>
</head>
<body>
  <div id="drift" class="off">
    <div id="score">0</div>
    <div id="best"></div>
    <div id="chip"></div>
  </div>
  <script>
    const CHIP_SECONDS = 2;                          // how long the "+gain" stays
    function render(d) {
      // hud.drift is an object while hud.mode is "drift", and that stays so after an event ends,
      // with a score of 0 (and a "+N" of the event that is over). A score above 0 means "an event runs".
      const drift = d?.hud?.drift;
      const running = !!drift && drift.score > 0;
      document.getElementById("drift").classList.toggle("off", !running);
      if (!running) return;
      document.getElementById("score").textContent = Math.round(drift.score).toLocaleString("en");
      document.getElementById("best").textContent = "best " + Math.round(drift.best).toLocaleString("en");
      // chip is the last closed gain window; ageSeconds says how long ago it closed.
      const chip = drift.chip;
      const show = chip && chip.gain > 0 && chip.ageSeconds < CHIP_SECONDS;
      const el = document.getElementById("chip");
      el.textContent = show ? "+" + Math.round(chip.gain) : "";
      el.style.opacity = show ? 1 - chip.ageSeconds / CHIP_SECONDS : 0;
    }
    render(forza.data);
    forza.onData(render);
  </script>
</body>
</html>
```

- **Uses:** `hud.drift.score`, `hud.drift.best`, `hud.drift.chip.gain`, `hud.drift.chip.ageSeconds`.
- **Try:** `--scenario drift --at 16` shows `6,300`, `best 6,300` and `+2715` in yellow.
  `--scenario drift --at 28` shows nothing: the event ended at 25 s, but `hud.mode` is still
  `"drift"` and `hud.drift` still an object (score 0, a chip of `+5436` that is 7.8 s old).
  `--scenario race --at 20` shows nothing either (`hud.drift` is `null`).
- **Watch out:** the game also puts the score into `packet.currentLap` and `packet.bestLap`, but
  use `hud.drift`: it knows the event's best and the last gain. **`hud.mode` and `hud.drift` do not
  tell you that the event is over**: they stay `"drift"` and an object until the next race, so
  the recipe asks for `score > 0` (the score is 0 when no event runs) instead of for the object, and
  never shows the chip of an old event: see [Drifting now, or over?](data.md#drifting-now-or-over).
  The chip is the most recently closed gain window; its `ageSeconds` grows with every
  object, which is what the fade uses, so there is no timer in the page. `toLocaleString("en")` puts
  the thousands separators in; use the user's language (`forza.data.language`) if you want theirs.

## Show and hide on a pause

Everything the theme draws is in one element, and one class fades it in and out by `hud.visible`.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    /* Everything the theme draws lives in #hud, so one class fades all of it. */
    #hud { opacity: 0; transition: opacity 0.25s; }
    #hud.on { opacity: 1; }
    #box {
      position: absolute; left: 40px; bottom: 40px; padding: 12px 20px;
      font: bold 48px sans-serif; color: #fff; background: rgba(16, 18, 24, 0.75); border-radius: 14px;
    }
  </style>
</head>
<body>
  <div id="hud">
    <div id="box"><span id="speed">0</span> <small id="unit">km/h</small></div>
  </div>
  <script>
    function render(d) {
      // hud.visible is false while paused, in menus, when no packets arrive, with the Hide HUD
      // key on, and (if the user chose that) when the game is not the focused window.
      // Before the first data object arrives, stay hidden.
      document.getElementById("hud").classList.toggle("on", d?.hud?.visible === true);
      document.getElementById("speed").textContent = Math.round(d?.extras?.speed ?? 0);
      document.getElementById("unit").textContent = d?.units?.speed ?? "";
    }
    render(forza.data);
    forza.onData(render);
  </script>
</body>
</html>
```

- **Uses:** `hud.visible`, `extras.speed`, `units.speed`.
- **Try:** `--scenario pause --at 2` shows the box; `--scenario pause --at 6` shows nothing (the
  game is paused and `hud.visible` is `false`).
- **Watch out:** the app already **fades the whole overlay** out when the HUD should not be shown,
  so a theme does not have to hide itself for the game to look right. Use `hud.visible` for what only
  your theme can know: stop a timer, reset a counter, or hide something that would look wrong for a
  moment. While `hud.visible` is `false` the page is also paused by the app: `requestAnimationFrame`
  stops and no data arrives until it is shown again, so the **first** object after a show is what
  decides how the page looks again. Start hidden (the recipe's `#hud` has `opacity: 0`): until the
  first object arrives the page cannot know whether it should be shown.

## Units

A table of values in the user's units: speed, top speed, distance, power in PS and kW, boost and a
tyre temperature.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    table {
      position: absolute; left: 40px; top: 40px; border-collapse: collapse;
      font: 18px sans-serif; color: #fff; background: rgba(16, 18, 24, 0.75); border-radius: 14px;
    }
    td { padding: 4px 16px; font-variant-numeric: tabular-nums; }
    td:first-child { color: #a0a8b8; }
  </style>
</head>
<body>
  <table id="t"></table>
  <script>
    // Values in `extras` and `session` are already in the user's units; `units` names them.
    // Distance is not: packet.distanceTraveled is always metres, so follow the speed unit.
    function rows(d) {
      const u = d.units;
      const miles = u.speed === "mph";
      const distance = miles ? d.packet.distanceTraveled / 1609.344 : d.packet.distanceTraveled / 1000;
      const e = d.extras, t = e.tireTemp;
      return [
        ["speed", e.speed.toFixed(0) + " " + u.speed],
        ["top speed", d.session.maxSpeed === null ? "-" : d.session.maxSpeed.toFixed(0) + " " + u.speed],
        ["distance", distance.toFixed(1) + (miles ? " mi" : " km")],
        ["power", e.power.toFixed(0) + " " + u.power + " / " + e.powerKw.toFixed(0) + " kW"],
        ["boost", e.boost.toFixed(2) + " " + u.boost],
        ["front left tyre", t.fl.toFixed(0) + " " + u.temperature],
      ];
    }
    function render(d) {
      if (!d) return;
      document.getElementById("t").innerHTML =
        rows(d).map(([k, v]) => "<tr><td>" + k + "</td><td>" + v + "</td></tr>").join("");
    }
    render(forza.data);
    forza.onData(render);
  </script>
</body>
</html>
```

- **Uses:** `units.*`, `extras.speed`, `extras.power`, `extras.powerKw`, `extras.boost`,
  `extras.tireTemp.fl`, `session.maxSpeed`, `packet.distanceTraveled`.
- **Try:** `--scenario freeroam --at 14` shows `276 km/h`, a top speed of `276 km/h`, `3.0 km`,
  `151 PS / 111 kW`, `0.09 bar` and `85 °C`.
- **Watch out:** the values in `extras` and `session` follow the user's settings and `units` names
  them, but **`packet.distanceTraveled` is always metres**, so the recipe follows the speed unit to
  choose km or miles. The `units.power` and `units.torque` are always `"PS"` and `"Nm"` (the app has
  no setting for them); `extras.powerKw` is the same power in kilowatts if you want it.

## Notification list

The app's short messages ("Gearbox: ON", "Calibration started"), newest at the bottom, each fading
out at the end of its life.

**The app already draws these messages itself, on top of your theme.** Use this recipe only if you
want to show them in your own look **and** the user switches the app's own off (Overlay tab,
Notifications page, *Enabled*), or to react to a message in some other way; otherwise each message
appears twice, once in your design and once as the app's pill.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #list { position: absolute; right: 40px; bottom: 40px; display: flex; flex-direction: column; gap: 8px; align-items: flex-end; }
    .note {
      padding: 8px 16px; font: 18px sans-serif; color: #fff; border-radius: 10px;
      background: rgba(16, 18, 24, 0.8); border-left: 6px solid #5b8bf0;
      transition: opacity 0.2s;
    }
    .note.on { border-left-color: #3fc380; }
    .note.off { border-left-color: #e5534b; }
    .note.hint { border-left-color: #f5c542; }
  </style>
</head>
<body>
  <div id="list"></div>
  <script>
    const list = document.getElementById("list");
    const FADE = 0.4;                                   // seconds before the end to start fading
    function render(d) {
      const ttl = d?.hud?.notificationTtlSeconds ?? 2.5;
      const items = d?.hud?.notifications ?? [];        // oldest first
      const alive = new Set(items.map((n) => String(n.id)));
      // Remove the elements of messages that are gone.
      for (const el of [...list.children]) if (!alive.has(el.dataset.id)) el.remove();
      for (const n of items) {
        // The id is the identity of a slot: a message that replaces another of its group keeps
        // the id, so the element is reused and only its text changes.
        let el = list.querySelector('[data-id="' + n.id + '"]');
        if (!el) {
          el = document.createElement("div");
          el.dataset.id = String(n.id);
          list.appendChild(el);
        }
        el.className = "note " + n.kind;
        el.textContent = n.text;
        el.style.opacity = Math.max(0, Math.min(1, (ttl - n.ageSeconds) / FADE));
      }
    }
    render(forza.data);
    forza.onData(render);
  </script>
</body>
</html>
```

- **Uses:** `hud.notifications[]` (`id`, `text`, `kind`, `ageSeconds`), `hud.notificationTtlSeconds`.
- **Try:** `--scenario freeroam --at 3` shows **Backfire: ON** and **Gearbox: ON** with green edges
  (`kind` `"on"`); `--scenario race --at 20` shows **Backfire: OFF** with a red edge (`"off"`).
  The test mode and the screenshot also show the app's own pills at the same time, so you see both.
- **Watch out:** the list holds only messages that have **not expired**, so it is empty most of the
  time. The `id` is the identity of a slot: a message that replaces an older one of the same group
  keeps its `id`, so the recipe reuses the element and only changes its text. The text is already in
  the user's language. Show a message even if you do not know its `kind` (`"on"`, `"off"`, `"info"`
  and `"hint"` exist today): here an unknown one just gets the default blue edge.

## Co-op list

The teammates in the user's co-op room, with their colour and their distance from the user.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #players {
      position: absolute; left: 40px; top: 40px; min-width: 220px; padding: 8px 4px;
      font: 18px sans-serif; color: #fff; background: rgba(16, 18, 24, 0.75); border-radius: 14px;
    }
    #players:empty { display: none; }
    .p { display: flex; align-items: center; gap: 10px; padding: 4px 14px; }
    .dot { width: 14px; height: 14px; border-radius: 50%; }
    .p.paused { opacity: 0.45; }
    .dist { margin-left: auto; color: #a0a8b8; font-variant-numeric: tabular-nums; }
  </style>
</head>
<body>
  <div id="players"></div>
  <script>
    function render(d) {
      const box = document.getElementById("players");
      box.textContent = "";                              // empty when nobody is in the room
      if (!d || !d.coop.inSession) return;
      const me = d.packet;
      for (const p of d.coop.players) {
        // A paused teammate sits at 0, 0, 0: do not measure to it.
        const dist = p.paused ? null : Math.hypot(p.x - me.positionX, p.z - me.positionZ);
        const row = document.createElement("div");
        row.className = "p" + (p.paused ? " paused" : "");
        const dot = document.createElement("span");
        dot.className = "dot";
        dot.style.background = p.color;                  // the colour the app's maps use
        const name = document.createElement("span");
        name.textContent = p.name;                       // text, never innerHTML: it is another person's name
        const far = document.createElement("span");
        far.className = "dist";
        far.textContent = dist === null ? "paused" : Math.round(dist) + " m";
        row.append(dot, name, far);
        box.appendChild(row);
      }
    }
    render(forza.data);
    forza.onData(render);
  </script>
</body>
</html>
```

- **Uses:** `coop.inSession`, `coop.players[]` (`name`, `color`, `x`, `z`, `paused`),
  `packet.positionX`, `packet.positionZ`.
- **Try:** `--scenario freeroam --at 14` shows Player 2 at `202 m`, Player 3 at `208 m` and Player 4
  at `32 m`; `--scenario pause --at 6` shows `156 m` and `80 m` and greys Player 4 out as `paused`.
- **Watch out:** the user is **not** in the list (they are `packet`). A paused teammate sits at
  `0, 0, 0` and means nothing, so measure to nobody then. The names are **other people's text**: put
  them in with `textContent`, never `innerHTML`. The list holds teammates whose data arrived within
  3 seconds, and is empty without a session.

## Minimap frame

The app draws its minimap into a circle that your page marks out and frames. This theme only
*places* it; the picture of the map itself is the app's.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    /* The app draws the map where this element is. The element itself only draws the frame. */
    #map {
      position: absolute; right: 40px; top: 40px; width: 240px; height: 240px;
      box-sizing: border-box; border-radius: 50%;            /* a circle: the map follows the CSS radius */
      border: 6px solid #ffb02e; box-shadow: 0 0 18px rgba(0, 0, 0, 0.6);
    }
    #label {
      position: absolute; right: 40px; top: 290px; width: 240px; text-align: center;
      font: bold 16px sans-serif; color: #fff; text-shadow: 0 1px 4px #000;
    }
  </style>
</head>
<body>
  <div id="map"></div>
  <div id="label">NORTH UP, 400 m</div>
  <script>
    // "below": the map sits under the page, so the orange border above covers the map's edge.
    // Anything you leave out of `settings` is the user's own minimap setting.
    const stop = forza.minimap.follow(document.getElementById("map"), {
      shape: "circle",
      layer: "below",
      settings: { view: "flat", zoom: 400, rotation: "north" },
    });
    // stop() would remove the map again.
  </script>
</body>
</html>
```

- **Uses:** `forza.minimap.follow(element, options)`, see [the minimap](api.md#the-minimap).
- **Try:** `--test-overlay ./my-recipe` (the minimap is only on the real overlay). A screenshot
  prints a note that the picture has no minimap, and shows the orange ring and the label with the
  hole where the map goes.
- **Watch out:** the map is drawn **under or over your page**, as `layer` says (`"below"` here, so the
  ring covers its rim), and it follows the CSS radius of the element, so `border-radius: 50%` makes
  it a circle. Anything you leave out of `settings` is the user's own minimap setting, so a theme
  fits any player. `follow` keeps the map on the element if the element moves or resizes.

## Settings-driven accent colour

A big number whose colour the user picks on the theme's own **settings page**. The overlay page
reads the colour; the settings page writes it; the app saves it between runs.

`theme.json`:

```json
{ "id": "accent", "name": "Accent colour", "version": "1.0",
  "pages": { "overlay": "index.html", "settings": "settings.html" }, "data": [] }
```

`index.html` (the overlay page):

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #speed {
      position: absolute; left: 40px; bottom: 40px; padding: 8px 20px;
      font: bold 64px sans-serif; color: var(--accent); background: rgba(16, 18, 24, 0.75); border-radius: 14px;
    }
  </style>
</head>
<body>
  <div id="speed">0</div>
  <script>
    const DEFAULT_ACCENT = "#ffffff";            // the default lives here, not in the saved settings
    function applySettings(values) {
      document.documentElement.style.setProperty("--accent", values.accent ?? DEFAULT_ACCENT);
    }
    applySettings(forza.settings.values);        // already filled: the first paint has the right colour
    forza.settings.onChange(applySettings);      // every change, also from the settings page

    forza.onData((d) => { document.getElementById("speed").textContent = Math.round(d?.extras?.speed ?? 0); });
  </script>
</body>
</html>
```

`settings.html` (the settings page, shown in the app's Overlay tab):

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: #191c1f; color: #e7e9ec; font: 14px sans-serif; }
    main { padding: 14px 20px; }
    .swatches { display: flex; flex-wrap: wrap; gap: 8px; margin: 8px 0 12px; }
    .swatches button { width: 32px; height: 32px; border: 2px solid #34393f; border-radius: 50%; cursor: pointer; }
    .swatches button[aria-pressed="true"] { border-color: #fff; }
    input[type="text"] { width: 90px; padding: 4px 8px; color: inherit; background: #15181b; border: 1px solid #34393f; border-radius: 4px; }
    input[aria-invalid="true"] { border-color: #e5534b; }
    :focus-visible { outline: 2px solid #5b8bf0; outline-offset: 2px; }
  </style>
</head>
<body>
  <main>
    <div>Number colour</div>
    <div class="swatches" id="swatches"></div>
    <!-- No <input type="color">: its picker opens outside the page and the app shows nothing. -->
    <input id="hex" type="text" maxlength="7" placeholder="#rrggbb" aria-label="Colour as #rrggbb">
    <button id="reset" type="button">Reset</button>
  </main>
  <script>
    const COLOURS = ["#ffffff", "#5b8bf0", "#4cc9d8", "#3fc380", "#f5c542", "#f08c3c", "#e5534b", "#c678dd"];
    const HEX = /^#[0-9a-f]{6}$/i;
    const box = document.getElementById("swatches"), hex = document.getElementById("hex");

    for (const colour of COLOURS) {
      const b = document.createElement("button");
      b.type = "button";
      b.style.background = colour;
      b.setAttribute("aria-label", colour);
      b.dataset.colour = colour;
      b.addEventListener("click", () => forza.settings.set("accent", colour));
      box.appendChild(b);
    }
    hex.addEventListener("input", () => {
      const ok = HEX.test(hex.value);
      hex.setAttribute("aria-invalid", String(!ok));
      if (ok) forza.settings.set("accent", hex.value.toLowerCase());   // an invalid value is not saved
    });
    document.getElementById("reset").addEventListener("click", () => forza.settings.reset());

    function show(values) {
      const accent = values.accent ?? "#ffffff";
      if (document.activeElement !== hex) hex.value = accent;
      for (const b of box.children) b.setAttribute("aria-pressed", String(b.dataset.colour === accent));
    }
    show(forza.settings.values);
    forza.settings.onChange(show);
  </script>
</body>
</html>
```

- **Uses:** `forza.settings.values`, `forza.settings.onChange`, `forza.settings.set`,
  `forza.settings.reset`, and `pages.settings`, see [the settings API](api.md#settings).
- **Try:** `--screenshot shot.png --theme ./my-recipe --scenario race --at 20 --settings try.json`
  with `try.json` holding `{ "accent": "#ff8800" }` draws the number in orange; without `--settings`
  it is white (the page's own default). In the app, choose the theme on the Theme page and click a swatch in the settings
  card: the overlay changes at once.
- **Watch out:** **the defaults live in the page** (`?? "#ffffff"`), not in the saved settings, so a
  new version of the theme can change a default without a migration and `reset()` just deletes the
  names. There is no `<input type="color">`: its picker opens outside the page and the app shows
  nothing, so the settings page uses buttons and a text field that checks its value
  (see [what works on the settings page](testing.md#your-settings-page-in-the-app)). The text field is
  not written over while the user is typing in it.

## Route ahead

A small map of the navigation route in front of the car: the road to the destination as a line,
the car as a triangle, and the distance left. The picture turns with the car so the road ahead
points up.

`theme.json` (it asks for the `route` kind):

```json
{ "id": "route-ahead", "name": "Route ahead", "version": "1.0",
  "pages": { "overlay": "index.html" }, "data": ["route"] }
```

`index.html`:

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <style>
    html, body { margin: 0; background: transparent; }
    #card { position: absolute; right: 40px; bottom: 40px; width: 240px; background: rgba(16, 18, 24, 0.8); border-radius: 14px; overflow: hidden; }
    canvas { display: block; }
    #info { padding: 6px 12px 8px; font: 14px sans-serif; color: #a0a8b8; font-variant-numeric: tabular-nums; }
  </style>
</head>
<body>
  <div id="card">
    <canvas id="c" width="240" height="240"></canvas>
    <div id="info">no route</div>
  </div>
  <script>
    const canvas = document.getElementById("c"), ctx = canvas.getContext("2d");
    const SCALE = 0.3;                                   // pixels per metre: the canvas shows about 400 m
    let last = null;                                     // the latest data object

    function draw() {
      const d = last, route = forza.route;
      ctx.clearRect(0, 0, 240, 240);
      const info = document.getElementById("info");
      if (!d || !route || !route.points) { info.textContent = "no route"; return; }

      // nav.progress belongs to the route with number nav.routeRev; use it only when it is this one.
      const p = d.nav.routeRev === route.rev ? d.nav.progress : null;
      const from = p ? p.segment + 1 : 0;                // the first point still ahead (points are x, z pairs)
      const pts = route.points;

      ctx.save();
      ctx.translate(120, 170);                           // the car, low in the picture
      ctx.rotate(-d.packet.yaw);                         // yaw grows clockwise from north: heading up
      const X = (x) => (x - d.packet.positionX) * SCALE;
      const Y = (z) => -(z - d.packet.positionZ) * SCALE;   // z is north, the canvas y grows downward
      ctx.beginPath();
      ctx.moveTo(0, 0);
      for (let i = from; i * 2 < pts.length; i++) ctx.lineTo(X(pts[i * 2]), Y(pts[i * 2 + 1]));
      ctx.strokeStyle = "#ff4fd8"; ctx.lineWidth = 4; ctx.lineJoin = "round"; ctx.stroke();
      if (route.destination) {
        ctx.beginPath();
        ctx.arc(X(route.destination.x), Y(route.destination.z), 6, 0, Math.PI * 2);
        ctx.fillStyle = "#ff4fd8"; ctx.fill();
      }
      ctx.restore();

      ctx.beginPath();                                   // the car: a triangle pointing up
      ctx.moveTo(120, 160); ctx.lineTo(127, 178); ctx.lineTo(113, 178); ctx.closePath();
      ctx.fillStyle = "#ffffff"; ctx.fill();

      const left = d.nav.remainingMeters;
      info.textContent = left === null ? "route" : Math.round(left) + " m to go";
    }

    forza.onData((d) => { last = d; draw(); });
    forza.onRequested("route", draw);                    // a new route: draw it at once, not at the next packet
  </script>
</body>
</html>
```

- **Uses:** `forza.route` (`points`, `rev`, `destination`), `forza.onRequested("route", …)`,
  `nav.routeRev`, `nav.progress`, `nav.remainingMeters`, `packet.positionX`, `packet.positionZ`,
  `packet.yaw`. See [Data on request](data.md#data-on-request) and the
  [coordinates](data.md#coordinates-and-directions).
- **Try:** `--scenario freeroam --at 20` (a route that the fake game's teammate set) and `--at 5`
  (the user's own route). The fake route is a fixed line that the fake car does
  not really follow, so it may run beside or behind the car; with the game it leads along the road.
- **Watch out:** `route` is **not** sent per packet. It arrives once and again when the route
  changes, so the page keeps it and redraws on `forza.onRequested("route", draw)` as well as on
  every data object. `nav.progress` belongs to the route whose number is `nav.routeRev`: use it only
  when that equals `route.rev`, as the recipe does, and else draw the whole route. The points are
  flat `[x0, z0, x1, z1, …]`; `z` is north, so the canvas `y` is `-z`; and rotating by `-yaw` puts the
  car's heading at the top (yaw grows clockwise from north).

## Ideas for free roam

Free roam has no lap times and no position, but there is a lot to show: the top speed so far
(`session.maxSpeed`) and the 0 to 100 time of the last run (`session.sprint.zeroToHundred`, `null`
until a run is done), the car's name (`car.name`) and class (`extras.carClass`), the sideways and
forward G-force (`session.gForce.current`), and the way to the destination (`nav.status`,
`nav.remainingMeters`, `nav.etaSeconds`, `nav.sharedBy` when a teammate set it). Every one of them
can be `null`: show a dash then. Try them with `--scenario freeroam`.
