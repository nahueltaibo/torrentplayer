// SPDX-License-Identifier: MIT OR Apache-2.0

//! Finding a song inside album and discography torrents.
//!
//! A file matches a query when every query word appears in the torrent's title or the
//! file's path, and the file's own name holds at least one of them that is not a common word
//! (`the`, `of`, …). That finds `Time` in `Pink Floyd - Discography/1973 - The Dark Side of
//! the Moon/04 - Time.flac` for `pink floyd time`, but not every track of `The Wall` for
//! `the wall`. Files whose name is the query's remaining words and nothing more (track
//! numbers aside) rank first.

use crate::rank::tokens;

/// Words that never make a file match on their own.
const COMMON: &[&str] = &[
    "a", "an", "and", "at", "de", "del", "el", "for", "in", "is", "la", "las", "le", "les", "los",
    "my", "of", "on", "the", "to", "y",
];

/// A file that matches, with its score (higher is better).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackMatch {
    /// The file's index in the torrent.
    pub index: usize,
    /// Query words in the file's name, times 10, plus 5 if its name has no other words.
    pub score: u32,
}

/// The files among `files` (index and path inside the torrent) that match `query`, best
/// first. `torrent_title` counts as part of every path. Pass audio files only.
#[must_use]
pub fn match_tracks<'a>(
    query: &str,
    torrent_title: &str,
    files: impl IntoIterator<Item = (usize, &'a str)>,
) -> Vec<TrackMatch> {
    let wanted = tokens(query);
    if wanted.is_empty() {
        return Vec::new();
    }
    let title = tokens(torrent_title);
    let mut matches: Vec<TrackMatch> = files
        .into_iter()
        .filter_map(|(index, path)| {
            let (dirs, name) = path.rsplit_once(['/', '\\']).unwrap_or(("", path));
            let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
            let named = tokens(stem);
            let context: Vec<String> = title.iter().cloned().chain(tokens(dirs)).collect();
            let in_name: Vec<&String> = wanted.iter().filter(|w| named.contains(w)).collect();
            let all = wanted
                .iter()
                .all(|w| named.contains(w) || context.contains(w));
            let distinctive = in_name.iter().any(|w| !COMMON.contains(&w.as_str()));
            if !all || !distinctive {
                return None;
            }
            let extra = named
                .iter()
                .filter(|t| !wanted.contains(t) && !t.chars().all(|c| c.is_ascii_digit()))
                .count();
            let words = u32::try_from(in_name.len()).unwrap_or(u32::MAX);
            Some(TrackMatch {
                index,
                score: words.saturating_mul(10) + if extra == 0 { 5 } else { 0 },
            })
        })
        .collect();
    matches.sort_by(|a, b| b.score.cmp(&a.score).then(a.index.cmp(&b.index)));
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLOYD: &[(usize, &str)] = &[
        (
            0,
            "Pink Floyd - Discography/1973 - The Dark Side of the Moon/01 - Speak to Me.flac",
        ),
        (
            1,
            "Pink Floyd - Discography/1973 - The Dark Side of the Moon/04 - Time.flac",
        ),
        (
            2,
            "Pink Floyd - Discography/1979 - The Wall/01 - In the Flesh.flac",
        ),
        (
            3,
            "Pink Floyd - Discography/1979 - The Wall/12 - Comfortably Numb.flac",
        ),
        (
            4,
            "Pink Floyd - Discography/1994 - The Division Bell/07 - Take It Back (Time Mix).flac",
        ),
    ];

    fn indexes(query: &str) -> Vec<usize> {
        match_tracks(
            query,
            "Pink Floyd - Discography (FLAC)",
            FLOYD.iter().copied(),
        )
        .into_iter()
        .map(|m| m.index)
        .collect()
    }

    #[test]
    fn finds_a_song_by_artist_and_title() {
        assert_eq!(indexes("pink floyd time"), [1, 4], "the exact title first");
        assert_eq!(indexes("Comfortably Numb"), [3]);
        assert_eq!(indexes("dark side moon speak"), [0]);
    }

    #[test]
    fn common_words_or_album_names_alone_do_not_match() {
        assert!(
            indexes("the wall").is_empty(),
            "every track of the album would match"
        );
        assert!(
            indexes("pink floyd").is_empty(),
            "the artist is in every path"
        );
        assert!(indexes("numb beatles").is_empty(), "every word must appear");
        assert!(indexes("").is_empty());
    }

    #[test]
    fn reads_backslashes_and_names_without_extensions() {
        let files = [(7, r"Album\03 Time"), (8, "Time")];
        let found: Vec<usize> = match_tracks("time", "Album", files)
            .into_iter()
            .map(|m| m.index)
            .collect();
        assert_eq!(found, [7, 8]);
    }
}
