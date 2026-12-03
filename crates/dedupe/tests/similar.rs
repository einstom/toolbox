use image::{imageops::FilterType, DynamicImage, Rgb, RgbImage};
use std::fs;
use std::path::Path;

/// A smooth synthetic "photo"; different seeds give visibly different pictures.
fn picture(seed: f32) -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_fn(800, 600, |x, y| {
        let (x, y) = (x as f32 / 800.0, y as f32 / 600.0);
        let wave = |a: f32, b: f32| (((x * a + y * b + seed).sin() + 1.0) * 127.0) as u8;
        Rgb([wave(9.0, 4.0 * seed), wave(3.0 * seed, 11.0), wave(6.0, 7.0)])
    }))
}

#[test]
fn groups_resized_recompressed_copies() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("similar_case");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let original = picture(1.0);
    original.save(root.join("original.png")).unwrap();
    fs::copy(root.join("original.png"), root.join("original copy.png")).unwrap();
    original.resize(400, 300, FilterType::Triangle).to_rgb8().save(root.join("small.jpg")).unwrap();
    picture(2.0).save(root.join("other.png")).unwrap();
    RgbImage::from_pixel(800, 600, Rgb([255, 255, 255])).save(root.join("blank1.png")).unwrap();
    RgbImage::from_pixel(800, 600, Rgb([250, 250, 250])).save(root.join("blank2.png")).unwrap();

    let report = dedupe::scan(&[root.clone()], true, &|_| {});

    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.groups.len(), 1, "exact copy is reported as an exact duplicate");
    assert_eq!(report.similar_groups.len(), 1, "{:#?}", report.similar_groups);
    let images = &report.similar_groups[0].images;
    assert_eq!(images.len(), 2, "{images:#?}");
    assert_eq!((images[0].width, images[0].height), (800, 600));
    assert_eq!(images[1].path, root.join("small.jpg"));
}

#[cfg(target_os = "macos")]
#[test]
fn reads_heic() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("heic_case");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    picture(1.0).save(root.join("a.png")).unwrap();
    let status = std::process::Command::new("/usr/bin/sips")
        .args(["-s", "format", "heic"])
        .arg(root.join("a.png"))
        .arg("--out")
        .arg(root.join("b.heic"))
        .output()
        .unwrap()
        .status;
    assert!(status.success());

    let report = dedupe::scan(&[root.clone()], true, &|_| {});

    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.similar_groups.len(), 1);
    assert_eq!(report.similar_groups[0].images.len(), 2);
}

#[test]
fn sets_aside_only_ticked_similar_images() {
    use dedupe::organize::{self, Options, Kind};
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("similar_set_aside");
    let _ = fs::remove_dir_all(&base);
    let (src, dest) = (base.join("src"), base.join("out"));
    fs::create_dir_all(src.join("album")).unwrap();
    let original = picture(1.0);
    original.save(src.join("original.png")).unwrap();
    let small = src.join("album/small.jpg");
    original.resize(400, 300, FilterType::Triangle).to_rgb8().save(&small).unwrap();
    fs::write(src.join("album/notes.txt"), b"notes").unwrap();

    let roots = [src.clone()];
    let report = dedupe::scan(&roots, true, &|_| {});
    assert_eq!(report.similar_groups.len(), 1);

    let untouched = organize::plan(&report, &roots, &dest, &[], &Options::default()).unwrap();
    assert!(untouched.moves.iter().all(|m| m.kind != Kind::SimilarImage));
    // Ticking every copy, or something the scan never saw, is refused.
    assert!(organize::plan(&report, &roots, &dest, &[small.clone(), src.join("original.png")], &Options::default()).is_err());
    assert!(organize::plan(&report, &roots, &dest, &[src.join("album/notes.txt")], &Options::default()).is_err());

    let plan = organize::plan(&report, &roots, &dest, &[small.clone()], &Options::default()).unwrap();
    let applied = organize::apply(&plan, &|_| {}).unwrap();
    assert!(applied.errors.is_empty(), "{:?}", applied.errors);
    assert!(dest.join("_Duplicates/src/album/small.jpg").is_file());
    assert!(dest.join("Folders/album/notes.txt").is_file());
    assert!(!dest.join("Folders/album/small.jpg").exists());

    organize::undo(&applied.journal, &|_| {}).unwrap();
    assert!(small.is_file() && src.join("album/notes.txt").is_file());
}
