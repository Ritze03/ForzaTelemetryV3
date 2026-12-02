//! Render-process side of the `forza` script API. CEF runs this code in Chromium's renderer
//! process (the helper binary started again with `--type=renderer`).
//!
//! * `on_context_created`: for a frame of the theme scheme, evaluate `assets/theme-api/forza.js`
//!   (a function expression) in the new context, call it with the native `send` function and keep
//!   the `deliver` function it returns. Nothing of this is reachable from the page except
//!   `window.forza`, which `forza.js` defines itself.
//! * `on_process_message_received`: the browser process sends `forza.msg` [kind, json]; it is
//!   handed to `deliver(kind, json)` in every theme context of that browser. For `data` the
//!   renderer answers `forza.ack`, which lets the browser send the next frame (see "Ordering" in
//!   `docs/features/themes.md`), and remembers the text so a page that is created later starts
//!   with `forza.data` already set.
//! * `send(text)` (called by `forza.call`) becomes a `forza.call` message to the browser process.
//!
//! Everything here runs on the renderer's main thread (`thread_local` is enough).

use std::cell::RefCell;
use std::ffi::c_int;

use cef::*;

use crate::theme;

/// `forza.js`: one function expression, see the file's header.
const FORZA_JS: &str = include_str!("../../../assets/theme-api/forza.js");

struct Ctx {
    browser: i32,
    frame: String,
    context: V8Context,
    deliver: V8Value,
}

thread_local! {
    static CTXS: RefCell<Vec<Ctx>> = const { RefCell::new(Vec::new()) };
    /// The newest data text this process has seen, for pages created afterwards.
    static LAST_DATA: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The newest `settings` text (`{"rev":N,"s":{...}}`): from the browser's creation (`extra_info`,
    /// before the first page exists) and from every `settings` message since. A page is created
    /// with it delivered before any of its scripts run.
    static LAST_SETTINGS: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The browser was created for a settings page shown in the app (`EXTRA_LAYOUT`): its pages
    /// get the layout reporter of `forza.js`.
    static REPORT_LAYOUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The revision at the start of a settings text (`{"rev":N,...`), 0 when there is none.
fn settings_rev(text: &str) -> u64 {
    text.strip_prefix("{\"rev\":").map_or(0, |r| r.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0))
}

/// The key of the settings text in the browser's `extra_info` (`main.rs` sets it, `on_browser_created` reads it).
pub const EXTRA_SETTINGS: &str = "forza.settings";

/// The key in `extra_info` that makes the helper give the page's `forza.js` a layout reporter
/// (`main.rs` sets it for `--forza-report-layout`, `on_browser_created` reads it).
pub const EXTRA_LAYOUT: &str = "forza.layout";

fn text(s: &CefStringUserfree) -> String {
    CefString::from(s).to_string()
}

fn str_value(s: &str) -> Option<V8Value> {
    v8_value_create_string(Some(&CefString::from(s)))
}

// `send(text)`: page -> browser process. Only `forza.js` holds a reference to it.
wrap_v8_handler! {
    struct SendHandler;

    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>,
        ) -> c_int {
            let Some(arg) = arguments.and_then(|a| a.first()).and_then(|v| v.as_ref()) else { return 1 };
            if arg.is_string() != 1 {
                return 1;
            }
            let body = text(&arg.string_value());
            if body.len() > crate::ctl::MAX_CALL {
                return 1;
            }
            let Some(frame) = v8_context_get_current_context().and_then(|c| c.frame()) else { return 1 };
            let Some(mut msg) = process_message_create(Some(&CefString::from("forza.call"))) else { return 1 };
            if let Some(args) = msg.argument_list() {
                args.set_string(0, Some(&CefString::from(body.as_str())));
                frame.send_process_message(ProcessId::BROWSER, Some(&mut msg));
            }
            1
        }
    }
}

// `sendLayout(text)`: page -> browser process, the layout reporter's own channel (`h,up,down`, see
// `ctl::layout_line`). Only handed to `forza.js` of a settings page in the app, and only
// `forza.js` holds it; the browser process parses the text strictly and rate-limits it.
wrap_v8_handler! {
    struct LayoutHandler;

    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            _exception: Option<&mut CefString>,
        ) -> c_int {
            let Some(arg) = arguments.and_then(|a| a.first()).and_then(|v| v.as_ref()) else { return 1 };
            if arg.is_string() != 1 {
                return 1;
            }
            let body = text(&arg.string_value());
            if body.len() > 64 {
                return 1;
            }
            let Some(frame) = v8_context_get_current_context().and_then(|c| c.frame()) else { return 1 };
            let Some(mut msg) = process_message_create(Some(&CefString::from("forza.layout"))) else { return 1 };
            if let Some(args) = msg.argument_list() {
                args.set_string(0, Some(&CefString::from(body.as_str())));
                frame.send_process_message(ProcessId::BROWSER, Some(&mut msg));
            }
            1
        }
    }
}

/// Call `deliver(kind, payload)` inside `context`.
fn deliver(context: &V8Context, deliver: &V8Value, kind: &str, payload: &str) {
    let mut context = context.clone();
    if context.enter() != 1 {
        return;
    }
    if let (Some(k), Some(p)) = (str_value(kind), str_value(payload)) {
        let _ = deliver.execute_function_with_context(Some(&mut context), None, Some(&[Some(k), Some(p)]));
    }
    context.exit();
}

fn install(browser: i32, frame: &Frame, context: &mut V8Context) {
    let mut ret = None;
    let mut exc = None;
    let url = CefString::from("forza://api/forza.js");
    if context.eval(Some(&CefString::from(FORZA_JS)), Some(&url), 1, Some(&mut ret), Some(&mut exc)) != 1 {
        eprintln!("forza-web: forza.js did not evaluate: {}", exc.map(|e| text(&e.message())).unwrap_or_default());
        return;
    }
    let Some(factory) = ret.filter(|f| f.is_function() == 1) else {
        eprintln!("forza-web: forza.js did not return a function");
        return;
    };
    let Some(send) = v8_value_create_function(Some(&CefString::from("send")), Some(&mut SendHandler::new())) else { return };
    // The second argument is the layout reporter's channel: a settings page in the app, top frame only.
    let mut args = vec![Some(send)];
    if REPORT_LAYOUT.get() && frame.is_main() == 1 {
        args.extend(v8_value_create_function(Some(&CefString::from("sendLayout")), Some(&mut LayoutHandler::new())).map(Some));
    }
    let Some(d) = factory.execute_function_with_context(Some(context), None, Some(args.as_slice())).filter(|d| d.is_function() == 1) else {
        eprintln!("forza-web: forza.js threw while starting");
        return;
    };
    // Settings first: a page reads `forza.settings.values` at its first paint, and must not see
    // an empty object for a moment.
    if let Some(json) = LAST_SETTINGS.with_borrow(|l| l.clone()) {
        deliver(context, &d, "settings", &json);
    }
    if let Some(json) = LAST_DATA.with_borrow(|l| l.clone()) {
        deliver(context, &d, "data", &json);
    }
    CTXS.with_borrow_mut(|c| c.push(Ctx { browser, frame: text(&frame.identifier()), context: context.clone(), deliver: d }));
}

/// Run in EVERY frame's context (also `about:blank` and `srcdoc` iframes, which the page can reach),
/// **with the network granted or not**. WebRTC sends UDP (STUN / TURN, with a username the page
/// chooses) to any address without any request handler, CSP or proxy seeing it, and WebTransport
/// opens QUIC (UDP) the same way, past the proxy. A HUD theme has no use for either. Chromium's own
/// settings for WebRTC did not work (see `no_network_switches` in `main.rs`; `disable-features`
/// and `disable-blink-features` for `WebTransport` changed nothing either), so the constructors
/// are removed. *Not reached:* web workers (CEF has no hook for their contexts). `RTCPeerConnection`
/// is not exposed in workers; `WebTransport` is, and there only the page's CSP (network off) stops it.
/// The second line (I16): a settings page is shown inside the app's window and takes the user's
/// mouse and keyboard, so it gets no way to grab the pointer or to cover more than its own box
/// (`requestPointerLock`, `requestFullscreen`). The helper does not give it either (no pointer
/// lock handler, the view never changes size by itself), this is the belt behind the braces.
/// The third line: `window.close()` would close the browser and end the helper (CEF treats a
/// script's close of the only window like the user's), so `close` is a no-op on `Window.prototype`
/// and on the window itself, in every frame (`iframe.contentWindow.close`, `self.close`,
/// `top.close` all reach one of the two). The life-span handler's `do_close` refuses a close the
/// helper did not ask for as the second layer (`browser::WebLifeSpan`).
const HARDEN_JS: &str = "for (const n of ['RTCPeerConnection', 'webkitRTCPeerConnection', 'RTCDataChannel', 'WebTransport']) { try { delete window[n]; } catch (e) {} } \
for (const n of ['requestPointerLock', 'requestFullscreen', 'webkitRequestFullscreen', 'webkitRequestFullScreen']) { try { delete Element.prototype[n]; } catch (e) {} } \
try { const none = function close() {}; Object.defineProperty(Window.prototype, 'close', { value: none, writable: false, configurable: false }); Object.defineProperty(window, 'close', { value: none, writable: false, configurable: false }); } catch (e) {}";

// Second run of `HARDEN_JS`, when a frame's load starts. Chromium adds `RTCDataChannel` and
// `WebTransport` to the global object *after* `on_context_created` (measured: not there at context
// creation, there later), so the first run alone leaves them in place.
wrap_load_handler! {
    struct HardenOnLoad;

    impl LoadHandler {
        fn on_load_start(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition_type: TransitionType) {
            if let Some(mut ctx) = frame.and_then(|f| f.v8_context()) {
                let (mut ret, mut exc) = (None, None);
                ctx.eval(Some(&CefString::from(HARDEN_JS)), Some(&CefString::from("forza://api/harden-load.js")), 1, Some(&mut ret), Some(&mut exc));
            }
        }
    }
}

wrap_render_process_handler! {
    pub struct ThemeRenderHandler;

    impl RenderProcessHandler {
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(HardenOnLoad::new())
        }

        // The browser exists in this process, before its first page: take the settings the helper
        // passed along when it created it.
        fn on_browser_created(&self, _browser: Option<&mut Browser>, extra_info: Option<&mut DictionaryValue>) {
            if let Some(extra) = extra_info {
                if extra.has_key(Some(&CefString::from(EXTRA_LAYOUT))) == 1 {
                    REPORT_LAYOUT.set(true);
                }
                let key = CefString::from(EXTRA_SETTINGS);
                if extra.has_key(Some(&key)) == 1 {
                    let json = text(&extra.string(Some(&key)));
                    // CEF calls this again after a reload, with the same (by now old) creation
                    // info: only take it when it is newer than what the messages have delivered.
                    LAST_SETTINGS.with_borrow_mut(|l| {
                        if l.as_deref().map_or(true, |have| settings_rev(&json) > settings_rev(have)) {
                            *l = Some(json);
                        }
                    });
                }
            }
        }

        fn on_context_created(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            let (Some(browser), Some(frame), Some(context)) = (browser, frame, context) else { return };
            let (mut ret, mut exc) = (None, None);
            context.eval(Some(&CefString::from(HARDEN_JS)), Some(&CefString::from("forza://api/harden.js")), 1, Some(&mut ret), Some(&mut exc));
            // Only documents of the theme scheme get the API (not about:blank, not a data: page).
            if theme::theme_path(&text(&frame.url())).is_none() {
                return;
            }
            install(browser.identifier(), frame, context);
        }

        fn on_context_released(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _context: Option<&mut V8Context>) {
            let (Some(browser), Some(frame)) = (browser, frame) else { return };
            let (b, f) = (browser.identifier(), text(&frame.identifier()));
            CTXS.with_borrow_mut(|c| c.retain(|x| !(x.browser == b && x.frame == f)));
        }

        fn on_process_message_received(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> c_int {
            let (Some(browser), Some(message)) = (browser, message) else { return 0 };
            if text(&message.name()) != "forza.msg" {
                return 0;
            }
            let Some(args) = message.argument_list() else { return 1 };
            let (kind, payload) = (text(&args.string(0)), text(&args.string(1)));
            if kind == "data" {
                LAST_DATA.with_borrow_mut(|l| *l = Some(payload.clone()));
            } else if kind == "settings" {
                LAST_SETTINGS.with_borrow_mut(|l| *l = Some(payload.clone()));
            }
            // Clone the targets out first: the page's callbacks may create contexts (iframes).
            let id = browser.identifier();
            let targets: Vec<(V8Context, V8Value)> =
                CTXS.with_borrow(|c| c.iter().filter(|x| x.browser == id).map(|x| (x.context.clone(), x.deliver.clone())).collect());
            for (context, d) in &targets {
                deliver(context, d, &kind, &payload);
            }
            if kind == "data" {
                if let (Some(frame), Some(mut ack)) = (frame, process_message_create(Some(&CefString::from("forza.ack")))) {
                    frame.send_process_message(ProcessId::BROWSER, Some(&mut ack));
                }
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{settings_rev, HARDEN_JS};

    #[test]
    fn the_hardening_covers_every_name_it_promises() {
        // The behaviour is checked live (`ui::settings_live`); this keeps the list from losing a name.
        for n in ["RTCPeerConnection", "WebTransport", "requestPointerLock", "requestFullscreen", "Window.prototype, 'close'", "window, 'close'"] {
            assert!(HARDEN_JS.contains(n), "{n}");
        }
    }

    #[test]
    fn the_revision_is_read_from_the_front_of_a_settings_text() {
        assert_eq!(settings_rev(r#"{"rev":17,"s":{"rev":99}}"#), 17);
        assert_eq!(settings_rev(r#"{"rev":1,"s":{}}"#), 1);
        assert_eq!(settings_rev(r#"{"s":{}}"#), 0);
        assert_eq!(settings_rev(""), 0);
    }
}
