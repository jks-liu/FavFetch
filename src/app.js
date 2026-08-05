const fallback = {
  config: { language: "zh-CN", download_dir: "./downloads", interval_minutes: 30, proxy: "", cookie_browser: "chrome", yt_dlp_path: "yt-dlp", auto_download: true, enabled_plugins: ["youtube", "bilibili"] },
  plugins: [
    { id: "youtube", name: "YouTube", site: "youtube.com", collection_url: "https://www.youtube.com/playlist?list=LL", description: "Sync videos in your YouTube Likes playlist", enabled: true, builtin: true },
    { id: "bilibili", name: "Bilibili", site: "bilibili.com", collection_url: "https://space.bilibili.com/0/favlist", description: "Sync videos from your Bilibili favorites", enabled: true, builtin: true }
  ], tasks: []
};
const state = { ...fallback, lang: localStorage.getItem("favfetch-language") || "zh-CN" };
const ytCheckState = { generation: 0 };
const translations = {
  "zh-CN": { dashboard: "仪表盘", plugins: "站点插件", settings: "设置", schedulerReady: "自动同步已启用", checking: "检查 yt-dlp...", ready: "yt-dlp 已就绪", unavailable: "yt-dlp 不可用", ytInstallTitle: "未检测到 yt-dlp", ytInstallBody: "FavFetch 需要 yt-dlp 才能读取收藏并下载视频。请安装后重试。", windowsInstall: "Windows", macInstall: "macOS / Linux", ytDocs: "查看官方安装文档", retryCheck: "重新检查", welcomeKicker: "收藏内容自动归档", welcomeTitle: "把喜欢的视频，留在自己的设备上。", welcomeBody: "FavFetch 会定期读取站点收藏，并将新内容加入下载队列。", syncNow: "立即同步", queued: "待处理", queuedCaption: "等待下载", completed: "已完成", completedCaption: "已保存到本地", enabledSites: "已启用站点", enabledSitesCaption: "正在监控收藏", downloadQueue: "下载队列", queueSubtitle: "同步后，新视频会显示在这里。", refresh: "刷新", emptyQueue: "队列为空。点击“立即同步”查找新收藏。", pluginsTitle: "站点插件", pluginsSubtitle: "每个插件负责读取一个站点的收藏列表。", pluginNote: "自定义插件保存在应用数据目录的 plugins 文件夹，也可以在这里新增和编辑。", settingsTitle: "设置", settingsSubtitle: "下载位置、浏览器登录状态和同步频率。", language: "界面语言", downloadDir: "下载目录", cookieBrowser: "Cookie 浏览器", cookieHelp: "使用已登录浏览器的 Cookie 读取私人收藏。浏览器需要完全退出后才能读取。", proxy: "代理", proxyHelp: "留空表示直连，支持 http、https 和 socks5。", interval: "自动同步间隔（分钟）", autoDownload: "自动下载新收藏", autoDownloadHelp: "同步发现新视频后立即在后台下载。", ytPath: "yt-dlp 命令", save: "保存", saved: "设置已保存", syncDone: "同步完成：发现 {count} 个视频。", syncError: "同步完成，但部分站点返回错误。", queuedStatus: "待下载", downloading: "下载中", completedStatus: "已完成", failed: "失败", start: "下载", addPlugin: "添加插件", editPlugin: "编辑插件", pluginId: "插件 ID", pluginName: "名称", pluginSite: "站点域名", collectionUrl: "收藏列表 URL", description: "说明", cancel: "取消", remove: "删除" },
  "en-US": { dashboard: "Dashboard", plugins: "Site plugins", settings: "Settings", schedulerReady: "Automatic sync enabled", checking: "Checking yt-dlp...", ready: "yt-dlp ready", unavailable: "yt-dlp unavailable", ytInstallTitle: "yt-dlp was not found", ytInstallBody: "FavFetch needs yt-dlp to read collections and download videos. Install it, then try again.", windowsInstall: "Windows", macInstall: "macOS / Linux", ytDocs: "Open the official installation guide", retryCheck: "Check again", welcomeKicker: "AUTOMATED COLLECTION ARCHIVE", welcomeTitle: "Keep the videos you love on your own device.", welcomeBody: "FavFetch checks your site collections and queues new videos for download.", syncNow: "Sync now", queued: "Queued", queuedCaption: "Waiting to download", completed: "Completed", completedCaption: "Saved locally", enabledSites: "Enabled sites", enabledSitesCaption: "Collections monitored", downloadQueue: "Download queue", queueSubtitle: "New videos appear here after a sync.", refresh: "Refresh", emptyQueue: "Your queue is empty. Sync now to find new favorites.", pluginsTitle: "Site plugins", pluginsSubtitle: "Each plugin reads a collection from one video site.", pluginNote: "Custom plugins are stored in the plugins folder inside the app data directory and can be added or edited here.", settingsTitle: "Settings", settingsSubtitle: "Download location, browser session and sync frequency.", language: "Interface language", downloadDir: "Download directory", cookieBrowser: "Cookie browser", cookieHelp: "Reads private collections from a browser where you are signed in. Close the browser before syncing.", proxy: "Proxy", proxyHelp: "Leave blank for a direct connection. Supports http, https and socks5.", interval: "Automatic sync interval (minutes)", autoDownload: "Download new favorites automatically", autoDownloadHelp: "Start background downloads as soon as a sync finds new videos.", ytPath: "yt-dlp command", save: "Save", saved: "Settings saved", syncDone: "Sync complete: {count} videos found.", syncError: "Sync finished, but one or more sites returned an error.", queuedStatus: "Queued", downloading: "Downloading", completedStatus: "Completed", failed: "Failed", start: "Download", addPlugin: "Add plugin", editPlugin: "Edit plugin", pluginId: "Plugin ID", pluginName: "Name", pluginSite: "Site domain", collectionUrl: "Collection URL", description: "Description", cancel: "Cancel", remove: "Remove" }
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
  if (command === "sync_now") return [];
  if (command === "check_yt_dlp") throw new Error("yt-dlp is unavailable");
  return null;
};

function applyLanguage() {
  document.documentElement.lang = state.lang;
  document.querySelectorAll("[data-i18n]").forEach((node) => { node.textContent = t(node.dataset.i18n); });
  document.querySelector("#view-title").textContent = t(document.querySelector(".nav-item.active").dataset.view);
  renderTasks(); renderPlugins();
}
function setView(view) {
  document.querySelectorAll(".nav-item").forEach((item) => item.classList.toggle("active", item.dataset.view === view));
  document.querySelectorAll(".view").forEach((item) => item.classList.toggle("active-view", item.id === `${view}-view`));
  document.querySelector("#view-title").textContent = t(view);
}
function renderTasks() {
  const list = document.querySelector("#task-list");
  const tasks = state.tasks || [];
  document.querySelector("#queued-count").textContent = tasks.filter(x => x.status === "queued" || x.status === "downloading").length;
  document.querySelector("#completed-count").textContent = tasks.filter(x => x.status === "completed").length;
  if (!tasks.length) { list.innerHTML = `<div class="empty-state">${t("emptyQueue")}</div>`; return; }
  list.innerHTML = tasks.map(task => `<div class="task"><div class="task-info"><div class="task-title" title="${escapeHtml(task.video.title)}">${escapeHtml(task.video.title)}</div><div class="task-meta">${escapeHtml(task.video.plugin_id)} · ${escapeHtml(task.video.url)}</div></div><span class="task-status ${task.status}">${statusLabel(task.status)}</span>${task.status === "queued" ? `<button class="secondary-button task-download" data-id="${task.id}"><span>↓</span><span>${t("start")}</span></button>` : ""}</div>`).join("");
  list.querySelectorAll(".task-download").forEach(button => button.addEventListener("click", async () => { button.disabled = true; await invoke("start_download", { taskId: button.dataset.id }); await loadTasks(); }));
}
function statusLabel(status) { return ({ queued: t("queuedStatus"), downloading: t("downloading"), completed: t("completedStatus"), failed: t("failed") })[status] || status; }
function renderPlugins() {
  const list = document.querySelector("#plugin-list");
  const plugins = state.plugins || [];
  document.querySelector("#site-count").textContent = plugins.filter(x => x.enabled).length;
  list.innerHTML = plugins.map(plugin => `<div class="plugin-card"><div class="plugin-icon">${escapeHtml(plugin.name.slice(0, 1))}</div><div class="plugin-info"><div class="plugin-name">${escapeHtml(plugin.name)}</div><div class="plugin-url">${escapeHtml(plugin.collection_url)}</div><div class="plugin-description">${escapeHtml(plugin.description || "")}</div></div><div class="plugin-actions"><button class="plugin-edit" data-edit="${escapeHtml(plugin.id)}" title="${t("editPlugin")}">✎</button>${plugin.builtin ? "" : `<button class="plugin-remove" data-remove="${escapeHtml(plugin.id)}" title="${t("remove")}">×</button>`}<label class="toggle" title="${plugin.enabled ? "Enabled" : "Disabled"}"><input type="checkbox" data-plugin="${escapeHtml(plugin.id)}" ${plugin.enabled ? "checked" : ""}/><span class="slider"></span></label></div></div>`).join("");
  list.querySelectorAll("input[data-plugin]").forEach(input => input.addEventListener("change", async () => { state.plugins = await invoke("set_plugin_enabled", { pluginId: input.dataset.plugin, enabled: input.checked }); renderPlugins(); }));
  list.querySelectorAll("[data-edit]").forEach(button => button.addEventListener("click", () => openPluginDialog(state.plugins.find(plugin => plugin.id === button.dataset.edit))));
  list.querySelectorAll("[data-remove]").forEach(button => button.addEventListener("click", async () => { state.plugins = await invoke("remove_plugin", { pluginId: button.dataset.remove }); renderPlugins(); }));
}
function escapeHtml(value) { return String(value).replace(/[&<>"']/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#039;" }[c])); }
async function loadConfig() { const config = await invoke("get_config"); if (!config) { await checkYtDlp(); return; } state.config = config; state.lang = config.language || state.lang; document.querySelector("#language").value = config.language; document.querySelector("#download-dir").value = config.download_dir; document.querySelector("#cookie-browser").value = config.cookie_browser; document.querySelector("#proxy").value = config.proxy; document.querySelector("#interval").value = config.interval_minutes; document.querySelector("#auto-download").checked = config.auto_download !== false; document.querySelector("#yt-path").value = config.yt_dlp_path; applyLanguage(); await checkYtDlp(); }
async function loadPlugins() { const plugins = await invoke("list_plugins"); if (plugins) state.plugins = plugins; renderPlugins(); }
async function loadTasks() { const tasks = await invoke("list_tasks"); if (tasks) state.tasks = tasks; renderTasks(); }
async function queryYtDlp() {
  try {
    return await invoke("check_yt_dlp");
  } catch {
    return null;
  }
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
  if (version) {
    status.textContent = `${t("ready")} · ${version}`;
    return;
  }
  {
    status.textContent = t("unavailable");
    status.classList.add("unavailable");
    warning.hidden = false;
    warning.style.display = "flex";
  }
}

document.querySelectorAll(".nav-item").forEach(item => item.addEventListener("click", () => setView(item.dataset.view)));
document.querySelector("#language-toggle").addEventListener("click", async () => { state.lang = state.lang === "zh-CN" ? "en-US" : "zh-CN"; localStorage.setItem("favfetch-language", state.lang); document.querySelector("#language").value = state.lang; applyLanguage(); });
document.querySelector("#sync-now").addEventListener("click", async () => { const button = document.querySelector("#sync-now"); button.disabled = true; button.querySelector("span:last-child").textContent = state.lang === "zh-CN" ? "同步中..." : "Syncing..."; try { const result = await invoke("sync_now"); const count = (result || []).reduce((sum, item) => sum + (item.items || []).length, 0); const hasError = (result || []).some(item => item.error); const message = document.querySelector("#sync-message"); message.hidden = false; message.textContent = hasError ? t("syncError") : t("syncDone", { count }); await loadTasks(); } catch (error) { const message = document.querySelector("#sync-message"); message.hidden = false; message.textContent = String(error); } finally { button.disabled = false; button.querySelector("span:last-child").textContent = t("syncNow"); } });
document.querySelector("#refresh-tasks").addEventListener("click", loadTasks);
document.querySelector("#reload-plugins").addEventListener("click", loadPlugins);
document.querySelector("#retry-yt").addEventListener("click", checkYtDlp);
document.querySelector("#settings-form").addEventListener("submit", async event => { event.preventDefault(); const config = { ...state.config, language: document.querySelector("#language").value, download_dir: document.querySelector("#download-dir").value.trim(), cookie_browser: document.querySelector("#cookie-browser").value, proxy: document.querySelector("#proxy").value.trim(), interval_minutes: Number(document.querySelector("#interval").value) || 30, auto_download: document.querySelector("#auto-download").checked, yt_dlp_path: document.querySelector("#yt-path").value.trim() || "yt-dlp" }; try { state.config = await invoke("save_settings", { config }); state.lang = state.config.language; localStorage.setItem("favfetch-language", state.lang); applyLanguage(); await checkYtDlp(); document.querySelector("#save-message").textContent = t("saved"); setTimeout(() => document.querySelector("#save-message").textContent = "", 2500); } catch (error) { document.querySelector("#save-message").textContent = String(error); } });

function openPluginDialog(plugin = null) { const item = plugin || { id: "", name: "", site: "", collection_url: "", description: "", enabled: true, builtin: false }; document.querySelector("#plugin-dialog-title").textContent = t(plugin ? "editPlugin" : "addPlugin"); document.querySelector("#plugin-id").value = item.id; document.querySelector("#plugin-id").readOnly = Boolean(plugin); document.querySelector("#plugin-name").value = item.name; document.querySelector("#plugin-site").value = item.site; document.querySelector("#plugin-url").value = item.collection_url; document.querySelector("#plugin-description").value = item.description || ""; document.querySelector("#plugin-form").dataset.enabled = String(item.enabled); document.querySelector("#plugin-form").dataset.builtin = String(item.builtin); document.querySelector("#plugin-dialog").showModal(); }
document.querySelector("#add-plugin").addEventListener("click", () => openPluginDialog());
document.querySelector("#plugin-form").addEventListener("submit", async event => { if (event.submitter?.value === "cancel") return; event.preventDefault(); const form = event.currentTarget; if (!form.reportValidity()) return; const plugin = { id: document.querySelector("#plugin-id").value.trim(), name: document.querySelector("#plugin-name").value.trim(), site: document.querySelector("#plugin-site").value.trim(), collection_url: document.querySelector("#plugin-url").value.trim(), description: document.querySelector("#plugin-description").value.trim(), enabled: form.dataset.enabled !== "false", builtin: form.dataset.builtin === "true" }; try { state.plugins = await invoke("save_plugin", { plugin }); document.querySelector("#plugin-dialog").close(); renderPlugins(); } catch (error) { document.querySelector("#plugin-description").setCustomValidity(String(error)); document.querySelector("#plugin-description").reportValidity(); document.querySelector("#plugin-description").setCustomValidity(""); } });

applyLanguage();
loadConfig();
loadPlugins();
loadTasks();

if (window.__TAURI__?.event?.listen) {
  window.__TAURI__.event.listen("tasks-changed", event => { state.tasks = event.payload || []; renderTasks(); });
  window.__TAURI__.event.listen("sync-complete", async event => {
    const results = event.payload || [];
    const count = results.reduce((sum, item) => sum + (item.items || []).length, 0);
    const message = document.querySelector("#sync-message");
    message.hidden = false;
    message.textContent = results.some(item => item.error) ? t("syncError") : t("syncDone", { count });
    await loadTasks();
  });
}
