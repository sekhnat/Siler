use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

use crate::proxy::ProxySettings;
use crate::{Category, OnConflict};
use siler_media::select::{ContainerChoice, SubtitleMode};

pub const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0";

/// Which file types belong to a category, and where its files go.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CategoryRule {
    pub category: Category,
    /// Lower-case extensions without the leading dot, e.g. `mkv` or `tar.gz`.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Folder for this category; `<download_dir>/<Category>` when absent.
    #[serde(default)]
    pub folder: Option<PathBuf>,
}

impl CategoryRule {
    pub fn default_for(category: Category) -> Self {
        CategoryRule {
            category,
            extensions: category
                .default_extensions()
                .iter()
                .map(|s| s.to_string())
                .collect(),
            folder: None,
        }
    }
}

/// Different limits for one site: a server and its subdomains.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerLimit {
    pub host: String,
    /// Connections to it across all its downloads; 0 = the general limit.
    pub connections: u8,
    /// Bytes per second each new download from it starts with; 0 = none.
    #[serde(default)]
    pub speed_limit: u64,
    /// How many of its downloads run at once; 0 = the general limit.
    #[serde(default)]
    pub downloads: u8,
    /// Connections each new download from it gets; 0 = the general setting.
    #[serde(default)]
    pub per_download: u8,
    /// The proxy its downloads use: a saved proxy's id, or `direct`; none = the settings'.
    #[serde(default)]
    pub proxy: Option<String>,
}

impl ServerLimit {
    /// Nothing different from the general settings.
    fn is_empty(&self) -> bool {
        self.connections == 0
            && self.speed_limit == 0
            && self.downloads == 0
            && self.per_download == 0
            && self.proxy.is_none()
    }
}

/// A host name as server limits are kept: lowercase, no port, path or `www.`.
pub fn server_host(input: &str) -> String {
    let h = input.trim().to_ascii_lowercase();
    // Accept pasted URLs and `host:port`.
    let h = h.split("://").last().unwrap_or(&h);
    let h = h.split(['/', ':']).next().unwrap_or("").trim_matches('.');
    h.strip_prefix("www.").unwrap_or(h).to_string()
}

/// The most specific of `limits` that applies to `host` and sets what `pick` reads.
fn server_rule<'a, T: Copy + Default + PartialEq>(
    limits: &'a [ServerLimit],
    host: &str,
    pick: impl Fn(&ServerLimit) -> T,
) -> Option<&'a ServerLimit> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    limits
        .iter()
        .filter(|l| pick(l) != T::default())
        .filter(|l| {
            let h = l.host.as_str();
            host == h || host.ends_with(&format!(".{h}"))
        })
        .max_by_key(|l| l.host.len())
}

/// What the most specific of `limits` that applies to `host` sets for `pick`.
fn server_limit<T: Copy + Default + PartialEq>(
    limits: &[ServerLimit],
    host: &str,
    pick: impl Fn(&ServerLimit) -> T + Copy,
) -> Option<T> {
    server_rule(limits, host, pick).map(pick)
}

/// Which site a download from `url` counts against for downloads at once, and how many
/// may run: the site of the most specific rule that limits it, else its own server with
/// the general limit (`general`, 0 = none).
pub fn download_limit(limits: &[ServerLimit], general: u8, url: &str) -> (String, usize) {
    let host = server_host(url);
    match server_rule(limits, &host, |l| l.downloads) {
        Some(l) => (l.host.clone(), l.downloads as usize),
        None => (host, general as usize),
    }
}

/// The speed limit new downloads from `host` start with; 0 = none.
pub fn server_speed_limit(limits: &[ServerLimit], host: &str) -> u64 {
    server_limit(limits, host, |l| l.speed_limit).unwrap_or(0)
}

/// Sounds for download events. Each plays the desktop theme's sound unless a file is chosen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundSettings {
    pub enabled: bool,
    pub on_complete: bool,
    pub on_failed: bool,
    pub on_queue_done: bool,
    pub complete_file: Option<PathBuf>,
    pub failed_file: Option<PathBuf>,
    pub queue_done_file: Option<PathBuf>,
}

impl Default for SoundSettings {
    fn default() -> Self {
        SoundSettings {
            enabled: false,
            on_complete: true,
            on_failed: true,
            on_queue_done: true,
            complete_file: None,
            failed_file: None,
            queue_done_file: None,
        }
    }
}

pub fn default_categories() -> Vec<CategoryRule> {
    Category::ALL
        .into_iter()
        .map(CategoryRule::default_for)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub download_dir: PathBuf,
    /// Put files into `<download_dir>/<Category>/`.
    pub use_category_folders: bool,
    /// How many downloads run at once; the rest wait in the queue.
    pub max_concurrent: usize,
    /// Default number of connections per download (1–32).
    pub connections: u8,
    /// Global speed limit in bytes/s, 0 = unlimited.
    pub global_speed_limit: u64,
    pub max_retries: u32,
    /// Flush the partial file to disk before each progress checkpoint, so a power cut can't
    /// leave resume trusting data that never reached the disk ("Extra-safe resume").
    pub durable_checkpoints: bool,
    /// Segments are never split below this size.
    pub min_split_size: u64,
    pub resume_on_startup: bool,
    pub user_agent: String,
    /// Start browser-captured downloads immediately instead of showing the Add dialog.
    pub auto_start_browser_downloads: bool,
    pub notify_on_complete: bool,
    pub close_to_tray: bool,
    /// A left click on the tray icon opens the panel (otherwise Siler's window).
    pub tray_opens_panel: bool,
    /// A download the user starts gets its own progress window.
    pub progress_dialog: bool,
    /// A download whose progress window was shown gets a "Download complete" window.
    pub complete_dialog: bool,
    /// Ask before quitting while downloads are running.
    pub confirm_quit: bool,
    /// What to do when the target file already exists.
    pub on_conflict: OnConflict,
    pub categories: Vec<CategoryRule>,
    /// Connections to one server across all its downloads; 0 = no limit.
    pub max_connections_per_server: u8,
    /// Downloads from one server running at once; 0 = no limit.
    pub max_downloads_per_server: u8,
    /// HTTP/2 connections a ranged https download's streams share per server (0–16);
    /// 0 = HTTP/1.1 only, one connection per stream.
    pub http2_connections_per_server: u8,
    pub server_limits: Vec<ServerLimit>,
    pub proxy: ProxySettings,
    /// Keep the computer from sleeping while downloads run.
    pub prevent_sleep: bool,
    /// Offer links to downloadable files when they are copied.
    pub clipboard_monitor: bool,
    pub sounds: SoundSettings,
    /// Segments fetched at once for one media download (1–16).
    pub media_segment_concurrency: u8,
    /// The highest video height to pick by default (0 = no limit).
    pub preferred_max_height: u32,
    /// Preferred audio and subtitle languages (for example `en`); empty for none.
    pub preferred_audio_language: String,
    pub preferred_subtitle_language: String,
    /// The container media downloads use unless the picker says otherwise.
    pub default_media_container: ContainerChoice,
    /// What happens to subtitles by default.
    pub default_subtitle_mode: SubtitleMode,
    /// Let media downloads use private and loopback addresses (for example a home media server).
    pub allow_private_media_addresses: bool,
    /// At most so many megabytes every so many hours.
    pub quota: crate::quota::QuotaSettings,
    /// A command run after each download finishes.
    pub after_download: AfterDownload,
    /// A download that turns out to be a metalink is replaced by the files it lists.
    pub open_metalinks: bool,
    /// When a link expires, get a fresh one: from the address it came from, or by the browser
    /// looking at its page in a background tab.
    pub auto_refresh_links: bool,
    /// Ask GitHub once a day whether a newer Siler is out.
    pub check_updates: bool,
    /// A version the user chose to skip (not announced again).
    pub skipped_version: String,
    /// How the download list looks: kept by the app, not used by the engine.
    pub ui: UiSettings,
    /// The interface's language (`de`, `pt-BR`, …); empty for the system's.
    pub language: String,
}

/// The list's view, columns, order and toolbar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    /// `cards` or `details`.
    pub view: String,
    /// The Details view's columns, in order.
    pub columns: Vec<ColumnSetting>,
    /// What the list is sorted by (`added`, `name`, `size`, …).
    pub sort: String,
    /// The order is reversed from the sort's natural one.
    pub sort_reverse: bool,
    /// The toolbar's buttons, in order.
    pub toolbar: Vec<String>,
    /// The skin's id.
    pub skin: String,
    /// `mixed`, `icons` or `text`; empty for what the skin says.
    pub toolbar_style: String,
    /// Progress windows show each connection.
    pub progress_details: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnSetting {
    pub id: String,
    /// In pixels.
    pub width: u32,
}

/// Toolbar buttons, in their default order.
pub const DEFAULT_TOOLBAR: &[&str] = &[
    "queue",
    "resume_all",
    "pause_all",
    "when_done",
    "sort",
    "view",
    "more",
];

impl Default for UiSettings {
    fn default() -> Self {
        let col = |id: &str, width| ColumnSetting {
            id: id.into(),
            width,
        };
        UiSettings {
            view: "cards".into(),
            columns: vec![
                col("name", 220),
                col("size", 80),
                col("progress", 130),
                col("speed", 90),
                col("eta", 80),
                col("status", 110),
                col("added", 140),
            ],
            sort: "added".into(),
            sort_reverse: false,
            toolbar: DEFAULT_TOOLBAR.iter().map(|s| s.to_string()).collect(),
            skin: "siler".into(),
            toolbar_style: String::new(),
            progress_details: true,
        }
    }
}

impl UiSettings {
    fn normalized(mut self) -> Self {
        if !matches!(self.view.as_str(), "cards" | "details") {
            self.view = "cards".into();
        }
        let mut seen = HashSet::new();
        self.columns
            .retain(|c| !c.id.is_empty() && c.id.len() <= 32 && seen.insert(c.id.clone()));
        self.columns.truncate(24);
        for c in &mut self.columns {
            c.width = c.width.clamp(40, 1200);
        }
        // The name is always shown, first.
        if let Some(i) = self.columns.iter().position(|c| c.id == "name") {
            let name = self.columns.remove(i);
            self.columns.insert(0, name);
        } else {
            self.columns.insert(
                0,
                ColumnSetting {
                    id: "name".into(),
                    width: 220,
                },
            );
        }
        let mut seen = HashSet::new();
        self.toolbar
            .retain(|t| !t.is_empty() && t.len() <= 32 && seen.insert(t.clone()));
        self.toolbar.truncate(24);
        if self.skin.is_empty() || self.skin.len() > 64 {
            self.skin = "siler".into();
        }
        if !matches!(self.toolbar_style.as_str(), "mixed" | "icons" | "text") {
            self.toolbar_style.clear();
        }
        if self.sort.is_empty() || self.sort.len() > 32 {
            self.sort = "added".into();
        }
        self
    }
}

/// A command run after a download finishes, for example to scan, unpack or move the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AfterDownload {
    pub enabled: bool,
    /// The program and its arguments, split like a shell would (quotes and backslashes) but
    /// never run by one. `{path}`, `{dir}`, `{name}`, `{url}` and `{size}` are filled in.
    pub command: String,
    /// Only for these categories; empty = every download.
    pub categories: Vec<Category>,
    /// Notify when the command fails (exits with something other than 0).
    pub notify_on_failure: bool,
}

impl Default for AfterDownload {
    fn default() -> Self {
        AfterDownload {
            enabled: false,
            command: String::new(),
            categories: Vec::new(),
            notify_on_failure: true,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        let download_dir = dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| PathBuf::from("."));
        Settings {
            download_dir,
            use_category_folders: true,
            max_concurrent: 3,
            connections: 8,
            global_speed_limit: 0,
            max_retries: 10,
            durable_checkpoints: false,
            min_split_size: 1024 * 1024,
            resume_on_startup: true,
            user_agent: DEFAULT_USER_AGENT.to_string(),
            auto_start_browser_downloads: false,
            notify_on_complete: true,
            close_to_tray: true,
            tray_opens_panel: true,
            progress_dialog: true,
            complete_dialog: true,
            confirm_quit: true,
            on_conflict: OnConflict::Ask,
            categories: default_categories(),
            max_connections_per_server: 16,
            max_downloads_per_server: 0,
            http2_connections_per_server: 0,
            server_limits: Vec::new(),
            proxy: ProxySettings::default(),
            prevent_sleep: true,
            clipboard_monitor: false,
            sounds: SoundSettings::default(),
            media_segment_concurrency: 4,
            preferred_max_height: 0,
            preferred_audio_language: String::new(),
            preferred_subtitle_language: String::new(),
            default_media_container: ContainerChoice::Auto,
            default_subtitle_mode: SubtitleMode::Embed,
            allow_private_media_addresses: false,
            quota: crate::quota::QuotaSettings::default(),
            after_download: AfterDownload::default(),
            open_metalinks: true,
            auto_refresh_links: true,
            check_updates: true,
            skipped_version: String::new(),
            ui: UiSettings::default(),
            language: String::new(),
        }
    }
}

impl Settings {
    fn rule(&self, c: Category) -> Option<&CategoryRule> {
        self.categories.iter().find(|r| r.category == c)
    }

    pub fn category_dir(&self, c: Category) -> PathBuf {
        if let Some(folder) = self.rule(c).and_then(|r| r.folder.as_ref()) {
            return if folder.is_absolute() {
                folder.clone()
            } else {
                self.download_dir.join(folder)
            };
        }
        if self.use_category_folders {
            self.download_dir.join(c.folder_name())
        } else {
            self.download_dir.clone()
        }
    }

    /// The category of a file name according to the user's extension lists.
    pub fn category_for(&self, filename: &str) -> Category {
        Category::classify(filename, |c| {
            self.rule(c)
                .map(|r| r.extensions.clone())
                .unwrap_or_default()
        })
    }

    /// The connection limit for a server (host name without port); 0 = no limit.
    /// The most specific matching exception wins.
    pub fn connection_limit(&self, host: &str) -> usize {
        server_limit(&self.server_limits, host, |l| l.connections)
            .unwrap_or(self.max_connections_per_server) as usize
    }

    /// How many connections a new download from `url` gets, unless it is told otherwise.
    pub fn connections_for(&self, url: &str) -> u8 {
        server_limit(&self.server_limits, &server_host(url), |l| l.per_download)
            .unwrap_or(self.connections)
            .clamp(1, 32)
    }

    /// The proxy chosen for downloads from `host` (most specific site rule that has one):
    /// a saved proxy's id or `direct`; none when the settings' own way applies.
    pub fn server_proxy(&self, host: &str) -> Option<&str> {
        let host = server_host(host);
        self.server_limits
            .iter()
            .filter(|l| l.proxy.is_some())
            .filter(|l| host == l.host || host.ends_with(&format!(".{}", l.host)))
            .max_by_key(|l| l.host.len())
            .and_then(|l| l.proxy.as_deref())
    }

    /// Remembers (or, with 0, forgets) the speed limit for downloads from `host`.
    pub fn remember_speed_limit(&mut self, host: &str, bytes_per_sec: u64) {
        let host = server_host(host);
        if host.is_empty() {
            return;
        }
        match self.server_limits.iter_mut().find(|l| l.host == host) {
            Some(l) => l.speed_limit = bytes_per_sec,
            None if bytes_per_sec > 0 => self.server_limits.push(ServerLimit {
                host,
                connections: 0,
                speed_limit: bytes_per_sec,
                downloads: 0,
                per_download: 0,
                proxy: None,
            }),
            None => {}
        }
        self.server_limits.retain(|l| !l.is_empty());
    }

    /// A conflict policy for downloads added without a dialog, where nobody can be asked.
    pub fn unattended_conflict(&self) -> OnConflict {
        match self.on_conflict {
            OnConflict::Ask => OnConflict::Rename,
            p => p,
        }
    }

    pub(crate) fn normalized(mut self) -> Self {
        self.media_segment_concurrency = self.media_segment_concurrency.clamp(1, 16);
        self.ui = std::mem::take(&mut self.ui).normalized();
        self.preferred_audio_language = self.preferred_audio_language.trim().to_string();
        self.preferred_subtitle_language = self.preferred_subtitle_language.trim().to_string();
        self.max_concurrent = self.max_concurrent.clamp(1, 20);
        self.quota = self.quota.normalized();
        self.after_download.command = self.after_download.command.trim().to_string();
        self.connections = self.connections.clamp(1, 32);
        self.min_split_size = self.min_split_size.max(16 * 1024);
        self.max_connections_per_server = self.max_connections_per_server.min(128);
        self.max_downloads_per_server = self.max_downloads_per_server.min(20);
        self.http2_connections_per_server = self
            .http2_connections_per_server
            .min(crate::net::MAX_H2_SLOTS);
        self.proxy.normalize();
        let mut hosts = HashSet::new();
        let proxy = &self.proxy;
        self.server_limits = std::mem::take(&mut self.server_limits)
            .into_iter()
            .filter_map(|mut l| {
                l.proxy = l
                    .proxy
                    .take()
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty() && !proxy.is_gone(p));
                l.host = server_host(&l.host);
                l.connections = l.connections.min(128);
                l.downloads = l.downloads.min(20);
                l.per_download = l.per_download.min(32);
                (!l.host.is_empty() && !l.is_empty() && hosts.insert(l.host.clone())).then_some(l)
            })
            .collect();
        if self.user_agent.trim().is_empty() {
            self.user_agent = DEFAULT_USER_AGENT.to_string();
        }

        // One rule per category, in the canonical order; an extension belongs to the first
        // category that lists it.
        let mut seen = HashSet::new();
        self.categories = Category::ALL
            .into_iter()
            .map(|c| {
                let mut rule = self
                    .rule(c)
                    .cloned()
                    .unwrap_or_else(|| CategoryRule::default_for(c));
                rule.extensions = rule
                    .extensions
                    .iter()
                    .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                    .filter(|e| !e.is_empty() && c != Category::Other && seen.insert(e.clone()))
                    .collect();
                rule.folder = rule.folder.filter(|f| !f.as_os_str().is_empty());
                rule
            })
            .collect();
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_category_rules() {
        let mut s = Settings {
            download_dir: PathBuf::from("/dl"),
            ..Default::default()
        };
        let video = s
            .categories
            .iter_mut()
            .find(|r| r.category == Category::Video)
            .unwrap();
        video.extensions.push(".ISO".into());
        video.folder = Some(PathBuf::from("/media/films"));
        let s = s.normalized();
        // The first category listing an extension wins.
        assert_eq!(s.category_for("disc.iso"), Category::Video);
        assert!(
            !s.rule(Category::Programs)
                .unwrap()
                .extensions
                .contains(&"iso".to_string())
        );
        assert_eq!(
            s.category_dir(Category::Video),
            PathBuf::from("/media/films")
        );
        assert_eq!(s.category_dir(Category::Music), PathBuf::from("/dl/Music"));
        assert_eq!(s.category_for("a.tar.gz"), Category::Compressed);
        assert_eq!(s.category_for("README"), Category::Other);
    }

    #[test]
    fn remembered_speed_limits() {
        let mut s = Settings {
            max_connections_per_server: 12,
            server_limits: vec![ServerLimit {
                host: "example.com".into(),
                connections: 4,
                speed_limit: 0,
                ..Default::default()
            }],
            ..Default::default()
        };
        s.remember_speed_limit("https://www.Example.com/file.iso", 50_000);
        s.remember_speed_limit("cdn.other.org:8443", 10_000);
        let s = s.normalized();
        assert_eq!(s.server_limits.len(), 2);
        assert_eq!(
            server_speed_limit(&s.server_limits, "dl.example.com"),
            50_000
        );
        assert_eq!(
            server_speed_limit(&s.server_limits, "cdn.other.org"),
            10_000
        );
        assert_eq!(server_speed_limit(&s.server_limits, "other.org"), 0);
        // A speed-only entry leaves the connections to the general limit.
        assert_eq!(s.connection_limit("cdn.other.org"), 12);
        assert_eq!(s.connection_limit("example.com"), 4);
        let mut s = s;
        s.remember_speed_limit("cdn.other.org", 0);
        assert_eq!(s.server_limits.len(), 1);
    }

    #[test]
    fn per_server_limits() {
        let s = Settings {
            max_connections_per_server: 12,
            server_limits: vec![
                ServerLimit {
                    host: "https://www.Example.com/x".into(),
                    connections: 4,
                    speed_limit: 0,
                    ..Default::default()
                },
                ServerLimit {
                    host: "cdn.example.com:8443".into(),
                    connections: 2,
                    speed_limit: 0,
                    ..Default::default()
                },
                ServerLimit {
                    host: "  ".into(),
                    connections: 9,
                    speed_limit: 0,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
        .normalized();
        assert_eq!(s.server_limits.len(), 2);
        assert_eq!(s.server_limits[0].host, "example.com");
        assert_eq!(s.connection_limit("example.com"), 4);
        assert_eq!(s.connection_limit("dl.example.com"), 4);
        assert_eq!(s.connection_limit("a.cdn.example.com"), 2);
        assert_eq!(s.connection_limit("notexample.com"), 12);
        assert_eq!(server_speed_limit(&s.server_limits, "example.com"), 0);
        assert_eq!(
            Settings {
                max_connections_per_server: 0,
                ..Default::default()
            }
            .connection_limit("x"),
            0
        );
    }

    #[test]
    fn old_settings_get_default_categories() {
        let s: Settings = serde_json::from_str(r#"{"connections": 4}"#).unwrap();
        let s = s.normalized();
        assert_eq!(s.categories.len(), Category::ALL.len());
        assert_eq!(s.category_for("x.mkv"), Category::Video);
        assert_eq!(s.on_conflict, OnConflict::Ask);
    }

    #[test]
    fn site_rules_for_downloads_at_once_and_connections_each() {
        let s = Settings {
            connections: 8,
            max_downloads_per_server: 3,
            server_limits: vec![
                ServerLimit {
                    host: "example.com".into(),
                    downloads: 1,
                    per_download: 2,
                    ..Default::default()
                },
                ServerLimit {
                    host: "fast.example.com".into(),
                    per_download: 16,
                    ..Default::default()
                },
                ServerLimit {
                    host: "huge.org".into(),
                    downloads: 99,
                    per_download: 99,
                    ..Default::default()
                },
                // Nothing set: dropped.
                ServerLimit {
                    host: "nothing.net".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
        .normalized();
        assert_eq!(s.server_limits.len(), 3);
        let at_once = |url| download_limit(&s.server_limits, s.max_downloads_per_server, url);
        // Subdomains share their site's limit, counted under the site's name.
        assert_eq!(
            at_once("https://a.example.com/x"),
            ("example.com".into(), 1)
        );
        assert_eq!(
            at_once("http://www.Example.com:8080/y"),
            ("example.com".into(), 1)
        );
        // fast.example.com sets no downloads limit of its own: example.com's applies.
        assert_eq!(
            at_once("https://fast.example.com/z"),
            ("example.com".into(), 1)
        );
        assert_eq!(at_once("https://other.net/f"), ("other.net".into(), 3));
        assert_eq!(
            at_once("https://huge.org/f"),
            ("huge.org".into(), 20),
            "clamped"
        );
        assert_eq!(s.connections_for("https://dl.example.com/x"), 2);
        assert_eq!(s.connections_for("https://fast.example.com/x"), 16);
        assert_eq!(s.connections_for("https://huge.org/x"), 32, "clamped");
        assert_eq!(s.connections_for("https://other.net/x"), 8);
        // Speed and connection limits leave the new fields to the general settings.
        assert_eq!(
            s.connection_limit("example.com"),
            s.max_connections_per_server as usize
        );
    }

    #[test]
    fn site_rules_saved_before_the_new_fields_still_load() {
        let s: Settings =
            serde_json::from_str(r#"{"server_limits":[{"host":"example.com","connections":4}]}"#)
                .unwrap();
        let rule = &s.server_limits[0];
        assert_eq!(
            (rule.connections, rule.downloads, rule.per_download),
            (4, 0, 0)
        );
        assert_eq!(s.max_downloads_per_server, 0);
    }

    #[test]
    fn settings_saved_before_saved_proxies_still_load() {
        let s: Settings = serde_json::from_str(
            r#"{"proxy":{"mode":"manual","scheme":"socks5","host":"p.lan","port":1080,"username":"me"},
                "server_limits":[{"host":"example.com","connections":4}]}"#,
        )
        .unwrap();
        assert_eq!(s.server_limits[0].proxy, None);
        let s = s.normalized();
        assert_eq!(s.proxy.proxies.len(), 1);
        assert_eq!(s.proxy.proxies[0].id, "proxy");
        assert_eq!(s.proxy.manual, "proxy");
        assert_eq!(s.proxy.host, "p.lan");
        // And saved again, an older Siler reads the same manual proxy.
        let again: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(again.normalized(), s);
    }

    #[test]
    fn a_site_picks_its_proxy_and_the_most_specific_rule_wins() {
        let mut s = Settings::default();
        s.proxy.proxies = vec![
            crate::proxy::SavedProxy {
                id: "a".into(),
                host: "a.lan".into(),
                ..Default::default()
            },
            crate::proxy::SavedProxy {
                id: "b".into(),
                host: "b.lan".into(),
                ..Default::default()
            },
        ];
        s.server_limits = vec![
            ServerLimit {
                host: "example.com".into(),
                proxy: Some("a".into()),
                ..Default::default()
            },
            ServerLimit {
                host: "cdn.example.com".into(),
                proxy: Some(crate::proxy::PICK_DIRECT.into()),
                ..Default::default()
            },
            // Limits only: no say about the proxy.
            ServerLimit {
                host: "files.example.com".into(),
                connections: 2,
                ..Default::default()
            },
            ServerLimit {
                host: "gone.example".into(),
                proxy: Some("removed".into()),
                ..Default::default()
            },
        ];
        let s = s.normalized();
        // A rule that only named a proxy that doesn't exist says nothing and goes.
        assert_eq!(s.server_limits.len(), 3);
        assert_eq!(s.server_proxy("https://example.com/x"), Some("a"));
        assert_eq!(s.server_proxy("https://files.example.com/x"), Some("a"));
        assert_eq!(s.server_proxy("https://cdn.example.com/x"), Some("direct"));
        assert_eq!(s.server_proxy("https://other.org/x"), None);
        assert_eq!(s.server_proxy("https://notexample.com/x"), None);
    }
}
