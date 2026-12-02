// The example theme's settings and their defaults. Shared by the overlay page (index.html) and the
// settings page (settings.html), so both agree on what a setting that was never changed means.

const DEFAULTS = {
  accent: "#ffffff", // colour of the big numbers
  showGear: true, // show the gear cell
  labelSize: 13, // size of the small labels, in px
  panelOpacity: 0.75, // how opaque the dark panel is, 0 to 1
  driver: "", // a name shown in the panel; nothing is shown while it is empty
};

// The value of setting `name` in `values` (forza.settings.values), or its default when it is
// missing or of the wrong type: the saved file can be edited by hand.
function setting(values, name) {
  const v = values ? values[name] : undefined;
  return typeof v === typeof DEFAULTS[name] ? v : DEFAULTS[name];
}
