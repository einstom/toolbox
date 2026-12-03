use dedupe::organize::{self, Dates, Options, Kind, Tally};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

fn write(root: &Path, rel: &str, data: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, data).unwrap();
    // 15 May 2024, midday UTC: May in every time zone.
    let when = UNIX_EPOCH + Duration::from_secs(1_715_774_400);
    fs::File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
}

/// Every file under `root` with its contents, hidden ones included.
fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    walkdir::WalkDir::new(root)
        .into_iter()
        .map(Result::unwrap)
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            let rel = e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            (rel, fs::read(e.path()).unwrap())
        })
        .collect()
}

#[test]
fn moves_everything_to_its_place_and_back() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("organize_case");
    let _ = fs::remove_dir_all(&base);
    let (src, dest) = (base.join("src"), base.join("out"));

    for copy in ["A", "B"] {
        write(&src, &format!("{copy}/x.bin"), b"xxxx");
        write(&src, &format!("{copy}/sub/y.bin"), b"yyyyyy");
        write(&src, &format!("{copy}/.DS_Store"), copy.as_bytes());
    }
    write(&src, "photo.jpg", b"photo-bytes");
    write(&src, "photo (1).jpg", b"photo-bytes");
    write(&src, "doc.pdf", b"pdf");
    write(&src, "pack/a.txt", b"alpha");
    let mut zip = zip::ZipWriter::new(fs::File::create(src.join("pack.zip")).unwrap());
    zip.start_file("pack/a.txt", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"alpha").unwrap();
    zip.finish().unwrap();
    let zip_bytes = fs::read(src.join("pack.zip")).unwrap();
    write(&src, "proj/package.json", b"{}");
    write(&src, "proj/main.js", b"js");
    write(&src, "page.html", b"<html>");
    write(&src, "page_files/img.png", b"png");
    write(&src, "one/note.txt", b"first");
    write(&src, "two/note.txt", b"second");
    // A loose copy of a file that lives in a folder, and a duplicate folder nested in two
    // different folders.
    write(&src, "x.bin", b"xxxx");
    write(&src, "one/set/k.bin", b"kkkkkkk");
    write(&src, "two/set/k.bin", b"kkkkkkk");
    let before = snapshot(&src);

    let roots = [src.clone()];
    let report = dedupe::scan(&roots, false, &|_| {});
    assert!(organize::plan(&report, &roots, &src.join("Organized"), &[], &Options::default()).is_err());
    #[cfg(unix)]
    {
        // The same forbidden place reached through a link.
        std::os::unix::fs::symlink(&src, base.join("alias")).unwrap();
        assert!(organize::plan(&report, &roots, &base.join("alias/Organized"), &[], &Options::default()).is_err());
    }
    let plan = organize::plan(&report, &roots, &dest, &[], &Options::default()).unwrap();

    assert_eq!(snapshot(&src), before, "planning must not touch anything");
    let summary = plan.summary();
    assert_eq!(summary.duplicate_folders, Tally { items: 2, bytes: 17 });
    assert_eq!(summary.duplicate_files, Tally { items: 2, bytes: 15 });
    assert_eq!(summary.extracted_zips.items, 1);
    assert_eq!(summary.folders, Tally { items: 4, bytes: 33 });
    assert_eq!((plan.left_in_place, plan.left_folders), (1, 2));
    assert_eq!(plan.moves.iter().filter(|m| m.kind == Kind::Organize).count(), 2);

    let applied = organize::apply(&plan, &|_| {}).unwrap();
    assert_eq!(applied.errors, [] as [String; 0]);
    assert_eq!(applied.moved, plan.moves.len() as u64);

    let expect = |pairs: &[(&str, &[u8])]| -> BTreeMap<String, Vec<u8>> {
        pairs.iter().map(|(path, data)| (path.to_string(), data.to_vec())).collect()
    };
    let mut after = snapshot(&dest);
    after.retain(|path, _| !path.starts_with(".toolbox"));
    assert_eq!(
        after,
        expect(&[
            ("Documents/2024/05/doc.pdf", b"pdf"),
            // Folders stay whole, hidden files and all.
            ("Folders/A/.DS_Store", b"A"),
            ("Folders/A/sub/y.bin", b"yyyyyy"),
            ("Folders/A/x.bin", b"xxxx"),
            ("Folders/one/note.txt", b"first"),
            ("Folders/one/set/k.bin", b"kkkkkkk"),
            ("Folders/pack/a.txt", b"alpha"),
            ("Folders/two/note.txt", b"second"),
            ("Photos/2024/05/photo.jpg", b"photo-bytes"),
            ("_Duplicates/src/B/.DS_Store", b"B"),
            ("_Duplicates/src/B/sub/y.bin", b"yyyyyy"),
            ("_Duplicates/src/B/x.bin", b"xxxx"),
            ("_Duplicates/src/pack.zip", &zip_bytes),
            ("_Duplicates/src/photo (1).jpg", b"photo-bytes"),
            ("_Duplicates/src/two/set/k.bin", b"kkkkkkk"),
            ("_Duplicates/src/x.bin", b"xxxx"),
        ])
    );
    // Projects and saved web pages stay put.
    assert_eq!(
        snapshot(&src),
        expect(&[
            ("page.html", b"<html>"),
            ("page_files/img.png", b"png"),
            ("proj/main.js", b"js"),
            ("proj/package.json", b"{}"),
        ])
    );

    assert_eq!(organize::latest_journal(&dest), Some(applied.journal.clone()));
    let undone = organize::undo(&applied.journal, &|_| {}).unwrap();
    assert_eq!(undone.errors, [] as [String; 0]);
    assert_eq!(undone.restored, applied.moved);
    assert_eq!(snapshot(&src), before);
    let left: Vec<String> = snapshot(&dest).into_keys().collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].ends_with(".undone.jsonl"));
    assert_eq!(organize::latest_journal(&dest), None);
}

#[test]
fn never_overwrites_and_skips_changed_files() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("organize_conflicts");
    let _ = fs::remove_dir_all(&base);
    let (src, dest) = (base.join("src"), base.join("out"));
    write(&src, "a.txt", b"new a");
    write(&src, "b.txt", b"b");
    write(&src, "c.txt", b"c");
    write(&dest, "Documents/2024/05/a.txt", b"already here");

    let roots = [src.clone()];
    let report = dedupe::scan(&roots, false, &|_| {});
    let plan = organize::plan(&report, &roots, &dest, &[], &Options::default()).unwrap();
    // After planning: one file is edited and something appears where another should go.
    fs::write(src.join("b.txt"), b"edited after the scan").unwrap();
    write(&dest, "Documents/2024/05/c.txt", b"appeared later");

    let applied = organize::apply(&plan, &|_| {}).unwrap();

    assert_eq!((applied.moved, applied.errors.len()), (1, 2), "{:?}", applied.errors);
    let docs = dest.join("Documents/2024/05");
    assert_eq!(fs::read(docs.join("a.txt")).unwrap(), b"already here");
    assert_eq!(fs::read(docs.join("a (2).txt")).unwrap(), b"new a");
    assert_eq!(fs::read(docs.join("c.txt")).unwrap(), b"appeared later");
    assert_eq!(fs::read(src.join("b.txt")).unwrap(), b"edited after the scan");
    assert_eq!(fs::read(src.join("c.txt")).unwrap(), b"c");

    // Undo puts back only what this run moved.
    let undone = organize::undo(&applied.journal, &|_| {}).unwrap();
    assert_eq!((undone.restored, undone.errors.len()), (1, 0));
    assert_eq!(fs::read(src.join("a.txt")).unwrap(), b"new a");
    assert_eq!(fs::read(docs.join("a.txt")).unwrap(), b"already here");
    assert_eq!(fs::read(docs.join("c.txt")).unwrap(), b"appeared later");
}

#[test]
fn splits_by_date_only_as_far_as_asked() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("organize_dates");
    let _ = fs::remove_dir_all(&base);
    let (src, dest) = (base.join("src"), base.join("out"));
    write(&src, "doc.pdf", b"pdf");
    let roots = [src.clone()];
    let report = dedupe::scan(&roots, false, &|_| {});

    for (dates, to) in [
        (Dates::Month, "Documents/2024/05/doc.pdf"),
        (Dates::Year, "Documents/2024/doc.pdf"),
        (Dates::None, "Documents/doc.pdf"),
    ] {
        let plan = organize::plan(&report, &roots, &dest, &[], &Options { dates, ..Options::default() }).unwrap();
        assert_eq!(plan.moves.len(), 1);
        assert_eq!(plan.moves[0].to, dest.join(to));
    }
}

#[test]
fn parks_a_copy_beside_its_twin_only_when_asked() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("organize_same_folder");
    let _ = fs::remove_dir_all(&base);
    let (src, dest) = (base.join("src"), base.join("out"));
    write(&src, "work/sss.pdf", b"same");
    write(&src, "work/sss (1).pdf", b"same");
    write(&src, "work/deep/sss.pdf", b"same");
    write(&src, "backup/sss.pdf", b"same");
    // Keeps `backup` and `work/deep` from being identical folders.
    write(&src, "work/deep/d.txt", b"d");
    write(&src, "backup/b.txt", b"bb");
    let before = snapshot(&src);
    let roots = [src.clone()];
    let report = dedupe::scan(&roots, false, &|_| {});

    let plan = organize::plan(&report, &roots, &dest, &[], &Options::default()).unwrap();
    assert!(plan.moves.iter().all(|m| m.kind == Kind::Folder), "{:?}", plan.moves);

    let asked = Options { same_folder_duplicates: true, ..Options::default() };
    let plan = organize::plan(&report, &roots, &dest, &[], &asked).unwrap();
    assert_eq!(plan.summary().duplicate_files, Tally { items: 1, bytes: 4 });
    assert_eq!(plan.summary().folders, Tally { items: 2, bytes: 15 });
    let applied = organize::apply(&plan, &|_| {}).unwrap();
    assert_eq!(applied.errors, [] as [String; 0]);
    let mut after: Vec<String> = snapshot(&dest).into_keys().filter(|p| !p.starts_with(".toolbox")).collect();
    after.sort();
    assert_eq!(
        after,
        [
            "Folders/backup/b.txt",
            "Folders/backup/sss.pdf",
            "Folders/work/deep/d.txt",
            "Folders/work/deep/sss.pdf",
            "Folders/work/sss.pdf",
            "_Duplicates/src/work/sss (1).pdf",
        ]
    );
    let undone = organize::undo(&applied.journal, &|_| {}).unwrap();
    assert_eq!(undone.errors, [] as [String; 0]);
    assert_eq!(snapshot(&src), before);
}

#[test]
fn duplicates_only_leaves_everything_else_in_place() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("organize_duplicates_only");
    let _ = fs::remove_dir_all(&base);
    let (src, dest) = (base.join("src"), base.join("out"));
    write(&src, "a.pdf", b"same");
    write(&src, "a (1).pdf", b"same");
    write(&src, "doc.txt", b"doc");
    write(&src, "work/x.txt", b"x");
    write(&src, "work/y.pdf", b"yy");
    write(&src, "work/y copy.pdf", b"yy");
    for twin in ["one", "two"] {
        write(&src, &format!("{twin}/k.bin"), b"kkk");
    }
    let before = snapshot(&src);
    let roots = [src.clone()];
    let report = dedupe::scan(&roots, false, &|_| {});

    let asked = Options { duplicates_only: true, same_folder_duplicates: true, ..Options::default() };
    let plan = organize::plan(&report, &roots, &dest, &[], &asked).unwrap();
    let applied = organize::apply(&plan, &|_| {}).unwrap();
    assert_eq!(applied.errors, [] as [String; 0]);

    let moved: Vec<String> = snapshot(&dest).into_keys().filter(|p| !p.starts_with(".toolbox")).collect();
    assert_eq!(moved, ["_Duplicates/src/a (1).pdf", "_Duplicates/src/two/k.bin", "_Duplicates/src/work/y copy.pdf"]);
    let stayed: Vec<String> = snapshot(&src).into_keys().collect();
    assert_eq!(stayed, ["a.pdf", "doc.txt", "one/k.bin", "work/x.txt", "work/y.pdf"]);

    organize::undo(&applied.journal, &|_| {}).unwrap();
    assert_eq!(snapshot(&src), before);
}

#[test]
fn keeps_the_copy_in_a_cloud_folder() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("organize_cloud");
    let _ = fs::remove_dir_all(&base);
    let (home, drive, dest) = (base.join("home"), base.join("onedrive"), base.join("out"));
    // By name alone the short local paths would be kept.
    write(&home, "Google Drive/Jobot/Video/Week2/a.bin", b"video");
    write(&home, "Jobot/Week2/a.bin", b"video");
    write(&home, "r.pdf", b"report");
    write(&drive, "r.pdf", b"report");

    let roots = [home.clone(), drive.clone()];
    let report = dedupe::scan(&roots, false, &|_| {});
    let asked = Options { duplicates_only: true, ..Options::default() };
    let plan = organize::plan(&report, &roots, &dest, &[], &asked).unwrap();

    let mut moved: Vec<_> = plan.moves.iter().map(|m| m.from.clone()).collect();
    moved.sort();
    assert_eq!(moved, [home.join("Jobot"), home.join("r.pdf")]);
}

#[test]
fn leaves_alone_the_sets_the_user_unticked() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("organize_skip");
    let _ = fs::remove_dir_all(&base);
    let (src, dest) = (base.join("src"), base.join("out"));
    for copy in ["A", "B"] {
        write(&src, &format!("{copy}/x.bin"), b"xxxx");
    }
    for copy in ["C", "D"] {
        write(&src, &format!("{copy}/y.bin"), b"yyyyy");
    }
    write(&src, "a.pdf", b"same");
    write(&src, "a (1).pdf", b"same");
    write(&src, "b.pdf", b"other");
    write(&src, "b (1).pdf", b"other");
    write(&src, "pack/a.txt", b"alpha");
    let mut zip = zip::ZipWriter::new(fs::File::create(src.join("pack.zip")).unwrap());
    zip.start_file("pack/a.txt", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"alpha").unwrap();
    zip.finish().unwrap();

    let roots = [src.clone()];
    let report = dedupe::scan(&roots, false, &|_| {});
    let froms = |skip: Vec<std::path::PathBuf>| {
        let asked = Options { duplicates_only: true, skip, ..Options::default() };
        let plan = organize::plan(&report, &roots, &dest, &[], &asked).unwrap();
        let mut froms: Vec<_> = plan.moves.iter().map(|m| m.from.clone()).collect();
        froms.sort();
        froms
    };
    let all = ["B", "D", "a (1).pdf", "b (1).pdf", "pack.zip"].map(|name| src.join(name));
    assert_eq!(froms(vec![]), all);
    // Any path of a set names it; the other sets are still handled.
    assert_eq!(
        froms(vec![src.join("A"), src.join("b (1).pdf"), src.join("pack.zip")]),
        [src.join("D"), src.join("a (1).pdf")]
    );
}
