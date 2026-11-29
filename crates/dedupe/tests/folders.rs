use std::fs;
use std::io::Write;
use std::path::Path;

fn write(root: &Path, rel: &str, data: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn fresh(name: &str) -> std::path::PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn reports_outermost_identical_folders() {
    let root = fresh("folders_case");
    for copy in ["A", "B", "D", "P/project"] {
        write(&root, &format!("{copy}/x.bin"), b"xxxx");
        write(&root, &format!("{copy}/sub/y.bin"), b"yyyyyy");
        write(&root, &format!("{copy}/empty.txt"), b"");
        write(&root, &format!("{copy}/.DS_Store"), copy.as_bytes());
    }
    write(&root, "C/x.bin", b"xxxx");
    write(&root, "D/extra.txt", b"only in D");
    // A project folder is not read, so it can never be called identical.
    write(&root, "P/project/package.json", b"{}");
    write(&root, "E/x.bin", b"xxxx");
    write(&root, "E/sub/y.bin", b"yyyyyy");
    write(&root, "E/empty-renamed.txt", b"");

    let report = dedupe::scan(&[root.clone()], false, &|_| {});

    let groups: Vec<_> = report.folder_groups.iter().map(|g| (g.files, g.size, &g.folders)).collect();
    assert_eq!(
        groups,
        [
            // A and B match completely; their subfolders are not listed again.
            (3, 10, &vec![root.join("A"), root.join("B")]),
            // D and E differ from A as a whole, but their `sub` folders are still copies.
            // A/sub and B/sub are left out: they are covered by the A and B match above.
            (1, 6, &vec![root.join("D/sub"), root.join("E/sub")]),
        ],
        "{:#?}",
        report.folder_groups
    );
}

#[test]
fn finds_zip_already_extracted() {
    let root = fresh("zip_case");
    let zip_with = |name: &str, files: &[(&str, &[u8])]| {
        let mut zip = zip::ZipWriter::new(fs::File::create(root.join(name)).unwrap());
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (path, data) in files {
            zip.start_file(*path, stored).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    };
    zip_with(
        "pack.zip",
        &[("pack/a.txt", b"alpha"), ("pack/dir/b.bin", b"bravo!"), ("__MACOSX/pack/._a.txt", b"meta")],
    );
    write(&root, "pack/a.txt", b"alpha");
    write(&root, "pack/dir/b.bin", b"bravo!");
    write(&root, "elsewhere/pack/a.txt", b"alpha");
    // Same names and sizes as the archive, different bytes: must not count as extracted.
    zip_with("changed.zip", &[("q.txt", b"12345")]);
    write(&root, "q.txt", b"54321");
    // Only part of the archive is on disk.
    zip_with("partial.zip", &[("part/one.txt", b"one"), ("part/two.txt", b"two")]);
    write(&root, "part/one.txt", b"one");
    fs::write(root.join("broken.zip"), b"not a zip").unwrap();

    let report = dedupe::scan(&[root.clone()], false, &|_| {});

    assert_eq!(report.extracted_archives.len(), 1, "{:#?}", report.extracted_archives);
    let found = &report.extracted_archives[0];
    assert_eq!(found.archive, root.join("pack.zip"));
    assert_eq!(found.extracted_to, [root.join("pack")]);
    assert_eq!((found.files, found.extracted_size), (2, 11));
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    assert!(report.errors[0].contains("broken.zip"));
}
