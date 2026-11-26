const fallback = {
  config: { language: "zh-CN", download_dir: "./downloads", interval_minutes: 30, proxy: "", yt_dlp_path: "yt-dlp", auto_download: true, log_level: "info", sync_on_start: false, api_rate_limit_ms: 1000, download_rate_limit_kbps: 0, site_download_limits: {}, enabled_plugins: ["youtube", "bilibili"] },
  plugins: [
    { schema_version: 2, id: "youtube", name: "YouTube", site: "youtube.com", login_url: "https://www.youtube.com/", proxy: true, description: "Sync videos in your YouTube Likes playlist", sources: [{ id: "youtube-likes", name: "Liked videos", enabled: true, adapter: "yt-dlp", url: "https://www.youtube.com/playlist?list=LL" }], enabled: true, builtin: true },
    { schema_version: 2, id: "bilibili", name: "Bilibili", site: "bilibili.com", login_url: "https://space.bilibili.com/", proxy: true, description: "Sync videos from your Bilibili favorites", sources: [], enabled: true, builtin: true }
  ],
  tasks: []
};
const state = { ...fallback, lang: localStorage.getItem("favfetch-language") || "zh-CN", cookieStatuses: {}, syncSchedule: { active: false, nextSyncAt: null, loading: false, lastRefresh: 0 }, taskView: { search: "", status: "all", page: 1, pageSize: 50, selectedSource: null, visibleSource: null, expandedSites: new Map() } };
const ytCheckState = { generation: 0 };
let dialogPluginId = "";

const translations = {
  "zh-CN": {
    siteDownloadLimits: "站点下载限制", parallelDownloads: "并行下载数", hourlyDownloads: "每小时视频数", siteDownloadLimitsHelp: "同一站点的所有来源共享限制。默认并行下载 1 个。每小时上限统计过去一小时内启动的下载，达到上限后继续排队，0 表示不限。",
    dashboard: "仪表盘", plugins: "站点插件", settings: "设置", schedulerReady: "自动同步已启用", schedulerInactive: "定时同步未启动", checking: "检查 yt-dlp...", ready: "yt-dlp 已就绪", unavailable: "yt-dlp 不可用", ytInstallTitle: "未检测到 yt-dlp", ytInstallBody: "FavFetch 需要 yt-dlp 才能读取收藏并下载视频。请安装后重试。", windowsInstall: "Windows", macInstall: "macOS / Linux", ytDocs: "查看官方安装文档", retryCheck: "重新检查", welcomeKicker: "收藏内容自动归档", welcomeTitle: "把喜欢的视频，留在自己的设备上。", welcomeBody: "FavFetch 会定期读取站点收藏，并将新内容加入下载队列。", syncNow: "立即同步", syncing: "同步中...", syncingSoon: "同步即将开始...", nextSyncCountdown: "下次同步：{time}", scheduleInactive: "定时同步尚未启动", queued: "待处理", queuedCaption: "等待下载", completed: "已完成", completedCaption: "已保存到本地", enabledSites: "已启用站点", enabledSitesCaption: "正在监控收藏", downloadQueue: "下载队列", refresh: "刷新", emptyQueue: "队列为空。点击“立即同步”查找新收藏。", noMatchingTasks: "没有符合当前筛选条件的视频。", taskSearch: "搜索标题、地址或收藏夹", collectionLevel: "网站", untitledVideo: "未命名视频", pluginsTitle: "站点插件", pluginsSubtitle: "每个插件可以管理多个收藏来源。", pluginNote: "自定义插件使用 schema v2 JSON，保存在应用数据目录的 plugins 文件夹。", settingsTitle: "设置", settingsSubtitle: "下载位置、代理和同步频率。", language: "界面语言", downloadDir: "下载目录", proxy: "代理", proxyHelp: "留空表示直连，支持 http、https 和 socks5。", interval: "自动同步间隔（分钟）", syncOnStart: "打开软件时立即同步", syncOnStartHelp: "启动后立即执行一次同步，并开启定时同步。", autoDownload: "自动下载新收藏", autoDownloadHelp: "同步发现新视频后立即在后台下载。", apiRateLimit: "网站 API 请求间隔（毫秒）", apiRateLimitHelp: "控制网站请求之间的最短等待时间，0 表示不额外等待。", downloadRateLimit: "视频下载限速（KB/s）", downloadRateLimitHelp: "限制 yt-dlp 下载速度，0 表示不限速。", logLevel: "日志等级", logLevelHelp: "日志保存在应用数据目录的 logs/favfetch.log。", logError: "错误", logWarn: "警告", logInfo: "信息", logDebug: "调试", logTrace: "跟踪", logOff: "关闭", ytPath: "yt-dlp 命令", save: "保存", saved: "设置已保存", syncDone: "同步完成：发现 {count} 个视频。", syncError: "同步完成，但部分站点返回错误", sourceError: "{source}: {error}", queuedStatus: "待下载", downloading: "下载中", completedStatus: "已完成", canceled: "已取消", failed: "失败", start: "下载", cancelDownload: "取消下载", redownload: "重新下载", previous: "上一页", next: "下一页", pageInfo: "第 {page} / {total} 页 · {count} 个视频", allStatuses: "全部状态", addPlugin: "添加插件", editPlugin: "编辑插件", pluginId: "插件 ID", pluginName: "名称", pluginSite: "站点域名", loginUrl: "登录页面 URL", loginUrlHelp: "应用会在独立登录窗口中保存这个站点的登录状态。", useSettingsProxy: "使用设置中的代理", pluginProxyHelp: "使用设置页中配置的代理；关闭后该站点直连。", description: "说明", cancel: "取消", remove: "删除", sources: "收藏来源", sourcesHelp: "一个插件可以添加多个地址；每个来源都可以单独启用或停用。", sourceId: "来源 ID", sourceName: "来源名称", sourceUrl: "来源 URL", addSource: "添加来源", removeSource: "移除来源", noSources: "还没有来源。", login: "打开登录", saveCookies: "保存 Cookie", cookiesSaved: "Cookie 已保存", cookiesMissing: "尚未保存 Cookie", cookieHelp: "先在独立窗口完成登录，再点击“保存 Cookie”。Cookie 文件只保存在本机应用数据目录。", importFolders: "导入全部收藏夹", importing: "导入中...", importDone: "收藏夹已导入", importHint: "登录后自动读取当前账号的全部收藏夹。", sourcesCount: "{count} 个来源", enabledSources: "{count} 个已启用", noEnabledSources: "没有启用的来源"
  },
  "en-US": {
    siteDownloadLimits: "Site download limits", parallelDownloads: "Parallel downloads", hourlyDownloads: "Videos per hour", siteDownloadLimitsHelp: "Sources on the same site share these limits. The default is one parallel download. When the hourly limit is reached, tasks wait for earlier starts to leave the one-hour window. 0 means unlimited.",
    dashboard: "Dashboard", plugins: "Site plugins", settings: "Settings", schedulerReady: "Automatic sync enabled", schedulerInactive: "Scheduled sync is inactive", checking: "Checking yt-dlp...", ready: "yt-dlp ready", unavailable: "yt-dlp unavailable", ytInstallTitle: "yt-dlp was not found", ytInstallBody: "FavFetch needs yt-dlp to read collections and download videos. Install it, then try again.", windowsInstall: "Windows", macInstall: "macOS / Linux", ytDocs: "Open the official installation guide", retryCheck: "Check again", welcomeKicker: "AUTOMATED COLLECTION ARCHIVE", welcomeTitle: "Keep the videos you love on your own device.", welcomeBody: "FavFetch checks your site collections and queues new videos for download.", syncNow: "Sync now", syncing: "Syncing...", syncingSoon: "Syncing soon...", nextSyncCountdown: "Next sync: {time}", scheduleInactive: "Scheduled sync has not started", queued: "Queued", queuedCaption: "Waiting to download", completed: "Completed", completedCaption: "Saved locally", enabledSites: "Enabled sites", enabledSitesCaption: "Collections monitored", downloadQueue: "Download queue", refresh: "Refresh", emptyQueue: "Your queue is empty. Sync now to find new favorites.", noMatchingTasks: "No videos match the current filters.", taskSearch: "Search titles, URLs or collections", collectionLevel: "Website", untitledVideo: "Untitled video", pluginsTitle: "Site plugins", pluginsSubtitle: "Each plugin can manage multiple collection sources.", pluginNote: "Custom plugins use schema v2 JSON and are stored in the plugins folder inside the app data directory.", settingsTitle: "Settings", settingsSubtitle: "Download location, proxy and sync frequency.", language: "Interface language", downloadDir: "Download directory", proxy: "Proxy", proxyHelp: "Leave blank for a direct connection. Supports http, https and socks5.", interval: "Automatic sync interval (minutes)", syncOnStart: "Sync immediately when the app starts", syncOnStartHelp: "Run one sync after startup, then enable scheduled sync.", autoDownload: "Download new favorites automatically", autoDownloadHelp: "Start background downloads as soon as a sync finds new videos.", apiRateLimit: "Website API request interval (milliseconds)", apiRateLimitHelp: "Minimum wait between website requests. 0 adds no extra wait.", downloadRateLimit: "Video download limit (KB/s)", downloadRateLimitHelp: "Limit yt-dlp download speed. 0 means unlimited.", logLevel: "Log level", logLevelHelp: "Logs are stored in logs/favfetch.log inside the app data directory.", logError: "Error", logWarn: "Warning", logInfo: "Info", logDebug: "Debug", logTrace: "Trace", logOff: "Off", ytPath: "yt-dlp command", save: "Save", saved: "Settings saved", syncDone: "Sync complete: {count} videos found.", syncError: "Sync finished, but one or more sites returned an error", sourceError: "{source}: {error}", queuedStatus: "Queued", downloading: "Downloading", completedStatus: "Completed", canceled: "Canceled", failed: "Failed", start: "Download", cancelDownload: "Cancel download", redownload: "Download again", previous: "Previous", next: "Next", pageInfo: "Page {page} / {total} · {count} videos", allStatuses: "All statuses", addPlugin: "Add plugin", editPlugin: "Edit plugin", pluginId: "Plugin ID", pluginName: "Name", pluginSite: "Site domain", loginUrl: "Login page URL", loginUrlHelp: "The app stores this site's login state in a dedicated login window.", useSettingsProxy: "Use the proxy from Settings", pluginProxyHelp: "Uses the proxy configured in Settings; when disabled, this site connects directly.", description: "Description", cancel: "Cancel", remove: "Remove", sources: "Collection sources", sourcesHelp: "A plugin can contain multiple collection sources; each source can be enabled or disabled independently.", sourceId: "Source ID", sourceName: "Source name", sourceUrl: "Source URL", addSource: "Add source", removeSource: "Remove source", noSources: "No sources yet.", login: "Open login", saveCookies: "Save cookies", cookiesSaved: "Cookies saved", cookiesMissing: "Cookies not saved", cookieHelp: "Finish signing in in the dedicated window, then click “Save cookies”. The cookie file stays in this app's local data directory.", importFolders: "Import all favorites", importing: "Importing...", importDone: "Favorite folders imported", importHint: "After login, read every favorite folder from the current account.", sourcesCount: "{count} sources", enabledSources: "{count} enabled", noEnabledSources: "No enabled sources"
  }
};

const t = (key, vars = {}) => Object.entries(vars).reduce((s, [k, v]) => s.replace(`{${k}}`, v), (translations[state.lang] || translations["zh-CN"])[key] || key);

const invoke = async (command, args = {}) => {
  const globalInvoke = window.__TAURI__?.core?.invoke;
  const internalInvoke = window.__TAURI_INTERNALS__?.invoke;
  const nativeInvoke = typeof globalInvoke === "function" ? globalInvoke : (typeof internalInvoke === "function" ? internalInvoke : null);
  if (nativeInvoke) return nativeInvoke(command, args);
  if (command === "get_config") return state.config;
  if (command === "list_plugins") return state.plugins;
  if (command === "list_tasks") return state.tasks;
  if (command === "save_settings") { state.config = args.config; return state.config; }
  if (command === "set_plugin_enabled") { state.plugins = state.plugins.map(p => p.id === args.pluginId ? { ...p, enabled: args.enabled } : p); return state.plugins; }
  if (command === "save_plugin") { const index = state.plugins.findIndex(p => p.id === args.plugin.id); if (index >= 0) state.plugins[index] = { ...args.plugin, builtin: state.plugins[index].builtin }; else state.plugins.push(args.plugin); return state.plugins; }
  if (command === "remove_plugin") { state.plugins = state.plugins.filter(p => p.id !== args.pluginId); return state.plugins; }
  if (command === "get_cookie_status") return state.cookieStatuses[args.pluginId] || { saved: false };
  if (command === "export_webview_cookies") { state.cookieStatuses[args.pluginId] = { saved: true }; return state.cookieStatuses[args.pluginId]; }
  if (command === "import_bilibili_favorites") return state.plugins;
  if (command === "open_login_window") return null;
  if (command === "sync_now") return [];
  if (command === "start_download") return state.tasks.find(task => task.id === args.taskId) || null;
  if (command === "cancel_download") {
    const task = state.tasks.find(item => item.id === args.taskId);
    if (task) task.status = "canceled";
    return task || null;
  }
  if (command === "redownload_download") {
    const task = state.tasks.find(item => item.id === args.taskId);
    if (task) { task.status = "queued"; task.error = null; }
    return task || null;
  }
  if (command === "get_sync_status") return { active: state.syncSchedule.active, next_sync_at: state.syncSchedule.nextSyncAt };
  if (command === "check_yt_dlp") throw new Error("yt-dlp is unavailable");
  return null;
};

function applyLanguage() {
  document.documentElement.lang = state.lang;
  document.querySelectorAll("[data-i18n]").forEach((node) => { node.textContent = t(node.dataset.i18n); });
  document.querySelector("#view-title").textContent = t(document.querySelector(".nav-item.active").dataset.view);
  document.querySelector("#task-search").placeholder = t("taskSearch");
  renderTasks();
  renderPlugins();
  renderSyncCountdown();
  if (dialogPluginId) updateDialogCookieStatus(dialogPluginId);
}

function setView(view) {
  document.querySelectorAll(".nav-item").forEach((item) => item.classList.toggle("active", item.dataset.view === view));
  document.querySelectorAll(".view").forEach((item) => item.classList.toggle("active-view", item.id === `${view}-view`));
  document.querySelector("#view-title").textContent = t(view);
}

function taskVideo(task) { return task.video || {}; }

function normalizeSite(value) {
  return String(value || "").trim().replace(/\.+$/, "").replace(/^https?:\/\//, "").replace(/\/+$/, "").replace(/[A-Z]/g, letter => letter.toLowerCase());
}

function taskSourceLabel(task) {
  const video = taskVideo(task);
  const siteKey = normalizeSite(video.site) || normalizeSite(video.plugin_id);
  const source = video.source_name || video.source_id || t("sources");
  const key = JSON.stringify([siteKey, video.plugin_id, video.source_id || video.source_name]);
  return { site: siteKey || t("plugins"), source, siteKey, key };
}

function taskTitle(video) {
  const title = String(video.title || "").trim();
  if (title && !["na", "n/a", "none"].includes(title.toLocaleLowerCase())) return title;
  return video.id || video.url || t("untitledVideo");
}

function taskMatches(task, query, status) {
  if (status !== "all" && task.status !== status) return false;
  if (!query) return true;
  const video = taskVideo(task);
  return [taskTitle(video), video.title, video.url, video.id, video.site, video.source_name, video.source_id, video.plugin_id]
    .filter(Boolean)
    .some(value => String(value).toLocaleLowerCase().includes(query));
}

function taskAction(task) {
  if (task.status === "queued") return { command: "start_download", label: t("start"), icon: "↓" };
  if (task.status === "downloading") return { command: "cancel_download", label: t("cancelDownload"), icon: "×" };
  if (["completed", "canceled", "failed"].includes(task.status)) {
    return { command: "redownload_download", label: t("redownload"), icon: "↻" };
  }
  return null;
}

function taskRowMarkup(task) {
  const video = taskVideo(task);
  const action = taskAction(task);
  const title = taskTitle(video);
  const error = task.error ? `<div class="task-error" title="${escapeHtml(task.error)}">${escapeHtml(task.error)}</div>` : "";
  const button = action ? `<button class="secondary-button task-action" data-command="${action.command}" data-id="${escapeHtml(task.id)}"><span>${action.icon}</span><span>${escapeHtml(action.label)}</span></button>` : "";
  const details = [title, video.id, video.url].filter(Boolean).join("\n");
  return `<div class="task"><div class="task-info"><div class="task-title" title="${escapeHtml(details)}">${escapeHtml(title)}</div>${error}</div><span class="task-status ${escapeHtml(task.status)}">${escapeHtml(statusLabel(task.status))}</span>${button}</div>`;
}

function renderTasks() {
  const tasks = state.tasks || [];
  const view = state.taskView;
  const query = view.search.trim().toLocaleLowerCase();
  document.querySelector("#queued-count").textContent = tasks.filter(x => x.status === "queued" || x.status === "downloading").length;
  document.querySelector("#completed-count").textContent = tasks.filter(x => x.status === "completed").length;
  const filtered = tasks.filter(task => taskMatches(task, query, view.status));
  const empty = document.querySelector("#task-empty");
  const browser = document.querySelector("#task-browser");
  empty.hidden = filtered.length > 0;
  browser.hidden = !filtered.length;
  if (!filtered.length) {
    empty.textContent = t(tasks.length ? "noMatchingTasks" : "emptyQueue");
    return;
  }

  const sites = new Map();
  const sources = new Map();
  filtered.forEach(task => {
    const source = taskSourceLabel(task);
    if (!sites.has(source.siteKey)) sites.set(source.siteKey, { name: source.site, count: 0, sources: [] });
    const site = sites.get(source.siteKey);
    if (!sources.has(source.key)) {
      const folder = { ...source, tasks: [] };
      sources.set(source.key, folder);
      site.sources.push(folder);
    }
    sources.get(source.key).tasks.push(task);
    site.count += 1;
  });
  const selected = sources.get(view.selectedSource) || sources.values().next().value;
  view.selectedSource ??= selected.key;
  if (view.visibleSource !== selected.key) view.page = 1;
  view.visibleSource = selected.key;
  if (!view.expandedSites.has(selected.siteKey)) view.expandedSites.set(selected.siteKey, true);

  const folders = document.querySelector("#task-sites");
  const folderScroll = folders.scrollTop;
  const focusedFolder = folders.contains(document.activeElement) ? document.activeElement.dataset : null;
  folders.innerHTML = [...sites].map(([key, site], index) => {
    const expanded = view.expandedSites.get(key) === true;
    const childrenId = `task-site-${index}`;
    const folderButtons = site.sources.map(folder => `
      <li><button type="button" class="task-folder task-source" data-source="${escapeHtml(folder.key)}"${folder === selected ? ' aria-current="true"' : ""}>
        <span class="task-folder-icon" aria-hidden="true"></span><span class="task-folder-label" title="${escapeHtml(folder.source)}">${escapeHtml(folder.source)}</span><small>${folder.tasks.length}</small>
      </button></li>`).join("");
    return `<li><button type="button" class="task-folder task-site" data-site="${escapeHtml(key)}" aria-controls="${childrenId}" aria-expanded="${expanded}">
        <span class="task-folder-chevron" aria-hidden="true">▸</span><span class="task-folder-label" title="${escapeHtml(site.name)}">${escapeHtml(site.name)}</span><small>${site.count}</small>
      </button><ul id="${childrenId}"${expanded ? "" : " hidden"}>${folderButtons}</ul></li>`;
  }).join("");
  folders.scrollTop = folderScroll;
  if (focusedFolder) {
    const focus = [...folders.querySelectorAll("button")].find(button =>
      focusedFolder.source !== undefined ? button.dataset.source === focusedFolder.source : button.dataset.site === focusedFolder.site
    );
    focus?.focus({ preventScroll: true });
  }

  const pageCount = Math.ceil(selected.tasks.length / view.pageSize);
  view.page = Math.min(Math.max(1, view.page), pageCount);
  const pageTasks = selected.tasks.slice((view.page - 1) * view.pageSize, view.page * view.pageSize);
  const location = `${selected.site} / ${selected.source}`;
  document.querySelector("#task-location").textContent = location;
  document.querySelector("#task-location").title = location;
  const list = document.querySelector("#task-list");
  const pageKey = JSON.stringify([selected.key, view.page, view.pageSize, query, view.status]);
  const taskScroll = view.pageKey === pageKey ? list.scrollTop : 0;
  list.innerHTML = pageTasks.map(taskRowMarkup).join("");
  list.scrollTop = taskScroll;
  view.pageKey = pageKey;
  document.querySelector("#task-page-info").textContent = t("pageInfo", { page: view.page, total: pageCount, count: selected.tasks.length });
  document.querySelector("#task-prev").disabled = view.page <= 1;
  document.querySelector("#task-next").disabled = view.page >= pageCount;
}

function statusLabel(status) { return ({ queued: t("queuedStatus"), downloading: t("downloading"), completed: t("completedStatus"), canceled: t("canceled"), failed: t("failed") })[status] || status; }

function pluginSourceSummary(plugin) {
  const sources = plugin.sources || [];
  const enabled = sources.filter(source => source.enabled).length;
  return `${t("sourcesCount", { count: sources.length })} · ${t("enabledSources", { count: enabled })}`;
}

function cookieStatusLabel(plugin) {
  if (!plugin.login_url) return "";
  return state.cookieStatuses[plugin.id]?.saved ? t("cookiesSaved") : t("cookiesMissing");
}

function renderPlugins() {
  const list = document.querySelector("#plugin-list");
  const plugins = state.plugins || [];
  renderSiteDownloadSettings();
  document.querySelector("#site-count").textContent = plugins.filter(x => x.enabled).length;
  if (!plugins.length) { list.innerHTML = `<div class="empty-state">${escapeHtml(t("noSources"))}</div>`; return; }
  list.innerHTML = plugins.map(plugin => {
    const importButton = plugin.id === "bilibili" ? `<button class="secondary-button plugin-import" data-import="${escapeHtml(plugin.id)}"><span>⇩</span><span>${t("importFolders")}</span></button>` : "";
    const loginButton = plugin.login_url ? `<button class="secondary-button plugin-login" data-login="${escapeHtml(plugin.id)}"><span>↗</span><span>${t("login")}</span></button><button class="secondary-button plugin-save-cookies" data-save-cookie="${escapeHtml(plugin.id)}"><span>▣</span><span>${t("saveCookies")}</span></button>` : "";
    return `<div class="plugin-card"><div class="plugin-icon">${escapeHtml(plugin.name.slice(0, 1))}</div><div class="plugin-info"><div class="plugin-name">${escapeHtml(plugin.name)}</div><div class="plugin-meta-row"><span>${escapeHtml(plugin.site)}</span><span>${escapeHtml(pluginSourceSummary(plugin))}</span>${plugin.login_url ? `<span class="cookie-state ${state.cookieStatuses[plugin.id]?.saved ? "saved" : "missing"}">${escapeHtml(cookieStatusLabel(plugin))}</span>` : ""}</div><div class="plugin-description">${escapeHtml(plugin.description || "")}</div></div><div class="plugin-actions"><div class="plugin-action-row">${loginButton}${importButton}<button class="plugin-edit" data-edit="${escapeHtml(plugin.id)}" title="${escapeHtml(t("editPlugin"))}">✎</button>${plugin.builtin ? "" : `<button class="plugin-remove" data-remove="${escapeHtml(plugin.id)}" title="${escapeHtml(t("remove"))}">×</button>`}<label class="toggle" title="${plugin.enabled ? "Enabled" : "Disabled"}"><input type="checkbox" data-plugin="${escapeHtml(plugin.id)}" ${plugin.enabled ? "checked" : ""}/><span class="slider"></span></label></div></div></div>`;
  }).join("");
  list.querySelectorAll("input[data-plugin]").forEach(input => input.addEventListener("change", async () => { state.plugins = await invoke("set_plugin_enabled", { pluginId: input.dataset.plugin, enabled: input.checked }); renderPlugins(); }));
  list.querySelectorAll("[data-edit]").forEach(button => button.addEventListener("click", () => openPluginDialog(state.plugins.find(plugin => plugin.id === button.dataset.edit))));
  list.querySelectorAll("[data-remove]").forEach(button => button.addEventListener("click", async () => { state.plugins = await invoke("remove_plugin", { pluginId: button.dataset.remove }); renderPlugins(); }));
  list.querySelectorAll("[data-login]").forEach(button => button.addEventListener("click", () => runPluginAction(button, "open_login_window", { pluginId: button.dataset.login })));
  list.querySelectorAll("[data-save-cookie]").forEach(button => button.addEventListener("click", async () => { await runPluginAction(button, "export_webview_cookies", { pluginId: button.dataset.saveCookie }); await loadCookieStatus(button.dataset.saveCookie); renderPlugins(); }));
  list.querySelectorAll("[data-import]").forEach(button => button.addEventListener("click", async () => { await runPluginAction(button, "import_bilibili_favorites", { pluginId: button.dataset.import }); await loadPlugins(); }));
}

function renderSiteDownloadSettings(preserveEdits = true) {
  const table = document.querySelector("#site-download-limits");
  const saved = state.config.site_download_limits || {};
  const edits = preserveEdits ? new Map([...table.rows].map(row => [row.dataset.domain, {
    concurrent: row.querySelector("[data-concurrent]").value,
    per_hour: row.querySelector("[data-hourly]").value
  }])) : new Map();
  const sites = new Set(state.plugins.map(plugin => normalizeSite(plugin.site)).filter(Boolean));
  table.innerHTML = [...sites].sort().map(site => {
    const limits = edits.get(site) || (Object.hasOwn(saved, site) ? saved[site] : {});
    return `<tr data-domain="${escapeHtml(site)}">
      <th scope="row">${escapeHtml(site)}</th>
      <td><input type="number" data-concurrent min="1" max="4294967295" step="1" required value="${escapeHtml(limits.concurrent ?? 1)}" aria-label="${escapeHtml(`${site} · ${t("parallelDownloads")}`)}"></td>
      <td><input type="number" data-hourly min="0" max="4294967295" step="1" required value="${escapeHtml(limits.per_hour ?? 0)}" aria-label="${escapeHtml(`${site} · ${t("hourlyDownloads")}`)}"></td>
    </tr>`;
  }).join("");
}

async function runPluginAction(button, command, args) {
  const original = button.innerHTML;
  button.disabled = true;
  try {
    if (command === "import_bilibili_favorites") button.querySelector("span:last-child").textContent = t("importing");
    await invoke(command, args);
  } catch (error) {
    showPluginError(error);
  } finally {
    button.disabled = false;
    if (button.isConnected) button.innerHTML = original;
  }
}

function showPluginError(error) {
  const dialog = document.querySelector("#plugin-dialog");
  const message = dialog.open ? document.querySelector("#plugin-message") : document.querySelector("#plugin-action-message");
  message.hidden = false;
  message.textContent = String(error);
}

function escapeHtml(value) { return String(value).replace(/[&<>"']/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#039;" }[c])); }

async function loadCookieStatus(pluginId) {
  try { state.cookieStatuses[pluginId] = await invoke("get_cookie_status", { pluginId }); } catch { state.cookieStatuses[pluginId] = { saved: false }; }
}

async function loadConfig() {
  const config = await invoke("get_config");
  if (!config) { await checkYtDlp(); return; }
  state.config = config;
  state.lang = config.language || state.lang;
  document.querySelector("#language").value = config.language;
  document.querySelector("#download-dir").value = config.download_dir;
  document.querySelector("#proxy").value = config.proxy;
  document.querySelector("#interval").value = config.interval_minutes;
  document.querySelector("#auto-download").checked = config.auto_download !== false;
  document.querySelector("#log-level").value = config.log_level || "info";
  document.querySelector("#yt-path").value = config.yt_dlp_path;
  document.querySelector("#sync-on-start").checked = config.sync_on_start === true;
  document.querySelector("#api-rate-limit").value = config.api_rate_limit_ms ?? 1000;
  document.querySelector("#download-rate-limit").value = config.download_rate_limit_kbps ?? 0;
  applyLanguage();
  renderSiteDownloadSettings(false);
  await checkYtDlp();
}

async function loadPlugins() {
  const plugins = await invoke("list_plugins");
  if (plugins) state.plugins = plugins;
  await Promise.all((state.plugins || []).filter(plugin => plugin.login_url).map(plugin => loadCookieStatus(plugin.id)));
  renderPlugins();
}

async function loadTasks() { const tasks = await invoke("list_tasks"); if (tasks) state.tasks = tasks; renderTasks(); }

function formatCountdown(milliseconds) {
  const seconds = Math.max(0, Math.ceil(milliseconds / 1000));
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const remainder = seconds % 60;
  return [hours, minutes, remainder].map(value => String(value).padStart(2, "0")).join(":");
}

function renderSyncCountdown() {
  const countdown = document.querySelector("#next-sync-countdown");
  const schedulerStatus = document.querySelector("#scheduler-status");
  if (!countdown || !schedulerStatus) return;
  const { active, nextSyncAt } = state.syncSchedule;
  if (!active || !nextSyncAt) {
    countdown.textContent = t("scheduleInactive");
    schedulerStatus.textContent = t("schedulerInactive");
    return;
  }
  const remaining = Number(nextSyncAt) * 1000 - Date.now();
  schedulerStatus.textContent = t("schedulerReady");
  if (remaining <= 0) {
    countdown.textContent = t("syncingSoon");
    if (!state.syncSchedule.loading && Date.now() - state.syncSchedule.lastRefresh >= 5000) loadSyncStatus();
    return;
  }
  countdown.textContent = t("nextSyncCountdown", { time: formatCountdown(remaining) });
}

async function loadSyncStatus() {
  if (state.syncSchedule.loading) return;
  state.syncSchedule.loading = true;
  try {
    const status = await invoke("get_sync_status");
    state.syncSchedule.active = Boolean(status?.active);
    state.syncSchedule.nextSyncAt = status?.next_sync_at || null;
  } catch {
    state.syncSchedule.active = false;
    state.syncSchedule.nextSyncAt = null;
  } finally {
    state.syncSchedule.lastRefresh = Date.now();
    state.syncSchedule.loading = false;
    renderSyncCountdown();
  }
}

async function queryYtDlp() {
  try { return await invoke("check_yt_dlp"); } catch { return null; }
}

async function checkYtDlp() {
  const generation = ++ytCheckState.generation;
  const status = document.querySelector("#yt-status");
  const warning = document.querySelector("#yt-warning");
  status.textContent = t("checking");
  status.classList.remove("unavailable");
  warning.hidden = true;
  warning.style.display = "none";
  const version = await queryYtDlp();
  if (generation !== ytCheckState.generation) return;
  if (version) { status.textContent = `${t("ready")} · ${version}`; return; }
  status.textContent = t("unavailable");
  status.classList.add("unavailable");
  warning.hidden = false;
  warning.style.display = "flex";
}

function syncMessage(results) {
  const list = results || [];
  const count = list.reduce((sum, item) => sum + (item.items || []).length, 0);
  const errors = list.filter(item => item.error).map(item => t("sourceError", { source: `${item.plugin_id} / ${item.source_name || t("noEnabledSources")}`, error: item.error }));
  return errors.length ? `${t("syncError")}：${errors.join("；")}` : t("syncDone", { count });
}

document.querySelectorAll(".nav-item").forEach(item => item.addEventListener("click", () => setView(item.dataset.view)));
document.querySelector("#language-toggle").addEventListener("click", async () => { state.lang = state.lang === "zh-CN" ? "en-US" : "zh-CN"; localStorage.setItem("favfetch-language", state.lang); document.querySelector("#language").value = state.lang; applyLanguage(); });
document.querySelector("#sync-now").addEventListener("click", async () => { const button = document.querySelector("#sync-now"); button.disabled = true; button.querySelector("span:last-child").textContent = t("syncing"); try { const result = await invoke("sync_now"); const message = document.querySelector("#sync-message"); message.hidden = false; message.textContent = syncMessage(result); await loadTasks(); await loadSyncStatus(); } catch (error) { const message = document.querySelector("#sync-message"); message.hidden = false; message.textContent = String(error); } finally { button.disabled = false; button.querySelector("span:last-child").textContent = t("syncNow"); } });
document.querySelector("#refresh-tasks").addEventListener("click", loadTasks);
document.querySelector("#task-search").addEventListener("input", event => { state.taskView.search = event.target.value; state.taskView.page = 1; renderTasks(); });
document.querySelector("#task-status-filter").addEventListener("change", event => { state.taskView.status = event.target.value; state.taskView.page = 1; renderTasks(); });
document.querySelector("#task-page-size").addEventListener("change", event => { state.taskView.pageSize = Number(event.target.value) || 50; state.taskView.page = 1; renderTasks(); });
document.querySelector("#task-prev").addEventListener("click", () => { state.taskView.page -= 1; renderTasks(); });
document.querySelector("#task-next").addEventListener("click", () => { state.taskView.page += 1; renderTasks(); });
document.querySelector("#task-sites").addEventListener("click", event => {
  const button = event.target.closest(".task-folder");
  if (!button) return;
  const { site, source } = button.dataset;
  if (source !== undefined) {
    state.taskView.selectedSource = source;
    renderTasks();
    return;
  }
  const expanded = button.getAttribute("aria-expanded") !== "true";
  state.taskView.expandedSites.set(site, expanded);
  button.setAttribute("aria-expanded", String(expanded));
  document.getElementById(button.getAttribute("aria-controls")).hidden = !expanded;
});
document.querySelector("#task-list").addEventListener("click", async event => {
  const button = event.target.closest(".task-action");
  if (!button) return;
  button.disabled = true;
  try {
    await invoke(button.dataset.command, { taskId: button.dataset.id });
    await loadTasks();
  } catch (error) {
    const message = document.querySelector("#sync-message");
    message.hidden = false;
    message.textContent = String(error);
    button.disabled = false;
  }
});
document.querySelector("#reload-plugins").addEventListener("click", loadPlugins);
document.querySelector("#retry-yt").addEventListener("click", checkYtDlp);
document.querySelector("#settings-form").addEventListener("submit", async event => {
  event.preventDefault();
  const siteLimits = Object.fromEntries([...document.querySelector("#site-download-limits").rows].map(row => [row.dataset.domain, {
    concurrent: row.querySelector("[data-concurrent]").valueAsNumber,
    per_hour: row.querySelector("[data-hourly]").valueAsNumber
  }]));
  const config = {
    ...state.config,
    language: document.querySelector("#language").value,
    download_dir: document.querySelector("#download-dir").value.trim(),
    proxy: document.querySelector("#proxy").value.trim(),
    interval_minutes: Number(document.querySelector("#interval").value) || 30,
    sync_on_start: document.querySelector("#sync-on-start").checked,
    auto_download: document.querySelector("#auto-download").checked,
    api_rate_limit_ms: Math.max(0, Number(document.querySelector("#api-rate-limit").value) || 0),
    download_rate_limit_kbps: Math.max(0, Number(document.querySelector("#download-rate-limit").value) || 0),
    site_download_limits: { ...state.config.site_download_limits, ...siteLimits },
    enabled_plugins: state.plugins.filter(plugin => plugin.enabled).map(plugin => plugin.id),
    log_level: document.querySelector("#log-level").value,
    yt_dlp_path: document.querySelector("#yt-path").value.trim() || "yt-dlp"
  };
  const message = document.querySelector("#save-message");
  try {
    state.config = await invoke("save_settings", { config });
    state.lang = state.config.language;
    localStorage.setItem("favfetch-language", state.lang);
    applyLanguage();
    await checkYtDlp();
    await loadSyncStatus();
    message.textContent = t("saved");
    setTimeout(() => { message.textContent = ""; }, 2500);
  } catch (error) {
    message.textContent = String(error);
  }
});

function emptyPlugin() {
  return { schema_version: 2, id: "", name: "", site: "", login_url: "", proxy: true, description: "", enabled: true, builtin: false, sources: [{ id: "source-1", name: "", enabled: true, adapter: "yt-dlp", url: "" }] };
}

function renderSourceEditors(sources) {
  const list = document.querySelector("#source-list");
  const items = sources || [];
  list.innerHTML = items.length ? items.map((source, index) => `<div class="source-editor" data-source-index="${index}"><div class="source-editor-heading"><strong>${escapeHtml(source.name || `${t("sources")} ${index + 1}`)}</strong><button type="button" class="icon-button source-remove" data-remove-source="${index}" title="${escapeHtml(t("removeSource"))}">×</button></div><div class="source-grid"><label><span>${t("sourceId")}</span><input data-source-id required pattern="[A-Za-z0-9_-]+" value="${escapeHtml(source.id || `source-${index + 1}`)}" /></label><label><span>${t("sourceName")}</span><input data-source-name required value="${escapeHtml(source.name || "")}" /></label></div><label><span>${t("sourceUrl")}</span><input data-source-url type="url" required value="${escapeHtml(source.url || "")}" placeholder="https://video.example.com/favorites" /></label><label class="check-row"><input data-source-enabled type="checkbox" ${source.enabled !== false ? "checked" : ""}/><span><strong>${t("enabledSites")}</strong></span></label></div>`).join("") : `<div class="source-empty">${escapeHtml(t("noSources"))}</div>`;
  list.querySelectorAll("[data-remove-source]").forEach(button => button.addEventListener("click", () => { button.closest(".source-editor").remove(); if (!list.querySelector(".source-editor")) list.innerHTML = `<div class="source-empty">${escapeHtml(t("noSources"))}</div>`; }));
}

function addSourceEditor() {
  const list = document.querySelector("#source-list");
  const current = readSources(false);
  current.push({ id: `source-${current.length + 1}`, name: "", enabled: true, adapter: "yt-dlp", url: "" });
  renderSourceEditors(current);
}

function readSources(validate = true) {
  const rows = [...document.querySelectorAll("#source-list .source-editor")];
  const sources = rows.map(row => ({ id: row.querySelector("[data-source-id]").value.trim(), name: row.querySelector("[data-source-name]").value.trim(), enabled: row.querySelector("[data-source-enabled]").checked, adapter: "yt-dlp", url: row.querySelector("[data-source-url]").value.trim() }));
  if (!validate) return sources;
  return sources;
}

function renderDialogCookieStatus(status) {
  const node = document.querySelector("#plugin-cookie-status");
  const saved = Boolean(status?.saved);
  node.textContent = saved ? t("cookiesSaved") : t("cookiesMissing");
  node.classList.toggle("saved", saved);
  node.classList.toggle("missing", !saved);
}

async function updateDialogCookieStatus(pluginId) {
  if (!pluginId) return;
  await loadCookieStatus(pluginId);
  if (dialogPluginId === pluginId) renderDialogCookieStatus(state.cookieStatuses[pluginId]);
}

function openPluginDialog(plugin = null) {
  const form = document.querySelector("#plugin-form");
  const item = plugin || emptyPlugin();
  dialogPluginId = item.id || "";
  document.querySelector("#plugin-dialog-title").textContent = t(plugin ? "editPlugin" : "addPlugin");
  document.querySelector("#plugin-id").value = item.id;
  document.querySelector("#plugin-id").readOnly = Boolean(plugin);
  document.querySelector("#plugin-name").value = item.name;
  document.querySelector("#plugin-site").value = item.site;
  document.querySelector("#plugin-login-url").value = item.login_url || "";
  document.querySelector("#plugin-proxy").checked = item.proxy !== false;
  document.querySelector("#plugin-description").value = item.description || "";
  document.querySelector("#plugin-login").hidden = !item.login_url;
  document.querySelector("#plugin-save-cookie").hidden = !item.login_url;
  document.querySelector("#plugin-import-bilibili").hidden = item.id !== "bilibili";
  document.querySelector("#plugin-cookie-help").hidden = !item.login_url;
  renderSourceEditors(item.sources || []);
  form.querySelectorAll("input").forEach(input => input.setCustomValidity(""));
  form.dataset.enabled = String(item.enabled);
  form.dataset.builtin = String(item.builtin);
  document.querySelector("#plugin-message").hidden = true;
  renderDialogCookieStatus(state.cookieStatuses[item.id] || { saved: false });
  document.querySelector("#plugin-dialog").showModal();
  if (item.id) updateDialogCookieStatus(item.id);
}

function closePluginDialog() { const dialog = document.querySelector("#plugin-dialog"); if (dialog.open) dialog.close(); dialogPluginId = ""; }

document.querySelector("#add-plugin").addEventListener("click", () => openPluginDialog());
document.querySelector("#close-plugin-dialog").addEventListener("click", closePluginDialog);
document.querySelector("#cancel-plugin").addEventListener("click", closePluginDialog);
document.querySelector("#add-source").addEventListener("click", addSourceEditor);
document.querySelector("#plugin-login").addEventListener("click", async event => { await runPluginAction(event.currentTarget, "open_login_window", { pluginId: dialogPluginId }); });
document.querySelector("#plugin-save-cookie").addEventListener("click", async event => { await runPluginAction(event.currentTarget, "export_webview_cookies", { pluginId: dialogPluginId }); await updateDialogCookieStatus(dialogPluginId); renderPlugins(); });
document.querySelector("#plugin-import-bilibili").addEventListener("click", async event => { const pluginId = dialogPluginId; await runPluginAction(event.currentTarget, "import_bilibili_favorites", { pluginId }); await loadPlugins(); const updated = state.plugins.find(plugin => plugin.id === pluginId); if (updated) openPluginDialog(updated); });
document.querySelector("#plugin-form").addEventListener("submit", async event => {
  event.preventDefault();
  const form = event.currentTarget;
  if (!form.reportValidity()) return;
  const plugin = {
    schema_version: 2,
    id: document.querySelector("#plugin-id").value.trim(),
    name: document.querySelector("#plugin-name").value.trim(),
    site: document.querySelector("#plugin-site").value.trim(),
    login_url: document.querySelector("#plugin-login-url").value.trim(),
    proxy: document.querySelector("#plugin-proxy").checked,
    description: document.querySelector("#plugin-description").value.trim(),
    sources: readSources(),
    enabled: form.dataset.enabled !== "false",
    builtin: form.dataset.builtin === "true"
  };
  try {
    state.plugins = await invoke("save_plugin", { plugin });
    closePluginDialog();
    await loadPlugins();
  } catch (error) {
    const description = document.querySelector("#plugin-description");
    description.setCustomValidity(String(error));
    description.reportValidity();
    description.setCustomValidity("");
  }
});

applyLanguage();
loadConfig();
loadPlugins();
loadTasks();
loadSyncStatus();
setInterval(renderSyncCountdown, 1000);

if (window.__TAURI__?.event?.listen) {
  window.__TAURI__.event.listen("tasks-changed", event => { state.tasks = event.payload || []; renderTasks(); });
  window.__TAURI__.event.listen("sync-complete", async event => { const results = event.payload || []; const message = document.querySelector("#sync-message"); message.hidden = false; message.textContent = syncMessage(results); await loadTasks(); await loadSyncStatus(); });
}
