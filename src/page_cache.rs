//! Short-lived, process-local cache of fetched pages, before per-call shaping.
//!
//! Authentication is part of the cache identity: if the cookie store changes,
//! cached pages are discarded. No page text or cookie value is written to disk.

use crate::{config::Config, fetch::FetchResult};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(180);
const MAX_ENTRIES: usize = 64;
const MAX_BYTES: usize = 32 * 1024 * 1024;
type Identity = [u8; 32];

struct Entry {
    created: Instant,
    size: usize,
    page: FetchResult,
}

struct PageCache {
    entries: HashMap<String, Entry>,
    identity: Option<Identity>,
    bytes: usize,
}

impl PageCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            identity: None,
            bytes: 0,
        }
    }

    fn prepare(&mut self, identity: Identity, now: Instant) {
        if self.identity != Some(identity) {
            self.entries.clear();
            self.identity = Some(identity);
            self.bytes = 0;
        }
        self.remove_expired(now);
    }

    fn remove_expired(&mut self, now: Instant) {
        self.entries
            .retain(|_, entry| now.saturating_duration_since(entry.created) < TTL);
        self.bytes = self.entries.values().map(|entry| entry.size).sum();
    }

    fn get(&mut self, url: &str, identity: Identity, now: Instant) -> Option<FetchResult> {
        self.prepare(identity, now);
        self.entries.get(url).map(|entry| entry.page.clone())
    }

    fn insert(&mut self, url: &str, identity: Identity, now: Instant, page: FetchResult) {
        self.prepare(identity, now);
        let size = page.content.len()
            + page.title.len()
            + page.url.len()
            + page.content_type.len()
            + page.site_name.len()
            + page.via.len();
        if size > MAX_BYTES {
            return;
        }
        if let Some(old) = self.entries.remove(url) {
            self.bytes -= old.size;
        }
        while self.entries.len() >= MAX_ENTRIES || self.bytes + size > MAX_BYTES {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.created)
                .map(|(url, _)| url.clone());
            let Some(oldest) = oldest else { break };
            if let Some(old) = self.entries.remove(&oldest) {
                self.bytes -= old.size;
            }
        }
        self.bytes += size;
        self.entries.insert(
            url.to_string(),
            Entry {
                created: now,
                size,
                page,
            },
        );
    }
}

static CACHE: OnceLock<Mutex<PageCache>> = OnceLock::new();
static CLEANER: OnceLock<()> = OnceLock::new();

/// Digest all cookie-store bytes, including cross-domain redirect cookies.
/// An unreadable store disables caching rather than risking a stale login.
pub fn identity(config: &Config) -> Option<Identity> {
    let mut hash = Sha256::new();
    match std::fs::read(crate::cookie_cache::cache_path()) {
        Ok(bytes) => {
            hash.update(b"cookie-store:");
            hash.update(bytes);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => hash.update(b"no-cookie-store"),
        Err(_) => return None,
    }
    for (domain, value) in &config.env_cookies {
        hash.update((domain.len() as u64).to_be_bytes());
        hash.update(domain.as_bytes());
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    }
    if let Some(key) = config.api_key("hf") { hash.update(key.as_bytes()); }
    hash.update([u8::from(config.use_proxy)]);
    if let Some(proxy) = &config.proxy_url {
        hash.update(proxy.as_bytes());
    }
    for domain in &config.direct_domains {
        hash.update(domain.as_bytes());
        hash.update([0]);
    }
    Some(hash.finalize().into())
}

pub fn get(url: &str, identity: Identity) -> Option<FetchResult> {
    CACHE
        .get_or_init(|| Mutex::new(PageCache::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(url, identity, Instant::now())
        .filter(|p| p.pdf.as_ref().is_none_or(|doc| doc.path.is_file()))
}

pub fn insert(url: &str, identity: Identity, page: FetchResult) {
    CACHE
        .get_or_init(|| Mutex::new(PageCache::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(url, identity, Instant::now(), page);
    // Also discard expired bodies when the MCP server is idle, without one
    // sleeping task per cached URL. Retrieval itself checks the exact TTL.
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        CLEANER.get_or_init(|| {
            runtime.spawn(async {
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    if let Some(cache) = CACHE.get() {
                        cache
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .remove_expired(Instant::now());
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(text: &str) -> FetchResult {
        FetchResult {
            pdf: None,
            url: "https://example.com".into(),
            title: "Title".into(),
            content: text.into(),
            content_type: "text/plain".into(),
            site_name: "example.com".into(),
            status_code: 200,
            via: "direct".into(),
        }
    }

    #[test]
    fn expires_after_three_minutes_and_discards_other_logins() {
        let mut cache = PageCache::new();
        let now = Instant::now();
        let first = [1; 32];
        let second = [2; 32];
        cache.insert("url", first, now, page("private"));
        assert_eq!(
            cache
                .get("url", first, now + Duration::from_secs(179))
                .unwrap()
                .content,
            "private"
        );
        assert!(cache.get("url", first, now + TTL).is_none());
        cache.insert("url", first, now, page("private"));
        assert!(cache.get("url", second, now).is_none());
        assert!(cache.get("url", first, now).is_none());
    }

    #[test]
    fn evicts_old_pages_and_does_not_store_oversized_bodies() {
        let mut cache = PageCache::new();
        let now = Instant::now();
        for i in 0..=MAX_ENTRIES {
            cache.insert(
                &i.to_string(),
                [1; 32],
                now + Duration::from_millis(i as u64),
                page("body"),
            );
        }
        assert!(cache
            .get("0", [1; 32], now + Duration::from_secs(1))
            .is_none());
        assert_eq!(cache.entries.len(), MAX_ENTRIES);
        cache.insert("large", [1; 32], now, page(&"x".repeat(MAX_BYTES + 1)));
        assert!(cache.get("large", [1; 32], now).is_none());
    }
}
