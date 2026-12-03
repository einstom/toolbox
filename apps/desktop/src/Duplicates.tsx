import { useEffect, useMemo, useState } from "react";
import {
  imageSrc,
  onProgress,
  photosLibrary,
  pickFolders,
  reveal,
  scan,
  type DupGroup,
  type ExtractedArchive,
  type FolderGroup,
  type Progress,
  type Report,
  type SimilarGroup,
} from "./api";
import { bytes, count } from "./format";
import { Reorganize } from "./Reorganize";

const PAGE = 50;

type Tab = "folders" | "exact" | "archives" | "similar";
const TABS: [Tab, string][] = [
  ["folders", "Identical folders"],
  ["exact", "Other duplicate files"],
  ["archives", "Extracted zips"],
  ["similar", "Similar images"],
];

const split = (path: string) => Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
const folderOf = (path: string) => path.slice(0, split(path));
const nameOf = (path: string) => path.slice(split(path) + 1);
const wasted = (group: DupGroup) => group.size * (group.paths.length - 1);

/** Duplicate files that sit in the same set of folders, shown as one row. */
type FolderSet = { folders: string[]; groups: DupGroup[]; wasted: number };

// Thousands of duplicate files usually come from a few copied folders, so results are
// grouped by where the copies live instead of listed file by file.
function byFolders(groups: DupGroup[]): FolderSet[] {
  const sets = new Map<string, FolderSet>();
  for (const group of groups) {
    const folders = [...new Set(group.paths.map(folderOf))].sort();
    const key = folders.join("\n");
    const set = sets.get(key) ?? { folders, groups: [], wasted: 0 };
    set.groups.push(group);
    set.wasted += wasted(group);
    sets.set(key, set);
  }
  return [...sets.values()].sort((a, b) => b.wasted - a.wasted);
}

const has = (path: string, query: string) => path.toLowerCase().includes(query);
/** The path that names each set of duplicate files in a row to the planner. */
const keysOf = (set: FolderSet) => set.groups.map((group) => group.paths[0]);

/** Duplicate files inside a folder that is identical as a whole are shown once, as that folder. */
function outsideIdenticalFolders(groups: DupGroup[], folderGroups: FolderGroup[]): DupGroup[] {
  const identical = new Set(folderGroups.flatMap((g) => g.folders));
  const covered = (path: string) => {
    for (let dir = folderOf(path); dir; dir = folderOf(dir)) if (identical.has(dir)) return true;
    return false;
  };
  return groups.filter((group) => !group.paths.every(covered));
}

const PHASES = {
  hashing: "Comparing files",
  images: "Comparing images",
  archives: "Checking zip archives",
  moving: "Moving",
};

function progressText(progress: Progress | null): string {
  if (!progress) return "Starting…";
  if (progress.phase === "listing") return `Listing files… ${count(progress.files)}`;
  const what = PHASES[progress.phase];
  return `${what}… ${count(progress.done)} of ${count(progress.total)}`;
}

function PathButton({ path, label }: { path: string; label?: string }) {
  return (
    <button className="path" title="Show in file manager" onClick={() => reveal(path)}>
      {label ?? path}
    </button>
  );
}

function Paged<T>({ items, render }: { items: T[]; render: (item: T, index: number) => React.ReactNode }) {
  const [shown, setShown] = useState(PAGE);
  return (
    <>
      {items.slice(0, shown).map(render)}
      {items.length > shown && (
        <button className="more" onClick={() => setShown(shown + PAGE)}>
          Show more ({count(items.length - shown)} left)
        </button>
      )}
    </>
  );
}

/** A tick box beside a result: ticked means the reorganization handles it. */
function Pick({
  label,
  checked,
  partly = false,
  onChange,
  children,
}: {
  label: string;
  checked: boolean;
  /** Some, but not all, of what the box stands for is ticked. */
  partly?: boolean;
  onChange: (checked: boolean) => void;
  children: React.ReactNode;
}) {
  return (
    <div className="pick">
      <input
        type="checkbox"
        aria-label={label}
        checked={checked}
        ref={(box) => {
          if (box) box.indeterminate = partly;
        }}
        onChange={(e) => onChange(e.target.checked)}
      />
      {children}
    </div>
  );
}

function FolderSetRow({
  set,
  skip,
  onPick,
}: {
  set: FolderSet;
  skip: Set<string>;
  onPick: (keys: string[], picked: boolean) => void;
}) {
  const [open, setOpen] = useState(false);
  const oneFolder = set.folders.length === 1;
  return (
    <details className="card" onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>
        <span className="card-title">
          {oneFolder ? "Copies inside one folder" : `Same files in ${set.folders.length} folders`}
          <span className="muted">
            {count(set.groups.length)} {set.groups.length === 1 ? "file" : "files"} · {bytes(set.wasted)} reclaimable
          </span>
        </span>
        {set.folders.map((folder) => (
          <span key={folder} className="folder">
            {folder}
          </span>
        ))}
      </summary>
      {open && (
        <div className="card-body">
          <Paged
            items={set.groups}
            render={(group) => (
              <Pick
                key={group.hash}
                label={`Handle the copies of ${nameOf(group.paths[0])}`}
                checked={!skip.has(group.paths[0])}
                onChange={(picked) => onPick([group.paths[0]], picked)}
              >
                <div className="file-group">
                  <span className="muted">{bytes(group.size)} each</span>
                  {group.paths.map((path) => (
                    <PathButton key={path} path={path} label={oneFolder ? nameOf(path) : path} />
                  ))}
                </div>
              </Pick>
            )}
          />
        </div>
      )}
    </details>
  );
}

function FolderGroupRow({ group }: { group: FolderGroup }) {
  return (
    <div className="card plain">
      <span className="card-title">
        {group.folders.length} identical folders
        <span className="muted">
          {count(group.files)} {group.files === 1 ? "file" : "files"} · {bytes(group.size)} each ·{" "}
          {bytes(group.size * (group.folders.length - 1))} reclaimable
        </span>
      </span>
      {group.folders.map((folder) => (
        <PathButton key={folder} path={folder} />
      ))}
    </div>
  );
}

function ArchiveRow({ archive }: { archive: ExtractedArchive }) {
  return (
    <div className="card plain">
      <span className="card-title">
        {nameOf(archive.archive)}
        <span className="muted">
          {bytes(archive.archive_size)} zip · {count(archive.files)} {archive.files === 1 ? "file" : "files"} inside
        </span>
      </span>
      <PathButton path={archive.archive} />
      <span className="muted">Already extracted to</span>
      {archive.extracted_to.map((place) => (
        <PathButton key={place} path={place} />
      ))}
    </div>
  );
}

function SimilarRow({
  group,
  setAside,
  onChange,
}: {
  group: SimilarGroup;
  setAside: Set<string>;
  /** Called with the images of this group that should be set aside. */
  onChange: (paths: string[]) => void;
}) {
  const ticked = group.images.filter((image) => setAside.has(image.path)).map((image) => image.path);
  const toggle = (path: string) =>
    onChange(ticked.includes(path) ? ticked.filter((p) => p !== path) : [...ticked, path]);
  return (
    <div className="card similar">
      <div className="similar-actions">
        <span className="muted">Tick the copies to move to _Duplicates when you reorganize.</span>
        <button onClick={() => onChange(group.images.slice(1).map((image) => image.path))}>Keep only the best</button>
        <button onClick={() => onChange([])} disabled={ticked.length === 0}>
          Keep all
        </button>
      </div>
      {group.images.map((image, i) => (
        <figure key={image.path}>
          <img
            src={imageSrc(image.path)}
            alt={nameOf(image.path)}
            loading="lazy"
            onError={(e) => e.currentTarget.classList.add("broken")}
          />
          <figcaption>
            {i === 0 && <span className="badge">Best copy</span>}
            <span>
              {image.width}×{image.height} · {bytes(image.size)}
            </span>
            <PathButton path={image.path} />
            <label>
              <input
                type="checkbox"
                checked={ticked.includes(image.path)}
                // One image of every group always stays.
                disabled={!ticked.includes(image.path) && ticked.length === group.images.length - 1}
                onChange={() => toggle(image.path)}
              />
              Set aside
            </label>
          </figcaption>
        </figure>
      ))}
    </div>
  );
}

export function Duplicates() {
  const [folders, setFolders] = useState<string[]>([]);
  const [library, setLibrary] = useState<string | null>(null);
  const [similar, setSimilar] = useState(true);
  const [scanning, setScanning] = useState(false);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [report, setReport] = useState<Report | null>(null);
  const [error, setError] = useState("");
  const [tab, setTab] = useState<Tab>("folders");
  const [setAside, setSetAside] = useState<Set<string>>(new Set());
  // One path from each set of duplicates the user unticked; everything else is handled.
  const [skip, setSkip] = useState<Set<string>>(new Set());
  const [search, setSearch] = useState("");

  useEffect(() => onProgress(setProgress), []);
  const folderSets = useMemo(
    () => byFolders(outsideIdenticalFolders(report?.groups ?? [], report?.folder_groups ?? [])),
    [report],
  );

  useEffect(() => void photosLibrary().then(setLibrary, () => {}), []);

  async function addFolders() {
    const picked = await pickFolders();
    setFolders((current) => [...new Set([...current, ...picked])]);
  }

  async function start() {
    setScanning(true);
    setProgress(null);
    setError("");
    setSetAside(new Set());
    setSkip(new Set());
    setSearch("");
    try {
      setReport(await scan(folders, similar));
    } catch (err) {
      setError(String(err));
    } finally {
      setScanning(false);
    }
  }

  const query = search.trim().toLowerCase();
  const shown = useMemo(
    () => ({
      folders: (report?.folder_groups ?? []).filter((g) => g.folders.some((dir) => has(dir, query))),
      archives: (report?.extracted_archives ?? []).filter((a) =>
        [a.archive, ...a.extracted_to].some((path) => has(path, query)),
      ),
      exact: folderSets.filter((set) => set.groups.some((g) => g.paths.some((path) => has(path, query)))),
      similar: (report?.similar_groups ?? []).filter((g) => g.images.some((image) => has(image.path, query))),
    }),
    [report, folderSets, query],
  );
  // The keys of what the current tab shows; similar images are ticked one by one instead.
  const keys =
    tab === "folders"
      ? shown.folders.map((g) => g.folders[0])
      : tab === "archives"
        ? shown.archives.map((a) => a.archive)
        : tab === "exact"
          ? shown.exact.flatMap(keysOf)
          : [];
  const picked = keys.filter((key) => !skip.has(key)).length;
  const pick = (which: string[], on: boolean) => {
    const next = new Set(skip);
    for (const key of which) on ? next.delete(key) : next.add(key);
    setSkip(next);
  };

  const fraction = progress && progress.phase !== "listing" ? progress.done / Math.max(progress.total, 1) : undefined;

  return (
    <>
      <h1>Find duplicates</h1>
      <p className="muted">Scanning only reads your files. Nothing is moved or deleted.</p>

      <section className="panel">
        <ul className="folders">
          {folders.map((folder) => (
            <li key={folder}>
              <span>
                {folder}
                {folder === library && <span className="muted"> (read only: nothing in it is ever moved)</span>}
              </span>
              <button
                aria-label={`Remove ${folder}`}
                disabled={scanning}
                onClick={() => setFolders(folders.filter((f) => f !== folder))}
              >
                ×
              </button>
            </li>
          ))}
          {folders.length === 0 && <li className="muted">No folders chosen yet.</li>}
        </ul>
        <div className="actions">
          <button onClick={addFolders} disabled={scanning}>
            Add folder…
          </button>
          {library && !folders.includes(library) && (
            <button onClick={() => setFolders((current) => [...current, library])} disabled={scanning}>
              Add Photos library
            </button>
          )}
          <label>
            <input type="checkbox" checked={similar} disabled={scanning} onChange={(e) => setSimilar(e.target.checked)} />
            Also find similar images (slower)
          </label>
          <button className="primary" onClick={start} disabled={scanning || folders.length === 0}>
            {scanning ? "Scanning…" : "Scan"}
          </button>
        </div>
        {scanning && (
          <div className="progress" role="status">
            <progress value={fraction} max={1} aria-label="Scan progress" />
            <span>{progressText(progress)}</span>
          </div>
        )}
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
      </section>

      {report && !scanning && (
          <dl className="stats">
            <div>
              <dt>Files scanned</dt>
              <dd>{count(report.files_scanned)}</dd>
              <span className="muted">{bytes(report.bytes_scanned)}</span>
            </div>
            <div>
              <dt>Exact duplicates</dt>
              <dd>{bytes(report.wasted_bytes)}</dd>
              <span className="muted">reclaimable in {count(report.groups.length)} files</span>
            </div>
            <div>
              <dt>Identical folders</dt>
              <dd>{count(report.folder_groups.length)}</dd>
              <span className="muted">sets of folders with the same contents</span>
            </div>
            <div>
              <dt>Extracted zips</dt>
              <dd>{count(report.extracted_archives.length)}</dd>
              <span className="muted">
                {bytes(report.extracted_archives.reduce((sum, a) => sum + a.archive_size, 0))} of archives already unpacked
              </span>
            </div>
            <div>
              <dt>Similar images</dt>
              <dd>{count(report.similar_groups.length)}</dd>
              <span className="muted">groups among {count(report.images_compared)} images</span>
            </div>
            <div>
              <dt>Left alone</dt>
              <dd>{count(report.skipped_dirs.length + report.skipped_cloud_only + report.errors.length)}</dd>
              <span className="muted">
                {count(report.skipped_dirs.length)} app/project folders, {count(report.skipped_cloud_only)} cloud-only,{" "}
                {count(report.errors.length)} unreadable
              </span>
            </div>
          </dl>
      )}
      {report?.errors
        .filter((line) => line.startsWith("Cannot read the photos"))
        .map((line) => (
          <p key={line} className="error" role="alert">
            {line}
          </p>
        ))}
      {/* One instance in a fixed place, so its result stays on screen after the report is cleared. */}
      {!scanning && <Reorganize skippedDirs={report?.skipped_dirs.length} setAside={setAside} skip={skip} onMoved={() => setReport(null)} />}
      {report && !scanning && (
        <>
          <div className="tabs" role="tablist">
            {TABS.map(([id, label]) => (
              <button key={id} role="tab" aria-selected={tab === id} onClick={() => setTab(id)}>
                {label}
              </button>
            ))}
          </div>

          <div className="actions toolbar">
            <input
              type="search"
              aria-label="Search the results by file or folder name"
              placeholder="Search by file or folder name"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
            {tab !== "similar" && (
              <>
                <button onClick={() => pick(keys, true)} disabled={picked === keys.length}>
                  Select all
                </button>
                <button onClick={() => pick(keys, false)} disabled={picked === 0}>
                  Deselect all
                </button>
                <span className="muted" role="status">
                  {count(picked)} of {count(keys.length)} selected{query && " in this search"}. Only ticked items go to
                  _Duplicates.
                </span>
              </>
            )}
          </div>

          {tab === "folders" &&
            (shown.folders.length === 0 ? (
              <p className="muted">{query ? "Nothing matches your search." : "No identical folders found."}</p>
            ) : (
              <Paged
                items={shown.folders}
                render={(group) => (
                  <Pick
                    key={group.folders.join("\n")}
                    label={`Handle the identical folders ${nameOf(group.folders[0])}`}
                    checked={!skip.has(group.folders[0])}
                    onChange={(on) => pick([group.folders[0]], on)}
                  >
                    <FolderGroupRow group={group} />
                  </Pick>
                )}
              />
            ))}
          {tab === "archives" &&
            (shown.archives.length === 0 ? (
              <p className="muted">
                {query ? "Nothing matches your search." : "No zip archives that are already extracted."}
              </p>
            ) : (
              <Paged
                items={shown.archives}
                render={(archive) => (
                  <Pick
                    key={archive.archive}
                    label={`Handle the zip ${nameOf(archive.archive)}`}
                    checked={!skip.has(archive.archive)}
                    onChange={(on) => pick([archive.archive], on)}
                  >
                    <ArchiveRow archive={archive} />
                  </Pick>
                )}
              />
            ))}
          {tab === "exact" &&
            (shown.exact.length === 0 ? (
              <p className="muted">{query ? "Nothing matches your search." : "No other duplicate files found."}</p>
            ) : (
              <Paged
                items={shown.exact}
                render={(set) => {
                  const on = keysOf(set).filter((key) => !skip.has(key)).length;
                  return (
                    <Pick
                      key={set.folders.join("\n")}
                      label={`Handle the duplicate files in ${set.folders.join(" and ")}`}
                      checked={on === set.groups.length}
                      partly={on > 0 && on < set.groups.length}
                      onChange={(picked) => pick(keysOf(set), picked)}
                    >
                      <FolderSetRow set={set} skip={skip} onPick={pick} />
                    </Pick>
                  );
                }}
              />
            ))}
          {tab === "similar" &&
            (shown.similar.length === 0 ? (
              <p className="muted">{query ? "Nothing matches your search." : "No similar images found."}</p>
            ) : (
              <Paged
                items={shown.similar}
                render={(group) => (
                  <SimilarRow
                    key={group.images[0].path}
                    group={group}
                    setAside={setAside}
                    onChange={(paths) => {
                      const next = new Set(setAside);
                      for (const image of group.images) next.delete(image.path);
                      for (const path of paths) next.add(path);
                      setSetAside(next);
                    }}
                  />
                )}
              />
            ))}
        </>
      )}
    </>
  );
}
