use log::{Level, LevelFilter, Log, Metadata, Record};
use reqwest::Client;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use thiserror::Error;
use url::Url;
use uuid::Uuid;

const CONFIG_FILE: &str = "config.json";
const TASKS_FILE: &str = "tasks.json";
const DOWNLOAD_HISTORY_FILE: &str = "download-starts.json";
const DOWNLOAD_WINDOW_MS: u64 = 60 * 60 * 1000;
const PLUGIN_SCHEMA_VERSION: u32 = 2;
const COOKIE_DIRECTORY: &str = "cookies";
const LOG_DIRECTORY: &str = "logs";
const LOG_FILE: &str = "favfetch.log";
const WEBVIEW_DIRECTORY: &str = "webviews";
const AUTH_LABEL_PREFIX: &str = "auth-";
const BILIBILI_LOGIN_URL: &str = "https://space.bilibili.com/";
const BILIBILI_URL_HINT: &str = "https://space.bilibili.com/<uid>/favlist?fid=<folder_id>";

fn default_auto_download() -> bool {
    true
}

fn default_log_level() -> String {
    "info".into()
}

fn default_sync_on_start() -> bool {
    false
}

fn default_api_rate_limit_ms() -> u64 {
    1000
}

fn default_download_rate_limit_kbps() -> u64 {
    0
}

#[derive(Debug, Error)]
enum AppError {
    #[error("{0}")]
    Message(String),
    #[error("Download canceled")]
    Canceled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub language: String,
    pub download_dir: String,
    pub interval_minutes: u64,
    pub proxy: String,
    pub yt_dlp_path: String,
    #[serde(default = "default_auto_download")]
    pub auto_download: bool,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_sync_on_start")]
    pub sync_on_start: bool,
    #[serde(default = "default_api_rate_limit_ms")]
    pub api_rate_limit_ms: u64,
    #[serde(default = "default_download_rate_limit_kbps")]
    pub download_rate_limit_kbps: u64,
    pub site_download_limits: BTreeMap<String, SiteDownloadLimits>,
    pub enabled_plugins: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let download_dir = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("downloads")
            .to_string_lossy()
            .to_string();
        Self {
            language: "zh-CN".into(),
            download_dir,
            interval_minutes: 30,
            proxy: String::new(),
            yt_dlp_path: "yt-dlp".into(),
            auto_download: true,
            log_level: default_log_level(),
            sync_on_start: default_sync_on_start(),
            api_rate_limit_ms: default_api_rate_limit_ms(),
            download_rate_limit_kbps: default_download_rate_limit_kbps(),
            site_download_limits: BTreeMap::new(),
            enabled_plugins: vec!["youtube".into()],
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SiteDownloadLimits {
    pub concurrent: u32,
    pub per_hour: u32,
}

impl Default for SiteDownloadLimits {
    fn default() -> Self {
        Self {
            concurrent: 1,
            per_hour: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginSource {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub adapter: String,
    pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginInfo {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub site: String,
    pub description: String,
    pub enabled: bool,
    pub proxy: bool,
    pub login_url: String,
    pub sources: Vec<PluginSource>,
    pub builtin: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CookieStatus {
    pub saved: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VideoItem {
    pub id: String,
    pub title: String,
    pub url: String,
    pub plugin_id: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub source_id: String,
    #[serde(default)]
    pub source_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Queued,
    Downloading,
    Completed,
    Failed,
    Canceled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadTask {
    pub id: String,
    pub video: VideoItem,
    pub status: TaskStatus,
    pub error: Option<String>,
    #[serde(default)]
    pub force_overwrite: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncResult {
    pub plugin_id: String,
    pub source_id: String,
    pub source_name: String,
    pub items: Vec<VideoItem>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyncStatus {
    pub active: bool,
    pub next_sync_at: Option<u64>,
}

pub struct AppState {
    pub config: Mutex<AppConfig>,
    pub plugins: Mutex<Vec<PluginInfo>>,
    pub tasks: Mutex<Vec<DownloadTask>>,
    download_signal: Sender<DownloadSignal>,
    pub sync_schedule_active: AtomicBool,
    pub next_sync_at: Mutex<Option<SystemTime>>,
    pub cancel_requested: Mutex<HashSet<String>>,
    pub app_data_dir: PathBuf,
    logger: FileLogger,
}

#[derive(Clone)]
struct FileLogger {
    inner: Arc<FileLoggerInner>,
}

struct FileLoggerInner {
    file: Mutex<File>,
    level: AtomicU8,
}

fn log_level_rank(level: Level) -> u8 {
    match level {
        Level::Error => 1,
        Level::Warn => 2,
        Level::Info => 3,
        Level::Debug => 4,
        Level::Trace => 5,
    }
}

fn log_filter_rank(level: LevelFilter) -> u8 {
    match level {
        LevelFilter::Off => 0,
        LevelFilter::Error => 1,
        LevelFilter::Warn => 2,
        LevelFilter::Info => 3,
        LevelFilter::Debug => 4,
        LevelFilter::Trace => 5,
    }
}

fn parse_log_level(value: &str) -> Result<LevelFilter, AppError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "error" => Ok(LevelFilter::Error),
        "warn" | "warning" => Ok(LevelFilter::Warn),
        "info" => Ok(LevelFilter::Info),
        "debug" => Ok(LevelFilter::Debug),
        "trace" => Ok(LevelFilter::Trace),
        "off" => Ok(LevelFilter::Off),
        _ => Err(AppError::Message(
            "Log level must be error, warn, info, debug, trace, or off".into(),
        )),
    }
}

impl FileLogger {
    fn new(app_data_dir: &Path, level: LevelFilter) -> Result<Self, AppError> {
        let directory = app_data_dir.join(LOG_DIRECTORY);
        fs::create_dir_all(&directory)?;
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(directory.join(LOG_FILE))?;
        Ok(Self {
            inner: Arc::new(FileLoggerInner {
                file: Mutex::new(file),
                level: AtomicU8::new(log_filter_rank(level)),
            }),
        })
    }

    fn set_level(&self, level: LevelFilter) {
        self.inner
            .level
            .store(log_filter_rank(level), Ordering::Relaxed);
        log::set_max_level(level);
    }
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        log_level_rank(metadata.level()) <= self.inner.level.load(Ordering::Relaxed)
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default();
        if let Ok(mut file) = self.inner.file.lock() {
            let _ = writeln!(
                file,
                "[{}][{}][{}] {}",
                timestamp,
                record.level(),
                record.target(),
                record.args()
            );
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.inner.file.lock() {
            let _ = file.flush();
        }
    }
}

#[derive(Clone, Debug)]
struct CookieRecord {
    domain: String,
    include_subdomains: bool,
    path: String,
    secure: bool,
    expires: i64,
    name: String,
    value: String,
}

#[derive(Debug, Deserialize)]
struct BilibiliApi<T> {
    code: i64,
    #[serde(default)]
    message: String,
    data: Option<T>,
}

#[derive(Debug, Deserialize)]
struct BilibiliNavData {
    #[serde(rename = "isLogin")]
    is_login: bool,
    mid: u64,
}

#[derive(Debug, Deserialize)]
struct BilibiliFolderList {
    #[serde(default)]
    list: Vec<BilibiliFolder>,
}

#[derive(Clone, Debug, Deserialize)]
struct BilibiliFolder {
    id: u64,
    #[serde(default)]
    title: String,
}

fn builtin_plugins(config: &AppConfig) -> Vec<PluginInfo> {
    vec![
        PluginInfo {
            schema_version: PLUGIN_SCHEMA_VERSION,
            id: "youtube".into(),
            name: "YouTube".into(),
            site: "youtube.com".into(),
            description: "Sync videos in your YouTube Likes playlist".into(),
            enabled: config.enabled_plugins.iter().any(|x| x == "youtube"),
            proxy: true,
            login_url: "https://www.youtube.com/".into(),
            sources: vec![PluginSource {
                id: "youtube-likes".into(),
                name: "Liked videos".into(),
                enabled: true,
                adapter: "yt-dlp".into(),
                url: "https://www.youtube.com/playlist?list=LL".into(),
            }],
            builtin: true,
        },
        PluginInfo {
            schema_version: PLUGIN_SCHEMA_VERSION,
            id: "bilibili".into(),
            name: "Bilibili".into(),
            site: "bilibili.com".into(),
            description: "Sync videos from your Bilibili favorites".into(),
            enabled: config.enabled_plugins.iter().any(|x| x == "bilibili"),
            proxy: true,
            login_url: BILIBILI_LOGIN_URL.into(),
            sources: Vec::new(),
            builtin: true,
        },
    ]
}

fn load_custom_plugins(dir: &Path, config: &AppConfig) -> Vec<PluginInfo> {
    let plugin_dir = dir.join("plugins");
    let mut result = Vec::new();
    let entries = match fs::read_dir(plugin_dir) {
        Ok(entries) => entries,
        Err(_) => return result,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
            continue;
        };
        if value.get("schema_version").and_then(|x| x.as_u64())
            != Some(PLUGIN_SCHEMA_VERSION as u64)
        {
            continue;
        }
        let Ok(mut plugin) = serde_json::from_value::<PluginInfo>(value) else {
            continue;
        };
        plugin.builtin = false;
        plugin.enabled = config.enabled_plugins.iter().any(|x| x == &plugin.id);
        if validate_plugin(&plugin).is_ok() {
            result.push(plugin);
        }
    }
    result
}

fn config_path(state: &AppState) -> PathBuf {
    state.app_data_dir.join(CONFIG_FILE)
}

fn save_config(state: &AppState, config: &AppConfig) -> Result<(), AppError> {
    fs::create_dir_all(&state.app_data_dir)?;
    write_atomically(&config_path(state), serde_json::to_vec_pretty(config)?)?;
    Ok(())
}

fn write_atomically(path: &Path, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let result = fs::write(&temporary, contents).and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn validate_config(config: &AppConfig) -> Result<(), AppError> {
    if config.download_dir.trim().is_empty() {
        return Err(AppError::Message(
            "Download directory cannot be empty".into(),
        ));
    }
    if config.interval_minutes == 0 {
        return Err(AppError::Message(
            "Sync interval must be at least one minute".into(),
        ));
    }
    if config.api_rate_limit_ms > 3_600_000 {
        return Err(AppError::Message(
            "API rate limit cannot exceed 3600000 milliseconds".into(),
        ));
    }
    if config.yt_dlp_path.trim().is_empty() {
        return Err(AppError::Message("yt-dlp command cannot be empty".into()));
    }
    for (site, limits) in &config.site_download_limits {
        if site.is_empty() || site != &normalize_site(site) || limits.concurrent == 0 {
            return Err(AppError::Message(format!(
                "Invalid download settings for {site}: use a normalized site domain and at least one parallel download"
            )));
        }
    }
    validate_proxy(&config.proxy)?;
    parse_log_level(&config.log_level)?;
    Ok(())
}

fn sanitize_path_segment(value: &str, fallback: &str) -> String {
    let mut result: String = value
        .trim()
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    while result.ends_with('.') || result.ends_with(' ') {
        result.pop();
    }
    if result.is_empty() {
        result = fallback.into();
    }
    if [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ]
    .iter()
    .any(|reserved| result.eq_ignore_ascii_case(reserved))
    {
        result.insert(0, '_');
    }
    result.chars().take(120).collect()
}

fn source_directory(
    download_dir: &Path,
    plugin_id: &str,
    site: &str,
    source_id: &str,
    source_name: &str,
) -> PathBuf {
    let site_segment = sanitize_path_segment(site, plugin_id);
    let source_key = if source_id.trim().is_empty() {
        "unknown-source"
    } else {
        source_id
    };
    let collection_label = if source_name.trim().is_empty() {
        source_key
    } else {
        source_name
    };
    let collection_segment = sanitize_path_segment(
        &format!("{} [{}]", collection_label, source_key),
        source_key,
    );
    download_dir.join(site_segment).join(collection_segment)
}

fn source_directory_for_source(
    download_dir: &Path,
    plugin: &PluginInfo,
    source: &PluginSource,
) -> PathBuf {
    source_directory(
        download_dir,
        &plugin.id,
        &plugin.site,
        &source.id,
        &source.name,
    )
}

fn source_directory_for_task(download_dir: &Path, task: &DownloadTask) -> PathBuf {
    source_directory(
        download_dir,
        &task.video.plugin_id,
        &task.video.site,
        &task.video.source_id,
        &task.video.source_name,
    )
}

fn is_placeholder_title(title: &str, video_id: &str) -> bool {
    is_missing_metadata(title) || (!video_id.trim().is_empty() && title.trim() == video_id.trim())
}

fn downloaded_title_for_task(download_dir: &Path, task: &DownloadTask) -> Option<String> {
    let video_id = task.video.id.trim();
    if video_id.is_empty() {
        return None;
    }
    let directory = source_directory_for_task(download_dir, task);
    let suffix = format!(" [{}]", video_id);
    let entries = fs::read_dir(directory).ok()?;
    entries.flatten().find_map(|entry| {
        let path = entry.path();
        if !path.is_file() {
            return None;
        }
        let stem = path.file_stem()?.to_str()?.trim();
        let title = stem.strip_suffix(&suffix)?.trim();
        if is_missing_metadata(title) {
            None
        } else {
            Some(title.to_string())
        }
    })
}

fn same_source_key(task: &DownloadTask, plugin_id: &str, source_id: &str) -> bool {
    task.video.plugin_id == plugin_id && task.video.source_id == source_id
}

fn save_source_tasks_for_source(
    download_dir: &Path,
    plugin_id: &str,
    site: &str,
    source_id: &str,
    source_name: &str,
    tasks: &[DownloadTask],
) -> Result<(), AppError> {
    let directory = source_directory(download_dir, plugin_id, site, source_id, source_name);
    fs::create_dir_all(&directory)?;
    let source_tasks: Vec<_> = tasks
        .iter()
        .filter(|candidate| same_source_key(candidate, plugin_id, source_id))
        .collect();
    write_atomically(
        &directory.join(TASKS_FILE),
        serde_json::to_vec_pretty(&source_tasks)?,
    )?;
    Ok(())
}

fn save_source_tasks(
    download_dir: &Path,
    task: &DownloadTask,
    tasks: &[DownloadTask],
) -> Result<(), AppError> {
    save_source_tasks_for_source(
        download_dir,
        &task.video.plugin_id,
        &task.video.site,
        &task.video.source_id,
        &task.video.source_name,
        tasks,
    )
}

fn load_source_tasks(
    download_dir: &Path,
    plugin: &PluginInfo,
    source: &PluginSource,
) -> Vec<DownloadTask> {
    let path = source_directory_for_source(download_dir, plugin, source).join(TASKS_FILE);
    let Ok(content) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(mut tasks) = serde_json::from_str::<Vec<DownloadTask>>(&content) else {
        return Vec::new();
    };
    let mut metadata_repaired = false;
    for task in &mut tasks {
        if task.video.plugin_id.is_empty() {
            task.video.plugin_id = plugin.id.clone();
        }
        if task.video.site.is_empty() {
            task.video.site = plugin.site.clone();
        }
        if task.video.source_id.is_empty() {
            task.video.source_id = source.id.clone();
        }
        if task.video.source_name.is_empty() {
            task.video.source_name = source.name.clone();
        }
        if is_placeholder_title(&task.video.title, &task.video.id) {
            if let Some(title) = downloaded_title_for_task(download_dir, task) {
                task.video.title = title;
                metadata_repaired = true;
            }
        }
    }
    if metadata_repaired {
        let _ = fs::write(&path, serde_json::to_vec_pretty(&tasks).unwrap_or_default());
    }
    tasks
}

fn load_all_source_tasks(download_dir: &Path, plugins: &[PluginInfo]) -> Vec<DownloadTask> {
    let mut tasks = Vec::new();
    for plugin in plugins {
        for source in &plugin.sources {
            tasks.extend(load_source_tasks(download_dir, plugin, source));
        }
    }
    tasks
}

fn validate_proxy(proxy: &str) -> Result<(), AppError> {
    let proxy = proxy.trim().to_ascii_lowercase();
    if !proxy.is_empty()
        && !["http://", "https://", "socks5://", "socks5h://"]
            .iter()
            .any(|prefix| proxy.starts_with(prefix))
    {
        return Err(AppError::Message(
            "Proxy must use http, https, socks5, or socks5h".into(),
        ));
    }
    Ok(())
}

fn yt_dlp_args(config: &AppConfig, extra: &[&str]) -> Vec<String> {
    let mut args = Vec::new();
    if !config.proxy.trim().is_empty() {
        args.push("--proxy".into());
        args.push(config.proxy.clone());
    }
    args.extend(extra.iter().map(|x| (*x).to_string()));
    args
}

fn plugin_yt_dlp_args(
    config: &AppConfig,
    plugin: &PluginInfo,
    cookie_file: Option<&Path>,
    extra: &[&str],
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(cookie_file) = cookie_file {
        args.push("--cookies".into());
        args.push(cookie_file.to_string_lossy().into_owned());
    }
    if plugin.proxy && !config.proxy.trim().is_empty() {
        args.push("--proxy".into());
        args.push(config.proxy.clone());
    }
    args.extend(extra.iter().map(|x| (*x).to_string()));
    args
}

fn is_bilibili_plugin(plugin: &PluginInfo) -> bool {
    plugin.id.eq_ignore_ascii_case("bilibili")
}

fn is_bilibili_collection_url(collection_url: &str) -> bool {
    let Ok(url) = Url::parse(collection_url) else {
        return false;
    };
    if url.scheme() != "https" || url.host_str() != Some("space.bilibili.com") {
        return false;
    }

    let segments: Vec<_> = url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|segment| !segment.is_empty())
        .collect();
    let Some(uid) = segments.first() else {
        return false;
    };
    if segments.len() != 2
        || segments[1] != "favlist"
        || uid == &"0"
        || !uid.chars().all(|character| character.is_ascii_digit())
    {
        return false;
    }

    url.query_pairs().any(|(key, value)| {
        key == "fid"
            && !value.is_empty()
            && value.chars().all(|character| character.is_ascii_digit())
    })
}

fn normalize_site(site: &str) -> String {
    site.trim()
        .trim_end_matches('.')
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn host_belongs_to_site(host: &str, site: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let site = normalize_site(site);
    host == site || host.ends_with(&format!(".{site}"))
}

fn validate_http_url(value: &str, field: &str, https_only: bool) -> Result<Url, AppError> {
    let url = Url::parse(value.trim())
        .map_err(|_| AppError::Message(format!("{field} must be a valid URL")))?;
    let allowed_scheme = if https_only {
        url.scheme() == "https"
    } else {
        matches!(url.scheme(), "http" | "https")
    };
    if !allowed_scheme || url.host_str().is_none() {
        let scheme = if https_only { "https" } else { "http or https" };
        return Err(AppError::Message(format!(
            "{field} must use {scheme} and include a host"
        )));
    }
    Ok(url)
}

fn validate_plugin_id(id: &str, field: &str) -> Result<(), AppError> {
    if id.is_empty()
        || !id.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
    {
        return Err(AppError::Message(format!(
            "{field} may only contain letters, numbers, hyphens, and underscores"
        )));
    }
    Ok(())
}

fn validate_plugin(plugin: &PluginInfo) -> Result<(), AppError> {
    if plugin.schema_version != PLUGIN_SCHEMA_VERSION {
        return Err(AppError::Message(format!(
            "Unsupported plugin schema version: {}",
            plugin.schema_version
        )));
    }
    validate_plugin_id(&plugin.id, "Plugin ID")?;
    if plugin.name.trim().is_empty() {
        return Err(AppError::Message("Plugin name cannot be empty".into()));
    }
    if normalize_site(&plugin.site).is_empty() || plugin.site.contains('/') {
        return Err(AppError::Message(
            "Site domain cannot be empty or contain a path".into(),
        ));
    }
    if !plugin.login_url.trim().is_empty() {
        let login_url = validate_http_url(&plugin.login_url, "Login URL", true)?;
        if !host_belongs_to_site(login_url.host_str().unwrap_or_default(), &plugin.site) {
            return Err(AppError::Message(
                "Login URL host must belong to the plugin site".into(),
            ));
        }
    }

    let mut source_ids = HashSet::new();
    for source in &plugin.sources {
        validate_plugin_id(&source.id, "Source ID")?;
        if source.name.trim().is_empty() {
            return Err(AppError::Message("Source name cannot be empty".into()));
        }
        if source.adapter != "yt-dlp" {
            return Err(AppError::Message(format!(
                "Unsupported source adapter: {}",
                source.adapter
            )));
        }
        validate_http_url(&source.url, "Source URL", false)?;
        if !source_ids.insert(source.id.clone()) {
            return Err(AppError::Message(format!(
                "Duplicate source ID: {}",
                source.id
            )));
        }
        if is_bilibili_plugin(plugin) && !is_bilibili_collection_url(&source.url) {
            return Err(AppError::Message(format!(
                "Bilibili source URL must use {}",
                BILIBILI_URL_HINT
            )));
        }
    }
    Ok(())
}

fn plugin_cookie_file(
    app_data_dir: &Path,
    plugin: &PluginInfo,
) -> Result<Option<PathBuf>, AppError> {
    if plugin.login_url.trim().is_empty() {
        return Ok(None);
    }
    let path = app_data_dir
        .join(COOKIE_DIRECTORY)
        .join(format!("{}.txt", plugin.id));
    let saved = fs::metadata(&path)
        .map(|metadata| metadata.is_file() && metadata.len() > 0)
        .unwrap_or(false);
    if !saved {
        return Err(AppError::Message(format!(
            "No saved cookies for {}. Open the login window and save cookies first.",
            plugin.name
        )));
    }
    Ok(Some(path))
}

struct DownloadCookies(PathBuf);

impl DownloadCookies {
    fn copy_from(app_data_dir: &Path, plugin: &PluginInfo) -> Result<Option<Self>, AppError> {
        let Some(saved) = plugin_cookie_file(app_data_dir, plugin)? else {
            return Ok(None);
        };
        // yt-dlp writes cookies back to its input file when it exits.
        let copy = Self(saved.with_extension(format!("{}.tmp", Uuid::new_v4())));
        fs::copy(saved, &copy.0)?;
        Ok(Some(copy))
    }
}

impl Drop for DownloadCookies {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn browser_cookie_error_message(stderr: &str) -> String {
    let trimmed = stderr.trim();
    let lowercase = trimmed.to_ascii_lowercase();
    if lowercase.contains("could not copy chrome cookie database")
        || lowercase.contains("could not copy chromium cookie database")
        || lowercase.contains("database is locked")
    {
        return "yt-dlp could not read the saved cookie file".into();
    }
    if trimmed.is_empty() {
        return "yt-dlp failed while reading the collection".into();
    }
    trimmed.chars().take(1200).collect()
}

fn hidden_command(program: &str) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command
}

fn run_yt_dlp(config: &AppConfig, args: &[String]) -> Result<Output, AppError> {
    let configured = config.yt_dlp_path.trim().trim_matches('"').to_string();
    log::debug!("Starting yt-dlp process: {}", configured);
    match hidden_command(&configured).args(args).output() {
        Ok(output) => Ok(output),
        Err(primary_error) => {
            let mut fallback_output = None;
            for python in ["py", "python", "python3"] {
                let mut fallback_args = vec!["-m".to_string(), "yt_dlp".to_string()];
                fallback_args.extend(args.iter().cloned());
                if let Ok(output) = hidden_command(python).args(&fallback_args).output() {
                    log::debug!("Starting yt-dlp through Python launcher: {}", python);
                    if output.status.success() {
                        return Ok(output);
                    }
                    fallback_output = Some(output);
                }
            }
            if let Some(output) = fallback_output {
                return Ok(output);
            }
            Err(AppError::Message(format!(
                "Unable to run yt-dlp ({}): {}",
                configured, primary_error
            )))
        }
    }
}

fn fetch_source(
    config: &AppConfig,
    app_data_dir: &Path,
    plugin: &PluginInfo,
    source: &PluginSource,
) -> Result<Vec<VideoItem>, AppError> {
    let cookies = DownloadCookies::copy_from(app_data_dir, plugin)?;
    let mut extra = vec![
        "--no-flat-playlist".to_string(),
        "--ignore-errors".to_string(),
        "--dump-json".to_string(),
    ];
    if config.api_rate_limit_ms > 0 {
        extra.push("--sleep-requests".into());
        extra.push(format!("{:.3}", config.api_rate_limit_ms as f64 / 1000.0));
    }
    extra.push(source.url.clone());
    let extra_refs: Vec<_> = extra.iter().map(String::as_str).collect();
    let cookie_file = cookies.as_ref().map(|file| file.0.as_path());
    let args = plugin_yt_dlp_args(config, plugin, cookie_file, &extra_refs);
    let output = run_yt_dlp(config, &args)?;
    if !output.status.success() {
        return Err(AppError::Message(browser_cookie_error_message(
            &String::from_utf8_lossy(&output.stderr),
        )));
    }
    let items = parse_video_items(
        &String::from_utf8_lossy(&output.stdout),
        &plugin.id,
        &plugin.site,
        &source.id,
        &source.name,
    );
    log::info!(
        "Source fetched: plugin={} source={} videos={}",
        plugin.id,
        source.id,
        items.len()
    );
    Ok(items)
}

fn is_missing_metadata(value: &str) -> bool {
    let normalized = value.trim();
    normalized.is_empty()
        || normalized.eq_ignore_ascii_case("na")
        || normalized.eq_ignore_ascii_case("n/a")
        || normalized.eq_ignore_ascii_case("none")
}

fn json_string_field(value: &serde_json::Value, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        value
            .get(*name)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|field| !is_missing_metadata(field))
            .map(ToOwned::to_owned)
    })
}

fn parse_json_video_item(
    line: &str,
    plugin_id: &str,
    site: &str,
    source_id: &str,
    source_name: &str,
) -> Option<VideoItem> {
    let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
    let id = json_string_field(&value, &["id"])?;
    let url = json_string_field(&value, &["webpage_url", "original_url", "url"])?;
    let title = json_string_field(&value, &["title", "fulltitle"]).unwrap_or_else(|| id.clone());
    Some(VideoItem {
        id,
        title,
        url,
        plugin_id: plugin_id.into(),
        site: site.into(),
        source_id: source_id.into(),
        source_name: source_name.into(),
    })
}

fn parse_video_items(
    text: &str,
    plugin_id: &str,
    site: &str,
    source_id: &str,
    source_name: &str,
) -> Vec<VideoItem> {
    text.lines()
        .filter_map(|line| {
            if let Some(item) = parse_json_video_item(line, plugin_id, site, source_id, source_name)
            {
                return Some(item);
            }
            let mut fields = line.splitn(3, '\t');
            let id = fields.next()?.trim().to_string();
            let title = fields.next()?.trim().to_string();
            let url = fields.next()?.trim().to_string();
            if is_missing_metadata(&id) || is_missing_metadata(&url) {
                return None;
            }
            Some(VideoItem {
                id: id.clone(),
                title: if is_missing_metadata(&title) {
                    id
                } else {
                    title
                },
                url,
                plugin_id: plugin_id.into(),
                site: site.into(),
                source_id: source_id.into(),
                source_name: source_name.into(),
            })
        })
        .collect()
}

fn is_cancel_requested(state: &AppState, task_id: &str) -> Result<bool, AppError> {
    state
        .cancel_requested
        .lock()
        .map(|requests| requests.contains(task_id))
        .map_err(|_| AppError::Message("Cancellation lock poisoned".into()))
}

fn clear_cancel_request(state: &AppState, task_id: &str) -> Result<(), AppError> {
    state
        .cancel_requested
        .lock()
        .map(|mut requests| {
            requests.remove(task_id);
        })
        .map_err(|_| AppError::Message("Cancellation lock poisoned".into()))
}

fn spawn_download_process(
    config: &AppConfig,
    args: &[String],
) -> Result<(Child, String), AppError> {
    let configured = config.yt_dlp_path.trim().trim_matches('"').to_string();
    let mut command = hidden_command(&configured);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match command.spawn() {
        Ok(child) => Ok((child, configured)),
        Err(primary_error) => {
            for python in ["py", "python", "python3"] {
                let mut fallback_args = vec!["-m".to_string(), "yt_dlp".to_string()];
                fallback_args.extend(args.iter().cloned());
                let mut fallback = hidden_command(python);
                fallback
                    .args(&fallback_args)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                match fallback.spawn() {
                    Ok(child) => {
                        log::debug!("Starting download through Python launcher: {}", python);
                        return Ok((child, python.into()));
                    }
                    Err(_) => {}
                }
            }
            Err(AppError::Message(format!(
                "Unable to run yt-dlp ({}): {}",
                configured, primary_error
            )))
        }
    }
}

fn run_cancellable_download(
    state: &AppState,
    config: &AppConfig,
    args: &[String],
    task_id: &str,
) -> Result<Output, AppError> {
    let (mut child, program) = spawn_download_process(config, args)?;
    log::debug!(
        "Started cancellable yt-dlp download: {} task={}",
        program,
        task_id
    );
    let stdout_reader = child.stdout.take().map(|stdout| {
        thread::spawn(move || {
            let mut output = Vec::new();
            let mut reader = stdout;
            let _ = reader.read_to_end(&mut output);
            output
        })
    });
    let stderr_reader = child.stderr.take().map(|stderr| {
        thread::spawn(move || {
            let mut output = Vec::new();
            let mut reader = stderr;
            let _ = reader.read_to_end(&mut output);
            output
        })
    });

    loop {
        if is_cancel_requested(state, task_id)? {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader
                .map(|reader| reader.join().unwrap_or_default())
                .unwrap_or_default();
            let _ = stderr_reader
                .map(|reader| reader.join().unwrap_or_default())
                .unwrap_or_default();
            return Err(AppError::Canceled);
        }

        match child.try_wait()? {
            Some(status) => {
                let stdout = stdout_reader
                    .map(|reader| reader.join().unwrap_or_default())
                    .unwrap_or_default();
                let stderr = stderr_reader
                    .map(|reader| reader.join().unwrap_or_default())
                    .unwrap_or_default();
                if is_cancel_requested(state, task_id)? {
                    return Err(AppError::Canceled);
                }
                return Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            None => thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn printed_download_title(stdout: &[u8]) -> Option<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !is_missing_metadata(line))
        .map(ToOwned::to_owned)
}

fn download_task(
    state: &AppState,
    config: &AppConfig,
    task: &DownloadTask,
) -> Result<(), AppError> {
    let task_id = task.id.as_str();
    {
        let tasks = state
            .tasks
            .lock()
            .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
        save_source_tasks(Path::new(&config.download_dir), task, &tasks)?;
    }
    let plugin = state
        .plugins
        .lock()
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))?
        .iter()
        .find(|plugin| plugin.id == task.video.plugin_id)
        .cloned();
    let source_directory = source_directory_for_task(Path::new(&config.download_dir), &task);
    fs::create_dir_all(&source_directory)?;
    let output_template = source_directory
        .join("%(title)s [%(id)s].%(ext)s")
        .to_string_lossy()
        .to_string();
    let mut extra = vec!["--no-playlist".to_string()];
    if task.force_overwrite {
        extra.push("--force-overwrites".to_string());
    }
    extra.push("--print".to_string());
    extra.push("before_dl:%(title)s".to_string());
    if config.download_rate_limit_kbps > 0 {
        extra.push("--limit-rate".to_string());
        extra.push(format!("{}K", config.download_rate_limit_kbps));
    }
    extra.push("--output".to_string());
    extra.push(output_template);
    extra.push(task.video.url.clone());
    let extra_refs: Vec<_> = extra.iter().map(String::as_str).collect();
    log::info!(
        "Starting download task={} plugin={} source={}",
        task_id,
        task.video.plugin_id,
        task.video.source_id
    );
    let result = (|| {
        if is_cancel_requested(state, task_id)? {
            return Err(AppError::Canceled);
        }
        let cookies = match plugin.as_ref() {
            Some(plugin) => DownloadCookies::copy_from(&state.app_data_dir, plugin)?,
            None => None,
        };
        let args = match plugin.as_ref() {
            Some(plugin) => plugin_yt_dlp_args(
                config,
                plugin,
                cookies.as_ref().map(|file| file.0.as_path()),
                &extra_refs,
            ),
            None => yt_dlp_args(config, &extra_refs),
        };
        run_cancellable_download(state, config, &args, task_id)
    })();

    let mut tasks = state
        .tasks
        .lock()
        .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
    let cancel_was_requested = is_cancel_requested(state, task_id)?;
    let task_copy = {
        let task = tasks
            .iter_mut()
            .find(|x| x.id == task_id)
            .ok_or_else(|| AppError::Message("Task not found".into()))?;
        match if cancel_was_requested {
            Err(AppError::Canceled)
        } else {
            result
        } {
            Ok(output) if output.status.success() => {
                if let Some(title) = printed_download_title(&output.stdout) {
                    task.video.title = title;
                }
                task.status = TaskStatus::Completed;
                task.error = None;
                task.force_overwrite = false;
                log::info!("Download completed: task={}", task_id);
            }
            Ok(output) => {
                task.status = TaskStatus::Failed;
                task.error = Some(browser_cookie_error_message(&String::from_utf8_lossy(
                    &output.stderr,
                )));
                task.force_overwrite = false;
                log::warn!(
                    "Download failed: task={} exit_status={}",
                    task_id,
                    output.status
                );
            }
            Err(AppError::Canceled) => {
                task.status = TaskStatus::Canceled;
                task.error = None;
                task.force_overwrite = false;
                log::info!("Download canceled: task={}", task_id);
            }
            Err(error) => {
                task.status = TaskStatus::Failed;
                task.error = Some(error.to_string());
                task.force_overwrite = false;
                log::warn!("Download failed to start: task={}", task_id);
            }
        }
        task.clone()
    };
    clear_cancel_request(state, task_id)?;
    save_source_tasks(Path::new(&config.download_dir), &task_copy, &tasks)
}

fn mark_task_failed(state: &AppState, config: &AppConfig, task_id: &str, error: &AppError) {
    let Ok(mut tasks) = state.tasks.lock() else {
        return;
    };
    let Some(task) = tasks.iter_mut().find(|task| task.id == task_id) else {
        return;
    };
    if !matches!(task.status, TaskStatus::Downloading) {
        return;
    }
    if is_cancel_requested(state, task_id).unwrap_or(false) {
        task.status = TaskStatus::Canceled;
        task.error = None;
    } else {
        task.status = TaskStatus::Failed;
        task.error = Some(error.to_string());
    }
    task.force_overwrite = false;
    let task_copy = task.clone();
    let _ = clear_cancel_request(state, task_id);
    if let Err(save_error) = save_source_tasks(Path::new(&config.download_dir), &task_copy, &tasks)
    {
        log::error!("Unable to persist failed task {}: {}", task_id, save_error);
    }
}

#[tauri::command]
fn get_config(state: State<'_, AppState>) -> Result<AppConfig, AppError> {
    state
        .config
        .lock()
        .map(|x| x.clone())
        .map_err(|_| AppError::Message("Config lock poisoned".into()))
}

#[tauri::command]
fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    config: AppConfig,
) -> Result<AppConfig, AppError> {
    validate_config(&config)?;
    let log_level = parse_log_level(&config.log_level)?;
    let mut current = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?;
    let enable_auto_download = config.auto_download && !current.auto_download;
    save_config(&state, &config)?;
    *current = config.clone();
    let mut plugins = state
        .plugins
        .lock()
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))?;
    for plugin in plugins.iter_mut() {
        plugin.enabled = config.enabled_plugins.iter().any(|x| x == &plugin.id);
    }
    drop(plugins);
    drop(current);
    if state.sync_schedule_active.load(Ordering::SeqCst) {
        schedule_next_sync(&state)?;
    }
    state.logger.set_level(log_level);
    if enable_auto_download {
        start_download_worker(app);
    } else {
        let _ = state.download_signal.send(DownloadSignal::Wake);
    }
    log::info!("Settings saved; log_level={}", config.log_level);
    Ok(config)
}

fn persist_plugin(state: &AppState, mut plugin: PluginInfo) -> Result<Vec<PluginInfo>, AppError> {
    validate_plugin(&plugin)?;
    let mut plugins = state
        .plugins
        .lock()
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))?;
    if let Some(existing) = plugins.iter_mut().find(|x| x.id == plugin.id) {
        plugin.builtin = existing.builtin;
        *existing = plugin.clone();
    } else {
        plugin.builtin = false;
        plugins.push(plugin.clone());
    }
    let plugin_dir = state.app_data_dir.join("plugins");
    fs::create_dir_all(&plugin_dir)?;
    fs::write(
        plugin_dir.join(format!("{}.json", plugin.id)),
        serde_json::to_vec_pretty(&plugin)?,
    )?;
    let snapshot = plugins.clone();
    drop(plugins);

    let mut config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?;
    if plugin.enabled && !config.enabled_plugins.iter().any(|x| x == &plugin.id) {
        config.enabled_plugins.push(plugin.id.clone());
    }
    if !plugin.enabled {
        config.enabled_plugins.retain(|x| x != &plugin.id);
    }
    save_config(state, &config)?;
    log::info!(
        "Plugin saved: plugin={} sources={}",
        plugin.id,
        plugin.sources.len()
    );
    Ok(snapshot)
}

#[tauri::command]
fn save_plugin(
    state: State<'_, AppState>,
    plugin: PluginInfo,
) -> Result<Vec<PluginInfo>, AppError> {
    persist_plugin(&state, plugin)
}

#[tauri::command]
fn remove_plugin(app: AppHandle, plugin_id: String) -> Result<Vec<PluginInfo>, AppError> {
    validate_plugin_id(&plugin_id, "Plugin ID")?;
    let state = app.state::<AppState>();
    let mut plugins = state
        .plugins
        .lock()
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))?;
    let is_builtin = plugins
        .iter()
        .find(|x| x.id == plugin_id)
        .ok_or_else(|| AppError::Message("Plugin not found".into()))?
        .builtin;
    if is_builtin {
        return Err(AppError::Message(
            "Built-in plugins cannot be removed".into(),
        ));
    }
    plugins.retain(|x| x.id != plugin_id);
    let plugin_path = state
        .app_data_dir
        .join("plugins")
        .join(format!("{}.json", plugin_id));
    if plugin_path.exists() {
        fs::remove_file(plugin_path)?;
    }
    let cookie_path = state
        .app_data_dir
        .join(COOKIE_DIRECTORY)
        .join(format!("{}.txt", plugin_id));
    if cookie_path.exists() {
        fs::remove_file(cookie_path)?;
    }
    let snapshot = plugins.clone();
    drop(plugins);

    if let Some(window) = app.get_webview_window(&auth_label(&plugin_id)) {
        let _ = window.close();
    }
    let mut config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?;
    config.enabled_plugins.retain(|x| x != &plugin_id);
    save_config(&state, &config)?;
    log::info!("Plugin removed: plugin={}", plugin_id);
    Ok(snapshot)
}

#[tauri::command]
fn list_plugins(state: State<'_, AppState>) -> Result<Vec<PluginInfo>, AppError> {
    state
        .plugins
        .lock()
        .map(|x| x.clone())
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))
}

#[tauri::command]
fn set_plugin_enabled(
    state: State<'_, AppState>,
    plugin_id: String,
    enabled: bool,
) -> Result<Vec<PluginInfo>, AppError> {
    let mut config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?;
    if enabled && !config.enabled_plugins.iter().any(|x| x == &plugin_id) {
        config.enabled_plugins.push(plugin_id.clone());
    }
    if !enabled {
        config.enabled_plugins.retain(|x| x != &plugin_id);
    }
    save_config(&state, &config)?;
    let mut plugins = state
        .plugins
        .lock()
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))?;
    let Some(plugin) = plugins.iter_mut().find(|x| x.id == plugin_id) else {
        return Err(AppError::Message("Plugin not found".into()));
    };
    plugin.enabled = enabled;
    log::info!(
        "Plugin enabled state changed: plugin={} enabled={}",
        plugin_id,
        enabled
    );
    Ok(plugins.clone())
}

fn add_sync_items_to_tasks(
    state: &AppState,
    plugin: &PluginInfo,
    source: &PluginSource,
    items: &[VideoItem],
) -> Result<(), AppError> {
    let download_dir = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?
        .download_dir
        .clone();
    let mut tasks = state
        .tasks
        .lock()
        .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
    let original_len = tasks.len();
    let mut updated_videos = Vec::new();
    for video in items {
        if let Some((index, task)) = tasks.iter_mut().enumerate().find(|(_, task)| {
            task.video.plugin_id == plugin.id
                && task.video.source_id == source.id
                && task.video.url == video.url
        }) {
            let previous = std::mem::replace(&mut task.video, video.clone());
            updated_videos.push((index, previous));
            log::debug!(
                "Existing task retained: task={} plugin={} source={} status={:?}",
                task.id,
                plugin.id,
                source.id,
                task.status
            );
        } else {
            tasks.push(DownloadTask {
                id: Uuid::new_v4().to_string(),
                video: video.clone(),
                status: TaskStatus::Queued,
                error: None,
                force_overwrite: false,
            });
        }
    }
    if let Err(error) = save_source_tasks_for_source(
        Path::new(&download_dir),
        &plugin.id,
        &plugin.site,
        &source.id,
        &source.name,
        &tasks,
    ) {
        for (index, previous) in updated_videos.into_iter().rev() {
            tasks[index].video = previous;
        }
        tasks.truncate(original_len);
        return Err(error);
    }
    Ok(())
}

fn sync_all(state: &AppState) -> Result<Vec<SyncResult>, AppError> {
    let config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?
        .clone();
    let plugins = state
        .plugins
        .lock()
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))?
        .clone();
    let mut results = Vec::new();
    log::info!("Starting synchronization");
    for plugin in plugins.into_iter().filter(|x| x.enabled) {
        let sources: Vec<_> = plugin
            .sources
            .iter()
            .filter(|x| x.enabled)
            .cloned()
            .collect();
        if sources.is_empty() {
            results.push(SyncResult {
                plugin_id: plugin.id,
                source_id: String::new(),
                source_name: plugin.name,
                items: Vec::new(),
                error: Some("No enabled sources configured".into()),
            });
            continue;
        }
        for source in sources {
            match fetch_source(&config, &state.app_data_dir, &plugin, &source) {
                Ok(items) => {
                    add_sync_items_to_tasks(state, &plugin, &source, &items)?;
                    results.push(SyncResult {
                        plugin_id: plugin.id.clone(),
                        source_id: source.id,
                        source_name: source.name,
                        items,
                        error: None,
                    });
                }
                Err(error) => {
                    log::warn!(
                        "Synchronization source failed: plugin={} source={}",
                        plugin.id,
                        source.id
                    );
                    results.push(SyncResult {
                        plugin_id: plugin.id.clone(),
                        source_id: source.id,
                        source_name: source.name,
                        items: Vec::new(),
                        error: Some(error.to_string()),
                    });
                }
            }
        }
    }
    log::info!(
        "Synchronization finished: sources={} errors={} videos={}",
        results.len(),
        results
            .iter()
            .filter(|result| result.error.is_some())
            .count(),
        results
            .iter()
            .map(|result| result.items.len())
            .sum::<usize>()
    );
    Ok(results)
}

type DownloadHistory = BTreeMap<String, Vec<u64>>;

enum DownloadSignal {
    Start,
    Wake,
}

enum DownloadSelection {
    Ready(usize, String),
    Waiting(Option<u64>),
    Empty,
}

fn task_site(task: &DownloadTask) -> String {
    let site = normalize_site(&task.video.site);
    if site.is_empty() {
        normalize_site(&task.video.plugin_id)
    } else {
        site
    }
}

fn select_download(
    tasks: &[DownloadTask],
    limits: &BTreeMap<String, SiteDownloadLimits>,
    history: &DownloadHistory,
    now: u64,
) -> DownloadSelection {
    let mut active = HashMap::new();
    for task in tasks
        .iter()
        .filter(|task| matches!(task.status, TaskStatus::Downloading))
    {
        *active.entry(task_site(task)).or_insert(0) += 1;
    }

    let mut pending = !active.is_empty();
    let mut next_start = None;
    for (index, task) in tasks.iter().enumerate() {
        if !matches!(task.status, TaskStatus::Queued) {
            continue;
        }
        pending = true;
        let site = task_site(task);
        let limit = limits.get(&site).copied().unwrap_or_default();
        if active.get(&site).copied().unwrap_or(0) >= limit.concurrent.max(1) as usize {
            continue;
        }
        if limit.per_hour > 0 {
            let starts = history.get(&site).map(Vec::as_slice).unwrap_or_default();
            if let Some(position) = starts.len().checked_sub(limit.per_hour as usize) {
                let available_at = starts[position].saturating_add(DOWNLOAD_WINDOW_MS);
                if available_at > now {
                    let delay = available_at - now;
                    next_start = Some(next_start.map_or(delay, |next: u64| next.min(delay)));
                    continue;
                }
            }
        }
        return DownloadSelection::Ready(index, site);
    }
    if pending {
        DownloadSelection::Waiting(next_start)
    } else {
        DownloadSelection::Empty
    }
}

fn load_download_history(path: &Path) -> Result<DownloadHistory, AppError> {
    match fs::read(path) {
        Ok(data) => {
            let mut history: DownloadHistory = serde_json::from_slice(&data)?;
            for starts in history.values_mut() {
                starts.sort_unstable();
            }
            Ok(history)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error.into()),
    }
}

fn dispatch_download(
    app: &AppHandle,
    history_path: &Path,
    history: &mut DownloadHistory,
) -> Result<DownloadSelection, AppError> {
    let state = app.state::<AppState>();
    let config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?;
    let mut tasks = state
        .tasks
        .lock()
        .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let selection = select_download(&tasks, &config.site_download_limits, history, now);
    let DownloadSelection::Ready(index, ref site) = selection else {
        return Ok(selection);
    };

    let mut updated_history = history.clone();
    updated_history.retain(|_, starts| {
        starts.retain(|start| start.saturating_add(DOWNLOAD_WINDOW_MS) > now);
        !starts.is_empty()
    });
    let starts = updated_history.entry(site.clone()).or_default();
    let position = starts.partition_point(|start| *start <= now);
    starts.insert(position, now);
    write_atomically(history_path, serde_json::to_vec(&updated_history)?)?;
    *history = updated_history;

    let task = &mut tasks[index];
    task.status = TaskStatus::Downloading;
    task.error = None;
    let task = task.clone();
    let config_snapshot = config.clone();
    drop(config);
    let _ = app.emit("tasks-changed", &*tasks);
    drop(tasks);

    let download_app = app.clone();
    thread::spawn(move || {
        let state = download_app.state::<AppState>();
        if let Err(error) = download_task(&state, &config_snapshot, &task) {
            log::error!("Download worker error: task={} error={}", task.id, error);
            mark_task_failed(&state, &config_snapshot, &task.id, &error);
        }
        if let Ok(tasks) = state.tasks.lock() {
            let _ = download_app.emit("tasks-changed", &*tasks);
        }
        let _ = state.download_signal.send(DownloadSignal::Wake);
    });
    Ok(selection)
}

fn download_scheduler(app: AppHandle, signals: Receiver<DownloadSignal>) {
    thread::spawn(move || {
        let path = app
            .state::<AppState>()
            .app_data_dir
            .join(DOWNLOAD_HISTORY_FILE);
        let mut history = None;
        let mut active = false;
        loop {
            let mut wait = None;
            if active {
                let result = (|| {
                    let history = match &mut history {
                        Some(history) => history,
                        empty => empty.insert(load_download_history(&path)?),
                    };
                    dispatch_download(&app, &path, history)
                })();
                match result {
                    Ok(DownloadSelection::Ready(..)) => continue,
                    Ok(DownloadSelection::Waiting(milliseconds)) => {
                        wait = milliseconds.map(Duration::from_millis);
                    }
                    Ok(DownloadSelection::Empty) => active = false,
                    Err(error) => {
                        log::error!("Unable to dispatch downloads: {}", error);
                        wait = Some(Duration::from_secs(10));
                    }
                }
            }
            let signal = match wait {
                Some(duration) => signals.recv_timeout(duration),
                None => signals.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match signal {
                Ok(DownloadSignal::Start) => active = true,
                Ok(DownloadSignal::Wake) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
}

fn start_download_worker(app: AppHandle) {
    let _ = app
        .state::<AppState>()
        .download_signal
        .send(DownloadSignal::Start);
}

#[tauri::command]
fn sync_now(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<SyncResult>, AppError> {
    let results = sync_all(&state)?;
    activate_sync_schedule(&state)?;
    let auto_download = state
        .config
        .lock()
        .map(|config| config.auto_download)
        .unwrap_or(false);
    if auto_download {
        start_download_worker(app);
    }
    Ok(results)
}

fn sync_interval(state: &AppState) -> Result<Duration, AppError> {
    let minutes = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?
        .interval_minutes
        .max(1);
    Ok(Duration::from_secs(minutes.saturating_mul(60)))
}

fn schedule_next_sync(state: &AppState) -> Result<(), AppError> {
    let next = SystemTime::now() + sync_interval(state)?;
    *state
        .next_sync_at
        .lock()
        .map_err(|_| AppError::Message("Schedule lock poisoned".into()))? = Some(next);
    Ok(())
}

fn activate_sync_schedule(state: &AppState) -> Result<(), AppError> {
    schedule_next_sync(state)?;
    state.sync_schedule_active.store(true, Ordering::SeqCst);
    log::info!("Scheduled synchronization activated");
    Ok(())
}

fn sync_status(state: &AppState) -> Result<SyncStatus, AppError> {
    let active = state.sync_schedule_active.load(Ordering::SeqCst);
    let next_sync_at = state
        .next_sync_at
        .lock()
        .map_err(|_| AppError::Message("Schedule lock poisoned".into()))?
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs());
    Ok(SyncStatus {
        active,
        next_sync_at: if active { next_sync_at } else { None },
    })
}

#[tauri::command]
fn get_sync_status(state: State<'_, AppState>) -> Result<SyncStatus, AppError> {
    sync_status(&state)
}

#[tauri::command]
fn list_tasks(state: State<'_, AppState>) -> Result<Vec<DownloadTask>, AppError> {
    state
        .tasks
        .lock()
        .map(|x| x.clone())
        .map_err(|_| AppError::Message("Task lock poisoned".into()))
}

#[tauri::command]
fn enqueue_download(
    state: State<'_, AppState>,
    video: VideoItem,
) -> Result<DownloadTask, AppError> {
    let task = DownloadTask {
        id: Uuid::new_v4().to_string(),
        video,
        status: TaskStatus::Queued,
        error: None,
        force_overwrite: false,
    };
    let config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?
        .clone();
    let mut tasks = state
        .tasks
        .lock()
        .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
    tasks.push(task.clone());
    if let Err(error) = save_source_tasks(Path::new(&config.download_dir), &task, &tasks) {
        tasks.pop();
        return Err(error);
    }
    drop(tasks);
    let _ = state.download_signal.send(DownloadSignal::Wake);
    Ok(task)
}

#[tauri::command]
fn start_download(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: String,
) -> Result<DownloadTask, AppError> {
    let task = state
        .tasks
        .lock()
        .map_err(|_| AppError::Message("Task lock poisoned".into()))?
        .iter()
        .find(|x| x.id == task_id)
        .cloned()
        .ok_or_else(|| AppError::Message("Task not found".into()))?;
    start_download_worker(app);
    Ok(task)
}

#[tauri::command]
fn cancel_download(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: String,
) -> Result<DownloadTask, AppError> {
    let config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?
        .clone();
    let task = {
        let mut tasks = state
            .tasks
            .lock()
            .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
        let index = tasks
            .iter()
            .position(|task| task.id == task_id)
            .ok_or_else(|| AppError::Message("Task not found".into()))?;
        match tasks[index].status {
            TaskStatus::Queued => {
                let previous = tasks[index].clone();
                let task = &mut tasks[index];
                task.status = TaskStatus::Canceled;
                task.error = None;
                task.force_overwrite = false;
                if let Err(error) =
                    save_source_tasks(Path::new(&config.download_dir), &tasks[index], &tasks)
                {
                    tasks[index] = previous;
                    return Err(error);
                }
                log::info!("Queued download canceled: task={}", task_id);
            }
            TaskStatus::Downloading => {
                state
                    .cancel_requested
                    .lock()
                    .map_err(|_| AppError::Message("Cancellation lock poisoned".into()))?
                    .insert(task_id.clone());
                log::info!("Cancellation requested: task={}", task_id);
            }
            TaskStatus::Completed | TaskStatus::Canceled | TaskStatus::Failed => {
                return Err(AppError::Message(
                    "Only queued or downloading tasks can be canceled".into(),
                ));
            }
        }
        let _ = app.emit("tasks-changed", &*tasks);
        tasks[index].clone()
    };
    let _ = state.download_signal.send(DownloadSignal::Wake);
    Ok(task)
}

#[tauri::command]
fn redownload_download(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: String,
) -> Result<DownloadTask, AppError> {
    let config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?
        .clone();
    let task = {
        let mut tasks = state
            .tasks
            .lock()
            .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
        let index = tasks
            .iter()
            .position(|task| task.id == task_id)
            .ok_or_else(|| AppError::Message("Task not found".into()))?;
        let task = &mut tasks[index];
        if matches!(task.status, TaskStatus::Downloading) {
            return Err(AppError::Message(
                "A downloading task must be canceled before it can be downloaded again".into(),
            ));
        }
        let previous = task.clone();
        task.status = TaskStatus::Queued;
        task.error = None;
        task.force_overwrite = true;
        let task = task.clone();
        if let Err(error) = save_source_tasks(Path::new(&config.download_dir), &task, &tasks) {
            tasks[index] = previous;
            return Err(error);
        }
        clear_cancel_request(&state, &task_id)?;
        task
    };
    log::info!("Download queued again: task={}", task_id);
    start_download_worker(app);
    Ok(task)
}

fn check_yt_dlp_version(config: &AppConfig) -> Result<String, AppError> {
    let configured = config.yt_dlp_path.trim().trim_matches('"');
    match hidden_command(configured).arg("--version").output() {
        Ok(output) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).trim().into())
        }
        Ok(_) | Err(_) => {
            for python in ["py", "python", "python3"] {
                let output = hidden_command(python)
                    .args(["-m", "yt_dlp", "--version"])
                    .output();
                if let Ok(output) = output {
                    if output.status.success() {
                        return Ok(String::from_utf8_lossy(&output.stdout).trim().into());
                    }
                }
            }
            Err(AppError::Message("yt-dlp is unavailable".into()))
        }
    }
}

#[tauri::command]
async fn check_yt_dlp(state: State<'_, AppState>) -> Result<String, AppError> {
    let config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?
        .clone();
    tauri::async_runtime::spawn_blocking(move || check_yt_dlp_version(&config))
        .await
        .map_err(|error| AppError::Message(format!("yt-dlp check failed: {}", error)))?
}

fn auth_label(plugin_id: &str) -> String {
    format!("{}{}", AUTH_LABEL_PREFIX, plugin_id)
}

fn plugin_by_id(app: &AppHandle, plugin_id: &str) -> Result<PluginInfo, AppError> {
    validate_plugin_id(plugin_id, "Plugin ID")?;
    app.state::<AppState>()
        .plugins
        .lock()
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))?
        .iter()
        .find(|plugin| plugin.id == plugin_id)
        .cloned()
        .ok_or_else(|| AppError::Message("Plugin not found".into()))
}

#[tauri::command]
async fn open_login_window(app: AppHandle, plugin_id: String) -> Result<(), AppError> {
    let plugin = plugin_by_id(&app, &plugin_id)?;
    let login_url = validate_http_url(&plugin.login_url, "Login URL", true)?;
    let label = auth_label(&plugin.id);
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }

    let app_data_dir = app.state::<AppState>().app_data_dir.clone();
    let profile_dir = app_data_dir.join(WEBVIEW_DIRECTORY).join(&plugin.id);
    fs::create_dir_all(&profile_dir)?;
    WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(login_url))
        .title(format!("FavFetch - {} login", plugin.name))
        .inner_size(1000.0, 760.0)
        .min_inner_size(720.0, 520.0)
        .data_directory(profile_dir)
        .on_navigation(|url| url.scheme() == "https")
        .build()
        .map_err(|error| AppError::Message(format!("Unable to open login window: {}", error)))?;
    Ok(())
}

fn cookie_file_path(app_data_dir: &Path, plugin_id: &str) -> PathBuf {
    app_data_dir
        .join(COOKIE_DIRECTORY)
        .join(format!("{}.txt", plugin_id))
}

fn cookie_to_record(cookie: &tauri::webview::Cookie<'_>) -> Option<CookieRecord> {
    let domain = cookie.domain()?.trim().to_string();
    let name = cookie.name().to_string();
    if domain.is_empty() || name.is_empty() {
        return None;
    }
    Some(CookieRecord {
        include_subdomains: domain.starts_with('.'),
        domain,
        path: cookie.path().unwrap_or("/").to_string(),
        secure: cookie.secure().unwrap_or(false),
        expires: cookie
            .expires_datetime()
            .map(|date| date.unix_timestamp().max(0))
            .unwrap_or(0),
        name,
        value: cookie.value().to_string(),
    })
}

fn sanitize_cookie_field(value: &str) -> String {
    value
        .chars()
        .filter(|character| !matches!(character, '\t' | '\r' | '\n'))
        .collect()
}

fn netscape_cookie_text(cookies: &[CookieRecord]) -> String {
    let mut output = String::from(
        "# Netscape HTTP Cookie File\n# This file is managed by FavFetch. Do not edit.\n",
    );
    for cookie in cookies {
        let domain = sanitize_cookie_field(&cookie.domain);
        let path = sanitize_cookie_field(&cookie.path);
        let name = sanitize_cookie_field(&cookie.name);
        let value = sanitize_cookie_field(&cookie.value);
        if domain.is_empty() || path.is_empty() || name.is_empty() {
            continue;
        }
        output.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            domain,
            if cookie.include_subdomains {
                "TRUE"
            } else {
                "FALSE"
            },
            path,
            if cookie.secure { "TRUE" } else { "FALSE" },
            cookie.expires,
            name,
            value
        ));
    }
    output
}

fn cookie_header(cookies: &[CookieRecord]) -> String {
    cookies
        .iter()
        .map(|cookie| format!("{}={}", cookie.name, cookie.value))
        .collect::<Vec<_>>()
        .join("; ")
}

fn write_cookie_file(path: &Path, cookies: &[CookieRecord]) -> Result<(), AppError> {
    if cookies.is_empty() {
        return Err(AppError::Message(
            "No cookies were found in the login window".into(),
        ));
    }
    let parent = path
        .parent()
        .ok_or_else(|| AppError::Message("Invalid cookie file path".into()))?;
    fs::create_dir_all(parent)?;
    write_atomically(path, netscape_cookie_text(cookies))?;
    Ok(())
}

async fn read_webview_cookies(
    app: AppHandle,
    plugin: PluginInfo,
) -> Result<Vec<CookieRecord>, AppError> {
    let login_url = validate_http_url(&plugin.login_url, "Login URL", true)?;
    let window = app
        .get_webview_window(&auth_label(&plugin.id))
        .ok_or_else(|| AppError::Message("Open the login window before saving cookies".into()))?;
    let cookies = tauri::async_runtime::spawn_blocking(move || {
        window.cookies_for_url(login_url).map_err(|error| {
            AppError::Message(format!("Unable to read WebView cookies: {}", error))
        })
    })
    .await
    .map_err(|error| AppError::Message(format!("Cookie read failed: {}", error)))??;
    Ok(cookies.iter().filter_map(cookie_to_record).collect())
}

#[tauri::command]
async fn export_webview_cookies(
    app: AppHandle,
    plugin_id: String,
) -> Result<CookieStatus, AppError> {
    let plugin = plugin_by_id(&app, &plugin_id)?;
    let records = read_webview_cookies(app.clone(), plugin).await?;
    let path = cookie_file_path(&app.state::<AppState>().app_data_dir, &plugin_id);
    tauri::async_runtime::spawn_blocking(move || write_cookie_file(&path, &records))
        .await
        .map_err(|error| AppError::Message(format!("Cookie export failed: {}", error)))??;
    Ok(CookieStatus { saved: true })
}

#[tauri::command]
fn get_cookie_status(app: AppHandle, plugin_id: String) -> Result<CookieStatus, AppError> {
    let _ = plugin_by_id(&app, &plugin_id)?;
    let path = cookie_file_path(&app.state::<AppState>().app_data_dir, &plugin_id);
    Ok(CookieStatus {
        saved: fs::metadata(path)
            .map(|metadata| metadata.is_file() && metadata.len() > 0)
            .unwrap_or(false),
    })
}

fn build_bilibili_client(config: &AppConfig, plugin: &PluginInfo) -> Result<Client, AppError> {
    let mut builder = Client::builder()
        .user_agent("FavFetch/0.1")
        .redirect(reqwest::redirect::Policy::limited(10));
    if plugin.proxy && !config.proxy.trim().is_empty() {
        let proxy = reqwest::Proxy::all(config.proxy.trim())
            .map_err(|error| AppError::Message(format!("Invalid proxy: {}", error)))?;
        builder = builder.proxy(proxy);
    }
    builder
        .build()
        .map_err(|error| AppError::Message(format!("Unable to create HTTP client: {}", error)))
}

async fn bilibili_api<T: DeserializeOwned>(
    client: &Client,
    url: Url,
    cookie_header_value: &str,
    referer: &str,
    rate_limit_ms: u64,
) -> Result<T, AppError> {
    if rate_limit_ms > 0 {
        tauri::async_runtime::spawn_blocking(move || {
            thread::sleep(Duration::from_millis(rate_limit_ms));
        })
        .await
        .map_err(|error| AppError::Message(format!("API rate limiter failed: {}", error)))?;
    }
    let response = client
        .get(url)
        .header("Cookie", cookie_header_value)
        .header("Referer", referer)
        .send()
        .await
        .map_err(|error| AppError::Message(format!("Bilibili request failed: {}", error)))?;
    if !response.status().is_success() {
        return Err(AppError::Message(format!(
            "Bilibili returned HTTP {}",
            response.status().as_u16()
        )));
    }
    let envelope = response
        .json::<BilibiliApi<T>>()
        .await
        .map_err(|error| AppError::Message(format!("Invalid Bilibili response: {}", error)))?;
    if envelope.code != 0 {
        return Err(AppError::Message(format!(
            "Bilibili API error {}: {}",
            envelope.code, envelope.message
        )));
    }
    envelope
        .data
        .ok_or_else(|| AppError::Message("Bilibili response did not contain data".into()))
}

fn folder_source(mid: u64, folder: &BilibiliFolder) -> PluginSource {
    PluginSource {
        id: format!("bilibili-folder-{}", folder.id),
        name: if folder.title.trim().is_empty() {
            format!("Folder {}", folder.id)
        } else {
            folder.title.clone()
        },
        enabled: true,
        adapter: "yt-dlp".into(),
        url: format!(
            "https://space.bilibili.com/{}/favlist?fid={}",
            mid, folder.id
        ),
    }
}

fn merge_bilibili_sources(
    existing: &[PluginSource],
    imported: Vec<PluginSource>,
) -> Vec<PluginSource> {
    let imported_ids: HashSet<_> = imported.iter().map(|source| source.id.clone()).collect();
    let mut merged = existing
        .iter()
        .filter(|source| !imported_ids.contains(&source.id))
        .cloned()
        .collect::<Vec<_>>();
    for mut source in imported {
        if let Some(previous) = existing.iter().find(|previous| previous.id == source.id) {
            source.enabled = previous.enabled;
        }
        merged.push(source);
    }
    merged
}

#[tauri::command]
async fn import_bilibili_favorites(
    app: AppHandle,
    plugin_id: String,
) -> Result<Vec<PluginInfo>, AppError> {
    let plugin = plugin_by_id(&app, &plugin_id)?;
    if !is_bilibili_plugin(&plugin) {
        return Err(AppError::Message(
            "Favorite folder import is only available for Bilibili".into(),
        ));
    }
    let (config, app_data_dir) = {
        let state = app.state::<AppState>();
        let config = state
            .config
            .lock()
            .map_err(|_| AppError::Message("Config lock poisoned".into()))?
            .clone();
        (config, state.app_data_dir.clone())
    };
    let records = read_webview_cookies(app.clone(), plugin.clone()).await?;
    let cookie_path = cookie_file_path(&app_data_dir, &plugin.id);
    let records_for_file = records.clone();
    tauri::async_runtime::spawn_blocking(move || {
        write_cookie_file(&cookie_path, &records_for_file)
    })
    .await
    .map_err(|error| AppError::Message(format!("Cookie export failed: {}", error)))??;

    let cookie_header_value = cookie_header(&records);
    if cookie_header_value.is_empty() {
        return Err(AppError::Message(
            "No usable cookies were found in the login window".into(),
        ));
    }
    let client = build_bilibili_client(&config, &plugin)?;
    let nav_url = Url::parse("https://api.bilibili.com/x/web-interface/nav")
        .map_err(|error| AppError::Message(format!("Invalid Bilibili API URL: {}", error)))?;
    let nav: BilibiliNavData = bilibili_api(
        &client,
        nav_url,
        &cookie_header_value,
        BILIBILI_LOGIN_URL,
        config.api_rate_limit_ms,
    )
    .await?;
    if !nav.is_login || nav.mid == 0 {
        return Err(AppError::Message(
            "Bilibili login was not detected in the login window".into(),
        ));
    }

    let folder_url = Url::parse_with_params(
        "https://api.bilibili.com/x/v3/fav/folder/created/list-all",
        [("up_mid", nav.mid.to_string()), ("jsonp", "jsonp".into())],
    )
    .map_err(|error| AppError::Message(format!("Invalid Bilibili API URL: {}", error)))?;
    let folders: BilibiliFolderList = bilibili_api(
        &client,
        folder_url,
        &cookie_header_value,
        BILIBILI_LOGIN_URL,
        config.api_rate_limit_ms,
    )
    .await?;
    let imported = folders
        .list
        .iter()
        .filter(|folder| folder.id > 0)
        .map(|folder| folder_source(nav.mid, folder))
        .collect::<Vec<_>>();
    if imported.is_empty() {
        return Err(AppError::Message(
            "Bilibili returned no favorite folders".into(),
        ));
    }

    let mut updated = plugin;
    updated.sources = merge_bilibili_sources(&updated.sources, imported);
    persist_plugin(&app.state::<AppState>(), updated)
}

fn initialise_state(
    app: &tauri::App,
    download_signal: Sender<DownloadSignal>,
) -> Result<AppState, AppError> {
    let app_data_dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| PathBuf::from(".favfetch"));
    fs::create_dir_all(&app_data_dir)?;
    let mut config: AppConfig = fs::read_to_string(app_data_dir.join(CONFIG_FILE))
        .ok()
        .and_then(|x| serde_json::from_str(&x).ok())
        .unwrap_or_default();
    let log_level = match parse_log_level(&config.log_level) {
        Ok(level) => level,
        Err(_) => {
            config.log_level = default_log_level();
            LevelFilter::Info
        }
    };
    let logger = FileLogger::new(&app_data_dir, log_level)?;
    log::set_boxed_logger(Box::new(logger.clone()))
        .map_err(|error| AppError::Message(format!("Unable to initialize logger: {}", error)))?;
    logger.set_level(log_level);
    let mut plugins = builtin_plugins(&config);
    for custom in load_custom_plugins(&app_data_dir, &config) {
        if let Some(existing) = plugins.iter_mut().find(|x| x.id == custom.id) {
            let builtin = existing.builtin;
            *existing = custom;
            existing.builtin = builtin;
        } else {
            plugins.push(custom);
        }
    }
    let mut tasks = load_all_source_tasks(Path::new(&config.download_dir), &plugins);
    for task in &mut tasks {
        if matches!(task.status, TaskStatus::Downloading) {
            task.status = TaskStatus::Queued;
        }
    }
    let state = AppState {
        config: Mutex::new(config),
        plugins: Mutex::new(plugins),
        tasks: Mutex::new(tasks),
        download_signal,
        sync_schedule_active: AtomicBool::new(false),
        next_sync_at: Mutex::new(None),
        cancel_requested: Mutex::new(HashSet::new()),
        app_data_dir,
        logger,
    };
    log::info!("FavFetch state initialized");
    Ok(state)
}

fn emit_sync_complete(app: &AppHandle, results: Vec<SyncResult>) {
    let _ = app.emit("sync-complete", results);
    let auto_download = app
        .state::<AppState>()
        .config
        .lock()
        .map(|config| config.auto_download)
        .unwrap_or(false);
    if auto_download {
        start_download_worker(app.clone());
    }
}

fn start_initial_sync(app: AppHandle) {
    thread::spawn(move || {
        let state = app.state::<AppState>();
        match sync_all(&state) {
            Ok(results) => {
                if let Err(error) = activate_sync_schedule(&state) {
                    log::error!("Unable to activate synchronization schedule: {}", error);
                }
                emit_sync_complete(&app, results);
            }
            Err(error) => log::error!("Initial synchronization failed: {}", error),
        }
    });
}

fn scheduler(app: AppHandle) {
    thread::spawn(move || loop {
        let state = app.state::<AppState>();
        let due = if state.sync_schedule_active.load(Ordering::SeqCst) {
            state
                .next_sync_at
                .lock()
                .ok()
                .and_then(|next| *next)
                .map(|next| SystemTime::now() >= next)
                .unwrap_or(true)
        } else {
            false
        };
        if !due {
            thread::sleep(Duration::from_millis(250));
            continue;
        }

        match sync_all(&state) {
            Ok(results) => emit_sync_complete(&app, results),
            Err(error) => log::error!("Scheduled synchronization failed: {}", error),
        }
        if let Err(error) = schedule_next_sync(&state) {
            log::error!("Unable to schedule next synchronization: {}", error);
            state.sync_schedule_active.store(false, Ordering::SeqCst);
        }
    });
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let (download_signal, signals) = mpsc::channel();
            let state = initialise_state(app, download_signal)?;
            app.manage(state);
            log::info!("FavFetch started");
            download_scheduler(app.handle().clone(), signals);
            scheduler(app.handle().clone());
            let sync_on_start = app
                .state::<AppState>()
                .config
                .lock()
                .map(|config| config.sync_on_start)
                .unwrap_or(false);
            if sync_on_start {
                start_initial_sync(app.handle().clone());
            }
            if app
                .state::<AppState>()
                .config
                .lock()
                .map(|x| x.auto_download)
                .unwrap_or(false)
            {
                start_download_worker(app.handle().clone());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_settings,
            list_plugins,
            save_plugin,
            remove_plugin,
            set_plugin_enabled,
            sync_now,
            list_tasks,
            enqueue_download,
            start_download,
            cancel_download,
            redownload_download,
            check_yt_dlp,
            get_sync_status,
            open_login_window,
            export_webview_cookies,
            get_cookie_status,
            import_bilibili_favorites
        ])
        .run(tauri::generate_context!())
        .expect("error while running FavFetch");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(id: &str, url: &str) -> PluginSource {
        PluginSource {
            id: id.into(),
            name: id.into(),
            enabled: true,
            adapter: "yt-dlp".into(),
            url: url.into(),
        }
    }

    fn plugin(login_url: &str, sources: Vec<PluginSource>) -> PluginInfo {
        PluginInfo {
            schema_version: PLUGIN_SCHEMA_VERSION,
            id: "example".into(),
            name: "Example".into(),
            site: "example.com".into(),
            description: String::new(),
            enabled: true,
            proxy: true,
            login_url: login_url.into(),
            sources,
            builtin: false,
        }
    }

    #[test]
    fn yt_dlp_args_include_saved_cookie_file_and_proxy_without_shell_interpolation() {
        let config = AppConfig {
            proxy: "socks5://127.0.0.1:1080".into(),
            ..AppConfig::default()
        };
        let plugin = plugin("", vec![]);
        let args = plugin_yt_dlp_args(
            &config,
            &plugin,
            Some(Path::new("C:\\Fav Fetch\\cookies.txt")),
            &["--flat-playlist", "https://example.com/likes"],
        );
        assert_eq!(
            args,
            vec![
                "--cookies",
                "C:\\Fav Fetch\\cookies.txt",
                "--proxy",
                "socks5://127.0.0.1:1080",
                "--flat-playlist",
                "https://example.com/likes"
            ]
        );
    }

    #[test]
    fn plugin_without_login_url_can_use_direct_connection() {
        let config = AppConfig::default();
        let plugin = plugin("", vec![]);
        assert_eq!(
            plugin_yt_dlp_args(&config, &plugin, None, &["video-url"]),
            vec!["video-url"]
        );
    }

    #[test]
    fn plugin_proxy_flag_controls_use_of_global_proxy() {
        let config = AppConfig {
            proxy: "http://global.example:8080".into(),
            ..AppConfig::default()
        };
        let mut plugin = plugin("", vec![]);
        plugin.proxy = false;
        assert_eq!(
            plugin_yt_dlp_args(&config, &plugin, None, &["video-url"]),
            vec!["video-url"]
        );
        plugin.proxy = true;
        assert_eq!(
            plugin_yt_dlp_args(&config, &plugin, None, &["video-url"]),
            vec!["--proxy", "http://global.example:8080", "video-url"]
        );
    }

    #[test]
    fn output_parser_ignores_noise_and_preserves_tabs_in_urls_field() {
        let items = parse_video_items(
            "abc\tA title\thttps://example.com/watch?v=abc\ninvalid\nxyz\t\thttps://example.com/xyz\n",
            "example",
            "example.com",
            "likes",
            "Likes",
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "A title");
        assert_eq!(items[1].title, "xyz");
        assert_eq!(items[1].plugin_id, "example");
        assert_eq!(items[0].source_id, "likes");
    }

    #[test]
    fn json_output_parser_uses_real_title_and_replaces_missing_metadata() {
        let items = parse_video_items(
            concat!(
                r#"{"id":"BV1real","title":"A real title","webpage_url":"https://example.com/video/BV1real"}"#,
                "\n",
                r#"{"id":"BV1missing","title":"NA","webpage_url":"https://example.com/video/BV1missing"}"#,
            ),
            "example",
            "example.com",
            "likes",
            "Likes",
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "A real title");
        assert_eq!(items[1].title, "BV1missing");
    }

    #[test]
    fn download_output_title_ignores_missing_metadata() {
        assert_eq!(
            printed_download_title(b"\nA real downloaded title\n"),
            Some("A real downloaded title".into())
        );
        assert_eq!(printed_download_title(b"NA\n"), None);
    }

    #[test]
    fn downloaded_file_name_can_restore_missing_task_title() {
        let root = std::env::temp_dir().join(format!("favfetch-title-{}", Uuid::new_v4()));
        let task = DownloadTask {
            id: "task-1".into(),
            video: VideoItem {
                id: "BV1title".into(),
                title: "NA".into(),
                url: "https://example.com/video/BV1title".into(),
                plugin_id: "example".into(),
                site: "example.com".into(),
                source_id: "likes".into(),
                source_name: "Likes".into(),
            },
            status: TaskStatus::Completed,
            error: None,
            force_overwrite: false,
        };
        let directory = source_directory_for_task(&root, &task);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("A saved title [BV1title].mp4"), []).unwrap();
        assert_eq!(
            downloaded_title_for_task(&root, &task),
            Some("A saved title".into())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn validates_supported_proxy_schemes() {
        let mut config = AppConfig::default();
        config.proxy = "socks5h://localhost:1080".into();
        assert!(validate_config(&config).is_ok());
        config.proxy = "ftp://localhost".into();
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn validates_api_rate_limit_upper_bound() {
        let mut config = AppConfig::default();
        config.api_rate_limit_ms = 3_600_001;
        assert!(validate_config(&config).is_err());
        config.api_rate_limit_ms = 3_600_000;
        assert!(validate_config(&config).is_ok());
    }

    fn queue_task(site: &str, source: &str, status: TaskStatus) -> DownloadTask {
        DownloadTask {
            id: source.into(),
            video: VideoItem {
                id: source.into(),
                title: source.into(),
                url: format!("https://{site}/{source}"),
                plugin_id: source.into(),
                site: site.into(),
                source_id: source.into(),
                source_name: source.into(),
            },
            status,
            error: None,
            force_overwrite: false,
        }
    }

    #[test]
    fn site_concurrency_is_shared_by_sources_and_independent_between_sites() {
        let config: AppConfig = serde_json::from_str(r#"{"auto_download":false}"#).unwrap();
        let tasks = [
            queue_task("Example.com.", "likes", TaskStatus::Downloading),
            queue_task("example.com", "favorites", TaskStatus::Queued),
            queue_task("other.com", "watch-later", TaskStatus::Queued),
        ];
        assert!(matches!(
            select_download(&tasks, &config.site_download_limits, &BTreeMap::new(), 0),
            DownloadSelection::Ready(2, site) if site == "other.com"
        ));

        let limit = SiteDownloadLimits {
            concurrent: 2,
            per_hour: 0,
        };
        let limits = BTreeMap::from([("example.com".into(), limit)]);
        assert!(matches!(
            select_download(&tasks, &limits, &BTreeMap::new(), 0),
            DownloadSelection::Ready(1, site) if site == "example.com"
        ));
    }

    #[test]
    fn hourly_limit_recovers_after_restart_and_uses_a_rolling_window() {
        let root = std::env::temp_dir().join(format!("favfetch-quota-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join(DOWNLOAD_HISTORY_FILE);
        write_atomically(&path, br#"{"example.com":[2000]}"#).unwrap();
        write_atomically(&path, br#"{"example.com":[2000,3000,1000]}"#).unwrap();
        let history = load_download_history(&path).unwrap();
        fs::remove_dir_all(root).unwrap();

        let tasks = [queue_task("example.com", "favorites", TaskStatus::Queued)];
        let limit = SiteDownloadLimits {
            concurrent: 4,
            per_hour: 2,
        };
        let limits = BTreeMap::from([("example.com".into(), limit)]);
        assert!(matches!(
            select_download(&tasks, &limits, &history, 2000 + DOWNLOAD_WINDOW_MS - 1),
            DownloadSelection::Waiting(Some(1))
        ));
        assert!(matches!(
            select_download(&tasks, &limits, &history, 2000 + DOWNLOAD_WINDOW_MS),
            DownloadSelection::Ready(0, _)
        ));
        assert!(matches!(
            select_download(&tasks, &BTreeMap::new(), &history, 3000),
            DownloadSelection::Ready(0, _)
        ));
    }

    #[test]
    fn plugin_and_source_ids_are_safe_file_names() {
        let valid = plugin(
            "https://example.com/",
            vec![source("my-source_2", "https://example.com/likes")],
        );
        assert!(validate_plugin(&valid).is_ok());
        let mut invalid = valid;
        invalid.id = "../escape".into();
        assert!(validate_plugin(&invalid).is_err());
    }

    #[test]
    fn source_directory_contains_site_and_favorite_identity() {
        let path = source_directory(
            Path::new("D:\\Videos"),
            "bilibili",
            "bilibili.com",
            "folder-1",
            "My Favorites",
        );
        assert_eq!(
            path,
            Path::new("D:\\Videos")
                .join("bilibili.com")
                .join("My Favorites [folder-1]")
        );
    }

    #[test]
    fn canceled_status_uses_stable_wire_value() {
        assert_eq!(
            serde_json::to_string(&TaskStatus::Canceled).unwrap(),
            "\"canceled\""
        );
    }

    #[test]
    fn bilibili_url_requires_uid_and_folder_id_in_url() {
        assert!(is_bilibili_collection_url(
            "https://space.bilibili.com/675045771/favlist?fid=1050852471"
        ));
        assert!(!is_bilibili_collection_url(
            "https://space.bilibili.com/0/favlist?fid=1050852471"
        ));
        assert!(!is_bilibili_collection_url(
            "https://space.bilibili.com/675045771/favlist?fid=not-a-number"
        ));
    }

    #[test]
    fn bilibili_folder_id_maps_to_url_fid() {
        let folder = BilibiliFolder {
            id: 1050852471,
            title: "Default folder".into(),
        };
        let source = folder_source(675045771, &folder);
        assert_eq!(source.id, "bilibili-folder-1050852471");
        assert_eq!(
            source.url,
            "https://space.bilibili.com/675045771/favlist?fid=1050852471"
        );
    }

    #[test]
    fn bilibili_sources_merge_without_duplicates_and_preserve_disabled_state() {
        let existing = vec![
            PluginSource {
                id: "bilibili-folder-1".into(),
                name: "Old name".into(),
                enabled: false,
                adapter: "yt-dlp".into(),
                url: "https://space.bilibili.com/1/favlist?fid=1".into(),
            },
            source("manual", "https://example.com/likes"),
        ];
        let imported = vec![
            PluginSource {
                id: "bilibili-folder-1".into(),
                name: "New name".into(),
                enabled: true,
                adapter: "yt-dlp".into(),
                url: "https://space.bilibili.com/2/favlist?fid=1".into(),
            },
            PluginSource {
                id: "bilibili-folder-2".into(),
                name: "Folder 2".into(),
                enabled: true,
                adapter: "yt-dlp".into(),
                url: "https://space.bilibili.com/2/favlist?fid=2".into(),
            },
        ];
        let merged = merge_bilibili_sources(&existing, imported);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].id, "manual");
        assert_eq!(merged[1].name, "New name");
        assert!(!merged[1].enabled);
    }

    #[test]
    fn netscape_cookie_serialization_uses_expected_columns_without_logging_values() {
        let cookies = vec![CookieRecord {
            domain: ".example.com".into(),
            include_subdomains: true,
            path: "/".into(),
            secure: true,
            expires: 1_700_000_000,
            name: "session".into(),
            value: "secret".into(),
        }];
        let output = netscape_cookie_text(&cookies);
        assert!(output.starts_with("# Netscape HTTP Cookie File\n"));
        assert!(output.contains(".example.com\tTRUE\t/\tTRUE\t1700000000\tsession\tsecret\n"));
        assert_eq!(cookie_header(&cookies), "session=secret");
    }
}
