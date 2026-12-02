// Example theme with data on request: a small map (roads, points of interest, the race lines, the
// navigation route) and the power curve of the current car, both drawn on a canvas.
// Read docs/themes/data.md ("Data on request") next to this file. The names the page asks for
// are in theme.json ("data"); a kind that is not listed there never arrives.

// ---- change these and save: the test mode reloads the page by itself ----------------------

const PIXELS_PER_METRE = 0.25;   // the map's zoom
const SHOW_POIS = true;
const SHOW_RACE_LINES = true;

// ---------------------------------------------------------------------------------------------

const ROAD_STYLE = {
  // type: [colour, line width, dash]; the list arrives bottom to top, so draw it in order.
  unset: ["#6b7280", 1.2, []],
  crosscountry: ["#7fb069", 1.4, [4, 4]],
  other: ["#9aa3b2", 1.4, []],
  offroad: ["#b08968", 1.8, []],
  trail: ["#8d6e4f", 1.4, [3, 3]],
  tunnel: ["#5b6477", 2.6, [6, 3]],
  road: ["#d7dbe3", 2.4, []],
  highway: ["#ffb02e", 3.4, []],
  jump: ["#ff5d8f", 1.8, [2, 5]],
};
const POI_COLOURS = {
  race_pin: "#ff9f43", car_meet: "#2dd4bf", fast_travel: "#60a5fa", barn_find: "#fbbf24",
  house: "#a78bfa", speed_trap: "#f87171", speed_zone: "#f87171", drift_zone: "#f472b6",
};

const mapCanvas = document.getElementById("map");
const mapCtx = mapCanvas.getContext("2d");
const powerCanvas = document.getElementById("power");
const powerCtx = powerCanvas.getContext("2d");
const W = mapCanvas.width, H = mapCanvas.height;

let roadLayer = null; // the roads drawn once on a bigger canvas, redrawn when the car has moved away

// ---- the map -------------------------------------------------------------------------------

// A world point (x east, z north) as a pixel of the map, with the car in the middle.
function toPx(x, z, car) {
  return [W / 2 + (x - car.x) * PIXELS_PER_METRE, H / 2 - (z - car.z) * PIXELS_PER_METRE];
}

// Trace a flat list [x0, z0, x1, z1, ...] from index `from` on.
function trace(ctx, flat, car, from = 0) {
  for (let i = from; i < flat.length; i += 2) {
    const [px, py] = toPx(flat[i], flat[i + 1], car);
    if (i === from) ctx.moveTo(px, py); else ctx.lineTo(px, py);
  }
}

function drawRoads(car) {
  // Roads do not change while the car drives: draw them on a canvas twice as big as the map and
  // draw that again every frame, shifted, until the car has gone half a screen away.
  const M = W / 2;
  const stale = !roadLayer || roadLayer.rev !== forza.roads
    || Math.abs(roadLayer.x - car.x) * PIXELS_PER_METRE > M / 2 || Math.abs(roadLayer.z - car.z) * PIXELS_PER_METRE > M / 2;
  if (stale) {
    const c = roadLayer && roadLayer.canvas || document.createElement("canvas");
    c.width = W + 2 * M; c.height = H + 2 * M;
    const ctx = c.getContext("2d");
    ctx.lineCap = "round"; ctx.lineJoin = "round";
    const at = { x: car.x, z: car.z };
    ctx.translate(M, M);
    for (const line of forza.roads.lines) {
      const [colour, width, dash] = ROAD_STYLE[line.type] || ROAD_STYLE.unset;
      ctx.beginPath();
      trace(ctx, line.points, at);
      ctx.strokeStyle = colour; ctx.lineWidth = width; ctx.setLineDash(dash);
      ctx.stroke();
    }
    roadLayer = { canvas: c, rev: forza.roads, x: car.x, z: car.z };
  }
  const dx = (roadLayer.x - car.x) * PIXELS_PER_METRE, dz = -(roadLayer.z - car.z) * PIXELS_PER_METRE;
  mapCtx.drawImage(roadLayer.canvas, -M + dx, -M + dz);
}

function drawMap(d) {
  const p = d.packet;
  const car = { x: p.positionX, z: p.positionZ };
  mapCtx.clearRect(0, 0, W, H);
  mapCtx.fillStyle = "rgba(255, 255, 255, 0.03)";
  mapCtx.fillRect(0, 0, W, H);

  if (forza.roads) drawRoads(car);

  if (SHOW_RACE_LINES && forza.raceLines) {
    // data.race says which race the car is in (the app's guess); draw that one brighter.
    const mine = d.race && d.race.route;
    for (const race of forza.raceLines.items) {
      mapCtx.beginPath();
      trace(mapCtx, race.points, car);
      if (race.closed) mapCtx.closePath();
      mapCtx.strokeStyle = race.id === mine ? "#ffd166" : "rgba(255, 159, 67, 0.55)";
      mapCtx.lineWidth = race.id === mine ? 4 : 2.5;
      mapCtx.setLineDash([]);
      mapCtx.stroke();
      const [sx, sy] = toPx(race.start.x, race.start.z, car);
      mapCtx.fillStyle = "#ffffff";
      mapCtx.fillRect(sx - 3, sy - 3, 6, 6);
    }
  }

  if (forza.route && forza.route.points) {
    // Only the part still to drive: from where the car is on the route (nav.progress) to the end.
    // route.rev and nav.routeRev tell that the two belong together.
    const r = forza.route, prog = d.nav.routeRev === r.rev ? d.nav.progress : null;
    const from = prog ? prog.segment : 0;
    mapCtx.beginPath();
    if (prog && from * 2 + 3 < r.points.length) {
      const a = r.points.slice(from * 2, from * 2 + 2), b = r.points.slice(from * 2 + 2, from * 2 + 4);
      const [px, py] = toPx(a[0] + (b[0] - a[0]) * prog.t, a[1] + (b[1] - a[1]) * prog.t, car);
      mapCtx.moveTo(px, py);
      trace(mapCtx, r.points, car, (from + 1) * 2);
    } else {
      trace(mapCtx, r.points, car);
    }
    mapCtx.strokeStyle = "#ff4fd8"; mapCtx.lineWidth = 4; mapCtx.lineJoin = "round"; mapCtx.lineCap = "round";
    mapCtx.setLineDash([]);
    mapCtx.stroke();
  }
  if (forza.route && forza.route.destination) {
    const [dx, dy] = toPx(forza.route.destination.x, forza.route.destination.z, car);
    mapCtx.beginPath(); mapCtx.arc(dx, dy, 6, 0, Math.PI * 2);
    mapCtx.fillStyle = "#ff4fd8"; mapCtx.fill();
    mapCtx.strokeStyle = "#ffffff"; mapCtx.lineWidth = 2; mapCtx.stroke();
  }

  if (SHOW_POIS && forza.pois) {
    for (const poi of forza.pois.items) {
      const [px, py] = toPx(poi.x, poi.z, car);
      if (px < -8 || py < -8 || px > W + 8 || py > H + 8) continue;
      mapCtx.beginPath(); mapCtx.arc(px, py, 4.5, 0, Math.PI * 2);
      mapCtx.fillStyle = POI_COLOURS[poi.category] || "#e5e7eb"; mapCtx.fill();
      mapCtx.strokeStyle = "rgba(16, 18, 24, 0.9)"; mapCtx.lineWidth = 1.5; mapCtx.stroke();
    }
  }

  // The car: an arrow in the middle, pointing where it drives (yaw 0 is north, growing clockwise).
  mapCtx.save();
  mapCtx.translate(W / 2, H / 2); mapCtx.rotate(p.yaw);
  mapCtx.beginPath(); mapCtx.moveTo(0, -9); mapCtx.lineTo(6, 8); mapCtx.lineTo(0, 4); mapCtx.lineTo(-6, 8); mapCtx.closePath();
  mapCtx.fillStyle = "#ffffff"; mapCtx.strokeStyle = "#101218"; mapCtx.lineWidth = 1.5;
  mapCtx.fill(); mapCtx.stroke();
  mapCtx.restore();

  note("map-note", [
    forza.roads && forza.roads.lines.length + " road lines",
    forza.pois && forza.pois.items.length + " points",
    forza.raceLines && forza.raceLines.items.length + " race lines",
    forza.route && (forza.route.points ? "route " + Math.round(forza.route.totalMeters) + " m" : "no route"),
    forza.roads && forza.roads.source,
  ]);
}

// ---- the power curve -----------------------------------------------------------------------

function drawPower(d) {
  const c = forza.powerCurves, ctx = powerCtx, w = powerCanvas.width, h = powerCanvas.height;
  ctx.clearRect(0, 0, w, h);
  if (!c || c.rpm.length < 2) {
    note("power-note", [c ? "drive at full throttle to record the curve" : null]);
    return;
  }
  const pad = { l: 40, r: 12, t: 12, b: 22 };
  const x0 = c.rpm[0], x1 = c.rpm[c.rpm.length - 1];
  const px = (rpm) => pad.l + (rpm - x0) / (x1 - x0) * (w - pad.l - pad.r);
  const peak = (list) => list.reduce((best, v, i) => (v > list[best] ? i : best), 0);
  const line = (list, colour) => {
    const top = Math.max(...list) * 1.05;
    ctx.beginPath();
    list.forEach((v, i) => {
      const x = px(c.rpm[i]), y = h - pad.b - v / top * (h - pad.t - pad.b);
      if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
    });
    ctx.strokeStyle = colour; ctx.lineWidth = 2.4; ctx.stroke();
  };
  // Axis: an rpm tick every 1000.
  ctx.fillStyle = "#a0a8b8"; ctx.font = "11px sans-serif"; ctx.textAlign = "center";
  for (let r = Math.ceil(x0 / 1000) * 1000; r <= x1; r += 1000) {
    ctx.fillText(String(r / 1000), px(r), h - 7);
    ctx.fillStyle = "rgba(255, 255, 255, 0.08)"; ctx.fillRect(px(r), pad.t, 1, h - pad.t - pad.b); ctx.fillStyle = "#a0a8b8";
  }
  ctx.textAlign = "left"; ctx.fillText("x1000 rpm", 6, 12);
  line(c.torque, "#60a5fa");
  line(c.power, "#ffb02e");
  if (c.boost) line(c.boost, "#2dd4bf");
  // The engine's rpm now.
  const rpm = d.packet.currentEngineRpm;
  if (rpm >= x0 && rpm <= x1) { ctx.fillStyle = "#ffffff"; ctx.fillRect(px(rpm) - 1, pad.t, 2, h - pad.t - pad.b); }
  const i = peak(c.power), j = peak(c.torque);
  note("power-note", [
    Math.round(c.power[i]) + " PS at " + c.rpm[i],
    Math.round(c.torque[j]) + " Nm at " + c.rpm[j],
    c.boost && "boost " + c.boostUnit,
    c.source,
  ]);
}

function note(id, parts) {
  document.getElementById(id).textContent = parts.filter(Boolean).join("  ·  ");
}

// ---- wiring --------------------------------------------------------------------------------

let last = null; // the latest data object, to draw again when something on request arrives
function draw() {
  if (!last) return;
  drawMap(last);
  drawPower(last);
}

if (typeof forza !== "undefined") {
  forza.onData((d) => { last = d; draw(); });
  // Draw again when a kind arrives: it comes once, some time after the first data.
  for (const kind of ["roads", "pois", "raceLines", "route", "powerCurves"]) forza.onRequested(kind, draw);
}
