//! The theme's own settings page inside the Theme page (plan step I16, D5, D13): a card that shows
//! the page's picture and forwards mouse, scroll and typing to it. Design, security rules and the
//! *why*: `docs/features/themes.md`, "The settings page in the Theme page (I16)" and
//! `docs/features/overlay.md`, "The Theme page".
//!
//! Two halves, so the second can be driven without a person:
//!
//! * [`Forwarder::translate`]: egui's input events of one frame -> [`Input`] values for the helper.
//!   Pure (no egui `Context`, no helper): the unit tests and the live test (`mod live`) call exactly
//!   this function with the exact egui events the Theme page gets.
//! * [`SettingsView`]: the card. It owns the [`PageRunner`] (the helper, on its own thread), draws
//!   the newest picture as an egui texture, applies the focus rules, and starts and stops the helper
//!   with the card's visibility.
//!
//! The UI thread never waits for the page: it sends commands over a channel, reads a state, and takes
//! the newest picture out of a mutex that is held for a pointer swap (`PageRunner`).
//!
//! **Focus and input rules** (the settings page is someone else's JavaScript in our window):
//! * the pointer is forwarded only while it is over the page's rectangle, on the page's own layer (a
//!   menu on top of it is not "over the page"), or while a button that went down inside is held (a
//!   slider or a selection being dragged keeps working outside, and the release is always delivered);
//! * the keyboard is forwarded only while the page has focus: a click inside gives it, Escape, a
//!   click outside, a click on another widget or the window losing focus take it away. Escape is
//!   never forwarded;
//! * wheel events over the page are the page's while it can scroll that way (its layout report says:
//!   [`page_takes_wheel`]); otherwise they are left to the outer scroll area, which scrolls. The page's
//!   height follows its content ([`follow_height`]);
//! * Ctrl+C / Ctrl+X / Ctrl+V arrive from egui as `Copy` / `Cut` / `Paste` events: paste is typed into
//!   the page as characters, copy and cut ask the helper for the page's selection.

use std::time::{Duration, Instant};

use egui::{vec2, Color32, CursorIcon, Event, Key, Modifiers, PointerButton, Pos2, Rect, Sense, Stroke, Ui, Vec2};

use crate::htmltheme::host::PageCursor;
use crate::htmltheme::page::{mods, Button, Input, Layout, PageRunner, PageState, Spec};
use crate::i18n::tr;
use crate::theme;
use crate::ui::overlay_tab::status_line;

/// One wheel notch ("line") in CSS px. *Why 60:* Chromium's own wheel step is 53 to 100 px
/// depending on the platform; this is in that range and feels like a browser.
const LINE_PX: f32 = 60.0;
/// Two presses of one button within this time (s) and distance (px) are a double (triple) click.
const MULTI_CLICK_S: f64 = 0.5;
const MULTI_CLICK_PX: f32 = 5.0;
/// A paste as one line: the ends trimmed, every run of line breaks one space, a tab a space, other
/// control characters dropped.
fn flatten_paste(s: &str) -> String {
    let lines: Vec<&str> = s.trim().split(['\r', '\n']).filter(|l| !l.is_empty()).collect();
    lines.join(" ").chars().filter_map(|c| if c == '\t' { Some(' ') } else { (!c.is_control()).then_some(c) }).collect()
}

/// At most this many characters of a paste or of one frame's typing are forwarded.
const MAX_TYPED: usize = 4096;
/// The page is resized this long after the card stopped changing size (a window being dragged
/// would otherwise restart the page's layout at every pixel).
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(150);
/// The helper stops this long after the card was last drawn (the Theme page or the Overlay tab was
/// left): long enough that a quick look at another tab and back does not restart it.
const GRACE: Duration = Duration::from_millis(1500);
/// Smallest page width, in CSS px. The picture (px = CSS px * scale) is capped so one frame stays
/// under about 36 MB, which bounds the helper's, the runner's and the GPU's work.
const MIN_W: f32 = 240.0;
const MAX_PICTURE_W: f32 = 3840.0;
const MAX_PICTURE_H: f32 = 2400.0;
/// The page's height (CSS px) before its first layout report, and its floor.
const DEFAULT_H: u32 = 360;
const MIN_PAGE_H: u32 = 120;
/// The page is at most this share of the window high, but at least [`MIN_MAX_H`] px: what fits on
/// screen with the rest of the Theme page; a taller page scrolls inside itself.
const MAX_SHARE: f32 = 0.7;
const MIN_MAX_H: f32 = 240.0;
/// A page that asks for more height this many times in a row without ever settling (its content
/// follows the view's height, like `min-height: calc(100vh + 10px)`) is not followed any further.
const MAX_GROWTH: u8 = 6;

// ---- egui events -> input for the page -----------------------------------------------------

/// What the Theme page knows about this frame.
pub struct FrameIn<'a> {
    /// `ui.input(|i| i.events)`.
    pub events: &'a [Event],
    /// The page's rectangle on screen, in points (= CSS px: the page's origin is `rect.min`).
    pub rect: Rect,
    /// Where the pointer is now (`ctx.pointer_latest_pos()`).
    pub pointer: Option<Pos2>,
    /// `ctx.input(|i| i.time)`, seconds.
    pub time: f64,
    /// Whether the page can still scroll under the pointer, from its newest layout report;
    /// `None` before the first (the page then gets every wheel turn).
    pub room: Option<Room>,
}

/// Whether the wheel can still scroll something in the page, up and down (the injected script's
/// report: `Layout::up` / `down`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub up: bool,
    pub down: bool,
}

/// Does the page get a wheel turn of `dy` CSS px (positive = the content moves down, i.e. scrolls
/// towards its top)? Only when it can scroll that way; otherwise the turn is the tab's, so a page
/// that does not scroll (or sits at its top / bottom) is no dead zone for the wheel. No report
/// yet, or no vertical part (a horizontal turn: the tab has no horizontal scroll): the page's.
/// *Why the app decides, from a report:* a round trip per wheel event would be slow and
/// non-deterministic; the report arrives when the room changes, before the next turn.
pub fn page_takes_wheel(dy: f32, room: Option<Room>) -> bool {
    match room {
        Some(r) if dy > 0.0 => r.up,
        Some(r) if dy < 0.0 => r.down,
        _ => true,
    }
}

/// The page height to use after a layout report `report` (its content height, CSS px) when the
/// page is `cur` high now, at most `max`. `grown` counts the consecutive increases (state).
///
/// * a report equal to the current height says nothing: the content either fits exactly or fills
///   the view (`min-height: 100vh`), and the content height cannot be told from the view's.
///   *This is the rule that keeps the view and the page from chasing each other.* The height stays.
///   (Only an exact match: the page reports its height rounded up, so content 0.6 px taller than the
///   view reports 1 px more, and that overflow, which would show a scrollbar, is followed.)
/// * a smaller report shrinks the page (to at least [`MIN_PAGE_H`]);
/// * a bigger one grows it, to at most `max` (beyond which the page scrolls inside itself), and at
///   most [`MAX_GROWTH`] times in a row: a page whose content height follows the view's (a
///   `calc(100vh + 10px)` one) would otherwise grow to `max` one step at a time.
pub fn follow_height(cur: u32, report: u32, max: u32, grown: &mut u8) -> u32 {
    let max = max.max(MIN_PAGE_H);
    let cur = cur.clamp(MIN_PAGE_H, max);
    if report == cur {
        *grown = 0;
        return cur;
    }
    if report < cur {
        *grown = 0;
        return report.max(MIN_PAGE_H);
    }
    let want = report.min(max);
    if want > cur {
        if *grown >= MAX_GROWTH {
            return cur;
        }
        *grown += 1;
    }
    want
}

/// The tallest the page may be in a window `window_h` points high at `ppp` pixels per point.
fn max_page_height(window_h: f32, ppp: f32) -> u32 {
    let scale = ppp.clamp(0.5, 4.0);
    (window_h * MAX_SHARE).max(MIN_MAX_H).min((MAX_PICTURE_H / scale).floor()).floor() as u32
}

/// What the Theme page must do with egui besides forwarding.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// `Some(true)`: the page took keyboard focus (a click inside); `Some(false)`: it gave it back.
    pub focus: Option<bool>,
    /// Ctrl+C / Ctrl+X was pressed while the page had focus: ask the page for its selection.
    pub copy: Option<CopyKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyKind {
    Copy,
    /// Copy, then delete the selection (a Backspace once the selection arrived).
    Cut,
}

/// The state between frames of the translation.
#[derive(Default)]
pub struct Forwarder {
    /// The page has keyboard focus.
    pub focused: bool,
    /// The pointer was over the page the last time we looked (a `MouseLeave` is due when it leaves).
    inside: bool,
    /// Which of left, middle, right went down inside the page and is still held.
    held: [bool; 3],
    last_press: Option<(f64, Pos2, PointerButton, u8)>,
    /// The last wheel turn over the page was left to the tab (the page had no room that way), so the
    /// tab's own scrolling must not be cancelled while it plays out. False when the page took it.
    pub pass_wheel: bool,
}

fn button_index(b: PointerButton) -> Option<(usize, Button, u32)> {
    match b {
        PointerButton::Primary => Some((0, Button::Left, mods::LEFT_BUTTON)),
        PointerButton::Middle => Some((1, Button::Middle, mods::MIDDLE_BUTTON)),
        PointerButton::Secondary => Some((2, Button::Right, mods::RIGHT_BUTTON)),
        _ => None,
    }
}

fn key_mods(m: &Modifiers) -> u32 {
    (if m.shift { mods::SHIFT } else { 0 }) | (if m.ctrl { mods::CTRL } else { 0 }) | (if m.alt { mods::ALT } else { 0 })
}

/// A Windows virtual-key code for a key egui reports (the page sees `keyCode` from it). Layout
/// independent keys only: letters and digits by their name, then the editing and cursor keys and
/// the punctuation keys; `None` for what a page has no use for (media keys, `Copy` ...).
fn vk(key: Key) -> Option<u8> {
    let name = key.name();
    let b = name.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit()) {
        return Some(b[0]); // 'A'..'Z' = 0x41.., '0'..'9' = 0x30..
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=12).contains(n)) {
        return Some(0x70 + n - 1);
    }
    Some(match key {
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::Escape => 0x1B,
        Key::Tab => 0x09,
        Key::Backspace => 0x08,
        Key::Enter => 0x0D,
        Key::Space => 0x20,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Home => 0x24,
        Key::End => 0x23,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::Minus => 0xBD,
        Key::Plus | Key::Equals => 0xBB,
        Key::Comma => 0xBC,
        Key::Period => 0xBE,
        Key::Slash | Key::Questionmark => 0xBF,
        Key::Backslash | Key::Pipe => 0xDC,
        Key::Semicolon | Key::Colon => 0xBA,
        Key::Quote => 0xDE,
        Key::Backtick => 0xC0,
        Key::OpenBracket | Key::OpenCurlyBracket => 0xDB,
        Key::CloseBracket | Key::CloseCurlyBracket => 0xDD,
        _ => return None,
    })
}

/// The platform scancode (Linux: evdev + 8, what X11 and Wayland keycodes are) of a physical key,
/// so the page's `event.code` is right. 0 when unknown: the page then gets `keyCode` and `key` only.
fn native(key: Key) -> u16 {
    const ROWS: [(&str, u16); 3] = [("QWERTYUIOP", 16), ("ASDFGHJKL", 30), ("ZXCVBNM", 44)];
    let name = key.name();
    if name.len() == 1 {
        let c = name.as_bytes()[0] as char;
        for (row, first) in ROWS {
            if let Some(i) = row.find(c) {
                return first + i as u16 + 8;
            }
        }
        if let Some(d) = c.to_digit(10) {
            return (if d == 0 { 11 } else { 1 + d as u16 }) + 8;
        }
    }
    let evdev = match key {
        Key::Escape => 1,
        Key::Backspace => 14,
        Key::Tab => 15,
        Key::Enter => 28,
        Key::Space => 57,
        Key::ArrowUp => 103,
        Key::PageUp => 104,
        Key::ArrowLeft => 105,
        Key::ArrowRight => 106,
        Key::End => 107,
        Key::ArrowDown => 108,
        Key::PageDown => 109,
        Key::Home => 102,
        Key::Insert => 110,
        Key::Delete => 111,
        Key::Minus => 12,
        Key::Plus | Key::Equals => 13,
        Key::OpenBracket | Key::OpenCurlyBracket => 26,
        Key::CloseBracket | Key::CloseCurlyBracket => 27,
        Key::Semicolon | Key::Colon => 39,
        Key::Quote => 40,
        Key::Backtick => 41,
        Key::Backslash | Key::Pipe => 43,
        Key::Comma => 51,
        Key::Period => 52,
        Key::Slash | Key::Questionmark => 53,
        _ => match name.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
            Some(n @ 1..=10) => 58 + n,
            Some(11) => 87,
            Some(12) => 88,
            _ => return 0,
        },
    };
    evdev + 8
}

/// Collects the inputs of one frame, keeping the order and folding a run of pointer moves into the
/// last one (a click is then preceded by exactly one move to where it happens).
struct Emit<'a> {
    out: &'a mut Vec<Input>,
    pending_move: Option<Input>,
}

impl Emit<'_> {
    fn flush(&mut self) {
        if let Some(m) = self.pending_move.take() {
            self.out.push(m);
        }
    }
    fn push(&mut self, i: Input) {
        self.flush();
        self.out.push(i);
    }
}

impl Forwarder {
    fn held_mods(&self) -> u32 {
        [mods::LEFT_BUTTON, mods::MIDDLE_BUTTON, mods::RIGHT_BUTTON].iter().zip(self.held).filter(|(_, h)| *h).fold(0, |a, (m, _)| a | m)
    }

    fn capture(&self) -> bool {
        self.held.iter().any(|h| *h)
    }

    /// Translate one frame's events. `hit(pos)` says whether a point is over the page (inside its
    /// rectangle and not covered by something drawn on top of it). Appends to `out`.
    pub fn translate(&mut self, f: &FrameIn, hit: &dyn Fn(Pos2) -> bool, out: &mut Vec<Input>) -> Outcome {
        let mut res = Outcome::default();
        let mut e = Emit { out, pending_move: None };
        let rel = |p: Pos2| p - f.rect.min;
        let mut wheel = Vec2::ZERO;
        let mut zoom = false;
        for ev in f.events {
            match ev {
                Event::PointerMoved(p) => {
                    if hit(*p) || self.capture() {
                        self.inside = true;
                        let r = rel(*p);
                        e.pending_move = Some(Input::MouseMove { x: r.x, y: r.y, mods: self.held_mods() });
                    } else if std::mem::take(&mut self.inside) {
                        e.push(Input::MouseLeave { mods: 0 });
                    }
                }
                Event::PointerGone => {
                    if std::mem::take(&mut self.inside) && !self.capture() {
                        e.push(Input::MouseLeave { mods: 0 });
                    }
                }
                Event::PointerButton { pos, button, pressed, modifiers } => {
                    let Some((i, b, flag)) = button_index(*button) else { continue };
                    let r = rel(*pos);
                    if *pressed {
                        if hit(*pos) {
                            if !self.focused {
                                self.focused = true;
                                res.focus = Some(true);
                                e.push(Input::Focus(true));
                            }
                            let clicks = match self.last_press {
                                Some((t, p, pb, n)) if pb == *button && f.time - t <= MULTI_CLICK_S && p.distance(*pos) <= MULTI_CLICK_PX => (n + 1).min(3),
                                _ => 1,
                            };
                            self.last_press = Some((f.time, *pos, *button, clicks));
                            self.held[i] = true;
                            self.inside = true;
                            e.push(Input::MouseMove { x: r.x, y: r.y, mods: self.held_mods() & !flag });
                            e.push(Input::MouseButton { x: r.x, y: r.y, button: b, down: true, clicks, mods: key_mods(modifiers) | self.held_mods() });
                        } else if self.focused {
                            // A click anywhere else takes the keys back.
                            self.focused = false;
                            res.focus = Some(false);
                            e.push(Input::Focus(false));
                        }
                    } else if self.held[i] {
                        // The release always reaches the page, wherever it happens: a button that
                        // went down inside must come up inside, or a drag would never end.
                        let clicks = self.last_press.map_or(1, |(.., n)| n);
                        let still = self.held_mods() & !flag;
                        self.held[i] = false;
                        e.push(Input::MouseMove { x: r.x, y: r.y, mods: self.held_mods() | flag });
                        e.push(Input::MouseButton { x: r.x, y: r.y, button: b, down: false, clicks, mods: key_mods(modifiers) | still });
                        if !hit(*pos) && !self.capture() {
                            self.inside = false;
                            e.push(Input::MouseLeave { mods: 0 });
                        }
                    }
                }
                Event::WindowFocused(false) => {
                    // Another window got the keyboard: the page must not keep a half-typed key or focus.
                    if std::mem::take(&mut self.focused) {
                        res.focus = Some(false);
                        e.push(Input::Focus(false));
                    }
                }
                Event::MouseWheel { unit, delta, modifiers } => {
                    if !f.pointer.is_some_and(hit) {
                        continue;
                    }
                    // Ctrl + wheel is a zoom everywhere else; a page of ours has a fixed scale.
                    // Over the page it is swallowed (neither forwarded nor scrolling the tab).
                    if modifiers.ctrl {
                        zoom = true;
                        continue;
                    }
                    wheel += match unit {
                        egui::MouseWheelUnit::Point => *delta,
                        egui::MouseWheelUnit::Line => *delta * LINE_PX,
                        egui::MouseWheelUnit::Page => *delta * f.rect.height(),
                    };
                }
                Event::Key { key, physical_key, pressed, repeat, modifiers } if self.focused => {
                    if *key == Key::Escape {
                        if *pressed {
                            self.focused = false;
                            res.focus = Some(false);
                            e.push(Input::Focus(false));
                        }
                        continue; // never forwarded: Escape is how the keys come back
                    }
                    let Some(vk) = vk(*key) else { continue };
                    let m = key_mods(modifiers) | self.held_mods() | if *repeat { mods::REPEAT } else { 0 };
                    e.push(Input::Key { down: *pressed, vk, native: native(physical_key.unwrap_or(*key)), mods: m });
                    // Enter makes the character a browser's `keypress` (and a form's submit) needs.
                    if *pressed && *key == Key::Enter {
                        e.push(Input::Char { ch: '\r', mods: m });
                    }
                }
                Event::Text(s) if self.focused => {
                    for ch in s.chars().filter(|c| !c.is_control()).take(MAX_TYPED) {
                        e.push(Input::Char { ch, mods: 0 });
                    }
                }
                Event::Paste(s) if self.focused => {
                    // Typed in as characters. Enter is never typed (a single-line field would
                    // take it as "submit"): a run of line breaks becomes one space, the ends are
                    // trimmed. *Why a space and not nothing:* "one\ntwo" must not become "onetwo".
                    // (A `<textarea>` gets spaces too: the app cannot know what has the focus.)
                    for ch in flatten_paste(s).chars().take(MAX_TYPED) {
                        e.push(Input::Char { ch, mods: 0 });
                    }
                }
                Event::Copy if self.focused => res.copy = Some(CopyKind::Copy),
                Event::Cut if self.focused => res.copy = Some(CopyKind::Cut),
                _ => {}
            }
        }
        // Where the pointer ended up, if it is over the page (or is dragging in it).
        if let Some(p) = f.pointer {
            if (hit(p) || self.capture()) && e.pending_move.is_none() && !f.events.iter().any(|ev| matches!(ev, Event::PointerMoved(_))) {
                // no move this frame: nothing to say
            }
        }
        e.flush();
        if zoom {
            self.pass_wheel = false;
        }
        if wheel != Vec2::ZERO {
            if let Some(p) = f.pointer {
                // The page takes the turn when it can scroll that way; else it is the tab's.
                let takes = page_takes_wheel(wheel.y, f.room);
                self.pass_wheel = !takes;
                if takes {
                    let r = rel(p);
                    e.push(Input::Wheel { x: r.x, y: r.y, dx: wheel.x, dy: wheel.y, mods: self.held_mods() });
                }
            }
        }
        res
    }
}

fn cursor_icon(c: PageCursor) -> CursorIcon {
    match c {
        PageCursor::Default => CursorIcon::Default,
        PageCursor::Pointer => CursorIcon::PointingHand,
        PageCursor::Text => CursorIcon::Text,
        PageCursor::Grab => CursorIcon::Grab,
        PageCursor::Grabbing => CursorIcon::Grabbing,
        PageCursor::NotAllowed => CursorIcon::NotAllowed,
        PageCursor::Wait => CursorIcon::Wait,
        PageCursor::Progress => CursorIcon::Progress,
        PageCursor::Help => CursorIcon::Help,
        PageCursor::Crosshair => CursorIcon::Crosshair,
        PageCursor::Move => CursorIcon::Move,
        PageCursor::ResizeH => CursorIcon::ResizeHorizontal,
        PageCursor::ResizeV => CursorIcon::ResizeVertical,
        PageCursor::ResizeNesw => CursorIcon::ResizeNeSw,
        PageCursor::ResizeNwse => CursorIcon::ResizeNwSe,
        PageCursor::None => CursorIcon::None,
    }
}

// ---- the card ----------------------------------------------------------------------------

/// Why the page cannot run at all right now (the Theme page knows; the card says it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    /// `forza-web` was not found.
    NoHelper,
    /// No Chromium runtime is installed.
    NoRuntime,
    /// The runtime is being downloaded.
    Installing,
}

/// What the card needs from the Theme page.
pub struct Info<'a> {
    pub theme: &'a str,
    /// The theme's `theme.json` names a settings page.
    pub has_page: bool,
    /// The user allowed this theme the network (the page is started with it or without).
    pub allow_network: bool,
    pub blocker: Option<Blocker>,
}

/// A stand-in for the helper in the pane-fit tests (they cannot run Chromium).
#[cfg(test)]
pub struct Fake {
    pub state: PageState,
    /// Draw a placeholder picture (dark page, a few control-like bars) at the size the page has.
    pub picture: bool,
    pub blocked: bool,
}

/// The view's size as sent to the page: CSS px and the device scale.
#[derive(Clone, Copy, PartialEq, Debug)]
struct View {
    css: [u32; 2],
    scale: f32,
}

#[derive(Default)]
pub struct SettingsView {
    runner: Option<PageRunner>,
    fw: Forwarder,
    tex: Option<egui::TextureHandle>,
    /// What the helper runs now: the theme and whether it has the network.
    running: Option<(String, bool)>,
    want: Option<View>,
    want_since: Option<Instant>,
    sent: Option<View>,
    last_drawn: Option<Instant>,
    cursor: PageCursor,
    blocked: bool,
    pending_copy: Option<CopyKind>,
    /// The state last seen (the runner's, or the test's).
    state: PageState,
    /// The page's height now, CSS px (0 = not chosen yet): follows its content, see [`follow_height`].
    height: u32,
    /// Consecutive increases of `height` ([`follow_height`]'s state).
    grown: u8,
    /// The page's newest layout report (content height and scroll room).
    layout: Option<Layout>,
    /// What `height` was last decided from: the report's content height, the maximum, the width.
    h_used: Option<u32>,
    max_used: u32,
    width_used: u32,
    /// The height of the theme shown last, kept while the card is away, so coming back starts at
    /// the right size instead of the default (a flash of a different height).
    remembered: Option<(String, u32)>,
    /// The last change of `height` came from a new report (not from the window): send it at once.
    immediate: bool,
    #[cfg(test)]
    pub fake: Option<Fake>,
}

impl SettingsView {
    /// Once per app frame, whether or not the card is shown: stop the helper a moment after the card
    /// was last drawn (the page or the tab was left, or the theme has no page any more).
    pub fn tick(&mut self) {
        if self.running.is_some() && self.last_drawn.is_none_or(|t| t.elapsed() >= GRACE) {
            self.release();
        }
    }

    /// The app is closing: stop the helper and wait for it (a few seconds at most).
    pub fn shutdown(&mut self) {
        self.release();
        self.runner = None;
    }

    /// Stop the helper and forget its picture. Never blocks (the runner's thread does the waiting).
    fn release(&mut self) {
        if let (Some((theme, _)), true) = (&self.running, self.height > 0) {
            self.remembered = Some((theme.clone(), self.height));
        }
        self.layout = None;
        self.h_used = None;
        self.grown = 0;
        self.height = 0;
        if let Some(r) = &self.runner {
            if self.running.is_some() {
                r.stop();
            }
        }
        self.running = None;
        self.sent = None;
        self.want = None;
        self.want_since = None;
        self.tex = None;
        self.fw = Forwarder::default();
        self.pending_copy = None;
        self.cursor = PageCursor::Default;
        self.blocked = false;
        self.state = PageState::Off;
    }

    /// The test's stand-in for the page's layout report (the fake helper sends none).
    #[cfg(test)]
    pub fn set_layout(&mut self, l: Option<Layout>) {
        self.layout = l;
    }

    /// The page's height now (CSS px), for the tests.
    #[cfg(test)]
    pub fn page_height(&self) -> u32 {
        self.height
    }

    /// Is a helper running for the card right now (for the tests and the status of the Theme page)?
    #[allow(dead_code)]
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// The card.
    pub fn card(&mut self, ui: &mut Ui, info: &Info) {
        theme::card(ui, tr("Theme settings"), |ui| self.body(ui, info));
    }

    fn body(&mut self, ui: &mut Ui, info: &Info) {
        let hint = |ui: &mut Ui, text: &str, col: Color32| {
            ui.add(egui::Label::new(egui::RichText::new(text).size(11.0).color(col)).wrap());
        };
        if !info.has_page {
            self.release();
            return hint(ui, tr("This theme has no settings page."), theme::TEXT_DIM);
        }
        if let Some(b) = info.blocker {
            self.release();
            let text = match b {
                Blocker::NoHelper => tr("The settings page needs the theme helper (forza-web), which was not found."),
                Blocker::NoRuntime => tr("The settings page needs the Chromium runtime. Install it with the Chromium runtime card."),
                Blocker::Installing => tr("The Chromium runtime is being downloaded. The settings page appears when it is installed."),
            };
            return hint(ui, text, theme::WARN);
        }
        let ppp = ui.ctx().pixels_per_point();
        let width = ui.available_width();
        let max_h = max_page_height(ui.ctx().content_rect().height(), ppp);
        if self.height == 0 {
            // A fresh start: the height this theme had when the card was last shown, else the default.
            self.height = self.remembered.as_ref().filter(|(t, _)| t == info.theme).map_or(DEFAULT_H, |(_, h)| *h);
            self.h_used = None;
            self.grown = 0;
        }
        let mut view = page_view(width, self.height, ppp);
        self.last_drawn = Some(Instant::now());
        if !self.ensure_running(ui.ctx(), info, view) {
            return hint(ui, tr("The settings page could not be started."), theme::DANGER);
        }
        self.poll(ui.ctx(), view);
        if self.follow(view.css[0], max_h) {
            // The page's content asked for another height: use it this frame, not the next.
            view = page_view(width, self.height, ppp);
            self.ensure_running(ui.ctx(), info, view);
        }
        if let PageState::Failed(why) = &self.state {
            let why = why.clone();
            status_line(ui, theme::DANGER, &format!("{} {why}", tr("The settings page can't be shown:")));
            if ui.add(theme::secondary_button(tr("Retry"))).clicked() {
                self.running = None; // started again with the next frame
                self.tex = None;
            }
            return;
        }
        if self.state == PageState::Starting || self.state == PageState::Off {
            status_line(ui, theme::FAINT, tr("The settings page is starting…"));
        }
        self.page(ui, view);
        if let PageState::Running { no_sandbox: Some(why) } = &self.state {
            hint(ui, &format!("{} {why}", tr("This theme runs without Chromium's sandbox on this system:")), theme::WARN);
        }
        if self.blocked && !info.allow_network {
            hint(ui, tr("The page tried to reach the internet. Turn on Allow network access above if it needs it."), theme::WARN);
        }
        if self.fw.focused {
            hint(ui, tr("Typing goes to the page. Press Esc or click outside it to use the app's keys again."), theme::TEXT_DIM);
        } else {
            hint(ui, tr("Click the page to use it with mouse and keyboard."), theme::TEXT_DIM);
        }
    }

    /// Choose the page's height from its newest layout report, the window's maximum and the card's
    /// width (all three can change). Returns true when `height` changed. A report arrives from the
    /// page after it laid out at the size it has now, so the height chases the content once and
    /// stops ([`follow_height`]'s rules).
    fn follow(&mut self, width: u32, max_h: u32) -> bool {
        let before = self.height;
        let max_h = max_h.max(MIN_PAGE_H);
        if width != self.width_used {
            self.width_used = width;
            self.grown = 0;
        }
        let max_changed = max_h != self.max_used;
        if max_changed {
            self.max_used = max_h;
            self.grown = 0;
        }
        let new_report = self.layout.map(|l| l.h) != self.h_used;
        if new_report || max_changed {
            self.height = self.height.clamp(MIN_PAGE_H, max_h);
            if let Some(l) = self.layout {
                self.h_used = Some(l.h);
                self.height = follow_height(self.height, l.h, max_h, &mut self.grown);
            }
        }
        let changed = self.height != before;
        self.immediate = changed && new_report && !max_changed;
        changed
    }

    /// Make sure a helper runs for `info` at `view`; returns false when it could not be started.
    fn ensure_running(&mut self, ctx: &egui::Context, info: &Info, view: View) -> bool {
        #[cfg(test)]
        if self.fake.is_some() {
            self.running = Some((info.theme.to_owned(), info.allow_network));
            return true;
        }
        let key = (info.theme.to_owned(), info.allow_network);
        if self.running.as_ref() != Some(&key) {
            if self.runner.is_none() {
                let c = ctx.clone();
                match PageRunner::new(std::sync::Arc::new(move || c.request_repaint())) {
                    Ok(r) => self.runner = Some(r),
                    Err(e) => {
                        eprintln!("theme settings page: {e}");
                        return false;
                    }
                }
            }
            self.fw = Forwarder::default();
            self.tex = None;
            self.cursor = PageCursor::Default;
            self.blocked = false;
            if let Some(r) = &self.runner {
                r.start(Spec { theme: key.0.clone(), allow_network: key.1, size: view.css, scale: view.scale });
            }
            self.running = Some(key);
            self.want = Some(view);
            self.sent = Some(view);
            self.want_since = Some(Instant::now());
            return true;
        }
        // Same page: follow the card's size, once it has been the same for a moment.
        if self.want != Some(view) {
            self.want = Some(view);
            self.want_since = Some(Instant::now());
        }
        if self.want != self.sent {
            // A change of width, scale or of the maximum is debounced: that is what a dragged window
            // makes many of. A new height that comes from the page's own report is one step and is
            // sent at once (the card is already that high; waiting would show a strip of the field colour).
            let width_same = self.want.zip(self.sent).is_some_and(|(w, s)| w.css[0] == s.css[0] && w.scale == s.scale);
            if (self.immediate && width_same) || self.want_since.is_some_and(|t| t.elapsed() >= RESIZE_DEBOUNCE) {
                self.immediate = false;
                if let (Some(r), Some(v)) = (&self.runner, self.want) {
                    r.resize(v.css, v.scale);
                }
                self.sent = self.want;
            } else {
                ctx.request_repaint_after(RESIZE_DEBOUNCE);
            }
        }
        true
    }

    /// Take what the runner has for us: the state, a new picture (uploaded as a texture only then),
    /// the cursor, a selection that was asked for.
    fn poll(&mut self, ctx: &egui::Context, #[cfg_attr(not(test), allow(unused_variables))] view: View) {
        #[cfg(test)]
        if let Some(f) = self.fake.as_mut() {
            self.state = f.state.clone();
            self.blocked = f.blocked;
            if f.picture && self.tex.is_none() {
                let ppp = ctx.pixels_per_point();
                let (w, h) = ((view.css[0] as f32 * ppp).ceil() as usize, (view.css[1] as f32 * ppp).ceil() as usize);
                let mut img = egui::ColorImage::filled([w, h], Color32::from_rgb(0x19, 0x1c, 0x1f));
                for (i, y0) in (0..5).map(|i| (i, (60.0 + i as f32 * 44.0) * ppp)) {
                    for y in y0 as usize..((y0 + 24.0 * ppp) as usize).min(h) {
                        for x in (16.0 * ppp) as usize..(w - (16.0 * ppp) as usize).min(w) / (1 + i % 2) {
                            img[(x, y)] = Color32::from_rgb(0x26, 0x2a, 0x30);
                        }
                    }
                }
                self.tex = Some(ctx.load_texture("settings_page_test", img, egui::TextureOptions::NEAREST));
            }
            return;
        }
        let Some(r) = &self.runner else { return };
        self.state = r.state();
        self.cursor = r.cursor();
        self.blocked = r.blocked();
        self.layout = r.layout();
        if let Some(f) = r.take_frame() {
            let img = egui::ColorImage::from_rgba_premultiplied([f.w as usize, f.h as usize], &f.rgba);
            match &mut self.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.tex = Some(ctx.load_texture("settings_page", img, egui::TextureOptions::LINEAR)),
            }
        }
        if let Some(text) = r.take_selection() {
            match self.pending_copy.take() {
                Some(kind) => {
                    if !text.is_empty() {
                        ctx.copy_text(text);
                        if kind == CopyKind::Cut {
                            for down in [true, false] {
                                r.input(Input::Key { down, vk: 0x08, native: native(Key::Backspace), mods: 0 });
                            }
                        }
                    }
                }
                None => {} // nobody asked (a late answer): dropped
            }
        }
    }

    /// The page's rectangle, its picture, the focus ring, and the input.
    fn page(&mut self, ui: &mut Ui, view: View) {
        let ppp = ui.ctx().pixels_per_point();
        let (outer, _) = ui.allocate_exact_size(vec2(view.css[0] as f32, view.css[1] as f32), Sense::hover());
        // On the pixel grid, so the picture (one texel per physical pixel) is not blurred.
        let snap = |v: f32| (v * ppp).round() / ppp;
        let rect = Rect::from_min_size(Pos2::new(snap(outer.min.x), snap(outer.min.y)), outer.size());
        let id = ui.id().with("settings_page_view");
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::FIELD); // shows through where the page is transparent
        if let Some(t) = &self.tex {
            let size = t.size_vec2() / ppp;
            painter.image(t.id(), Rect::from_min_size(rect.min, size), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        if matches!(self.state, PageState::Starting | PageState::Off) && self.tex.is_none() {
            egui::Spinner::new().size(20.0).paint_at(ui, Rect::from_center_size(rect.center(), vec2(20.0, 20.0)));
        }

        // Is `p` over the page and not under a menu or something else drawn above it?
        let layer = ui.layer_id();
        let ctx = ui.ctx().clone();
        let hit = |p: Pos2| rect.contains(p) && ctx.layer_id_at(p).is_none_or(|l| l == layer);
        let pointer = ctx.pointer_latest_pos();
        let over = pointer.is_some_and(hit);

        if over {
            ctx.set_cursor_icon(cursor_icon(self.cursor));
        }

        // The window lost focus, or egui moved focus to another widget: the page loses it too.
        // (The window losing focus arrives as an event, see `Forwarder::translate`.) Only another
        // widget holding egui's focus counts: right after a click the request is not applied yet.
        let elsewhere = ui.memory(|m| m.focused()).is_some_and(|f| f != id);
        let mut out = Vec::new();
        if self.fw.focused && elsewhere && !resp.clicked() && !ui.input(|i| i.pointer.any_pressed()) {
            self.fw.focused = false;
            out.push(Input::Focus(false));
        }
        let events = ui.input(|i| i.events.clone());
        let time = ui.input(|i| i.time);
        let room = self.layout.map(|l| Room { up: l.up, down: l.down });
        let outcome = self.fw.translate(&FrameIn { events: &events, rect, pointer, time, room }, &hit, &mut out);
        // The wheel over the page is the page's while it can scroll that way: the outer scroll area
        // must not also move. When it cannot (no room up / down, see `page_takes_wheel`) the turn is
        // left alone and scrolls the tab.
        if over && !self.fw.pass_wheel {
            ui.input_mut(|i| {
                i.smooth_scroll_delta = Vec2::ZERO;
                i.raw_scroll_delta = Vec2::ZERO;
            });
        }
        match outcome.focus {
            Some(true) => ui.memory_mut(|m| m.request_focus(id)),
            Some(false) => ui.memory_mut(|m| m.surrender_focus(id)),
            None => {}
        }
        if self.fw.focused {
            // Tab, the arrows and Escape belong to the page while it has focus; Escape is the way out.
            ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true }));
            painter.rect_stroke(rect.shrink(1.0), 0.0, Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Inside);
        } else {
            painter.rect_stroke(rect, 0.0, Stroke::new(1.0, theme::STROKE_DIM), egui::StrokeKind::Inside);
        }
        if let Some(kind) = outcome.copy {
            self.pending_copy = Some(kind);
            out.push(Input::Copy);
        }
        #[cfg(test)]
        if self.fake.is_some() {
            return;
        }
        if let Some(r) = &self.runner {
            for i in out {
                r.input(i);
            }
        }
    }
}

/// The page's size in CSS px for a card `avail_w` wide and a page `height` high (chosen by
/// [`follow_height`] from the page's own report), at `ppp` device pixels per point. The width is
/// the card's; both are capped (module constants, and the picture's size).
fn page_view(avail_w: f32, height: u32, ppp: f32) -> View {
    let scale = ppp.clamp(0.5, 4.0);
    let w = avail_w.floor().clamp(MIN_W, (MAX_PICTURE_W / scale).floor());
    let h = (height as f32).clamp(MIN_PAGE_H as f32, (MAX_PICTURE_H / scale).floor());
    View { css: [w as u32, h as u32], scale }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame<'a>(events: &'a [Event], rect: Rect, pointer: Option<Pos2>, time: f64) -> FrameIn<'a> {
        FrameIn { events, rect, pointer, time, room: None }
    }

    fn page_rect() -> Rect {
        Rect::from_min_size(Pos2::new(100.0, 50.0), vec2(300.0, 400.0))
    }

    fn press(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    fn key(k: Key, pressed: bool) -> Event {
        Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers: Modifiers::NONE }
    }

    fn run(fw: &mut Forwarder, events: &[Event], pointer: Option<Pos2>) -> (Vec<Input>, Outcome) {
        let r = page_rect();
        let mut out = Vec::new();
        let o = fw.translate(&frame(events, r, pointer, 1.0), &|p| r.contains(p), &mut out);
        (out, o)
    }

    #[test]
    fn a_click_inside_moves_presses_releases_and_takes_focus() {
        let mut fw = Forwarder::default();
        let p = Pos2::new(130.0, 80.0);
        let (out, o) = run(&mut fw, &[Event::PointerMoved(p), press(p, true), press(p, false)], Some(p));
        assert_eq!(o.focus, Some(true));
        assert!(fw.focused);
        assert!(matches!(out[0], Input::MouseMove { x, y, .. } if (x, y) == (30.0, 30.0)), "page coordinates: {out:?}");
        assert_eq!(out[1], Input::Focus(true), "focus comes with the first press, before it");
        assert!(matches!(out[3], Input::MouseButton { down: true, clicks: 1, button: Button::Left, mods, .. } if mods & mods::LEFT_BUTTON != 0), "{out:?}");
        assert!(matches!(out.last(), Some(Input::MouseButton { down: false, .. })), "{out:?}");
    }

    #[test]
    fn outside_the_page_nothing_is_forwarded_and_leaving_says_so_once() {
        let mut fw = Forwarder::default();
        let outside = Pos2::new(10.0, 10.0);
        let (out, o) = run(&mut fw, &[Event::PointerMoved(outside), press(outside, true), press(outside, false), Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, 1.0), modifiers: Modifiers::NONE }], Some(outside));
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(o, Outcome::default());
        // in, then out: one MouseLeave
        let inside = Pos2::new(150.0, 100.0);
        let (out, _) = run(&mut fw, &[Event::PointerMoved(inside)], Some(inside));
        assert_eq!(out.len(), 1);
        let (out, _) = run(&mut fw, &[Event::PointerMoved(outside), Event::PointerMoved(Pos2::new(11.0, 11.0))], Some(outside));
        assert_eq!(out, vec![Input::MouseLeave { mods: 0 }]);
    }

    #[test]
    fn a_covered_page_gets_nothing() {
        // `hit` false although the point is inside the rectangle: a menu is drawn on top of it
        let mut fw = Forwarder::default();
        let p = Pos2::new(150.0, 100.0);
        let mut out = Vec::new();
        let o = fw.translate(&frame(&[Event::PointerMoved(p), press(p, true), press(p, false)], page_rect(), Some(p), 1.0), &|_| false, &mut out);
        assert!(out.is_empty() && !fw.focused && o == Outcome::default(), "{out:?}");
    }

    #[test]
    fn a_drag_that_started_inside_goes_on_outside_and_its_release_arrives() {
        let mut fw = Forwarder::default();
        let inside = Pos2::new(150.0, 100.0);
        let far = Pos2::new(900.0, 700.0);
        run(&mut fw, &[Event::PointerMoved(inside), press(inside, true)], Some(inside));
        let (out, _) = run(&mut fw, &[Event::PointerMoved(far)], Some(far));
        assert!(matches!(out[..], [Input::MouseMove { x, y, mods }] if (x, y) == (800.0, 650.0) && mods & mods::LEFT_BUTTON != 0), "{out:?}");
        let (out, _) = run(&mut fw, &[press(far, false)], Some(far));
        assert!(out.iter().any(|i| matches!(i, Input::MouseButton { down: false, .. })), "{out:?}");
        assert!(out.iter().any(|i| matches!(i, Input::MouseLeave { .. })), "leaves once the button is up: {out:?}");
        // and nothing more is forwarded now
        let (out, _) = run(&mut fw, &[Event::PointerMoved(Pos2::new(901.0, 700.0))], None);
        assert!(out.is_empty());
    }

    #[test]
    fn double_and_triple_click_are_counted() {
        let mut fw = Forwarder::default();
        let p = Pos2::new(150.0, 100.0);
        let mut counts = Vec::new();
        for t in [1.0, 1.2, 1.4, 3.0] {
            let r = page_rect();
            let mut out = Vec::new();
            fw.translate(&frame(&[press(p, true), press(p, false)], r, Some(p), t), &|q| r.contains(q), &mut out);
            counts.extend(out.iter().filter_map(|i| if let Input::MouseButton { down: true, clicks, .. } = i { Some(*clicks) } else { None }));
        }
        assert_eq!(counts, [1, 2, 3, 1]);
    }

    #[test]
    fn a_click_outside_or_escape_gives_the_keys_back_and_escape_is_not_forwarded() {
        let mut fw = Forwarder::default();
        let inside = Pos2::new(150.0, 100.0);
        run(&mut fw, &[press(inside, true), press(inside, false)], Some(inside));
        assert!(fw.focused);
        let (out, o) = run(&mut fw, &[key(Key::Escape, true), key(Key::Escape, false)], Some(inside));
        assert_eq!((o.focus, fw.focused), (Some(false), false));
        assert_eq!(out, vec![Input::Focus(false)], "Escape itself never reaches the page");
        // keys are not forwarded without focus
        let (out, _) = run(&mut fw, &[key(Key::A, true), Event::Text("a".into())], Some(inside));
        assert!(out.is_empty());
        // click in, click out
        run(&mut fw, &[press(inside, true), press(inside, false)], Some(inside));
        let outside = Pos2::new(5.0, 5.0);
        let (out, o) = run(&mut fw, &[press(outside, true), press(outside, false)], Some(outside));
        assert_eq!((o.focus, fw.focused, out), (Some(false), false, vec![Input::Focus(false)]));
    }

    #[test]
    fn typing_umlauts_backspace_enter_and_shortcuts_reach_the_page() {
        let mut fw = Forwarder::default();
        let inside = Pos2::new(150.0, 100.0);
        run(&mut fw, &[press(inside, true), press(inside, false)], Some(inside));
        let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        let (out, _) = run(
            &mut fw,
            &[
                key(Key::A, true),
                Event::Text("a".into()),
                key(Key::A, false),
                Event::Text("\u{fc}\u{df}\u{20ac}".into()),
                key(Key::Backspace, true),
                key(Key::Backspace, false),
                key(Key::Enter, true),
                key(Key::Enter, false),
                Event::Key { key: Key::A, physical_key: Some(Key::A), pressed: true, repeat: false, modifiers: ctrl },
                Event::Key { key: Key::Tab, physical_key: Some(Key::Tab), pressed: true, repeat: true, modifiers: Modifiers::SHIFT },
            ],
            Some(inside),
        );
        let chars: String = out.iter().filter_map(|i| if let Input::Char { ch, .. } = i { Some(*ch) } else { None }).collect();
        assert_eq!(chars, "a\u{fc}\u{df}\u{20ac}\r");
        let keys: Vec<(bool, u8)> = out.iter().filter_map(|i| if let Input::Key { down, vk, .. } = i { Some((*down, *vk)) } else { None }).collect();
        assert_eq!(keys, [(true, 0x41), (false, 0x41), (true, 0x08), (false, 0x08), (true, 0x0D), (false, 0x0D), (true, 0x41), (true, 0x09)]);
        // Ctrl+A carries Ctrl (the page selects all), Shift+Tab carries Shift and the repeat flag
        assert!(out.iter().any(|i| matches!(i, Input::Key { vk: 0x41, native: 38, mods, .. } if mods & mods::CTRL != 0)), "{out:?}");
        assert!(out.iter().any(|i| matches!(i, Input::Key { vk: 0x09, mods, .. } if mods & mods::SHIFT != 0 && mods & mods::REPEAT != 0)));
    }

    #[test]
    fn paste_is_typed_on_one_line_and_copy_and_cut_ask_for_the_selection() {
        let mut fw = Forwarder::default();
        let inside = Pos2::new(150.0, 100.0);
        run(&mut fw, &[press(inside, true), press(inside, false)], Some(inside));
        let (out, o) = run(&mut fw, &[Event::Paste("ab\r\ncd\te".into())], Some(inside));
        assert_eq!(out.iter().filter(|i| matches!(i, Input::Char { .. })).count(), 7, "{out:?}"); // "ab cd e"
        assert_eq!(o.copy, None);
        assert_eq!(flatten_paste("one\ntwo"), "one two");
        assert_eq!(flatten_paste("\n\r\n one\r\n\r\ntwo\rthree\n"), "one two three");
        assert_eq!(flatten_paste("  a\tb\u{7}c  "), "a bc");
        assert_eq!(flatten_paste("\n\n"), "");
        let (_, o) = run(&mut fw, &[Event::Copy], Some(inside));
        assert_eq!(o.copy, Some(CopyKind::Copy));
        let (_, o) = run(&mut fw, &[Event::Cut], Some(inside));
        assert_eq!(o.copy, Some(CopyKind::Cut));
        // a huge paste is cut
        let (out, _) = run(&mut fw, &[Event::Paste("x".repeat(100_000))], Some(inside));
        assert_eq!(out.len(), MAX_TYPED);
        // without focus none of it is for the page
        let mut fw = Forwarder::default();
        let (out, o) = run(&mut fw, &[Event::Paste("abc".into()), Event::Copy, Event::Cut], Some(inside));
        assert!(out.is_empty() && o == Outcome::default());
    }

    #[test]
    fn the_wheel_over_the_page_is_summed_scaled_and_never_a_zoom() {
        let mut fw = Forwarder::default();
        let inside = Pos2::new(150.0, 100.0);
        let wheel = |unit, d: Vec2, m: Modifiers| Event::MouseWheel { unit, delta: d, modifiers: m };
        let (out, _) = run(
            &mut fw,
            &[wheel(egui::MouseWheelUnit::Line, vec2(0.0, -1.0), Modifiers::NONE), wheel(egui::MouseWheelUnit::Point, vec2(0.0, -10.0), Modifiers::NONE), wheel(egui::MouseWheelUnit::Line, vec2(0.0, 5.0), Modifiers::CTRL)],
            Some(inside),
        );
        assert_eq!(out, vec![Input::Wheel { x: 50.0, y: 50.0, dx: 0.0, dy: -70.0, mods: 0 }], "one event: -60 px for the line, -10 px, the Ctrl one dropped");
    }

    #[test]
    fn the_key_tables() {
        assert_eq!(vk(Key::A), Some(0x41));
        assert_eq!(vk(Key::Z), Some(0x5A));
        assert_eq!(vk(Key::Num0), Some(0x30));
        assert_eq!(vk(Key::Num9), Some(0x39));
        assert_eq!(vk(Key::F1), Some(0x70));
        assert_eq!(vk(Key::F12), Some(0x7B));
        assert_eq!(vk(Key::F13), None);
        assert_eq!(vk(Key::Copy), None);
        // evdev + 8: A = 30 + 8, Q = 16 + 8, 1 = 2 + 8, 0 = 11 + 8, Escape = 1 + 8
        assert_eq!((native(Key::A), native(Key::Q), native(Key::Num1), native(Key::Num0), native(Key::Escape), native(Key::F1), native(Key::F12)), (38, 24, 10, 19, 9, 67, 96));
        assert_eq!(native(Key::Copy), 0);
    }

    #[test]
    fn the_page_size_follows_the_card_and_the_height_within_the_caps() {
        let v = page_view(333.7, 451, 1.0);
        assert_eq!((v.css, v.scale), ([333, 451], 1.0));
        // a narrow card and a tiny height: the floors
        assert_eq!(page_view(50.0, 10, 1.0).css, [240, MIN_PAGE_H]);
        // a huge card and height on a HiDPI screen: the picture stays within 3840 x 2400
        let v = page_view(5000.0, 5000, 2.0);
        assert_eq!(v.css, [1920, 1200]);
        assert!(v.css[0] as f32 * v.scale <= MAX_PICTURE_W && v.css[1] as f32 * v.scale <= MAX_PICTURE_H);
        // fractional scale: the picture is ceil(css * scale), as the helper paints it
        assert_eq!(page_view(400.0, 400, 1.25).scale, 1.25);
    }

    #[test]
    fn the_largest_page_is_a_share_of_the_window_with_a_floor() {
        assert_eq!(max_page_height(900.0, 1.0), 630);
        assert_eq!(max_page_height(600.0, 1.0), 420);
        assert_eq!(max_page_height(200.0, 1.0), 240, "a tiny window: the floor");
        assert_eq!(max_page_height(9000.0, 2.0), 1200, "the picture cap");
    }

    #[test]
    fn a_short_page_sets_the_height_and_a_taller_one_is_capped() {
        let mut g = 0u8;
        // a short page (content 330) in the default 360: the card shrinks to it
        assert_eq!(follow_height(360, 330, 630, &mut g), 330);
        // a tall page: grows to the maximum and no further, however often it reports
        assert_eq!(follow_height(330, 1500, 630, &mut g), 630);
        assert_eq!(follow_height(630, 1500, 630, &mut g), 630);
        assert_eq!(follow_height(630, 1501, 630, &mut g), 630);
        // a page between the current height and the maximum
        let mut g = 0;
        assert_eq!(follow_height(360, 500, 630, &mut g), 500);
        // the floor, and a maximum below it
        assert_eq!(follow_height(360, 20, 630, &mut g), MIN_PAGE_H);
        assert_eq!(follow_height(500, 900, 50, &mut g), MIN_PAGE_H);
    }

    #[test]
    fn a_report_equal_to_the_view_never_raises_the_height() {
        // `min-height: 100vh`: the content is as high as the view, whatever the view is.
        let mut g = 0u8;
        assert_eq!(follow_height(360, 360, 630, &mut g), 360);
        assert_eq!(g, 0);
        // content a fraction of a pixel taller than the view reports one more: that overflow (a
        // scrollbar) is followed once, then the report equals the view
        assert_eq!(follow_height(360, 361, 630, &mut g), 361);
        assert_eq!(follow_height(361, 361, 630, &mut g), 361);
        assert_eq!(g, 0);
        // a settled report resets the count of increases
        g = 5;
        assert_eq!(follow_height(400, 400, 630, &mut g), 400);
        assert_eq!(g, 0);
    }

    #[test]
    fn a_page_that_follows_its_view_is_followed_a_few_steps_then_left_alone() {
        // `min-height: calc(100vh + 10px)`: every view height asks for 10 px more.
        let (mut h, mut g) = (360u32, 0u8);
        let mut steps = 0;
        for _ in 0..50 {
            let next = follow_height(h, h + 10, 630, &mut g);
            if next != h {
                steps += 1;
            }
            h = next;
        }
        assert_eq!((steps, h), (MAX_GROWTH as usize, 360 + 10 * MAX_GROWTH as u32));
    }

    fn l(h: u32, up: bool, down: bool) -> Layout {
        Layout { h, up, down }
    }

    /// A view as the Theme page keeps it, fed reports; returns the height after each.
    fn feed(v: &mut SettingsView, window_h: f32, reports: &[Layout]) -> Vec<u32> {
        let max = max_page_height(window_h, 1.0);
        if v.height == 0 {
            v.height = DEFAULT_H;
        }
        reports
            .iter()
            .map(|r| {
                v.layout = Some(*r);
                v.follow(1200, max);
                v.height
            })
            .collect()
    }

    #[test]
    fn the_view_takes_a_report_once_and_a_window_change_applies_the_last_one() {
        let mut v = SettingsView::default();
        // short page: 360 -> 330, a repeat of it changes nothing
        assert_eq!(feed(&mut v, 900.0, &[l(330, false, false), l(330, false, false)]), [330, 330]);
        // the page then reports the view's height (330) again, with other scroll room: still 330
        assert_eq!(feed(&mut v, 900.0, &[l(330, true, false)]), [330]);
        // tall page, small window: capped; a bigger window lets it grow to the new cap
        let mut v = SettingsView::default();
        assert_eq!(feed(&mut v, 600.0, &[l(1500, false, true)]), [420]);
        assert!(!v.follow(1200, max_page_height(600.0, 1.0)), "the same inputs change nothing");
        assert!(v.follow(1200, max_page_height(1000.0, 1.0)));
        assert_eq!(v.height, 700);
        // the window shrinks below the height: clamped
        assert!(v.follow(1200, max_page_height(600.0, 1.0)));
        assert_eq!(v.height, 420);
    }

    #[test]
    fn the_wheel_goes_to_the_page_only_where_it_can_scroll() {
        let room = |up, down| Some(Room { up, down });
        // no report yet: the page's (as before the report existed)
        assert!(page_takes_wheel(-60.0, None) && page_takes_wheel(60.0, None));
        // a page that does not scroll: never
        assert!(!page_takes_wheel(-60.0, room(false, false)) && !page_takes_wheel(60.0, room(false, false)));
        // at the top (room down only): wheel down (dy < 0) is the page's, wheel up is the tab's
        assert!(page_takes_wheel(-60.0, room(false, true)));
        assert!(!page_takes_wheel(60.0, room(false, true)));
        // at the bottom: the other way round
        assert!(page_takes_wheel(60.0, room(true, false)));
        assert!(!page_takes_wheel(-60.0, room(true, false)));
        // a horizontal turn is the page's (the tab has no horizontal scroll)
        assert!(page_takes_wheel(0.0, room(false, false)));
    }

    #[test]
    fn a_wheel_turn_the_page_cannot_use_is_left_to_the_tab_and_not_forwarded() {
        let mut fw = Forwarder::default();
        let inside = Pos2::new(150.0, 100.0);
        let r = page_rect();
        let wheel = |dy: f32| Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, dy), modifiers: Modifiers::NONE };
        let mut go = |fw: &mut Forwarder, ev: Event, room: Option<Room>| {
            let mut out = Vec::new();
            fw.translate(&FrameIn { events: &[ev], rect: r, pointer: Some(inside), time: 1.0, room }, &|p| r.contains(p), &mut out);
            out
        };
        // no room at all: nothing forwarded, the tab keeps the turn
        let out = go(&mut fw, wheel(-1.0), Some(Room { up: false, down: false }));
        assert!(out.is_empty() && fw.pass_wheel, "{out:?}");
        // room down: the page takes it, and the latch is off again
        let out = go(&mut fw, wheel(-1.0), Some(Room { up: false, down: true }));
        assert_eq!(out.len(), 1);
        assert!(!fw.pass_wheel);
        // the page is at its bottom: the next turn down passes on, a turn up is still the page's
        let at_bottom = Some(Room { up: true, down: false });
        assert!(go(&mut fw, wheel(-1.0), at_bottom).is_empty() && fw.pass_wheel);
        assert_eq!(go(&mut fw, wheel(1.0), at_bottom).len(), 1);
        assert!(!fw.pass_wheel);
        // Ctrl + wheel is swallowed: not forwarded, and the tab does not scroll either
        let mut fw = Forwarder { pass_wheel: true, ..Default::default() };
        let out = go(&mut fw, Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, -1.0), modifiers: Modifiers::CTRL }, None);
        assert!(out.is_empty() && !fw.pass_wheel);
    }
}
