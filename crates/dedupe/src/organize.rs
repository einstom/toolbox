//! Plans a reorganization from a scan, performs it, and undoes it.
//!
//! Nothing is deleted or overwritten: files are only moved, every move is written to a
//! journal before it happens, and `undo` replays the journal backwards.

use crate::{in_photos_library as locked, OnProgress, Progress, Report, SAVED_PAGE_SUFFIX};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

/// Extra copies are parked here, under the destination, for the user to review.
pub const QUARANTINE: &str = "_Duplicates";
/// Top-level folders are moved here whole, so files that belong together stay together.
pub const FOLDERS: &str = "Folders";
const STATE_DIR: &str = ".toolbox";

const CATEGORIES: &[(&str, &[&str])] = &[
    (
        "Photos",
        &[
            "jpg", "jpeg", "png", "heic", "heif", "gif", "webp", "bmp", "tif", "tiff", "cr2",
            "cr3", "nef", "arw", "dng", "raf", "orf", "rw2",
        ],
    ),
    ("Videos", &["mp4", "mov", "m4v", "avi", "mkv", "wmv", "webm", "3gp", "mts"]),
    ("Audio", &["mp3", "m4a", "wav", "flac", "aac", "ogg", "wma", "aiff"]),
    (
        "Documents",
        &[
            "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "rtf", "md", "csv",
            "pages", "numbers", "key", "odt", "ods", "odp", "epub", "html", "htm",
        ],
    ),
    ("Archives", &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "iso"]),
    ("Installers", &["dmg", "pkg", "exe", "msi", "apk"]),
];

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn category(path: &Path) -> &'static str {
    let ext = extension(path);
    CATEGORIES.iter().find(|(_, exts)| exts.contains(&ext.as_str())).map_or("Other", |(name, _)| name)
}

// Uses the file's modified time in the local time zone. A photo's EXIF capture date would
// be more accurate for pictures that were copied or downloaded later.
fn dated(modified: Option<SystemTime>, dates: Dates) -> PathBuf {
    let format = match dates {
        Dates::Month => "%Y/%m",
        Dates::Year => "%Y",
        Dates::None => return PathBuf::new(),
    };
    match modified {
        Some(time) => {
            let time: DateTime<Local> = time.into();
            time.format(format).to_string().split('/').collect()
        }
        None => "Unknown date".into(),
    }
}

/// How loose files are split by date inside their type folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dates {
    /// `Documents/2024/05`
    #[default]
    Month,
    /// `Documents/2024`
    Year,
    /// `Documents`
    None,
}

/// Whether a path is in a folder a cloud service keeps in sync. Moving a file out of one
/// deletes it from the cloud, so of two copies the one in such a folder stays.
// Recognised by folder name only; a renamed sync folder is not noticed.
fn in_cloud(path: &Path) -> bool {
    path.components().any(|part| {
        let name = part.as_os_str().to_string_lossy().to_lowercase();
        matches!(name.as_str(), "google drive" | "my drive" | "icloud drive" | "mobile documents" | "cloudstorage")
            || ["googledrive", "onedrive", "dropbox"].iter().any(|service| name.starts_with(service))
    })
}

/// "report (1).pdf", "report copy.pdf": the name a system gives to a second copy.
fn looks_like_copy(path: &Path) -> bool {
    let numbered = |name: &str| {
        name.strip_suffix(')')
            .and_then(|rest| rest.rsplit_once(" ("))
            .is_some_and(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    [path.file_name(), path.file_stem()].into_iter().flatten().any(|name| {
        let name = name.to_string_lossy().to_lowercase();
        numbered(&name) || name.ends_with(" copy") || name.contains(" copy ") || name.contains("สำเนา")
    })
}

/// Lower is the better copy to keep: an original-looking name, then the shallowest path.
fn rank(path: &Path) -> (bool, usize, &Path) {
    (looks_like_copy(path), path.components().count(), path)
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A loose file filed under its type and date.
    Organize,
    /// A top-level folder moved whole.
    Folder,
    DuplicateFile,
    /// A whole folder that is identical to one that stays.
    DuplicateFolder,
    /// A zip whose contents are already on disk.
    ExtractedZip,
    /// A look-alike image the user chose to set aside.
    SimilarImage,
}

#[derive(Serialize, Debug, Clone)]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
    pub kind: Kind,
    pub size: u64,
}

#[derive(Serialize, Debug, Clone)]
pub struct Plan {
    pub dest: PathBuf,
    pub moves: Vec<Move>,
    /// Saved web pages, which stay where they are beside their `_files` folder.
    pub left_in_place: u64,
    /// App bundles and project folders directly in a scanned folder, which also stay.
    pub left_folders: u64,
}

#[derive(Serialize, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    pub items: u64,
    pub bytes: u64,
}

#[derive(Serialize, Debug, Default)]
pub struct Summary {
    /// Files filed under each type, by name.
    pub categories: BTreeMap<String, Tally>,
    pub folders: Tally,
    pub duplicate_files: Tally,
    pub duplicate_folders: Tally,
    pub extracted_zips: Tally,
    pub similar_images: Tally,
}

impl Plan {
    pub fn summary(&self) -> Summary {
        let mut summary = Summary::default();
        for m in &self.moves {
            let tally = match m.kind {
                Kind::Folder => &mut summary.folders,
                Kind::DuplicateFile => &mut summary.duplicate_files,
                Kind::DuplicateFolder => &mut summary.duplicate_folders,
                Kind::ExtractedZip => &mut summary.extracted_zips,
                Kind::SimilarImage => &mut summary.similar_images,
                Kind::Organize => summary.categories.entry(category(&m.from).into()).or_default(),
            };
            tally.items += 1;
            tally.bytes += m.size;
        }
        summary
    }
}

/// Hands out destination paths that collide neither with each other nor with the disk.
#[derive(Default)]
struct Names(HashSet<String>);

impl Names {
    fn claim(&mut self, wanted: PathBuf, is_dir: bool) -> PathBuf {
        // A dot in a folder name ("IDM 6.41") is not an extension.
        let name = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
        let (stem, ext) = match wanted.extension() {
            Some(ext) if !is_dir => (name(wanted.file_stem()), format!(".{}", ext.to_string_lossy())),
            _ => (name(wanted.file_name()), String::new()),
        };
        let mut candidate = wanted.clone();
        let mut n = 2;
        // Lower-cased because macOS and Windows treat `A.jpg` and `a.jpg` as one name.
        while !self.0.insert(candidate.to_string_lossy().to_lowercase())
            || candidate.symlink_metadata().is_ok()
        {
            candidate = wanted.with_file_name(format!("{stem} ({n}){ext}"));
            n += 1;
        }
        candidate
    }
}

fn real(path: &Path) -> PathBuf {
    // The path may not exist yet: resolve the part that does, so a link or a different
    // spelling of the same folder (`/tmp`, `\\?\C:\`) cannot hide where it really is.
    for ancestor in path.ancestors() {
        if let Ok(base) = fs::canonicalize(ancestor) {
            return base.join(path.strip_prefix(ancestor).unwrap_or(Path::new("")));
        }
    }
    path.to_path_buf()
}

/// The choices a user makes about a plan.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Sets of duplicates the user wants left alone, each named by any one of its paths:
    /// a folder of an identical set, a copy of a duplicate file, or an extracted zip.
    /// Nothing in such a set is treated as a duplicate.
    pub skip: Vec<PathBuf>,
    pub dates: Dates,
    /// Also park an extra copy that sits in the same folder as the copy that stays.
    pub same_folder_duplicates: bool,
    /// Move only what goes to the quarantine; everything else stays where it is.
    pub duplicates_only: bool,
}

/// Decides where everything in `report` would go under `dest`. Touches nothing.
///
/// Files directly in a scanned folder go to `dest/<type>`, split by date as
/// `options.dates` says. Each folder
/// directly in a scanned folder goes to `dest/Folders` whole, with everything in it.
/// Extra copies go to `dest/_Duplicates`, keeping their old relative path: whole folders
/// that are identical to one that stays, loose duplicate files, and loose zips that are
/// already extracted. A duplicate file inside a folder stays with its folder, unless
/// `options.same_folder_duplicates` is set and the copy that stays is in that very folder.
/// App bundles and project folders directly in a scanned folder stay where they are, as
/// do saved web pages.
///
/// Of several copies, one in a cloud-synced folder (Google Drive, OneDrive, Dropbox,
/// iCloud Drive) is the one that stays.
/// Nothing inside an Apple Photos library ever moves; a copy there counts as one that stays.
///
/// Similar-looking images are not duplicates: only those listed in `set_aside` go to the
/// quarantine, even out of a folder, and each group must keep at least one image.
pub fn plan(
    report: &Report,
    roots: &[PathBuf],
    dest: &Path,
    set_aside: &[PathBuf],
    options: &Options,
) -> Result<Plan, String> {
    if !dest.is_absolute() {
        return Err("The destination must be a full path.".into());
    }
    let real_dest = real(dest);
    if let Some(root) = roots.iter().find(|root| real_dest.starts_with(real(root))) {
        return Err(format!(
            "The destination must be outside the scanned folder {}.",
            root.display()
        ));
    }

    if set_aside.iter().any(|path| locked(path)) {
        return Err("Pictures in a Photos library cannot be set aside here. Remove them in the Photos app.".into());
    }
    let chosen: HashSet<&Path> = set_aside.iter().map(PathBuf::as_path).collect();
    let mut found = 0;
    for group in &report.similar_groups {
        let picked = group.images.iter().filter(|image| chosen.contains(image.path.as_path())).count();
        if picked == group.images.len() {
            return Err(format!(
                "Keep at least one image in each group of similar images; all copies of {} are ticked.",
                group.images[0].path.display()
            ));
        }
        found += picked;
    }
    if found != chosen.len() {
        return Err("A ticked image is not in this scan. Scan again.".into());
    }

    let tops: Vec<&PathBuf> =
        roots.iter().filter(|r| !roots.iter().any(|other| other != *r && r.starts_with(other))).collect();
    // The top-level folder a file lives in; none for a file directly in a scanned folder.
    let home = |path: &Path| {
        let root = tops.iter().find(|root| path.starts_with(root))?;
        let mut inside = path.strip_prefix(root).ok()?.components();
        let first = inside.next()?;
        inside.next().map(|_| root.join(first))
    };
    let skipped: HashSet<&Path> = report.skipped_dirs.iter().map(PathBuf::as_path).collect();
    let pinned = |path: &Path| {
        let page_files = path.file_stem().map(|stem| {
            let mut name = stem.to_os_string();
            name.push(SAVED_PAGE_SUFFIX);
            path.with_file_name(name)
        });
        matches!(extension(path).as_str(), "html" | "htm")
            && page_files.is_some_and(|dir| skipped.contains(dir.as_path()))
    };

    // Folders: keep one copy of each identical set, park the others whole.
    let listed: HashSet<&Path> =
        report.folder_groups.iter().flat_map(|g| &g.folders).map(PathBuf::as_path).collect();
    let nested = |dir: &Path| dir.ancestors().skip(1).any(|a| listed.contains(a));
    let skip: HashSet<&Path> = options.skip.iter().map(PathBuf::as_path).collect();
    let folder_groups: Vec<&crate::FolderGroup> =
        report.folder_groups.iter().filter(|g| !g.folders.iter().any(|dir| skip.contains(dir.as_path()))).collect();
    let file_groups: Vec<&crate::DupGroup> =
        report.groups.iter().filter(|g| !g.paths.iter().any(|p| skip.contains(p.as_path()))).collect();
    let mut gone: HashSet<&Path> = HashSet::new();
    for group in &folder_groups {
        // A folder nested in another identical set may leave with its parent, so it is the
        // last choice for the copy that stays.
        let keeper =
            group.folders.iter().min_by_key(|dir| (!locked(dir), !in_cloud(dir), nested(dir), rank(dir)));
        gone.extend(
            group.folders.iter().filter(|dir| Some(*dir) != keeper && !locked(dir)).map(PathBuf::as_path),
        );
    }
    let in_gone = |gone: &HashSet<&Path>, path: &Path| {
        path.ancestors().skip(1).find(|a| gone.contains(a)).map(Path::to_path_buf)
    };
    // Safety net: a folder only leaves if every file in it has a twin that stays.
    for group in &report.groups {
        let parked: Vec<PathBuf> = group.paths.iter().filter_map(|p| in_gone(&gone, p)).collect();
        if parked.len() == group.paths.len() {
            gone.remove(parked[0].as_path());
        }
    }
    let covered: Vec<&Path> =
        gone.iter().copied().filter(|dir| in_gone(&gone, dir).is_some()).collect();
    for dir in covered {
        gone.remove(dir);
    }

    // Files: only loose copies are parked, so no folder loses a file. If a copy lives in
    // a folder that one stays; otherwise the best-named loose copy does.
    let fixed = |path: &Path| locked(path) || pinned(path) || home(path).is_some();
    let mut parked_files: HashSet<&Path> = HashSet::new();
    for group in &file_groups {
        let alive: Vec<&Path> = group
            .paths
            .iter()
            .map(PathBuf::as_path)
            .filter(|p| in_gone(&gone, p).is_none())
            .collect();
        // A copy in a cloud folder is the one to keep, whatever its name.
        let cloud: Vec<&Path> = alive.iter().copied().filter(|p| in_cloud(p)).collect();
        let wanted = if cloud.is_empty() { &alive } else { &cloud };
        let keeper = match wanted.iter().any(|p| fixed(p)) {
            true => None,
            false => wanted.iter().min_by_key(|p| rank(p)).copied(),
        };
        parked_files.extend(alive.into_iter().filter(|p| Some(*p) != keeper && !fixed(p)));
    }
    // Two copies side by side in one folder: the folder still has the file after one leaves.
    let mut pulled: HashSet<&Path> = HashSet::new();
    if options.same_folder_duplicates {
        for group in &file_groups {
            let mut by_folder: BTreeMap<&Path, Vec<&Path>> = BTreeMap::new();
            for path in group.paths.iter().map(PathBuf::as_path) {
                if in_gone(&gone, path).is_none() && home(path).is_some() && !pinned(path) && !locked(path) {
                    by_folder.entry(path.parent().unwrap_or(path)).or_default().push(path);
                }
            }
            for mut copies in by_folder.into_values() {
                copies.sort_by_key(|p| rank(p));
                pulled.extend(copies.into_iter().skip(1));
            }
        }
    }
    let parked_zips: HashSet<&Path> = report
        .extracted_archives
        .iter()
        .map(|a| a.archive.as_path())
        .filter(|zip| !skip.contains(zip) && in_gone(&gone, zip).is_none() && !parked_files.contains(zip) && !fixed(zip))
        .collect();

    let quarantine = dest.join(QUARANTINE);
    let old_place = |path: &Path| {
        let root = roots.iter().filter(|r| path.starts_with(r)).max_by_key(|r| r.components().count());
        match root {
            Some(root) => Path::new(root.file_name().unwrap_or("root".as_ref()))
                .join(path.strip_prefix(root).unwrap()),
            None => path.file_name().unwrap_or("item".as_ref()).into(),
        }
    };

    let mut names = Names::default();
    let mut moves = Vec::new();
    let mut left_in_place = 0;
    let mut whole: BTreeMap<PathBuf, u64> = BTreeMap::new();
    for group in &folder_groups {
        for dir in group.folders.iter().filter(|dir| gone.contains(dir.as_path())) {
            moves.push(Move {
                from: dir.clone(),
                to: names.claim(quarantine.join(old_place(dir)), true),
                kind: Kind::DuplicateFolder,
                size: group.size,
            });
        }
    }
    for file in &report.files {
        let path = file.path.as_path();
        if in_gone(&gone, path).is_some() || locked(path) {
            continue;
        }
        if chosen.contains(path) && !parked_files.contains(path) {
            let to = names.claim(quarantine.join(old_place(path)), false);
            moves.push(Move { from: file.path.clone(), to, kind: Kind::SimilarImage, size: file.size });
            continue;
        }
        if pulled.contains(path) {
            let to = names.claim(quarantine.join(old_place(path)), false);
            moves.push(Move { from: file.path.clone(), to, kind: Kind::DuplicateFile, size: file.size });
            continue;
        }
        if let Some(folder) = home(path) {
            *whole.entry(folder).or_default() += file.size;
            continue;
        }
        if pinned(path) {
            left_in_place += 1;
            continue;
        }
        let (kind, wanted) = if parked_files.contains(path) {
            (Kind::DuplicateFile, quarantine.join(old_place(path)))
        } else if parked_zips.contains(path) {
            (Kind::ExtractedZip, quarantine.join(old_place(path)))
        } else if options.duplicates_only {
            continue;
        } else {
            let folder = dest.join(category(path)).join(dated(file.modified, options.dates));
            (Kind::Organize, folder.join(path.file_name().unwrap_or_default()))
        };
        moves.push(Move { from: file.path.clone(), to: names.claim(wanted, false), kind, size: file.size });
    }
    if options.duplicates_only {
        whole.clear();
    }
    // Last, so duplicate folders nested inside have already left for the quarantine.
    for (folder, size) in whole {
        let to = names.claim(dest.join(FOLDERS).join(folder.file_name().unwrap_or_default()), true);
        moves.push(Move { from: folder, to, kind: Kind::Folder, size });
    }
    let is_top = |dir: &&PathBuf| dir.parent().is_some_and(|parent| tops.iter().any(|root| *root == parent));
    let left_folders = report.skipped_dirs.iter().filter(is_top).count() as u64;
    Ok(Plan { dest: dest.to_path_buf(), moves, left_in_place, left_folders })
}

#[derive(Serialize, Deserialize)]
struct Record {
    from: PathBuf,
    to: PathBuf,
}

#[derive(Serialize, Debug)]
pub struct Applied {
    /// Pass this to `undo` to put everything back.
    pub journal: PathBuf,
    pub moved: u64,
    pub errors: Vec<String>,
}

#[derive(Serialize, Debug)]
pub struct Undone {
    pub restored: u64,
    pub errors: Vec<String>,
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    for entry in WalkDir::new(from) {
        let entry = entry?;
        let target = to.join(entry.path().strip_prefix(from).unwrap());
        let kind = entry.file_type();
        if kind.is_dir() {
            fs::create_dir(&target)?;
        } else if kind.is_file() {
            if fs::copy(entry.path(), &target)? != entry.metadata()?.len() {
                return Err(io::Error::other(format!("incomplete copy of {}", entry.path().display())));
            }
        } else {
            #[cfg(unix)]
            std::os::unix::fs::symlink(fs::read_link(entry.path())?, &target)?;
            #[cfg(not(unix))]
            return Err(io::Error::other(format!(
                "cannot copy the link {} to another drive",
                entry.path().display()
            )));
        }
    }
    Ok(())
}

/// For moves between drives: the original is removed only after a complete copy exists.
fn copy_then_remove(from: &Path, to: &Path) -> io::Result<()> {
    let is_dir = from.symlink_metadata()?.is_dir();
    if let Err(err) = copy_tree(from, to) {
        // Only the unfinished copy is cleaned up; the original has not been touched.
        let _ = if is_dir { fs::remove_dir_all(to) } else { fs::remove_file(to) };
        return Err(err);
    }
    if is_dir {
        fs::remove_dir_all(from)
    } else {
        fs::remove_file(from)
    }
}

// The existence check and the rename are two steps, so a file created at `to` in between
// would be replaced. Use renamex_np(RENAME_EXCL) / MoveFileEx if other programs may write
// to the destination during a move.
fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "something is already there"));
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(from, to) {
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => copy_then_remove(from, to),
        result => result,
    }
}

/// Performs `plan`. A move that cannot be done is reported and skipped; the rest continue.
pub fn apply(plan: &Plan, progress: OnProgress) -> io::Result<Applied> {
    let state = plan.dest.join(STATE_DIR);
    fs::create_dir_all(&state)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let journal = state.join(format!("journal-{stamp:015}.jsonl"));
    let mut log = OpenOptions::new().write(true).create_new(true).open(&journal)?;

    let mut applied = Applied { journal, moved: 0, errors: Vec::new() };
    let total = plan.moves.len() as u64;
    for (i, m) in plan.moves.iter().enumerate() {
        let unchanged = m.from.symlink_metadata().is_ok_and(|md| match m.kind {
            Kind::DuplicateFolder | Kind::Folder => md.is_dir(),
            _ => md.is_file() && md.len() == m.size,
        });
        let result = if !unchanged {
            Err(io::Error::other("changed or removed since the scan; scan again"))
        } else if m.to.symlink_metadata().is_ok() {
            // Checked before the journal entry: undo treats whatever sits at a recorded
            // destination as something this run put there.
            Err(io::Error::new(io::ErrorKind::AlreadyExists, "something is already at its destination"))
        } else {
            // Written before the move, so a crash can never leave a move unrecorded.
            serde_json::to_string(&Record { from: m.from.clone(), to: m.to.clone() })
                .map_err(io::Error::other)
                .and_then(|line| writeln!(log, "{line}").and_then(|()| log.flush()))
                .and_then(|()| move_path(&m.from, &m.to))
        };
        match result {
            Ok(()) => applied.moved += 1,
            Err(err) => applied.errors.push(format!("{}: {err}", m.from.display())),
        }
        let done = i as u64 + 1;
        if done % 64 == 0 || done == total {
            progress(Progress::Moving { done, total });
        }
    }
    Ok(applied)
}

/// The most recent journal under `dest` that has not been undone.
pub fn latest_journal(dest: &Path) -> Option<PathBuf> {
    fs::read_dir(dest.join(STATE_DIR))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("journal-") && name.ends_with(".jsonl") && !name.ends_with(".undone.jsonl")
        })
        .max()
}

/// Moves everything recorded in `journal` back to where it was, newest move first.
/// Safe to run again if it was interrupted or reported errors.
pub fn undo(journal: &Path, progress: OnProgress) -> io::Result<Undone> {
    let dest = journal.parent().and_then(Path::parent).unwrap_or(Path::new(""));
    let mut records = Vec::new();
    for line in BufReader::new(File::open(journal)?).lines() {
        // A crash can cut the last line short; that move never started.
        if let Ok(record) = serde_json::from_str::<Record>(&line?) {
            records.push(record);
        }
    }

    let mut undone = Undone { restored: 0, errors: Vec::new() };
    let total = records.len() as u64;
    for (i, record) in records.iter().rev().enumerate() {
        // Recorded but not at its destination: the move failed or was already undone.
        if record.to.symlink_metadata().is_ok() {
            let result = if record.from.symlink_metadata().is_ok() {
                Err(io::Error::new(io::ErrorKind::AlreadyExists, "its old place is taken"))
            } else {
                move_path(&record.to, &record.from)
            };
            match result {
                Ok(()) => {
                    undone.restored += 1;
                    // Tidy folders the move created; `remove_dir` refuses non-empty ones.
                    let made = record.to.ancestors().skip(1).take_while(|d| *d != dest && d.starts_with(dest));
                    for dir in made {
                        if fs::remove_dir(dir).is_err() {
                            break;
                        }
                    }
                }
                Err(err) => undone.errors.push(format!("{}: {err}", record.to.display())),
            }
        }
        let done = i as u64 + 1;
        if done % 64 == 0 || done == total {
            progress(Progress::Moving { done, total });
        }
    }
    if undone.errors.is_empty() {
        fs::rename(journal, journal.with_extension("undone.jsonl"))?;
    }
    Ok(undone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_across_drives_before_removing() {
        let root = std::env::temp_dir().join(format!("dedupe_copy_then_remove_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("from/sub")).unwrap();
        fs::write(root.join("from/a.txt"), b"alpha").unwrap();
        fs::write(root.join("from/sub/.hidden"), b"h").unwrap();

        copy_then_remove(&root.join("from"), &root.join("to")).unwrap();
        assert!(!root.join("from").exists());
        assert_eq!(fs::read(root.join("to/a.txt")).unwrap(), b"alpha");
        assert_eq!(fs::read(root.join("to/sub/.hidden")).unwrap(), b"h");

        // A copy that cannot finish leaves the original alone.
        fs::create_dir(root.join("blocked")).unwrap();
        assert!(copy_then_remove(&root.join("to"), &root.join("blocked")).is_err());
        assert_eq!(fs::read(root.join("to/a.txt")).unwrap(), b"alpha");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn numbers_a_taken_name() {
        let mut names = Names::default();
        let mut claim = |name: &str, is_dir| names.claim(Path::new("/nowhere").join(name), is_dir);
        assert_eq!(claim("a.txt", false), Path::new("/nowhere/a.txt"));
        assert_eq!(claim("A.TXT", false), Path::new("/nowhere/A (2).TXT"));
        assert_eq!(claim("IDM 6.41", true), Path::new("/nowhere/IDM 6.41"));
        assert_eq!(claim("IDM 6.41", true), Path::new("/nowhere/IDM 6.41 (2)"));
    }

    #[test]
    fn recognises_copy_names() {
        for name in ["a (1).pdf", "IDM 6.41 Build 22 (3)", "a copy.pdf", "a copy 2.pdf"] {
            assert!(looks_like_copy(Path::new(name)), "{name}");
        }
        for name in ["a.pdf", "Report (final).pdf", "copyright.txt", "IDM 6.41 Build 22"] {
            assert!(!looks_like_copy(Path::new(name)), "{name}");
        }
    }
}
