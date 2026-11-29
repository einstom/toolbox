//! Duplicate scanner and reorganizer. Scanning is read-only; only `organize` moves files.

mod archives;
mod folders;
pub mod organize;
mod similar;

use rayon::prelude::*;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;
use walkdir::{DirEntry, WalkDir};

/// Files are first compared on this many leading bytes, so most same-size
/// non-duplicates are ruled out without reading them fully.
const PARTIAL_BYTES: u64 = 64 * 1024;

/// Directories that are one unit to the user; moving files out of them breaks them.
const BUNDLE_EXTS: &[&str] = &[
    "app", "photoslibrary", "photolibrary", "aplibrary", "musiclibrary", "tvlibrary",
    "imovielibrary", "fcpbundle", "logicx", "band", "framework", "bundle", "plugin", "kext",
    "xcodeproj", "xcworkspace", "sparsebundle",
];
const PROJECT_MARKERS: &[&str] = &[
    ".git", ".svn", ".hg", "package.json", "node_modules", "Cargo.toml", "go.mod",
    "pyproject.toml", "setup.py", "requirements.txt", "pyvenv.cfg", "conda-meta", "pom.xml",
    "build.gradle", "composer.json", "Gemfile", "CMakeLists.txt", "Makefile",
];
/// A browser saves a web page as `name.html` next to a `name_files` folder.
pub(crate) const SAVED_PAGE_SUFFIX: &str = "_files";

/// Reported while a scan runs, so a UI can show what is happening.
#[derive(Serialize, Debug, Clone, Copy)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum Progress {
    Listing { files: u64 },
    Hashing { done: u64, total: u64 },
    Images { done: u64, total: u64 },
    Archives { done: u64, total: u64 },
    Moving { done: u64, total: u64 },
}
pub type OnProgress<'a> = &'a (dyn Fn(Progress) + Sync);

#[derive(Serialize, Debug, Clone)]
pub struct DupGroup {
    /// Size of each file in the group.
    pub size: u64,
    pub hash: String,
    // Serializing fails on non-UTF-8 paths; APFS and NTFS names are always valid Unicode.
    pub paths: Vec<PathBuf>,
}

#[derive(Serialize, Debug, Default, Clone)]
pub struct Report {
    pub files_scanned: u64,
    pub bytes_scanned: u64,
    /// Cloud placeholders not downloaded to this machine; reading them would download them.
    pub skipped_cloud_only: u64,
    /// Bundles and project folders left untouched.
    pub skipped_dirs: Vec<PathBuf>,
    pub errors: Vec<String>,
    /// Sorted by reclaimable bytes, largest first.
    pub groups: Vec<DupGroup>,
    pub wasted_bytes: u64,
    /// Images that look alike but differ in bytes. Empty unless requested.
    pub similar_groups: Vec<SimilarGroup>,
    pub images_compared: u64,
    /// Folders whose entire contents are identical, outermost only.
    pub folder_groups: Vec<FolderGroup>,
    /// Zip archives whose contents are already extracted on disk.
    pub extracted_archives: Vec<ExtractedArchive>,
    /// Every file the scan saw, for planning a reorganization.
    #[serde(skip)]
    pub(crate) files: Vec<Entry>,
}

#[derive(Serialize, Debug, Clone)]
pub struct FolderGroup {
    /// Files in each copy, counting subfolders.
    pub files: u64,
    /// Bytes in each copy.
    pub size: u64,
    pub folders: Vec<PathBuf>,
}

#[derive(Serialize, Debug, Clone)]
pub struct ExtractedArchive {
    pub archive: PathBuf,
    pub archive_size: u64,
    /// The extracted folder (or single file); more than one if it was extracted repeatedly.
    pub extracted_to: Vec<PathBuf>,
    pub files: u64,
    pub extracted_size: u64,
}

#[derive(Serialize, Debug, Clone)]
pub struct SimilarImage {
    pub path: PathBuf,
    pub size: u64,
    pub width: u32,
    pub height: u32,
}

#[derive(Serialize, Debug, Clone)]
pub struct SimilarGroup {
    /// Best copy first: most pixels, then largest file.
    pub images: Vec<SimilarImage>,
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Whether a file is hidden, and whether it is cloud-only (its contents are not on this disk).
#[cfg(target_os = "macos")]
fn hidden_and_cloud_only(md: &fs::Metadata) -> (bool, bool) {
    use std::os::macos::fs::MetadataExt;
    const UF_HIDDEN: u32 = 0x8000;
    const SF_DATALESS: u32 = 0x4000_0000;
    (md.st_flags() & UF_HIDDEN != 0, md.st_flags() & SF_DATALESS != 0)
}
#[cfg(windows)]
fn hidden_and_cloud_only(md: &fs::Metadata) -> (bool, bool) {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    // OFFLINE, RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS: OneDrive-style placeholders. Reading
    // one would download it.
    const NOT_LOCAL: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
    (md.file_attributes() & HIDDEN != 0, md.file_attributes() & NOT_LOCAL != 0)
}
#[cfg(not(any(target_os = "macos", windows)))]
fn hidden_and_cloud_only(_: &fs::Metadata) -> (bool, bool) {
    (false, false)
}

/// Identifies the one copy on disk that a hard-linked file shares with its other names.
#[cfg(unix)]
fn link_id(_: &Path, md: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    (md.nlink() > 1).then(|| (md.dev(), md.ino()))
}
#[cfg(windows)]
fn link_id(path: &Path, _: &fs::Metadata) -> Option<(u64, u64)> {
    let handle = winapi_util::Handle::from_path_any(path).ok()?;
    let info = winapi_util::file::information(&handle).ok()?;
    (info.number_of_links() > 1).then(|| (info.volume_serial_number(), info.file_index()))
}
#[cfg(not(any(unix, windows)))]
fn link_id(_: &Path, _: &fs::Metadata) -> Option<(u64, u64)> {
    None
}

fn is_photos_library(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
    matches!(ext.as_deref(), Some("photoslibrary" | "photolibrary"))
}

/// Files in an Apple Photos library are read, never moved: the Photos app owns them.
pub(crate) fn in_photos_library(path: &Path) -> bool {
    path.ancestors().any(is_photos_library)
}

/// Where the user's own pictures live in a Photos library; the rest is its database and
/// previews.
const PHOTOS_ORIGINALS: &[&str] = &["originals", "Masters"];

fn is_unit_dir(path: &Path) -> bool {
    let is_bundle = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| BUNDLE_EXTS.contains(&e.to_ascii_lowercase().as_str()));
    let saved_page = path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().ends_with(SAVED_PAGE_SUFFIX));
    is_bundle || saved_page || PROJECT_MARKERS.iter().any(|m| path.join(m).exists())
}

/// Lists every visible file. `opaque` receives paths the scan could not look into.
fn collect(
    roots: &[PathBuf],
    report: &mut Report,
    opaque: &mut Vec<PathBuf>,
    progress: OnProgress,
) -> Vec<Entry> {
    let mut entries = Vec::new();
    let skipped_dirs = std::cell::RefCell::new(Vec::new());
    let mut seen_links = HashSet::new();
    let mut seen_paths = HashSet::new();

    for root in roots {
        let keep = |e: &DirEntry| {
            // A root the user picked explicitly is always scanned.
            if e.depth() == 0 {
                return true;
            }
            if e.file_name().to_string_lossy().starts_with('.') {
                return false;
            }
            if e.metadata().is_ok_and(|md| hidden_and_cloud_only(&md).0) {
                return false;
            }
            if e.file_type().is_dir() && is_unit_dir(e.path()) {
                skipped_dirs.borrow_mut().push(e.path().to_path_buf());
                return false;
            }
            true
        };
        let starts: Vec<PathBuf> = if is_photos_library(root) {
            let found: Vec<PathBuf> =
                PHOTOS_ORIGINALS.iter().map(|dir| root.join(dir)).filter(|dir| fs::read_dir(dir).is_ok()).collect();
            if found.is_empty() {
                report.errors.push(format!(
                    "Cannot read the photos in {}. Allow this app to access Photos in the system privacy settings, then scan again.",
                    root.display()
                ));
            }
            found
        } else {
            vec![root.clone()]
        };
        let walk = starts
            .iter()
            .flat_map(|start| WalkDir::new(start).sort_by_file_name().into_iter().filter_entry(&keep));
        for entry in walk {
            let entry = match entry {
                Ok(e) => e,
                Err(err) => {
                    opaque.extend(err.path().map(Path::to_path_buf));
                    report.errors.push(err.to_string());
                    continue;
                }
            };
            if entry.file_type().is_dir() {
                continue;
            }
            // Symlinks are not followed: the target is scanned where it really lives.
            if !entry.file_type().is_file() {
                opaque.push(entry.into_path());
                continue;
            }
            let md = match entry.metadata() {
                Ok(md) => md,
                Err(err) => {
                    opaque.push(entry.into_path());
                    report.errors.push(err.to_string());
                    continue;
                }
            };
            if hidden_and_cloud_only(&md).1 {
                report.skipped_cloud_only += 1;
                opaque.push(entry.into_path());
                continue;
            }
            // Hard links share one copy on disk, so deleting one frees nothing.
            if link_id(entry.path(), &md).is_some_and(|id| !seen_links.insert(id)) {
                opaque.push(entry.into_path());
                continue;
            }
            // Overlapping roots must not report a file as a duplicate of itself.
            if !seen_paths.insert(entry.path().to_path_buf()) {
                continue;
            }
            report.files_scanned += 1;
            if report.files_scanned % 1000 == 0 {
                progress(Progress::Listing { files: report.files_scanned });
            }
            report.bytes_scanned += md.len();
            entries.push(Entry { path: entry.into_path(), size: md.len(), modified: md.modified().ok() });
        }
    }
    let mut skipped_dirs = skipped_dirs.into_inner();
    skipped_dirs.sort();
    skipped_dirs.dedup();
    opaque.extend(skipped_dirs.iter().cloned());
    report.skipped_dirs = skipped_dirs;
    entries
}

fn hash_file(path: &Path, limit: u64) -> io::Result<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    io::copy(&mut File::open(path)?.take(limit), &mut hasher)?;
    Ok(hasher.finalize())
}

/// Splits each candidate group by the hash of the first `limit` bytes of its files.
// Hashes in parallel, which is slower on spinning disks; hash per-device if that matters.
fn refine(
    groups: Vec<Vec<Entry>>,
    limit: u64,
    errors: &mut Vec<String>,
    progress: OnProgress,
) -> Vec<(blake3::Hash, Vec<Entry>)> {
    let flat: Vec<(usize, Entry)> = groups
        .into_iter()
        .enumerate()
        .flat_map(|(i, g)| g.into_iter().map(move |e| (i, e)))
        .collect();
    let (total, done) = (flat.len() as u64, AtomicU64::new(0));
    let hashed: Vec<_> = flat
        .into_par_iter()
        .map(|(i, e)| {
            let h = hash_file(&e.path, limit);
            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
            if done % 64 == 0 || done == total {
                progress(Progress::Hashing { done, total });
            }
            (i, e, h)
        })
        .collect();
    let mut by_hash: HashMap<(usize, blake3::Hash), Vec<Entry>> = HashMap::new();
    for (i, e, h) in hashed {
        match h {
            Ok(h) => by_hash.entry((i, h)).or_default().push(e),
            Err(err) => errors.push(format!("{}: {err}", e.path.display())),
        }
    }
    by_hash.into_iter().filter(|(_, v)| v.len() > 1).map(|((_, h), v)| (h, v)).collect()
}

fn find_similar(images: Vec<(PathBuf, u64)>, report: &mut Report, progress: OnProgress) {
    // Byte-identical copies are already reported, so one of each stands in for the rest.
    let extra_copies: HashSet<&PathBuf> =
        report.groups.iter().flat_map(|g| g.paths.iter().skip(1)).collect();
    let images: Vec<_> = images.into_iter().filter(|(p, _)| !extra_copies.contains(p)).collect();

    let (total, done) = (images.len() as u64, AtomicU64::new(0));
    let results: Vec<_> = images
        .into_par_iter()
        .map(|(path, size)| {
            let print = similar::fingerprint(&path);
            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
            if done % 16 == 0 || done == total {
                progress(Progress::Images { done, total });
            }
            (path, size, print)
        })
        .collect();
    let mut infos = Vec::new();
    let mut prints = Vec::new();
    for (path, size, print) in results {
        match print {
            Ok(Some(p)) => {
                infos.push(Some(SimilarImage { path, size, width: p.width, height: p.height }));
                prints.push(p);
            }
            Ok(None) => {}
            Err(err) => report.errors.push(format!("{}: {err}", path.display())),
        }
    }
    report.images_compared = prints.len() as u64;

    report.similar_groups = similar::group(&prints)
        .into_iter()
        .map(|indices| {
            let mut images: Vec<SimilarImage> =
                indices.into_iter().map(|i| infos[i].take().unwrap()).collect();
            let pixels = |i: &SimilarImage| i.width as u64 * i.height as u64;
            images.sort_by(|a, b| {
                (pixels(b), b.size).cmp(&(pixels(a), a.size)).then_with(|| a.path.cmp(&b.path))
            });
            SimilarGroup { images }
        })
        .collect();
    let extra = |g: &SimilarGroup| g.images.iter().skip(1).map(|i| i.size).sum::<u64>();
    report.similar_groups.sort_by(|a, b| {
        extra(b).cmp(&extra(a)).then_with(|| a.images[0].path.cmp(&b.images[0].path))
    });
}

/// Finds byte-identical files, identical folders and already-extracted zip archives under
/// `roots`, and look-alike images if `similar_images` is set.
pub fn scan(roots: &[PathBuf], similar_images: bool, progress: OnProgress) -> Report {
    let mut report = Report::default();
    let mut opaque = Vec::new();
    let entries = collect(roots, &mut report, &mut opaque, progress);
    let all_files = entries.clone();
    let images: Vec<(PathBuf, u64)> = entries
        .iter()
        .filter(|e| similar_images && similar::is_image(&e.path))
        .map(|e| (e.path.clone(), e.size))
        .collect();

    let mut by_size: HashMap<u64, Vec<Entry>> = HashMap::new();
    // Empty files are all "identical"; listing them as duplicates would only be noise.
    for e in entries.into_iter().filter(|e| e.size > 0) {
        by_size.entry(e.size).or_default().push(e);
    }
    let candidates = by_size.into_values().filter(|g| g.len() > 1).collect();

    let (small, large): (Vec<_>, Vec<_>) = refine(candidates, PARTIAL_BYTES, &mut report.errors, progress)
        .into_iter()
        .partition(|(_, g)| g[0].size <= PARTIAL_BYTES);
    let large = large.into_iter().map(|(_, g)| g).collect();
    let confirmed = small.into_iter().chain(refine(large, u64::MAX, &mut report.errors, progress));

    report.groups = confirmed
        .map(|(hash, mut g)| {
            g.sort_by(|a, b| a.path.cmp(&b.path));
            DupGroup {
                size: g[0].size,
                hash: hash.to_hex().to_string(),
                paths: g.into_iter().map(|e| e.path).collect(),
            }
        })
        .collect();
    let wasted = |g: &DupGroup| g.size * (g.paths.len() as u64 - 1);
    report.groups.sort_by(|a, b| wasted(b).cmp(&wasted(a)).then_with(|| a.paths.cmp(&b.paths)));
    report.wasted_bytes = report.groups.iter().map(wasted).sum();
    report.folder_groups = folders::identical(&all_files, &report.groups, &opaque, roots);
    report.extracted_archives = archives::extracted(&all_files, &mut report.errors, progress);
    if similar_images {
        find_similar(images, &mut report, progress);
    }
    report.files = all_files;
    report
}
