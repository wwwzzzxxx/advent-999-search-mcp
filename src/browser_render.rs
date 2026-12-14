//! Optional local JavaScript rendering with a disposable Chromium profile.
//!
//! A fresh headless browser is launched only after the ordinary fetch failed.
//! The DevTools connection stays on loopback, and only cookies already scoped
//! to the requested host are loaded. No normal browser profile is opened.

use crate::browser_cookies::{http_get, Ws};
use crate::config::Config;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RENDER_TIMEOUT: Duration = Duration::from_secs(18);
const MIN_RENDER_WAIT: Duration = Duration::from_secs(2);
const MAX_DOM_CHARS: usize = 8_000_000;
static RENDER_SEM: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
static PROFILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub struct RenderedPage {
    pub html: String,
    pub url: String,
    pub status_code: u16,
}

/// Render at most two pages concurrently. The permit is owned by the blocking
/// worker so cancellation of the caller cannot bypass the browser limit.
pub async fn render(url: &str, config: &Config) -> Result<RenderedPage, String> {
    if std::env::var("ADVENT_LOCAL_BROWSER")
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        })
        .unwrap_or(false)
    {
        return Err("local browser rendering is disabled".into());
    }
    let parsed = url::Url::parse(url).map_err(|_| "invalid browser URL".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("local browser accepts only HTTP(S) URLs".into());
    }
    let host = parsed
        .host_str()
        .ok_or("browser URL has no host")?
        .to_string();
    let browser = find_browser().ok_or("no local Chromium, Chrome, or Edge browser found")?;
    let proxy = browser_proxy(config, &host)?;
    let cookies = scoped_cookies(config, &parsed, &host);
    let url = url.to_string();
    let permit = RENDER_SEM
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(2)))
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| "local browser semaphore closed".to_string())?;

    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        render_blocking(&browser, &url, &proxy, cookies)
    })
    .await
    .map_err(|e| format!("local browser worker failed: {e}"))?
}

enum BrowserProxy {
    System,
    Direct,
    Explicit(String),
}

fn browser_proxy(config: &Config, host: &str) -> Result<BrowserProxy, String> {
    if config.should_bypass_proxy(host) {
        return Ok(BrowserProxy::Direct);
    }
    let Some(raw) = config.proxy_url.as_deref() else {
        return Ok(BrowserProxy::System);
    };
    let parsed = url::Url::parse(raw).map_err(|_| "invalid configured browser proxy")?;
    // Chromium's proxy flag cannot safely supply authenticated credentials.
    // Never put a username or password in a process command line.
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("local browser does not support authenticated proxy URLs".into());
    }
    Ok(BrowserProxy::Explicit(raw.to_string()))
}

/// Reproduce the current cookie merge while retaining the owning domain. The
/// stored header has no HttpOnly metadata, so make imported cookies HttpOnly
/// rather than inadvertently exposing login tokens to page JavaScript.
fn scoped_cookies(config: &Config, parsed: &url::Url, host: &str) -> Vec<serde_json::Value> {
    let cached = crate::cookie_cache::cookies_for_host(host);
    let merged = crate::cookie_cache::merge_for_host(&config.env_cookies, &cached, host);
    let origin = format!("{}/", parsed.origin().ascii_serialization());
    let mut result = Vec::new();
    for (name, value) in crate::cookie_cache::cookie_pairs(&merged) {
        let owner = cached
            .iter()
            .rev()
            .chain(config.env_cookies.iter().rev())
            .filter(|(domain, _)| crate::cookie_cache::domain_matches(host, domain))
            .find(|(_, header)| {
                crate::cookie_cache::cookie_pairs(header)
                    .iter()
                    .any(|(n, v)| n == &name && v == &value)
            })
            .map(|(domain, _)| domain.as_str())
            .unwrap_or(host);
        let mut cookie = serde_json::json!({
            "name": name,
            "value": value,
            "url": origin,
            "path": "/",
            "secure": parsed.scheme() == "https",
            "httpOnly": true,
        });
        // A host-only __Host- cookie may not carry a Domain attribute. IPs
        // should also be set by URL rather than as domain cookies.
        if !name.starts_with("__Host-") && owner.parse::<std::net::IpAddr>().is_err() {
            cookie["domain"] = serde_json::json!(format!(".{owner}"));
        }
        result.push(cookie);
    }
    result
}

fn find_browser() -> Option<PathBuf> {
    for name in ["ADVENT_BROWSER_PATH", "ADVENT_EDGE_EXE"] {
        if let Some(path) = std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_file())
        {
            return Some(path);
        }
    }

    #[cfg(target_os = "windows")]
    {
        for root in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
            if let Some(root) = std::env::var_os(root) {
                let root = PathBuf::from(root);
                for rel in [
                    r"Google\Chrome\Application\chrome.exe",
                    r"Microsoft\Edge\Application\msedge.exe",
                    r"Chromium\Application\chrome.exe",
                ] {
                    let candidate = root.join(rel);
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    for path in [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ] {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let names: &[&str] = if cfg!(target_os = "windows") {
        &["chrome.exe", "msedge.exe", "chromium.exe"]
    } else {
        &[
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
        ]
    };
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
            .find(|p| p.is_file())
    })
}

/// Only remove a directory that this invocation successfully created.
struct ProfileDir(PathBuf);

impl ProfileDir {
    fn create() -> Result<Self, String> {
        for _ in 0..8 {
            let n = PROFILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "advent-js-render-{}-{time}-{n}",
                std::process::id()
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("cannot create temporary browser profile: {e}")),
            }
        }
        Err("cannot allocate a unique browser profile".into())
    }
}

impl Drop for ProfileDir {
    fn drop(&mut self) {
        // Windows can retain browser file handles briefly after Browser.close.
        for _ in 0..10 {
            match std::fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        eprintln!(
            "⚠️ Could not remove the temporary browser profile: {}",
            self.0.display()
        );
    }
}

struct Browser {
    child: Child,
    port: Option<u16>,
    browser_ws_path: String,
    profile: ProfileDir,
}

impl Browser {
    fn start(exe: &Path, proxy: &BrowserProxy, deadline: Instant) -> Result<Self, String> {
        let profile = ProfileDir::create()?;
        let mut cmd = Command::new(exe);
        cmd.arg("--headless=new")
            .arg("--disable-gpu")
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-background-networking")
            .arg("--disable-extensions")
            .arg("--disable-sync")
            .arg("--disable-component-update")
            .arg("--remote-debugging-address=127.0.0.1")
            .arg("--remote-debugging-port=0")
            .arg(format!("--user-data-dir={}", profile.0.display()));
        match proxy {
            BrowserProxy::System => {}
            BrowserProxy::Direct => {
                cmd.arg("--no-proxy-server");
            }
            BrowserProxy::Explicit(proxy) => {
                cmd.arg(format!("--proxy-server={proxy}"));
            }
        }
        cmd.arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let child = cmd
            .spawn()
            .map_err(|e| format!("cannot start local browser: {e}"))?;
        let mut browser = Self {
            child,
            port: None,
            browser_ws_path: String::new(),
            profile,
        };
        while Instant::now() < deadline {
            if let Ok(Some(status)) = browser.child.try_wait() {
                return Err(format!("local browser exited before startup: {status}"));
            }
            if let Ok(contents) =
                std::fs::read_to_string(browser.profile.0.join("DevToolsActivePort"))
            {
                let mut lines = contents.lines();
                if let (Some(port), Some(path)) = (
                    lines.next().and_then(|s| s.trim().parse::<u16>().ok()),
                    lines
                        .next()
                        .map(str::trim)
                        .filter(|s| s.starts_with("/devtools/browser/")),
                ) {
                    browser.port = Some(port);
                    browser.browser_ws_path = path.to_string();
                    return Ok(browser);
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("local browser startup timed out".into())
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(port) = self.port {
            if let Ok(mut ws) =
                Ws::connect_with_timeout(port, &self.browser_ws_path, Duration::from_millis(500))
            {
                let _ = ws.call("Browser.close", serde_json::json!({}), 1);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Close the whole process tree on timeout, never another browser profile.
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let _ = Command::new("taskkill")
                .args(["/PID", &self.child.id().to_string(), "/T", "/F"])
                .creation_flags(0x08000000)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(unix)]
        {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", self.child.id())])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn render_blocking(
    browser_path: &Path,
    url: &str,
    proxy: &BrowserProxy,
    cookies: Vec<serde_json::Value>,
) -> Result<RenderedPage, String> {
    let deadline = Instant::now() + RENDER_TIMEOUT;
    let browser = Browser::start(browser_path, proxy, deadline)?;
    let port = browser.port.ok_or("local browser has no DevTools port")?;
    let tabs: serde_json::Value = serde_json::from_str(&http_get(port, "/json/list")?)
        .map_err(|_| "invalid local browser target list")?;
    let ws_url = tabs
        .as_array()
        .and_then(|tabs| {
            tabs.iter().find_map(|tab| {
                (tab.get("type").and_then(|v| v.as_str()) == Some("page"))
                    .then(|| tab.get("webSocketDebuggerUrl").and_then(|v| v.as_str()))
                    .flatten()
            })
        })
        .ok_or("local browser did not create a page target")?;
    let ws_url = url::Url::parse(ws_url).map_err(|_| "invalid local browser target URL")?;
    if ws_url.host_str() != Some("127.0.0.1") || ws_url.port() != Some(port) {
        return Err("local browser target was not on loopback".into());
    }
    let mut ws = Ws::connect_with_timeout(port, ws_url.path(), Duration::from_secs(5))?;
    if !cookies.is_empty() {
        // Do not include the CDP error here: it may contain cookie values.
        ws.call(
            "Network.setCookies",
            serde_json::json!({"cookies": cookies}),
            1,
        )
        .map_err(|_| "cannot transfer domain-scoped cookies to local browser")?;
    }
    let navigation = ws.call("Page.navigate", serde_json::json!({"url": url}), 2)?;
    if navigation
        .get("errorText")
        .and_then(|v| v.as_str())
        .is_some()
    {
        return Err("local browser navigation failed".into());
    }

    let navigated_at = Instant::now();
    let mut previous_len = None;
    let mut stable = 0;
    let mut id = 3;
    while Instant::now() < deadline {
        let result = ws.call("Runtime.evaluate", serde_json::json!({
            "expression": r#"(() => { const text = document.body ? document.body.innerText : ''; const nav = performance.getEntriesByType('navigation')[0]; return {url: location.href, ready: document.readyState, status: nav ? nav.responseStatus : 0, length: text.length, loading: (text.length < 2000 && (/^\s*loading .{0,120}please wait/i.test(text) || (/读取中[\s\S]*读取中/.test(text) && /正在读取|正在核对/.test(text)))) || (location.hostname === 'developer.huawei.com' && ((location.pathname.includes('/doc/') && !document.querySelector('#document-text, #mark.idpContent')?.innerText.trim()) || (document.querySelector('.cmsPageContent')?.innerText.trim().length < 100))) || /(?:^|[\r\n])\s*(?:loading(?:\.\.\.|…)?|加载中(?:\.\.\.|…)?|正在加载(?:\.\.\.|…)?)\s*(?:[\r\n]|$)/i.test(text)}; })()"#,
            "returnByValue": true
        }), id);
        id += 1;
        if let Ok(value) = result {
            if let Some(snapshot) = value.pointer("/result/value") {
                let current_url = snapshot.get("url").and_then(|v| v.as_str()).unwrap_or("");
                let ready = snapshot.get("ready").and_then(|v| v.as_str()).unwrap_or("");
                let status = snapshot.get("status").and_then(|v| v.as_u64()).unwrap_or(0);
                let len = snapshot.get("length").and_then(|v| v.as_u64()).unwrap_or(0);
                let loading = snapshot
                    .get("loading")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if previous_len == Some(len) {
                    stable += 1;
                } else {
                    stable = 0;
                }
                previous_len = Some(len);
                let page_ready = matches!(ready, "interactive" | "complete")
                    && (100..=599).contains(&status)
                    && (current_url.starts_with("http://") || current_url.starts_with("https://"));
                let enough_time = navigated_at.elapsed() >= MIN_RENDER_WAIT;
                if page_ready && (status >= 400 || (enough_time && stable >= 2 && !loading)) {
                    return capture_dom(&mut ws, id, current_url, status as u16);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    Err("local browser did not finish rendering before the timeout".into())
}

fn capture_dom(ws: &mut Ws, id: u64, url: &str, status_code: u16) -> Result<RenderedPage, String> {
    let expression = format!(
        "(() => {{ const h = document.documentElement ? document.documentElement.outerHTML : ''; return h.length <= {MAX_DOM_CHARS} ? h : null; }})()"
    );
    let value = ws.call(
        "Runtime.evaluate",
        serde_json::json!({
            "expression": expression, "returnByValue": true
        }),
        id,
    )?;
    let html = value
        .pointer("/result/value")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or("local browser returned an empty or oversized DOM")?;
    Ok(RenderedPage {
        html: html.to_string(),
        url: url.to_string(),
        status_code,
    })
}
