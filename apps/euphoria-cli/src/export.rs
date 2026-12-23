// Copyright 2026 The Euphoria contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `export` command: analyzes files and writes the results in the format
//! of other DJ software.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use euphoria_core::export::checks;
use euphoria_core::export::engine::{
    EngineOptions, EngineTrack, library_database, preview_library_update, update_library,
};
use euphoria_core::export::program_files;
use euphoria_core::export::rekordbox::{
    ExistingFile, ExportOptions, KeyNotation, Library, write_xml_file,
};
use euphoria_core::export::traktor::{ModifiedTime, TraktorOptions, write_nml_file};
use euphoria_core::export::virtualdj::{
    VirtualDjOptions, VirtualDjTrack, preview_database_update, update_database_file,
};
use euphoria_core::tags::{KeyNotation as TagKeyNotation, LabelPlacement};
use euphoria_core::{
    AssembledLibrary, CachedAnalyzer, CachedBatch, CueColours, EntryLocation, EuphoriaError,
    ExportContents, M3uTrack, PlaylistLayout, assemble_library_with, playlist_count,
    read_track_name, write_m3u8_file,
};

use crate::batch::{self, AnalysisOptions};
use crate::playlists::find_playlist;
use crate::style::Theme;
use crate::tags::{Decision, decide_with_prompt, report_nothing_written};
use crate::terminal::Printable;
use crate::{grid_import, output, with_causes};
use euphoria_core::export::rekordbox_collection::{self as collection, CuedTracks};
use euphoria_core::export::traktor_collection;

/// Used for the playlist of files named directly when the output file has no
/// name to borrow.
const FALLBACK_PLAYLIST_NAME: &str = "Euphoria";

#[derive(Debug, Subcommand)]
pub enum ExportTarget {
    /// Write a rekordbox XML file with the key and tempo of every track, and
    /// a playlist per folder.
    #[command(after_help = crate::help::export_examples())]
    Rekordbox(RekordboxArguments),
    /// Write a Traktor collection file (NML) with the key, tempo and comment
    /// of every track, and a playlist per folder.
    #[command(after_help = crate::help::traktor_export_examples())]
    Traktor(TraktorArguments),
    /// Write the key, tempo, beat grid and cues of every track into the
    /// tracks of your Engine DJ library, after saving a copy of it.
    #[command(after_help = crate::help::engine_export_examples())]
    Engine(EngineArguments),
    /// Write the key, tempo, beat grid, cues and energy of every track into
    /// the songs of your VirtualDJ database, after saving a copy of it.
    #[command(name = "virtualdj", after_help = crate::help::virtualdj_export_examples())]
    Virtualdj(VirtualDjArguments),
    /// Write a playlist built in the desktop app as an M3U8 file, which
    /// nearly every DJ and music program can open.
    M3u8(M3u8Arguments),
}

#[derive(Debug, Args)]
pub struct M3u8Arguments {
    /// The name of the playlist, as `euphoria playlists` lists it.
    #[arg(long, value_name = "NAME")]
    playlist: String,
    /// The M3U8 file to write.
    #[arg(long, short = 'o', value_name = "FILE")]
    output: PathBuf,
    /// Replace the output file if it exists.
    #[arg(long)]
    force: bool,
    /// Look neither in the cache for files that moved nor for their
    /// lengths.
    #[arg(long)]
    no_cache: bool,
}

#[derive(Debug, Args)]
pub struct RekordboxArguments {
    /// Audio files, or folders to search recursively.
    #[arg(required_unless_present = "playlist", conflicts_with = "playlist")]
    paths: Vec<PathBuf>,
    /// Export a playlist built in the desktop app, by name, in place of
    /// files and folders: its tracks in the collection and one playlist in
    /// its order.
    #[arg(long, value_name = "NAME", conflicts_with = "no_playlists")]
    playlist: Option<String>,
    /// The rekordbox XML file to write.
    #[arg(long, short = 'o', value_name = "FILE")]
    output: PathBuf,
    /// Replace the output file if it exists.
    #[arg(long)]
    force: bool,
    /// How keys are written. rekordbox shows them as they are in the file.
    #[arg(long, value_enum, default_value_t, value_name = "NOTATION")]
    key_notation: KeyNotationChoice,
    /// Export the tracks only, without a playlist per folder.
    #[arg(long)]
    no_playlists: bool,
    /// Write each track's beat grid, except grids rated low confidence,
    /// which rekordbox then makes itself.
    #[arg(long)]
    beat_grid: bool,
    /// Write cues where each track's sections start, as memory cues and hot
    /// cues A to H, on tracks whose beat grid is written, and the loops you
    /// saved in the app as memory loops. Needs --beat-grid, and
    /// --collection so that no track loses its own cues.
    #[arg(long, requires_all = ["beat_grid", "collection"])]
    cues: bool,
    /// How the cues are coloured: by the energy of the section each one
    /// starts, from blue for calm to red for intense, or in the colours rekordbox
    /// gives its pads. Your own cues keep their pad colour either way.
    #[arg(
        long,
        value_enum,
        default_value_t,
        value_name = "COLOURS",
        requires = "cues"
    )]
    cue_colors: CueColorsChoice,
    /// Your rekordbox collection exported as XML (File > Export Collection
    /// in xml format). Tracks there with a constant beat grid are exported
    /// with that grid in place of the detected one, and their cues sit on
    /// its bars. With --cues, tracks that already have cues or loops there
    /// are left out of the file, so that importing it cannot change them.
    #[arg(long, value_name = "FILE", requires = "beat_grid")]
    collection: Option<PathBuf>,
    /// Export even though some tracks with cues in the collection match no
    /// file on this computer, so they cannot be recognised and protected.
    #[arg(long, requires = "collection")]
    allow_unmatched_cued_tracks: bool,
    /// Keep the tracks that already have cues in the collection in the
    /// file, so that importing it replaces their cues. Needs --cues.
    #[arg(long, requires = "cues")]
    replace_cues: bool,
    #[command(flatten)]
    analysis: AnalysisOptions,
}

#[derive(Debug, Args)]
pub struct TraktorArguments {
    /// Audio files, or folders to search recursively.
    #[arg(required_unless_present = "playlist", conflicts_with = "playlist")]
    paths: Vec<PathBuf>,
    /// Export a playlist built in the desktop app, by name, in place of
    /// files and folders: its tracks in the collection and one playlist in
    /// its order.
    #[arg(long, value_name = "NAME", conflicts_with = "no_playlists")]
    playlist: Option<String>,
    /// The NML file to write. Never your Traktor collection.nml itself:
    /// import the file into Traktor instead.
    #[arg(long, short = 'o', value_name = "FILE")]
    output: PathBuf,
    /// Replace the output file if it exists.
    #[arg(long)]
    force: bool,
    /// How keys are written in the Key Text column. Traktor's Key column
    /// shows the key in its own notation whatever this is.
    #[arg(long, value_enum, default_value_t, value_name = "NOTATION")]
    key_notation: TraktorKeyNotationChoice,
    /// Export the tracks only, without a playlist per folder.
    #[arg(long)]
    no_playlists: bool,
    /// Write each track's beat grid, except grids rated low confidence,
    /// which Traktor then makes itself.
    #[arg(long)]
    beat_grid: bool,
    /// Write cues where each track's sections start, as hot cues 1 to 8,
    /// on tracks whose beat grid is written, and the loops you saved in the
    /// app as loops. Needs --beat-grid, and --collection so that no track
    /// loses its own cues.
    #[arg(long, requires_all = ["beat_grid", "collection"])]
    cues: bool,
    /// Your Traktor collection.nml, in Documents/Native Instruments/Traktor
    /// <version>. It is only read. Tracks that already have cues or loops
    /// there are left out of the file, so that importing it cannot change
    /// them.
    #[arg(long, value_name = "FILE", requires = "cues")]
    collection: Option<PathBuf>,
    /// Export even though some tracks with cues in the collection match no
    /// file on this computer, so they cannot be recognised and protected.
    #[arg(long, requires = "collection")]
    allow_unmatched_cued_tracks: bool,
    /// Keep the tracks that already have cues in the collection in the
    /// file, so that importing it replaces their cues. Needs --cues.
    #[arg(long, requires = "cues")]
    replace_cues: bool,
    /// The name of the Mac volume your system is on, which Traktor writes
    /// in front of every path outside /Volumes. Found by itself; give it
    /// only when the export is for another computer.
    #[arg(long, value_name = "NAME")]
    startup_volume: Option<String>,
    #[command(flatten)]
    analysis: AnalysisOptions,
}

#[derive(Debug, Args)]
pub struct EngineArguments {
    /// Audio files, or folders to search recursively.
    #[arg(required_unless_present = "playlist", conflicts_with = "playlist")]
    paths: Vec<PathBuf>,
    /// Export the tracks of a playlist built in the desktop app, by name,
    /// in place of files and folders.
    #[arg(long, value_name = "NAME")]
    playlist: Option<String>,
    /// Your Engine Library folder. Music/Engine Library in your home folder
    /// unless given; give the Engine Library folder of a drive for the
    /// tracks on it.
    #[arg(long, value_name = "FOLDER")]
    library: Option<PathBuf>,
    /// Where the key and energy label, such as "8A - Energy 7", goes in the
    /// comment. The comment you wrote is kept.
    #[arg(long, value_enum, default_value_t, value_name = "WHERE")]
    label: EngineLabelChoice,
    /// How the key is written in the label. Engine DJ's Key column uses the
    /// notation set in its preferences.
    #[arg(long, value_enum, default_value_t, value_name = "NOTATION")]
    key_notation: TraktorKeyNotationChoice,
    /// What the label says: the key, the energy, both, or both with the
    /// tempo between them, as "8A - 124 - Energy 7". The default is
    /// `key-energy`.
    #[arg(long, value_enum, default_value_t, value_name = "WHAT")]
    label_content: ExportLabelContentChoice,
    /// Camelot numbers 1 to 9 in the label take a leading zero, "05A", so
    /// that text sorting keeps them together.
    #[arg(long)]
    pad_camelot: bool,
    /// Write each track's beat grid, except grids rated low confidence, on
    /// tracks Engine DJ has analysed.
    #[arg(long)]
    beat_grid: bool,
    /// Write cues where each track's sections start, as hot cues 1 to 8, on
    /// tracks Engine DJ has analysed. A track with hot cues of its own in
    /// Engine DJ keeps them and gets none.
    #[arg(long, requires = "beat_grid")]
    cues: bool,
    /// How the cues are coloured: by the energy of the section each one
    /// starts, from blue for calm to red for intense, or in the colours Engine DJ
    /// gives its pads. Your own cues keep their pad colour either way.
    #[arg(
        long,
        value_enum,
        default_value_t,
        value_name = "COLOURS",
        requires = "cues"
    )]
    cue_colors: CueColorsChoice,
    /// Euphoria's hot cues replace the hot cues a track already has in
    /// Engine DJ. Needs --cues.
    #[arg(long, requires = "cues")]
    replace_cues: bool,
    /// Check the library and show what would change, writing nothing.
    #[arg(long)]
    dry_run: bool,
    /// Write without asking for confirmation.
    #[arg(long, short = 'y', conflicts_with = "dry_run")]
    yes: bool,
    #[command(flatten)]
    analysis: AnalysisOptions,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum EngineLabelChoice {
    /// In front of the comment.
    #[default]
    CommentStart,
    /// After the comment.
    CommentEnd,
    /// The comment becomes only the label.
    CommentReplace,
    /// Nowhere: the energy is not written.
    None,
}

impl From<EngineLabelChoice> for LabelPlacement {
    fn from(choice: EngineLabelChoice) -> Self {
        match choice {
            EngineLabelChoice::CommentStart => LabelPlacement::CommentStart,
            EngineLabelChoice::CommentEnd => LabelPlacement::CommentEnd,
            EngineLabelChoice::CommentReplace => LabelPlacement::CommentReplace,
            EngineLabelChoice::None => LabelPlacement::None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum TraktorKeyNotationChoice {
    /// Camelot codes such as 8A.
    #[default]
    Camelot,
    /// Musical names such as Am.
    Musical,
    /// Open Key codes such as 1m, the notation Traktor shows its own keys
    /// in.
    OpenKey,
}

impl From<TraktorKeyNotationChoice> for TagKeyNotation {
    fn from(choice: TraktorKeyNotationChoice) -> Self {
        match choice {
            TraktorKeyNotationChoice::Camelot => TagKeyNotation::Camelot,
            TraktorKeyNotationChoice::Musical => TagKeyNotation::Musical,
            TraktorKeyNotationChoice::OpenKey => TagKeyNotation::OpenKey,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum LabelChoice {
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

impl From<LabelChoice> for LabelPlacement {
    fn from(choice: LabelChoice) -> Self {
        match choice {
            LabelChoice::CommentStart => LabelPlacement::CommentStart,
            LabelChoice::CommentEnd => LabelPlacement::CommentEnd,
            LabelChoice::CommentReplace => LabelPlacement::CommentReplace,
            LabelChoice::Grouping => LabelPlacement::Grouping,
            LabelChoice::None => LabelPlacement::None,
        }
    }
}

/// What the label says, and whether its Camelot numbers take a leading
/// zero. Both exports pass these to the label builder; the title, artist
/// and comment-replace placements are refused by the exports themselves.
#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum ExportLabelContentChoice {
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

impl From<ExportLabelContentChoice> for euphoria_core::tags::LabelContent {
    fn from(choice: ExportLabelContentChoice) -> Self {
        match choice {
            ExportLabelContentChoice::KeyEnergy => euphoria_core::tags::LabelContent::KeyAndEnergy,
            ExportLabelContentChoice::Key => euphoria_core::tags::LabelContent::Key,
            ExportLabelContentChoice::Energy => euphoria_core::tags::LabelContent::Energy,
            ExportLabelContentChoice::KeyTempoEnergy => {
                euphoria_core::tags::LabelContent::KeyTempoAndEnergy
            }
        }
    }
}

#[derive(Debug, Args)]
pub struct VirtualDjArguments {
    /// Audio files, or folders to search recursively.
    #[arg(required_unless_present = "playlist", conflicts_with = "playlist")]
    paths: Vec<PathBuf>,
    /// Export the tracks of a playlist built in the desktop app, by name,
    /// in place of files and folders.
    #[arg(long, value_name = "NAME")]
    playlist: Option<String>,
    /// Your VirtualDJ database.xml. Found by itself in the VirtualDJ folder
    /// of your home folder; give it for tracks on another drive, whose
    /// songs are in VirtualDJ/database.xml on that drive.
    #[arg(long, value_name = "FILE")]
    database: Option<PathBuf>,
    /// Where the key and energy label, such as "8A - Energy 7", goes. The
    /// text already there is kept.
    #[arg(long, value_enum, default_value_t, value_name = "WHERE")]
    label: LabelChoice,
    /// How the key is written in the label. VirtualDJ's Key column shows
    /// the key in the notation set in its own options.
    #[arg(long, value_enum, default_value_t, value_name = "NOTATION")]
    key_notation: TraktorKeyNotationChoice,
    /// What the label says: the key, the energy, both, or both with the
    /// tempo between them, as "8A - 124 - Energy 7". The default is
    /// `key-energy`.
    #[arg(long, value_enum, default_value_t, value_name = "WHAT")]
    label_content: ExportLabelContentChoice,
    /// Camelot numbers 1 to 9 in the label take a leading zero, "05A", so
    /// that text sorting keeps them together.
    #[arg(long)]
    pad_camelot: bool,
    /// Write each track's beat grid, except grids rated low confidence,
    /// which VirtualDJ keeps its own for.
    #[arg(long)]
    beat_grid: bool,
    /// Write cues where each track's sections start, as hot cues 1 to 8,
    /// on tracks whose beat grid is written. A song that has cues of its
    /// own in VirtualDJ keeps them and gets none.
    #[arg(long, requires = "beat_grid")]
    cues: bool,
    /// How the cues are coloured: by the energy of the section each one
    /// starts, from blue for calm to red for intense, or in the colours VirtualDJ
    /// gives its pads. Your own cues keep their pad colour either way.
    #[arg(
        long,
        value_enum,
        default_value_t,
        value_name = "COLOURS",
        requires = "cues"
    )]
    cue_colors: CueColorsChoice,
    /// Euphoria's hot cues replace the cues a song already has in
    /// VirtualDJ. Needs --cues.
    #[arg(long, requires = "cues")]
    replace_cues: bool,
    /// Show what would change and write nothing.
    #[arg(long)]
    dry_run: bool,
    /// Write without asking for confirmation.
    #[arg(long, short = 'y', conflicts_with = "dry_run")]
    yes: bool,
    #[command(flatten)]
    analysis: AnalysisOptions,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub enum CueColorsChoice {
    /// By the energy of each cue's section.
    #[default]
    Energy,
    /// The colours each program gives its pads.
    Fixed,
}

impl From<CueColorsChoice> for CueColours {
    fn from(choice: CueColorsChoice) -> Self {
        match choice {
            CueColorsChoice::Energy => CueColours::Energy,
            CueColorsChoice::Fixed => CueColours::Fixed,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum KeyNotationChoice {
    /// Camelot codes such as 8A.
    #[default]
    Camelot,
    /// Musical names such as Am.
    Musical,
    /// Open Key codes such as 1m.
    OpenKey,
}

impl From<KeyNotationChoice> for KeyNotation {
    fn from(choice: KeyNotationChoice) -> Self {
        match choice {
            KeyNotationChoice::Camelot => KeyNotation::Camelot,
            KeyNotationChoice::Musical => KeyNotation::Musical,
            KeyNotationChoice::OpenKey => KeyNotation::OpenKey,
        }
    }
}

pub fn run(target: ExportTarget) -> Result<ExitCode> {
    match target {
        ExportTarget::Rekordbox(arguments) => export_to_rekordbox(&arguments),
        ExportTarget::Traktor(arguments) => export_to_traktor(&arguments),
        ExportTarget::Engine(arguments) => export_to_engine(&arguments),
        ExportTarget::Virtualdj(arguments) => export_to_virtualdj(&arguments),
        ExportTarget::M3u8(arguments) => export_to_m3u8(&arguments),
    }
}

/// Which DJ program an export is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Rekordbox,
    Traktor,
    Engine,
    VirtualDj,
}

impl Program {
    /// The program's name as it spells it.
    pub fn name(self) -> &'static str {
        match self {
            Program::Rekordbox => "rekordbox",
            Program::Traktor => "Traktor",
            Program::Engine => "Engine DJ",
            Program::VirtualDj => "VirtualDJ",
        }
    }
}

/// What every library export is asked for, whatever the program.
struct ExportRequest<'arguments> {
    program: Program,
    paths: &'arguments [PathBuf],
    playlist: Option<&'arguments str>,
    output: &'arguments Path,
    force: bool,
    no_playlists: bool,
    beat_grid: bool,
    cues: bool,
    cue_colours: CueColours,
    collection: Option<&'arguments Path>,
    /// Whether the beat grids of `collection` replace the detected ones.
    import_grids: bool,
    /// The collection files an export must never overwrite: the installed
    /// collections of the program on this computer.
    protected_collections: Vec<PathBuf>,
    allow_unmatched_cued_tracks: bool,
    /// Whether the cues of the tracks that already have them in the
    /// program are replaced instead of kept.
    replace_cues: bool,
    analysis: &'arguments AnalysisOptions,
}

fn export_to_rekordbox(arguments: &RekordboxArguments) -> Result<ExitCode> {
    let options = ExportOptions {
        key_notation: arguments.key_notation.into(),
        replace_cues: arguments.replace_cues,
    };
    export_library(
        &ExportRequest {
            program: Program::Rekordbox,
            paths: &arguments.paths,
            playlist: arguments.playlist.as_deref(),
            output: &arguments.output,
            force: arguments.force,
            no_playlists: arguments.no_playlists,
            beat_grid: arguments.beat_grid,
            cues: arguments.cues,
            cue_colours: arguments.cue_colors.into(),
            collection: arguments.collection.as_deref(),
            import_grids: true,
            protected_collections: Vec::new(),
            allow_unmatched_cued_tracks: arguments.allow_unmatched_cued_tracks,
            replace_cues: arguments.replace_cues,
            analysis: &arguments.analysis,
        },
        collection::tracks_with_cues,
        |output_file, library, existing| write_xml_file(output_file, library, &options, existing),
    )
}

fn export_to_traktor(arguments: &TraktorArguments) -> Result<ExitCode> {
    let startup_volume = arguments
        .startup_volume
        .clone()
        .unwrap_or_else(traktor_collection::startup_volume_name);
    let options = TraktorOptions {
        key_notation: arguments.key_notation.into(),
        startup_volume: startup_volume.clone(),
        modified: ModifiedTime::now(),
        replace_cues: arguments.replace_cues,
    };
    export_library(
        &ExportRequest {
            program: Program::Traktor,
            paths: &arguments.paths,
            playlist: arguments.playlist.as_deref(),
            output: &arguments.output,
            force: arguments.force,
            no_playlists: arguments.no_playlists,
            beat_grid: arguments.beat_grid,
            cues: arguments.cues,
            cue_colours: CueColours::Fixed,
            collection: arguments.collection.as_deref(),
            import_grids: false,
            protected_collections: traktor_collection::installed_collections(),
            allow_unmatched_cued_tracks: arguments.allow_unmatched_cued_tracks,
            replace_cues: arguments.replace_cues,
            analysis: &arguments.analysis,
        },
        |collection| traktor_collection::tracks_with_cues(collection, &startup_volume),
        |output_file, library, existing| write_nml_file(output_file, library, &options, existing),
    )
}

fn export_library(
    request: &ExportRequest<'_>,
    read_cued_tracks: impl Fn(&Path) -> checks::Result<CuedTracks>,
    write: impl FnOnce(&Path, &Library, ExistingFile) -> Result<(), EuphoriaError>,
) -> Result<ExitCode> {
    let program = request.program;
    let output_file = plain(
        std::path::absolute(request.output)
            .with_context(|| format!("cannot use {} as the output", request.output.display()))?,
    );
    let existing = if request.force {
        ExistingFile::Replace
    } else {
        ExistingFile::Keep
    };
    // Checked before the analysis, which can take hours on a large library.
    check_output_file(&output_file, existing)?;
    if let Some(collection) = request.collection {
        checks::check_output_is_not_a_collection(
            &output_file,
            &[collection.to_path_buf()],
            program.name(),
            "--force does not change this",
        )?;
    }
    let grids = match request.collection {
        Some(collection) if request.import_grids => {
            Some(grid_import::CollectionGrids::read(collection)?)
        }
        _ => None,
    };
    let cued_tracks = match request.collection.filter(|_| request.cues) {
        Some(collection) => {
            let cued_tracks = read_cued_tracks(collection)?;
            let protects_cues = !request.replace_cues && !request.allow_unmatched_cued_tracks;
            if !cued_tracks.unmatched.is_empty() && protects_cues {
                bail!(
                    "{}",
                    unmatched_cued_tracks_message(&cued_tracks.unmatched, collection, program)
                );
            }
            cued_tracks
        }
        None => CuedTracks::default(),
    };
    // The user's installed collection is protected even without --collection,
    // so --force never overwrites the real one.
    if !request.protected_collections.is_empty() {
        checks::check_output_is_not_a_collection(
            &output_file,
            &request.protected_collections,
            program.name(),
            "--force does not change this",
        )?;
    }
    let already_cued = &cued_tracks.paths;

    let playlist = match request.playlist {
        Some(name) => Some(find_playlist(name, request.analysis.uses_cache())?),
        None => None,
    };
    let (folders, audio_files) = match &playlist {
        Some(playlist) => (Vec::new(), playlist.files.clone()),
        None => {
            let paths = resolve(request.paths)?;
            let folders: Vec<PathBuf> =
                paths.iter().filter(|path| path.is_dir()).cloned().collect();
            let audio_files = crate::scan::find_files(&paths)?;
            (folders, audio_files)
        }
    };
    check_output_is_not_an_input(&output_file, &audio_files, &folders)?;
    let left_out_of_playlist = match &playlist {
        Some(playlist) => write_missing_files(&playlist.missing)?,
        None => LeftOutOfPlaylist::default(),
    };
    if audio_files.is_empty() {
        bail!("no audio files found, so nothing was exported");
    }

    // Before the analysis, which can take hours, and before anything is
    // written.
    batch::require_readable_user_edits(request.analysis)?;
    let CachedBatch {
        results,
        cached_count,
        store_error,
    } = batch::analyze(&audio_files, request.analysis, batch::Display::Stages)?;
    let user_edits =
        batch::user_edits(&results, request.analysis, batch::CorrectionCheck::ReadFile)?;
    let results = batch::corrected(results, &user_edits);
    let (results, grid_infos) =
        grid_import::apply(results, &user_edits, grids.as_ref(), request.analysis)?;

    let loose_playlist_name = output_file
        .file_stem()
        .map(|file_stem| file_stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| FALLBACK_PLAYLIST_NAME.to_string());
    let layout = if let Some(playlist) = &playlist {
        PlaylistLayout::Ordered {
            name: &playlist.name,
            tracks: &playlist.files,
        }
    } else if request.no_playlists {
        PlaylistLayout::CollectionOnly
    } else {
        PlaylistLayout::MirrorFolders {
            folders: &folders,
            loose_playlist_name: &loose_playlist_name,
        }
    };
    let AssembledLibrary {
        mut library,
        skipped,
        unread_tags,
    } = assemble_library_with(
        results,
        layout,
        ExportContents {
            beat_grid: request.beat_grid,
            cues: request.cues,
            edited_cues: batch::edited_cues(&user_edits),
            saved_loops: batch::saved_loops(&user_edits),
            cue_colours: request.cue_colours,
        },
    );
    // A track that has cues of its own is left out of the file, so that no
    // import of the file can change them, or kept when the cues are to be
    // replaced.
    let cued_paths = checks::split_cued_tracks(&mut library, already_cued, request.replace_cues);
    let left_out = if request.replace_cues {
        0
    } else {
        cued_paths.len()
    };

    // The file is written before anything is reported, so that a reader of
    // standard error that goes away cannot stop the export.
    let written = if library.tracks.is_empty() && left_out > 0 {
        Err(anyhow!(
            "every track already has cues in your {} collection, so nothing was \
             written; export again without --cues to update their key and tempo",
            program.name()
        ))
    } else if library.tracks.is_empty() {
        Err(anyhow!(
            "none of the files could be exported, so nothing was written"
        ))
    } else {
        write(&output_file, &library, existing).map_err(with_causes)
    };

    let mut standard_error = std::io::stderr().lock();
    let theme = Theme::stderr();
    output::write_skipped_tracks(&mut standard_error, &theme, &skipped)?;
    if let (true, Some(collection)) = (grids.is_some(), request.collection) {
        let summary = grid_import::ImportSummary::of(&audio_files, &grid_infos);
        if summary.used > 0 || !summary.skipped.is_empty() {
            output::write_grid_import_summary(&mut standard_error, &theme, &summary, collection)?;
        }
    }
    written?;
    output::write_unread_tags(&mut standard_error, &theme, &unread_tags)?;
    output::write_export_summary(
        &mut standard_error,
        &theme,
        &output::ExportSummary {
            track_count: library.tracks.len(),
            playlist_count: (!request.no_playlists).then(|| playlist_count(&library.playlists)),
            cached_count,
            output_file: &output_file,
        },
    )?;
    if request.beat_grid {
        let with_grid = library
            .tracks
            .iter()
            .filter(|track| track.first_beat.is_some())
            .count();
        output::write_beat_grid_summary(
            &mut standard_error,
            with_grid,
            library.tracks.len(),
            program,
        )?;
    }
    if request.cues {
        let with_cues = library
            .tracks
            .iter()
            .filter(|track| !track.cue_points.is_empty())
            .count();
        output::write_cue_summary(&mut standard_error, with_cues, library.tracks.len())?;
        if left_out > 0 {
            output::write_left_out_for_cues(&mut standard_error, left_out, program)?;
        }
        if request.replace_cues && !cued_paths.is_empty() {
            output::write_replaced_cues(&mut standard_error, cued_paths.len(), program)?;
        }
        if !cued_tracks.unmatched.is_empty() && !request.replace_cues {
            output::write_unmatched_cued_tracks(
                &mut standard_error,
                &cued_tracks.unmatched,
                program,
            )?;
        }
    }
    let (missing_count, failed_count) = output::missing_and_failed(&skipped);
    let missing_count = missing_count + left_out_of_playlist.missing;
    output::write_skipped_summary(&mut standard_error, failed_count, missing_count)?;
    output::write_import_steps(&mut standard_error, &theme, program)?;

    if let Some(store_error) = store_error {
        return Err(with_causes(store_error).context("some results were not saved to the cache"));
    }
    Ok(output::exit_status(
        failed_count > 0 || left_out_of_playlist.replaced > 0,
        missing_count > 0,
    ))
}
fn export_to_virtualdj(arguments: &VirtualDjArguments) -> Result<ExitCode> {
    let database = match &arguments.database {
        Some(path) => plain(std::path::absolute(path)?),
        None => program_files::default_virtualdj_database().ok_or_else(|| {
            anyhow!(
                "no VirtualDJ database.xml was found in your home folder; give it with --database"
            )
        })?,
    };
    if !database.is_file() {
        bail!(
            "{} is not a file; give your VirtualDJ database.xml with --database",
            database.display()
        );
    }
    if !arguments.dry_run {
        match program_files::virtualdj_is_running() {
            Some(true) => bail!(
                "VirtualDJ is running. It saves its database when it closes, which would undo the export. Close VirtualDJ and export again."
            ),
            Some(false) => {}
            None => {
                let _ = output::write_warning(
                    &mut std::io::stderr().lock(),
                    &Theme::stderr(),
                    "could not check whether VirtualDJ is running; close it before exporting",
                );
            }
        }
    }

    let playlist = match &arguments.playlist {
        Some(name) => Some(find_playlist(name, arguments.analysis.uses_cache())?),
        None => None,
    };
    let audio_files = match &playlist {
        Some(playlist) => playlist.files.clone(),
        None => crate::scan::find_files(&resolve(&arguments.paths)?)?,
    };
    let left_out_of_playlist = match &playlist {
        Some(playlist) => write_missing_files(&playlist.missing)?,
        None => LeftOutOfPlaylist::default(),
    };
    if audio_files.is_empty() {
        bail!("no audio files found, so nothing was exported");
    }

    batch::require_readable_user_edits(&arguments.analysis)?;
    let CachedBatch {
        results,
        cached_count: _,
        store_error,
    } = batch::analyze(&audio_files, &arguments.analysis, batch::Display::Stages)?;
    let user_edits = batch::user_edits(
        &results,
        &arguments.analysis,
        batch::CorrectionCheck::ReadFile,
    )?;
    let results = batch::corrected(results, &user_edits);

    let energies: HashMap<PathBuf, u8> = results
        .iter()
        .filter_map(|result| match &result.outcome {
            Ok(analysis) => analysis.energy.map(|energy| (result.path.clone(), energy)),
            Err(_) => None,
        })
        .collect();

    let AssembledLibrary {
        library,
        skipped,
        unread_tags,
    } = assemble_library_with(
        results,
        PlaylistLayout::CollectionOnly,
        ExportContents {
            beat_grid: arguments.beat_grid,
            cues: arguments.cues,
            edited_cues: batch::edited_cues(&user_edits),
            saved_loops: batch::saved_loops(&user_edits),
            cue_colours: arguments.cue_colors.into(),
        },
    );
    let virtualdj_tracks: Vec<VirtualDjTrack<'_>> = library
        .tracks
        .iter()
        .map(|track| VirtualDjTrack {
            track,
            energy: energies.get(&track.path).copied(),
        })
        .collect();
    let options = VirtualDjOptions {
        label: arguments.label.into(),
        label_notation: arguments.key_notation.into(),
        replace_cues: arguments.replace_cues,
        label_content: arguments.label_content.into(),
        pad_camelot: arguments.pad_camelot,
    };

    let now = ModifiedTime::now();
    let backup = program_files::virtualdj_backup_path(&database, now);
    let mut standard_error = std::io::stderr().lock();
    let theme = Theme::stderr();
    output::write_skipped_tracks(&mut standard_error, &theme, &skipped)?;
    output::write_unread_tags(&mut standard_error, &theme, &unread_tags)?;
    let preview = if library.tracks.is_empty() {
        Err(anyhow!(
            "none of the files could be exported, so nothing was written"
        ))
    } else {
        preview_database_update(&database, &virtualdj_tracks, &options).map_err(with_causes)
    }?;
    let (merge, decision) = if arguments.dry_run || preview.updated.is_empty() {
        (preview, Decision::Stop)
    } else {
        write_planned_update(&mut standard_error, &database, &preview.updated)?;
        let decision = decide_to_write(
            preview.updated.len(),
            &database,
            arguments.yes,
            &theme,
            &mut standard_error,
        )?;
        match decision {
            Decision::Write => (
                update_database_file(&database, &backup, &virtualdj_tracks, &options)
                    .map_err(with_causes)?,
                decision,
            ),
            _ => (preview, decision),
        }
    };
    let written = matches!(decision, Decision::Write);
    let declined = !arguments.dry_run && !written && !merge.updated.is_empty();
    let not_confirmed = if declined {
        report_nothing_written(decision, &theme, &mut standard_error)?
    } else {
        false
    };
    if written && !merge.updated.is_empty() {
        writeln!(
            standard_error,
            "Updated {} in {}",
            output::counted(merge.updated.len(), "song", "songs"),
            Printable(database.display())
        )?;
        writeln!(
            standard_error,
            "Saved the database as it was to {}",
            Printable(backup.display())
        )?;
    } else if arguments.dry_run && !merge.updated.is_empty() {
        writeln!(
            standard_error,
            "Dry run: {} of {} would be updated; nothing was written.",
            output::counted(merge.updated.len(), "song", "songs"),
            Printable(database.display())
        )?;
    } else if declined {
    } else {
        writeln!(
            standard_error,
            "No track is in {}, so nothing was written.",
            Printable(database.display())
        )?;
    }
    if !merge.not_in_database.is_empty() {
        writeln!(
            standard_error,
            "{} not in this database, so not updated:",
            output::counted(merge.not_in_database.len(), "track is", "tracks are")
        )?;
        const LISTED: usize = 10;
        for path in merge.not_in_database.iter().take(LISTED) {
            writeln!(standard_error, "  {}", Printable(path.display()))?;
        }
        if merge.not_in_database.len() > LISTED {
            writeln!(
                standard_error,
                "  and {} more",
                merge.not_in_database.len() - LISTED
            )?;
        }
        writeln!(
            standard_error,
            "Load them in VirtualDJ once, or give the database of their drive with --database, and export again."
        )?;
    }
    if arguments.beat_grid {
        let with_grid = library
            .tracks
            .iter()
            .filter(|track| track.first_beat.is_some())
            .count();
        output::write_beat_grid_summary(
            &mut standard_error,
            with_grid,
            library.tracks.len(),
            Program::VirtualDj,
        )?;
    }
    if arguments.cues {
        if !merge.kept_own_cues.is_empty() {
            writeln!(
                standard_error,
                "Kept the cues of {} that have cues in VirtualDJ.",
                output::counted(merge.kept_own_cues.len(), "song", "songs")
            )?;
        }
        if !merge.replaced_own_cues.is_empty() {
            writeln!(
                standard_error,
                "Replaced the cues of {} that already {} cues in VirtualDJ.",
                output::counted(merge.replaced_own_cues.len(), "song", "songs"),
                if merge.replaced_own_cues.len() == 1 {
                    "has"
                } else {
                    "have"
                },
            )?;
        }
        if merge.cues_without_pad > 0 {
            writeln!(
                standard_error,
                "Left out {} on no hot cue pad: VirtualDJ has no memory cues.",
                output::counted(merge.cues_without_pad, "cue", "cues")
            )?;
        }
    }
    let (missing_count, failed_count) = output::missing_and_failed(&skipped);
    let missing_count = missing_count + left_out_of_playlist.missing;
    output::write_skipped_summary(&mut standard_error, failed_count, missing_count)?;
    if written && !merge.updated.is_empty() {
        output::write_import_steps(&mut standard_error, &theme, Program::VirtualDj)?;
    }
    drop(standard_error);

    if let Some(store_error) = store_error {
        return Err(with_causes(store_error).context("some results were not saved to the cache"));
    }
    Ok(output::exit_status(
        merge.updated.is_empty()
            || failed_count > 0
            || left_out_of_playlist.replaced > 0
            || not_confirmed,
        missing_count > 0,
    ))
}

fn export_to_engine(arguments: &EngineArguments) -> Result<ExitCode> {
    let library = match &arguments.library {
        Some(folder) => plain(
            std::path::absolute(folder)
                .with_context(|| format!("cannot use {} as the library", folder.display()))?,
        ),
        None => program_files::default_engine_library().ok_or_else(|| {
            anyhow!(
                "no Engine Library folder was found in your Music folder; give it with --library"
            )
        })?,
    };
    let database = library_database(&library);
    if !database.is_file() {
        bail!(
            "{} has no Database2/m.db, so it is not an Engine DJ 2 or later library",
            library.display()
        );
    }
    if !arguments.dry_run {
        match program_files::engine_is_running() {
            Some(true) => bail!(
                "Engine DJ is running. Writing its library while it is open can damage it. \
                 Close Engine DJ and export again."
            ),
            Some(false) => {}
            None => {
                let _ = output::write_warning(
                    &mut std::io::stderr().lock(),
                    &Theme::stderr(),
                    "could not check whether Engine DJ is running; close it before exporting",
                );
            }
        }
    }
    // Checked before the analysis, which can take hours on a large library.
    preview_library_update(&database, &[], &EngineOptions::default()).map_err(with_causes)?;

    let playlist = match &arguments.playlist {
        Some(name) => Some(find_playlist(name, arguments.analysis.uses_cache())?),
        None => None,
    };
    let audio_files = match &playlist {
        Some(playlist) => playlist.files.clone(),
        None => crate::scan::find_files(&resolve(&arguments.paths)?)?,
    };
    let left_out_of_playlist = match &playlist {
        Some(playlist) => write_missing_files(&playlist.missing)?,
        None => LeftOutOfPlaylist::default(),
    };
    if audio_files.is_empty() {
        bail!("no audio files found, so nothing was exported");
    }

    batch::require_readable_user_edits(&arguments.analysis)?;
    let CachedBatch {
        results,
        store_error,
        ..
    } = batch::analyze(&audio_files, &arguments.analysis, batch::Display::Stages)?;
    let user_edits = batch::user_edits(
        &results,
        &arguments.analysis,
        batch::CorrectionCheck::ReadFile,
    )?;
    let results = batch::corrected(results, &user_edits);
    let energies: HashMap<PathBuf, u8> = results
        .iter()
        .filter_map(|result| {
            let energy = result.outcome.as_ref().ok()?.energy?;
            Some((result.path.clone(), energy))
        })
        .collect();
    let AssembledLibrary {
        library: assembled,
        skipped,
        unread_tags,
    } = assemble_library_with(
        results,
        PlaylistLayout::CollectionOnly,
        ExportContents {
            beat_grid: arguments.beat_grid,
            cues: arguments.cues,
            edited_cues: batch::edited_cues(&user_edits),
            saved_loops: batch::saved_loops(&user_edits),
            cue_colours: arguments.cue_colors.into(),
        },
    );
    let tracks: Vec<EngineTrack<'_>> = assembled
        .tracks
        .iter()
        .map(|track| EngineTrack {
            track,
            energy: energies.get(&track.path).copied(),
        })
        .collect();
    let options = EngineOptions {
        label: arguments.label.into(),
        label_notation: arguments.key_notation.into(),
        replace_cues: arguments.replace_cues,
        label_content: arguments.label_content.into(),
        pad_camelot: arguments.pad_camelot,
    };
    let now = ModifiedTime::now();
    let backup = program_files::engine_backup_path(&library, now);
    let mut standard_error = std::io::stderr().lock();
    let theme = Theme::stderr();
    output::write_skipped_tracks(&mut standard_error, &theme, &skipped)?;
    let preview = if tracks.is_empty() {
        Err(anyhow!(
            "none of the files could be exported, so nothing was written"
        ))
    } else {
        preview_library_update(&database, &tracks, &options).map_err(with_causes)
    }?;
    output::write_unread_tags(&mut standard_error, &theme, &unread_tags)?;
    let (update, decision) = if arguments.dry_run || preview.updated.is_empty() {
        (preview, Decision::Stop)
    } else {
        write_planned_update(&mut standard_error, &database, &preview.updated)?;
        let decision = decide_to_write(
            preview.updated.len(),
            &library,
            arguments.yes,
            &theme,
            &mut standard_error,
        )?;
        match decision {
            Decision::Write => (
                update_library(&database, &backup, &tracks, &options).map_err(with_causes)?,
                decision,
            ),
            _ => (preview, decision),
        }
    };
    let written = matches!(decision, Decision::Write);
    let declined = !arguments.dry_run && !written && !update.updated.is_empty();
    let not_confirmed = if declined {
        report_nothing_written(decision, &theme, &mut standard_error)?
    } else {
        false
    };
    let schema = update
        .schema
        .map(|schema| format!(" (schema {schema})"))
        .unwrap_or_default();
    let updated = output::counted(update.updated.len(), "track", "tracks");
    if update.updated.is_empty() {
        writeln!(
            standard_error,
            "No track is in {}, so nothing was written.",
            Printable(database.display())
        )?;
    } else if arguments.dry_run {
        writeln!(
            standard_error,
            "Dry run: {updated} of {}{schema} would be updated; nothing was written.",
            Printable(database.display())
        )?;
    } else if declined {
    } else {
        writeln!(
            standard_error,
            "Updated {updated} in {}{schema}",
            Printable(database.display())
        )?;
        writeln!(
            standard_error,
            "Saved the library database as it was to {}",
            Printable(backup.display())
        )?;
    }
    if !update.not_in_library.is_empty() {
        const LISTED: usize = 10;
        writeln!(
            standard_error,
            "{} not in this library, so not updated:",
            output::counted(update.not_in_library.len(), "track is", "tracks are")
        )?;
        for path in update.not_in_library.iter().take(LISTED) {
            writeln!(standard_error, "  {}", Printable(path.display()))?;
        }
        if update.not_in_library.len() > LISTED {
            writeln!(
                standard_error,
                "  and {} more",
                update.not_in_library.len() - LISTED
            )?;
        }
        writeln!(
            standard_error,
            "Add them to Engine DJ and let it analyse them, or give the library of their \
             drive with --library, and export again."
        )?;
    }
    if !update.not_analysed.is_empty() {
        writeln!(
            standard_error,
            "{} Engine DJ has not analysed got no beat grid or cues; analyse them in Engine DJ \
             and export again.",
            output::counted(update.not_analysed.len(), "track", "tracks")
        )?;
    }
    if arguments.beat_grid {
        let not_analysed: HashSet<&PathBuf> = update.not_analysed.iter().collect();
        let with_grid = assembled
            .tracks
            .iter()
            .filter(|track| {
                track.first_beat.is_some()
                    && update.updated.contains(&track.path)
                    && !not_analysed.contains(&track.path)
            })
            .count();
        output::write_beat_grid_summary(
            &mut standard_error,
            with_grid,
            update.updated.len(),
            Program::Engine,
        )?;
    }
    if arguments.cues {
        if !update.kept_own_cues.is_empty() {
            writeln!(
                standard_error,
                "Kept the hot cues of {} that have hot cues in Engine DJ.",
                output::counted(update.kept_own_cues.len(), "track", "tracks")
            )?;
        }
        if !update.replaced_own_cues.is_empty() {
            writeln!(
                standard_error,
                "Replaced the hot cues of {} that already {} hot cues in Engine DJ.",
                output::counted(update.replaced_own_cues.len(), "track", "tracks"),
                if update.replaced_own_cues.len() == 1 {
                    "has"
                } else {
                    "have"
                },
            )?;
        }
        if update.cues_left_out > 0 {
            writeln!(
                standard_error,
                "Left out {} on no pad from 1 to 8: Engine DJ has eight hot cues and no \
                 memory cues.",
                output::counted(update.cues_left_out, "cue", "cues")
            )?;
        }
    }
    let (missing_count, failed_count) = output::missing_and_failed(&skipped);
    let missing_count = missing_count + left_out_of_playlist.missing;
    output::write_skipped_summary(&mut standard_error, failed_count, missing_count)?;
    if written && !update.updated.is_empty() {
        output::write_import_steps(&mut standard_error, &theme, Program::Engine)?;
    }

    if let Some(store_error) = store_error {
        return Err(with_causes(store_error).context("some results were not saved to the cache"));
    }
    Ok(output::exit_status(
        update.updated.is_empty()
            || failed_count > 0
            || left_out_of_playlist.replaced > 0
            || not_confirmed,
        missing_count > 0,
    ))
}

fn export_to_m3u8(arguments: &M3u8Arguments) -> Result<ExitCode> {
    let output_file = plain(
        std::path::absolute(&arguments.output)
            .with_context(|| format!("cannot use {} as the output", arguments.output.display()))?,
    );
    let existing = if arguments.force {
        ExistingFile::Replace
    } else {
        ExistingFile::Keep
    };
    check_output_file(&output_file, existing)?;
    let playlist = find_playlist(&arguments.playlist, !arguments.no_cache)?;
    check_output_is_not_an_input(&output_file, &playlist.files, &[])?;
    let left_out_of_playlist = write_missing_files(&playlist.missing)?;

    let cache = if arguments.no_cache {
        None
    } else {
        batch::open_cache().and_then(CachedAnalyzer::new).ok()
    };
    let tracks: Vec<M3uTrack> = playlist
        .files
        .iter()
        .map(|path| M3uTrack {
            path: path.clone(),
            duration_seconds: cache
                .as_ref()
                .and_then(|cache| cache.stored_analysis(path))
                .map(|analysis| analysis.duration_seconds),
            display_name: display_name(path),
        })
        .collect();
    write_m3u8_file(&output_file, &playlist.name, &tracks, existing).map_err(with_causes)?;
    let _ = output::write_note(
        &mut std::io::stderr().lock(),
        &Theme::stderr(),
        format_args!(
            "exported {} {} of {} to {}",
            tracks.len(),
            if tracks.len() == 1 { "track" } else { "tracks" },
            Printable(&playlist.name),
            Printable(output_file.display())
        ),
    );
    if left_out_of_playlist.missing > 0 {
        output::write_missing_summary(&mut std::io::stderr().lock(), left_out_of_playlist.missing)?;
    }
    Ok(output::exit_status(
        left_out_of_playlist.replaced > 0,
        left_out_of_playlist.missing > 0,
    ))
}

/// "Artist - Title" from the file's tags, the title alone without an
/// artist, and the file name when the tags say nothing.
/// Says which tracks are about to be written into a DJ program's library,
/// before the confirmation.
fn write_planned_update(
    writer: &mut impl Write,
    library: &Path,
    updated: &[PathBuf],
) -> Result<()> {
    const LISTED: usize = 10;
    writeln!(
        writer,
        "{} of {} will be updated:",
        output::counted(updated.len(), "track", "tracks"),
        Printable(library.display()),
    )?;
    for path in updated.iter().take(LISTED) {
        writeln!(writer, "  {}", Printable(path.display()))?;
    }
    if updated.len() > LISTED {
        writeln!(writer, "  and {} more", updated.len() - LISTED)?;
    }
    Ok(())
}

fn decide_to_write(
    count: usize,
    library: &Path,
    yes: bool,
    theme: &Theme,
    standard_error: &mut impl Write,
) -> Result<Decision> {
    decide_with_prompt(
        count,
        false,
        yes,
        theme,
        standard_error,
        format_args!(
            "Write {} into {}? A copy is saved first. [y/N]",
            output::counted(count, "track", "tracks"),
            Printable(library.display())
        ),
    )
}

pub fn display_name(path: &Path) -> String {
    let fallback = || {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    match read_track_name(path) {
        Ok(name) => match (name.artist, name.title) {
            (Some(artist), Some(title)) => {
                format!("{} - {title}", euphoria_core::shown_artist(&artist))
            }
            (None, Some(title)) => title,
            (_, None) => fallback(),
        },
        Err(_) => fallback(),
    }
}

/// The tracks of a playlist left out of an export because they were not
/// found.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LeftOutOfPlaylist {
    /// Tracks whose file is no longer anywhere.
    pub missing: usize,
    /// Tracks whose path now holds other audio.
    pub replaced: usize,
}

/// Says which tracks of the playlist were not found, so they are left out:
/// a `missing:` line for each file that is no longer anywhere, and a
/// warning for each path that now holds other audio.
pub fn write_missing_files(missing: &[(PathBuf, EntryLocation)]) -> Result<LeftOutOfPlaylist> {
    let mut left_out = LeftOutOfPlaylist::default();
    let mut standard_error = std::io::stderr().lock();
    let theme = Theme::stderr();
    for (path, location) in missing {
        if *location == EntryLocation::Replaced {
            left_out.replaced += 1;
            output::write_warning(
                &mut standard_error,
                &theme,
                format_args!(
                    "left out {}: the file there now holds other audio than the track that was added",
                    Printable(path.display())
                ),
            )?;
        } else {
            left_out.missing += 1;
            output::write_missing(&mut standard_error, &theme, path)?;
        }
    }
    Ok(left_out)
}

/// How many cued tracks of the collection at `collection` match no file
/// here, which ones, and what to do about them.
fn unmatched_cued_tracks_message(
    unmatched: &[String],
    collection: &Path,
    program: Program,
) -> String {
    const LISTED: usize = 10;
    let mut message = format!(
        "{} with cues in {} match no file on this computer, so Euphoria cannot tell whether \
         they are among the tracks to export and cannot protect their cues:",
        output::counted(unmatched.len(), "track", "tracks"),
        collection.display()
    );
    for description in unmatched.iter().take(LISTED) {
        message.push_str("\n  ");
        message.push_str(description);
    }
    if unmatched.len() > LISTED {
        message.push_str(&format!("\n  and {} more", unmatched.len() - LISTED));
    }
    let name = program.name();
    let source = match program {
        Program::Rekordbox => "Export the collection from rekordbox on this computer",
        Program::Traktor => "Use the collection of Traktor on this computer",
        Program::Engine => "Use the library of Engine DJ on this computer",
        Program::VirtualDj => "Use the database of VirtualDJ on this computer",
    };
    message.push_str(&format!(
        "\nNothing was written. {source}, or relocate or remove those tracks in {name}. If \
         none of them is a track you are exporting, run again with \
         --allow-unmatched-cued-tracks."
    ));
    message
}

pub(crate) fn check_output_file(output_file: &Path, existing: ExistingFile) -> Result<()> {
    if output_file.is_dir() {
        bail!(
            "{} is a folder. Give --output the name of a file.",
            output_file.display()
        );
    }
    if existing == ExistingFile::Keep && output_file.symlink_metadata().is_ok() {
        bail!(
            "{} already exists. Pass --force to replace it.",
            output_file.display()
        );
    }
    Ok(checks::check_output_file(output_file, existing)?)
}

/// Refuses an output file that is one of the audio files, or that would be
/// taken for one the next time its folder is exported.
pub fn check_output_is_not_an_input(
    output_file: &Path,
    audio_files: &[PathBuf],
    folders: &[PathBuf],
) -> Result<()> {
    Ok(checks::check_output_is_not_an_input(
        output_file,
        audio_files,
        folders,
    )?)
}

pub(crate) fn resolve_output(output_file: &Path) -> Result<PathBuf> {
    Ok(checks::resolve_output(output_file)?)
}

/// The full path of each argument, with `..` and symbolic links in the
/// argument itself followed. rekordbox finds tracks by their full path, and
/// folders are compared by path to build the playlists.
fn resolve(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    paths
        .iter()
        .map(|path| {
            let full = path.canonicalize().with_context(|| {
                if matches!(path.try_exists(), Ok(false)) {
                    format!(
                        "{} is missing: moved, deleted, or on a drive that is not connected",
                        path.display()
                    )
                } else {
                    format!("cannot read {}", path.display())
                }
            })?;
            Ok(plain(full))
        })
        .collect()
}

/// Drops the Windows long-path prefix, so the paths the user is shown and
/// compared against keep the plain form, e.g. `C:\Music` and not `\\?\C:\Music`.
/// `Path::strip_prefix` is component-based and never matches the marker, so
/// the prefix is removed from the path's string form instead.
fn plain(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy().into_owned();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    PathBuf::from(s)
}

#[cfg(test)]
mod plain_tests {
    use super::plain;
    use std::path::PathBuf;

    #[test]
    fn the_long_path_prefix_is_dropped() {
        assert_eq!(
            plain(PathBuf::from(r"\\?\C:\Music\a.mp3")),
            PathBuf::from("C:\\Music\\a.mp3")
        );
    }

    #[test]
    fn a_path_without_the_prefix_is_untouched() {
        assert_eq!(plain(PathBuf::from("/C:/x")), PathBuf::from("/C:/x"));
    }
}
