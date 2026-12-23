// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Favorites the user marks: tracks they starred, transitions, a track into
//! another that they found mixes well, and mashups, two tracks played
//! together with the shifts, stem levels and starts they were set up with,
//! each with an optional note.
//!
//! Favorites are the user's own work, so they live in the playlists
//! database rather than in the analysis cache, which may be cleared. Each
//! track is kept by the content of its file and the path it was last seen
//! at, as a playlist entry is, so a favorite outlives a move or a rename
//! and follows a tag write.

use std::path::{Path, PathBuf};

use rusqlite::{Transaction, TransactionBehavior, params};

use crate::cache::{CachedAnalyzer, ContentHash};
use crate::error::{ErrorSource, EuphoriaError};
use crate::playlists::{
    EntryCheck, EntryLocation, PlaylistEntry, PlaylistStore, locate_entry, store_error,
};

/// The schema change that adds the favorites to the playlists database.
pub(crate) const FAVORITES_MIGRATION: &str = "
    CREATE TABLE favorite_tracks (
        position     INTEGER NOT NULL PRIMARY KEY,
        content_hash BLOB    NOT NULL,
        path         TEXT    NOT NULL
    );
    CREATE TABLE favorite_transitions (
        position          INTEGER NOT NULL PRIMARY KEY,
        from_content_hash BLOB    NOT NULL,
        from_path         TEXT    NOT NULL,
        to_content_hash   BLOB    NOT NULL,
        to_path           TEXT    NOT NULL,
        note              TEXT
    );
";

/// The schema change that adds the saved mashups to the playlists database.
pub(crate) const FAVORITE_MASHUPS_MIGRATION: &str = "
    CREATE TABLE favorite_mashups (
        position        INTEGER NOT NULL PRIMARY KEY,
        a_content_hash  BLOB    NOT NULL,
        a_path          TEXT    NOT NULL,
        b_content_hash  BLOB    NOT NULL,
        b_path          TEXT    NOT NULL,
        a_shift         INTEGER NOT NULL,
        b_shift         INTEGER NOT NULL,
        a_stem_levels   TEXT,
        b_stem_levels   TEXT,
        a_start_seconds REAL    NOT NULL,
        b_start_seconds REAL    NOT NULL,
        note            TEXT
    );
";

/// A transition the user marked: playing `to` after `from` mixes well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FavoriteTransition {
    /// The track playing out.
    pub from: PlaylistEntry,
    /// The track mixed in after it.
    pub to: PlaylistEntry,
    /// What the user wrote about the mix, such as where to bring it in.
    pub note: Option<String>,
}

/// How one deck of a saved mashup was set: the key shift it was shifted by,
/// the levels of its stems when it played them, and where in its track the
/// mashup starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedDeck {
    /// Semitones the deck's pitch is shifted by.
    pub shift_semitones: i8,
    /// The level of each stem, in the order drums, bass, other, vocals, or
    /// `None` when the deck plays the whole track.
    pub stem_levels: Option<[f32; 4]>,
    /// Where in the track the mashup starts, in seconds: the downbeat at or
    /// before where the deck was.
    pub start_seconds: f64,
}

/// A mashup the user saved: two tracks played together, as they were set on
/// the decks.
#[derive(Debug, Clone, PartialEq)]
pub struct FavoriteMashup {
    /// The track on deck A.
    pub a: PlaylistEntry,
    /// The track on deck B.
    pub b: PlaylistEntry,
    /// How deck A was set.
    pub a_deck: SavedDeck,
    /// How deck B was set.
    pub b_deck: SavedDeck,
    /// What the user wrote about the mashup.
    pub note: Option<String>,
}

/// Every favorite, in the order the user marked them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredFavorites {
    /// The starred tracks.
    pub tracks: Vec<PlaylistEntry>,
    /// The marked transitions.
    pub transitions: Vec<FavoriteTransition>,
    /// The saved mashups.
    pub mashups: Vec<FavoriteMashup>,
}

impl StoredFavorites {
    /// Every entry, the starred tracks first, then both sides of each
    /// transition and both sides of each mashup.
    pub fn entries_mut(&mut self) -> impl Iterator<Item = &mut PlaylistEntry> {
        self.tracks.iter_mut().chain(
            self.transitions
                .iter_mut()
                .flat_map(|transition| [&mut transition.from, &mut transition.to])
                .chain(
                    self.mashups
                        .iter_mut()
                        .flat_map(|mashup| [&mut mashup.a, &mut mashup.b]),
                ),
        )
    }

    /// Points each entry whose track moved to where it is now, as
    /// [`locate_moved_files`] does for playlists, and returns whether any
    /// entry moved.
    ///
    /// [`locate_moved_files`]: crate::playlists::locate_moved_files
    pub fn locate_moved_files(
        &mut self,
        cache: Option<&CachedAnalyzer>,
        check: EntryCheck,
    ) -> bool {
        let mut moved = false;
        for entry in self.entries_mut() {
            if let EntryLocation::Moved(path) = locate_entry(entry, cache, check) {
                entry.path = path;
                moved = true;
            }
        }
        moved
    }
}

impl PlaylistStore {
    /// Every favorite, in the order the user marked them.
    ///
    /// # Errors
    ///
    /// Returns [`EuphoriaError::Playlists`] when the database cannot be
    /// read or holds a damaged row.
    pub fn load_favorites(&self) -> Result<StoredFavorites, EuphoriaError> {
        read_favorites(&self.connection).map_err(store_error(&self.path))
    }

    /// Replaces every favorite with `favorites`, at once.
    ///
    /// # Errors
    ///
    /// Returns [`EuphoriaError::Playlists`] when the database cannot be
    /// written.
    pub fn save_favorites(&mut self, favorites: &StoredFavorites) -> Result<(), EuphoriaError> {
        let path = self.path.clone();
        write_favorites(&mut self.connection, favorites).map_err(store_error(&path))
    }
}

fn read_favorites(connection: &rusqlite::Connection) -> rusqlite::Result<StoredFavorites> {
    let tracks = connection
        .prepare("SELECT content_hash, path FROM favorite_tracks ORDER BY position")?
        .query_map([], |row| entry_from(row, 0, 1))?
        .collect::<rusqlite::Result<_>>()?;
    let transitions = connection
        .prepare(
            "SELECT from_content_hash, from_path, to_content_hash, to_path, note
             FROM favorite_transitions ORDER BY position",
        )?
        .query_map([], |row| {
            Ok(FavoriteTransition {
                from: entry_from(row, 0, 1)?,
                to: entry_from(row, 2, 3)?,
                note: row.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mashups = connection
        .prepare(
            "SELECT a_content_hash, a_path, b_content_hash, b_path, a_shift, b_shift,
                    a_stem_levels, b_stem_levels, a_start_seconds, b_start_seconds, note
             FROM favorite_mashups ORDER BY position",
        )?
        .query_map([], |row| {
            Ok(FavoriteMashup {
                a: entry_from(row, 0, 1)?,
                b: entry_from(row, 2, 3)?,
                a_deck: saved_deck_from(row, 4, 6, 8)?,
                b_deck: saved_deck_from(row, 5, 7, 9)?,
                note: row.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(StoredFavorites {
        tracks,
        transitions,
        mashups,
    })
}

fn entry_from(
    row: &rusqlite::Row<'_>,
    content_column: usize,
    path_column: usize,
) -> rusqlite::Result<PlaylistEntry> {
    let bytes: Vec<u8> = row.get(content_column)?;
    let content = <[u8; 32]>::try_from(bytes.as_slice())
        .map(ContentHash::from_bytes)
        .map_err(|_| {
            rusqlite::Error::FromSqlConversionFailure(
                content_column,
                rusqlite::types::Type::Blob,
                "a content hash is 32 bytes".into(),
            )
        })?;
    let path: String = row.get(path_column)?;
    Ok(PlaylistEntry {
        content,
        path: PathBuf::from(path),
    })
}

/// The setting of one deck of a saved mashup, from its shift, stem level
/// and start columns.
fn saved_deck_from(
    row: &rusqlite::Row<'_>,
    shift_column: usize,
    stem_levels_column: usize,
    start_column: usize,
) -> rusqlite::Result<SavedDeck> {
    Ok(SavedDeck {
        shift_semitones: row.get(shift_column)?,
        stem_levels: stem_levels_from(row, stem_levels_column)?,
        start_seconds: row.get(start_column)?,
    })
}

/// The stem levels kept in `column`, in the order drums, bass, other,
/// vocals, or `None` when the column holds none.
fn stem_levels_from(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<Option<[f32; 4]>> {
    let stored: Option<String> = row.get(column)?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let damaged = || {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            format!("{stored:?} are not four stem levels").into(),
        )
    };
    let levels = stored
        .split(',')
        .map(str::trim)
        .map(|level| level.parse::<f32>().map_err(|_| damaged()))
        .collect::<rusqlite::Result<Vec<f32>>>()?;
    <[f32; 4]>::try_from(levels)
        .map(Some)
        .map_err(|_| damaged())
}

fn utf8_path(path: &Path) -> Result<&str, ErrorSource> {
    path.to_str()
        .ok_or_else(|| format!("{} is not valid UTF-8", path.display()).into())
}

/// The stem levels of a deck as four comma separated numbers, in the order
/// drums, bass, other, vocals, or `None` for a deck that plays the whole
/// track.
fn stem_levels_to_text(levels: Option<[f32; 4]>) -> Option<String> {
    levels.map(|levels| {
        levels
            .iter()
            .map(|level| level.to_string())
            .collect::<Vec<_>>()
            .join(",")
    })
}

fn write_favorites(
    connection: &mut rusqlite::Connection,
    favorites: &StoredFavorites,
) -> Result<(), ErrorSource> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute("DELETE FROM favorite_tracks", [])?;
    transaction.execute("DELETE FROM favorite_transitions", [])?;
    transaction.execute("DELETE FROM favorite_mashups", [])?;
    for (position, entry) in favorites.tracks.iter().enumerate() {
        transaction.execute(
            "INSERT INTO favorite_tracks (position, content_hash, path) VALUES (?1, ?2, ?3)",
            params![
                position as i64,
                entry.content.as_bytes(),
                utf8_path(&entry.path)?
            ],
        )?;
    }
    for (position, transition) in favorites.transitions.iter().enumerate() {
        transaction.execute(
            "INSERT INTO favorite_transitions
                 (position, from_content_hash, from_path, to_content_hash, to_path, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                position as i64,
                transition.from.content.as_bytes(),
                utf8_path(&transition.from.path)?,
                transition.to.content.as_bytes(),
                utf8_path(&transition.to.path)?,
                transition.note,
            ],
        )?;
    }
    for (position, mashup) in favorites.mashups.iter().enumerate() {
        transaction.execute(
            "INSERT INTO favorite_mashups
                 (position, a_content_hash, a_path, b_content_hash, b_path, a_shift,
                  b_shift, a_stem_levels, b_stem_levels, a_start_seconds,
                  b_start_seconds, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                position as i64,
                mashup.a.content.as_bytes(),
                utf8_path(&mashup.a.path)?,
                mashup.b.content.as_bytes(),
                utf8_path(&mashup.b.path)?,
                i64::from(mashup.a_deck.shift_semitones),
                i64::from(mashup.b_deck.shift_semitones),
                stem_levels_to_text(mashup.a_deck.stem_levels),
                stem_levels_to_text(mashup.b_deck.stem_levels),
                mashup.a_deck.start_seconds,
                mashup.b_deck.start_seconds,
                mashup.note,
            ],
        )?;
    }
    transaction.commit()?;
    Ok(())
}

/// Follows a known safe metadata rewrite of the file at `path` in the
/// favorites, as [`PlaylistStore::rebind_rewritten_file`] does in the
/// playlists, inside its transaction. Returns each entry rebound, before
/// and after.
pub(crate) fn rebind_rewritten_favorites(
    transaction: &Transaction<'_>,
    path: &Path,
    before: ContentHash,
    after: ContentHash,
) -> Result<Vec<(PlaylistEntry, PlaylistEntry)>, ErrorSource> {
    let mut favorites = read_favorites(transaction)?;
    let mut changed = Vec::new();
    for entry in favorites.entries_mut() {
        let original = entry.clone();
        if entry.rebind_rewritten_file(path, before, after) {
            changed.push((original, entry.clone()));
        }
    }
    if changed.is_empty() {
        return Ok(changed);
    }
    for (position, entry) in favorites.tracks.iter().enumerate() {
        transaction.execute(
            "UPDATE favorite_tracks SET content_hash = ?1, path = ?2 WHERE position = ?3",
            params![
                entry.content.as_bytes(),
                utf8_path(&entry.path)?,
                position as i64
            ],
        )?;
    }
    for (position, transition) in favorites.transitions.iter().enumerate() {
        transaction.execute(
            "UPDATE favorite_transitions
             SET from_content_hash = ?1, from_path = ?2, to_content_hash = ?3, to_path = ?4
             WHERE position = ?5",
            params![
                transition.from.content.as_bytes(),
                utf8_path(&transition.from.path)?,
                transition.to.content.as_bytes(),
                utf8_path(&transition.to.path)?,
                position as i64
            ],
        )?;
    }
    for (position, mashup) in favorites.mashups.iter().enumerate() {
        transaction.execute(
            "UPDATE favorite_mashups
             SET a_content_hash = ?1, a_path = ?2, b_content_hash = ?3, b_path = ?4
             WHERE position = ?5",
            params![
                mashup.a.content.as_bytes(),
                utf8_path(&mashup.a.path)?,
                mashup.b.content.as_bytes(),
                utf8_path(&mashup.b.path)?,
                position as i64
            ],
        )?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoredPlaylist;
    use crate::cache::test_support::TemporaryFolder;

    fn entry(folder: &TemporaryFolder, name: &str, content: &str) -> PlaylistEntry {
        let path = folder.path().join(name);
        std::fs::write(&path, content).unwrap();
        PlaylistEntry::for_file(&path, None).unwrap()
    }

    fn store_path(folder: &TemporaryFolder) -> PathBuf {
        folder.path().join("data").join("playlists.sqlite3")
    }

    fn mashup(a: PlaylistEntry, b: PlaylistEntry) -> FavoriteMashup {
        FavoriteMashup {
            a,
            b,
            a_deck: SavedDeck {
                shift_semitones: 2,
                stem_levels: Some([1.0, 1.0, 1.0, 0.0]),
                start_seconds: 12.5,
            },
            b_deck: SavedDeck {
                shift_semitones: -1,
                stem_levels: None,
                start_seconds: 0.25,
            },
            note: Some("vocals on the drop".to_string()),
        }
    }

    /// A mashup with no shift, no stem levels and no start: a pair played
    /// as it was loaded.
    fn plain_mashup(a: PlaylistEntry, b: PlaylistEntry) -> FavoriteMashup {
        FavoriteMashup {
            a,
            b,
            a_deck: SavedDeck {
                shift_semitones: 0,
                stem_levels: None,
                start_seconds: 0.0,
            },
            b_deck: SavedDeck {
                shift_semitones: 0,
                stem_levels: None,
                start_seconds: 0.0,
            },
            note: None,
        }
    }

    #[test]
    fn favorites_come_back_in_order_beside_the_playlists() {
        let folder = TemporaryFolder::new();
        let first = entry(&folder, "first.mp3", "one");
        let second = entry(&folder, "second.mp3", "two");
        let favorites = StoredFavorites {
            tracks: vec![second.clone(), first.clone()],
            transitions: vec![FavoriteTransition {
                from: first.clone(),
                to: second.clone(),
                note: Some("bring the bass in on the drop".to_string()),
            }],
            mashups: Vec::new(),
        };
        let playlist = StoredPlaylist {
            name: "Set".to_string(),
            label: None,
            entries: vec![first.clone()],
        };
        let mut store = PlaylistStore::open(&store_path(&folder)).unwrap();
        store.save(std::slice::from_ref(&playlist)).unwrap();
        store.save_favorites(&favorites).unwrap();
        drop(store);

        let store = PlaylistStore::open(&store_path(&folder)).unwrap();
        assert_eq!(store.load_favorites().unwrap(), favorites);
        assert_eq!(store.load().unwrap(), [playlist]);
    }

    #[test]
    fn a_saved_mashup_comes_back_with_its_shifts_stem_levels_and_starts() {
        let folder = TemporaryFolder::new();
        let first = entry(&folder, "first.mp3", "one");
        let second = entry(&folder, "second.mp3", "two");
        let favorites = StoredFavorites {
            tracks: Vec::new(),
            transitions: Vec::new(),
            mashups: vec![
                mashup(first.clone(), second.clone()),
                plain_mashup(second.clone(), first.clone()),
            ],
        };
        let mut store = PlaylistStore::open(&store_path(&folder)).unwrap();
        store.save_favorites(&favorites).unwrap();
        drop(store);

        let store = PlaylistStore::open(&store_path(&folder)).unwrap();
        let kept = store.load_favorites().unwrap();
        assert_eq!(kept, favorites);
        assert_eq!(
            kept.mashups[0].a_deck.stem_levels,
            Some([1.0, 1.0, 1.0, 0.0])
        );
        assert_eq!(kept.mashups[0].b_deck.stem_levels, None);
    }

    #[test]
    fn a_database_of_version_three_gains_empty_mashups_and_keeps_its_favorites() {
        let folder = TemporaryFolder::new();
        let path = store_path(&folder);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let favorite = entry(&folder, "track.mp3", "audio");
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .execute_batch(crate::playlists::first_migration_for_tests())
            .unwrap();
        connection.execute_batch(FAVORITES_MIGRATION).unwrap();
        connection
            .execute(
                "INSERT INTO favorite_tracks (position, content_hash, path) VALUES (0, ?1, ?2)",
                params![favorite.content.as_bytes(), favorite.path.to_str().unwrap()],
            )
            .unwrap();
        connection.pragma_update(None, "user_version", 2).unwrap();
        drop(connection);

        let mut store = PlaylistStore::open(&path).unwrap();
        let kept = store.load_favorites().unwrap();
        assert_eq!(kept.tracks, std::slice::from_ref(&favorite));
        assert!(kept.mashups.is_empty());
        store
            .save_favorites(&StoredFavorites {
                tracks: Vec::new(),
                transitions: Vec::new(),
                mashups: vec![plain_mashup(
                    favorite.clone(),
                    entry(&folder, "other.mp3", "other"),
                )],
            })
            .unwrap();
        assert_eq!(
            store.load_favorites().unwrap().mashups[0].a,
            favorite,
            "the table the older database gains is used"
        );
        let version: u32 = store
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, crate::playlists::SCHEMA_VERSION);
    }

    #[test]
    fn a_saved_mashup_follows_a_moved_file_and_a_tag_write() {
        let folder = TemporaryFolder::new();
        let written = entry(&folder, "written.mp3", "before");
        let other = entry(&folder, "other.mp3", "other");
        let mut store = PlaylistStore::open(&store_path(&folder)).unwrap();
        store
            .save_favorites(&StoredFavorites {
                tracks: Vec::new(),
                transitions: Vec::new(),
                mashups: vec![mashup(written.clone(), other.clone())],
            })
            .unwrap();
        let moved = folder.path().join("moved").join("written.mp3");
        std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
        std::fs::rename(&written.path, &moved).unwrap();
        std::fs::write(&moved, "after").unwrap();
        let after = ContentHash::of_file(&moved).unwrap();

        let changed = store
            .rebind_rewritten_file(&moved, written.content, after)
            .unwrap();
        assert_eq!(changed.len(), 1);
        let kept = store.load_favorites().unwrap();
        assert_eq!(
            kept.mashups[0].a.path, moved,
            "a saved mashup follows the file its deck A was set with"
        );
        assert_eq!(kept.mashups[0].a.content, after);
        assert_eq!(kept.mashups[0].b, other);
        assert_eq!(kept.mashups[0].a_deck.start_seconds, 12.5);
        assert_eq!(kept.mashups[0].note.as_deref(), Some("vocals on the drop"));
    }

    #[test]
    fn a_database_of_version_one_gains_empty_favorites_and_keeps_its_playlists() {
        let folder = TemporaryFolder::new();
        let path = store_path(&folder);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection
            .execute_batch(crate::playlists::first_migration_for_tests())
            .unwrap();
        connection
            .execute(
                "INSERT INTO playlists (position, name, label) VALUES (0, 'Old', NULL)",
                [],
            )
            .unwrap();
        connection.pragma_update(None, "user_version", 1).unwrap();
        drop(connection);

        let mut store = PlaylistStore::open(&path).unwrap();
        assert_eq!(store.load().unwrap()[0].name, "Old");
        assert_eq!(store.load_favorites().unwrap(), StoredFavorites::default());
        let favorite = entry(&folder, "track.mp3", "audio");
        store
            .save_favorites(&StoredFavorites {
                tracks: vec![favorite.clone()],
                transitions: Vec::new(),
                mashups: Vec::new(),
            })
            .unwrap();
        assert_eq!(store.load_favorites().unwrap().tracks, [favorite]);
        let version: u32 = store
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, crate::playlists::SCHEMA_VERSION);
    }

    #[test]
    fn a_tag_write_moves_starred_tracks_and_both_sides_of_a_transition() {
        let folder = TemporaryFolder::new();
        let written = entry(&folder, "written.mp3", "before");
        let other = entry(&folder, "other.mp3", "other");
        let mut store = PlaylistStore::open(&store_path(&folder)).unwrap();
        store
            .save_favorites(&StoredFavorites {
                tracks: vec![written.clone(), other.clone()],
                transitions: vec![
                    FavoriteTransition {
                        from: written.clone(),
                        to: other.clone(),
                        note: None,
                    },
                    FavoriteTransition {
                        from: other.clone(),
                        to: written.clone(),
                        note: Some("kept".to_string()),
                    },
                ],
                mashups: Vec::new(),
            })
            .unwrap();
        std::fs::write(&written.path, "after").unwrap();
        let after = ContentHash::of_file(&written.path).unwrap();

        let changed = store
            .rebind_rewritten_file(&written.path, written.content, after)
            .unwrap();
        assert_eq!(changed.len(), 3);
        let favorites = store.load_favorites().unwrap();
        assert_eq!(favorites.tracks[0].content, after);
        assert_eq!(favorites.tracks[1], other);
        assert_eq!(favorites.transitions[0].from.content, after);
        assert_eq!(favorites.transitions[0].to, other);
        assert_eq!(favorites.transitions[1].to.content, after);
        assert_eq!(favorites.transitions[1].note.as_deref(), Some("kept"));
    }
}
