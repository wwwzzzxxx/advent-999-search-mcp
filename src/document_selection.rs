//! Generic safeguards for selecting a complete document rather than a card,
//! nav template, or stale loading state.
use super::{element_to_markdown, html_blocks, judge_extraction, NON_CONTENT_TAGS, SKIP_TAGS};
use scraper::{ElementRef, Html, Selector};

// Do not treat instructions or decorative text outside the rendered page
// as document content. Apply the same rule to selection, length and output.
pub(super) fn hidden(e: &scraper::node::Element) -> bool {
    if e.attr("hidden").is_some()
        || e.attr("aria-hidden")
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("true"))
    {
        return true;
    }
    let Some(style) = e.attr("style") else {
        return false;
    };
    style
        .split(';')
        .filter_map(|s| s.split_once(':'))
        .any(|(k, v)| {
            let k = k.trim();
            let v = v.split('!').next().unwrap_or("").trim();
            (k.eq_ignore_ascii_case("display") && v.eq_ignore_ascii_case("none"))
                || (k.eq_ignore_ascii_case("visibility") && v.eq_ignore_ascii_case("hidden"))
        })
}

pub(super) fn excluded(el: ElementRef<'_>) -> bool {
    let e = el.value();
    SKIP_TAGS.contains(&e.name())
        || NON_CONTENT_TAGS.contains(&e.name())
        || hidden(e)
        || html_blocks::sidebar(el)
}
pub(super) fn visible(el: ElementRef<'_>) -> bool {
    !excluded(el) && !el.ancestors().filter_map(ElementRef::wrap).any(excluded)
}

pub(super) fn loading(text: &str) -> bool {
    let s = text.trim();
    if s.len() > 6000 {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    (s.chars().count() < 160 && lower.starts_with("loading ") && lower.contains("please wait"))
        || (s.matches("读取中").count() >= 2 && (s.contains("正在读取") || s.contains("正在核对")))
}

/// Responsive layouts sometimes render two identical copies of an article.
/// Only collapse exact, complete copies separated by a paragraph break.
pub(super) fn article_once(text: &str) -> &str {
    let half = text.len() / 2;
    if half > 600
        && text.as_bytes().get(half - 1..half + 1) == Some(b"\n\n")
        && text[..half - 1] == text[half + 1..]
    {
        &text[..half - 1]
    } else {
        text
    }
}

// Require multiple distinct descriptions in the main region, not just
// navigation labels. A release index can be short even on a script-heavy site.
pub(super) fn short_index(doc: &Html, text: &str) -> bool {
    let sel = Selector::parse("main p, [role=main] p").unwrap();
    let mut items = std::collections::HashSet::new();
    for p in doc.select(&sel).filter(|p| visible(*p)) {
        let value = p.text().collect::<String>();
        let description = value.trim();
        if description.chars().count() >= 30 && text.contains(description) {
            items.insert(description.to_owned());
            if items.len() >= 3 {
                return true;
            }
        }
    }
    false
}

pub(super) fn missing_title(title: &str) -> bool {
    matches!(
        title.trim().to_ascii_lowercase().as_str(),
        "project not found" | "page not found" | "404 - page not found" | "404 not found"
    )
}

// Background analytics or a comment form can reference a challenge script on a normal page.
pub(super) fn published_page(html: &str) -> bool {
    let doc = Html::parse_document(html);
    let select = |s| Selector::parse(s).unwrap();
    if !doc.select(&select("h1,h2")).any(visible)
        || super::visible_text_chars(&doc.root_element()) < 400
    {
        return false;
    }
    let prose = doc
        .select(&select("p"))
        .filter(|p| visible(*p) && p.text().collect::<String>().trim().chars().count() >= 24)
        .take(3)
        .count();
    prose == 3
        || (doc
            .select(&select("h2"))
            .filter(|e| visible(*e))
            .take(3)
            .count()
            == 3
            && doc
                .select(&select("li a"))
                .filter(|e| {
                    visible(*e) && e.text().collect::<String>().trim().chars().count() >= 10
                })
                .take(5)
                .count()
                == 5)
}

fn compact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

// React can stream real article markup in a separate fragment. Accept only
// a segment explicitly wired to a template in main, at most one nested slot.
// Do not execute inline scripts or treat arbitrary hidden text as visible.
fn streamed_article(doc: &Html) -> Option<ElementRef<'_>> {
    let sel = |s| Selector::parse(s).unwrap();
    let scripts = doc
        .select(&sel("script"))
        .flat_map(|s| s.text())
        .filter(|s| s.contains("$RC(") || s.contains("$RS("))
        .collect::<Vec<_>>();
    if scripts.is_empty() {
        return None;
    }
    let linked = |call: &str| scripts.iter().any(|s| s.contains(call));
    let blocks = doc
        .select(&sel("div[hidden][id^='S:']"))
        .take(32)
        .collect::<Vec<_>>();
    fn article(e: ElementRef<'_>) -> Option<ElementRef<'_>> {
        e.select(&Selector::parse("article").unwrap()).find(|a| {
            !excluded(*a)
                && !a
                    .ancestors()
                    .filter_map(ElementRef::wrap)
                    .take_while(|p| p.id() != e.id())
                    .any(excluded)
        })
    }
    for slot in doc.select(&sel("main template[id^='B:']")).take(8) {
        let b = slot.value().id()?;
        for &block in &blocks {
            let id = block.value().id()?;
            if !linked(&format!(r#"$RC("{b}","{id}")"#)) {
                continue;
            }
            if let Some(a) = article(block) {
                return Some(a);
            }
            for inner in block.select(&sel("template[id^='P:']")).take(8) {
                let p = inner.value().id()?;
                for &part in &blocks {
                    let s = part.value().id()?;
                    if linked(&format!(r#"$RS("{s}","{p}")"#)) {
                        if let Some(a) = article(part) {
                            return Some(a);
                        }
                    }
                }
            }
        }
    }
    None
}

fn dated_index(doc: &Html, title: &str) -> Option<String> {
    let sel = |s| Selector::parse(s).unwrap();
    for list in doc.select(&sel("ul,ol")).filter(|e| visible(*e)) {
        let entries = list
            .child_elements()
            .filter(|e| {
                e.value().name() == "li"
                    && visible(*e)
                    && e.select(&sel("a[href]")).any(|a| {
                        visible(a) && a.text().collect::<String>().trim().chars().count() >= 10
                    })
                    && e.select(&sel("time,span")).any(|d| {
                        d.text()
                            .collect::<String>()
                            .trim()
                            .get(..4)
                            .and_then(|y| y.parse::<u16>().ok())
                            .is_some_and(|y| (1900..=2100).contains(&y))
                    })
            })
            .take(5)
            .count();
        if entries < 5 {
            continue;
        }
        for el in list.ancestors().filter_map(ElementRef::wrap).take(4) {
            if !el.select(&sel("h1,h2")).any(visible) {
                continue;
            }
            let text = element_to_markdown(&el);
            if text.chars().count() >= 300 && judge_extraction(&el.html(), title, &text).is_ok() {
                return Some(text);
            }
        }
    }
    None
}

// A short social post is often surrounded by much larger sign-in and reply
// panels. Require the published summary to occur in the visible first article.
// The actual text returned always comes from the DOM, never from metadata.
pub(super) fn short_post(html: &str, title: &str) -> Option<(String, String)> {
    if !html.contains("og:description") || !html.contains("<article") || title.is_empty() {
        return None;
    }
    let doc = Html::parse_document(html);
    let sel = |s| Selector::parse(s).unwrap();
    doc.select(&sel("meta[property='og:type'][content='article']"))
        .next()?;
    let summary = doc
        .select(&sel("meta[property='og:description']"))
        .next()?
        .value()
        .attr("content")?;
    let prefix = compact(summary).chars().take(55).collect::<String>();
    if prefix.chars().count() < 18 || !compact(title).contains(&prefix) {
        return None;
    }
    let first = doc
        .select(&sel("main article, [role=main] article"))
        .find(|e| visible(*e))
        .or_else(|| streamed_article(&doc))?;
    if first.select(&sel("h1")).next().is_some()
        || first.value().attr("aria-hidden") == Some("true")
    {
        return None;
    }
    let text = element_to_markdown(&first);
    if text.chars().count() > 1400
        || !compact(&super::strip_markdown_links(&text)).contains(&prefix)
    {
        return None;
    }
    let fragment = first.html();
    judge_extraction(&fragment, title, &text).ok()?;
    Some((text, fragment))
}

pub(super) fn short_document(doc: &Html, title: &str, text: &str) -> bool {
    if short_index(doc, text) {
        return true;
    }
    let sel = |s| Selector::parse(s).unwrap();
    let plain = compact(&super::strip_markdown_links(text));
    for main in doc.select(&sel("main,[role=main]")).filter(|e| visible(*e)) {
        if !main.select(&sel("h1")).filter(|e| visible(*e)).any(|e| {
            let name = compact(&e.text().collect::<String>());
            name.chars().count() >= 6 && compact(title).contains(&name) && plain.contains(&name)
        }) {
            continue;
        }
        let headings = main
            .select(&sel("h2,h3"))
            .filter(|h| visible(*h))
            .collect::<Vec<_>>();
        if headings.is_empty() {
            continue;
        }
        let paragraphs = main
            .select(&sel("p"))
            .filter(|e| visible(*e))
            .map(|e| compact(&e.text().collect::<String>()))
            .filter(|s| s.chars().count() >= 30 && plain.contains(s))
            .collect::<std::collections::HashSet<_>>();
        if paragraphs.len() >= 2 && paragraphs.iter().any(|s| s.chars().count() >= 75) {
            return true;
        }
        // Compact profile pages can have named sections with zero public entries.
        let mut fields = std::collections::HashSet::new();
        for h in headings {
            let key = compact(&h.text().collect::<String>());
            if key.len() < 3 || !plain.contains(&key) {
                continue;
            }
            let Some(value) = h.next_siblings().find_map(ElementRef::wrap) else {
                continue;
            };
            if !visible(value)
                || !matches!(value.value().name(), "div" | "span" | "p")
                || value.select(&sel("a,button")).next().is_some()
            {
                continue;
            }
            let v = compact(&value.text().collect::<String>());
            if (4..=120).contains(&v.chars().count()) && plain.contains(&v) {
                fields.insert(key);
            }
        }
        if fields.len() >= 3 {
            return true;
        }
    }
    false
}

// Older sites put a compact block of prose beside a large list of contributors.
// Recover only a common parent with several substantial, independent sentences.
fn paragraph_group(doc: &Html, title: &str, partial: &str) -> Option<String> {
    let mut parents = std::collections::HashSet::new();
    let mut best = None;
    for p in doc
        .select(&Selector::parse("p").unwrap())
        .filter(|p| visible(*p))
    {
        let Some(el) = p.parent().and_then(ElementRef::wrap) else {
            continue;
        };
        if !matches!(el.value().name(), "section" | "div" | "li" | "article")
            || !parents.insert(el.id())
        {
            continue;
        }
        let prose = el
            .child_elements()
            .filter(|e| e.value().name() == "p" && !excluded(*e))
            .map(|p| p.text().collect::<String>())
            .filter(|s| {
                s.trim().chars().count() >= 15 && s.contains(['。', '！', '？', '.', '?', '!'])
            })
            .collect::<std::collections::HashSet<_>>();
        if prose.len() < 4 || prose.iter().map(|s| s.chars().count()).sum::<usize>() < 100 {
            continue;
        }
        let full = element_to_markdown(&el);
        if full.chars().count() <= partial.chars().count() * 2
            || full.len() <= best.as_ref().map_or(0, String::len)
        {
            continue;
        }
        if judge_extraction(&el.html(), title, &full).is_ok() {
            best = Some(full);
        }
    }
    best
}

// Called only after the normal extractor failed the quality gate. Some
// pages put the article in siblings of a teaser selected by a broad class.
pub(super) fn recover(html: &str, title: &str, partial: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    // A specialized extractor may only find the site-wide summary on an
    // unfamiliar layout. Retry the generic DOM parser before giving up.
    if !partial.trim().is_empty()
        && doc
            .select(
                &Selector::parse("meta[name=description], meta[property='og:description']")
                    .unwrap(),
            )
            .any(|el| {
                el.value()
                    .attr("content")
                    .is_some_and(|s| s.trim() == partial.trim())
            })
    {
        let generic = super::extract_general_content(&doc);
        if generic.trim() != partial.trim() && judge_extraction(html, title, &generic).is_ok() {
            return Some(generic);
        }
    }
    let paragraph = Selector::parse("p").unwrap();
    let heading = Selector::parse("h1,h2").unwrap();
    for selector in ["main, [role=main]", "body"] {
        let sel = Selector::parse(selector).unwrap();
        for el in doc.select(&sel).filter(|e| visible(*e)) {
            if !el.select(&heading).any(visible) {
                continue;
            }
            let prose = el
                .select(&paragraph)
                .filter(|p| {
                    visible(*p) && p.text().map(|x| x.trim().chars().count()).sum::<usize>() >= 40
                })
                .take(4)
                .count();
            if prose < 4 {
                continue;
            }
            let full = element_to_markdown(&el);
            if full.chars().count() <= partial.chars().count() * 2 {
                continue;
            }
            if judge_extraction(html, title, &full).is_ok() {
                return Some(full);
            }
        }
    }
    paragraph_group(&doc, title, partial).or_else(|| dated_index(&doc, title))
}

pub(super) fn has_data_table(doc: &Html) -> bool {
    let table = Selector::parse("table").unwrap();
    let row = Selector::parse("tr").unwrap();
    doc.select(&table).filter(|e| visible(*e)).any(|el| {
        el.select(&row)
            .filter(|tr| {
                tr.child_elements()
                    .filter(|cell| matches!(cell.value().name(), "td" | "th"))
                    .take(2)
                    .count()
                    == 2
            })
            .take(4)
            .count()
            == 4
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::{apply_link_policy, extract_general_content, finish_response};

    #[test]
    fn primary_heading_beats_long_cards_and_templates() {
        let cards = "<article><p>Package</p><p>Price</p><p>More</p></article>".repeat(4);
        let page = format!(
            r#"<template><main>{}</main></template>
            <main><header><h1>Compare plans</h1></header>{cards}
            <section>Terms and conditions</section></main>"#,
            "hidden-menu".repeat(100)
        );
        let text = extract_general_content(&Html::parse_document(&page));
        assert!(text.contains("Compare plans") && text.contains("Terms and conditions"));
        assert!(!text.contains("hidden-menu"));
        assert_eq!(text.matches("Package").count(), 4);
    }

    #[test]
    fn rejects_loading_but_keeps_real_articles() {
        assert!(loading("Loading the InterPro website, please wait."));
        assert!(loading("读取中\n读取中\n正在核对时间"));
        assert!(!loading(
            "## How to build a loading indicator\nPlease wait."
        ));
        assert!(!loading("A post about 读取中"));
    }

    #[test]
    fn index_gate_requires_three_distinct_visible_descriptions() {
        let mut page = String::from("<main>");
        let sentence = "An entry with enough text to provide a useful description.";
        page.push_str(&format!("<p>{sentence}</p>").repeat(4));
        let copy="<p>Another description of the contents of an article.</p><p>A third article with a meaningful description of its contents.</p>";
        let hidden = Html::parse_document(&format!("{page}<nav>{copy}</nav></main>"));
        assert!(!short_index(&hidden, &format!("{page}{copy}")));
        let actual = Html::parse_document(&format!("{page}{copy}</main>"));
        assert!(short_index(&actual, &format!("{page}{copy}")));
        assert!(!short_index(&actual, sentence));
    }

    #[test]
    fn fallback_preserves_prose_omitted_by_teaser() {
        let paragraphs=(1..=18).map(|i|format!("<p>Body section {i} has additional facts that do not occur in the summary.</p>")).collect::<String>();
        let html = format!(
            "<body><h1>Research notes</h1><div class='content'>{}</div>{paragraphs}</body>",
            "Teaser ".repeat(18)
        );
        let page = finish_response(
            "https://example.org/",
            "example.org",
            "",
            200,
            "text/html",
            html.as_bytes(),
            "direct",
        )
        .unwrap();
        assert!(page.content.contains("Body section 18"));
        assert!(recover("<body><h1>No prose</h1></body>", "No prose", "").is_none());
    }

    #[test]
    fn collapse_only_identical_article_copies() {
        let text = "一段正文以及一个摘要。\n".repeat(48);
        let two = format!("{text}\n\n{text}");
        assert_eq!(article_once(&two), text);
        let other = format!("{two}!");
        assert_eq!(article_once(&other), other);
        assert_eq!(article_once("A\n\nA"), "A\n\nA");
    }

    #[test]
    fn filter_decorative_icons_but_keep_labels_and_verbatim_code() {
        let source="<body><ul><li><i></i><p>Visible label</p></li></ul><a href='/target'><img src='/icon'></a><img alt='diagram' src='/a.png'><pre>![](/code.png)</pre></body>";
        let doc = Html::parse_document(source);
        let raw = element_to_markdown(&doc.root_element());
        let plain = apply_link_policy(raw.clone(), "text/html", false);
        assert!(
            plain.contains("- Visible label") && !plain.contains("**") && plain.contains("diagram"),
            "{plain}"
        );
        assert!(
            !plain.contains("/icon") && !plain.contains("/target") && plain.contains("/code.png"),
            "{plain}"
        );
        assert_eq!(apply_link_policy(raw.clone(), "text/html", true), raw);
    }
}

#[test]
fn dashboard_without_h1_keeps_data_rows() {
    let rows = "<tr><td>Model</td><td>Score</td></tr>".repeat(14);
    let doc = Html::parse_document(&format!(
        "<h2>Leaderboard</h2><p>The current rankings are shown below.</p><table>{rows}</table>"
    ));
    assert!(super::extract_general_content(&doc).contains("| Model | Score |"));
    let hidden = Html::parse_document(&format!("<template><table>{rows}</table></template>"));
    assert!(!has_data_table(&hidden));
}

#[test]
fn layout_with_sidebar_is_not_itself_navigation() {
    let doc = Html::parse_document(
        r#"<main><div class="layout sidebar"><h1>Project</h1><div class="panel__sidebar">Related links</div><div class="markdown-body"><p>Primary document</p></div></div></main>"#,
    );
    let text = element_to_markdown(&doc.root_element());
    assert!(
        text.contains("Primary document") && !text.contains("Related links"),
        "{text}"
    );
}

#[cfg(test)]
mod verified_cases {
    use super::*;
    use crate::fetch::{finish_response, is_challenge_page, FetchError};

    #[test]
    fn script_widget_is_not_a_block_when_the_article_is_present() {
        let widget = r#"<script src="/challenge-platform/scripts/jsd/main.js"></script>"#;
        let body=format!("<article><h1>Sample report</h1>{}</article>",
            "<p>Reports provide real article content, including the results of repeated measurements.</p>".repeat(7));
        assert!(!is_challenge_page(&format!("{widget}{body}")));
        assert!(is_challenge_page(&format!(
            "{widget}<div hidden>{body}</div>"
        )));
        assert!(is_challenge_page(&format!(
            "<title>Just a moment...</title>{body}"
        )));
    }

    #[test]
    fn reject_a_missing_page_even_when_the_js_shell_is_large() {
        let html = format!(
            "<title>Project not found</title><div id='app'></div><script>{}</script>",
            "x".repeat(80000)
        );
        let err = finish_response(
            "https://example.org/a",
            "example.org",
            "",
            200,
            "text/html",
            html.as_bytes(),
            "direct",
        )
        .err()
        .unwrap();
        assert!(matches!(err, FetchError::HttpStatus(404, _)));
    }

    #[test]
    fn structured_short_post_requires_matching_body_and_wired_stream() {
        let summary = "This short public note was posted before noon today.";
        let html = format!(
            r#"<meta property="og:type" content="article"><meta property="og:description" content="{summary}">
            <main><template id="B:0"></template></main>
            <div hidden id="S:0"><template id="P:1"></template></div>
            <div hidden id="S:1"><article><div>Author</div><div>{summary}</div></article></div>
            <script>$RS("S:1","P:1");$RC("B:0","S:0")</script>"#
        );
        assert!(short_post(&html, summary).unwrap().0.contains(summary));
        assert!(short_post(&html.replace("$RS(", "unrelated("), summary).is_none());
        assert!(short_post(&html.replace(&format!(">{summary}<"), ">Sign in<"), summary).is_none());
        assert!(short_post(&html, "Unrelated page").is_none());
    }

    #[test]
    fn compact_fields_require_non_linked_values() {
        let fields = (0..4)
            .map(|n| format!("<h3>Inventory {n}</h3><div>Empty</div>"))
            .collect::<String>();
        let page = format!("<main><h1>Example profile</h1>{fields}</main>");
        let doc = Html::parse_document(&page);
        let text = element_to_markdown(&doc.root_element());
        assert!(short_document(&doc, "Example profile", &text));
        let menu = Html::parse_document(&page.replace("Empty", "<a href='/'>Empty</a>"));
        assert!(!short_document(&menu, "Example profile", &text));
    }

    #[test]
    fn recover_unlabelled_group_but_not_hidden_content() {
        let ps = (0..7)
            .map(|n| format!("<p>独立段落 {n} 包含详细的运行条件、用途和版本说明。</p>"))
            .collect::<String>();
        let html = format!("<ul><li>{ps}</li></ul>");
        assert!(recover(&html, "Overview", "tiny")
            .unwrap()
            .contains("独立段落 6"));
        assert!(recover(&format!("<aside>{html}</aside>"), "Overview", "tiny").is_none());
    }

    #[test]
    fn retry_dom_if_specialized_reader_only_got_the_meta_description() {
        let content =
            "A useful article with enough sentences to stand alone as a document. ".repeat(8);
        let html =
            format!(r#"<meta name="description" content="Website slogan"><main>{content}</main>"#);
        assert!(recover(&html, "Results", "Website slogan")
            .unwrap()
            .contains("useful article"));
        assert!(recover(
            "<meta name='description' content='Website slogan'>",
            "Results",
            "Website slogan"
        )
        .is_none());
    }

    #[test]
    fn dated_posts_require_real_links_and_dates() {
        let items=(0..8).map(|i|format!("<li><span>2026-10-0{i}</span><a href='/a{i}'>Issue {i} about database reliability</a></li>")).collect::<String>();
        let html = format!("<section><h2>Latest</h2><ul>{items}</ul></section>");
        assert!(dated_index(&Html::parse_document(&html), "Updates")
            .unwrap()
            .contains("Issue 7"));
        assert!(dated_index(
            &Html::parse_document(&html.replace("2026", "Menu")),
            "Updates"
        )
        .is_none());
    }
}
