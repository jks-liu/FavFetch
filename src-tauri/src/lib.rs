use reqwest::Client;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use thiserror::Error;
use url::Url;
use uuid::Uuid;

const CONFIG_FILE: &str = "config.json";
const TASKS_FILE: &str = "tasks.json";
const PLUGIN_SCHEMA_VERSION: u32 = 2;
const COOKIE_DIRECTORY: &str = "cookies";
const WEBVIEW_DIRECTORY: &str = "webviews";
const AUTH_LABEL_PREFIX: &str = "auth-";
const BILIBILI_LOGIN_URL: &str = "https://space.bilibili.com/";
const BILIBILI_URL_HINT: &str = "https://space.bilibili.com/<uid>/favlist?fid=<folder_id>";

fn default_auto_download() -> bool {
    true
}

#[derive(Debug, Error)]
enum AppError {
    #[error("{0}")]
    Message(String),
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
            enabled_plugins: vec!["youtube".into()],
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
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Queued,
    Downloading,
    Completed,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadTask {
    pub id: String,
    pub video: VideoItem,
    pub status: TaskStatus,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncResult {
    pub plugin_id: String,
    pub source_id: String,
    pub source_name: String,
    pub items: Vec<VideoItem>,
    pub error: Option<String>,
}

pub struct AppState {
    pub config: Mutex<AppConfig>,
    pub plugins: Mutex<Vec<PluginInfo>>,
    pub tasks: Mutex<Vec<DownloadTask>>,
    pub worker_running: AtomicBool,
    pub app_data_dir: PathBuf,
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
    fs::write(config_path(state), serde_json::to_vec_pretty(config)?)?;
    Ok(())
}

fn save_tasks(state: &AppState, tasks: &[DownloadTask]) -> Result<(), AppError> {
    fs::create_dir_all(&state.app_data_dir)?;
    fs::write(
        state.app_data_dir.join(TASKS_FILE),
        serde_json::to_vec_pretty(tasks)?,
    )?;
    Ok(())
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
    if config.yt_dlp_path.trim().is_empty() {
        return Err(AppError::Message("yt-dlp command cannot be empty".into()));
    }
    validate_proxy(&config.proxy)?;
    Ok(())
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

fn run_yt_dlp(config: &AppConfig, args: &[String]) -> Result<std::process::Output, AppError> {
    let configured = config.yt_dlp_path.trim().trim_matches('"').to_string();
    match Command::new(&configured).args(args).output() {
        Ok(output) => Ok(output),
        Err(primary_error) => {
            let mut fallback_output = None;
            for python in ["py", "python", "python3"] {
                let mut fallback_args = vec!["-m".to_string(), "yt_dlp".to_string()];
                fallback_args.extend(args.iter().cloned());
                if let Ok(output) = Command::new(python).args(&fallback_args).output() {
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
    let cookie_file = plugin_cookie_file(app_data_dir, plugin)?;
    let extra = [
        "--flat-playlist",
        "--ignore-errors",
        "--print",
        "%(id)s\t%(title)s\t%(webpage_url)s",
        &source.url,
    ];
    let args = plugin_yt_dlp_args(config, plugin, cookie_file.as_deref(), &extra);
    let output = run_yt_dlp(config, &args)?;
    if !output.status.success() {
        return Err(AppError::Message(browser_cookie_error_message(
            &String::from_utf8_lossy(&output.stderr),
        )));
    }
    Ok(parse_video_items(
        &String::from_utf8_lossy(&output.stdout),
        &plugin.id,
    ))
}

fn parse_video_items(text: &str, plugin_id: &str) -> Vec<VideoItem> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let id = fields.next()?.trim();
            let title = fields.next()?.trim();
            let url = fields.next()?.trim();
            if id.is_empty() || url.is_empty() {
                return None;
            }
            Some(VideoItem {
                id: id.into(),
                title: if title.is_empty() {
                    id.into()
                } else {
                    title.into()
                },
                url: url.into(),
                plugin_id: plugin_id.into(),
            })
        })
        .collect()
}

fn download_task(state: &AppState, task_id: &str) -> Result<(), AppError> {
    let (config, video) = {
        let config = state
            .config
            .lock()
            .map_err(|_| AppError::Message("Config lock poisoned".into()))?
            .clone();
        let mut tasks = state
            .tasks
            .lock()
            .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
        let task = tasks
            .iter_mut()
            .find(|x| x.id == task_id)
            .ok_or_else(|| AppError::Message("Task not found".into()))?;
        task.status = TaskStatus::Downloading;
        task.error = None;
        let video = task.video.clone();
        save_tasks(state, &tasks)?;
        (config, video)
    };
    let plugin = state
        .plugins
        .lock()
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))?
        .iter()
        .find(|plugin| plugin.id == video.plugin_id)
        .cloned();
    fs::create_dir_all(&config.download_dir)?;
    let output_template = Path::new(&config.download_dir)
        .join("%(title)s [%(id)s].%(ext)s")
        .to_string_lossy()
        .to_string();
    let extra = ["--no-playlist", "--output", &output_template, &video.url];
    let result = match plugin.as_ref() {
        Some(plugin) => plugin_cookie_file(&state.app_data_dir, plugin)
            .map(|cookie_file| plugin_yt_dlp_args(&config, plugin, cookie_file.as_deref(), &extra))
            .and_then(|args| run_yt_dlp(&config, &args)),
        None => run_yt_dlp(&config, &yt_dlp_args(&config, &extra)),
    };
    let mut tasks = state
        .tasks
        .lock()
        .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
    let task = tasks
        .iter_mut()
        .find(|x| x.id == task_id)
        .ok_or_else(|| AppError::Message("Task not found".into()))?;
    match result {
        Ok(output) if output.status.success() => {
            task.status = TaskStatus::Completed;
        }
        Ok(output) => {
            task.status = TaskStatus::Failed;
            task.error = Some(browser_cookie_error_message(&String::from_utf8_lossy(
                &output.stderr,
            )));
        }
        Err(error) => {
            task.status = TaskStatus::Failed;
            task.error = Some(error.to_string());
        }
    }
    save_tasks(state, &tasks)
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
fn save_settings(state: State<'_, AppState>, config: AppConfig) -> Result<AppConfig, AppError> {
    validate_config(&config)?;
    save_config(&state, &config)?;
    *state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))? = config.clone();
    let mut plugins = state
        .plugins
        .lock()
        .map_err(|_| AppError::Message("Plugin lock poisoned".into()))?;
    for plugin in plugins.iter_mut() {
        plugin.enabled = config.enabled_plugins.iter().any(|x| x == &plugin.id);
    }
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
    Ok(plugins.clone())
}

fn add_sync_items_to_tasks(state: &AppState, items: &[VideoItem]) -> Result<(), AppError> {
    let mut tasks = state
        .tasks
        .lock()
        .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
    for video in items {
        if let Some(task) = tasks.iter_mut().find(|task| task.video.url == video.url) {
            if matches!(task.status, TaskStatus::Failed) {
                task.status = TaskStatus::Queued;
                task.error = None;
            }
        } else {
            tasks.push(DownloadTask {
                id: Uuid::new_v4().to_string(),
                video: video.clone(),
                status: TaskStatus::Queued,
                error: None,
            });
        }
    }
    save_tasks(state, &tasks)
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
                    add_sync_items_to_tasks(state, &items)?;
                    results.push(SyncResult {
                        plugin_id: plugin.id.clone(),
                        source_id: source.id,
                        source_name: source.name,
                        items,
                        error: None,
                    });
                }
                Err(error) => results.push(SyncResult {
                    plugin_id: plugin.id.clone(),
                    source_id: source.id,
                    source_name: source.name,
                    items: Vec::new(),
                    error: Some(error.to_string()),
                }),
            }
        }
    }
    Ok(results)
}

fn start_download_worker(app: AppHandle) {
    let state = app.state::<AppState>();
    if state
        .worker_running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    thread::spawn(move || {
        loop {
            let next_id = app.state::<AppState>().tasks.lock().ok().and_then(|tasks| {
                tasks
                    .iter()
                    .find(|task| matches!(task.status, TaskStatus::Queued))
                    .map(|task| task.id.clone())
            });
            let Some(task_id) = next_id else { break };
            let _ = download_task(&app.state::<AppState>(), &task_id);
            if let Ok(tasks) = app.state::<AppState>().tasks.lock() {
                let _ = app.emit("tasks-changed", tasks.clone());
            }
        }
        app.state::<AppState>()
            .worker_running
            .store(false, Ordering::SeqCst);
    });
}

#[tauri::command]
fn sync_now(app: AppHandle, state: State<'_, AppState>) -> Result<Vec<SyncResult>, AppError> {
    let results = sync_all(&state)?;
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
    };
    let mut tasks = state
        .tasks
        .lock()
        .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
    tasks.push(task.clone());
    save_tasks(&state, &tasks)?;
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

fn check_yt_dlp_version(config: &AppConfig) -> Result<String, AppError> {
    let configured = config.yt_dlp_path.trim().trim_matches('"');
    match Command::new(configured).arg("--version").output() {
        Ok(output) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).trim().into())
        }
        Ok(_) | Err(_) => {
            for python in ["py", "python", "python3"] {
                let output = Command::new(python)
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
    fs::write(path, netscape_cookie_text(cookies))?;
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
) -> Result<T, AppError> {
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
    let nav: BilibiliNavData =
        bilibili_api(&client, nav_url, &cookie_header_value, BILIBILI_LOGIN_URL).await?;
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

fn initialise_state(app: &tauri::App) -> AppState {
    let app_data_dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| PathBuf::from(".favfetch"));
    let config = fs::read_to_string(app_data_dir.join(CONFIG_FILE))
        .ok()
        .and_then(|x| serde_json::from_str(&x).ok())
        .unwrap_or_default();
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
    let mut tasks: Vec<DownloadTask> = fs::read_to_string(app_data_dir.join(TASKS_FILE))
        .ok()
        .and_then(|x| serde_json::from_str(&x).ok())
        .unwrap_or_default();
    for task in &mut tasks {
        if matches!(task.status, TaskStatus::Downloading) {
            task.status = TaskStatus::Queued;
        }
    }
    AppState {
        config: Mutex::new(config),
        plugins: Mutex::new(plugins),
        tasks: Mutex::new(tasks),
        worker_running: AtomicBool::new(false),
        app_data_dir,
    }
}

fn scheduler(app: AppHandle) {
    thread::spawn(move || loop {
        let minutes = app
            .state::<AppState>()
            .config
            .lock()
            .map(|x| x.interval_minutes.max(1))
            .unwrap_or(30);
        thread::sleep(Duration::from_secs(minutes * 60));
        let state = app.state::<AppState>();
        if let Ok(results) = sync_all(&state) {
            let auto_download = state
                .config
                .lock()
                .map(|config| config.auto_download)
                .unwrap_or(false);
            let _ = app.emit("sync-complete", results);
            if auto_download {
                start_download_worker(app.clone());
            }
        }
    });
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let state = initialise_state(app);
            app.manage(state);
            scheduler(app.handle().clone());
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
            check_yt_dlp,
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
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "A title");
        assert_eq!(items[1].title, "xyz");
        assert_eq!(items[1].plugin_id, "example");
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
