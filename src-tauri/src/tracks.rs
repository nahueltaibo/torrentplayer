// SPDX-License-Identifier: MIT OR Apache-2.0

//! Song search: finds the tracks that match a query inside the top results of a music search
//! (see `torrentplayer_search::tracks`).
//!
//! The webview sends the results it shows, top first; at most [`MAX_TORRENTS`] are read, at
//! most [`CONCURRENCY`] at once. Each torrent's file list comes from its metadata (already
//! prefetched, or fetched now: metadata only, as `torrent_details` does). Matches are sent as
//! each torrent is read, at most [`MAX_PER_TORRENT`] per torrent. A newer request, or a new
//! search, stops the one running. A torrent that fails is only logged.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::State;
use tauri::ipc::Channel;
use tokio::task::JoinSet;
use torrentplayer_search::tracks::match_tracks;
use torrentplayer_torrent::{FileKind, TorrentSource};
use ts_rs::TS;

use crate::core::AppState;
use crate::details::{fetchable_download, load_details};
use crate::error::IpcError;
use crate::latest::Latest;
use crate::search::SearchState;

/// Most torrents read per request; the rest of a longer list is ignored.
pub(crate) const MAX_TORRENTS: usize = 6;
/// Torrents read at once.
const CONCURRENCY: usize = 3;
/// Most matches sent per torrent.
const MAX_PER_TORRENT: usize = 5;
/// Longest list accepted.
const MAX_REQUESTS: usize = 200;

/// Managed state: the running song search, so a newer one can stop it.
#[derive(Debug, Default)]
pub(crate) struct TracksState {
    latest: Latest,
}

impl TracksState {
    /// Stops the running song search, if any.
    pub(crate) fn cancel(&self) {
        self.latest.cancel();
    }
}

/// A search result to look inside.
#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub(crate) struct TrackSearchRequest {
    /// Its key (`SearchResultDto.key`), sent back with its matches.
    pub key: String,
    /// Its title, which counts as part of every file's path.
    pub title: String,
    /// Its magnet link, if it has one.
    pub magnet: Option<String>,
    /// Its download link on a search provider, if it has one; tried first.
    pub download: Option<String>,
    /// Its info hash, if known.
    pub info_hash: Option<String>,
}

/// A track that matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub(crate) struct TrackMatchDto {
    /// The result it is in (`SearchResultDto.key`).
    pub key: String,
    /// The torrent's lowercase hex info hash.
    pub info_hash: String,
    /// The file's index, to play it.
    pub index: usize,
    /// Its path inside the torrent (plain text; never render as HTML).
    pub path: String,
    /// Its size in bytes.
    pub length: u64,
    /// How well it matches; higher is better.
    pub score: u32,
}

/// Looks for tracks matching `query` inside `results` (top first), sending matches to
/// `on_match` as each torrent is read. Stops the previous request; returns when every torrent
/// is read or a newer request (or search) stops this one.
#[tauri::command]
pub(crate) async fn find_tracks(
    state: State<'_, TracksState>,
    app: State<'_, AppState>,
    search: State<'_, SearchState>,
    query: String,
    results: Vec<TrackSearchRequest>,
    on_match: Channel<TrackMatchDto>,
) -> Result<(), IpcError> {
    let stopped = state.latest.begin();
    if results.len() > MAX_REQUESTS {
        return Err(IpcError::invalid("Too many results to look inside."));
    }
    let core = Arc::clone(app.core().await?);
    let pacer = search.started_provider();
    let mut pending = results.into_iter().take(MAX_TORRENTS).map(|r| {
        let magnet = r
            .magnet
            .as_deref()
            .and_then(|m| TorrentSource::parse_link(m).ok())
            .filter(|s| matches!(s, TorrentSource::Magnet(_)));
        let download = fetchable_download(&search, r.download);
        (r.key, r.title, r.info_hash, magnet, download)
    });
    let work = async {
        let mut running = JoinSet::new();
        loop {
            while running.len() < CONCURRENCY
                && let Some((key, title, hash, magnet, download)) = pending.next()
            {
                let core = Arc::clone(&core);
                let pacer = pacer.clone();
                let query = query.clone();
                running.spawn(async move {
                    let details = load_details(core, pacer, hash, magnet, download).await?;
                    Ok::<_, IpcError>(details.map(|d| matches(&query, &key, &title, &d)))
                });
            }
            let Some(finished) = running.join_next().await else {
                break;
            };
            match finished {
                Ok(Ok(Some(found))) => {
                    for m in found {
                        // The window may have moved on; nothing to do then.
                        let _ = on_match.send(m);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => tracing::debug!(%error, "song search: torrent not read"),
                Err(error) => tracing::debug!(%error, "song search stopped"),
            }
        }
    };
    tokio::select! {
        () = work => {}
        () = stopped => {}
    }
    Ok(())
}

/// The audio files of `details` that match `query`, best first.
fn matches(
    query: &str,
    key: &str,
    title: &str,
    details: &torrentplayer_torrent::details::TorrentDetails,
) -> Vec<TrackMatchDto> {
    let audio: Vec<_> = details
        .files
        .iter()
        .filter(|f| f.kind == FileKind::Audio)
        .collect();
    match_tracks(
        query,
        title,
        audio.iter().map(|f| (f.index, f.path.as_str())),
    )
    .into_iter()
    .take(MAX_PER_TORRENT)
    .filter_map(|m| {
        let file = audio.iter().find(|f| f.index == m.index)?;
        Some(TrackMatchDto {
            key: key.to_owned(),
            info_hash: details.info_hash.clone(),
            index: m.index,
            path: file.path.clone(),
            length: file.len,
            score: m.score,
        })
    })
    .collect()
}
