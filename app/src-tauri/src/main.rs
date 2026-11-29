mod autostart;
mod clipboard;
mod commands;
mod desktop;
mod i18n;
mod inhibit;
mod integration;
mod ipc_server;
mod launch;
mod links;
mod logging;
mod logins;
mod media;
mod power;
mod progress;
mod skins;
mod sound;
mod tools;
mod tray;
mod updates;

use serde::Serialize;
use siler_core::{Engine, Event, MAIN_QUEUE};
use siler_ipc::BrowserItem;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_notification::{Action, ActionType, NotificationExt};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;

use crate::i18n::{tr, tr_args};
use ipc_server::{AddOptions, Origin};

/// A download handed over by the browser that is waiting for the user to confirm it.
pub struct Pending {
    pub id: u64,
    pub item: BrowserItem,
    /// Folder given on the command line.
    pub dir: Option<PathBuf>,
    /// `--queue`: suggest "Download later".
    pub start_paused: bool,
    /// `--queue=NAME`: the queue to suggest.
    pub queue_id: Option<i64>,
    /// `--filename`: keep the given name.
    pub keep_name: bool,
    pub origin: Origin,
    /// A checksum, mirrors and piece hashes (from a metalink or an imported list).
    pub extra: Option<tools::PendingExtra>,
}

#[derive(Serialize, Clone)]
pub struct PendingView {
    pub id: u64,
    pub url: String,
    pub filename: Option<String>,
    pub referrer: Option<String>,
    pub page_url: Option<String>,
    pub size: Option<u64>,
    pub mime: Option<String>,
    pub method: Option<String>,
    pub selected: bool,
    pub dir: Option<PathBuf>,
    pub start_paused: bool,
    pub queue_id: Option<i64>,
    pub keep_name: bool,
    pub origin: Origin,
    /// The site the extension recognised the video on (`youtube`, …).
    pub site: Option<String>,
    /// The video's title, from the page.
    pub title: Option<String>,
    /// The extension gave the stream's manifest as text: it is a stream whatever the link is.
    pub stream: bool,
    /// A paused or failed download this one looks like, which its link could continue.
    pub resumable: Option<siler_core::DownloadInfo>,
    /// The checksum it comes with, as `SHA-256 ab12…`.
    pub checksum: Option<String>,
    /// How many mirrors it comes with.
    pub mirrors: usize,
}

/// Set instead of [`AppState`] when Siler couldn't start; the window shows it.
pub struct StartupError(pub String);

pub struct AppState {
    pub engine: Engine,
    pub pending: Mutex<Vec<Pending>>,
    pub next_pending: AtomicU64,
    /// Unix ms of the last message from the browser extension.
    pub last_browser_contact: AtomicI64,
    /// Version and protocol the extension reported in its last ping.
    pub extension: Mutex<Option<(String, u32)>>,
    /// "Refresh link" waiting for the browser's next download, per download.
    pub awaiting_refresh: links::Awaiting,
    /// The browsers that can be asked for fresh links.
    pub browsers: Arc<links::Browsers>,
    /// The main window is on screen (not hidden in the tray); progress events are
    /// skipped otherwise.
    pub ui_visible: AtomicBool,
    pub tray_available: AtomicBool,
    pub power: power::PowerState,
}

impl AppState {
    pub fn push_pending(&self, items: Vec<BrowserItem>, opts: &AddOptions) {
        let mut p = self.pending.lock().unwrap();
        for item in items {
            let id = self.next_pending.fetch_add(1, Ordering::Relaxed);
            p.push(Pending {
                id,
                dir: opts.dir.clone(),
                start_paused: opts.later,
                queue_id: opts.queue_id,
                keep_name: opts.keep_name && item.filename.is_some(),
                origin: opts.origin,
                extra: None,
                item,
            });
        }
    }
}

pub fn set_ui_visible(app: &AppHandle, visible: bool) {
    if let Some(state) = app.try_state::<AppState>() {
        let was = state.ui_visible.swap(visible, Ordering::Relaxed);
        if visible && !was {
            // Progress was skipped while hidden.
            let _ = app.emit("engine-resync", ());
        }
    }
}

/// [`show_main`] with the activation token of the click that asked for it: on Wayland a
/// window only comes to the front with one.
pub fn show_main_with(app: &AppHandle, token: Option<String>) {
    let on_main = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(token) = token
            && let Some(w) = on_main.get_webview_window("main")
            && let Ok(w) = w.gtk_window()
        {
            use gtk::prelude::GtkWindowExt;
            w.set_startup_id(&token);
        }
        show_main(&on_main);
    });
}

pub fn show_main(app: &AppHandle) {
    // The panel's catchers would be over the window.
    tray::panel::close(app);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
    set_ui_visible(app, true);
}

/// Opens the compact "Download file" window that confirms browser-captured downloads.
/// On the main thread, for the reason `progress::open` gives: links can arrive in quick
/// succession.
pub fn open_add_window(app: &AppHandle) {
    let on_main = app.clone();
    let _ = app.run_on_main_thread(move || open_add_window_here(&on_main));
}

fn open_add_window_here(app: &AppHandle) {
    tray::panel::close(app);
    if let Some(w) = app.get_webview_window("add") {
        let _ = w.emit("pending-changed", ());
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(app, "add", WebviewUrl::App("index.html#add".into()))
        .title(tr("window-new-download"))
        .inner_size(640.0, 520.0)
        .min_inner_size(540.0, 440.0)
        .always_on_top(true)
        .disable_drag_drop_handler()
        .center()
        .focused(true)
        .build();
    if let Err(e) = built {
        tracing::error!("could not open the add window: {e}");
        show_main(app);
    }
}

fn running_count(app: &AppHandle) -> usize {
    app.try_state::<AppState>()
        .map(|s| {
            s.engine
                .list()
                .iter()
                .filter(|d| d.status.is_running())
                .count()
        })
        .unwrap_or(0)
}

/// Quit from the tray, Ctrl+Q or the close button: asks first while downloads are running.
pub fn request_quit(app: &AppHandle) {
    let confirm = app
        .try_state::<AppState>()
        .is_some_and(|s| s.engine.settings().confirm_quit);
    let running = running_count(app);
    if confirm && running > 0 {
        show_main(app);
        let _ = app.emit("confirm-quit", running);
    } else {
        app.exit(0);
    }
}

const COMPLETE_ACTIONS: &str = "download-complete";

fn setup_notifications(app: &AppHandle) {
    let n = app.notification();
    let _ = n.register_action_types(vec![
        ActionType::builder(COMPLETE_ACTIONS)
            .actions(vec![
                Action::builder("open", tr("notify-open")).build(),
                Action::builder("folder", tr("notify-show-in-folder")).build(),
            ])
            .build(),
    ]);
    let handle = app.clone();
    let _ = n.on_action(move |performed| {
        let Some(n) = performed.notification() else {
            return;
        };
        let Some(id) = n.extra().get("download_id").and_then(|v| v.as_i64()) else {
            return;
        };
        let failed = n.extra().get("failed").and_then(|v| v.as_bool()) == Some(true)
            || n.extra().get("login").and_then(|v| v.as_bool()) == Some(true);
        let login = n.extra().get("login").and_then(|v| v.as_bool()) == Some(true);
        let link = n.extra().get("link").and_then(|v| v.as_bool()) == Some(true);
        let app = handle.clone();
        let action = performed.action_id().to_string();
        // The handler runs on the notification thread; do the work elsewhere.
        tauri::async_runtime::spawn(async move {
            if link {
                open_for_fresh_link(&app, id);
                return;
            }
            let result = match (failed, action.as_str()) {
                (true, _) => {
                    show_main(&app);
                    let _ = app.emit("select-download", id);
                    if login {
                        let _ = app.emit("ask-login", id);
                    }
                    Ok(())
                }
                (false, "open") => commands::open_path(&app, id),
                (false, _) => commands::reveal(&app, id),
            };
            if let Err(e) = result {
                tracing::warn!("notification action failed: {e}");
                show_main(&app);
                let _ = app.emit("select-download", id);
            }
        });
    });
}

/// Whether the notification server reads bodies as markup (Plasma and GNOME do).
static BODY_MARKUP: AtomicBool = AtomicBool::new(true);

/// Text as a notification body: file names and server words mustn't act as markup.
pub fn body_text(text: &str) -> String {
    if BODY_MARKUP.load(Ordering::Relaxed) {
        tray::markup(text)
    } else {
        text.to_string()
    }
}

async fn learn_body_markup() {
    let ask = async {
        let conn = zbus::Connection::session().await?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "GetCapabilities",
                &(),
            )
            .await?;
        reply.body().deserialize::<Vec<String>>()
    };
    let answer: Result<Vec<String>, zbus::Error> = ask.await;
    match answer {
        Ok(caps) => BODY_MARKUP.store(caps.iter().any(|c| c == "body-markup"), Ordering::Relaxed),
        Err(e) => tracing::debug!("notification capabilities: {e}"),
    }
}

fn notify(app: &AppHandle, title: &str, body: &str, id: i64, failed: bool) {
    let mut b = app
        .notification()
        .builder()
        .title(title)
        .body(body_text(body))
        .extra("download_id", id)
        .extra("failed", failed);
    if !failed {
        b = b.action_type_id(COMPLETE_ACTIONS);
    }
    let _ = b.show();
}

/// An expired link nothing could renew: a click on this opens the page to click it again.
fn notify_expired(app: &AppHandle, id: i64, filename: Option<&str>) {
    let name = filename.map_or_else(|| tr("notify-a-download"), str::to_string);
    let _ = app
        .notification()
        .builder()
        .title(tr("notify-link-expired"))
        .body(body_text(&format!(
            "{name}\n{}",
            tr("notify-click-to-get-a-fresh-link")
        )))
        .extra("download_id", id)
        .extra("link", true)
        .show();
}

fn open_for_fresh_link(app: &AppHandle, id: i64) {
    let opened = app
        .try_state::<AppState>()
        .is_some_and(|state| commands::open_page_for_link(&state, id).unwrap_or(false));
    if !opened {
        // No page to open: the dialog takes a pasted link.
        show_main(app);
        let _ = app.emit("select-download", id);
        let _ = app.emit("ask-link", id);
    }
}

/// A server wants a login: use the saved one, or ask (now if the window is on screen,
/// else through a notification).
async fn login_required(
    app: AppHandle,
    engine: Engine,
    id: i64,
    filename: Option<String>,
    request: siler_core::LoginRequest,
) {
    if !request.rejected
        && let Some(login) = logins::find(&request.host).await
    {
        tracing::info!("using the saved login for {}", request.host);
        if let Err(e) = engine.set_login(&request.host, login) {
            tracing::warn!("couldn't resume after logging in: {e}");
        }
        return;
    }
    let visible = app
        .try_state::<AppState>()
        .is_some_and(|s| s.ui_visible.load(Ordering::Relaxed));
    if visible {
        let _ = app.emit("ask-login", id);
    } else {
        let name = filename.clone().unwrap_or_else(|| tr("notify-a-download"));
        let _ = app
            .notification()
            .builder()
            .title(tr("notify-login-needed"))
            .body(body_text(&format!(
                "{name}\n{}",
                match request.host.strip_prefix("proxy+") {
                    Some(proxy) => tr_args(
                        "notify-proxy-asks-for-a-login",
                        vec![("host", proxy.into())]
                    ),
                    None => tr_args(
                        "notify-asks-for-a-login",
                        vec![("host", request.host.as_str().into())]
                    ),
                }
            )))
            .extra("download_id", id)
            .extra("login", true)
            .show();
    }
}

/// An SFTP server's key has to be trusted: asked in the window, or by a notification.
fn host_key_unknown(
    app: &AppHandle,
    id: i64,
    filename: Option<&str>,
    request: &siler_core::HostKeyRequest,
) {
    let visible = app
        .try_state::<AppState>()
        .is_some_and(|s| s.ui_visible.load(Ordering::Relaxed));
    if visible {
        let _ = app.emit("ask-login", id);
    } else {
        let name = filename
            .map(String::from)
            .unwrap_or_else(|| tr("notify-a-download"));
        let _ = app
            .notification()
            .builder()
            .title(tr("notify-check-the-servers-key"))
            .body(body_text(&format!(
                "{name}\n{}",
                tr_args(
                    "notify-not-connected-before",
                    vec![("server", request.server.as_str().into())]
                )
            )))
            .extra("download_id", id)
            .extra("login", true)
            .show();
    }
}

/// Progress goes only to the windows on screen: Siler's own while it is shown, the tray
/// panel while it is open, and each progress window shown, with its own download alone. The
/// others catch up when they come back (`engine-resync`, `progress-shown`).
fn emit_progress(
    app: &AppHandle,
    ev: &Event,
    items: &[siler_core::ProgressItem],
    total_speed: u64,
) {
    let visible = app
        .try_state::<AppState>()
        .is_some_and(|s| s.ui_visible.load(Ordering::Relaxed));
    if visible {
        let _ = app.emit_to("main", "engine", ev);
    }
    if tray::panel::is_open() {
        let _ = app.emit_to(tray::panel::LABEL, "engine", ev);
    }
    for id in progress::shown() {
        let own = Event::Progress {
            items: items.iter().filter(|i| i.id == id).cloned().collect(),
            total_speed,
        };
        let _ = app.emit_to(progress::label(id).as_str(), "engine", &own);
    }
}

fn forward_engine_events(app: AppHandle, engine: Engine, activity: watch::Sender<usize>) {
    let mut rx = engine.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Event::Progress { items, total_speed } = &ev {
                        let n = items.len();
                        activity.send_if_modified(|v| std::mem::replace(v, n) != n);
                        emit_progress(&app, &ev, items, *total_speed);
                        continue;
                    }
                    progress::on_event(&app, &ev);
                    let settings = engine.settings();
                    match &ev {
                        Event::Completed { .. } => {
                            sound::event(&settings.sounds, sound::Sound::Complete);
                            power::check_all_done(&app);
                        }
                        Event::Failed { .. } => {
                            sound::event(&settings.sounds, sound::Sound::Failed);
                            power::check_all_done(&app);
                        }
                        Event::QueueDone {
                            queue_id,
                            name,
                            after_done,
                            completed,
                            failed,
                        } => {
                            tracing::info!(
                                "queue {name} done: {completed} finished, {failed} failed"
                            );
                            // The main queue "finishes" whenever the list empties; only a
                            // chosen action makes that worth a sound.
                            if *queue_id != MAIN_QUEUE
                                || *after_done != siler_core::AfterDone::Nothing
                            {
                                sound::event(&settings.sounds, sound::Sound::QueueDone);
                            }
                            power::schedule(
                                &app,
                                *after_done,
                                tr_args(
                                    "power-queue-finished",
                                    vec![("name", name.as_str().into())],
                                ),
                            );
                            power::check_all_done(&app);
                        }
                        _ => {}
                    }
                    if settings.notify_on_complete {
                        match &ev {
                            Event::Completed { id, filename, .. } => {
                                notify(&app, &tr("notify-download-complete"), filename, *id, false)
                            }
                            Event::Failed {
                                id,
                                filename,
                                needs_link: true,
                                ..
                            } => notify_expired(&app, *id, filename.as_deref()),
                            Event::Failed {
                                id,
                                filename,
                                error,
                                code,
                                ..
                            } => {
                                let name =
                                    filename.clone().unwrap_or_else(|| tr("notify-download"));
                                let error = code
                                    .as_ref()
                                    .map(|c| i18n::error_code(c, error))
                                    .unwrap_or_else(|| error.clone());
                                notify(
                                    &app,
                                    &tr("notify-download-failed"),
                                    &format!("{name}\n{error}"),
                                    *id,
                                    true,
                                )
                            }
                            _ => {}
                        }
                    }
                    if tools::on_engine_event(&app, &engine, &ev) {
                        continue;
                    }
                    if let Event::LoginRequired {
                        id,
                        filename,
                        request,
                    } = &ev
                    {
                        tauri::async_runtime::spawn(login_required(
                            app.clone(),
                            engine.clone(),
                            *id,
                            filename.clone(),
                            request.clone(),
                        ));
                        continue;
                    }
                    if let Event::HostKeyUnknown {
                        id,
                        filename,
                        request,
                    } = &ev
                    {
                        host_key_unknown(&app, *id, filename.as_deref(), request);
                        continue;
                    }
                    let _ = app.emit("engine", &ev);
                }
                Err(RecvError::Lagged(_)) => {
                    let _ = app.emit("engine-resync", ());
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
}

/// `kill`/Ctrl+C should checkpoint downloads just like quitting from the tray.
fn exit_on_signals(app: AppHandle) {
    use tokio::signal::unix::{SignalKind, signal};
    tauri::async_runtime::spawn(async move {
        let (Ok(mut term), Ok(mut int)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) else {
            return;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
        app.exit(0);
    });
}

const USAGE: &str = "\
Usage: siler [OPTIONS] [URL…]

  --background       start without showing the window (tray only)
  --silent           add the URLs without asking
  --queue[=NAME]     add the URLs to a queue (the main one) without starting them
  --start-queue[=NAME]
                     start the downloads waiting in a queue (the main one)
  --dir PATH         save the URLs in this folder
  --filename NAME    save the URL under this name (one URL only)
  --import FILE      add the downloads listed in a file (a list of links, a
                     metalink, Siler's JSON or IDM's .ef2); a .meta4 or
                     .metalink file can also be given on its own
  -h, --help         show this help
  -V, --version      show the version

When Siler is already running, the options go to it.
";

/// The command line, from the first instance or forwarded from a second one.
#[derive(Debug, Default, PartialEq)]
struct Args {
    background: bool,
    silent: bool,
    queue: bool,
    queue_name: Option<String>,
    start_queue: bool,
    start_queue_name: Option<String>,
    dir: Option<PathBuf>,
    filename: Option<String>,
    urls: Vec<String>,
    imports: Vec<PathBuf>,
    help: bool,
    version: bool,
}

/// Parses `argv` (program name first); a relative `--dir` is taken from `cwd`.
fn parse_args(argv: &[String], cwd: &Path) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = argv.iter().skip(1);
    while let Some(arg) = it.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| it.next().cloned())
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match flag {
            "--background" => a.background = true,
            "--silent" => a.silent = true,
            "--queue" => {
                a.queue = true;
                a.queue_name = inline.clone().filter(|v| !v.trim().is_empty());
            }
            "--start-queue" => {
                a.start_queue = true;
                a.start_queue_name = inline.clone().filter(|v| !v.trim().is_empty());
            }
            "--dir" => a.dir = Some(cwd.join(value("--dir")?)),
            "--filename" => a.filename = Some(value("--filename")?),
            "--import" => a.imports.push(cwd.join(value("--import")?)),
            "-h" | "--help" => a.help = true,
            "-V" | "--version" => a.version = true,
            s if ["http://", "https://", "ftp://", "ftps://", "sftp://"]
                .iter()
                .any(|p| s.starts_with(p)) =>
            {
                a.urls.push(s.into())
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if {
                let l = s.to_ascii_lowercase();
                l.ends_with(".meta4") || l.ends_with(".metalink")
            } =>
            {
                a.imports.push(cwd.join(s))
            }
            s => tracing::debug!("ignoring argument {s:?}"),
        }
    }
    if a.filename.is_some() && a.urls.len() != 1 {
        return Err("--filename needs exactly one URL".into());
    }
    Ok(a)
}

/// Acts on a command line forwarded from a second `siler` process.
fn forwarded_args(app: &AppHandle, argv: &[String], cwd: &str) {
    let args = match parse_args(argv, Path::new(cwd)) {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!("ignoring the command line {argv:?}: {e}");
            return;
        }
    };
    if let Err(e) = add_from_args(app, &args) {
        tracing::warn!("{e}");
        let _ = app
            .notification()
            .builder()
            .title("Siler")
            .body(body_text(&e))
            .show();
        return;
    }
    if args.urls.is_empty() && args.imports.is_empty() && !args.background && !args.start_queue {
        show_main(app);
    }
}

/// The queue called `name` (any case), or the main queue without a name.
fn queue_named(engine: &Engine, name: Option<&str>) -> Result<i64, String> {
    let Some(name) = name else {
        return Ok(MAIN_QUEUE);
    };
    engine
        .queues()
        .iter()
        .find(|q| q.name.trim().eq_ignore_ascii_case(name.trim()))
        .map(|q| q.id)
        .ok_or_else(|| format!("there's no queue called “{name}”"))
}

fn add_from_args(app: &AppHandle, args: &Args) -> Result<(), String> {
    let Some(state) = app.try_state::<AppState>() else {
        return Ok(());
    };
    let queue_id = queue_named(&state.engine, args.queue_name.as_deref())?;
    let start_queue = queue_named(&state.engine, args.start_queue_name.as_deref())?;
    if !args.urls.is_empty() {
        let items = args
            .urls
            .iter()
            .map(|url| BrowserItem {
                url: url.clone(),
                filename: args.filename.clone(),
                ..Default::default()
            })
            .collect();
        let opts = AddOptions {
            origin: Origin::CommandLine,
            silent: args.silent,
            dir: args.dir.clone(),
            later: args.queue,
            queue_id: args.queue_name.is_some().then_some(queue_id),
            keep_name: args.filename.is_some(),
        };
        let response = ipc_server::handle_add(app, items, &opts);
        if let siler_ipc::Response::Error { message } = response {
            tracing::warn!("could not add the downloads from the command line: {message}");
            show_main(app);
        }
    }
    for path in &args.imports {
        tools::import_file(app, path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if args.start_queue
        && let Err(e) = state.engine.start_queue(start_queue)
    {
        tracing::warn!("could not start the queue: {e}");
    }
    Ok(())
}

/// The downloads' own threads, apart from the ones the windows' commands run on, and a
/// little below normal priority: a busy download then can't make the windows wait.
fn engine_runtime() -> std::io::Result<&'static tokio::runtime::Runtime> {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    if let Some(rt) = RT.get() {
        return Ok(rt);
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("siler-engine")
        .on_thread_start(|| {
            #[cfg(target_os = "linux")]
            // SAFETY: plain syscalls on the calling thread; a failure only leaves its priority.
            unsafe {
                libc::setpriority(libc::PRIO_PROCESS as _, libc::gettid() as _, 5);
            }
        })
        .build()?;
    Ok(RT.get_or_init(|| rt))
}

fn open_engine(app: &tauri::App) -> Result<Engine, String> {
    let data_dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    // Known before the engine resumes anything, so a media download picked up at start can
    // be rebuilt.
    let ffmpeg = media::find_ffmpeg(app.handle());
    // The passwords of the proxies already in use are the only secrets needed before
    // anything runs; the others are read when something is about to use them.
    let proxy_passwords = tauri::async_runtime::block_on(async {
        let mut found = std::collections::HashMap::new();
        for id in Engine::peek_proxies_in_use(&data_dir).unwrap_or_default() {
            if let Some(password) = logins::proxy_password(&id).await {
                found.insert(id, password);
            }
        }
        found
    });
    engine_runtime()
        .map_err(|e| format!("Siler couldn't start its download threads: {e}"))?
        .block_on(async { Engine::open_with_passwords(&data_dir, proxy_passwords, ffmpeg) })
        .map_err(|e| {
            format!(
                "Siler couldn't open its database in {}:\n{e}",
                data_dir.display()
            )
        })
        .inspect(|_| tracing::info!("data in {}", data_dir.display()))
        .inspect_err(|e| tracing::error!("{e}"))
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    // For packagers (scripts/make-tarball.sh): the native messaging host manifest for a
    // browser family, with the host at the given path.
    if let [_, flag, family, host] = argv.as_slice()
        && flag == "--print-host-manifest"
    {
        match integration::host_manifest(family, std::path::Path::new(host)) {
            Some(json) => println!("{json}"),
            None => {
                eprintln!("siler: the family is firefox or chromium");
                std::process::exit(2);
            }
        }
        return;
    }
    if argv.iter().any(|a| a == "--install-integration") {
        // Used by scripts/install-dev.sh.
        let browsers = integration::install();
        let desktop = desktop::install();
        for (what, r) in [
            ("browser integration", browsers.map(|_| ())),
            ("desktop entry", desktop),
        ] {
            match r {
                Ok(()) => println!("installed the {what}"),
                Err(e) => {
                    eprintln!("could not install the {what}: {e}");
                    std::process::exit(1);
                }
            }
        }
        return;
    }

    let cwd = std::env::current_dir().unwrap_or_default();
    let args = match parse_args(&argv, &cwd) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("siler: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{USAGE}");
        return;
    }
    if args.version {
        println!("Siler {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    logging::init();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            forwarded_args(app, &argv, &cwd)
        }))
        .plugin(tauri_plugin_drag::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_window_state::Builder::new()
                // Never whether the window was showing: Siler decides that, and a start
                // with --background stays in the tray.
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::all()
                        & !tauri_plugin_window_state::StateFlags::VISIBLE,
                )
                .with_denylist(&["add", tray::panel::LABEL])
                .skip_initial_state("add")
                .skip_initial_state(tray::panel::LABEL)
                .build(),
        )
        .setup(move |app| {
            match open_engine(app) {
                Ok(engine) => {
                    i18n::init(&engine.settings().language);
                    let ffmpeg = engine.ffmpeg_status();
                    if ffmpeg.ok {
                        tracing::info!(
                            "media: using {}",
                            ffmpeg.path.as_deref().unwrap_or("FFmpeg")
                        );
                    } else {
                        tracing::warn!("media: FFmpeg is not usable: {:?}", ffmpeg.missing);
                    }
                    let browsers = links::Browsers::new();
                    engine.set_link_finder(Some(browsers.clone()));
                    app.manage(AppState {
                        engine: engine.clone(),
                        browsers,
                        pending: Mutex::new(Vec::new()),
                        next_pending: AtomicU64::new(1),
                        last_browser_contact: AtomicI64::new(0),
                        extension: Mutex::new(None),
                        awaiting_refresh: Default::default(),
                        ui_visible: AtomicBool::new(false),
                        tray_available: AtomicBool::new(false),
                        power: power::PowerState::default(),
                    });
                    if let Ok(dir) = app.path().resource_dir() {
                        integration::set_resource_dir(dir);
                    }
                    // A packaged install ships its own menu entry and icons.
                    if updates::install_kind() != updates::InstallKind::Packaged {
                        desktop::ensure();
                    }
                    updates::cleanup();
                    updates::spawn(app.handle().clone());
                    autostart::ensure();
                    integration::refresh_appimage();
                    setup_notifications(app.handle());
                    tauri::async_runtime::spawn(learn_body_markup());
                    let activity = inhibit::spawn(engine.clone());
                    forward_engine_events(app.handle().clone(), engine, activity);
                    ipc_server::start(app.handle().clone());
                    clipboard::spawn(app.handle().clone());
                    exit_on_signals(app.handle().clone());
                    skins::remember(app.handle());
                    let handle = app.handle().clone();
                    let has_tray = tauri::async_runtime::block_on(tray::spawn(
                        handle.clone(),
                        app.state::<AppState>().engine.clone(),
                    ));
                    app.state::<AppState>()
                        .tray_available
                        .store(has_tray, Ordering::Relaxed);
                    if has_tray {
                        tray::stack::start(handle.clone());
                    }
                    // Without a tray, a hidden window couldn't be brought back.
                    if !args.background || !has_tray {
                        show_main(app.handle());
                    }
                    if let Err(e) = add_from_args(app.handle(), &args) {
                        eprintln!("siler: {e}");
                        std::process::exit(2);
                    }
                }
                Err(message) => {
                    app.manage(StartupError(message));
                    show_main(app.handle());
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::Destroyed = event {
                progress::destroyed(window.label());
            }
            if window.label() != "main" {
                return;
            }
            match event {
                WindowEvent::CloseRequested { api, .. } => {
                    let app = window.app_handle();
                    let Some(state) = app.try_state::<AppState>() else {
                        return; // start-up error: just close
                    };
                    api.prevent_close();
                    if state.engine.settings().close_to_tray
                        && state.tray_available.load(Ordering::Relaxed)
                    {
                        let _ = window.hide();
                        set_ui_visible(app, false);
                    } else {
                        request_quit(app);
                    }
                }
                WindowEvent::Focused(true) => set_ui_visible(window.app_handle(), true),
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            tools::import_list,
            tools::export_list,
            tools::expand_batch,
            tools::parse_checksum,
            tools::accept_unverified,
            tools::verify_file,
            tools::file_digests,
            tools::set_checksum,
            tools::set_mirrors,
            tools::zip_list,
            tools::add_zip_entries,
            tools::quota_status,
            tools::ignore_quota,
            tools::test_command,
            tools::grab_projects,
            tools::save_grab_project,
            tools::delete_grab_project,
            tools::grab_start,
            tools::grab_cancel,
            tools::review_grab,
            tools::open_saved_site,
            commands::startup_error,
            commands::list_downloads,
            commands::probe_url,
            commands::probe_media,
            commands::name_status,
            commands::add_download,
            commands::add_media,
            commands::media_diagnostics,
            commands::pending_adds,
            commands::dismiss_pending,
            commands::pause,
            commands::resume,
            commands::remove,
            commands::remove_many,
            commands::pause_all,
            commands::resume_all,
            commands::start_now,
            commands::start_queue,
            commands::stop_queue,
            commands::move_in_queue,
            commands::restart,
            commands::redownload,
            commands::refresh_url,
            commands::await_refresh,
            commands::cancel_await_refresh,
            commands::set_connections,
            commands::edit_download,
            commands::set_speed_limit,
            commands::default_categories,
            commands::get_settings,
            commands::set_settings,
            commands::open_file,
            commands::show_in_folder,
            commands::open_url,
            commands::open_log_folder,
            commands::integration_status,
            commands::install_integration,
            commands::install_extension,
            commands::autostart_enabled,
            commands::set_autostart,
            commands::show_main_window,
            commands::close_tray_panel,
            commands::resize_tray_panel,
            commands::show_download,
            commands::set_global_speed_limit,
            commands::request_quit,
            commands::quit_app,
            commands::submit_login,
            commands::trust_host_key,
            commands::finish_download,
            commands::app_info,
            commands::ui_language,
            commands::chromium_extension,
            commands::open_chromium_extensions,
            commands::update_status,
            commands::check_updates_now,
            commands::install_update,
            commands::saved_logins,
            commands::forget_saved_login,
            commands::keyring_available,
            commands::proxy_status,
            commands::check_proxy,
            commands::set_proxy_password,
            commands::saved_proxy_passwords,
            commands::forget_proxy_password,
            commands::set_download_proxy,
            commands::list_queues,
            commands::create_queue,
            commands::update_queue,
            commands::delete_queue,
            commands::move_to_queue,
            commands::set_sync,
            commands::check_for_update,
            commands::power_caps,
            commands::power_pending,
            commands::power_cancel,
            commands::power_now,
            commands::get_when_done,
            commands::set_when_done,
            commands::test_sound,
            progress::get_download,
            progress::show_progress,
            progress::progress_to_tray,
            progress::progress_restore,
            progress::progress_restore_all,
            progress::progress_in_tray,
            progress::set_on_done,
            progress::remember_server_speed_limit,
            progress::server_speed_limit,
            progress::set_progress_details,
            progress::set_complete_dialog,
            progress::open_with,
            tray::panel::panel_mode,
            skins::list_skins,
            skins::import_skin,
            skins::export_skin,
            skins::remove_skin,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build the Siler app");

    app.run(|app, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app.try_state::<AppState>() {
                match engine_runtime() {
                    Ok(rt) => rt.block_on(state.engine.shutdown()),
                    Err(_) => tauri::async_runtime::block_on(state.engine.shutdown()),
                }
            }
            ipc_server::cleanup();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        let argv: Vec<String> = std::iter::once("siler")
            .chain(args.iter().copied())
            .map(String::from)
            .collect();
        parse_args(&argv, Path::new("/home/me"))
    }

    #[test]
    fn command_line() {
        let a = parse(&["--silent", "https://x/a.iso", "file:///etc", "--background"]).unwrap();
        assert!(a.silent && a.background && !a.queue);
        assert_eq!(a.urls, ["https://x/a.iso"]);

        let a = parse(&[
            "--queue",
            "--dir",
            "Films",
            "--filename=b.mkv",
            "http://x/b",
        ])
        .unwrap();
        assert!(a.queue);
        assert_eq!(a.dir, Some(PathBuf::from("/home/me/Films")));
        assert_eq!(a.filename.as_deref(), Some("b.mkv"));

        let a = parse(&["--dir=/mnt/media", "--start-queue"]).unwrap();
        assert_eq!(a.dir, Some(PathBuf::from("/mnt/media")));
        assert!(a.start_queue && a.urls.is_empty() && a.start_queue_name.is_none());

        // Only the `=` form names a queue, so `--queue URL` still means the main queue.
        let a = parse(&["--queue", "https://x/c", "--start-queue=Night"]).unwrap();
        assert!(a.queue && a.queue_name.is_none());
        assert_eq!(a.urls, ["https://x/c"]);
        assert_eq!(a.start_queue_name.as_deref(), Some("Night"));
        let a = parse(&["--queue=Night owls", "https://x/d"]).unwrap();
        assert_eq!(a.queue_name.as_deref(), Some("Night owls"));

        assert!(parse(&["-h"]).unwrap().help);
        assert!(parse(&["--version"]).unwrap().version);
        assert_eq!(parse(&["--dir"]).unwrap_err(), "--dir needs a value");
        assert_eq!(
            parse(&["--frobnicate"]).unwrap_err(),
            "unknown option --frobnicate"
        );
        assert_eq!(
            parse(&["--filename", "x", "http://a/1", "http://a/2"]).unwrap_err(),
            "--filename needs exactly one URL"
        );
        let a = parse(&["--import", "list.txt", "Ubuntu.META4", "/tmp/x.metalink"]).unwrap();
        assert_eq!(
            a.imports,
            [
                PathBuf::from("/home/me/list.txt"),
                PathBuf::from("/home/me/Ubuntu.META4"),
                PathBuf::from("/tmp/x.metalink")
            ]
        );
    }
}
