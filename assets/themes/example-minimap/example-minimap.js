// Example theme with a minimap: the app draws its minimap where this page tells it to.
// Read docs/themes/api.md ("The minimap") next to this file.

// ---- change these and save: the test mode reloads the page by itself ----------------------

// "below": the app's map is drawn UNDER the page, so the frame's border and the label are seen
//          on the map. "above": the map is drawn OVER the page and covers what is under it.
// (A page address ending in ?layer=above also switches it, for trying without editing.)
const LAYER = new URLSearchParams(location.search).get("layer") === "above" ? "above" : "below";

// The map's own settings. Leave it empty to use the user's minimap settings. Examples:
//   { view: "flat", zoom: 300 }
//   { view: "3d", angle: 50, layers: { pois: false, raceLines: false } }
const SETTINGS = {};

// true: the frame slides left and right, to see that the map follows it.
const ANIMATE = false;

// ---------------------------------------------------------------------------------------------

const frame = document.getElementById("map-frame");

document.getElementById("chip").textContent = "page layer, map " + LAYER;

function render(d) {
  document.getElementById("speed").textContent = Math.round(d?.extras?.speed ?? 0);
  document.getElementById("unit").textContent = d?.units?.speed ?? "km/h";
}

if (ANIMATE) {
  const start = performance.now();
  const slide = (now) => {
    frame.style.transform = "translateX(" + Math.round(Math.sin((now - start) / 800) * 200 + 200) + "px)";
    requestAnimationFrame(slide);
  };
  requestAnimationFrame(slide);
}

if (typeof forza !== "undefined") {
  // Keep the app's minimap on the frame element (its rectangle and its rounded corners).
  forza.minimap.follow(frame, { layer: LAYER, settings: SETTINGS });
  render(forza.data);
  forza.onData(render);
}
