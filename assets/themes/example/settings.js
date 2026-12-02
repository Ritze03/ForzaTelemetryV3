// The example theme's settings page: ordinary form controls bound to forza.settings. Every
// change is saved by the app and reaches the overlay page at once (it listens with onChange).

// control id -> how its value is read from the element
const CONTROLS = {
  driver: (el) => el.value,
  accent: (el) => el.value, // a hex text field, see the colour part below
  showGear: (el) => el.checked,
  labelSize: (el) => Number(el.value),
  panelOpacity: (el) => Number(el.value),
};

// The number colour: swatches (plain buttons) and a text field. A colour picker would open a popup
// the app does not show, so there is none. The field takes "#rgb" or "#rrggbb"; anything else is
// marked invalid and not saved.
const SWATCHES = ["#ffffff", "#5b8bf0", "#4cc9d8", "#3fc380", "#f5c542", "#f08c3c", "#e5534b", "#c678dd"];
const HEX = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i;
const swatchBox = document.getElementById("swatches");

// "#abc" -> "#aabbcc", lower case: one spelling per colour, so the active swatch is found.
function normalise(hex) {
  const h = hex.toLowerCase();
  return h.length === 4 ? "#" + h[1] + h[1] + h[2] + h[2] + h[3] + h[3] : h;
}

for (const colour of SWATCHES) {
  const b = document.createElement("button");
  b.type = "button";
  b.style.background = colour;
  b.title = colour;
  b.setAttribute("aria-label", colour);
  b.addEventListener("click", () => {
    forza.settings.set("accent", colour).catch((e) => console.error(e));
  });
  swatchBox.appendChild(b);
}

function markSwatches(value) {
  for (const b of swatchBox.children) b.setAttribute("aria-pressed", String(b.title === normalise(value)));
}

function show(values) {
  for (const name of Object.keys(CONTROLS)) {
    const el = document.getElementById(name);
    const v = setting(values, name);
    // Never rewrite the control the person is using: an update that arrives while a slider is
    // dragged would make it jump back.
    if (document.activeElement !== el) {
      if (el.type === "checkbox") el.checked = v;
      else el.value = v;
    }
    // A text field shows its own value; the others say theirs on the right.
    el.closest(".row").querySelector("output").textContent = el.type === "text" ? "" : el.type === "checkbox" ? (v ? "on" : "off") : v;
  }
  markSwatches(setting(values, "accent"));
}

if (typeof forza === "undefined") {
  document.getElementById("note").textContent = "Open this page in the app: there is no forza object here, so nothing can be saved.";
} else {
  for (const name of Object.keys(CONTROLS)) {
    const el = document.getElementById(name);
    if (name === "accent") continue;
    el.addEventListener("input", () => {
      forza.settings.set(name, CONTROLS[name](el)).catch((e) => console.error(e));
    });
  }
  const accent = document.getElementById("accent");
  accent.addEventListener("input", () => {
    const ok = HEX.test(accent.value);
    accent.setAttribute("aria-invalid", String(!ok));
    if (ok) forza.settings.set("accent", normalise(accent.value)).catch((e) => console.error(e));
  });
  // Leaving the field with something invalid in it: show the saved colour again.
  accent.addEventListener("blur", () => {
    accent.removeAttribute("aria-invalid");
    accent.value = setting(forza.settings.values, "accent");
  });
  document.getElementById("reset").addEventListener("click", () => {
    forza.settings.reset().catch((e) => console.error(e));
  });
  show(forza.settings.values);
  forza.settings.onChange(show);
}
