import { useEffect, useMemo, useState } from "react";
import { deepResearch, formatIpcError, researchStatus, saveResearchToKnowledge } from "../ipc";
import type {
  DeepResearchResult,
  ResearchEvent,
  ResearchStatus,
  SubQuestion,
} from "../types";
import { Icon } from "./Icon";
import { MarkdownRenderer } from "./MarkdownRenderer";

interface SubProgress {
  sq: SubQuestion;
  searched: string[];
  read: string[];
  claims: number | null;
}

interface Progress {
  subs: SubProgress[];
  critic: { round: number; gaps: string[] }[];
  writing: boolean;
  warnings: string[];
}

const EMPTY: Progress = { subs: [], critic: [], writing: false, warnings: [] };

function reduce(p: Progress, ev: ResearchEvent): Progress {
  const touch = (id: number, f: (s: SubProgress) => SubProgress) => ({
    ...p,
    subs: p.subs.map((s) => (s.sq.id === id ? f(s) : s)),
  });
  switch (ev.kind) {
    case "planned":
      return {
        ...p,
        subs: ev.subQuestions.map((sq) => ({ sq, searched: [], read: [], claims: null })),
      };
    case "searching":
      return touch(ev.subQuestionId, (s) => ({ ...s, searched: [...s.searched, ev.query] }));
    case "reading":
      return touch(ev.subQuestionId, (s) => ({ ...s, read: [...s.read, ev.url] }));
    case "extracted":
      return touch(ev.subQuestionId, (s) => ({ ...s, claims: ev.claims }));
    case "critic":
      return { ...p, critic: [...p.critic, { round: ev.round, gaps: ev.gaps }] };
    case "followUp":
      return {
        ...p,
        subs: [
          ...p.subs,
          ...ev.subQuestions.map((sq) => ({ sq, searched: [], read: [], claims: null })),
        ],
      };
    case "writing":
      return { ...p, writing: true };
    case "warning":
      return { ...p, warnings: [...p.warnings, ev.message] };
  }
}

function host(url: string): string {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return url;
  }
}

/**
 * Deep research: the question is split into sub-questions, each researched on the web in
 * parallel, checked by a critic for gaps, then written up with numbered sources.
 */
export function ResearchView({ profile, isTauri }: { profile: string | null; isTauri: boolean }) {
  const [question, setQuestion] = useState("");
  const [status, setStatus] = useState<ResearchStatus | null>(null);
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState<Progress>(EMPTY);
  const [result, setResult] = useState<DeepResearchResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [savedPath, setSavedPath] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!isTauri) return;
    researchStatus()
      .then(setStatus)
      .catch((e) => setStatus({ searchProvider: null, problem: formatIpcError(e) }));
  }, [isTauri]);

  const canRun = isTauri && !running && question.trim().length > 0 && Boolean(status?.searchProvider);

  const run = async () => {
    if (!canRun) return;
    setRunning(true);
    setProgress(EMPTY);
    setResult(null);
    setError(null);
    setSavedPath(null);
    try {
      const res = await deepResearch(
        { profile: profile ?? "", question: question.trim() },
        (ev) => setProgress((p) => reduce(p, ev))
      );
      setResult(res);
    } catch (e) {
      setError(formatIpcError(e));
    } finally {
      setRunning(false);
    }
  };

  const save = async () => {
    if (!result || !profile) return;
    setSaving(true);
    try {
      setSavedPath(await saveResearchToKnowledge(profile, result.report));
    } catch (e) {
      setError(formatIpcError(e));
    } finally {
      setSaving(false);
    }
  };

  const phase = useMemo(() => {
    if (!running) return null;
    if (progress.writing) return "Writing the report…";
    if (progress.critic.length > 0) {
      const last = progress.critic[progress.critic.length - 1];
      return last.gaps.length > 0
        ? `Critic round ${last.round}: looking into ${last.gaps.length} gap${last.gaps.length === 1 ? "" : "s"}…`
        : "Evidence looks complete. Writing soon…";
    }
    if (progress.subs.length > 0) {
      const done = progress.subs.filter((s) => s.claims !== null).length;
      return `Researching ${progress.subs.length} sub-questions in parallel (${done} done)…`;
    }
    return "Planning the research…";
  }, [running, progress]);

  return (
    <div className="usage-view research-view">
      <div className="research-container">
        <header className="research-head">
          <h1 className="research-title">Deep research</h1>
          <p className="card-desc">
            The question is split into sub-questions, each researched on the web in parallel. A
            critic checks for gaps and asks for more searches, then the report is written using
            only what the sources say, with numbered citations.
          </p>
        </header>

        {!isTauri ? (
          <div className="mods-empty">Deep research needs the omegaZ desktop app.</div>
        ) : status?.problem ? (
          <div className="install-alert is-warn" role="status">
            {status.problem}
          </div>
        ) : null}

        <form
          className="research-form"
          onSubmit={(e) => {
            e.preventDefault();
            void run();
          }}
        >
          <textarea
            className="workbench-input research-input"
            value={question}
            onChange={(e) => setQuestion(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                void run();
              }
            }}
            placeholder="What do you want to find out? e.g. “How mature is WASI for server workloads in 2026?”"
            rows={3}
            disabled={running}
            aria-label="Research question"
          />
          <div className="research-form-foot">
            <span className="card-desc">
              {status?.searchProvider
                ? `Searches with ${status.searchProvider} · uses this profile's agent · several model calls`
                : "No search provider yet"}
            </span>
            <button type="submit" className="btn btn-primary" disabled={!canRun}>
              <Icon name="search" size={13} /> {running ? "Researching…" : "Research"}
            </button>
          </div>
        </form>

        {error && (
          <div className="install-alert is-error" role="alert">
            {error}
          </div>
        )}

        {(running || progress.subs.length > 0) && (
          <section className="research-progress" aria-label="Progress" aria-live="polite">
            {phase && (
              <div className="research-phase">
                <span className="cw-spinner" aria-hidden="true" /> {phase}
              </div>
            )}
            <ol className="research-subs">
              {progress.subs.map((s) => (
                <li key={s.sq.id} className={s.claims === null ? "is-active" : "is-done"}>
                  <div className="research-sub-q">
                    {s.claims === null ? (
                      <span className="cw-spinner" aria-hidden="true" />
                    ) : (
                      <Icon name="check" size={12} />
                    )}
                    <span>{s.sq.question}</span>
                    {s.claims !== null && (
                      <span className="pill is-muted">
                        {s.claims} claim{s.claims === 1 ? "" : "s"}
                      </span>
                    )}
                  </div>
                  {(s.searched.length > 0 || s.read.length > 0) && (
                    <div className="research-sub-meta">
                      {s.searched.map((q) => (
                        <span key={q}>“{q}”</span>
                      ))}
                      {s.read.map((u) => (
                        <span key={u} className="research-host">
                          {host(u)}
                        </span>
                      ))}
                    </div>
                  )}
                </li>
              ))}
            </ol>
            {progress.critic.map((c) => (
              <p key={c.round} className="research-critic">
                Critic round {c.round}:{" "}
                {c.gaps.length === 0 ? "no gaps found." : `more searching for ${c.gaps.join("; ")}`}
              </p>
            ))}
          </section>
        )}

        {result && (
          <article className="research-report">
            <div className="research-report-bar">
              <span className="card-desc">
                {result.report.sources.length} sources · {result.report.evidence_count} claims ·{" "}
                {result.report.critic_rounds} critic round
                {result.report.critic_rounds === 1 ? "" : "s"} · {(result.durationMs / 1000).toFixed(0)}s
                · {result.provider}
                {result.redactions > 0 && ` · ${result.redactions} secret(s) redacted`}
              </span>
              <button
                type="button"
                className="btn"
                onClick={() => void navigator.clipboard?.writeText(result.report.markdown)}
              >
                Copy
              </button>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void save()}
                disabled={saving || !profile || savedPath !== null}
              >
                <Icon name="book" size={13} />{" "}
                {savedPath ? "Saved to Knowledge" : saving ? "Saving…" : "Save to Knowledge"}
              </button>
            </div>
            {savedPath && (
              <p className="card-desc research-saved" role="status">
                Saved to <code>{savedPath}</code>. Chats with Knowledge on can now find it.
              </p>
            )}
            {(result.report.open_gaps.length > 0 || result.report.warnings.length > 0) && (
              <div className="install-alert is-warn">
                {result.report.open_gaps.length > 0 && (
                  <p>Still thin on: {result.report.open_gaps.join("; ")}.</p>
                )}
                {result.report.warnings.map((w) => (
                  <p key={w}>{w}</p>
                ))}
              </div>
            )}
            <MarkdownRenderer content={result.report.markdown} />
          </article>
        )}
      </div>
    </div>
  );
}
