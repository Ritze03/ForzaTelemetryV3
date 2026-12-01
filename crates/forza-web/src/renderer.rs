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
}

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
    let Some(d) = factory.execute_function_with_context(Some(context), None, Some(&[Some(send)])).filter(|d| d.is_function() == 1) else {
        eprintln!("forza-web: forza.js threw while starting");
        return;
    };
    if let Some(json) = LAST_DATA.with_borrow(|l| l.clone()) {
        deliver(context, &d, "data", &json);
    }
    CTXS.with_borrow_mut(|c| c.push(Ctx { browser, frame: text(&frame.identifier()), context: context.clone(), deliver: d }));
}

/// Switch the browser process adds to its child processes when the theme has no network access.
pub const NET_OFF_SWITCH: &str = "forza-net-off";

/// Run in EVERY frame's context (also `about:blank` iframes, which the page can reach) while the
/// network is off. WebRTC sends UDP (STUN / TURN, with a username the page chooses) to any
/// address without any request handler or CSP seeing it. Chromium's own settings for it did not
/// work (see `NO_NETWORK_SWITCHES` in `main.rs`), so the constructors are removed.
const HARDEN_JS: &str = "for (const n of ['RTCPeerConnection', 'webkitRTCPeerConnection', 'RTCDataChannel']) { try { delete window[n]; } catch (e) {} }";

fn net_off() -> bool {
    use std::sync::OnceLock;
    static NET_OFF: OnceLock<bool> = OnceLock::new();
    *NET_OFF.get_or_init(|| {
        command_line_get_global().is_some_and(|c| c.has_switch(Some(&CefString::from(NET_OFF_SWITCH))) == 1)
    })
}

wrap_render_process_handler! {
    pub struct ThemeRenderHandler;

    impl RenderProcessHandler {
        fn on_context_created(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            let (Some(browser), Some(frame), Some(context)) = (browser, frame, context) else { return };
            if net_off() {
                let (mut ret, mut exc) = (None, None);
                context.eval(Some(&CefString::from(HARDEN_JS)), Some(&CefString::from("forza://api/harden.js")), 1, Some(&mut ret), Some(&mut exc));
            }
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
