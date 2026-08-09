# FavFetch 插件方案提案：从单一网址到多来源采集器

状态：schema v2 已实现；本文仍保留未来 JSON API、RSS 和 provider 的设计草案。

当前运行时不兼容旧插件格式：加载时只接受 `schema_version: 2`，旧的 `collection_url`、`cookie_browser` 字段不会被迁移。认证使用插件自己的登录 WebView 和 Cookie 文件；`proxy: true` 仍然只表示使用设置页的全局代理。

## 1. 背景

当前插件模型只有一个 `collection_url`：

```json
{
  "id": "bilibili",
  "collection_url": "https://space.bilibili.com/675045771/favlist?fid=1050852471"
}
```

这个模型简单，但有明显限制：

- 一个站点只能配置一个收藏列表。
- 多个 Bilibili 收藏夹需要重复创建插件，插件 ID 又不能重复。
- 所有站点都必须依赖 yt-dlp 的 URL 提取器。
- 无法描述需要分页的 JSON API。
- 无法把 API 返回字段映射为统一的 `VideoItem`。
- 无法表达 RSS、多个播放列表、多个 API 来源或站点专用接口。
- 一个来源失败时，错误只能归到整个站点，无法定位到具体收藏夹。

这说明插件应从“一个网址”升级为“一个站点插件包含多个采集来源”。

## 2. 目标和边界

### 目标

新方案应支持：

1. 一个插件包含多个收藏来源。
2. 一个来源可以是 yt-dlp URL、JSON API、RSS/Atom 或内置站点 provider。
3. 每个插件可以通过独立登录 WebView 保存自己的 Cookie 文件，并按插件开关继承全局代理。
4. 支持分页、游标、字段映射和稳定去重。
5. 一个来源失败不影响同一插件的其他来源。
6. 不执行插件 JSON 中的任意代码，旧版格式不做兼容迁移。
7. 插件配置保持声明式，不在 JSON 中执行任意代码。

### 边界

不存在一个纯 JSON 格式可以稳定处理所有视频网站。以下情况通常需要 yt-dlp 更新或站点专用 provider：

- 请求参数需要 JavaScript 签名。
- API 需要动态 WBI、X-Bogus 或类似签名。
- 页面必须运行 JavaScript 才能生成请求。
- 登录流程有验证码、设备验证或复杂风控。
- 视频地址需要多步接口调用才能得到。

因此建议采用分层模型：简单站点使用声明式来源，复杂站点使用 yt-dlp 或受控的内置 provider。

## 3. 推荐的总体模型

```text
Plugin
├── 基本信息
├── 默认网络和认证设置
└── Sources[]
    ├── yt-dlp URL 来源
    ├── JSON API 来源
    ├── RSS/Atom 来源
    └── 内置 provider 来源
```

插件负责描述一个站点；来源负责描述一个具体收藏夹、播放列表、点赞列表或 API 查询。

同一个插件可以这样组织：

```text
Bilibili
├── 默认收藏夹
├── 编程收藏夹
└── 音乐收藏夹
```

同步时先分别采集来源，再合并和去重。这样不需要为每个收藏夹创建一个新的插件。

## 4. Manifest v2 草案

建议加入 `schema_version`，避免以后无法区分旧格式和新格式：

```json
{
  "schema_version": 2,
  "id": "example-site",
  "name": "Example Site",
  "site": "videos.example.com",
  "description": "Example liked videos",
  "enabled": true,
  "proxy": true,
  "login_url": "https://videos.example.com/",
  "sources": [
    {
      "id": "likes",
      "name": "Liked videos",
      "enabled": true,
      "adapter": "yt-dlp",
      "url": "https://videos.example.com/me/likes"
    }
  ]
}
```

### 4.1 插件级字段

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `schema_version` | number | Manifest 格式版本，当前提案为 `2`。 |
| `id` | string | 插件唯一 ID，只允许安全文件名字符。 |
| `name` | string | 显示名称。 |
| `site` | string | 站点域名，用于显示和日志。 |
| `description` | string | 插件说明。 |
| `enabled` | boolean | 是否启用整个插件。 |
| `proxy` | boolean | 是否使用设置页中配置的全局代理。 |
| `login_url` | string | 独立登录 WebView 的起始 URL，可为空。 |
| `sources` | array | 一个或多个采集来源。 |

### 4.2 来源级字段

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `id` | string | 插件内唯一来源 ID。 |
| `name` | string | 收藏夹或来源的显示名称。 |
| `enabled` | boolean | 是否同步此来源。 |
| `adapter` | string | 采集器类型，如 `yt-dlp`、`json-api`、`rss`、`provider`。 |
| `url` | string | `yt-dlp` 或 RSS 来源使用的地址。 |
| `request` | object | JSON API 来源使用的 HTTP 请求描述。 |
| `extract` | object | 从响应中选择列表和字段的规则。 |
| `pagination` | object | 页码或游标分页规则。 |
| `inputs` | array | 用户需要为此来源填写的参数。 |
| `network` | object | 对插件默认网络设置的覆盖。 |

## 5. 网络、Cookie 和代理

当前运行时的网络和认证语义是：

- `proxy: true` 只使用设置页中的全局代理；`false` 直连。
- `login_url` 非空时，插件必须先在独立 WebView 中登录并保存 Cookie。
- Cookie 由 Rust 通过 Tauri WebView Cookie API 读取，写入应用数据目录的 `cookies/<plugin_id>.txt`，不写入 manifest、任务文件或日志。
- 来源当前只支持 `adapter: "yt-dlp"`，以后可以增加 JSON API、RSS 或内置 provider。

不建议支持以下配置：

```json
{
  "headers": {
    "Cookie": "SESSDATA=..."
  }
}
```

Cookie 值不会出现在插件 JSON、任务 JSON、日志或 UI 中。

## 6. 三类声明式来源

### 6.1 `yt-dlp` 来源

这是当前实现的自然扩展，适合 YouTube、Bilibili 播放列表以及 yt-dlp 已支持的收藏页面：

```json
{
  "id": "youtube-likes",
  "name": "Likes",
  "enabled": true,
  "adapter": "yt-dlp",
  "url": "https://www.youtube.com/playlist?list=LL"
}
```

运行时行为：

1. 将 `url` 传给 yt-dlp。
2. 加上 `--flat-playlist`，只读取列表项，不立即下载媒体。
3. 使用结构化输出得到视频 ID、标题和网页地址。
4. 将输出转换为统一的 `VideoItem`。

优点是实现成本低、站点覆盖广。缺点是依赖 yt-dlp 对站点的支持，且不能保证所有私人收藏页面都能提取。

### 6.2 `json-api` 来源

适合有稳定 JSON 列表接口的站点。Bilibili 收藏夹就是一个典型例子：

```json
{
  "id": "bilibili-default",
  "name": "默认收藏夹",
  "enabled": true,
  "adapter": "json-api",
  "inputs": [
    {
      "id": "folder_id",
      "label": "收藏夹 ID",
      "type": "number",
      "required": true,
      "value": "1050852471"
    }
  ],
  "request": {
    "method": "GET",
    "url": "https://api.bilibili.com/x/v3/fav/resource/list",
    "query": {
      "media_id": "{{inputs.folder_id}}",
      "pn": "{{page}}",
      "ps": "20",
      "platform": "web"
    }
  },
  "extract": {
    "items_path": "data.medias",
    "fields": {
      "id": "bvid",
      "title": "title",
      "url": {
        "template": "https://www.bilibili.com/video/{{bvid}}"
      }
    }
  },
  "pagination": {
    "type": "page",
    "parameter": "pn",
    "start": 1,
    "has_more_path": "data.has_more"
  }
}
```

这里的 `1050852471` 是收藏夹列表项的 `id`。Bilibili 收藏夹 URL 中的 `fid` 也使用这个 `id`，不是列表返回的另一个 `fid` 字段。

#### JSON API 字段规则

第一版建议只支持简单的点路径，不直接实现完整 JSONPath：

```text
data.medias
data.has_more
```

列表项字段使用相对于单个 item 的路径：

```text
bvid
title
```

URL 允许使用受限模板：

```text
https://www.bilibili.com/video/{{bvid}}
```

模板只做变量替换，不执行 JavaScript、Shell 或任意表达式。

#### JSON API 的实现前提

声明式配置本身不能解决以下问题：

- 浏览器 Cookie 如何安全传给 Rust HTTP 客户端。
- API 需要的 CSRF token 如何从 Cookie 或响应中得到。
- 请求需要动态签名时如何计算签名。
- API 返回 412、验证码或风控挑战时如何恢复。

因此 `json-api` 适合简单接口；需要签名的站点应使用内置 provider，而不是在 JSON 中嵌入任意脚本。

### 6.3 `rss` 来源

RSS/Atom 是最简单的通用来源之一：

```json
{
  "id": "channel-feed",
  "name": "Channel feed",
  "enabled": true,
  "adapter": "rss",
  "url": "https://videos.example.com/user/feed.xml"
}
```

默认字段可以映射为：

```text
id    <- guid 或 id
title <- title
url   <- link
```

RSS 通常不需要 Cookie，但仍可以继承代理设置。

## 7. 内置 provider：处理复杂站点

对于需要签名、动态 token 或多步请求的站点，建议增加受控的内置 provider：

```json
{
  "id": "bilibili-api",
  "name": "Bilibili 收藏夹",
  "adapter": "provider",
  "provider": "bilibili-favorites",
  "inputs": [
    {
      "id": "folder_id",
      "label": "收藏夹 ID",
      "type": "number",
      "required": true
    }
  ]
}
```

Provider 由 Rust 代码注册，例如：

```text
provider: bilibili-favorites
  读取收藏夹
  分页获取 resource/list
  提取 bvid/title
  生成标准 VideoItem
```

这样可以把 Bilibili 的接口细节、签名和错误处理放在可测试的代码中，同时避免允许插件 JSON 执行任意代码。

不建议第一版支持：

```json
"script": "在这里执行任意 JavaScript"
```

任意脚本会带来代码执行、文件读取、网络访问和供应链安全问题，也会让插件无法被可靠验证。

## 8. 参数和用户输入

一个来源往往不能只靠固定 URL，例如：

- Bilibili 的收藏夹 ID。
- 某站点的用户 ID。
- API 的频道 ID。
- 分页大小或排序方式。

建议通过 `inputs` 声明用户输入：

```json
"inputs": [
  {
    "id": "folder_id",
    "label": "收藏夹 ID",
    "type": "number",
    "required": true,
    "value": "1050852471"
  }
]
```

支持的初始类型可以很少：

| 类型 | 用途 |
| --- | --- |
| `text` | 普通 ID 或字符串。 |
| `number` | 用户 ID、收藏夹 ID、频道 ID。 |
| `url` | URL 来源。 |
| `select` | 从有限选项中选择。 |

输入值应存放在应用配置或来源配置中，不应把账号 Cookie、密码或 token 作为普通输入保存。

## 9. 分页和去重

### 9.1 分页类型

第一版可以支持三种类型：

```json
{
  "type": "page",
  "parameter": "pn",
  "start": 1,
  "has_more_path": "data.has_more"
}
```

```json
{
  "type": "cursor",
  "parameter": "cursor",
  "next_cursor_path": "data.next_cursor",
  "has_more_path": "data.has_more"
}
```

```json
{
  "type": "none"
}
```

必须设置上限，例如最大页数、最大 item 数量和单次请求超时，防止接口异常时无限同步。

### 9.2 稳定 ID

每个来源都必须映射出稳定的 `id` 和 `url`：

1. 优先使用站点稳定的视频 ID，例如 `bvid`。
2. 没有 ID 时使用规范化后的 URL。
3. 不要使用标题作为唯一 ID。

插件来源之间去重时，建议优先按规范化 URL，其次按 `plugin_id + source_id + item_id`。

## 10. 同步执行模型

建议的后端流程：

```text
读取启用的插件
  -> 遍历插件的启用来源
      -> 解析网络和 Cookie 设置
      -> 调用来源 adapter
      -> 处理分页
      -> 映射为 VideoItem
  -> 合并来源结果
  -> 去重
  -> 加入下载队列
  -> 返回插件和来源级结果
```

同步结果应从当前的：

```json
{
  "plugin_id": "bilibili",
  "items": [],
  "error": null
}
```

扩展为：

```json
{
  "plugin_id": "bilibili",
  "source_id": "bilibili-default",
  "source_name": "默认收藏夹",
  "items": [],
  "error": null,
  "pages": 10
}
```

这样界面可以显示：

```text
同步完成，但部分来源返回错误
Bilibili / 默认收藏夹：Cookie 数据库被浏览器锁定
Bilibili / 编程收藏夹：成功获取 42 个视频
```

一个来源失败时继续执行其他来源；只有所有来源都失败时，才把整个插件标记为失败。

## 11. 版本边界

当前运行时只接受下面的 schema v2 结构：

```json
{
  "schema_version": 2,
  "id": "youtube",
  "name": "YouTube",
  "site": "youtube.com",
  "login_url": "https://www.youtube.com/",
  "proxy": true,
  "sources": [
    {
      "id": "youtube-likes",
      "name": "Liked videos",
      "enabled": true,
      "adapter": "yt-dlp",
      "url": "https://www.youtube.com/playlist?list=LL"
    }
  ]
}
```

缺少 `schema_version` 或仍使用 `collection_url` 的文件会被忽略。这样可以让 schema 演进保持明确，不在启动时猜测旧字段的含义。

## 12. 界面建议

插件编辑窗口可以分成两层：

### 插件默认设置

- 插件名称和站点域名。
- 登录 URL、登录窗口和 Cookie 保存状态。
- 是否使用设置中的代理。
- 插件启用状态。

### 来源列表

每行显示：

```text
来源名称 | 类型 | 地址或参数摘要 | 最近结果 | 启用开关 | 编辑
```

来源编辑时根据 `adapter` 显示不同表单：

- `yt-dlp`：URL、来源名称和启用状态。
- `json-api`：请求 URL、参数、字段映射、分页设置。
- `rss`：Feed URL。
- `provider`：provider 名称和 provider 定义的输入参数。

建议提供“测试此来源”按钮，测试结果只显示前几条：

```text
成功：获取 3 条，下一页存在
1. 标题 A
2. 标题 B
3. 标题 C
```

不要把完整 API 响应直接显示或写入日志，因为响应可能包含个人资料和站点内部字段。

## 13. 错误和安全要求

### 错误隔离

错误至少应包含：

- `plugin_id`
- `source_id`
- adapter 类型
- 请求阶段：认证、请求、解析、分页或字段映射
- 面向用户的简短错误
- 可选的开发日志详情

### 安全限制

- 禁止插件声明任意 `Cookie` 请求头。
- 禁止在 JSON 中执行任意 JS、Shell 或动态 Rust 代码。
- 不把密码、Cookie、token 写入 manifest。
- 对请求设置超时、响应大小上限和最大页数。
- 对 URL、模板变量和 JSON 路径做严格校验。
- Cookie 读取失败时只显示“浏览器需要完全退出后重试”等可理解提示。
- provider 代码必须由应用内置并经过测试，不能从远程插件下载并执行。

## 14. 方案比较

### 方案 A：只把 `collection_url` 改成 URL 数组

```json
"collection_urls": [
  "https://example.com/likes",
  "https://example.com/watch-later"
]
```

优点是改动最小，适合多个 yt-dlp 播放列表。

缺点是仍然无法处理 JSON API、RSS、字段映射、分页和来源级错误。

### 方案 B：多来源 + 声明式 adapter

就是本文的推荐方案。

优点是扩展性和安全性比较平衡，可以先支持 yt-dlp，再逐步增加 JSON API 和 RSS。

缺点是需要设计 schema、HTTP Cookie 读取、分页和映射错误处理。

### 方案 C：每个插件运行任意脚本

优点是理论上可以处理所有网站。

缺点是安全风险最高，跨平台打包困难，脚本依赖难以管理，插件审核和调试成本也最高。

不建议作为默认方案。复杂网站应使用 yt-dlp 或内置 provider。

## 15. 建议实施顺序

### 第一阶段：多来源但只支持 yt-dlp

- 增加 `schema_version` 和 `sources[]`。
- 一个插件支持多个 yt-dlp URL。
- 不迁移 v1 `collection_url`，旧格式直接忽略。
- 增加来源级结果和错误。
- Bilibili 多收藏夹可以先通过多个 URL 来源解决。

### 第二阶段：增加 RSS 和 JSON API

- 增加 JSON 请求描述。
- 增加简单点路径字段映射。
- 增加 page/cursor 分页。
- 增加来源测试和前几条预览。
- 完成 Rust 侧 Cookie 到 HTTP 请求的安全传递。

### 第三阶段：增加内置 provider

- 为需要签名的站点提供 Rust provider。
- 先实现 Bilibili provider，自动处理收藏夹 ID、分页和字段映射。
- provider 只返回统一的 `VideoItem`，不暴露站点细节给下载队列。

## 16. 待审查的关键决策

在开始实现前，建议先确认：

1. 是否接受“一个插件包含多个来源”的核心模型？
2. 第一阶段是否只做多个 yt-dlp URL，还是直接加入 JSON API？
3. JSON API 的字段映射是否限制为简单点路径？
4. Bilibili 收藏夹是让用户填写 `id`，还是由 provider 自动读取收藏夹列表供用户选择？
5. 复杂站点是否统一通过内置 provider 处理，而不允许插件执行任意脚本？
6. 来源级错误是否需要在界面中单独展示？

综合实现成本、安全性和覆盖范围，建议选择“方案 B + 分阶段实施”：先完成多来源 yt-dlp，再增加声明式 JSON API，最后为复杂站点增加内置 provider。
