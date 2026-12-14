//! Public Hub API, repository text files and official blog sources.
use super::{Config, FetchError, FetchResult};
use serde_json::Value;
use url::Url;

pub fn hub(u: &Url) -> bool {
    u.scheme() == "https"
        && u.host_str() == Some("huggingface.co")
        && u.port().is_none()
        && u.username().is_empty()
        && u.password().is_none()
}
fn repo(u: &Url) -> Option<(&str, String, Vec<&str>)> {
    let mut p: Vec<_> = u.path().trim_matches('/').split('/').collect();
    let kind = match *p.first()? {
        "datasets" | "spaces" => p.remove(0),
        "blog" | "docs" | "api" | "papers" | "collections" | "organizations" | "settings"
        | "models" | "posts" | "learn" | "join" | "pricing" => return None,
        _ => "models",
    };
    if p.len() < 2
        || !p[..2].iter().all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return None;
    }
    Some((kind, p[..2].join("/"), p[2..].to_vec()))
}
fn api(kind: &str, id: &str) -> String {
    format!("https://huggingface.co/api/{kind}/{id}")
}
fn info(data: &Value) -> String {
    let mut meta = serde_json::Map::new();
    for key in [
        "id",
        "sha",
        "gated",
        "pipeline_tag",
        "library_name",
        "downloads",
        "likes",
        "sdk",
    ] {
        if let Some(v) = data.get(key) {
            meta.insert(key.into(), v.clone());
        }
    }
    if let Some(t) = data.pointer("/config/model_type") {
        meta.insert("model_type".into(), t.clone());
    }
    Value::Object(meta).to_string()
}

pub async fn denied(u: &Url, config: &Config, status: u16, gated: bool) -> FetchError {
    let mut message="Hugging Face access denied or repository unavailable. Check the ID, revision and HF_TOKEN permissions.".to_owned();
    if let Some((kind, id, _)) = repo(u) {
        if let Some(data) = json(&api(kind, &id), config).await {
            if gated || matches!(data["gated"], Value::String(_) | Value::Bool(true)) {
                message=format!("Gated Hugging Face repository. Request access and use an authorized HF_TOKEN. Requested file unavailable. Only repository metadata: {}",info(&data));
            }
        }
    }
    FetchError::HttpStatus(status, message)
}
async fn json(url: &str, config: &Config) -> Option<Value> {
    let client = super::build_fetch_client(config, "huggingface.co").ok()?;
    let mut req = client.get(url);
    if let Some(key) = config.api_key("hf") {
        req = req.bearer_auth(key);
    }
    req.send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()
}
pub fn blog_source(html: &str) -> Option<String> {
    let doc = scraper::Html::parse_document(html);
    let sel = scraper::Selector::parse("a[href]").ok()?;
    let path = doc
        .select(&sel)
        .filter_map(|a| a.value().attr("href"))
        .filter_map(|s| s.strip_prefix("https://github.com/huggingface/blog/blob/main/"))
        .find(|s| {
            s.ends_with(".md")
                && !s.contains("..")
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
        })?;
    Some(format!(
        "https://raw.githubusercontent.com/huggingface/blog/main/{path}"
    ))
}

pub async fn fetch(u: &Url, config: &Config) -> Option<Result<FetchResult, FetchError>> {
    let (kind, id, rest) = repo(u)?;
    let base = api(kind, &id);
    let mut raw = u.clone();
    let mut meta = None;
    match rest.as_slice() {
        [] => {
            let data = json(&base, config).await?;
            if !data["siblings"]
                .as_array()?
                .iter()
                .any(|v| v["rfilename"] == "README.md")
            {
                return None;
            }
            meta = Some(info(&data));
            raw.set_path(&format!(
                "{}/raw/main/README.md",
                u.path().trim_end_matches('/')
            ));
        }
        ["blob", _, _, ..] => {
            let route = if u.path().to_ascii_lowercase().ends_with(".pdf") {
                "resolve"
            } else {
                "raw"
            };
            raw.set_path(&u.path().replacen("/blob/", &format!("/{route}/"), 1));
        }
        ["tree", rev, tail @ ..] => {
            let mut endpoint = format!("{base}/tree/{rev}");
            if !tail.is_empty() {
                endpoint.push('/');
                endpoint.push_str(&tail.join("/"));
            }
            let rows = json(&endpoint, config).await?;
            let mut content = format!("# {id} at {rev}\n\nHub API first page only\n\n");
            for item in rows.as_array()? {
                content.push_str(&format!(
                    "- {} {} ({} bytes)\n",
                    item["type"].as_str()?,
                    item["path"].as_str()?,
                    item["size"]
                ));
            }
            return Some(Ok(FetchResult {
                url: u.to_string(),
                title: id,
                site_name: "Hugging Face".into(),
                content,
                status_code: 200,
                content_type: "text/markdown".into(),
                via: "hf-tree".into(),
                pdf: None,
            }));
        }
        _ => return None,
    }
    let mut page = match super::fetch_direct(raw.as_str(), config).await {
        Ok(p) if p.status_code == 200 => p,
        Err(e @ FetchError::HttpStatus(401 | 403, _)) => return Some(Err(e)),
        _ => return None,
    };
    page.url = u.to_string();
    if page.pdf.is_none() {
        if page
            .content
            .starts_with("version https://git-lfs.github.com/spec/")
        {
            return None;
        }
        if let Some(summary) = meta {
            page.title = id;
            page.content = format!("Hub metadata: {summary}\n\n{}", page.content);
            page.via = "hf-card".into();
            page.content_type = "text/markdown".into();
        } else {
            page.via = "hf-raw".into();
        }
    }
    Some(Ok(page))
}

#[test]
fn routes() {
    let u = Url::parse("https://huggingface.co/datasets/test/set/blob/v2/a.md").unwrap();
    assert_eq!(
        repo(&u).unwrap(),
        ("datasets", "test/set".into(), vec!["blob", "v2", "a.md"])
    );
    assert!(repo(&Url::parse("https://huggingface.co/blog/post").unwrap()).is_none());
    assert!(!hub(
        &Url::parse("https://huggingface.co.evil.com/u/v").unwrap()
    ));
    assert!(blog_source(
        r#"<a href="https://github.com/huggingface/blog/blob/main/../bad.md">x</a>"#
    )
    .is_none());
}
