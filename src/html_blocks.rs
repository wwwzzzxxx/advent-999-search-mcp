//! Structure-sensitive HTML blocks shared by all hosts.
use super::{element_to_markdown, tag_in_list, SKIP_TAGS};
use scraper::{ElementRef, Node, Selector};
/// Some custom elements take Markdown source in a non-displayed child
/// textarea. Read the input of the renderer, never arbitrary hidden fields.
pub(super) fn markdown_source(el: ElementRef<'_>) -> Option<String> {
    let name = el.value().name();
    if name != "markdown-renderer" && !name.ends_with("-markdown-renderer") {
        return None;
    }
    let child = el
        .child_elements()
        .find(|c| c.value().name() == "textarea")?;
    if child.value().attr("name").is_some()
        || child.value().attr("aria-hidden").is_some()
        || child.value().attr("hidden").is_some()
    {
        return None;
    }
    let text = child.text().collect::<String>();
    (!text.trim().is_empty()).then(|| text.trim().to_owned())
}

fn raw_code(node: ego_tree::NodeRef<'_, Node>, out: &mut String) {
    match node.value() {
        Node::Text(t) => out.push_str(&t.text),
        Node::Element(e) => {
            let tag = e.name.local.as_ref();
            if tag_in_list(tag, SKIP_TAGS)
                || tag == "button"
                || super::document_selection::hidden(e)
            {
                return;
            }
            if tag == "br" {
                out.push('\n');
                return;
            }
            let line = tag == "div" || (tag == "span" && e.classes().any(|x| x == "line"));
            if line && !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            for child in node.children() {
                raw_code(child, out);
            }
        }
        _ => {}
    }
}
pub(super) fn pre(el: ElementRef<'_>, out: &mut String) {
    let mut text = String::new();
    raw_code(*el, &mut text);
    if text.trim().is_empty() {
        return;
    }
    let text = text.trim_matches(['\r', '\n']);
    let language = std::iter::once(el)
        .chain(el.child_elements())
        .flat_map(|e| e.value().classes())
        .filter_map(|c| {
            c.strip_prefix("language-")
                .or_else(|| c.strip_prefix("lang-"))
        })
        .find(|s| {
            s.len() < 32
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+#_-".contains(&b))
        })
        .unwrap_or("");
    let ticks = text.split(|c| c != '\x60').map(str::len).max().unwrap_or(0);
    let fence = "\x60".repeat(3.max(ticks + 1));
    out.push_str(&format!("\n{fence}{language}\n{text}\n{fence}\n"));
}
pub(super) fn math(el: ElementRef<'_>, out: &mut String) {
    let latex = el
        .value()
        .attr("alttext")
        .or_else(|| {
            el.select(&Selector::parse("annotation[encoding='application/x-tex']").unwrap())
                .next()?
                .text()
                .next()
        })
        .or_else(|| el.value().attr("aria-label"));
    let Some(t) = latex.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    if el.value().attr("display") == Some("block") {
        out.push_str(&format!("\n$$\n{t}\n$$\n"));
    } else {
        out.push_str(&format!("\u{24}{t}\u{24}"));
    }
}

fn span(el: ElementRef<'_>, key: &str) -> usize {
    el.value()
        .attr(key)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 64)
}
pub(super) fn table(el: ElementRef<'_>, out: &mut String) {
    let mut rows = Vec::new();
    let mut pending: Vec<usize> = Vec::new();
    let mut width = 0;
    for part in el
        .child_elements()
        .filter(|p| !super::document_selection::hidden(p.value()))
    {
        match part.value().name() {
            "caption" => {
                out.push_str(&element_to_markdown(&part));
                out.push('\n');
                continue;
            }
            "thead" | "tbody" | "tfoot" => {}
            _ => continue,
        }
        for tr in part
            .child_elements()
            .filter(|c| c.value().name() == "tr" && !super::document_selection::hidden(c.value()))
        {
            let mut row = Vec::new();
            for cell in tr.child_elements().filter(|c| {
                matches!(c.value().name(), "td" | "th")
                    && !super::document_selection::hidden(c.value())
            }) {
                while pending.get(row.len()).is_some_and(|n| *n > 0) {
                    row.push(String::new());
                }
                let end = row.len() + span(cell, "colspan");
                if end > 256 {
                    for child in el.children() {
                        super::append_node_markdown(&child, out);
                    }
                    return;
                }
                if pending.len() < end {
                    pending.resize(end, 0);
                }
                pending[row.len()..end].fill(span(cell, "rowspan"));
                row.push(element_to_markdown(&cell));
                row.resize(end, String::new());
            }
            for n in &mut pending {
                *n = n.saturating_sub(1);
            }
            width = width.max(row.len());
            if !row.is_empty() {
                rows.push(row);
            }
        }
    }
    // Layout tables often hold whole articles, code samples or nested tables.
    if width < 2
        || rows.iter().flatten().any(|v| {
            v.contains("\x60\x60\x60")
                || v.contains("\n| ---")
                || v.contains("$$\n")
                || v.lines().any(|l| l.starts_with("# "))
        })
    {
        for v in rows.into_iter().flatten().filter(|v| !v.is_empty()) {
            out.push_str(&v);
            out.push('\n');
        }
        return;
    }
    rows.retain(|r| r.iter().any(|c| !c.is_empty()));
    if rows.is_empty() {
        return;
    }
    out.push('\n');
    for (idx, row) in rows.iter().enumerate() {
        out.push('|');
        for col in 0..width {
            out.push(' ');
            if let Some(text) = row.get(col) {
                let flat = text
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("<br>");
                out.push_str(&flat.replace('|', "\\|"));
            }
            out.push_str(" |");
        }
        out.push('\n');
        if idx == 0 {
            out.push('|');
            out.push_str(&" --- |".repeat(width));
            out.push('\n');
        }
    }
    out.push('\n');
}

pub(super) fn sidebar(el: ElementRef<'_>) -> bool {
    let e = el.value();
    if e.attr("role") == Some("navigation") {
        return true;
    }
    let marker = e.classes().any(|c| {
        c == "sidebar" || c.ends_with("__sidebar") || c.ends_with("/sidebar") || c == "docs-sidebar"
    });
    if !marker {
        return false;
    }
    // A layout wrapper can carry a sidebar modifier while containing
    // both the navigation and the primary document.
    let title = Selector::parse("h1").unwrap();
    let body =
        Selector::parse("article, main, [role=main], .markdown-body, [itemprop=articleBody]")
            .unwrap();
    !(el.select(&title).next().is_some() && el.select(&body).next().is_some())
}

/// Short articles can have a large application shell. Require two distinct
/// prose paragraphs, both present in the extraction, and a matching heading.
pub(super) fn short_article(html: &str, title: &str, text: &str) -> bool {
    let doc = scraper::Html::parse_document(html);
    let heading = Selector::parse("h1").unwrap();
    if !doc.select(&heading).any(|h| {
        let name = h.text().collect::<String>();
        let name = name.trim();
        name.chars().count() >= 6 && title.contains(name)
    }) {
        return false;
    }
    let compact = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let plain = compact(&super::strip_markdown_links(text));
    let mut first = None;
    for p in doc.select(&Selector::parse("p").unwrap()) {
        if p.ancestors().filter_map(ElementRef::wrap).any(|e| {
            matches!(e.value().name(), "footer" | "nav" | "aside" | "header") || sidebar(e)
        }) {
            continue;
        }
        let sentence = compact(&p.text().collect::<String>());
        if sentence.chars().count() < 40
            || !sentence.contains(['.', '!', '?', '。', '！', '？'])
            || !plain.contains(&sentence)
        {
            continue;
        }
        if first.as_ref().is_some_and(|f| f != &sentence) {
            return true;
        }
        first = Some(sentence);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::{clean_markdown_content, extract_general_content, strip_markdown_links};
    fn md(html: &str) -> String {
        let doc = scraper::Html::parse_document(html);
        let body = doc
            .select(&Selector::parse("body").unwrap())
            .next()
            .unwrap();
        strip_markdown_links(&clean_markdown_content(&element_to_markdown(&body)))
    }
    #[test]
    fn whitespace_and_code() {
        let t=md("<p>Read <b>the</b> <a href='/abc'>guide</a> now.</p><pre><code class='language-python'>if True:\n    print(1)\n\n\n- [a](https://a)\n- [b](https://b)</code></pre>");
        assert!(t.contains("Read **the** guide now."), "{t}");
        assert!(t.contains("\x60\x60\x60python\nif True:\n    print(1)\n\n\n- [a](https://a)\n- [b](https://b)"),"{t}");
    }
    #[test]
    fn cells_align() {
        let t=md("<table><tr><th>A</th><th>B</th><th>C</th></tr><tr><td rowspan=2>a</td><td colspan=2>1|2</td></tr><tr><td><p>foo</p><p>bar</p></td><td>3</td></tr></table>");
        assert_eq!(
            t,
            "| A | B | C |\n| --- | --- | --- |\n| a | 1\\|2 |  |\n|  | foo<br>bar | 3 |"
        );
    }
    #[test]
    fn formula_and_caption() {
        let t=md("<figure><figcaption>Table 1</figcaption><table><tr><td><math display='block' alttext='x^2'><mi>x</mi></math></td><td>(1)</td></tr></table></figure>");
        assert!(
            t.contains("Table 1") && t.contains("$$\nx^2\n$$") && !t.contains("<br>"),
            "{t}"
        );
    }
    #[test]
    fn cards_do_not_mask_body() {
        let source=format!("<main><h1>Main story</h1><p>{}</p><aside><article>{}</article></aside><div class='blog__sidebar'><div class='post'>Related</div></div></main>","story ".repeat(60),"other ".repeat(50));
        let t = extract_general_content(&scraper::Html::parse_document(&source));
        assert!(
            t.contains("Main story") && !t.contains("other") && !t.contains("Related"),
            "{t}"
        );
    }
}

#[test]
fn short_story_requires_both_paragraphs() {
    let a = "This is the first paragraph with some meaningful text.";
    let b = "This is the second paragraph with more details about the topic.";
    let html = format!("<h1>Daily news</h1><p>{a}</p><p>{b}</p>");
    assert!(short_article(
        &html,
        "Daily news - Paper",
        &format!("{a}\n{b}")
    ));
    assert!(!short_article(&html, "Daily news", a));
    assert!(!short_article(&html, "Other page", &format!("{a}\n{b}")));
}

#[test]
fn markdown_input_is_data_only_inside_a_visible_renderer() {
    let html = r#"<body>
    <textarea style="display:none">trap</textarea>
    <rich-markdown-renderer><textarea style="display:none"># Release
- Fix one
- Fix two</textarea></rich-markdown-renderer>
    <markdown-renderer aria-hidden="true"><textarea>trap</textarea></markdown-renderer>
    <markdown-renderer><textarea name="form" style="display:none">trap</textarea></markdown-renderer>
    </body>"#;
    let doc = scraper::Html::parse_document(html);
    let text = element_to_markdown(&doc.root_element());
    assert_eq!(text, "# Release\n- Fix one\n- Fix two");
}
