// Example theme: a handful of live values. Everything that reads the data object is in
// read() below, so a renamed field is a one-place fix.

// The only place that knows the data object's field names.
function read(d) {
  return {
    speed: d?.speed ?? 0,
    unit: d?.speedUnit ?? "km/h",
    gear: d?.gear ?? "N",
    rpm: d?.rpm ?? 0,
    position: d?.racePosition ?? 0, // 0 = free roam, no race
    lap: d?.lap ?? 0,
    drifting: d?.drifting ?? false,
    driftScore: d?.driftScore ?? 0,
  };
}

function setText(id, text) {
  document.getElementById(id).textContent = text;
}

function render(d) {
  const v = read(d);
  setText("speed", Math.round(v.speed));
  setText("unit", v.unit);
  setText("gear", v.gear);
  setText("rpm", Math.round(v.rpm));
  setText("race", v.position > 0 ? "P" + v.position + " / L" + v.lap : "-");
  setText("drift", Math.round(v.driftScore));
  document.getElementById("drift-cell").classList.toggle("hidden", !v.drifting);
}

// Placeholder values first, so the page also looks right with no game running or opened in
// a plain browser (no `forza` object).
render({ speed: 123, gear: 4, rpm: 5400, racePosition: 2, lap: 1, drifting: true, driftScore: 4200 });

if (typeof forza !== "undefined") {
  render(forza.data);
  forza.onData(render);
}
