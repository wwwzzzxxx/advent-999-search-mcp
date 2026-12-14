#[path = "discourse.rs"]
mod discourse;
#[path = "document_selection.rs"]
mod document_selection;
#[path = "html_blocks.rs"]
mod html_blocks;
#[path = "page_source.rs"]
mod page_source;
use page_source::{terminal_error, pdf_url, process_body};
#[path = "pdf.rs"]
mod pdf;
#[path = "huggingface.rs"]
mod huggingface;
#[path = "huawei.rs"]
mod huawei;
use crate::config::Config;
use scraper::{Html, Selector, ElementRef, Node};
use std::time::Duration;

/// Tags whose content should be entirely discarded (script, style, noscript, template, svg).
const SKIP_TAGS: &[&str] = &["script", "style", "noscript", "template", "svg", "math",
    "iframe", "object", "embed", "canvas", "applet", "link", "meta", "head"];

/// Tags that represent non-content boilerplate — their children are skipped.
const NON_CONTENT_TAGS: &[&str] = &["nav", "footer", "header", "aside",
    "form", "dialog", "menu", "menuitem"];

/// Void (self-closing) elements that shouldn't trigger block-level newlines.
const VOID_ELEMENTS: &[&str] = &["br", "hr", "img", "input", "area", "base",
    "col", "embed", "meta", "param", "source", "track", "wbr"];

/// Block-level elements — we add a leading newline before them to separate content.
const BLOCK_TAGS: &[&str] = &["div", "p", "h1", "h2", "h3", "h4", "h5", "h6",
    "ul", "ol", "li", "blockquote", "pre", "table", "section", "article", "details", "summary",
    "tr", "hr", "main", "fieldset", "figure", "figcaption"];

/// Check if a tag name is in a static list.
fn tag_in_list(tag: &str, list: &[&str]) -> bool {
    list.iter().any(|t| t == &tag)
}

/// Trim trailing whitespace / newlines from the buffer.
fn trim_buf_end(buf: &mut String) {
    while buf.ends_with(' ') || buf.ends_with('\n') {
        buf.pop();
    }
}

/// Convert an ElementRef to markdown, preserving semantic structure.
fn element_to_markdown(el: &ElementRef) -> String {
    let mut result = String::new();
    for child in el.children() {
        append_node_markdown(&child, &mut result);
    }
    result.trim().to_string()
}

/// Append markdown representation of a DOM node to the buffer.
///
/// Handles: headings, paragraphs, links, images, lists, code blocks, blockquotes,
/// strong/em, tables, horizontal rules, line breaks — and crucially, SKIPS
/// script/style/noscript/nav/footer content entirely.
fn append_node_markdown(node: &ego_tree::NodeRef<'_, Node>, buf: &mut String) {
    match node.value() {
        Node::Text(text) => {
            let t = &text.text;
            // Collapse whitespace (HTML rendering rule)
            let collapsed = t.split_whitespace().collect::<Vec<_>>().join(" ");
            if t.starts_with(char::is_whitespace) && !buf.is_empty() && !buf.ends_with(char::is_whitespace) {
                buf.push(' ');
            }
            if !collapsed.is_empty() {
                buf.push_str(&collapsed);
                if t.ends_with(char::is_whitespace) { buf.push(' '); }
            }
        }
        Node::Element(elem) => {
            let tag = &*elem.name.local;
            let tag_lower = tag.to_lowercase();

            if document_selection::hidden(elem) { return; }
            // MathML often duplicates the expression in three encodings.
            if tag == "math" {
                if let Some(el) = ElementRef::wrap(*node) { html_blocks::math(el, buf); }
                return;
            }
            if html_blocks::sidebar(ElementRef::wrap(*node).unwrap()) {
                return;
            }
            // ── silent tags: skip entirely ──
            if tag_in_list(&tag_lower, SKIP_TAGS) {
                return;
            }

            // ── non-content tags: skip their children ──
            if tag_in_list(&tag_lower, NON_CONTENT_TAGS) {
                // A page header is chrome, but an article header can contain
                // the only copy of its title.
                if tag == "header" && node.ancestors().filter_map(ElementRef::wrap)
                    .any(|a| matches!(a.value().name(), "main" | "article")) {
                    if let Some(h1) = ElementRef::wrap(*node).unwrap()
                        .select(&Selector::parse("h1").unwrap()).next() {
                        append_node_markdown(&h1, buf);
                    }
                }
                return;
            }

            if let Some(markdown) = html_blocks::markdown_source(ElementRef::wrap(*node).unwrap()) {
                buf.push('\n');
                buf.push_str(&markdown);
                buf.push('\n');
                return;
            }
            // ── block newline: insert leading newline for block-level elements ──
            let is_block = tag_in_list(&tag_lower, BLOCK_TAGS);

            if is_block {
                trim_buf_end(buf);
                if !buf.is_empty() && !buf.ends_with('\n') {
                    buf.push('\n');
                }
            }

            match tag_lower.as_str() {
                // ── headings ──
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level = tag_lower[1..].parse::<usize>().unwrap_or(1);
                    let prefix = "#".repeat(level);
                    let heading = element_to_markdown(&ElementRef::wrap(*node).unwrap());
                    buf.push_str(&prefix);
                    buf.push(' ');
                    buf.push_str(&heading);
                    buf.push('\n');
                }
                // ── links ──
                "a" => {
                    let href = elem.attr("href").unwrap_or("");
                    let link_text = element_to_markdown(&ElementRef::wrap(*node).unwrap());
                    if !href.is_empty() && !link_text.is_empty() && !link_text.contains("\n\n") {
                        // Resolve relative URLs — simple prefix check
                        let full_href = if href.starts_with('/') && !href.starts_with("//") {
                            format!("{}", href) // kept as-is; caller can resolve
                        } else {
                            href.to_string()
                        };
                        buf.push('[');
                        buf.push_str(&link_text);
                        buf.push_str("](");
                        buf.push_str(&full_href);
                        buf.push(')');
                    } else {
                        buf.push_str(&link_text);
                    }
                }
                // ── images ──
                "img" => {
                    let src = elem.attr("src")
                        .or_else(|| elem.attr("data-src"))
                        .unwrap_or("");
                    let alt = elem.attr("alt").unwrap_or("");
                    if !src.is_empty() && !src.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("data:")) {
                        buf.push_str("![");
                        buf.push_str(alt);
                        buf.push_str("](");
                        buf.push_str(src);
                        buf.push(')');
                    } else if !alt.is_empty() {
                        buf.push_str(&alt);
                    }
                }
                // ── line break & horizontal rule ──
                "br" => {
                    trim_buf_end(buf);
                    buf.push('\n');
                }
                "hr" => {
                    buf.push_str("\n---\n");
                }
                // ── pre / code ──
                "pre" => {
                    if let Some(el) = ElementRef::wrap(*node) { html_blocks::pre(el, buf); }
                }
                "code" => {
                    // Inline code — wrapped in backticks
                    let inner = element_to_markdown(&ElementRef::wrap(*node).unwrap());
                    if !inner.is_empty() {
                        buf.push('`');
                        buf.push_str(&inner);
                        buf.push('`');
                    }
                }
                // Empty icon elements should not produce orphan * or **.
                "strong" | "b" | "em" | "i" => {
                    let inner = element_to_markdown(&ElementRef::wrap(*node).unwrap());
                    if !inner.is_empty() {
                        let marks = if matches!(tag, "strong" | "b") { "**" } else { "*" };
                        buf.push_str(marks);
                        buf.push_str(&inner);
                        buf.push_str(marks);
                    }
                }
                "li" => {
                    let ordered = node.parent().and_then(|p| p.value().as_element())
                        .is_some_and(|e| e.name() == "ol");
                    let item = element_to_markdown(&ElementRef::wrap(*node).unwrap());
                    if !item.is_empty() {
                        buf.push_str(if ordered { "1. " } else { "- " });
                        buf.push_str(&item);
                        buf.push('\n');
                    }
                }
                "ul" | "ol" => {
                    for child in node.children() {
                        append_node_markdown(&child, buf);
                    }
                    // Ensure trailing newline after list
                    trim_buf_end(buf);
                    if !buf.ends_with('\n') {
                        buf.push('\n');
                    }
                }
                // ── blockquote ──
                "blockquote" => {
                    let start = buf.len();
                    for child in node.children() {
                        append_node_markdown(&child, buf);
                    }
                    let quote_content = buf[start..].trim().to_string();
                    buf.truncate(start);
                    for line in quote_content.lines() {
                        buf.push_str("> ");
                        buf.push_str(line);
                        buf.push('\n');
                    }
                }
                // ── table (simple) ──
                "table" => {
                    if let Some(el) = ElementRef::wrap(*node) { html_blocks::table(el, buf); }
                }
                "tr" => {
                    buf.push('|');
                    for child in node.children() {
                        append_node_markdown(&child, buf);
                    }
                    trim_buf_end(buf);
                    buf.push_str(" |\n");
                }
                "td" | "th" => {
                    buf.push_str(" | ");
                    for child in node.children() {
                        append_node_markdown(&child, buf);
                    }
                    // Don't trim — content stays
                }
                // ── paragraph and generic block containers ──
                "p" => {
                    for child in node.children() {
                        append_node_markdown(&child, buf);
                    }
                    trim_buf_end(buf);
                    buf.push_str("\n\n");
                }
                "figure" | "figcaption" | "div" | "section" | "article" | "main" | "header" | "footer" | "aside" | "nav" => {
                    // These are treated as structural containers; they already
                    // trigger a block newline above. Recurse children.
                    for child in node.children() {
                        append_node_markdown(&child, buf);
                    }
                    trim_buf_end(buf);
                    if !buf.ends_with('\n') {
                        buf.push('\n');
                    }
                }
                // ── label, span, and other inline containers ──
                "label" | "span" | "small" | "sub" | "sup" | "u" | "s" | "del" | "ins"
                | "mark" | "cite" | "q" | "abbr" | "time" | "kbd" | "var" | "samp" => {
                    for child in node.children() {
                        append_node_markdown(&child, buf);
                    }
                }
                // ── void elements ──
                _ if tag_in_list(&tag_lower, VOID_ELEMENTS) => {
                    // already handled (br, hr, img above), others ignored
                }
                // ── everything else: recurse children ──
                _ => {
                    for child in node.children() {
                        append_node_markdown(&child, buf);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Minimum content length to consider a direct fetch successful.
const MIN_CONTENT_LEN: usize = 200;
/// Direct fetch per-request timeout.
const DIRECT_FETCH_TIMEOUT_SECS: u64 = 8;
/// Domains that are hopeless even with a server-side reader (strong anti-bot).
/// Note: zhihu.com is handled by signed API, not blocked.
const BLOCKED_DOMAINS: &[&str] = &[
];

/// Result of a fetch operation
#[derive(Clone)]
pub struct FetchResult {
    pub pdf: Option<pdf::Document>,
    pub url: String,
    pub title: String,
    pub content: String,
    pub content_type: String,
    pub site_name: String,
    /// HTTP status code of the response. 200 on success; 404/410/451 carry
    /// the error-page body so callers can distinguish "page gone" from content.
    pub status_code: u16,
    /// How the content was obtained: "direct", "firecrawl", "mediawiki-api", ...
    pub via: String,
}

/// Fetch a URL and extract its readable content.
///
/// Strategy:
/// 1. Domain-specific: Discourse API, CSDN direct, Zhihu signed API.
/// 2. Try direct HTTP with the existing egress / fingerprint ladder.
/// 3. For an unreadable page, try a local headless browser.
/// 4. Use Firecrawl only if the local paths fail; downloaded PDFs stay local.
pub async fn fetch_url(url: &str, config: &Config) -> Result<FetchResult, FetchError> {
    // ── arXiv paper ID / abs URL → official HTML version ──
    // Must run BEFORE URL parsing: a bare ID like "2401.12345" is not a
    // valid URL. Accepts: bare IDs, "arXiv:xxxx", arxiv.org/abs/... URLs.
    if let Some(arxiv_id) = extract_arxiv_id(url) {
        return match fetch_arxiv_html(&arxiv_id, config).await {
            Ok(r) => Ok(r),
            Err(e) => {
                // Last resort: the reader on the abs page.
                match fetch_via_reader(&format!("https://arxiv.org/abs/{}", arxiv_id), config).await {
                    Ok(r) => Ok(r),
                    Err(_) => Err(e),
                }
            }
        };
    }

    let parsed = url::Url::parse(url).map_err(|e| FetchError::InvalidUrl(e.to_string()))?;
    let host = parsed.host_str().unwrap_or("");

    // ── MediaWiki (minecraft.wiki / wiki.gg / Fandom) → read-only API ──
    // These wikis sit behind Cloudflare: a plain fetch gets a challenge page,
    // while api.php answers in ~0.5s with clean plain text (no nav, no
    // language lists). Falls through when the API does not answer.
    if (parsed.path().starts_with("/wiki/") || parsed.path().starts_with("/w/"))
        && mediawiki_api_root(host).is_some()
    {
        if let Some(r) = fetch_mediawiki(url, config).await {
            return Ok(r);
        }
    }

    // GitHub blob URLs are HTML viewers, even for PDFs.
    if host == "github.com" && parsed.scheme() == "https" && parsed.path().ends_with(".pdf") {
        let parts: Vec<_> = parsed.path().trim_start_matches('/').split('/').collect();
        if parts.len() >= 5 && parts[2] == "blob" && parsed.query().is_none() {
            let raw = format!("https://raw.githubusercontent.com/{}/{}/{}", parts[0], parts[1], parts[3..].join("/"));
            let mut page = fetch_direct_browser_reader(&raw, config).await?;
            page.url = url.into();
            return Ok(page);
        }
    }
    if huggingface::hub(&parsed) {
        if let Some(result) = huggingface::fetch(&parsed, config).await { return result; }
    }
    if (host == "linux.do" || host.ends_with(".linux.do")) && discourse::api_path(parsed.path()).is_some() {
        match fetch_discourse(url, host, config).await {
            Ok(r) => return Ok(r),
            Err(_) => {
                // API failed (CloudFlare?), fall through to the reader
            }
        }
    }

    // ── CSDN (blog.csdn.net) → direct fetch with CSDN-specific extractor ──
    // CSDN articles are server-rendered static HTML; no JS needed.
    let is_csdn = host.contains("blog.csdn.net");
    if is_csdn {
        match fetch_csdn(url, host, config).await {
            Ok(r) => return Ok(r),
            Err(_) => {
                // Direct fetch failed, fall through to the reader
            }
        }
    }

    // ── Zhihu → signed API ──
    // Zhihu requires x-zse-96 signature computed from d_c0 cookie.
    if host.contains("zhihu.com") {
        match fetch_zhihu(url, host, config).await {
            Ok(r) => return Ok(r),
            Err(e) => {
                // zhuanlan can fall back to the reader (useful when no cookies configured)
                if host.contains("zhuanlan") {
                    if let Ok(r) = fetch_browser_or_reader(url, config).await {
                        return Ok(r);
                    }
                }
                return Err(e);
            }
        }
    }

    // ── YouTube watch / Shorts / youtu.be → timedtext captions as SRT ──
    // Chain: watch page HTML (INNERTUBE_API_KEY + optional inline caption
    // tracks) → Innertube ANDROID player API (caption track list) → timedtext
    // JSON (fmt=json3). The WEB client now requires a POT/BotGuard token for
    // server-side calls, the ANDROID client does not (verified 2026-09).
    // Non-watch pages (channel, playlist, search...) fall through to generic.
    if host.contains("youtube.com") || host == "youtu.be" {
        if let Some(video_id) = extract_youtube_id(&parsed) {
            return fetch_youtube_subtitle(url, &video_id, config).await;
        }
    }

    // ── Bilibili video page → subtitle track as SRT ──
    // The video page is a client-rendered SPA shell (nothing to extract), but
    // Bilibili exposes the subtitle track via JSON APIs. Non-video bilibili
    // pages (opus articles, user space...) fall through to the generic path.
    if host.contains("bilibili.com") {
        if let Some(video) = extract_bilibili_video(&parsed) {
            return fetch_bilibili_subtitle(url, &video, config).await;
        }
    }

    // ── WeChat official account article (mp.weixin.qq.com) → WeChat UA direct ──
    // WeChat serves full article HTML only to MicroMessenger UAs; a normal browser
    // UA gets an "环境异常" block page. The reader is kept as final fallback.
    if host.contains("mp.weixin.qq.com") {
        return match fetch_weixin_article(url, config).await {
            Ok(r) => Ok(r),
            Err(e) => {
                match fetch_browser_or_reader(url, config).await {
                    Ok(r) => Ok(r),
                    Err(_) => Err(e),
                }
            }
        };
    }

    // ── Sogou WeChat search redirect (weixin.sogou.com/link?url=...) → resolve + fetch ──
    // The /link page returns a JS snippet that concatenates the real article URL;
    // resolving it requires the SNUID cookie issued by weixin.sogou.com.
    if host.contains("weixin.sogou.com") {
        return match fetch_sogou_weixin_link(url, config).await {
            Ok(r) => Ok(r),
            Err(e) => {
                match fetch_browser_or_reader(url, config).await {
                    Ok(r) => Ok(r),
                    Err(_) => Err(e),
                }
            }
        };
    }

    // Quick check for known blocked domains.
    if BLOCKED_DOMAINS.iter().any(|d| host.contains(d)) {
        if !config.cookies_for(host).is_empty() {
            // User provided cookies, try direct fetch
        } else {
            return Err(FetchError::Blocked(format!(
                "{} is blocked by anti-bot measures. Store login cookies for it with set_cookies.",
                host
            )));
        }
    }

    // ── GitHub issue/PR → fetch page + append comments via REST API ──
    // GitHub renders comments client-side (React), so the HTML page only
    // contains the issue body. The public REST API (api.github.com) returns
    // all comments as JSON without authentication (60 req/h unauthenticated),
    // so we append them to the page content. Comment fetch is best-effort:
    // failure to get comments never fails the page fetch itself.
    if let Some((owner, repo, number)) = extract_github_issue(url) {
        let mut result = fetch_direct_browser_reader(url, config).await?;
        if let Ok(comments) = fetch_github_comments(&owner, &repo, &number, config).await {
            if !comments.is_empty() {
                result.content.push_str(&comments);
            }
        }
        return Ok(result);
    }

    let outcome = fetch_direct_browser_reader(url, config).await;

    if let Err(err) = &outcome {
        // "The host does not answer from here" is a network fact, not a page
        // that cannot be read: an archived copy is still the document the user
        // asked for. Deliberately *not* done for 404/410 (the page is gone, a
        // stale copy would be misleading).
        if should_try_archive(url, err) && remote_allowed(url, config) {
            if let Some(mut archived) = fetch_archive_copy(url, config).await {
                archived.content.insert_str(
                    0,
                    "> Archived copy from the Wayback Machine — the original host did not answer.\n\n",
                );
                return Ok(archived);
            }
        }
    }

    outcome
}

/// A valid PDF is already handled in process_body. Avoid rendering the
/// browser's PDF viewer when only the original download failed.
async fn fetch_direct_browser_reader(url: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let direct_error = match fetch_direct(url, config).await {
        Ok(result) => return Ok(result),
        Err(error) => error,
    };
    if terminal_error(&direct_error) {
        return Err(direct_error);
    }
    if !matches!(direct_error, FetchError::PdfDetected(_)) && !pdf_url(url) {
        match fetch_via_local_browser(url, config).await {
            Ok(result) => return Ok(result),
            Err(error) if terminal_error(&error) => return Err(error),
            Err(error) => eprintln!("⚠️ Local browser could not extract the page: {}", error),
        }
    }
    // Do not replace a useful local error with a misleading "needs JS" when
    // no reader is configured.
    if config.api_key("firecrawl").is_none() {
        return Err(direct_error);
    }
    fetch_via_reader(url, config).await
}

/// Site-specific APIs sometimes fail before the ordinary HTTP ladder runs.
async fn fetch_browser_or_reader(url: &str, config: &Config) -> Result<FetchResult, FetchError> {
    match fetch_via_local_browser(url, config).await {
        Ok(result) => Ok(result),
        Err(error) => {
            eprintln!("⚠️ Local browser could not extract the page: {}", error);
            if config.api_key("firecrawl").is_none() { Err(error) }
            else { fetch_via_reader(url, config).await }
        }
    }
}

async fn fetch_via_local_browser(url: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let page = crate::browser_render::render(url, config).await
        .map_err(FetchError::Network)?;
    let final_url = url::Url::parse(&page.url).map_err(|e| FetchError::Parse(e.to_string()))?;
    let domain = final_url.host_str().ok_or_else(|| FetchError::Parse("rendered page has no host".into()))?;
    let result = finish_response(
        url,
        domain,
        &detect_site(domain),
        page.status_code,
        "text/html; charset=utf-8",
        page.html.as_bytes(),
        "local-browser",
    )?;
    // A failed hydration can leave only a navigation menu and the page title.
    // Such a page may be small enough to escape the HTML-size quality gate.
    if result.status_code < 400 && rendered_navigation_only(&result.content) {
        return Err(FetchError::LowQuality(
            "local browser rendered a navigation-only page".into(),
            result.content,
        ));
    }
    Ok(result)
}

/// Catch a short, link-dominated browser result before declaring it a page.
/// Long documents and pages without several navigation links are unchanged.
fn rendered_navigation_only(content: &str) -> bool {
    let nonspace = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count();
    // Images inside links produce `[![alt](image) label](target)`. Flatten the
    // images first so the surrounding link is counted as a single link.
    let mut flattened = String::with_capacity(content.len());
    let mut images = content;
    while let Some(open) = images.find("![") {
        let Some(sep) = images[open + 2..].find("](").map(|i| i + open + 2) else { break };
        let Some(close) = images[sep + 2..].find(')').map(|i| i + sep + 2) else { break };
        flattened.push_str(&images[..open]);
        flattened.push_str(&images[open + 2..sep]);
        images = &images[close + 1..];
    }
    flattened.push_str(images);
    let (mut links, mut linked_chars, mut other_chars) = (0, 0, 0);
    let mut rest = flattened.as_str();
    while let Some(open) = rest.find('[') {
        let Some(sep) = rest[open + 1..].find("](").map(|i| i + open + 1) else { break };
        let Some(close) = rest[sep + 2..].find(')').map(|i| i + sep + 2) else { break };
        other_chars += nonspace(&rest[..open]);
        linked_chars += nonspace(&rest[open + 1..sep]);
        links += 1;
        rest = &rest[close + 1..];
    }
    other_chars += nonspace(rest);
    linked_chars + other_chars < 800 && links >= 3 && linked_chars >= other_chars
}

/// Decide whether an archived copy is worth trying.
///
/// Everything except "the page is definitively gone" qualifies: at this point
/// the origin and the reader have both failed, so an archive can only improve
/// the answer — and the result says it is an archive.
fn should_try_archive(url: &str, err: &FetchError) -> bool {
    let host = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_default();
    if terminal_error(err) || pdf_url(url) || host.is_empty() || host.contains("web.archive.org") {
        return false;
    }
    !matches!(
        err,
        FetchError::HttpStatus(404 | 410 | 451, _)
            | FetchError::InvalidUrl(_)
            | FetchError::Config(_)
            | FetchError::PdfDetected(_)
    )
}

/// Fetch the newest Wayback Machine snapshot of `url`.
///
/// Returns `None` when the archive has nothing usable: a capture that only
/// records "Got an HTTP 302 response at crawl time" is Internet Archive chrome,
/// not the document. When such a capture names its redirect target, the archived
/// copy of *that* URL is tried once, which is how doi.org resolves.
async fn fetch_archive_copy(url: &str, config: &Config) -> Option<FetchResult> {
    let mut target = url.to_string();
    for _hop in 0..2 {
        let archived_url = format!("https://web.archive.org/web/2026/{}", target);
        let result = match fetch_direct(&archived_url, config).await {
            Ok(r) => r,
            Err(_) => fetch_via_reader(&archived_url, config).await.ok()?,
        };
        if result.status_code >= 400 { return None; }
        if is_useless_capture(&result.content) {
            match wayback_redirect_target(&result.content) {
                Some(next) if next != target => {
                    target = next;
                    continue;
                }
                _ => return None,
            }
        }
        let mut result = result;
        result.url = url.to_string();
        result.via = "wayback".to_string();
        return Some(result);
    }
    None
}

/// Captures that carry no document: the archive recorded a redirect or an error.
fn is_useless_capture(content: &str) -> bool {
    (content.contains("Got an HTTP 30") && content.contains("response at crawl time"))
        || content.contains("This page is not available in the Wayback Machine")
        || content.contains("The Wayback Machine has not archived that URL")
        || (content.contains("About this capture") && content.contains("TIMESTAMPS")
            && content.split("The Wayback Machine - ").last().unwrap_or("").chars().count() < 250)
}

/// The URL a redirect-only capture points at, when it names one.
fn wayback_redirect_target(content: &str) -> Option<String> {
    let marker = content.find("Redirecting to")?;
    content[marker..]
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("http"))
        .map(|line| line.split_whitespace().next().unwrap_or(line).to_string())
}

/// Extract (owner, repo, issue/PR number) from a GitHub issue/PR URL.
///
/// Matches `https://github.com/{owner}/{repo}/issues/{n}` and
/// `https://github.com/{owner}/{repo}/pull/{n}` (with optional query/hash).
fn extract_github_issue(url: &str) -> Option<(String, String, String)> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    if !host.contains("github.com") {
        return None;
    }
    let segs: Vec<&str> = parsed.path().split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() == 4 && (segs[2] == "issues" || segs[2] == "pull") {
        let number = segs[3].split(['?', '#']).next().unwrap_or("");
        if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
            return Some((
                segs[0].to_string(),
                segs[1].to_string(),
                number.to_string(),
            ));
        }
    }
    None
}

/// Fetch all comments of a GitHub issue/PR via the public REST API.
///
/// Returns a markdown-formatted comment section (empty string when the
/// issue has no comments). Uses the same proxy/direct routing as other
/// fetches; api.github.com is not in DIRECT_DOMAINS so it follows the
/// configured proxy by default.
async fn fetch_github_comments(
    owner: &str,
    repo: &str,
    number: &str,
    config: &Config,
) -> Result<String, FetchError> {
    let api_url = format!(
        "https://api.github.com/repos/{}/{}/issues/{}/comments?per_page=100",
        owner, repo, number
    );
    let client = build_fetch_client(config, "api.github.com")?;
    let resp = client
        .get(&api_url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header(
            reqwest::header::USER_AGENT,
            "advent-999-search-mcp (github issue comments fetcher)",
        )
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| FetchError::Http(format!("GitHub API request failed: {}", e)))?;

    if !resp.status().is_success() {
        return Err(FetchError::HttpStatus(
            resp.status().as_u16(),
            resp.status().as_str().to_string(),
        ));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| FetchError::Http(format!("Failed to read GitHub API body: {}", e)))?;
    let json: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| FetchError::Http(format!("Failed to parse GitHub API JSON: {}", e)))?;

    let comments = json
        .as_array()
        .ok_or_else(|| FetchError::Http("Unexpected GitHub API response".into()))?;
    if comments.is_empty() {
        return Ok(String::new());
    }

    let mut out = String::from("\n\n---\n\n## 💬 评论 (Comments)\n\n");
    for c in comments {
        let user = c
            .get("user")
            .and_then(|u| u.get("login"))
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let created = c
            .get("created_at")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let body = c.get("body").and_then(|v| v.as_str()).unwrap_or("");
        out.push_str(&format!("### {} · {}\n\n{}\n\n", user, created, body));
    }
    Ok(out)
}

// ─── arXiv Paper Fetcher ───
//
// get_page accepts an arXiv paper ID (bare, "arXiv:"-prefixed, or an
// arxiv.org/abs/... URL) and returns the paper's HTML content:
// 1. Official HTML5 conversion at arxiv.org/html/ (Dec 2023+ papers).
// 2. Fallback to ar5iv.labs.arxiv.org/html/ (renders older LaTeX sources).

/// Try to extract an arXiv paper ID from user input.
///
/// Accepts:
/// - bare IDs: `2401.12345`, `2401.12345v2`
/// - prefixed: `arXiv:2401.12345`
/// - URLs: `https://arxiv.org/abs/2401.12345`, `.../html/2401.12345v2`
/// - old-style IDs: `math/0501001v2`
fn extract_arxiv_id(input: &str) -> Option<String> {
    let t = input.trim();

    // URL forms (strip query/hash fragments)
    for prefix in [
        "https://arxiv.org/abs/", "http://arxiv.org/abs/",
        "https://arxiv.org/html/", "http://arxiv.org/html/",
    ] {
        if let Some(rest) = t.strip_prefix(prefix) {
            let id = rest.split(['?', '#']).next().unwrap_or("").trim();
            return is_valid_arxiv_id(id).then(|| id.to_string());
        }
    }

    // "arXiv:" / "arxiv:" prefix
    if let Some(rest) = t.strip_prefix("arXiv:").or_else(|| t.strip_prefix("arxiv:")) {
        let id = rest.trim();
        return is_valid_arxiv_id(id).then(|| id.to_string());
    }

    // Bare ID — must not look like a URL
    if !t.contains("://") && is_valid_arxiv_id(t) {
        return Some(t.to_string());
    }

    None
}

/// Validate an arXiv paper ID.
///
/// New style: `2401.12345(vN)` — 4 digits, dot, 4-5 digits, optional version.
/// Old style: `math/0501001(vN)` — category, slash, 7 digits, optional version.
fn is_valid_arxiv_id(s: &str) -> bool {
    let s = s.trim();
    let bytes = s.as_bytes();

    // New style: YYMM.NNNNN
    if s.len() >= 9 && bytes[4] == b'.' {
        let prefix = &s[..4];
        let rest = &s[5..];
        let (num, ver) = match rest.split_once('v') {
            Some((n, v)) => (n, Some(v)),
            None => (rest, None),
        };
        let digits_ok = |x: &str| !x.is_empty() && x.len() <= 5 && x.bytes().all(|b| b.is_ascii_digit());
        let ver_ok = |v: Option<&str>| v.map_or(true, |x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()));
        if prefix.bytes().all(|b| b.is_ascii_digit()) && digits_ok(num) && ver_ok(ver) {
            return true;
        }
    }

    // Old style: category/1234567 (e.g. math/0501001, cs.CL/0501001v2)
    if let Some((cat, num)) = s.split_once('/') {
        let (num, ver) = match num.split_once('v') {
            Some((n, v)) => (n, Some(v)),
            None => (num, None),
        };
        let cat_ok = !cat.is_empty()
            && cat.len() <= 20
            && cat.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        let num_ok = num.len() == 7 && num.bytes().all(|b| b.is_ascii_digit());
        let ver_ok = |v: Option<&str>| v.map_or(true, |x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()));
        if cat_ok && num_ok && ver_ok(ver) {
            return true;
        }
    }

    false
}

/// Fetch an arXiv paper's HTML version by its ID.
///
/// Tries the official HTML conversion first (arxiv.org/html/, redirects to the
/// latest version when no version is given), then falls back to ar5iv which
/// renders older papers without an official HTML version.
async fn fetch_arxiv_html(id: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let domain = "arxiv.org".to_string();
    let client = build_fetch_client(config, &domain)?;
    let headers = build_headers(&domain);

    // 1. Official HTML version
    let official_url = format!("https://arxiv.org/html/{}", id);
    match fetch_arxiv_page(&client, &official_url, &headers, &domain).await {
        Ok(r) => return Ok(r),
        Err(e) => {
            eprintln!("⚠️ arXiv HTML unavailable for {} ({}), trying ar5iv...", id, e);
        }
    }

    // 2. ar5iv fallback (older papers)
    let ar5iv_url = format!("https://ar5iv.labs.arxiv.org/html/{}", id);
    match fetch_arxiv_page(&client, &ar5iv_url, &headers, &domain).await {
        Ok(r) => return Ok(r),
        Err(e) => {
            return Err(FetchError::Http(format!(
                "Failed to fetch arXiv paper {} via arxiv.org/html or ar5iv: {}", id, e
            )));
        }
    }
}

/// Fetch and extract a single arXiv HTML page.
async fn fetch_arxiv_page(
    client: &reqwest::Client,
    url: &str,
    headers: &reqwest::header::HeaderMap,
    domain: &str,
) -> Result<FetchResult, FetchError> {
    let resp = client.get(url)
        .headers(headers.clone())
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() { FetchError::Timeout }
            else if e.is_connect() { FetchError::Network(format!("Connection failed: {}", e)) }
            else { FetchError::Http(format!("arXiv request failed: {}", e)) }
        })?;

    let status = resp.status();
    if !status.is_success() {
        return Err(FetchError::HttpStatus(status.as_u16(), status.as_str().to_string()));
    }

    let final_url = resp.url().to_string();
    let content_type = resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let bytes = resp.bytes().await
        .map_err(|e| FetchError::Http(format!("Failed to read arXiv body: {}", e)))?;

    let html = decode_html(&bytes, &content_type);
    let title = extract_title(&html);
    let content = extract_arxiv_content(&html);

    if content.trim().len() < MIN_CONTENT_LEN {
        return Err(FetchError::EmptyContent);
    }

    let content = post_process_content(&content, domain);

    Ok(FetchResult {
        pdf: None,
        url: final_url,
        title,
        content,
        content_type,
        site_name: "arXiv".to_string(),
        status_code: 200,
        via: "direct".into(),
    })
}

/// Extract paper content from arXiv/ar5iv HTML.
///
/// Both wrap the paper in `<main id="content">` (arXiv) or `#content` (ar5iv).
/// Falls back to the generic extractor if the container is not found.
fn extract_arxiv_content(html: &str) -> String {
    let doc = Html::parse_document(html);
    for sel_str in ["main#content", "#content", "main", "article"] {
        if let Ok(sel) = Selector::parse(sel_str) {
            if let Some(el) = doc.select(&sel).next() {
                let md = element_to_markdown(&el);
                if md.trim().len() >= MIN_CONTENT_LEN {
                    return md;
                }
            }
        }
    }
    extract_general_content(&doc)
}

/// Detect a PDF (or other binary document) response.
///
/// Checks the Content-Type header and the `%PDF-` magic bytes. Binary
/// documents must not be fed through the HTML pipeline — callers should
/// handle PDF bytes locally before invoking the HTML extractor.
fn is_pdf_response(content_type: &str, bytes: &[u8]) -> bool {
    let ct = content_type.to_lowercase();
    if ct.contains("application/pdf") {
        return true;
    }
    // Magic bytes check: %PDF- at the start (allow BOM / leading whitespace)
    let head = &bytes[..bytes.len().min(16)];
    let head_str = String::from_utf8_lossy(head);
    let trimmed = head_str.trim_start_matches('\u{feff}').trim_start();
    trimmed.starts_with("%PDF-")
}

/// True for XML content types (RSS/Atom/sitemap/...). These must be returned
/// verbatim — running them through the HTML extractor destroys their structure.
fn is_xml_content_type(content_type: &str) -> bool {
    let ct = content_type.to_lowercase();
    ct.starts_with("text/xml")
        || ct.starts_with("application/xml")
        || ct.starts_with("application/rss+xml")
        || ct.starts_with("application/atom+xml")
        || ct.ends_with("+xml")
}

/// True for raw text content types (text/plain). Returned verbatim to keep
/// line structure and markdown link definitions intact.
fn is_plain_text_type(content_type: &str) -> bool {
    matches!(content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str(), "text/plain" | "text/markdown" | "application/json")
}

/// Strip CDATA wrappers from XML titles (e.g. `<![CDATA[BBC Chinese]]>`).
fn clean_cdata(s: &str) -> String {
    let t = s.trim();
    if t.starts_with("<![CDATA[") && t.ends_with("]]>") {
        t[9..t.len() - 3].to_string()
    } else {
        t.to_string()
    }
}

// ─── Discourse API Fetcher ───
//
// Discourse's JSON endpoint may be unavailable even if the HTML includes the topic.
// - Topic: https://{host}/t/{slug}/{id}.json or /t/{id}.json
// - Homepage: https://{host}/latest.json

/// Fetch content from a Discourse forum via its native JSON API.
async fn fetch_discourse(url: &str, host: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let parsed = url::Url::parse(url).map_err(|e| FetchError::InvalidUrl(e.to_string()))?;
    let site_name = detect_site(host);

    // Build the API URL
    let api_path = discourse::api_path(parsed.path()).ok_or(FetchError::EmptyContent)?;
    let api_url = format!("https://{host}{api_path}");

    let client = config.build_reqwest_client()
        .map_err(|e| FetchError::Config(e.to_string()))?;

    let resp = client.get(&api_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() { FetchError::Timeout }
            else { FetchError::Http(format!("Discourse API request failed: {}", e)) }
        })?;

    let status = resp.status();
    if !status.is_success() {
        return Err(FetchError::HttpStatus(status.as_u16(), status.as_str().to_string()));
    }

    let bytes = resp.bytes().await
        .map_err(|e| FetchError::Http(format!("Failed to read Discourse API response: {}", e)))?;

    let json: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| FetchError::Parse(format!("Discourse API JSON: {}", e)))?;

    if let Some(id) = discourse::topic_id(parsed.path()) {
        discourse::topic_result(url, &site_name, id, &json, "discourse-api")
            .ok_or(FetchError::EmptyContent)
    } else {
        // Topic list (homepage / latest / category)
        let md = discourse_topic_list_to_markdown(&json);
        let content = if md.trim().len() >= MIN_CONTENT_LEN { md } else {
            return Err(FetchError::EmptyContent);
        };
        Ok(FetchResult {
            pdf: None,
            url: url.to_string(),
            title: format!("{} - Latest", site_name),
            content,
            content_type: "text/markdown".into(),
            site_name,
            status_code: 200,
            via: "discourse-api".into(),
        })
    }
}

/// Convert a Discourse topic list JSON (latest/category) into markdown.
fn discourse_topic_list_to_markdown(json: &serde_json::Value) -> String {
    let mut md = String::from("# Latest Topics\n\n");

    if let Some(topic_list) = json.get("topic_list") {
        if let Some(topics) = topic_list.get("topics").and_then(|v| v.as_array()) {
            for topic in topics.iter().take(30) {
                let id = topic.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                let title = topic.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let slug = topic.get("slug").and_then(|v| v.as_str()).unwrap_or("");
                let excerpt = topic.get("excerpt").and_then(|v| v.as_str()).unwrap_or("");
                let posts_count = topic.get("posts_count").and_then(|v| v.as_u64()).unwrap_or(0);
                let reply_count = posts_count.saturating_sub(1);
                let views = topic.get("views").and_then(|v| v.as_u64()).unwrap_or(0);

                let url = format!("https://linux.do/t/{}/{}", slug, id);

                md.push_str(&format!("- [{}]({})  \n", title, url));
                if !excerpt.is_empty() {
                    let clean_excerpt = excerpt.replace('\n', " ");
                    md.push_str(&format!("  {}  \n", clean_excerpt));
                }
                md.push_str(&format!("  💬 {} · 👁 {}\n\n", reply_count, views));
            }
        }
    }

    md
}

/// Convert Discourse's `cooked` HTML to readable plain text.
fn cooked_html_to_text(html: &str) -> String {
    // Wrap in a document so scraper can parse it properly
    let full_html = format!("<html><body>{}</body></html>", html);
    let doc = Html::parse_document(&full_html);
    let content = extract_general_content(&doc);
    collapse_blank_lines(&content)
}

/// Collapse 3+ consecutive blank lines to 2, and trim.
fn collapse_blank_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut result = String::with_capacity(text.len());
    let mut blank_streak = 0;
    for line in &lines {
        if line.trim().is_empty() {
            blank_streak += 1;
            if blank_streak <= 2 {
                result.push('\n');
            }
        } else {
            blank_streak = 0;
            result.push_str(line);
            result.push('\n');
        }
    }
    result.trim().to_string()
}

/// Direct HTTP fetch with browser-like headers and HTML content extraction.

// ─── Zhihu Signed API Fetcher ───
//
// Zhihu requires x-zse-96 header computed from d_c0 cookie.
// Uses the zhihu_sign crate (pure Rust SM4 implementation).
// Requires d_c0 (and optionally z_c0) in FETCH_COOKIES.

/// Extract a specific cookie value from a semicolon-separated cookie string.
fn extract_cookie_value(cookies: &str, name: &str) -> String {
    let target = format!("{}=", name);
    for part in cookies.split(';') {
        let part = part.trim();
        if let Some(value) = part.strip_prefix(&target) {
            return value.trim().to_string();
        }
    }
    String::new()
}

/// Convert a Zhihu page URL to its JSON API URL.
fn zhihu_page_to_api_url(parsed: &url::Url) -> Result<String, FetchError> {
    let path = parsed.path().trim_end_matches('/');
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();

    match segments.as_slice() {
        ["p", id] => {
            // zhuanlan.zhihu.com/p/{id} → /api/v4/articles/{id}
            Ok(format!("https://www.zhihu.com/api/v4/articles/{}", id))
        }
        ["question", _qid, "answer", aid] => {
            // www.zhihu.com/question/{qid}/answer/{aid} → /api/v4/answers/{aid}
            Ok(format!("https://www.zhihu.com/api/v4/answers/{}", aid))
        }
        ["question", qid] => {
            // www.zhihu.com/question/{qid} → /api/v4/questions/{qid}
            Ok(format!("https://www.zhihu.com/api/v4/questions/{}", qid))
        }
        ["people", url_token] => {
            // www.zhihu.com/people/{url_token} → /api/v4/members/{url_token}
            Ok(format!("https://www.zhihu.com/api/v4/members/{}", url_token))
        }
        _ => Err(FetchError::InvalidUrl(format!(
            "Unrecognized Zhihu URL pattern: {}", parsed.path()
        ))),
    }
}

/// Convert Zhihu API JSON response to readable markdown.
fn zhihu_json_to_markdown(json: &serde_json::Value) -> String {
    let mut md = String::new();

    // Title
    if let Some(title) = json.get("title").and_then(|v| v.as_str()) {
        md.push_str(&format!("# {}\n\n", title));
    }

    // Author info
    if let Some(author) = json.get("author") {
        let name = author.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if !name.is_empty() {
            md.push_str(&format!("**作者：{}**\n\n", name));
        }
    }

    // Question context (for answers)
    if let Some(question) = json.get("question") {
        if let Some(q_title) = question.get("title").and_then(|v| v.as_str()) {
            md.push_str(&format!("> 问题：{}\n\n", q_title));
        }
    }

    // Content (HTML to markdown via existing infra). Questions carry `detail`,
    // answers/articles carry `content`.
    for key in ["content", "detail"] {
        if let Some(content) = json.get(key).and_then(|v| v.as_str()) {
            if !content.trim().is_empty() {
                let text_md = cooked_html_to_text(content);
                md.push_str(&text_md);
                md.push_str("\n\n");
            }
        }
    }

    // Fallback: excerpt / description
    if md.trim().is_empty() {
        if let Some(excerpt) = json.get("excerpt").and_then(|v| v.as_str()) {
            md.push_str(excerpt);
        }
    }

    md
}

/// Render `/api/v4/questions/{id}/answers` into markdown.
fn zhihu_answers_to_markdown(json: &serde_json::Value) -> String {
    let mut md = String::new();
    let Some(list) = json.get("data").and_then(|v| v.as_array()) else {
        return md;
    };
    for (i, answer) in list.iter().enumerate() {
        let author = answer
            .get("author")
            .and_then(|a| a.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or("匿名用户");
        let votes = answer.get("voteup_count").and_then(|v| v.as_u64()).unwrap_or(0);
        md.push_str(&format!("## 回答 {} · {}（赞同 {}）\n\n", i + 1, author, votes));
        if let Some(content) = answer.get("content").and_then(|v| v.as_str()) {
            md.push_str(&cooked_html_to_text(content));
            md.push_str("\n\n");
        }
    }
    md
}

/// Signed JSON GET against the Zhihu API.
async fn zhihu_api_json(
    client: &reqwest::Client,
    api_url: &str,
    d_c0: &str,
    cookies: &str,
    host: &str,
) -> Result<serde_json::Value, FetchError> {
    let signed_headers = zhihu_sign::sign_zhihu_request(api_url, d_c0, None);

    let mut request = client
        .get(api_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, build_user_agent(host))
        .header(reqwest::header::REFERER, "https://www.zhihu.com/")
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS));

    for (name, value) in &signed_headers {
        if let Ok(hv) = reqwest::header::HeaderValue::from_str(value) {
            if let Ok(hname) = reqwest::header::HeaderName::from_bytes(name.as_bytes()) {
                request = request.header(hname, hv);
            }
        }
    }
    if !cookies.is_empty() {
        if let Ok(cookie_header) = reqwest::header::HeaderValue::from_str(cookies) {
            request = request.header(reqwest::header::COOKIE, cookie_header);
        }
    }

    let resp = request.send().await.map_err(|e| {
        if e.is_timeout() {
            FetchError::Timeout
        } else if e.is_connect() {
            FetchError::Network(format!("Connection failed: {}", e))
        } else {
            FetchError::Http(format!("Zhihu API request failed: {}", e))
        }
    })?;

    let status = resp.status();
    if status == 403 {
        // Keep a short body snippet: zhihu distinguishes "bad signature",
        // "bad d_c0" and "captcha" only in the response.
        let body: String = resp.text().await.unwrap_or_default().chars().take(300).collect();
        return Err(FetchError::Blocked(format!(
            "Zhihu API returned 403. d_c0 may be stale, or the request came from a different \
             egress IP than the one that minted it, or zhihu now wants a login (z_c0). \
             Body: {}",
            body.replace('\n', " ")
        )));
    }
    if !status.is_success() {
        return Err(FetchError::HttpStatus(status.as_u16(), status.as_str().to_string()));
    }

    resp.json::<serde_json::Value>()
        .await
        .map_err(|e| FetchError::Parse(format!("Zhihu API JSON: {}", e)))
}

/// `question/{id}` (with or without a trailing answer) → question id.
fn zhihu_question_id(parsed: &url::Url) -> Option<String> {
    let path = parsed.path().trim_end_matches('/');
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match segments.as_slice() {
        ["question", qid] | ["question", qid, "answer", _] => Some((*qid).to_string()),
        _ => None,
    }
}

/// Fetch Zhihu content via signed API requests.
///
/// Uses `zhihu_sign::sign_zhihu_request` to compute the x-zse-96 header,
/// then calls Zhihu's JSON API. Requires `d_c0` in FETCH_COOKIES.
async fn fetch_zhihu(url: &str, host: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let site_name = detect_site(host);
    let parsed = url::Url::parse(url).map_err(|e| FetchError::InvalidUrl(e.to_string()))?;

    // Convert page URL to API URL
    let api_url = zhihu_page_to_api_url(&parsed)?;

    // Extract d_c0 from this host's domain-scoped cookies
    let cookies = config.cookies_for(host);
    let d_c0 = extract_cookie_value(&cookies, "d_c0");
    if d_c0.is_empty() {
        return Err(FetchError::Blocked(
            "Zhihu requires d_c0 cookie. Store it with set_cookies (domain: zhihu.com) 
             or import it from the browser. Get it from DevTools → Application → Cookies → zhihu.com".into()
        ));
    }

    let client = build_fetch_client(config, host)?;
    let json = zhihu_api_json(&client, &api_url, &d_c0, &cookies, host).await?;

    // Title: questions carry `title`, answers carry `question.title`.
    let title = json.get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            json.get("question")
                .and_then(|q| q.get("title"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_default();

    let mut content = zhihu_json_to_markdown(&json);

    // A question object is only a title (plus an optional detail); the actual
    // content lives in its answers. Pull the top few so the page is readable.
    if let Some(qid) = zhihu_question_id(&parsed) {
        let answers_url = format!(
            "https://www.zhihu.com/api/v4/questions/{}/answers?include=data[*].content,data[*].author,data[*].voteup_count&limit=5&offset=0&sort_by=default",
            qid
        );
        match zhihu_api_json(&client, &answers_url, &d_c0, &cookies, host).await {
            Ok(answers) => content.push_str(&zhihu_answers_to_markdown(&answers)),
            Err(e) => eprintln!("⚠️ zhihu answers fetch failed: {}", e),
        }
    }

    if content.trim().len() < MIN_CONTENT_LEN {
        return Err(FetchError::EmptyContent);
    }

    Ok(FetchResult {
        pdf: None,
        url: url.to_string(),
        title,
        content,
        content_type: "text/markdown".into(),
        site_name,
        status_code: 200,
        via: "zhihu-api".into(),
    })
}

// ── YouTube video captions ──────────────────────────────────────────────────
//
// Chain: watch page HTML → INNERTUBE_API_KEY → Innertube player API with the
// ANDROID client (clientName "ANDROID", clientVersion "20.10.38") →
// captionTracks[].baseUrl → timedtext JSON (fmt=json3) → SRT. The WEB client
// now requires a POT/BotGuard token for server-side calls, the ANDROID
// client does not (verified 2026-09). No login needed; anonymous works.
// youtube-nocookie.com embeds carry no video id, fall through to generic.

/// Innertube ANDROID client version (also used in the UA + headers).
const YT_ANDROID_VERSION: &str = "20.10.38";
/// Android-app User-Agent required by the Innertube player endpoint.
const YT_ANDROID_UA: &str =
    "com.google.android.youtube/20.10.38 (Linux; U; Android 14) gzip";

/// Extract the 11-char video id from watch / Shorts / live / embed / youtu.be
/// URLs. Returns None for non-video pages (channel, playlist, feed...).
fn extract_youtube_id(parsed: &url::Url) -> Option<String> {
    fn valid(id: &str) -> Option<String> {
        if id.len() == 11
            && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            Some(id.to_string())
        } else {
            None
        }
    }
    let host = parsed.host_str().unwrap_or("");
    if host == "youtu.be" {
        let seg = parsed.path().split('/').filter(|s| !s.is_empty()).next()?;
        return valid(seg);
    }
    if !host.contains("youtube.com") {
        return None;
    }
    // ?v=ID on /watch (also picks live /watch-style links)
    if let Some(v) = parsed.query_pairs().find(|(k, _)| k == "v").map(|(_, v)| v.to_string()) {
        if let Some(id) = valid(&v) {
            return Some(id);
        }
    }
    let segs: Vec<&str> = parsed.path().split('/').filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        ["shorts", id] | ["live", id] | ["embed", id] | ["v", id] => valid(id),
        _ => None,
    }
}

/// Scrape the watch page HTML for the Innertube API key in ytcfg.set({...}).
fn extract_innertube_key(html: &str) -> Option<String> {
    let marker = "\"INNERTUBE_API_KEY\":\"";
    let i = html.find(marker)? + marker.len();
    let rest = &html[i..];
    let end = rest.find('"')?;
    let key = &rest[..end];
    if key.starts_with("AIza") && key.len() > 20 {
        Some(key.to_string())
    } else {
        None
    }
}

/// Track name: {"simpleText": "..."} or {"runs": [{"text": ...}]}.
fn yt_track_label(t: &serde_json::Value) -> String {
    if let Some(s) = t.pointer("/name/simpleText").and_then(|v| v.as_str()) {
        return s.to_string();
    }
    if let Some(runs) = t.pointer("/name/runs").and_then(|v| v.as_array()) {
        return runs.iter().filter_map(|r| r.get("text").and_then(|v| v.as_str())).collect();
    }
    String::new()
}

/// Pick the best caption track: manual English > manual any > auto English >
/// first available. `pref` is a language prefix like "en" (matches "en-US").
fn pick_youtube_track<'a>(
    tracks: &'a [serde_json::Value],
    pref: &str,
) -> Option<&'a serde_json::Value> {
    fn score(t: &serde_json::Value, pref: &str) -> i32 {
        let code = t.get("languageCode").and_then(|v| v.as_str()).unwrap_or("");
        let auto = t.get("kind").and_then(|v| v.as_str()) == Some("asr");
        let lang_match = code == pref || code.starts_with(&format!("{}-", pref));
        match (lang_match, !auto) {
            (true, true) => 3,
            (false, true) => 2,
            (true, false) => 1,
            (false, false) => 0,
        }
    }
    tracks.iter().max_by_key(|t| score(t, pref))
}

/// Convert a timedtext json3 `events` array to SRT. Events without `segs`
/// (timing/style markers) are skipped; `aAppend` continuation segs ("\n")
/// carry no text and are dropped — each event keeps its own time range.
fn youtube_json3_to_srt(events: &[serde_json::Value]) -> String {
    let mut out = String::new();
    let mut n = 0;
    for ev in events {
        let start_ms = ev.get("tStartMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
        // dDurationMs is sometimes absent (append markers) — fall back to
        // the next event's start handled implicitly by skipping such events.
        let dur_ms = match ev.get("dDurationMs").and_then(|v| v.as_f64()) {
            Some(d) => d,
            None => continue,
        };
        let text: String = ev
            .get("segs")
            .and_then(|v| v.as_array())
            .map(|segs| {
                segs.iter()
                    .filter_map(|s| s.get("utf8").and_then(|v| v.as_str()))
                    .collect::<String>()
            })
            .unwrap_or_default();
        let text = text.replace('\n', " ").split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            continue;
        }
        n += 1;
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            n,
            srt_timestamp(start_ms / 1000.0),
            srt_timestamp((start_ms + dur_ms) / 1000.0),
            text
        ));
    }
    out
}

/// Fetch a YouTube video's caption track and return it as SRT.
async fn fetch_youtube_subtitle(
    url: &str,
    video_id: &str,
    config: &Config,
) -> Result<FetchResult, FetchError> {
    let site_name = "YouTube".to_string();
    eprintln!("▶️ YouTube captions: {}", video_id);

    // YouTube is unreachable without egress abroad — must NOT bypass proxy.
    // build_fetch_client routes via DIRECT_DOMAINS, so force proxy here.
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(config.fetch_timeout_secs))
        .connect_timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::limited(10))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36");
    if config.use_proxy {
        if let Some(ref proxy_url) = config.proxy_url {
            let proxy = reqwest::Proxy::all(proxy_url)
                .map_err(|e| FetchError::Config(format!("Invalid proxy URL: {}", e)))?;
            builder = builder.proxy(proxy);
        }
    }
    let page_client = builder.build().map_err(|e| FetchError::Config(e.to_string()))?;
    let api_client = page_client.clone();

    // Step 1: watch page → INNERTUBE_API_KEY (+ title fallback).
    let watch_url = format!("https://www.youtube.com/watch?v={}", video_id);
    let html = page_client
        .get(&watch_url)
        .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                FetchError::Timeout
            } else if e.is_connect() {
                FetchError::Network(format!("YouTube unreachable (needs proxy egress): {}", e))
            } else {
                FetchError::Http(format!("YouTube watch page request failed: {}", e))
            }
        })?
        .error_for_status()
        .map_err(|e| FetchError::Http(format!("YouTube watch page HTTP: {}", e)))?
        .text()
        .await
        .map_err(|e| FetchError::Http(format!("Failed to read YouTube watch page: {}", e)))?;
    if html.contains("consent.youtube.com") || html.len() < 50_000 {
        return Err(FetchError::Blocked(
            "YouTube served a consent/captcha page instead of the watch page. \
             Retry later or from an egress IP that already passed consent."
                .into(),
        ));
    }
    let api_key = extract_innertube_key(&html).ok_or_else(|| {
        FetchError::Parse("YouTube watch page: INNERTUBE_API_KEY not found".into())
    })?;
    let page_title = extract_title(&html);

    // Step 2: Innertube player API (ANDROID client) → caption tracks.
    let player_url = format!(
        "https://www.youtube.com/youtubei/v1/player?key={}&prettyPrint=false",
        api_key
    );
    let body = serde_json::json!({
        "context": {
            "client": {
                "clientName": "ANDROID",
                "clientVersion": YT_ANDROID_VERSION,
                "hl": "en",
                "gl": "US",
            }
        },
        "videoId": video_id,
    });
    let player: serde_json::Value = api_client
        .post(&player_url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::HeaderName::from_static("x-youtube-client-name"), "3")
        .header(
            reqwest::header::HeaderName::from_static("x-youtube-client-version"),
            YT_ANDROID_VERSION,
        )
        .header(reqwest::header::USER_AGENT, YT_ANDROID_UA)
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                FetchError::Timeout
            } else {
                FetchError::Http(format!("YouTube player API request failed: {}", e))
            }
        })?
        .error_for_status()
        .map_err(|e| FetchError::Http(format!("YouTube player API HTTP: {}", e)))?
        .json()
        .await
        .map_err(|e| FetchError::Parse(format!("YouTube player API JSON: {}", e)))?;

    // Playability gate: private / age-restricted / deleted have no captions.
    let status = player
        .pointer("/playabilityStatus/status")
        .and_then(|v| v.as_str())
        .unwrap_or("UNKNOWN");
    if status != "OK" {
        let reason = player
            .pointer("/playabilityStatus/reason")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        return Err(FetchError::Blocked(format!(
            "YouTube video not playable (status {}): {}",
            status, reason
        )));
    }
    let title = player
        .pointer("/videoDetails/title")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or(page_title);
    let tracks = player
        .pointer("/captions/playerCaptionsTracklistRenderer/captionTracks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if tracks.is_empty() {
        return Err(FetchError::Blocked(format!(
            "该视频没有可用字幕轨（YouTube 未返回任何 captionTracks）：{}",
            title
        )));
    }
    let track = pick_youtube_track(&tracks, "en")
        .ok_or_else(|| FetchError::Parse("YouTube player API: empty track entry".into()))?;
    let code = track.get("languageCode").and_then(|v| v.as_str()).unwrap_or("");
    let label = yt_track_label(track);
    let auto = track.get("kind").and_then(|v| v.as_str()) == Some("asr");
    eprintln!(
        "▶️ YouTube caption track: {} ({}){}",
        code,
        label,
        if auto { " (auto)" } else { "" }
    );

    // Step 3: timedtext JSON (strip any existing fmt, force json3).
    let base_raw = track
        .get("baseUrl")
        .and_then(|v| v.as_str())
        .ok_or_else(|| FetchError::Parse("YouTube player API: track missing baseUrl".into()))?;
    let mut base = String::new();
    for (i, part) in base_raw.split('&').enumerate() {
        if part.starts_with("fmt=") {
            continue;
        }
        if i > 0 {
            base.push('&');
        }
        base.push_str(part);
    }
    let cap_url = format!("{}&fmt=json3", base);
    let cap_json: serde_json::Value = api_client
        .get(&cap_url)
        .header(reqwest::header::USER_AGENT, YT_ANDROID_UA)
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| FetchError::Http(format!("YouTube timedtext request failed: {}", e)))?
        .error_for_status()
        .map_err(|e| FetchError::Http(format!("YouTube timedtext HTTP: {}", e)))?
        .json()
        .await
        .map_err(|e| FetchError::Parse(format!("YouTube timedtext JSON: {}", e)))?;
    let events = cap_json
        .get("events")
        .and_then(|v| v.as_array())
        .ok_or_else(|| FetchError::Parse("YouTube timedtext JSON: missing events array".into()))?;
    let srt = youtube_json3_to_srt(events);
    if srt.trim().is_empty() {
        return Err(FetchError::EmptyContent);
    }

    Ok(FetchResult {
        pdf: None,
        url: url.to_string(),
        title,
        content: srt,
        content_type: "application/x-subrip".into(),
        site_name,
        status_code: 200,
        via: "youtube-api".into(),
    })
}

// ── Bilibili video subtitles ────────────────────────────────────────────────
//
// Chain: view API (bvid→cid + per-part list) → player API (cid→subtitle
// tracks) → subtitle JSON on aisubtitle.hdslb.com. Bilibili only serves the
// subtitle track list to logged-in requests — anonymous requests always get
// an empty list (verified 2026-09 across 20 popular videos) — so SESSDATA in
// FETCH_COOKIES is effectively required.
//
// The openresty WAF on api.bilibili.com fingerprints requests: bare clients
// get HTTP 412 "request was banned". The full browser-style header set in
// bilibili_api_get (sec-ch-ua / sec-fetch-* + Referer) passes anonymously;
// wbi signatures are NOT required for x/player/wbi/v2 (verified 2026-09).

/// A parsed bilibili video URL: /video/{BVID|avNUM}, optionally ?p=N (part).
struct BiliVideoRef {
    /// API query parameter name: "bvid" or "aid"
    id_param: &'static str,
    id_value: String,
    /// Selected part, from ?p=N (default 1)
    page: u32,
}

/// Match bilibili.com/video/{BV...|avN}. Returns None for non-video pages so
/// they fall through to the generic fetch path.
fn extract_bilibili_video(parsed: &url::Url) -> Option<BiliVideoRef> {
    let segments: Vec<&str> = parsed.path().split('/').filter(|s| !s.is_empty()).collect();
    let (id_param, id_value) = match segments.as_slice() {
        ["video", bv] if bv.len() > 2
            && bv.starts_with("BV")
            && bv.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            ("bvid", bv.to_string())
        }
        ["video", av] if av.len() > 2
            && av.starts_with("av")
            && av[2..].chars().all(|c| c.is_ascii_digit()) =>
        {
            ("aid", av[2..].to_string())
        }
        _ => return None,
    };
    let page = parsed
        .query_pairs()
        .find(|(k, _)| k == "p")
        .and_then(|(_, v)| v.parse::<u32>().ok())
        .filter(|p| *p >= 1)
        .unwrap_or(1);
    Some(BiliVideoRef { id_param, id_value, page })
}

/// GET a bilibili JSON API with the header set that passes the WAF.
async fn bilibili_api_get(
    client: &reqwest::Client,
    url: &str,
    cookie_header: &str,
) -> Result<serde_json::Value, FetchError> {
    let mut request = client.get(url)
        .header(reqwest::header::ACCEPT, "application/json, text/plain, */*")
        .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .header(reqwest::header::REFERER, "https://www.bilibili.com/")
        .header(reqwest::header::HeaderName::from_static("sec-ch-ua"),
            "\"Google Chrome\";v=\"136\", \"Chromium\";v=\"136\", \"Not?A_Brand\";v=\"99\"")
        .header(reqwest::header::HeaderName::from_static("sec-ch-ua-mobile"), "?0")
        .header(reqwest::header::HeaderName::from_static("sec-ch-ua-platform"), "\"Windows\"")
        .header(reqwest::header::HeaderName::from_static("sec-fetch-dest"), "empty")
        .header(reqwest::header::HeaderName::from_static("sec-fetch-mode"), "cors")
        .header(reqwest::header::HeaderName::from_static("sec-fetch-site"), "same-site")
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS));
    if !cookie_header.is_empty() {
        let hv = reqwest::header::HeaderValue::from_str(cookie_header)
            .map_err(|e| FetchError::Config(format!("Invalid bilibili cookie header: {}", e)))?;
        request = request.header(reqwest::header::COOKIE, hv);
    }
    let resp = request.send().await.map_err(|e| {
        if e.is_timeout() { FetchError::Timeout }
        else if e.is_connect() { FetchError::Network(format!("Connection failed: {}", e)) }
        else { FetchError::Http(format!("Bilibili API request failed: {}", e)) }
    })?;
    let status = resp.status();
    // The WAF answers blocked requests with HTTP 412 + an HTML block page.
    if status == 412 {
        return Err(FetchError::Blocked(
            "Bilibili WAF blocked the request (HTTP 412). Retry later; if it persists, \
             the browser-style header set in bilibili_api_get() may need updating.".into()
        ));
    }
    if !status.is_success() {
        return Err(FetchError::HttpStatus(status.as_u16(), status.as_str().to_string()));
    }
    let bytes = resp.bytes().await
        .map_err(|e| FetchError::Http(format!("Failed to read Bilibili API response: {}", e)))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| FetchError::Parse(format!("Bilibili API JSON: {}", e)))
}

/// Map a bilibili API JSON error code to a FetchError.
fn bilibili_api_error(api: &str, json: &serde_json::Value) -> FetchError {
    let code = json.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    let message = json.get("message").and_then(|v| v.as_str()).unwrap_or("");
    match code {
        -412 => FetchError::Blocked(format!(
            "Bilibili WAF banned the {} request (code -412). Retry later.", api
        )),
        -101 => FetchError::Blocked(
            "Bilibili account not logged in (code -101) — SESSDATA in FETCH_COOKIES \
             is missing or expired.".into()
        ),
        -400 | -404 => FetchError::InvalidUrl(format!(
            "Bilibili {} says video not found (code {}): {}", api, code, message
        )),
        _ => FetchError::Http(format!(
            "Bilibili {} API error (code {}): {}", api, code, message
        )),
    }
}

/// Best-effort: fetch an anonymous buvid3/buvid4 pair via finger/spi, since
/// the WAF expects a buvid cookie even alongside SESSDATA. Failure is fine —
/// requests just go out without it.
async fn fetch_bilibili_buvid(client: &reqwest::Client) -> Option<String> {
    let json = bilibili_api_get(client, "https://api.bilibili.com/x/frontend/finger/spi", "").await.ok()?;
    let b3 = json.pointer("/data/b_3")?.as_str()?.to_string();
    let b4 = json.pointer("/data/b_4").and_then(|v| v.as_str()).unwrap_or("");
    if b4.is_empty() {
        Some(format!("buvid3={}", b3))
    } else {
        Some(format!("buvid3={}; buvid4={}", b3, b4))
    }
}

/// Compose the Cookie header: this host's stored cookies, plus an
/// anonymous buvid3 when they don't include one.
async fn build_bilibili_cookie(config: &Config, client: &reqwest::Client) -> String {
    let mut cookie = config.cookies_for("bilibili.com");
    if !cookie.contains("buvid3") {
        if let Some(buvid) = fetch_bilibili_buvid(client).await {
            if cookie.is_empty() { cookie = buvid; } else { cookie = format!("{}; {}", cookie, buvid); }
        }
    }
    cookie
}

/// Pick the best subtitle track: manual Chinese > manual any language >
/// AI Chinese > first available.
fn pick_bilibili_track<'a>(subtitles: &'a [serde_json::Value]) -> Option<&'a serde_json::Value> {
    fn score(t: &serde_json::Value) -> i32 {
        let lan = t.get("lan").and_then(|v| v.as_str()).unwrap_or("");
        let ai_type = t.get("ai_type").and_then(|v| v.as_i64()).unwrap_or(0);
        if ai_type == 0 && lan.contains("zh") { 3 }
        else if ai_type == 0 { 2 }
        else if lan.contains("zh") { 1 }
        else { 0 }
    }
    subtitles.iter().max_by_key(|t| score(t))
}

/// Format seconds as an SRT timestamp: HH:MM:SS,mmm
fn srt_timestamp(t: f64) -> String {
    let total_ms = (t.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let s = (total_ms / 1000) % 60;
    let m = (total_ms / 60_000) % 60;
    let h = total_ms / 3_600_000;
    format!("{:02}:{:02}:{:02},{:03}", h, m, s, ms)
}

/// Convert a subtitle JSON `body` array ([{from,to,content},...]) to SRT.
/// SRT requires sequential cue numbers, so empty cues are skipped without
/// consuming a number.
fn subtitle_body_to_srt(body: &[serde_json::Value]) -> String {
    let mut out = String::new();
    let mut n = 0;
    for cue in body {
        let from = cue.get("from").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let to = cue.get("to").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let content = cue.get("content").and_then(|v| v.as_str()).unwrap_or("").trim();
        if content.is_empty() { continue; }
        n += 1;
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            n, srt_timestamp(from), srt_timestamp(to), content
        ));
    }
    out
}

/// Fetch a bilibili video's subtitle track and return it as SRT.
async fn fetch_bilibili_subtitle(url: &str, video: &BiliVideoRef, config: &Config) -> Result<FetchResult, FetchError> {
    let site_name = detect_site("bilibili.com");
    let client = build_fetch_client(config, "api.bilibili.com")?;
    let cookie_header = build_bilibili_cookie(config, &client).await;
    let has_sessdata = !extract_cookie_value(&cookie_header, "SESSDATA").is_empty();
    eprintln!("📺 Bilibili subtitle: {} p={} (SESSDATA={})", video.id_value, video.page, has_sessdata);

    // Step 1: view API — title + per-part cid
    let view_url = format!("https://api.bilibili.com/x/web-interface/view?{}={}", video.id_param, video.id_value);
    let view = bilibili_api_get(&client, &view_url, &cookie_header).await?;
    if view.get("code").and_then(|v| v.as_i64()) != Some(0) {
        return Err(bilibili_api_error("view", &view));
    }
    let data = view.get("data")
        .ok_or_else(|| FetchError::Parse("Bilibili view API: missing data".into()))?;
    let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("bilibili video");
    let pages = data.get("pages").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let (cid, part_title, total_parts) = if pages.is_empty() {
        let cid = data.get("cid").and_then(|v| v.as_u64())
            .ok_or_else(|| FetchError::Parse("Bilibili view API: missing cid".into()))?;
        (cid, String::new(), 1)
    } else {
        let total = pages.len();
        let page = pages.iter()
            .find(|p| p.get("page").and_then(|v| v.as_u64()) == Some(video.page as u64))
            .ok_or_else(|| FetchError::InvalidUrl(format!(
                "Bilibili: 分P {} 不存在，视频「{}」共 {} 个分P（URL 加 ?p=1..{} 选择）",
                video.page, title, total, total
            )))?;
        let cid = page.get("cid").and_then(|v| v.as_u64())
            .ok_or_else(|| FetchError::Parse("Bilibili view API: page missing cid".into()))?;
        let part = page.get("part").and_then(|v| v.as_str()).unwrap_or("").to_string();
        (cid, part, total)
    };

    // Step 2: player API — subtitle track list
    let player_url = format!(
        "https://api.bilibili.com/x/player/wbi/v2?{}={}&cid={}",
        video.id_param, video.id_value, cid
    );
    let player = bilibili_api_get(&client, &player_url, &cookie_header).await?;
    if player.get("code").and_then(|v| v.as_i64()) != Some(0) {
        return Err(bilibili_api_error("player", &player));
    }
    let subtitles = player.pointer("/data/subtitle/subtitles")
        .and_then(|v| v.as_array()).cloned().unwrap_or_default();
    if subtitles.is_empty() {
        return Err(FetchError::Blocked(if has_sessdata {
            format!("该视频没有可用字幕轨（B 站未返回任何 CC/AI 字幕）：{}", title)
        } else {
            "B 站只向登录用户返回字幕列表，匿名字幕列表为空。请在 FETCH_COOKIES 环境变量中加入 \
             SESSDATA=...（浏览器 DevTools → Application → Cookies → bilibili.com）；\
             若已配置 SESSDATA 仍为空，则该视频可能确实没有 CC 字幕。".into()
        }));
    }
    let track = pick_bilibili_track(&subtitles)
        .ok_or_else(|| FetchError::Parse("Bilibili player API: empty track entry".into()))?;
    let lan = track.get("lan").and_then(|v| v.as_str()).unwrap_or("");
    let lan_doc = track.get("lan_doc").and_then(|v| v.as_str()).unwrap_or("");
    let ai_tag = if track.get("ai_type").and_then(|v| v.as_i64()).unwrap_or(0) != 0 { " (AI)" } else { "" };
    eprintln!("📺 Bilibili subtitle track: {} ({}){}", lan, lan_doc, ai_tag);

    // Step 3: subtitle JSON from the CDN (public, no auth needed)
    let sub_url_raw = track.get("subtitle_url").and_then(|v| v.as_str())
        .ok_or_else(|| FetchError::Parse("Bilibili player API: track missing subtitle_url".into()))?;
    let sub_url = if let Some(rest) = sub_url_raw.strip_prefix("//") {
        format!("https://{}", rest)
    } else {
        sub_url_raw.to_string()
    };
    let cdn_client = build_fetch_client(config, "aisubtitle.hdslb.com")?;
    let sub_json = bilibili_api_get(&cdn_client, &sub_url, "").await?;
    let body = sub_json.get("body").and_then(|v| v.as_array())
        .ok_or_else(|| FetchError::Parse("Bilibili subtitle JSON: missing body array".into()))?;
    let srt = subtitle_body_to_srt(body);
    if srt.trim().is_empty() {
        return Err(FetchError::EmptyContent);
    }

    let display_title = if part_title.is_empty() || part_title == title {
        format!("{}（P{}/{}）", title, video.page, total_parts)
    } else {
        format!("{} - {}（P{}/{}）", title, part_title, video.page, total_parts)
    };

    Ok(FetchResult {
        pdf: None,
        url: url.to_string(),
        title: display_title,
        content: srt,
        content_type: "application/x-subrip".into(),
        site_name,
        status_code: 200,
        via: "bilibili-api".into(),
    })
}

/// CSDN blog article fetch — server-rendered static HTML, no JS required.
/// Direct fetch is faster than the reader and our extract_csdn_content has tuned selectors.
async fn fetch_csdn(url: &str, host: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let _parsed = url::Url::parse(url).map_err(|e| FetchError::InvalidUrl(e.to_string()))?;
    let site_name = detect_site(host);

    let client = build_fetch_client(config, host)?;

    let mut request = client.get(url)
        .headers(build_headers(host))
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS));

    let cookies = config.cookies_for(host);
    if !cookies.is_empty() {
        if let Ok(cookie_header) = reqwest::header::HeaderValue::from_str(&cookies) {
            request = request.header(reqwest::header::COOKIE, cookie_header);
        }
    }

    let resp = request.send().await.map_err(|e| {
        if e.is_timeout() { FetchError::Timeout }
        else if e.is_connect() { FetchError::Network(format!("Connection failed: {}", e)) }
        else { FetchError::Http(format!("Request failed: {}", e)) }
    })?;

    let status = resp.status();
    if !status.is_success() {
        return Err(FetchError::HttpStatus(status.as_u16(), status.as_str().to_string()));
    }

    let content_type = resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let bytes = resp.bytes().await
        .map_err(|e| FetchError::Http(format!("Failed to read body: {}", e)))?;

    let html_body = decode_html(&bytes, &content_type);
    let title = extract_title(&html_body);
    let doc = Html::parse_document(&html_body);
    let content = extract_csdn_content(&doc);

    if content.trim().len() < MIN_CONTENT_LEN {
        return Err(FetchError::EmptyContent);
    }

    let content = post_process_content(&content, host);

    Ok(FetchResult { pdf: None, url: url.to_string(), title, content, content_type, site_name, status_code: 200, via: "csdn-direct".into() })
}

/// Which network path a request takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Egress {
    /// Whatever DIRECT_DOMAINS / USE_PROXY decides for this host.
    Configured,
    /// Straight from this machine's own address.
    Direct,
    /// Through PROXY_URL even for hosts that normally go direct.
    Proxied,
}

impl Egress {
    fn flip(self) -> Egress {
        match self {
            Egress::Direct => Egress::Proxied,
            Egress::Proxied => Egress::Direct,
            Egress::Configured => Egress::Direct,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Egress::Direct => "direct",
            Egress::Proxied => "proxy",
            Egress::Configured => "configured",
        }
    }
}

/// Cloudflare / WAF interstitials. They come back with HTTP 200 and plenty of
/// text, so they must be recognised before the body is accepted as content —
/// otherwise a Turnstile screen is handed to the caller as the page.
fn is_challenge_page(html: &str) -> bool {
    let head: String = html.chars().take(20_000).collect::<String>().to_ascii_lowercase();
    const MARKERS: &[&str] = &[
        "just a moment...",
        "enable javascript and cookies to continue",
        "cf-chl",
        "cf_chl_",
        "checking your browser before accessing",
        "attention required! | cloudflare",
        "checking if the site connection is secure",
        "verify you are human",
        "请稍候…",
        "正在进行安全验证",
        "本网站使用安全服务防护",
        // Anubis (used by doi.org publishers, dblp, startpage): a proof-of-work
        // gate that is served with HTTP 200 and no Cloudflare markup.
        "正在确认你是不是机器人",
        "within.website/x/cmd/anubis",
        "anubis 无法载入所需的 javascript",
        // Sogou's own image captcha (weixin.sogou.com, pinyin.sogou.com).
        "此验证码用于确认这些请求是您的正常行为",
        "请依次点击",
        "访问过于频繁",
    ];
    if MARKERS.iter().any(|m| head.contains(m)) {
        return true;
    }
    // A passive widget or a background script can coexist with a real article.
    // Only discount these weak signals when the document itself supplies evidence.
    (head.contains("challenge-platform") || head.contains("challenges.cloudflare.com/turnstile"))
        && !document_selection::published_page(html)
}

/// Why a fetch failed decides how far the ladder climbs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FailureClass {
    /// The page itself is the problem (JS shell, PDF, gone, empty). Another
    /// address or another TLS fingerprint changes nothing — go to the reader.
    Terminal,
    /// "Who is asking?" — address or fingerprint. Worth every rung.
    AntiBot,
    /// Transport trouble; another egress may route around it, a different
    /// fingerprint will not.
    Transport,
}

fn classify_failure(err: &FetchError) -> FailureClass {
    match err {
        FetchError::Blocked(_) => FailureClass::AntiBot,
        FetchError::HttpStatus(code, _) if matches!(code, 403 | 429 | 503) => FailureClass::AntiBot,
        FetchError::Timeout | FetchError::Network(_) => FailureClass::Transport,
        _ => FailureClass::Terminal,
    }
}

fn reason_phrase(code: u16) -> &'static str {
    match code {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

// ─── TLS/HTTP fingerprint impersonation (curl-impersonate) ───
//
// A 403 is not always about the address: Cloudflare also scores the TLS
// ClientHello and the HTTP/2 frame order. Rust HTTP clients cannot reorder
// them, so this rung shells out to an optional `curl-impersonate` build, which
// speaks with a real browser's fingerprint over the same connection.
//
// Nothing links against it: when the binary is absent the rung is skipped and
// the fetch behaves exactly as before. Measured 2026-10: with profile
// `chrome150`, npm / linux.do / marktechpost / huggingface all returned real
// HTML from this machine, where the plain client received an anti-bot screen.
const IMPERSONATE_TIMEOUT_SECS: u64 = 25;
const IMPERSONATE_MARKER: &str = "<<<ADVENT_META>>>";

/// `CURL_IMPERSONATE_PATH`, else `<cache dir>/bin/curl-impersonate[.exe]`.
fn curl_impersonate_path() -> Option<std::path::PathBuf> {
    if let Ok(raw) = std::env::var("CURL_IMPERSONATE_PATH") {
        let raw = raw.trim();
        if !raw.is_empty() {
            let path = std::path::PathBuf::from(raw);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let name = if cfg!(target_os = "windows") {
        "curl-impersonate.exe"
    } else {
        "curl-impersonate"
    };
    let path = crate::cookie_cache::cache_path()
        .parent()
        .map(|dir| dir.join("bin").join(name))?;
    path.is_file().then_some(path)
}

/// Browser profile to imitate; `CURL_IMPERSONATE_PROFILE`, default `chrome150`
/// (older profiles were still challenged by Cloudflare in 2026-10).
fn impersonate_profile() -> String {
    std::env::var("CURL_IMPERSONATE_PROFILE")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "chrome150".to_string())
}

/// One attempt through curl-impersonate on the given egress.
async fn fetch_impersonated(
    url: &str,
    config: &Config,
    egress: Egress,
) -> Result<FetchResult, FetchError> {
    let bin = curl_impersonate_path()
        .ok_or_else(|| FetchError::Config("curl-impersonate is not installed".to_string()))?;
    let parsed = url::Url::parse(url).map_err(|e| FetchError::InvalidUrl(e.to_string()))?;
    let domain = parsed.host_str().unwrap_or("unknown").to_string();
    let site_name = detect_site(&domain);

    let mut cmd = tokio::process::Command::new(&bin);
    cmd.arg("-sS")
        // The impersonation profile sends the browser's Accept-Encoding, so
        // the body arrives compressed unless curl is told to decode it.
        .arg("--compressed")
        // DOI links and shorteners answer 301/302; the plain client follows
        // redirects, so this one must too.
        .arg("-L")
        .arg("--max-redirs")
        .arg("10")
        .arg("--impersonate")
        .arg(impersonate_profile())
        .arg("--max-time")
        .arg(IMPERSONATE_TIMEOUT_SECS.to_string())
        .arg("-H")
        .arg("Accept: text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8")
        .arg("-H")
        .arg("Accept-Language: zh-CN,zh;q=0.9,en;q=0.8")
        .arg("--write-out")
        .arg(format!(
            "\n{}\n%{{http_code}}\n%{{content_type}}\n",
            IMPERSONATE_MARKER
        ));

    match egress {
        Egress::Proxied => {
            if let Some(proxy) = config.proxy_url.as_deref() {
                cmd.arg("--proxy").arg(proxy);
            }
        }
        _ => {
            cmd.arg("--noproxy").arg("*");
        }
    }

    let cookies = config.cookies_for(&domain);
    if !cookies.is_empty() {
        cmd.arg("-H").arg(format!("Cookie: {}", cookies));
    }
    cmd.arg("--").arg(url);
    cmd.kill_on_drop(true);

    let out = cmd
        .output()
        .await
        .map_err(|e| FetchError::Http(format!("curl-impersonate spawn failed: {}", e)))?;

    let Some(split) = out.stdout.windows(IMPERSONATE_MARKER.len()).rposition(|w| w==IMPERSONATE_MARKER.as_bytes()) else {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim().chars().take(200).collect::<String>();
        return Err(if err.is_empty() {
            FetchError::Http(format!("curl-impersonate exited with {}", out.status))
        } else {
            FetchError::Http(format!("curl-impersonate: {}", err))
        });
    };

    let body = &out.stdout[..split];
    let body = body.strip_suffix(b"\n").unwrap_or(body);
    let meta = String::from_utf8_lossy(&out.stdout[split+IMPERSONATE_MARKER.len()..]);
    let mut lines = meta.lines().filter(|l| !l.trim().is_empty());
    let status_code: u16 = lines
        .next()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let content_type = lines.next().unwrap_or("").trim().to_string();

    if status_code == 0 {
        let raw_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let lower = raw_err.to_ascii_lowercase();
        return Err(if lower.contains("timed out") || lower.contains("timeout") {
            FetchError::Timeout
        } else {
            FetchError::Network(format!(
                "curl-impersonate: {}",
                raw_err.chars().take(160).collect::<String>()
            ))
        });
    }

    process_body(url, &domain, &site_name, status_code, &content_type, body.to_vec(), "curl-impersonate", config).await
}

/// Direct fetch with an egress retry ladder.
///
/// A 403 or a challenge screen is an answer about *who is asking*, not about
/// the page: Cloudflare scores a datacenter proxy exit and this machine's own
/// address very differently, so a page that fails through the proxy often
/// loads straight from here — and the reverse (huggingface, google) also
/// happens. Only anti-bot / transport failures are retried; a PDF or a JS
/// shell goes to the reader instead, where another egress changes nothing.
async fn fetch_direct(url: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let domain = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_default();

    let mut first = if config.should_bypass_proxy(&domain) {
        Egress::Direct
    } else {
        Egress::Proxied
    };
    if first == Egress::Proxied && config.proxy_url.is_none() {
        first = Egress::Direct;
    }

    let has_impersonation = curl_impersonate_path().is_some();
    let steps: [(Egress, bool); 4] = [
        (first, false),
        (first.flip(), false),
        (first, true),
        (first.flip(), true),
    ];

    let mut last: Option<FetchError> = None;
    let mut plain_attempts = 0usize;
    let mut anti_bot = false;
    for (egress, impersonated) in steps {
        if egress == Egress::Proxied && config.proxy_url.is_none() {
            continue;
        }
        if impersonated {
            // The fingerprint rung only answers an anti-bot verdict; on a
            // timeout or a JS shell it just burns 25 seconds.
            if !has_impersonation || !anti_bot {
                continue;
            }
        } else {
            if plain_attempts >= 2 {
                continue;
            }
            plain_attempts += 1;
        }

        let attempt = if impersonated {
            fetch_impersonated(url, config, egress).await
        } else {
            fetch_direct_egress(url, config, egress).await
        };
        match attempt {
            Ok(result) => {
                if egress != first || impersonated {
                    eprintln!(
                        "🔀 {} fetched via {}{} instead",
                        domain,
                        egress.label(),
                        if impersonated { " + browser fingerprint" } else { "" }
                    );
                }
                return Ok(result);
            }
            Err(err) => {
                eprintln!(
                    "⚠️ {} via {}{}: {}",
                    domain,
                    egress.label(),
                    if impersonated { " + browser fingerprint" } else { "" },
                    err
                );
                if terminal_error(&err) { return Err(err); }
                if classify_failure(&err) == FailureClass::AntiBot {
                    anti_bot = true;
                }
                let terminal = classify_failure(&err) == FailureClass::Terminal;
                last = Some(err);
                if terminal {
                    break;
                }
            }
        }
    }
    Err(last.unwrap_or(FetchError::EmptyContent))
}

/// One HTTP attempt on a chosen egress, then the shared response pipeline.
async fn fetch_direct_egress(
    url: &str,
    config: &Config,
    egress: Egress,
) -> Result<FetchResult, FetchError> {
    let parsed = url::Url::parse(url).map_err(|e| FetchError::InvalidUrl(e.to_string()))?;
    let domain = parsed.host_str().unwrap_or("unknown").to_string();
    let site_name = detect_site(&domain);

    let client = build_fetch_client_egress(config, &domain, egress)?;

    let mut request = client.get(url)
        .headers(build_headers(&domain))
        .timeout(Duration::from_secs(if pdf_url(url) { 45 } else { DIRECT_FETCH_TIMEOUT_SECS }));
    if huggingface::hub(&parsed) {
        if let Some(token) = config.api_key("hf") { request = request.bearer_auth(token); }
    }

    let cookies = config.cookies_for(&domain);
    if !cookies.is_empty() {
        if let Ok(cookie_header) = reqwest::header::HeaderValue::from_str(&cookies) {
            request = request.header(reqwest::header::COOKIE, cookie_header);
        }
    }

    let resp = request.send().await.map_err(|e| {
        if e.is_timeout() { FetchError::Timeout }
        else if e.is_connect() { FetchError::Network(format!("Connection failed: {}", e)) }
        else { FetchError::Http(format!("Request failed: {}", e)) }
    })?;

    let status = resp.status();
    let status_code = status.as_u16();
    if huggingface::hub(&parsed) && matches!(status_code,401|403) {
        let gated = resp.headers().get("x-error-code").is_some_and(|v|v=="GatedRepo");
        return Err(huggingface::denied(&parsed, config, status_code, gated).await);
    }
    if status_code == 401 || (status_code == 403 && resp.headers().contains_key("www-authenticate")) {
        return Err(FetchError::HttpStatus(status_code, "Authentication required".into()));
    }

    let content_type = resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let mut resp = resp;
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await
        .map_err(|e| FetchError::Http(format!("Failed to read body: {}", e)))? {
        if bytes.len() + chunk.len() > 128 * 1024 * 1024 {
            return Err(FetchError::Config("Download exceeds the 128 MiB local limit".into()));
        }
        bytes.extend_from_slice(&chunk);
    }

    process_body(url, &domain, &site_name, status_code, &content_type, bytes, "direct", config).await
}

/// Turn one HTTP response into a `FetchResult`, or into the error that tells
/// the caller which fallback to use. Shared by the plain and impersonated
/// clients so both extract content identically.
fn finish_response(
    url: &str,
    domain: &str,
    site_name: &str,
    status_code: u16,
    content_type: &str,
    bytes: &[u8],
    via: &str,
) -> Result<FetchResult, FetchError> {
    // A PDF MIME type without a complete PDF body is a download failure.
    if status_code < 400 && is_pdf_response(content_type, bytes) {
        return Err(FetchError::PdfDetected(
            "missing or incomplete PDF body".to_string(),
        ));
    }

    // WAF interstitial: HTTP 200 with a "checking your browser" screen. It
    // carries enough text to pass a length check, so reject it explicitly and
    // let the caller retry on another egress / fingerprint.
    if is_plain_text_type(content_type) || is_xml_content_type(content_type) {
        // Raw payloads are returned verbatim; a challenge screen is HTML.
    } else {
        let peek = decode_html(bytes, content_type);
        if is_challenge_page(&peek) {
            return Err(FetchError::Blocked(format!(
                "{} answered with an anti-bot challenge page",
                domain
            )));
        }
    }

    // Non-2xx: definitive client errors (404/410/451) return the body together
    // with the status code, so callers can tell "page gone" from real content.
    // Anti-bot statuses (403/429/5xx) keep the reader fallback path.
    if status_code >= 400 {
        if matches!(status_code, 404 | 410 | 451) {
            let raw = decode_html(bytes, content_type);
            let title = clean_cdata(&extract_title(&raw));
            let content = if is_xml_content_type(content_type) || is_plain_text_type(content_type) {
                raw
            } else {
                extract_readable_content(&raw, domain)
            };
            return Ok(FetchResult {
                pdf: None,
                url: url.to_string(),
                title,
                content,
                content_type: content_type.to_string(),
                site_name: site_name.to_string(),
                status_code,
                via: via.to_string(),
            });
        }
        return Err(FetchError::HttpStatus(
            status_code,
            reason_phrase(status_code).to_string(),
        ));
    }

    // Structured/raw responses bypass the HTML extraction pipeline:
    // XML (RSS/Atom/sitemap) and text/plain (markdown, robots.txt) would
    // lose their structure or line layout to HTML parsing.
    if is_xml_content_type(content_type) || is_plain_text_type(content_type) {
        let raw = decode_html(bytes, content_type);
        return Ok(FetchResult {
            pdf: None,
            url: url.to_string(),
            title: clean_cdata(&extract_title(&raw)),
            content: raw,
            content_type: content_type.to_string(),
            site_name: site_name.to_string(),
            status_code,
            via: via.to_string(),
        });
    }

    let html = decode_html(bytes, content_type);

    // Some front ends return a branded error plus a large application bundle.
    // Keep a clear missing-page title from being mistaken for a slow JS app.
    let title = extract_title(&html);
    if document_selection::missing_title(&title) && page_text_stats(&html).1 < 800 {
        return Err(FetchError::HttpStatus(404, "Page reports missing content".into()));
    }

    // The page may carry all the posts as inert JSON, even when the
    // standalone API failed. Read it before discarding a JS shell.
    if status_code == 200 {
        if let Some(topic) = discourse::embedded(url, site_name, &html) {
            return Ok(topic);
        }
    }

    // SPA shell detection: if raw HTML looks JS-rendered, skip extraction
    // and fall back to the reader, which can execute JavaScript.
    if via != "local-browser" && detect_spa_shell(&html) {
        return Err(FetchError::LowQuality(
            "Page appears to be a JS-rendered SPA shell; needs a rendering reader".into(),
            String::new(),
        ));
    }

    // Compare against the document container, not Huawei's much larger navigation.
    let selected = (domain == "developer.huawei.com" && via == "local-browser")
        .then(|| huawei::extract(&Html::parse_document(&html))).flatten()
        .or_else(|| document_selection::short_post(&html, &title));
    let content = if let Some((body, fragment)) = selected {
        judge_extraction(&fragment, &title, &body)?;
        body
    } else {
        let body = extract_readable_content(&html, domain);
        match judge_extraction(&html, &title, &body) {
            Ok(()) => body,
            Err(err @ (FetchError::LowQuality(_, _) | FetchError::EmptyContent))
                if !document_selection::loading(&body) =>
                document_selection::recover(&html, &title, &body).ok_or(err)?,
            Err(err) => return Err(err),
        }
    };

    // Clean nav/sidebar junk from extracted content
    let content = post_process_content(&content, domain);

    Ok(FetchResult {
        pdf: None,
        url: url.to_string(),
        title,
        content,
        content_type: content_type.to_string(),
        site_name: site_name.to_string(),
        status_code,
        via: via.to_string(),
    })
}

/// Decide whether an extraction is a document or junk.
///
/// Split out of `finish_response` so the decision can be tested without HTTP.
/// (Behaviour is being tightened — see the unit tests in `mod tests`.)
fn judge_extraction(html: &str, title: &str, content: &str) -> Result<(), FetchError> {
    let text = content.trim();
    if text.is_empty() {
        return Err(FetchError::EmptyContent);
    }

    let chars = text.chars().count();
    if (chars < 800 && document_selection::missing_title(title))
        || chars < 400 && text.lines().next().is_some_and(|line| matches!(
        line.trim_start_matches('#').trim().trim_end_matches('.').to_ascii_lowercase().as_str(),
        "article not found" | "page not found" | "404 - page not found" | "404 not found"
    )) {
        return Err(FetchError::HttpStatus(404, "Page reports missing content".into()));
    }
    if document_selection::loading(text) {
        return Err(FetchError::LowQuality("Page is still loading".into(), text.into()));
    }
    let (meta, visible) = page_text_stats(html);

    // A meta description is a summary of the page, never the page itself.
    // Checked before anything length-based: 88 CJK characters are 264 bytes,
    // and the old byte comparison let them skip every check below.
    if meta.as_deref().map(|m| m.trim() == text).unwrap_or(false) {
        return Err(FetchError::EmptyContent);
    }

    if chars < 40 {
        return Err(FetchError::EmptyContent);
    }

    // A 190 KB app shell that yields 155 characters of menu is not a document:
    // the page is client-rendered and the reader can do better. This is what
    // keeps a fixed extractor from accepting a Next.js skeleton as content.
    if html.len() > 60_000 && chars < 800
        && !html_blocks::short_article(html, title, text)
        && !document_selection::short_document(&Html::parse_document(html), title, text) {
        return Err(FetchError::LowQuality(
            format!(
                "{} characters from a {} KB page — probably a client-rendered shell",
                chars,
                html.len() / 1000
            ),
            text.to_string(),
        ));
    }

    // Extraction that kept only a sliver of a large page means the container
    // was not found (SPA / partial render / nav-only), not a short document.
    // This used to run only for "short" content, so a 714-byte language menu
    // from a 7k-character page passed as a document.
    if visible >= 1000 && chars * 100 / visible < 15 {
        return Err(FetchError::LowQuality(
            format!(
                "extracted {} of {} visible characters ({:.0}%)",
                chars,
                visible,
                chars as f64 * 100.0 / visible as f64
            ),
            text.to_string(),
        ));
    }

    if chars < MIN_CONTENT_LEN {
        let words = text.split_whitespace().count();
        // Chinese has no spaces, so "a handful of words" is normal prose there;
        // require both a small word count and a small character count.
        if words < 6 && chars < 100 {
            return Err(FetchError::EmptyContent);
        }
        if title.trim().is_empty() {
            return Err(FetchError::EmptyContent);
        }
    }

    // Quality check: if content looks like an SPA shell (nav, sidebar, no body text),
    // return LowQuality so the caller can fall back to the reader.
    let quality = content_quality_score(text);
    if quality < 0.15 {
        return Err(FetchError::LowQuality(
            format!("Quality score {:.3} below threshold", quality),
            text.to_string(),
        ));
    }

    Ok(())
}

// ─── WeChat Official Account (mp.weixin.qq.com) Fetcher ───
//
// WeChat gates article pages behind UA sniffing: only UAs containing
// `MicroMessenger` receive the full article HTML; a normal browser UA gets
// an "环境异常" block page. No cookies or tokens are required.

/// Fetch a WeChat official account article (mp.weixin.qq.com).
///
/// Requires a MicroMessenger UA (see build_user_agent). The final redirected
/// URL (nwr_flag=1#wechat_redirect) is reported back in the result.
async fn fetch_weixin_article(url: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let domain = "mp.weixin.qq.com".to_string();

    let client = build_fetch_client(config, &domain)?;

    let resp = client.get(url)
        .headers(build_headers(&domain))
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() { FetchError::Timeout }
            else if e.is_connect() { FetchError::Network(format!("Connection failed: {}", e)) }
            else { FetchError::Http(format!("WeChat request failed: {}", e)) }
        })?;

    let status = resp.status();
    if !status.is_success() {
        return Err(FetchError::HttpStatus(status.as_u16(), status.as_str().to_string()));
    }

    let content_type = resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let final_url = resp.url().to_string();
    let bytes = resp.bytes().await
        .map_err(|e| FetchError::Http(format!("Failed to read WeChat body: {}", e)))?;

    let html = decode_html(&bytes, &content_type);

    // WeChat anti-bot block page ("环境异常，完成验证后即可继续访问")
    if html.contains("环境异常") || html.contains("完成验证") {
        return Err(FetchError::Blocked(
            "WeChat returned an environment verification page; too many requests from this IP, retry later".to_string(),
        ));
    }

    // Deleted articles return a bare page frame without js_content.
    let title = match extract_weixin_title(&html) {
        Some(t) => t,
        None => extract_title(&html),
    };

    let account = extract_weixin_account(&html);
    let site_name = if account.is_empty() {
        "微信公众号".to_string()
    } else {
        account
    };

    let content = extract_weixin_content(&html);

    if content.trim().len() < MIN_CONTENT_LEN {
        return Err(FetchError::EmptyContent);
    }

    let content = post_process_content(&content, &domain);

    Ok(FetchResult {
        pdf: None,
        url: final_url,
        title,
        content,
        content_type,
        site_name,
        status_code: 200,
        via: "direct".into(),
    })
}

/// Resolve a Sogou WeChat search redirect link and fetch the underlying article.
///
/// The /link page returns 200 with a JS snippet that concatenates the real
/// mp.weixin.qq.com URL piece by piece (`url += '...'`). It requires the SNUID
/// cookie issued by weixin.sogou.com — we warm up the cookie jar with a search
/// page hit first, and retry once if we still land on the antispider page.
async fn fetch_sogou_weixin_link(url: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let domain = "weixin.sogou.com".to_string();

    let client = build_fetch_client(config, &domain)?;
    let headers = build_headers(&domain);

    // 1. Warm up: fetch the search page once so weixin.sogou.com issues SNUID.
    //    The cookie_store keeps it for the /link request below.
    let warm = client.get("https://weixin.sogou.com/weixin?type=2&query=test")
        .headers(headers.clone())
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
        .send()
        .await;
    let _ = warm; // best-effort, failure is fine

    // 2. Fetch the /link redirect page.
    let resp = client.get(url)
        .headers(headers.clone())
        .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() { FetchError::Timeout }
            else if e.is_connect() { FetchError::Network(format!("Connection failed: {}", e)) }
            else { FetchError::Http(format!("Sogou /link request failed: {}", e)) }
        })?;

    let final_url = resp.url().to_string();
    let status = resp.status();
    let bytes = resp.bytes().await
        .map_err(|e| FetchError::Http(format!("Failed to read Sogou /link body: {}", e)))?;
    let html = String::from_utf8_lossy(&bytes).to_string();

    // 3. Landed on the antispider page? Refresh the cookie once and retry.
    if !status.is_success() || is_sogou_antispider(&final_url, &html) {
        let _ = client.get("https://weixin.sogou.com/weixin?type=2&query=test")
            .headers(headers.clone())
            .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
            .send()
            .await;

        let resp = client.get(url)
            .headers(headers.clone())
            .timeout(Duration::from_secs(DIRECT_FETCH_TIMEOUT_SECS))
            .send()
            .await
            .map_err(|e| FetchError::Http(format!("Sogou /link retry failed: {}", e)))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(FetchError::HttpStatus(status.as_u16(), status.as_str().to_string()));
        }
        let retry_url = resp.url().to_string();
        let bytes = resp.bytes().await
            .map_err(|e| FetchError::Http(format!("Failed to read Sogou /link retry body: {}", e)))?;
        let html = String::from_utf8_lossy(&bytes).to_string();
        if is_sogou_antispider(&retry_url, &html) {
            return Err(FetchError::Blocked(
                "Sogou WeChat /link requires a captcha; too many requests from this IP, retry later".to_string(),
            ));
        }
    }

    // 4. Extract the real mp.weixin.qq.com URL from the JS concatenation.
    let real_url = extract_js_concatenated_url(&html).ok_or_else(|| {
        FetchError::Parse("Failed to extract real URL from Sogou /link page".to_string())
    })?;

    // 5. Fetch the article with a WeChat UA. The signature URL is time-limited,
    //    so fetch immediately.
    fetch_weixin_article(&real_url, config).await
}

/// Detect the Sogou antispider page (by final URL or page markers).
fn is_sogou_antispider(final_url: &str, html: &str) -> bool {
    final_url.contains("antispider")
        || {
            let lower = html.to_lowercase();
            lower.contains("antispider")
                || lower.contains("seccoderight")
                || lower.contains("anti.min.css")
                || lower.contains("验证码")
        }
}

/// Extract the real URL from the Sogou /link JS snippet:
///
/// ```html
/// <script>
///   var url = '';
///   url += 'https://mp.';
///   url += 'weixin.qq.c';
///   url += 'om/s?src=11';
///   url += '&timestamp=';
///   url += '1785584251&';
///   ...
///   url.replace("@", "");
///   window.location.replace(url)
/// </script>
/// ```
///
/// Collects ALL consecutive `url += '...'` fragments (the signature/timestamp
/// params come AFTER the domain, so stopping at the domain match would drop
/// them), then removes the `@` placeholder characters.
fn extract_js_concatenated_url(html: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = html;

    loop {
        // Find the earliest "url +=" / "url+=" occurrence.
        let (idx, op_len) = match (rest.find("url +="), rest.find("url+=")) {
            (Some(a), Some(b)) => if a <= b { (a, 6) } else { (b, 5) },
            (Some(a), None) => (a, 6),
            (None, Some(b)) => (b, 5),
            (None, None) => break,
        };

        // The value must be a quoted string literal directly after the operator.
        let after = rest[idx + op_len..].trim_start();
        let stripped = match after.strip_prefix('\'') {
            Some(s) => s,
            None => match after.strip_prefix('"') {
                Some(s) => s,
                None => break, // not a string concatenation — end of block
            },
        };

        let end = match stripped.find(['\'', '"']) {
            Some(e) => e,
            None => break,
        };
        let frag = &stripped[..end];

        // While empty, only start collecting at an http fragment; afterwards
        // keep everything (params follow the domain).
        if out.is_empty() {
            if frag.starts_with("http://") || frag.starts_with("https://") {
                out.push_str(frag);
            }
        } else {
            out.push_str(frag);
        }

        rest = &stripped[end + 1..];
    }

    let out = out.replace('@', "").trim().to_string();
    if (out.starts_with("http://") || out.starts_with("https://"))
        && out.contains("mp.weixin.qq.com")
    {
        Some(out)
    } else {
        None
    }
}

/// Extract article title from `var msg_title = '...'` (single or double quotes).
fn extract_weixin_title(html: &str) -> Option<String> {
    const MARKERS: [&str; 4] = [
        "var msg_title = '",
        "var msg_title = \"",
        "var msg_title='",
        "var msg_title=\"",
    ];
    for m in MARKERS {
        if let Some(idx) = html.find(m) {
            let rest = &html[idx + m.len()..];
            let end = rest.find('\'').or_else(|| rest.find('"'))?;
            let t = rest[..end].trim();
            if !t.is_empty() { return Some(t.to_string()); }
        }
    }
    None
}

/// Extract WeChat account name from `id="js_name"` (fallback: `var nickname = '...'`).
fn extract_weixin_account(html: &str) -> String {
    let doc = Html::parse_document(html);
    if let Ok(sel) = Selector::parse("#js_name") {
        if let Some(el) = doc.select(&sel).next() {
            let t = el.text().collect::<String>();
            let t = t.trim();
            if !t.is_empty() { return t.to_string(); }
        }
    }
    const MARKERS: [&str; 4] = [
        "var nickname = '",
        "var nickname = \"",
        "var nickname='",
        "var nickname=\"",
    ];
    for m in MARKERS {
        if let Some(idx) = html.find(m) {
            let rest = &html[idx + m.len()..];
            if let Some(end) = rest.find('\'').or_else(|| rest.find('"')) {
                let t = rest[..end].trim();
                if !t.is_empty() { return t.to_string(); }
            }
        }
    }
    String::new()
}

/// Extract the article body from `div#js_content`.
fn extract_weixin_content(html: &str) -> String {
    let doc = Html::parse_document(html);
    let Ok(sel) = Selector::parse("#js_content") else { return String::new(); };
    if let Some(el) = doc.select(&sel).next() {
        let md = element_to_markdown(&el);
        if md.trim().len() >= MIN_CONTENT_LEN { return md; }
    }
    String::new()
}

fn remote_allowed(url: &str, config: &Config) -> bool {
    if let Ok(u) = url::Url::parse(url) {
        let sensitive = u.query_pairs().any(|(k,_)| matches!(k.to_ascii_lowercase().as_str(),
            "token" | "access_token" | "signature" | "sig" | "x-amz-signature" | "x-goog-signature"));
        if sensitive || !u.username().is_empty() || u.password().is_some()
            || (pdf_url(url) && !config.cookies_for(u.host_str().unwrap_or("")).is_empty())
            || (huggingface::hub(&u) && config.api_key("hf").is_some()) {
            return false;
        }
    }
    true
}

// ─── Reader fallback: Firecrawl scrape ───
// Local rendering runs first where appropriate. A remote reader remains useful
// for PDFs and pages blocked by the local network or browser fingerprint.
async fn fetch_via_reader(url: &str, config: &Config) -> Result<FetchResult, FetchError> {
    if config.api_key("firecrawl").is_none() {
        return Err(FetchError::Blocked(
            "this page needs JS rendering and FIRECRAWL_API_KEY is not set".to_string(),
        ));
    }
    if !remote_allowed(url, config) {
        return Err(FetchError::Config("Private URL excluded from remote fallback".into()));
    }
    fetch_via_firecrawl(url, config).await
}

/// Fetch via Firecrawl scrape — renders JS, parses PDFs, returns markdown.
///
/// Docs: POST https://api.firecrawl.dev/v2/scrape with `Authorization: Bearer`.
/// `onlyMainContent` drops obvious nav/boilerplate; heavy SPA pages can take
/// 30s+ to render, hence the generous client timeout.
async fn fetch_via_firecrawl(url: &str, config: &Config) -> Result<FetchResult, FetchError> {
    let key = config
        .api_key("firecrawl")
        .ok_or_else(|| FetchError::Config("FIRECRAWL_API_KEY not set".to_string()))?;
    let parsed = url::Url::parse(url).map_err(|e| FetchError::InvalidUrl(e.to_string()))?;
    let domain = parsed.host_str().unwrap_or("unknown").to_string();
    let site_name = detect_site(&domain);

    let client = config
        .build_reqwest_client_for("api.firecrawl.dev")
        .map_err(|e| FetchError::Config(e.to_string()))?;

    let body = serde_json::json!({
        "url": url,
        "formats": ["markdown"],
        "onlyMainContent": true,
        "timeout": 45000,
    });

    let resp = client
        .post("https://api.firecrawl.dev/v2/scrape")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {}", key))
        .json(&body)
        .timeout(Duration::from_secs(90))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                FetchError::Timeout
            } else {
                FetchError::Http(format!("Firecrawl request failed: {}", e))
            }
        })?;

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| FetchError::Http(format!("Failed to read Firecrawl response: {}", e)))?;

    let v: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| FetchError::Parse(format!("Firecrawl returned non-JSON: {}", e)))?;

    if v["success"].as_bool() == Some(false) {
        return Err(FetchError::Http(format!(
            "Firecrawl: {}",
            v["error"].as_str().unwrap_or("scrape failed")
        )));
    }
    if !status.is_success() {
        return Err(FetchError::HttpStatus(
            status.as_u16(),
            format!("Firecrawl returned {}: {}", status, text.chars().take(160).collect::<String>()),
        ));
    }

    let data = &v["data"];
    let markdown = data["markdown"].as_str().unwrap_or("").trim().to_string();
    let title = data["metadata"]["title"].as_str().unwrap_or("").to_string();

    if markdown.len() < 40 {
        return Err(FetchError::EmptyContent);
    }

    Ok(FetchResult {
        pdf: None,
        url: url.to_string(),
        title,
        content: post_process_content(&markdown, &domain),
        content_type: "text/markdown".into(),
        site_name,
        status_code: data["metadata"]["statusCode"].as_u64().unwrap_or(200) as u16,
        via: "firecrawl".into(),
    })
}

// ─── MediaWiki API ───
//
// MediaWiki hosts (minecraft.wiki, wiki.gg, Fandom) sit behind Cloudflare and
// answer a plain HTTP fetch with a challenge page, while their read-only API
// is open and fast. `prop=extracts` returns clean plain text (no nav, no
// language lists) in well under a second — a 390k-character rendered page
// becomes ~8k characters of article.
const MEDIAWIKI_HOST_SUFFIXES: &[&str] = &["minecraft.wiki", "wiki.gg", "fandom.com"];

/// MediaWiki's API is an API, not a browser page: sending a Chrome UA without
/// a matching TLS fingerprint makes Cloudflare answer 403.
const MEDIAWIKI_UA: &str = "advent-999-search-mcp/0.11 (MediaWiki API client)";

fn mediawiki_api_root(host: &str) -> Option<String> {
    let h = host.to_ascii_lowercase();
    if !MEDIAWIKI_HOST_SUFFIXES
        .iter()
        .any(|s| h == *s || h.ends_with(&format!(".{}", s)))
    {
        return None;
    }
    Some(format!("https://{}/api.php", host))
}

/// Minimal percent-encoding for a query value (titles contain spaces, `&`, `%`).
fn encode_query_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Fetch a MediaWiki article through `api.php`.
///
/// `None` means "not a MediaWiki article URL, or the API did not answer like
/// one" — the caller then continues with the normal fetch path.
async fn fetch_mediawiki(url: &str, config: &Config) -> Option<FetchResult> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_string();
    let root = mediawiki_api_root(&host)?;
    // MediaWiki answers under both /wiki/<Title> and /w/<Title>.
    let title = parsed
        .path()
        .strip_prefix("/wiki/")
        .or_else(|| parsed.path().strip_prefix("/w/"))
        .unwrap_or("");
    if title.is_empty() || title.contains(':') || title.starts_with("Special") {
        return None;
    }

    let site_name = detect_site(&host);
    let client = build_fetch_client(config, &host).ok()?;
    let title_q = encode_query_value(&title.replace('_', " "));

    // 1) Plain-text extract (TextExtracts extension). Compact and clean.
    let extract_url = format!(
        "{}?action=query&prop=extracts&explaintext=1&redirects=1&titles={}&format=json&formatversion=2",
        root, title_q
    );
    let mut page_title = String::new();
    if let Ok(resp) = client
        .get(&extract_url)
        .header(reqwest::header::USER_AGENT, MEDIAWIKI_UA)
        .timeout(Duration::from_secs(15))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(v) = resp.json::<serde_json::Value>().await {
                if let Some(page) = v["query"]["pages"].get(0) {
                    page_title = page["title"].as_str().unwrap_or("").to_string();
                    // Missing page: report it as a 404 instead of paying for a
                    // Firecrawl render of the wiki's error page.
                    if page["missing"].as_bool() == Some(true) {
                        let name = if page_title.is_empty() {
                            title.to_string()
                        } else {
                            page_title.clone()
                        };
                        return Some(FetchResult {
                            pdf: None,
                            url: url.to_string(),
                            title: name.clone(),
                            content: format!("The wiki page \"{}\" does not exist.", name),
                            content_type: "text/plain".into(),
                            site_name,
                            status_code: 404,
                            via: "mediawiki-api".into(),
                        });
                    }
                    let extract = page["extract"].as_str().unwrap_or("").trim();
                    if extract.len() >= MIN_CONTENT_LEN {
                        return Some(FetchResult {
                            pdf: None,
                            url: url.to_string(),
                            title: page_title,
                            content: extract.to_string(),
                            content_type: "text/plain".into(),
                            site_name,
                            status_code: 200,
                            via: "mediawiki-api".into(),
                        });
                    }
                }
            }
        }
    }

    // 2) Rendered HTML (`prop=text`) for wikis without TextExtracts, run
    //    through the normal HTML extractor.
    let parse_url = format!(
        "{}?action=parse&page={}&prop=text&disableeditsection=1&redirects=1&format=json&formatversion=2",
        root, title_q
    );
    let resp = client
        .get(&parse_url)
        .header(reqwest::header::USER_AGENT, MEDIAWIKI_UA)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .ok()?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        let name = title.replace('_', " ");
        return Some(FetchResult {
            pdf: None,
            url: url.to_string(),
            title: name.clone(),
            content: format!("The wiki page \"{}\" does not exist.", name),
            content_type: "text/plain".into(),
            site_name,
            status_code: 404,
            via: "mediawiki-api".into(),
        });
    }
    if !resp.status().is_success() {
        return None;
    }
    let v: serde_json::Value = resp.json().await.ok()?;
    let html = v["parse"]["text"].as_str()?;
    let title = v["parse"]["title"].as_str().unwrap_or(&page_title);
    let content = extract_readable_content(html, &host);
    if content.trim().len() < MIN_CONTENT_LEN {
        return None;
    }
    Some(FetchResult {
        pdf: None,
        url: url.to_string(),
        title: title.to_string(),
        content,
        content_type: "text/html".into(),
        site_name,
        status_code: 200,
        via: "mediawiki-api".into(),
    })
}

/// Build a reqwest client specifically for fetching (longer timeout, redirect handling)
fn build_fetch_client(config: &Config, domain: &str) -> Result<reqwest::Client, FetchError> {
    build_fetch_client_egress(config, domain, Egress::Configured)
}

/// Build a client pinned to one egress.
fn build_fetch_client_egress(
    config: &Config,
    domain: &str,
    egress: Egress,
) -> Result<reqwest::Client, FetchError> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(config.fetch_timeout_secs))
        .connect_timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(0) // don't reuse connections for fetch
        .redirect(reqwest::redirect::Policy::limited(10))
        .danger_accept_invalid_certs(false)
        .user_agent(build_user_agent(domain));

    // Enable cookies for sites that need session continuity
    builder = builder.cookie_store(true);

    // Gzip/deflate/brotli are auto-enabled by default in reqwest

    // Mainland domains (sogou/weixin/baidu/...) must bypass the proxy:
    // they either block datacenter IPs with captchas or are unreachable
    // through foreign egress. Controlled by DIRECT_DOMAINS env var; the retry
    // ladder can override it for one attempt in either direction.
    let use_proxy = match egress {
        Egress::Configured => !config.should_bypass_proxy(domain),
        Egress::Direct => false,
        Egress::Proxied => config.proxy_url.is_some(),
    };
    if use_proxy {
        if let Some(ref url) = config.proxy_url {
            let proxy = reqwest::Proxy::all(url).map_err(|e| {
                FetchError::Config(format!("Invalid proxy URL: {}", e))
            })?;
            builder = builder.proxy(proxy);
        }
    } else {
        // reqwest's automatic system proxy (Windows registry / *_PROXY env vars)
        // would route this "direct" request back through the proxy. Disable it.
        builder = builder.no_proxy();
    }

    builder.build().map_err(|e| FetchError::Config(e.to_string()))
}

/// Build domain-appropriate headers to bypass anti-bot measures
fn build_headers(domain: &str) -> reqwest::header::HeaderMap {
    // NOTE: Cookie header is not set here because reqwest manages cookies
    // via its cookie_store. For custom cookies, pass them via FETCH_COOKIES env var
    // or set the Cookie header on the request directly.
    let mut headers = reqwest::header::HeaderMap::new();

    // Common headers for all requests
    headers.insert(reqwest::header::ACCEPT,
        "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8".parse().unwrap());
    headers.insert(reqwest::header::ACCEPT_LANGUAGE,
        "zh-CN,zh;q=0.9,en;q=0.8".parse().unwrap());
    headers.insert(reqwest::header::CACHE_CONTROL,
        "no-cache".parse().unwrap());
    headers.insert(reqwest::header::PRAGMA,
        "no-cache".parse().unwrap());
    headers.insert(reqwest::header::HeaderName::from_static("sec-ch-ua"),
        "\"Google Chrome\";v=\"136\", \"Chromium\";v=\"136\", \"Not?A_Brand\";v=\"99\"".parse().unwrap());
    headers.insert(reqwest::header::HeaderName::from_static("sec-ch-ua-mobile"),
        "?0".parse().unwrap());
    headers.insert(reqwest::header::HeaderName::from_static("sec-ch-ua-platform"),
        "\"Windows\"".parse().unwrap());
    headers.insert(reqwest::header::UPGRADE_INSECURE_REQUESTS,
        "1".parse().unwrap());
    headers.insert(reqwest::header::HeaderName::from_static("sec-fetch-site"),
        "none".parse().unwrap());
    headers.insert(reqwest::header::HeaderName::from_static("sec-fetch-mode"),
        "navigate".parse().unwrap());
    headers.insert(reqwest::header::HeaderName::from_static("sec-fetch-user"),
        "?1".parse().unwrap());
    headers.insert(reqwest::header::HeaderName::from_static("sec-fetch-dest"),
        "document".parse().unwrap());
    match domain {
        d if d.contains("zhihu") => {
            headers.insert(reqwest::header::REFERER,
                "https://www.zhihu.com/".parse().unwrap());
            headers.insert(reqwest::header::HeaderName::from_static("x-requested-with"), "fetch".parse().unwrap());
        }
        d if d.contains("csdn") => {
            headers.insert(reqwest::header::REFERER,
                "https://blog.csdn.net/".parse().unwrap());
        }
        d if d.contains("baijiahao") | d.contains("baidu") => {
            headers.insert(reqwest::header::REFERER,
                "https://baijiahao.baidu.com/".parse().unwrap());
        }
        d if d.contains("juejin") => {
            headers.insert(reqwest::header::REFERER,
                "https://juejin.cn/".parse().unwrap());
        }
        d if d.contains("bilibili") => {
            headers.insert(reqwest::header::REFERER,
                "https://www.bilibili.com/".parse().unwrap());
        }
        d if d.contains("youtube") || d.contains("youtu.be") => {
            headers.insert(reqwest::header::REFERER,
                "https://www.youtube.com/".parse().unwrap());
        }
        d if d.contains("mp.weixin") => {
            headers.insert(reqwest::header::REFERER,
                "https://mp.weixin.qq.com/".parse().unwrap());
        }
        d if d.contains("weixin.sogou") => {
            headers.insert(reqwest::header::REFERER,
                "https://weixin.sogou.com/".parse().unwrap());
        }
        d if d.contains("arxiv") => {
            headers.insert(reqwest::header::REFERER,
                "https://arxiv.org/".parse().unwrap());
        }
        d if d.contains("xiaohongshu") | d.contains("xhs") => {
            headers.insert(reqwest::header::REFERER,
                "https://www.xiaohongshu.com/".parse().unwrap());
        }
        _ => {
            headers.insert(reqwest::header::REFERER,
                "https://www.google.com/".parse().unwrap());
        }
    }

    headers
}

/// Build a realistic browser User-Agent for the target domain
fn build_user_agent(domain: &str) -> String {
    match domain {
        d if d.contains("zhihu") => {
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36".to_string()
        }
        d if d.contains("csdn") => {
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36 Edg/136.0.0.0".to_string()
        }
        d if d.contains("baidu") | d.contains("baijiahao") => {
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36".to_string()
        }
        // WeChat articles require a MicroMessenger UA — any other UA gets a block page.
        d if d.contains("mp.weixin") => {
            "Mozilla/5.0 (iPhone; CPU iPhone OS 26_3_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148 MicroMessenger/8.0.70(0x18004629) NetType/WIFI Language/zh_CN".to_string()
        }
        _ => {
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36".to_string()
        }
    }
}

/// Detect the site name from domain
fn detect_site(domain: &str) -> String {
    if domain.contains("zhihu") { "知乎".to_string() }
    else if domain.contains("csdn") { "CSDN".to_string() }
    else if domain.contains("juejin") { "掘金".to_string() }
    else if domain.contains("bilibili") { "B站".to_string() }
    else if domain.contains("youtube") || domain.contains("youtu.be") { "YouTube".to_string() }
    else if domain.contains("xiaohongshu") { "小红书".to_string() }
    else if domain.contains("baijiahao") { "百家号".to_string() }
    else if domain.contains("baidu") { "百度".to_string() }
    else if domain.contains("mp.weixin") { "微信公众号".to_string() }
    else if domain.contains("weixin.sogou") { "搜狗微信".to_string() }
    else if domain.contains("arxiv") { "arXiv".to_string() }
    else if domain.contains("github") { "GitHub".to_string() }
    else if domain.contains("zhuanlan") { "知乎专栏".to_string() }
    else if domain.contains("linuxdo") { "LinuxDo".to_string() }
    else { domain.to_string() }
}

/// Decode HTML bytes to string with charset detection
fn decode_html(bytes: &[u8], content_type: &str) -> String {
    // Try to find charset from Content-Type header
    let charset = if let Some(idx) = content_type.to_lowercase().find("charset=") {
        let rest = &content_type[idx + 8..];
        let charset = rest.split(';').next().unwrap_or("").trim().to_lowercase();
        if charset == "utf-8" || charset == "utf8" { "utf-8" }
        else if charset == "gbk" || charset == "gb2312" || charset == "gb18030" { "gbk" }
        else if charset == "iso-8859-1" { "iso-8859-1" }
        else { "utf-8" }
    } else {
        // Try to detect from HTML content
        let html_start = std::str::from_utf8(bytes).unwrap_or("");
        if html_start.contains("charset=gbk") || html_start.contains("charset=gb2312") || html_start.contains("charset=gb18030") {
            "gbk"
        } else {
            "utf-8"
        }
    };

    match charset {
        "gbk" | "gb2312" | "gb18030" => {
            use encoding_rs::GBK;
            let (decoded, _, _) = GBK.decode(bytes);
            decoded.to_string()
        }
        _ => {
            // Try UTF-8 first, fallback to lossy
            String::from_utf8_lossy(bytes).to_string()
        }
    }
}

/// Extract page title from HTML
fn extract_title(html: &str) -> String {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("title").unwrap();
    if let Some(el) = doc.select(&sel).next() {
        let text = el.text().collect::<Vec<_>>().join("");
        let text = text.trim().to_string();
        if !text.is_empty() { return text; }
    }
    // Fallback: try og:title
    let sel = Selector::parse("meta[property='og:title']").unwrap();
    if let Some(el) = doc.select(&sel).next() {
        if let Some(content) = el.value().attr("content") {
            return content.to_string();
        }
    }
    String::new()
}

/// Extract readable content from HTML, tailored for Chinese sites
/// Description and visible-text size of a document.
///
/// Two signals are needed to judge a short extraction: whether the text *is*
/// the meta description (the extractor's fallback for a JS shell), and how
/// much of the page's visible text the extraction actually captured. A real
/// short page (example.com, ~150 chars) is captured completely; a failed
/// extraction on a 23k-character page (huggingface) is not.
fn page_text_stats(html: &str) -> (Option<String>, usize) {
    let doc = Html::parse_document(html);
    let mut meta = None;
    for sel in ["meta[name='description']", "meta[property='og:description']"] {
        if let Ok(s) = Selector::parse(sel) {
            if let Some(content) = doc.select(&s).next().and_then(|el| el.value().attr("content")) {
                meta = Some(content.to_string());
                break;
            }
        }
    }
    let visible = visible_text_chars(&doc.root_element());
    (meta, visible)
}

/// Characters of text a reader would actually see.
///
/// Script, style, noscript and friends are excluded: their text is not content,
/// and counting it made inline CSS/JS pages look 50% extracted when they were
/// complete.
fn visible_text_chars(node: &ElementRef) -> usize {
    fn walk(n: &ego_tree::NodeRef<'_, Node>, acc: &mut usize) {
        match n.value() {
            Node::Text(t) => {
                *acc += t.text.trim().chars().count();
            }
            Node::Element(e) => {
                let tag = e.name.local.to_lowercase();
                if tag_in_list(&tag, SKIP_TAGS) || tag_in_list(&tag, NON_CONTENT_TAGS)
                    || html_blocks::sidebar(ElementRef::wrap(*n).unwrap()) || document_selection::hidden(e) {
                    return;
                }
                for child in n.children() {
                    walk(&child, acc);
                }
            }
            _ => {
                for child in n.children() {
                    walk(&child, acc);
                }
            }
        }
    }

    let mut acc = 0;
    for child in node.children() {
        walk(&child, &mut acc);
    }
    acc
}

fn extract_readable_content(html: &str, domain: &str) -> String {
    let doc = Html::parse_document(html);

    // Domain-specific content extraction strategies
    match domain {
        "huggingface.co" => doc.select(&Selector::parse(".blog-content").unwrap()).next()
            .map(|e|element_to_markdown(&e)).unwrap_or_else(||extract_general_content(&doc)),
        d if d.contains("zhihu") => extract_zhihu_content(&doc),
        d if d.contains("csdn") => extract_csdn_content(&doc),
        d if d.contains("juejin") => extract_juejin_content(&doc),
        d if d.contains("bilibili") => extract_bilibili_content(&doc),
        d if d.contains("baijiahao") => extract_baijiahao_content(&doc),
        // Steam Support renders the FAQ body client-side from a data-faqstore
        // JSON payload in BBCode; the DOM itself holds only the language menu.
        d if d.contains("help.steampowered.com") => {
            extract_steam_faq(&doc).unwrap_or_else(|| extract_general_content(&doc))
        }
        _ => extract_general_content(&doc),
    }
}

/// Steam Support FAQ (`help.steampowered.com/faqs/view/...`).
///
/// The page ships the whole answer as BBCode inside `data-faqstore`, rendered by
/// JS. Reading that payload is both cheaper and more accurate than rendering.
fn extract_steam_faq(doc: &Html) -> Option<String> {
    let sel = Selector::parse("[data-faqstore]").ok()?;
    let el = doc.select(&sel).next()?;
    let raw = el.value().attr("data-faqstore")?;
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;

    let faqs = val.get("faqs")?.as_object()?;
    let mut parts: Vec<String> = Vec::new();
    for faq in faqs.values() {
        if let Some(content) = faq.get("content").and_then(|v| v.as_str()) {
            let md = bbcode_to_markdown(content);
            if md.trim().chars().count() > 100 {
                parts.push(md);
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("\n\n"))
}

/// Case-insensitive substring search (no regex dependency in this crate).
fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let hay_l = hay.to_ascii_lowercase();
    hay_l.find(&needle.to_ascii_lowercase())
}

/// Convert the small BBCode dialect Steam Support uses into markdown.
///
/// Unknown tags are dropped rather than leaked: the caller should never see
/// `[section id=x]` in a returned document.
fn bbcode_to_markdown(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;

    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some(close) = rest.find(']') else {
            out.push_str(rest);
            rest = "";
            break;
        };
        let tag = &rest[1..close];
        let after = &rest[close + 1..];
        let lower = tag.to_ascii_lowercase();

        // [url=...]text[/url] → [text](url)
        if lower.strip_prefix("url=").is_some() {
            let url = &tag[4..];
            if let Some(end) = find_ci(after, "[/url]") {
                let text = after[..end].trim();
                out.push('[');
                out.push_str(if text.is_empty() { url } else { text });
                out.push_str("](");
                out.push_str(url);
                out.push(')');
                rest = &after[end + 6..];
                continue;
            }
            // Any other BBCode inside the label is noise.
            let text = after[..find_ci(after, "[/url]").unwrap_or(after.len())].trim().replace(['\n', '\r'], " ");
            out.push_str(&text);
            rest = after;
            continue;
        }

        match lower.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level: usize = lower[1..].parse().unwrap_or(2).min(6);
                out.push_str("\n\n");
                out.push_str(&"#".repeat(level));
                out.push(' ');
            }
            "list" | "olist" | "ulist" => out.push('\n'),
            "*" => out.push_str("\n- "),
            // Closing tags: only headings need vertical space.
            t if t.starts_with('/') => {
                let name = &t[1..];
                if matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "list" | "olist" | "ulist") {
                    out.push('\n');
                }
            }
            t if t.starts_with("img") => {}
            _ => {}
        }
        rest = after;
    }
    out.push_str(rest);

    // Collapse the blank lines the tags above introduce.
    let mut cleaned = String::with_capacity(out.len());
    let mut blank = 0;
    for line in out.lines() {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
            cleaned.push('\n');
        } else {
            blank = 0;
            cleaned.push_str(line.trim_end());
            cleaned.push('\n');
        }
    }
    cleaned.trim().to_string()
}

/// Extract Zhihu article content
fn extract_zhihu_content(doc: &Html) -> String {
    // Try multiple selectors for Zhihu content
    let selectors = [
        "article.RichText",                          // 专栏文章
        ".Post-RichText",                             // 专栏
        ".RichText ztext",                            // 知乎回答
        ".AnswerCard .RichText",                      // 回答
        ".ContentItem .RichText",                     // 通用
        "article .RichText",
        "meta[itemprop='description']",
    ];

    for selector_str in &selectors {
        if selector_str.starts_with("meta") {
            // Meta description — extract attribute directly
            if let Ok(sel) = Selector::parse(selector_str) {
                if let Some(el) = doc.select(&sel).next() {
                    if let Some(content) = el.value().attr("content") {
                        return content.to_string();
                    }
                }
            }
        } else if let Ok(sel) = Selector::parse(selector_str) {
            let texts: Vec<String> = doc.select(&sel)
                .map(|el| element_to_markdown(&el))
                .filter(|t| !t.trim().is_empty())
                .collect();
            if !texts.is_empty() {
                let joined = texts.join("\n\n");
                if joined.trim().len() > 50 {
                    return joined;
                }
            }
        }
    }

    // Fallback: try to find article content
    extract_general_content(doc)
}

/// Extract CSDN blog content — handles both legacy and new page layouts
fn extract_csdn_content(doc: &Html) -> String {
    // CSDN new version: #content_views > article (with baidu-level JSON-LD)
    // CSDN old version: #article_content or .markdown_views
    let selectors = [
        "#content_views",         // CSDN 2024+ new layout    
        "article.baidu_pl",       // CSDN Baidu partnership layout
        "#article_content",        // CSDN legacy
        "article .markdown_views",
        ".markdown_views",
        ".article_content",
        "article",
    ];

    for selector_str in &selectors {
        if let Ok(sel) = Selector::parse(selector_str) {
            let texts: Vec<String> = doc.select(&sel)
                .map(|el| element_to_markdown(&el))
                .filter(|t| !t.trim().is_empty())
                .collect();
            if !texts.is_empty() {
                let joined = texts.join("\n\n");
                if joined.trim().len() > 50 {
                    return joined;
                }
            }
        }
    }

    extract_general_content(doc)
}

/// Extract Juejin article content
fn extract_juejin_content(doc: &Html) -> String {
    let selectors = [
        ".article-content",
        ".markdown-body",
        "article",
        ".content-container",
    ];

    for selector_str in &selectors {
        if let Ok(sel) = Selector::parse(selector_str) {
            let texts: Vec<String> = doc.select(&sel)
                .map(|el| element_to_markdown(&el))
                .filter(|t| !t.trim().is_empty())
                .collect();
            if !texts.is_empty() {
                let joined = texts.join("\n\n");
                if joined.trim().len() > 50 {
                    return joined;
                }
            }
        }
    }

    extract_general_content(doc)
}

/// Extract Bilibili video page content
fn extract_bilibili_content(doc: &Html) -> String {
    let selectors = [
        ".video-title",            // Video title
        ".video-desc",             // Video description
        ".desc-text",              // Alternative description
        ".article-content",        // For article-type content
        "meta[name='description']",
    ];

    for selector_str in &selectors {
        if let Ok(sel) = Selector::parse(selector_str) {
            if selector_str.starts_with("meta") {
                if let Some(el) = doc.select(&sel).next() {
                    if let Some(content) = el.value().attr("content") {
                        if !content.is_empty() {
                            return content.to_string();
                        }
                    }
                }
            } else {
                let texts: Vec<String> = doc.select(&sel)
                    .map(|el| element_to_markdown(&el))
                    .filter(|t| !t.trim().is_empty())
                    .collect();
                if !texts.is_empty() {
                    return texts.join("\n\n");
                }
            }
        }
    }

    extract_general_content(doc)
}

/// Extract Baijiahao article content
fn extract_baijiahao_content(doc: &Html) -> String {
    let selectors = [
        ".article-content",
        "article",
        ".content",
        ".rich-content",
    ];

    for selector_str in &selectors {
        if let Ok(sel) = Selector::parse(selector_str) {
            let texts: Vec<String> = doc.select(&sel)
                .map(|el| { let m = element_to_markdown(&el); m })
                .filter(|t| t.trim().len() > 5)
                .collect();
            if !texts.is_empty() {
                let joined = texts.join("\n\n");
                if joined.trim().len() > 50 {
                    return joined;
                }
            }
        }
    }

    extract_general_content(doc)
}

/// General content extraction: try to find the main content area
fn extract_general_content(doc: &Html) -> String {
    // Try common content selectors (ordered by specificity)
    let content_selectors = [
        "article",
        "main",
        ".post-content",
        ".article-content",
        ".article-content markdown-body",
        ".entry-content",
        ".content",
        ".post",
        ".article",
        "#content",
        "#article",
        ".markdown-body",
        ".rich-text",
        ".RichText",
        ".markdown_views",
        "#article_content",
        "#content_views",
        "[role='main']",
        ".doc-content",
        ".detail-content",
        ".news-content",
        ".article-wrapper",
        ".article-box",
    ];

    // Cards in a sidebar are often marked up as <article>. If the page has
    // a primary heading elsewhere, prefer the enclosing document.
    let heading = Selector::parse("h1").unwrap();
    let has_heading = doc.select(&heading).any(document_selection::visible);
    let primary = Selector::parse("main h1, [role=main] h1").unwrap();
    let heading_in_main = doc.select(&primary).any(|el| !el.ancestors()
        .filter_map(ElementRef::wrap).any(|a| a.value().name() != "header" && document_selection::excluded(a)));
    let paragraph = Selector::parse("p").unwrap();
    for selector_str in &content_selectors {
        if let Ok(sel) = Selector::parse(selector_str) {
            let mut texts = Vec::new();
            for el in doc.select(&sel) {
                if !document_selection::visible(el)
                    || el.ancestors().filter_map(ElementRef::wrap).any(|a|sel.matches(&a)) {
                    continue;
                }
                if *selector_str == "article" && heading_in_main
                    && !el.select(&heading).any(document_selection::visible) {
                    continue;
                }
                let text = element_to_markdown(&el);
                if !text.trim().is_empty() { texts.push(text); }
            }
            let joined = texts.join(" ");
            if !texts.is_empty() && joined.trim().len() > 100 {
                return texts.join("\n\n");
            }
        }
    }

    // Try to find JSON-LD with article body
    if let Ok(sel) = Selector::parse("script[type='application/ld+json']") {
        for el in doc.select(&sel) {
            let text = el.text().collect::<String>();
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(article_body) = val.get("articleBody").and_then(|v| v.as_str()) {
                    if article_body.len() > 50 {
                        return article_body.to_string();
                    }
                }
            }
        }
    }

    // Try Next.js __NEXT_DATA__ script
    if let Ok(sel) = Selector::parse("script#__NEXT_DATA__") {
        for el in doc.select(&sel) {
            let text = el.text().collect::<String>();
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                // Recursively search for any large text content
                if let Some(content) = find_text_in_json(&val, 200) {
                    return content;
                }
            }
        }
    }

    // A heading and its nearest substantial section can be the only
    // document landmark in older HTML.
    if let Some(h1) = doc.select(&heading).find(|h|document_selection::visible(*h)) {
        for section in h1.ancestors().filter_map(ElementRef::wrap)
            .filter(|el| matches!(el.value().name(), "div" | "section")).take(6) {
            if section.select(&paragraph).take(3).count() < 3 { continue; }
            let body = element_to_markdown(&section);
            if body.chars().count() >= 700 { return body; }
        }
    }
    // A dashboard may use only h2 headings. A paragraph-only extraction
    // drops the entire dataset even though the prose passes quality checks.
    if has_heading || document_selection::has_data_table(doc) {
        if let Some(body) = doc.select(&Selector::parse("body").unwrap()).next() {
            let text = element_to_markdown(&body);
            if text.chars().count() >= 300 { return text; }
        }
    }

    // Ultra fallback: get all paragraph text
    if let Ok(p_sel) = Selector::parse("p") {
        let texts: Vec<String> = doc.select(&p_sel)
            .filter(|p| document_selection::visible(*p))
            .map(|el| element_to_markdown(&el))
            .filter(|t| t.trim().len() > 10) // filter out short/navigation text
            .collect();
        if !texts.is_empty() {
            return texts.join("\n\n");
        }
    }

    // Try headings + paragraphs together
    if let Ok(sel) = Selector::parse("h1, h2, h3, h4, h5, h6, p, li") {
        let texts: Vec<String> = doc.select(&sel)
            .filter(|el| document_selection::visible(*el))
            .map(|el| element_to_markdown(&el))
            .filter(|t| t.trim().len() > 8)
            .collect();
        if !texts.is_empty() {
            let joined = texts.join(" ");
            if joined.trim().len() > 100 {
                return texts.join("\n\n");
            }
        }
    }

    // Last resort: get body text
    if let Ok(body_sel) = Selector::parse("body") {
        let text = element_to_markdown(&doc.select(&body_sel).next().unwrap());
        if !text.trim().is_empty() {
            return text;
        }
    }

    // Absolute last resort: the site blurb.
    //
    // This used to run *before* the paragraph / heading / body fallbacks, which
    // meant every page whose body sits outside the content selectors above came
    // back as its own meta description while the real document was thrown away
    // (pinyin.sogou.com: 25k chars of changelog replaced by an 88-char blurb).
    // A meta description is a summary of the page, never the page.
    if let Ok(sel) = Selector::parse("meta[name='description']") {
        if let Some(el) = doc.select(&sel).next() {
            if let Some(content) = el.value().attr("content") {
                if content.len() > 20 {
                    return content.to_string();
                }
            }
        }
    }
    if let Ok(sel) = Selector::parse("meta[property='og:description']") {
        if let Some(el) = doc.select(&sel).next() {
            if let Some(content) = el.value().attr("content") {
                if content.len() > 20 {
                    return content.to_string();
                }
            }
        }
    }

    String::new()
}

/// Recursively search JSON for large text content (for Next.js/SSR sites)
fn find_text_in_json(val: &serde_json::Value, min_len: usize) -> Option<String> {
    match val {
        serde_json::Value::String(s) => {
            if s.len() > min_len {
                Some(s.clone())
            } else {
                None
            }
        }
        serde_json::Value::Object(map) => {
            for value in map.values() {
                if let Some(found) = find_text_in_json(value, min_len) {
                    return Some(found);
                }
            }
            None
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Some(found) = find_text_in_json(item, min_len) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

#[derive(Debug)]
#[allow(dead_code)]
pub enum FetchError {
    InvalidUrl(String),
    Network(String),
    Http(String),
    HttpStatus(u16, String),
    Timeout,
    EmptyContent,
    Parse(String),
    LowQuality(String, String), // (message, partial_content)
    Blocked(String),
    Config(String),
    /// The server indicated a PDF but did not deliver a complete file.
    PdfDetected(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::InvalidUrl(msg) => write!(f, "Invalid URL: {}", msg),
            FetchError::Network(msg) => write!(f, "Network error: {}", msg),
            FetchError::Http(msg) => write!(f, "HTTP error: {}", msg),
            FetchError::HttpStatus(code, msg) => write!(f, "HTTP {}: {}", code, msg),
            FetchError::Timeout => write!(f, "Request timed out"),
            FetchError::EmptyContent => write!(f, "No readable content found on the page"),
            FetchError::Parse(msg) => write!(f, "Parse error: {}", msg),
            FetchError::LowQuality(msg, _) => write!(f, "Low quality content: {}", msg),
            FetchError::Blocked(msg) => write!(f, "Blocked: {}", msg),
            FetchError::Config(msg) => write!(f, "Configuration error: {}", msg),
            FetchError::PdfDetected(msg) => write!(f, "PDF document detected: {}", msg),
        }
    }
}

impl std::error::Error for FetchError {}

// ─── SPA Shell Detection ───

/// Quick detection of JS-rendered SPA shells from raw HTML before extraction.
///
/// Checks text-to-HTML ratio, content tag density, and SPA framework markers.
/// Returns true when the page is likely a client-side rendered shell that needs
/// a JS-enabled renderer (Firecrawl) to produce meaningful content.
fn detect_spa_shell(html: &str) -> bool {
    let total = html.len();
    if total < 5000 {
        return false; // Small pages are likely simple content
    }

    let lower = html.to_lowercase();

    // ── Count structural content tags as a proxy for real server-side content ──
    let p_count = lower.matches("<p>").count() + lower.matches("<p ").count();
    let h_count = lower.matches("<h1>").count() + lower.matches("<h1 ").count()
                + lower.matches("<h2>").count() + lower.matches("<h2 ").count();
    let li_count = lower.matches("<li>").count() + lower.matches("<li ").count();
    let td_count = lower.matches("<td>").count() + lower.matches("<td ").count();
    let content_elements = p_count + h_count + li_count + td_count;

    // ── SPA mount points ──
    let has_spa_mount = ["id=\"root\"", "id=\"app\"", "id=\"__next\"",
        "id=\"__nuxt\"", "id=\"app-mount\"", "id=\"react-root\""]
        .iter().any(|p| lower.contains(p));

    // ── "Enable JavaScript" / loading messages ──
    let has_js_warning = ["enable javascript", "enable-javascript", "请启用 javascript",
        "您的浏览器不支持", "javascript is required", "loading..."]
        .iter().any(|w| lower.contains(w));

    // ── Alphanumeric text-to-HTML ratio ──
    let alpha_count: usize = lower.chars().filter(|&c| c.is_alphanumeric()).count();
    let ratio = if total > 0 { alpha_count * 100 / total } else { 0 };

    // ── Decision logic ──
    // Very few content tags + SPA mount point = almost certainly SPA
    if content_elements < 3 && has_spa_mount {
        return true;
    }
    // Very few content tags + JS warning = loading shell
    if content_elements < 3 && has_js_warning {
        return true;
    }
    // Extremely low text ratio (< 0.3%) on large pages = shell
    if total > 20000 && ratio < 1 {
        return true;
    }
    // Low text ratio + SPA mount on medium pages
    if total > 10000 && ratio < 2 && has_spa_mount {
        return true;
    }
    // JS warning with minimal content
    if content_elements < 5 && has_js_warning {
        return true;
    }

    false
}

// ─── Content Quality Scoring ───

/// Score how likely the extracted content is real article text vs SPA shell / nav junk.
/// Returns 0.0 (pure junk) to 1.0 (high-quality article).
fn content_quality_score(text: &str) -> f64 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0.0;
    }

    let lines: Vec<&str> = trimmed.lines().collect();
    let total_lines = lines.len() as f64;
    if total_lines == 0.0 {
        return 0.0;
    }

    // ── Score 1: Average meaningful line length ──
    let avg_line_len: f64 = lines.iter()
        .map(|l| l.trim().len() as f64)
        .sum::<f64>() / total_lines;
    let len_score = (avg_line_len / 40.0).min(1.0); // 40+ chars avg = perfect

    // ── Score 2: Ratio of "long" lines (>30 chars) to total ──
    let long_lines = lines.iter().filter(|l| l.trim().len() > 30).count() as f64;
    let long_ratio = long_lines / total_lines;

    // ── Score 3: Link density — too many markdown links = navigation ──
    let link_count = trimmed.matches("](http").count() as f64;
    let char_count = trimmed.len() as f64;
    let link_density = if char_count > 0.0 { link_count / (char_count / 100.0) } else { 0.0 };
    let link_penalty = if link_density > 5.0 { (5.0 / link_density).min(1.0) } else { 1.0 };

    // ── Score 4: Presence of content-indicative patterns ──
    let has_headings = trimmed.contains('#') as u8 as f64;
    let has_paragraphs = (trimmed.matches("\n\n").count() >= 2) as u8 as f64;
    let has_lists = (trimmed.contains("\n- ") || trimmed.contains("\n1. ")) as u8 as f64;
    let has_code = trimmed.contains("```") as u8 as f64;
    let structure_score = (has_headings * 0.3 + has_paragraphs * 0.3
        + has_lists * 0.2 + has_code * 0.2).min(1.0);

    // ── Score 5: URL-like lines ratio (navigation items) ──
    let url_lines = lines.iter().filter(|l| {
        let t = l.trim();
        t.starts_with('[') && t.contains("](http")
    }).count() as f64;
    let url_ratio = url_lines / total_lines;
    let url_penalty = (1.0 - url_ratio.min(0.5) * 2.0).max(0.0);

    // ── Combined score ──
    let raw = len_score * 0.15 + long_ratio * 0.20 + link_penalty * 0.10
        + structure_score * 0.20 + url_penalty * 0.15 + 0.20;

    // Clamp to [0, 1]
    raw.clamp(0.0, 1.0)
}

// ─── Content Cleanup ───

/// Check if a line is a pure bullet-list link — handles nested bullets and extra icons.
///
/// Matches patterns like:
///   `* [text](url)`
///   `- [text](url)`
///   `*   [text](url)`  (extra whitespace)
///   `*   中文 [text](url)`  (language label before link)
///   `*   - [x] [text](url)`  (nested bullet with checkbox)
///   `* [text](url) | [text](url)`  (2-column nav)
///
/// Returns true if the line is primarily a navigation link, not substantive content.
fn is_bulleted_link_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() { return false; }

    // Must start with a bullet marker
    if !t.starts_with('-') && !t.starts_with('*') && !t.starts_with('+') {
        return false;
    }

    // Strip leading bullet markers AND any nested markers recursively.
    // Example: "*   - [x] [text](url)" → after stripping bullets → "[text](url)"
    let mut rest: &str = t;
    loop {
        if rest.starts_with('-') || rest.starts_with('*') || rest.starts_with('+') {
            rest = rest[1..].trim_start(); // skip bullet char + whitespace
            // Skip checkbox prefixes like `[x]` or `[ ]`
            if rest.starts_with("[x]") || rest.starts_with("[ ]") {
                rest = rest[3..].trim_start();
            }
            continue;
        }
        break;
    }

    // At this point, rest should be the link or text content

    // Pattern A: pure standalone link — `[text](url)` (possibly with trailing text < 5 chars)
    if rest.starts_with('[') && rest.contains("](http") {
        if let Some(paren_idx) = rest.rfind(')') {
            let after_link = rest[paren_idx+1..].trim();
            if after_link.len() < 5 {
                return true;
            }
        }
    }

    // Pattern B: text followed by link with nothing else — `English [](url)` or `中文 [](url)`
    // The text before `[` should be short (language name, icon text, etc.)
    if let Some(bracket_idx) = rest.find('[') {
        let before = rest[..bracket_idx].trim();
        let after_bracket = &rest[bracket_idx..];
        if before.len() <= 10 && after_bracket.starts_with('[')
            && after_bracket.contains("](http") && after_bracket.ends_with(')') {
            // Only match if the text before link is clearly non-content (short, no punctuation)
            let is_label = before.chars().all(|c| c.is_alphabetic() || c.is_whitespace()
                || c == '·' || c == '|' || c == '/' || c == '（' || c == '）'
                || c == '(' || c == ')');
            if is_label {
                return true;
            }
        }
    }

    // Pattern C: two-column nav — `[text](url) | [text](url)`
    let link_count = rest.matches("](http").count();
    if link_count >= 2 && rest.len() < 120 {
        // Two links on one line with a separator — typical mega-nav
        return true;
    }

    false
}

/// Check if a line is a horizontal nav bar: 3+ `[text](url)` links concatenated
/// on one line, e.g. `[Docs](a)[Blog](b)[Showcase](c)`.
fn is_inline_nav_line(line: &str) -> bool {
    let t = line.trim();
    let link_count = t.matches("](http").count();
    if link_count < 3 { return false; }
    // Remove all [text](url) patterns; if little remains, it's pure nav
    let mut stripped = t.to_string();
    while let Some(start) = stripped.find("](http") {
        if let Some(open) = stripped[..=start].rfind('[') {
            if let Some(close) = stripped[start..].find(')') {
                stripped.replace_range(open..=start + close, "");
                continue;
            }
        }
        break;
    }
    stripped.trim().len() < 15
}

/// Post-process fetched content: domain-specific rules + nav cleanup + link threshold.
fn post_process_content(text: &str, domain: &str) -> String {
    let cleaned = clean_markdown_content(document_selection::article_once(text));

    // ── Domain-specific rules ──
    // On docs sites the sidebar/nav always precedes the first h1.
    // Strip everything before "# " to keep only the article body.
    if domain.contains("developer.mozilla.org")
        || domain.contains("docs.github.com")
        || domain.contains("kubernetes.io")
        || domain.contains("supabase.com")
        || domain.contains("code.visualstudio.com")
    {
        if let Some(h1_pos) = cleaned.find("\n# ") {
            let body = cleaned[h1_pos..].trim().to_string();
            if body.len() > 500 {
                return body;
            }
        }
    }

    // If there are > 200 hyperlinks, the page is mostly navigation — strip all links
    if cleaned.matches("](http").count() > 200 {
        return strip_markdown_links(&cleaned);
    }
    cleaned
}

/// Strip markdown hyperlinks, preserving only the visible text.
///
/// `[text](url)` → `text`, `![alt](src)` → `alt`, `[text][ref]` → `text`,
/// `<https://example.com>` → `https://example.com`.
/// Fenced code blocks (```...```) and inline code (`...`) are kept verbatim
/// so code samples showing markdown syntax are not corrupted.
/// Relative links (`](/path)`, `](./x)`) are stripped just like http(s) ones.
pub fn strip_markdown_links(text: &str) -> String {
    // Split out fenced code blocks first: even parts are normal text,
    // odd parts are inside ``` fences (kept verbatim).
    let fence_parts: Vec<&str> = text.split("```").collect();
    if fence_parts.len() == 1 {
        return strip_links_outside_fences(text);
    }
    let mut out = String::with_capacity(text.len());
    for (i, part) in fence_parts.iter().enumerate() {
        if i % 2 == 1 {
            out.push_str(part);
        } else {
            out.push_str(&strip_links_outside_fences(part));
        }
        if i + 1 < fence_parts.len() {
            out.push_str("```");
        }
    }
    out
}

/// Strip links in text that contains no fenced code blocks.
/// Inline `code` spans are preserved verbatim.
fn strip_links_outside_fences(text: &str) -> String {
    // Split on backticks to protect inline code. Even segments are normal
    // text, odd segments are inside `...` (kept verbatim). This is an
    // approximation for ``double`` spans but safe: worst case we protect
    // slightly more/less than perfect, never corrupting prose.
    if !text.contains('`') {
        return strip_inline_links_twice(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut in_code = false;
    for seg in text.split_inclusive('`') {
        if seg.ends_with('`') {
            // Segment ends with a backtick: the part before it belongs to
            // the current state, the backtick itself is a delimiter.
            let body = &seg[..seg.len() - 1];
            if in_code {
                out.push_str(body);
            } else {
                out.push_str(&strip_inline_links_twice(body));
            }
            out.push('`');
            in_code = !in_code;
        } else if in_code {
            out.push_str(seg);
        } else {
            out.push_str(&strip_inline_links_twice(seg));
        }
    }
    out
}

/// Run the inline-link stripper twice so nested constructs like
/// `[![alt](img)](url)` fully collapse to `alt`.
fn strip_inline_links_twice(text: &str) -> String {
    let once = strip_inline_links(text);
    if once.contains("](") || once.contains("](http") {
        strip_inline_links(&once)
    } else {
        once
    }
}

/// Strip one level of inline / reference / autolink markup outside code.
fn strip_inline_links(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut remaining = text;
    while let Some(open) = remaining.find('[') {
        let prefix = &remaining[..open];
        let is_image = prefix.ends_with('!');
        let after_bracket = &remaining[open + 1..];
        // ── inline link: [text](url) / [text](url "title") ──
        if let Some(close_idx) = after_bracket.find("](") {
            let link_text = &after_bracket[..close_idx];
            if is_valid_link_text(link_text) || link_text.is_empty() {
                let after_paren = &after_bracket[close_idx + 2..];
                if let Some(end) = find_inline_link_end(after_paren) {
                    if is_image {
                        result.push_str(&prefix[..prefix.len() - 1]);
                    } else {
                        result.push_str(prefix);
                    }
                    result.push_str(link_text);
                    remaining = &after_paren[end + 1..];
                    continue;
                }
            }
        }
        // ── reference link: [text][ref] / [text][] ──
        if let Some(cb) = after_bracket.find(']') {
            let link_text = &after_bracket[..cb];
            let after = &after_bracket[cb + 1..];
            if is_valid_link_text(link_text) && after.starts_with('[') {
                if let Some(end2) = after.find(']') {
                    // [text][ref] or [text][] — drop the reference part.
                    if is_image {
                        result.push_str(&prefix[..prefix.len() - 1]);
                    } else {
                        result.push_str(prefix);
                    }
                    result.push_str(link_text);
                    remaining = &after[end2 + 1..];
                    continue;
                }
            }
        }
        // Not a link — emit through the `[` and keep scanning.
        result.push_str(prefix);
        result.push('[');
        remaining = after_bracket;
    }
    result.push_str(&strip_autolinks(remaining));
    // Autolinks may also appear before the first `[`, so run on the whole
    // accumulated output's tail? Simpler: run on the final string once.
    // (Only `<http...>` shaped spans are affected, so this is safe.)
    strip_autolinks(&result)
}

/// Link text is valid when it is a single-line span without nesting.
fn is_valid_link_text(t: &str) -> bool {
    !t.is_empty() && !t.contains(['[', ']']) && !t.contains("\n\n") && !t.starts_with('^')
}

/// Find the byte index of the `)` closing an inline link destination.
///
/// `s` starts just after `](`. Handles nested parens (e.g. Wikipedia URLs
/// like `.../Test_(assessment)`) and backslash-escaped `\)`.
fn find_inline_link_end(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

/// `<https://example.com>` → `https://example.com`. Only unwraps angle
/// brackets whose inner text looks like a URL/mail (no spaces, contains
/// `://` or `@`); HTML tags are left untouched.
fn strip_autolinks(text: &str) -> String {
    if !text.contains("<http") && !text.contains("<mailto:") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        if let Some(close) = rest[open..].find('>') {
            let inner = &rest[open + 1..open + close];
            if !inner.contains(char::is_whitespace)
                && (inner.contains("://") || inner.starts_with("mailto:"))
            {
                out.push_str(&rest[..open]);
                out.push_str(inner);
                rest = &rest[open + close + 1..];
                continue;
            }
        }
        out.push_str(&rest[..=open]);
        rest = &rest[open + 1..];
    }
    out.push_str(rest);
    out
}

/// Apply the `includeLinks=false` default policy for `get_page` output.
///
/// When `keep_links` is true the content is returned untouched. Otherwise
/// markdown hyperlinks are stripped to their visible text — except for
/// verbatim payloads (XML/RSS, text/plain, subtitles) which are returned
/// as-is to honor the "verbatim" guarantee.
pub fn apply_link_policy(content: String, content_type: &str, keep_links: bool) -> String {
    if keep_links {
        return content;
    }
    if is_xml_content_type(content_type)
        || is_plain_text_type(content_type)
        || content_type.contains("subrip")
        || content_type.contains("srt")
    {
        return content;
    }
    strip_markdown_links(&content)
}

/// Clean up markdown content by removing navigation/boilerplate lines.
///
/// Heuristics for "nav junk":
/// - Lines that are purely a bullet-list link: `* [text](url)` or `- [text](url)`
/// - Dense clusters of 2+ nav-like lines are stripped
/// - Isolated nav links far from content paragraphs are also stripped
fn clean_markdown_content(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    if total == 0 {
        return text.to_string();
    }

    // ── Classify each line ──
    #[derive(PartialEq)]
    enum Kind { NavLink, Heading, Content, Blank, CodeFence }

    let mut fence = 0;
    let kinds: Vec<Kind> = lines.iter().map(|l| {
        let trimmed = l.trim_start();
        let ticks = trimmed.bytes().take_while(|&b| b == b'\x60').count();
        if fence > 0 {
            if ticks >= fence && trimmed[ticks..].trim().is_empty() { fence = 0; }
            return Kind::CodeFence;
        }
        if ticks >= 3 { fence = ticks; return Kind::CodeFence; }
        if trimmed.starts_with('|') && trimmed.trim_end().ends_with('|') { return Kind::Content; }
        let t = l.trim();
        if t.is_empty() { return Kind::Blank; }
        if t.starts_with("```") { return Kind::CodeFence; }
        if t.starts_with('#') { return Kind::Heading; }

        // Pure bulleted link?
        if is_bulleted_link_line(l) {
            return Kind::NavLink;
        }

        // Inline nav bar: `[Docs](a)[Blog](b)[Showcase](c)` — 3+ links, no content
        if is_inline_nav_line(l) {
            return Kind::NavLink;
        }

        // Standalone link on its own line: `[text](url)` with nothing else
        if t.starts_with('[') && t.ends_with(')') && t.contains("](http") && t.len() < 50 {
            return Kind::NavLink;
        }

        Kind::Content
    }).collect();

    // ── Mark clusters of 2+ consecutive NavLink lines for removal ──
    let mut to_remove = vec![false; total];
    let mut i = 0;
    while i < total {
        if kinds[i] == Kind::NavLink {
            let start = i;
            while i < total && kinds[i] == Kind::NavLink { i += 1; }
            if i - start >= 2 {
                for j in start..i { to_remove[j] = true; }
            }
        } else {
            i += 1;
        }
    }

    // ── Also remove isolated NavLink lines not adjacent to Content ──
    for i in 0..total {
        if to_remove[i] || kinds[i] != Kind::NavLink { continue; }
        let prev_content = i > 0 && kinds[i-1] == Kind::Content;
        let next_content = i + 1 < total && kinds[i+1] == Kind::Content;
        if !prev_content && !next_content {
            to_remove[i] = true;
        }
    }

    // ── Rebuild output, collapsing consecutive blank lines ──
    let mut result = String::with_capacity(text.len());
    let mut last_was_blank = false;
    for i in 0..total {
        if to_remove[i] { continue; }
        let is_blank = kinds[i] != Kind::CodeFence && lines[i].trim().is_empty();
        if is_blank && last_was_blank { continue; }
        result.push_str(lines[i]);
        result.push('\n');
        last_was_blank = is_blank;
    }

    result.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_pages_are_recognised() {
        assert!(is_challenge_page("<html><title>Just a moment...</title></html>"));
        assert!(is_challenge_page(
            "<script src=\"https://challenges.cloudflare.com/turnstile/v0/api.js\"></script>"
        ));
        assert!(is_challenge_page("<p>请稍候… 正在进行安全验证</p>"));
        assert!(!is_challenge_page(
            "<html><body><article>Cloudflare Workers is a platform for running code</article></body></html>"
        ));
    }

    #[test]
    fn failures_are_classified_for_the_retry_ladder() {
        assert_eq!(
            classify_failure(&FetchError::HttpStatus(403, "Forbidden".into())),
            FailureClass::AntiBot
        );
        assert_eq!(
            classify_failure(&FetchError::Blocked("challenge".into())),
            FailureClass::AntiBot
        );
        assert_eq!(classify_failure(&FetchError::Timeout), FailureClass::Transport);
        assert_eq!(
            classify_failure(&FetchError::EmptyContent),
            FailureClass::Terminal
        );
        assert_eq!(
            classify_failure(&FetchError::PdfDetected("pdf".into())),
            FailureClass::Terminal
        );
        assert_eq!(Egress::Direct.flip(), Egress::Proxied);
        assert_eq!(Egress::Proxied.flip(), Egress::Direct);
    }

    #[test]
    fn mediawiki_hosts_are_recognised() {
        assert_eq!(
            mediawiki_api_root("minecraft.wiki").as_deref(),
            Some("https://minecraft.wiki/api.php")
        );
        assert_eq!(
            mediawiki_api_root("zh.minecraft.wiki").as_deref(),
            Some("https://zh.minecraft.wiki/api.php")
        );
        assert_eq!(
            mediawiki_api_root("mcdf.wiki.gg").as_deref(),
            Some("https://mcdf.wiki.gg/api.php")
        );
        assert!(mediawiki_api_root("www.mcmod.cn").is_none());
        assert!(mediawiki_api_root("notminecraft.wiki.example.com").is_none());
    }

    #[test]
    fn mediawiki_titles_are_percent_encoded() {
        assert_eq!(encode_query_value("TNT"), "TNT");
        assert_eq!(encode_query_value("Java Edition 1.21"), "Java%20Edition%201.21");
        assert_eq!(encode_query_value("A&B"), "A%26B");
    }

    #[test]
    fn strips_inline_image_and_relative_links() {
        assert_eq!(
            strip_markdown_links("见[文档](https://example.com/a)一节"),
            "见文档一节"
        );
        assert_eq!(
            strip_markdown_links("![架构图](https://example.com/i.png)如下"),
            "架构图如下"
        );
        assert_eq!(
            strip_markdown_links("点[这里](/docs/x)继续"),
            "点这里继续"
        );
    }

    #[test]
    fn keeps_code_spans_verbatim() {
        assert_eq!(
            strip_markdown_links("写法 `[a](b)` 不动，正文 [c](d) 剥离"),
            "写法 `[a](b)` 不动，正文 c 剥离"
        );
        assert_eq!(
            strip_markdown_links("```\n[a](b)\n```\n正文 [c](d)"),
            "```\n[a](b)\n```\n正文 c"
        );
    }

    #[test]
    fn collapses_nested_and_reference_links() {
        assert_eq!(
            strip_markdown_links("[![alt](https://i.png)](https://e.com)"),
            "alt"
        );
        assert_eq!(strip_markdown_links("[文字][ref]"), "文字");
        assert_eq!(
            strip_markdown_links("<https://example.com/x>"),
            "https://example.com/x"
        );
        // Wikipedia-style URL with nested parens.
        assert_eq!(
            strip_markdown_links("[a](https://en.wikipedia.org/wiki/T_(x))!"),
            "a!"
        );
    }

    #[test]
    fn leaves_non_links_alone() {
        assert_eq!(strip_markdown_links("[1, 2, 3]"), "[1, 2, 3]");
        assert_eq!(strip_markdown_links("[^1]"), "[^1]");
        assert_eq!(strip_markdown_links("[a]\n[b]"), "[a]\n[b]");
        assert_eq!(
            strip_markdown_links("a <div> b"),
            "a <div> b"
        );
    }

    #[test]
    fn link_policy_keeps_verbatim_types() {
        let srt = "1\n00:00:00 --> 00:00:01\n[a](b)".to_string();
        assert_eq!(
            apply_link_policy(srt.clone(), "application/x-subrip", false),
            srt
        );
        assert_eq!(
            apply_link_policy("[a](https://e.com)".into(), "text/html", true),
            "[a](https://e.com)"
        );
        assert_eq!(
            apply_link_policy("[a](https://e.com)".into(), "text/html", false),
            "a"
        );
    }

    // ─── Extraction regression suite ───────────────────────────────────────
    //
    // Fixtures under tests/fixtures/pages are real responses captured on
    // 2026-11-04. They pin down "pages a reader would call readable must come
    // back readable": the Steam FAQ is server-rendered with the text in a
    // data-* payload, the Sogou pages are GB2312 with the body outside the
    // generic content containers and a site-wide meta description.

    const SOGOU_CHANGELOG: &[u8] =
        include_bytes!("../tests/fixtures/pages/sogou-changelog.gb2312.html");
    const SOGOU_DOWNLOAD: &[u8] =
        include_bytes!("../tests/fixtures/pages/sogou-download.gb2312.html");
    const STEAM_FAQ: &[u8] = include_bytes!("../tests/fixtures/pages/steam-faq.html");

    fn gb_page(bytes: &[u8]) -> String {
        decode_html(bytes, "text/html; charset=GB2312")
    }

    fn extract(html: &str, domain: &str) -> String {
        extract_readable_content(html, domain)
    }

    /// A meta description must never be returned as the page's text while the
    /// page has a body.
    #[test]
    fn meta_description_must_not_shadow_body_text() {
        let html = r#"<html><head><title>Doc</title>
            <meta name="description" content="Short site blurb that is not the document.">
            </head><body><div id="wrap"><h2>Install steps</h2><ol>
            <li>Download the archive from the release page and unpack it.</li>
            <li>Run the installer and point it at the game directory.</li>
            </ol></div></body></html>"#;
        let content = extract(html, "example.com");
        assert!(
            content.contains("Unpack it") || content.contains("Download the archive"),
            "body text was shadowed by the meta description: {content:?}"
        );
        assert!(!content.contains("Short site blurb"));
    }

    #[test]
    fn api_documentation_keeps_nested_details_without_navigation() {
        let fields = (0..24).map(|i| format!(
            "<details><summary>field_{i}</summary><p>Field {i} is required when creating a version and describes the request payload.</p></details>"
        )).collect::<String>();
        let html = format!(
            "<html><head><title>Create a version</title></head><body>\
             <nav>Navigation should not be included</nav><main><h1>Create a version</h1>\
             <p>Send a request to create a version of the project.</p>{fields}\
             <details><summary>project_id</summary><p>The project identifier must be supplied.</p></details>\
             </main></body></html>"
        );
        let content = extract(&html, "docs.example.com");
        assert!(content.contains("project_id"), "nested API parameter was omitted");
        assert!(content.contains("field_23"), "folded fields were omitted");
        assert!(!content.contains("Navigation should not be included"));
        assert!(judge_extraction(&html, "Create a version", &content).is_ok());
    }

    #[test]
    fn rendered_menu_and_title_do_not_count_as_a_document() {
        let menu = "首页\n\n[我的花园世界\n我的花园世界](/a)\n\n[使命召唤手游\n使命召唤手游](/b)\n\n[心动小镇\n心动小镇](/c)\n\n标题";
        assert!(rendered_navigation_only(menu));
        let long_urls = menu.replace("/a", &format!("/{}", "tracking".repeat(150)));
        assert!(rendered_navigation_only(&long_urls));
        let image_menu = "[![首页](https://cdn.example/icon.jpg)\n首页](/a)\n[![游戏](https://cdn.example/icon.jpg)\n游戏](/b)\n[![社区](https://cdn.example/icon.jpg)\n社区](/c)\n标题";
        assert!(rendered_navigation_only(image_menu));
        let article = format!("{menu}\n\n{}", "这是一段有实质内容的正文，不是导航菜单。".repeat(10));
        assert!(!rendered_navigation_only(&article));
        assert!(!rendered_navigation_only("A short article with no links remains a valid document."));
    }

    #[test]
    fn sogou_changelog_is_fully_extracted() {
        let html = gb_page(SOGOU_CHANGELOG);
        let content = extract(&html, "pinyin.sogou.com");
        assert!(
            content.contains("16.9正式版发布"),
            "changelog body missing, got {} chars: {:?}",
            content.chars().count(),
            content.chars().take(120).collect::<String>()
        );
        assert!(
            content.chars().count() > 15_000,
            "only {} chars extracted from a 25k-char changelog",
            content.chars().count()
        );
    }

    #[test]
    fn sogou_download_page_keeps_the_version_string() {
        let html = gb_page(SOGOU_DOWNLOAD);
        let content = extract(&html, "pinyin.sogou.com");
        assert!(
            content.contains("16.10.0.5858"),
            "version string missing, got {:?}",
            content.chars().take(160).collect::<String>()
        );
    }

    #[test]
    fn steam_faq_keeps_the_answer_body() {
        let html = String::from_utf8_lossy(STEAM_FAQ).to_string();
        let content = extract(&html, "help.steampowered.com");
        assert!(
            content.contains("-allow_third_party_software"),
            "FAQ answer missing, got {:?}",
            content.chars().take(160).collect::<String>()
        );
        assert!(content.contains("What is Trusted mode?"));
    }

    /// 88 CJK characters are 264 bytes: the old byte-based guard skipped every
    /// quality check for them and returned the meta description as content.
    #[test]
    fn quality_gate_rejects_meta_only_content_however_many_bytes() {
        let meta = "搜狗拼音输入法官网下载，荣获多个国内软件大奖的搜狗拼音输入法是一款打字更准、词库更大、速度更快、外观漂亮、用了让您爱不释手的输入法，是您装机输入的好选择。享受输入，从搜狗开始！";
        let html = format!(
            r#"<html><head><meta name="description" content="{meta}"></head>
            <body><div><h2>升级日志</h2><ol><li>2026.10.30 16.10正式版发布</li>
            <li>2026.9.30 16.9正式版发布</li></ol></div></body></html>"#
        );
        assert!(matches!(
            judge_extraction(&html, "升级日志 - 搜狗输入法", meta),
            Err(FetchError::EmptyContent) | Err(FetchError::LowQuality(_, _))
        ));
    }

    /// Nav-only extractions from a big page must be rejected, so the caller
    /// falls back to the reader instead of believing a language menu is a page.
    #[test]
    fn quality_gate_rejects_nav_only_extraction() {
        let body: String = (0..40)
            .map(|i| format!("<p>Paragraph {i} of the real document body, long enough to count as visible text.</p>"))
            .collect();
        let html = format!("<html><head><title>Real page</title></head><body>{body}</body></html>");
        let nav = "简体中文\n繁體中文\n日本語\n한국어\nEnglish";
        assert!(matches!(
            judge_extraction(&html, "Real page", nav),
            Err(FetchError::LowQuality(_, _)) | Err(FetchError::EmptyContent)
        ));
    }

    #[test]
    fn quality_gate_accepts_short_real_pages() {
        let html = "<html><head><title>Example Domain</title></head><body><div><h1>Example Domain</h1><p>This domain is for use in illustrative examples in documents. You may use this domain in literature without prior coordination or asking for permission.</p></div></body></html>";
        let content = extract(html, "example.com");
        assert!(content.contains("illustrative examples"), "got {content:?}");
        assert!(judge_extraction(html, "Example Domain", &content).is_ok());
    }

    #[test]
    fn quality_gate_accepts_an_ordinary_article() {
        let body: String = (0..12)
            .map(|i| format!("<p>Sentence number {i} in a long, ordinary article that a reader expects to receive.</p>"))
            .collect();
        let html = format!("<html><head><title>Article</title></head><body><article>{body}</article></body></html>");
        let content = extract(&html, "example.com");
        assert!(judge_extraction(&html, "Article", &content).is_ok());
    }

    /// A 190 KB app shell that yields a few menu lines is not a document.
    #[test]
    fn quality_gate_rejects_a_shell_that_is_mostly_markup() {
        let filler: String = "<script>void 0;</script>".repeat(4000); // ~88 KB
        let html = format!(
            "<html><head><title>App</title></head><body>{filler}<div id=\"__next\"><a href=\"/a\">首页</a><a href=\"/b\">排行榜</a></div></body></html>"
        );
        let nav = "首页\n排行榜\n今日游戏\n云游戏\nPC 游戏\n社区\n创作者中心\n发现\n直播\n活动中心\n下载客户端\n我的收藏\n历史记录";
        assert!(nav.chars().count() > 40 && nav.chars().count() < 800);
        assert!(html.len() > 60_000);
        assert!(matches!(
            judge_extraction(&html, "App", nav),
            Err(FetchError::LowQuality(_, _))
        ));
    }

    #[test]
    fn anubis_gate_is_recognised_as_a_challenge() {
        assert!(is_challenge_page(
            "<html><body><h1>正在确认你是不是机器人！</h1>\
             <img src=\"/.within.website/x/cmd/anubis/static/img/pensive.webp\"></body></html>"
        ));
        assert!(!is_challenge_page(
            "<html><body><article>Anubis is an Egyptian deity.</article></body></html>"
        ));
    }

    #[test]
    fn sogou_captcha_is_recognised_as_a_challenge() {
        assert!(is_challenge_page(
            "<html><body>此验证码用于确认这些请求是您的正常行为而不是自动程序发出的，需要您协助验证。\
             请依次点击【等,椭,芥,遁】</body></html>"
        ));
    }

    /// A gone page must not be replaced by a stale archive copy, and the archive
    /// itself must never be fetched through the archive path.
    #[test]
    fn archive_fallback_only_for_unreachable_pages() {
        assert!(!should_try_archive(
            "https://example.com/gone",
            &FetchError::HttpStatus(404, "Not Found".into())
        ));
        assert!(!should_try_archive(
            "https://web.archive.org/web/2026/https://example.com/",
            &FetchError::Timeout
        ));
        assert!(should_try_archive(
            "https://help.plantgenie.org/tool_id/genelist/",
            &FetchError::Network("TLS handshake failed".into())
        ));
        assert!(should_try_archive("https://example.com/a", &FetchError::Timeout));
    }

    /// A capture that only says "this redirected" is not a document — follow the
    /// named target instead of returning Internet Archive chrome as the page.
    #[test]
    fn redirect_only_captures_are_not_documents() {
        let capture = "Loading...\n\nhttps://doi.org/10.1016/j.inffus.2023.102201 \\|\n\
            05:53:29 March 11, 2026\n\nGot an HTTP 302 response at crawl time\n\n\
            Redirecting to...\n\nhttps://linkinghub.elsevier.com/retrieve/pii/S1566253523005171\n\nImpatient?";
        assert!(is_useless_capture(capture));
        assert_eq!(
            wayback_redirect_target(capture).as_deref(),
            Some("https://linkinghub.elsevier.com/retrieve/pii/S1566253523005171")
        );

        let real_page = "# GeneList\n\nOverview: the GeneList tool allows the user to search genes.";
        assert!(!is_useless_capture(real_page));
        assert!(wayback_redirect_target(real_page).is_none());
    }
}
