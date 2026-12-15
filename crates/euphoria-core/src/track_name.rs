// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use symphonia::core::meta::{MetadataRevision, RawTagSubField, StandardTag, Tag};

use crate::error::{DecodeFailure, EuphoriaError};
use crate::tag_key::TagKey;

/// Longer `INFO` values are skipped. Real titles and artist names are far
/// shorter, and the size field of a damaged file can claim gigabytes.
const LONGEST_INFO_VALUE: u32 = 4096;

/// The `INFO` values that store a title, an artist, an album and a key.
const TITLE_ID: [u8; 4] = *b"INAM";
const COMMENT_ID: [u8; 4] = *b"ICMT";
const YEAR_ID: [u8; 4] = *b"ICRD";
const ARTIST_ID: [u8; 4] = *b"IART";
const ALBUM_ID: [u8; 4] = *b"IPRD";
const KEY_ID: [u8; 4] = *b"IPRE";

/// The raw names under which file formats store a key: TKEY in ID3,
/// `INITIALKEY` or `KEY` in Vorbis comments, and the `initialkey` or `KEY`
/// freeform atoms of MP4, which are named after their last part.
const KEY_FIELD_NAMES: [&str; 3] = ["initialkey", "key", "tkey"];

/// The raw names under which file formats store a label: TPUB in ID3,
/// `LABEL` or `ORGANIZATION` in Vorbis comments, and the label, publisher
/// and `LABEL` freeform atoms of MP4, which are named after their last part.
const LABEL_FIELD_NAMES: [&str; 4] = ["label", "publisher", "organization", "tpub"];

/// What a file's own tags say about the track.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackName {
    /// The track title, or `None` when the file has none.
    pub title: Option<String>,
    /// The artist, or `None` when the file has none.
    pub artist: Option<String>,
    /// The album, or `None` when the file has none.
    pub album: Option<String>,
    /// The key field of the tags, or `None` when the file has none or it is
    /// empty. A field whose text is not a key is kept with no key, so that
    /// it can be reported.
    pub key: Option<TagKey>,
    /// The genre, or `None` when the file has none.
    pub genre: Option<String>,
    /// The year: the first four digit year found in the date field of the
    /// tags, or `None` when there is no date or no year in it.
    pub year: Option<u16>,
    /// The label, or `None` when the file has none.
    pub label: Option<String>,
    /// The comment, or `None` when the file has none. An ID3 comment with a
    /// description, such as the iTunes normalisation ones, is skipped.
    pub comment: Option<String>,
}

/// Reads the title, artist, album, genre, key, year, label and comment stored
/// in an audio file, without decoding its audio.
///
/// Reads ID3v2 and ID3v1 tags (MP3, and the ID3 chunk of AIFF files), Vorbis
/// comments (FLAC), MP4 metadata (M4A) and the `INFO` list of WAV files. Of the
/// ID3 chunk of a WAV file only the key is read. When a file carries several
/// kinds of tags, the first one in the file that has the value wins. A value
/// that is empty or only white space counts as missing. The key field is parsed
/// with [`crate::Key::parse_file_key`]; when a file has several key fields, the
/// first one that names a key wins over text that does not. The year is the
/// first four digit year found in the date field of the tags.
///
/// # Errors
///
/// Returns [`EuphoriaError::Missing`] when the file is not there,
/// [`EuphoriaError::Open`] when it cannot be opened, and
/// [`EuphoriaError::Decode`] when it is not an audio file the decoder
/// recognises or reading it fails partway.
pub fn read_track_name(path: &Path) -> Result<TrackName, EuphoriaError> {
    let mut format = crate::audio::open_format(path)?;
    let mut metadata = format.metadata();
    let mut tags = TrackName::default();
    loop {
        if let Some(revision) = metadata.current() {
            fill_from_revision(&mut tags, revision);
        }
        if metadata.pop().is_none() {
            break;
        }
    }
    let any_missing = [
        tags.title.is_none(),
        tags.artist.is_none(),
        tags.album.is_none(),
        tags.key.is_none(),
        tags.year.is_none(),
        tags.label.is_none(),
        tags.comment.is_none(),
    ]
    .into_iter()
    .any(|missing| missing);
    if any_missing {
        fill_from_wav_info_list(&mut tags, path)?;
    }
    if tags
        .key
        .as_ref()
        .is_none_or(|tag_key| tag_key.key.is_none())
        && is_wav(path)
    {
        fill_key_from_wav_id3_chunk(&mut tags, path);
    }
    Ok(tags)
}

fn is_wav(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"))
}

/// Fills the key from the ID3 chunk of a WAV file, where Euphoria, rekordbox
/// and Mixed In Key write it and which the decoder does not read. A chunk
/// that cannot be read leaves the key missing rather than failing the
/// title and artist already read.
fn fill_key_from_wav_id3_chunk(tags: &mut TrackName, path: &Path) {
    if let Ok(Some(text)) = crate::tags::read_tags(path).map(|track_tags| track_tags.key) {
        fill_key(&mut tags.key, &text);
    }
}

fn fill_from_revision(tags: &mut TrackName, revision: &MetadataRevision) {
    let media_tags = revision.media.tags.iter();
    let track_tags = revision
        .per_track
        .iter()
        .flat_map(|per_track| per_track.metadata.tags.iter());
    for tag in media_tags.chain(track_tags) {
        fill_from_tag(tags, tag);
    }
}

fn fill_from_tag(tags: &mut TrackName, tag: &Tag) {
    if let Some(StandardTag::TrackTitle(title)) = &tag.std {
        fill_slot(&mut tags.title, title);
    }
    if let Some(StandardTag::Artist(artist)) = &tag.std {
        fill_slot(&mut tags.artist, artist);
    }
    if let Some(StandardTag::Album(album)) = &tag.std {
        fill_slot(&mut tags.album, album);
    }
    if let Some(StandardTag::Genre(genre)) = &tag.std {
        fill_slot(&mut tags.genre, genre);
    }
    if let Some(StandardTag::RecordingDate(date)) = &tag.std {
        fill_year(&mut tags.year, date);
    }
    if let Some(StandardTag::Label(label)) = &tag.std {
        fill_slot(&mut tags.label, label);
    } else if is_label_field(&tag.raw.key) {
        fill_slot(&mut tags.label, &tag.raw.value.to_string());
    }
    if let Some(StandardTag::Comment(comment)) = &tag.std
        && !tag
            .raw
            .sub_fields
            .as_deref()
            .is_some_and(has_described_comment)
    {
        fill_slot(&mut tags.comment, comment);
    }
    if let Some(StandardTag::InitialKey(key)) = &tag.std {
        fill_key(&mut tags.key, key);
    } else if is_key_field(&tag.raw.key) {
        fill_key(&mut tags.key, &tag.raw.value.to_string());
    }
}

/// True when the sub-fields of an ID3 comment name a description: symphonia
/// lists the language first and the description when the frame carries one,
/// so an iTunes comment such as iTunNORM has a description and a plain one
/// does not.
fn has_described_comment(sub_fields: &[RawTagSubField]) -> bool {
    sub_fields
        .iter()
        .any(|sub_field| sub_field.field == "SHORT_DESCRIPTION")
}

/// True when `raw_name` is a label field: TPUB in ID3, the label and
/// publisher atoms of MP4, and LABEL or ORGANIZATION in Vorbis comments.
/// Compared by its part after the last colon so that MP4 freeform atoms
/// such as `com.apple.itunes:mtp:LABEL` match.
fn is_label_field(raw_name: &str) -> bool {
    let name = raw_name.rsplit(':').next().unwrap_or(raw_name);
    LABEL_FIELD_NAMES
        .iter()
        .any(|field| name.eq_ignore_ascii_case(field))
}

/// Keeps the first four digit year of `value`, when one is found and the
/// slot is still empty. A longer run of digits, such as the day of a
/// date written without separators, is not a year.
fn fill_year(slot: &mut Option<u16>, value: &str) {
    if slot.is_some() {
        return;
    }
    *slot = value
        .split(|character: char| !character.is_ascii_digit())
        .find(|run| run.len() == 4)
        .and_then(|run| run.parse().ok());
}

/// True when `raw_name` is a key field, compared by its part after the last
/// colon so that MP4 freeform atoms match.
fn is_key_field(raw_name: &str) -> bool {
    let name = raw_name.rsplit(':').next().unwrap_or(raw_name);
    KEY_FIELD_NAMES
        .iter()
        .any(|field| name.eq_ignore_ascii_case(field))
}

fn fill_slot(slot: &mut Option<String>, value: &str) {
    let value = value.trim();
    if slot.is_none() && !value.is_empty() {
        *slot = Some(value.to_string());
    }
}

/// Keeps the key field of `value` unless the slot already names a key.
fn fill_key(slot: &mut Option<TagKey>, value: &str) {
    let has_key = slot.as_ref().is_some_and(|tag_key| tag_key.key.is_some());
    if has_key {
        return;
    }
    if let Some(tag_key) = TagKey::from_text(value)
        && (slot.is_none() || tag_key.key.is_some())
    {
        *slot = Some(tag_key);
    }
}

/// Fills what is still missing from the `INFO` list of a WAV file. Symphonia
/// parses that list and then drops it, so it is read here. Files that are not
/// WAV are left alone.
fn fill_from_wav_info_list(tags: &mut TrackName, path: &Path) -> Result<(), EuphoriaError> {
    let file = File::open(path).map_err(|source| EuphoriaError::Open {
        path: path.to_path_buf(),
        source,
    })?;
    read_wav_info_list(tags, &mut BufReader::new(file)).map_err(|error| EuphoriaError::Decode {
        path: path.to_path_buf(),
        failure: DecodeFailure::Read,
        source: Some(Box::new(error)),
    })
}

/// Walks the chunks of a WAV file up to its first `INFO` list. A file that
/// ends inside a chunk gives what was read before the cut.
fn read_wav_info_list(tags: &mut TrackName, reader: &mut (impl Read + Seek)) -> io::Result<()> {
    match walk_wav_chunks(tags, reader) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(()),
        outcome => outcome,
    }
}

fn walk_wav_chunks(tags: &mut TrackName, reader: &mut (impl Read + Seek)) -> io::Result<()> {
    let mut file_header = [0_u8; 12];
    reader.read_exact(&mut file_header)?;
    if &file_header[..4] != b"RIFF" || &file_header[8..] != b"WAVE" {
        return Ok(());
    }
    loop {
        let (chunk_id, chunk_size) = read_chunk_header(reader)?;
        let mut unread = padded(chunk_size);
        if &chunk_id == b"LIST" && chunk_size >= 4 {
            let mut list_kind = [0_u8; 4];
            reader.read_exact(&mut list_kind)?;
            unread -= 4;
            if &list_kind == b"INFO" {
                return read_info_values(tags, reader, unread);
            }
        }
        reader.seek(SeekFrom::Current(unread))?;
    }
}

fn read_info_values(
    tags: &mut TrackName,
    reader: &mut (impl Read + Seek),
    list_size: i64,
) -> io::Result<()> {
    let mut unread = list_size;
    while unread >= 8 {
        let (value_id, value_size) = read_chunk_header(reader)?;
        unread -= 8 + padded(value_size);
        let value_is_long = value_size > LONGEST_INFO_VALUE;
        let is_wanted =
            [TITLE_ID, ARTIST_ID, ALBUM_ID, KEY_ID, COMMENT_ID, YEAR_ID].contains(&value_id);
        if is_wanted && !value_is_long {
            let mut value = vec![0_u8; padded(value_size) as usize];
            reader.read_exact(&mut value)?;
            value.truncate(value_size as usize);
            let text = info_text(&value);
            if value_id == TITLE_ID {
                fill_slot(&mut tags.title, &text);
            } else if value_id == ARTIST_ID {
                fill_slot(&mut tags.artist, &text);
            } else if value_id == ALBUM_ID {
                fill_slot(&mut tags.album, &text);
            } else if value_id == COMMENT_ID {
                fill_slot(&mut tags.comment, &text);
            } else if value_id == YEAR_ID {
                fill_year(&mut tags.year, &text);
            } else {
                fill_key(&mut tags.key, &text);
            }
            continue;
        }
        reader.seek(SeekFrom::Current(padded(value_size)))?;
    }
    Ok(())
}

fn read_chunk_header(reader: &mut impl Read) -> io::Result<([u8; 4], u32)> {
    let mut chunk_id = [0_u8; 4];
    let mut chunk_size = [0_u8; 4];
    reader.read_exact(&mut chunk_id)?;
    reader.read_exact(&mut chunk_size)?;
    Ok((chunk_id, u32::from_le_bytes(chunk_size)))
}

/// A chunk's size on disk: chunks are padded to an even number of bytes.
fn padded(chunk_size: u32) -> i64 {
    i64::from(chunk_size) + i64::from(chunk_size % 2)
}

/// The text of an `INFO` value, which ends at its first zero byte. The format
/// names no encoding: UTF-8 is tried first, and anything else is read as
/// Latin-1, the usual alternative.
fn info_text(value: &[u8]) -> String {
    let end = value
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(value.len());
    let value = &value[..end];
    match std::str::from_utf8(value) {
        Ok(text) => text.to_string(),
        Err(_) => value.iter().copied().map(char::from).collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::key::{Key, Mode};
    use symphonia::core::meta::{RawTag, RawTagSubField, RawValue};

    fn chunk(chunk_id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = chunk_id.to_vec();
        bytes.extend((body.len() as u32).to_le_bytes());
        bytes.extend(body);
        if body.len() % 2 == 1 {
            bytes.push(0);
        }
        bytes
    }

    fn wav(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = chunks.concat();
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((body.len() as u32 + 4).to_le_bytes());
        bytes.extend(b"WAVE");
        bytes.extend(body);
        bytes
    }

    fn info_list(values: &[Vec<u8>]) -> Vec<u8> {
        let mut body = b"INFO".to_vec();
        body.extend(values.concat());
        chunk(b"LIST", &body)
    }

    fn tags_of(file: Vec<u8>) -> TrackName {
        let mut tags = TrackName::default();
        read_wav_info_list(&mut tags, &mut Cursor::new(file)).unwrap();
        tags
    }

    #[test]
    fn reads_an_info_list_that_follows_the_samples() {
        let file = wav(&[
            chunk(b"fmt ", &[0; 16]),
            chunk(b"data", &[128; 7]),
            chunk(b"LIST", b"adtlignored"),
            info_list(&[
                chunk(b"ISFT", b"Some encoder\0"),
                chunk(b"IART", b"Saffron\0"),
                chunk(b"INAM", b"Low Tide\0\0"),
                chunk(b"IPRD", b"Harbour Lights\0"),
            ]),
        ]);
        assert_eq!(
            tags_of(file),
            TrackName {
                title: Some("Low Tide".to_string()),
                artist: Some("Saffron".to_string()),
                album: Some("Harbour Lights".to_string()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn reads_text_that_is_not_utf8_as_latin_1() {
        let file = wav(&[info_list(&[
            chunk(b"INAM", b"D\xE9j\xE0 Vu"),
            chunk(b"IART", "Beyoncé".as_bytes()),
        ])]);
        let tags = tags_of(file);
        assert_eq!(tags.title.as_deref(), Some("Déjà Vu"));
        assert_eq!(tags.artist.as_deref(), Some("Beyoncé"));
    }

    #[test]
    fn keeps_values_found_earlier_and_skips_blank_and_oversized_ones() {
        let oversized = vec![b'a'; LONGEST_INFO_VALUE as usize + 1];
        let file = wav(&[info_list(&[
            chunk(b"INAM", b"From the list"),
            chunk(b"IART", &oversized),
            chunk(b"IART", b"  \0"),
        ])]);
        let mut tags = TrackName {
            title: Some("From ID3".to_string()),
            artist: None,
            ..Default::default()
        };
        read_wav_info_list(&mut tags, &mut Cursor::new(file)).unwrap();
        assert_eq!(tags.title.as_deref(), Some("From ID3"));
        assert_eq!(tags.artist, None);
    }

    #[test]
    fn a_wav_without_an_info_list_and_a_file_that_is_not_wav_have_no_tags() {
        let untagged = wav(&[chunk(b"fmt ", &[0; 16]), chunk(b"data", &[128; 8])]);
        assert_eq!(tags_of(untagged), TrackName::default());
        let not_wav = b"fLaC and then twelve bytes or more".to_vec();
        assert_eq!(tags_of(not_wav), TrackName::default());
    }

    #[test]
    fn a_file_cut_inside_a_value_keeps_the_values_before_the_cut() {
        let mut file = wav(&[info_list(&[
            chunk(b"IART", b"Saffron\0"),
            chunk(b"INAM", b"Low Tide"),
        ])]);
        file.truncate(file.len() - 3);
        let tags = tags_of(file);
        assert_eq!(tags.artist.as_deref(), Some("Saffron"));
        assert_eq!(tags.title, None);
    }

    #[test]
    fn an_info_list_key_is_read_and_parsed() {
        let file = wav(&[info_list(&[
            chunk(b"INAM", b"Low Tide\0"),
            chunk(b"IPRE", b"8A 114\0"),
        ])]);
        let key = tags_of(file).key.unwrap();
        assert_eq!(key.text, "8A 114");
        assert_eq!(key.key, Some(Key::new(9, Mode::Minor)));
    }

    #[test]
    fn a_blank_info_list_key_counts_as_missing() {
        let file = wav(&[info_list(&[chunk(b"IPRE", b"  \0")])]);
        assert_eq!(tags_of(file).key, None);
    }

    #[test]
    fn an_unreadable_info_list_key_is_kept_without_a_key() {
        let file = wav(&[info_list(&[chunk(b"IPRE", b"no key here\0")])]);
        let key = tags_of(file).key.unwrap();
        assert_eq!(key.text, "no key here");
        assert_eq!(key.key, None);
    }

    #[test]
    fn an_oversized_info_list_key_is_skipped() {
        let oversized = vec![b'a'; LONGEST_INFO_VALUE as usize + 1];
        let file = wav(&[info_list(&[chunk(b"IPRE", &oversized)])]);
        assert_eq!(tags_of(file).key, None);
    }

    /// A tag as symphonia hands one to the reader: a standard tag, and the
    /// raw name and value behind it.
    fn raw_tag(std: Option<StandardTag>, key: &str, value: &str) -> Tag {
        Tag::new_from_parts(key.to_string(), RawValue::from(value.to_string()), std)
    }

    fn year_of(value: &str) -> Option<u16> {
        let mut slot = None;
        fill_year(&mut slot, value);
        slot
    }

    #[test]
    fn the_first_four_digit_year_of_a_date_is_the_year() {
        assert_eq!(year_of("2019-05-04"), Some(2019));
        assert_eq!(year_of("1994"), Some(1994));
        assert_eq!(year_of("Recorded in 2021 at night"), Some(2021));
        assert_eq!(year_of("12/03/1977"), Some(1977));
        assert_eq!(year_of("été 2021"), Some(2021));
        assert_eq!(year_of("no year here"), None);
        assert_eq!(year_of(""), None);
        assert_eq!(year_of("20210"), None, "five digits are not a year");
    }

    #[test]
    fn a_year_already_found_is_not_replaced() {
        let mut slot = Some(1994);
        fill_year(&mut slot, "2019-05-04");
        assert_eq!(slot, Some(1994));
    }
    #[test]
    fn a_date_field_sets_the_year_the_first_time() {
        let mut tags = TrackName::default();
        fill_from_tag(
            &mut tags,
            &raw_tag(
                Some(StandardTag::RecordingDate("2007-11-03".to_string().into())),
                "TDRC",
                "2007-11-03",
            ),
        );
        fill_from_tag(
            &mut tags,
            &raw_tag(
                Some(StandardTag::RecordingDate("2019-01-01".to_string().into())),
                "TYER",
                "2019",
            ),
        );
        assert_eq!(tags.year, Some(2007), "the first date wins");
    }

    #[test]
    fn a_label_field_sets_the_label_whatever_its_name() {
        let mut tags = TrackName::default();
        fill_from_tag(
            &mut tags,
            &raw_tag(
                Some(StandardTag::Label("Night Waves".to_string().into())),
                "TPUB",
                "Night Waves",
            ),
        );
        fill_from_tag(
            &mut tags,
            &raw_tag(None, "com.apple.itunes:mtp:LABEL", "Ignored"),
        );
        assert_eq!(tags.label.as_deref(), Some("Night Waves"));

        let mut other = TrackName::default();
        fill_from_tag(&mut other, &raw_tag(None, "ORGANIZATION", "Deep Sound"));
        assert_eq!(other.label.as_deref(), Some("Deep Sound"));

        let mut freeform = TrackName::default();
        fill_from_tag(
            &mut freeform,
            &raw_tag(None, "com.apple.itunes:mtp:LABEL", "Freeform Label"),
        );
        assert_eq!(freeform.label.as_deref(), Some("Freeform Label"));
        assert!(!is_label_field("TIT1"));
        assert!(!is_label_field("ITUNNORM"));
    }

    #[test]
    fn a_plain_comment_is_kept_and_a_described_one_is_skipped() {
        let plain = Tag::new_std(
            RawTag::new_with_sub_fields(
                "COMM".to_string(),
                RawValue::from("warm up".to_string()),
                Box::new([RawTagSubField::new("LANGUAGE", "eng".to_string())]),
            ),
            StandardTag::Comment("warm up".to_string().into()),
        );
        let itunes = Tag::new_std(
            RawTag::new_with_sub_fields(
                "COMM".to_string(),
                RawValue::from(" 0000".to_string()),
                Box::new([
                    RawTagSubField::new("LANGUAGE", "eng".to_string()),
                    RawTagSubField::new("SHORT_DESCRIPTION", "iTunNORM".to_string()),
                ]),
            ),
            StandardTag::Comment(" 0000".to_string().into()),
        );
        let mut tags = TrackName::default();
        fill_from_tag(&mut tags, &itunes);
        assert_eq!(tags.comment, None, "an iTunes comment is not a comment");
        fill_from_tag(&mut tags, &plain);
        assert_eq!(tags.comment.as_deref(), Some("warm up"));

        let first = Tag::new_std(
            RawTag::new("COMM".to_string(), RawValue::from("first".to_string())),
            StandardTag::Comment("first".to_string().into()),
        );
        fill_from_tag(&mut tags, &first);
        assert_eq!(tags.comment.as_deref(), Some("warm up"), "the first wins");
    }

    #[test]
    fn an_info_list_reads_a_comment_and_a_date() {
        let file = wav(&[info_list(&[
            chunk(b"ICMT", b"warm up\0"),
            chunk(b"ICRD", b"1998-06-01\0"),
        ])]);
        let tags = tags_of(file);
        assert_eq!(tags.comment.as_deref(), Some("warm up"));
        assert_eq!(tags.year, Some(1998));
    }
}
