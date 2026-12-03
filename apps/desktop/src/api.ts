import { convertFileSrc, invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";

export type DupGroup = { size: number; hash: string; paths: string[] };
export type SimilarImage = { path: string; size: number; width: number; height: number };
export type SimilarGroup = { images: SimilarImage[] };
export type FolderGroup = { files: number; size: number; folders: string[] };
export type ExtractedArchive = {
  archive: string;
  archive_size: number;
  extracted_to: string[];
  files: number;
  extracted_size: number;
};
export type Report = {
  files_scanned: number;
  bytes_scanned: number;
  skipped_cloud_only: number;
  skipped_dirs: string[];
  errors: string[];
  groups: DupGroup[];
  wasted_bytes: number;
  similar_groups: SimilarGroup[];
  images_compared: number;
  folder_groups: FolderGroup[];
  extracted_archives: ExtractedArchive[];
};
export type Progress =
  | { phase: "listing"; files: number }
  | { phase: "hashing"; done: number; total: number }
  | { phase: "images"; done: number; total: number }
  | { phase: "archives"; done: number; total: number }
  | { phase: "moving"; done: number; total: number };

export type Tally = { items: number; bytes: number };
export type MoveKind = "organize" | "folder" | "duplicate_file" | "duplicate_folder" | "extracted_zip" | "similar_image";
export type PlannedMove = { from: string; to: string; kind: MoveKind; size: number };
/** What a reorganization would do. The full list of moves stays in the app's core. */
export type PlanView = {
  dest: string;
  total: number;
  left_in_place: number;
  left_folders: number;
  summary: {
    categories: Record<string, Tally>;
    folders: Tally;
    duplicate_files: Tally;
    duplicate_folders: Tally;
    extracted_zips: Tally;
    similar_images: Tally;
  };
  samples: PlannedMove[];
};
export type Applied = { journal: string; moved: number; errors: string[] };
export type Undone = { restored: number; errors: string[] };

// Outside the app window (plain `pnpm dev` in a browser) the UI runs on sample data.
const inApp = isTauri();

export async function pickFolders(): Promise<string[]> {
  if (!inApp) return ["/Users/demo/Pictures"];
  const picked = await open({ directory: true, multiple: true, title: "Choose folders to scan" });
  return picked ?? [];
}

/** The Apple Photos library in its usual place, if there is one. It is scanned but never changed. */
export async function photosLibrary(): Promise<string | null> {
  if (!inApp) return "/Users/demo/Pictures/Photos Library.photoslibrary";
  return invoke<string | null>("photos_library");
}

export async function scan(roots: string[], similar: boolean): Promise<Report> {
  if (!inApp && import.meta.env.DEV) return (await import("./sample")).sampleReport;
  return invoke<Report>("scan", { roots, similar });
}

export async function pickDestination(title: string): Promise<string | null> {
  if (!inApp) return "/Users/demo/Organized";
  return open({ directory: true, multiple: false, title });
}

/** How loose files are split by date inside their type folder. */
export type Dates = "month" | "year" | "none";
export type PlanOptions = {
  dates: Dates;
  /** Also set aside an extra copy that sits in the same folder as the copy that stays. */
  same_folder_duplicates: boolean;
  /** Move only what goes to _Duplicates; everything else stays where it is. */
  duplicates_only: boolean;
  /** One path from each set of duplicates the user unticked; those sets are left alone. */
  skip: string[];
};

/** `setAside` lists the similar images the user ticked; nothing else similar is moved. */
export async function planMoves(dest: string, setAside: string[], options: PlanOptions): Promise<PlanView> {
  if (!inApp && import.meta.env.DEV) return (await import("./sample")).samplePlan;
  return invoke<PlanView>("plan", { dest, setAside, options });
}

export async function applyMoves(): Promise<Applied> {
  if (!inApp && import.meta.env.DEV) return { journal: "", moved: 37917, errors: [] };
  return invoke<Applied>("apply");
}

export async function undoMoves(dest: string): Promise<Undone> {
  if (!inApp && import.meta.env.DEV) return { restored: 37917, errors: [] };
  return invoke<Undone>("undo", { dest });
}

export function onProgress(handler: (progress: Progress) => void): () => void {
  if (!inApp) return () => {};
  const unlisten = listen<Progress>("scan-progress", (event) => handler(event.payload));
  return () => void unlisten.then((stop) => stop());
}

export function reveal(path: string) {
  if (inApp) void revealItemInDir(path);
}

export function imageSrc(path: string): string | undefined {
  return inApp ? convertFileSrc(path) : undefined;
}
