# FavFetch 内置网页登录与 Cookie 方案分析

状态：架构分析，仅供审查，暂不实现。

## 1. 问题定义

FavFetch 当前使用 Tauri 构建。界面是 HTML/CSS/JavaScript，运行在 Tauri 提供的 WebView 中；真正执行 yt-dlp 的是 Rust 后端。

用户希望在 FavFetch 中直接打开视频网站，让用户完成登录，然后使用该登录态读取收藏夹和下载视频。

这个需求包含三个不同问题：

1. 如何在应用中显示目标网站页面。
2. 如何让目标网站在应用内保存登录态。
3. 如何让 Rust/yt-dlp 使用这个登录态。

前两个问题相对容易，第三个问题决定了整个方案的复杂度。核心原因是：

```text
Tauri WebView 的浏览器 Profile
    !=
Microsoft Edge/Chrome 的用户 Profile
```

即使 Windows 上的 Tauri WebView 使用 WebView2 内核，它也有独立的用户数据目录、Cookie 数据库、缓存和存储空间。下面的命令：

```text
yt-dlp --cookies-from-browser edge
```

读取的是已安装 Edge 的用户 Profile，不会自动读取 FavFetch WebView 的 Cookie。

## 2. 相关概念

### 2.1 WebView

WebView 是嵌入桌面应用中的浏览器渲染控件。它可以加载 HTML、执行 JavaScript、维护 Cookie、Local Storage、Session Storage 和缓存。

Tauri 在不同系统上使用不同的系统 WebView：

| 平台 | 常见 WebView 引擎 |
| --- | --- |
| Windows | WebView2/Chromium 内核 |
| macOS | WKWebView/WebKit |
| Linux | WebKitGTK |

因此，在 Windows 上验证可行的 Cookie 读取方案，不代表 macOS/Linux 一定有相同 API 和行为。

### 2.2 Cookie

Cookie 通常包含以下属性：

- `name`：名称。
- `value`：值。
- `domain`：作用域，例如 `.bilibili.com`。
- `path`：路径作用域。
- `expires`：过期时间。
- `secure`：是否只通过 HTTPS 发送。
- `httpOnly`：是否禁止网页 JavaScript 读取。
- `sameSite`：跨站请求限制。

登录 Cookie 往往是 `HttpOnly`、`Secure` 或 `SameSite` Cookie。网页中的：

```javascript
document.cookie
```

不能保证读到完整登录态，尤其不能读取 `HttpOnly` Cookie。

### 2.3 浏览器 Profile

浏览器 Profile 是 Cookie、Local Storage、IndexedDB、缓存和登录状态的集合。Edge 的 Profile 通常由浏览器进程持有数据库锁，并使用操作系统加密保护敏感 Cookie。

WebView 也有自己的 Profile，但它通常不等同于 Edge 的 `Default` Profile。因此：

- 在 Edge 中登录，不等于在 FavFetch WebView 中登录。
- 在 FavFetch WebView 中登录，也不等于 `--cookies-from-browser edge` 可以读取。

### 2.4 yt-dlp 的 Cookie 输入方式

yt-dlp 常见的两种方式是：

```text
--cookies-from-browser edge
```

由 yt-dlp 根据浏览器名称定位并读取浏览器 Profile。它适合 Edge、Chrome 等受支持浏览器。

```text
--cookies cookies.txt
```

由调用方提供 Cookie 文件。若 FavFetch 使用自己的 WebView，就需要先通过 WebView 原生 Cookie API 获取 Cookie，再转换为 yt-dlp 能读取的格式。

## 3. 评价方案时的关键边界

需要区分三个执行上下文：

```text
FavFetch 主界面 WebView
    └── tauri://localhost 或应用内部页面

目标网站 WebView
    └── https://目标站点

Rust 后端进程
    └── HTTP 请求、文件操作、yt-dlp 子进程
```

这些上下文之间默认不能互相读取全部数据：

- 主界面不能直接读取目标网站的 Cookie。
- 目标网站的 JavaScript 不能自动访问 Tauri 本地文件或命令。
- Rust 后端不能凭空看到 WebView 的 HttpOnly Cookie。
- 需要通过明确的 WebView Cookie API、IPC 消息或 API 响应完成数据交接。

## 4. 方案一：iframe 嵌入目标网站

### 4.1 原理

在 FavFetch 主页面中使用：

```html
<iframe src="https://www.bilibili.com/"></iframe>
```

浏览器会为 iframe 加载独立的页面上下文。若用户登录成功，Cookie 会归属于对应的网站域名，而不是 FavFetch 的应用域名。

### 4.2 为什么通常不可行

目标网站可以通过响应头禁止被嵌入：

```text
X-Frame-Options: DENY
X-Frame-Options: SAMEORIGIN
Content-Security-Policy: frame-ancestors ...
```

`SAMEORIGIN` 要求父页面和 iframe 页面拥有相同的协议、主机和端口。FavFetch 的本地页面与 Bilibili、YouTube 等网站不是同源，因此不能满足这个条件。

即使网站允许 iframe，也存在同源策略限制：

- FavFetch 主页面不能直接读取 iframe 的 DOM。
- FavFetch 主页面不能读取 iframe 的 `document.cookie`。
- 跨窗口消息只能通过 `postMessage`，并且必须严格校验 `origin`。
- iframe 内的登录结果不能自动转换成 yt-dlp 可用的 Cookie。

### 4.3 结论

iframe 适合嵌入明确允许第三方集成的页面，不适合作为通用视频网站登录方案。它不能解决 Cookie 传递问题，且常常直接被网站的安全策略阻止。

## 5. 方案二：把目标网站导航到主 WebView

### 5.1 原理

让当前 Tauri WebView 从 FavFetch 页面导航到目标网站：

```text
FavFetch 页面 -> https://space.bilibili.com/...
```

目标网站会在这个 WebView Profile 中登录并保存 Cookie。

### 5.2 主要问题

这会销毁或覆盖 FavFetch 主界面。用户登录后，应用原来的 HTML/JS 页面已经不在当前 WebView 中。

如果再导航回 FavFetch 页面，虽然 WebView Cookie 仍可能保留，但应用页面与目标网站之间的状态交接需要额外设计，并且用户体验很差。

更严重的是，若应用主 WebView 开启了全局 Tauri API，例如当前配置中的：

```json
"withGlobalTauri": true
```

就必须确认远程网站页面不会获得调用 Tauri IPC 的能力。否则，目标网站或其加载的第三方脚本理论上可能尝试调用应用暴露的本地命令。

### 5.3 结论

不建议把远程网站导航到主 WebView。应用页面和远程网站页面应使用不同的 WebView 生命周期和安全权限。

## 6. 方案三：独立 Tauri WebView 登录，网页上下文直接调用 API

### 6.1 原理

为每个站点打开独立的登录窗口：

```text
主窗口
  └── 登录窗口 WebView
       └── https://www.bilibili.com/
```

用户在登录窗口中输入账号信息。之后，目标网站在同一个 WebView 上下文中发起 API 请求，浏览器会自动附带该 WebView 的 Cookie。

以 Bilibili 为例，登录窗口可以请求：

```text
https://api.bilibili.com/x/web-interface/nav
https://api.bilibili.com/x/v3/fav/folder/created/list-all
https://api.bilibili.com/x/v3/fav/resource/list
```

应用不需要拿到原始 Cookie，只需要接收已经解析后的数据，例如：

```json
{
  "bvid": "BV1U8MS65Efm",
  "title": "视频标题",
  "url": "https://www.bilibili.com/video/BV1U8MS65Efm"
}
```

### 6.2 数据流

```text
用户在 WebView 登录
  -> 网站设置 WebView Cookie
  -> 网站页面/API 自动携带 Cookie
  -> 页面脚本或站点 provider 获取 JSON
  -> 只把标准化视频数据发送给 Rust
  -> Rust 去重并加入下载队列
```

### 6.3 可行的实现方式

#### 方式 A：站点页面自身完成请求

让登录窗口打开网站收藏页面，然后通过受控的页面通信获取页面数据。

优点：

- Cookie 从不离开 WebView。
- `HttpOnly` Cookie 由浏览器自动处理。
- 不需要导出 Cookie 文件。

缺点：

- 不同站点页面 DOM 结构完全不同。
- 页面改版会导致采集逻辑失效。
- 需要向页面注入脚本或依赖站点页面结构。
- 很难做成通用插件。

#### 方式 B：在目标网站上下文中执行 API 请求

在目标网站同源页面中调用 `fetch`，由浏览器自动携带 Cookie，再把响应传给应用。

优点：

- 比解析页面 DOM 稳定。
- 适合 Bilibili 这种有明确 JSON 接口的站点。
- 不需要把 Cookie 交给 Rust 或 yt-dlp。

缺点：

- 需要站点 API 配置或 provider。
- API 可能要求 CSRF token、Referer、特殊签名或动态参数。
- 页面上下文受 CORS、同源策略和网站 CSP 影响。
- 不能覆盖所有 yt-dlp 支持的网站。

### 6.4 安全要求

目标网站 WebView 必须是受限的远程内容窗口：

- 不向远程页面暴露不必要的 Tauri API。
- IPC 消息只允许白名单事件和数据结构。
- 严格校验消息来源和目标站点域名。
- 不允许远程页面直接调用文件系统、Shell 或应用配置命令。
- 不把主窗口的敏感状态注入远程页面。

### 6.5 结论

这是处理 Bilibili 等明确 API 站点的较好方案，但它本质上是“站点 API 采集器”，不是通用 yt-dlp Cookie 方案。每个站点仍需要 API 适配或内置 provider。

## 7. 方案四：独立 Tauri WebView 登录，再导出 Cookie 给 yt-dlp

当前实现采用本方案。每个插件使用独立的 Tauri WebView 窗口和持久化 Profile；用户点击“打开登录”完成登录，再点击“保存 Cookie”。Tauri 2.11 的 `cookies_for_url` 在 Rust 侧读取 WebView Cookie Store，并包含 HTTP-only 和 secure Cookie。应用将结果写入应用数据目录的 `cookies/<plugin_id>.txt`，同步和下载时通过 yt-dlp 的 `--cookies` 参数使用该文件。

### 7.1 原理

登录仍在独立 WebView 中完成，但同步时不让网页自己获取视频，而是由应用读取 WebView 的 Cookie Store：

```text
WebView Cookie Manager
  -> Cookie 对象列表
  -> 转换为应用数据目录中的 Netscape Cookie 文件
  -> yt-dlp --cookies cookies/<plugin_id>.txt
  -> 读取收藏列表或下载视频
  -> 保留文件，直到用户重新保存或移除插件
```

这条路径可以继续使用当前的 yt-dlp 插件模型，因此理论覆盖面比 API 方案更广。

### 7.2 为什么必须使用原生 Cookie API

网页 JavaScript 无法完整读取 Cookie，原因包括：

- `HttpOnly` Cookie 不可被 `document.cookie` 读取。
- Cookie 可能位于不同的 domain/path 作用域。
- Cookie Store 的数据库由 WebView 引擎管理。
- 直接读取 WebView 数据目录会遇到数据库锁和加密格式问题。

因此需要使用对应 WebView 引擎提供的 Cookie Manager，例如 Windows WebView2 的 Cookie Manager。macOS 和 Linux 需要分别寻找对应实现，不能假设 API 完全一致。

### 7.3 Cookie 转换要求

yt-dlp 的 Cookie 文件通常使用 Netscape 格式。转换时至少要保留：

- domain
- include subdomains
- path
- secure
- expiration
- name
- value

不能只复制名称和值，否则可能出现 Cookie 发送范围错误、登录失败或跨站 Cookie 被错误使用。

### 7.4 Cookie 文件安全

Cookie 文件等价于短期登录凭证，必须按敏感文件处理：

1. 只把文件写入应用数据目录，不写入仓库、下载目录或插件目录。
2. 限制文件权限，只允许当前用户访问。
3. 不把路径和内容写入普通日志。
4. yt-dlp 只通过独立参数接收文件路径，不通过 Shell 拼接命令。
5. 用户重新点击“保存 Cookie”时覆盖文件；移除插件时删除对应文件。
6. 处理取消同步和进程崩溃后的清理策略。

Windows 上还要考虑文件删除失败、杀毒软件短暂占用和子进程仍未退出等情况。必要时应先等待 yt-dlp 进程结束，再删除文件。

### 7.5 Cookie 生命周期问题

WebView 可能在同步过程中刷新 Cookie，例如：

- session 续期。
- CSRF token 更新。
- 登录状态失效。
- 用户在 WebView 中退出登录。

当前实现把 Cookie 文件作为用户明确点击“保存 Cookie”后生成的持久缓存。Cookie 刷新由用户再次点击“保存 Cookie”触发；如果站点登录状态失效，同步错误会指向对应插件或来源。

### 7.6 优点和缺点

优点：

- 能继续使用 yt-dlp 的大量站点支持。
- 用户不需要安装或打开 Edge。
- Cookie 不必导入系统 Edge。
- 可为每个站点使用独立 Profile。

缺点：

- 需要实现 WebView Cookie Manager 到 yt-dlp 的桥接。
- 需要处理 Cookie 格式、权限和生命周期。
- 跨平台实现成本高。
- 某些网站会识别 WebView 环境并触发风控。
- Cookie 一旦导出到文件，攻击面明显增大。

### 7.7 结论

如果目标是“在应用内登录后，尽量继续复用 yt-dlp”，这是最通用的长期方案，但安全和跨平台工作量最高。

## 8. 方案五：使用外部 Edge/Chrome 登录

### 8.1 原理

用户在系统浏览器中登录：

```text
Microsoft Edge Profile
  -> yt-dlp --cookies-from-browser edge
```

yt-dlp 直接定位浏览器 Profile，复制 Cookie 数据库并使用当前 Windows 用户权限解密 Cookie。

### 8.2 旧的外部浏览器流程

旧实现中的浏览器选择会被 Rust 转换为：

```text
--cookies-from-browser edge
```

Rust 不读取 Cookie 内容，而是让 yt-dlp 负责浏览器识别、数据库复制和解密。

### 8.3 浏览器运行时的锁定问题

当 Edge 正在使用 Cookie 数据库时，yt-dlp 可能无法复制数据库并返回：

```text
Could not copy Chrome cookie database
```

这里的 `Chrome` 是 Chromium Cookie 数据库的通用错误文字，Edge 也可能出现。

当前实现不再从外部 Edge/Chrome Profile 读取 Cookie，也不再要求用户完全退出浏览器；本节只保留作为历史方案对照。

### 8.4 优点和缺点

优点：

- 实现成本最低。
- 使用用户真正的浏览器环境，网站兼容性通常最好。
- 不需要 FavFetch 实现跨平台 Cookie Manager。
- Cookie 解密和数据库处理交给 yt-dlp/浏览器工具链。

缺点：

- 用户需要安装对应浏览器并登录。
- 读取时可能需要关闭浏览器。
- 应用不能方便地检测登录状态。
- 不能直接使用 Tauri WebView 中的登录态。
- 多 Profile 和浏览器版本差异需要额外处理。

### 8.5 结论

这是当前架构最稳妥的方案，适合作为默认或备用认证模式。

## 9. 方案六：浏览器扩展或 DevTools/CDP 桥接

### 9.1 浏览器扩展

扩展运行在用户的 Edge/Chrome 中，可以通过浏览器提供的 Cookie API 读取指定域名的 Cookie，再通过本地通信接口发送给 FavFetch。

数据流：

```text
Edge/Chrome 扩展
  -> 浏览器 Cookie API
  -> Native Messaging 或本地 HTTP 通道
  -> FavFetch Rust
  -> yt-dlp/API
```

优点：

- 使用用户实际浏览器 Profile。
- 不一定需要关闭浏览器。
- 浏览器扩展可以更好地检测当前登录页面。

缺点：

- 需要安装和更新扩展。
- 需要处理扩展权限和应用身份验证。
- Native Messaging 配置复杂。
- Cookie 仍然需要跨进程传递。
- 不同浏览器商店和安装机制增加发布成本。

### 9.2 DevTools Protocol/CDP

如果 Edge 以远程调试端口启动，应用可以通过 Chrome DevTools Protocol 与浏览器通信，读取页面、执行脚本或调用 Network/Cookie 域接口。

优点：

- 可以操作真实浏览器上下文。
- 可以访问页面运行时和部分 Cookie/网络信息。
- 不需要复制浏览器数据库。

缺点：

- 必须以远程调试模式启动浏览器。
- 现有普通 Edge 进程通常没有开放调试端口。
- 调试端口本身是高权限接口，暴露后相当于允许控制整个浏览器。
- 用户体验、进程管理和安全验证都比较复杂。
- 不适合作为普通用户的默认登录方式。

### 9.3 结论

扩展和 CDP 更适合作为高级集成或开发工具，不建议作为 FavFetch 的第一版普通用户方案。

## 10. 方案对比

| 方案 | 登录位置 | Cookie 交接 | yt-dlp 复用 | 通用性 | 安全复杂度 | 推荐程度 |
| --- | --- | --- | --- | --- | --- | --- |
| iframe | 主页面内 | 基本不可行 | 否 | 低 | 中 | 不推荐 |
| 主 WebView 导航 | 主 WebView | 需要额外桥接 | 否 | 低 | 高 | 不推荐 |
| 独立 WebView + API | WebView | Cookie 不离开 WebView | 否，使用 API 结果 | 中 | 中高 | 适合 API 站点 |
| 独立 WebView + Cookie 导出 | WebView | Cookie Manager/应用数据文件 | 是 | 高 | 高 | 当前方案 |
| 外部 Edge/Chrome | 系统浏览器 | yt-dlp 直接读取 | 是 | 高 | 中 | 当前首选/备用 |
| 浏览器扩展 | 系统浏览器 | 扩展桥接 | 是 | 高 | 高 | 高级方案 |
| CDP | 系统浏览器 | 调试协议 | 是 | 高 | 很高 | 不建议默认使用 |

## 11. Bilibili 的适用性分析

Bilibili 同时适合 API 方案和 yt-dlp 方案：

### API 方案

登录 WebView 可以直接请求：

```text
/x/web-interface/nav
/x/v3/fav/folder/created/list-all
/x/v3/fav/resource/list
```

应用得到 `bvid` 后，可以生成：

```text
https://www.bilibili.com/video/{bvid}
```

这种方式不需要把 Cookie 交给 yt-dlp，但需要实现 Bilibili 专用采集器。

### yt-dlp 方案

使用收藏夹 URL：

```text
https://space.bilibili.com/<uid>/favlist?fid=<folder_id>
```

由 yt-dlp 负责提取。若登录在 Tauri WebView 中完成，就必须解决 WebView Cookie 到 yt-dlp 的桥接；仅仅显示登录页面是不够的。

### Bilibili 特有风险

- WebView User-Agent 或运行环境可能触发风控。
- API 可能要求特定 Referer、CSRF 或动态参数。
- 收藏夹属于登录态数据，不能使用无 Cookie 的普通 HTTP 请求替代。
- 收藏夹列表中的 `id`、`fid` 和视频数字 `id` 不是同一个概念。

## 12. 安全威胁模型

### 12.1 远程页面调用本地能力

如果远程站点和 FavFetch 主页面共用一个暴露 Tauri API 的 WebView，远程脚本可能尝试调用本地命令或读取应用状态。

缓解措施：

- 登录 WebView 独立创建。
- 不向远程页面注入完整 Tauri API。
- IPC 只暴露最小白名单命令。
- 校验来源域名和消息结构。
- 不允许远程内容执行 Shell、文件读写或配置修改。

### 12.2 Cookie 泄漏

Cookie 可能等价于登录凭证。风险来源包括：

- 日志打印 Cookie 文件路径或内容。
- 临时文件权限过宽。
- 崩溃后遗留临时文件。
- 错误地将 Cookie 放入插件 JSON。
- 通过异常信息上传远程日志。

缓解措施：

- 尽量采用 WebView 内 API 方案，避免导出 Cookie。
- 必须导出时只在短时间内使用。
- 设置临时文件访问权限。
- 完成后清理，并处理取消、异常和崩溃恢复。
- 永不在 UI、日志或错误信息中显示 Cookie 值。

### 12.3 登录窗口钓鱼风险

内置网页可能让用户误以为自己在官方浏览器中。登录窗口应显示：

- 当前域名。
- HTTPS 状态。
- 明确的“这是第三方网站登录页面”提示。
- 退出登录和清除站点数据的入口。

不应通过自定义表单收集用户名和密码，再代替网站登录。

## 13. 推荐的产品架构

建议保留多种认证模式，而不是一次性替换当前方案：

```text
认证模式
├── external_browser
│   └── Edge/Chrome + yt-dlp --cookies-from-browser
├── app_webview_api
│   └── 独立 WebView + 站点 API/provider
└── app_webview_cookie_bridge
    └── 独立 WebView + Cookie Manager + yt-dlp --cookies
```

推荐默认顺序：

1. 站点有稳定 API/provider：使用 `app_webview_api`。
2. 站点主要由 yt-dlp 支持：使用 `external_browser`，后续再增加 Cookie bridge。
3. 网站明确不兼容 WebView：回退到 `external_browser`。

这样可以避免为了 Bilibili 的 API 需求，把所有网站都强行变成 API 插件；也可以避免为了复用 yt-dlp 而过早引入高风险 Cookie 导出机制。

## 14. 分阶段建议

### 阶段一：认证窗口原型

- 独立 WebView 登录窗口。
- 每个站点独立持久化 Profile。
- 显示域名和登录状态。
- 支持退出登录和清除站点数据。
- 暂时只用于 API/provider 站点，不向 yt-dlp 导出 Cookie。

### 阶段二：Bilibili API provider

- 使用登录 WebView 上下文获取 UID、收藏夹列表和视频列表。
- 处理 `id` 到 `media_id` 的映射。
- 处理分页和 `bvid` 映射。
- Rust 只接收标准化 `VideoItem`。

### 阶段三：Cookie bridge

- 评估各平台 Cookie Manager 能力。
- 设计临时 Cookie 文件生命周期。
- 只允许明确授权的站点域名。
- 加入安全日志和清理测试。
- 让 yt-dlp 来源可以选择 `app_webview_cookie_bridge`。

### 阶段四：外部浏览器 fallback

- 保留 Edge/Chrome 选择。
- 解释浏览器完全退出要求。
- 处理 Cookie 数据库锁错误。
- 作为 WebView 登录失败或网站不兼容时的回退路径。

## 15. 最终结论

“在软件中显示目标网页并让用户登录”本身是可行的，但它只解决了登录发生的位置，没有自动解决登录态如何被后端和 yt-dlp 使用的问题。

从工程风险和可维护性看：

- iframe 和主 WebView 导航不适合作为通用方案。
- 独立 WebView + API/provider 适合 Bilibili 等接口明确的网站。
- 独立 WebView + Cookie bridge 最通用，但安全和跨平台成本最高。
- 外部 Edge/Chrome 目前实现最简单、浏览器兼容性最好，应继续保留。

推荐采用混合架构：

```text
API/provider 站点 -> 独立 WebView 登录
普通 yt-dlp 站点 -> 外部浏览器
后续逐步增加 -> WebView Cookie bridge
```
