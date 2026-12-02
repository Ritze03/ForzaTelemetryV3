// The `forza` script API of an overlay theme page (API version 1.1).
//
// The helper (`crates/forza-web`) evaluates this file in every theme page's JavaScript context
// as soon as the context exists, before any script of the page runs. The file is ONE function
// expression. The helper calls it with `send`, a native function (string -> nothing) that hands
// a text to the app, and keeps the function it returns, `deliver(kind, json)`, in Rust: the page
// only ever gets `window.forza`, never `send` or `deliver`.
//
// Adding to the API later (settings ...) means: add a member to `forza` below and, if the app
// pushes something new into the page, a handler under `handlers` (the helper delivers a message
// of kind K by calling `handlers[K](json)`).
(function (send) {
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

  // ---- app -> page ------------------------------------------------------------------------

  const handlers = {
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
    version: "1.1",
    // The latest data object, or null before the first one arrived.
    get data() {
      return data;
    },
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
  };
  Object.freeze(forza);
  // Not writable, not configurable: a theme cannot replace the API by accident.
  Object.defineProperty(globalThis, "forza", { value: forza, enumerable: true });

  return function deliver(kind, json) {
    const h = handlers[kind];
    if (h) h(json);
  };
})
