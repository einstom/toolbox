#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use dedupe::organize::{self, Applied, Kind, Move, Options, Plan, Summary, Undone};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};

/// Examples of each kind of move shown in the preview; the full plan stays on this side.
const SAMPLES_PER_KIND: usize = 100;

/// The last scan and the plan made from it. A plan is applied at most once.
#[derive(Default)]
struct Session {
    scan: Mutex<Option<Arc<(Vec<PathBuf>, dedupe::Report)>>>,
    plan: Mutex<Option<Plan>>,
}

#[derive(Serialize)]
struct PlanView {
    dest: PathBuf,
    total: usize,
    left_in_place: u64,
    left_folders: u64,
    summary: Summary,
    samples: Vec<Move>,
}

fn progress(app: AppHandle) -> impl Fn(dedupe::Progress) + Sync {
    move |progress| {
        let _ = app.emit("scan-progress", progress);
    }
}

#[tauri::command]
async fn scan(
    app: AppHandle,
    session: State<'_, Session>,
    roots: Vec<PathBuf>,
    similar: bool,
) -> Result<dedupe::Report, String> {
    if roots.is_empty() {
        return Err("Add at least one folder to scan.".into());
    }
    if let Some(missing) = roots.iter().find(|r| !r.is_dir()) {
        return Err(format!("Folder not found: {}", missing.display()));
    }
    *session.plan.lock().unwrap() = None;
    let scanned = tauri::async_runtime::spawn_blocking(move || {
        let report = dedupe::scan(&roots, similar, &progress(app));
        Arc::new((roots, report))
    })
    .await
    .map_err(|err| err.to_string())?;
    let report = scanned.1.clone();
    *session.scan.lock().unwrap() = Some(scanned);
    Ok(report)
}

/// The user's Apple Photos library, if it is in the usual place.
#[tauri::command]
fn photos_library() -> Option<PathBuf> {
    let library = PathBuf::from(std::env::var_os("HOME")?).join("Pictures/Photos Library.photoslibrary");
    library.is_dir().then_some(library)
}

/// Works out where everything from the last scan would go. Moves nothing.
#[tauri::command]
async fn plan(
    session: State<'_, Session>,
    dest: PathBuf,
    set_aside: Vec<PathBuf>,
    options: Options,
) -> Result<PlanView, String> {
    let scanned = session.scan.lock().unwrap().clone().ok_or("Scan your folders first.")?;
    let plan = tauri::async_runtime::spawn_blocking(move || {
        organize::plan(&scanned.1, &scanned.0, &dest, &set_aside, &options)
    })
    .await
    .map_err(|err| err.to_string())??;

    let kinds =
        [Kind::DuplicateFolder, Kind::DuplicateFile, Kind::ExtractedZip, Kind::SimilarImage, Kind::Folder, Kind::Organize];
    let samples = kinds
        .iter()
        .flat_map(|kind| plan.moves.iter().filter(move |m| m.kind == *kind).take(SAMPLES_PER_KIND))
        .cloned()
        .collect();
    let view = PlanView {
        dest: plan.dest.clone(),
        total: plan.moves.len(),
        left_in_place: plan.left_in_place,
        left_folders: plan.left_folders,
        summary: plan.summary(),
        samples,
    };
    *session.plan.lock().unwrap() = Some(plan);
    Ok(view)
}

/// Moves the files as the previewed plan says.
#[tauri::command]
async fn apply(app: AppHandle, session: State<'_, Session>) -> Result<Applied, String> {
    let plan = session.plan.lock().unwrap().take().ok_or("Preview the plan first.")?;
    // The scan no longer describes the disk once files have moved.
    *session.scan.lock().unwrap() = None;
    tauri::async_runtime::spawn_blocking(move || organize::apply(&plan, &progress(app)))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| format!("Could not start moving files: {err}"))
}

/// Puts back the most recent move made into `dest`.
#[tauri::command]
async fn undo(app: AppHandle, session: State<'_, Session>, dest: PathBuf) -> Result<Undone, String> {
    let journal = organize::latest_journal(&dest)
        .ok_or_else(|| format!("No move to undo was found in {}.", dest.display()))?;
    *session.scan.lock().unwrap() = None;
    *session.plan.lock().unwrap() = None;
    tauri::async_runtime::spawn_blocking(move || organize::undo(&journal, &progress(app)))
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| format!("Could not undo: {err}"))
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Session::default())
        .invoke_handler(tauri::generate_handler![scan, photos_library, plan, apply, undo])
        .run(tauri::generate_context!())
        .expect("failed to start the app");
}
