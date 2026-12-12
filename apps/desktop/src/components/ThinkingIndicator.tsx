import { useEffect, useState } from "react";
import type { ProviderAction, ProviderActivityEvent, StreamActivity } from "../types";
import { Icon } from "./Icon";

interface ThinkingIndicatorProps {
  /** What is happening right now, e.g. "Waiting for Claude Code" */
  label: string;
  /** Secondary line, e.g. "The model is reading your prompt" */
  detail?: string;
  /** When the request started (ms since epoch); drives the elapsed timer */
  startedAt: number;
  /** Extra context chips (provider, RAG, …) */
  chips?: { label: string; accent?: boolean }[];
}

/**
 * Live "working" state for a model turn: a spinner, the current phase, and an elapsed
 * timer, so a slow provider still looks alive instead of showing static dots.
 */
export function ThinkingIndicator({ label, detail, startedAt, chips = [] }: ThinkingIndicatorProps) {
  const elapsed = useElapsedSeconds(startedAt);

  return (
    <div className="thinking-indicator">
      <span className="thinking-spinner" aria-hidden="true" />
      <div className="thinking-text">
        <div className="thinking-line">
          {/* announce phase changes only; the ticking timer is hidden from screen readers */}
          <span className="thinking-label" role="status" aria-live="polite">
            {label}
          </span>
          <span className="thinking-elapsed" aria-hidden="true">
            {formatElapsed(elapsed)}
          </span>
          {chips.map((c) => (
            <span key={c.label} className={`pill ${c.accent ? "is-accent" : "is-muted"}`}>
              {c.label}
            </span>
          ))}
        </div>
        {detail && <span className="thinking-detail">{detail}</span>}
      </div>
    </div>
  );
}

function useElapsedSeconds(startedAt: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, []);
  return Math.max(0, Math.floor((now - startedAt) / 1000));
}

function formatElapsed(seconds: number): string {
  if (seconds < 60) return `${seconds}s`;
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return `${m}m ${s.toString().padStart(2, "0")}s`;
}

const TOOL_CALL_OPEN = "<tool_call>";

/**
 * Describe what a streaming turn is doing, from real backend signals:
 * `status` events (preparing / waiting / tool done), tool calls seen in the stream that
 * have no finished step yet, and whether any text has arrived.
 * Returns null once the model is streaming text (the text itself shows progress).
 */
export function describeActivity(
  turn: {
    content: string;
    isStreaming?: boolean;
    steps?: unknown[];
    activity?: StreamActivity | null;
    actions?: ProviderAction[];
  },
  providerName: (id: string) => string
): { label: string; detail?: string } | null {
  if (!turn.isStreaming) return null;

  const running = currentAction(turn.actions);
  if (running) {
    const d = describeAction(running);
    const done = (turn.actions ?? []).filter((a) => a.state !== "running").length;
    return {
      label: d.target ? `${d.verb} ${d.target}` : d.verb,
      detail: done > 0 ? `${done} ${done === 1 ? "step" : "steps"} done so far` : undefined,
    };
  }

  const toolCalls = turn.content.split(TOOL_CALL_OPEN).length - 1;
  const finishedSteps = turn.steps?.length ?? 0;
  if (toolCalls > finishedSteps) {
    const tool = lastToolName(turn.content);
    return {
      label: tool ? `Running ${tool}` : "Running a tool",
      detail: "Waiting for the tool to finish",
    };
  }

  const activity = turn.activity;
  if (activity) {
    switch (activity.phase) {
      case "preparing":
        return { label: activity.detail ?? "Preparing context" };
      case "waiting":
        return {
          label: `Waiting for ${providerName(activity.detail ?? "the model")}`,
          detail: "The model is reading your prompt and thinking",
        };
      case "toolDone":
        return {
          label: `Reading ${activity.detail ?? "tool"} output`,
          detail: "The model is deciding what to do next",
        };
    }
  }

  return turn.content.length === 0 ? { label: "Thinking" } : null;
}

function lastToolName(content: string): string | null {
  const start = content.lastIndexOf(TOOL_CALL_OPEN);
  if (start < 0) return null;
  const match = /"name"\s*:\s*"([^"]+)"/.exec(content.slice(start));
  return match?.[1] ?? null;
}

// ---------- Provider actions (files read, commands run by a CLI agent) ----------

/** Apply one activity event to a turn's action list. */
export function applyProviderActivity(
  actions: ProviderAction[] | undefined,
  ev: ProviderActivityEvent
): ProviderAction[] {
  const list = actions ? [...actions] : [];
  if (ev.kind === "toolStart") {
    list.push({
      tool: ev.tool ?? "tool",
      detail: ev.detail,
      summary: ev.summary,
      state: "running",
    });
    return list;
  }
  // toolEnd closes the oldest still-running action (CLIs report results in order)
  const idx = list.findIndex((a) => a.state === "running");
  if (idx >= 0) {
    list[idx] = {
      ...list[idx],
      state: ev.ok === false ? "failed" : "done",
      error: ev.ok === false ? ev.error : null,
    };
  }
  return list;
}

/** Mark anything still running as done (the turn finished or was stopped). */
export function settleActions(actions: ProviderAction[] | undefined): ProviderAction[] | undefined {
  return actions?.map((a) => (a.state === "running" ? { ...a, state: "done" } : a));
}

type ActionKind = "read" | "run" | "search" | "edit" | "web" | "other";

// Tool names across Claude Code (Read, Bash…), Gemini CLI (read_file, run_shell_command…),
// OpenCode (read, bash…) and Antigravity (view_file, run_command, list_dir…)
const ACTION_RULES: { kind: ActionKind; verb: string; match: RegExp }[] = [
  {
    kind: "read",
    verb: "Reading",
    match: /^(read|read_file|readfile|view|cat|read_many_files|view_file.*|view_code_item|view_content_chunk)$/i,
  },
  { kind: "run", verb: "Running", match: /(bash|shell|exec|command|terminal)/i },
  { kind: "edit", verb: "Editing", match: /(edit|write|replace|patch)/i },
  { kind: "web", verb: "Searching the web", match: /(web_?search|search_?web|google)/i },
  { kind: "web", verb: "Fetching", match: /(fetch|browse|url)/i },
  { kind: "search", verb: "Listing", match: /^(ls|list|list_dir|list_directory)$/i },
  { kind: "search", verb: "Searching", match: /(grep|glob|search|find)/i },
];

/** "Read" + "/Users/me/repo/src/main.rs" → { verb: "Reading", target: "…/repo/src/main.rs" } */
export function describeAction(action: Pick<ProviderAction, "tool" | "detail">): {
  kind: ActionKind;
  verb: string;
  target: string | null;
} {
  const rule = ACTION_RULES.find((r) => r.match.test(action.tool));
  const kind = rule?.kind ?? "other";
  const verb = rule?.verb ?? `Using ${action.tool}`;
  let target = action.detail;
  if (target && kind !== "run" && /^(\/|[A-Za-z]:\\)/.test(target)) {
    const parts = target.split(/[\\/]/).filter(Boolean);
    if (parts.length > 3) target = `…/${parts.slice(-3).join("/")}`;
  }
  return { kind, verb, target };
}

const PAST_TENSE: Record<string, string> = {
  Reading: "Read",
  Running: "Ran",
  Editing: "Edited",
  Searching: "Searched",
  "Searching the web": "Searched the web",
  Fetching: "Fetched",
  Listing: "Listed",
};

/** "Reading" → "Read" once the action has finished; "Using X" → "Used X" */
function pastTense(verb: string): string {
  return PAST_TENSE[verb] ?? verb.replace(/^Using /, "Used ");
}

const FAILED: Record<string, string> = {
  Reading: "Couldn't read",
  Running: "Couldn't run",
  Editing: "Couldn't edit",
  Searching: "Couldn't search",
  "Searching the web": "Couldn't search the web",
  Fetching: "Couldn't fetch",
  Listing: "Couldn't list",
};

/** "Editing" → "Couldn't edit" for a step that failed */
function failedVerb(verb: string): string {
  return FAILED[verb] ?? verb.replace(/^Using /, "Couldn't use ");
}

/** Label for an action in its current state */
function verbFor(action: ProviderAction, verb: string): string {
  if (action.state === "running") return verb;
  return action.state === "failed" ? failedVerb(verb) : pastTense(verb);
}

export function currentAction(actions: ProviderAction[] | undefined): ProviderAction | null {
  if (!actions) return null;
  for (let i = actions.length - 1; i >= 0; i--) {
    if (actions[i].state === "running") return actions[i];
  }
  return null;
}

interface ActivityLogProps {
  actions: ProviderAction[];
  /** keep the list open while the turn is running; collapse it into a summary after */
  live: boolean;
}

/** Ordered list of what the provider did: Read …, Ran …, Searched … */
/** While live, only the latest rows are shown; older ones fold behind a button. */
const LIVE_VISIBLE_ROWS = 5;

export function ActivityLog({ actions, live }: ActivityLogProps) {
  const [showAll, setShowAll] = useState(false);
  if (actions.length === 0) return null;
  const failed = actions.filter((a) => a.state === "failed").length;
  const summary = `${actions.length} ${actions.length === 1 ? "action" : "actions"}${
    failed ? ` · ${failed} failed` : ""
  }`;

  const hidden = live && !showAll ? Math.max(0, actions.length - LIVE_VISIBLE_ROWS) : 0;
  const rows = (
    <ol className="activity-log-list">
      {hidden > 0 && (
        <li className="activity-more">
          <button type="button" onClick={() => setShowAll(true)}>
            {hidden} earlier {hidden === 1 ? "action" : "actions"}
          </button>
        </li>
      )}
      {actions.slice(hidden).map((a, i) => {
        const d = describeAction(a);
        return (
          <li key={i} className={`activity-row is-${a.state}`}>
            <div className="activity-main">
              <span className="activity-state" aria-hidden="true">
                {a.state === "running" ? (
                  <span className="activity-spinner" />
                ) : (
                  <Icon name={a.state === "failed" ? "x" : "check"} size={12} />
                )}
              </span>
              <span className="activity-verb">
                {verbFor(a, d.verb)}
              </span>
              {d.target &&
                (d.kind === "run" ? (
                  <code className="activity-target is-command" title={a.detail ?? undefined}>
                    {d.target}
                  </code>
                ) : (
                  <span className="activity-target" title={a.detail ?? undefined}>
                    {d.target}
                  </span>
                ))}
              {a.summary && <span className="activity-summary">{a.summary}</span>}
              <span className="sr-only">
                {a.state === "running" ? "in progress" : a.state === "failed" ? "failed" : "done"}
              </span>
            </div>
            {a.state === "failed" && (
              <div className="activity-error" title={a.error ?? undefined}>
                {a.error ?? "Failed (the provider gave no reason)"}
              </div>
            )}
          </li>
        );
      })}
    </ol>
  );

  if (live) {
    return (
      <section className="activity-log" aria-label="Provider activity">
        {rows}
      </section>
    );
  }
  return (
    // open by default when something failed, so the error is visible without a click
    <details className="activity-log is-collapsible" open={failed > 0}>
      <summary className="activity-log-summary">{summary}</summary>
      {rows}
    </details>
  );
}

/**
 * Explain a turn that ended without an answer, using the last failed action. Agentic CLIs
 * run non-interactively here, so a step that needs approval (writing a file, a risky
 * command) is refused and the CLI may stop.
 */
export function emptyAnswerNotice(
  actions: ProviderAction[] | undefined,
  provider: string,
  /** true when this provider shows Allow / Deny prompts (Claude Code) */
  asksPermission = false
): { title: string; detail: string | null; hint: string | null } | null {
  const failed = (actions ?? []).filter((a) => a.state === "failed");
  if (failed.length === 0) return null;
  const last = failed[failed.length - 1];
  const d = describeAction(last);
  const permission = /permission|denied|not allowed|approval/i.test(last.error ?? "");
  return {
    title: `${provider} stopped without an answer`,
    // the full error is already shown under the failed step in the log above
    detail: `${failedVerb(d.verb)} ${d.target ?? ""}`.trim(),
    hint: permission
      ? asksPermission
        ? "The action was denied, so it stopped. Allow it next time, or ask for a different approach."
        : `${provider} runs here without an approval prompt, so steps that need permission (like writing files) are refused. Ask it to show the change instead, or run it in ${provider} directly.`
      : null,
  };
}
