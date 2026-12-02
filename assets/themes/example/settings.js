// The example theme's settings page: ordinary form controls bound to forza.settings. Every
// change is saved by the app and reaches the overlay page at once (it listens with onChange).

// control id -> how its value is read from the element
const CONTROLS = {
  driver: (el) => el.value,
  accent: (el) => el.value,
  showGear: (el) => el.checked,
  labelSize: (el) => Number(el.value),
  panelOpacity: (el) => Number(el.value),
};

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
    el.parentElement.querySelector("output").textContent = el.type === "text" ? "" : el.type === "checkbox" ? (v ? "on" : "off") : v;
  }
}

if (typeof forza === "undefined") {
  document.getElementById("note").textContent = "Open this page in the app: there is no forza object here, so nothing can be saved.";
} else {
  for (const name of Object.keys(CONTROLS)) {
    const el = document.getElementById(name);
    el.addEventListener("input", () => {
      forza.settings.set(name, CONTROLS[name](el)).catch((e) => console.error(e));
    });
  }
  document.getElementById("reset").addEventListener("click", () => {
    forza.settings.reset().catch((e) => console.error(e));
  });
  show(forza.settings.values);
  forza.settings.onChange(show);
}
