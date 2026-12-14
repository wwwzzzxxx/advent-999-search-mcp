# advent-999-search-mcp 🔍

> [English Docs](README.md)

[![GitHub](https://img.shields.io/badge/GitHub-wwwzzzxxx%2Fadvent--999--search--mcp-181717?logo=github&style=flat)](https://github.com/wwwzzzxxx/advent-999-search-mcp)
[![Gitee](https://img.shields.io/badge/Gitee-pzwzx%2Fadvent--999--search--mcp-C71D23?logo=gitee&style=flat)](https://gitee.com/pzwzx/advent-999-search-mcp)
[![Release](https://img.shields.io/github/v/release/wwwzzzxxx/advent-999-search-mcp?label=Release)](https://github.com/wwwzzzxxx/advent-999-search-mcp/releases)

基于 Rust 的 MCP 服务器，为你的 AI 助手提供**网络搜索**、**本地文件搜索**和**网页抓取**能力。

- **`web`** — 16 个搜索引擎（Exa、Bing、CSDN、掘金、Startpage、搜狗、微信、DBLP、知网、DuckDuckGo + 凭据门控的 DeepSeek、IEEE、X/Twitter、Firecrawl、Octen、Parallel），支持**按请求过滤**（`freshness`、`topic`、`includeDomains`、`excludeDomains`）、**跨引擎去重**，以及**一次调用搜多个主题**（`queries`）
- **`local`** — 通过 Everything (voidtools) 搜索本地文件
- **`get_page`** — 抓取任意网页并提取可读内容，支持 `find`（字面子串）与 `highlights`（按查询相关性）两种模式，一次可抓 10 个 URL。X/Twitter 链接有特殊规则：存了 x.com 登录 Cookie 时，主页链接返回资料 + 最近推文，推文链接返回正文 + 回复串，经 `twscrape` 渲染成 markdown
- **`set_cookies`** — 本地**按域隔离**的 Cookie 存储：随时 set / list / clear，无需重启
- **`import_cookies`** — 需显式开启（`ADVENT_ALLOW_COOKIE_IMPORT=1`）：通过 DevTools 协议从专用 Edge 配置自动读取 Cookie

### 为什么选 advent？

- 🪶 **极低内存占用** — 使用 Rust 编写，单文件二进制：Windows 约 18 MB（内置 Python 运行时），Linux/macOS 约 7 MB（使用系统 Python 3），运行时内存占用极小
- ⚙️ **轻量化配置** — 开箱即用，无需繁琐依赖
- 🌐 **智能 `get_page`** — 能抓取并渲染几乎所有网站：支持 JS 渲染页面、需登录页面（知乎、Discourse）、复杂 HTML，自动降级策略保证成功率
- 🔎 **对做不到的事说实话** — 各引擎对时间过滤的支持差异很大，响应会逐个引擎说明是否真的过滤了（`filters.freshnessByEngine`），而不是假装过滤成功

---

> **💡 提示**：你可以直接让你的 AI 助手按以下步骤帮你完成安装。

## 安装指南

### 1. 获取可执行文件

**方式一：直接下载**（推荐）：从 [Releases 页面](https://github.com/wwwzzzxxx/advent-999-search-mcp/releases) 下载对应平台的二进制。每个 release 都提供三个附件：
- `advent-999-search-mcp.exe` — Windows x86_64
- `advent-999-search-mcp-linux-x86_64` — Linux x86_64（glibc，下载后 `chmod +x`）
- `advent-999-search-mcp-linux-aarch64` — Linux ARM64 / aarch64（glibc，下载后 `chmod +x`）

**方式二：从源码编译**：

```bash
git clone https://github.com/wwwzzzxxx/advent-999-search-mcp.git
cd advent-999-search-mcp

# 仅 Windows（第 1 步，必需）：生成内置 Python 运行时 zip
# （下载 Python 3.12 embeddable + 安装 requests，约 12 MB，产物已被 gitignore）
./scripts/prepare_python_embed.ps1

# 第 2 步：编译
cargo build --release
# 编译产物：target/release/advent-999-search-mcp.exe（约 18 MB）
```

**Linux/macOS 编译**：无需内置 Python zip（二进制不会嵌入）。安装编译依赖后正常编译：

```bash
sudo apt install pkg-config libssl-dev   # Debian/Ubuntu，其他发行版请自行调整
cargo build --release
# 编译产物：target/release/advent-999-search-mcp（约 7 MB）
```

> **为什么内置 Python？** `deepseek` 引擎的 OpenCode Go 后端调用
> `opencode.ai`，该站有 Cloudflare TLS 指纹检测——会拦截 reqwest/curl 的
> 指纹，但放行 Python urllib3/OpenSSL 的指纹。
> **Windows**：内置运行时（首次使用自动解压到 `%LOCALAPPDATA%\advent-mcp-python`）
> 让这一切无需额外安装 Python 即可工作。
> **Linux/macOS**：二进制改用**系统 `python3`** —— 只需确保系统装有 Python 3 及
> `requests` 库（`apt install python3-requests` 或 `pip install requests`）。
> 若缺失，go 后端会报错并提示安装方法。

### 2. （可选）安装 Everything 以启用本地搜索

> **仅 Windows** — Everything 没有 Linux/macOS 版本；在这些平台上（未设置 `EVERYTHING_ES_PATH` 时）`local` 工具会自动隐藏。

如果需要本地文件搜索功能，请安装 voidtools 的 Everything：

- 运行 `vendor/Everything-1.5.0.1418b.x64-Setup.exe`（仓库已打包）
- 或从 [voidtools.com](https://www.voidtools.com/) 下载

安装后，用 `vendor/Everything.ini` 覆盖你本机的 Everything.ini 文件以应用推荐配置，避免内容索引占用过多内存。

配置文件位置因安装方式而异。如需查找本机位置，打开 Everything，在搜索框输入 `about:config` 后回车即可直接打开配置文件。

然后设置环境变量 `EVERYTHING_ES_PATH` 指向 `es.exe`（可用仓库自带的 `vendor/es.exe`，或从 [ES 发布页面](https://github.com/voidtools/ES/releases) 下载最新版）。

> 不需要本地搜索可跳过此步 — 未设置该环境变量时，`local` 工具不会出现。

#### Everything 推荐配置

Everything 1.5 的内容索引若不加以限制，可能占用**数 GB 内存**。仓库打包的 `vendor/Everything.ini` 将内容索引限制为仅索引 20KB 以下的小型文本/代码文件，极大降低内存占用。核心设置：

- `content_indexing_include_only_files` — 仅索引代码和文本文件（不含二进制、图片、视频）
- `content_indexing_max_size=20`（KB）— 跳过大于 20KB 的文件
- `content_indexing_exclude_recall_on_data_access=1` — 跳过云端按需同步文件

可在 Everything 的 **工具 → 选项 → 高级** 中调整这些设置。

### 3. 配置环境变量

以下变量可通过系统环境变量设置，或在 MCP 配置的 `env` 中传递：

```bash
# 代理设置（推荐配置）
PROXY_URL=http://127.0.0.1:7890
USE_PROXY=true

# （可选）必须绕过代理直连的域名
# 默认包含大陆站点（sogou、weixin、baidu 等），这些站点会拦截代理/机房 IP 并弹验证码。
# 大陆用户无需设置；海外用户建议设为 none 让所有请求走代理，或自定义列表：
DIRECT_DOMAINS=sogou,weixin,baidu

# （可选）Exa API 密钥，每月免费 $10
# 申请地址：https://dashboard.exa.ai/api-keys
EXA_API_KEY=你的密钥

# （可选）DeepSeek 搜索密钥（启用 deepseek 引擎）
# 支持两种 key 之一：DeepSeek 官方 API key（sk-+32 位十六进制，35 字符，
# 申请：https://platform.deepseek.com）或 OpenCode Go 订阅 key（sk-+64 字符）。
# 后端自动按 key 格式检测；也可用 DEEPSEEK_API_MODE=official|go 强制指定。
# key 只从该环境变量读取（绝不读任何文件）。
DEEPSEEK_API_KEY=你的密钥
DEEPSEEK_API_MODE=official   # 可选：强制后端
DEEPSEEK_MODEL=deepseek-v4-flash  # 可选：覆盖模型

# （可选）IEEE Xplore 元数据搜索 API 密钥（启用 ieee 引擎）
# 申请：https://developer.ieee.org（需 IEEE 在美东工作时间激活后方可使用）
# key 只从该环境变量读取（绝不读任何文件）
IEEE_API_KEY=你的密钥

# （可选）Serper.dev Google 搜索密钥（启用 serper 引擎）
# 注册送 2,500 次、不绑卡；之后 $1/1k。申请：https://serper.dev
SERPER_API_KEY=你的密钥

# （可选）Apify 令牌（启用 apify 引擎，走 Google Search Scraper）
# 免费计划每月 $5 平台额度（不绑卡、不滚存），约 1,000 次查询/月。
# 申请：https://console.apify.com/settings/integrations
APIFY_API_KEY=apify_api_你的令牌

# （可选）限制可用引擎（逗号分隔）
# 重要：如果设置了这个变量，务必把想用的引擎都写进去——
# 包括配置了 key 后的 deepseek / serper。
# 下面是"推荐组合"：去掉了实测召回很差的 bing、juejin、startpage；
# 另外去掉了常被反爬拦截的 duckduckgo 和单次 30–80 秒的 apify。
ALLOWED_SEARCH_ENGINES=exa,serper,csdn,sogou,weixin,dblp,cnki,deepseek,ieee,x,firecrawl,octen,parallel

# （可选）浏览器 Cookie，用于抓取需登录的页面（如知乎）
# 格式与 HTTP 的 Cookie 请求头相同：
FETCH_COOKIES="d_c0=ABC...; z_c0=DEF...; SESSIONID=GHI..."

# （可选）本地文件搜索（见第 2 步）
EVERYTHING_ES_PATH=C:\path\to\es.exe

# （可选）搜索时附带 Engram 记忆（需安装/配置 Engram MCP）
ADVENT_ENGRAM_ENABLED=1
ENGRAM_MCP_COMMAND=engram
ENGRAM_MCP_ARGS_JSON='["mcp","--tools=agent"]'
```

设置 `ADVENT_ENGRAM_ENABLED=1` 后，`web` 默认会附带 Engram 标题摘要，格式为 `#<id> <title>`；整次调用合计最多两条，批量搜索多个主题也只有一组（放在响应根对象，各主题对象内不再重复）。检索范围默认覆盖所有项目，不附带记忆正文或 preview。Agent 可在单次调用中传 `includeEngram: false` 跳过。未设置时功能关闭，不会启动 Engram 子进程。`ENGRAM_MCP_COMMAND` 默认是 `engram`，`ENGRAM_MCP_ARGS_JSON` 默认是 `["mcp","--tools=agent"]`。如需使用自定义启动器，可把命令和参数分别配置在 MCP `env` 中。连接或查询失败会以 `engramError` 标注，网页搜索结果仍照常返回。

例如，Windows 上可将现有 PowerShell 启动器配置为 `ENGRAM_MCP_COMMAND=powershell.exe`，并把 `ENGRAM_MCP_ARGS_JSON` 设为包含 `-NoProfile`、`-WindowStyle`、`Hidden`、`-ExecutionPolicy`、`Bypass`、`-File` 和启动器路径的 JSON 字符串数组。

### 4. 注册为 MCP 服务器

#### VS Code

编辑 `%APPDATA%\Code\User\mcp.json`（全局）或 `.vscode\mcp.json`（当前项目）：

```json
{
  "servers": {
    "advent": {
      "type": "stdio",
      "command": "C:\\path\\to\\advent-999-search-mcp.exe",
      "args": [],
      "env": {
        "PROXY_URL": "http://127.0.0.1:7890",
        "USE_PROXY": "true",
        "EXA_API_KEY": "你的密钥",
        "FETCH_COOKIES": "d_c0=ABC...; z_c0=DEF...",
        "ADVENT_ENGRAM_ENABLED": "1",
        "ENGRAM_MCP_ARGS_JSON": "[\"mcp\",\"--tools=agent\"]"
      }
    }
  }
}
```

#### OpenCode

编辑 `opencode.json`：

```json
{
  "mcp": {
    "advent": {
      "command": ["C:\\path\\to\\advent-999-search-mcp.exe"],
      "enabled": true,
      "env": {
        "PROXY_URL": "http://127.0.0.1:7890",
        "USE_PROXY": "true",
        "EXA_API_KEY": "你的密钥",
        "FETCH_COOKIES": "d_c0=ABC...; z_c0=DEF...",
        "ADVENT_ENGRAM_ENABLED": "1",
        "ENGRAM_MCP_ARGS_JSON": "[\"mcp\",\"--tools=agent\"]"
      },
      "type": "local"
    }
  }
}
```

---

## 环境变量参考

| 变量 | 必填 | 默认值 | 说明 |
|----------|:---:|---------|------|
| `PROXY_URL` | 否 | — | 代理地址（如 `http://127.0.0.1:7890`） |
| `USE_PROXY` | 否 | `true` | 是否启用代理 |
| `DIRECT_DOMAINS` | 否 | *大陆列表* | 绕过代理直连的域名。默认：`sogou,weixin,baidu,bilibili,hdslb,zhihu,csdn,juejin,xiaohongshu,cnki,dblp`。设为 `none` 则全部走代理。注意：YouTube 始终走代理（需出境），不受此设置影响 |
| `EXA_API_KEY` | 否 | — | Exa API 密钥，[点此申请](https://dashboard.exa.ai/api-keys) |
| `DEEPSEEK_API_KEY` | 否 | — | DeepSeek 搜索密钥——官方 API key 或 OpenCode Go 订阅 key（自动检测）——启用 `deepseek` 引擎 |
| `DEEPSEEK_API_MODE` | 否 | 自动 | 强制后端：`official`（api.deepseek.com）或 `go`（opencode.ai） |
| `DEEPSEEK_MODEL` | 否 | `deepseek-v4-flash` | deepseek 引擎使用的模型 |
| `IEEE_API_KEY` | 否 | — | IEEE Xplore 元数据搜索 API 密钥（[developer.ieee.org](https://developer.ieee.org)）——启用 `ieee` 引擎 |
| `CURL_IMPERSONATE_PATH` | 否 | `%LOCALAPPDATA%\advent-mcp\bin\curl-impersonate.exe` | 可选的 [curl-impersonate](https://github.com/lexiforest/curl-impersonate) v2 二进制（支持 `--impersonate`）。启用"浏览器指纹"这一级：同一条连接、真实 Chrome 的 TLS/JA4 握手。没有它这一级自动跳过 |
| `CURL_IMPERSONATE_PROFILE` | 否 | `chrome150` | 传给 `--impersonate` 的档位。2026-10 实测 chrome136 及更旧仍会被 Cloudflare 挑战 |
| `HF_TOKEN` | 否 | — | 仅用于 Hugging Face 的可选授权令牌，需已有仓库访问权 |
| `ADVENT_LOCAL_BROWSER` | 否 | `1` | 设为 `0` 可关闭 `get_page` 的本地无头浏览器渲染 |
| `ADVENT_BROWSER_PATH` | 否 | 自动检测 | 本地渲染使用的 Chromium 兼容浏览器路径；已安装的 Chrome、Edge、Chromium 可自动发现 |
| `ADVENT_PYTHON_PATH` | 否 | Windows 使用内置 Python，其余平台用 `python3` | `get_page` 可选 Python 处理使用的解释器；可指定其他已安装所需库的环境 |
| `FIRECRAWL_API_KEY` | 否 | — | Firecrawl API 密钥（[firecrawl.dev](https://www.firecrawl.dev)）——启用 `firecrawl` 搜索引擎和远程网页兜底。免费：1,000 credits/月（≈500 次搜索） |
| `OCTEN_API_KEY` | 否 | — | Octen Search API 密钥（[octen.ai](https://octen.ai)）——启用 `octen` 引擎。只有一次性 $5 注册余额 |
| `PARALLEL_API_KEY` | 否 | — | Parallel Search API 密钥（[platform.parallel.ai](https://platform.parallel.ai)）——启用 `parallel` 引擎。新账号一次性送 $20；每月 $5 免费额度需要绑卡 |
| `SERPER_API_KEY` | 否 | — | Serper.dev API 密钥（[serper.dev](https://serper.dev)）——启用 `serper` 引擎，返回真实 Google SERP。注册送 2,500 次、不绑卡，之后 $1/1k。用于替代被反爬拦死的 startpage |
| `APIFY_API_KEY` | 否 | — | Apify 令牌（[console.apify.com](https://console.apify.com/settings/integrations)）——启用 `apify` 引擎，调用 Apify 托管的 Google Search Scraper。免费计划每月 $5 平台额度（不绑卡、不滚存），约 1,000 次查询/月；单次 30–80 秒 |
| `FETCH_COOKIES` | 否 | — | 旧式长期**登录** Cookie，扁平格式 `key=value; key2=value2`。现在会按 Cookie 归属域名拆分：`d_c0`/`z_c0` → `zhihu.com`，`SESSDATA`/`buvid3`/`bili_jct`/… → `bilibili.com`，`SNUID`/`SUV` → `sogou.com`；**无法识别归属的名字会被丢弃**（否则会被发给任意被抓站点）。推荐改用 `set_cookies` / `import_cookies` 按域存储。**切勿提交真实 Cookie** |
| `COOKIE_CACHE_TTL` | 否 | `1200` | 缓存 Cookie 超过该秒数后在日志里提醒「可能已失效」。仅提示——过期条目仍会使用，真实有效性以远端为准。`0` 关闭提醒 |
| `ADVENT_ALLOW_COOKIE_IMPORT` | 否 | `0` | 设为 `1` 才注册 `import_cookies` 工具。默认关闭：这是读取凭据的能力，应单独授权 |
| `ADVENT_FETCH_LOG` | 否 | `0` | 设为 `1` 后每次 `get_page` 抓取追加一行 JSON（链接、host、成败、状态码、字符数、耗时、抓取路径、附带的 Cookie 名）。永不记录 Cookie 值 |
| `ADVENT_FETCH_LOG_PATH` | 否 | `<cookie 目录>/fetch-log.jsonl` | 抓取日志路径（超过 8 MB 轮转一次） |
| `ADVENT_SEARCH_LOG` | 否 | `0` | 设为 `1` 后每次 `web` 搜索按引擎追加一行 JSON（查询、引擎、结果数、耗时、分到的 limit、错误、是否因 limit 太小被跳过）。用于排查召回率低的引擎 |
| `ADVENT_SEARCH_LOG_PATH` | 否 | `<cookie 目录>/search-log.jsonl` | 搜索日志路径（超过 8 MB 轮转一次） |
| `EVERYTHING_ES_PATH` | 否 | — | ES.exe 路径（必须设置才能启用本地搜索） |
| `TWSCRAPE_PATH` | 否 | `twscrape` | X/Twitter 读取所用的 `twscrape` 可执行文件。用 `uv tool install twscrape` 安装；未安装或没有 x.com 登录 Cookie 时，`get_page` 回落到公开 SSR 页面 |
| `X_MIN_INTERVAL_MS` | 否 | `8000` | 两次 `twscrape` 调用之间的最小间隔（毫秒），另加 0–3 秒随机抖动。X 按端点和账号限流，调用本身也是串行的 |
| `ADVENT_ENGRAM_ENABLED` | 否 | `0` | 设为 `1` 后允许 `web` 搜索附带 Engram 记忆；默认关闭。单次调用可用 `includeEngram: false` 跳过 |
| `ENGRAM_MCP_COMMAND` | 否 | `engram` | 启动 Engram stdio MCP 的可执行文件或启动器 |
| `ENGRAM_MCP_ARGS_JSON` | 否 | `["mcp","--tools=agent"]` | 传给 Engram MCP 启动器的参数 JSON 数组 |
| `DEFAULT_SEARCH_ENGINE` | 否 | `bing` | 调用方不传 `engines` 时 `web` 使用的默认引擎。按部署环境设成合适的（例如配了 Exa key 就设 `exa`）；Bing 只是开箱默认值 |
| `ALLOWED_SEARCH_ENGINES` | 否 | *（全部）* | 允许的搜索引擎列表（逗号分隔） |
| `FETCH_TIMEOUT` | 否 | `30` | 抓取超时（秒） |

---

## 工具说明

### `web` — 网络搜索

```
query          (string)             — 搜索关键词（单个主题）
queries        (string[], 1-10)     — 一次搜多个主题（共用顶层选项）
limit          (number, 默认 10)   — 每个查询的结果上限（1-50）
engines        (string[])           — 使用的搜索引擎
searchMode     (string)             — "request" | "auto" | "playwright"
freshness      (string)             — day | week | month | year | YYYY-MM-DD..YYYY-MM-DD
topic          (string)             — "news" | "general"
includeDomains (string[])           — 只返回这些域名（含子域名）
excludeDomains (string[])           — 排除这些域名（含子域名）
dedupe         (boolean, 默认 true) — 跨引擎合并重复 URL
```

各引擎**并发执行**，结果合并为一张列表：重复 URL 会被合并（保留结果的
`engines` 字段列出所有命中它的引擎），被更多引擎一致命中的结果排更前；在
命中数相同时保持各引擎自身的相关性顺序。

#### 推荐引擎（2026-10 实测）

按任务选引擎，不要一次全开。AA 分来自 Artificial Analysis Search Index
（2026-10-19，0-100，越高越好；`-` 表示该榜未收录）。

| 引擎 | AA | 适合 | 备注 |
|---|---|---|---|
| `exa` | 80 | **默认**：通用事实、语义发现、带日期/域名过滤的检索 | 免费额度 $10/月 |
| `serper` | - | Google 关键词结果、时效新闻、精确实体查找 | 2,500 次免费、不绑卡；需 `SERPER_API_KEY`，单次 1–6 秒 |
| `apify` | - | 同上，但额度按月补充 | 免费 $5/月 ≈ 1,000 次；需 `APIFY_API_KEY`，单次 30–80 秒 |
| `octen` | 77 | 便宜、快，适合批量铺量 | 偶有跑题 |
| `parallel` | 73 (fast) / 75 (advanced) | 技术文档、多跳研究 | 需 key |
| `firecrawl` | 73 | 长文、整页抓取/markdown | 较慢 |
| `duckduckgo` | - | 论坛、社区观点 | 免费，常被 anti-bot 临时拦 |
| `sogou` / `weixin` | - | 中文新闻、公众号文章 | 共用 SNUID，易限流 |
| `csdn` | - | 中文开发排障 | |
| `dblp` / `cnki` / `ieee` | - | 论文检索 | 仅学术 |
| `x` | - | X/Twitter 推文 | 需 x.com 登录 cookie |

不推荐（2026-10 实测有效召回接近 0）：

- `bing`：中文和技术查询经常只返回官网首页级泛结果；
- `juejin`：返回的多是几年前的入门教程，相关性差；
- `startpage`：Google 结果前端，机房/代理 IP 基本都被 Anubis 拦住，改用 `serper`。

#### `limit` 怎么分

`limit` 会在本次请求的所有引擎之间**均分**。当 `limit` 小于引擎数时，排在后面的
引擎拿不到名额、不会执行——这不算失败，响应会在 `warnings` 里列出被跳过的引擎。
想要广覆盖就传 `limit >= 3 × 引擎数`（例如 6 个引擎用 `limit: 20`）。

#### `freshness` —— 各引擎的真实能力

这一项各引擎差异极大，且部分引擎会**静默忽略**参数。因此响应不会假装过滤
成功，而是在 `filters.freshnessByEngine` 里逐个引擎如实汇报：

| 引擎 | 档位 | 机制 |
|---|---|---|
| `exa` | `applied` | `startPublishedDate` / `endPublishedDate` |
| `sogou` | `applied` | `tsn`（1/2/3/4 = 一天/一周/一月/一年） |
| `csdn` | `applied` | `tm`（1/2/3/5 = 一天/一周/一月/一年） |
| `ieee` | `applied` | `start_date` / `end_date`（`YYYYMMDD`） |
| `serper` | `applied` | Google `tbs=qdr:d/w/m/y`，显式区间用 `cdr:1` |
| `apify` | `applied` | Actor 的 `quickDateRange`（`d1/w1/m1/y1`）与 `beforeDate/afterDate` |
| `juejin` | `best_effort` | 按最新排序（`sort_type=1`），并非真区间过滤 |
| `cnki` | `best_effort` | 本身已按出版时间倒序 |
| `dblp` | `best_effort` | 查询里加 `year:YYYY`（仅到年粒度） |
| `bing` | `best_effort` | 会发送 `filters=ex1:"ezN"`，但**大陆出口实测无效果** |
| `startpage` | `unsupported` | 无 |
| `weixin` | `unsupported` | `tsn` 参数会返回拒绝页 |

`applied` = 已实测确认会改变结果集；`best_effort` = 发了参数或用最新排序，
但不保证真的收窄了结果；`unsupported` = 该引擎根本没有时间过滤。

> 时间窗口按 **UTC** 计算；显式区间（`2026-01-01..2026-02-01`）原样传递。

`topic` 目前仅 `exa` 支持（`category: news`），实际生效的引擎列在
`filters.topicAppliedBy`。

`includeDomains` / `excludeDomains` 会原生传给 `exa`（召回更好），并对其他
所有引擎的结果做后置过滤。

#### 去重

`dedupe`（默认开启）合并**URL 完全重复**的条目——同一页面被多个引擎返回，
或同一引擎翻页重复。顺带会清掉追踪参数，例如 CSDN 的 URL 会丢掉约 300 字符
的 `ops_request_misc`/`request_id`/`utm_*` 噪声。

只移除**已知的追踪参数**。有语义的参数（如 B 站多 P 视频的 `?p=2`）会保留，
因此不会把不同的页面误合并。被合并的条数以 `duplicatesRemoved` 返回。

**不做**的去重：同一篇文章转载到不同域名。这需要抓取每个页面正文，会把快速
搜索路径变成慢速路径，而且基于标题的启发式会误合并真正不同的页面。

支持的搜索引擎（18 个）：Exa、CSDN、搜狗、微信（公众号文章）、DBLP（计算机文献）、知网、DuckDuckGo（免费无 key），以及门控引擎：DeepSeek（LLM 搜索，需密钥）、IEEE（Xplore 元数据，需密钥）、X/Twitter（需要 x.com 登录 cookie + `twscrape`）、Firecrawl、Octen、Parallel、Serper（真实 Google SERP；各自需要 API key）。Bing、掘金、Startpage 仍在代码里（`DEFAULT_SEARCH_ENGINE` 默认值仍是 `bing`），但 2026-10 实测召回很差，建议用 `ALLOWED_SEARCH_ENGINES` 关掉，默认引擎改成 `exa`。

凭据门控引擎（已实现，设置密钥前隐藏——配置环境变量后自动出现在 `tools/list`）：
- **`deepseek`** — 基于 LLM 的搜索，通过 Anthropic 兼容 Messages API 调用服务端 `web_search_20250305` 工具。按 key 格式自动检测后端：
  - **official** — DeepSeek 官方 API key（`sk-`+32 位十六进制）→ `api.deepseek.com`（国内直连，无需代理）
  - **go** — OpenCode Go 订阅 key（`sk-`+64 字符）→ `opencode.ai`（走代理）。通过 Python 调用（Windows 用内置运行时，Linux/macOS 用系统 `python3`，见编译说明）。返回的 AI 总结会附加到第一条结果的 `summary` 字段。
- **`ieee`** — IEEE Xplore 元数据搜索 API（`ieeexploreapi.ieee.org`，需 `IEEE_API_KEY`）。每条记录返回标题、作者、出版物、年份、内容类型、被引数、DOI 和摘要片段。

通过环境变量设置密钥后，引擎会自动出现在 `tools/list` 中；未设置密钥时保持隐藏。

说明：`cnki`（知网）无需 Cookie 或密钥，直接使用公开的 scholar.cnki.net REST API。知网各域名在腾讯 EdgeOne 后，对代理/数据中心 IP 一律返回 HTTP 418，因此 `cnki` 必须绕过代理直连（已在默认 `DIRECT_DOMAINS` 中）。

说明：`dblp` 先请求 `dblp.org`，失败时回退到 `dblp.uni-trier.de`。两者均已启用 [Anubis](https://anubis.techaro.lol) 工作量证明反爬，引擎会自动求解（见下文）。

说明：`startpage` 是 Google 结果的匿名代理。除了常规反爬，它会对自动化客户端的 `/sp/search` 返回 Anubis 挑战页，引擎会自动求解。

### Anubis 工作量证明（dblp、startpage）

这两个站点都在 [Anubis](https://anubis.techaro.lol) 之后，它对非浏览器客户端返回 JavaScript 挑战页而不是内容。服务端按与浏览器相同的方式求解（`src/anubis.rs`）：

1. 从 `<script id="anubis_challenge">` 读取 `randomData`、`id`、`difficulty`
2. 暴力搜索 `nonce`，使 `sha256hex(randomData + nonce)` 以 `difficulty` 个**前导零十六进制位**开头
3. `GET /.within.website/x/cmd/anubis/api/pass-challenge` —— 该响应会设置认证 Cookie
4. 重放原请求；Cookie 缓存在客户端的 cookie jar 中

哈希搜索是多线程的；`difficulty` 的单位是**十六进制位数**而非比特，所以 difficulty 4 约 15 毫秒、difficulty 6 约 1 秒。认证 Cookie 有效期约一周，因此每个进程只需付出一次求解成本，而不是每次搜索都算。

说明：`sogou`（以及依赖 weixin.sogou.com 的 `weixin`）按出口 IP 限流。一旦搜狗判定你的 IP 可疑，就会返回「请依次点击」点选验证码而不是结果。**恢复方法**——在浏览器里通过一次验证，然后把 Cookie 存到本地：

1. 打开 `https://www.sogou.com/web?query=test`，完成验证码
2. 复制 Cookie：DevTools → Console 执行 `copy(document.cookie)`
3. 写入缓存 —— 粘贴给 `set_cookies` MCP 工具，或运行
   `python tests/manual/seed_cookies.py sogou --stdin`
4. 重新搜索 —— **无需重启**

`SNUID` 是证明「验证码已通过」的凭证，**不是 HttpOnly**，所以 `document.cookie` 就能取到。有效期约 20 分钟，之后搜狗会再次要求验证。缓存过期时会在日志里给出提醒。

### Cookie 如何存储

全部放在一个文件里，**按域名**分键：

```jsonc
// %LOCALAPPDATA%\advent-mcp\cookie-cache.json
{ "version": 2, "entries": {
    "sogou.com":    { "cookies": "SNUID=...; SUV=...", "saved_at": 1789000000, "source": "paste" },
    "bilibili.com": { "cookies": "SESSDATA=...",        "saved_at": 1789000000, "source": "browser" } } }
```

请求只会拿到**自己 host** 的 Cookie（后缀匹配），所以 B 站登录态不可能被发到无关站点。
文件在**本仓库之外**，切勿提交。日志和 `set_cookies action=list` 只显示 Cookie 名字/数量，不显示值。

三种写入方式：

| 方式 | 适用 | 生效 |
|---|---|---|
| `set_cookies`（工具） | 手动粘贴 `document.cookie` 或指定 Cookie | 下次请求，无需重启 |
| `import_cookies`（工具，需开启） | 从专用 Edge 配置自动读取 | 下次请求，无需重启 |
| `FETCH_COOKIES`（环境变量） | 旧式入口，扁平 blob 按归属拆分 | 改配置**并重启** |

`import_cookies` **不会**碰你日常使用的 Edge 配置。它会用独立的 `--user-data-dir`
（`%LOCALAPPDATA%\advent-mcp\edge-profile`）启动 `msedge.exe`，再通过 DevTools 协议向浏览器
索要指定域名的 Cookie——在当前 Windows 上这是唯一可行路径：Cookie 值受 App-Bound
Encryption（v20）保护，且普通进程读不了正在使用的 Cookie 数据库。

它分两步：先**无窗口（headless）**探测；配置里已有可用 Cookie 时直接返回，屏幕上什么都不会出现。
只有当缺少「可用会话」（知乎 `z_c0`、B 站 `SESSDATA`、搜狗 `SNUID`，其他站点任意 Cookie）且
`waitSeconds > 0` 时，才会打开窗口让你登录一次。开启方式：`ADVENT_ALLOW_COOKIE_IMPORT=1`。

说明：`cnki`、`dblp`、`sogou` 都会识别代理/数据中心 IP，因此它们属于应当直连的域名（默认已包含在 `DIRECT_DOMAINS` 中）。搜狗的封锁是 IP 级的；另外注意在规则模式下 VPN 可能仍把国内域名走直连，所以「用代理」并不会真的改变搜狗的出口 IP。

### 批量搜索（`queries`）

`web` 接受 `query`（单个主题）或 `queries`（1-10 个主题）。传 `queries` 时，服务端把
（主题 × 引擎）并发扇出，并按引擎族限流（sogou/weixin 共用 1 个许可、整次串行；
dblp/startpage 各限 2 个并发；无状态引擎只受全局上限约束），按输入顺序为每个主题返回一个对象。
某一项参数错误（`freshness` 写错、query 为空）只会在该项返回 `{query, error}`，不会连累其他主题。

> 限流是进程级的，因此同一进程里并发发多个 `web` 调用同样安全；批量的主要收益是少一轮往返
> （对于串行执行工具调用的客户端则确实更快）。

每一项也可以写成对象（`{"query": ..., "limit": ...}`），覆盖该主题的顶层选项。

### `set_cookies` — 按域 Cookie 存储

```
action (string) — "set"（默认）| "list" | "clear"
domain (string) — 归属域名，如 bilibili.com / zhihu.com / sogou.com
                  （也接受 sogou、weixin、bilibili、zhihu 简写）
cookies (string) — Cookie 头值，如 "SESSDATA=...; buvid3=..."
```

`sogou.com` 会过滤到它风控真正需要的那几个名字；其他域名按原样保存（上限 50 个 / 8 KB）。
只发给该域名及其子域名。`action=list` 显示域名、Cookie 名和年龄；`domain:"*"` + `clear` 清空全部。

### `import_cookies` — 可选浏览器导入

```
domains     (string[], 1-5, 必填) — 如 ["bilibili.com"]
loginUrl    (string)   — 打开的登录页（默认 https://<domain>/）
waitSeconds (number, 默认 90, 最大 300) — 等待登录的时间
keepOpen    (boolean, 默认 false) — 导入后是否保留窗口
```

仅在服务端以 `ADVENT_ALLOW_COOKIE_IMPORT=1` 启动时注册。先无窗口探测独立配置；只有确实缺登录时
才打开 Edge 窗口，拿到 Cookie 后按域保存。每个域名会返回 `usable` / `missingKey`——例如知乎只拿到
`d_c0` 时会明确告诉你还缺 `z_c0`。不会读取你日常使用的浏览器配置。

### `local` — 本地文件搜索

```
query         (string, 必填)   — Everything 查询语法
maxResults    (number, 1-1000) — 最大结果数
sort          (string)         — 排序字段
path          (string)         — 限定搜索目录
contentSearch (boolean)        — 搜索文件内容
matchCase     (boolean)        — 区分大小写
matchRegex    (boolean)        — 正则模式
filesOnly     (boolean)        — 仅文件
foldersOnly   (boolean)        — 仅文件夹
```

### `get_page` — 网页抓取

```
url       (string)              — 要抓取的 URL，或 arXiv 论文号
urls      (string[], 1-10)      — 一次抓取多个 URL/论文号
maxLength (number, 最大 200000) — 最大内容长度
startChar (number)              — 从该字符偏移开始读（0-based）
endChar   (number)              — 读到该偏移为止（不含）
find      (string)              — 在抓取文本中搜索的字面子串（find 模式）
contextChars (number, 默认 200) — find/highlights 模式每处上下文保留的字符数
maxMatches (number, 默认 20, 最大 50) — find 模式最多返回的上下文窗口数
matchCase (boolean, 默认 false) — 是否区分大小写（仅 ASCII）
highlights (string)             — 用于排序段落的查询（highlights 模式）
maxHighlights (number, 默认 5, 最大 20) — highlights 模式最多返回的片段数
includeLinks (boolean, 默认 false) — 保留 Markdown 超链接 [text](url)；默认剥离为可见文本以省 token
python    (string, 可选)        — 对完整抓取文本执行 Python，再返回处理结果
refresh   (boolean, 默认 false) — 跳过三分钟页面缓存，重新抓取
```

**Python 处理与缓存。** 传入 `python` 后，完整抓取文本会作为字符串 `text`
交给本机 Python，用 `print(...)` 输出需要的结果。之后才执行 `find` / `highlights`
或按 `startChar`、`endChar`、`maxLength` 截取；字符偏移和 `totalLength` 指处理后
的文本。省略 `python` 时返回原来的未处理内容。批量抓取时，同一脚本分别处理每个页面。
例如：

```json
{"url":"https://example.com/captions.srt","python":"print('\\n'.join(line for line in text.splitlines() if '-->' not in line and line.strip()))","maxLength":12000}
```

该示例去掉时间轴和空行，不会去掉字幕序号。Python 以运行 MCP 的用户权限执行，
不是安全沙箱。单次执行限时 15 秒、标准输出最多 4 MiB；执行结束时会清理其子进程。
失败时会返回错误信息，不会丢掉已抓取的页面。Windows 默认使用内置 Python，需要其他第三方库时可通过
`ADVENT_PYTHON_PATH` 指定其他 Python 环境。

抓取成功的页面在内存中缓存三分钟，缓存的是执行 Python 和截取之前的全文，因此
分页或修改脚本重试无需再次抓网页。缓存按 MCP 进程独立，最多 64 页、32 MiB；
Cookie 变化会使缓存失效，抓取失败或 HTTP 错误页不缓存。`refresh: true` 可强制
重新抓取，成功后覆盖缓存；返回的 `pythonApplied` 标记说明是否执行了 Python。

**X / Twitter 规则。** 存有 x.com 登录 Cookie 时，`x.com/<user>` 和
`x.com/<user>/status/<id>`（含 `twitter.com`）不再当普通网页抓取，而是经
`twscrape` 调 X 的 GraphQL：主页返回简介、计数和最近 10 条推文；推文返回
正文、互动数、引用推文和 10 条回复。未登录或没装 `twscrape` 时回落到原抓取
路径——主页只剩很薄的 SSR 外壳，`/search` 是空的登录墙。`find` /
`highlights` 对渲染后的文本照常可用。

**highlights 模式**（`highlights`）是读取长页面最省 token 的方式：不返回全文，
而是按查询对段落排序，只返回最相关的若干段。纯本地、确定性（不调用 LLM），
排序**以命中的不同查询词数量优先**——一段覆盖多个不同查询词，胜过反复出现同
一个词。ASCII 按词匹配、中文按 bigram 匹配，因此中文无需分词器。

```jsonc
// get_page { "url": "...", "highlights": "训练 推理", "maxHighlights": 3 }
{
  "highlights": "训练 推理",
  "totalLength": 47010,
  "totalSnippets": 3,
  "snippets": [
    { "startChar": 5441, "endChar": 7977, "score": 2044,
      "terms": ["推理", "训练"], "context": "..." }
  ]
}
```

偏移是字符级、半开区间，可直接用 `startChar`/`endChar` 精确复读该片段。
highlights 模式下 `startChar`/`endChar`/`maxLength`/`find` 均被忽略。

find 模式（服务端子串搜索，省 token）：设置 `find` 后先正常抓取，再在提取文本中做字面子串
匹配，只返回匹配点附近合并后的上下文窗口——不返回全文，且忽略
`startChar`/`endChar`/`maxLength`。每处匹配都带绝对字符偏移（窗口和窗口内每个命中点的
`startChar`/`endChar`），可据此再用 `startChar`/`endChar` 精确读取全文对应段落。重叠窗口会合并
去重。即使 `maxMatches` 截断了窗口列表，`totalMatches` 仍报告全部命中数。空串会被拒绝；
零命中时返回 hint 建议换关键词。

智能抓取策略：
- **知乎** → 签名 API，问题页会自动补上前 5 个回答。需要为 `zhihu.com` 存好**登录态**——只有 `d_c0` 现在会得到 `403 need_login`，还必须 `z_c0`（用 `import_cookies` 登录一次后导入）
- **CSDN** → 直接 HTML 提取
- **Discourse** 论坛 → JSON API
- **微信公众号**（`mp.weixin.qq.com`）→ 微信 UA 直抓
- **搜狗微信跳转**（`weixin.sogou.com/link?url=...`）→ JS 拼接 URL 解析 + 抓取
- **GitHub issue/PR** → 页面正文 + 全部评论（评论在 HTML 页面中是客户端动态渲染的，通过 `api.github.com` REST API 获取并以 Markdown 追加到正文后）
- **B 站视频**（`bilibili.com/video/BVxxx`，多 P 视频可用 `?p=N` 选集）→ 返回字幕轨的 SRT 格式文本（需为 `bilibili.com` 存好 `SESSDATA`——B 站只向登录用户返回字幕列表）
- **YouTube 视频**（`youtube.com/watch?v=ID`、`shorts`/`live`/`embed`、`youtu.be/ID`）→ 经 Innertube ANDROID player API 返回字幕轨 SRT（匿名即可，无需登录；需可出境的代理）。选轨优先级：手动英文 > 手动任意语言 > 自动英文 > 首个。非视频页（频道、播放列表、搜索页）回落通用抓取
- **arXiv 论文** → 接受论文号（`2401.12345`、`arXiv:2401.12345` 或 `arxiv.org/abs/...` 链接），返回论文 HTML 内容（优先官方 `arxiv.org/html/` 转换版，老论文自动降级到 ar5iv）
- **MediaWiki wiki**（`minecraft.wiki`、`zh.minecraft.wiki`、`*.wiki.gg`、Fandom）→ 走 `api.php` 纯文本接口，约 0.5 秒拿到干净正文，既绕开 Cloudflare 验证页，也不用渲染 20 万字符的整页
- **JS 密集型站点 / 反爬墙** → 先走 HTTP 和现有出口/指纹重试，再尝试本机 Chrome、Edge 或 Chromium 无头渲染，最后才使用已配置的 Firecrawl。本地浏览器使用临时配置及已有的按域 Cookie；因缓存不保留原始标志，导入的 Cookie 均设为 HttpOnly。带认证信息的代理 URL 会跳过本地渲染。浏览器是否安装、登录状态和反爬策略仍会影响结果。
- **PDF** → 本地保存原件（系统临时目录，返回 MCP 主机的 `localPath`），通过 PATH 上的 Poppler `pdftotext` 提取 UTF-8 文本，按页添加 Markdown 标题。无 OCR，复杂表格、公式和多栏排版可能失真。缺少程序、提取超过 25 秒（文件达到 8 MiB 时为 45 秒）或输出超过 16 MiB、没有文本层时返回 `textExtracted: false` 和原件路径，不因转换失败调用 Firecrawl。后续保存 PDF 时清理超过 24 小时的临时原件。普通 HTTP 下载上限 128 MiB。公开 PDF 下载失败才考虑远程兜底。
- **Markdown 与华为开发者** → 优先尝试 HTML 头声明的同源 Markdown 链接。华为动态文档等待正文容器加载，产品页优先提取 CMS 正文。
- **Hugging Face** → 模型、数据集和 Spaces 优先读取 Hub 元数据与 README。支持文件预览、目录（API 第一页）和官方博客源码。访问受限时返回权限提示，元数据不代表已读取原文件。
- **Discourse 主题帖** → 页面内嵌的主题编号与请求匹配时，读取标题、前 20 条中的可见帖子、图片和代码。显式请求 `.json` 地址时保留原始响应。
- **普通站点** → 直接 HTTP + HTML 转 Markdown

### 抓取日志

设置 `ADVENT_FETCH_LOG=1` 后，每次抓取会向 `%LOCALAPPDATA%\advent-mcp\fetch-log.jsonl`
追加一行 JSON（可用 `ADVENT_FETCH_LOG_PATH` 改路径）。字段包括：链接、host、成败、HTTP 状态码、
正文总字符数 / 实际返回字符数、耗时、抓取路径（`direct`、`local-browser`、`firecrawl`、`mediawiki-api`、`zhihu-api`…），以及本次附带的
**Cookie 名字**。Cookie 值和响应正文永不写入。

```jsonc
{"ts":"2026-10-20T11:37:05Z","url":"https://www.bing.com/search?q=rust","host":"www.bing.com",
 "site":"Bing","mode":"content","ok":true,"status":200,"totalChars":17264,"returnedChars":17264,
 "truncated":false,"ms":692,"via":"direct","cookies":19,"cookieNames":["MUID","SRCHD","..."],
 "batch":1,"index":1,"retried":false}
```

---

## 致谢

- **[Aas-ee/open-webSearch](https://github.com/aas-ee/open-websearch)** — 原始的 Node.js 多引擎搜索 MCP，本项目的灵感来源。
- **[code-yeongyu/oh-my-openagent](https://github.com/code-yeongyu/oh-my-openagent)** — Exa MCP 集成模式的参考来源。
- **[voidtools](https://www.voidtools.com/)** — Everything 和 ES.exe，本地文件搜索的基石。
- **[Exa](https://exa.ai/)** — AI 驱动的网络搜索 API。

## 许可证

MIT
