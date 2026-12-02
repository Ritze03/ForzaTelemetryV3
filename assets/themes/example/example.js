// Example theme: a handful of live values. Everything that reads the data object is in
// read() below, so a renamed field is a one-place fix.

// The only place that knows the data object's field names.
function read(d) {
  return {
    speed: d?.extras?.speed ?? 0,
    unit: d?.units?.speed ?? "km/h",
    gear: d?.extras?.gear ?? "N",
    rpm: d?.packet?.currentEngineRpm ?? 0,
    position: d?.extras?.position ?? 0, // null (shown as 0) = free roam, no race
    lap: d?.extras?.lap ?? 0,
    drifting: d?.hud?.mode === "drift",
    driftScore: d?.hud?.drift?.score ?? 0,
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
render({
  packet: { currentEngineRpm: 5400 },
  extras: { speed: 123, gear: "4", position: 2, lap: 1 },
  units: { speed: "km/h" },
  hud: { mode: "drift", drift: { score: 4200 } },
});

// The theme's settings (see settings.html): applied as CSS variables and a class, so a change
// needs no redraw of the data. `setting()` is in defaults.js and gives the default for a setting
// that was never changed.
function applySettings(values) {
  const root = document.documentElement.style;
  root.setProperty("--accent", setting(values, "accent"));
  root.setProperty("--label-size", setting(values, "labelSize") + "px");
  root.setProperty("--panel-alpha", setting(values, "panelOpacity"));
  document.getElementById("gear-cell").classList.toggle("hidden", !setting(values, "showGear"));
  // The driver name is a cell of its own, shown only while the setting is not empty.
  const driver = setting(values, "driver");
  setText("driver", driver);
  document.getElementById("driver-cell").classList.toggle("hidden", driver === "");
}

if (typeof forza !== "undefined") {
  // The settings are there before this script runs, so the first paint is already right; onChange
  // is called whenever they change, from the settings page, from another page or by editing the file.
  applySettings(forza.settings.values);
  forza.settings.onChange(applySettings);
  render(forza.data);
  forza.onData(render);
} else {
  applySettings({});
}
