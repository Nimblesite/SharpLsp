//! Time-based cache for what package feeds answer.
//!
//! Search results are cached for 60 seconds, version lists for 5 minutes, and the
//! documents and advisories of a configured source for 10.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::signal::Signal;

/// A cache whose entries expire.
pub struct TtlCache<V> {
    /// Each key's value and when it was stored.
    entries: Signal<HashMap<String, (V, Instant)>>,
    /// How long an entry is served.
    ttl: Duration,
}

impl<V: Clone> TtlCache<V> {
    /// An empty cache serving each entry for `ttl`.
    pub fn new(ttl: Duration) -> Self {
        Self {
            entries: Signal::default(),
            ttl,
        }
    }

    /// `key`'s value while it is fresh; a stale one is dropped.
    pub fn get(&self, key: &str) -> Option<V> {
        self.entries.update(|entries| {
            let (value, stored) = entries.get(key)?;
            if stored.elapsed() < self.ttl {
                return Some(value.clone());
            }
            drop(entries.remove(key));
            None
        })
    }

    /// Store `value`, first dropping every expired entry: keys are query texts
    /// and URLs that are rarely asked twice, so eviction on read alone would keep
    /// each stale response resident forever.
    pub fn insert(&self, key: String, value: V) {
        self.entries.update(|entries| {
            entries.retain(|_, (_, stored)| stored.elapsed() < self.ttl);
            drop(entries.insert(key, (value, Instant::now())));
        });
    }

    /// `key`'s value while fresh, else `fetch`ed and stored. A failed fetch stores nothing.
    pub async fn get_or_fetch(
        &self,
        key: &str,
        fetch: impl Future<Output = Result<V>>,
    ) -> Result<V> {
        if let Some(value) = self.get(key) {
            return Ok(value);
        }
        let value = fetch.await?;
        self.insert(key.to_owned(), value.clone());
        Ok(value)
    }
}

/// What the package feeds answered. [SHARPLSP-ARCHITECTURE-STATE]
pub(crate) struct Feeds {
    /// nuget.org search responses.
    pub(super) searches: TtlCache<serde_json::Value>,
    /// nuget.org version lists.
    pub(super) versions: TtlCache<Vec<String>>,
    /// Parsed advisory lists, keyed by audit source.
    pub(super) advisories: TtlCache<Arc<[super::sources::RawAdvisory]>>,
    /// Service indexes, flat-container version lists and nuspecs, keyed by URL: a
    /// code action on every cursor move must not refetch them. [PKG-VULN-FIX]
    pub(super) documents: TtlCache<Arc<serde_json::Value>>,
    /// The HTTP client, built by the first request.
    client: Signal<Option<reqwest::Client>>,
}

impl Default for Feeds {
    fn default() -> Self {
        Self {
            searches: TtlCache::new(Duration::from_mins(1)),
            versions: TtlCache::new(Duration::from_mins(5)),
            advisories: TtlCache::new(super::sources::CACHE_TTL),
            documents: TtlCache::new(super::sources::CACHE_TTL),
            client: Signal::default(),
        }
    }
}

impl Feeds {
    /// The HTTP client every feed request shares.
    pub(super) fn client(&self) -> reqwest::Client {
        self.client.update(|client| {
            client
                .get_or_insert_with(|| {
                    reqwest::Client::builder()
                        .user_agent("sharplsp")
                        .timeout(Duration::from_secs(10))
                        .build()
                        .unwrap_or_default()
                })
                .clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_returns_none_for_a_missing_key() {
        let cache: TtlCache<i32> = TtlCache::new(Duration::from_mins(1));
        assert_eq!(cache.get("absent"), None);
    }

    #[test]
    fn get_returns_a_fresh_value() {
        let cache = TtlCache::new(Duration::from_mins(1));
        cache.insert("k".to_string(), 7);
        assert_eq!(cache.get("k"), Some(7));
    }

    #[test]
    fn get_evicts_an_expired_value() {
        // A zero TTL makes any stored entry immediately stale, so the get must
        // take the eviction branch and return None.
        let cache = TtlCache::new(Duration::ZERO);
        cache.insert("k".to_string(), 7);
        assert_eq!(cache.get("k"), None);
    }

    /// Memory leak: search results are keyed by the query text, and the
    /// package search asks once per keystroke and page, so an expired entry
    /// was only dropped if that exact query was asked again — in practice
    /// never, and every response body stayed resident for the host's life.
    #[test]
    fn inserting_sweeps_expired_entries_for_queries_never_asked_again() {
        let cache = TtlCache::new(Duration::ZERO);
        for query in ["N", "Ne", "New", "Newt", "Newto", "Newtonsoft"] {
            cache.insert(
                format!("{query}|false|20|0"),
                serde_json::json!({ "q": query }),
            );
        }
        assert!(
            cache.entries.read(HashMap::len) <= 1,
            "expired search results must not accumulate, held {}",
            cache.entries.read(HashMap::len)
        );
        assert_eq!(
            cache.get("Newtonsoft|false|20|0"),
            None,
            "a stale entry is never served"
        );
        assert_eq!(
            cache.entries.read(HashMap::len),
            0,
            "reading a stale entry drops it"
        );
    }

    /// Memory leak: source documents are keyed by URL — one flat-container index
    /// per package a code action looked at — and an expired entry was only
    /// replaced if that exact URL was fetched again, so every stale document
    /// stayed resident for the host's life. [PKG-VULN-FIX]
    #[test]
    fn fetching_a_document_drops_every_expired_one_and_a_failure_stores_nothing() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let cache: TtlCache<String> = TtlCache::new(Duration::from_secs(60));
        let url = |package: &str| format!("https://feed/v3-flatcontainer/{package}/index.json");
        let expired = Instant::now()
            .checked_sub(Duration::from_secs(120))
            .unwrap();
        cache.entries.update(|entries| {
            for package in ["newtonsoft.json", "serilog", "dapper", "polly"] {
                drop(entries.insert(url(package), (package.to_owned(), expired)));
            }
        });
        let refused = async { anyhow::bail!("the feed is down") };
        assert!(
            runtime
                .block_on(cache.get_or_fetch(&url("serilog"), refused))
                .is_err()
        );
        assert_eq!(
            cache.entries.read(HashMap::len),
            3,
            "the asked one was stale"
        );

        for answer in ["xunit", "never asked again"] {
            let fetch = async { Ok(answer.to_owned()) };
            let served = runtime
                .block_on(cache.get_or_fetch(&url("xunit"), fetch))
                .unwrap();
            assert_eq!(served, "xunit", "a fresh document is not fetched twice");
        }
        assert_eq!(
            cache
                .entries
                .read(|entries| entries.keys().cloned().collect::<Vec<_>>()),
            [url("xunit")],
            "only the fresh document stays cached"
        );
    }

    #[test]
    fn one_connection_shares_its_client_and_no_other_one_sees_its_answers() {
        let (feeds, other) = (Feeds::default(), Feeds::default());
        assert!(feeds.client.read(Option::is_none), "no request, no client");
        drop((feeds.client(), feeds.client()));
        assert!(feeds.client.read(Option::is_some));
        assert!(other.client.read(Option::is_none));
        feeds
            .versions
            .insert("xunit".to_owned(), vec!["2.9.0".to_owned()]);
        assert_eq!(feeds.versions.get("xunit"), Some(vec!["2.9.0".to_owned()]));
        assert_eq!(other.versions.get("xunit"), None);
    }
}
