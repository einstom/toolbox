//! Finds images that look the same but differ in bytes (resized, recompressed, re-saved).

use image::{DynamicImage, ImageDecoder, ImageError, ImageReader, ImageResult};
use std::path::Path;

pub const IMAGE_EXTS: &[&str] =
    &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "heic", "heif"];

const HASH_SIDE: u32 = 16;
/// Out of 256 bits. A cheap first filter; pairs that pass are confirmed on thumbnails.
const MAX_DISTANCE: u32 = 20;
const THUMB_SIDE: u32 = 32;
/// Root-mean-square brightness difference (0-255) between thumbnails. The hash alone
/// matches any two images that are mostly flat background, such as logos and flags.
const MAX_RMSE: f64 = 8.0;
/// Icons and thumbnails are too small to compare meaningfully.
const MIN_SIDE: u32 = 64;
/// Near-uniform images (blank pages, solid fills) all hash alike, so they are not compared.
const MIN_CONTRAST: u8 = 24;
const MAX_ASPECT_DIFF: f64 = 0.05;

pub struct Fingerprint {
    pub width: u32,
    pub height: u32,
    hash: [u64; 4],
    thumb: Vec<u8>,
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

pub fn is_image(path: &Path) -> bool {
    IMAGE_EXTS.contains(&extension(path).as_str())
}

fn decode(path: &Path) -> ImageResult<DynamicImage> {
    let mut decoder = ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// HEIC has no decoder here, so macOS converts it to a temporary JPEG first.
// One process and a full-size conversion per file (~0.4s for 36MP); call ImageIO
// directly if HEIC-heavy libraries make this the bottleneck.
#[cfg(target_os = "macos")]
fn decode_heic(path: &Path) -> ImageResult<DynamicImage> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let tmp = std::env::temp_dir().join(format!(
        "dedupe-{}-{}.jpg",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let output = std::process::Command::new("/usr/bin/sips")
        .args(["-s", "format", "jpeg"])
        .arg(path)
        .arg("--out")
        .arg(&tmp)
        .output()?;
    let result = if output.status.success() {
        decode(&tmp)
    } else {
        Err(ImageError::IoError(std::io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        )))
    };
    let _ = std::fs::remove_file(&tmp);
    result
}

#[cfg(not(target_os = "macos"))]
fn decode_heic(_: &Path) -> ImageResult<DynamicImage> {
    Err(ImageError::IoError(std::io::Error::other("HEIC is not supported on this platform yet")))
}

/// Returns `None` for images that are too small or too uniform to compare.
pub fn fingerprint(path: &Path) -> ImageResult<Option<Fingerprint>> {
    // Decoders can panic on malformed files; one bad image must not abort the whole scan.
    std::panic::catch_unwind(|| fingerprint_unguarded(path)).unwrap_or_else(|panic| {
        let reason = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("unknown reason");
        Err(ImageError::IoError(std::io::Error::other(format!("image decoder crashed: {reason}"))))
    })
}

fn fingerprint_unguarded(path: &Path) -> ImageResult<Option<Fingerprint>> {
    let image = match extension(path).as_str() {
        "heic" | "heif" => decode_heic(path)?,
        _ => decode(path)?,
    };
    let (width, height) = (image.width(), image.height());
    if width.min(height) < MIN_SIDE {
        return Ok(None);
    }
    let thumb = image.thumbnail_exact(THUMB_SIDE, THUMB_SIDE).to_luma8();
    let (min, max) = thumb.iter().fold((u8::MAX, u8::MIN), |(lo, hi), &p| (lo.min(p), hi.max(p)));
    if max - min < MIN_CONTRAST {
        return Ok(None);
    }
    let gray = image::imageops::thumbnail(&thumb, HASH_SIDE + 1, HASH_SIDE);
    // Difference hash: one bit per pixel, set when it is brighter than its right neighbour.
    let mut hash = [0u64; 4];
    for y in 0..HASH_SIDE {
        for x in 0..HASH_SIDE {
            if gray.get_pixel(x, y)[0] > gray.get_pixel(x + 1, y)[0] {
                let bit = (y * HASH_SIDE + x) as usize;
                hash[bit / 64] |= 1 << (bit % 64);
            }
        }
    }
    Ok(Some(Fingerprint { width, height, hash, thumb: thumb.into_raw() }))
}

fn similar(a: &Fingerprint, b: &Fingerprint) -> bool {
    let distance: u32 = a.hash.iter().zip(&b.hash).map(|(x, y)| (x ^ y).count_ones()).sum();
    let aspect = |f: &Fingerprint| f.width as f64 / f.height as f64;
    if distance > MAX_DISTANCE || (aspect(a) / aspect(b) - 1.0).abs() > MAX_ASPECT_DIFF {
        return false;
    }
    let squares: u64 =
        a.thumb.iter().zip(&b.thumb).map(|(&x, &y)| (x as i64 - y as i64).pow(2) as u64).sum();
    (squares as f64 / a.thumb.len() as f64).sqrt() <= MAX_RMSE
}

/// Groups indices of fingerprints that look alike. Singletons are omitted.
// Compares every pair: about 10s for 100k images. Index the hashes (BK-tree) beyond that.
pub fn group(prints: &[Fingerprint]) -> Vec<Vec<usize>> {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut parent: Vec<usize> = (0..prints.len()).collect();
    for i in 0..prints.len() {
        for j in i + 1..prints.len() {
            if similar(&prints[i], &prints[j]) {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                parent[b] = a;
            }
        }
    }
    let mut groups: std::collections::HashMap<usize, Vec<usize>> = Default::default();
    for i in 0..prints.len() {
        groups.entry(root(&mut parent, i)).or_default().push(i);
    }
    groups.into_values().filter(|g| g.len() > 1).collect()
}
