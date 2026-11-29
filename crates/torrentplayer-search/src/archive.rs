// SPDX-License-Identifier: MIT OR Apache-2.0

//! The Internet Archive: public-domain and freely licensed music, live recordings, and films.
//!
//! `GET /advancedsearch.php` returns items whose title or creator contains every query word.
//! Every item has a torrent at `/download/<id>/<id>_archive.torrent` whose files the archive
//! also serves over HTTP (a web seed), so results play without peers and are marked
//! [`web_seed`](crate::SearchResult::web_seed). The API reports no seeders. Items that the
//! archive only streams (`stream_only`) or restricts are left out, since their torrents hold
//! no media.
//!
//! Responses are untrusted like any provider's: bounded, parsed into [`Candidate`]s, and
//! validated by [`build_response`].

use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::Deserialize;
use url::Url;

use crate::quality::ContentKind;
use crate::rank::{rank_query, tokens};
use crate::results::{
    Candidate, IndexerStatus, MAX_RESPONSE_BYTES, SearchResponse, build_response,
};
use crate::{Query, SearchError, SearchProvider};

/// The public Internet Archive endpoint.
pub const ARCHIVE_BASE_URL: &str = "https://archive.org";
/// The name results are listed under.
pub const ARCHIVE_NAME: &str = "Internet Archive";
/// Items asked for per search.
const ROWS: u32 = 50;
/// Most query words sent: the rest add little and lengthen the query.
const MAX_WORDS: usize = 8;
/// Longest item identifier accepted (the archive's own limit is 100).
const MAX_ID_CHARS: usize = 100;
const FIELDS: &[&str] = &[
    "identifier",
    "title",
    "creator",
    "mediatype",
    "item_size",
    "licenseurl",
    "publicdate",
    "format",
];

/// Searches the Internet Archive.
#[derive(Debug, Clone)]
pub struct InternetArchiveProvider {
    base: Url,
    client: reqwest::Client,
    converts_audio: bool,
}

impl InternetArchiveProvider {
    /// The HTTP client settings the provider needs, to extend (for example with a proxy)
    /// before passing the client to [`InternetArchiveProvider::with_client`].
    pub fn client_builder() -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .user_agent(concat!("TorrentPlayer/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 5 {
                    attempt.error("too many redirects")
                } else if attempt.url().scheme() == "https" {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
    }

    /// A provider for `base` (the public endpoint is [`ARCHIVE_BASE_URL`]).
    #[must_use]
    pub fn with_client(base: Url, client: reqwest::Client) -> Self {
        Self {
            base,
            client,
            converts_audio: false,
        }
    }

    /// Whether the app converts Dolby and DTS audio (see
    /// [`EmberglowProvider::converts_audio`](crate::EmberglowProvider::converts_audio)).
    #[must_use]
    pub fn converts_audio(mut self, converts: bool) -> Self {
        self.converts_audio = converts;
        self
    }

    /// Whether `link` is one of this archive's item torrents.
    #[must_use]
    pub fn is_torrent_link(&self, link: &str) -> bool {
        let Ok(url) = Url::parse(link) else {
            return false;
        };
        if url.origin() != self.base.origin() || url.query().is_some() {
            return false;
        }
        let parts: Vec<&str> = url.path().trim_start_matches('/').split('/').collect();
        matches!(
            parts.as_slice(),
            ["download", id, file] if valid_id(id) && *file == format!("{id}_archive.torrent")
        )
    }

    /// The search URL for `query`, or `None` if its categories hold nothing the archive has
    /// (books, software).
    fn search_url(&self, query: &Query) -> Option<Url> {
        let media = if query.is_music() {
            "audio OR etree"
        } else if query.categories().is_empty() {
            "audio OR etree OR movies"
        } else if query.wants_video() {
            if query.categories().iter().any(|c| (3000..=3999).contains(c)) {
                "audio OR etree OR movies"
            } else {
                "movies"
            }
        } else {
            return None;
        };
        let words: Vec<String> = tokens(query.as_str())
            .into_iter()
            .take(MAX_WORDS)
            .map(|w| w.replace('.', " "))
            .collect();
        if words.is_empty() {
            return None;
        }
        let terms: Vec<String> = words
            .iter()
            .map(|w| format!("(title:({w}) OR creator:({w}))"))
            .collect();
        let q = format!(
            "{} AND mediatype:({media}) AND -collection:stream_only AND -access-restricted-item:true",
            terms.join(" AND ")
        );
        let mut url = self.base.join("advancedsearch.php").ok()?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("q", &q);
            for field in FIELDS {
                pairs.append_pair("fl[]", field);
            }
            pairs
                .append_pair("rows", &ROWS.to_string())
                .append_pair("output", "json");
        }
        Some(url)
    }

    async fn get(&self, url: Url) -> Result<Vec<u8>, SearchError> {
        let mut response = self
            .client
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(network_error)?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(SearchError::Unavailable(format!(
                "The Internet Archive returned an unexpected response (HTTP {status})."
            )));
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_RESPONSE_BYTES as u64)
        {
            return Err(SearchError::TooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network_error)? {
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(SearchError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    async fn run(&self, query: &Query) -> Result<SearchResponse, SearchError> {
        let Some(url) = self.search_url(query) else {
            return Ok(SearchResponse::default());
        };
        let body = self.get(url).await?;
        let candidates = parse(&body, &self.base)?;
        let status = IndexerStatus {
            id: Some("internet-archive".into()),
            name: ARCHIVE_NAME.into(),
            results: u32::try_from(candidates.len()).unwrap_or(u32::MAX),
            error: None,
        };
        let mut response = build_response(candidates, vec![status], false, self.converts_audio);
        rank_query(&mut response.results, query);
        Ok(response)
    }
}

impl SearchProvider for InternetArchiveProvider {
    // The trait allows borrowed names; this provider's is a constant.
    #[allow(clippy::unnecessary_literal_bound)]
    fn name(&self) -> &str {
        ARCHIVE_NAME
    }

    fn search<'a>(
        &'a self,
        query: &'a Query,
    ) -> BoxFuture<'a, Result<SearchResponse, SearchError>> {
        Box::pin(self.run(query))
    }
}

fn network_error(error: reqwest::Error) -> SearchError {
    let timeout = error.is_timeout();
    tracing::debug!(error = ?error.without_url(), "Internet Archive request failed");
    if timeout {
        SearchError::Unavailable("The Internet Archive did not answer in time.".into())
    } else {
        SearchError::Unavailable("Could not reach the Internet Archive.".into())
    }
}

#[derive(Debug, Deserialize)]
struct RawBody {
    response: RawResponse,
}

#[derive(Debug, Deserialize)]
struct RawResponse {
    #[serde(default)]
    docs: Vec<RawDoc>,
}

/// One item. The archive sends some fields as a string or a list, and sizes as a number or a
/// string, so they are read loosely.
#[derive(Debug, Deserialize)]
struct RawDoc {
    identifier: Option<String>,
    title: Option<serde_json::Value>,
    creator: Option<serde_json::Value>,
    mediatype: Option<String>,
    item_size: Option<serde_json::Value>,
    licenseurl: Option<serde_json::Value>,
    publicdate: Option<serde_json::Value>,
    format: Option<serde_json::Value>,
}

fn parse(body: &[u8], base: &Url) -> Result<Vec<Candidate>, SearchError> {
    let raw: RawBody = serde_json::from_slice(body).map_err(|_| SearchError::BadResponse)?;
    Ok(raw
        .response
        .docs
        .into_iter()
        .filter_map(|doc| candidate(doc, base))
        .collect())
}

fn candidate(doc: RawDoc, base: &Url) -> Option<Candidate> {
    let id = doc.identifier.filter(|id| valid_id(id))?;
    let audio = matches!(doc.mediatype.as_deref(), Some("audio" | "etree"));
    let title = first(doc.title.as_ref()).unwrap_or_else(|| id.clone());
    let title = match first(doc.creator.as_ref()) {
        Some(creator) if !title.to_lowercase().contains(&creator.to_lowercase()) => {
            format!("{creator} - {title}")
        }
        _ => title,
    };
    let formats = all(doc.format.as_ref());
    let format = if formats.iter().any(|f| f.eq_ignore_ascii_case("flac")) {
        Some("FLAC")
    } else if formats.iter().any(|f| f.contains("MP3")) {
        Some("MP3")
    } else if formats
        .iter()
        .any(|f| f.contains("MPEG4") || f.contains("h.264"))
    {
        Some("MP4")
    } else {
        None
    };
    let kind = if audio { "Audio" } else { "Movies" };
    Some(Candidate {
        title,
        indexer: Some(ARCHIVE_NAME.into()),
        category: Some(format.map_or_else(|| kind.into(), |f| format!("{kind} · {f}"))),
        adult: false,
        category_kind: Some(if audio {
            ContentKind::Audio
        } else {
            ContentKind::Video
        }),
        size: doc.item_size.as_ref().and_then(number),
        seeders: None,
        peers: None,
        published: first(doc.publicdate.as_ref()),
        infohash: None,
        magnet: None,
        download: base
            .join(&format!("download/{id}/{id}_archive.torrent"))
            .ok()
            .map(String::from),
        details: base.join(&format!("details/{id}")).ok().map(String::from),
        license: first(doc.licenseurl.as_ref()).and_then(|l| license_name(&l)),
        health: None,
        suspicious: false,
        web_seed: true,
    })
}

/// Whether `id` looks like an archive identifier (letters, digits, `.`, `-`, `_`).
fn valid_id(id: &str) -> bool {
    (1..=MAX_ID_CHARS).contains(&id.len())
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// The first string of a string or a list of strings.
fn first(value: Option<&serde_json::Value>) -> Option<String> {
    match value? {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Array(items) => items.iter().find_map(|v| v.as_str().map(str::to_owned)),
        _ => None,
    }
}

fn all(value: Option<&serde_json::Value>) -> Vec<String> {
    match value {
        Some(serde_json::Value::String(s)) => vec![s.clone()],
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

fn number(value: &serde_json::Value) -> Option<u64> {
    match value {
        serde_json::Value::Number(n) => n.as_u64(),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A short name for a license URL, for example `CC BY-NC-ND 3.0` or `Public domain`.
fn license_name(url: &str) -> Option<String> {
    let url = Url::parse(url.trim()).ok()?;
    let host = url.host_str()?.trim_start_matches("www.");
    let parts: Vec<&str> = url.path_segments()?.filter(|p| !p.is_empty()).collect();
    if host != "creativecommons.org" {
        return None;
    }
    match parts.as_slice() {
        ["publicdomain", ..] => Some("Public domain".into()),
        ["licenses", kind, version, ..]
            if kind.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-') =>
        {
            Some(format!("CC {} {version}", kind.to_ascii_uppercase()))
        }
        ["licenses", kind] => Some(format!("CC {}", kind.to_ascii_uppercase())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> InternetArchiveProvider {
        InternetArchiveProvider::with_client(
            Url::parse(ARCHIVE_BASE_URL).unwrap(),
            reqwest::Client::new(),
        )
    }

    const BODY: &str = r#"{"response":{"numFound":3,"docs":[
        {"identifier":"gd1977-05-08.flac16","title":"Grateful Dead Live at Barton Hall on 1977-05-08",
         "creator":"Grateful Dead","mediatype":"etree","item_size":1469430170,
         "format":["Flac","VBR MP3","Metadata"],"publicdate":"2011-01-11T00:00:00Z"},
        {"identifier":"BSOG0008","title":"Garmisch","creator":["Garmisch"],"mediatype":"audio",
         "item_size":"5067356706","licenseurl":"http://creativecommons.org/licenses/by-nc-nd/3.0/",
         "format":["VBR MP3"]},
        {"identifier":"../etc","title":"bad id","mediatype":"audio"},
        {"identifier":"night_of_the_living_dead","title":"Night of the Living Dead","mediatype":"movies",
         "format":["h.264","Ogg Video"],"licenseurl":"http://creativecommons.org/publicdomain/mark/1.0/"}
    ]}}"#;

    #[test]
    fn parses_items_into_web_seeded_candidates() {
        let base = Url::parse(ARCHIVE_BASE_URL).unwrap();
        let candidates = parse(BODY.as_bytes(), &base).unwrap();
        assert_eq!(candidates.len(), 3, "the bad identifier is dropped");
        let gd = &candidates[0];
        assert_eq!(gd.title, "Grateful Dead Live at Barton Hall on 1977-05-08");
        assert_eq!(gd.category.as_deref(), Some("Audio · FLAC"));
        assert_eq!(gd.category_kind, Some(ContentKind::Audio));
        assert_eq!(gd.size, Some(1_469_430_170));
        assert!(gd.web_seed && gd.seeders.is_none());
        assert_eq!(
            gd.download.as_deref(),
            Some(
                "https://archive.org/download/gd1977-05-08.flac16/gd1977-05-08.flac16_archive.torrent"
            )
        );
        assert_eq!(
            gd.details.as_deref(),
            Some("https://archive.org/details/gd1977-05-08.flac16")
        );

        let garmisch = &candidates[1];
        assert_eq!(garmisch.title, "Garmisch", "the creator is not repeated");
        assert_eq!(garmisch.size, Some(5_067_356_706));
        assert_eq!(garmisch.license.as_deref(), Some("CC BY-NC-ND 3.0"));

        let film = &candidates[2];
        assert_eq!(film.category.as_deref(), Some("Movies · MP4"));
        assert_eq!(film.license.as_deref(), Some("Public domain"));
    }

    #[test]
    fn results_are_addressable_and_marked_as_web_seeded() {
        let base = Url::parse(ARCHIVE_BASE_URL).unwrap();
        let response = build_response(
            parse(BODY.as_bytes(), &base).unwrap(),
            Vec::new(),
            false,
            false,
        );
        assert_eq!(response.results.len(), 3);
        assert!(
            response
                .results
                .iter()
                .all(|r| r.web_seed && r.link.ends_with("_archive.torrent"))
        );
        assert!(
            response
                .results
                .iter()
                .all(|r| r.reason.contains("web seed"))
        );
    }

    #[test]
    fn rejects_malformed_bodies() {
        let base = Url::parse(ARCHIVE_BASE_URL).unwrap();
        assert_eq!(parse(b"<html>", &base), Err(SearchError::BadResponse));
    }

    #[test]
    fn builds_a_field_query_per_word_for_the_right_media() {
        let p = provider();
        let music = Query::parse("Pink Floyd: Time")
            .unwrap()
            .with_categories(&[3000])
            .unwrap();
        let url = p.search_url(&music).unwrap();
        let q: String = url.query_pairs().find(|(k, _)| k == "q").unwrap().1.into();
        assert_eq!(
            q,
            "(title:(pink) OR creator:(pink)) AND (title:(floyd) OR creator:(floyd)) AND \
             (title:(time) OR creator:(time)) AND mediatype:(audio OR etree) AND \
             -collection:stream_only AND -access-restricted-item:true"
        );
        let movies = Query::parse("sintel")
            .unwrap()
            .with_categories(&[2000])
            .unwrap();
        let q: String = p
            .search_url(&movies)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "q")
            .unwrap()
            .1
            .into();
        assert!(q.contains("mediatype:(movies)"));
        let books = Query::parse("sintel")
            .unwrap()
            .with_categories(&[7000])
            .unwrap();
        assert!(
            p.search_url(&books).is_none(),
            "the archive is not asked for books"
        );
        assert!(p.search_url(&Query::parse("!!!").unwrap()).is_none());
    }

    #[test]
    fn recognises_its_own_torrent_links() {
        let p = provider();
        assert!(p.is_torrent_link("https://archive.org/download/abc_1/abc_1_archive.torrent"));
        for link in [
            "https://archive.org/download/abc/other_archive.torrent",
            "https://archive.org/download/abc/abc_archive.torrent?x=1",
            "http://archive.org/download/abc/abc_archive.torrent",
            "https://evil.example/download/abc/abc_archive.torrent",
            "https://archive.org/download/abc/sub/abc_archive.torrent",
            "magnet:?xt=urn:btih:abc",
        ] {
            assert!(!p.is_torrent_link(link), "{link}");
        }
    }

    #[test]
    fn names_licenses() {
        assert_eq!(
            license_name("https://creativecommons.org/licenses/by/4.0/").as_deref(),
            Some("CC BY 4.0")
        );
        assert_eq!(
            license_name("http://creativecommons.org/publicdomain/zero/1.0/").as_deref(),
            Some("Public domain")
        );
        assert_eq!(license_name("https://example.com/licenses/by/4.0/"), None);
        assert_eq!(license_name("not a url"), None);
    }
}
