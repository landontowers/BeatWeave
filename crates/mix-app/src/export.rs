//! Shared mix/setlist export helpers: output directory resolution, FLAC rendering, and CUE/tracklist metadata.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use mix_engine::{EngineService, RenderOptions};
use mix_stems::StemCache;
use mix_types::{CompiledMix, Ctx};

/// Whether `a` and `b` name the same existing file, however each is spelled.
pub fn is_same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Copies `from` to `to`, unless they are already the same file. They are compared as files,
/// not as spellings: `./x.set` and `x.set` are the same file, and copying a file onto itself
/// truncates it. The copy goes through a new file, renamed into place.
pub fn copy_unless_same(from: &Path, to: &Path) -> Result<(), String> {
    if is_same_file(from, to) {
        return Ok(());
    }
    let bytes = std::fs::read(from).map_err(|e| e.to_string())?;
    mix_types::write_replace(to, bytes).map_err(|e| e.to_string())
}

/// Chooses the export folder for a workspace or standalone `.mix` script when no OS fallback is needed.
pub fn resolve_export_base(
    setlist_dir: Option<&Path>,
    workspace_dir: &Path,
    script_path: Option<&Path>,
    safe_name: &str,
) -> Result<Option<PathBuf>, String> {
    if let Some(script_parent) =
        script_path.and_then(Path::parent).filter(|p| !p.as_os_str().is_empty() && !p.starts_with(workspace_dir))
    {
        return Ok(Some(
            mix_types::fsx::create_dir_within(script_parent, &["exports", safe_name])
                .ctx(format!("creating exports/{safe_name} in {}", script_parent.display()))?,
        ));
    }
    if let Some(set_dir) = setlist_dir.filter(|p| !p.as_os_str().is_empty()) {
        return Ok(Some(
            mix_types::fsx::create_dir_within(set_dir, &["exports", safe_name])
                .ctx(format!("creating exports/{safe_name} in {}", set_dir.display()))?,
        ));
    }
    Ok(None)
}

/// Resolves `(flac_path, export_dir, bundle_name)` for CLI script rendering.
pub fn resolve_export_paths(
    script: &Path,
    output: Option<PathBuf>,
    name: Option<String>,
) -> (PathBuf, PathBuf, String) {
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

/// Renders `mix` (or `[start_sec, end_sec)` of it) to `<dir>/<safe_name>.<flac|mp3>` and
/// writes optional `.cue`, `tracklist.json`, and `tracklist.txt` metadata files alongside it.
#[allow(clippy::too_many_arguments)]
pub fn export_compiled_mix(
    mix: &CompiledMix,
    stem_cache: Option<&StemCache>,
    dir: &Path,
    safe_name: &str,
    start_sec: f64,
    end_sec: Option<f64>,
    opts: &RenderOptions,
    format: mix_analysis::ExportFormat,
    export_metadata_files: bool,
    on_progress: Option<&mut dyn FnMut(f64)>,
    cancel: Option<&AtomicBool>,
) -> Result<PathBuf, String> {
    let audio_name = format!("{safe_name}.{}", format.extension());
    let audio_path = dir.join(&audio_name);
    mix_engine::render_mix_to_audio(
        mix,
        start_sec,
        end_sec,
        opts,
        stem_cache,
        &audio_path,
        format,
        on_progress,
        cancel,
    )
    .ctx(format!("rendering {}", audio_path.display()))?;
    if export_metadata_files {
        let cue_path = dir.join(format!("{safe_name}.cue"));
        let json_path = dir.join(format!("{safe_name} tracklist.json"));
        let txt_path = dir.join(format!("{safe_name} tracklist.txt"));
        mix_engine::export_metadata(mix, &audio_name, Some(&cue_path), Some(&json_path), Some(&txt_path))
            .ctx(format!("writing metadata in {}", dir.display()))?;
    }
    Ok(dir.to_path_buf())
}

/// Renders an already-loaded engine script (full or `[from, to)`) to `out_flac`, copying the source
/// `.mix` into `export_dir/<bundle_name>.mix` if distinct and optionally writing a CUE sheet.
#[allow(clippy::too_many_arguments)]
pub fn export_engine_script(
    svc: &mut EngineService,
    script: &Path,
    out_flac: &Path,
    export_dir: &Path,
    bundle_name: &str,
    from: Option<f64>,
    to: Option<f64>,
    opts: &RenderOptions,
    cue: Option<&Path>,
    on_progress: Option<&mut dyn FnMut(f64)>,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(export_dir).ctx(format!("creating {}", export_dir.display()))?;
    let copied_mix = export_dir.join(format!("{bundle_name}.mix"));
    copy_unless_same(script, &copied_mix)?;
    match (from, to) {
        (Some(s), Some(e)) => {
            svc.render_range(s, e, out_flac, opts).ctx(format!("rendering {}", out_flac.display()))?;
        }
        _ => {
            svc.render_full(out_flac, opts, on_progress).ctx(format!("rendering {}", out_flac.display()))?;
        }
    }
    if let Some(cue_path) = cue {
        let audio_name = out_flac.file_name().and_then(|s| s.to_str()).unwrap_or("mix.flac");
        svc.export_metadata(audio_name, Some(cue_path), None, None)
            .ctx(format!("writing CUE {}", cue_path.display()))?;
    }
    Ok(copied_mix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_file_is_recognised_however_it_is_spelled() {
        let tmp = tempfile::Builder::new().prefix("djmix-app-same-").tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("x.mix"), "x").unwrap();
        assert!(is_same_file(&dir.join("x.mix"), &dir.join("sub").join("..").join("x.mix")));
        assert!(!is_same_file(&dir.join("x.mix"), &dir.join("y.mix")), "a file that doesn't exist yet");
    }

    #[test]
    fn resolve_export_base_prefers_setlist_dir_for_workspace_scripts() {
        let tmp = tempfile::Builder::new().prefix("djmix-export-base-").tempdir().unwrap();
        let data_ws = tmp.path().join("data").join("workspace");
        let set_dir = tmp.path().join("sets");
        let standalone_dir = tmp.path().join("standalone");
        std::fs::create_dir_all(&data_ws).unwrap();
        std::fs::create_dir_all(&set_dir).unwrap();
        std::fs::create_dir_all(&standalone_dir).unwrap();

        let ws_script = data_ws.join("transition.mix");
        let got = resolve_export_base(Some(&set_dir), &data_ws, Some(&ws_script), "friday").unwrap();
        assert_eq!(got, Some(set_dir.join("exports").join("friday")));

        let standalone_script = standalone_dir.join("club.mix");
        let got = resolve_export_base(Some(&set_dir), &data_ws, Some(&standalone_script), "club").unwrap();
        assert_eq!(got, Some(standalone_dir.join("exports").join("club")));

        let got = resolve_export_base(None, &data_ws, Some(&ws_script), "scratch").unwrap();
        assert_eq!(got, None);
    }

    #[test]
    fn resolves_cli_export_paths_with_optional_output_and_name() {
        let (flac, dir, bundle) =
            resolve_export_paths(&PathBuf::from("examples/tech_house_test.mix"), None, Some("t".into()));
        assert_eq!(bundle, "t");
        assert_eq!(dir, PathBuf::from("exports/t"));
        assert_eq!(flac, PathBuf::from("exports/t/t.flac"));
    }
}
