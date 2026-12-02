//! The Overlay tab's pages of the **HTML theme** renderer (plan step I12, D9, D10, D14-D16, D112):
//! Renderer → **Theme** (the theme picker with its network switch and status, and the theme's own
//! settings card, and the **Test mode** card beside the picker) and **System** (the Chromium runtime download). The renderer
//! choice itself ([`ThemePage::choose_renderer`]) is drawn by `overlay_tab`. Design, flows and the
//! *why*: `docs/features/overlay.md`, "The Renderer page"; the pieces it drives:
//! `docs/features/themes.md`.
//!
//! `ThemePage` is UI state only (no config): a cached theme list, the runtime install running on
//! its own thread, and the test-mode child process. Everything it edits is `overlay.renderer`,
//! `overlay.theme` and `theme_network`; the running overlay follows those like any other setting
//! (`overlay::web::WebHub::sync`).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{RichText, Ui};

use crate::config::{AppConfig, HtmlPage, OverlayRenderer};
use crate::htmltheme::fake::Scenario;
use crate::htmltheme::runtime::{self, InstallError, Phase, Progress, Status};
use crate::htmltheme::{InstallError as ThemeInstallError, Installed, ThemeState};
use crate::i18n::tr;
use crate::theme;
use crate::ui::overlay_tab::{control_row, status_line};

/// How often the runtime state on disk is looked at again (the app calls [`ThemePage::tick`]
/// every frame; this keeps it to a few stat calls per two seconds).
const RECHECK: Duration = Duration::from_secs(2);
/// A test-mode child that ignored SIGTERM this long is killed.
const STOP_GRACE: Duration = Duration::from_secs(4);

/// One row of the theme picker.
struct Row {
    id: String,
    name: String,
    /// "1.0.0", or empty.
    version: String,
    /// "1.0.0 · by Author", or empty.
    detail: String,
    /// Why the theme can't be chosen (its `theme.json` is invalid).
    error: Option<String>,
    /// The theme has a settings page (`pages.settings` in its `theme.json`).
    settings_page: bool,
}

/// How an install ended (kept to be shown under the status).
enum Outcome {
    Installed { stripped: bool, missing_libs: Vec<String> },
    Failed(InstallError),
}

/// The install running on its own thread: the last progress report, the cancel flag, the result.
struct Install {
    progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
    done: Arc<Mutex<Option<Outcome>>>,
}

/// Where a theme to install comes from: a file or folder dialog (opened on the install's own
/// thread), or a path that is already known (dropped on the window).
enum AddSource {
    Zip,
    Folder,
    Path(PathBuf),
}

/// What the install thread reports: `None` when the dialog was closed without a pick.
type Added = Option<Result<Installed, ThemeInstallError>>;

struct TestRun {
    child: Child,
    /// SIGTERM sent at this time (the child ends itself; killed after [`STOP_GRACE`]).
    stopping: Option<Instant>,
}

/// What the page reads from the app besides the config.
pub struct Env {
    pub theme_state: ThemeState,
}

pub struct ThemePage {
    themes: Vec<Row>,
    /// `themes` was read at least once (by [`Self::theme_label`] or by opening a page).
    listed: bool,
    /// Frame number of the last draw, to notice that the page was just opened.
    last_frame: u64,
    example_tried: bool,
    note: Option<String>,
    runtime: Status,
    helper: Result<(), String>,
    checked: Option<Instant>,
    install: Option<Install>,
    outcome: Option<Outcome>,
    /// A theme install (file dialog, then the copy) running on its own thread; the buttons are
    /// off meanwhile so a second dialog can't open. Polled by [`Self::show`].
    adding: Option<mpsc::Receiver<Added>>,
    /// How the last theme install ended, as the line shown in the Theme card (`Ok` good, `Err`
    /// the reason). Cleared by the next install and when the page is opened again.
    added: Option<Result<String, String>>,
    confirm_remove: bool,
    scenario: Scenario,
    test: Option<TestRun>,
    test_note: Option<String>,
    /// The "Theme settings" card: the theme's own settings page, drawn by the helper (I16).
    settings: crate::ui::settings_view::SettingsView,
    /// Say on the page that HTML themes are experimental here (Windows, I19, D17): set by
    /// `Default` from the platform, and a field so a test can show the line on Linux.
    experimental: bool,
}

impl Default for ThemePage {
    fn default() -> Self {
        Self {
            themes: Vec::new(),
            listed: false,
            last_frame: 0,
            example_tried: false,
            note: None,
            runtime: Status::Missing,
            helper: Ok(()),
            checked: None,
            install: None,
            outcome: None,
            adding: None,
            added: None,
            confirm_remove: false,
            scenario: Scenario::All,
            test: None,
            test_note: None,
            settings: Default::default(),
            experimental: cfg!(target_os = "windows"),
        }
    }
}

/// The `forza-web` helper next to the app.
fn find_helper() -> Result<(), String> {
    crate::htmltheme::host::find_helper().map(|_| ())
}

/// `FORZA_WEB_RUNTIME` points at a runtime folder: it is used as it is, nothing is downloaded.
fn runtime_from_env() -> Option<std::path::PathBuf> {
    std::env::var_os("FORZA_WEB_RUNTIME").filter(|p| !p.is_empty()).map(Into::into)
}

fn mb(bytes: u64) -> String {
    format!("{:.0}", bytes as f64 / 1e6)
}

fn scenario_label(s: Scenario) -> &'static str {
    match s {
        Scenario::All => tr("All"),
        Scenario::Freeroam => tr("Free roam"),
        Scenario::Race => tr("Race"),
        Scenario::Drift => tr("Drift"),
        Scenario::Pause => tr("Pause"),
    }
}

fn phase_label(p: Phase) -> &'static str {
    match p {
        Phase::Downloading => tr("Downloading the runtime"),
        Phase::Verifying => tr("Checking the download"),
        Phase::Unpacking => tr("Unpacking"),
        Phase::Stripping => tr("Making it smaller"),
        Phase::Done => tr("Finishing"),
    }
}

/// An install error as the user reads it: the fixed part translated, the variable part inserted.
fn error_text(e: &InstallError) -> String {
    match e {
        InstallError::Cancelled => tr("The download was cancelled.").to_string(),
        InstallError::NoDownloader => tr("Neither curl nor wget was found, so the runtime can't be downloaded. Install curl and try again.").to_string(),
        InstallError::Network(m) => format!("{} {m}", tr("The download failed:")),
        InstallError::DiskFull { needed, free: Some(free) } => tr("Not enough free disk space for the runtime: about {needed} MB are needed while installing, {free} MB are free.")
            .replace("{needed}", &mb(*needed))
            .replace("{free}", &mb(*free)),
        InstallError::DiskFull { needed, free: None } => tr("The disk is full: the runtime needs about {needed} MB while installing.").replace("{needed}", &mb(*needed)),
        InstallError::ChecksumMismatch { .. } => tr("The downloaded file is not the expected one (its checksum does not match), so it was deleted and nothing was installed. Try again.").to_string(),
        InstallError::Unpack(m) => format!("{} {m}", tr("The downloaded archive could not be unpacked:")),
        InstallError::Io { what, error } => format!("{} {what}: {error}", tr("The installation failed:")),
        InstallError::AlreadyRunning => tr("The runtime is already being installed.").to_string(),
    }
}

fn hint(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(theme::TEXT_DIM)).wrap());
}

fn hint_col(ui: &mut Ui, text: &str, col: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(col)).wrap());
}

impl ThemePage {
    // ── The app's side: once per frame, the gate, shutdown ───────────────────────────

    /// Once per frame, whether or not the page is shown: collect a finished install, look at the
    /// runtime on disk now and then, reap the test-mode child. Cheap.
    pub fn tick(&mut self, ctx: &egui::Context) {
        self.settings.tick();
        let done = self.install.as_ref().and_then(|i| i.done.lock().ok()?.take());
        if let Some(o) = done {
            self.install = None;
            self.outcome = Some(o);
            self.checked = None;
        }
        if self.checked.is_none_or(|t| t.elapsed() >= RECHECK) {
            self.runtime = runtime::status();
            self.helper = find_helper();
            self.checked = Some(Instant::now());
        }
        if let Some(t) = &mut self.test {
            match t.child.try_wait() {
                Ok(None) => {
                    if t.stopping.is_some_and(|s| s.elapsed() >= STOP_GRACE) {
                        let _ = t.child.kill();
                    }
                    ctx.request_repaint_after(Duration::from_millis(300));
                }
                Ok(Some(st)) => {
                    if !st.success() && t.stopping.is_none() {
                        self.test_note = Some(tr("Test mode ended with an error. Run the app from a terminal to see why.").to_string());
                    }
                    self.test = None;
                }
                Err(_) => self.test = None,
            }
        }
    }

    /// May the overlay draw an HTML theme? Only on a runtime that `runtime::status()` calls
    /// `Ready`, or one the developer named with `FORZA_WEB_RUNTIME`. While an install
    /// runs the answer is no, so the built-in HUD is drawn, and the moment it is yes the overlay's
    /// settings change from Internal to Html and the theme starts, no restart needed.
    pub fn html_allowed(&self) -> bool {
        self.install.is_none() && (runtime_from_env().is_some() || matches!(self.runtime, Status::Ready { .. }))
    }

    /// The app is closing: stop the install and the test-mode child.
    pub fn shutdown(&mut self) {
        self.settings.shutdown();
        if let Some(i) = &self.install {
            i.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(mut t) = self.test.take() {
            terminate(&mut t.child);
            for _ in 0..30 {
                if matches!(t.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = t.child.kill();
            let _ = t.child.wait();
        }
    }

    // ── Actions ───────────────────────────────────────────────────────────────────────

    fn refresh(&mut self) {
        self.refresh_in(&crate::config::app_data_dir());
    }

    fn refresh_in(&mut self, base: &Path) {
        self.themes = crate::htmltheme::list_in(base)
            .into_iter()
            .map(|t| match t.manifest {
                Ok(m) => Row {
                    detail: detail(&m.version, &m.author),
                    version: m.version.clone(),
                    settings_page: m.pages.settings.is_some(),
                    id: t.folder,
                    name: m.name,
                    error: None,
                },
                Err(e) => Row { name: t.folder.clone(), id: t.folder, version: String::new(), detail: String::new(), error: Some(e.to_string()), settings_page: false },
            })
            .collect();
        self.listed = true;
        self.checked = None;
    }

    /// "Name 1.0.0" of the theme `id` for the renderer choice, "id (not installed)" when no such
    /// folder exists, empty for no id. Reads the theme list the first time it is asked (a plain
    /// listing: nothing is installed, that is [`Self::on_open`]'s job on the Theme page), so the
    /// choice can name the theme before that page was ever opened.
    pub fn theme_label(&mut self, id: &str) -> String {
        if !self.listed {
            self.refresh();
        }
        match self.themes.iter().find(|r| r.id == id) {
            _ if id.is_empty() => String::new(),
            Some(r) if r.version.is_empty() => r.name.clone(),
            Some(r) => format!("{} {}", r.name, r.version),
            None => format!("{id} ({})", tr("not installed")),
        }
    }

    /// The renderer choice was clicked: set `overlay.renderer` (D112; the same effect the old
    /// Renderer selector had). Choosing the HTML theme the first time starts the runtime download
    /// when it is not installed (D9), unless `FORZA_WEB_RUNTIME` names one. Nothing happens when
    /// `r` is already the renderer in use.
    pub fn choose_renderer(&mut self, cfg: &mut AppConfig, r: OverlayRenderer, ctx: &egui::Context) {
        if cfg.overlay.renderer == r {
            return;
        }
        cfg.overlay.renderer = r;
        if r == OverlayRenderer::Html {
            self.runtime = runtime::status();
            if runtime_from_env().is_none() && !matches!(self.runtime, Status::Ready { .. }) {
                self.start_install(ctx);
            }
        }
    }

    fn start_install(&mut self, ctx: &egui::Context) {
        if self.install.is_some() {
            return;
        }
        let progress = Arc::new(Mutex::new(Progress { phase: Phase::Downloading, done: 0, total: 0 }));
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(Mutex::new(None));
        let (p, c, d, ctx2) = (progress.clone(), cancel.clone(), done.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("runtime-install".into()).spawn(move || {
            let report = |r: Progress| {
                if let Ok(mut g) = p.lock() {
                    *g = r;
                }
                ctx2.request_repaint();
            };
            let outcome = match runtime::install(&report, &c) {
                // Off the UI thread: `ldd` on the 280 MB library takes a moment.
                // Only Linux has a strip step (the Windows library has no debug info to strip).
                Ok(i) => Outcome::Installed { stripped: i.stripped || !cfg!(target_os = "linux"), missing_libs: runtime::missing_system_libs(&runtime::runtime_dir()) },
                Err(e) => Outcome::Failed(e),
            };
            if let Ok(mut g) = d.lock() {
                *g = Some(outcome);
            }
            ctx2.request_repaint();
        });
        match spawned {
            Ok(_) => {
                self.outcome = None;
                self.install = Some(Install { progress, cancel, done });
            }
            Err(e) => self.outcome = Some(Outcome::Failed(InstallError::Io { what: "starting the download".into(), error: e })),
        }
    }

    /// Install a theme on its own thread: a file or folder dialog is blocking, and so is copying a
    /// big zip, and the UI must keep drawing meanwhile. The result comes back through a channel
    /// that [`Self::poll_add`] reads. One at a time (the buttons are off while `adding` is set).
    fn start_add(&mut self, ctx: &egui::Context, source: AddSource) {
        if self.adding.is_some() {
            return;
        }
        self.added = None;
        let (tx, rx) = mpsc::channel();
        let ctx2 = ctx.clone();
        let spawned = std::thread::Builder::new().name("theme-add".into()).spawn(move || {
            let picked = match source {
                AddSource::Zip => rfd::FileDialog::new().set_title(tr("Install a theme")).add_filter(tr("Theme .zip file"), &["zip"]).pick_file(),
                AddSource::Folder => rfd::FileDialog::new().set_title(tr("Install a theme")).pick_folder(),
                AddSource::Path(p) => Some(p),
            };
            let _ = tx.send(picked.map(|p| crate::htmltheme::install(&p)));
            ctx2.request_repaint();
        });
        match spawned {
            Ok(_) => self.adding = Some(rx),
            Err(e) => self.added = Some(Err(format!("{} {e}", tr("The theme could not be installed:")))),
        }
    }

    /// Take the result of the install thread when it is there.
    fn poll_add(&mut self, cfg: &mut AppConfig) {
        let Some(rx) = &self.adding else { return };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            // The thread died without a word (a panic in the dialog library): free the buttons.
            Err(TryRecvError::Disconnected) => {
                self.adding = None;
                self.added = Some(Err(tr("The file dialog stopped unexpectedly.").to_string()));
                return;
            }
        };
        self.adding = None;
        if let Some(r) = result {
            self.apply_install(cfg, &crate::config::app_data_dir(), r);
        }
    }

    /// An install ended: on success list the themes again and select the new one (that changes
    /// nothing else: `theme_network` is per id and is not touched, so a new theme starts with the
    /// network off) and say so; otherwise say why it failed and change no setting.
    fn apply_install(&mut self, cfg: &mut AppConfig, base: &Path, result: Result<Installed, ThemeInstallError>) {
        self.added = Some(match result {
            Ok(i) => {
                self.refresh_in(base);
                cfg.overlay.theme = i.id.clone();
                let text = if i.replaced { tr("Updated: {theme}") } else { tr("Installed: {theme}") };
                Ok(text.replace("{theme}", &self.theme_label(&i.id)))
            }
            Err(e) => Err(format!("{} {e}", tr("The theme could not be installed:"))),
        });
    }

    fn start_test(&mut self, theme: &str) {
        self.test_note = None;
        let spawned = std::env::current_exe().and_then(|exe| {
            Command::new(exe).arg("--test-overlay").arg(theme).arg("--scenario").arg(self.scenario.name()).stdin(Stdio::null()).spawn()
        });
        match spawned {
            Ok(child) => self.test = Some(TestRun { child, stopping: None }),
            Err(e) => self.test_note = Some(format!("{} {e}", tr("Test mode could not be started:"))),
        }
    }

    fn stop_test(&mut self) {
        if let Some(t) = &mut self.test {
            terminate(&mut t.child);
            t.stopping = Some(Instant::now());
        }
    }

    // ── The page ──────────────────────────────────────────────────────────────────────

    /// Called by [`Self::show`] on every frame the Theme page is drawn: when the page
    /// was just opened (it was not drawn the frame before) the installed themes
    /// are listed again, and the embedded example is installed if nothing is (so the picker is
    /// never empty on a fresh install; it is tiny and the user did not have to ask).
    fn on_open(&mut self, ctx: &egui::Context) {
        let frame = ctx.cumulative_frame_nr();
        if frame > self.last_frame + 1 || self.last_frame == 0 {
            self.refresh();
            self.added = None;
            if self.themes.is_empty() && !self.example_tried {
                self.example_tried = true;
                self.note = crate::htmltheme::install_example().err().map(|e| e.to_string());
                self.refresh();
            }
            self.tick(ctx);
        }
        self.last_frame = frame;
    }

    /// One of the HTML theme's pages (Renderer, second selector). Two columns at any width: the
    /// Theme page has the Theme card left and the Test mode card right (picking a theme and trying
    /// it belong together, and the right half was empty), System its one card on the left. *Why
    /// not three from `THREE_COLS_MIN_W` like General:* a third column would stay empty. The Theme
    /// page's settings card goes full width below both, see `docs/features/overlay.md`.
    pub fn show(&mut self, ui: &mut Ui, cfg: &mut AppConfig, env: &Env, page: HtmlPage) {
        if page == HtmlPage::Theme {
            self.on_open(ui.ctx()); // the Theme page (and its Test mode card) reads the theme list
            self.poll_add(cfg);
            // A .zip or a theme folder dropped on the window (X11 and Windows; winit has no file
            // drop on Wayland). Only while this page is shown, so a drop elsewhere does nothing.
            if let Some(p) = ui.ctx().input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
                self.start_add(ui.ctx(), AddSource::Path(p));
            }
        }
        self.cards(ui, cfg, env, page);
    }

    /// [`Self::show`] without [`Self::on_open`] (the tests draw prepared states: no listing, no
    /// example install into a data folder).
    fn cards(&mut self, ui: &mut Ui, cfg: &mut AppConfig, env: &Env, page: HtmlPage) {
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.x = 8.0;
        theme::columns(ui, 2, |uis| {
            uis[0].spacing_mut().item_spacing.y = 0.0; // card() owns the 8px inter-card gap
            uis[1].spacing_mut().item_spacing.y = 0.0;
            match page {
                HtmlPage::Theme => {
                    self.theme_card(&mut uis[0], cfg, env, &ctx);
                    self.test_card(&mut uis[1], cfg, env, &ctx);
                }
                HtmlPage::System => self.runtime_card(&mut uis[0], cfg, env, &ctx),
            }
        });
        if page == HtmlPage::Theme {
            // Full width below the card: a settings page wants room (a half-width card would be
            // 330 px at the window minimum), see overlay.md. Drawn only here, so the helper behind
            // it stops 1.5 s after the Theme page is left (`SettingsView::tick`).
            ui.spacing_mut().item_spacing.y = 0.0;
            self.settings_card(ui, cfg, env, &ctx);
        }
    }

    /// One plain sentence for what the HTML renderer is doing now.
    fn renderer_status(&self, cfg: &AppConfig, env: &Env) -> (egui::Color32, String) {
        let ready = self.html_allowed();
        if self.install.is_some() {
            (theme::WARN, tr("Downloading the runtime. The built-in HUD is shown meanwhile.").to_string())
        } else if !ready {
            (theme::WARN, tr("The Chromium runtime is not installed. The built-in HUD is shown instead.").to_string())
        } else if !cfg.overlay.enabled {
            (theme::FAINT, tr("The overlay is off. Turn it on on the General page.").to_string())
        } else {
            match &env.theme_state {
                ThemeState::Running { .. } => (theme::GOOD, tr("The theme is running.").to_string()),
                ThemeState::Fallback(why) => (theme::DANGER, format!("{} {why}. {}", tr("The theme can't be used:"), tr("The built-in HUD is shown instead."))),
                ThemeState::Starting => (theme::FAINT, tr("The theme is starting…").to_string()),
                // Html is chosen and allowed, but the overlay has not been told to draw yet: it syncs
                // (and starts the helper) with the first telemetry packet. Off is its state until then.
                ThemeState::Off => (theme::FAINT, tr("The theme starts when the game sends data.").to_string()),
            }
        }
    }

    fn theme_card(&mut self, ui: &mut Ui, cfg: &mut AppConfig, env: &Env, ctx: &egui::Context) {
        theme::card(ui, tr("Theme"), |ui| {
            if self.experimental {
                hint(ui, tr("HTML themes are experimental and untested on Windows."));
            }
            let selected = self.themes.iter().find(|r| r.id == cfg.overlay.theme);
            let shown = selected.map_or_else(|| format!("{} ({})", cfg.overlay.theme, tr("not installed")), |r| r.name.clone());
            let detail = selected.map(|r| r.detail.clone()).unwrap_or_default();
            ui.label(tr("Theme"));
            egui::ComboBox::from_id_salt("theme_picker").selected_text(shown).width(ui.available_width()).show_ui(ui, |ui| {
                for r in &self.themes {
                    let label = if r.detail.is_empty() { r.name.clone() } else { format!("{}  {}", r.name, r.detail) };
                    let resp = ui.add_enabled(r.error.is_none(), egui::Button::selectable(cfg.overlay.theme == r.id, label));
                    match &r.error {
                        Some(e) => {
                            resp.on_disabled_hover_text(format!("{} {e}", tr("This theme can't be used:")));
                        }
                        None if resp.clicked() => cfg.overlay.theme = r.id.clone(),
                        None => {}
                    }
                }
            });
            if !detail.is_empty() {
                hint(ui, &detail);
            }
            if let Some(e) = self.themes.iter().find(|r| r.id == cfg.overlay.theme).and_then(|r| r.error.as_ref()) {
                hint_col(ui, &format!("{} {e}", tr("This theme can't be used:")), theme::DANGER);
            }
            if let Some(n) = &self.note {
                hint_col(ui, &format!("{} {n}", tr("The example theme could not be installed:")), theme::DANGER);
            }
            let (col, msg) = self.renderer_status(cfg, env);
            status_line(ui, col, &msg);
            // D24: nothing to say while Chromium's sandbox is on; one warning when it is off.
            if let ThemeState::Running { no_sandbox: Some(why) } = &env.theme_state {
                hint_col(ui, &format!("{} {why}", tr("This theme runs without Chromium's sandbox on this system:")), theme::WARN);
            }

            // D15: right below the picker, a switch for the selected theme.
            let mut net = cfg.theme_network.contains(&cfg.overlay.theme);
            let net_resp = theme::checkbox_row(ui, &mut net, tr("Allow network access"))
                .on_hover_text(tr("While this is off, the theme can only load its own files. When it is on, the theme can contact the internet and sees your game data, including co-op player names."));
            if net_resp.changed() {
                if net {
                    cfg.theme_network.insert(cfg.overlay.theme.clone());
                } else {
                    cfg.theme_network.remove(&cfg.overlay.theme);
                }
            }

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let free = self.adding.is_none();
                if ui.add_enabled(free, theme::primary_button(tr("Install theme…"))).on_hover_text(tr("Pick a theme's .zip file and install it.")).clicked() {
                    self.start_add(ctx, AddSource::Zip);
                }
                if ui.add_enabled(free, theme::secondary_button(tr("Install from folder…"))).on_hover_text(tr("Pick a theme's folder and install it.")).clicked() {
                    self.start_add(ctx, AddSource::Folder);
                }
                if ui.add(theme::secondary_button(tr("Open themes folder"))).clicked() {
                    crate::ui::map_data::open_folder(&crate::htmltheme::themes_dir());
                }
                if ui.add(theme::secondary_button(tr("Refresh"))).on_hover_text(tr("Look for installed themes again.")).clicked() {
                    self.refresh();
                }
            });
            if self.adding.is_some() {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                    hint(ui, tr("Installing a theme…"));
                });
            }
            match &self.added {
                Some(Ok(line)) => hint_col(ui, line, theme::GOOD),
                Some(Err(line)) => hint_col(ui, line, theme::DANGER),
                None => {}
            }
            hint(ui, tr("Only install themes from people you trust."));
        });
    }

    /// The theme's own settings page, shown as a picture of what the helper draws, with mouse, scroll
    /// and typing forwarded to it (I16; `ui/settings_view.rs`). Below the Theme card because it is
    /// that theme's: switching the theme switches the page.
    fn settings_card(&mut self, ui: &mut Ui, cfg: &mut AppConfig, _env: &Env, _ctx: &egui::Context) {
        use crate::ui::settings_view::{Blocker, Info};
        let row = self.themes.iter().find(|r| r.id == cfg.overlay.theme && r.error.is_none());
        let blocker = if self.install.is_some() {
            Some(Blocker::Installing)
        } else if self.helper.is_err() {
            Some(Blocker::NoHelper)
        } else if !self.html_allowed() {
            Some(Blocker::NoRuntime)
        } else {
            None
        };
        let info = Info { theme: &cfg.overlay.theme, has_page: row.is_some_and(|r| r.settings_page), allow_network: cfg.theme_network.contains(&cfg.overlay.theme), blocker };
        self.settings.card(ui, &info);
    }

    fn runtime_card(&mut self, ui: &mut Ui, _cfg: &mut AppConfig, _env: &Env, ctx: &egui::Context) {
        theme::card(ui, tr("Chromium runtime"), |ui| {
            if let Err(e) = &self.helper {
                status_line(ui, theme::DANGER, &format!("{} {e}", tr("The theme helper (forza-web) was not found:")));
            }
            if let Some(dir) = runtime_from_env() {
                hint(ui, &format!("{} FORZA_WEB_RUNTIME ({}).", tr("The runtime comes from the environment variable"), dir.display()));
                return;
            }
            if let Some(i) = &self.install {
                let p = i.progress.lock().map(|g| *g).unwrap_or(Progress { phase: Phase::Downloading, done: 0, total: 0 });
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(16.0));
                    ui.label(RichText::new(phase_label(p.phase)).color(theme::TEXT));
                });
                let text = match (p.fraction(), p.phase) {
                    (Some(f), Phase::Downloading) => format!("{:.0} %  ({} / {} MB)", f * 100.0, mb(p.done), mb(p.total)),
                    (Some(f), _) => format!("{:.0} %", f * 100.0),
                    (None, _) => String::new(),
                };
                let mut bar = egui::ProgressBar::new(p.fraction().unwrap_or(0.0)).text(text).desired_width(ui.available_width());
                if p.fraction().is_none() {
                    bar = bar.animate(true);
                }
                ui.add(bar);
                if ui.add(theme::secondary_button(tr("Cancel"))).clicked() {
                    i.cancel.store(true, Ordering::Relaxed);
                }
                hint(ui, tr("The built-in HUD keeps working meanwhile."));
                return;
            }
            let installed = matches!(self.runtime, Status::Ready { .. });
            if installed {
                status_line(ui, theme::GOOD, tr("The Chromium runtime is installed."));
                if let Some(Outcome::Installed { stripped, missing_libs }) = &self.outcome {
                    if !stripped {
                        hint_col(ui, tr("It takes about 1.5 GB because no strip tool was found. Install binutils and reinstall it to save about 1.2 GB."), theme::WARN);
                    }
                    if !missing_libs.is_empty() {
                        hint_col(ui, &format!("{} {}", tr("These system libraries are missing:"), missing_libs.join(", ")), theme::WARN);
                    }
                }
                self.remove_row(ui);
            } else {
                match &self.outcome {
                    Some(Outcome::Failed(InstallError::Cancelled)) => hint(ui, &error_text(&InstallError::Cancelled)),
                    Some(Outcome::Failed(e)) => status_line(ui, theme::DANGER, &error_text(e)),
                    _ => status_line(ui, theme::WARN, tr("The Chromium runtime is not installed.")),
                }
                hint(ui, tr("Themes are drawn by Chromium. It is a one-time download of about 340 MB (about 320 MB on disk) into the app's data folder."));
                let retry = matches!(self.outcome, Some(Outcome::Failed(ref e)) if !matches!(e, InstallError::Cancelled));
                if ui.add(theme::primary_button(if retry { tr("Retry") } else { tr("Download runtime") })).clicked() {
                    self.start_install(ctx);
                }
            }
        });
    }

    /// "Remove runtime": not while the test mode runs (its window uses it), asks first. It is
    /// offered while the HTML theme is the renderer in use (the System page is only there then);
    /// the overlay then falls back to the built-in HUD by itself, see [`Self::html_allowed`].
    fn remove_row(&mut self, ui: &mut Ui) {
        let free = self.test.is_none();
        let resp = ui
            .add_enabled(free && !self.confirm_remove, theme::secondary_button(tr("Remove runtime")))
            .on_hover_text(tr("Deletes the downloaded runtime. Themes need it again the next time they are switched on."))
            .on_disabled_hover_text(tr("Stop the test mode first."));
        if resp.clicked() {
            self.confirm_remove = true;
        }
        if self.confirm_remove {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Delete the runtime?")).size(11.0));
                if ui.add(theme::danger_button(tr("Remove"))).clicked() {
                    self.confirm_remove = false;
                    if let Err(e) = runtime::remove() {
                        self.outcome = Some(Outcome::Failed(InstallError::Io { what: "removing the runtime".into(), error: e }));
                    }
                    self.checked = None;
                }
                if ui.add(theme::secondary_button(tr("Cancel"))).clicked() {
                    self.confirm_remove = false;
                }
            });
        }
        if !free {
            self.confirm_remove = false;
        }
    }

    fn test_card(&mut self, ui: &mut Ui, cfg: &mut AppConfig, _env: &Env, _ctx: &egui::Context) {
        theme::card(ui, tr("Test mode"), |ui| {
            control_row(ui, tr("Scenario"), |ui| {
                egui::ComboBox::from_id_salt("theme_scenario").selected_text(scenario_label(self.scenario)).width(ui.available_width()).show_ui(ui, |ui| {
                    for s in Scenario::LIST {
                        ui.selectable_value(&mut self.scenario, s, scenario_label(s));
                    }
                });
            });
            let valid = self.themes.iter().any(|r| r.id == cfg.overlay.theme && r.error.is_none());
            let usable = self.helper.is_ok() && (runtime_from_env().is_some() || matches!(self.runtime, Status::Ready { .. }));
            if self.test.is_some() {
                let stopping = self.test.as_ref().is_some_and(|t| t.stopping.is_some());
                status_line(ui, theme::GOOD, if stopping { tr("Stopping the test mode…") } else { tr("Test mode is running.") });
                if ui.add_enabled(!stopping, theme::secondary_button(tr("Stop test mode"))).clicked() {
                    self.stop_test();
                }
            } else {
                let resp = ui
                    .add_enabled(valid && usable, theme::primary_button(tr("Start test mode")))
                    .on_disabled_hover_text(tr("Needs an installed theme and the Chromium runtime."));
                if resp.clicked() {
                    let id = cfg.overlay.theme.clone();
                    self.start_test(&id);
                }
                if let Some(n) = &self.test_note {
                    hint_col(ui, n, theme::DANGER);
                }
            }
            hint(ui, tr("Shows the selected theme with fake game data, without the game, in a second window. No settings are saved."));
            // Two HUDs: this instance's own overlay keeps drawing under the test window's. Why a hint
            // and not switching it off meanwhile: nothing to restore, so it can't be left off by accident.
            if self.test.is_some() && cfg.overlay.enabled {
                hint(ui, tr("The test window draws its own overlay on top of this one. Switch the overlay off on the General page to see only the test."));
            }
        });
    }
}

/// The grey line under a theme's name in the picker: its version, and "by <author>" when it has one.
fn detail(version: &str, author: &str) -> String {
    if author.is_empty() {
        version.to_string()
    } else {
        format!("{version} \u{00B7} {} {author}", tr("by"))
    }
}

/// Ask a child to end (it cleans up after itself on SIGTERM); elsewhere there is only `kill`.
fn terminate(child: &mut Child) {
    #[cfg(unix)]
    // SAFETY: a signal to the pid of our own, still unreaped child.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    #[cfg(not(unix))]
    let _ = child.kill();
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::i18n::{with_language, Language};
    use crate::ui::overlay_tab::tests::{check_panes, WIDTHS};
    use crate::htmltheme::page::PageState;
    use crate::ui::settings_view::Fake;
    use crate::ui::test_render;

    fn rows() -> Vec<Row> {
        vec![
            Row { id: "example".into(), name: "Example theme".into(), version: "1.0.0".into(), detail: detail("1.0.0", "The Forza Telemetry team"), error: None, settings_page: true },
            Row { id: "plain".into(), name: "Plain theme".into(), version: "1.0".into(), detail: "1.0".into(), error: None, settings_page: false },
            Row { id: "broken".into(), name: "broken".into(), version: String::new(), detail: String::new(), error: Some(crate::htmltheme::Manifest::parse(r#"{"id":"Broken","name":"N","version":"1","pages":{"overlay":"i.html"}}"#).unwrap_err().to_string()), settings_page: false },
        ]
    }

    fn install_running(phase: Phase, done: u64, total: u64) -> Install {
        Install { progress: Arc::new(Mutex::new(Progress { phase, done, total })), cancel: Arc::new(AtomicBool::new(false)), done: Arc::new(Mutex::new(None)) }
    }

    /// The page in the states a user meets, as (name, page, config, theme state).
    fn states() -> Vec<(&'static str, ThemePage, AppConfig, ThemeState)> {
        let ready = || Status::Ready { version: runtime::CEF_VERSION.into() };
        let page = |runtime: Status| ThemePage { themes: rows(), listed: true, last_frame: 1, runtime, checked: Some(Instant::now()), ..Default::default() };
        let html = || {
            let mut c = AppConfig::default();
            c.overlay.renderer = OverlayRenderer::Html;
            c.overlay.enabled = true;
            c
        };
        let mut out = vec![("internal", page(Status::Missing), AppConfig::default(), ThemeState::Off)];
        // The runtime is missing, the helper too, and the last download failed its checksum.
        let mut missing = page(Status::Missing);
        missing.helper = Err(crate::htmltheme::host::helper_not_found(std::path::Path::new("/opt/forza/forza-telemetry")));
        missing.outcome = Some(Outcome::Failed(InstallError::ChecksumMismatch { expected: String::new(), got: String::new() }));
        out.push(("missing", missing, html(), ThemeState::Off));
        // Downloading, 40 %.
        let mut dl = page(Status::Partial);
        dl.install = Some(install_running(Phase::Downloading, 136_000_000, 339_902_305));
        out.push(("downloading", dl, html(), ThemeState::Off));
        // Installed without strip and with missing libraries; the theme fell back.
        let mut done = page(ready());
        done.outcome = Some(Outcome::Installed { stripped: false, missing_libs: vec!["libnss3.so".into(), "libatk-1.0.so.0".into()] });
        out.push(("fallback", done, html(), ThemeState::Fallback(crate::htmltheme::host::page_load_failed("net::ERR_FILE_NOT_FOUND"))));
        // Running, with a test-mode window open (a stand-in child that only sleeps) and the network on.
        let mut run = page(ready());
        run.test = Some(TestRun { child: Command::new("sleep").arg("30").spawn().expect("sleep"), stopping: None });
        let mut c = html();
        c.theme_network.insert("example".into());
        out.push(("running", run, c, ThemeState::Running { no_sandbox: None }));
        // Running without Chromium's sandbox, the test window open and the overlay on (both hints).
        let mut off = page(ready());
        off.test = Some(TestRun { child: Command::new("sleep").arg("30").spawn().expect("sleep"), stopping: None });
        let why = "user namespaces are disabled (kernel.unprivileged_userns_clone=0) and chrome-sandbox is not setuid root".to_string();
        out.push(("nosandbox", off, html(), ThemeState::Running { no_sandbox: Some(why) }));
        // Installed and chosen, but no packet has arrived yet: the helper has not been started.
        out.push(("waiting", page(ready()), html(), ThemeState::Off));
        out.push(("starting", page(ready()), html(), ThemeState::Starting));
        // Windows: the same page with the experimental line (a seam: the real flag is the platform's).
        let mut windows = page(ready());
        windows.experimental = true;
        out.push(("windows", windows, html(), ThemeState::Running { no_sandbox: Some("on Windows the helper is a plain executable, and Chromium's sandbox there needs the bootstrap build of it (not built yet)".into()) }));
        // A theme was just installed, one was just refused, and the file dialog is open.
        let mut added = page(ready());
        added.added = Some(Ok(tr("Installed: {theme}").replace("{theme}", "Example theme 1.0.0")));
        out.push(("added", added, html(), ThemeState::Off));
        let mut refused = page(ready());
        refused.added = Some(Err(format!("{} {}", tr("The theme could not be installed:"), "the zip entry \"../evil.js\" would end up outside the theme folder")));
        out.push(("refused", refused, html(), ThemeState::Off));
        let mut dialog = page(ready());
        dialog.adding = Some(mpsc::channel().1);
        out.push(("dialog", dialog, html(), ThemeState::Off));
        // The settings card in its own states (the helper is a stand-in: a placeholder picture).
        let why = crate::htmltheme::page::page_status_reason(404);
        let plain = page(ready());
        let mut plain_cfg = html();
        plain_cfg.overlay.theme = "plain".into();
        out.push(("nopage", plain, plain_cfg, ThemeState::Off));
        let mut blocked = page(ready());
        blocked.settings.fake = Some(Fake { state: PageState::Running { no_sandbox: None }, picture: true, blocked: true });
        out.push(("blocked", blocked, html(), ThemeState::Off));
        for (name, page, ..) in out.iter_mut() {
            page.settings.fake = match *name {
                "fallback" | "running" | "windows" => Some(Fake { state: PageState::Running { no_sandbox: None }, picture: true, blocked: false }),
                "nosandbox" => Some(Fake { state: PageState::Running { no_sandbox: Some("user namespaces are disabled (kernel.unprivileged_userns_clone=0) and chrome-sandbox is not setuid root".into()) }, picture: true, blocked: false }),
                "waiting" => Some(Fake { state: PageState::Starting, picture: false, blocked: false }),
                "starting" => Some(Fake { state: PageState::Failed(why.clone()), picture: false, blocked: false }),
                "blocked" => page.settings.fake.take(),
                _ => Some(Fake { state: PageState::Off, picture: false, blocked: false }),
            };
        }
        out
    }

    /// Every state, both languages, the four widths, the two pages: the Theme page is its two cards
    /// (Theme, Test mode) and the settings card, System one card, nothing cut off or overlapping,
    /// and drawing changes no setting (only a click does).
    #[test]
    fn renderer_pages_stay_inside_their_panes_in_both_languages() {
        for lang in [Language::English, Language::German] {
            with_language(lang, || {
                for w in WIDTHS {
                    for (name, mut page, mut cfg, state) in states() {
                        let before = (cfg.overlay.clone(), cfg.theme_network.clone());
                        let env = Env { theme_state: state };
                        for (html, cards) in [(HtmlPage::Theme, 3), (HtmlPage::System, 1)] {
                            let ctx = test_render::context();
                            // The Renderer box above the cards, as on the real page (D112), when the HTML theme is in use.
                            let boxed = cfg.overlay.renderer == OverlayRenderer::Html;
                            cfg.overlay_page.html = html;
                            let (out, textures) = test_render::run(&ctx, w, 1500.0, |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if boxed {
                                    crate::ui::overlay_tab::renderer_box(ui, &mut cfg, &mut page);
                                    ui.add_space(8.0);
                                }
                                page.cards(ui, &mut cfg, &env, html);
                            });
                            test_render::snapshot(&ctx, &out, &textures, w as u32, 1500, &format!("theme_{name}_{html:?}_{lang:?}_{w}"));
                            assert_eq!(check_panes(&out, w, &format!("{html:?} page {name} {lang:?}")), cards + usize::from(boxed), "{html:?} {name} {lang:?} at {w} px");
                            assert_eq!(before, (cfg.overlay.clone(), cfg.theme_network.clone()), "{html:?} {name} {lang:?} at {w} px: drawing must not change a setting");
                        }
                        if let Some(mut t) = page.test.take() {
                            let _ = t.child.kill();
                            let _ = t.child.wait();
                        }
                    }
                }
            });
        }
    }

    /// The renderer choice sets `overlay.renderer` and nothing else when nothing needs installing,
    /// and choosing what is already in use does nothing. (The first switch to HTML with no runtime
    /// starts the download: not run here, it is a 340 MB network call.)
    #[test]
    fn choosing_the_renderer_sets_it() {
        let ctx = egui::Context::default();
        let mut page = ThemePage::default();
        let mut cfg = AppConfig::default();
        page.choose_renderer(&mut cfg, OverlayRenderer::Internal, &ctx);
        assert_eq!(cfg.overlay.renderer, OverlayRenderer::Internal);
        assert!(page.install.is_none());
        if runtime_from_env().is_some() || matches!(runtime::status(), Status::Ready { .. }) {
            page.choose_renderer(&mut cfg, OverlayRenderer::Html, &ctx);
            assert_eq!(cfg.overlay.renderer, OverlayRenderer::Html);
            assert!(page.install.is_none(), "an installed runtime is not downloaded again");
        }
    }

    /// The choice names the selected theme and its version from the list, without installing anything.
    #[test]
    fn the_theme_label_names_name_and_version() {
        let mut page = ThemePage { themes: rows(), listed: true, ..Default::default() };
        assert_eq!(page.theme_label("example"), "Example theme 1.0.0");
        assert_eq!(page.theme_label("gone"), format!("gone ({})", tr("not installed")));
        assert_eq!(page.theme_label(""), "");
    }

    /// The settings card's page follows the height the page reports, up to the window's share, and
    /// the three cards still fit their panes.
    #[test]
    fn the_settings_card_follows_the_height_the_page_reports() {
        use crate::htmltheme::page::Layout;
        let (_, mut page, mut cfg, state) = states().into_iter().find(|(n, ..)| *n == "running").unwrap();
        let env = Env { theme_state: state };
        let ctx = test_render::context();
        let mut heights = Vec::new();
        for (report, window_h) in [(None, 900.0), (Some(300), 900.0), (Some(2000), 900.0), (Some(2000), 500.0)] {
            page.settings.set_layout(report.map(|h| Layout { h, up: false, down: true }));
            let (out, _) = test_render::run(&ctx, 1235.0, window_h, |ui| page.cards(ui, &mut cfg, &env, HtmlPage::Theme));
            assert_eq!(check_panes(&out, 1235.0, "theme page running"), 3);
            heights.push(page.settings.page_height());
        }
        // default; the page's own height; the page is taller than fits: 70 % of the window (630);
        // a smaller window: its 70 % (350, the floor 240 does not apply)
        assert_eq!(heights, [360, 300, 630, 350]);
        if let Some(mut t) = page.test.take() {
            let _ = t.child.kill();
            let _ = t.child.wait();
        }
    }

    /// The gate: no HTML theme on a runtime that is not complete, none while it downloads.
    #[test]
    fn html_is_allowed_only_on_a_complete_runtime() {
        if runtime_from_env().is_some() {
            return; // a developer's runtime overrides the check on purpose
        }
        let mut p = ThemePage::default();
        for s in [Status::Missing, Status::Partial, Status::WrongVersion { found: "1.0.0".into() }] {
            p.runtime = s;
            assert!(!p.html_allowed());
        }
        p.runtime = Status::Ready { version: runtime::CEF_VERSION.into() };
        assert!(p.html_allowed());
        p.install = Some(install_running(Phase::Unpacking, 0, 0));
        assert!(!p.html_allowed(), "the built-in HUD is drawn while the runtime installs");
    }

    /// From "a path arrived" (picked or dropped) to the outcome, no dialog: a good theme folder
    /// and a good zip are listed, selected and say "Installed" / "Updated", with the network
    /// still off for them; broken ones say why and change no setting.
    #[test]
    fn an_installed_path_is_listed_and_selected_and_a_broken_one_is_refused() {
        use std::io::Write;
        let base = std::env::temp_dir().join(format!("forza-w303-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let manifest = |id: &str| format!(r#"{{"id":"{id}","name":"Fresh {id}","version":"2.1","pages":{{"overlay":"index.html"}}}}"#);
        let folder = src.join("fresh");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("theme.json"), manifest("fresh")).unwrap();
        std::fs::write(folder.join("index.html"), "<html></html>").unwrap();
        let zip_path = src.join("zipped.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        w.start_file("theme.json", o).unwrap();
        w.write_all(manifest("zipped").as_bytes()).unwrap();
        w.start_file("index.html", o).unwrap();
        w.write_all(b"<html></html>").unwrap();
        w.finish().unwrap();
        let broken = src.join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("theme.json"), "{ not json").unwrap();
        let evil = src.join("evil.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&evil).unwrap());
        w.start_file("../outside.txt", o).unwrap();
        w.write_all(b"x").unwrap();
        w.finish().unwrap();

        let mut page = ThemePage::default();
        let mut cfg = AppConfig::default();
        cfg.overlay.theme = "before".into();
        let go = |page: &mut ThemePage, cfg: &mut AppConfig, path: &Path| page.apply_install(cfg, &base, crate::htmltheme::install_in(&base, path));
        with_language(Language::English, || {
            go(&mut page, &mut cfg, &folder);
            assert_eq!(page.added, Some(Ok("Installed: Fresh fresh 2.1".to_string())));
            assert_eq!(cfg.overlay.theme, "fresh");
            assert!(page.themes.iter().any(|r| r.id == "fresh" && r.error.is_none()));
            go(&mut page, &mut cfg, &zip_path);
            assert_eq!(page.added, Some(Ok("Installed: Fresh zipped 2.1".to_string())));
            assert_eq!(cfg.overlay.theme, "zipped");
            assert_eq!(page.themes.len(), 2);
            go(&mut page, &mut cfg, &folder);
            assert_eq!(page.added, Some(Ok("Updated: Fresh fresh 2.1".to_string())));
            assert!(cfg.theme_network.is_empty(), "installing a theme must not switch its network access on");
            // Broken: the reason is shown, the selection and the list stay as they were.
            let before = (cfg.overlay.clone(), cfg.theme_network.clone(), page.themes.len());
            let missing = base.join("missing");
            for bad in [broken.as_path(), evil.as_path(), missing.as_path()] {
                go(&mut page, &mut cfg, bad);
                let Some(Err(line)) = &page.added else { panic!("{bad:?} should be refused: {:?}", page.added) };
                assert!(line.starts_with("The theme could not be installed: "), "{line}");
                assert_eq!(before, (cfg.overlay.clone(), cfg.theme_network.clone(), page.themes.len()), "{bad:?} changed something");
            }
            assert!(matches!(&page.added, Some(Err(l)) if l.contains("cannot read")));
        });
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Install errors read in the UI's language with their numbers inserted.
    #[test]
    fn error_texts_carry_their_variable_parts() {
        with_language(Language::German, || {
            let t = error_text(&InstallError::DiskFull { needed: 1_600_000_000, free: Some(900_000_000) });
            assert!(t.contains("1600") && t.contains("900") && !t.contains('{'), "{t}");
            assert!(error_text(&InstallError::Network("curl: (7) refused".into())).ends_with("curl: (7) refused"));
        });
        with_language(Language::English, || {
            assert_eq!(error_text(&InstallError::Cancelled), "The download was cancelled.");
        });
    }
}
