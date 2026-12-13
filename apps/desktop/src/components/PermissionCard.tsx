import { useEffect, useMemo, useRef } from "react";
import type { PermissionAnswer, PermissionPrompt } from "../types";
import { Icon } from "./Icon";

const PROVIDER_LABEL: Record<string, string> = {
  "claude-code": "Claude Code",
  "agy-cli": "Antigravity",
  "gemini-cli": "Gemini CLI",
  opencode: "OpenCode",
  // the Cowork verification gate asking to run the project's checks
  omegaz: "omegaZ",
};

/** What the tool is about to do, in words */
function describeTool(tool: string): string {
  switch (tool) {
    case "Write":
      return "write a file";
    case "Edit":
    case "MultiEdit":
      return "edit a file";
    case "NotebookEdit":
      return "edit a notebook";
    case "Bash":
    case "PowerShell":
      return "run a command";
    case "WebFetch":
      return "fetch a web page";
    case "WebSearch":
      return "search the web";
    default:
      return `use ${tool}`;
  }
}

function shortenPath(path: string | null, workspace: string | null): string | null {
  if (!path) return null;
  if (workspace) {
    const root = workspace.replace(/\/+$/, "");
    if (path === root) return ".";
    if (path.startsWith(`${root}/`)) return path.slice(root.length + 1);
  }
  return path;
}

function str(input: Record<string, unknown> | null, key: string): string | null {
  const v = input?.[key];
  return typeof v === "string" ? v : null;
}

const PREVIEW_LINES = 40;

function clip(text: string): { text: string; more: number } {
  const lines = text.replace(/\n$/, "").split("\n");
  if (lines.length <= PREVIEW_LINES) return { text: lines.join("\n"), more: 0 };
  return { text: lines.slice(0, PREVIEW_LINES).join("\n"), more: lines.length - PREVIEW_LINES };
}

/** The concrete change: new file content, an old → new edit, or the command line */
const IS_MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
const ALLOW_KEY_LABEL = IS_MAC ? "⌘Enter" : "Ctrl+Enter";

/** True while the person is typing somewhere; the card must not take focus from them. */
function isTypingTarget(el: Element | null): boolean {
  if (!(el instanceof HTMLElement)) return false;
  return el.isContentEditable || el.tagName === "TEXTAREA" || (el.tagName === "INPUT" && (el as HTMLInputElement).type !== "button");
}

function Preview({ prompt }: { prompt: PermissionPrompt }) {
  const input = prompt.input;
  const body = useMemo(() => {
    if (!input) return null;
    const command = str(input, "command");
    if (command) return { kind: "command" as const, command };
    const oldStr = str(input, "old_string");
    const newStr = str(input, "new_string");
    if (oldStr !== null && newStr !== null) {
      return { kind: "edit" as const, edits: [{ old: oldStr, new: newStr }] };
    }
    const edits = input.edits;
    if (Array.isArray(edits)) {
      return {
        kind: "edit" as const,
        edits: edits
          .map((e) => e as Record<string, unknown>)
          .map((e) => ({ old: str(e, "old_string") ?? "", new: str(e, "new_string") ?? "" })),
      };
    }
    const content = str(input, "content");
    if (content !== null) return { kind: "content" as const, content };
    const url = str(input, "url") ?? str(input, "query");
    if (url) return { kind: "command" as const, command: url };
    return null;
  }, [input]);

  if (!body) return null;

  if (body.kind === "command") {
    return <pre className="perm-preview is-command">{body.command}</pre>;
  }
  if (body.kind === "content") {
    const { text, more } = clip(body.content);
    return (
      <pre className="perm-preview">
        {text.split("\n").map((line, i) => (
          <span key={i} className="perm-line is-add">
            {line || " "}
            {"\n"}
          </span>
        ))}
        {more > 0 && <span className="perm-more">… {more} more lines</span>}
      </pre>
    );
  }
  return (
    <pre className="perm-preview">
      {body.edits.map((edit, i) => (
        <span key={i}>
          {i > 0 && <span className="perm-sep">{"⋯\n"}</span>}
          {clip(edit.old).text.split("\n").map((line, j) => (
            <span key={`o${j}`} className="perm-line is-del">
              {line || " "}
              {"\n"}
            </span>
          ))}
          {clip(edit.new).text.split("\n").map((line, j) => (
            <span key={`n${j}`} className="perm-line is-add">
              {line || " "}
              {"\n"}
            </span>
          ))}
        </span>
      ))}
    </pre>
  );
}

/**
 * "Claude Code wants to edit a file" with Deny / Always allow / Allow, like the
 * permission prompts in other agent apps. Answered prompts collapse to one line.
 */
export function PermissionCard({
  prompt,
  workspace,
  onAnswer,
}: {
  prompt: PermissionPrompt;
  workspace: string | null;
  onAnswer: (answer: PermissionAnswer) => void;
}) {
  const cardRef = useRef<HTMLDivElement>(null);
  const isOpen = prompt.state === "pending" || prompt.state === "sending";

  // Focus goes to the card, never to Allow: a plain Enter (meant for the composer or the
  // guidance box) must not approve a command. If the person is typing, leave focus alone.
  useEffect(() => {
    if (!isOpen) return;
    if (isTypingTarget(document.activeElement)) return;
    cardRef.current?.focus({ preventScroll: true });
  }, []); // only when the card first appears

  const target = shortenPath(prompt.detail, workspace);
  // a command is shown in full in the preview; don't repeat it in the header
  const headerTarget = str(prompt.input, "command") ? null : target;
  const who = PROVIDER_LABEL[prompt.provider] ?? "The agent";

  if (prompt.state !== "pending" && prompt.state !== "sending") {
    const label =
      prompt.state === "allowed"
        ? "Allowed"
        : prompt.state === "always"
          ? "Always allowed"
          : prompt.state === "auto"
            ? "Auto-allowed"
            : prompt.state === "denied"
              ? "Denied"
              : "Not answered";
    return (
      <div className={`perm-resolved is-${prompt.state}`} title={prompt.error ?? undefined}>
        <Icon
          name={prompt.state === "denied" || prompt.state === "expired" ? "x" : "check"}
          size={12}
        />
        <span className="perm-resolved-label">{label}</span>
        <span className="perm-resolved-tool">{prompt.tool}</span>
        {target && <code>{target}</code>}
        {prompt.state === "auto" && <span className="perm-muted">auto-allowed</span>}
      </div>
    );
  }

  const sending = prompt.state === "sending";
  return (
    <div
      ref={cardRef}
      className="perm-card"
      role="alertdialog"
      tabIndex={-1}
      aria-labelledby={`perm-${prompt.id}-title`}
      onKeyDown={(e) => {
        if (sending) return;
        if (e.key === "Escape") {
          e.preventDefault();
          onAnswer("deny");
        } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
          e.preventDefault();
          onAnswer("allow");
        }
      }}
    >
      <div className="perm-head">
        <span className="perm-icon">
          <Icon name="shield" size={15} />
        </span>
        <div className="perm-title-wrap">
          <div className="perm-title" id={`perm-${prompt.id}-title`}>
            {who} wants to <strong>{describeTool(prompt.tool)}</strong>
          </div>
          {(headerTarget || prompt.description) && (
            <div className="perm-target">
              {headerTarget && <code>{headerTarget}</code>}
              {prompt.description && prompt.description !== headerTarget && (
                <span className="perm-muted">{prompt.description}</span>
              )}
            </div>
          )}
        </div>
      </div>

      <Preview prompt={prompt} />

      <div className="perm-actions">
        <span className="perm-hint">
          Waiting for you · {ALLOW_KEY_LABEL} to allow · Esc to deny
        </span>
        <button type="button" className="btn" disabled={sending} onClick={() => onAnswer("deny")}>
          Deny
        </button>
        {prompt.alwaysLabel && (
          <button
            type="button"
            className="btn"
            disabled={sending}
            onClick={() => onAnswer("always")}
            aria-describedby={prompt.alwaysScope ? `perm-${prompt.id}-scope` : undefined}
          >
            {prompt.alwaysLabel}
          </button>
        )}
        <button
          type="button"
          className="btn btn-primary"
          disabled={sending}
          aria-keyshortcuts={IS_MAC ? "Meta+Enter" : "Control+Enter"}
          onClick={() => onAnswer("allow")}
        >
          <Icon name="check" size={13} /> {sending ? "Sending…" : "Allow"}
        </button>
      </div>
      {prompt.alwaysLabel && prompt.alwaysScope && (
        <p className="perm-scope" id={`perm-${prompt.id}-scope`}>
          {prompt.alwaysScope} Undo in Settings → Permissions.
        </p>
      )}
    </div>
  );
}
