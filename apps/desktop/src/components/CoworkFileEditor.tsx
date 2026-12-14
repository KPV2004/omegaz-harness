import { MOD_KEY } from "../platform";
import { CodeEditor, DiffView } from "./codemirror";
import { Icon } from "./Icon";
import type { CoworkFilesState } from "./useCoworkFiles";

/**
 * The open files, full width in the centre of the Cowork page: tabs, then the editor
 * (saves into the sandbox copy) or a diff against the task's start / your project.
 * Loaded lazily: this is the part that brings in CodeMirror.
 */
export function CoworkFileEditor({ files }: { files: CoworkFilesState }) {
  const { tabs, active, current, mode, root, editable, versions } = files;
  const dirty = active ? files.isDirty(active) : false;

  return (
    <section className="cf-main" aria-label="Open files">
      <div className="cf-tabs" role="tablist" aria-label="Open files">
        <button type="button" className="cf-back" onClick={files.showTask} title="Back to the task timeline">
          <Icon name="chevron-right" size={11} className="cf-back-icon" />
          Task
        </button>
        {tabs.map((p) => (
          <div key={p} className={`cf-tab ${active === p ? "is-active" : ""}`}>
            <button type="button" role="tab" aria-selected={active === p} onClick={() => files.setActive(p)} title={p}>
              {p.split(/[\\/]/).pop()}
              {files.isDirty(p) && <span className="cf-dirty" aria-label="unsaved">●</span>}
            </button>
            <button type="button" className="cf-tab-close" onClick={() => files.closeTab(p)} aria-label={`Close ${p}`}>
              <Icon name="x" size={10} />
            </button>
          </div>
        ))}
      </div>

      <div className="cf-toolbar">
        <div className="sc-seg" role="radiogroup" aria-label="View">
          {(["edit", "diff"] as const).map((m) => (
            <button
              key={m}
              type="button"
              role="radio"
              aria-checked={mode === m}
              className={mode === m ? "is-selected" : ""}
              onClick={() => files.setMode(m)}
              disabled={m === "diff" && root?.kind !== "sandbox"}
              title={m === "diff" && root?.kind !== "sandbox" ? "Diffs need the sandbox copy" : undefined}
            >
              {m === "edit" ? (editable ? "Edit" : "View") : "Diff"}
            </button>
          ))}
        </div>
        <span className="cf-path">{active}</span>
        {mode === "diff" ? (
          <>
            <select
              className="settings-select cf-select"
              value={files.against}
              onChange={(e) => files.setAgainst(e.target.value as "baseline" | "workspace")}
              aria-label="Compare against"
            >
              <option value="baseline">vs. task start</option>
              <option value="workspace">vs. your project now</option>
            </select>
            <select
              className="settings-select cf-select"
              value={files.layout}
              onChange={(e) => files.setLayout(e.target.value as "split" | "unified")}
              aria-label="Diff layout"
            >
              <option value="split">Side by side</option>
              <option value="unified">Inline</option>
            </select>
          </>
        ) : (
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void files.save()}
            disabled={!editable || !dirty || files.saving}
            title={editable ? `Save to the sandbox copy (${MOD_KEY}S)` : files.readOnlyReason ?? undefined}
          >
            {files.saving ? "Saving…" : "Save"}
          </button>
        )}
      </div>

      {files.readOnlyReason && mode === "edit" && <div className="cf-note">{files.readOnlyReason}</div>}
      {current?.error && (
        <div className="cf-note is-error" role="alert">
          {current.error}
          {active && (
            <button type="button" className="link-btn" onClick={() => void files.loadFile(active)}>
              Reload
            </button>
          )}
        </div>
      )}

      <div className="cf-view">
        {mode === "diff" ? (
          files.diffError ? (
            <div className="cf-empty is-error">{files.diffError}</div>
          ) : !versions ? (
            <div className="cf-empty">Loading diff…</div>
          ) : versions.binary ? (
            <div className="cf-empty">Binary or very large file: no text diff.</div>
          ) : versions.original === versions.current ? (
            <div className="cf-empty">No differences.</div>
          ) : (
            <DiffView
              original={versions.original}
              current={versions.current}
              filename={active ?? ""}
              layout={files.layout}
            />
          )
        ) : !current || current.loading ? (
          <div className="cf-empty">Loading…</div>
        ) : !current.file ? null : current.file.binary ? (
          <div className="cf-empty">Binary file: can't be shown as text.</div>
        ) : current.file.too_large ? (
          <div className="cf-empty">Over 1 MB: too large for the editor.</div>
        ) : (
          <CodeEditor
            key={`${active}-${current.generation}-${editable}`}
            value={current.draft}
            filename={active ?? ""}
            readOnly={!editable}
            onChange={(text) => active && files.setDraft(active, text)}
            onSave={() => void files.save()}
          />
        )}
      </div>
    </section>
  );
}
