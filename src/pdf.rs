//! Save the original even if Poppler is missing or the PDF has no text layer.
use super::{FetchError, FetchResult};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncReadExt;

#[derive(Clone)]
pub struct Document {
    pub path: PathBuf,
    pub pages: Option<usize>,
}

const PREFIX: &str = "advent-get-page-";
fn save(bytes: &[u8]) -> std::io::Result<PathBuf> {
    let root = std::env::temp_dir();
    // Restrict cleanup to our own random file names. Never follow links.
    if let Ok(files) = std::fs::read_dir(&root) {
        for item in files.flatten() {
            let name = item.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|n| n.strip_prefix(PREFIX))
                .and_then(|n| n.strip_suffix(".pdf"))
            else {
                continue;
            };
            if id.len() == 24
                && id.bytes().all(|c| c.is_ascii_alphanumeric())
                && item.file_type().is_ok_and(|t| t.is_file())
                && item
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age.as_secs() > 86400)
            {
                let _ = std::fs::remove_file(item.path());
            }
        }
    }
    let mut file = tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(24)
        .suffix(".pdf")
        .tempfile_in(root)?;
    file.write_all(bytes)?;
    Ok(file.keep().map_err(|e| e.error)?.1)
}

fn markdown(text: &str) -> (String, usize) {
    let mut md = String::new();
    let mut pages = 0;
    for (i, p) in text
        .trim_end_matches(['\n', '\r'])
        .split_terminator('\x0c')
        .enumerate()
    {
        pages = i + 1;
        if p.trim().is_empty() {
            continue;
        }
        md.push_str(&format!("## Page {pages}\n\n"));
        for line in p.lines() {
            md.push_str(line.trim());
            md.push('\n');
        }
        md.push('\n');
    }
    (md, pages)
}

async fn extract(path: &Path) -> Option<(String, usize)> {
    let mut cmd = tokio::process::Command::new("pdftotext");
    cmd.args(["-enc", "UTF-8", "-eol", "unix"])
        .arg(path)
        .arg("-")
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd.spawn().ok()?;
    let mut text = String::new();
    const MAX: u64 = 16 * 1024 * 1024;
    child
        .stdout
        .take()?
        .take(MAX + 1)
        .read_to_string(&mut text)
        .await
        .ok()?;
    if text.len() as u64 > MAX || !child.wait().await.ok()?.success() {
        return None;
    }
    Some(markdown(&text))
}

pub async fn local(url: &str, site: &str, bytes: Vec<u8>) -> Result<FetchResult, FetchError> {
    // Large, font-heavy reports can exceed the normal extraction budget.
    let timeout = if bytes.len() >= 8 * 1024 * 1024 {
        45
    } else {
        25
    };
    let path = tokio::task::spawn_blocking(move || save(&bytes))
        .await
        .map_err(|e| FetchError::Config(e.to_string()))?
        .map_err(|e| FetchError::Config(format!("Could not save local PDF: {e}")))?;
    let parsed = tokio::time::timeout(Duration::from_secs(timeout), extract(&path))
        .await
        .ok()
        .flatten();
    let (content, count) = parsed.unwrap_or_default();
    let via = if content.is_empty() {
        "pdf-file"
    } else {
        "local-pdf"
    };
    Ok(FetchResult {
        url: url.into(),
        title: url
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .rsplit('/')
            .next()
            .unwrap_or("PDF")
            .into(),
        content,
        content_type: "application/pdf".into(),
        site_name: site.into(),
        status_code: 200,
        via: via.into(),
        pdf: Some(Document {
            path,
            pages: (count > 0).then_some(count),
        }),
    })
}

#[test]
fn page_numbers_survive_blank_pages() {
    let (md, n) = markdown("标题\n\nOne\x0c  \x0cThree\x0c");
    assert_eq!(n, 3);
    assert!(md.contains("## Page 3\n\nThree"));
    assert!(markdown("\x0c").0.is_empty());
}
