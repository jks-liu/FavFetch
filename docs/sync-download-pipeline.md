# FavFetch 同步、任务持久化与下载流水线

本文描述当前实现从插件来源读取视频列表、生成下载任务、调用 yt-dlp、保存文件、恢复历史状态，以及在任务很多时如何更新 UI 的实际行为。实现主要位于：

- [`src-tauri/src/lib.rs`](../src-tauri/src/lib.rs)：配置、插件、Cookie、同步、任务、yt-dlp 子进程和调度器。
- [`src/app.js`](../src/app.js)：任务分组、筛选、分页和 Tauri command 调用。
- [`src/index.html`](../src/index.html)：仪表盘、设置和任务操作控件。
- [`src/styles.css`](../src/styles.css)：任务列表和分页布局。

## 1. 结论速览

FavFetch 的同步和下载是两个阶段：

1. 每个启用的插件来源单独调用一次 yt-dlp。
2. 发现阶段把一个收藏夹/播放列表 URL 交给 yt-dlp，yt-dlp 通过 stdout 输出视频条目。
3. Rust 将每个条目转换为 `VideoItem`，再按“插件 + 收藏夹来源 + 视频 URL”去重。
4. 新条目进入 `queued`，下载 worker 再把每个视频 URL 单独提交给 yt-dlp。
5. 任务状态和视频文件位于同一个“网站/收藏夹”末端目录。
6. 已完成、已取消和失败任务不会被下一次同步自动重新激活；用户必须显式点击“重新下载”。
7. 下载 worker 同时只运行一个 yt-dlp 下载进程。yt-dlp 进程在 Windows 上以 `CREATE_NO_WINDOW` 创建，因此不会出现黑色控制台窗口。

总体关系如下：

```mermaid
flowchart TD
    A[插件配置] --> B[启用的 source]
    B --> C[fetch_source]
    C --> D[隐藏 yt-dlp 发现进程]
    D -->|stdout: one JSON object per video| E[parse_video_items]
    E --> F{插件 + source_id + URL 是否已有任务}
    F -->|否| G[创建 queued]
    F -->|是| H[刷新元数据并保留状态]
    G --> I[来源目录/tasks.json]
    H --> I
    I --> J{auto_download 或用户操作}
    J --> K[单下载 worker]
    K --> L[隐藏 yt-dlp 下载进程]
    L --> M[网站/收藏夹/视频文件]
    L --> N[completed / failed / canceled]
    N --> I
```

## 2. 数据模型

### 2.1 配置

`AppConfig` 保存于 Tauri `app_data_dir/config.json`：

| 字段 | 含义 |
| --- | --- |
| `language` | UI 语言。 |
| `download_dir` | 用户选择的下载根目录。 |
| `interval_minutes` | 定时同步间隔，至少为 1 分钟。 |
| `proxy` | 设置页中的全局代理地址。 |
| `yt_dlp_path` | 首选 yt-dlp 命令或可执行文件路径。 |
| `auto_download` | 同步发现新视频后是否启动下载 worker。 |
| `log_level` | `error`、`warn`、`info`、`debug`、`trace` 或 `off`；默认 `info`。 |
| `sync_on_start` | 是否在启动后执行一次同步；默认 `false`。首次启动同步成功后才激活定时同步。 |
| `api_rate_limit_ms` | 网站 API 请求之间的最短等待毫秒数；默认 `1000`，最大 `3600000`。 |
| `download_rate_limit_kbps` | 视频下载速度上限，单位 KB/s；`0` 表示不限速。 |
| `enabled_plugins` | 已启用插件 ID。 |

插件中的 `proxy` 只是开关：

- `true`：该插件使用设置页的 `proxy`。
- `false`：该插件直连。

插件不会重复保存代理地址。

### 2.2 `VideoItem`

发现阶段使用 yt-dlp 的 `--dump-json`，stdout 中每行是一个 JSON 对象，Rust 从 JSON 解析为 `VideoItem`：

| 字段 | 内容 |
| --- | --- |
| `id` | JSON 的 `id`，缺失或为 `NA` 的条目会被忽略。 |
| `title` | 优先使用 JSON 的 `title` 或 `fulltitle`；`NA`、`N/A`、`none` 和空字符串视为缺失，缺失时使用视频 ID。 |
| `url` | 优先使用 JSON 的 `webpage_url`、`original_url` 或 `url`，用于后续下载和去重。 |
| `plugin_id` | 产生该条目的插件。 |
| `site` | 插件的站点目录名来源。 |
| `source_id` | 收藏夹/播放列表来源 ID。 |
| `source_name` | 收藏夹/播放列表显示名称。 |

`site`、`source_id` 和 `source_name` 会一直随任务保存，保证任务在后续下载时仍能找到正确的目录层级。同步再次发现同一 URL 时，还会刷新该任务的视频元数据；下载完成时，yt-dlp 实际解析出的标题也会回写任务。应用启动读取历史任务时，如果任务标题仍是 `NA` 或 ID，还会从本地文件名 `<title> [<video-id>].<ext>` 恢复标题。任务状态、错误状态和重新下载标记不会被覆盖。

### 2.3 `DownloadTask`

```rust
struct DownloadTask {
    id: String,
    video: VideoItem,
    status: TaskStatus,
    error: Option<String>,
    force_overwrite: bool,
}
```

状态含义：

| 状态 | 含义 |
| --- | --- |
| `queued` | 已发现或用户要求重新下载，等待 worker。 |
| `downloading` | 已启动 yt-dlp 下载进程。 |
| `completed` | yt-dlp 退出码为 0。 |
| `failed` | 启动失败或 yt-dlp 退出码非 0。 |
| `canceled` | 用户取消，或者取消请求终止了正在运行的进程。 |

`force_overwrite=true` 只表示这一次任务是用户显式重新下载，下载命令会附加 `--force-overwrites`。任务结束后该字段会被清除。

## 3. 文件布局和持久化边界

### 3.1 下载文件和 `tasks.json`

用户在设置中选择下载根目录后，实际布局为：

```text
<download_dir>/
└── <site>/
    └── <favorite-name> [<source-id>]/
        ├── tasks.json
        └── <title> [<video-id>].<ext>
```

例如：

```text
D:\Videos\FavFetch\
└── bilibili.com\
    └── 我的收藏 [bilibili-folder-1050852471]\
        ├── tasks.json
        ├── 一个视频 [BV1abc].mp4
        └── 另一个视频 [BV2def].mp4
```

收藏夹名称和站点名称会经过文件名清理。`[source-id]` 是稳定的碰撞避免后缀：两个收藏夹可以同名，但不能因为名称相同而共用任务文件。

任务列表不是存储在一个全局 `app_data_dir/tasks.json` 中，而是存储在每个来源的末端目录中。保存一个任务状态时，FavFetch 会重写该来源的 `tasks.json`，文件中只包含这个插件来源的任务。

因此去重边界也是收藏夹来源边界：

```text
唯一键 = plugin_id + source_id + video.url
```

同一个视频出现在两个收藏夹中，会生成两个任务，并分别写入两个收藏夹目录。一个收藏夹中的完成记录不会阻止另一个收藏夹创建任务。

### 3.2 应用数据目录

下载目录之外，Tauri 应用数据目录使用以下结构：

```text
<app_data_dir>/
├── config.json
├── plugins/
│   └── <plugin-id>.json
├── cookies/
│   └── <plugin-id>.txt
├── logs/
│   └── favfetch.log
└── webviews/
    └── <plugin-id>/
        └── WebView 持久化 Profile
```

应用启动时按照当前插件和当前来源的目录读取任务文件。如果用户删除来源配置，旧来源目录不会被自动删除，但该来源的任务也不会再出现在当前 UI 中。

## 4. 启动和任务恢复

启动阶段 [`initialise_state`](../src-tauri/src/lib.rs) 会：

1. 读取 `config.json`，缺少 `log_level` 时使用 `info`。
2. 创建 `logs/favfetch.log` 并安装文件 logger。
3. 加载内置插件和应用数据目录中的 schema v2 自定义插件。
4. 根据当前插件/来源计算每个末端目录，读取其中的 `tasks.json`。
5. 将上次退出时仍为 `downloading` 的任务改为 `queued`，因为上次进程的退出码不能确认下载是否完成。
6. 如果 `auto_download=true`，启动 worker 处理已有的 `queued` 任务；这一步不会读取网站列表。
7. 启动定时同步线程，但线程初始处于非激活状态。
8. 只有 `sync_on_start=true` 时，才在后台执行一次启动同步；该同步成功后设置下一次同步时间并激活定时同步。

默认 `sync_on_start=false`，因此打开软件不会自动读取网站列表。用户点击“立即同步”并完成一次同步后，才会设置下一次同步时间并开启定时同步。

```mermaid
sequenceDiagram
    participant App as FavFetch
    participant FS as 文件系统
    participant Worker as 下载 worker

    App->>FS: 读取 config.json
    App->>FS: 创建并打开 logs/favfetch.log
    App->>FS: 按插件/来源读取各目录/tasks.json
    App->>App: downloading -> queued
    alt auto_download=true
        App->>Worker: 处理已有 queued
    end
    alt sync_on_start=true
        App->>App: 后台执行首次同步
        App->>App: 成功后激活定时同步
    else sync_on_start=false
        App->>App: 等待用户点击立即同步
    end
```

## 5. 同步阶段

### 5.1 来源选择

`sync_all` 复制配置和插件快照后，按以下规则执行：

1. 跳过 `plugin.enabled=false` 的插件。
2. 跳过 `source.enabled=false` 的来源。
3. 每个启用来源独立调用一次 `fetch_source`。
4. 一个来源失败只产生该来源的 `SyncResult.error`，不会阻止其他来源继续同步。
5. 成功来源将条目写入对应末端目录的 `tasks.json`。

来源之间按顺序执行；同一个同步调用不会把多个收藏夹 URL 合并到一个 yt-dlp 命令中。

### 5.2 发现阶段实际命令

对于一个来源，Rust 构造的参数等价于：

```text
<yt-dlp> \
  [--cookies <app_data_dir>/cookies/<plugin_id>.txt] \
  [--proxy <settings.proxy>] \
  --no-flat-playlist \
  --ignore-errors \
  [--sleep-requests <api_rate_limit_ms / 1000>] \
  --dump-json \
  <source.url>
```

条件参数：

- `--cookies`：插件的 `login_url` 非空且已保存 Cookie 文件。
- `--proxy`：插件 `proxy=true` 且设置页代理非空。
- `--sleep-requests`：`api_rate_limit_ms > 0` 时传入秒数，控制 yt-dlp 发现阶段的网站请求间隔。

发现阶段传给 yt-dlp 的是一个集合 URL，不是视频列表数组。例如：

```text
https://space.bilibili.com/123456/favlist?fid=789012
```

yt-dlp 使用 `--no-flat-playlist` 完整解析收藏夹中的每个视频，再输出多行 JSON。这样可以获得视频标题，而不是只拿到播放列表中的 URL 结果；FavFetch 解析每行的 `id`、`title`/`fulltitle` 和 `webpage_url`/`original_url`/`url` 后才得到多个 `VideoItem`。视频 URL 不会在发现阶段逐个作为命令行参数传给 yt-dlp。旧的制表符输出仍保留兼容解析，但当前命令不会主动使用它。

以 Bilibili 为例，配置了 Cookie 和代理时，PowerShell 等价命令是：

```powershell
& "yt-dlp" `
  "--cookies" "<app_data_dir>\cookies\bilibili.txt" `
  "--proxy" "http://127.0.0.1:7890" `
  "--sleep-requests" "1.000" `
  "--no-flat-playlist" `
  "--ignore-errors" `
  "--dump-json" `
  "https://space.bilibili.com/123456/favlist?fid=789012"
```

应用内部使用 `Command.args` 传参，不经过 PowerShell，也不拼接 Shell 字符串。

### 5.3 Bilibili 一键导入

Bilibili 的“导入全部收藏夹”会：

1. 从登录 WebView 读取 Cookie。
2. 请求 `https://api.bilibili.com/x/web-interface/nav`，取得登录状态和 `mid`。
3. 请求 `https://api.bilibili.com/x/v3/fav/folder/created/list-all?up_mid=<mid>&jsonp=jsonp`。
4. 对返回的每个 `list[]` 项生成一个来源。
5. 使用 `list[].id` 作为 URL 中的 `fid`：

```text
https://space.bilibili.com/<mid>/favlist?fid=<list[].id>
```

这里 `fid` 对应的是收藏夹对象的 `id`，不是另一个字段名为 `fid` 的值。每个导入来源的 `source_id` 是 `bilibili-folder-<list[].id>`。

导入过程中的 Bilibili API 请求也使用 `api_rate_limit_ms`：每次调用 `bilibili_api` 前等待该配置指定的毫秒数。因此一键导入至少会在读取登录信息和读取收藏夹列表之间产生一次配置的等待；配置为 `0` 时不额外等待。

## 6. 去重和历史视频

### 6.1 首次同步

首次启用一个收藏夹时，yt-dlp 返回该收藏夹当前可见的完整列表：

```text
收藏夹有 100 个视频
  -> 解析为 100 个 VideoItem
  -> 读取该收藏夹目录/tasks.json
  -> 不存在的 URL 创建 queued
  -> auto_download=true 时进入串行 worker
```

没有“只取同步之后新增内容”的默认游标。因此首次同步可能处理全部历史视频。

### 6.2 后续同步

后续同步仍然重新读取完整来源列表，但只在同一个来源的任务集合中比较：

```mermaid
flowchart TD
    A[发现 VideoItem] --> B{同 plugin_id/source_id/url 已存在?}
    B -->|否| C[新建 queued]
    B -->|是| D[刷新视频元数据，保留原状态]
    C --> E[写入当前来源/tasks.json]
    D --> E
```

标题改变不会产生新任务，只要 URL 完全相同；已存在任务会更新标题、站点和收藏夹元数据，但保留 `completed`、`canceled`、`failed` 等状态。`NA`、`N/A`、`none` 和空标题不会作为标题保存，缺失时使用视频 ID。URL 是精确字符串比较，没有额外的规范化。

### 6.3 状态转移

```mermaid
stateDiagram-v2
    [*] --> queued: 新 URL 被发现
    queued --> downloading: worker 取出任务
    downloading --> completed: yt-dlp 退出码 0
    downloading --> failed: 启动失败或退出码非 0
    queued --> canceled: 用户取消排队任务
    downloading --> canceled: 用户请求取消并终止进程
    completed --> queued: 用户显式重新下载
    canceled --> queued: 用户显式重新下载
    failed --> queued: 用户显式重新下载
    completed --> completed: 后续同步
    canceled --> canceled: 后续同步
    failed --> failed: 后续同步
```

同步不会把 `completed`、`canceled` 或 `failed` 自动改回 `queued`。这样已经下载或明确取消的视频不会因为定时同步而再次下载。用户点击“重新下载”后，后端才会：

1. 设置 `status=queued`。
2. 设置 `force_overwrite=true`。
3. 保存来源 `tasks.json`。
4. 启动下载 worker。

## 7. 下载阶段

### 7.1 worker 和并发

`worker_running: AtomicBool` 保证同一时间只有一个下载 worker：

1. worker 查找第一个 `queued` 任务。
2. 先把任务写成 `downloading` 并保存。
3. 启动一个 yt-dlp 下载进程。
4. 进程结束后写入最终状态，发送 `tasks-changed`。
5. 继续处理下一个 `queued` 任务。

所以应用层的下载并发为 1：多个视频不会同时启动多个 yt-dlp 下载进程。应用没有传递 `--concurrent-fragments`，单个 yt-dlp 进程内部的分片行为使用 yt-dlp 默认值。

同步来源之间也是顺序执行的，但同步进程和下载 worker 之间没有全局互斥锁，二者可能同时存在：

| 范围 | 行为 |
| --- | --- |
| 一个同步调用中的多个来源 | 顺序执行。 |
| 多个下载任务 | 一个 worker，一个下载进程，顺序执行。 |
| 同步与下载 | 可以重叠。 |

### 7.2 下载前的目录和输出模板

下载根目录不是直接作为 yt-dlp 输出目录，而是先计算当前任务的来源目录：

```text
<download_dir>/<site>/<favorite-name> [<source-id>]/
```

文件名模板为：

```text
%(title)s [%(id)s].%(ext)s
```

### 7.3 下载阶段实际 yt-dlp 命令

对于一个视频，默认命令等价于：

```text
<yt-dlp> \
  [--cookies <app_data_dir>/cookies/<plugin_id>.txt] \
  [--proxy <settings.proxy>] \
  [--limit-rate <download_rate_limit_kbps>K] \
  --print before_dl:%(title)s \
  --no-playlist \
  --output <download_dir>/<site>/<favorite-name> [<source-id>]/%(title)s [%(id)s].%(ext)s \
  <video.url>
```

如果是用户点击“重新下载”，会多一个参数：

```text
--force-overwrites
```

如果 `download_rate_limit_kbps` 大于 `0`，下载命令还会加入：

```text
--limit-rate <download_rate_limit_kbps>K
```

例如设置为 `2048` 时，实际参数是 `--limit-rate 2048K`；设置为 `0` 时完全省略该参数。这个限制作用于每个串行下载进程。

以 Bilibili 视频为例，实际等价命令为：

```powershell
& "yt-dlp" `
  "--cookies" "<app_data_dir>\cookies\bilibili.txt" `
  "--proxy" "http://127.0.0.1:7890" `
  "--limit-rate" "2048K" `
  "--print" "before_dl:%(title)s" `
  "--no-playlist" `
  "--output" "D:\Videos\FavFetch\bilibili.com\我的收藏 [bilibili-folder-1050852471]\%(title)s [%(id)s].%(ext)s" `
  "https://www.bilibili.com/video/BV1234567890"
```

重下载时，命令变为：

```powershell
& "yt-dlp" `
  "--cookies" "<app_data_dir>\cookies\bilibili.txt" `
  "--proxy" "http://127.0.0.1:7890" `
  "--limit-rate" "2048K" `
  "--print" "before_dl:%(title)s" `
  "--no-playlist" `
  "--force-overwrites" `
  "--output" "D:\Videos\FavFetch\bilibili.com\我的收藏 [bilibili-folder-1050852471]\%(title)s [%(id)s].%(ext)s" `
  "https://www.bilibili.com/video/BV1234567890"
```

这里提交给下载阶段 yt-dlp 的是单个视频 URL，不是原始收藏夹 URL。`--print before_dl:%(title)s` 把下载阶段实际解析出的标题输出给 Rust，Rust 会在下载成功后更新任务记录；`--no-playlist` 防止视频 URL 同时属于某个播放列表时被再次展开。

### 7.4 Cookie、代理和 Python fallback

如果插件配置了 `login_url`，先必须存在：

```text
<app_data_dir>/cookies/<plugin_id>.txt
```

这个文件是通过登录 WebView 导出的 Netscape Cookie 文件，下载命令用 `--cookies` 传入。没有 `login_url` 的插件不会自动加入 `--cookies`。

插件允许使用代理时，下载和发现命令都加入设置页的全局代理：

```text
--proxy <settings.proxy>
```

插件 `proxy=false` 时完全省略该参数。

首选命令无法启动时，应用按以下顺序尝试同一组参数：

```text
py -m yt_dlp <args>
python -m yt_dlp <args>
python3 -m yt_dlp <args>
```

如果首选程序已经启动但退出码非 0，不会因为退出码失败而重复尝试 Python fallback。

### 7.5 隐藏黑框和取消实现

所有 yt-dlp 入口都经过 `hidden_command`：

```rust
#[cfg(windows)]
command.creation_flags(0x08000000);
```

`0x08000000` 是 Windows `CREATE_NO_WINDOW`。因此发现、下载、版本检查以及 Python fallback 都不会创建控制台窗口。

发现和版本检查使用 `output()`。可取消的下载使用 `spawn()`：

1. stderr 由独立线程持续读取，避免管道填满后阻塞子进程。
2. Rust 每 100ms 调用 `try_wait()`。
3. `cancel_download` 对正在下载的任务写入内存取消集合。
4. 下载循环检测到请求后调用 `child.kill()` 和 `wait()`，再把任务写成 `canceled`。
5. 排队任务取消时不启动进程，直接写成 `canceled`。

取消请求不会把已完成任务改成取消；已完成、已取消和失败任务的操作统一是“重新下载”。

## 8. 前端任务 UI

### 8.1 层级显示

前端在视频级分页后，以以下三层结构渲染当前页：

```text
网站
└── 收藏夹来源
    └── 视频任务
```

列表使用真正的 `ul/li` 树结构：网站是一级 `treeitem`，收藏夹是该网站下的二级 `treeitem`，视频任务是收藏夹下的叶子节点。网站和收藏夹节点各自有父节点展开按钮，子节点通过嵌套列表、左边界和逐级缩进显示；不是把网站、收藏夹和视频放在同一个列表后再做视觉分组。网站/收藏夹计数只统计当前页中的视频。

视频标题优先显示同步得到的 `title`；历史数据中的 `NA`、`N/A` 或 ID 会在启动时尝试从已下载文件名恢复，也会在下一次同步或下载成功后由后端刷新。

### 8.2 大量视频时的行为

当前 `list_tasks` 返回当前配置来源的完整任务数组，但前端不会一次把全部任务 DOM 渲染出来：

- 默认每页 50 个视频，可切换 25 或 100。
- 支持标题、URL、视频 ID、站点和收藏夹搜索。
- 支持按 `queued`、`downloading`、`completed`、`canceled`、`failed` 筛选。
- 先过滤和分页，再按网站/收藏夹嵌套，只渲染当前页。
- 页面切换不会改变任务状态；下载进度通过 `tasks-changed` 事件刷新。
- 当搜索或状态筛选变化时回到第一页；没有匹配项时显示空结果状态。

这能避免大量历史视频导致单个巨大 DOM 列表。后续如果任务量达到 IPC 传输本身成为瓶颈，应把 `list_tasks` 扩展为后端分页查询；当前实现的分页边界在 UI 渲染层。

### 8.3 前端调用的任务 commands

| UI 操作 | Tauri command | 后端行为 |
| --- | --- | --- |
| 下载排队任务 | `start_download` | 启动单下载 worker；任务仍使用已有记录。 |
| 取消排队/下载任务 | `cancel_download` | 排队任务立即变为 `canceled`；运行中任务终止子进程。 |
| 已完成/已取消/失败重新下载 | `redownload_download` | 变为 `queued`，设置 `--force-overwrites`，启动 worker。 |

任务状态变化后，后端发出：

```text
tasks-changed
```

事件 payload 是完整任务数组。同步结束后发出：

```text
sync-complete
```

其 payload 是 `Vec<SyncResult>`。只要其中一个来源有错误，前端就显示：

```text
同步完成，但部分站点返回错误
```

并追加对应的插件、收藏夹和错误信息；其他成功来源的任务仍然保留。

## 9. 自动同步和手动操作

| 触发方式 | 是否读取网站 | 是否新增任务 | 是否启动 worker | 是否激活定时同步 |
| --- | --- | --- | --- | --- |
| 手动“立即同步” | 是 | 新 URL 才新增 | `auto_download=true` 时是 | 同步成功后是 |
| 定时同步 | 是 | 新 URL 才新增 | `auto_download=true` 时是 | 已经激活，完成后重新计算下一次时间 |
| 应用启动，`sync_on_start=false` | 否 | 使用已保存任务 | `auto_download=true` 时处理 queued | 否 |
| 应用启动，`sync_on_start=true` | 后台执行一次 | 新 URL 才新增 | `auto_download=true` 时是 | 首次同步成功后是 |
| “下载”按钮 | 否 | 不新增 | 是 | 不改变 |
| “取消下载”按钮 | 否 | 不新增 | 取消当前任务/进程 | 不改变 |
| “重新下载”按钮 | 否 | 不新增 | 变 queued 并启动 | 不改变 |

启动时调度线程始终存在，但 `sync_schedule_active=false` 时只等待，不读取网站。定时同步成功或失败后都会重新设置下一次时间，避免失败时立即忙循环。前端通过 `get_sync_status` 读取：

```json
{
  "active": true,
  "next_sync_at": 1770000000
}
```

`next_sync_at` 是 Unix 时间戳秒数，前端在仪表盘每秒计算并显示倒计时；未激活时显示“定时同步尚未启动”。保存设置时，如果调度已经激活，会按新的 `interval_minutes` 重新计算下一次时间。

`auto_download=false` 只阻止同步完成后自动启动 worker；它不阻止同步发现视频，也不阻止新任务进入 `queued`。

## 10. 日志

### 10.1 文件和等级

日志文件为：

```text
<app_data_dir>/logs/favfetch.log
```

默认等级是 `info`。设置页可以选择：

```text
error | warn | info | debug | trace | off
```

修改设置后，Rust 同时更新 `config.json` 和运行时 logger，不需要重启应用。

### 10.2 记录的事件

当前会记录以下关键生命周期：

- 应用和 logger 初始化。
- 设置保存、插件保存/删除/启用状态变化。
- 同步开始、结束、来源数量、失败来源。
- yt-dlp 进程启动和 Python fallback。
- 下载任务开始、完成、失败、取消。
- 定时同步整体失败和 worker 错误。

Cookie 值、Cookie 文件内容、代理凭据和完整 yt-dlp 参数不会写入日志。尤其是命令参数可能包含 `--cookies` 路径、代理地址或视频 URL，因此日志只记录程序名、任务 ID、插件 ID 和来源 ID 等必要上下文。

## 11. 错误隔离和恢复

来源级同步失败不会中止其他来源：

```text
插件 A / 来源 1 -> 成功 -> 写入来源 1/tasks.json
插件 A / 来源 2 -> 失败 -> SyncResult.error
插件 B / 来源 1 -> 继续执行
```

下载失败只影响当前任务。worker 会记录任务错误并继续查找下一个 `queued` 任务。任务文件写入失败、进程启动失败等 worker 外层错误也会尝试把任务标为 `failed`，避免任务永久停留在 `downloading`。

成功判定是 yt-dlp 退出码为 0。当前没有额外扫描文件完整性，也没有自动删除收藏夹中已经被用户移除的视频历史记录。

## 12. 开发验证

修改同步、任务、进程参数或 UI 后运行：

```powershell
cargo fmt --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
npm run check:frontend
git diff --check
```

构建完整 Tauri 应用：

```powershell
npm run build
```

建议手动验证：

1. 设置一个自定义下载目录，确认生成 `<site>/<favorite> [source-id]`。
2. 同一收藏夹同步两次，确认相同 URL 只存在一个任务。
3. 把相同视频放入两个收藏夹，确认两个收藏夹各有自己的任务和文件目录。
4. 让一个任务下载中，点击“取消下载”，确认进程结束且状态为 `canceled`。
5. 对 `completed`、`canceled` 和 `failed` 任务点击“重新下载”，确认命令含 `--force-overwrites`。
6. 关闭应用后重启，确认上次的 `downloading` 任务恢复为 `queued`。
7. 修改日志等级，确认 `logs/favfetch.log` 按新等级记录。
8. 默认配置启动时确认不访问网站；点击“立即同步”后确认倒计时出现，修改间隔后确认下一次时间重新计算。
9. 打开 `sync_on_start`，重启后确认后台完成一次同步并激活倒计时。
10. 设置 API 间隔和下载限速，确认发现命令含 `--sleep-requests`，下载命令含 `--limit-rate`。
11. 造出超过一页的任务，验证搜索、状态筛选、网站→收藏夹→视频嵌套和分页不会一次渲染全部视频。
