import { useEffect, useMemo, useRef, useState } from "react";
import {
  deepResearch,
  formatIpcError,
  listProviderModels,
  researchStatus,
  saveResearchToKnowledge,
} from "../ipc";
import type {
  ApiProviderStatusDto,
  DeepResearchResult,
  DetectedCliProvider,
  ProfileSummaryDto,
  ResearchEvent,
  ResearchStatus,
  SubQuestion,
} from "../types";
import { Icon, type IconName } from "./Icon";
import { MarkdownRenderer } from "./MarkdownRenderer";
import { ModelPicker, formatModelShortName } from "./ModelPicker";
import { API_PROVIDERS, ProviderIcon, ProviderPicker } from "./ProviderPicker";
import {
  AttachmentButton,
  AttachmentChips,
  MAX_ATTACHMENTS,
  useAttachments,
} from "./Attachments";

interface ResearchViewProps {
  profile: string | null;
  activeProfile: ProfileSummaryDto | null;
  providers: DetectedCliProvider[];
  apiProviders: ApiProviderStatusDto[];
  isTauri: boolean;
}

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

const RESEARCH_STARTERS: {
  id: string;
  label: string;
  icon: IconName;
  prompt: string;
}[] = [
  {
    id: "compare",
    label: "Compare tools",
    icon: "sliders",
    prompt: "Compare SQLite, DuckDB, and PostgreSQL for local-first analytics in 2026: strengths, limits, and when to pick each.",
  },
  {
    id: "ecosystem",
    label: "Ecosystem state",
    icon: "code",
    prompt: "How mature is WASI for server-side production workloads in 2026? Include real-world adoption and gaps.",
  },
  {
    id: "architecture",
    label: "Architecture",
    icon: "database",
    prompt: "What are the best practices for hybrid BM25 + vector RAG indexing for multilingual (Thai + English) documents?",
  },
  {
    id: "security",
    label: "Security",
    icon: "lock",
    prompt: "What are the main prompt-injection and tool-sandboxing defenses used by modern coding agents?",
  },
];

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
export function ResearchView({
  profile,
  activeProfile,
  providers,
  apiProviders,
  isTauri,
}: ResearchViewProps) {
  const [question, setQuestion] = useState("");
  const [activeQuestion, setActiveQuestion] = useState("");
  const [status, setStatus] = useState<ResearchStatus | null>(null);
  const [providerDraft, setProviderDraft] = useState<string>(
    () => activeProfile?.provider || "agy-cli"
  );
  const [models, setModels] = useState<string[]>(["auto"]);
  const [modelDraft, setModelDraft] = useState<string>("auto");
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState<Progress>(EMPTY);
  const [result, setResult] = useState<DeepResearchResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [savedPath, setSavedPath] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [copied, setCopied] = useState(false);
  const mountedRef = useRef(true);
  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const attachmentState = useAttachments(profile, isTauri);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!isTauri) return;
    researchStatus()
      .then(setStatus)
      .catch((e) => setStatus({ searchProvider: null, problem: formatIpcError(e) }));
  }, [isTauri]);

  // Keep default provider synced with activeProfile
  useEffect(() => {
    if (activeProfile?.provider) {
      setProviderDraft(activeProfile.provider);
    }
  }, [activeProfile?.provider]);

  // Load models when selected provider changes
  useEffect(() => {
    setModelDraft("auto");
    let cancelled = false;
    if (!isTauri) {
      setModels(["auto"]);
      return;
    }
    void listProviderModels(providerDraft)
      .then((list) => {
        if (!cancelled && mountedRef.current) {
          setModels(list.length > 0 ? list : ["auto"]);
        }
      })
      .catch(() => {
        if (!cancelled && mountedRef.current) {
          setModels(["auto"]);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [isTauri, providerDraft]);

  const providerLabel = (providerId: string) =>
    providers.find((p) => p.id === providerId)?.display_name ??
    apiProviders.find((a) => a.id === providerId)?.label ??
    API_PROVIDERS.find((a) => a.id === providerId)?.label ??
    providerId;

  const isStrictProfile = activeProfile?.privacy === "strict";
  const canRun =
    isTauri &&
    !running &&
    !isStrictProfile &&
    (question.trim().length > 0 || attachmentState.attachments.length > 0) &&
    Boolean(status?.searchProvider);

  const hasWorkspace = running || progress.subs.length > 0 || result !== null || error !== null;

  const run = async () => {
    if (!canRun) return;
    const trimmed = question.trim();
    const attachments = attachmentState.attachments;
    setActiveQuestion(
      trimmed || attachments[0]?.name || "Attached files"
    );
    setRunning(true);
    setProgress(EMPTY);
    setResult(null);
    setError(null);
    setSavedPath(null);
    try {
      const res = await deepResearch(
        {
          profile: profile ?? "",
          question: trimmed,
          providerOverride: providerDraft || undefined,
          modelOverride: modelDraft && modelDraft !== "auto" ? modelDraft : undefined,
          attachments,
        },
        (ev) => setProgress((p) => reduce(p, ev))
      );
      setResult(res);
    } catch (e) {
      setError(formatIpcError(e));
    } finally {
      setRunning(false);
    }
  };

  const resetToHero = () => {
    if (running) return;
    setProgress(EMPTY);
    setResult(null);
    setError(null);
    setSavedPath(null);
    setActiveQuestion("");
    attachmentState.clearAttachments();
    window.setTimeout(() => inputRef.current?.focus(), 0);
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

  const copyMarkdown = async () => {
    if (!result) return;
    await navigator.clipboard?.writeText(result.report.markdown);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1800);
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

  // Idle Hero State — centered prompt-first layout matching Cowork & Chat
  if (!hasWorkspace) {
    return (
      <div className="rs-shell is-hero">
        <div className="rs-hero">
          <div className="rs-hero-head">
            <h1 className="rs-hero-title">
              <span className="cw-hero-brand">Ωz</span> Deep Research
            </h1>
            <p className="rs-hero-sub">
              Splits your question into parallel web searches, checks for gaps, and writes a cited report.
            </p>
          </div>

          {!isTauri ? (
            <div className="install-alert is-warn" role="status">
              Deep research needs the omegaZ desktop app.
            </div>
          ) : isStrictProfile ? (
            <div className="install-alert is-warn" role="status">
              Profile “{activeProfile?.name}” is in strict privacy mode. Switch to a standard profile to search the web.
            </div>
          ) : status?.problem ? (
            <div className="install-alert is-warn" role="status">
              {status.problem}
            </div>
          ) : null}

          <form
            className="rs-composer"
            onSubmit={(e) => {
              e.preventDefault();
              void run();
            }}
          >
            <AttachmentChips
              attachments={attachmentState.attachments}
              previews={attachmentState.previews}
              onRemove={attachmentState.removeAttachment}
            />
            {attachmentState.error && (
              <div className="attachment-error" role="alert">
                <span>{attachmentState.error}</span>
                <button
                  type="button"
                  className="btn"
                  onClick={() => attachmentState.setError(null)}
                >
                  Dismiss
                </button>
              </div>
            )}
            <textarea
              ref={inputRef}
              className="rs-composer-input"
              value={question}
              onChange={(e) => setQuestion(e.target.value)}
              onPaste={(e) => attachmentState.handlePaste(e)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  void run();
                }
              }}
              placeholder="What do you want to research? e.g. “How mature is WASI for server workloads in 2026?”"
              rows={3}
              disabled={running}
              aria-label="Research question"
            />
            <div className="rs-composer-bar">
              <div className="rs-composer-controls">
                <AttachmentButton
                  label=""
                  onFiles={(files) => void attachmentState.addFiles(files)}
                  disabled={
                    !isTauri ||
                    running ||
                    attachmentState.busy ||
                    attachmentState.attachments.length >= MAX_ATTACHMENTS
                  }
                />
                <ProviderPicker
                  providers={providers}
                  apiProviders={apiProviders}
                  activeProfile={activeProfile}
                  value={providerDraft}
                  disabled={!isTauri || running}
                  onChange={setProviderDraft}
                />
                <ModelPicker
                  models={models}
                  value={modelDraft}
                  onChange={setModelDraft}
                  disabled={!isTauri || running}
                />
                {status?.searchProvider && (
                  <span
                    className="rs-search-chip"
                    title={`Web search powered by ${status.searchProvider} (keyless)`}
                  >
                    <Icon name="search" size={11} />
                    <span>{status.searchProvider}</span>
                  </span>
                )}
              </div>
              <button type="submit" className="rs-submit-btn" disabled={!canRun}>
                <span>Research</span>
                <span aria-hidden="true">→</span>
              </button>
            </div>
          </form>

          <div className="rs-starters" role="list" aria-label="Example topics">
            {RESEARCH_STARTERS.map((item) => (
              <button
                key={item.id}
                type="button"
                className="rs-starter-pill"
                onClick={() => {
                  setQuestion(item.prompt);
                  inputRef.current?.focus();
                }}
              >
                <Icon name={item.icon} size={13} className="rs-starter-icon" />
                <span>{item.label}</span>
              </button>
            ))}
          </div>
        </div>
      </div>
    );
  }

  // Active / Results State — centered 900px opaque reading column
  return (
    <div className="rs-shell is-active">
      <div className="rs-workspace">
        <header className="rs-top-bar">
          <div className="rs-top-meta">
            <span className={`rs-state-pill ${running ? "is-running" : error ? "is-error" : "is-done"}`}>
              <span className="rs-state-dot" aria-hidden="true" />
              <span>{running ? "Researching" : error ? "Failed" : "Completed"}</span>
            </span>
            <span className="cw-meta-chip is-static">
              <ProviderIcon providerId={result?.provider ?? providerDraft} size={12} />
              <span>{providerLabel(result?.provider ?? providerDraft)}</span>
              {(result?.model ?? modelDraft) !== "auto" && (
                <span className="rs-meta-sep">
                  · {formatModelShortName(result?.model ?? modelDraft)}
                </span>
              )}
            </span>
            {status?.searchProvider && (
              <span className="cw-meta-chip is-static">
                <Icon name="search" size={11} />
                <span>{result?.searchProvider ?? status.searchProvider}</span>
              </span>
            )}
          </div>
          <div className="rs-top-actions">
            <button
              type="button"
              className="btn"
              onClick={resetToHero}
              disabled={running}
            >
              <Icon name="plus" size={13} />
              <span>New research</span>
            </button>
          </div>
        </header>

        <h1 className="rs-active-question">{activeQuestion || question}</h1>
        <AttachmentChips attachments={attachmentState.attachments} compact />

        {error && (
          <div className="install-alert is-error" role="alert">
            {error}
          </div>
        )}

        {(running || progress.subs.length > 0) && (
          <section className="research-progress rs-progress-card" aria-label="Progress" aria-live="polite">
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
          <article className="research-report rs-report-card">
            <div className="research-report-bar">
              <span className="card-desc">
                {result.report.sources.length} sources · {result.report.evidence_count} claims ·{" "}
                {result.report.critic_rounds} critic round
                {result.report.critic_rounds === 1 ? "" : "s"} · {(result.durationMs / 1000).toFixed(0)}s
                {result.redactions > 0 && ` · ${result.redactions} secret(s) redacted`}
              </span>
              <button
                type="button"
                className="btn"
                onClick={() => void copyMarkdown()}
              >
                {copied ? "Copied" : "Copy"}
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
            <div className="rs-report-prose">
              <MarkdownRenderer content={result.report.markdown} />
            </div>
          </article>
        )}
      </div>
    </div>
  );
}
