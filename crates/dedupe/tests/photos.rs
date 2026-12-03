use dedupe::organize::{self, Kind, Options};
use std::fs;
use std::path::Path;

fn write(root: &Path, rel: &str, data: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn files(root: &Path) -> Vec<String> {
    let mut found: Vec<String> = walkdir::WalkDir::new(root)
        .into_iter()
        .map(Result::unwrap)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"))
        .collect();
    found.sort();
    found
}

#[test]
fn reads_a_photos_library_but_never_moves_it() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("photos_case");
    let _ = fs::remove_dir_all(&base);
    let (src, library, dest) = (base.join("src"), base.join("Mine.photoslibrary"), base.join("out"));
    // Two identical folders inside the library, and its database.
    write(&library, "originals/A/IMG.jpg", b"photo");
    write(&library, "originals/B/IMG.jpg", b"photo");
    write(&library, "database/Photos.sqlite", b"photo");
    write(&src, "photo.jpg", b"photo");
    write(&src, "trip/photo.jpg", b"photo");
    write(&src, "trip/notes.txt", b"notes");
    write(&src, "keep.txt", b"keep");
    let before = files(&library);

    let roots = [src.clone(), library.clone()];
    let report = dedupe::scan(&roots, false, &|_| {});
    assert_eq!(report.files_scanned, 6, "the library's database is not scanned");
    assert_eq!(report.groups.len(), 1);
    assert_eq!(report.groups[0].paths.len(), 4);

    let inside = library.join("originals/A/IMG.jpg");
    assert!(organize::plan(&report, &roots, &dest, &[inside], &Options::default()).is_err());
    let asked = Options { same_folder_duplicates: true, ..Options::default() };
    let plan = organize::plan(&report, &roots, &dest, &[], &asked).unwrap();
    assert!(plan.moves.iter().all(|m| !m.from.starts_with(&library)), "{:?}", plan.moves);
    // The loose copy is parked because the library keeps one.
    let parked: Vec<_> = plan.moves.iter().filter(|m| m.kind == Kind::DuplicateFile).collect();
    assert_eq!(parked.len(), 1);
    assert_eq!(parked[0].from, src.join("photo.jpg"));

    let applied = organize::apply(&plan, &|_| {}).unwrap();
    assert_eq!(applied.errors, [] as [String; 0]);
    assert_eq!(files(&library), before);
    assert!(dest.join("_Duplicates/src/photo.jpg").is_file());
    assert!(dest.join("Folders/trip/photo.jpg").is_file());
}
