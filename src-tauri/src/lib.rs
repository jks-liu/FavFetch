use serde::{Deserialize, Serialize};
use std::{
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
use tauri::{AppHandle, Emitter, Manager, State};
use thiserror::Error;
use uuid::Uuid;

const CONFIG_FILE: &str = "config.json";
const TASKS_FILE: &str = "tasks.json";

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
    pub cookie_browser: String,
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
            cookie_browser: "chrome".into(),
            yt_dlp_path: "yt-dlp".into(),
            auto_download: true,
            enabled_plugins: vec!["youtube".into(), "bilibili".into()],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub site: String,
    pub collection_url: String,
    pub enabled: bool,
    pub builtin: bool,
    #[serde(default)]
    pub description: String,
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

fn builtin_plugins(config: &AppConfig) -> Vec<PluginInfo> {
    vec![
        PluginInfo {
            id: "youtube".into(),
            name: "YouTube".into(),
            site: "youtube.com".into(),
            collection_url: "https://www.youtube.com/playlist?list=LL".into(),
            enabled: config.enabled_plugins.iter().any(|x| x == "youtube"),
            builtin: true,
            description: "Sync videos in your YouTube Likes playlist".into(),
        },
        PluginInfo {
            id: "bilibili".into(),
            name: "Bilibili".into(),
            site: "bilibili.com".into(),
            collection_url: "https://space.bilibili.com/0/favlist".into(),
            enabled: config.enabled_plugins.iter().any(|x| x == "bilibili"),
            builtin: true,
            description: "Sync videos from your Bilibili favorites".into(),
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
        let Ok(mut plugin) = serde_json::from_str::<PluginInfo>(&content) else {
            continue;
        };
        plugin.builtin = false;
        plugin.enabled = config.enabled_plugins.iter().any(|x| x == &plugin.id);
        result.push(plugin);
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
    let proxy = config.proxy.trim().to_ascii_lowercase();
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
    if !config.cookie_browser.trim().is_empty() && config.cookie_browser != "none" {
        args.push("--cookies-from-browser".into());
        args.push(config.cookie_browser.clone());
    }
    if !config.proxy.trim().is_empty() {
        args.push("--proxy".into());
        args.push(config.proxy.clone());
    }
    args.extend(extra.iter().map(|x| (*x).to_string()));
    args
}

fn run_yt_dlp(config: &AppConfig, args: &[String]) -> Result<std::process::Output, AppError> {
    let configured = config.yt_dlp_path.trim().trim_matches('"').to_string();
    match Command::new(&configured).args(args).output() {
        Ok(output) => Ok(output),
        Err(primary_error) => {
            // A pip installation may expose yt-dlp only as a Python module,
            // especially when the desktop app was started before PATH changed.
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

fn fetch_plugin(config: &AppConfig, plugin: &PluginInfo) -> Result<Vec<VideoItem>, AppError> {
    if plugin.collection_url.contains("space.bilibili.com/0") {
        return Err(AppError::Message(
            "Set your Bilibili favorites URL in the plugin settings before syncing".into(),
        ));
    }
    let extra = [
        "--flat-playlist",
        "--ignore-errors",
        "--print",
        "%(id)s\t%(title)s\t%(webpage_url)s",
        &plugin.collection_url,
    ];
    let args = yt_dlp_args(config, &extra);
    let output = run_yt_dlp(config, &args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(AppError::Message(if stderr.is_empty() {
            "yt-dlp failed while reading the collection".into()
        } else {
            stderr
        }));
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
    fs::create_dir_all(&config.download_dir)?;
    let output_template = Path::new(&config.download_dir)
        .join("%(title)s [%(id)s].%(ext)s")
        .to_string_lossy()
        .to_string();
    let extra = ["--no-playlist", "--output", &output_template, &video.url];
    let args = yt_dlp_args(&config, &extra);
    let result = run_yt_dlp(&config, &args);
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
            task.error = Some(String::from_utf8_lossy(&output.stderr).trim().to_string());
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

fn validate_plugin(plugin: &PluginInfo) -> Result<(), AppError> {
    if plugin.id.is_empty()
        || !plugin
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(AppError::Message(
            "Plugin ID may only contain letters, numbers, hyphens, and underscores".into(),
        ));
    }
    if plugin.name.trim().is_empty() {
        return Err(AppError::Message("Plugin name cannot be empty".into()));
    }
    if !plugin.collection_url.starts_with("https://")
        && !plugin.collection_url.starts_with("http://")
    {
        return Err(AppError::Message(
            "Collection URL must start with http:// or https://".into(),
        ));
    }
    Ok(())
}

#[tauri::command]
fn save_plugin(
    state: State<'_, AppState>,
    mut plugin: PluginInfo,
) -> Result<Vec<PluginInfo>, AppError> {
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
    save_config(&state, &config)?;
    Ok(snapshot)
}

#[tauri::command]
fn remove_plugin(
    state: State<'_, AppState>,
    plugin_id: String,
) -> Result<Vec<PluginInfo>, AppError> {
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
    let path = state
        .app_data_dir
        .join("plugins")
        .join(format!("{}.json", plugin_id));
    if path.exists() {
        fs::remove_file(path)?;
    }
    let snapshot = plugins.clone();
    drop(plugins);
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
    for plugin in plugins.iter_mut() {
        if plugin.id == plugin_id {
            plugin.enabled = enabled;
        }
    }
    Ok(plugins.clone())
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
        match fetch_plugin(&config, &plugin) {
            Ok(items) => {
                let mut tasks = state
                    .tasks
                    .lock()
                    .map_err(|_| AppError::Message("Task lock poisoned".into()))?;
                for video in &items {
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
                save_tasks(state, &tasks)?;
                results.push(SyncResult {
                    plugin_id: plugin.id,
                    items,
                    error: None,
                });
            }
            Err(error) => results.push(SyncResult {
                plugin_id: plugin.id,
                items: Vec::new(),
                error: Some(error.to_string()),
            }),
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

#[tauri::command]
fn check_yt_dlp(state: State<'_, AppState>) -> Result<String, AppError> {
    let config = state
        .config
        .lock()
        .map_err(|_| AppError::Message("Config lock poisoned".into()))?
        .clone();
    let output = Command::new(&config.yt_dlp_path)
        .arg("--version")
        .output()
        .map_err(|e| AppError::Message(format!("yt-dlp is unavailable: {}", e)))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().into())
    } else {
        Err(AppError::Message("yt-dlp is unavailable".into()))
    }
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
            check_yt_dlp
        ])
        .run(tauri::generate_context!())
        .expect("error while running FavFetch");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yt_dlp_args_include_browser_and_proxy_without_shell_interpolation() {
        let config = AppConfig {
            proxy: "socks5://127.0.0.1:1080".into(),
            cookie_browser: "firefox".into(),
            ..AppConfig::default()
        };
        let args = yt_dlp_args(&config, &["--flat-playlist", "https://example.com/likes"]);
        assert_eq!(
            args,
            vec![
                "--cookies-from-browser",
                "firefox",
                "--proxy",
                "socks5://127.0.0.1:1080",
                "--flat-playlist",
                "https://example.com/likes"
            ]
        );
    }

    #[test]
    fn yt_dlp_args_allow_cookieless_direct_connections() {
        let config = AppConfig {
            cookie_browser: "none".into(),
            ..AppConfig::default()
        };
        let args = yt_dlp_args(&config, &["video-url"]);
        assert_eq!(args, vec!["video-url"]);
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
    fn plugin_ids_are_safe_file_names() {
        let valid = PluginInfo {
            id: "my-site_2".into(),
            name: "Site".into(),
            site: "example.com".into(),
            collection_url: "https://example.com/likes".into(),
            enabled: true,
            builtin: false,
            description: String::new(),
        };
        assert!(validate_plugin(&valid).is_ok());
        let mut invalid = valid;
        invalid.id = "../escape".into();
        assert!(validate_plugin(&invalid).is_err());
    }
}
