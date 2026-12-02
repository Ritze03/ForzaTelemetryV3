# Project Notes

Cross-cutting domain facts and scope decisions that don't belong to a single feature.

## Domain notes

- **Shift indicator** uses *measured* max RPM (not `EngineMaxRpm`, which is a display
  limit); calibrated per car. Defaults: 91% low warning / 99% shift. See [[dashboard]].
- **Presets / mini-settings**: a preset is a subset of `AppConfig`. A new mini-setting
  that should travel with export/presets must be added to `MINISETTINGS_KEYS` in
  `config.rs`. See [[presets]] and [[state-and-config]].
- **FPS limiter** renders independently of packet rate. See [[settings]].
- **HTML themes** (the overlay's HTML theme renderer) are a separate manual: `docs/themes/` is written
  for theme authors and must stay free of app internals; `docs/features/themes.md` holds the
  internals. A new field in the theme data frame needs a row in `docs/themes/data.md` (tests fail
  without it), and an API change bumps the API version in `assets/theme-api/forza.js` and
  `docs/themes/api.md` together. Windows support for themes is experimental and was never run on
  Windows. See [[themes]].
- MiniMap and Co-Op have deeper design notes in the auto-memory index. See [[minimap]]
  and [[coop]].
