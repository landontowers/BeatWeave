use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use mix_analysis::{AnalysisCache, analyze_flac_track};
use mix_engine::{
    EngineService, ImportInto, LibrarySongs, RenderOptions, TrackLocator, import_mix_file, total_mix_beats,
};
use mix_set::{
    CompiledSet, GridOverride, GridOverrides, JointKind, Setlist, SongSource, TransitionStore, WithGrids,
    compile_setlist, default_data_dir,
};

#[derive(Debug, Parser)]
#[command(name = "djmix", about = "Offline scripted DJ set mixer (FLAC)")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Validate and inspect a .mix script without rendering audio.
    Check { script: PathBuf },
    /// Analyze a FLAC file for BPM, downbeat, key, and integrated LUFS.
    Analyze { track: PathBuf },
    /// Render a .mix script (full set or time slice) into an export folder containing the .mix and .flac.
    Render {
        script: PathBuf,
        #[command(flatten)]
        render: RenderArgs,
    },
    /// Work with v2 setlists (`.set` files) and the library's saved transitions.
    #[command(subcommand)]
    Set(SetCommand),
    /// Render and play a transition or time slice directly through the audio device.
    Preview {
        script: PathBuf,
        #[arg(long, default_value_t = 0.0)]
        from: f64,
        #[arg(long)]
        to: Option<f64>,
        #[arg(long)]
        click_track: bool,
        #[arg(long)]
        solo: Option<String>,
    },
    /// Export .cue, JSON, or TXT tracklist metadata from a .mix script.
    ExportMeta {
        script: PathBuf,
        #[arg(long)]
        audio_name: String,
        #[arg(long)]
        cue: Option<PathBuf>,
        #[arg(long)]
        json: Option<PathBuf>,
        #[arg(long)]
        txt: Option<PathBuf>,
    },
}

#[derive(Debug, Args)]
struct RenderArgs {
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Export folder name under `exports/<name>/` when `-o` is omitted (defaults to script stem).
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    from: Option<f64>,
    #[arg(long)]
    to: Option<f64>,
    #[arg(long)]
    click_track: bool,
    #[arg(long)]
    solo: Option<String>,
    #[arg(long)]
    cue: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct DataArg {
    /// Library data folder holding `transitions/` and `song_grids.txt` (default: the app data folder).
    #[arg(long)]
    data: Option<PathBuf>,
}

impl DataArg {
    fn dir(&self) -> PathBuf {
        self.data.clone().unwrap_or_else(default_data_dir)
    }
}

#[derive(Debug, Subcommand)]
enum SetCommand {
    /// Start a setlist from FLAC files, in order (analysing any the library does not know).
    New {
        setlist: PathBuf,
        songs: Vec<PathBuf>,
        #[arg(long)]
        name: Option<String>,
        /// Play every song at this tempo.
        #[arg(long)]
        master_bpm: Option<f64>,
    },
    /// Resolve every transition and report where the songs land.
    Check {
        setlist: PathBuf,
        #[command(flatten)]
        data: DataArg,
    },
    /// Write the v1 .mix script a setlist plays as.
    Script {
        setlist: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[command(flatten)]
        data: DataArg,
    },
    /// Convert a v1 .mix into a setlist, saving its overlaps as library transitions.
    Import {
        mix: PathBuf,
        setlist: PathBuf,
        #[arg(long)]
        name: Option<String>,
        /// Replace library grid overrides that differ from the .mix's grids.
        #[arg(long)]
        replace_grids: bool,
        #[command(flatten)]
        data: DataArg,
    },
    /// Set (or clear) a song's beat grid in the library, overriding analysis.
    Grid {
        song: PathBuf,
        #[arg(long)]
        bpm: Option<f64>,
        /// First downbeat, in seconds.
        #[arg(long)]
        downbeat: Option<f64>,
        #[arg(long)]
        clear: bool,
        #[command(flatten)]
        data: DataArg,
    },
    /// Render a setlist into an export folder with its generated .mix and the .flac.
    Render {
        setlist: PathBuf,
        /// Render only transition N (1 = from the first song into the second), with a bar of
        /// each side around it.
        #[arg(long, conflicts_with_all = ["from", "to"])]
        joint: Option<usize>,
        #[command(flatten)]
        render: RenderArgs,
        #[command(flatten)]
        data: DataArg,
    },
}

/// Says on stderr which songs were found through the library and which are missing.
fn report_tracks(snap: &mix_engine::ProjectSnapshot) {
    if !snap.relocated_tracks.is_empty() {
        eprintln!("found {} song(s) through the library (not at the script's paths)", snap.relocated_tracks.len());
    }
    for m in &snap.missing_tracks {
        eprintln!("missing: {} (\"{}\" is not on disk or in the library; it will be silent)", m.id, m.path);
    }
}

use mix_engine::default_cache_dir;

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::Check { script } => {
            let mut svc = EngineService::new(default_cache_dir()).map_err(|e| e.to_string())?;
            let snap = svc.load_script(&script).map_err(|e| e.to_string())?;
            report_tracks(&snap);
            let beats = total_mix_beats(&snap.compiled);
            let secs = snap.compiled.tempo_map.beat_to_seconds(beats);
            println!(
                "OK: {} tracks, {} placements, {} automations, {:.2}s ({:.1} beats)",
                snap.compiled.tracks.len(),
                snap.compiled.placements.len(),
                snap.compiled.automations.len(),
                secs,
                beats
            );
        }
        Command::Analyze { track } => {
            let analyzed = analyze_flac_track("track".into(), &track).map_err(|e| e.to_string())?;
            let json = serde_json::to_string_pretty(&analyzed.asset).map_err(|e| e.to_string())?;
            println!("{json}");
        }
        Command::Render { script, render } => render_script(&script, render)?,
        Command::Set(cmd) => run_set(cmd)?,
        Command::Preview { script, from, to, click_track, solo } => {
            let mut svc = EngineService::new(default_cache_dir()).map_err(|e| e.to_string())?;
            report_tracks(&svc.load_script(&script).map_err(|e| e.to_string())?);
            let opts = RenderOptions { click_track, solo_deck: solo, ..RenderOptions::default() };
            svc.play_range(from, to, &opts).map_err(|e| e.to_string())?;
        }
        Command::ExportMeta { script, audio_name, cue, json, txt } => {
            let mut svc = EngineService::new(default_cache_dir()).map_err(|e| e.to_string())?;
            report_tracks(&svc.load_script(&script).map_err(|e| e.to_string())?);
            svc.export_metadata(&audio_name, cue.as_deref(), json.as_deref(), txt.as_deref())
                .map_err(|e| e.to_string())?;
            println!("Exported metadata");
        }
    }
    Ok(())
}

fn render_script(script: &Path, args: RenderArgs) -> Result<(), String> {
    let RenderArgs { output, name, from, to, click_track, solo, cue } = args;
    let mut svc = EngineService::new(default_cache_dir()).map_err(|e| e.to_string())?;
    report_tracks(&svc.load_script(script).map_err(|e| e.to_string())?);

    let (out_flac, export_dir, bundle_name) = resolve_export_paths(script, output, name);
    std::fs::create_dir_all(&export_dir).map_err(|e| e.to_string())?;

    // Copy the .mix script into the export folder alongside the audio
    let copied_mix = export_dir.join(format!("{bundle_name}.mix"));
    copy_unless_same(script, &copied_mix)?;

    let opts = RenderOptions { click_track, solo_deck: solo, ..RenderOptions::default() };
    match (from, to) {
        (Some(s), Some(e)) => {
            svc.render_range(s, e, &out_flac, &opts).map_err(|err| err.to_string())?;
        }
        _ => {
            let mut last_pct = 0;
            svc.render_full(
                &out_flac,
                &opts,
                Some(&mut |p| {
                    let pct = (p * 100.0) as u32;
                    if pct >= last_pct + 10 {
                        last_pct = pct;
                        eprintln!("Rendering: {pct}%");
                    }
                }),
            )
            .map_err(|err| err.to_string())?;
        }
    }
    if let Some(cue_path) = cue {
        let audio_name = out_flac.file_name().and_then(|s| s.to_str()).unwrap_or("mix.flac");
        svc.export_metadata(audio_name, Some(&cue_path), None, None).map_err(|err| err.to_string())?;
    }
    println!(
        "Exported bundle to {} ({}, {})",
        export_dir.display(),
        out_flac.file_name().and_then(|s| s.to_str()).unwrap_or("mix.flac"),
        copied_mix.file_name().and_then(|s| s.to_str()).unwrap_or("mix.mix")
    );
    Ok(())
}

fn open_store(arg: &DataArg) -> Result<TransitionStore, String> {
    let dir = arg.dir().join("transitions");
    let store = TransitionStore::open(&dir).map_err(|e| e.to_string())?;
    for (path, problem) in &store.problems {
        eprintln!("skipping transition {}: {problem}", path.display());
    }
    Ok(store)
}

fn open_grids(arg: &DataArg) -> Result<GridOverrides, String> {
    GridOverrides::open(arg.dir().join("song_grids.txt")).map_err(|e| e.to_string())
}

fn read_setlist(path: &Path) -> Result<Setlist, String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Setlist::parse(&src).map_err(|e| format!("{}: {e}", path.display()))
}

fn compile_set_file(path: &Path, data: &DataArg) -> Result<(Setlist, CompiledSet), String> {
    let set = read_setlist(path)?;
    let store = open_store(data)?;
    let grids = open_grids(data)?;
    let library = library_songs(&data.dir(), &default_cache_dir());
    let songs = WithGrids { songs: &library, grids: &grids };
    let compiled = compile_setlist(&set, &store, &songs).map_err(|e| e.to_string())?;
    for w in &compiled.warnings {
        eprintln!("warning: {w}");
    }
    Ok((set, compiled))
}

fn run_set(cmd: SetCommand) -> Result<(), String> {
    match cmd {
        SetCommand::New { setlist, songs, name, master_bpm } => {
            if setlist.exists() {
                return Err(format!("{} already exists", setlist.display()));
            }
            let cache_dir = default_cache_dir();
            let cache = AnalysisCache::new(cache_dir.clone()).map_err(|e| e.to_string())?;
            let mut library = library_songs(&default_data_dir(), &cache_dir);
            let name = name
                .unwrap_or_else(|| setlist.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
            let mut set = Setlist::new(&name);
            set.master_bpm = master_bpm;
            for path in &songs {
                eprintln!("adding {}", path.display());
                let (hash, info) = library.add_file(&cache, path).map_err(|e| format!("{}: {e}", path.display()))?;
                let file = info.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                set.insert(usize::MAX, &hash, &file);
            }
            mix_types::write_replace(&setlist, set.to_text()).map_err(|e| e.to_string())?;
            println!("Wrote {} ({} songs)", setlist.display(), set.entries.len());
        }
        SetCommand::Check { setlist, data } => {
            let (set, compiled) = compile_set_file(&setlist, &data)?;
            let tempo =
                |beat: f64| compiled.positions.iter().rev().find(|p| p.start_beat <= beat).map_or(120.0, |p| p.bpm);
            let mut secs = 0.0;
            let mut last = 0.0;
            for (i, (entry, pos)) in set.entries.iter().zip(&compiled.positions).enumerate() {
                println!(
                    "{:>3}. {}  (deck {}, from beat {:.1}, {:.0} beats at {:.2} BPM)",
                    i + 1,
                    entry.file,
                    pos.deck,
                    pos.cue_beat,
                    pos.duration_beats,
                    pos.bpm
                );
                if let Some(joint) = compiled.joints.get(i) {
                    let how = match joint.kind {
                        JointKind::Saved => format!("\"{}\"", joint.transition.name),
                        JointKind::Auto => "auto".into(),
                        JointKind::Fallback => "auto (the saved one does not fit)".into(),
                    };
                    println!("       ↳ {how}: {:.0} beats at mix beat {:.1}", joint.transition.length, joint.at_beat);
                }
                // Rough running time: each stretch at the tempo of the song starting it.
                secs += (pos.start_beat - last) * 60.0 / tempo(last);
                last = pos.start_beat;
            }
            secs += (compiled.total_beats - last) * 60.0 / tempo(last);
            let saved = compiled.joints.iter().filter(|j| j.kind == JointKind::Saved).count();
            println!(
                "OK: {} songs, {} saved transition(s), {} auto, about {}:{:02} ({:.0} beats)",
                set.entries.len(),
                saved,
                compiled.joints.len() - saved,
                (secs / 60.0) as u64,
                (secs % 60.0) as u64,
                compiled.total_beats
            );
        }
        SetCommand::Script { setlist, output, data } => {
            let (_, compiled) = compile_set_file(&setlist, &data)?;
            match output {
                Some(out) => {
                    mix_types::write_replace(&out, &compiled.script).map_err(|e| e.to_string())?;
                    println!("Wrote {}", out.display());
                }
                None => print!("{}", compiled.script),
            }
        }
        SetCommand::Import { mix, setlist, name, replace_grids, data } => {
            if setlist.exists() {
                return Err(format!("{} already exists", setlist.display()));
            }
            let cache_dir = default_cache_dir();
            let cache = AnalysisCache::new(cache_dir.clone()).map_err(|e| e.to_string())?;
            let mut library = library_songs(&data.dir(), &cache_dir);
            let locator = TrackLocator::from_cache_dir(&cache_dir);
            let mut store = open_store(&data)?;
            let mut grids = open_grids(&data)?;
            let into = ImportInto { store: &mut store, grids: &mut grids, replace_grids };
            let done = import_mix_file(&mix, name.as_deref(), &mut library, &cache, &locator, into)?;
            mix_types::write_replace(&setlist, done.setlist.to_text()).map_err(|e| e.to_string())?;
            for note in &done.notes {
                eprintln!("note: {note}");
            }
            if done.notes.iter().any(|n| n.contains("kept the library's")) {
                eprintln!("note: use --replace-grids to take the mix's grids instead");
            }
            println!(
                "Wrote {} ({} songs). Transitions: {} saved, {} already in the library. Song grids set: {}.",
                setlist.display(),
                done.setlist.entries.len(),
                done.saved,
                done.reused,
                done.grids_set
            );
        }
        SetCommand::Grid { song, bpm, downbeat, clear, data } => {
            let hash = mix_analysis::fingerprint_file(&song).map_err(|e| format!("{}: {e}", song.display()))?;
            let mut grids = open_grids(&data)?;
            let file = song.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if clear {
                let had = grids.remove(&hash).map_err(|e| e.to_string())?;
                println!("{file}: {}", if had { "back to the analysed grid" } else { "had no override" });
                return Ok(());
            }
            let cache_dir = default_cache_dir();
            let analysed = library_songs(&data.dir(), &cache_dir).song(&hash);
            let base = grids.get(&hash).map(|g| (g.bpm, g.downbeat_sec)).or(analysed.map(|i| (i.bpm, i.downbeat_sec)));
            let (Some(bpm), Some(downbeat)) = (bpm.or(base.map(|b| b.0)), downbeat.or(base.map(|b| b.1))) else {
                return Err(format!("{file} is not analysed: give both --bpm and --downbeat"));
            };
            grids
                .set(&hash, GridOverride { file: file.clone(), bpm, downbeat_sec: downbeat })
                .map_err(|e| e.to_string())?;
            println!("{file}: {bpm:.3} BPM, first downbeat {downbeat:.4}s");
        }
        SetCommand::Render { setlist, joint, mut render, data } => {
            let (set, compiled) = compile_set_file(&setlist, &data)?;
            if let Some(n) = joint {
                let j = n
                    .checked_sub(1)
                    .and_then(|i| compiled.joints.get(i))
                    .ok_or_else(|| format!("the setlist has transitions 1 to {}", compiled.joints.len()))?;
                let secs = |beat: f64| compiled.mix.tempo_map.beat_to_seconds(beat.max(0.0));
                render.from = Some(secs(j.at_beat - 4.0));
                render.to = Some(secs(j.at_beat + j.transition.length + 4.0));
                if render.name.is_none() && render.output.is_none() {
                    let stem = setlist.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    render.name = Some(format!("{stem}_joint{n}"));
                }
            }
            let stem = render.name.clone().unwrap_or_else(|| {
                setlist.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| set.name.clone())
            });
            render.name = Some(stem.clone());
            let (_, export_dir, _) = resolve_export_paths(&setlist, render.output.clone(), Some(stem.clone()));
            std::fs::create_dir_all(&export_dir).map_err(|e| e.to_string())?;
            let script = export_dir.join(format!("{stem}.mix"));
            mix_types::write_replace(&script, &compiled.script).map_err(|e| e.to_string())?;
            copy_unless_same(&setlist, &export_dir.join(format!("{stem}.set")))?;
            render_script(&script, render)?;
        }
    }
    Ok(())
}

/// The library's songs: its index in `data_dir`, and the analysis cache.
fn library_songs(data_dir: &Path, cache_dir: &Path) -> LibrarySongs {
    LibrarySongs::load(&mix_engine::library_index_path(data_dir, cache_dir), cache_dir)
}

/// Whether `a` and `b` name the same existing file, however each is spelled.
fn is_same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Copies `from` to `to`, unless they are already the same file. They are compared as files,
/// not as spellings: `./x.set` and `x.set` are the same file, and copying a file onto itself
/// truncates it. The copy goes through a new file, renamed into place.
fn copy_unless_same(from: &Path, to: &Path) -> Result<(), String> {
    if is_same_file(from, to) {
        return Ok(());
    }
    let bytes = std::fs::read(from).map_err(|e| e.to_string())?;
    mix_types::write_replace(to, bytes).map_err(|e| e.to_string())
}

fn resolve_export_paths(script: &Path, output: Option<PathBuf>, name: Option<String>) -> (PathBuf, PathBuf, String) {
    let stem = name.unwrap_or_else(|| script.file_stem().and_then(|s| s.to_str()).unwrap_or("mix").to_string());
    match output {
        Some(out) => {
            let dir = out
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            (out, dir, stem)
        }
        None => {
            let dir = PathBuf::from("exports").join(&stem);
            let out = dir.join(format!("{stem}.flac"));
            (out, dir, stem)
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_file_is_recognised_however_it_is_spelled() {
        let tmp = tempfile::Builder::new().prefix("djmix-cli-same-").tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("x.mix"), "x").unwrap();
        assert!(is_same_file(&dir.join("x.mix"), &dir.join("sub").join("..").join("x.mix")));
        assert!(!is_same_file(&dir.join("x.mix"), &dir.join("y.mix")), "a file that doesn't exist yet");
    }

    #[test]
    fn set_render_into_the_setlists_own_folder_keeps_the_setlist() {
        // `djmix set render friday.set -o friday.flac`: the export folder is `.`, so the copy
        // of the setlist is `./friday.set`, spelled differently from `friday.set` but the same
        // file. This is the only test here that changes the working directory.
        let tmp = tempfile::Builder::new().prefix("djmix-cli-setrender-").tempdir().unwrap();
        let was = std::env::current_dir().unwrap();
        std::env::set_current_dir(tmp.path()).unwrap();
        let setlist = PathBuf::from("friday.set");
        std::fs::write(&setlist, "song \"a.flac\"\n").unwrap();
        let (_, export_dir, stem) =
            resolve_export_paths(&setlist, Some(PathBuf::from("friday.flac")), Some("friday".into()));
        let set_copy = export_dir.join(format!("{stem}.set"));
        assert_ne!(set_copy, setlist, "the paths differ as spellings");
        let copied = copy_unless_same(&setlist, &set_copy);
        let text = std::fs::read_to_string(&setlist);
        std::env::set_current_dir(was).unwrap();
        copied.unwrap();
        assert_eq!(text.unwrap(), "song \"a.flac\"\n");

        // A copy into another folder is still made.
        let other = tmp.path().join("out").join("friday.set");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        copy_unless_same(&tmp.path().join("friday.set"), &other).unwrap();
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "song \"a.flac\"\n");
    }

    #[test]
    fn parses_cli_subcommands() {
        let cli =
            Cli::try_parse_from(["djmix", "render", "set.mix", "-o", "out.flac", "--click-track", "--cue", "out.cue"])
                .unwrap();
        assert!(matches!(cli.command, Command::Render { render: RenderArgs { click_track: true, .. }, .. }));
        let cli =
            Cli::try_parse_from(["djmix", "set", "render", "friday.set", "--data", "t", "--from", "0", "--to", "64"])
                .unwrap();
        assert!(matches!(
            cli.command,
            Command::Set(SetCommand::Render { render: RenderArgs { from: Some(_), .. }, .. })
        ));

        let (flac, dir, bundle) = resolve_export_paths(
            &PathBuf::from("examples/tech_house_test.mix"),
            None,
            Some("tech_house_transition".into()),
        );
        assert_eq!(bundle, "tech_house_transition");
        assert_eq!(dir, PathBuf::from("exports/tech_house_transition"));
        assert_eq!(flac, PathBuf::from("exports/tech_house_transition/tech_house_transition.flac"));
    }
}
