use scraper::{Html, Selector};
pub fn extract(doc: &Html) -> Option<(String, String)> {
    for selector in [
        "#document-text .markdown-body",
        "#document-text",
        "#mark.idpContent",
        ".cmsPageContent",
        ".blog-content",
        "article",
        ".article-content",
        "main",
    ] {
        let s = Selector::parse(selector).ok()?;
        if let Some(el) = doc.select(&s).next() {
            let body = super::element_to_markdown(&el);
            if !body.trim().is_empty() {
                return Some((body, el.html()));
            }
        }
    }
    None
}

#[test]
fn excludes_navigation() {
    let doc = Html::parse_document(
        r#"<nav>skip</nav><div id="document-text"><div class="markdown-body"><h2>Guide</h2><table><tr><td>支持</td></tr></table></div></div><div>feedback</div>"#,
    );
    let (s, _) = extract(&doc).unwrap();
    assert!(s.contains("支持") && s.contains("Guide") && !s.contains("feedback"));
}
