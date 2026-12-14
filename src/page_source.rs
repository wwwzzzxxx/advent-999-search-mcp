use super::{huggingface, pdf, Config, FetchError, FetchResult};
use url::Url;

pub(super) fn terminal_error(e: &FetchError) -> bool {
    matches!(
        e,
        FetchError::InvalidUrl(_)
            | FetchError::Config(_)
            | FetchError::HttpStatus(401 | 404 | 410 | 451, _)
    ) || matches!(e,FetchError::HttpStatus(403,msg) if msg.contains("Hugging Face") || msg == "Authentication required")
}

pub(super) fn pdf_url(s: &str) -> bool {
    Url::parse(s).is_ok_and(|u| {
        u.path().to_ascii_lowercase().ends_with(".pdf")
            || (u.host_str() == Some("arxiv.org") && u.path().starts_with("/pdf/"))
    })
}

fn alternate(base: &Url, html: &str) -> Option<Url> {
    let doc = scraper::Html::parse_document(html);
    let selector = scraper::Selector::parse("head link[rel][type][href]").ok()?;
    for link in doc.select(&selector) {
        let v = link.value();
        if !v
            .attr("rel")?
            .split_whitespace()
            .any(|s| s.eq_ignore_ascii_case("alternate"))
            || !v
                .attr("type")?
                .split(';')
                .next()?
                .trim()
                .eq_ignore_ascii_case("text/markdown")
        {
            continue;
        }
        let Ok(mut target) = base.join(v.attr("href")?) else {
            continue;
        };
        target.set_fragment(None);
        if matches!(target.scheme(), "http" | "https")
            && target.origin() == base.origin()
            && target.username().is_empty()
            && target.password().is_none()
            && target != *base
        {
            return Some(target);
        }
    }
    None
}

async fn markdown(base: &Url, html: &str, config: &Config) -> Option<(String, &'static str)> {
    let (target, via) = if huggingface::hub(base) && base.path().starts_with("/blog/") {
        (
            Url::parse(&huggingface::blog_source(html)?).ok()?,
            "hf-blog",
        )
    } else {
        (alternate(base, html)?, "alternate-markdown")
    };
    // Do not send session cookies or credentials to a link discovered in HTML.
    let mut client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10));
    if config.should_bypass_proxy(target.host_str()?) {
        client = client.no_proxy();
    } else if let Some(p) = &config.proxy_url {
        client = client.proxy(reqwest::Proxy::all(p).ok()?);
    }
    let mut r = client
        .build()
        .ok()?
        .get(target)
        .header("Accept", "text/markdown, text/plain")
        .send()
        .await
        .ok()?;
    let mime = r
        .headers()
        .get("content-type")?
        .to_str()
        .ok()?
        .split(';')
        .next()?
        .trim()
        .to_lowercase();
    if r.status() != 200
        || !matches!(
            mime.as_str(),
            "text/markdown" | "text/plain" | "text/x-markdown"
        )
    {
        return None;
    }
    let mut out = Vec::new();
    while let Some(chunk) = r.chunk().await.ok()? {
        if out.len() + chunk.len() > 8 * 1024 * 1024 {
            return None;
        }
        out.extend_from_slice(&chunk);
    }
    let text = String::from_utf8(out).ok()?;
    let start = text
        .trim_start()
        .chars()
        .take(128)
        .collect::<String>()
        .to_lowercase();
    if start.is_empty()
        || start.starts_with("<html")
        || start.starts_with("<!doctype")
        || text.contains('\0')
    {
        return None;
    }
    Some((text, via))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn process_body(
    url: &str,
    domain: &str,
    site: &str,
    status: u16,
    ty: &str,
    bytes: Vec<u8>,
    via: &str,
    config: &Config,
) -> Result<FetchResult, FetchError> {
    if status == 200 {
        if super::is_pdf_response("", &bytes) {
            if !bytes[bytes.len().saturating_sub(4096)..]
                .windows(5)
                .any(|b| b == b"%%EOF")
            {
                return Err(FetchError::PdfDetected("incomplete PDF download".into()));
            }
            return pdf::local(url, site, bytes).await;
        }
        if ty
            .split(';')
            .next()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/octet-stream"))
        {
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| FetchError::Config("Unsupported binary download".into()))?;
            if text.contains(|c: char| c.is_control() && !c.is_whitespace()) {
                return Err(FetchError::Config("Unsupported binary download".into()));
            }
            // CDNs sometimes serve source files with a generic binary MIME type.
            // Keep code verbatim and still subject mislabeled HTML to normal checks.
            if !text.trim().is_empty()
                && !text
                    .trim_start_matches(['\u{feff}', ' ', '\n', '\t', '\r'])
                    .starts_with('<')
                && Url::parse(url).is_ok_and(|u| {
                    u.path().rsplit_once('.').is_some_and(|(_, ext)| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "py" | "rs"
                                | "go"
                                | "js"
                                | "ts"
                                | "java"
                                | "c"
                                | "cpp"
                                | "h"
                                | "sh"
                                | "toml"
                                | "yaml"
                                | "yml"
                                | "txt"
                                | "md"
                                | "csv"
                        )
                    })
                })
            {
                return super::finish_response(
                    url,
                    domain,
                    site,
                    status,
                    "text/plain; charset=utf-8",
                    &bytes,
                    via,
                );
            }
        }
        if ty.to_ascii_lowercase().contains("text/html") {
            if let Ok(base) = Url::parse(url) {
                let html = String::from_utf8_lossy(&bytes);
                if (html
                    .as_bytes()
                    .windows(8)
                    .any(|s| s.eq_ignore_ascii_case(b"markdown"))
                    || domain == "huggingface.co")
                    && !super::is_challenge_page(&html)
                {
                    if let Some((content, source)) = markdown(&base, &html, config).await {
                        // Some sites advertise a short leaderboard/summary instead of
                        // the full article. Keep a substantially richer, validated HTML body.
                        if source == "alternate-markdown" {
                            if let Ok(full) =
                                super::finish_response(url, domain, site, status, ty, &bytes, via)
                            {
                                if prefer_html(&full.content, &content) {
                                    return Ok(full);
                                }
                            }
                        }
                        return Ok(FetchResult {
                            url: url.into(),
                            title: super::extract_title(&html),
                            content,
                            site_name: site.into(),
                            status_code: 200,
                            content_type: "text/markdown".into(),
                            via: source.into(),
                            pdf: None,
                        });
                    }
                }
            }
        }
    }
    super::finish_response(url, domain, site, status, ty, &bytes, via)
}

#[test]
fn safe_alternates() {
    let u = Url::parse("https://test.example/doc/guide").unwrap();
    let link = |href: &str| {
        alternate(
            &u,
            &format!(r#"<link rel="alternate" type="text/markdown" href="{href}">"#),
        )
    };
    assert_eq!(link("guide.md").unwrap().path(), "/doc/guide.md");
    for href in [
        "//evil.example/foo.md",
        "http://test.example/doc/guide.md",
        "guide",
        "javascript:alert(1)",
    ] {
        assert!(link(href).is_none())
    }
    assert!(terminal_error(&FetchError::HttpStatus(401, String::new())));
    assert!(!terminal_error(&FetchError::HttpStatus(
        403,
        "Forbidden".into()
    )));
}

fn prefer_html(html_body: &str, markdown: &str) -> bool {
    let length = |s: &str| {
        super::strip_markdown_links(s)
            .chars()
            .filter(|c| !c.is_whitespace())
            .count()
    };
    let full = length(html_body);
    full > 800 && full > 2 * length(markdown)
}

#[test]
fn markdown_summary_does_not_replace_a_document() {
    assert!(prefer_html(&"details ".repeat(300), "## Short summary"));
    assert!(!prefer_html("Loading...", "# Document"));
    assert!(!prefer_html(
        &"details ".repeat(300),
        &"details ".repeat(240)
    ));
}
