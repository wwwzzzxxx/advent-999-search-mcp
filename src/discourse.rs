//! Shared Discourse topic rendering. Parse the payload as data, never as JS.
use super::{collapse_blank_lines, element_to_markdown, FetchResult};
use scraper::{Html, Selector};
use serde_json::Value;

/// A link to a reply has two numbers. Only the first is the topic ID.
/// Leave explicit JSON requests and non-topic routes to the ordinary fetcher.
pub(super) fn topic_id(path: &str) -> Option<u64> {
    let rest = path.trim_end_matches('/').strip_prefix("/t/")?;
    let mut segments = rest.split('/');
    let first = segments.next()?;
    let id = if first.bytes().all(|b| b.is_ascii_digit()) {
        first
    } else {
        segments.next()?
    };
    if let Some(reply) = segments.next() {
        if reply.parse::<u64>().is_err() || segments.next().is_some() {
            return None;
        }
    }
    id.parse::<u64>().ok().filter(|i| *i > 0)
}

pub(super) fn api_path(path: &str) -> Option<String> {
    match path.trim_end_matches('/') {
        "" | "/latest" => Some("/latest.json".into()),
        _ => topic_id(path).map(|id| format!("/t/{id}.json")),
    }
}

pub(super) fn embedded(url: &str, site: &str, html: &str) -> Option<FetchResult> {
    if !html.contains("data-preloaded") {
        return None;
    }
    let parsed = url::Url::parse(url).ok()?;
    let id = topic_id(parsed.path())?;
    let doc = Html::parse_document(html);
    let script = Selector::parse("script#data-preloaded[type='application/json']").unwrap();
    let raw = doc.select(&script).next()?.text().next()?;
    let state: Value = serde_json::from_str(raw).ok()?;
    let entry = state.get(format!("topic_{id}"))?;
    let decoded;
    let topic = if let Some(encoded) = entry.as_str() {
        decoded = serde_json::from_str(encoded).ok()?;
        &decoded
    } else {
        entry
    };
    topic_result(url, site, id, topic, "discourse-embedded")
}

pub(super) fn topic_result(
    url: &str,
    site: &str,
    id: u64,
    topic: &Value,
    via: &str,
) -> Option<FetchResult> {
    if topic.get("id")?.as_u64()? != id {
        return None;
    }
    let title = topic.get("title")?.as_str()?.trim();
    if title.is_empty() {
        return None;
    }
    let posts = topic.get("post_stream")?.get("posts")?.as_array()?;
    let mut content = format!("# {title}\n\n");
    let mut rendered = 0;
    let body_selector = Selector::parse("body").unwrap();
    for post in posts.iter().take(20) {
        if post.get("hidden").and_then(Value::as_bool) == Some(true)
            || post.get("deleted_at").is_some_and(|v| !v.is_null())
            || post
                .get("topic_id")
                .and_then(Value::as_u64)
                .is_some_and(|v| v != id)
        {
            continue;
        }
        let Some(cooked) = post.get("cooked").and_then(Value::as_str) else {
            continue;
        };
        // Render the fragment as a whole. The general page selector can drop
        // short replies, images, quotes and code beside a single paragraph.
        let doc = Html::parse_document(&format!("<body>{cooked}</body>"));
        let body = collapse_blank_lines(&element_to_markdown(&doc.select(&body_selector).next()?));
        if body.is_empty() {
            continue;
        }
        let username = post.get("username").and_then(Value::as_str).unwrap_or("");
        let name = post.get("name").and_then(Value::as_str).unwrap_or("");
        let author = match (username, name) {
            ("", "") => "Anonymous".to_string(),
            ("", n) => n.to_string(),
            (u, n) if !n.is_empty() && n != u => format!("{n} (@{u})"),
            (u, _) => format!("@{u}"),
        };
        let date = post
            .get("created_at")
            .and_then(Value::as_str)
            .and_then(|v| v.get(..10))
            .map(|d| format!(" · {d}"))
            .unwrap_or_default();
        content.push_str(&format!("---\n**{author}**{date}\n\n{body}\n\n"));
        rendered += 1;
    }
    if rendered == 0 {
        return None;
    }
    Some(FetchResult {
        pdf: None,
        url: url.to_string(),
        title: title.to_owned(),
        content,
        content_type: "text/markdown".into(),
        site_name: site.to_string(),
        status_code: 200,
        via: via.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::{extract_general_content, finish_response, visible_text_chars};
    use serde_json::json;

    const URL: &str = "https://forum.example/t/topic/42";

    fn page(state: Value) -> String {
        format!(
            r#"<title>Forum</title>
        <script type="application/json" id="data-preloaded">{state}</script>
        <noscript><div class="post">redundant copy</div></noscript>
        <div style="position:absolute;left:-9999px;font-size:0" aria-hidden="true">{}</div>"#,
            "unrelated machine-facing notice ".repeat(60)
        )
    }

    #[test]
    fn topic_id_is_not_the_reply_number() {
        for path in ["/t/topic/42", "/t/42", "/t/lang/42/9", "/t/42/9/"] {
            assert_eq!(api_path(path).as_deref(), Some("/t/42.json"));
        }
        for path in [
            "/t/topic/42.json",
            "/latest.json",
            "/u/42",
            "/t/slug/bad",
            "/t/0",
            "/t/42/9/extra",
        ] {
            assert!(api_path(path).is_none());
        }
        assert_eq!(api_path("/latest/").as_deref(), Some("/latest.json"));
    }

    #[test]
    fn preloaded_topic_carries_short_replies_and_images_without_surrounding_chrome() {
        let topic = json!({"id":42,"title":"Example topic","post_stream":{"posts":[
            {"topic_id":42,"username":"alice","cooked":"<img alt='figure' src='/chart.png'><p>Brief caption</p>"},
            {"username":"bob","cooked":"<p>是的</p>"},
            {"username":"eve","hidden":true,"cooked":"hidden reply"},
            {"topic_id":43,"cooked":"other topic"},
            {"deleted_at":"2026-01-01","cooked":"deleted reply"},
            {"cooked":"<pre><code>if x:\n    example()</code></pre>"}
        ]}});
        for value in [topic.clone(), Value::String(topic.to_string())] {
            let html = page(json!({"topic_42":value,"topic_43":{"title":"Other"}}));
            let r = finish_response(
                URL,
                "forum.example",
                "example",
                200,
                "text/html",
                html.as_bytes(),
                "direct",
            )
            .unwrap();
            assert_eq!(r.title, "Example topic");
            assert_eq!(r.via, "discourse-embedded");
            for s in [
                "@alice",
                "/chart.png",
                "Brief caption",
                "是的",
                "    example()",
            ] {
                assert!(r.content.contains(s), "{s}");
            }
            for s in [
                "notice",
                "hidden reply",
                "deleted reply",
                "other topic",
                "redundant copy",
            ] {
                assert!(!r.content.contains(s), "{s}");
            }
        }
    }

    #[test]
    fn no_false_success_for_missing_or_mismatched_data() {
        let other =
            json!({"id":7,"title":"Other","post_stream":{"posts":[{"cooked":"not our topic"}]}});
        for state in [
            json!({"topic_7":other}),
            json!({"topic_42":other}),
            json!({"topic_42":"malformed"}),
            json!({"topic_42":{"id":42,"title":"title","post_stream":{"posts":[{"cooked":"<p hidden>secret</p>"}]}}}),
        ] {
            let html = page(state);
            assert!(embedded(URL, "example", &html).is_none());
            assert!(finish_response(
                URL,
                "forum.example",
                "example",
                200,
                "text/html",
                html.as_bytes(),
                "direct"
            )
            .is_err());
        }
    }

    #[test]
    fn hidden_text_does_not_bias_generic_extraction_or_size_checks() {
        let public =
            "An ordinary paragraph that discusses instructions and should stay in the document.";
        let markup = format!(
            r#"<div aria-hidden="TRUE"><article>{}</article></div>
           <main><p>{public}</p><p style="DISPLAY: none !important">trap</p>
           <pre>code<span style="visibility:hidden">trap</span></pre>
           <table><tr><td>visible</td><td aria-hidden="true">trap</td></tr></table>
           <span aria-hidden="false">shown</span></main>"#,
            "trap".repeat(900)
        );
        let doc = Html::parse_document(&markup);
        let md = extract_general_content(&doc);
        assert!(
            md.contains(public) && md.contains("shown") && !md.contains("trap"),
            "{md}"
        );
        assert!(visible_text_chars(&doc.root_element()) < 150);
    }
}
