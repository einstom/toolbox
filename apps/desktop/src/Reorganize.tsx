import { useEffect, useState } from "react";
import {
  applyMoves,
  onProgress,
  pickDestination,
  planMoves,
  reveal,
  undoMoves,
  type Dates,
  type MoveKind,
  type PlanView,
  type Progress,
  type Tally,
} from "./api";
import { bytes, count } from "./format";

const KINDS: [MoveKind, string][] = [
  ["duplicate_folder", "Duplicate folders"],
  ["duplicate_file", "Duplicate files"],
  ["extracted_zip", "Zips already extracted"],
  ["similar_image", "Similar images you ticked"],
  ["folder", "Folders moved whole"],
  ["organize", "Loose files filed by type"],
];

const DATES: [Dates, string, string][] = [
  ["month", "Type / year / month", " / year / month"],
  ["year", "Type / year", " / year"],
  ["none", "Type only", ""],
];

type Outcome = { text: string; errors: string[]; undoFrom?: string };

function Row({ label, tally, unit = "files" }: { label: string; tally: Tally; unit?: string }) {
  return (
    <tr>
      <th scope="row">{label}</th>
      <td>
        {count(tally.items)} {unit}
      </td>
      <td>{bytes(tally.bytes)}</td>
    </tr>
  );
}

/** Preview, perform and undo the move of scanned files into a tidy destination folder. */
export function Reorganize({
  skippedDirs,
  setAside,
  skip,
  onMoved,
}: {
  skippedDirs?: number;
  /** Similar images ticked to be set aside. */
  setAside: Set<string>;
  /** One path from each set of duplicates the user unticked. */
  skip: Set<string>;
  onMoved: () => void;
}) {
  const [dest, setDest] = useState("");
  const [dates, setDates] = useState<Dates>("month");
  const [sameFolder, setSameFolder] = useState(false);
  const [duplicatesOnly, setDuplicatesOnly] = useState(false);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [busy, setBusy] = useState("");
  const [confirming, setConfirming] = useState(false);
  const [progress, setProgress] = useState<Extract<Progress, { phase: "moving" }> | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [error, setError] = useState("");

  useEffect(
    () =>
      onProgress((p) => {
        if (p.phase === "moving") setProgress(p);
      }),
    [],
  );
  // A plan belongs to one scan and one selection; a change to either makes it stale.
  useEffect(() => setPlan(null), [skippedDirs, setAside, skip]);

  async function run(label: string, work: () => Promise<void>) {
    setBusy(label);
    setProgress(null);
    setError("");
    setConfirming(false);
    try {
      await work();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy("");
    }
  }

  async function choose() {
    const picked = await pickDestination("Choose where the organized files should go");
    if (picked) {
      setDest(picked);
      setPlan(null);
    }
  }

  const preview = () =>
    run("Working out the plan…", async () => {
      setOutcome(null);
      setPlan(await planMoves(dest, [...setAside], { dates, same_folder_duplicates: sameFolder, duplicates_only: duplicatesOnly, skip: [...skip] }));
    });

  const move = () =>
    run("Moving files…", async () => {
      const applied = await applyMoves();
      setOutcome({
        text: `Moved ${count(applied.moved)} items into ${dest}.`,
        errors: applied.errors,
        undoFrom: dest,
      });
      onMoved();
    });

  const undo = (from: string) =>
    run("Putting files back…", async () => {
      const undone = await undoMoves(from);
      setOutcome({ text: `Put ${count(undone.restored)} items back where they were.`, errors: undone.errors });
      onMoved();
    });

  async function undoEarlier() {
    const from = await pickDestination("Choose the destination folder of the move to undo");
    if (from) await undo(from);
  }

  const canPlan = skippedDirs !== undefined;
  const moving = progress && busy ? progress.done / Math.max(progress.total, 1) : undefined;

  return (
    <section className="panel reorganize" aria-labelledby="reorganize-title">
      <h2 id="reorganize-title">Reorganize</h2>
      {canPlan ? (
        <p className="muted">
          {duplicatesOnly
            ? "Only extra copies move: they go to the _Duplicates folder of a destination you choose, for you to review. Everything else stays where it is."
            : "Loose files move into type folders in a destination you choose, and each folder moves whole into its Folders folder. Extra copies go to its _Duplicates folder for you to review."}{" "}
          Nothing is deleted, and a move can be undone.
        </p>
      ) : (
        <p className="muted">Scan folders to plan a reorganization, or undo an earlier one.</p>
      )}

      <div className="actions">
        {canPlan && (
          <>
            <button onClick={choose} disabled={!!busy}>
              Choose destination…
            </button>
            <span className={dest ? "dest" : "muted"}>{dest || "No destination chosen yet."}</span>
          </>
        )}
        {canPlan && (
          <label>
            <input
              type="checkbox"
              checked={duplicatesOnly}
              disabled={!!busy}
              onChange={(event) => {
                setDuplicatesOnly(event.target.checked);
                setPlan(null);
              }}
            />
            Move only duplicates and leave everything else where it is
          </label>
        )}
        {canPlan && (
          <label>
            Sort loose files into
            <select
              value={dates}
              disabled={!!busy || duplicatesOnly}
              onChange={(event) => {
                setDates(event.target.value as Dates);
                setPlan(null);
              }}
            >
              {DATES.map(([value, label]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </label>
        )}
        {canPlan && (
          <label>
            <input
              type="checkbox"
              checked={sameFolder}
              disabled={!!busy}
              onChange={(event) => {
                setSameFolder(event.target.checked);
                setPlan(null);
              }}
            />
            Set aside duplicate files that sit in the same folder
          </label>
        )}
        <button onClick={undoEarlier} disabled={!!busy}>
          Undo an earlier move…
        </button>
        {canPlan && (
          <button className="primary" onClick={preview} disabled={!!busy || !dest}>
            Preview plan
          </button>
        )}
      </div>

      {busy && (
        <div className="progress" role="status">
          <progress value={moving} max={1} aria-label={busy} />
          <span>
            {busy}
            {progress && ` ${count(progress.done)} of ${count(progress.total)}`}
          </span>
        </div>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}

      {plan && !busy && (
        <>
          <table className="plan">
            <caption>
              Preview: {count(plan.total)} moves into {plan.dest}. Nothing has moved yet.
            </caption>
            <tbody>
              {Object.entries(plan.summary.categories).map(([category, tally]) => (
                <Row key={category} label={category + DATES.find(([value]) => value === dates)![2]} tally={tally} />
              ))}
              {!duplicatesOnly && <Row label="Folders: kept whole" tally={plan.summary.folders} unit="folders" />}
              <Row label="_Duplicates: identical folders" tally={plan.summary.duplicate_folders} unit="folders" />
              <Row label="_Duplicates: duplicate files" tally={plan.summary.duplicate_files} />
              <Row label="_Duplicates: zips already extracted" tally={plan.summary.extracted_zips} unit="zips" />
              <Row label="_Duplicates: similar images you ticked" tally={plan.summary.similar_images} unit="images" />
            </tbody>
          </table>
          <p className="muted">
            {duplicatesOnly
              ? "Everything else stays where it is. "
              : `Left where they are: ${count(plan.left_folders)} app and project folders, ${count(plan.left_in_place)} saved web pages and loose hidden files. `}
            {sameFolder
              ? "A duplicate file inside a folder stays with that folder unless its twin is in the same folder."
              : "Duplicate files inside a folder stay with that folder."} Similar
            images are set aside only if you tick them in the Similar images tab.
          </p>

          {KINDS.map(([kind, label]) => {
            const samples = plan.samples.filter((m) => m.kind === kind);
            return (
              samples.length > 0 && (
                <details key={kind} className="card">
                  <summary>
                    <span className="card-title">
                      {label}
                      <span className="muted">first {count(samples.length)} shown</span>
                    </span>
                  </summary>
                  <ul className="card-body moves">
                    {samples.map((m) => (
                      <li key={m.from}>
                        <button className="path" title="Show in file manager" onClick={() => reveal(m.from)}>
                          {m.from}
                        </button>
                        <span className="muted">→ {m.to}</span>
                      </li>
                    ))}
                  </ul>
                </details>
              )
            );
          })}

          <div className="actions">
            {confirming ? (
              <>
                <span role="alert">
                  Move {count(plan.total)} items into {plan.dest}?
                </span>
                <button onClick={() => setConfirming(false)}>Cancel</button>
                <button className="primary" onClick={move}>
                  Yes, move them
                </button>
              </>
            ) : (
              <button className="primary" onClick={() => setConfirming(true)} disabled={plan.total === 0}>
                Move {count(plan.total)} items…
              </button>
            )}
          </div>
        </>
      )}

      {outcome && !busy && (
        <div className="outcome" role="status">
          <p>
            {outcome.text}
            {outcome.errors.length > 0 && ` ${count(outcome.errors.length)} items were skipped and left untouched:`}
          </p>
          {outcome.errors.length > 0 && (
            <ul className="error">
              {outcome.errors.slice(0, 20).map((line) => (
                <li key={line}>{line}</li>
              ))}
              {outcome.errors.length > 20 && <li>…and {count(outcome.errors.length - 20)} more.</li>}
            </ul>
          )}
          {outcome.undoFrom && <button onClick={() => undo(outcome.undoFrom!)}>Undo this move</button>}
        </div>
      )}
    </section>
  );
}
