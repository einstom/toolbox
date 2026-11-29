//! Finds folders whose whole contents are identical, so they can be handled as one unit.

use crate::{DupGroup, Entry, FolderGroup};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Node<'a> {
    files: Vec<&'a Entry>,
    subdirs: BTreeSet<&'a Path>,
}

#[derive(Clone, Copy)]
struct Signature {
    hash: blake3::Hash,
    files: u64,
    bytes: u64,
}

fn add(hasher: &mut blake3::Hasher, name: &OsStr, kind: u8, content: &[u8]) {
    let name = name.as_encoded_bytes();
    hasher.update(&(name.len() as u64).to_le_bytes());
    hasher.update(name);
    hasher.update(&[kind]);
    hasher.update(&(content.len() as u64).to_le_bytes());
    hasher.update(content);
}

/// Two folders match when every file in them, at every depth, has the same relative path
/// and the same content. Hidden files are ignored, as they are everywhere in a scan.
///
/// `opaque` lists paths whose contents the scan did not read; a folder containing one is
/// never reported, because it cannot be shown to be identical.
pub fn identical(
    entries: &[Entry],
    groups: &[DupGroup],
    opaque: &[PathBuf],
    roots: &[PathBuf],
) -> Vec<FolderGroup> {
    let roots: HashSet<&Path> = roots.iter().map(PathBuf::as_path).collect();
    let is_top = |dir: &Path| {
        dir.parent().is_none()
            || (roots.contains(dir) && !dir.ancestors().skip(1).any(|a| roots.contains(a)))
    };

    let mut nodes: HashMap<&Path, Node> = HashMap::new();
    for entry in entries {
        let Some(mut dir) = entry.path.parent() else { continue };
        nodes.entry(dir).or_default().files.push(entry);
        while !is_top(dir) {
            let parent = dir.parent().unwrap();
            if !nodes.entry(parent).or_default().subdirs.insert(dir) {
                break;
            }
            dir = parent;
        }
    }

    let unknown: HashSet<&Path> = opaque.iter().flat_map(|p| p.ancestors().skip(1)).collect();
    let content: HashMap<&Path, &str> = groups
        .iter()
        .flat_map(|g| g.paths.iter().map(|p| (p.as_path(), g.hash.as_str())))
        .collect();

    // Deepest folders first, so each folder's subfolders are already signed.
    let mut dirs: Vec<&Path> = nodes.keys().copied().collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    let mut signed: HashMap<&Path, Signature> = HashMap::new();
    for dir in dirs {
        if unknown.contains(dir) {
            continue;
        }
        let node = &nodes[dir];
        let mut items: Vec<(&OsStr, u8, &[u8])> = Vec::new();
        let (mut files, mut bytes) = (node.files.len() as u64, 0);
        let mut complete = true;
        for file in &node.files {
            // A file with no byte-identical twin makes its folder unique.
            let id = if file.size == 0 { Some("") } else { content.get(file.path.as_path()).copied() };
            match id {
                Some(id) => items.push((file.path.file_name().unwrap(), b'f', id.as_bytes())),
                None => complete = false,
            }
            bytes += file.size;
        }
        for subdir in &node.subdirs {
            match signed.get(subdir) {
                Some(sig) => {
                    items.push((subdir.file_name().unwrap(), b'd', sig.hash.as_bytes()));
                    files += sig.files;
                    bytes += sig.bytes;
                }
                None => complete = false,
            }
        }
        if !complete {
            continue;
        }
        items.sort();
        let mut hasher = blake3::Hasher::new();
        for (name, kind, content) in items {
            add(&mut hasher, name, kind, content);
        }
        signed.insert(dir, Signature { hash: hasher.finalize(), files, bytes });
    }

    let mut by_hash: HashMap<blake3::Hash, (Signature, Vec<&Path>)> = HashMap::new();
    for (dir, sig) in &signed {
        by_hash.entry(sig.hash).or_insert((*sig, Vec::new())).1.push(dir);
    }
    by_hash.retain(|_, (sig, dirs)| dirs.len() > 1 && sig.bytes > 0);
    let duplicated: HashSet<&Path> = by_hash.values().flat_map(|(_, d)| d.iter().copied()).collect();

    // Report only the outermost folders: when two parents match, their subfolders match too.
    let mut result: Vec<FolderGroup> = by_hash
        .into_values()
        .filter_map(|(sig, mut dirs)| {
            dirs.sort();
            let (mut outer, inner): (Vec<&Path>, Vec<&Path>) = dirs
                .into_iter()
                .partition(|d| !d.parent().is_some_and(|p| duplicated.contains(p)));
            // A lone outer copy still duplicates folders nested in other matches; show one.
            if outer.len() == 1 {
                outer.extend(inner.first());
            }
            (outer.len() > 1).then(|| FolderGroup {
                files: sig.files,
                size: sig.bytes,
                folders: outer.into_iter().map(Path::to_path_buf).collect(),
            })
        })
        .collect();
    let extra = |g: &FolderGroup| g.size * (g.folders.len() as u64 - 1);
    result.sort_by(|a, b| extra(b).cmp(&extra(a)).then_with(|| a.folders.cmp(&b.folders)));
    result
}
