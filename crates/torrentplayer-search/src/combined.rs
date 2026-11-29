// SPDX-License-Identifier: MIT OR Apache-2.0

//! Several providers searched at once, as one.
//!
//! Every provider runs concurrently. Each time one reports progress, the latest results of
//! all of them are merged (copies of a torrent by info hash, or by key) and ranked again for
//! the query, music ranking included (see [`rank_query`]). A provider that fails becomes a
//! failed entry in the indexer list instead of failing the search; the search fails only if
//! every provider does.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use futures_util::future::{BoxFuture, join_all};

use crate::rank::rank_query;
use crate::results::{IndexerStatus, SearchResponse, SearchResult};
use crate::{Query, SearchError, SearchProgress, SearchProvider};

/// Providers searched together.
pub struct CombinedProvider {
    providers: Vec<Box<dyn SearchProvider>>,
}

impl std::fmt::Debug for CombinedProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.providers.iter().map(|p| p.name()).collect();
        f.debug_struct("CombinedProvider")
            .field("providers", &names)
            .finish()
    }
}

impl CombinedProvider {
    /// Searches `providers` together; the first one's results win ties.
    #[must_use]
    pub fn new(providers: Vec<Box<dyn SearchProvider>>) -> Self {
        Self { providers }
    }
}

/// What one provider has reported so far.
#[derive(Debug, Clone)]
enum Part {
    Waiting,
    Progress(SearchProgress),
    Failed(IndexerStatus),
}

impl SearchProvider for CombinedProvider {
    // The trait allows borrowed names; this provider's is a constant.
    #[allow(clippy::unnecessary_literal_bound)]
    fn name(&self) -> &str {
        "combined"
    }

    fn search<'a>(
        &'a self,
        query: &'a Query,
    ) -> BoxFuture<'a, Result<SearchResponse, SearchError>> {
        Box::pin(async move { self.search_progressive(query, &mut |_| {}).await })
    }

    fn search_progressive<'a>(
        &'a self,
        query: &'a Query,
        on_progress: &'a mut (dyn FnMut(SearchProgress) + Send),
    ) -> BoxFuture<'a, Result<SearchResponse, SearchError>> {
        Box::pin(async move {
            let state = Mutex::new((vec![Part::Waiting; self.providers.len()], on_progress));
            let update = |at: usize, part: Part| {
                let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
                let (parts, report) = &mut *guard;
                parts[at] = part;
                let merged = merge(parts, query);
                report(merged);
            };
            let runs = self.providers.iter().enumerate().map(|(at, provider)| {
                let update = &update;
                async move {
                    let mut report = |p: SearchProgress| update(at, Part::Progress(p));
                    let result = provider.search_progressive(query, &mut report).await;
                    if let Err(error) = &result {
                        update(
                            at,
                            Part::Failed(IndexerStatus {
                                id: None,
                                name: provider.name().to_owned(),
                                results: 0,
                                error: Some(error.to_string()),
                            }),
                        );
                    }
                    result
                }
            });
            let results = join_all(runs).await;
            if let Some(error) = results
                .iter()
                .all(Result::is_err)
                .then(|| results.iter().find_map(|r| r.as_ref().err().cloned()))
                .flatten()
            {
                return Err(error);
            }
            let guard = state.lock().unwrap_or_else(PoisonError::into_inner);
            Ok(merge(&guard.0, query).response)
        })
    }
}

/// The merged, ranked results of every part so far.
fn merge(parts: &[Part], query: &Query) -> SearchProgress {
    let mut response = SearchResponse::default();
    let mut by_identity: HashMap<String, usize> = HashMap::new();
    let (mut completed, mut total, mut done, mut cached) = (0, 0, true, true);
    let mut total_known = true;
    for part in parts {
        match part {
            Part::Waiting => {
                total += 1;
                done = false;
                cached = false;
            }
            Part::Failed(status) => {
                completed += 1;
                total += 1;
                cached = false;
                response.indexers.push(status.clone());
            }
            Part::Progress(p) => {
                completed += p.completed;
                total += p.total.max(p.completed);
                total_known &= p.total > 0 || p.done;
                done &= p.done;
                cached &= p.cached;
                response
                    .indexers
                    .extend(p.response.indexers.iter().cloned());
                response.excluded_adult += p.response.excluded_adult;
                response.dropped += p.response.dropped;
                for result in &p.response.results {
                    add(&mut response.results, &mut by_identity, result);
                }
            }
        }
    }
    rank_query(&mut response.results, query);
    SearchProgress {
        response,
        completed,
        total: if total_known { total } else { 0 },
        done,
        cached: cached && done,
    }
}

/// Adds `result`, or merges it into the copy already there.
fn add(results: &mut Vec<SearchResult>, seen: &mut HashMap<String, usize>, result: &SearchResult) {
    let identity = result
        .info_hash
        .clone()
        .unwrap_or_else(|| result.key.clone());
    if let Some(&at) = seen.get(&identity) {
        let existing = &mut results[at];
        for indexer in &result.indexers {
            if !existing.indexers.contains(indexer) {
                existing.indexers.push(indexer.clone());
            }
        }
        if result.seeders > existing.seeders {
            existing.seeders = result.seeders;
            existing.peers = result.peers;
        }
        existing.web_seed |= result.web_seed;
        existing.watch_score = existing.watch_score.max(result.watch_score);
        if existing.license.is_none() {
            existing.license.clone_from(&result.license);
        }
        return;
    }
    seen.insert(identity, results.len());
    results.push(result.clone());
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::results::{Candidate, build_response};

    /// Answers with fixed candidates, or fails.
    struct Fixed {
        name: &'static str,
        candidates: Vec<Candidate>,
        fail: bool,
        calls: Arc<AtomicU32>,
    }

    impl SearchProvider for Fixed {
        fn name(&self) -> &str {
            self.name
        }

        fn search<'a>(
            &'a self,
            _query: &'a Query,
        ) -> BoxFuture<'a, Result<SearchResponse, SearchError>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move {
                if self.fail {
                    return Err(SearchError::Unavailable("down".into()));
                }
                Ok(build_response(
                    self.candidates.clone(),
                    Vec::new(),
                    false,
                    false,
                ))
            })
        }
    }

    fn candidate(
        title: &str,
        hash: Option<char>,
        seeders: Option<u32>,
        web_seed: bool,
    ) -> Candidate {
        Candidate {
            title: title.into(),
            indexer: Some("T".into()),
            seeders,
            infohash: hash.map(|c| c.to_string().repeat(40)),
            download: hash
                .is_none()
                .then(|| format!("https://archive.org/download/{title}")),
            web_seed,
            ..Candidate::default()
        }
    }

    fn fixed(
        name: &'static str,
        candidates: Vec<Candidate>,
        fail: bool,
    ) -> Box<dyn SearchProvider> {
        Box::new(Fixed {
            name,
            candidates,
            fail,
            calls: Arc::default(),
        })
    }

    #[tokio::test]
    async fn merges_providers_and_reports_each_step() {
        let combined = CombinedProvider::new(vec![
            fixed(
                "a",
                vec![candidate("Pink Floyd Time mp3", Some('a'), Some(3), false)],
                false,
            ),
            fixed(
                "b",
                vec![
                    candidate("Pink Floyd Time FLAC", None, None, true),
                    candidate("Pink Floyd Time mp3 copy", Some('a'), Some(5), false),
                ],
                false,
            ),
        ]);
        let query = Query::parse("pink floyd time")
            .unwrap()
            .with_categories(&[3000])
            .unwrap();
        let mut steps = Vec::new();
        let response = combined
            .search_progressive(&query, &mut |p| steps.push(p))
            .await
            .unwrap();
        assert_eq!(steps.len(), 2);
        assert!(!steps[0].done && steps[1].done);
        assert_eq!((steps[1].completed, steps[1].total), (2, 2));
        assert_eq!(
            response.results.len(),
            2,
            "copies of one torrent are merged"
        );
        let merged = response
            .results
            .iter()
            .find(|r| r.info_hash.is_some())
            .unwrap();
        assert_eq!(merged.seeders, Some(5));
        assert_eq!(
            response.results[0].title, "Pink Floyd Time FLAC",
            "music ranking prefers the lossless web-seeded copy"
        );
        assert!(response.results[0].best_pick);
    }

    #[tokio::test]
    async fn a_failed_provider_is_listed_and_fails_only_alone() {
        let combined = CombinedProvider::new(vec![
            fixed("emberglow", Vec::new(), true),
            fixed(
                "archive",
                vec![candidate("Sintel", Some('b'), Some(3), false)],
                false,
            ),
        ]);
        let query = Query::parse("sintel").unwrap();
        let response = combined.search(&query).await.unwrap();
        assert_eq!(response.results.len(), 1);
        let failed = response
            .indexers
            .iter()
            .find(|i| i.name == "emberglow")
            .unwrap();
        assert_eq!(failed.error.as_deref(), Some("down"));

        let all_down = CombinedProvider::new(vec![
            fixed("a", Vec::new(), true),
            fixed("b", Vec::new(), true),
        ]);
        assert_eq!(
            all_down.search(&query).await,
            Err(SearchError::Unavailable("down".into()))
        );
    }
}
