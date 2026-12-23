// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `tags` command: writes the analysis into the files' own tags after
//! showing what would change, and undoes the last such write.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, Subcommand, ValueEnum};
use euphoria_core::export::program_files::DjProgramChecks;
use euphoria_core::tags::{
    DjSoftware, KeyNotation, LabelContent, LabelPlacement, LoggedWrite, SeratoMarkers,
    SeratoReport, TagValues, TagWriteOptions, WriteLog, WritePlan, WrittenValues,
    add_serato_markers, default_write_log_directory, plan_write_with_history,
    undo_last_write_with_observer, write_history,
};
use euphoria_core::{CachedBatch, EuphoriaError, TrackAnalysis, default_cache_path};

use crate::batch::{self, AnalysisOptions, UserEdits};
use crate::rewrites::RewriteIdentities;
use crate::style::Theme;
use crate::view::KeyNotationChoice;
use crate::{output, with_causes};

#[derive(Debug, Subcommand)]
pub enum TagsCommand {
    /// Write the key, tempo and energy into the tags of audio files, after
    /// showing what would change.
    #[command(after_help = crate::help::tags_examples())]
    Write(WriteArguments),
    /// Edit tag fields by hand, such as the genre or the album, across
    /// many files at once.
    Set(crate::tag_edit::SetArguments),
    /// Put back the tags that the last `tags write` or `tags set`
    /// replaced.
    Undo(UndoArguments),
}

#[derive(Debug, Args)]
pub struct UndoArguments {
    /// Show which files the undo would restore, and when they were
    /// written, and change nothing.
    #[arg(long, conflicts_with = "list")]
    dry_run: bool,
    /// List the tag writes that can be undone, newest first, with how many
    /// files each changed, and change nothing. An undo restores the first.
    #[arg(long)]
    list: bool,
}

#[derive(Debug, Args)]
pub struct WriteArguments {
    /// Audio files, or folders to search recursively.
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    /// Write without asking for confirmation.
    #[arg(long, short = 'y', conflicts_with = "dry_run")]
    yes: bool,
    /// Show what would change and write nothing.
    #[arg(long)]
    dry_run: bool,
    /// How the key is written, in the key field and in the label.
    #[arg(long, value_enum, default_value_t, value_name = "NOTATION")]
    key_notation: KeyNotationChoice,
    /// Leave the tempo field alone.
    #[arg(long, conflicts_with = "tempo")]
    no_tempo: bool,
    /// Write the tempo even with the Serato preset, which leaves it out so
    /// that Serato detects the tempo itself.
    #[arg(long)]
    tempo: bool,
    /// Where the key and energy label, such as "8A - Energy 7", goes. The
    /// text already in that field is kept, except with `comment-replace`.
    /// The default is `none` for the generic preset and `comment-start`
    /// for the DJ programs' presets.
    #[arg(long, value_enum, value_name = "WHERE")]
    label: Option<LabelChoice>,
    /// What the label says: the key, the energy, both, or both with the
    /// tempo between them, as "8A - 124 - Energy 7". The default is
    /// `key-energy`.
    #[arg(long, value_enum, default_value_t, value_name = "WHAT")]
    label_content: LabelContentChoice,
    /// How the key is written inside the label, in another notation than
    /// the key field, such as Camelot in the label and musical names in
    /// the key field. Without this the label uses `--key-notation`.
    #[arg(long, value_enum, value_name = "NOTATION")]
    label_key_notation: Option<LabelKeyNotationChoice>,
    /// Camelot numbers 1 to 9 are written with a leading zero, "05A", in
    /// the key field and in the label, so that text sorting keeps them
    /// together.
    #[arg(long)]
    pad_camelot: bool,
    /// Replace a key or tempo the file already has. Without this, a key
    /// or tempo that can be read is kept, except one that an earlier
    /// `tags write` wrote and that has not been changed since.
    #[arg(long)]
    overwrite: bool,
    /// Also write a key or tempo rated low confidence. Without this, those
    /// are left out and listed. A key or tempo you corrected counts as
    /// high.
    #[arg(long)]
    include_low_confidence: bool,
    /// The DJ program whose tag fields are written.
    #[arg(long, value_enum, default_value_t, value_name = "PROGRAM")]
    preset: PresetChoice,
    /// Also write each track's cue points, beat grid and the loops you saved
    /// in the app where Serato DJ reads them, in MP3, AIFF, M4A and FLAC
    /// files. Cue points, loops and grids already in the files are kept.
    /// Mixxx and VirtualDJ read them too.
    #[arg(long)]
    serato_markers: bool,
    /// How the cue points written with --serato-markers are coloured: by
    /// the energy of the section each one starts, from blue for calm to red
    /// for intense, or in the colours Serato gives its pads. Your own cues
    /// keep their pad colour either way.
    #[arg(
        long,
        value_enum,
        default_value_t,
        value_name = "COLOURS",
        requires = "serato_markers"
    )]
    cue_colors: crate::export::CueColorsChoice,
    /// Euphoria's cues replace the hot cues the files already have in
    /// Serato. Needs --serato-markers. Undo tag write puts the old cues
    /// back.
    #[arg(long, requires = "serato_markers")]
    replace_cues: bool,
    #[command(flatten)]
    analysis: AnalysisOptions,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum LabelChoice {
    /// In front of the title.
    TitleStart,
    /// After the title.
    TitleEnd,
    /// In front of the artist.
    ArtistStart,
    /// In front of the comment.
    #[default]
    CommentStart,
    /// After the comment.
    CommentEnd,
    /// The comment becomes only the label.
    CommentReplace,
    /// In front of the grouping.
    Grouping,
    /// Nowhere: the energy is not written.
    None,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum LabelContentChoice {
    /// The key and the energy.
    #[default]
    KeyEnergy,
    /// The key only.
    Key,
    /// The energy only.
    Energy,
    /// The key, the tempo and the energy.
    KeyTempoEnergy,
}

impl From<LabelContentChoice> for LabelContent {
    fn from(choice: LabelContentChoice) -> Self {
        match choice {
            LabelContentChoice::KeyEnergy => LabelContent::KeyAndEnergy,
            LabelContentChoice::Key => LabelContent::Key,
            LabelContentChoice::Energy => LabelContent::Energy,
            LabelContentChoice::KeyTempoEnergy => LabelContent::KeyTempoAndEnergy,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum LabelKeyNotationChoice {
    /// Camelot codes such as 8A.
    Camelot,
    /// Musical names such as Am.
    Musical,
    /// Open Key codes such as 1m.
    OpenKey,
}

impl From<LabelKeyNotationChoice> for KeyNotation {
    fn from(choice: LabelKeyNotationChoice) -> Self {
        match choice {
            LabelKeyNotationChoice::Camelot => KeyNotation::Camelot,
            LabelKeyNotationChoice::Musical => KeyNotation::Musical,
            LabelKeyNotationChoice::OpenKey => KeyNotation::OpenKey,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum PresetChoice {
    /// Every field a common program reads.
    #[default]
    Generic,
    Rekordbox,
    Serato,
    Traktor,
    EngineDj,
    #[value(name = "virtualdj")]
    VirtualDj,
    Mixxx,
}

impl PresetChoice {
    fn dj_software(self) -> DjSoftware {
        match self {
            PresetChoice::Generic => DjSoftware::Generic,
            PresetChoice::Rekordbox => DjSoftware::Rekordbox,
            PresetChoice::Serato => DjSoftware::Serato,
            PresetChoice::Traktor => DjSoftware::Traktor,
            PresetChoice::EngineDj => DjSoftware::EngineDj,
            PresetChoice::VirtualDj => DjSoftware::VirtualDj,
            PresetChoice::Mixxx => DjSoftware::Mixxx,
        }
    }
}

impl WriteArguments {
    fn options(&self) -> TagWriteOptions {
        let preset = self.preset.dj_software();
        TagWriteOptions {
            key_notation: match self.key_notation {
                KeyNotationChoice::Camelot => KeyNotation::Camelot,
                KeyNotationChoice::Musical => KeyNotation::Musical,
                KeyNotationChoice::OpenKey => KeyNotation::OpenKey,
            },
            write_bpm: !self.no_tempo && (self.tempo || preset.writes_bpm_by_default()),
            label: match self.label {
                Some(LabelChoice::TitleStart) => LabelPlacement::TitleStart,
                Some(LabelChoice::TitleEnd) => LabelPlacement::TitleEnd,
                Some(LabelChoice::ArtistStart) => LabelPlacement::ArtistStart,
                Some(LabelChoice::CommentStart) => LabelPlacement::CommentStart,
                Some(LabelChoice::CommentEnd) => LabelPlacement::CommentEnd,
                Some(LabelChoice::CommentReplace) => LabelPlacement::CommentReplace,
                Some(LabelChoice::Grouping) => LabelPlacement::Grouping,
                Some(LabelChoice::None) => LabelPlacement::None,
                None => default_label(preset),
            },
            label_content: self.label_content.into(),
            label_notation: self.label_key_notation.map(Into::into),
            pad_camelot: self.pad_camelot,
            preset,
            keep_existing: !self.overwrite,
            skip_low_confidence: !self.include_low_confidence,
        }
    }
}

fn energy_label_example(notation: KeyNotation) -> &'static str {
    match notation {
        KeyNotation::Camelot => "\"8A - Energy 7\"",
        KeyNotation::Musical => "\"Am - Energy 7\"",
        KeyNotation::OpenKey => "\"1m - Energy 7\"",
    }
}

/// The label of a preset when `--label` is not given: none for the generic
/// preset, which does not know where a program shows it, and in front of the
/// comment for the programs whose users sort and search by it.
fn default_label(preset: DjSoftware) -> LabelPlacement {
    match preset {
        DjSoftware::Generic => LabelPlacement::None,
        _ => LabelPlacement::CommentStart,
    }
}

pub fn run(command: TagsCommand) -> Result<ExitCode> {
    match command {
        TagsCommand::Write(arguments) => write(&arguments),
        TagsCommand::Set(arguments) => crate::tag_edit::set(&arguments),
        TagsCommand::Undo(arguments) => undo(&arguments),
    }
}

/// A file something went wrong with, and what.
pub struct Failure {
    pub path: PathBuf,
    pub error: EuphoriaError,
}

fn write(arguments: &WriteArguments) -> Result<ExitCode> {
    let audio_files = crate::scan::find_files(&arguments.paths)?;
    let theme = Theme::stderr();
    if audio_files.is_empty() {
        output::write_no_audio_files(&mut std::io::stderr().lock(), &theme)?;
        return Ok(ExitCode::SUCCESS);
    }
    // Before the analysis, which can take hours, and before anything is
    // written.
    batch::require_readable_user_edits(&arguments.analysis)?;
    let CachedBatch {
        results,
        store_error,
        ..
    } = batch::analyze_in_default_range(&audio_files, &arguments.analysis, batch::Display::Stages)?;
    let user_edits = batch::user_edits(
        &results,
        &arguments.analysis,
        batch::CorrectionCheck::ReadFile,
    )?;

    // Planning only reads the files.
    let options = arguments.options();
    let history = match default_write_log_directory() {
        Ok(directory) if options.keep_existing => {
            let paths: Vec<PathBuf> = results.iter().map(|result| result.path.clone()).collect();
            WrittenValues::load(&directory, &paths)
        }
        _ => WrittenValues::default(),
    };
    let mut left_alone: Vec<WritePlan> = Vec::new();
    let mut plans: Vec<WritePlan> = Vec::new();
    let mut analyses: Vec<TrackAnalysis> = Vec::new();
    let mut failures: Vec<Failure> = Vec::new();
    let mut serato_reports: Vec<(PathBuf, SeratoReport)> = Vec::new();
    let mut unchanged_count = 0;
    for result in results {
        // The tags get the values the user set; the cache keeps the
        // analysis as detected, so a correction can still be reset.
        let edits = match user_edits.get(&result.path) {
            Some(Ok(edits)) => edits.clone(),
            Some(Err(reason)) => {
                failures.push(Failure {
                    error: EuphoriaError::CorrectionUnchecked {
                        path: result.path.clone(),
                        source: reason.clone().into(),
                    },
                    path: result.path,
                });
                continue;
            }
            None => UserEdits::default(),
        };
        let planned = result.outcome.and_then(|analysis| {
            // The values the user set, in the tempo range of the run. The
            // Serato cues and grid go through the same analysis, so a
            // corrected tempo moves them too. The cache keeps the
            // analysis as detected, so a correction can still be reset.
            let written = edits.correction.apply(
                analysis
                    .clone()
                    .with_tempo_range(arguments.analysis.tempo_range()),
            );
            let values = TagValues::from(&written).with_confirmations(&edits.correction);
            let mut plan = plan_write_with_history(&result.path, values, &options, &history)?;
            if arguments.serato_markers {
                let report = add_serato_markers(
                    &mut plan,
                    &SeratoMarkers::of_cues(
                        &written,
                        edits.cues.clone(),
                        arguments.cue_colors.into(),
                    )
                    .with_loops(&edits.loops, f64::from(written.duration_seconds))
                    .with_replace_cues(arguments.replace_cues),
                )?;
                serato_reports.push((result.path.clone(), report));
            }
            Ok((plan, analysis))
        });
        match planned {
            Ok((plan, _)) if plan.is_empty() => {
                unchanged_count += 1;
                if !plan.skipped().is_empty() {
                    left_alone.push(plan);
                }
            }
            Ok((plan, analysis)) => {
                plans.push(plan);
                analyses.push(analysis);
            }
            Err(error) => failures.push(Failure {
                path: result.path,
                error,
            }),
        }
    }

    let mut standard_output = std::io::stdout().lock();
    output::write_tag_preview(&mut standard_output, &Theme::stdout(), &plans)?;
    output::write_tag_skips(&mut standard_output, &Theme::stdout(), &left_alone)?;
    standard_output.flush()?;
    drop(standard_output);
    let mut standard_error = std::io::stderr().lock();
    output::write_tag_failures(&mut standard_error, &theme, &failures)?;
    if arguments.serato_markers {
        output::write_serato_reports(&mut standard_error, &theme, &serato_reports)?;
    }
    output::write_tag_plan_summary(
        &mut standard_error,
        &theme,
        plans.len(),
        unchanged_count,
        failures.len(),
    )?;
    if matches!(options.label, LabelPlacement::None) && !plans.is_empty() {
        output::write_hint(
            &mut standard_error,
            &theme,
            format_args!(
                "the energy is not written. Add --label comment-start to write {}.",
                energy_label_example(options.key_notation)
            ),
        )?;
    }

    let program_open = !plans.is_empty()
        && !arguments.dry_run
        && !check_programs_closed(
            &DjProgramChecks::REAL,
            arguments.yes,
            &theme,
            &mut standard_error,
        )?;
    let decision = if program_open {
        Decision::Stop
    } else {
        decide(
            plans.len(),
            arguments.dry_run,
            arguments.yes,
            &theme,
            &mut standard_error,
        )?
    };

    let mut failed = !failures.is_empty() || program_open;
    match decision {
        Decision::Stop | Decision::CannotAsk => {
            failed |= report_nothing_written(decision, &theme, &mut standard_error)?;
        }
        Decision::Write => {
            let log_directory = default_write_log_directory().map_err(with_causes)?;
            let mut log = WriteLog::new(&log_directory);
            let mut identities = RewriteIdentities::new(arguments.analysis.uses_cache());
            let mut write_failures = Vec::new();
            let mut unrecorded = Vec::new();
            let mut written = Vec::new();
            for (plan, analysis) in plans.iter().zip(&analyses) {
                let path = plan.path().to_path_buf();
                match log.apply_with_observer(plan, |path, stage| identities.observe(path, stage)) {
                    Ok(LoggedWrite::Recorded) => written.push((path, analysis)),
                    Ok(LoggedWrite::NotRecorded(error)) => {
                        written.push((path.clone(), analysis));
                        unrecorded.push(Failure { path, error });
                    }
                    Err(error) => write_failures.push(Failure { path, error }),
                }
            }
            identities.report(&mut standard_error, &theme)?;
            if arguments.analysis.uses_cache() && !written.is_empty() {
                let recorded = batch::open_cache().and_then(|mut cache| {
                    written
                        .iter()
                        .try_for_each(|(path, analysis)| cache.record_retagged_file(path, analysis))
                });
                if let Err(error) = recorded {
                    output::write_cache_record_warning(&mut standard_error, &theme, &error)?;
                }
            }
            output::write_tag_failures(&mut standard_error, &theme, &write_failures)?;
            output::write_unrecorded_tag_writes(&mut standard_error, &theme, &unrecorded)?;
            output::write_tag_write_summary(
                &mut standard_error,
                &theme,
                plans.len() - write_failures.len(),
                write_failures.len(),
            )?;
            failed |= !write_failures.is_empty() || !unrecorded.is_empty();
        }
    }

    if let Some(store_error) = store_error {
        return Err(with_causes(store_error).context("some results were not saved to the cache"));
    }
    Ok(output::exit_status(failed, false))
}

/// Warns when a DJ program is running, because it can save the same file
/// while it is written and lose the change, or keep its own copy of the
/// tags. Returns whether to go on: always with `--yes`, and never without
/// it, so that the person decides after closing the program or by saying
/// yes.
fn check_programs_closed(
    checks: &DjProgramChecks,
    yes: bool,
    theme: &Theme,
    standard_error: &mut impl Write,
) -> Result<bool> {
    let running = checks.running();
    if running.is_empty() {
        return Ok(true);
    }
    output::write_warning(
        standard_error,
        theme,
        format_args!(
            "{} is running. It may save a file at the same moment Euphoria writes it and lose \
             the change, or keep showing the old tags until it reads the files again.",
            running.join(" and ")
        ),
    )?;
    if yes {
        return Ok(true);
    }
    output::write_error(
        standard_error,
        theme,
        "nothing was written: a DJ program is running.",
    )?;
    output::write_hint(
        standard_error,
        theme,
        "Close it and run again, or run again with --yes to write anyway.",
    )?;
    Ok(false)
}

pub(crate) enum Decision {
    Write,
    Stop,
    /// There is nobody to ask, and nobody said yes beforehand.
    CannotAsk,
}

/// Whether to write `plan_count` files: never on a dry run or when there is
/// nothing to change, at once with `--yes`, and otherwise after asking on a
/// terminal.
pub(crate) fn decide(
    plan_count: usize,
    dry_run: bool,
    yes: bool,
    theme: &Theme,
    standard_error: &mut impl Write,
) -> Result<Decision> {
    decide_with_prompt(
        plan_count,
        dry_run,
        yes,
        theme,
        standard_error,
        format_args!(
            "Write these changes to {}? [y/N]",
            output::counted_files(plan_count)
        ),
    )
}

/// Like [`decide`], asking `question` on a terminal.
pub(crate) fn decide_with_prompt(
    plan_count: usize,
    dry_run: bool,
    yes: bool,
    theme: &Theme,
    standard_error: &mut impl Write,
    question: impl std::fmt::Display,
) -> Result<Decision> {
    Ok(if plan_count == 0 || dry_run {
        Decision::Stop
    } else if yes {
        Decision::Write
    } else if !std::io::stdin().is_terminal() {
        Decision::CannotAsk
    } else {
        write!(standard_error, "{} ", theme.bold(question))?;
        standard_error.flush()?;
        if is_yes(&mut std::io::stdin().lock())? {
            Decision::Write
        } else {
            Decision::Stop
        }
    })
}

/// Says why nothing was written. Returns true when that is a failure.
pub(crate) fn report_nothing_written(
    decision: Decision,
    theme: &Theme,
    standard_error: &mut impl Write,
) -> Result<bool> {
    match decision {
        Decision::CannotAsk => {
            output::write_error(
                standard_error,
                theme,
                "nothing was written: standard input is not a terminal, so there is nobody to \
                 confirm the changes.",
            )?;
            output::write_hint(
                standard_error,
                theme,
                "Run again with --yes to write them, or with --dry-run to only preview them.",
            )?;
            Ok(true)
        }
        Decision::Stop | Decision::Write => {
            writeln!(standard_error, "Nothing was written.")?;
            Ok(false)
        }
    }
}

/// Reads one line and tells whether it says yes. Anything else, including
/// an empty line and the end of the input, is a no.
fn is_yes(input: &mut impl BufRead) -> std::io::Result<bool> {
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn undo(arguments: &UndoArguments) -> Result<ExitCode> {
    let log_directory = default_write_log_directory().map_err(with_causes)?;
    if arguments.list || arguments.dry_run {
        let history = write_history(&log_directory).map_err(with_causes)?;
        let mut standard_output = std::io::stdout().lock();
        if arguments.list {
            output::write_tag_write_history(&mut standard_output, &history)?;
        } else {
            output::write_tag_undo_preview(&mut standard_output, history.first())?;
        }
        standard_output.flush()?;
        return Ok(ExitCode::SUCCESS);
    }
    let mut identities = RewriteIdentities::new(true);
    let outcome = undo_last_write_with_observer(&log_directory, |path, stage| {
        identities.observe(path, stage)
    });
    identities.report(&mut std::io::stderr().lock(), &Theme::stderr())?;
    let Some(undone) = outcome.map_err(with_causes)? else {
        let _ = output::write_note(
            &mut std::io::stderr().lock(),
            &Theme::stderr(),
            "There is no tag write to undo.",
        );
        return Ok(ExitCode::SUCCESS);
    };
    let mut standard_output = std::io::stdout().lock();
    output::write_restored_files(&mut standard_output, &undone.restored)?;
    // The restored files have the bytes they had before the write, which
    // the cache usually knows; noting where they are spares hashing them on
    // the next run. No cache is created for this, and one that cannot be
    // used changes nothing.
    let has_cache = default_cache_path().is_ok_and(|path| path.exists());
    if has_cache
        && !undone.restored.is_empty()
        && let Ok(mut cache) = batch::open_cache()
    {
        for path in &undone.restored {
            if cache.recognise_file(path).is_err() {
                break;
            }
        }
    }
    standard_output.flush()?;
    drop(standard_output);

    let failures: Vec<Failure> = undone
        .failed
        .into_iter()
        .map(|(path, error)| Failure { path, error })
        .collect();
    let mut standard_error = std::io::stderr().lock();
    let theme = Theme::stderr();
    output::write_tag_failures(&mut standard_error, &theme, &failures)?;
    output::write_tag_undo_summary(
        &mut standard_error,
        &theme,
        undone.restored.len(),
        undone.untouched.len(),
        failures.len(),
    )?;
    Ok(if failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_preset_name_selects_its_own_program() {
        let expected = [
            ("generic", DjSoftware::Generic),
            ("rekordbox", DjSoftware::Rekordbox),
            ("serato", DjSoftware::Serato),
            ("traktor", DjSoftware::Traktor),
            ("engine-dj", DjSoftware::EngineDj),
            ("virtualdj", DjSoftware::VirtualDj),
            ("mixxx", DjSoftware::Mixxx),
        ];
        for (name, program) in expected {
            let choice = PresetChoice::from_str(name, false).unwrap();
            assert_eq!(choice.dj_software(), program, "{name}");
        }
        let names: Vec<String> = PresetChoice::value_variants()
            .iter()
            .filter_map(|choice| choice.to_possible_value())
            .map(|value| value.get_name().to_string())
            .collect();
        assert_eq!(names.len(), expected.len());
        for program in DjSoftware::ALL {
            assert!(
                expected.iter().any(|(_, mapped)| *mapped == program),
                "{program:?} has no preset name"
            );
        }
    }

    #[derive(clap::Parser)]
    struct Wrapper {
        #[command(flatten)]
        arguments: WriteArguments,
    }

    fn options_of(extra: &[&str]) -> TagWriteOptions {
        use clap::Parser;
        let mut words = vec!["write", "track.mp3"];
        words.extend_from_slice(extra);
        Wrapper::try_parse_from(words).unwrap().arguments.options()
    }

    #[test]
    fn the_label_defaults_to_none_for_any_program_and_stays_for_dj_programs() {
        assert_eq!(options_of(&[]).label, LabelPlacement::None);
        for preset in [
            "rekordbox",
            "serato",
            "traktor",
            "engine-dj",
            "virtualdj",
            "mixxx",
        ] {
            assert_eq!(
                options_of(&["--preset", preset]).label,
                LabelPlacement::CommentStart,
                "{preset}"
            );
        }
        assert_eq!(
            options_of(&["--label", "comment-start"]).label,
            LabelPlacement::CommentStart
        );
        assert_eq!(
            options_of(&["--preset", "rekordbox", "--label", "none"]).label,
            LabelPlacement::None
        );
        assert_eq!(
            options_of(&["--label", "grouping"]).label,
            LabelPlacement::Grouping
        );
    }

    #[test]
    fn every_label_choice_reaches_the_options() {
        for (name, expected) in [
            ("title-start", LabelPlacement::TitleStart),
            ("title-end", LabelPlacement::TitleEnd),
            ("artist-start", LabelPlacement::ArtistStart),
            ("comment-start", LabelPlacement::CommentStart),
            ("comment-end", LabelPlacement::CommentEnd),
            ("comment-replace", LabelPlacement::CommentReplace),
            ("grouping", LabelPlacement::Grouping),
            ("none", LabelPlacement::None),
        ] {
            assert_eq!(options_of(&["--label", name]).label, expected, "{name}");
        }
    }

    #[test]
    fn the_label_content_notation_and_padding_reach_the_options() {
        assert_eq!(options_of(&[]).label_content, LabelContent::KeyAndEnergy);
        assert_eq!(options_of(&[]).label_notation, None);
        assert!(!options_of(&[]).pad_camelot);
        for (name, expected) in [
            ("key-energy", LabelContent::KeyAndEnergy),
            ("key", LabelContent::Key),
            ("energy", LabelContent::Energy),
            ("key-tempo-energy", LabelContent::KeyTempoAndEnergy),
        ] {
            assert_eq!(
                options_of(&["--label-content", name]).label_content,
                expected,
                "{name}"
            );
        }
        for (name, expected) in [
            ("camelot", KeyNotation::Camelot),
            ("musical", KeyNotation::Musical),
            ("open-key", KeyNotation::OpenKey),
        ] {
            assert_eq!(
                options_of(&["--label-key-notation", name]).label_notation,
                Some(expected),
                "{name}"
            );
        }
        assert!(options_of(&["--pad-camelot"]).pad_camelot);
    }

    #[test]
    fn existing_values_are_kept_and_low_confidence_skipped_unless_asked_otherwise() {
        let safe = options_of(&[]);
        assert!(safe.keep_existing && safe.skip_low_confidence);
        let overwrite = options_of(&["--overwrite"]);
        assert!(!overwrite.keep_existing && overwrite.skip_low_confidence);
        let low = options_of(&["--include-low-confidence"]);
        assert!(low.keep_existing && !low.skip_low_confidence);
    }

    fn only_rekordbox() -> DjProgramChecks {
        DjProgramChecks {
            rekordbox: || Some(true),
            serato: || Some(false),
            traktor: || None,
            engine: || Some(false),
            virtualdj: || Some(false),
        }
    }

    fn none_running() -> DjProgramChecks {
        DjProgramChecks {
            rekordbox: || Some(false),
            ..only_rekordbox()
        }
    }

    #[test]
    fn a_running_dj_program_needs_yes_and_never_blocks_outright() {
        let theme = Theme::stderr();
        let mut output = Vec::new();
        assert!(check_programs_closed(&none_running(), false, &theme, &mut output).unwrap());
        assert!(output.is_empty());

        let mut output = Vec::new();
        assert!(!check_programs_closed(&only_rekordbox(), false, &theme, &mut output).unwrap());
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("rekordbox is running"), "{text}");
        assert!(text.contains("--yes"), "{text}");

        let mut output = Vec::new();
        assert!(check_programs_closed(&only_rekordbox(), true, &theme, &mut output).unwrap());
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("rekordbox is running"), "{text}");
        assert!(!text.contains("nothing was written"), "{text}");
    }

    #[test]
    fn only_a_clear_yes_confirms() {
        for answer in ["y\n", "Y\n", "yes\n", " Yes \r\n"] {
            assert!(is_yes(&mut answer.as_bytes()).unwrap(), "{answer:?}");
        }
        for answer in ["", "\n", "n\n", "no\n", "yep\n", "y es\n", "oui\n"] {
            assert!(!is_yes(&mut answer.as_bytes()).unwrap(), "{answer:?}");
        }
    }
}
