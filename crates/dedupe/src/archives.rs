//! Finds zip archives whose contents already sit extracted on disk.

use crate::{Entry, ExtractedArchive, OnProgress, Progress};
use rayon::prelude::*;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct Member {
    path: PathBuf,
    size: u64,
    crc32: u32,
}

/// Lists the files in a zip from its index, without decompressing anything.
/// Hidden files and macOS metadata are left out, as they are in a scan.
fn members(path: &Path) -> zip::result::ZipResult<Option<Vec<Member>>> {
    let mut archive = zip::ZipArchive::new(BufReader::new(File::open(path)?))?;
    let mut members = Vec::new();
    for i in 0..archive.len() {
        let file = archive.by_index_raw(i)?;
        if file.is_dir() {
            continue;
        }
        // A name that escapes the extraction folder cannot be matched safely.
        let Some(name) = file.enclosed_name() else { return Ok(None) };
        let hidden = name.components().any(|c| match c {
            Component::Normal(part) => {
                part == "__MACOSX" || part.to_string_lossy().starts_with('.')
            }
            _ => false,
        });
        if !hidden {
            members.push(Member { path: name, size: file.size(), crc32: file.crc32() });
        }
    }
    Ok(Some(members))
}

fn crc32(path: &Path) -> io::Result<u32> {
    let mut hasher = crc32fast::Hasher::new();
    let mut reader = File::open(path)?;
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok(hasher.finalize());
        }
        hasher.update(&buffer[..read]);
    }
}

/// Reports archives where every file inside exists on disk with the same relative path,
/// size and checksum.
// Zip only. Names stored in a legacy encoding (older Windows tools, Thai file names)
// will not match what was extracted; decode with the system code page if that matters.
pub fn extracted(
    entries: &[Entry],
    errors: &mut Vec<String>,
    progress: OnProgress,
) -> Vec<ExtractedArchive> {
    let is_zip = |e: &&Entry| {
        e.size > 0 && e.path.extension().is_some_and(|x| x.eq_ignore_ascii_case("zip"))
    };
    let zips: Vec<&Entry> = entries.iter().filter(is_zip).collect();
    if zips.is_empty() {
        return Vec::new();
    }
    let sizes: HashMap<&Path, u64> = entries.iter().map(|e| (e.path.as_path(), e.size)).collect();
    let mut by_name: HashMap<(&OsStr, u64), Vec<&Path>> = HashMap::new();
    for entry in entries {
        if let Some(name) = entry.path.file_name() {
            by_name.entry((name, entry.size)).or_default().push(&entry.path);
        }
    }

    let (total, done) = (zips.len() as u64, AtomicU64::new(0));
    let results: Vec<Result<Option<ExtractedArchive>, String>> = zips
        .into_par_iter()
        .map(|zip| {
            let result = check(zip, &sizes, &by_name);
            progress(Progress::Archives { done: done.fetch_add(1, Ordering::Relaxed) + 1, total });
            result.map_err(|err| format!("{}: {err}", zip.path.display()))
        })
        .collect();

    let mut found = Vec::new();
    for result in results {
        match result {
            Ok(archive) => found.extend(archive),
            Err(err) => errors.push(err),
        }
    }
    found.sort_by(|a, b| b.archive_size.cmp(&a.archive_size).then_with(|| a.archive.cmp(&b.archive)));
    found
}

fn check(
    zip: &Entry,
    sizes: &HashMap<&Path, u64>,
    by_name: &HashMap<(&OsStr, u64), Vec<&Path>>,
) -> zip::result::ZipResult<Option<ExtractedArchive>> {
    let Some(members) = members(&zip.path)? else { return Ok(None) };
    let Some(first) = members.first() else { return Ok(None) };

    // Every place the first file could have landed gives one possible extraction folder.
    let candidates = by_name.get(&(first.path.file_name().unwrap(), first.size));
    let bases = candidates.into_iter().flatten().filter(|p| p.ends_with(&first.path)).map(|p| {
        let mut base = p.to_path_buf();
        for _ in first.path.components() {
            base.pop();
        }
        base
    });
    let matches = |base: &PathBuf| {
        members.iter().all(|m| sizes.get(base.join(&m.path).as_path()) == Some(&m.size))
            && members.iter().all(|m| m.size == 0 || crc32(&base.join(&m.path)).ok() == Some(m.crc32))
    };

    // Show the one top-level item when the archive has one, otherwise the folder holding them.
    let top = |m: &Member| m.path.components().next().map(|c| c.as_os_str().to_owned());
    let single_top = top(first).filter(|t| members.iter().all(|m| top(m).as_ref() == Some(t)));
    let mut extracted_to: Vec<PathBuf> = bases
        .filter(matches)
        .map(|base| match &single_top {
            Some(top) => base.join(top),
            None => base,
        })
        .collect();
    extracted_to.sort();
    extracted_to.dedup();

    Ok((!extracted_to.is_empty()).then(|| ExtractedArchive {
        archive: zip.path.clone(),
        archive_size: zip.size,
        extracted_to,
        files: members.len() as u64,
        extracted_size: members.iter().map(|m| m.size).sum(),
    }))
}
