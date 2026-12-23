// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The key and energy label, such as "8A - Energy 7", that goes into a
//! comment, a grouping, a title or an artist next to the text the field
//! already holds.
//!
//! The label has the form Mixed In Key users know, so that their DJ
//! software sorts and searches it the way they are used to. That form
//! carries no marker, so a label written earlier is recognised by its
//! shape alone, and the rules for that are strict: text that merely looks
//! similar is the user's own and is kept.

use crate::key::Key;

use super::{KeyNotation, LabelContent, TagValues, TagWriteOptions};

/// What separates the parts of a label, and the label from the text next
/// to it.
const SEPARATOR: &str = " - ";
const ENERGY_WORD: &str = "Energy ";
const HIGHEST_CAMELOT_NUMBER: u32 = 12;
const HIGHEST_ENERGY: u32 = 10;

/// Where the key and energy label is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum LabelPlacement {
    /// In front of the title: "8A - Energy 7 - Title". The title is what
    /// a DJ program shows as the track's name, so this is where the key
    /// and the energy are read at a glance.
    TitleStart,
    /// After the title: "Title - 8A - Energy 7".
    TitleEnd,
    /// In front of the artist: "8A - Energy 7 - Artist".
    ArtistStart,
    /// In front of the comment: "8A - Energy 7 - the comment".
    #[default]
    CommentStart,
    /// After the comment: "the comment - 8A - Energy 7".
    CommentEnd,
    /// The comment becomes only the label: whatever text the comment
    /// held is replaced.
    CommentReplace,
    /// In front of the grouping.
    Grouping,
    /// Nowhere. The comment and the grouping are left alone.
    None,
}

impl LabelPlacement {
    /// True when an export to a DJ program can write this placement. An
    /// exported library shows its own title and artist columns, so the
    /// exports write only the comment and the grouping placements.
    pub(crate) const fn is_supported_by_exports(self) -> bool {
        matches!(
            self,
            LabelPlacement::CommentStart
                | LabelPlacement::CommentEnd
                | LabelPlacement::CommentReplace
                | LabelPlacement::Grouping
                | LabelPlacement::None
        )
    }

    /// The placement names an export to a DJ program accepts, for its
    /// error messages.
    pub(crate) const fn supported_export_names() -> &'static str {
        "comment-start, comment-end, comment-replace, grouping or none"
    }
}

/// The key spelled for the key field and for a label: Camelot and Open
/// Key numbers from 1 to 9 take a leading zero, so that "05A", when
/// [`KeyNotation::spell_padded`] asks for it.
impl KeyNotation {
    /// The key written in this notation, with a leading zero on the
    /// numbers 1 to 9 so that text sorting keeps them together.
    pub fn spell_padded(self, key: Key) -> String {
        let text = self.spell(key);
        let single_digit_number = text.len() == 2 && text.as_bytes()[0].is_ascii_digit();
        if matches!(self, KeyNotation::Camelot | KeyNotation::OpenKey) && single_digit_number {
            format!("0{text}")
        } else {
            text
        }
    }
}

/// The label the options ask for, from `values`: the parts the content
/// says, each spelled the way the matching field is. `None` when the
/// content has nothing to show, which is a key-only or key-and-energy
/// content on a track with no key and an energy-only content on a track
/// with no energy rating. The tempo, when the content names it, is
/// written as a whole number, like the tempo field.
pub(crate) fn label_text(values: TagValues, options: &TagWriteOptions) -> Option<String> {
    let notation = options.label_notation.unwrap_or(options.key_notation);
    let spelled = |key: Key| match options.pad_camelot {
        true => notation.spell_padded(key),
        false => notation.spell(key),
    };
    let key = match (values.key, options.label_content) {
        (
            Some(key),
            LabelContent::Key | LabelContent::KeyAndEnergy | LabelContent::KeyTempoAndEnergy,
        ) => Some(spelled(key)),
        (Some(_), LabelContent::Energy) | (None, _) => None,
    };
    let tempo = match (values.bpm, options.label_content) {
        (Some(bpm), LabelContent::KeyTempoAndEnergy) if bpm.is_finite() && bpm > 0.0 => {
            Some(format!("{:.0}", bpm.round()))
        }
        _ => None,
    };
    let energy = match (values.energy, options.label_content) {
        (
            Some(energy),
            LabelContent::KeyAndEnergy | LabelContent::Energy | LabelContent::KeyTempoAndEnergy,
        ) => Some(format!("{ENERGY_WORD}{energy}")),
        (None, _) | (Some(_), LabelContent::Key) => None,
    };
    // A key-only content on a track with no key falls back to the tempo
    // when the content names one, and to the energy when it does not.
    let key = match (&key, tempo.as_ref()) {
        (None, Some(tempo)) => Some(tempo.clone()),
        _ => key,
    };
    let joined = [key, tempo, energy]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(SEPARATOR);
    (!joined.is_empty()).then_some(joined)
}

/// The length of a whole number from 1 to `highest` at the start of
/// `text`, written without a leading zero.
fn number_length(text: &str, highest: u32) -> Option<usize> {
    let length = text.bytes().take_while(u8::is_ascii_digit).count();
    let digits = &text[..length];
    let is_in_range = !digits.starts_with('0')
        && digits
            .parse::<u32>()
            .is_ok_and(|number| (1..=highest).contains(&number));
    is_in_range.then_some(length)
}

/// The number of digits at the start of `text`, and the value they hold
/// without a leading zero.
fn digit_count(text: &str) -> Option<(usize, u32)> {
    let length = text.bytes().take_while(u8::is_ascii_digit).count();
    let digits = &text[..length];
    let unpadded = digits.strip_prefix('0').unwrap_or(digits);
    let value = unpadded.parse().ok()?;
    let is_at_least_one_digit = length > 0;
    is_at_least_one_digit.then_some((length, value))
}

/// The length of a Camelot code such as "8A", "12B" or a zero padded
/// "05A" at the start of `text`. At most two digits are a Camelot
/// number, so "008A" and "005A" are the user's own text.
fn camelot_length(text: &str) -> Option<usize> {
    let (digits, number) = digit_count(text)?;
    let is_in_range = digits <= 2 && (1..=HIGHEST_CAMELOT_NUMBER).contains(&number);
    let has_letter = matches!(text.as_bytes().get(digits), Some(b'A' | b'B'));
    (is_in_range && has_letter).then_some(digits + 1)
}

/// The length of a short musical key name such as "Am", "F#" or "Bbm" at
/// the start of `text`.
fn musical_key_length(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if !matches!(bytes.first(), Some(b'A'..=b'G')) {
        return None;
    }
    let mut length = 1;
    if matches!(bytes.get(length), Some(b'b' | b'#')) {
        length += 1;
    }
    if bytes.get(length) == Some(&b'm') {
        length += 1;
    }
    Some(length)
}

/// The length of an Open Key code such as "1m", "12d" or a zero padded
/// "01m" at the start of `text`.
fn open_key_length(text: &str) -> Option<usize> {
    let (digits, number) = digit_count(text)?;
    let is_in_range = digits <= 2 && (1..=HIGHEST_CAMELOT_NUMBER).contains(&number);
    let has_letter = matches!(text.as_bytes().get(digits), Some(b'm' | b'd'));
    (is_in_range && has_letter).then_some(digits + 1)
}

/// The length of "Energy 7" at the start of `text`.
fn energy_length(text: &str) -> Option<usize> {
    let number = text.strip_prefix(ENERGY_WORD)?;
    Some(ENERGY_WORD.len() + number_length(number, HIGHEST_ENERGY)?)
}

/// The length of a tempo part of a label, the whole number the tempo
/// field holds, at the start of `text`.
fn tempo_length(text: &str) -> Option<usize> {
    let length = text.bytes().take_while(u8::is_ascii_digit).count();
    let digits = &text[..length];
    let unpadded = digits.strip_prefix('0').unwrap_or(digits);
    let is_a_tempo = !digits.is_empty()
        && digits.len() <= 4
        && unpadded
            .parse::<u32>()
            .is_ok_and(|tempo| (30..1000).contains(&tempo));
    is_a_tempo.then_some(length)
}

/// The length of a label at the start of `text`, when `text` starts with
/// one.
///
/// A label is a Camelot code, an energy rating, a tempo, or a key or a
/// tempo followed by an energy rating. A musical key name or an Open Key
/// code on its own is not taken for a label, because a comment such as
/// "A - side" or "1m - long intro" starts the same way.
fn label_length(text: &str) -> Option<usize> {
    // " - Energy 7" measured from `after`.
    let energy_after = |after: &str| {
        let energy = after.strip_prefix(SEPARATOR)?;
        energy_length(energy).map(|energy| SEPARATOR.len() + energy)
    };
    // " - 124 - Energy 7" measured from `after`.
    let tempo_energy_after = |after: &str| {
        let tempo = after.strip_prefix(SEPARATOR)?;
        let digits = tempo_length(tempo)?;
        let rest = &tempo[digits..];
        let energy = rest.strip_prefix(SEPARATOR).and_then(energy_length)?;
        Some(SEPARATOR.len() + digits + SEPARATOR.len() + energy)
    };
    // "8A - Energy 7", "8A - 124 - Energy 7", "8A - 124" and "8A", for
    // each key notation that starts with a code or a name.
    let after_key = |key_length: usize| {
        let after = &text[key_length..];
        energy_after(after)
            .or_else(|| tempo_energy_after(after))
            .or_else(|| tempo_only_after(after))
            .map(|length| key_length + length)
    };
    camelot_length(text)
        .and_then(after_key)
        .or_else(|| musical_key_length(text).and_then(after_key))
        .or_else(|| open_key_length(text).and_then(after_key))
        .or_else(|| camelot_length(text))
        .or_else(|| energy_length(text))
        .or_else(|| tempo_length(text).and_then(|digits| tempo_only_after(&text[digits..])))
}

/// " - 124", a tempo with nothing after it, measured from `after`, which
/// must be the text right after a key. A bare tempo on its own is a
/// label only through [`tempo_length`], so "Energy 124" stays the
/// user's own text.
fn tempo_only_after(after: &str) -> Option<usize> {
    let tempo = after.strip_prefix(SEPARATOR)?;
    let digits = tempo_length(tempo)?;
    let is_after_a_key = digits > 0;
    is_after_a_key.then(|| SEPARATOR.len() + digits)
}

/// Which labels are looked for at one end of a field.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Recognise {
    /// Every label, and `new_label` whatever its shape. This is for the
    /// end the label is written at, so that writing twice changes nothing.
    Any,
    /// Only labels with an energy rating. This is for the other end, where
    /// a label is found only if the placement was changed between writes,
    /// and where a bare Camelot code is more likely the user's own text.
    WithEnergy,
}

fn is_whole_label(candidate: &str, new_label: &str, recognise: Recognise) -> bool {
    if candidate == new_label {
        return true;
    }
    match recognise {
        Recognise::Any => label_length(candidate) == Some(candidate.len()),
        Recognise::WithEnergy => {
            candidate.contains(ENERGY_WORD) && label_length(candidate) == Some(candidate.len())
        }
    }
}

/// `text` without the label it starts with. The label must be followed by
/// the separator or by nothing.
fn without_leading_label<'a>(text: &'a str, new_label: &str, recognise: Recognise) -> &'a str {
    let lengths = [
        label_length(text),
        text.starts_with(new_label).then_some(new_label.len()),
    ];
    for length in lengths.into_iter().flatten() {
        if !is_whole_label(&text[..length], new_label, recognise) {
            continue;
        }
        let rest = &text[length..];
        if rest.is_empty() {
            return rest;
        }
        if let Some(own_text) = rest.strip_prefix(SEPARATOR) {
            return own_text;
        }
    }
    text
}

/// `text` without the label it ends with. The label must follow the
/// separator or be all of `text`.
fn without_trailing_label<'a>(text: &'a str, new_label: &str, recognise: Recognise) -> &'a str {
    if is_whole_label(text, new_label, recognise) {
        return "";
    }
    // The first separator that has a label after it starts the longest
    // label the text can end with.
    text.match_indices(SEPARATOR)
        .find(|(index, _)| is_whole_label(&text[index + SEPARATOR.len()..], new_label, recognise))
        .map_or(text, |(index, _)| &text[..index])
}

/// `text` cut into the label it starts with, the user's own text, and the
/// label it ends with. Only labels with an energy rating are taken for
/// labels here, the shape Euphoria writes, so that text of the user's that
/// merely starts with a key stays theirs.
pub(super) fn split_labels(text: &str) -> (Option<&str>, &str, Option<&str>) {
    let without_leading = without_leading_label(text, "", Recognise::WithEnergy);
    let leading = (without_leading.len() < text.len()).then(|| {
        let label_end = text.len() - without_leading.len();
        text[..label_end]
            .strip_suffix(SEPARATOR)
            .unwrap_or(&text[..label_end])
    });
    let own = without_trailing_label(without_leading, "", Recognise::WithEnergy);
    let trailing = (own.len() < without_leading.len()).then(|| {
        let rest = &without_leading[own.len()..];
        rest.strip_prefix(SEPARATOR).unwrap_or(rest)
    });
    (leading, own, trailing)
}

/// Puts labels back around the user's own text.
pub(super) fn join_labels(leading: Option<&str>, own: &str, trailing: Option<&str>) -> String {
    [leading, (!own.is_empty()).then_some(own), trailing]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

/// The new contents of a field that holds `existing`: the user's own text
/// with `label` in front of it or after it, or only `label` when the
/// label replaces the field. A label that an earlier write left there is
/// taken out first, so the field never holds two.
pub(crate) fn with_label(
    label: &str,
    existing: Option<&str>,
    at_end: bool,
    replaces: bool,
) -> String {
    if replaces {
        return label.to_string();
    }
    let existing = existing.unwrap_or_default();
    let (leading, trailing) = if at_end {
        (Recognise::WithEnergy, Recognise::Any)
    } else {
        (Recognise::Any, Recognise::WithEnergy)
    };
    let own_text = without_trailing_label(
        without_leading_label(existing, label, leading),
        label,
        trailing,
    );
    match (own_text.is_empty(), at_end) {
        (true, _) => label.to_string(),
        (false, false) => format!("{label}{SEPARATOR}{own_text}"),
        (false, true) => format!("{own_text}{SEPARATOR}{label}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::Mode;

    #[test]
    fn open_key_labels_are_recognised_only_with_an_energy_rating() {
        assert_eq!(label_length("1m - Energy 7"), Some(13));
        assert_eq!(label_length("12d - Energy 10 - intro"), Some(15));
        assert_eq!(label_length("1m - long intro"), None);
        assert_eq!(label_length("13m - Energy 7"), None);
        assert_eq!(label_length("01m - Energy 7"), Some(14));
        assert_eq!(
            with_label(
                "8A - Energy 7",
                Some("1m - Energy 5 - warm up"),
                false,
                false
            ),
            "8A - Energy 7 - warm up"
        );
        assert_eq!(
            with_label("1m - Energy 7", Some("1m - long intro"), false, false),
            "1m - Energy 7 - 1m - long intro"
        );
    }

    #[test]
    fn the_open_key_label_spells_the_key_as_traktor_does() {
        let a_minor = Some(Key::new(9, Mode::Minor));
        let c_major = Some(Key::new(0, Mode::Major));
        let values = |key| TagValues {
            key,
            ..TagValues::default()
        };
        let options = TagWriteOptions {
            label_content: LabelContent::KeyAndEnergy,
            ..TagWriteOptions::default()
        };
        let open_key_options = TagWriteOptions {
            key_notation: KeyNotation::OpenKey,
            label_content: LabelContent::Key,
            ..TagWriteOptions::default()
        };
        assert_eq!(
            label_text(
                TagValues {
                    energy: Some(7),
                    ..values(a_minor)
                },
                &options
            )
            .as_deref(),
            Some("8A - Energy 7")
        );
        assert_eq!(
            label_text(values(c_major), &open_key_options).as_deref(),
            Some("1d")
        );
    }

    const URL: &str = "https://example.com/track/123?ref=a-b - c";

    #[test]
    fn label_names_the_key_and_the_energy() {
        let a_minor = Some(Key::new(9, Mode::Minor));
        let key_energy = TagWriteOptions::default();
        assert_eq!(
            label_text(
                TagValues {
                    key: a_minor,
                    energy: Some(7),
                    ..TagValues::default()
                },
                &key_energy
            )
            .as_deref(),
            Some("8A - Energy 7")
        );
        let musical = TagWriteOptions {
            key_notation: KeyNotation::Musical,
            ..TagWriteOptions::default()
        };
        assert_eq!(
            label_text(
                TagValues {
                    key: a_minor,
                    energy: Some(10),
                    ..TagValues::default()
                },
                &musical
            )
            .as_deref(),
            Some("Am - Energy 10")
        );
        let key_only = TagWriteOptions {
            label_content: LabelContent::Key,
            ..TagWriteOptions::default()
        };
        assert_eq!(
            label_text(
                TagValues {
                    key: a_minor,
                    ..TagValues::default()
                },
                &key_only
            )
            .as_deref(),
            Some("8A")
        );
        let energy_only = TagWriteOptions {
            label_content: LabelContent::Energy,
            ..TagWriteOptions::default()
        };
        assert_eq!(
            label_text(
                TagValues {
                    energy: Some(3),
                    ..TagValues::default()
                },
                &energy_only
            )
            .as_deref(),
            Some("Energy 3")
        );
        assert_eq!(
            label_text(
                TagValues {
                    key: a_minor,
                    ..TagValues::default()
                },
                &TagWriteOptions {
                    label_content: LabelContent::Energy,
                    ..TagWriteOptions::default()
                }
            ),
            None
        );
    }

    #[test]
    fn the_label_content_shapes_the_label() {
        let values = TagValues {
            key: Some(Key::new(9, Mode::Minor)),
            bpm: Some(123.6),
            energy: Some(7),
            ..TagValues::default()
        };
        let tempo = TagWriteOptions {
            label_content: LabelContent::KeyTempoAndEnergy,
            ..TagWriteOptions::default()
        };
        assert_eq!(
            label_text(values, &tempo).as_deref(),
            Some("8A - 124 - Energy 7")
        );
        let key_only_with_tempo = TagWriteOptions {
            label_content: LabelContent::Key,
            ..tempo
        };
        assert_eq!(
            label_text(values, &key_only_with_tempo).as_deref(),
            Some("8A")
        );
        let key_only = TagWriteOptions {
            label_content: LabelContent::Key,
            ..TagWriteOptions::default()
        };
        assert_eq!(label_text(values, &key_only).as_deref(), Some("8A"));
        let padded = TagWriteOptions {
            pad_camelot: true,
            ..key_only
        };
        assert_eq!(
            label_text(
                TagValues {
                    key: Some(Key::new(10, Mode::Minor)),
                    ..TagValues::default()
                },
                &padded
            )
            .as_deref(),
            Some("03A")
        );
    }

    #[test]
    fn the_label_notation_differs_from_the_key_notation_when_asked() {
        let values = TagValues {
            key: Some(Key::new(9, Mode::Minor)),
            energy: Some(7),
            ..TagValues::default()
        };
        let options = TagWriteOptions {
            key_notation: KeyNotation::Camelot,
            label_notation: Some(KeyNotation::Musical),
            ..TagWriteOptions::default()
        };
        assert_eq!(
            label_text(values, &options).as_deref(),
            Some("Am - Energy 7")
        );
    }

    #[test]
    fn zero_padded_camelot_numbers_sort_as_text() {
        let options = TagWriteOptions {
            pad_camelot: true,
            ..TagWriteOptions::default()
        };
        let a_minor = Key::new(9, Mode::Minor);
        let c_major = Key::new(0, Mode::Major);
        assert_eq!(options.key_notation.spell_padded(a_minor), "08A");
        assert_eq!(options.key_notation.spell_padded(c_major), "08B");
        assert_eq!(
            options.key_notation.spell_padded(Key::new(1, Mode::Minor)),
            "12A"
        );
        let open_key = TagWriteOptions {
            key_notation: KeyNotation::OpenKey,
            ..options
        };
        assert_eq!(open_key.key_notation.spell_padded(a_minor), "01m");
        let musical = TagWriteOptions {
            key_notation: KeyNotation::Musical,
            ..options
        };
        assert_eq!(musical.key_notation.spell_padded(a_minor), "Am");
        assert_eq!(KeyNotation::Camelot.spell(a_minor), "8A");
    }

    #[test]
    fn padded_labels_are_recognised_when_written_again() {
        assert_eq!(label_length("05A - Energy 7"), Some(14));
        assert_eq!(label_length("08A"), Some(3));
        assert_eq!(label_length("01m - Energy 7"), Some(14));
        assert_eq!(label_length("008A"), None);
        assert_eq!(
            with_label(
                "05A - Energy 7",
                Some("08A - Energy 3 - warm up"),
                false,
                false
            ),
            "05A - Energy 7 - warm up"
        );
        assert_eq!(
            with_label("05A", Some("08A - Energy 3 - warm up"), false, false),
            "05A - warm up"
        );
    }

    #[test]
    fn labels_with_a_tempo_are_recognised_when_written_again() {
        assert_eq!(label_length("8A - 124 - Energy 7"), Some(19));
        assert_eq!(label_length("8A - 124"), Some(8));
        assert_eq!(label_length("124"), None);
        assert_eq!(label_length("29 - Energy 7"), None);
        assert_eq!(label_length("1000 - Energy 7"), None);
        assert_eq!(
            with_label(
                "9A - 128 - Energy 6",
                Some("8A - 124 - Energy 7 - warm up"),
                false,
                false
            ),
            "9A - 128 - Energy 6 - warm up"
        );
        assert_eq!(
            with_label(
                "9A - Energy 6",
                Some("8A - 124 - Energy 7 - warm up"),
                false,
                false
            ),
            "9A - Energy 6 - warm up"
        );
    }

    #[test]
    fn label_goes_in_front_of_the_existing_text_or_after_it() {
        assert_eq!(
            with_label("8A - Energy 7", None, false, false),
            "8A - Energy 7"
        );
        assert_eq!(
            with_label("8A - Energy 7", Some(""), true, false),
            "8A - Energy 7"
        );
        assert_eq!(
            with_label("8A - Energy 7", Some(URL), false, false),
            format!("8A - Energy 7 - {URL}")
        );
        assert_eq!(
            with_label("8A - Energy 7", Some(URL), true, false),
            format!("{URL} - 8A - Energy 7")
        );
    }

    #[test]
    fn a_replacing_label_takes_the_whole_field() {
        assert_eq!(
            with_label("8A - Energy 7", Some("warm up"), false, true),
            "8A - Energy 7"
        );
        assert_eq!(
            with_label("9A - 128 - Energy 6", Some("8A - Energy 7"), false, true),
            "9A - 128 - Energy 6"
        );
        assert_eq!(
            with_label("8A - Energy 7", None, false, true),
            "8A - Energy 7"
        );
    }

    #[test]
    fn writing_twice_never_stacks_labels() {
        for at_end in [false, true] {
            for label in [
                "8A - Energy 7",
                "8A",
                "Energy 7",
                "Am - Energy 7",
                "Am",
                "F#",
                "05A - Energy 7",
                "05A",
                "8A - 124 - Energy 7",
                "8A - 124",
            ] {
                for existing in [None, Some(URL), Some("warm up")] {
                    let once = with_label(label, existing, at_end, false);
                    let twice = with_label(label, Some(&once), at_end, false);
                    assert_eq!(twice, once, "{label:?} on {existing:?}");
                }
            }
        }
    }

    #[test]
    fn changed_label_replaces_the_earlier_one() {
        let labels = [
            "8A - Energy 7",
            "12B - Energy 10",
            "1A",
            "Energy 1",
            "Gbm - Energy 4",
            "C - Energy 9",
            "05A - Energy 7",
            "8A - 124 - Energy 7",
            "8A - 124",
        ];
        for at_end in [false, true] {
            for earlier in labels {
                for later in labels {
                    let first = with_label(earlier, Some(URL), at_end, false);
                    assert_eq!(
                        with_label(later, Some(&first), at_end, false),
                        with_label(later, Some(URL), at_end, false),
                        "{earlier:?} then {later:?}"
                    );
                    let alone = with_label(earlier, None, at_end, false);
                    assert_eq!(with_label(later, Some(&alone), at_end, false), later);
                }
            }
        }
    }

    #[test]
    fn moving_the_label_to_the_other_end_takes_it_from_the_first() {
        let in_front = with_label("8A - Energy 7", Some(URL), false, false);
        assert_eq!(
            with_label("9A - Energy 6", Some(&in_front), true, false),
            format!("{URL} - 9A - Energy 6")
        );
        let at_the_end = with_label("8A - Energy 7", Some(URL), true, false);
        assert_eq!(
            with_label("9A - Energy 6", Some(&at_the_end), false, false),
            format!("9A - Energy 6 - {URL}")
        );
    }

    #[test]
    fn a_field_splits_into_its_labels_and_the_users_own_text() {
        assert_eq!(
            split_labels("8A - Energy 7 - Purchased at Beatport"),
            (Some("8A - Energy 7"), "Purchased at Beatport", None)
        );
        assert_eq!(
            split_labels("Purchased - Am - Energy 4"),
            (None, "Purchased", Some("Am - Energy 4"))
        );
        assert_eq!(split_labels("Energy 5"), (Some("Energy 5"), "", None));
        assert_eq!(split_labels("8A - side B"), (None, "8A - side B", None));
        assert_eq!(split_labels(""), (None, "", None));
        assert_eq!(
            join_labels(Some("8A - Energy 7"), "Opener", None),
            "8A - Energy 7 - Opener"
        );
        assert_eq!(
            join_labels(Some("8A - Energy 7"), "", None),
            "8A - Energy 7"
        );
        assert_eq!(
            join_labels(None, "Opener", Some("Energy 3")),
            "Opener - Energy 3"
        );
    }

    #[test]
    fn text_that_only_resembles_a_label_is_kept() {
        let look_alikes = [
            "8A-side remix",
            "8Ax - intro",
            "8A: intro",
            "13A - intro",
            "0A - intro",
            "8C - intro",
            "8a - intro",
            "A - side",
            "Am - my favourite",
            "E - Energy drink",
            "Energy 11 - intro",
            "Energy 0",
            "Energy 7up",
            "Energy - intro",
            "energy 7 - intro",
            "High Energy 7",
            "great 8A - Energy 7 tune",
            " 8A - Energy 7 - intro",
            "05 Remix",
            "Track 8A",
            "05 Remix",
            "2000 - intro",
            "08B-side intro",
        ];
        for text in look_alikes {
            assert_eq!(
                with_label("9A - Energy 6", Some(text), false, false),
                format!("9A - Energy 6 - {text}"),
                "{text:?}"
            );
        }
        // At the far end a bare Camelot code is the user's own text.
        assert_eq!(
            with_label("9A - Energy 6", Some("peak time - 8A"), false, false),
            "9A - Energy 6 - peak time - 8A"
        );
        assert_eq!(
            with_label("9A - Energy 6", Some("8A - peak time"), true, false),
            "8A - peak time - 9A - Energy 6"
        );
        let trailing_look_alikes = ["intro - A", "intro - Am", "intro 8A", "side - 13B"];
        for text in trailing_look_alikes {
            assert_eq!(
                with_label("9A - Energy 6", Some(text), true, false),
                format!("{text} - 9A - Energy 6"),
                "{text:?}"
            );
        }
    }

    #[test]
    fn label_of_another_program_in_the_same_form_is_replaced() {
        assert_eq!(
            with_label(
                "9A - Energy 6",
                Some("8A - Energy 7 - warm up"),
                false,
                false
            ),
            "9A - Energy 6 - warm up"
        );
        assert_eq!(
            with_label("9A - Energy 6", Some("4B"), false, false),
            "9A - Energy 6"
        );
    }
}
