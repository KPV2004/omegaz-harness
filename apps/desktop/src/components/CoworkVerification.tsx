import type { VerificationState, VerifyResult } from "../types";
import { Icon } from "./Icon";

const STATUS_TEXT: Record<VerificationState["status"], string> = {
  running: "Verifying the changes…",
  passed: "Checks passed",
  fixing: "Checks failed: the agent is fixing it",
  failed: "Checks failed",
  skipped: "Not verified",
};

function formatMs(ms: number): string {
  if (ms < 1000) return `${ms}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  const s = Math.round(ms / 1000);
  return `${Math.floor(s / 60)}m ${(s % 60).toString().padStart(2, "0")}s`;
}

function ResultRow({ r }: { r: VerifyResult }) {
  const how = r.success
    ? formatMs(r.duration_ms)
    : r.timed_out
      ? "timed out"
      : r.exit_code !== null
        ? `exit ${r.exit_code} · ${formatMs(r.duration_ms)}`
        : "could not run";
  return (
    <li className={`cw-verify-row ${r.success ? "is-ok" : "is-bad"}`}>
      <div className="cw-verify-cmd">
        <Icon name={r.success ? "check" : "x"} size={12} />
        <code>{r.command}</code>
        <span className="cw-verify-meta">{how}</span>
      </div>
      {!r.success && r.output_tail.trim() && (
        <details className="cw-verify-output">
          <summary>Output</summary>
          <pre>{r.output_tail.trim()}</pre>
        </details>
      )}
    </li>
  );
}

/**
 * The Cowork verification gate: the project's checks, run in the sandbox after the last
 * step (and after each fix step). Commands come from `.omegaz/verify.toml` or are detected.
 */
export function CoworkVerification({ state }: { state: VerificationState }) {
  const attempts =
    state.max_fix_attempts > 0 && state.runs > 1
      ? ` · fix attempt ${state.runs - 1} of ${state.max_fix_attempts}`
      : "";
  return (
    <section
      className={`cw-verify is-${state.status}`}
      aria-label="Verification"
      aria-live="polite"
    >
      <header className="cw-verify-head">
        <span className="cw-verify-label">Verification</span>
        <span className="cw-verify-status">
          {state.status === "running" && <span className="cw-spinner" aria-hidden="true" />}
          {STATUS_TEXT[state.status]}
        </span>
        <span className="cw-verify-meta">
          {state.source === "file" ? ".omegaz/verify.toml" : "detected from the project"}
          {attempts}
        </span>
      </header>
      {state.results.length > 0 && (
        <ul className="cw-verify-list">
          {state.results.map((r, i) => (
            <ResultRow key={`${r.command}-${i}`} r={r} />
          ))}
        </ul>
      )}
      {state.note && <p className="cw-verify-note">{state.note}</p>}
    </section>
  );
}
