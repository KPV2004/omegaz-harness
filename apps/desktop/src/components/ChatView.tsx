import { useFloatingMenu } from "./useFloatingMenu";
import { PermissionCard } from "./PermissionCard";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from "react";
import {
  executeApprovedTool,
  formatIpcError,
  listWorkspaceFiles,
  openLocalFile,
  saveLearning,
} from "../ipc";
import { MarkdownRenderer } from "./MarkdownRenderer";
import { ModelPicker } from "./ModelPicker";
import { ProviderPicker } from "./ProviderPicker";
import { formatCostUsd, formatTokens } from "./UsagePanel";
import type {
  AgentStep,
  ApiProviderStatusDto,
  ChatTurn,
  DetectedCliProvider,
  LearningProposal,
  ModSummaryDto,
  PendingToolCallDto,
  ProfileSummaryDto,
  ToolOutputDto,
  PermissionAnswer,
  AttachmentDto,
} from "../types";
import { Icon } from "./Icon";
import { PatchContext, StreamingContext } from "./DiffBlock";
import { WorkspacePicker } from "./WorkspacePicker";
import {
  AttachmentButton,
  AttachmentChips,
  MAX_ATTACHMENTS,
  useAttachments,
} from "./Attachments";
import {
  ActivityLog,
  ThinkingIndicator,
  describeActivity,
  emptyAnswerNotice,
} from "./ThinkingIndicator";

interface ToolCallState {
  status: "running" | "approved" | "denied" | "error";
  output?: ToolOutputDto;
  error?: string;
}

interface EditableProposal {
  id: string;
  title: string;
  tagsText: string;
  content: string;
  saved: boolean;
  saving: boolean;
  savedPath?: string;
  error?: string;
  dismissed: boolean;
}

interface ComposerSuggestion {
  key: string;
  kind: "command" | "mod" | "file";
  label: string;
  detail: string;
  insertText: string;
  replaceStart: number;
  replaceEnd: number;
}

interface SlashCommandSpec {
  command: string;
  usage: string;
  description: string;
  insertText: string;
}

const SLASH_COMMANDS: SlashCommandSpec[] = [
  {
    command: "/research",
    usage: "/research <url|file> [question]",
    description: "Fetch URL or local file and summarize with citations",
    insertText: "/research ",
  },
  {
    command: "/sql",
    usage: "/sql <query>",
    description: "Check SQL query via read-only AST Guard (0 tokens)",
    insertText: "/sql ",
  },
  {
    command: "/search",
    usage: "/search <query>",
    description: "Search repository files for matching lines",
    insertText: "/search ",
  },
  {
    command: "/learn",
    usage: "/learn <title> | <content>",
    description: "Save a note directly to profile /learn memory",
    insertText: "/learn ",
  },
];

interface ChatViewProps {
  /** project folder for this profile's chats (null = none) */
  workspace: string | null;
  onChangeWorkspace: (path: string | null) => void;
  messages: ChatTurn[];
  isSending: boolean;
  error: string | null;
  activeProfile: ProfileSummaryDto | null;
  providers: DetectedCliProvider[];
  apiProviders: ApiProviderStatusDto[];
  mods: ModSummaryDto[];
  providerOverride: string | null;
  modelOverride: string | null;
  effortOverride: string | null;
  availableModels: string[];
  selectedMod: string | null;
  useRag: boolean;
  isTauri: boolean;
  autoSuggestOnNewChat: boolean;
  autoLearnOpen: boolean;
  autoLearnLoading: boolean;
  autoLearnError: string | null;
  autoLearnProposals: LearningProposal[];
  pendingResetAction: "new-chat" | "clear" | null;
  onToggleAutoSuggestOnNewChat: (next: boolean) => void;
  onTriggerAutoLearn: () => void;
  onCloseAutoLearn: () => void;
  onProceedReset: () => void;
  onSelectProvider: (providerId: string | null) => void;
  onSelectModel: (model: string | null) => void;
  onSelectEffort: (effort: string | null) => void;
  onToggleRag: (next: boolean) => void;
  onSend: (text: string, attachments: AttachmentDto[]) => void;
  onStop: () => void;
  onClear: () => void;
  onDismissError: () => void;
  onSwitchToCowork: () => void;
  onHandoffToCowork: () => void;
  onAnswerPermission: (turnId: string, promptId: string, answer: PermissionAnswer) => void;
}

interface StarterPrompt {
  label: string;
  hint: string;
  prompt: string;
}

const STARTER_PROMPTS: StarterPrompt[] = [
  {
    label: "Explain Rust ownership",
    hint: "Borrow checker & lifetimes",
    prompt:
      "Explain Rust ownership, borrowing, and lifetimes with a concise practical example.",
  },
  {
    label: "Audit SQL query safety",
    hint: "Check for unsafe writes",
    prompt:
      "Audit this SQL query for safety, read-only compliance, and potential injection risks:\n\n",
  },
  {
    label: "Search this repository",
    hint: "Trace architecture & files",
    prompt:
      "Help me map out the key modules and entry points in this repository.",
  },
  {
    label: "Summarize a doc with citations",
    hint: "Use profile /learn RAG",
    prompt:
      "Summarize the key decisions from my profile knowledge notes with source citations.",
  },
];

function suggestLearningTitle(content: string): string {
  const firstLine = content
    .split("\n")
    .map((l) => l.replace(/^#+\s*/, "").trim())
    .find((l) => l.length > 0);
  if (!firstLine) return "Session learning";
  return firstLine.length > 64 ? `${firstLine.slice(0, 61)}…` : firstLine;
}

/** "840ms", "3.2s", "2m 05s": a step that ran for minutes should not read as 125000ms. */
function formatStepDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  const totalSeconds = Math.round(ms / 1000);
  const m = Math.floor(totalSeconds / 60);
  const s = totalSeconds % 60;
  return `${m}m ${s.toString().padStart(2, "0")}s`;
}

function getTimelineStatusClass(step: AgentStep): string {
  const status = step.status.toLowerCase();
  if (status === "ok" || (status === "" && step.success)) return "is-ok";
  // "repeated": blocked by the agent loop guard (same tool + input too many times)
  if (status === "denied" || status === "unknown" || status === "repeated") return "is-denied";
  return "is-error";
}

function getDiffLineClass(line: string): string {
  if (
    line.startsWith("+++") ||
    line.startsWith("---") ||
    line.startsWith("diff --git") ||
    line.startsWith("index ")
  ) {
    return "diff-line is-meta";
  }
  if (line.startsWith("@@")) return "diff-line is-hunk";
  if (line.startsWith("+")) return "diff-line is-add";
  if (line.startsWith("-")) return "diff-line is-del";
  return "diff-line";
}

function isHttpUrl(value: string): boolean {
  return /^https?:\/\//i.test(value.trim());
}

function formatCitationSource(source: string): string {
  if (isHttpUrl(source)) {
    try {
      const parsed = new URL(source);
      const path = parsed.pathname === "/" ? "" : parsed.pathname;
      const short = `${parsed.hostname}${path}`;
      return short.length > 42 ? `${short.slice(0, 39)}…` : short;
    } catch {
      return source.length > 42 ? `${source.slice(0, 39)}…` : source;
    }
  }
  const normalized = source.replace(/\\/g, "/");
  const parts = normalized.split("/").filter(Boolean);
  if (parts.length <= 2) return normalized;
  return `${parts[parts.length - 2]}/${parts[parts.length - 1]}`;
}

function getRagModeClass(mode: string): string {
  const normalized = mode.toLowerCase();
  if (normalized === "hybrid") return "is-hybrid";
  if (normalized === "vector") return "is-vector";
  if (normalized === "bm25") return "is-bm25";
  return "is-muted";
}

export function ChatView({
  workspace,
  onChangeWorkspace,
  messages,
  isSending,
  error,
  activeProfile,
  providers,
  apiProviders,
  mods,
  providerOverride,
  modelOverride,
  effortOverride,
  availableModels,
  selectedMod,
  useRag,
  isTauri,
  autoSuggestOnNewChat,
  autoLearnOpen,
  autoLearnLoading,
  autoLearnError,
  autoLearnProposals,
  pendingResetAction,
  onToggleAutoSuggestOnNewChat,
  onTriggerAutoLearn,
  onCloseAutoLearn,
  onProceedReset,
  onSelectProvider,
  onSelectModel,
  onSelectEffort,
  onToggleRag,
  onSend,
  onStop,
  onClear,
  onDismissError,
  onSwitchToCowork,
  onHandoffToCowork,
  onAnswerPermission,
}: ChatViewProps) {
  const [draft, setDraft] = useState("");
  const [cursorPos, setCursorPos] = useState(0);
  const [copiedTurnId, setCopiedTurnId] = useState<string | null>(null);
  const messagesRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const attachmentState = useAttachments(activeProfile?.name ?? null, isTauri);

  // Inline /learn save state
  const [savingTurnId, setSavingTurnId] = useState<string | null>(null);
  const [learnTitle, setLearnTitle] = useState("");
  const [learnTags, setLearnTags] = useState("");
  const [isSavingLearn, setIsSavingLearn] = useState(false);
  const [learnError, setLearnError] = useState<string | null>(null);
  const [savedToast, setSavedToast] = useState<string | null>(null);
  const [fileOpenError, setFileOpenError] = useState<string | null>(null);

  // Auto-Learn editable proposal state
  const [proposalDrafts, setProposalDrafts] = useState<EditableProposal[]>([]);

  // Composer autocomplete popover state
  const [workspaceFiles, setWorkspaceFiles] = useState<string[]>([]);
  const [isLoadingFiles, setIsLoadingFiles] = useState(false);
  const [selectedSuggestionIdx, setSelectedSuggestionIdx] = useState(0);
  const [dismissedPopoverDraft, setDismissedPopoverDraft] = useState<
    string | null
  >(null);

  // Interactive tool approval state keyed by turn.id
  const [toolCallStates, setToolCallStates] = useState<
    Record<string, ToolCallState>
  >({});

  useEffect(() => {
    setProposalDrafts(
      autoLearnProposals.map((p, idx) => ({
        id: `proposal-${idx}-${p.title.slice(0, 16)}`,
        title: p.title,
        tagsText: (p.tags ?? []).join(", "),
        content: p.content,
        saved: false,
        saving: false,
        dismissed: false,
      }))
    );
  }, [autoLearnProposals]);

  useEffect(() => {
    if (!fileOpenError) return;
    const timer = window.setTimeout(() => setFileOpenError(null), 5000);
    return () => window.clearTimeout(timer);
  }, [fileOpenError]);

  // Auto-resize composer textarea cleanly without manual resize handle
  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 200)}px`;
  }, [draft]);

  const lastMessage = messages[messages.length - 1];
  const lastStreamingLen = lastMessage?.isStreaming
    ? lastMessage.content.length +
      (lastMessage.steps?.length ?? 0) +
      (lastMessage.actions?.length ?? 0)
    : 0;

  // Scroll only the message list. scrollIntoView() also scrolls every ancestor that can
  // scroll, including the overflow-hidden app shell, which shoved the whole UI upward.
  useEffect(() => {
    const list = messagesRef.current;
    if (!list) return;
    list.scrollTo({ top: list.scrollHeight, behavior: "smooth" });
  }, [messages.length, isSending, lastStreamingLen]);

  useEffect(() => {
    if (!savedToast) return;
    const timer = window.setTimeout(() => setSavedToast(null), 5000);
    return () => window.clearTimeout(timer);
  }, [savedToast]);

  useEffect(() => {
    if (!copiedTurnId) return;
    const timer = window.setTimeout(() => setCopiedTurnId(null), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedTurnId]);

  const effectiveProvider =
    providerOverride ?? activeProfile?.provider ?? "agy-cli";

  // "agy-cli" → "Antigravity CLI" for the thinking indicator
  const providerNames = useMemo(() => {
    const map = new Map<string, string>();
    for (const p of providers) map.set(p.id, p.display_name);
    for (const a of apiProviders) map.set(a.id, a.label);
    return map;
  }, [providers, apiProviders]);
  const providerName = (id: string) => providerNames.get(id) ?? id;
  const moreMenu = useFloatingMenu({ minWidth: 260, maxHeight: 240 });

  // start time for the indicator shown before the assistant turn exists
  const [sendStartedAt, setSendStartedAt] = useState(() => Date.now());
  useEffect(() => {
    if (isSending) setSendStartedAt(Date.now());
  }, [isSending]);
  const effectiveModel =
    modelOverride ??
    (providerOverride
      ? availableModels[0] ?? "auto"
      : activeProfile?.model ?? "auto");

  const handleCopy = async (turnId: string, content: string) => {
    try {
      await navigator.clipboard.writeText(content);
      setCopiedTurnId(turnId);
    } catch {
      // Fallback for restricted clipboard contexts
      const el = document.createElement("textarea");
      el.value = content;
      el.style.position = "fixed";
      el.style.opacity = "0";
      document.body.appendChild(el);
      el.select();
      document.execCommand("copy");
      document.body.removeChild(el);
      setCopiedTurnId(turnId);
    }
  };

  const handleStarterClick = (promptText: string) => {
    setDraft(promptText);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(promptText.length, promptText.length);
      }
    });
  };

  const handleApproveTool = async (
    turnId: string,
    tc: PendingToolCallDto
  ) => {
    if (!isTauri) return;
    setToolCallStates((prev) => ({
      ...prev,
      [turnId]: { status: "running" },
    }));
    try {
      const output = await executeApprovedTool(
        tc.mod_name,
        tc.tool_name,
        tc.input
      );
      setToolCallStates((prev) => ({
        ...prev,
        [turnId]: { status: "approved", output },
      }));
    } catch (err) {
      setToolCallStates((prev) => ({
        ...prev,
        [turnId]: { status: "error", error: formatIpcError(err) },
      }));
    }
  };

  const handleDenyTool = (turnId: string) => {
    setToolCallStates((prev) => ({
      ...prev,
      [turnId]: { status: "denied" },
    }));
  };

  const handleOpenSource = (source: string) => {
    const trimmed = source.trim();
    if (!trimmed) return;
    if (isHttpUrl(trimmed)) {
      window.open(trimmed, "_blank", "noopener,noreferrer");
      return;
    }
    if (!isTauri) return;
    void openLocalFile(trimmed).catch((err) => {
      setFileOpenError(`Could not open ${trimmed}: ${formatIpcError(err)}`);
    });
  };

  const handleUpdateProposal = (
    id: string,
    patch: Partial<Pick<EditableProposal, "title" | "tagsText" | "content">>
  ) => {
    setProposalDrafts((prev) =>
      prev.map((p) => (p.id === id ? { ...p, ...patch, error: undefined } : p))
    );
  };

  const handleDismissProposal = (id: string) => {
    setProposalDrafts((prev) =>
      prev.map((p) => (p.id === id ? { ...p, dismissed: true } : p))
    );
  };

  const handleSaveProposal = async (proposal: EditableProposal) => {
    if (!isTauri || proposal.saving || proposal.saved) return;
    const title = proposal.title.trim();
    const content = proposal.content.trim();
    if (!title || !content) return;

    const tags = proposal.tagsText
      .split(",")
      .map((t) => t.trim())
      .filter((t) => t.length > 0);

    setProposalDrafts((prev) =>
      prev.map((p) =>
        p.id === proposal.id ? { ...p, saving: true, error: undefined } : p
      )
    );

    try {
      const savedPath = await saveLearning({
        profile: activeProfile?.name ?? "",
        title,
        content,
        tags,
      });
      setProposalDrafts((prev) =>
        prev.map((p) =>
          p.id === proposal.id
            ? { ...p, saving: false, saved: true, savedPath }
            : p
        )
      );
      setSavedToast(savedPath);
    } catch (err) {
      setProposalDrafts((prev) =>
        prev.map((p) =>
          p.id === proposal.id
            ? { ...p, saving: false, error: formatIpcError(err) }
            : p
        )
      );
    }
  };

  // Detect active slash command or @mention trigger at cursor
  const activeTrigger = useMemo(() => {
    if (dismissedPopoverDraft === draft) return null;
    const safePos = Math.min(cursorPos, draft.length);
    const beforeCursor = draft.slice(0, safePos);

    if (
      beforeCursor.startsWith("/") &&
      !beforeCursor.includes(" ") &&
      !beforeCursor.includes("\n")
    ) {
      return {
        kind: "slash" as const,
        query: beforeCursor.slice(1).toLowerCase(),
        replaceStart: 0,
        replaceEnd: safePos,
      };
    }

    const mentionMatch = /(?:^|\s)@([^\s]*)$/.exec(beforeCursor);
    if (mentionMatch) {
      const token = mentionMatch[1];
      const replaceStart = safePos - token.length - 1;
      return {
        kind: "mention" as const,
        query: token,
        replaceStart,
        replaceEnd: safePos,
      };
    }

    return null;
  }, [cursorPos, dismissedPopoverDraft, draft]);

  useEffect(() => {
    if (
      !isTauri ||
      !activeTrigger ||
      activeTrigger.kind !== "mention" ||
      activeTrigger.query.toLowerCase().startsWith("mod:")
    ) {
      setWorkspaceFiles([]);
      setIsLoadingFiles(false);
      return;
    }

    let cancelled = false;
    const query = activeTrigger.query;
    setIsLoadingFiles(true);
    const timer = window.setTimeout(() => {
      void listWorkspaceFiles(query, 12, workspace)
        .then((files) => {
          if (!cancelled) {
            setWorkspaceFiles(files);
          }
        })
        .catch(() => {
          if (!cancelled) {
            setWorkspaceFiles([]);
          }
        })
        .finally(() => {
          if (!cancelled) {
            setIsLoadingFiles(false);
          }
        });
    }, 110);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [activeTrigger, isTauri, workspace]);

  const suggestions = useMemo<ComposerSuggestion[]>(() => {
    if (!activeTrigger) return [];

    if (activeTrigger.kind === "slash") {
      const q = activeTrigger.query;
      return SLASH_COMMANDS.filter(
        (cmd) =>
          q.length === 0 ||
          cmd.command.slice(1).startsWith(q) ||
          cmd.usage.toLowerCase().includes(q)
      ).map((cmd) => ({
        key: `cmd-${cmd.command}`,
        kind: "command",
        label: cmd.usage,
        detail: cmd.description,
        insertText: cmd.insertText,
        replaceStart: activeTrigger.replaceStart,
        replaceEnd: activeTrigger.replaceEnd,
      }));
    }

    const tokenLower = activeTrigger.query.toLowerCase();
    const items: ComposerSuggestion[] = [];

    const modQuery = tokenLower.startsWith("mod:")
      ? tokenLower.slice(4)
      : tokenLower;
    const includeMods =
      tokenLower.length === 0 ||
      "mod:".startsWith(tokenLower) ||
      tokenLower.startsWith("mod:") ||
      mods.some((m) => m.name.toLowerCase().includes(tokenLower));

    if (includeMods) {
      for (const mod of mods) {
        const nameLower = mod.name.toLowerCase();
        const descLower = (mod.description ?? "").toLowerCase();
        if (
          tokenLower.length === 0 ||
          "mod:".startsWith(tokenLower) ||
          nameLower.includes(modQuery) ||
          descLower.includes(modQuery)
        ) {
          items.push({
            key: `mod-${mod.name}`,
            kind: "mod",
            label: `@mod:${mod.name}`,
            detail: mod.description || `Override mod for this turn`,
            insertText: `@mod:${mod.name} `,
            replaceStart: activeTrigger.replaceStart,
            replaceEnd: activeTrigger.replaceEnd,
          });
        }
      }
    }

    if (!tokenLower.startsWith("mod:")) {
      for (const filePath of workspaceFiles) {
        items.push({
          key: `file-${filePath}`,
          kind: "file",
          label: `@${filePath}`,
          detail: "Attach workspace file context",
          insertText: `@${filePath} `,
          replaceStart: activeTrigger.replaceStart,
          replaceEnd: activeTrigger.replaceEnd,
        });
      }
    }

    return items;
  }, [activeTrigger, mods, workspaceFiles]);

  useEffect(() => {
    setSelectedSuggestionIdx(0);
  }, [activeTrigger?.kind, activeTrigger?.query]);

  const showPopover =
    Boolean(activeTrigger) &&
    (suggestions.length > 0 ||
      (activeTrigger?.kind === "mention" && isLoadingFiles));

  const applySuggestion = (item: ComposerSuggestion) => {
    const nextDraft =
      draft.slice(0, item.replaceStart) +
      item.insertText +
      draft.slice(item.replaceEnd);
    const nextCursor = item.replaceStart + item.insertText.length;
    setDraft(nextDraft);
    setCursorPos(nextCursor);
    setDismissedPopoverDraft(null);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        el.focus();
        el.setSelectionRange(nextCursor, nextCursor);
      }
    });
  };

  const handleSubmit = () => {
    const trimmed = draft.trim();
    const attachments = attachmentState.attachments;
    if ((!trimmed && attachments.length === 0) || isSending || !isTauri) return;
    setDraft("");
    setCursorPos(0);
    setDismissedPopoverDraft(null);
    onSend(trimmed, attachments);
    attachmentState.clearAttachments();
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (showPopover && suggestions.length > 0) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSelectedSuggestionIdx((prev) => (prev + 1) % suggestions.length);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setSelectedSuggestionIdx(
          (prev) => (prev - 1 + suggestions.length) % suggestions.length
        );
        return;
      }
      if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
        e.preventDefault();
        const chosen =
          suggestions[Math.min(selectedSuggestionIdx, suggestions.length - 1)];
        if (chosen) {
          applySuggestion(chosen);
        }
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setDismissedPopoverDraft(draft);
        return;
      }
    }

    // Esc interrupts a running turn, like the Stop button. An open suggestion popover
    // takes Esc first (above), so one press never both closes the popover and stops.
    if (e.key === "Escape" && isSending && isTauri) {
      e.preventDefault();
      onStop();
      return;
    }

    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      handleSubmit();
    }
  };

  const openSaveForm = (turn: ChatTurn) => {
    if (savingTurnId === turn.id) {
      setSavingTurnId(null);
      setLearnError(null);
      return;
    }
    setSavingTurnId(turn.id);
    setLearnTitle(suggestLearningTitle(turn.content));
    setLearnTags(selectedMod ? selectedMod : "");
    setLearnError(null);
  };

  const handleSaveLearn = async (e: FormEvent, turn: ChatTurn) => {
    e.preventDefault();
    if (!isTauri || isSavingLearn) return;
    const title = learnTitle.trim();
    if (!title) return;

    const tags = learnTags
      .split(",")
      .map((t) => t.trim())
      .filter((t) => t.length > 0);

    setIsSavingLearn(true);
    setLearnError(null);
    try {
      const savedPath = await saveLearning({
        profile: activeProfile?.name ?? "",
        title,
        content: turn.content,
        tags,
      });
      setSavingTurnId(null);
      setSavedToast(savedPath);
    } catch (err) {
      setLearnError(formatIpcError(err));
    } finally {
      setIsSavingLearn(false);
    }
  };

  return (
    <div className="chat-view">
      <header className="chat-header">
        <div className="chat-header-context">
          <div className="mode-switcher" role="tablist" aria-label="Workspace mode">
            <button
              type="button"
              role="tab"
              aria-selected={true}
              className="mode-switcher-btn is-active"
            >
              Chat
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={false}
              className="mode-switcher-btn"
              onClick={onSwitchToCowork}
            >
              Cowork
            </button>
          </div>
          {selectedMod && (
            <span
              className="pill is-accent chat-header-mod"
              title={`Attached Mod: ${selectedMod}`}
            >
              {selectedMod}
            </span>
          )}
        </div>

        <div className="chat-header-actions">
          {messages.length > 0 && (
            <button
              type="button"
              className="chat-header-btn"
              onClick={onHandoffToCowork}
              disabled={isSending}
              title="Turn this conversation into a Cowork task"
            >
              <Icon name="arrow-right" size={13} />
              <span>Hand off to Cowork</span>
            </button>
          )}
          <div ref={moreMenu.containerRef}>
            <button
              type="button"
              ref={moreMenu.triggerRef}
              className={`chat-header-btn is-icon ${moreMenu.open ? "is-open" : ""}`}
              onClick={() => moreMenu.setOpen((o) => !o)}
              aria-haspopup="menu"
              aria-expanded={moreMenu.open}
              aria-label="More chat actions"
              title="More"
            >
              <span className="chat-more-dots" aria-hidden="true">
                <span />
                <span />
                <span />
              </span>
            </button>
            {moreMenu.renderMenu(
              <div
                ref={moreMenu.menuRef}
                className="sc-menu chat-more-menu"
                style={moreMenu.menuStyle ?? undefined}
                role="menu"
              >
                <button
                  type="button"
                  role="menuitem"
                  className="sc-menu-item"
                  onClick={() => {
                    moreMenu.setOpen(false);
                    onTriggerAutoLearn();
                  }}
                  disabled={messages.length < 2 || !isTauri || isSending || autoLearnLoading}
                >
                  <Icon name="sparkles" size={14} />
                  <span className="sc-menu-item-label">
                    {autoLearnLoading ? "Finding learnings…" : "Find learnings in this chat"}
                  </span>
                </button>
                <button
                  type="button"
                  role="menuitemcheckbox"
                  aria-checked={autoSuggestOnNewChat}
                  className="sc-menu-item"
                  onClick={() => onToggleAutoSuggestOnNewChat(!autoSuggestOnNewChat)}
                >
                  <Icon name="book" size={14} />
                  <span className="sc-menu-item-label">Suggest learnings before a new chat</span>
                  {autoSuggestOnNewChat && <Icon name="check" size={13} />}
                </button>
                <div className="sc-menu-group">
                  <button
                    type="button"
                    role="menuitem"
                    className="sc-menu-item is-danger"
                    onClick={() => {
                      moreMenu.setOpen(false);
                      onClear();
                    }}
                    disabled={messages.length === 0 || isSending}
                  >
                    <Icon name="trash" size={14} />
                    <span className="sc-menu-item-label">Clear conversation</span>
                  </button>
                </div>
              </div>
            )}
          </div>
        </div>
      </header>

      {(savedToast || error || fileOpenError || autoLearnOpen) && (
        <div className="chat-banners">
          {autoLearnOpen && (
            <section
              className="auto-learn-panel"
              role="region"
              aria-label="Memory Proposals"
            >
              <div className="auto-learn-header">
                <div className="auto-learn-title-row">
                  <span className="auto-learn-title">
                    <Icon name="sparkles" size={13} /> Memory Proposals
                  </span>
                  {!autoLearnLoading && (
                    <span className="pill is-muted">
                      {
                        proposalDrafts.filter((p) => !p.dismissed).length
                      }{" "}
                      {proposalDrafts.filter((p) => !p.dismissed).length === 1
                        ? "proposal"
                        : "proposals"}
                    </span>
                  )}
                </div>
                <div className="auto-learn-header-actions">
                  {pendingResetAction && (
                    <button
                      type="button"
                      className="btn btn-primary"
                      onClick={onProceedReset}
                      disabled={autoLearnLoading}
                    >
                      {pendingResetAction === "new-chat"
                        ? "Continue to New Chat"
                        : "Clear Chat Now"}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn"
                    onClick={onCloseAutoLearn}
                  >
                    Close
                  </button>
                </div>
              </div>

              {autoLearnLoading ? (
                <div className="auto-learn-status">
                  <span className="chat-thinking-dots" aria-hidden="true">
                    <span />
                    <span />
                    <span />
                  </span>
                  <span>
                    Scanning conversation for reusable /learn notes (nothing is
                    saved until you confirm)…
                  </span>
                </div>
              ) : autoLearnError ? (
                <div className="inline-alert is-error" role="alert">
                  <span>{autoLearnError}</span>
                </div>
              ) : proposalDrafts.filter((p) => !p.dismissed).length === 0 ? (
                <div className="auto-learn-empty">
                  No pending memory proposals.{" "}
                  {pendingResetAction
                    ? "You can proceed whenever you're ready."
                    : "Click Close to return to the chat."}
                </div>
              ) : (
                <div className="auto-learn-list">
                  {proposalDrafts
                    .filter((p) => !p.dismissed)
                    .map((proposal) => (
                      <div
                        key={proposal.id}
                        className={`auto-learn-card ${
                          proposal.saved ? "is-saved" : ""
                        }`}
                      >
                        <div className="auto-learn-fields">
                          <input
                            type="text"
                            className="workbench-input"
                            value={proposal.title}
                            onChange={(e) =>
                              handleUpdateProposal(proposal.id, {
                                title: e.target.value,
                              })
                            }
                            placeholder="Proposal title"
                            disabled={proposal.saved || proposal.saving}
                          />
                          <input
                            type="text"
                            className="workbench-input learn-tags-input"
                            value={proposal.tagsText}
                            onChange={(e) =>
                              handleUpdateProposal(proposal.id, {
                                tagsText: e.target.value,
                              })
                            }
                            placeholder="Tags (comma-separated)"
                            disabled={proposal.saved || proposal.saving}
                          />
                        </div>
                        <textarea
                          className="workbench-textarea auto-learn-content"
                          rows={3}
                          value={proposal.content}
                          onChange={(e) =>
                            handleUpdateProposal(proposal.id, {
                              content: e.target.value,
                            })
                          }
                          placeholder="Learning content"
                          disabled={proposal.saved || proposal.saving}
                        />
                        <div className="auto-learn-card-footer">
                          <div className="auto-learn-card-meta">
                            {proposal.error ? (
                              <span className="learn-error-text">
                                {proposal.error}
                              </span>
                            ) : proposal.saved ? (
                              <span className="auto-learn-saved-badge">
                                <Icon name="check" size={12} /> Saved to /learn
                                {proposal.savedPath
                                  ? ` (${formatCitationSource(
                                      proposal.savedPath
                                    )})`
                                  : ""}
                              </span>
                            ) : (
                              <span className="composer-hint">
                                Profile:{" "}
                                <code>{activeProfile?.name ?? "default"}</code>
                              </span>
                            )}
                          </div>
                          <div className="workbench-btn-group">
                            <button
                              type="button"
                              className="btn"
                              onClick={() => handleDismissProposal(proposal.id)}
                              disabled={proposal.saving}
                            >
                              Dismiss
                            </button>
                            <button
                              type="button"
                              className="btn btn-primary"
                              onClick={() => void handleSaveProposal(proposal)}
                              disabled={
                                !isTauri ||
                                proposal.saved ||
                                proposal.saving ||
                                proposal.title.trim().length === 0 ||
                                proposal.content.trim().length === 0
                              }
                            >
                              {proposal.saved
                                ? "Saved"
                                : proposal.saving
                                ? "Saving…"
                                : "Save to /learn"}
                            </button>
                          </div>
                        </div>
                      </div>
                    ))}
                </div>
              )}
            </section>
          )}

          {savedToast && (
            <div className="banner is-success chat-banner" role="status">
              <div className="banner-text">
                <span className="banner-title">Saved to /learn</span>
                <span className="banner-sub">
                  <code>{savedToast}</code>
                </span>
              </div>
              <button
                type="button"
                className="btn"
                onClick={() => setSavedToast(null)}
              >
                Dismiss
              </button>
            </div>
          )}

          {fileOpenError && (
            <div className="banner is-error chat-banner" role="alert">
              <div className="banner-text">
                <span className="banner-title">Unable to open source</span>
                <span className="banner-sub">{fileOpenError}</span>
              </div>
              <button
                type="button"
                className="btn"
                onClick={() => setFileOpenError(null)}
              >
                Dismiss
              </button>
            </div>
          )}

          {error && (
            <div className="banner is-error chat-banner" role="alert">
              <div className="banner-text">
                <span className="banner-title">Request failed</span>
                <span className="banner-sub">{error}</span>
              </div>
              <button type="button" className="btn" onClick={onDismissError}>
                Dismiss
              </button>
            </div>
          )}
        </div>
      )}

      <PatchContext.Provider value={{ workspace, isTauri }}>
      <div className="chat-messages" ref={messagesRef}>
        {messages.length === 0 && !isSending ? (
          <div className="chat-empty">
            <div className="chat-empty-mark" aria-hidden="true">
              Ωz
            </div>
            <h2 className="chat-empty-title">How can I help today?</h2>
            <p className="chat-empty-desc">
              Local-first workspace with profile knowledge, mods, and transparent
              turn metrics.
            </p>
            <div className="chat-starter-grid" role="list">
              {STARTER_PROMPTS.map((item) => (
                <button
                  key={item.label}
                  type="button"
                  className="chat-starter-chip"
                  onClick={() => handleStarterClick(item.prompt)}
                >
                  <span className="chat-starter-label">{item.label}</span>
                  <span className="chat-starter-hint">{item.hint}</span>
                </button>
              ))}
            </div>
          </div>
        ) : (
          <div className="chat-thread">
            {messages.map((turn) => {
              if (turn.role === "user") {
                return (
                  <article key={turn.id} className="chat-turn is-user">
                    <div className="chat-user-col">
                      <div className="chat-bubble-user">{turn.content}</div>
                      <AttachmentChips attachments={turn.attachments ?? []} compact />
                      {turn.redactions && turn.redactions > 0 ? (
                        <div
                          className="privacy-redaction-pill"
                          role="status"
                          title="Sensitive secrets were automatically redacted locally before sending to the provider"
                        >
                          <Icon name="shield" size={13} />
                          <span>
                            {turn.redactions}{" "}
                            {turn.redactions === 1 ? "secret" : "secrets"}{" "}
                            redacted before sending
                          </span>
                        </div>
                      ) : null}
                    </div>
                  </article>
                );
              }

              const isEditingLearn = savingTurnId === turn.id;
              const isCopied = copiedTurnId === turn.id;
              const toolsUsed = turn.tools_used ?? [];
              const ragHits = turn.rag_hits ?? [];
              const steps = turn.steps ?? [];
              const isTurnStreaming = Boolean(turn.isStreaming);
              const activity = describeActivity(turn, providerName);
              const totalTurnTokens = turn.metrics
                ? turn.metrics.prompt_tokens + turn.metrics.output_tokens
                : 0;

              return (
                <article
                  key={turn.id}
                  className={`chat-turn is-assistant ${
                    isTurnStreaming ? "is-streaming" : ""
                  }`}
                >
                  <div
                    className={`chat-avatar ${
                      isTurnStreaming ? "is-pulsing" : ""
                    }`}
                    aria-hidden="true"
                  >
                    Ωz
                  </div>

                  <div className="chat-assistant-col">
                    {steps.length > 0 && (
                      <div className="agent-timeline" aria-label="Agent steps">
                        {steps.map((step) => (
                          <details
                            key={`${turn.id}-step-${step.step_index}-${step.tool_name}`}
                            className="timeline-step"
                          >
                            <summary className="timeline-step-summary">
                              <span className="timeline-step-index">
                                #{step.step_index}
                              </span>
                              <span className="timeline-step-tool">
                                {step.tool_name}
                              </span>
                              <span
                                className={`timeline-status-badge ${getTimelineStatusClass(
                                  step
                                )}`}
                              >
                                {step.status}
                              </span>
                              <span className="timeline-step-duration">
                                {formatStepDuration(step.duration_ms)}
                              </span>
                            </summary>

                            <div className="timeline-step-body">
                              {step.command && (
                                <div className="timeline-step-section">
                                  <span className="message-meta-label">
                                    Command
                                  </span>
                                  <code className="tool-command-code">
                                    {step.command}
                                  </code>
                                </div>
                              )}
                              {step.input && step.input.trim().length > 0 && (
                                <div className="timeline-step-section">
                                  <span className="message-meta-label">
                                    Input
                                  </span>
                                  <code className="tool-command-code">
                                    {step.input}
                                  </code>
                                </div>
                              )}
                              {step.stdout && step.stdout.length > 0 && (
                                <div className="timeline-step-section">
                                  <span className="message-meta-label">
                                    stdout
                                  </span>
                                  <pre className="tool-output-pre">
                                    {step.stdout}
                                  </pre>
                                </div>
                              )}
                              {step.stderr && step.stderr.length > 0 && (
                                <div className="timeline-step-section">
                                  <span className="message-meta-label">
                                    stderr
                                  </span>
                                  <pre className="tool-output-pre is-stderr">
                                    {step.stderr}
                                  </pre>
                                </div>
                              )}
                            </div>
                          </details>
                        ))}
                      </div>
                    )}

                    {(turn.actions?.length ?? 0) > 0 && (
                      <ActivityLog actions={turn.actions ?? []} live={isTurnStreaming} />
                    )}

                    {(turn.permissions?.length ?? 0) > 0 && (
                      <div className="perm-list">
                        {turn.permissions?.map((p) => (
                          <PermissionCard
                            key={p.id}
                            prompt={p}
                            workspace={workspace}
                            onAnswer={(answer) => onAnswerPermission(turn.id, p.id, answer)}
                          />
                        ))}
                      </div>
                    )}

                    {!isTurnStreaming &&
                      turn.content.trim().length === 0 &&
                      (() => {
                        const notice = emptyAnswerNotice(
                          turn.actions,
                          providerName(turn.provider ?? effectiveProvider),
                          ["claude-code", "agy-cli", "gemini-cli", "opencode"].includes(
                            turn.provider ?? effectiveProvider
                          )
                        );
                        return notice ? (
                          <div className="empty-answer-notice" role="alert">
                            <strong>{notice.title}</strong>
                            {notice.detail && <span className="empty-answer-detail">{notice.detail}</span>}
                            {notice.hint && <span className="empty-answer-hint">{notice.hint}</span>}
                          </div>
                        ) : null;
                      })()}

                    {turn.content.length > 0 && (
                      <div className="chat-prose">
                        <StreamingContext.Provider value={isTurnStreaming}>
                          <MarkdownRenderer
                            content={turn.content}
                            isStreaming={isTurnStreaming && !activity}
                          />
                        </StreamingContext.Provider>
                      </div>
                    )}

                    {activity && !turn.actions?.some((a) => a.state === "running") && (
                      <ThinkingIndicator
                        label={activity.label}
                        detail={activity.detail}
                        startedAt={turn.createdAt}
                        chips={[
                          { label: providerName(turn.provider ?? effectiveProvider) },
                          ...(useRag ? [{ label: "RAG", accent: true }] : []),
                        ]}
                      />
                    )}

                    {turn.pending_tool_call &&
                      (() => {
                        const tc = turn.pending_tool_call;
                        const tcState = toolCallStates[turn.id];
                        const isRunning = tcState?.status === "running";
                        const isDecided =
                          tcState?.status === "approved" ||
                          tcState?.status === "denied";

                        return (
                          <div
                            className="tool-approval-card"
                            role="region"
                            aria-label="Tool Approval"
                          >
                            <div className="tool-approval-header">
                              <div className="tool-approval-title-row">
                                <span className="tool-approval-label">
                                  Tool: <strong>{tc.tool_name}</strong>
                                </span>
                                <span className="pill is-muted">
                                  {tc.mod_name}
                                </span>
                                {tcState?.status === "approved" &&
                                  tcState.output && (
                                    <span
                                      className={`status-badge ${
                                        tcState.output.success
                                          ? "is-pass"
                                          : "is-blocked"
                                      }`}
                                    >
                                      {tcState.output.success
                                        ? "SUCCESS"
                                        : "FAILED"}
                                    </span>
                                  )}
                                {tcState?.status === "denied" && (
                                  <span className="pill is-muted">Denied</span>
                                )}
                              </div>
                              {tc.description && (
                                <p className="tool-approval-desc">
                                  {tc.description}
                                </p>
                              )}
                            </div>

                            <div className="tool-approval-command">
                              <span className="message-meta-label">
                                Command
                              </span>
                              <code className="tool-command-code">
                                {tc.command}
                              </code>
                            </div>

                            {tc.input && (
                              <div className="tool-approval-command">
                                <span className="message-meta-label">
                                  Input
                                </span>
                                <code className="tool-command-code">
                                  {tc.input}
                                </code>
                              </div>
                            )}

                            {tc.diff_preview &&
                              tc.diff_preview.trim().length > 0 && (
                                <div className="tool-approval-diff">
                                  <span className="message-meta-label">
                                    Diff Preview
                                  </span>
                                  <div
                                    className="diff-viewer"
                                    role="region"
                                    aria-label="Unified diff preview"
                                  >
                                    {tc.diff_preview
                                      .split("\n")
                                      .map((line, lineIdx) => (
                                        <div
                                          key={lineIdx}
                                          className={getDiffLineClass(line)}
                                        >
                                          {line.length > 0 ? line : " "}
                                        </div>
                                      ))}
                                  </div>
                                </div>
                              )}

                            {!isDecided && (
                              <div className="tool-approval-actions">
                                <button
                                  type="button"
                                  className="btn btn-primary"
                                  disabled={!isTauri || isRunning}
                                  onClick={() =>
                                    void handleApproveTool(turn.id, tc)
                                  }
                                >
                                  {isRunning ? "Running…" : "Approve & Run"}
                                </button>
                                <button
                                  type="button"
                                  className="btn"
                                  disabled={isRunning}
                                  onClick={() => handleDenyTool(turn.id)}
                                >
                                  Deny
                                </button>
                              </div>
                            )}

                            {tcState?.status === "error" && tcState.error && (
                              <div
                                className="inline-alert is-error"
                                role="alert"
                              >
                                <span>{tcState.error}</span>
                              </div>
                            )}

                            {tcState?.status === "approved" &&
                              tcState.output && (
                                <div className="tool-approval-output">
                                  {tcState.output.stdout && (
                                    <div className="tool-output-section">
                                      <span className="message-meta-label">
                                        stdout
                                      </span>
                                      <pre className="tool-output-pre">
                                        {tcState.output.stdout}
                                      </pre>
                                    </div>
                                  )}
                                  {tcState.output.stderr && (
                                    <div className="tool-output-section">
                                      <span className="message-meta-label">
                                        stderr
                                      </span>
                                      <pre className="tool-output-pre is-stderr">
                                        {tcState.output.stderr}
                                      </pre>
                                    </div>
                                  )}
                                  {!tcState.output.stdout &&
                                    !tcState.output.stderr && (
                                      <div className="composer-hint">
                                        (no output)
                                      </div>
                                    )}
                                </div>
                              )}
                          </div>
                        );
                      })()}

                    {turn.sqlCheckResult && (
                      <div
                        className={`sql-guard-card ${
                          turn.sqlCheckResult.allowed ? "is-pass" : "is-blocked"
                        }`}
                        role="region"
                        aria-label="SQL AST Guard result"
                      >
                        <div className="sql-guard-header">
                          <span
                            className={`status-badge ${
                              turn.sqlCheckResult.allowed
                                ? "is-pass"
                                : "is-blocked"
                            }`}
                          >
                            {turn.sqlCheckResult.allowed ? "PASS" : "BLOCKED"}
                          </span>
                          <span className="sql-guard-title">SQL AST Guard</span>
                          {turn.sqlCheckResult.statement_kinds.length > 0 && (
                            <div className="sql-guard-kinds">
                              {turn.sqlCheckResult.statement_kinds.map(
                                (kind, idx) => (
                                  <span
                                    key={`${kind}-${idx}`}
                                    className="pill is-muted"
                                  >
                                    {kind}
                                  </span>
                                )
                              )}
                            </div>
                          )}
                        </div>
                        <p className="sql-guard-message">
                          {turn.sqlCheckResult.message}
                        </p>
                      </div>
                    )}

                    {turn.searchMatches && turn.searchMatches.length > 0 && (
                      <div
                        className="repo-search-results"
                        role="region"
                        aria-label="Repository search matches"
                      >
                        {turn.searchMatches.map((m, idx) => (
                          <button
                            key={`${m.path}-${m.line_number}-${idx}`}
                            type="button"
                            className="repo-search-row"
                            onClick={() => handleOpenSource(m.path)}
                            title={`Open ${m.path}:${m.line_number}`}
                          >
                            <span className="repo-search-loc">
                              <span className="repo-search-path">{m.path}</span>
                              <span className="repo-search-line-num">
                                :{m.line_number}
                              </span>
                            </span>
                            <code className="repo-search-snippet">
                              {m.line.trim()}
                            </code>
                          </button>
                        ))}
                      </div>
                    )}

                    {toolsUsed.length > 0 && (
                      <div className="message-meta-row" aria-label="Tools used">
                        <span className="message-meta-label">Tools</span>
                        {toolsUsed.map((tool, idx) => (
                          <span
                            key={`${tool}-${idx}`}
                            className="pill is-accent"
                          >
                            {tool}
                          </span>
                        ))}
                      </div>
                    )}

                    {turn.citations && turn.citations.length > 0 && (
                      <div
                        className="citations-strip"
                        role="region"
                        aria-label="Citations"
                      >
                        <span className="message-meta-label">Sources</span>
                        <div className="citations-chips">
                          {turn.citations.map((chunk) => {
                            const displaySource = formatCitationSource(
                              chunk.source
                            );
                            const showLocation =
                              chunk.location &&
                              chunk.location.trim().length > 0 &&
                              chunk.location !== displaySource &&
                              chunk.location !== chunk.source;
                            return (
                              <button
                                key={`${turn.id}-cite-${chunk.id}`}
                                type="button"
                                className="citation-chip"
                                onClick={() => handleOpenSource(chunk.source)}
                                title={
                                  chunk.excerpt
                                    ? `${chunk.source}\n\n${chunk.excerpt}`
                                    : chunk.source
                                }
                              >
                                <span className="citation-chip-index">
                                  [{chunk.id}]
                                </span>
                                <span className="citation-chip-source">
                                  {displaySource}
                                </span>
                                {showLocation && (
                                  <span className="citation-chip-loc">
                                    ({chunk.location})
                                  </span>
                                )}
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    )}

                    {ragHits.length > 0 && (
                      <details className="rag-sources">
                        <summary className="rag-sources-summary">
                          <span>
                            Used {ragHits.length}{" "}
                            {ragHits.length === 1 ? "note" : "notes"} from your knowledge
                          </span>
                        </summary>
                        <div className="rag-sources-list">
                          {ragHits.map((hit, idx) => (
                            <div
                              key={`${hit.path}-${idx}`}
                              className="rag-source-item"
                            >
                              <div className="rag-hit-header">
                                <button
                                  type="button"
                                  className="rag-hit-title-btn"
                                  onClick={() => handleOpenSource(hit.path)}
                                  title={`Open ${hit.path}`}
                                >
                                  <span>{hit.title || "Untitled note"}</span>
                                  <svg
                                    width="11"
                                    height="11"
                                    viewBox="0 0 16 16"
                                    fill="none"
                                    stroke="currentColor"
                                    strokeWidth="1.5"
                                    strokeLinecap="round"
                                    strokeLinejoin="round"
                                    aria-hidden="true"
                                  >
                                    <path d="M6.5 3.5H3.5v9h9v-3" />
                                    <path d="M9.5 3.5h3v3" />
                                    <path d="M12.5 3.5 7 9" />
                                  </svg>
                                </button>
                                <div className="rag-hit-badges">
                                  {hit.source_mode && (
                                    <span
                                      className={`pill rag-mode-pill ${getRagModeClass(
                                        hit.source_mode
                                      )}`}
                                    >
                                      {hit.source_mode}
                                    </span>
                                  )}
                                  <span className="pill is-muted">
                                    {hit.score.toFixed(2)}
                                  </span>
                                </div>
                              </div>
                              <button
                                type="button"
                                className="rag-hit-path-btn"
                                onClick={() => handleOpenSource(hit.path)}
                                title={`Open ${hit.path}`}
                              >
                                {hit.path}
                              </button>
                              {hit.snippet && (
                                <p className="rag-hit-snippet">{hit.snippet}</p>
                              )}
                            </div>
                          ))}
                        </div>
                      </details>
                    )}

                    {!isTurnStreaming && (
                      <div className="chat-turn-footer">
                        <div className="chat-turn-actions">
                          <button
                            type="button"
                            className={`chat-action-btn ${
                              isCopied ? "is-copied" : ""
                            }`}
                            onClick={() =>
                              void handleCopy(turn.id, turn.content)
                            }
                            disabled={turn.content.length === 0}
                            title="Copy response to clipboard"
                          >
                            {isCopied ? (
                              <svg
                                width="13"
                                height="13"
                                viewBox="0 0 16 16"
                                fill="none"
                                stroke="currentColor"
                                strokeWidth="1.6"
                                strokeLinecap="round"
                                strokeLinejoin="round"
                                aria-hidden="true"
                              >
                                <path d="M3.2 8.5l3 3 6.6-6.8" />
                              </svg>
                            ) : (
                              <svg
                                width="13"
                                height="13"
                                viewBox="0 0 16 16"
                                fill="none"
                                stroke="currentColor"
                                strokeWidth="1.4"
                                strokeLinecap="round"
                                strokeLinejoin="round"
                                aria-hidden="true"
                              >
                                <rect
                                  x="5.5"
                                  y="5.5"
                                  width="8"
                                  height="8"
                                  rx="1.5"
                                />
                                <path d="M3.5 10.5H3a1.5 1.5 0 0 1-1.5-1.5V3A1.5 1.5 0 0 1 3 1.5h6A1.5 1.5 0 0 1 10.5 3v.5" />
                              </svg>
                            )}
                            <span>{isCopied ? "Copied" : "Copy"}</span>
                          </button>

                          <button
                            type="button"
                            className={`chat-action-btn ${
                              isEditingLearn ? "is-active" : ""
                            }`}
                            onClick={() => openSaveForm(turn)}
                            disabled={!isTauri || turn.content.length === 0}
                            title={
                              isTauri
                                ? "Save this reply into profile /learn knowledge"
                                : "Tauri runtime required to save learnings"
                            }
                          >
                            <svg
                              width="13"
                              height="13"
                              viewBox="0 0 16 16"
                              fill="none"
                              stroke="currentColor"
                              strokeWidth="1.4"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                              aria-hidden="true"
                            >
                              <path d="M4 2.25h8a1 1 0 0 1 1 1v10.5l-5-3-5 3V3.25a1 1 0 0 1 1-1Z" />
                            </svg>
                            <span>Save to /learn</span>
                          </button>
                        </div>

                        <div className="chat-turn-meta">
                          {turn.wasCancelled && (
                            <span className="chat-stopped-badge">Stopped</span>
                          )}

                          {(turn.provider || turn.metrics) && (
                            <span
                              className="chat-meta-text"
                              aria-label="Turn details"
                              title={
                                turn.metrics
                                  ? `${turn.provider ?? ""}${turn.model ? ` · ${turn.model}` : ""}\nPrompt ${formatTokens(turn.metrics.prompt_tokens)} · Output ${formatTokens(turn.metrics.output_tokens)} · Cached ${formatTokens(turn.metrics.cached_tokens)}\n${formatCostUsd(turn.metrics.estimated_cost_usd)}`
                                  : undefined
                              }
                            >
                              {[
                                turn.provider ? providerName(turn.provider) : null,
                                turn.metrics
                                  ? `${(turn.metrics.latency_ms / 1000).toFixed(1)}s`
                                  : null,
                                turn.metrics && totalTurnTokens > 0
                                  ? `${formatTokens(totalTurnTokens)} tok`
                                  : null,
                                turn.metrics && (turn.metrics.estimated_cost_usd ?? 0) > 0
                                  ? formatCostUsd(turn.metrics.estimated_cost_usd)
                                  : null,
                              ]
                                .filter(Boolean)
                                .join(" · ")}
                            </span>
                          )}
                          {turn.metrics && (
                            <>
                              {turn.metrics.redactions > 0 && (
                                <span
                                  className="metrics-redaction-badge"
                                  title="Sensitive values redacted before sending to the provider"
                                >
                                  <Icon name="lock" size={11} />{" "}
                                  {turn.metrics.redactions}{" "}
                                  {turn.metrics.redactions === 1
                                    ? "secret"
                                    : "secrets"}
                                </span>
                              )}
                            </>
                          )}
                        </div>
                      </div>
                    )}

                    {isEditingLearn && (
                      <form
                        className="learn-inline-form"
                        onSubmit={(e) => void handleSaveLearn(e, turn)}
                      >
                        <div className="learn-form-fields">
                          <input
                            type="text"
                            className="workbench-input"
                            value={learnTitle}
                            onChange={(e) => setLearnTitle(e.target.value)}
                            placeholder="Learning note title"
                            disabled={isSavingLearn}
                            required
                          />
                          <input
                            type="text"
                            className="workbench-input learn-tags-input"
                            value={learnTags}
                            onChange={(e) => setLearnTags(e.target.value)}
                            placeholder="Tags (comma-separated, optional)"
                            disabled={isSavingLearn}
                          />
                        </div>
                        <div className="learn-form-actions">
                          {learnError ? (
                            <span className="learn-error-text">
                              {learnError}
                            </span>
                          ) : (
                            <span className="composer-hint">
                              Saves to profile{" "}
                              <code>{activeProfile?.name ?? "default"}</code>
                            </span>
                          )}
                          <div className="workbench-btn-group">
                            <button
                              type="button"
                              className="btn"
                              onClick={() => {
                                setSavingTurnId(null);
                                setLearnError(null);
                              }}
                              disabled={isSavingLearn}
                            >
                              Cancel
                            </button>
                            <button
                              type="submit"
                              className="btn btn-primary"
                              disabled={
                                isSavingLearn || learnTitle.trim().length === 0
                              }
                            >
                              {isSavingLearn ? "Saving…" : "Save Note"}
                            </button>
                          </div>
                        </div>
                      </form>
                    )}
                  </div>
                </article>
              );
            })}

            {isSending && !messages.some((m) => m.isStreaming) && (
              <article className="chat-turn is-assistant is-thinking">
                <div className="chat-avatar is-pulsing" aria-hidden="true">
                  Ωz
                </div>
                <div className="chat-assistant-col">
                  <ThinkingIndicator
                    label={useRag ? "Searching your knowledge base" : "Preparing context"}
                    startedAt={sendStartedAt}
                    chips={[
                      { label: providerName(effectiveProvider) },
                      ...(useRag ? [{ label: "RAG", accent: true }] : []),
                    ]}
                  />
                </div>
              </article>
            )}
          </div>
        )}
      </div>
      </PatchContext.Provider>

      <div className="chat-composer">
        <div className="composer-anchor">
          {showPopover && (
            <div
              className="composer-popover"
              role="listbox"
              aria-label={
                activeTrigger?.kind === "slash"
                  ? "Slash commands"
                  : "Mentions and workspace files"
              }
            >
              <div className="composer-popover-header">
                <span>
                  {activeTrigger?.kind === "slash"
                    ? "Slash Commands"
                    : "Mods & Workspace Files"}
                </span>
                <span className="composer-popover-hint">
                  ↑↓ navigate · Tab/Enter insert · Esc close
                </span>
              </div>
              {suggestions.length === 0 && isLoadingFiles ? (
                <div className="composer-popover-empty">
                  Searching workspace files…
                </div>
              ) : (
                <div className="composer-popover-list">
                  {suggestions.map((item, idx) => {
                    const isSelected = idx === selectedSuggestionIdx;
                    return (
                      <button
                        key={item.key}
                        type="button"
                        role="option"
                        aria-selected={isSelected}
                        className={`composer-popover-item ${
                          isSelected ? "is-selected" : ""
                        }`}
                        onMouseEnter={() => setSelectedSuggestionIdx(idx)}
                        onMouseDown={(e) => {
                          e.preventDefault();
                          applySuggestion(item);
                        }}
                      >
                        <span
                          className={`composer-popover-badge is-${item.kind}`}
                        >
                          {item.kind === "command"
                            ? "/"
                            : item.kind === "mod"
                            ? "mod"
                            : "file"}
                        </span>
                        <span className="composer-popover-label">
                          {item.label}
                        </span>
                        <span className="composer-popover-detail">
                          {item.detail}
                        </span>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          <div className="composer-box">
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
              ref={textareaRef}
              className="composer-textarea"
              value={draft}
              onPaste={(e) => attachmentState.handlePaste(e)}
              onChange={(e) => {
                setDraft(e.target.value);
                setCursorPos(e.target.selectionStart ?? e.target.value.length);
                if (dismissedPopoverDraft !== null) {
                  setDismissedPopoverDraft(null);
                }
              }}
              onClick={(e) =>
                setCursorPos(e.currentTarget.selectionStart ?? draft.length)
              }
              onKeyUp={(e) =>
                setCursorPos(e.currentTarget.selectionStart ?? draft.length)
              }
              onSelect={(e) =>
                setCursorPos(e.currentTarget.selectionStart ?? draft.length)
              }
              onKeyDown={handleKeyDown}
              placeholder={
                isTauri
                  ? "Ask omegaZ… Type / for commands, @ for files, or paste an image"
                  : "Tauri runtime required to send messages"
              }
              disabled={!isTauri || isSending}
              rows={1}
            />
          <div className="composer-actions">
            <div className="composer-selectors">
              <AttachmentButton
                label=""
                onFiles={(files) => void attachmentState.addFiles(files)}
                disabled={
                  !isTauri ||
                  isSending ||
                  attachmentState.busy ||
                  attachmentState.attachments.length >= MAX_ATTACHMENTS
                }
              />
              <ProviderPicker
                providers={providers}
                apiProviders={apiProviders}
                activeProfile={activeProfile}
                value={effectiveProvider}
                disabled={!isTauri || isSending}
                onChange={(val) => {
                  onSelectProvider(
                    val === activeProfile?.provider ? null : val
                  );
                }}
              />

              <ModelPicker
                models={availableModels}
                value={effectiveModel}
                effort={effortOverride}
                disabled={!isTauri || isSending}
                onChange={(val) => {
                  if (
                    providerOverride === null &&
                    val === activeProfile?.model
                  ) {
                    onSelectModel(null);
                  } else {
                    onSelectModel(val);
                  }
                }}
                onEffortChange={onSelectEffort}
              />

              <WorkspacePicker
                value={workspace}
                isTauri={isTauri}
                disabled={isSending}
                onChange={onChangeWorkspace}
              />

              <button
                type="button"
                role="switch"
                aria-checked={useRag}
                className={`composer-chip ${useRag ? "is-on" : ""}`}
                onClick={() => onToggleRag(!useRag)}
                title={
                  useRag
                    ? "Knowledge on: relevant notes from this profile are added to each question"
                    : "Knowledge off: the model only sees this conversation"
                }
              >
                <Icon name="book" size={13} />
                <span>Knowledge</span>
              </button>
            </div>

            {isSending ? (
              <button
                type="button"
                className="composer-stop-btn"
                onClick={onStop}
                disabled={!isTauri}
                aria-label="Stop generating"
                aria-keyshortcuts="Escape"
                title="Stop generating (Esc)"
              >
                <svg
                  width="14"
                  height="14"
                  viewBox="0 0 16 16"
                  fill="currentColor"
                  aria-hidden="true"
                >
                  <rect x="3.5" y="3.5" width="9" height="9" rx="1.75" />
                </svg>
              </button>
            ) : (
              <button
                type="button"
                className="composer-send-btn"
                onClick={handleSubmit}
                disabled={
                  !isTauri ||
                  attachmentState.busy ||
                  (draft.trim().length === 0 &&
                    attachmentState.attachments.length === 0)
                }
                aria-label="Send message"
                title="Send message (Enter)"
              >
                <svg
                  width="16"
                  height="16"
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.8"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <path d="M8 12.75V3.25" />
                  <path d="M3.75 7.5 8 3.25 12.25 7.5" />
                </svg>
              </button>
            )}
          </div>
          </div>
        </div>
      </div>
    </div>
  );
}
