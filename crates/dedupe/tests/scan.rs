use std::fs;
use std::path::{Path, PathBuf};

fn write(root: &Path, rel: &str, data: &[u8]) -> PathBuf {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, data).unwrap();
    path
}

#[test]
fn finds_exact_duplicates_only() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("scan_case");
    let _ = fs::remove_dir_all(&root);

    let big = vec![b'x'; 100 * 1024];
    let mut big_diff_tail = big.clone();
    *big_diff_tail.last_mut().unwrap() = b'y';

    let one = write(&root, "a/one.bin", &big);
    let two = write(&root, "b/two.bin", &big);
    write(&root, "c/diff_tail.bin", &big_diff_tail);
    write(&root, "small1.txt", b"hello");
    write(&root, "small2.txt", b"hello");
    write(&root, "small3.txt", b"world");
    write(&root, "empty1", b"");
    write(&root, "empty2", b"");
    write(&root, "proj/.git/HEAD", b"ref");
    write(&root, "proj/copy.bin", &big);
    write(&root, "Fake.app/copy.bin", &big);
    write(&root, ".hidden/copy.bin", &big);
    fs::hard_link(&one, root.join("a/link.bin")).unwrap();

    // The root is listed twice to check a file is never its own duplicate.
    let report = dedupe::scan(&[root.clone(), root.clone()], false, &|_| {});

    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.groups.len(), 2, "{:#?}", report.groups);
    let big_group = &report.groups[0];
    assert_eq!(big_group.size, 100 * 1024);
    assert_eq!(big_group.paths.len(), 2, "{:#?}", big_group.paths);
    assert!(big_group.paths.contains(&two));
    assert_eq!(report.groups[1].paths, [root.join("small1.txt"), root.join("small2.txt")]);
    assert_eq!(report.wasted_bytes, 100 * 1024 + 5);
    assert_eq!(report.skipped_dirs, [root.join("Fake.app"), root.join("proj")]);
}
