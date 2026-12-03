# The data a theme receives

While the game runs, the app gives your overlay page **one data object per telemetry packet**,
about 60 times a second. In the page it is `forza.data` (the latest one) and
`forza.onData(callback)` (called for each new one). This page lists every field of that object:
its name, type, unit and meaning, and when it is `null`.

The same object, with the same names, is what the app's test mode sends, so a theme built from
this page behaves the same with fake data and with the game. Besides this object a theme can ask
for **data on request** (roads, points of interest, race lines, the navigation route, the power
curve), which is described [further down](#data-on-request); how the page reads all of it is on
[the script API page](api.md).

## How often, and from where

| What | When it changes | Where it is worked out |
|---|---|---|
| `packet`, `extras`, `units`, `language`, `hud`, `nav`, `race`, `coop`, `session`, `car` | in **every** object, one object per telemetry packet: about **60 a second** while the game is driving | the app, from the game's packets and the user's settings |
| `car.name`, `car.make`, `car.model` | when the car changes (looked up once) | the user's own game files |
| `session.*` | every packet, measured by the app for the whole session | the app |
| `roads`, `pois`, `raceLines`, `route`, `powerCurves` | **not** in the object: sent **once** after the page loaded and again only when they change | the app, on request, see [Data on request](#data-on-request) |

There are **no objects** while the game is not sending packets (menus that stop the stream, a
closed game): `forza.data` then keeps the last one, and `hud.connected` turns `false` two seconds
after the last packet. If a page needs a value that moves smoothly at the screen's frame rate,
interpolate between objects yourself; the app sends the game's values, not extra ones in between.

## How to read this page

- Field names are written as paths from the top of the object, like `packet.currentEngineRpm`
  (the `currentEngineRpm` field inside `packet`). A list is written with `[]`, like
  `hud.notifications[].text` (the `text` of each item in `hud.notifications`).
- All names are `camelCase`. Text values that name a state (`"race"`, `"ok"`) are `camelCase`
  too when they have several words (`"waitingForCar"`).
- **Missing or unknown values are `null`, never a made-up number.** Check for `null` before you
  calculate with a field that says it can be `null`. A number that cannot be computed (not a
  number, or infinite) also arrives as `null`.
- Types: *number* is any JSON number; *integer* is always whole; *bool* is `true` / `false`;
  *text* is a string. `number | null` means "a number, or `null`".
- **Times** are in seconds. **Ages** (`...AgeSeconds`) are how many seconds ago something
  happened, measured when this object was made. They get larger from one object to the next, so
  start your own animation from the moment you first see a small age.
- The object may get **new fields** in later versions of the app. Ignore fields you do not know.
  `v` changes only when something existing changes in a way that can break a theme.

## The top level

| Path | Type | Meaning |
|---|---|---|
| `v` | integer | Format version of this object. Currently `1`. Check it if you want to refuse a newer format. |
| `time` | number | Seconds on the app's own clock. Only the difference between two values means something. |
| `packet` | object | The game's telemetry packet, unchanged. See [Packet](#packet-the-games-data-unchanged). |
| `extras` | object | The packet's quirks fixed, in the user's units. See [Extras](#extras-the-packet-made-easy). |
| `units` | object | The unit names for the values in `extras`. |
| `language` | text | The user's language in the app: `"en"` or `"de"`. More may follow, so have a fallback. |
| `hud` | object | State that the app's built-in HUD works out: race or drift, events, notifications. |
| `nav` | object | Navigation status. |
| `race` | object \| null | The app's guess which race the car is in. `null` unless the theme asked for `raceLines`. See [`race`](#race-which-race-the-car-is-in). |
| `coop` | object | Co-op teammates. |
| `session` | object | What the app has measured this session: maxima, G-force, 0 to 100 km/h time. See [`session`](#session-what-the-app-has-measured). |
| `car` | object | Which car it is, with its name. See [`car`](#car-which-car-it-is). |

## Packet quirks you must know

`packet` is the raw data Forza sends. It has these traps, which `extras` solves for you:

- **Speed** is in metres per second. **Power** is in watts. **Torque** is in newton metres.
  **Tyre temperatures** are in **degrees Fahrenheit**. **Boost** is in PSI.
- **`packet.lapNumber` counts from 0.** The first lap is `0`. Use `extras.lap` (from 1).
- **`packet.racePosition` is `0` in free roam** (no race). Use `extras.position`, which is
  `null` then.
- **`packet.engineMaxRpm` is `0` in menus and while paused.** Dividing by it gives nothing
  useful. Use `extras.maxRpm`, which is `null` then.
- **In a drift event the lap fields are drift scores.** `packet.currentLap` is the live score
  and `packet.bestLap` the event's high score, in points. There is no flag in the packet; the
  app works it out and tells you in `hud.mode` (`"race"` or `"drift"`). `extras.currentLapTime`
  and the other lap times are `null` in a drift event, and `hud.drift` holds the score.
- **Lap times are `0` when they do not apply** (free roam, no best lap yet). `extras` turns
  that `0` into `null`.
- **A paused game or a loading screen** sends a position of 0, 0, 0 and no rotation, or
  `packet.isRaceOn` of `0`. `hud.paused` tells you.
- **Packets arrive only while the game is driving.** Between them, `forza.data` keeps the last
  object. `hud.connected` goes `false` two seconds after the last packet.
- The axes of the car-local fields (`acceleration*`, `velocity*`, `angularVelocity*`) are
  X right, Y up, Z forward.

## Coordinates and directions

One world, used by the packet, the co-op players and every list of points:

- **`x` and `z` lie on the ground, `y` is the height**, all in metres. Seen from above, the way the
  app's maps draw it, **`x` grows to the right (east) and `z` grows up the map (north)**. A height
  is in the same metres as `y`.
- **Yaw is measured from the `z` direction, growing toward `x`**: `0` faces along `+z` (north on
  the map), `π/2` along `+x` (east), and so on clockwise seen from above. It is in radians and can
  be negative (about -π to π; wrap it yourself if you need 0 to 2π). A map that should turn with
  the car rotates by `-yaw`.
- **The car-local fields** (`acceleration*`, `velocity*`, `angularVelocity*`) are in the car's own
  axes: X right, Y up, Z forward.
- **Positions in the on-request kinds are the same world.** To draw them like the app's map, use
  the same scale for both axes and flip `z` (screen `y` grows downward).

## `packet`: the game's data, unchanged

Every field of the game's packet, with the game's own units. The four-wheel fields come with
the suffix `Fl` (front left), `Fr` (front right), `Rl` (rear left), `Rr` (rear right).

### Session and engine

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `packet.isRaceOn` | integer | | `1` while driving, `0` in menus and when stopped. |
| `packet.timestampMs` | integer | ms | The game's clock. Wraps around to 0 after a while. |
| `packet.engineMaxRpm` | number | rpm | Engine's limit. `0` in menus and while paused. |
| `packet.engineIdleRpm` | number | rpm | Idle speed. |
| `packet.currentEngineRpm` | number | rpm | Current engine speed. Can be `0` for an electric car at a standstill. |
| `packet.numCylinders` | integer | | Cylinder count. `0` for an electric car. |

### Motion

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `packet.accelerationX`, `packet.accelerationY`, `packet.accelerationZ` | number | m/s² | Acceleration, car-local (X right, Y up, Z forward). |
| `packet.velocityX`, `packet.velocityY`, `packet.velocityZ` | number | m/s | Velocity, car-local. |
| `packet.angularVelocityX`, `packet.angularVelocityY`, `packet.angularVelocityZ` | number | rad/s | Rotation speed (X pitch, Y yaw, Z roll). |
| `packet.yaw`, `packet.pitch`, `packet.roll` | number | rad | Orientation. All three exactly `0` means a paused or loading game. |
| `packet.positionX`, `packet.positionY`, `packet.positionZ` | number | m | World position. Y is height. All `0` when paused. |
| `packet.speed` | number | m/s | Speed. Use `extras.speed` for km/h or mph. |
| `packet.distanceTraveled` | number | m | Total distance driven. |

### Wheels and suspension

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `packet.normalizedSuspensionTravelFl`, `packet.normalizedSuspensionTravelFr`, `packet.normalizedSuspensionTravelRl`, `packet.normalizedSuspensionTravelRr` | number | 0 to 1 | Suspension travel: `0` fully stretched, `1` fully compressed. |
| `packet.suspensionTravelMetersFl`, `packet.suspensionTravelMetersFr`, `packet.suspensionTravelMetersRl`, `packet.suspensionTravelMetersRr` | number | m | Suspension travel in metres. |
| `packet.tireSlipRatioFl`, `packet.tireSlipRatioFr`, `packet.tireSlipRatioRl`, `packet.tireSlipRatioRr` | number | ratio | Wheel slip: `0` is full grip, above 1 (or below -1) the tyre has lost grip. |
| `packet.tireSlipAngleFl`, `packet.tireSlipAngleFr`, `packet.tireSlipAngleRl`, `packet.tireSlipAngleRr` | number | | Slip angle: `0` is full grip, above 1 grip is lost. |
| `packet.tireCombinedSlipFl`, `packet.tireCombinedSlipFr`, `packet.tireCombinedSlipRl`, `packet.tireCombinedSlipRr` | number | | Combined slip: `0` is full grip, above 1 grip is lost. |
| `packet.wheelRotationSpeedFl`, `packet.wheelRotationSpeedFr`, `packet.wheelRotationSpeedRl`, `packet.wheelRotationSpeedRr` | number | rad/s | How fast each wheel turns. |
| `packet.wheelOnRumbleStripFl`, `packet.wheelOnRumbleStripFr`, `packet.wheelOnRumbleStripRl`, `packet.wheelOnRumbleStripRr` | integer | | `1` if the wheel is on a rumble strip, else `0`. |
| `packet.wheelInPuddleFl`, `packet.wheelInPuddleFr`, `packet.wheelInPuddleRl`, `packet.wheelInPuddleRr` | integer | | `1` if the wheel is in a puddle, else `0`. |
| `packet.surfaceRumbleFl`, `packet.surfaceRumbleFr`, `packet.surfaceRumbleRl`, `packet.surfaceRumbleRr` | number | | How rough the surface under the wheel is (no unit; made for force feedback). |
| `packet.tireTempFl`, `packet.tireTempFr`, `packet.tireTempRl`, `packet.tireTempRr` | number | °F | Tyre temperature in **Fahrenheit**. Use `extras.tireTemp` for the user's unit. |

### Car

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `packet.carOrdinal` | integer | | The game's id for the car model. |
| `packet.carClass` | integer | | `0` D, `1` C, `2` B, `3` A, `4` S1, `5` S2, `6` R, `7` X. Use `extras.carClass` for the letter. `0` while paused. |
| `packet.carPerformanceIndex` | integer | | 100 (worst) to 999 (best). `0` while paused. |
| `packet.drivetrainType` | integer | | `0` front-wheel drive, `1` rear-wheel, `2` all-wheel. Use `extras.drivetrain` for the name. |
| `packet.carGroup` | integer | | The game's car group id. |
| `packet.smashableVelDiff` | number | m/s | Speed lost in the latest collision with a smashable object. |
| `packet.smashableMass` | number | kg | Mass of the smashable object the car hit last. |
| `packet.power` | number | W | Engine power in **watts**. Use `extras.power` for PS. |
| `packet.torque` | number | N·m | Engine torque. This is already in newton metres. |
| `packet.boost` | number | PSI | Turbo or supercharger boost above air pressure, in **PSI**. Use `extras.boost` for the user's unit. |
| `packet.fuel` | number | 0 to 1 | Fuel: `0` empty, `1` full. |

### Laps and race

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `packet.bestLap` | number | s (or points) | Best lap time. In a drift event it is the event's high score. `0` if none. |
| `packet.lastLap` | number | s | Time of the last finished lap. `0` if none. |
| `packet.currentLap` | number | s (or points) | Time of the current lap. In a drift event it is the live drift score. |
| `packet.currentRaceTime` | number | s | Seconds since driving started. |
| `packet.lapNumber` | integer | | Current lap, **counted from 0**. Use `extras.lap`. |
| `packet.racePosition` | integer | | Race position, 1 is first. **`0` in free roam.** Use `extras.position`. |

### Driver inputs

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `packet.accel` | integer | 0 to 255 | Throttle pedal. |
| `packet.brake` | integer | 0 to 255 | Brake pedal. |
| `packet.clutch` | integer | 0 to 255 | Clutch pedal. |
| `packet.handBrake` | integer | 0 to 255 | Handbrake. |
| `packet.gear` | integer | | `0` is reverse, `1` and up are the forward gears. Anything above `10` means neutral in the app's HUD. Use `extras.gear` for the label. |
| `packet.steer` | integer | -127 to 127 | Steering: `-127` full left, `0` straight, `127` full right. |
| `packet.normalizedDrivingLine` | integer | -127 to 127 | Where the car is compared with the racing line. |
| `packet.normalizedAiBrakeDifference` | integer | -127 to 127 | Difference between the driver's braking and the game's suggested braking for the racing line. |

## `extras`: the packet made easy

Values the app has fixed up so a theme does not have to. They follow the user's unit settings
(names in `units`).

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `extras` | object | | The group. |
| `extras.lap` | integer | | Current lap, counted from **1**. |
| `extras.position` | integer \| null | | Race position (1 is first). `null` in free roam. In a drift event it is the event's standing. It is already set during a race's **countdown**, while `extras.currentLapTime` is still `null`: a position does not mean the lap timer runs; use `currentLapTime` for that. |
| `extras.gear` | text | | `"R"` reverse, `"N"` neutral, or `"1"` to `"10"`. The game reports neutral for a moment in **every** gear change, so a gear shown straight from here flickers to `"N"` while the driver shifts: for a gear display use `extras.gearHeld`. |
| `extras.gearHeld` | text | | The last gear that was **not** neutral: `"R"` reverse or `"1"` to `"10"`, never `"N"`. While the car is really in neutral (stopped with the gearbox in neutral) it keeps the gear before. It is `"1"` until the first real gear has been seen (after the app starts, and again for a new car), so a theme never needs to filter it. Menus, the pause and loading screens do not change it. Use it for the big gear digit; use `extras.gear` when you want to react to neutral itself. *Why:* every theme author would otherwise write the same hold-the-last-gear code and get the start-up case wrong. |
| `extras.rpmSmooth` | number | rpm | `packet.currentEngineRpm` smoothed so a needle or a number does not jitter, **without** lagging behind the engine: the filter is strong while the rpm is nearly steady and almost off while it moves fast (a rev, a shift); small jitter does not open it, so it trails slightly on a slow climb but not on fast revs. The real time between packets is used. It is never below `0` and never `NaN`. It takes the raw value as it is for the first packet, after a gap of a quarter second or more (pause, reconnect), and for a new car, instead of gliding there from a stale value. Use it for what is **drawn** (needle, bar, digits); compare against `hud.shiftRpm` and `hud.redlineRpm` with the raw `packet.currentEngineRpm`, which is a little ahead of it while the rpm moves. *Why:* a fixed average that is calm enough at idle lags on every rev, one that follows a rev jitters at idle; making the strength depend on the speed of change gives both. |
| `extras.maxRpm` | number \| null | rpm | The engine's rpm limit. `null` in menus and while paused. |
| `extras.speed` | number | `units.speed` | Speed in km/h or mph, as the user chose. |
| `extras.tireTemp` | object | `units.temperature` | Tyre temperatures in °C or °F, as the user chose. |
| `extras.tireTemp.fl` | number | `units.temperature` | Front left. |
| `extras.tireTemp.fr` | number | `units.temperature` | Front right. |
| `extras.tireTemp.rl` | number | `units.temperature` | Rear left. |
| `extras.tireTemp.rr` | number | `units.temperature` | Rear right. |
| `extras.power` | number | `units.power` | Engine power in PS (metric horsepower). |
| `extras.powerKw` | number | kW | Engine power in kilowatts. |
| `extras.boost` | number | `units.boost` | Boost in bar or PSI, as the user chose. Negative values are vacuum. |
| `extras.forcedInduction` | boolean \| null | | The car has a turbo or a supercharger. It turns `true` when the app has seen boost above 1 PSI in a race packet of this car (a car without forced induction sits at or below 0 PSI), stays `true` for the car, and starts over for another one. `false` therefore means "not seen yet": a turbo car that has not been under load reads `false` until the first boost. `null` until a race packet of the current car has come (the app just started, or a new car in the menus). It does not depend on the user's "Forced induction detection" setting of the Power Curve tab: that only decides whether the app's own graphs hide the boost line. Use it to show or hide a boost gauge. |
| `extras.currentLapTime` | number \| null | s | Time of the current lap. `null` in a drift event, and when the game reports 0. |
| `extras.bestLapTime` | number \| null | s | Best lap time. `null` in a drift event or when there is none yet. |
| `extras.lastLapTime` | number \| null | s | Last finished lap's time. `null` in a drift event or when there is none yet. |
| `extras.carClass` | text \| null | | Class letter: `"D"`, `"C"`, `"B"`, `"A"`, `"S1"`, `"S2"`, `"R"` or `"X"`. `null` if unknown. |
| `extras.drivetrain` | text \| null | | `"FWD"`, `"RWD"` or `"AWD"`. `null` if unknown. |

## `units` and `language`

The names of the units used by the values in `extras`. Show them next to your numbers.

| Path | Type | Meaning |
|---|---|---|
| `units` | object | The group. |
| `units.speed` | text | `"km/h"` or `"mph"`. |
| `units.temperature` | text | `"°C"` or `"°F"`. |
| `units.boost` | text | `"bar"` or `"PSI"`. |
| `units.power` | text | Always `"PS"`. The app has no power unit setting. |
| `units.torque` | text | Always `"Nm"`. The app has no torque unit setting; `packet.torque` is already in this unit. |

`language` (see the top level) is the user's language, for texts your theme writes itself.

## `hud`: what the built-in HUD works out

The app's own HUD tracks these things from the packets. A theme gets them ready made.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `hud` | object | | The group. |
| `hud.mode` | text | | `"race"` or `"drift"`. In `"drift"`, `packet.currentLap` and `packet.bestLap` are scores (see the quirks above). It changes to `"drift"` once the score rises like a score (about 1.5 s into an event) and back to `"race"` only when a lap timer runs again (about 1 s into a race). **It does not change when a drift event ends**: free roam sends no timer, so `hud.mode` stays `"drift"` with a score of 0 until the next race. Do not use it alone as "a drift event is running": see [Drifting now, or over?](#drifting-now-or-over). |
| `hud.visible` | bool | | Whether the HUD should be on screen right now. It is `false` when the user hid it with the Hide HUD key, in menus and pause, when no packets arrive, and (if the user chose that) when the game is not the focused window. A theme normally draws only while this is `true`. |
| `hud.connected` | bool | | A packet arrived within the last 2 seconds. |
| `hud.paused` | bool | | The game is paused, in a menu or on a loading screen. |
| `hud.hidden` | bool | | The Hide HUD key is switched on. Already included in `hud.visible`. |
| `hud.redlineRpm` | number | rpm | The rpm where the user wants the redline warning (the built-in HUD turns its rev bar red there). Use it for a redline colour or zone, **not** for a shift light. `0` while the game reports no engine data (menus, pause): compare only when it is above 0. |
| `hud.shiftRpm` | number | rpm | The rpm where the user's automatic gearbox shifts up at full throttle, and where the built-in HUD flashes its shift cue. **Use it for a shift light**: `packet.currentEngineRpm >= hud.shiftRpm`. It is a setting of its own, not a step after the redline: with the defaults it is above `hud.redlineRpm`, but the user can move either. `0` while the game reports no engine data: compare only when it is above 0. See the recipe [gear and shift light](recipes.md#gear-and-shift-light). |
| `hud.lapDelta` | number \| null | s | Current lap time minus the best lap's time at the same spot. Negative means ahead. `null` without a best lap, past the best lap's distance, and in a drift event. |
| `hud.gearboxMode` | text \| null | | `"street"`, `"sport"` or `"race"` while the app's automatic gearbox is on; `null` when it is off. |
| `hud.notificationTtlSeconds` | number | s | How long a notification should stay visible. |

### Drift: `hud.drift`

`null` unless `hud.mode` is `"drift"`, and `hud.mode` stays `"drift"` after an event ends (see
[Drifting now, or over?](#drifting-now-or-over) below the table).

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `hud.drift` | object \| null | | The group. |
| `hud.drift.score` | number | points | The live drift score. |
| `hud.drift.best` | number | points | The event's high score. |
| `hud.drift.windowAgeSeconds` | number \| null | s | Age of the running gain window (the stretch whose points are summed into one "+N"). `null` while the game is paused. |
| `hud.drift.intervalSeconds` | number | s | Length of that window, from the user's settings. |
| `hud.drift.chip` | object \| null | | The most recently closed gain window. `null` before the first. It is **never cleared**: it stays after the event ended, and into the next event until its first window closes. Show it only while an event runs and its `ageSeconds` is small (see below). |
| `hud.drift.chip.gain` | number | points | Points gained in that window. Can be `0`. |
| `hud.drift.chip.ageSeconds` | number | s | Time since the window closed. It grows with every object, also when no event runs, so a "+N" that fades out uses it. |
| `hud.drift.lastRiseAgeSeconds` | number \| null | s | Time since the score last went up. `null` before the first rise. |

#### Drifting now, or over?

`hud.drift` is an object whenever `hud.mode` is `"drift"`, and that stays so after the event ended.
Then `hud.drift.score` and `hud.drift.best` are `0` (the game sends 0 when no event runs; the app
passes the number on) and `hud.drift.chip` still holds the last window of the event, with an
`ageSeconds` that keeps growing. In the test mode's `drift` scenario at 28 s, three seconds after the
event ended, `hud.mode` is `"drift"`, `score` and `best` are `0`, and `chip` is `{"gain": 5436.061,
"ageSeconds": 7.83}`. So:

- **An event is running now** when `hud.drift !== null && hud.drift.score > 0`. **There is no event**
  (never drifted, ended, or the score was reset) when `hud.drift` is `null` or its `score` is `0`:
  draw nothing, not a "0". A theme that checks only `hud.mode` keeps showing a zero score and an
  old "+N" after every event.
- **`hud.drift.chip` means something only for a moment.** It is the last closed window (the app sums
  the points of each window of `hud.drift.intervalSeconds`, 5 s by default, into one "+N"). It is
  never cleared: it is an old one after the event ended and in the next event until its first window
  has closed, and while `hud.mode` is `"drift"` the windows go on closing every
  `intervalSeconds`, with a `gain` of `0` when nothing was scored. Show it only when an event is
  running **and** `chip.ageSeconds` is below a few seconds (the recipe [drift
  score](recipes.md#drift-score) uses 2) **and** `chip.gain` is above 0.
- `hud.mode` goes back to `"race"` when a race timer runs again; `hud.drift` is `null` then.

### Events: `hud.events`

How long ago each thing happened, to start animations from. `null` means "not seen yet".

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `hud.events` | object | | The group. |
| `hud.events.placeChange` | object \| null | | The latest change of race position. `null` if none yet. |
| `hud.events.placeChange.gained` | bool | | `true` if the car moved up, `false` if it dropped back. |
| `hud.events.placeChange.ageSeconds` | number | s | Time since the change. |
| `hud.events.lapCompletedAgeSeconds` | number \| null | s | Time since a lap was finished. The finished lap's time is `extras.lastLapTime`. |
| `hud.events.gearChangedAgeSeconds` | number \| null | s | Time since the last gear change. |
| `hud.events.pausedForSeconds` | number \| null | s | How long the current pause has lasted. `null` while the game runs. |

### Notifications: `hud.notifications`

Short messages the app shows for a moment ("Gearbox ON", "Shift at redline"). The list holds
only those that have not expired, oldest first; it is empty most of the time. The text is
already in the user's language.

**The app draws these messages itself**, on top of every theme, with the user's own Notifications
settings (on or off, where they sit, how big): a theme does not have to show them and **should not
draw them again** unless it has a reason (a message would then be on the screen twice). The list is
still here for a theme that wants to react to a message (a flash, an icon), or to show the text in
its own look when the user has switched the app's own pills off.
They are drawn over the theme's picture and over the minimap it placed, and they follow the same
rules as the rest of the HUD: hidden in pause and menus, with the Hide HUD key and, if the user set it, when the game
window is not in front.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `hud.notifications` | list | | The messages, oldest first. |
| `hud.notifications[].id` | integer | | A number that grows with each new message. A message that replaces an earlier one of the same group keeps that one's `id`, so use it as the identity of a slot. |
| `hud.notifications[].group` | text | | What it is about: `"calibration"`, `"gearbox"`, `"gearboxMode"` or `"backfire"`. A new message replaces the live one of the same group. |
| `hud.notifications[].text` | text | | The message, already translated. |
| `hud.notifications[].kind` | text | | `"on"` (something switched on), `"off"`, `"info"` (a change or status) or `"hint"` (a nudge to do something). |
| `hud.notifications[].ageSeconds` | number | s | Time since the message was last written. |

## `nav`: navigation status

Whether the user is being guided to a destination, and how far it is. The shape of the route
(the line itself) is not part of this object: ask for `route` ([Data on request](#data-on-request))
and use `nav.routeRev` and `nav.progress` to see where on it the car is.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `nav` | object | | The group. |
| `nav.active` | bool | | A route is being followed right now (`nav.status` is `"ok"`). |
| `nav.status` | text | | One of: `"idle"` (no destination), `"waitingForCar"` (destination set, no driving data yet), `"routing"` (working out the route), `"ok"` (following a route), `"noRoadNear"` (no usable road near the car or the destination), `"unreachable"` (no connection with the chosen road types), `"noRoadData"` (the app has no road data), `"pausedRace"` (in a race, navigation rests), `"arrived"`. |
| `nav.remainingMeters` | number \| null | m | Distance still to drive. `null` when there is no route. |
| `nav.totalMeters` | number \| null | m | Length of the whole route. `null` when there is no route. |
| `nav.etaSeconds` | number \| null | s | Estimated time left, at assumed road speeds (a rough figure). `null` when there is no route. |
| `nav.sharedBy` | text \| null | | The name of the teammate who set the destination, if it came from the co-op room; `null` for the user's own destination. |
| `nav.routeRev` | integer \| null | | The number of the route this object's `nav.progress` belongs to: `route.rev` of the `route` data. `null` when there is no route. Use it to know that the `route` you hold is the right one. |
| `nav.progress` | object \| null | | Where the car is on the route. `null` when there is no route. |
| `nav.progress.segment` | integer | | The car is on the piece from `route.points` point `segment` to the next one (counting points, not numbers: point `n` is entries `2n` and `2n + 1`). |
| `nav.progress.t` | number | | How far along that piece, 0 (at its start) to 1 (at its end). |

## `race`: which race the car is in

The app's guess which of the races on the map the car is driving in. The telemetry carries no
race id, so the app works it out from where the car is and how it moves (the same guess the maps
use to show "the current race"). **It is `null` unless the theme asked for `raceLines`** (see
[Data on request](#data-on-request)): the guess needs the race lines, which a theme that does not
want them must not make the app load.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `race` | object \| null | | The group. `null` unless the manifest lists `raceLines`. |
| `race.route` | integer \| null | | The `id` of the race line in `raceLines.items[]` that fits. `null` outside a race, while no race line fits, or while the race lines are not there yet. |
| `race.certain` | bool | | `true` once the app is sure of the pick; `false` while it is a guess between races that start the same way, and when `race.route` is `null`. |

## `coop`: teammates

The other players in the user's co-op session. The user themselves are not in the list: their
data is in `packet`. The object never contains room or join codes, addresses or player ids.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `coop` | object | | The group. |
| `coop.inSession` | bool | | A co-op session is running. |
| `coop.players` | list | | The teammates whose data arrived within the last 3 seconds. Empty without a session. |
| `coop.players[].name` | text | | The player's name. |
| `coop.players[].hue` | number | degrees | Identity colour as a hue, 0 to 360. |
| `coop.players[].color` | text | | The same colour as a CSS colour like `"#6bdafd"`, as the app's maps draw it. |
| `coop.players[].x` | number | m | World position, east-west. Same space as `packet.positionX`. |
| `coop.players[].y` | number | m | Height. |
| `coop.players[].z` | number | m | World position, north-south. Same space as `packet.positionZ`. |
| `coop.players[].heading` | number | rad | Direction the car faces (the packet's yaw). |
| `coop.players[].paused` | bool | | The teammate's game is paused. Their position is then 0, 0, 0 and means nothing. |

## `session`: what the app has measured

Numbers the app collects while the user drives, the same ones its Dashboard shows. They are
measured by the app itself for every packet, also while the app's window is covered by the game,
so you can draw them at any time without keeping your own record.

**When they start over.** The maxima (`session.max*`) and the `session.sprint` times start over
when the user changes car (a new `car.ordinal`); a loading screen or menu, which reports no car,
does not count as a change. The `session.gForce` values do **not** start over on a car change:
they drop to `null` by themselves when no stronger pull has come for 5 seconds. Nothing is
recorded in menus or while the game is paused, and the maxima only collect while the car moves
(faster than about 0.4 km/h). Nothing is kept between runs of the app.

Every maximum is `null` until a value has been recorded.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `session` | object | | The group. |
| `session.maxSpeed` | number \| null | `units.speed` | Highest speed of this car. |
| `session.maxPower` | number \| null | `units.power` | Highest engine power of this car, in PS. |
| `session.maxPowerKw` | number \| null | kW | The same, in kilowatts. |
| `session.maxTorque` | number \| null | `units.torque` | Highest torque of this car, in Nm. |
| `session.maxBoost` | number \| null | `units.boost` | Highest boost of this car. |
| `session.minBoost` | number \| null | `units.boost` | Lowest boost of this car: **negative** (vacuum) for most cars. Collected the same way as the maxima (while the car moves, race packets only, starts over for another car). `null` until something was recorded; unlike the maxima a recorded `0` is a value, because the lowest boost may legitimately be `0` or below, so a theme must test `!== null`, not "greater than 0". Together with `session.maxBoost` it gives the gauge's range. |

### G-force: `session.gForce`

In multiples of the earth's gravity (1 g is 9.81 m/s²), worked out from the packet's
acceleration. The signs follow the car: positive lateral is to the right, positive longitudinal
is forward (speeding up), positive vertical is up.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `session.gForce` | object | | The group. |
| `session.gForce.current` | object | | G-force right now. Always numbers. |
| `session.gForce.current.lateral` | number | g | Sideways. |
| `session.gForce.current.longitudinal` | number | g | Forward (positive) or braking (negative). |
| `session.gForce.current.vertical` | number | g | Up or down, for bumps and jumps. |
| `session.gForce.peak` | object \| null | | The strongest combined sideways and forward pull lately, with its signs. It is replaced by a stronger one at once and cleared when no stronger one came for 5 seconds. `null` while there is none. |
| `session.gForce.peak.lateral` | number | g | The sideways part at that moment. |
| `session.gForce.peak.longitudinal` | number | g | The forward part at that moment. |
| `session.gForce.max` | object | | The largest values, without sign. Cleared together with `peak`. Small values are ignored as noise: each field stays `null` until it passes its limit. |
| `session.gForce.max.lateral` | number \| null | g | Largest sideways force (limit 0.5 g). |
| `session.gForce.max.longitudinal` | number \| null | g | Largest forward or braking force (limit 0.1 g). |
| `session.gForce.max.vertical` | number \| null | g | Largest up or down force (limit 0.2 g). |

### Sprint times: `session.sprint`

The app times the car's acceleration through speed steps on its own, whenever the car sets off
from nearly standstill (below 5 km/h): the 0 to 100 km/h run starts when the car passes 5 km/h
and ends at 100 km/h. The next steps start when the car passes 100, 200, 300 and 400 km/h. Each
value is the time of **that step alone** in seconds (add them up for 0 to 200 and so on). A
value is `null` until its step is done, and also again from the moment a new run starts. The
steps are always in km/h, whatever speed unit the user chose.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `session.sprint` | object | | The group. |
| `session.sprint.zeroToHundred` | number \| null | s | From setting off to 100 km/h. |
| `session.sprint.hundredToTwoHundred` | number \| null | s | From 100 to 200 km/h. |
| `session.sprint.twoHundredToThreeHundred` | number \| null | s | From 200 to 300 km/h. |
| `session.sprint.threeHundredToFourHundred` | number \| null | s | From 300 to 400 km/h. |
| `session.sprint.fourHundredToFiveHundred` | number \| null | s | From 400 to 500 km/h. |

## `car`: which car it is

The car the game last reported. The name comes from the user's own game installation, so it is
`null` when the app cannot find the game (or does not know the car): show `packet.carOrdinal` or
nothing then. The app only looks the name up when the car changes, so the object is cheap to
read on every packet. The name follows the user's language (`language`).

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `car` | object | | The group. |
| `car.ordinal` | integer \| null | | The game's id of the car (the same as `packet.carOrdinal`, but it stays on the last car through menus and loading screens, which report 0). `null` before the first car. |
| `car.name` | text \| null | | Make and model as the game writes them, for example `"Acme Roadster"`. `null` if unknown. |
| `car.make` | text \| null | | The maker alone. `null` if unknown. |
| `car.model` | text \| null | | The model alone. `null` if unknown. |

## Data on request

Some data is big or rarely changes: the roads, the points of interest, the race lines, the shape
of the navigation route, the power curve of the car. It is **not** in the per-packet object.
A theme asks for it by name in `theme.json`:

```json
{ "data": ["roads", "pois", "raceLines", "route", "powerCurves"] }
```

Only the names listed are sent. A theme without `data` gets none of it, and a name that is not
one of the five makes the theme invalid (the app shows the reason on the Theme page).

- **When.** Each requested kind is sent **once**, when the page has loaded, and again **only when
  its content changed**. After the page reloads (the theme's files changed in test mode, the
  helper restarted) every kind is sent again once. It is never sent per frame, so keep the value
  and draw from it; do not expect it with every packet.
- **Where.** Read the latest value from `forza.roads`, `forza.pois`, `forza.raceLines`,
  `forza.route` and `forza.powerCurves`. Each is `null` until the kind arrived, and **stays `null`
  for a kind the manifest did not list**. `forza.onRequested(kind, callback)` calls you for every
  delivery (not for the current value) and returns a function that stops it. Each value is
  replaced as a whole; the page may not change it.
- **Order.** The kinds can arrive in any order, in particular after a delivery of
  `forza.data` that is already there. Draw what you have and draw again when more arrives.
- **Coordinates.** `x` and `z` are the game's world coordinates in metres, the same as
  `packet.positionX` and `packet.positionZ`; `y` is the height in metres, the same as
  `packet.positionY`. A list of points is **flat**: `[x0, z0, x1, z1, ...]`, with one entry in a
  parallel `heights` list per point (`null` where the height is not known). Positions have one
  decimal (10 cm).
- **`source`.** Says where the data comes from: `"game"` (the user's own game files and driving),
  `"sample"` (a small built-in sample, see below) or, for `roads`, `pois` and `raceLines`, `"none"`
  (the app has no game files: the lists are empty).
- **Test mode and screenshots** give the **sample** (`"source": "sample"`) unless started with
  `--real-map`: a small made-up map with roads of every type that cross each other, nine points
  of interest, one race line (the loop the fake car drives) and the fake car's power curve; the
  route is the test mode's fake route, laid on the sample's roads. The fake car drives along
  those roads, so a theme's road drawing is tested. It is the same on every machine, so a
  screenshot of a theme is the same everywhere. `--real-map` gives the user's real game data
  instead, and the car then drives a fixed route over the real roads. Without a game install
  `--real-map` falls back to the sample, for the car as well.
- **Never in it:** file paths, user or computer names, join and room codes, addresses, and the map
  picture, terrain and icon data. The only free text is a point of interest's `name` (letters,
  digits, `_`, `-` and spaces) and a teammate's name.

### `roads`: the roads of the map

The roads the way the app's own maps draw them, **bottom to top**: draw them in the order given and
you get the same stacking as the app's maps (a tunnel under a road, a highway over it). Turnarounds
(short links that only the game's computer-driven cars use to turn back) are left out, as on the app's maps.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `roads` | object | | The kind. |
| `roads.source` | text | | `"game"`, `"sample"` or `"none"`. |
| `roads.lines` | list | | One entry per piece of road. About 1 500 lines with 40 000 points on the real map (about 0.9 MB of text). |
| `roads.lines[].type` | text | | `"road"`, `"offroad"`, `"other"`, `"trail"`, `"crosscountry"`, `"tunnel"`, `"highway"`, `"jump"` or `"unset"` (an edge the road types do not name). A `"jump"` is a one-way line from take-off to landing and always has two points. |
| `roads.lines[].points` | list of numbers | m | The line as `[x0, z0, x1, z1, ...]`. |
| `roads.lines[].heights` | list | m | The height of each point: one entry per point, `null` where unknown. |

### `pois`: points of interest

The markers the app's maps show (barn finds, car meets, fast travel, houses, speed traps, race
starts, and so on), without their icons. A theme that wants an icon draws its own.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `pois` | object | | The kind. |
| `pois.source` | text | | `"game"`, `"sample"` or `"none"`. |
| `pois.items` | list | | One entry per point of interest. About 5 600 on the real map (0.6 MB of text). |
| `pois.items[].category` | text | | The kind of point, the game's own id: `"barn_find"`, `"car_meet"`, `"fast_travel"`, `"speed_zone"`, `"race_pin"` and so on (about 40; ignore the ones you do not know). |
| `pois.items[].name` | text | | The game's short name for it, cleaned to letters, digits, `_`, `-` and spaces. Not meant to be shown. |
| `pois.items[].number` | integer \| null | | The game's number for it: for a race pin the race's `id` in `raceLines.items[]`, for a speed trap or zone its number on the map. `null` if it has none. |
| `pois.items[].x` | number | m | World x. |
| `pois.items[].y` | number \| null | m | Height. `null` if unknown. |
| `pois.items[].z` | number | m | World z. |
| `pois.items[].gate` | list \| null | m | For speed traps and zones the line to cross, `[leftX, leftZ, rightX, rightZ]`. `null` for every other point. |

### `raceLines`: the racing lines

The line of each race on the map, as the app draws it.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `raceLines` | object | | The kind. |
| `raceLines.source` | text | | `"game"`, `"sample"` or `"none"`. |
| `raceLines.items` | list | | One entry per race (176 on the real map, 182 000 points in all). Large: about 3.7 MB of text, so keep it and do not rebuild it every frame. |
| `raceLines.items[].id` | integer | | The game's route number; `race.route` and a race pin's `pois.items[].number` use the same numbers. |
| `raceLines.items[].circuit` | bool | | The race is laps of a circuit, not a point-to-point run. |
| `raceLines.items[].closed` | bool | | The line ends where it starts. |
| `raceLines.items[].class` | text \| null | | The kind of race when known: `"asphaltP2p"`, `"asphaltCircuit"`, `"crosscountryP2p"`, `"crosscountryCircuit"`, `"mixedsurfaceP2p"`, `"mixedsurfaceCircuit"`, `"dragracing"`, `"streetracing"`, `"touge"` or `"midnightBattle"`. `null` otherwise. |
| `raceLines.items[].lengthMeters` | number | m | Length of one lap or run. |
| `raceLines.items[].start` | object | m | Where the race starts: `x`, `y`, `z`. |
| `raceLines.items[].start.x` | number | m | World x. |
| `raceLines.items[].start.y` | number \| null | m | Height. |
| `raceLines.items[].start.z` | number | m | World z. |
| `raceLines.items[].finish` | object | m | Where it ends: `x`, `y`, `z` (the same as `start` for a circuit). |
| `raceLines.items[].finish.x` | number | m | World x. |
| `raceLines.items[].finish.y` | number \| null | m | Height. |
| `raceLines.items[].finish.z` | number | m | World z. |
| `raceLines.items[].points` | list of numbers | m | The centre line about every 5 m, `[x0, z0, x1, z1, ...]`. |
| `raceLines.items[].heights` | list | m | The height of each point, `null` where unknown. |

### `route`: the navigation route

The route the app's navigation follows, as a line. It is sent again when the route is worked out
again (the user moved the destination, took another road, a teammate set one). While the car
drives along it nothing is sent: `nav.progress` in every `forza.data` says how far the car is, and
`nav.routeRev` says which route that is.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `route` | object | | The kind. |
| `route.source` | text | | `"game"`, or `"sample"` in test mode and screenshots. |
| `route.rev` | integer | | The route's number; it grows with every new route. `0` while there is none. The same number as `nav.routeRev`. |
| `route.destination` | object \| null | | Where the route goes. `null` when no destination is set. |
| `route.destination.x` | number | m | World x. |
| `route.destination.z` | number | m | World z. |
| `route.destination.source` | text | | `"local"` (the user set it) or `"shared"` (a teammate in the co-op room did). |
| `route.destination.sharedBy` | text \| null | | The teammate's name for `"shared"`, else `null`. |
| `route.totalMeters` | number \| null | m | Length of the whole route. `null` while there is no route line (the destination can be set while the route is still being worked out, or while racing). |
| `route.points` | list of numbers \| null | m | The route as `[x0, z0, x1, z1, ...]`, from the start of the route to the destination. `null` without a route line. |
| `route.heights` | list \| null | m | The height of each point, `null` where unknown. |
| `route.types` | list of text \| null | | The road type of each piece: `types[i]` is the piece from point `i` to point `i + 1`, so it is one shorter than `heights`. The names are those of `roads.lines[].type`. |

### `powerCurves`: the power curve of the current car

What the app measured of the **current car** during full-throttle runs: the highest value it saw
in each 100 rpm step. It grows while the user drives and starts again for another car. It is not
saved: after the app restarts the curve is empty until the user drives. All lists are as long as
`rpm`.

| Path | Type | Unit | Meaning |
|---|---|---|---|
| `powerCurves` | object | | The kind. |
| `powerCurves.source` | text | | `"game"` (measured while driving), or `"sample"` in test mode and screenshots. |
| `powerCurves.carOrdinal` | integer \| null | | The game's id of the car (`car.ordinal`). `null` before the first packet. |
| `powerCurves.stepRpm` | integer | rpm | The width of one step. Currently `100`. |
| `powerCurves.forcedInduction` | bool | | The car has a turbo or supercharger (`boost` is not `null`). |
| `powerCurves.boostUnit` | text | | `"bar"` or `"PSI"`, the user's choice (the same as `units.boost`). |
| `powerCurves.rpm` | list of numbers | rpm | The start of each step, rising. |
| `powerCurves.power` | list of numbers | PS | The highest power seen in each step. |
| `powerCurves.powerKw` | list of numbers | kW | The same power in kilowatts. |
| `powerCurves.torque` | list of numbers | Nm | The highest torque seen in each step. |
| `powerCurves.boost` | list of numbers \| null | bar or PSI | The highest boost seen in each step, in `boostUnit`. `null` for a car without forced induction. |

### How big it is

The sample (test mode and screenshots) is tiny: 16 road lines with 422 points, nine points of
interest, one race line of 316 points. With `--real-map`, or in the game with the user's own game files, the numbers are these
(measured on the real map, counted in the page, sizes of the JSON text):

| Kind | What the real map gives | Size |
|---|---|---|
| `roads` | 1 506 lines, 39 805 points | 857 KB |
| `pois` | 5 575 items in 38 categories | 644 KB |
| `raceLines` | 176 lines, 182 118 points | 3.68 MB |
| `route` | at most a few hundred points | under 10 KB |
| `powerCurves` | 72 steps (1000 to 8100 rpm) | 2 KB |

Each arrives within about 50 ms of being sent (`raceLines`, the largest, 45 ms; the small kinds
under 1 ms). The page holds them as ordinary objects, so five real kinds add roughly 15 to 35 MB to
the page's memory. A theme that draws them should draw them **once into a canvas** (or an SVG) when
they arrive and move that picture, not rebuild 180 000 points every frame; see the shipped
`example-data` theme.

## Example object

All of these were captured from the app's own test mode (`--screenshot` with the scenarios
described on [the testing page](testing.md#the-fake-game-second-by-second)) and are **shortened**:
long lists are cut to their first entries and the numbers are rounded to four decimals. The values
are made up by the test mode (a fake car, a fake track); the shape and the names are exactly the
real ones.

### The whole object: the second lap of a race (`race`, 20 s)

```json
{
  "v": 1,
  "time": 20,
  "packet": {
    "isRaceOn": 1, "timestampMs": 20000, "engineMaxRpm": 8200, "engineIdleRpm": 900, "currentEngineRpm": 6833.3335, "numCylinders": 6,
    "accelerationX": -16.3209, "accelerationY": 0.4361, "accelerationZ": -0.0023, "velocityX": 0, "velocityY": -0.0687, "velocityZ": 60,
    "angularVelocityX": 0, "angularVelocityY": -0.271, "angularVelocityZ": 0, "yaw": 2.9212, "pitch": 0.012, "roll": 0.0428,
    "positionX": -9294.2715, "positionY": 110.8107, "positionZ": 6684.6118, "speed": 60, "distanceTraveled": 3241,
    "normalizedSuspensionTravelFl": 0.3602, "normalizedSuspensionTravelFr": 0.628, "normalizedSuspensionTravelRl": 0.3225, "normalizedSuspensionTravelRr": 0.7021,
    "suspensionTravelMetersFl": 0.054, "suspensionTravelMetersFr": 0.0942, "suspensionTravelMetersRl": 0.0484, "suspensionTravelMetersRr": 0.1053,
    "tireSlipRatioFl": 0, "tireSlipRatioFr": 0, "tireSlipRatioRl": 0, "tireSlipRatioRr": 0,
    "tireSlipAngleFl": -0.1959, "tireSlipAngleFr": -0.1959, "tireSlipAngleRl": -0.1959, "tireSlipAngleRr": -0.1959,
    "tireCombinedSlipFl": 0.1959, "tireCombinedSlipFr": 0.1959, "tireCombinedSlipRl": 0.1959, "tireCombinedSlipRr": 0.1959,
    "wheelRotationSpeedFl": 176.4719, "wheelRotationSpeedFr": 176.4719, "wheelRotationSpeedRl": 176.4679, "wheelRotationSpeedRr": 176.4679,
    "wheelOnRumbleStripFl": 0, "wheelOnRumbleStripFr": 0, "wheelOnRumbleStripRl": 0, "wheelOnRumbleStripRr": 0,
    "wheelInPuddleFl": 0, "wheelInPuddleFr": 0, "wheelInPuddleRl": 0, "wheelInPuddleRr": 0,
    "surfaceRumbleFl": 0.0712, "surfaceRumbleFr": 0.1437, "surfaceRumbleRl": 0.13, "surfaceRumbleRr": 0.0572,
    "tireTempFl": 180.0071, "tireTempFr": 216.7292, "tireTempRl": 185.3919, "tireTempRr": 222.114,
    "carOrdinal": 1731, "carClass": 4, "carPerformanceIndex": 812, "drivetrainType": 2, "carGroup": 1,
    "smashableVelDiff": 0, "smashableMass": 0, "power": 116735.3594, "torque": 163.1328, "boost": 1.511, "fuel": 0.9176,
    "bestLap": 15.5495, "lastLap": 15.5495, "currentLap": 1.4505, "currentRaceTime": 17, "lapNumber": 1, "racePosition": 4,
    "accel": 76, "brake": 0, "clutch": 0, "handBrake": 0, "gear": 5, "steer": -7, "normalizedDrivingLine": 31, "normalizedAiBrakeDifference": 0
  },
  "extras": {
    "lap": 2,
    "position": 4,
    "gear": "5",
    "gearHeld": "5",
    "rpmSmooth": 6788.6387,
    "maxRpm": 8200,
    "speed": 216,
    "tireTemp": {"fl": 82.2262, "fr": 102.6273, "rl": 85.2177, "rr": 105.6189},
    "power": 158.7159,
    "powerKw": 116.7354,
    "boost": 0.1042,
    "forcedInduction": true,
    "currentLapTime": 1.4505,
    "bestLapTime": 15.5495,
    "lastLapTime": 15.5495,
    "carClass": "S1",
    "drivetrain": "AWD"
  },
  "units": {"speed": "km/h", "temperature": "°C", "boost": "bar", "power": "PS", "torque": "Nm"},
  "language": "en",
  "hud": {
    "mode": "race",
    "visible": true,
    "connected": true,
    "paused": false,
    "hidden": false,
    "redlineRpm": 6970,
    "shiftRpm": 7626,
    "lapDelta": -2.6987,
    "gearboxMode": null,
    "drift": null,
    "events": {
      "placeChange": {"gained": false, "ageSeconds": 1},
      "lapCompletedAgeSeconds": 1.45,
      "gearChangedAgeSeconds": 3.55,
      "pausedForSeconds": null
    },
    "notifications": [
      {"id": 2, "group": "backfire", "text": "Backfire: OFF", "kind": "off", "ageSeconds": 2}
    ],
    "notificationTtlSeconds": 2.5
  },
  "nav": {
    "active": false,
    "status": "pausedRace",
    "remainingMeters": null,
    "totalMeters": null,
    "etaSeconds": null,
    "sharedBy": null,
    "routeRev": null,
    "progress": null
  },
  "race": {"route": 9001, "certain": true},
  "coop": {
    "inSession": true,
    "players": [
      {
        "name": "Player 2",
        "hue": 25,
        "color": "#fdbb6b",
        "x": -8229.1523,
        "y": 106.5695,
        "z": 7113.1597,
        "heading": -1.5221,
        "paused": false
      },
      {
        "name": "Player 3",
        "hue": 200,
        "color": "#6bdafd",
        "x": -8120.7354,
        "y": 105.5621,
        "z": 7090.8252,
        "heading": -1.4375,
        "paused": false
      },
      {
        "name": "Player 4",
        "hue": 300,
        "color": "#fd6bfd",
        "x": -8339.4492,
        "y": 109.5405,
        "z": 7108.6572,
        "heading": -1.581,
        "paused": false
      }
    ]
  },
  "session": {
    "maxSpeed": 216,
    "maxPower": 530.2521,
    "maxPowerKw": 389.9999,
    "maxTorque": 636.9637,
    "maxBoost": 1.4009,
    "minBoost": -0.3704,
    "gForce": {
      "current": {"lateral": -1.6637, "longitudinal": -0.0002, "vertical": 0.0445},
      "peak": {"lateral": -1.675, "longitudinal": 0.104},
      "max": {"lateral": 1.675, "longitudinal": 0.5097, "vertical": null}
    },
    "sprint": {
      "zeroToHundred": 2.083,
      "hundredToTwoHundred": 11.1,
      "twoHundredToThreeHundred": null,
      "threeHundredToFourHundred": null,
      "fourHundredToFiveHundred": null
    }
  },
  "car": {"ordinal": 1731, "name": "Example Test Coupe", "make": "Example", "model": "Test Coupe"}
}
```

Things worth noticing in it: `packet.lapNumber` is `1` and `extras.lap` is `2` (the quirk above);
`extras.speed` is `packet.speed` times 3.6 (the user chose km/h); `extras.tireTemp.fl` is
`packet.tireTempFl` converted from °F to °C; `extras.boost` is `packet.boost` (1.511 PSI) in bar;
`hud.drift` is `null` and `hud.mode` is `"race"`; `nav.status` is `"pausedRace"` because
navigation rests in a race; `race.route` is `9001`, the id of the one race line of the sample; the
three `coop.players` are made-up teammates.

### `hud.drift` in a drift event (`drift`, 16 s)

`hud.mode` is `"drift"` then, the three `extras` lap times are `null`, and `hud.drift` is an
object:

```json
{
  "score": 6300,
  "best": 6300,
  "windowAgeSeconds": 0.8333,
  "intervalSeconds": 5,
  "chip": {"gain": 2714.6667, "ageSeconds": 0.8167},
  "lastRiseAgeSeconds": 0
}
```

### `hud.notifications` (`freeroam`, 5 s)

```json
[
  {"id": 2, "group": "backfire", "text": "Backfire: ON", "kind": "on", "ageSeconds": 2.4}
]
```

### `nav` while a route is followed (`freeroam`, 5 s) and after arriving (`freeroam`, 14 s)

```json
{
  "active": true,
  "status": "ok",
  "remainingMeters": 717.4684,
  "totalMeters": 1076.2026,
  "etaSeconds": 28.6987,
  "sharedBy": null,
  "routeRev": 1,
  "progress": {"segment": 7, "t": 0.6667}
}
```

```json
{
  "active": false,
  "status": "arrived",
  "remainingMeters": null,
  "totalMeters": null,
  "etaSeconds": null,
  "sharedBy": null,
  "routeRev": null,
  "progress": null
}
```

### The five kinds on request

Each is shown with its first entries only: `roads.lines` is cut to three lines and each line to its
first two points (four numbers), `pois.items` to three items, and `route`, `raceLines` and
`powerCurves` to their first points. A list of points is flat, `[x0, z0, x1, z1, ...]`, with one
`heights` entry per point.

**`roads`**

```json
{
  "source": "sample",
  "lines": [
    {"type": "crosscountry", "points": [-8285.3, 7108.2, -8285.3, 7168.2], "heights": [108.1, 108.1]},
    {"type": "other", "points": [-9300, 6738, -9420, 6708], "heights": [110.9, 108.2]},
    {"type": "offroad", "points": [-8985.1, 7018.4, -8996.3, 7015.1], "heights": [109.3, 109.2]}
  ]
}
```

**`pois`**

```json
{
  "source": "sample",
  "items": [
    {
      "category": "car_meet",
      "name": "carmeet_sample",
      "number": null,
      "x": -8790,
      "y": 109.8,
      "z": 6778,
      "gate": null
    },
    {
      "category": "fast_travel",
      "name": "fasttravel_sample",
      "number": null,
      "x": -9119,
      "y": 107.7,
      "z": 6566.5,
      "gate": null
    },
    {
      "category": "barn_find",
      "name": "barnfind_sample",
      "number": null,
      "x": -8230,
      "y": 108.8,
      "z": 6888,
      "gate": null
    }
  ]
}
```

**`raceLines`** (the real map has 176 of them; the sample's one line has 316 points)

```json
{
  "source": "sample",
  "items": [
    {
      "id": 9001,
      "circuit": true,
      "closed": true,
      "class": "asphaltCircuit",
      "lengthMeters": 3779.6,
      "start": {"x": -7780, "y": 105.9, "z": 6738},
      "finish": {"x": -7780, "y": 105.9, "z": 6738},
      "points": [-7780, 6738, -7780.1, 6750],
      "heights": [105.9, 106]
    }
  ]
}
```

**`route`**

```json
{
  "source": "sample",
  "rev": 1,
  "destination": {"x": -8028.1, "z": 7079.6, "source": "local", "sharedBy": null},
  "totalMeters": 464.2,
  "points": [-7780, 6740.2, -7780.3, 6760.4],
  "heights": [105.9, 106],
  "types": ["unset", "unset"]
}
```

**`powerCurves`** (the sample car has a turbo, so `boost` is a list)

```json
{
  "source": "sample",
  "carOrdinal": 1731,
  "stepRpm": 100,
  "forcedInduction": true,
  "boostUnit": "bar",
  "rpm": [1000, 1100, 1200],
  "power": [48.2, 56, 64.2],
  "powerKw": [35.5, 41.2, 47.2],
  "torque": [338.7, 357.6, 375.6],
  "boost": [0.06, 0.07, 0.08]
}
```

## Why it looks like this

- **The packet is sent unchanged, and the fixed values live beside it.** A theme that already
  knows the game's data keeps working, and nobody has to guess which conversion was applied.
  The cost is a few duplicated values; the benefit is that `packet` never lies.
- **Ages instead of timestamps.** The app's clock is not the page's clock. "Seconds ago" works
  in a page without any shared clock, and a test mode can produce the same values every run.
- **`null` instead of `0` or `-1`.** `0` is a real value for rpm, position and lap times; only
  `null` can say "no value".
- **Session numbers come from the app, not from your page.** The game covers the app's window
  while it runs, and the app's window stops updating then. The numbers are therefore measured
  where the overlay runs, for every packet, with the same rules as the app's Dashboard, so the
  two never disagree and a theme needs no record of its own.
- **Big and rare data is asked for, not sent to everyone.** The race lines alone are about
  3.7 MB of text. Sending that to every theme, every time, would cost the overlay's frame rate
  for nothing, and most themes do not draw a map. A theme names what it needs in `data`, gets it
  once, and keeps it. It is also why nothing is sent per frame: a road does not move.
- **Sample data in test mode.** A theme author must see the same picture on every machine, and
  must not need the game installed, so test mode and screenshots give a small built-in map with
  `"source": "sample"`. `--real-map` swaps in the user's own data for checking a theme against it.
  *Why the sample has roads the car drives on:* the first sample was a few lines near a fake track
  that lay outside the real island, so a theme's road drawing never had a road under the car.
- **The power curve is the current car's only.** The app measures it from the user's own driving
  and does not keep it, so there is nothing for other cars to send.
- **No secrets in the object.** Co-op join and room codes, addresses and player ids, file
  paths, and large game data (the map picture, terrain) are never sent, because a theme is
  someone else's code running on the user's machine.
