import { confirmDialog } from "./ConfirmDialog";
import { isTooBroadFolder, pathBasename } from "../platform";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from "react";
import {
  coworkFinishReview,
  createCoworkTask,
  deleteCoworkTask,
  formatIpcError,
  getCurrentWorkspace,
  listProviderModels,
  pickWorkspaceFolder,
  saveLearning,
  setCoworkStatus,
  steerCoworkTask,
  updateCoworkPlan,
} from "../ipc";
import type {
  ApiProviderStatusDto,
  CoworkLiveRun,
  CoworkAutonomy,
  PermissionLevel,
  CoworkStep,
  CoworkTask,
  DetectedCliProvider,
  PermissionAnswer,
  ProfileSummaryDto,
} from "../types";
import { Icon, type IconName } from "./Icon";
import { CoworkChanges } from "./CoworkChanges";
import { PermissionCard } from "./PermissionCard";
import { ActivityLog } from "./ThinkingIndicator";
import { MarkdownRenderer } from "./MarkdownRenderer";
import { CoworkVerification } from "./CoworkVerification";

import { CoworkFilesTree } from "./CoworkFilesTree";
import { useCoworkFiles } from "./useCoworkFiles";
import {
  AttachmentButton,
  AttachmentChips,
  MAX_ATTACHMENTS,
  useAttachments,
} from "./Attachments";

// CodeMirror is only downloaded when a file is opened
const CoworkFileEditor = lazy(() =>
  import("./CoworkFileEditor").then((m) => ({ default: m.CoworkFileEditor }))
);

const FILES_PANEL_KEY = "omegaz.cowork.filesPanel";
import { ModelPicker } from "./ModelPicker";
import { API_PROVIDERS, ProviderIcon, ProviderPicker } from "./ProviderPicker";
import { useFloatingMenu } from "./useFloatingMenu";

interface CoworkViewProps {
  activeProfile: ProfileSummaryDto | null;
  workspace: string | null;
  providers: DetectedCliProvider[];
  apiProviders: ApiProviderStatusDto[];
  isTauri: boolean;
  tasks: CoworkTask[];
  activeTaskId: string | null;
  handoffGoal: string | null;
  onConsumeHandoffGoal: () => void;
  onSelectTask: (taskId: string | null) => void;
  onTaskUpserted: (task: CoworkTask) => void;
  onTaskDeleted: (taskId: string) => void;
  onSwitchToChat: () => void;
  /** background runs (see useCoworkRuns): keep going when this page unmounts */
  runs: Record<string, CoworkLiveRun>;
  onStartRun: (taskId: string, startIndex?: number) => void;
  onPauseRun: (taskId: string) => void;
  onStopRun: (taskId: string) => void;
  onAnswerRunPrompt: (taskId: string, promptId: string, answer: PermissionAnswer) => void;
}

const RECENT_WORKSPACES_KEY = "omegaz.recentWorkspaces";
const MAX_RECENT_WORKSPACES = 5;

const AUTONOMY_OPTIONS: {
  id: CoworkAutonomy;
  label: string;
  short: string;
  hint: string;
}[] = [
  {
    id: "sandbox",
    label: "Run all steps",
    short: "All steps",
    hint: "Works through the whole plan, asking only for risky actions",
  },
  {
    id: "ask_every_step",
    label: "Step by step",
    short: "Step by step",
    hint: "Pauses for your OK before each step",
  },
  // "trusted" was dropped: it behaved exactly like "Run all steps". What the agent may
  // do without asking is now the separate permission level.
];

const PILLARS: { tag: StarterTemplate["tag"]; label: string; icon: IconName }[] = [
  { tag: "Coding", label: "Coding", icon: "code" },
  { tag: "Data SQL", label: "Data & SQL", icon: "database" },
  { tag: "Research", label: "Research", icon: "file-text" },
  { tag: "Learning", label: "Learning", icon: "graduation-cap" },
];

interface StarterTemplate {
  id: string;
  tag: "Coding" | "Data SQL" | "Research" | "Learning";
  title: string;
  prompt: string;
  /** rules the agent must follow, filled into the Rules box */
  constraints?: string;
  autonomy?: CoworkAutonomy;
  /** false = edit the project directly */
  sandbox?: boolean;
}

/** Task templates for the three pillars (+ learning); text in [brackets] is for you to fill */
const STARTER_TEMPLATES: StarterTemplate[] = [
  {
    id: "coding-feature",
    tag: "Coding",
    title: "Add a feature with tests",
    prompt:
      "Add [feature] to [module]. Read the surrounding code first, follow the project's existing style, add unit tests that cover the new behavior and its edge cases, and run the test suite.",
    constraints: "Don't change public APIs unless needed. Keep the change minimal and focused.",
  },
  {
    id: "coding-fix",
    tag: "Coding",
    title: "Fix failing tests",
    prompt:
      "Run the test suite, find the root cause of each failing test, and fix the code (not the tests) unless a test is clearly wrong. Re-run the tests to confirm they pass.",
    constraints: "Don't delete or skip tests. Explain each root cause in the summary.",
  },
  {
    id: "coding-refactor",
    tag: "Coding",
    title: "Refactor & add tests",
    prompt:
      "Inspect the codebase, refactor the target module for clarity without breaking public APIs, and add unit tests to verify the behavior.",
  },
  {
    id: "sql-report",
    tag: "Data SQL",
    title: "Analyze a SQLite database",
    prompt:
      "Explore the SQLite database at [path/to/db.sqlite]: list its tables and columns, then answer [question] with read-only SQL. Write the findings to report.md (queries used, results as tables, and a short conclusion) and save key result sets as CSV files.",
    constraints:
      "Read-only: only SELECT / PRAGMA / EXPLAIN queries. Never INSERT, UPDATE, DELETE, DROP or ALTER.",
  },
  {
    id: "sql-audit",
    tag: "Data SQL",
    title: "Audit queries & schema",
    prompt:
      "Review the SQL queries and schema migrations in this workspace, flag unsafe writes or N+1 patterns, and propose safe read-only improvements.",
  },
  {
    id: "research-docs",
    tag: "Research",
    title: "Summarize documents",
    prompt:
      "Read the documents in [folder] (Markdown, text and PDF). Write summary.md comparing them: key points of each, where they agree or disagree, and open questions. Cite sources as [1], [2] with a references list mapping numbers to file names.",
    constraints: "Only use what the documents say; mark anything you infer as an assumption.",
  },
  {
    id: "research-arch",
    tag: "Research",
    title: "Map architecture & risks",
    prompt:
      "Analyze the project structure, trace the core data flow from entry points to storage, and summarize key architectural risks with file references in architecture.md.",
  },
  {
    id: "learning-notes",
    tag: "Learning",
    title: "Study notes & quiz",
    prompt:
      "Teach me [topic] using the Feynman technique: write study-notes.md that explains it in plain language with one concrete example per idea, then quiz.md with 8 questions (mixed difficulty) and an answer key at the end.",
    sandbox: true,
  },
];

function loadRecentWorkspaces(): string[] {
  try {
    const raw = localStorage.getItem(RECENT_WORKSPACES_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
      .filter((x) => !isTooBroadFolder(x))
      .slice(0, MAX_RECENT_WORKSPACES);
  } catch {
    return [];
  }
}

function saveRecentWorkspace(path: string, current: string[]): string[] {
  const trimmed = path.trim();
  if (!trimmed || isTooBroadFolder(trimmed)) return current;
  const next = [trimmed, ...current.filter((p) => p !== trimmed)].slice(
    0,
    MAX_RECENT_WORKSPACES
  );
  try {
    localStorage.setItem(RECENT_WORKSPACES_KEY, JSON.stringify(next));
  } catch {
    // ignore storage quota errors
  }
  return next;
}

/** Permission levels; "full" needs the sandbox copy (it falls back to "half" without one). */
const PERMISSION_OPTIONS: {
  id: PermissionLevel;
  short: string;
  hint: string;
}[] = [
  {
    id: "read_only",
    short: "Read only",
    hint: "Reads and explains. Changing files and running commands are turned off.",
  },
  {
    id: "ask",
    short: "Ask",
    hint: "Asks before every file change and every command, even ones you always allowed.",
  },
  {
    id: "half",
    short: "Half",
    hint: "Edits files in the sandbox freely. Commands ask, unless you always allowed them.",
  },
  {
    id: "full",
    short: "Full",
    hint: "Edits and runs commands in the sandbox without asking. Risky commands (sudo, git push, anything outside the sandbox, chained commands) still ask.",
  },
];

function permissionShort(level: PermissionLevel | undefined): string {
  return PERMISSION_OPTIONS.find((o) => o.id === (level ?? "half"))?.short ?? "Half";
}

function getAutonomyLabel(autonomy: CoworkAutonomy): string {
  switch (autonomy) {
    case "ask_every_step":
      return "Ask each step";
    case "sandbox":
      return "Sandbox";
    case "trusted":
      return "Trusted";
  }
}

function getStepMarker(status: CoworkStep["status"]): string {
  switch (status) {
    case "done":
      return "✓";
    case "running":
      return "◌";
    case "needs_approval":
      return "⚠";
    case "failed":
      return "✕";
    case "skipped":
      return "–";
    case "pending":
    default:
      return "○";
  }
}

function summarizeGoalTitle(goal: string): string {
  const firstLine = goal
    .split("\n")
    .map((l) => l.trim())
    .find((l) => l.length > 0);
  if (!firstLine) return "Untitled Task";
  return firstLine.length > 68 ? `${firstLine.slice(0, 65)}…` : firstLine;
}

function findNextRunnableStepIndex(task: CoworkTask): number {
  return task.plan.findIndex(
    (s) =>
      s.status === "pending" ||
      s.status === "needs_approval" ||
      s.status === "running"
  );
}

export function CoworkView({
  activeProfile,
  workspace,
  providers,
  apiProviders,
  isTauri,
  tasks,
  activeTaskId,
  handoffGoal,
  onConsumeHandoffGoal,
  onSelectTask,
  onTaskUpserted,
  onTaskDeleted,
  onSwitchToChat,
  runs,
  onStartRun,
  onPauseRun,
  onStopRun,
  onAnswerRunPrompt,
}: CoworkViewProps) {
  const activeTask = useMemo(
    () => tasks.find((t) => t.id === activeTaskId) ?? null,
    [tasks, activeTaskId]
  );

  const attachmentState = useAttachments(activeProfile?.name ?? null, isTauri);

  // Brief / Prompt-First Composer state
  const [goalDraft, setGoalDraft] = useState("");
  const [workspaceDraft, setWorkspaceDraft] = useState(workspace ?? "");
  const [recentWorkspaces, setRecentWorkspaces] = useState<string[]>(() =>
    loadRecentWorkspaces()
  );
  const [constraintsDraft, setConstraintsDraft] = useState("");
  const [showRules, setShowRules] = useState(false);
  const [providerDraft, setProviderDraft] = useState<string>(
    () => activeProfile?.provider || "agy-cli"
  );
  const [coworkModels, setCoworkModels] = useState<string[]>(["auto"]);
  const [modelDraft, setModelDraft] = useState<string>("auto");
  const [effortDraft, setEffortDraft] = useState<string | null>(null);
  const [autonomyDraft, setAutonomyDraft] =
    useState<CoworkAutonomy>("sandbox");
  // work on a private copy and review changes before they reach the project
  const [sandboxDraft, setSandboxDraft] = useState(true);
  const [permissionDraft, setPermissionDraft] = useState<PermissionLevel>("half");
  // the files panel on the left of a task (remembered)
  const [filesPanelOpen, setFilesPanelOpen] = useState<boolean>(() => {
    try {
      return localStorage.getItem(FILES_PANEL_KEY) !== "0";
    } catch {
      return true;
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem(FILES_PANEL_KEY, filesPanelOpen ? "1" : "0");
    } catch {
      // storage unavailable: the panel just isn't remembered
    }
  }, [filesPanelOpen]);
  // Full only exists with a sandbox: turning the sandbox off steps down to Half
  useEffect(() => {
    if (!sandboxDraft) setPermissionDraft((p) => (p === "full" ? "half" : p));
  }, [sandboxDraft]);
  const [changesRefreshKey, setChangesRefreshKey] = useState(0);
  const [pendingChanges, setPendingChanges] = useState(0);
  const [isGeneratingPlan, setIsGeneratingPlan] = useState(false);

  // Plan editor state
  const [planDrafts, setPlanDrafts] = useState<string[]>([]);
  const [isSavingPlan, setIsSavingPlan] = useState(false);

  // Work execution state: the run itself lives in the Rust runner (see useCoworkRuns)
  const live = activeTask ? runs[activeTask.id] : undefined;
  const isExecuting = Boolean(live?.running);
  // the task's files: tree on the left, open file in the centre
  const files = useCoworkFiles({
    task: activeTask,
    isTauri,
    agentRunning: isExecuting,
    refreshKey: changesRefreshKey,
    onTaskUpdated: onTaskUpserted,
  });
  const runningStepIdx = live?.running ? live.stepIndex : null;
  // step whose live activity / permission log is still shown after it finished
  const lastRunIdx = live?.stepIndex ?? null;
  const liveTaskId = live ? activeTask?.id ?? null : null;
  const liveTokens = live?.tokens ?? "";
  const liveActions = live?.actions ?? [];
  const livePrompts = live?.prompts ?? [];
  const answerPrompt = (id: string, answer: PermissionAnswer) => {
    if (activeTask) onAnswerRunPrompt(activeTask.id, id, answer);
  };
  const [expandedSteps, setExpandedSteps] = useState<Record<string, boolean>>(
    {}
  );
  const [steerDraft, setSteerDraft] = useState("");
  const [isSendingSteer, setIsSendingSteer] = useState(false);

  // Active task drawer (closed by default for calm single-column focus)
  const [drawerOpen, setDrawerOpen] = useState(false);

  // Review / Done state
  const [isUpdatingStatus, setIsUpdatingStatus] = useState(false);
  const [isSavingLearn, setIsSavingLearn] = useState(false);
  const [learnSavedPath, setLearnSavedPath] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Refs
  const composerRef = useRef<HTMLTextAreaElement | null>(null);
  const mountedRef = useRef(true);

  const folderMenu = useFloatingMenu({ minWidth: 260, maxHeight: 280 });
  const optionsMenu = useFloatingMenu({ minWidth: 300, maxHeight: 460 });
  const [activePillar, setActivePillar] = useState<StarterTemplate["tag"] | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Auto-fill current workspace on mount
  useEffect(() => {
    if (workspace && workspace.trim().length > 0) {
      setWorkspaceDraft((prev) => prev || workspace);
      setRecentWorkspaces((prev) => saveRecentWorkspace(workspace, prev));
      return;
    }
    if (!isTauri) return;
    let cancelled = false;
    void getCurrentWorkspace()
      .then((cwd) => {
        if (cancelled || !mountedRef.current || !cwd || isTooBroadFolder(cwd)) return;
        setWorkspaceDraft((prev) => prev || cwd);
        setRecentWorkspaces((prev) => saveRecentWorkspace(cwd, prev));
      })
      .catch(() => {
        // Ignore if unavailable; user can still pick a folder manually
      });
    return () => {
      cancelled = true;
    };
  }, [isTauri, workspace]);

  // Keep default provider aligned when activeProfile loads or switches
  useEffect(() => {
    if (activeProfile?.provider) {
      setProviderDraft(activeProfile.provider);
    }
  }, [activeProfile?.provider]);

  // Fetch live models whenever the selected Cowork provider changes
  useEffect(() => {
    setModelDraft("auto");
    setEffortDraft(null);
    let cancelled = false;
    if (!isTauri) {
      setCoworkModels(["auto"]);
      return;
    }
    void listProviderModels(providerDraft)
      .then((list) => {
        if (!cancelled && mountedRef.current) {
          setCoworkModels(list.length > 0 ? list : ["auto"]);
        }
      })
      .catch(() => {
        if (!cancelled && mountedRef.current) {
          setCoworkModels(["auto"]);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [providerDraft, isTauri]);

  // Auto-resize composer textarea
  useEffect(() => {
    const el = composerRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 200)}px`;
  }, [goalDraft, activeTaskId]);

  // Consume handoff goal from Chat
  useEffect(() => {
    if (handoffGoal && handoffGoal.trim().length > 0) {
      setGoalDraft(handoffGoal);
      if (workspace) {
        setWorkspaceDraft(workspace);
      }
      onSelectTask(null);
      onConsumeHandoffGoal();
      requestAnimationFrame(() => composerRef.current?.focus());
    }
  }, [handoffGoal, onConsumeHandoffGoal, onSelectTask, workspace]);

  // Sync editable plan list when switching tasks or entering awaiting_plan_approval
  useEffect(() => {
    if (activeTask && activeTask.status === "awaiting_plan_approval") {
      setPlanDrafts(activeTask.plan.map((s) => s.title));
    }
  }, [activeTask?.id, activeTask?.status, activeTask?.plan.length]);

  // Reset transient state when switching tasks
  useEffect(() => {
    setError(null);
    setLearnSavedPath(null);
    setDrawerOpen(false);
  }, [activeTaskId]);

  const providerLabel = (providerId: string) =>
    providers.find((p) => p.id === providerId)?.display_name ??
    apiProviders.find((a) => a.id === providerId)?.label ??
    API_PROVIDERS.find((a) => a.id === providerId)?.label ??
    providerId;

  /** `fallback` = whether the step is open when the user hasn't toggled it */
  const toggleStepExpanded = (stepId: string, fallback = false) => {
    setExpandedSteps((prev) => ({ ...prev, [stepId]: !(prev[stepId] ?? fallback) }));
  };

  // Native GUI folder picker
  const handlePickFolder = async () => {
    folderMenu.setOpen(false);
    if (!isTauri) return;
    try {
      const picked = await pickWorkspaceFolder();
      if (picked && mountedRef.current) {
        setWorkspaceDraft(picked);
        setRecentWorkspaces((prev) => saveRecentWorkspace(picked, prev));
      }
    } catch (err) {
      if (mountedRef.current) {
        setError(formatIpcError(err));
      }
    }
  };

  const handleSelectRecentFolder = (path: string) => {
    setWorkspaceDraft(path);
    setRecentWorkspaces((prev) => saveRecentWorkspace(path, prev));
    folderMenu.setOpen(false);
  };

  const handleApplyTemplate = (template: StarterTemplate) => {
    setGoalDraft(template.prompt);
    if (template.constraints) {
      setConstraintsDraft(template.constraints);
      setShowRules(true);
    }
    if (template.autonomy) setAutonomyDraft(template.autonomy);
    if (template.sandbox !== undefined) setSandboxDraft(template.sandbox);
    requestAnimationFrame(() => {
      const el = composerRef.current;
      if (el) {
        el.focus();
        // select the first [placeholder] so typing replaces it
        const start = el.value.indexOf("[");
        const end = start >= 0 ? el.value.indexOf("]", start) : -1;
        if (start >= 0 && end > start) el.setSelectionRange(start, end + 1);
        else el.setSelectionRange(el.value.length, el.value.length);
      }
    });
  };

  // Submit new task (Plan Task)
  const submitPlanTask = async () => {
    if (!isTauri || !activeProfile || isGeneratingPlan) return;
    const attachments = attachmentState.attachments;
    const trimmedGoal = goalDraft.trim();
    if (!trimmedGoal && attachments.length === 0) return;
    const goalForTask =
      trimmedGoal || "Review and use the attached files to complete the task.";

    const trimmedWorkspace = workspaceDraft.trim();
    if (trimmedWorkspace) {
      setRecentWorkspaces((prev) =>
        saveRecentWorkspace(trimmedWorkspace, prev)
      );
    }

    setIsGeneratingPlan(true);
    setError(null);
    try {
      const task = await createCoworkTask({
        profile: activeProfile.name,
        goal: goalForTask,
        workspace: trimmedWorkspace,
        constraints: constraintsDraft.trim(),
        provider: providerDraft,
        model: modelDraft,
        effort: effortDraft,
        autonomy: autonomyDraft,
        permission_level: permissionDraft,
        sandbox: sandboxDraft,
        attachments,
      });
      if (!mountedRef.current) return;
      onTaskUpserted(task);
      onSelectTask(task.id);
      setPlanDrafts(task.plan.map((s) => s.title));
      setGoalDraft("");
      setConstraintsDraft("");
      setShowRules(false);
      attachmentState.clearAttachments();
    } catch (err) {
      if (mountedRef.current) {
        setError(formatIpcError(err));
      }
    } finally {
      if (mountedRef.current) {
        setIsGeneratingPlan(false);
      }
    }
  };

  const handleGeneratePlan = (e: FormEvent) => {
    e.preventDefault();
    void submitPlanTask();
  };

  const handleComposerKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void submitPlanTask();
    }
  };

  // Plan checklist editing
  const handleStepTitleChange = (idx: number, value: string) => {
    setPlanDrafts((prev) => prev.map((item, i) => (i === idx ? value : item)));
  };

  const handleMoveStep = (idx: number, dir: -1 | 1) => {
    const target = idx + dir;
    setPlanDrafts((prev) => {
      if (target < 0 || target >= prev.length) return prev;
      const next = [...prev];
      const [moved] = next.splice(idx, 1);
      next.splice(target, 0, moved);
      return next;
    });
  };

  const handleRemoveStep = (idx: number) => {
    setPlanDrafts((prev) => prev.filter((_, i) => i !== idx));
  };

  const planInputsRef = useRef<Array<HTMLInputElement | null>>([]);
  const focusPlanStep = (idx: number) =>
    requestAnimationFrame(() => planInputsRef.current[idx]?.focus());

  /** add an empty step after `afterIdx` (default: at the end) and focus it */
  const handleAddStep = (afterIdx?: number) => {
    const at = afterIdx === undefined ? planDrafts.length : afterIdx + 1;
    setPlanDrafts((prev) => {
      const next = [...prev];
      next.splice(Math.min(at, prev.length), 0, "");
      return next;
    });
    focusPlanStep(at);
  };

  /** Enter: new step below. Backspace on an empty step: remove it. ⌥↑/⌥↓: move. */
  const handlePlanKeyDown = (idx: number, e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter" && !e.nativeEvent.isComposing) {
      e.preventDefault();
      if (e.metaKey || e.ctrlKey) {
        void handleApproveAndStart();
      } else {
        handleAddStep(idx);
      }
    } else if (e.key === "Backspace" && planDrafts[idx] === "" && planDrafts.length > 1) {
      e.preventDefault();
      handleRemoveStep(idx);
      focusPlanStep(Math.max(0, idx - 1));
    } else if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      const dir = e.key === "ArrowUp" ? -1 : 1;
      handleMoveStep(idx, dir);
      focusPlanStep(Math.min(Math.max(idx + dir, 0), planDrafts.length - 1));
    }
  };

  // Start (or resume) the task in the background runner
  const executeFromStep = useCallback(
    (task: CoworkTask, startIndex: number) => {
      if (!isTauri) return;
      setError(null);
      onStartRun(task.id, startIndex);
    },
    [isTauri, onStartRun]
  );

  // refresh the sandbox changeset whenever a step starts or the run ends
  useEffect(() => {
    setChangesRefreshKey((k) => k + 1);
  }, [live?.running, live?.stepIndex]);

  // surface run errors
  useEffect(() => {
    if (live?.error) setError(live.error);
  }, [live?.error]);

  // Plan -> Start Working
  const handleApproveAndStart = async () => {
    if (!isTauri || !activeTask || isSavingPlan) return;
    const cleaned = planDrafts.map((s) => s.trim()).filter((s) => s.length > 0);
    if (cleaned.length === 0) {
      setError("Add at least one step before starting.");
      return;
    }
    setIsSavingPlan(true);
    setError(null);
    try {
      const updated = await updateCoworkPlan(activeTask.id, cleaned);
      if (!mountedRef.current) return;
      onTaskUpserted(updated);
      setIsSavingPlan(false);
      void executeFromStep(updated, 0);
    } catch (err) {
      if (mountedRef.current) {
        setError(formatIpcError(err));
        setIsSavingPlan(false);
      }
    }
  };

  // Work controls
  const handlePause = async () => {
    if (!activeTask) return;
    if (isExecuting) {
      onPauseRun(activeTask.id);
      return;
    }
    if (isTauri) {
      try {
        const paused = await setCoworkStatus(activeTask.id, "paused");
        onTaskUpserted(paused);
      } catch (err) {
        setError(formatIpcError(err));
      }
    }
  };

  const handleStop = async () => {
    if (!activeTask) return;
    if (isExecuting) {
      // kills the agent mid-step; an open Allow / Deny card is withdrawn
      onStopRun(activeTask.id);
      return;
    }
    if (isTauri) {
      try {
        const stopped = await setCoworkStatus(activeTask.id, "paused");
        onTaskUpserted(stopped);
      } catch (err) {
        setError(formatIpcError(err));
      }
    }
  };

  const handleApproveAndRunNext = () => {
    if (!activeTask || isExecuting) return;
    let nextIdx = findNextRunnableStepIndex(activeTask);
    if (nextIdx === -1) {
      nextIdx = activeTask.plan.findIndex((s) => s.status === "failed");
    }
    if (nextIdx >= 0) {
      void executeFromStep(activeTask, nextIdx);
    }
  };

  // Steer bar
  const handleSendSteer = async (e?: FormEvent) => {
    e?.preventDefault();
    if (!isTauri || !activeTask || isSendingSteer) return;
    const msg = steerDraft.trim();
    if (!msg) return;
    setIsSendingSteer(true);
    setError(null);
    try {
      const updated = await steerCoworkTask(activeTask.id, msg);
      if (mountedRef.current) {
        onTaskUpserted(updated);
        setSteerDraft("");
      }
    } catch (err) {
      if (mountedRef.current) {
        setError(formatIpcError(err));
      }
    } finally {
      if (mountedRef.current) {
        setIsSendingSteer(false);
      }
    }
  };

  const handleSteerKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void handleSendSteer();
    }
  };

  // Mark Done
  const handleMarkDone = async () => {
    if (!isTauri || !activeTask || isUpdatingStatus) return;
    if (
      activeTask.sandbox &&
      pendingChanges > 0 &&
      !(await confirmDialog({
        title: `${pendingChanges} ${pendingChanges === 1 ? "change hasn't" : "changes haven't"} been applied`,
        message: `Finish anyway and discard ${pendingChanges === 1 ? "it" : "them"}? The sandbox copy is deleted.`,
        confirmLabel: "Finish and discard",
        danger: true,
      }))
    ) {
      return;
    }
    setIsUpdatingStatus(true);
    setError(null);
    try {
      const updated = activeTask.sandbox
        ? await coworkFinishReview(activeTask.id)
        : await setCoworkStatus(activeTask.id, "done");
      if (mountedRef.current) {
        onTaskUpserted(updated);
      }
    } catch (err) {
      if (mountedRef.current) {
        setError(formatIpcError(err));
      }
    } finally {
      if (mountedRef.current) {
        setIsUpdatingStatus(false);
      }
    }
  };

  // Save to /learn
  const handleSaveLessons = async () => {
    if (!isTauri || !activeTask || isSavingLearn) return;
    setIsSavingLearn(true);
    setError(null);
    try {
      const stepsMarkdown = activeTask.plan
        .map(
          (s, i) =>
            `### Step ${i + 1}: ${s.title}\n\n${
              s.output.trim() || "_No output recorded._"
            }`
        )
        .join("\n\n");
      const content = [
        `# Cowork Task: ${summarizeGoalTitle(activeTask.goal)}`,
        `**Goal:** ${activeTask.goal}`,
        activeTask.workspace ? `**Workspace:** \`${activeTask.workspace}\`` : "",
        activeTask.constraints
          ? `**Constraints:** ${activeTask.constraints}`
          : "",
        activeTask.summary ? `## Summary\n\n${activeTask.summary}` : "",
        `## Step Outputs\n\n${stepsMarkdown}`,
      ]
        .filter(Boolean)
        .join("\n\n");

      const path = await saveLearning({
        profile: activeTask.profile || activeProfile?.name || "",
        title: `Cowork: ${summarizeGoalTitle(activeTask.goal)}`,
        content,
        tags: ["cowork", activeTask.provider],
      });
      if (mountedRef.current) {
        setLearnSavedPath(path);
      }
    } catch (err) {
      if (mountedRef.current) {
        setError(formatIpcError(err));
      }
    } finally {
      if (mountedRef.current) {
        setIsSavingLearn(false);
      }
    }
  };

  const handleDeleteTask = async () => {
    if (!isTauri || !activeTask || isExecuting) return;
    try {
      await deleteCoworkTask(activeTask.id);
      if (mountedRef.current) {
        setDrawerOpen(false);
        onTaskDeleted(activeTask.id);
      }
    } catch (err) {
      if (mountedRef.current) {
        setError(formatIpcError(err));
      }
    }
  };

  const completedStepsCount = activeTask
    ? activeTask.plan.filter((s) => s.status === "done").length
    : 0;
  const totalStepsCount = activeTask?.plan.length ?? 0;
  const nextRunnableIdx = activeTask ? findNextRunnableStepIndex(activeTask) : -1;

  // A run blocked on a permission prompt is not "running": someone who looks away and
  // comes back must see that the task is waiting on them.
  const isWaitingForUser =
    isExecuting && livePrompts.some((p) => p.state === "pending" || p.state === "sending");

  const activeStatusKey = activeTask
    ? isWaitingForUser
      ? "waiting"
      : isExecuting
        ? "running"
        : activeTask.status
    : "idle";

  const activeStatusLabel = (() => {
    if (!activeTask) return "";
    if (isWaitingForUser) {
      return `Waiting for you · ${completedStepsCount}/${totalStepsCount}`;
    }
    if (isExecuting || activeTask.status === "running") {
      return `Running · ${completedStepsCount}/${totalStepsCount}`;
    }
    switch (activeTask.status) {
      case "planning":
        return "Planning…";
      case "awaiting_plan_approval":
        return `Plan · ${planDrafts.filter((s) => s.trim().length > 0).length} steps`;
      case "needs_approval":
        return `Needs approval · ${completedStepsCount}/${totalStepsCount}`;
      case "paused":
        return `Paused · ${completedStepsCount}/${totalStepsCount}`;
      case "failed":
        return `Failed · ${completedStepsCount}/${totalStepsCount}`;
      case "review":
        return `Review · ${completedStepsCount}/${totalStepsCount}`;
      case "done":
        return `Done · ${completedStepsCount}/${totalStepsCount}`;
    }
  })();

  const modeSwitcher = (
    <div className="mode-switcher" role="tablist" aria-label="Workspace mode">
      <button
        type="button"
        role="tab"
        aria-selected={false}
        className="mode-switcher-btn"
        onClick={onSwitchToChat}
      >
        Chat
      </button>
      <button
        type="button"
        role="tab"
        aria-selected={true}
        className="mode-switcher-btn is-active"
      >
        Cowork
      </button>
    </div>
  );

  // =========================================================================
  // VIEW 1: NEW TASK / PROMPT-FIRST COMPOSER
  // =========================================================================
  if (!activeTask) {
    const shortFolder = workspaceDraft
      ? pathBasename(workspaceDraft)
      : "Choose folder";

    return (
      <div className="cw-shell is-brief">
        <header className="cw-topbar is-minimal">
          <div className="cw-topbar-left">{modeSwitcher}</div>
        </header>

        <div className="cw-brief-stage">
          {error && (
            <div className="banner is-error cw-banner" role="alert">
              <div className="banner-text">
                <span className="banner-title">Cowork error</span>
                <span className="banner-sub">{error}</span>
              </div>
              <button
                type="button"
                className="btn"
                onClick={() => setError(null)}
              >
                Dismiss
              </button>
            </div>
          )}

          <div className="cw-hero">
            <h1 className="cw-hero-title">
              <span className="cw-hero-mark">Ωz</span> Cowork
            </h1>
            <p className="cw-hero-sub">
              Hand off a task. omegaZ plans it, works on a copy, and you approve
              every change.
            </p>
          </div>

          <form className="cw-composer" onSubmit={handleGeneratePlan}>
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
              ref={composerRef}
              className="cw-composer-input"
              rows={3}
              value={goalDraft}
              onChange={(e) => setGoalDraft(e.target.value)}
              onKeyDown={handleComposerKeyDown}
              onPaste={(e) => attachmentState.handlePaste(e)}
              placeholder="Describe the task, e.g. “add CSV export to the usage page, with tests”"
              aria-label="What should omegaZ work on?"
              disabled={!isTauri || isGeneratingPlan}
            />

            {(showRules || constraintsDraft.trim().length > 0) && (
              <div className="cw-rules-row">
                <span className="cw-rules-label">Rules</span>
                <input
                  type="text"
                  className="cw-rules-input"
                  value={constraintsDraft}
                  onChange={(e) => setConstraintsDraft(e.target.value)}
                  placeholder="e.g. don't change public APIs, keep the diff minimal"
                  aria-label="Task rules or constraints"
                  disabled={!isTauri || isGeneratingPlan}
                  autoFocus={showRules && constraintsDraft.length === 0}
                />
                <button
                  type="button"
                  className="cw-icon-btn"
                  onClick={() => {
                    setConstraintsDraft("");
                    setShowRules(false);
                  }}
                  aria-label="Remove rules"
                  title="Remove rules"
                >
                  <Icon name="x" size={12} />
                </button>
              </div>
            )}

            <div className="cw-composer-bar">
              <div className="cw-composer-controls">
                <AttachmentButton
                  label=""
                  onFiles={(files) => void attachmentState.addFiles(files)}
                  disabled={
                    !isTauri ||
                    isGeneratingPlan ||
                    attachmentState.busy ||
                    attachmentState.attachments.length >= MAX_ATTACHMENTS
                  }
                />
                {/* GUI Workspace Folder Picker */}
                <div className="cw-folder-wrap" ref={folderMenu.containerRef}>
                  <button
                    type="button"
                    ref={folderMenu.triggerRef}
                    className="cw-folder-btn"
                    onClick={() => folderMenu.setOpen((o) => !o)}
                    disabled={!isTauri || isGeneratingPlan}
                    title={workspaceDraft || "Choose workspace folder"}
                    aria-haspopup="menu"
                    aria-expanded={folderMenu.open}
                  >
                    <Icon name="folder" size={13} />
                    <span className="cw-folder-name">{shortFolder}</span>
                    <Icon name="chevron-down" size={12} />
                  </button>

                  {folderMenu.renderMenu(
                    <div
                      ref={folderMenu.menuRef}
                      className="cw-popover"
                      style={folderMenu.menuStyle ?? undefined}
                      role="menu"
                    >
                      <button
                        type="button"
                        className="cw-popover-item is-primary"
                        role="menuitem"
                        onClick={() => void handlePickFolder()}
                      >
                        <Icon name="folder" size={13} />
                        <span>Choose Folder…</span>
                      </button>

                      {recentWorkspaces.length > 0 && (
                        <div className="cw-popover-section">
                          <div className="cw-popover-label">Recent Folders</div>
                          {recentWorkspaces.map((dir) => {
                            const selected = dir === workspaceDraft;
                            return (
                              <button
                                key={dir}
                                type="button"
                                className={`cw-popover-item ${
                                  selected ? "is-selected" : ""
                                }`}
                                role="menuitem"
                                onClick={() => handleSelectRecentFolder(dir)}
                                title={dir}
                              >
                                <span className="cw-popover-item-main">
                                  <span className="cw-popover-item-name">
                                    {pathBasename(dir)}
                                  </span>
                                  <span className="cw-popover-item-path">
                                    {dir}
                                  </span>
                                </span>
                                {selected && <Icon name="check" size={13} />}
                              </button>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  )}
                </div>

                {/* Provider Picker (same component & provider list as Chat) */}
                <ProviderPicker
                  providers={providers}
                  apiProviders={apiProviders}
                  activeProfile={activeProfile}
                  value={providerDraft}
                  disabled={!isTauri || isGeneratingPlan}
                  onChange={setProviderDraft}
                />

                {/* Per-Provider Model & Thinking Effort Picker */}
                <ModelPicker
                  models={coworkModels}
                  value={modelDraft}
                  effort={effortDraft}
                  onChange={setModelDraft}
                  onEffortChange={setEffortDraft}
                  disabled={!isTauri || isGeneratingPlan}
                />

              </div>

              <div className="cw-composer-actions">
                <div className="cw-folder-wrap" ref={optionsMenu.containerRef}>
                  <button
                    type="button"
                    ref={optionsMenu.triggerRef}
                    className={`cw-options-btn ${optionsMenu.open ? "is-open" : ""}`}
                    onClick={() => optionsMenu.setOpen((o) => !o)}
                    disabled={!isTauri || isGeneratingPlan}
                    aria-haspopup="dialog"
                    aria-expanded={optionsMenu.open}
                    title="How the task runs"
                  >
                    <Icon name="sliders" size={13} />
                    <span>
                      {sandboxDraft ? "Sandbox" : "In place"} ·{" "}
                      {AUTONOMY_OPTIONS.find((o) => o.id === autonomyDraft)?.short} ·{" "}
                      {permissionShort(permissionDraft)}
                    </span>
                  </button>

                  {optionsMenu.renderMenu(
                    <div
                      ref={optionsMenu.menuRef}
                      className="cw-popover cw-options"
                      style={optionsMenu.menuStyle ?? undefined}
                      role="dialog"
                      aria-label="Task options"
                    >
                      <div className="cw-popover-label">Files</div>
                      <div className="cw-seg" role="radiogroup" aria-label="Files">
                        {[
                          { on: true, label: "Sandbox copy", icon: "lock" as IconName },
                          { on: false, label: "Edit in place", icon: "folder" as IconName },
                        ].map((opt) => (
                          <button
                            key={opt.label}
                            type="button"
                            role="radio"
                            aria-checked={sandboxDraft === opt.on}
                            className={sandboxDraft === opt.on ? "is-selected" : ""}
                            onClick={() => setSandboxDraft(opt.on)}
                          >
                            <Icon name={opt.icon} size={12} />
                            {opt.label}
                          </button>
                        ))}
                      </div>
                      <p className="cw-option-hint cw-seg-hint">
                        {sandboxDraft
                          ? "Works on a copy. You review and apply changes at the end."
                          : "Edits your folder directly. Each edit asks first."}
                      </p>

                      <div className="cw-popover-label">Pace</div>
                      <div className="cw-seg" role="radiogroup" aria-label="Pace">
                        {AUTONOMY_OPTIONS.map((opt) => (
                          <button
                            key={opt.id}
                            type="button"
                            role="radio"
                            aria-checked={autonomyDraft === opt.id}
                            className={autonomyDraft === opt.id ? "is-selected" : ""}
                            onClick={() => setAutonomyDraft(opt.id)}
                          >
                            {opt.short}
                          </button>
                        ))}
                      </div>
                      <p className="cw-option-hint cw-seg-hint">
                        {AUTONOMY_OPTIONS.find((o) => o.id === autonomyDraft)?.hint}
                      </p>

                      <div className="cw-popover-label">Permissions</div>
                      <div className="cw-seg" role="radiogroup" aria-label="Permissions">
                        {PERMISSION_OPTIONS.map((opt) => {
                          const needsSandbox = opt.id === "full" && !sandboxDraft;
                          return (
                            <button
                              key={opt.id}
                              type="button"
                              role="radio"
                              aria-checked={permissionDraft === opt.id}
                              className={`${permissionDraft === opt.id ? "is-selected" : ""} ${
                                opt.id === "full" ? "is-full" : ""
                              }`}
                              disabled={needsSandbox}
                              title={needsSandbox ? "Full needs the sandbox copy" : undefined}
                              onClick={async () => {
                                if (
                                  opt.id === "full" &&
                                  permissionDraft !== "full" &&
                                  !(await confirmDialog({
                                    title: "Give this task full permissions?",
                                    message:
                                      "The agent edits files and runs commands in the sandbox without asking. Commands still run with your user's rights; risky ones (sudo, git push, paths outside the sandbox, chained commands) keep asking.",
                                    confirmLabel: "Use Full",
                                  }))
                                ) {
                                  return;
                                }
                                setPermissionDraft(opt.id);
                              }}
                            >
                              {opt.short}
                            </button>
                          );
                        })}
                      </div>
                      <p className="cw-option-hint cw-seg-hint">
                        {PERMISSION_OPTIONS.find((o) => o.id === permissionDraft)?.hint}
                        {!sandboxDraft && " Full needs the sandbox copy."}
                      </p>

                      <div className="cw-options-foot">
                        <button
                          type="button"
                          className="cw-option-link"
                          onClick={() => {
                            setShowRules(true);
                            optionsMenu.setOpen(false);
                          }}
                        >
                          <Icon name="plus" size={12} />
                          {constraintsDraft.trim() ? "Edit rules" : "Add rules for the agent"}
                        </button>
                      </div>
                    </div>
                  )}
                </div>

                <button
                  type="submit"
                  className="cw-submit-btn"
                  disabled={
                    !isTauri ||
                    !activeProfile ||
                    isGeneratingPlan ||
                    attachmentState.busy ||
                    (goalDraft.trim().length === 0 &&
                      attachmentState.attachments.length === 0)
                  }
                  title="Plan this task (⌘/Ctrl + Enter)"
                >
                  {isGeneratingPlan ? (
                    <>
                      <span className="cw-spinner" aria-hidden="true" />
                      <span>Planning…</span>
                    </>
                  ) : (
                    <>
                      <span>Plan</span>
                      <Icon name="arrow-up" size={13} />
                    </>
                  )}
                </button>
              </div>
            </div>
          </form>

          <div className="cw-starters" aria-label="Starter templates">
            <div className="cw-pillars" role="tablist">
              {PILLARS.map((p) => (
                <button
                  key={p.tag}
                  type="button"
                  role="tab"
                  aria-selected={activePillar === p.tag}
                  className={`cw-pillar ${activePillar === p.tag ? "is-active" : ""}`}
                  onClick={() => setActivePillar((cur) => (cur === p.tag ? null : p.tag))}
                  disabled={!isTauri || isGeneratingPlan}
                >
                  <Icon name={p.icon} size={13} />
                  {p.label}
                </button>
              ))}
            </div>

            {activePillar && (
              <ul className="cw-starter-list" role="tabpanel">
                {STARTER_TEMPLATES.filter((t) => t.tag === activePillar).map((tpl) => (
                  <li key={tpl.id}>
                    <button
                      type="button"
                      className="cw-starter"
                      onClick={() => {
                        handleApplyTemplate(tpl);
                        setActivePillar(null);
                      }}
                    >
                      <span className="cw-starter-title">{tpl.title}</span>
                      <span className="cw-starter-prompt">{tpl.prompt}</span>
                      <Icon name="arrow-right" size={13} />
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      </div>
    );
  }

  // =========================================================================
  // VIEW 2: ACTIVE TASK (CLEAN SINGLE-COLUMN FOCUS + COLLAPSIBLE DRAWER)
  // =========================================================================
  const taskFolderLabel = activeTask.workspace
    ? pathBasename(activeTask.workspace)
    : "Current folder";

  const isPlanPhase =
    activeTask.status === "awaiting_plan_approval" ||
    activeTask.status === "planning";
  const isWorkPhase =
    activeTask.status === "running" ||
    activeTask.status === "paused" ||
    activeTask.status === "needs_approval" ||
    activeTask.status === "failed";
  const isReviewOrDone =
    activeTask.status === "review" || activeTask.status === "done";

  return (
    <div className={`cw-shell is-active-task ${drawerOpen ? "has-drawer" : ""}`}>
      <header className="cw-topbar is-minimal">
        <div className="cw-topbar-left">{modeSwitcher}</div>
        <div className="cw-topbar-right">
          <button
            type="button"
            className="cw-ghost-btn"
            onClick={() => onSelectTask(null)}
            title="Start a new Cowork task (this one keeps running)"
          >
            <Icon name="plus" size={13} />
            <span>New task</span>
          </button>
          <button
            type="button"
            className={`cw-details-btn ${filesPanelOpen ? "is-open" : ""}`}
            onClick={() => setFilesPanelOpen((o) => !o)}
            aria-pressed={filesPanelOpen}
            title="Show or hide the task's files"
          >
            <Icon name="folder" size={13} />
            <span>Files</span>
          </button>
          <button
            type="button"
            className={`cw-details-btn ${drawerOpen ? "is-open" : ""}`}
            onClick={() => setDrawerOpen((o) => !o)}
            aria-expanded={drawerOpen}
            aria-controls="cw-context-drawer"
            title="Task details: workspace, rules, steering"
          >
            <Icon name="panel-left" size={13} />
            <span>Details</span>
          </button>
        </div>
      </header>

      <div className="cw-workspace">
        {filesPanelOpen && (
          <CoworkFilesTree files={files} onClose={() => setFilesPanelOpen(false)} />
        )}
        {/* Main Single-Column Task Focus, or an open file at full width */}
        <main className="cw-main">
          {files.showingFile ? (
            <Suspense fallback={<div className="cf-empty">Loading the editor…</div>}>
              <CoworkFileEditor files={files} />
            </Suspense>
          ) : (
          <div className="cw-column">
            <section className="cw-taskhead" aria-label="Task">
              <div className="cw-taskhead-top">
                <div className="cw-taskhead-meta">
                  <span className={`cw-status-pill is-${activeStatusKey}`}>
                    <span className={`cw-status-dot is-${activeStatusKey}`} aria-hidden="true" />
                    <span>{activeStatusLabel}</span>
                  </span>
                  <button
                    type="button"
                    className="cw-meta-chip"
                    onClick={() => setDrawerOpen((o) => !o)}
                    title={activeTask.workspace || "Current workspace directory"}
                  >
                    <Icon name="folder" size={12} />
                    {taskFolderLabel}
                  </button>
                  <span className="cw-meta-chip is-static">
                    <ProviderIcon providerId={activeTask.provider} size={12} />
                    {providerLabel(activeTask.provider)}
                  </span>
                  <span
                    className="cw-meta-chip is-static"
                    title={
                      activeTask.sandbox_disabled
                        ? "Edits the project folder directly"
                        : "Works on a private copy; you apply changes at the end"
                    }
                  >
                    <Icon name={activeTask.sandbox_disabled ? "folder" : "lock"} size={12} />
                    {activeTask.sandbox_disabled ? "In place" : "Sandbox"}
                  </span>
                  <span
                    className={`cw-meta-chip is-static cw-perm-chip is-${activeTask.permission_level ?? "half"}`}
                    title={
                      PERMISSION_OPTIONS.find(
                        (o) => o.id === (activeTask.permission_level ?? "half")
                      )?.hint
                    }
                  >
                    <Icon name="shield" size={12} />
                    {permissionShort(activeTask.permission_level)}
                  </span>
                </div>
                <div className="cw-taskhead-actions">
          {isWorkPhase && isExecuting && (
            <>
              <button
                type="button"
                className="cw-ghost-btn"
                onClick={() => void handlePause()}
              >
                Pause
              </button>
              <button
                type="button"
                className="cw-danger-btn"
                onClick={() => void handleStop()}
              >
                Stop
              </button>
            </>
          )}

          {isWorkPhase && !isExecuting && (
            <>
              <button
                type="button"
                className="cw-primary-btn"
                onClick={handleApproveAndRunNext}
                disabled={!isTauri}
              >
                {activeTask.status === "failed"
                  ? "Retry Step"
                  : activeTask.status === "needs_approval"
                  ? "Approve & Run Next"
                  : "Resume"}
              </button>
              <button
                type="button"
                className="cw-danger-btn"
                onClick={() => void handleStop()}
              >
                Stop
              </button>
            </>
          )}

          {isReviewOrDone && (
            <>
              <button
                type="button"
                className="cw-ghost-btn"
                onClick={() => void handleSaveLessons()}
                disabled={!isTauri || isSavingLearn}
                title="Save what was learned to the knowledge base"
              >
                <Icon name="sparkles" size={13} />
                <span>{isSavingLearn ? "Saving…" : "Save to /learn"}</span>
              </button>
              {activeTask.status === "review" && (
                <button
                  type="button"
                  className={pendingChanges > 0 ? "cw-ghost-btn" : "cw-primary-btn"}
                  onClick={() => void handleMarkDone()}
                  disabled={!isTauri || isUpdatingStatus}
                  title={
                    activeTask.sandbox
                      ? "Close the task and delete its sandbox copy"
                      : "Mark the task done"
                  }
                >
                  <Icon name="check" size={13} />
                  <span>{isUpdatingStatus ? "Finishing…" : "Finish"}</span>
                </button>
              )}
            </>
          )}
                </div>
              </div>

              <h1 className="cw-taskhead-goal" title={activeTask.goal}>
                {activeTask.goal}
              </h1>
              {activeTask.constraints.trim() && (
                <p className="cw-taskhead-rules">
                  <span>Rules</span> {activeTask.constraints}
                </p>
              )}
              {(activeTask.attachments?.length ?? 0) > 0 && (
                <AttachmentChips
                  attachments={activeTask.attachments ?? []}
                  compact
                />
              )}
              {!isPlanPhase && totalStepsCount > 0 && (
                <div
                  className={`cw-progress is-${activeStatusKey}`}
                  role="progressbar"
                  aria-valuemin={0}
                  aria-valuemax={totalStepsCount}
                  aria-valuenow={completedStepsCount}
                  aria-label={`${completedStepsCount} of ${totalStepsCount} steps done`}
                >
                  <span style={{ width: `${Math.round((completedStepsCount / Math.max(totalStepsCount, 1)) * 100)}%` }} />
                </div>
              )}
            </section>

            {error && (
              <div className="banner is-error cw-banner" role="alert">
                <div className="banner-text">
                  <span className="banner-title">Cowork error</span>
                  <span className="banner-sub">{error}</span>
                </div>
                <button
                  type="button"
                  className="btn"
                  onClick={() => setError(null)}
                >
                  Dismiss
                </button>
              </div>
            )}

            {learnSavedPath && (
              <div className="banner is-success cw-banner" role="status">
                <div className="banner-text">
                  <span className="banner-title">Saved to /learn</span>
                  <span className="banner-sub">
                    <code>{learnSavedPath}</code>
                  </span>
                </div>
                <button
                  type="button"
                  className="btn"
                  onClick={() => setLearnSavedPath(null)}
                >
                  Dismiss
                </button>
              </div>
            )}

            {/* PLAN REVIEW */}
            {isPlanPhase && (
              <section className="cw-plan" aria-label="Plan">
                <div className="cw-plan-head">
                  <h2 className="cw-plan-title">Plan</h2>
                  <span className="cw-plan-hint">
                    Edit any step before starting · Enter adds a step · ⌥↑↓ moves
                  </span>
                </div>

                <ol className="cw-plan-steps">
                  {planDrafts.map((title, idx) => (
                    <li key={idx} className="cw-plan-step">
                      <span className="cw-plan-num" aria-hidden="true">
                        {idx + 1}
                      </span>
                      <input
                        ref={(el) => {
                          planInputsRef.current[idx] = el;
                        }}
                        type="text"
                        className="cw-plan-input"
                        value={title}
                        onChange={(e) => handleStepTitleChange(idx, e.target.value)}
                        onKeyDown={(e) => handlePlanKeyDown(idx, e)}
                        placeholder="Describe this step…"
                        aria-label={`Step ${idx + 1}`}
                        disabled={isSavingPlan}
                      />
                      <div className="cw-plan-tools">
                        <button
                          type="button"
                          className="cw-plan-tool is-up"
                          onClick={() => handleMoveStep(idx, -1)}
                          disabled={idx === 0 || isSavingPlan}
                          title="Move up (⌥↑)"
                          aria-label={`Move step ${idx + 1} up`}
                        >
                          <Icon name="chevron-down" size={13} />
                        </button>
                        <button
                          type="button"
                          className="cw-plan-tool"
                          onClick={() => handleMoveStep(idx, 1)}
                          disabled={idx === planDrafts.length - 1 || isSavingPlan}
                          title="Move down (⌥↓)"
                          aria-label={`Move step ${idx + 1} down`}
                        >
                          <Icon name="chevron-down" size={13} />
                        </button>
                        <button
                          type="button"
                          className="cw-plan-tool is-danger"
                          onClick={() => handleRemoveStep(idx)}
                          disabled={planDrafts.length <= 1 || isSavingPlan}
                          title="Remove step"
                          aria-label={`Remove step ${idx + 1}`}
                        >
                          <Icon name="x" size={13} />
                        </button>
                      </div>
                    </li>
                  ))}
                  <li className="cw-plan-step is-add">
                    <button
                      type="button"
                      className="cw-plan-add"
                      onClick={() => handleAddStep()}
                      disabled={isSavingPlan}
                    >
                      <span className="cw-plan-num" aria-hidden="true">
                        <Icon name="plus" size={11} />
                      </span>
                      Add a step
                    </button>
                  </li>
                </ol>

                <div className="cw-plan-footer">
                  <p className="cw-plan-note">
                    {activeTask.sandbox_disabled
                      ? "Edits your project directly; each file change and command asks first."
                      : "Runs on a sandbox copy. Commands ask first, and you review every change at the end."}
                  </p>
                  <button
                    type="button"
                    className="cw-primary-btn"
                    onClick={() => void handleApproveAndStart()}
                    disabled={
                      !isTauri ||
                      isSavingPlan ||
                      planDrafts.every((s) => s.trim().length === 0)
                    }
                    title="Start (⌘/Ctrl + Enter)"
                  >
                    {isSavingPlan ? (
                      <>
                        <span className="cw-spinner" aria-hidden="true" />
                        <span>Starting…</span>
                      </>
                    ) : (
                      <>
                        <span>
                          Start {planDrafts.filter((s) => s.trim()).length} steps
                        </span>
                        <Icon name="arrow-right" size={13} />
                      </>
                    )}
                  </button>
                </div>
              </section>
            )}

            {/* WORK TIMELINE */}
            {isWorkPhase && (
              <section className="cw-work">
                {activeTask.verification &&
                  ["running", "fixing"].includes(activeTask.verification.status) && (
                    <CoworkVerification state={activeTask.verification} />
                  )}
                <ol className="cw-timeline" aria-label="Execution steps">
                  {activeTask.plan.map((step, idx) => {
                    const isRunningThis =
                      isExecuting && runningStepIdx === idx;
                    const effectiveStatus: CoworkStep["status"] = isRunningThis
                      ? "running"
                      : step.status;
                    // the running step opens by default, but can be collapsed
                    const isExpanded = expandedSteps[step.id] ?? isRunningThis;
                    const showLive =
                      liveTaskId === activeTask.id &&
                      (runningStepIdx === idx || (!isExecuting && lastRunIdx === idx));
                    // auto-allowed / answered prompts already show in the activity log
                    const stepPrompts = showLive
                      ? livePrompts.filter((p) =>
                          ["pending", "sending", "denied", "expired"].includes(p.state)
                        )
                      : [];
                    const stepActions = showLive ? liveActions : [];
                    const waitingForUser = stepPrompts.some(
                      (p) => p.state === "pending" || p.state === "sending"
                    );
                    const hasOutput =
                      (isRunningThis && liveTokens.length > 0) ||
                      step.output.trim().length > 0;
                    const showInlineApprove =
                      !isExecuting &&
                      activeTask.status === "needs_approval" &&
                      idx === nextRunnableIdx;

                    return (
                      <li
                        key={step.id}
                        className={`cw-step is-${effectiveStatus} ${
                          waitingForUser ? "is-waiting" : ""
                        }`}
                      >
                        <div className="cw-step-rail" aria-hidden="true">
                          <span
                            className={`cw-step-marker is-${effectiveStatus}`}
                          >
                            {getStepMarker(effectiveStatus)}
                          </span>
                          {idx < activeTask.plan.length - 1 && (
                            <span className="cw-step-line" />
                          )}
                        </div>

                        <div className="cw-step-body">
                          <button
                            type="button"
                            className="cw-step-head"
                            onClick={() => toggleStepExpanded(step.id, isRunningThis)}
                            aria-expanded={isExpanded}
                          >
                            <span className="cw-step-title">{step.title}</span>
                            <span className="cw-step-meta">
                              {isRunningThis && waitingForUser
                                ? "Needs your OK"
                                : isRunningThis
                                ? !isExpanded && stepActions.length > 0
                                  ? `Working… · ${stepActions.length} actions`
                                  : "Working…"
                                : step.status === "needs_approval"
                                ? "Waiting to start"
                                : step.status === "failed"
                                ? "Failed"
                                : ""}
                            </span>
                            {(hasOutput || stepActions.length > 0) && (
                              <Icon
                                name={
                                  isExpanded ? "chevron-down" : "chevron-right"
                                }
                                size={13}
                                className="cw-step-chevron"
                              />
                            )}
                          </button>

                          {isExpanded && stepActions.length > 0 && (
                            <ActivityLog actions={stepActions} live={isRunningThis} />
                          )}

                          {stepPrompts.length > 0 && (
                            <div className="perm-list">
                              {stepPrompts.map((p) => (
                                <PermissionCard
                                  key={p.id}
                                  prompt={p}
                                  workspace={activeTask.sandbox?.work_dir ?? activeTask.workspace}
                                  onAnswer={(answer) => void answerPrompt(p.id, answer)}
                                />
                              ))}
                            </div>
                          )}

                          {isExpanded && hasOutput && (
                            <div
                              className={`cw-step-output ${isRunningThis ? "is-live" : ""}`}
                            >
                              <MarkdownRenderer
                                content={
                                  isRunningThis ? liveTokens : step.output
                                }
                                isStreaming={isRunningThis}
                              />
                            </div>
                          )}

                          {showInlineApprove && (
                            <div className="cw-inline-approve">
                              <button
                                type="button"
                                className="cw-primary-btn"
                                onClick={handleApproveAndRunNext}
                                disabled={!isTauri}
                              >
                                Approve &amp; Run Next
                              </button>
                            </div>
                          )}
                        </div>
                      </li>
                    );
                  })}
                </ol>

                {activeTask.sandbox && (
                  <CoworkChanges
                    task={activeTask}
                    isTauri={isTauri}
                    refreshKey={changesRefreshKey}
                    live
                    onTaskUpdated={onTaskUpserted}
                  />
                )}
              </section>
            )}

            {/* REVIEW & DONE */}
            {isReviewOrDone && (
              <section className="cw-review">
                {activeTask.verification && (
                  <CoworkVerification state={activeTask.verification} />
                )}
                {activeTask.summary && activeTask.summary.trim().length > 0 && (
                  <div className="cw-result">
                    <div className="cw-result-label">Result</div>
                    <MarkdownRenderer content={activeTask.summary} />
                  </div>
                )}

                {activeTask.sandbox && (
                  <CoworkChanges
                    task={activeTask}
                    isTauri={isTauri}
                    refreshKey={changesRefreshKey}
                    live={false}
                    onTaskUpdated={onTaskUpserted}
                    onPendingCount={setPendingChanges}
                  />
                )}

                <details className="cw-steps-fold">
                  <summary>
                    <Icon name="chevron-right" size={12} />
                    Steps · {completedStepsCount} of {totalStepsCount} done
                  </summary>
                <ol className="cw-timeline" aria-label="Completed steps">
                  {activeTask.plan.map((step, idx) => {
                    const isExpanded = expandedSteps[step.id] ?? false;
                    const hasOutput = step.output.trim().length > 0;
                    return (
                      <li key={step.id} className={`cw-step is-${step.status}`}>
                        <div className="cw-step-rail" aria-hidden="true">
                          <span className={`cw-step-marker is-${step.status}`}>
                            {getStepMarker(step.status)}
                          </span>
                          {idx < activeTask.plan.length - 1 && (
                            <span className="cw-step-line" />
                          )}
                        </div>
                        <div className="cw-step-body">
                          <button
                            type="button"
                            className="cw-step-head"
                            onClick={() => toggleStepExpanded(step.id)}
                            aria-expanded={isExpanded}
                          >
                            <span className="cw-step-title">{step.title}</span>
                            {hasOutput && (
                              <Icon
                                name={
                                  isExpanded ? "chevron-down" : "chevron-right"
                                }
                                size={13}
                                className="cw-step-chevron"
                              />
                            )}
                          </button>
                          {isExpanded && hasOutput && (
                            <div className="cw-step-output">
                              <MarkdownRenderer content={step.output} />
                            </div>
                          )}
                        </div>
                      </li>
                    );
                  })}
                </ol>
                </details>
              </section>
            )}
          </div>
          )}

          {/* Pinned Steer Bar during Work phase */}
          {isWorkPhase && (
            <div className="cw-steer-dock">
              <form
                className="cw-steer-bar"
                onSubmit={(e) => void handleSendSteer(e)}
              >
                <input
                  type="text"
                  className="cw-steer-input"
                  value={steerDraft}
                  onChange={(e) => setSteerDraft(e.target.value)}
                  onKeyDown={handleSteerKeyDown}
                  placeholder="Add guidance for the next steps, e.g. “use sqlx instead of postgres”"
                  disabled={!isTauri || isSendingSteer}
                  aria-label="Steer next step"
                />
                <button
                  type="submit"
                  className="cw-steer-btn"
                  disabled={
                    !isTauri ||
                    isSendingSteer ||
                    steerDraft.trim().length === 0
                  }
                >
                  {isSendingSteer ? "Sending…" : "Send"}
                </button>
              </form>
            </div>
          )}
        </main>

        {/* Collapsible Right Context Drawer (CLOSED by default) */}
        <aside
          id="cw-context-drawer"
          className={`cw-drawer ${drawerOpen ? "is-open" : ""}`}
          aria-label="Task Details"
          aria-hidden={!drawerOpen}
        >
          <div className="cw-drawer-head">
            <span className="cw-drawer-title">Task Details</span>
            <button
              type="button"
              className="cw-icon-btn"
              onClick={() => setDrawerOpen(false)}
              aria-label="Close details"
            >
              <Icon name="x" size={14} />
            </button>
          </div>

          <div className="cw-drawer-body">
            <div className="cw-drawer-section">
              <span className="cw-drawer-label">Workspace</span>
              <code className="cw-drawer-path">
                {activeTask.workspace || "Current directory"}
              </code>
            </div>

            <div className="cw-drawer-section">
              <span className="cw-drawer-label">Agent &amp; Autonomy</span>
              <div className="cw-drawer-pills">
                <span className="pill is-muted">
                  <ProviderIcon providerId={activeTask.provider} size={12} />{" "}
                  {activeTask.provider}
                </span>
                {activeTask.model && (
                  <span className="pill is-muted cw-drawer-model-pill">
                    {activeTask.model}
                  </span>
                )}
                {activeTask.effort && (
                  <span className="pill is-accent cw-drawer-effort-pill">
                    Effort: {activeTask.effort}
                  </span>
                )}
                <span className="pill is-accent">
                  {getAutonomyLabel(activeTask.autonomy)}
                </span>
              </div>
            </div>

            <div className="cw-drawer-section">
              <span className="cw-drawer-label">Rules / Constraints</span>
              <p className="cw-drawer-text">
                {activeTask.constraints || "None specified"}
              </p>
            </div>

            <div className="cw-drawer-section">
              <span className="cw-drawer-label">
                Steering Log ({activeTask.steering.length})
              </span>
              {activeTask.steering.length > 0 ? (
                <ul className="cw-drawer-list">
                  {activeTask.steering.map((note, idx) => (
                    <li key={idx} className="cw-drawer-steer-item">
                      {note}
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="cw-drawer-empty">No steering notes yet.</p>
              )}
            </div>
          </div>

          <div className="cw-drawer-footer">
            <button
              type="button"
              className="cw-danger-btn"
              onClick={() => void handleDeleteTask()}
              disabled={!isTauri || isExecuting}
            >
              <Icon name="trash" size={13} />
              <span>Delete Task</span>
            </button>
          </div>
        </aside>
      </div>
    </div>
  );
}
