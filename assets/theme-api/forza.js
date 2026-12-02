// The `forza` script API of an overlay theme page (API version 1.3).
//
// The helper (`crates/forza-web`) evaluates this file in every theme page's JavaScript context
// as soon as the context exists, before any script of the page runs. The file is ONE function
// expression. The helper calls it with `send`, a native function (string -> nothing) that hands
// a text to the app, and keeps the function it returns, `deliver(kind, json)`, in Rust: the page
// only ever gets `window.forza`, never `send` or `deliver`.
//
// A second argument, `sendLayout` (string -> nothing), is only given for a settings page shown
// inside the app (top frame): it is the channel of the layout reporter below, which tells the
// app the page's content height and whether the wheel can still scroll it. It is no API of the
// page; the page only feels it through the reports being sent.
//
// Adding to the API later means: add a member to `forza` below and, if the app pushes something
// new into the page, a handler under `handlers` (the helper delivers a message of kind K by
// calling `handlers[K](json)`).
(function (send, sendLayout) {
  "use strict";

  // Everything the API relies on is captured now, so a page that later replaces JSON.parse,
  // setTimeout or console cannot break (or spy on) the API.
  const parse = JSON.parse;
  const stringify = JSON.stringify;
  const setTimer = globalThis.setTimeout.bind(globalThis);
  const clearTimer = globalThis.clearTimeout.bind(globalThis);
  const logError = typeof console !== "undefined" && console.error ? console.error.bind(console) : function () {};
  const logWarn = typeof console !== "undefined" && console.warn ? console.warn.bind(console) : function () {};
  const requestFrame = typeof globalThis.requestAnimationFrame === "function" ? globalThis.requestAnimationFrame.bind(globalThis) : function (f) { return setTimer(f, 16); };
  const cancelFrame = typeof globalThis.cancelAnimationFrame === "function" ? globalThis.cancelAnimationFrame.bind(globalThis) : clearTimer;
  const computedStyle = typeof globalThis.getComputedStyle === "function" ? globalThis.getComputedStyle.bind(globalThis) : null;

  const MAX_CALL = 256 * 1024; // the helper refuses bigger messages too
  const CALL_TIMEOUT_MS = 30000;

  let data = null; // latest data object, null before the first one
  const listeners = [];
  let nextCallId = 1;
  const pending = new Map(); // call id -> { resolve, reject, timer }

  // ---- page -> app ------------------------------------------------------------------------

  // forza.call(name, payload): send a message to the app. Returns a Promise that settles when
  // the app answers (resolved with its result, rejected with an Error on an error answer or
  // after 30 s without one). A call nobody answers is simply a message; add `.catch(() => {})`
  // when you ignore the Promise, or the rejected one is reported in the console.
  function call(name, payload) {
    if (typeof name !== "string" || name.length === 0) {
      return Promise.reject(new TypeError("forza.call: name must be a non-empty string"));
    }
    const id = nextCallId++;
    let text;
    try {
      text = stringify({ id: id, name: name, payload: payload });
    } catch (e) {
      return Promise.reject(e);
    }
    if (text.length > MAX_CALL) {
      return Promise.reject(new RangeError("forza.call: message too big (limit 256 KiB)"));
    }
    return new Promise(function (resolve, reject) {
      const timer = setTimer(function () {
        if (pending.delete(id)) reject(new Error("forza.call: no answer from the app"));
      }, CALL_TIMEOUT_MS);
      pending.set(id, { resolve: resolve, reject: reject, timer: timer });
      send(text);
    });
  }

  // ---- the minimap ------------------------------------------------------------------------

  // The app draws its own minimap where the page says (the picture is never handed into the page).
  // set(placement) -> Promise: resolved with {ok: true[, warnings: [...]]} (warnings are also
  // printed with console.warn), rejected with an Error saying what is wrong with the placement.
  // The checks are the app's; nothing is checked here. A call per frame is fine.
  function setMinimap(placement) {
    return call("minimap.set", placement).then(function (result) {
      const w = result && result.warnings;
      if (Array.isArray(w)) {
        for (let i = 0; i < w.length; i++) logWarn("forza.minimap: " + w[i]);
      }
      return result;
    });
  }

  function clearMinimap() {
    return call("minimap.clear");
  }

  // The corner radius of an element's CSS, in px (a percentage is of the shorter side).
  function cssRadius(el, w, h) {
    if (!computedStyle) return 0;
    const v = String(computedStyle(el).borderTopLeftRadius || "");
    const n = parseFloat(v);
    if (!isFinite(n)) return 0;
    return v.indexOf("%") >= 0 ? (n / 100) * Math.min(w, h) : n;
  }

  // follow(element[, options]): keep the minimap on a DOM element: its rectangle (and its CSS
  // corner radius, unless options.radius is given) is read every frame and sent when it changed.
  // options: the rest of a placement (shape, radius, layer, settings). Returns stop(), which
  // stops following and removes the minimap.
  function followMinimap(el, options) {
    if (!el || typeof el.getBoundingClientRect !== "function") {
      throw new TypeError("forza.minimap.follow: the first argument must be a DOM element");
    }
    let stopped = false;
    let frame = 0;
    let last = "";
    function tick() {
      if (stopped) return;
      frame = requestFrame(tick);
      const r = el.getBoundingClientRect();
      const p = Object.assign({}, options, { x: r.left, y: r.top, width: r.width, height: r.height });
      if (p.radius === undefined && p.shape !== "circle") p.radius = cssRadius(el, r.width, r.height);
      const key = [p.x, p.y, p.width, p.height, p.radius].join(",");
      if (key === last) return;
      last = key;
      setMinimap(p).catch(logError);
    }
    tick();
    return function stop() {
      if (stopped) return;
      stopped = true;
      cancelFrame(frame);
      clearMinimap().catch(function () {});
    };
  }

  // ---- settings ---------------------------------------------------------------------------

  // The theme's own settings: one object, saved by the app per theme, the same for every page of
  // the theme (the overlay and the settings page). The app owns it; this is a mirror that the app
  // keeps current. Everything is checked by the app (names, sizes), nothing here.
  //
  // Objects are never built with `obj[name] = ...` from a name that came from outside: a name
  // like "__proto__" would then change the prototype instead of adding a setting. Parsed JSON
  // defines own properties, and `defineProperty` below does the same.
  const hasOwn = Object.prototype.hasOwnProperty;
  const keysOf = Object.keys;
  const freeze = Object.freeze;
  const defineProp = Object.defineProperty;
  const SETTINGS_WAIT_MS = 3000;

  let settings = freeze(parse("{}")); // current values; replaced (never changed) on every update
  let settingsRev = 0; // the app's revision of `settings`; 0 = nothing received yet
  const settingsListeners = [];
  const settingsWaiters = []; // { rev, resolve, timer }: calls waiting for their own change to arrive

  // An update from the app: `next` replaces `settings`; listeners hear which names changed.
  function applySettings(rev, next) {
    if (rev <= settingsRev) return; // the one we have, or an older one
    const prev = settings;
    const changed = [];
    const nextKeys = keysOf(next);
    for (let i = 0; i < nextKeys.length; i++) {
      const k = nextKeys[i];
      if (!hasOwn.call(prev, k) || stringify(prev[k]) !== stringify(next[k])) changed.push(k);
    }
    const prevKeys = keysOf(prev);
    for (let i = 0; i < prevKeys.length; i++) {
      if (!hasOwn.call(next, prevKeys[i])) changed.push(prevKeys[i]);
    }
    settings = freeze(next);
    settingsRev = rev;
    for (let i = settingsWaiters.length - 1; i >= 0; i--) {
      const w = settingsWaiters[i];
      if (w.rev <= rev) {
        settingsWaiters.splice(i, 1);
        clearTimer(w.timer);
        w.resolve();
      }
    }
    if (changed.length === 0) return;
    const snapshot = settingsListeners.slice();
    for (let i = 0; i < snapshot.length; i++) {
      try {
        snapshot[i](settings, changed.slice());
      } catch (e) {
        logError(e);
      }
    }
  }

  // Resolves once this page has received revision `rev` (or after 3 s, so a lost update cannot
  // hang a page): after `await forza.settings.set(...)`, `forza.settings.values` is up to date.
  function whenApplied(rev) {
    if (settingsRev >= rev) return Promise.resolve();
    return new Promise(function (resolve) {
      const w = { rev: rev, resolve: resolve, timer: 0 };
      w.timer = setTimer(function () {
        const i = settingsWaiters.indexOf(w);
        if (i >= 0) settingsWaiters.splice(i, 1);
        resolve();
      }, SETTINGS_WAIT_MS);
      settingsWaiters.push(w);
    });
  }

  function settingsCall(name, payload) {
    return call(name, payload).then(function (r) {
      const rev = r && typeof r.rev === "number" ? r.rev : 0;
      const changed = r && Array.isArray(r.changed) ? r.changed : [];
      return whenApplied(rev).then(function () {
        return { changed: changed };
      });
    });
  }

  function checkSettingValue(name, v) {
    const t = typeof v;
    if (t === "undefined" || t === "function" || t === "symbol") {
      throw new TypeError('forza.settings.set: the value of "' + name + '" is ' + t + ", which JSON cannot hold (use remove() to delete a setting)");
    }
  }

  // set(name, value) or set({name: value, ...}) -> Promise<{changed: [names]}>. Resolves when the
  // app has stored the change AND this page has received it (so `values` is current).
  function setSetting(a, b) {
    let values;
    try {
      if (typeof a === "string") {
        if (arguments.length < 2) throw new TypeError("forza.settings.set(name, value): the value is missing");
        checkSettingValue(a, b);
        values = {};
        defineProp(values, a, { value: b, enumerable: true, configurable: true, writable: true });
      } else if (a !== null && typeof a === "object" && !Array.isArray(a)) {
        const ks = keysOf(a);
        for (let i = 0; i < ks.length; i++) checkSettingValue(ks[i], a[ks[i]]);
        values = a;
      } else {
        throw new TypeError("forza.settings.set: pass (name, value) or an object of name: value pairs");
      }
    } catch (e) {
      return Promise.reject(e);
    }
    return settingsCall("settings.set", { values: values });
  }

  // remove(name) or remove([names]) -> Promise<{changed: [names]}>
  function removeSetting(a) {
    const keys = Array.isArray(a) ? a : [a];
    for (let i = 0; i < keys.length; i++) {
      if (typeof keys[i] !== "string") return Promise.reject(new TypeError("forza.settings.remove: pass a name or a list of names (strings)"));
    }
    return settingsCall("settings.remove", { keys: keys });
  }

  // reset() -> Promise<{changed: [names]}>: removes every setting (the page's own defaults apply).
  function resetSettings() {
    return settingsCall("settings.reset", null);
  }

  // onChange(cb): cb(values, changedNames) after every change, from this page, any other page of
  // the theme, or an edit of the file. Not called for the values the page starts with. Returns a
  // function that unsubscribes.
  function onSettingsChange(cb) {
    if (typeof cb !== "function") throw new TypeError("forza.settings.onChange: callback must be a function");
    settingsListeners.push(cb);
    return function unsubscribe() {
      const i = settingsListeners.indexOf(cb);
      if (i >= 0) settingsListeners.splice(i, 1);
    };
  }

  // ---- data on request --------------------------------------------------------------------

  // The kinds a theme can ask for in `theme.json` "data": the app sends each one once after the
  // page loaded, and again only when its content changed. A kind the theme did not ask for is
  // never sent: its member stays null for ever. The names are the manifest's, spelled the same as
  // the members of `forza` ("raceLines" -> forza.raceLines).
  const REQUESTABLE = ["roads", "pois", "raceLines", "route", "powerCurves"];
  const requested = Object.create(null); // kind -> latest value (an object), absent until delivered
  const requestedListeners = Object.create(null); // kind -> [callbacks]
  for (let i = 0; i < REQUESTABLE.length; i++) requestedListeners[REQUESTABLE[i]] = [];

  // A delivery from the app: `json` is the text of the kind's object. The value replaces the old
  // one as a whole (top level frozen; the arrays inside are the page's to read, not to change).
  function applyRequested(kind, json) {
    const value = freeze(parse(json));
    requested[kind] = value;
    const snapshot = requestedListeners[kind].slice();
    for (let i = 0; i < snapshot.length; i++) {
      try {
        snapshot[i](value);
      } catch (e) {
        logError(e);
      }
    }
  }

  // onRequested(kind, cb): cb(value) for every delivery from now on, not for the current value
  // (read forza.<kind> for that). Throws for a name that is not a kind. Returns unsubscribe().
  function onRequested(kind, cb) {
    if (typeof kind !== "string" || !hasOwn.call(requestedListeners, kind)) {
      throw new TypeError("forza.onRequested: the kind must be one of " + REQUESTABLE.join(", "));
    }
    if (typeof cb !== "function") throw new TypeError("forza.onRequested: callback must be a function");
    const list = requestedListeners[kind];
    list.push(cb);
    return function unsubscribe() {
      const i = list.indexOf(cb);
      if (i >= 0) list.splice(i, 1);
    };
  }

  // ---- layout reporter (a settings page shown in the app) ---------------------------------

  // The app shows the settings page in a card and sizes the card to the page. For that it needs
  // two things, sent as the text "h,up,down" through `sendLayout` whenever either changes (at
  // most every 40 ms): h = the page's content height in CSS px, up / down (1 or 0) = whether a
  // wheel turn over the pointer can still scroll something up / down (the app then lets the wheel
  // scroll its own tab when the page cannot). h is the document element's own height when the
  // page fits its view (a page that fills the view with `min-height: 100vh` thus reports the view's
  // height, which the app does not take as "grow"), else the scroll height.
  function startLayoutReporter() {
    const doc = globalThis.document;
    const Observer = globalThis.ResizeObserver;
    const addEvt = globalThis.EventTarget && globalThis.EventTarget.prototype.addEventListener;
    if (!doc || !computedStyle || !addEvt) return;
    const THROTTLE_MS = 40;
    let timer = 0;
    let last = "";
    let hovered = null; // the element under the pointer; null when the pointer is outside the page

    // Chromium hands a wheel turn to the innermost scrollable element that can move that way, then
    // to its parents, last to the page: so "there is room" means any of them can move.
    function measureRoom(de) {
      let up = false;
      let down = false;
      const rootOverflow = computedStyle(de).overflowY;
      const bodyIsViewport = rootOverflow === "visible"; // `overflow` of body then belongs to the viewport
      for (let el = hovered; el && el !== de; el = el.parentElement) {
        if (el === doc.body && bodyIsViewport) continue;
        if (el.scrollHeight <= el.clientHeight + 1) continue;
        const oy = computedStyle(el).overflowY;
        if (oy !== "auto" && oy !== "scroll" && oy !== "overlay") continue;
        if (el.scrollTop > 0) up = true;
        if (el.scrollTop + el.clientHeight < el.scrollHeight - 1) down = true;
      }
      const viewportOverflow = bodyIsViewport && doc.body ? computedStyle(doc.body).overflowY : rootOverflow;
      const se = doc.scrollingElement;
      if (se && viewportOverflow !== "hidden" && viewportOverflow !== "clip") {
        if (se.scrollTop > 0) up = true;
        if (se.scrollTop + se.clientHeight < se.scrollHeight - 1) down = true;
      }
      return [up, down];
    }

    function measure() {
      timer = 0;
      const de = doc.documentElement;
      if (!de) return;
      let h = de.scrollHeight;
      if (h <= de.clientHeight + 1) h = de.getBoundingClientRect().height;
      const room = measureRoom(de);      const key = Math.ceil(h) + "," + (room[0] ? 1 : 0) + "," + (room[1] ? 1 : 0);
      if (key === last) return;
      last = key;
      sendLayout(key);
    }

    function schedule() {
      if (!timer) timer = setTimer(measure, THROTTLE_MS);
    }

    function start() {
      if (Observer && doc.documentElement) {
        const ro = new Observer(schedule);
        ro.observe(doc.documentElement);
        if (doc.body) ro.observe(doc.body);
      }
      schedule();
    }

    if (doc.readyState === "loading") addEvt.call(doc, "DOMContentLoaded", start);
    else start();
    addEvt.call(globalThis, "load", schedule);
    addEvt.call(globalThis, "resize", schedule);
    addEvt.call(doc, "scroll", schedule, true);
    addEvt.call(doc, "mouseover", function (e) {
      hovered = e.target && e.target.nodeType === 1 ? e.target : null;
      schedule();
    }, true);
    addEvt.call(doc, "mouseout", function (e) {
      if (!e.relatedTarget) hovered = null;
      schedule();
    }, true);
  }

  if (typeof sendLayout === "function") startLayoutReporter();

  // ---- app -> page ------------------------------------------------------------------------

  const handlers = {
    // The theme's settings: {"rev":N,"s":{...}}.
    settings: function (json) {
      const m = parse(json);
      if (m && typeof m.rev === "number" && m.s && typeof m.s === "object") applySettings(m.rev, m.s);
    },
    // A data frame: the JSON text of the data object.
    data: function (json) {
      data = parse(json);
      const snapshot = listeners.slice();
      for (let i = 0; i < snapshot.length; i++) {
        try {
          snapshot[i](data);
        } catch (e) {
          logError(e);
        }
      }
    },
    // The app's answer to a call: {"id":N,"ok":true,"result":...} or {"id":N,"ok":false,"error":"..."}.
    reply: function (json) {
      const m = parse(json);
      const p = pending.get(m.id);
      if (!p) return;
      pending.delete(m.id);
      clearTimer(p.timer);
      if (m.ok) p.resolve(m.result);
      else p.reject(new Error(typeof m.error === "string" ? m.error : "forza.call failed"));
    },
  };

  // ---- the API ----------------------------------------------------------------------------

  const forza = {
    version: "1.3",
    // The latest data object, or null before the first one arrived.
    get data() {
      return data;
    },
    // Data on request (version 1.3): the latest delivery of each kind, or null until the app has
    // delivered it, and null for ever for a kind the theme's manifest did not ask for.
    get roads() {
      return requested.roads || null;
    },
    get pois() {
      return requested.pois || null;
    },
    get raceLines() {
      return requested.raceLines || null;
    },
    get route() {
      return requested.route || null;
    },
    get powerCurves() {
      return requested.powerCurves || null;
    },
    onRequested: onRequested,
    // forza.onData(cb): cb(dataObject) for every data object that arrives from now on (not for
    // the current one: read forza.data for that). Returns a function that unsubscribes.
    onData: function (cb) {
      if (typeof cb !== "function") throw new TypeError("forza.onData: callback must be a function");
      listeners.push(cb);
      return function unsubscribe() {
        const i = listeners.indexOf(cb);
        if (i >= 0) listeners.splice(i, 1);
      };
    },
    call: call,
    minimap: Object.freeze({ set: setMinimap, clear: clearMinimap, follow: followMinimap }),
    settings: freeze({
      // The current settings object (frozen, replaced on every change); {} when nothing is saved.
      // Already filled when the page's first script runs.
      get values() {
        return settings;
      },
      set: setSetting,
      remove: removeSetting,
      reset: resetSettings,
      onChange: onSettingsChange,
    }),
  };
  Object.freeze(forza);
  // Not writable, not configurable: a theme cannot replace the API by accident.
  Object.defineProperty(globalThis, "forza", { value: forza, enumerable: true });

  return function deliver(kind, json) {
    // "static:<kind>": a delivery of data on request (the helper only passes the five kinds on).
    if (kind.length > 7 && kind.slice(0, 7) === "static:") {
      const k = kind.slice(7);
      if (hasOwn.call(requestedListeners, k)) applyRequested(k, json);
      return;
    }
    const h = handlers[kind];
    if (h) h(json);
  };
})
