# 使用已登录 Edge 查询 Bilibili UID 和收藏夹 ID

本文记录一次在 Windows 本机上使用已登录 Microsoft Edge 检查 Bilibili 收藏夹地址的过程。目标是确认以下地址中的两个数字分别是什么：

```text
https://space.bilibili.com/<uid>/favlist?fid=<folder_id>
```

本次得到的结果是：

- 当前 Edge 登录状态：`isLogin: true`
- 当前账号 UID：`675045771`
- 默认收藏夹列表项 `id`：`1050852471`
- 同一列表项中的 `fid` 字段：`10508524`
- 收藏夹接口返回的数量：`16`
- 可用于本次测试的地址：

  ```text
  https://space.bilibili.com/675045771/favlist?fid=1050852471
  ```

文档中的 UID 和 `fid` 只用于说明本次测试结果。实际应用不应把某个用户的地址硬编码成所有用户的默认配置。

## 一、核心原理

这次操作没有直接读取、解密或导出 Edge 的 Cookie。流程是：

1. 通过 Windows UI Automation 找到已经运行的 Edge 主窗口。
2. 读取 Edge 地址栏中当前显示的 URL，确认当前页面确实是 `.../0/favlist`。
3. 仍然使用这个已经登录的 Edge 标签页访问 Bilibili API。
4. Edge 自己负责从当前 Profile 读取 Cookie，并自动把 Cookie 附加到 API 请求中。
5. 通过 UI Automation 读取 API 响应页面上渲染出来的 JSON 文本。
6. 从 JSON 中只取 `isLogin`、`mid` 和收藏夹列表中的 `id`。

因此，脚本本身没有拿到 `SESSDATA`、`bili_jct` 等 Cookie 值，也没有向 `curl`、PowerShell `Invoke-WebRequest` 或 yt-dlp 手工注入 Cookie。

## 二、使用的工具

### 1. PowerShell

用于执行 Windows 进程检查、加载 .NET 程序集以及调用 UI Automation。

### 2. Windows UI Automation

使用 .NET 的以下程序集：

```powershell
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
```

UI Automation 可以读取桌面程序暴露的辅助功能树。Edge 会把地址栏暴露为一个 `Edit` 控件，并提供 `ValuePattern`；网页正文会暴露为 `Text` 控件。

### 3. `System.Windows.Forms.SendKeys`

用于在地址栏填入 API 地址后发送 `Alt+Enter`。在 Edge 中，`Alt+Enter` 会在新标签页中打开地址，因此不会覆盖原来的页面。

```powershell
Add-Type -AssemblyName System.Windows.Forms
```

### 4. yt-dlp

本机使用的 yt-dlp 路径和版本：

```text
C:\p\greensoft\yt-dlp.exe
2026.07.04
```

yt-dlp 用于验证 Bilibili 收藏夹 URL 是否能被 `BilibiliFavoritesList` 提取器识别，以及验证浏览器 Cookie 数据库锁定问题。

## 三、检查 Edge 进程和窗口

先查看 Edge 的进程参数和 Profile：

```powershell
Get-CimInstance Win32_Process -Filter "Name = 'msedge.exe'" |
  Select-Object ProcessId, CommandLine
```

结果显示主进程使用的是默认 Profile：

```text
"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --profile-directory=Default
```

再找出真正拥有桌面窗口的 Edge 进程：

```powershell
Get-Process msedge -ErrorAction SilentlyContinue |
  Where-Object { $_.MainWindowHandle -ne 0 } |
  Select-Object Id, MainWindowTitle, MainWindowHandle
```

这一步看到当前窗口标题与 Bilibili 个人空间有关，说明可以从该窗口继续检查。

## 四、读取当前地址栏 URL

以下命令通过窗口句柄取得 Edge 的 UI Automation 根节点，再查找地址栏这个 `Edit` 控件：

```powershell
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$edge = Get-Process msedge |
  Where-Object { $_.MainWindowHandle -ne 0 } |
  Select-Object -First 1

$root = [System.Windows.Automation.AutomationElement]::FromHandle(
  $edge.MainWindowHandle
)

$condition = New-Object System.Windows.Automation.PropertyCondition(
  [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
  [System.Windows.Automation.ControlType]::Edit
)

$elements = $root.FindAll(
  [System.Windows.Automation.TreeScope]::Descendants,
  $condition
)

foreach ($element in $elements) {
  $value = ''
  try {
    $pattern = $element.GetCurrentPattern(
      [System.Windows.Automation.ValuePattern]::Pattern
    )
    $value = $pattern.Current.Value
  } catch {}

  [PSCustomObject]@{
    Name = $element.Current.Name
    Value = $value
    AutomationId = $element.Current.AutomationId
    ClassName = $element.Current.ClassName
  }
}
```

地址栏返回：

```text
Name  : Address and search bar
Value : https://space.bilibili.com/0/favlist
```

这也解释了页面返回 `错误码：-404` 的原因：`0` 不是当前用户的 UID，而且地址还缺少 `fid` 查询参数。

注意：`AutomationId` 和控件名称可能随 Edge 版本变化，不能把 `view_1021` 当成永久稳定接口。实际脚本应优先按控件类型和名称查找，并保留失败提示。

## 五、通过已登录 Edge 查询 UID

将 API 地址写入地址栏，并在新标签页打开：

```powershell
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName System.Windows.Forms

$edge = Get-Process msedge |
  Where-Object { $_.MainWindowHandle -ne 0 } |
  Select-Object -First 1

$root = [System.Windows.Automation.AutomationElement]::FromHandle(
  $edge.MainWindowHandle
)

$condition = New-Object System.Windows.Automation.PropertyCondition(
  [System.Windows.Automation.AutomationElement]::AutomationIdProperty,
  'view_1021'
)

$bar = $root.FindFirst(
  [System.Windows.Automation.TreeScope]::Descendants,
  $condition
)

$pattern = $bar.GetCurrentPattern(
  [System.Windows.Automation.ValuePattern]::Pattern
)
$pattern.SetValue('https://api.bilibili.com/x/web-interface/nav')
$bar.SetFocus()
[System.Windows.Forms.SendKeys]::SendWait('%{ENTER}')
Start-Sleep -Milliseconds 1600
```

访问的接口是：

```text
https://api.bilibili.com/x/web-interface/nav
```

这个接口返回当前登录用户信息。页面文本中包含：

```json
{
  "code": 0,
  "message": "OK",
  "data": {
    "isLogin": true,
    "mid": 675045771,
    "uname": "维客大帝"
  }
}
```

这里的关键点是：请求由已经登录的 Edge 发出，所以 Bilibili 服务器看到的是 Edge 当前 Profile 的登录态。PowerShell 没有读取 Cookie 文件，也没有复制 Cookie 数据库。

## 六、通过 UID 查询收藏夹列表

使用上一步得到的 `mid`，访问收藏夹列表接口：

```text
https://api.bilibili.com/x/v3/fav/folder/created/list-all?up_mid=675045771&jsonp=jsonp
```

PowerShell 中可用同样的 UI Automation 地址栏写入流程：

```powershell
$folderApi =
  'https://api.bilibili.com/x/v3/fav/folder/created/list-all' +
  '?up_mid=675045771&jsonp=jsonp'

$pattern.SetValue($folderApi)
$bar.SetFocus()
[System.Windows.Forms.SendKeys]::SendWait('%{ENTER}')
Start-Sleep -Milliseconds 1800
```

接口返回的数据中：

```json
{
  "code": 0,
  "message": "OK",
  "data": {
    "count": 16,
    "list": [
      {
        "id": 1050852471,
        "fid": 10508524,
        "mid": 675045771,
        "title": "默认收藏夹",
        "media_count": 197
      }
    ]
  }
}
```

Bilibili 允许多个收藏夹。这里有两个容易混淆的字段：

- `list[].id`：当前网页 `favlist?fid=` 参数实际使用的值，也是资源列表接口的 `media_id`。
- `list[].fid`：接口同时返回的另一个字段，本次结果中的值是 `10508524`，不能直接代替网页 URL 中的 `fid`。

因此，本次默认收藏夹的地址为：

```text
https://space.bilibili.com/675045771/favlist?fid=1050852471
```

选择其他收藏夹时，应使用其他列表项对应的 `id`。应用当前的插件模型是一个插件对应一个 collection URL；因此需要同步多个 Bilibili 收藏夹时，可以分别配置多个收藏夹插件，或者后续扩展为一个插件管理多个 `id`。

> 更正：此前文档把 URL 中的 `fid` 错误地对应到了列表项的 `fid` 字段。经实际测试，URL 中的 `fid` 对应的是列表项的 `id`。

## 七、获取收藏夹中的视频地址

获取收藏夹列表后，可以使用 Bilibili 的资源列表接口读取其中的视频：

```text
GET https://api.bilibili.com/x/v3/fav/resource/list
    ?media_id=1050852471
    &pn=1
    &ps=20
    &platform=web
```

参数含义：

- `media_id`：收藏夹列表项的 `id`，不是列表项的 `fid`。
- `pn`：页码，从 `1` 开始。
- `ps`：每页数量。本次测试使用 `3`，实际同步可以使用 `20` 或接口允许的更大值。
- `platform=web`：按网页端请求方式返回数据。

这个接口同样需要当前账号的登录态才能读取私人收藏夹。使用已登录 Edge 打开接口时，可以复用前文的地址栏操作：

```powershell
$resourceApi =
  'https://api.bilibili.com/x/v3/fav/resource/list' +
  '?media_id=1050852471&pn=1&ps=20&platform=web'

$pattern.SetValue($resourceApi)
$bar.SetFocus()
[System.Windows.Forms.SendKeys]::SendWait('%{ENTER}')
Start-Sleep -Milliseconds 1800
```

本次测试返回的数据结构如下，`medias` 中每个元素代表一个收藏视频：

```json
{
  "code": 0,
  "message": "OK",
  "data": {
    "info": {
      "id": 1050852471,
      "fid": 10508524,
      "media_count": 197
    },
    "medias": [
      {
        "id": 117046046099439,
        "title": "视频标题",
        "page": 1,
        "bvid": "BV1U8MS65Efm",
        "bv_id": "BV1U8MS65Efm",
        "link": "bilibili://video/117046046099439"
      }
    ],
    "has_more": true
  }
}
```

### 视频地址字段

推荐使用 `bvid` 组装网页地址：

```text
https://www.bilibili.com/video/{bvid}
```

例如：

```text
https://www.bilibili.com/video/BV1U8MS65Efm
```

`id` 是视频的数字 AV 号，`link` 返回的是 `bilibili://video/...` 应用协议，不适合作为 yt-dlp 的通用网页地址。`bv_id` 与 `bvid` 通常相同，可以优先读取 `bvid`，为空时再尝试 `bv_id`。

### 分页读取

同步时需要持续请求下一页，直到 `has_more` 为 `false`：

```text
pn = 1
while true:
    请求 resource/list?media_id=<list[].id>&pn=<pn>&ps=20&platform=web
    读取 data.medias 中每个项目的 bvid
    如果 data.has_more == false：停止
    pn += 1
```

每个收藏夹需要单独使用自己的 `list[].id` 请求。若用户有多个收藏夹，应用需要分别同步这些 `id`，或者让插件配置保存多个收藏夹 ID。

## 八、yt-dlp 验证命令

先确认版本：

```powershell
& 'C:\p\greensoft\yt-dlp.exe' --version
```

### 1. 不读取浏览器 Cookie 的 URL 验证

为了避免本机 `yt-dlp.conf` 中的额外参数干扰，使用 `--ignore-config`：

```powershell
& 'C:\p\greensoft\yt-dlp.exe' `
  --ignore-config `
  --verbose `
  --flat-playlist `
  --playlist-end 3 `
  --print '%(id)s`t%(title)s`t%(webpage_url)s' `
  'https://space.bilibili.com/675045771/favlist?fid=1050852471'
```

日志显示：

```text
[BilibiliFavoritesList] Extracting URL: .../favlist?fid=1050852471
[BilibiliFavoritesList] 1050852471: Downloading favlist metadata
[BilibiliFavoritesList] 1050852471: Download favlist entries
[BilibiliFavoritesList] Playlist : Downloading 0 items
```

这说明 yt-dlp 能识别新的 URL 结构，但未读取登录 Cookie 时不能得到当前账号的私人收藏内容；Bilibili 的风控还可能返回 `412` 或空列表。

### 2. 使用 Edge Cookie 的验证

```powershell
& 'C:\p\greensoft\yt-dlp.exe' `
  --ignore-config `
  --cookies-from-browser edge `
  --flat-playlist `
  --playlist-end 3 `
  --print '%(id)s`t%(title)s`t%(webpage_url)s' `
  'https://space.bilibili.com/675045771/favlist?fid=1050852471'
```

本次执行时 Edge 仍然打开，yt-dlp 返回：

```text
ERROR: Could not copy Chrome cookie database.
```

Edge 使用 Chromium 的 Cookie 数据库格式，所以错误中写的是 `Chrome cookie database`。这不是说登录账号错误，而是 yt-dlp 需要复制并读取数据库时，数据库被正在运行的 Edge 进程占用。

要完成真正的 yt-dlp 登录态验证，应先正常退出所有 Edge 窗口，确认没有残留 `msedge.exe` 进程，再重新执行上面的命令。不能在应用中强制结束用户的浏览器进程，因为这可能丢失未保存页面状态或影响用户正在进行的工作。

## 九、为什么不直接读取 Cookie 文件

Chromium 浏览器的 Cookie 通常存放在用户 Profile 的数据库中，并且敏感值还受到 Windows 用户加密保护。浏览器运行时会持有数据库锁，直接复制或读取可能失败。

直接读取 Cookie 还会带来几个问题：

- 需要处理浏览器数据库锁。
- 需要调用 Windows DPAPI 解密敏感值。
- Cookie 一旦打印到终端、日志或文件，就可能被其他程序复用。
- 应用需要承担保存、清理和泄漏保护责任。

本次选择让 Edge 自己访问 API，是因为它已经具备正确的 Profile、登录态和 Cookie 解密能力，应用只读取页面上公开给辅助功能树的响应文本。

## 十、安全和隐私边界

本次操作做了以下事情：

- 读取了 Edge 主窗口句柄、窗口标题和地址栏 URL。
- 在 Edge 中打开了两个 Bilibili API 地址。
- 读取了 API 页面渲染出来的 JSON 文本。
- 从响应中得到当前 UID、登录状态和收藏夹 `id`。

本次操作没有做以下事情：

- 没有结束或暂停 Edge 进程。
- 没有读取 `Cookies` 数据库中的原始记录。
- 没有导出 `SESSDATA`、`bili_jct` 或其他 Cookie。
- 没有向仓库文件写入 Cookie、token 或完整个人资料响应。
- 没有把当前用户 UID 硬编码进 FavFetch 的默认配置。

如果以后把这套检查流程自动化，建议：

1. 不要把 API 完整响应写入日志。
2. 只保留 `isLogin`、`mid` 和用户选择的收藏夹 `id`。
3. 使用明确的用户确认后再打开新标签页或读取页面内容。
4. 将浏览器锁定错误转换为“请完全退出浏览器后重试”，不要显示或保存 Cookie 原文。
5. 对 UI Automation 查找失败、登录失效和 API 返回非零 `code` 分别处理。
