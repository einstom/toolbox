use dedupe::organize::{Dates, Options};
use std::path::PathBuf;
use std::process::ExitCode;

const SHOWN_GROUPS: usize = 20;

fn human(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", units[unit])
}

const USAGE: &str = "usage: dedupe [--json] [--similar] <folder>...
       dedupe organize --to <destination> [--dates month|year|none] [--same-folder]
                       [--duplicates-only] [--apply] <folder>...
       dedupe undo <destination>";

fn check_roots(roots: &[PathBuf]) -> bool {
    if roots.is_empty() {
        eprintln!("{USAGE}");
        return false;
    }
    let missing = roots.iter().find(|root| !root.is_dir());
    if let Some(root) = missing {
        eprintln!("not a folder: {}", root.display());
    }
    missing.is_none()
}

fn full_path(path: &str) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.into())
}

/// Shows where everything would go; moves it only with `--apply`.
fn organize(args: &[String]) -> ExitCode {
    let mut dest = None;
    let mut apply = false;
    let mut options = Options::default();
    let mut roots = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--to" => dest = args.next().map(|d| full_path(d)),
            "--apply" => apply = true,
            "--duplicates-only" => options.duplicates_only = true,
            "--same-folder" => options.same_folder_duplicates = true,
            "--dates" => {
                options.dates = match args.next().map(String::as_str) {
                    Some("month") => Dates::Month,
                    Some("year") => Dates::Year,
                    Some("none") => Dates::None,
                    _ => {
                        eprintln!("{USAGE}");
                        return ExitCode::from(2);
                    }
                }
            }
            folder => roots.push(full_path(folder)),
        }
    }
    let Some(dest) = dest else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if !check_roots(&roots) {
        return ExitCode::from(2);
    }

    let report = dedupe::scan(&roots, false, &|_| {});
    let plan = match dedupe::organize::plan(&report, &roots, &dest, &[], &options) {
        Ok(plan) => plan,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(2);
        }
    };
    let summary = plan.summary();
    println!("Plan for {} ({} moves):", dest.display(), plan.moves.len());
    for (category, tally) in &summary.categories {
        println!("  {category:<12} {:>8} files  {:>10}", tally.items, human(tally.bytes));
    }
    println!(
        "  {:<12} {:>8} folders {:>10}  (moved whole)",
        dedupe::organize::FOLDERS,
        summary.folders.items,
        human(summary.folders.bytes)
    );
    for (label, tally) in [
        ("duplicate folders", summary.duplicate_folders),
        ("duplicate files", summary.duplicate_files),
        ("extracted zips", summary.extracted_zips),
    ] {
        println!("  to {}: {} {label}, {}", dedupe::organize::QUARANTINE, tally.items, human(tally.bytes));
    }
    println!(
        "  left in place: {} app/project folders, {} saved web pages",
        plan.left_folders,
        plan.left_in_place
    );
    if !apply {
        for m in plan.moves.iter().take(SHOWN_GROUPS) {
            println!("\n  {}\n    -> {}", m.from.display(), m.to.display());
        }
        println!("\nNothing was moved. Add --apply to move the files.");
        return ExitCode::SUCCESS;
    }
    finish(dedupe::organize::apply(&plan, &|_| {}).map(|applied| {
        println!("Moved {} items. Undo with: dedupe undo {}", applied.moved, dest.display());
        applied.errors
    }))
}

fn undo(args: &[String]) -> ExitCode {
    let [dest] = args else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let Some(journal) = dedupe::organize::latest_journal(&full_path(dest)) else {
        eprintln!("nothing to undo in {dest}");
        return ExitCode::from(2);
    };
    finish(dedupe::organize::undo(&journal, &|_| {}).map(|undone| {
        println!("Put {} items back.", undone.restored);
        undone.errors
    }))
}

fn finish(result: std::io::Result<Vec<String>>) -> ExitCode {
    match result {
        Ok(errors) if errors.is_empty() => ExitCode::SUCCESS,
        Ok(errors) => {
            eprintln!("{} items could not be moved:", errors.len());
            for err in errors.iter().take(SHOWN_GROUPS) {
                eprintln!("  {err}");
            }
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("organize") => return organize(&args[1..]),
        Some("undo") => return undo(&args[1..]),
        _ => {}
    }
    let json = args.iter().any(|a| a == "--json");
    let similar = args.iter().any(|a| a == "--similar");
    let roots: Vec<PathBuf> =
        args.iter().filter(|a| !a.starts_with("--")).map(PathBuf::from).collect();
    if !check_roots(&roots) {
        return ExitCode::from(2);
    }

    let report = dedupe::scan(&roots, similar, &|_| {});

    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(err) => {
                eprintln!("cannot write report: {err}");
                return ExitCode::FAILURE;
            }
        }
        return ExitCode::SUCCESS;
    }

    println!(
        "Scanned {} files ({}). Found {} duplicate groups, {} reclaimable.",
        report.files_scanned,
        human(report.bytes_scanned),
        report.groups.len(),
        human(report.wasted_bytes)
    );
    println!(
        "Skipped: {} cloud-only files, {} bundle/project folders, {} unreadable.",
        report.skipped_cloud_only,
        report.skipped_dirs.len(),
        report.errors.len()
    );
    for group in report.groups.iter().take(SHOWN_GROUPS) {
        println!("\n{} x {}", group.paths.len(), human(group.size));
        for path in &group.paths {
            println!("  {}", path.display());
        }
    }
    if report.groups.len() > SHOWN_GROUPS {
        println!("\n... {} more groups; use --json for all.", report.groups.len() - SHOWN_GROUPS);
    }
    println!("\nFound {} sets of identical folders.", report.folder_groups.len());
    for group in report.folder_groups.iter().take(SHOWN_GROUPS) {
        println!("\n{} x {} ({} files each)", group.folders.len(), human(group.size), group.files);
        for folder in &group.folders {
            println!("  {}", folder.display());
        }
    }
    println!("\nFound {} zip archives that are already extracted.", report.extracted_archives.len());
    for archive in report.extracted_archives.iter().take(SHOWN_GROUPS) {
        println!("\n{} ({})", archive.archive.display(), human(archive.archive_size));
        for place in &archive.extracted_to {
            println!("  extracted to {} ({} files)", place.display(), archive.files);
        }
    }
    if similar {
        println!(
            "\nCompared {} images. Found {} groups of similar images.",
            report.images_compared,
            report.similar_groups.len()
        );
        for group in report.similar_groups.iter().take(SHOWN_GROUPS) {
            println!();
            for (i, image) in group.images.iter().enumerate() {
                println!(
                    "  {} {}x{} {}  {}",
                    if i == 0 { "keep" } else { "    " },
                    image.width,
                    image.height,
                    human(image.size),
                    image.path.display()
                );
            }
        }
    }
    ExitCode::SUCCESS
}
