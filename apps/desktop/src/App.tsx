import { useCoworkRuns } from "./useCoworkRuns";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ChatView } from "./components/ChatView";
import { CompareView } from "./components/CompareView";
import { CoworkView } from "./components/CoworkView";
import { ModsView } from "./components/ModsView";
import { KnowledgeView } from "./components/KnowledgeView";
import { QuickAskModal } from "./components/QuickAskModal";
import { SettingsModal } from "./components/SettingsModal";
import { SettingsView } from "./components/SettingsView";
import { ConfirmHost } from "./components/ConfirmDialog";
import { ResearchView } from "./components/ResearchView";
import { Sidebar, type WorkspaceView } from "./components/Sidebar";
import { UsagePanel } from "./components/UsagePanel";
import { WorkbenchView } from "./components/WorkbenchView";
import {
  askLlmStream,
  autoTitleSession,
  cancelStream,
  createSession,
  deleteSession,
  exportSessionMarkdown,
  formatIpcError,
  respondPermission,
  getAppInfo,
  getConfig,
  getUsageSummary,
  initWorkspace,
  isTauriRuntime,
  listApiProviderStatus,
  listCoworkTasks,
  listMods,
  listProviderModels,
  listProviders,
  listSessions,
  listThemes,
  loadSessionMessages,
  openLocalFile,
  prepareResearchPrompt,
  renameSession,
  resolveFileMentions,
  saveLearning,
  searchRepoFiles,
  searchSessions,
  setActiveTheme,
  setUiSettings as saveUiSettings,
  sqlCheck,
  suggestLearnings,
} from "./ipc";
import {
  applyThemeToDocument,
  applyUiScale,
  DEFAULT_THEME_ID,
  FALLBACK_THEMES,
  resolveThemeId,
} from "./theme";
import { prefersDark, SYSTEM_DARK_QUERY, useMediaQuery } from "./useMediaQuery";
import { DEFAULT_UI_SETTINGS } from "./types";
import type {
  UiSettings,
  ApiProviderStatusDto,
  AppInfoDto,
  AttachmentDto,
  ChatMessageDto,
  ChatTurn,
  CitationChunk,
  CompareResultDto,
  CoworkTask,
  DetectedCliProvider,
  LearningProposal,
  ModSummaryDto,
  SessionSummary,
  ThemeDefinition,
  TurnMetrics,
  UsageDashboardDto,
  WikiAskContext,
  PermissionAnswer,
  PermissionPrompt,
} from "./types";
import { applyProviderActivity, settleActions } from "./components/ThinkingIndicator";

const SIDEBAR_COLLAPSED_KEY = "omegaz.sidebarCollapsed";
const WORKSPACES_KEY = "omegaz.workspaces";

function parseResearchArgs(raw: string): {
  source: string;
  question: string | null;
} {
  const trimmed = raw.trim();
  if (!trimmed) return { source: "", question: null };
  if (trimmed.startsWith('"') || trimmed.startsWith("'")) {
    const quote = trimmed[0];
    const endIdx = trimmed.indexOf(quote, 1);
    if (endIdx > 1) {
      const source = trimmed.slice(1, endIdx).trim();
      const rest = trimmed.slice(endIdx + 1).trim();
      return { source, question: rest.length > 0 ? rest : null };
    }
  }
  const spaceIdx = trimmed.search(/\s/);
  if (spaceIdx === -1) {
    return { source: trimmed, question: null };
  }
  const source = trimmed.slice(0, spaceIdx).trim();
  const rest = trimmed.slice(spaceIdx + 1).trim();
  return { source, question: rest.length > 0 ? rest : null };
}

function extractMentions(text: string): {
  modOverride: string | null;
  filePaths: string[];
} {
  let modOverride: string | null = null;
  const filePaths: string[] = [];
  const seen = new Set<string>();

  const mentionRegex = /(?:^|\s)@([^\s]+)/g;
  let match: RegExpExecArray | null;
  while ((match = mentionRegex.exec(text)) !== null) {
    const rawToken = match[1].replace(/[.,;:!?)]+$/, "");
    if (!rawToken) continue;
    if (rawToken.startsWith("mod:")) {
      const modName = rawToken.slice(4).trim();
      if (modName) {
        modOverride = modName;
      }
      continue;
    }
    if (!seen.has(rawToken)) {
      seen.add(rawToken);
      filePaths.push(rawToken);
    }
  }

  return { modOverride, filePaths };
}

export function App() {
  const isTauri = useMemo(() => isTauriRuntime(), []);

  const [activeTab, setActiveTab] = useState<WorkspaceView>("chat");
  const [isSettingsOpen, setIsSettingsOpen] = useState(false);
  // unsaved edits inside Settings (config draft or theme preview): closing asks first
  const [settingsDirty, setSettingsDirty] = useState(false);
  // bumped by ⌘, while Settings is open, so the shortcut closes through the same guard
  const [settingsCloseRequest, setSettingsCloseRequest] = useState(0);
  const isSettingsOpenRef = useRef(false);
  isSettingsOpenRef.current = isSettingsOpen;
  const [isQuickAskOpen, setIsQuickAskOpen] = useState(false);
  const [appInfo, setAppInfo] = useState<AppInfoDto | null>(null);
  const [providers, setProviders] = useState<DetectedCliProvider[]>([]);
  const [apiProviders, setApiProviders] = useState<ApiProviderStatusDto[]>([]);
  const [mods, setMods] = useState<ModSummaryDto[]>([]);
  const [modsRevision, setModsRevision] = useState(0);
  const [themes, setThemes] = useState<ThemeDefinition[]>(FALLBACK_THEMES);
  const [activeThemeId, setActiveThemeId] = useState<string>(DEFAULT_THEME_ID);
  // config `theme` (the manual choice) and `[ui]`; with follow_system_theme on, the
  // shown theme comes from ui.light_theme / ui.dark_theme instead
  const [savedThemeId, setSavedThemeId] = useState<string>(DEFAULT_THEME_ID);
  const [uiSettings, setUiSettingsState] = useState<UiSettings>(DEFAULT_UI_SETTINGS);
  const systemDark = useMediaQuery(SYSTEM_DARK_QUERY);
  const themeStateRef = useRef({ themes, savedThemeId, uiSettings, activeThemeId });
  themeStateRef.current = { themes, savedThemeId, uiSettings, activeThemeId };

  const [selectedProfile, setSelectedProfile] = useState<string | null>(null);
  // workspace folder per profile (kept on this machine only)
  const [workspaces, setWorkspaces] = useState<Record<string, string>>(() => {
    try {
      return JSON.parse(window.localStorage.getItem(WORKSPACES_KEY) ?? "{}");
    } catch {
      return {};
    }
  });
  useEffect(() => {
    try {
      window.localStorage.setItem(WORKSPACES_KEY, JSON.stringify(workspaces));
    } catch {
      // storage unavailable; the choice still works for this session
    }
  }, [workspaces]);
  const workspace = selectedProfile ? workspaces[selectedProfile] ?? null : null;
  const [providerOverride, setProviderOverride] = useState<string | null>(null);
  const [modelOverride, setModelOverride] = useState<string | null>(null);
  const [effortOverride, setEffortOverride] = useState<string | null>(null);
  const [availableModels, setAvailableModels] = useState<string[]>(["auto"]);
  const [selectedMod, setSelectedMod] = useState<string | null>(null);
  const [useRag, setUseRag] = useState(false);

  const [isRefreshing, setIsRefreshing] = useState(false);
  const [isInitializing, setIsInitializing] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [messages, setMessages] = useState<ChatTurn[]>([]);
  const [isSending, setIsSending] = useState(false);
  const [chatError, setChatError] = useState<string | null>(null);
  const activeRequestIdRef = useRef<string | null>(null);

  const [usageSummary, setUsageSummary] = useState<UsageDashboardDto | null>(
    null
  );
  const [isLoadingUsage, setIsLoadingUsage] = useState(false);

  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [activeSessionId, setActiveSessionId] = useState<string | null>(null);
  const [isLoadingSessions, setIsLoadingSessions] = useState(false);
  const [sessionSearchQuery, setSessionSearchQuery] = useState("");
  const [exportToast, setExportToast] = useState<string | null>(null);

  const [coworkTasks, setCoworkTasks] = useState<CoworkTask[]>([]);
  const [activeCoworkTaskId, setActiveCoworkTaskId] = useState<string | null>(
    null
  );
  const [coworkHandoffGoal, setCoworkHandoffGoal] = useState<string | null>(
    null
  );
  const [wikiContext, setWikiContext] = useState<WikiAskContext | null>(null);
  const sessionsRef = useRef<SessionSummary[]>([]);
  const sessionSearchQueryRef = useRef("");

  useEffect(() => {
    sessionsRef.current = sessions;
  }, [sessions]);

  useEffect(() => {
    sessionSearchQueryRef.current = sessionSearchQuery;
  }, [sessionSearchQuery]);

  useEffect(() => {
    if (!exportToast) return;
    const timer = window.setTimeout(() => setExportToast(null), 6000);
    return () => window.clearTimeout(timer);
  }, [exportToast]);

  const [autoSuggestOnNewChat, setAutoSuggestOnNewChat] = useState(false);
  const [autoLearnOpen, setAutoLearnOpen] = useState(false);
  const [autoLearnLoading, setAutoLearnLoading] = useState(false);
  const [autoLearnError, setAutoLearnError] = useState<string | null>(null);
  const [autoLearnProposals, setAutoLearnProposals] = useState<
    LearningProposal[]
  >([]);
  const [pendingResetAction, setPendingResetAction] = useState<
    "new-chat" | "clear" | null
  >(null);

  const loadUsageSummary = useCallback(async () => {
    if (!isTauri) return;
    setIsLoadingUsage(true);
    try {
      const summary = await getUsageSummary(14);
      setUsageSummary(summary);
    } catch {
      // Non-fatal if usage.db is not yet populated
    } finally {
      setIsLoadingUsage(false);
    }
  }, [isTauri]);

  const loadProfileSessions = useCallback(
    async (profile: string | null, queryOverride?: string) => {
      if (!isTauri || !profile) {
        setSessions([]);
        return;
      }
      const effectiveQuery =
        queryOverride !== undefined
          ? queryOverride
          : sessionSearchQueryRef.current;
      const trimmed = effectiveQuery.trim();
      setIsLoadingSessions(true);
      try {
        const list =
          trimmed.length > 0
            ? await searchSessions(profile, trimmed)
            : await listSessions(profile);
        setSessions(list);
      } catch {
        // Non-fatal if session store is not yet populated
        setSessions([]);
      } finally {
        setIsLoadingSessions(false);
      }
    },
    [isTauri]
  );

  const loadWorkspaceData = useCallback(async () => {
    if (!isTauri) return;
    setIsRefreshing(true);
    setLoadError(null);

    try {
      const [
        info,
        detectedProviders,
        detectedApiProviders,
        detectedMods,
        loadedThemes,
        cfg,
      ] = await Promise.all([
        getAppInfo(),
        listProviders(),
        listApiProviderStatus(),
        listMods(),
        listThemes().catch(() => FALLBACK_THEMES),
        getConfig().catch(() => null),
      ]);

      setAppInfo(info);
      setProviders(detectedProviders);
      setApiProviders(detectedApiProviders);
      setMods(detectedMods);

      const effectiveThemes =
        loadedThemes.length > 0 ? loadedThemes : FALLBACK_THEMES;
      setThemes(effectiveThemes);

      const loadedUi: UiSettings = { ...DEFAULT_UI_SETTINGS, ...(cfg?.ui ?? {}) };
      setUiSettingsState(loadedUi);
      setSavedThemeId(cfg?.theme || DEFAULT_THEME_ID);
      const desiredThemeId = resolveThemeId(cfg?.theme || DEFAULT_THEME_ID, loadedUi, prefersDark());
      const matchedTheme =
        effectiveThemes.find((t) => t.id === desiredThemeId) ??
        effectiveThemes.find((t) => t.id === DEFAULT_THEME_ID) ??
        effectiveThemes[0];

      if (matchedTheme) {
        setActiveThemeId(matchedTheme.id);
        applyThemeToDocument(matchedTheme);
      }

      setSelectedProfile((prev) => {
        if (prev && info.profiles.some((p) => p.name === prev)) {
          return prev;
        }
        return info.default_profile || info.profiles[0]?.name || null;
      });

      setSelectedMod((prev) =>
        prev && detectedMods.some((m) => m.name === prev) ? prev : null
      );
      setModsRevision((rev) => rev + 1);
    } catch (err) {
      setLoadError(formatIpcError(err));
    } finally {
      setIsRefreshing(false);
    }
  }, [isTauri]);

  useEffect(() => {
    void loadWorkspaceData();
    void loadUsageSummary();
  }, [loadWorkspaceData, loadUsageSummary]);

  const loadProfileCoworkTasks = useCallback(
    async (profile: string | null) => {
      if (!isTauri || !profile) {
        setCoworkTasks([]);
        return;
      }
      try {
        const list = await listCoworkTasks(profile);
        setCoworkTasks(list);
      } catch {
        setCoworkTasks([]);
      }
    },
    [isTauri]
  );

  useEffect(() => {
    void loadProfileSessions(selectedProfile);
    void loadProfileCoworkTasks(selectedProfile);
  }, [loadProfileSessions, loadProfileCoworkTasks, selectedProfile]);

  const resetAutoLearnState = useCallback(() => {
    setAutoLearnOpen(false);
    setAutoLearnLoading(false);
    setAutoLearnError(null);
    setAutoLearnProposals([]);
    setPendingResetAction(null);
  }, []);

  const executeClearChat = useCallback(() => {
    setMessages([]);
    setActiveSessionId(null);
    setChatError(null);
    setWikiContext(null);
    resetAutoLearnState();
  }, [resetAutoLearnState]);

  const executeNewChat = useCallback(async () => {
    setActiveTab("chat");
    setMessages([]);
    setChatError(null);
    setWikiContext(null);
    resetAutoLearnState();
    if (!isTauri || !selectedProfile) {
      setActiveSessionId(null);
      return;
    }
    try {
      const id = await createSession(selectedProfile, "New Chat");
      setActiveSessionId(id);
      void loadProfileSessions(selectedProfile);
    } catch (err) {
      setActiveSessionId(null);
      setChatError(formatIpcError(err));
    }
  }, [isTauri, loadProfileSessions, resetAutoLearnState, selectedProfile]);

  const handleAskAiAboutPage = useCallback(
    async (ctx: WikiAskContext) => {
      setActiveTab("chat");
      setMessages([]);
      setChatError(null);
      resetAutoLearnState();
      setWikiContext(ctx);
      setUseRag(true);
      if (!isTauri || !selectedProfile) {
        setActiveSessionId(null);
        return;
      }
      try {
        const title = `Wiki: ${ctx.title}`.slice(0, 80);
        const id = await createSession(selectedProfile, title);
        setActiveSessionId(id);
        void loadProfileSessions(selectedProfile);
      } catch (err) {
        setActiveSessionId(null);
        setChatError(formatIpcError(err));
      }
    },
    [isTauri, loadProfileSessions, resetAutoLearnState, selectedProfile]
  );

  const triggerAutoLearn = useCallback(
    async (pendingAction: "new-chat" | "clear" | null = null) => {
      if (!isTauri || isSending || messages.length < 2) {
        if (pendingAction === "new-chat") {
          await executeNewChat();
        } else if (pendingAction === "clear") {
          executeClearChat();
        }
        return;
      }

      const trimmedModelOverride =
        modelOverride && modelOverride.trim().length > 0
          ? modelOverride.trim()
          : null;
      const effectiveModel =
        trimmedModelOverride ??
        (providerOverride
          ? availableModels[0] ?? "auto"
          : appInfo?.profiles.find((p) => p.name === selectedProfile)?.model ??
            appInfo?.profiles[0]?.model ??
            "auto");

      setActiveTab("chat");
      setAutoLearnOpen(true);
      setAutoLearnLoading(true);
      setAutoLearnError(null);
      setPendingResetAction(pendingAction);

      try {
        const payloadMessages: ChatMessageDto[] = messages.map((m) => ({
          role: m.role,
          content: m.content,
          attachments: m.attachments ?? [],
        }));
        const proposals = await suggestLearnings({
          profile: selectedProfile ?? "",
          provider_override: providerOverride,
          model_override: effectiveModel,
          messages: payloadMessages,
        });
        setAutoLearnProposals(proposals);
        if (proposals.length === 0 && pendingAction !== null) {
          if (pendingAction === "new-chat") {
            await executeNewChat();
          } else {
            executeClearChat();
          }
        }
      } catch (err) {
        setAutoLearnError(formatIpcError(err));
        setAutoLearnProposals([]);
      } finally {
        setAutoLearnLoading(false);
      }
    },
    [
      appInfo,
      availableModels,
      executeClearChat,
      executeNewChat,
      isSending,
      isTauri,
      messages,
      modelOverride,
      providerOverride,
      selectedProfile,
    ]
  );

  const handleSelectProfile = (profileName: string) => {
    if (profileName === selectedProfile) return;
    setSelectedProfile(profileName);
    setProviderOverride(null);
    setModelOverride(null);
    setEffortOverride(null);
    setActiveSessionId(null);
    setActiveCoworkTaskId(null);
    setSessionSearchQuery("");
    sessionSearchQueryRef.current = "";
    setMessages([]);
    setChatError(null);
    resetAutoLearnState();
  };

  const handleCoworkTaskUpserted = useCallback((task: CoworkTask) => {
    setCoworkTasks((prev) => {
      const idx = prev.findIndex((t) => t.id === task.id);
      if (idx === -1) {
        return [task, ...prev];
      }
      const next = [...prev];
      next[idx] = task;
      return next.sort((a, b) => b.updated_at - a.updated_at);
    });
  }, []);

  // Cowork runs live in the Rust runner; follow them here so they survive page switches
  const coworkRuns = useCoworkRuns(isTauri, (task) => {
    // a run of another profile's task keeps going, but doesn't belong in this list
    if (!selectedProfile || task.profile === selectedProfile) handleCoworkTaskUpserted(task);
  });

  const handleCoworkTaskDeleted = useCallback((taskId: string) => {
    setCoworkTasks((prev) => prev.filter((t) => t.id !== taskId));
    setActiveCoworkTaskId((prev) => (prev === taskId ? null : prev));
  }, []);

  const handleHandoffToCowork = useCallback(() => {
    const recent = messages.slice(-6);
    const contextLines = recent.map((m) => {
      const speaker = m.role === "user" ? "User" : "Assistant";
      const snippet =
        m.content.length > 500
          ? `${m.content.slice(0, 497)}…`
          : m.content;
      return `${speaker}: ${snippet}`;
    });
    const handoffText =
      contextLines.length > 0
        ? `Continue from chat conversation:\n\n${contextLines.join("\n\n")}`
        : "";
    setCoworkHandoffGoal(handoffText);
    setActiveCoworkTaskId(null);
    setActiveTab("cowork");
  }, [messages]);

  const handleSearchSessions = useCallback(
    (query: string) => {
      setSessionSearchQuery(query);
      sessionSearchQueryRef.current = query;
      void loadProfileSessions(selectedProfile, query);
    },
    [loadProfileSessions, selectedProfile]
  );

  const handleRenameSession = useCallback(
    async (sessionId: string, title: string) => {
      if (!isTauri || !selectedProfile) return;
      const trimmed = title.trim();
      if (!trimmed) return;
      try {
        await renameSession(selectedProfile, sessionId, trimmed);
        void loadProfileSessions(selectedProfile);
      } catch (err) {
        setLoadError(formatIpcError(err));
      }
    },
    [isTauri, loadProfileSessions, selectedProfile]
  );

  const handleExportSession = useCallback(
    async (sessionId: string) => {
      if (!isTauri || !selectedProfile) return;
      try {
        const exported = await exportSessionMarkdown(selectedProfile, sessionId);
        setExportToast(exported.path);
      } catch (err) {
        setLoadError(formatIpcError(err));
      }
    },
    [isTauri, selectedProfile]
  );

  const handleDeleteSession = useCallback(
    async (sessionId: string) => {
      if (!isTauri || !selectedProfile) return;
      try {
        await deleteSession(selectedProfile, sessionId);
        if (activeSessionId === sessionId) {
          setActiveSessionId(null);
          setMessages([]);
          setChatError(null);
          resetAutoLearnState();
        }
        void loadProfileSessions(selectedProfile);
      } catch (err) {
        setLoadError(formatIpcError(err));
      }
    },
    [
      activeSessionId,
      isTauri,
      loadProfileSessions,
      resetAutoLearnState,
      selectedProfile,
    ]
  );

  const handleContinueFromCompare = useCallback(
    (
      providerId: string,
      promptText: string,
      replyText: string,
      result: CompareResultDto
    ) => {
      const now = Date.now();
      const userTurn: ChatTurn = {
        id: `compare-user-${now}`,
        role: "user",
        content: promptText,
        redactions: result.redactions > 0 ? result.redactions : undefined,
        createdAt: now,
      };
      const assistantTurn: ChatTurn = {
        id: `compare-assistant-${now}`,
        role: "assistant",
        content: replyText,
        provider: result.provider || providerId,
        model: result.model || "auto",
        metrics: result.metrics ?? undefined,
        createdAt: now + 1,
      };
      setProviderOverride(providerId);
      setModelOverride(
        result.model && result.model !== "auto" ? result.model : null
      );
      setEffortOverride(null);
      setActiveSessionId(null);
      setMessages([userTurn, assistantTurn]);
      setChatError(null);
      resetAutoLearnState();
      setActiveTab("chat");
    },
    [resetAutoLearnState]
  );

  const handleOpenFromQuickAsk = useCallback(
    (
      providerId: string | null,
      promptText: string,
      replyText: string,
      metrics?: TurnMetrics
    ) => {
      const now = Date.now();
      const turns: ChatTurn[] = [
        {
          id: `quick-user-${now}`,
          role: "user",
          content: promptText,
          redactions:
            metrics && metrics.redactions > 0 ? metrics.redactions : undefined,
          createdAt: now,
        },
      ];
      if (replyText.length > 0) {
        turns.push({
          id: `quick-assistant-${now}`,
          role: "assistant",
          content: replyText,
          provider: metrics?.provider ?? providerId ?? undefined,
          model: metrics?.model ?? undefined,
          metrics,
          createdAt: now + 1,
        });
      }
      if (providerId) {
        setProviderOverride(providerId);
        setModelOverride(null);
        setEffortOverride(null);
      }
      setActiveSessionId(null);
      setMessages(turns);
      setChatError(null);
      resetAutoLearnState();
      setActiveTab("chat");
    },
    [resetAutoLearnState]
  );

  const handleNewChat = async () => {
    if (
      autoSuggestOnNewChat &&
      isTauri &&
      !isSending &&
      messages.length >= 2 &&
      !autoLearnOpen
    ) {
      await triggerAutoLearn("new-chat");
      return;
    }
    await executeNewChat();
  };

  const handleClearChat = () => {
    if (
      autoSuggestOnNewChat &&
      isTauri &&
      !isSending &&
      messages.length >= 2 &&
      !autoLearnOpen
    ) {
      void triggerAutoLearn("clear");
      return;
    }
    executeClearChat();
  };

  const handleProceedReset = () => {
    const action = pendingResetAction;
    if (action === "new-chat") {
      void executeNewChat();
    } else if (action === "clear") {
      executeClearChat();
    } else {
      resetAutoLearnState();
    }
  };

  const handleSelectSession = async (sessionId: string) => {
    if (!isTauri || !selectedProfile) return;
    setActiveTab("chat");
    setActiveSessionId(sessionId);
    setChatError(null);
    setWikiContext(null);
    try {
      const loaded = await loadSessionMessages(selectedProfile, sessionId);
      const now = Date.now();
      const turns: ChatTurn[] = loaded.map((m, idx) => ({
        id: `loaded-${sessionId}-${idx}`,
        role: m.role,
        content: m.content,
        attachments: m.attachments ?? [],
        createdAt: now + idx,
      }));
      setMessages(turns);
    } catch (err) {
      setChatError(formatIpcError(err));
    }
  };

  const handleInitWorkspace = async () => {
    if (!isTauri || isInitializing) return;
    setIsInitializing(true);
    setLoadError(null);
    try {
      const info = await initWorkspace();
      setAppInfo(info);
      setSelectedProfile(info.default_profile || info.profiles[0]?.name || null);
      const [
        detectedProviders,
        detectedApiProviders,
        detectedMods,
        loadedThemes,
        cfg,
      ] = await Promise.all([
        listProviders(),
        listApiProviderStatus(),
        listMods(),
        listThemes().catch(() => FALLBACK_THEMES),
        getConfig().catch(() => null),
      ]);
      setProviders(detectedProviders);
      setApiProviders(detectedApiProviders);
      setMods(detectedMods);
      const effectiveThemes =
        loadedThemes.length > 0 ? loadedThemes : FALLBACK_THEMES;
      setThemes(effectiveThemes);
      const loadedUi: UiSettings = { ...DEFAULT_UI_SETTINGS, ...(cfg?.ui ?? {}) };
      setUiSettingsState(loadedUi);
      setSavedThemeId(cfg?.theme || DEFAULT_THEME_ID);
      const desiredThemeId = resolveThemeId(cfg?.theme || DEFAULT_THEME_ID, loadedUi, prefersDark());
      const matchedTheme =
        effectiveThemes.find((t) => t.id === desiredThemeId) ??
        effectiveThemes[0];
      if (matchedTheme) {
        setActiveThemeId(matchedTheme.id);
        applyThemeToDocument(matchedTheme);
      }
    } catch (err) {
      setLoadError(formatIpcError(err));
    } finally {
      setIsInitializing(false);
    }
  };

  const activeProfile = useMemo(() => {
    if (!appInfo) return null;
    return (
      appInfo.profiles.find((p) => p.name === selectedProfile) ??
      appInfo.profiles[0] ??
      null
    );
  }, [appInfo, selectedProfile]);

  const handleAnswerPermission = useCallback(
    async (turnId: string, promptId: string, answer: PermissionAnswer) => {
      const patch = (state: PermissionPrompt["state"], error: string | null = null) =>
        setMessages((prev) =>
          prev.map((turn) =>
            turn.id === turnId
              ? {
                  ...turn,
                  permissions: turn.permissions?.map((p) =>
                    p.id === promptId ? { ...p, state, error } : p
                  ),
                }
              : turn
          )
        );
      patch("sending");
      try {
        await respondPermission(promptId, answer);
        patch(answer === "deny" ? "denied" : answer === "always" ? "always" : "allowed");
      } catch (err) {
        patch("expired", formatIpcError(err));
      }
    },
    []
  );

  const handleStopStreaming = useCallback(async () => {
    const reqId = activeRequestIdRef.current;
    if (!isTauri || !reqId) return;
    try {
      await cancelStream(reqId);
    } catch {
      // Stream may have already completed
    }
  }, [isTauri]);

  const handleSendMessage = async (
    content: string,
    attachments: AttachmentDto[] = []
  ) => {
    if (!isTauri || isSending) return;

    const trimmed = content.trim();
    if (!trimmed && attachments.length === 0) return;

    const now = Date.now();
    const userTurn: ChatTurn = {
      id: `user-${now}-${Math.random().toString(36).slice(2, 7)}`,
      role: "user",
      content: trimmed,
      attachments: attachments.length > 0 ? attachments : undefined,
      createdAt: now,
    };

    // 1. Local slash command: /sql <query> (0 LLM tokens)
    if (attachments.length === 0 && (trimmed === "/sql" || trimmed.startsWith("/sql "))) {
      const sqlQuery = trimmed.slice(4).trim();
      if (!sqlQuery) {
        setChatError("Usage: /sql <SQL query>");
        return;
      }
      setChatError(null);
      setIsSending(true);
      try {
        const result = await sqlCheck(sqlQuery);
        const assistantTurn: ChatTurn = {
          id: `assistant-${now}-${Math.random().toString(36).slice(2, 7)}`,
          role: "assistant",
          content: result.allowed
            ? "SQL AST Guard: Query passed read-only safety validation."
            : "SQL AST Guard: Query was blocked.",
          provider: "sql-ast-guard",
          model: "local (0 tokens)",
          sqlCheckResult: result,
          createdAt: now + 1,
        };
        setMessages((prev) => [...prev, userTurn, assistantTurn]);
      } catch (err) {
        setChatError(formatIpcError(err));
      } finally {
        setIsSending(false);
      }
      return;
    }

    // 2. Local slash command: /search <query> (0 LLM tokens)
    if (attachments.length === 0 && (trimmed === "/search" || trimmed.startsWith("/search "))) {
      const searchQuery = trimmed.slice(7).trim();
      if (!searchQuery) {
        setChatError("Usage: /search <query>");
        return;
      }
      setChatError(null);
      setIsSending(true);
      try {
        const matches = await searchRepoFiles(searchQuery, 20, workspace);
        const assistantTurn: ChatTurn = {
          id: `assistant-${now}-${Math.random().toString(36).slice(2, 7)}`,
          role: "assistant",
          content:
            matches.length > 0
              ? `Found ${matches.length} ${
                  matches.length === 1 ? "match" : "matches"
                } for "${searchQuery}".`
              : `No workspace matches found for "${searchQuery}".`,
          provider: "repo-search",
          model: "local (0 tokens)",
          searchMatches: matches,
          createdAt: now + 1,
        };
        setMessages((prev) => [...prev, userTurn, assistantTurn]);
      } catch (err) {
        setChatError(formatIpcError(err));
      } finally {
        setIsSending(false);
      }
      return;
    }

    // 3. Local slash command: /learn <title> | <content> (0 LLM tokens)
    if (attachments.length === 0 && (trimmed === "/learn" || trimmed.startsWith("/learn "))) {
      const rest = trimmed.slice(6).trim();
      const sepIdx = rest.indexOf("|");
      const title = sepIdx >= 0 ? rest.slice(0, sepIdx).trim() : "";
      const learnContent = sepIdx >= 0 ? rest.slice(sepIdx + 1).trim() : "";
      if (!title || !learnContent) {
        setChatError("Usage: /learn <title> | <content>");
        return;
      }
      setChatError(null);
      setIsSending(true);
      try {
        const savedPath = await saveLearning({
          profile: selectedProfile ?? "",
          title,
          content: learnContent,
          tags: selectedMod ? [selectedMod] : [],
        });
        const assistantTurn: ChatTurn = {
          id: `assistant-${now}-${Math.random().toString(36).slice(2, 7)}`,
          role: "assistant",
          content: `Saved learning note "${title}" to ${savedPath}`,
          provider: "memory",
          model: "local /learn",
          citations: [
            {
              id: 1,
              source: savedPath,
              location: title,
              excerpt: learnContent.slice(0, 200),
            },
          ],
          createdAt: now + 1,
        };
        setMessages((prev) => [...prev, userTurn, assistantTurn]);
      } catch (err) {
        setChatError(formatIpcError(err));
      } finally {
        setIsSending(false);
      }
      return;
    }

    const isResearchCmd =
      attachments.length === 0 &&
      (trimmed === "/research" || trimmed.startsWith("/research "));
    if (isResearchCmd) {
      const { source } = parseResearchArgs(trimmed.slice(9));
      if (!source) {
        setChatError("Usage: /research <url|file> [question]");
        return;
      }
    }

    const requestId = `req-${now}-${Math.random().toString(36).slice(2, 7)}`;
    activeRequestIdRef.current = requestId;

    const trimmedModelOverride =
      modelOverride && modelOverride.trim().length > 0
        ? modelOverride.trim()
        : null;
    const effectiveModel =
      trimmedModelOverride ??
      (providerOverride
        ? availableModels[0] ?? "auto"
        : activeProfile?.model ?? "auto");
    const effectiveProviderName =
      providerOverride ?? activeProfile?.provider ?? "agy-cli";

    const assistantTurnId = `assistant-${now}-${Math.random()
      .toString(36)
      .slice(2, 7)}`;
    const liveAssistantTurn: ChatTurn = {
      id: assistantTurnId,
      role: "assistant",
      content: "",
      provider: effectiveProviderName,
      model: effectiveModel,
      steps: [],
      isStreaming: true,
      createdAt: now + 1,
    };

    const historyWithUser = [...messages, userTurn];

    setMessages([...historyWithUser, liveAssistantTurn]);
    setChatError(null);
    setIsSending(true);

    try {
      let effectiveModName = selectedMod;
      let finalUserPrompt = trimmed;
      let attachedCitations: CitationChunk[] | undefined;

      if (isResearchCmd) {
        const { source, question } = parseResearchArgs(trimmed.slice(9));
        const research = await prepareResearchPrompt(source, question);
        finalUserPrompt = research.prompt;
        if (research.chunks.length > 0) {
          attachedCitations = research.chunks;
        }
      } else {
        const { modOverride, filePaths } = extractMentions(trimmed);
        if (modOverride) {
          effectiveModName = modOverride;
        }
        if (filePaths.length > 0) {
          const resolved = await resolveFileMentions(filePaths, workspace);
          if (resolved.length > 0) {
            const contextBlocks = resolved.map(
              (f, idx) =>
                `--- [${idx + 1}] ${f.path}${
                  f.truncated ? " (truncated)" : ""
                } ---\n${f.content}`
            );
            finalUserPrompt = `[Attached workspace files]\n${contextBlocks.join(
              "\n\n"
            )}\n---\n\n${trimmed}`;
            attachedCitations = resolved.map((f, idx) => ({
              id: idx + 1,
              source: f.abs_path || f.path,
              location: f.truncated ? `${f.path} (truncated)` : f.path,
              excerpt: f.content.slice(0, 220),
            }));
          }
        }
      }

      if (wikiContext) {
        const excerpt = wikiContext.body.trim().slice(0, 6000);
        const projectsLine =
          wikiContext.projects.length > 0
            ? `Projects: ${wikiContext.projects.join(", ")}\n`
            : "";
        finalUserPrompt = `Using the wiki page "${wikiContext.title}" (@${wikiContext.relPath}):\n${projectsLine}\n${excerpt}\n\nQuestion: ${finalUserPrompt}`;
        attachedCitations = [
          ...(attachedCitations ?? []),
          {
            id: (attachedCitations?.length ?? 0) + 1,
            source: wikiContext.relPath,
            location: wikiContext.title,
            excerpt: excerpt.slice(0, 220),
          },
        ];
        setWikiContext(null);
      }

      if (attachedCitations && attachedCitations.length > 0) {
        const nextCitations = attachedCitations;
        setMessages((prev) =>
          prev.map((turn) =>
            turn.id === assistantTurnId
              ? { ...turn, citations: nextCitations }
              : turn
          )
        );
      }

      const payloadMessages: ChatMessageDto[] = historyWithUser.map(
        (m, idx) => ({
          role: m.role,
          content:
            idx === historyWithUser.length - 1 ? finalUserPrompt : m.content,
          attachments: m.attachments ?? [],
        })
      );

      let sessionId = activeSessionId;
      let createdInitialTitle: string | null = null;
      if (!sessionId && selectedProfile) {
        try {
          const rawTitle =
            trimmed || attachments[0]?.name || "Attachment";
          const title =
            rawTitle.length > 48 ? `${rawTitle.slice(0, 45)}…` : rawTitle;
          sessionId = await createSession(selectedProfile, title);
          createdInitialTitle = title;
          setActiveSessionId(sessionId);
        } catch {
          sessionId = null;
        }
      }

      await askLlmStream(
        {
          profile: selectedProfile ?? "",
          mod_name: effectiveModName,
          provider_override: providerOverride,
          model_override: effectiveModel,
          effort_override: effortOverride,
          messages: payloadMessages,
          use_rag: useRag,
          workspace,
          session_id: sessionId,
        },
        requestId,
        (ev) => {
          switch (ev.event) {
            case "activity":
              setMessages((prev) =>
                prev.map((turn) =>
                  turn.id === assistantTurnId
                    ? { ...turn, actions: applyProviderActivity(turn.actions, ev.data) }
                    : turn
                )
              );
              break;

            case "status":
              setMessages((prev) =>
                prev.map((turn) =>
                  turn.id === assistantTurnId
                    ? { ...turn, activity: ev.data }
                    : turn
                )
              );
              break;

            case "token":
              setMessages((prev) =>
                prev.map((turn) =>
                  turn.id === assistantTurnId
                    ? {
                        ...turn,
                        content: turn.content + ev.data.text,
                        activity: null,
                      }
                    : turn
                )
              );
              break;

            case "step":
              setMessages((prev) =>
                prev.map((turn) =>
                  turn.id === assistantTurnId
                    ? {
                        ...turn,
                        steps: [...(turn.steps ?? []), ev.data],
                      }
                    : turn
                )
              );
              break;

            case "permissionRequest":
              setMessages((prev) =>
                prev.map((turn) =>
                  turn.id === assistantTurnId
                    ? {
                        ...turn,
                        activity: null,
                        permissions: [
                          ...(turn.permissions ?? []),
                          { ...ev.data, state: "pending" },
                        ],
                      }
                    : turn
                )
              );
              break;

            case "permissionAuto":
              setMessages((prev) =>
                prev.map((turn) =>
                  turn.id === assistantTurnId
                    ? {
                        ...turn,
                        permissions: [
                          ...(turn.permissions ?? []),
                          {
                            id: `auto-${Date.now()}-${turn.permissions?.length ?? 0}`,
                            provider: "",
                            tool: ev.data.tool,
                            detail: ev.data.detail,
                            description: null,
                            input: null,
                            alwaysLabel: null,
                            state: "auto",
                          },
                        ],
                      }
                    : turn
                )
              );
              break;

            case "pendingApproval":
              setMessages((prev) =>
                prev.map((turn) =>
                  turn.id === assistantTurnId
                    ? { ...turn, pending_tool_call: ev.data }
                    : turn
                )
              );
              break;

            case "done": {
              const res = ev.data;
              const redactionCount = res.metrics?.redactions ?? 0;
              setMessages((prev) =>
                prev.map((turn) => {
                  if (turn.id === assistantTurnId) {
                    return {
                      ...turn,
                      content: res.text,
                      provider: res.provider,
                      model: res.model,
                      tools_used: res.tools_used ?? [],
                      rag_hits: res.rag_hits ?? [],
                      steps:
                        res.steps && res.steps.length > 0
                          ? res.steps
                          : turn.steps ?? [],
                      pending_tool_call:
                        res.pending_tool_call ??
                        turn.pending_tool_call ??
                        null,
                      metrics: res.metrics,
                      actions: settleActions(turn.actions),
                      permissions: expirePrompts(turn.permissions),
                      isStreaming: false,
                    };
                  }
                  if (turn.id === userTurn.id && redactionCount > 0) {
                    return {
                      ...turn,
                      redactions: redactionCount,
                    };
                  }
                  return turn;
                })
              );
              void loadUsageSummary();
              if (selectedProfile) {
                void loadProfileSessions(selectedProfile);
              }

              // Background auto-title after first assistant reply if title is still default/raw
              if (
                historyWithUser.length === 1 &&
                sessionId &&
                selectedProfile &&
                res.text.trim().length > 0
              ) {
                const existingSession = sessionsRef.current.find(
                  (s) => s.id === sessionId
                );
                const currentTitle =
                  createdInitialTitle ?? existingSession?.title ?? "New Chat";
                const rawTruncated =
                  trimmed.length > 48 ? `${trimmed.slice(0, 45)}…` : trimmed;
                const shouldAutoTitle =
                  currentTitle === "New Chat" ||
                  currentTitle === trimmed ||
                  currentTitle === rawTruncated;

                if (shouldAutoTitle) {
                  void autoTitleSession({
                    profile: selectedProfile,
                    session_id: sessionId,
                    provider_override: providerOverride,
                    model_override: effectiveModel,
                    user_message: trimmed,
                    assistant_message: res.text,
                  })
                    .then(() => {
                      void loadProfileSessions(selectedProfile);
                    })
                    .catch(() => {
                      // Non-fatal background auto-title failure
                    });
                }
              }
              break;
            }

            case "cancelled":
              setMessages((prev) =>
                prev.map((turn) =>
                  turn.id === assistantTurnId
                    ? {
                        ...turn,
                        isStreaming: false,
                        wasCancelled: true,
                        permissions: expirePrompts(turn.permissions),
                      }
                    : turn
                )
              );
              break;

            case "error":
              setChatError(ev.data.message);
              setMessages((prev) =>
                prev.map((turn) =>
                  turn.id === assistantTurnId
                    ? {
                        ...turn,
                        isStreaming: false,
                        permissions: expirePrompts(turn.permissions),
                      }
                    : turn
                )
              );
              break;
          }
        }
      );
    } catch (err) {
      setChatError(formatIpcError(err));
      setMessages((prev) =>
        prev
          .map((turn) =>
            turn.id === assistantTurnId ? { ...turn, isStreaming: false } : turn
          )
          .filter(
            (turn) =>
              turn.id !== assistantTurnId ||
              turn.content.length > 0 ||
              (turn.steps && turn.steps.length > 0) ||
              Boolean(turn.pending_tool_call)
          )
      );
    } finally {
      if (activeRequestIdRef.current === requestId) {
        activeRequestIdRef.current = null;
      }
      setMessages((prev) =>
        prev.map((turn) =>
          turn.id === assistantTurnId && turn.isStreaming
            ? { ...turn, isStreaming: false }
            : turn
        )
      );
      setIsSending(false);
    }
  };

  const effectiveProvider =
    providerOverride ?? activeProfile?.provider ?? "agy-cli";

  useEffect(() => {
    let cancelled = false;
    if (!isTauri) {
      setAvailableModels(["auto"]);
      return;
    }
    void listProviderModels(effectiveProvider)
      .then((list) => {
        if (!cancelled) {
          setAvailableModels(list.length > 0 ? list : ["auto"]);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setAvailableModels(["auto"]);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [effectiveProvider, isTauri]);

  const handleSelectProvider = (nextProvider: string | null) => {
    setProviderOverride(nextProvider);
    setModelOverride(null);
    setEffortOverride(null);
  };

  const handleUiSettingsChange = useCallback(
    async (next: UiSettings) => {
      setUiSettingsState(next);
      if (!isTauri) return;
      try {
        const updatedCfg = await saveUiSettings(next);
        if (updatedCfg.ui) setUiSettingsState({ ...DEFAULT_UI_SETTINGS, ...updatedCfg.ui });
      } catch (err) {
        setLoadError(formatIpcError(err));
      }
    },
    [isTauri]
  );

  const handleSelectTheme = useCallback(
    async (theme: ThemeDefinition) => {
      const { uiSettings: ui } = themeStateRef.current;
      if (ui.follow_system_theme) {
        // following the OS: a light theme fills the light slot, a dark one the dark slot
        const slot = theme.mode === "light" ? "light_theme" : "dark_theme";
        // shown right away only when it matches the current OS appearance
        if ((theme.mode === "light") === !prefersDark()) {
          setActiveThemeId(theme.id);
          applyThemeToDocument(theme);
        } else {
          const currentActive = themeStateRef.current.themes.find(
            (t) => t.id === themeStateRef.current.activeThemeId
          );
          if (currentActive) applyThemeToDocument(currentActive);
        }
        await handleUiSettingsChange({ ...ui, [slot]: theme.id });
        return;
      }
      setActiveThemeId(theme.id);
      setSavedThemeId(theme.id);
      applyThemeToDocument(theme);
      if (!isTauri) return;
      try {
        const updatedCfg = await setActiveTheme(theme.id);
        if (updatedCfg.theme) {
          setActiveThemeId(updatedCfg.theme);
          setSavedThemeId(updatedCfg.theme);
        }
      } catch (err) {
        setLoadError(formatIpcError(err));
      }
    },
    [isTauri, handleUiSettingsChange]
  );

  // Follow-system on/off, the OS switching appearance, or a new light/dark pick: show the
  // theme that now applies. Reads the rest from a ref so a Settings preview isn't clobbered
  // by unrelated re-renders.
  useEffect(() => {
    const { themes: list, savedThemeId: saved, uiSettings: ui, activeThemeId: shown } =
      themeStateRef.current;
    const wantedId = resolveThemeId(saved, ui, systemDark);
    if (wantedId === shown) return;
    const wanted = list.find((t) => t.id === wantedId);
    if (!wanted) return;
    setActiveThemeId(wanted.id);
    applyThemeToDocument(wanted);
  }, [
    systemDark,
    uiSettings.follow_system_theme,
    uiSettings.light_theme,
    uiSettings.dark_theme,
  ]);

  useEffect(() => {
    void applyUiScale(uiSettings.ui_scale, isTauri);
  }, [uiSettings.ui_scale, isTauri]);

  // styles.css picks --content-max from this attribute
  useEffect(() => {
    document.documentElement.dataset.contentWidth = uiSettings.content_width;
  }, [uiSettings.content_width]);

  // Closing Settings drops any unsaved theme preview: the app goes back to the saved theme
  // instead of looking customised until the next launch.
  const closeSettings = useCallback(() => {
    setIsSettingsOpen(false);
    setSettingsDirty(false);
    const saved = themes.find((t) => t.id === activeThemeId);
    if (saved) applyThemeToDocument(saved);
  }, [themes, activeThemeId]);

  const handleThemesUpdated = useCallback(
    (nextThemes: ThemeDefinition[], nextActiveId?: string) => {
      const effective = nextThemes.length > 0 ? nextThemes : FALLBACK_THEMES;
      setThemes(effective);
      const targetId = nextActiveId ?? activeThemeId;
      const matched =
        effective.find((t) => t.id === targetId) ??
        effective.find((t) => t.id === DEFAULT_THEME_ID) ??
        effective[0];
      if (matched) {
        setActiveThemeId(matched.id);
        applyThemeToDocument(matched);
      }
    },
    [activeThemeId]
  );

  const reloadThemesLive = useCallback(async () => {
    if (!isTauri) return;
    try {
      const loadedThemes = await listThemes();
      const effectiveThemes =
        loadedThemes.length > 0 ? loadedThemes : FALLBACK_THEMES;
      setThemes(effectiveThemes);

      const { savedThemeId: saved, uiSettings: ui } = themeStateRef.current;
      const desiredThemeId = resolveThemeId(saved, ui, prefersDark());
      const matchedTheme =
        effectiveThemes.find((t) => t.id === desiredThemeId) ??
        effectiveThemes.find((t) => t.id === DEFAULT_THEME_ID) ??
        effectiveThemes[0];

      if (matchedTheme) {
        setActiveThemeId(matchedTheme.id);
        applyThemeToDocument(matchedTheme);
      }
    } catch {
      // Non-fatal if theme reload fails transiently during a file write
    }
  }, [isTauri]);

  const reloadModsLive = useCallback(async () => {
    if (!isTauri) return;
    try {
      const detectedMods = await listMods();
      setMods(detectedMods);
      setSelectedMod((prev) =>
        prev && detectedMods.some((m) => m.name === prev) ? prev : null
      );
      setModsRevision((rev) => rev + 1);
    } catch {
      // Non-fatal if mod reload fails transiently during a file write
    }
  }, [isTauri]);

  const [isSidebarCollapsed, setIsSidebarCollapsed] = useState<boolean>(() => {
    try {
      return window.localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === "1";
    } catch {
      return false;
    }
  });

  useEffect(() => {
    try {
      window.localStorage.setItem(SIDEBAR_COLLAPSED_KEY, isSidebarCollapsed ? "1" : "0");
    } catch {
      // storage unavailable (private mode); the state still works for this session
    }
  }, [isSidebarCollapsed]);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (
        (event.metaKey || event.ctrlKey) &&
        !event.shiftKey &&
        !event.altKey &&
        event.key.toLowerCase() === "b"
      ) {
        event.preventDefault();
        setIsSidebarCollapsed((prev) => !prev);
        return;
      }
      if ((event.metaKey || event.ctrlKey) && event.key === ",") {
        event.preventDefault();
        if (isSettingsOpenRef.current) {
          setSettingsCloseRequest((n) => n + 1);
        } else {
          setIsSettingsOpen(true);
        }
      } else if (
        (event.metaKey || event.ctrlKey) &&
        event.key.toLowerCase() === "k"
      ) {
        event.preventDefault();
        setIsQuickAskOpen((prev) => !prev);
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, []);

  useEffect(() => {
    if (!isTauri) return;
    let active = true;
    let unlistenFn: (() => void) | null = null;
    void listen("omegaz://quick-ask", () => {
      if (active) {
        setIsQuickAskOpen(true);
      }
    }).then((unlisten) => {
      if (!active) {
        unlisten();
      } else {
        unlistenFn = unlisten;
      }
    });
    return () => {
      active = false;
      if (unlistenFn) {
        unlistenFn();
      }
    };
  }, [isTauri]);

  useEffect(() => {
    if (!isTauri) return;
    let active = true;
    const unlisteners: (() => void)[] = [];

    const register = (eventName: string, handler: () => void) => {
      void listen(eventName, () => {
        if (active) handler();
      }).then((unlisten) => {
        if (!active) {
          unlisten();
        } else {
          unlisteners.push(unlisten);
        }
      });
    };

    register("omegaz://themes-changed", () => void reloadThemesLive());
    register("omegaz://mods-changed", () => void reloadModsLive());

    return () => {
      active = false;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [isTauri, reloadThemesLive, reloadModsLive]);

  useEffect(() => {
    if (!isTauri) return;
    let lastReloadAt = 0;
    const handleFocus = () => {
      const now = Date.now();
      if (now - lastReloadAt < 2000) return;
      lastReloadAt = now;
      void reloadThemesLive();
      void reloadModsLive();
    };
    window.addEventListener("focus", handleFocus);
    return () => window.removeEventListener("focus", handleFocus);
  }, [isTauri, reloadThemesLive, reloadModsLive]);

  const activeTheme = useMemo(
    () => themes.find((t) => t.id === activeThemeId) ?? themes[0] ?? null,
    [themes, activeThemeId]
  );

  return (
    <div className={`app-shell ${isSidebarCollapsed ? "is-sidebar-collapsed" : ""}`}>
      <Sidebar
        collapsed={isSidebarCollapsed}
        onToggleCollapsed={() => setIsSidebarCollapsed((prev) => !prev)}
        activeView={activeTab}
        onSelectView={setActiveTab}
        profiles={appInfo?.profiles ?? []}
        selectedProfile={selectedProfile}
        onSelectProfile={handleSelectProfile}
        sessions={sessions}
        activeSessionId={activeSessionId}
        isLoadingSessions={isLoadingSessions}
        sessionSearchQuery={sessionSearchQuery}
        onSearchSessions={handleSearchSessions}
        onSelectSession={(id) => void handleSelectSession(id)}
        onRenameSession={(id, title) => void handleRenameSession(id, title)}
        onExportSession={(id) => void handleExportSession(id)}
        onDeleteSession={(id) => void handleDeleteSession(id)}
        onNewChat={() => void handleNewChat()}
        coworkTasks={coworkTasks}
        coworkRuns={coworkRuns.runs}
        activeCoworkTaskId={activeCoworkTaskId}
        onSelectCoworkTask={(id) => {
          setActiveCoworkTaskId(id);
          setActiveTab("cowork");
        }}
        onNewCoworkTask={() => {
          setActiveCoworkTaskId(null);
          setActiveTab("cowork");
        }}
        onOpenQuickAsk={() => setIsQuickAskOpen(true)}
        mods={mods}
        selectedMod={selectedMod}
        onSelectMod={setSelectedMod}
        onRefresh={() => {
          void loadWorkspaceData();
          void loadProfileSessions(selectedProfile);
          void loadProfileCoworkTasks(selectedProfile);
          void loadUsageSummary();
        }}
        isRefreshing={isRefreshing}
        isTauri={isTauri}
        isSettingsOpen={isSettingsOpen}
        onOpenSettings={() => setIsSettingsOpen(true)}
        activeThemeName={activeTheme?.name}
        activeThemeAccent={activeTheme?.tokens.accent}
        usageSummary={usageSummary}
      />

      <main className="workspace">
        {!isTauri && (
          <div className="banner is-warn" role="status">
            <div className="banner-text">
              <span className="banner-title">
                Browser preview mode (Tauri runtime not detected)
              </span>
              <span className="banner-sub">
                Launch via the omegaZ desktop app (<code>cargo tauri dev</code>)
                to connect to local profiles, CLI providers, and mods.
              </span>
            </div>
          </div>
        )}

        {isTauri && appInfo && !appInfo.initialized && (
          <div className="banner is-warn" role="status">
            <div className="banner-text">
              <span className="banner-title">
                Workspace not initialized ({appInfo.home})
              </span>
              <span className="banner-sub">
                Create default profiles and mod directories in{" "}
                <code>~/.omegaz</code> to get started.
              </span>
            </div>
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => void handleInitWorkspace()}
              disabled={isInitializing}
            >
              {isInitializing ? "Initializing…" : "Initialize ~/.omegaz"}
            </button>
          </div>
        )}

        {loadError && (
          <div className="banner is-error" role="alert">
            <div className="banner-text">
              <span className="banner-title">Workspace error</span>
              <span className="banner-sub">{loadError}</span>
            </div>
            <button
              type="button"
              className="btn"
              onClick={() => void loadWorkspaceData()}
            >
              Retry
            </button>
          </div>
        )}

        {exportToast && (
          <div className="banner is-success" role="status">
            <div className="banner-text">
              <span className="banner-title">Exported session to Markdown</span>
              <span className="banner-sub">
                <code>{exportToast}</code>
              </span>
            </div>
            <div className="workbench-btn-group">
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => {
                  const target = exportToast;
                  void openLocalFile(target).catch((err) =>
                    setLoadError(formatIpcError(err))
                  );
                }}
              >
                Open .md
              </button>
              <button
                type="button"
                className="btn"
                onClick={() => setExportToast(null)}
              >
                Dismiss
              </button>
            </div>
          </div>
        )}

        {activeTab === "chat" && wikiContext && (
          <div className="banner kb-chat-context-banner" role="status">
            <div className="banner-text">
              <span className="banner-title">
                Wiki context attached: {wikiContext.title}
              </span>
              <span className="banner-sub">
                <code>{wikiContext.relPath}</code>
                {wikiContext.projects.length > 0
                  ? ` · ${wikiContext.projects.join(", ")}`
                  : ""}{" "}
                — type your question below to ask AI with this page as context.
              </span>
            </div>
            <button
              type="button"
              className="btn"
              onClick={() => setWikiContext(null)}
            >
              Dismiss
            </button>
          </div>
        )}

        <ErrorBoundary resetKey={activeTab}>
        {activeTab === "chat" ? (
          <ChatView
            workspace={workspace}
            onChangeWorkspace={(path) => {
              if (!selectedProfile) return;
              setWorkspaces((prev) => {
                const next = { ...prev };
                if (path) next[selectedProfile] = path;
                else delete next[selectedProfile];
                return next;
              });
            }}
            messages={messages}
            isSending={isSending}
            error={chatError}
            activeProfile={activeProfile}
            providers={providers}
            apiProviders={apiProviders}
            mods={mods}
            providerOverride={providerOverride}
            modelOverride={modelOverride}
            effortOverride={effortOverride}
            availableModels={availableModels}
            selectedMod={selectedMod}
            useRag={useRag}
            isTauri={isTauri}
            autoSuggestOnNewChat={autoSuggestOnNewChat}
            autoLearnOpen={autoLearnOpen}
            autoLearnLoading={autoLearnLoading}
            autoLearnError={autoLearnError}
            autoLearnProposals={autoLearnProposals}
            pendingResetAction={pendingResetAction}
            onToggleAutoSuggestOnNewChat={setAutoSuggestOnNewChat}
            onTriggerAutoLearn={() => void triggerAutoLearn(null)}
            onCloseAutoLearn={resetAutoLearnState}
            onProceedReset={handleProceedReset}
            onSelectProvider={handleSelectProvider}
            onSelectModel={setModelOverride}
            onSelectEffort={setEffortOverride}
            onToggleRag={setUseRag}
            onSend={(text, attachments) =>
              void handleSendMessage(text, attachments)
            }
            onStop={() => void handleStopStreaming()}
            onClear={handleClearChat}
            onDismissError={() => setChatError(null)}
            onSwitchToCowork={() => setActiveTab("cowork")}
            onHandoffToCowork={handleHandoffToCowork}
            onAnswerPermission={(turnId, promptId, answer) =>
              void handleAnswerPermission(turnId, promptId, answer)
            }
          />
        ) : activeTab === "cowork" ? (
          <CoworkView
            activeProfile={activeProfile}
            workspace={workspace}
            providers={providers}
            apiProviders={apiProviders}
            isTauri={isTauri}
            tasks={coworkTasks}
            activeTaskId={activeCoworkTaskId}
            handoffGoal={coworkHandoffGoal}
            onConsumeHandoffGoal={() => setCoworkHandoffGoal(null)}
            onSelectTask={setActiveCoworkTaskId}
            onTaskUpserted={handleCoworkTaskUpserted}
            onTaskDeleted={handleCoworkTaskDeleted}
            onSwitchToChat={() => setActiveTab("chat")}
            runs={coworkRuns.runs}
            onStartRun={(id, idx) => void coworkRuns.start(id, idx)}
            onPauseRun={(id) => void coworkRuns.pause(id)}
            onStopRun={(id) => void coworkRuns.stop(id)}
            onAnswerRunPrompt={(id, promptId, answer) =>
              void coworkRuns.answer(id, promptId, answer)
            }
          />
        ) : activeTab === "compare" ? (
          <CompareView
            activeProfile={activeProfile}
            providers={providers}
            apiProviders={apiProviders}
            selectedMod={selectedMod}
            isTauri={isTauri}
            onContinueInChat={handleContinueFromCompare}
          />
        ) : activeTab === "mods" ? (
          <ModsView
            mods={mods}
            modsRevision={modsRevision}
            selectedMod={selectedMod}
            isTauri={isTauri}
            onSelectMod={setSelectedMod}
            onUseInChat={(modName) => {
              setSelectedMod(modName);
              setActiveTab("chat");
            }}
            onModsChanged={() => {
              void listMods()
                .then((next) => {
                  setMods(next);
                  // a disabled/uninstalled mod can no longer be used in chat
                  setSelectedMod((current) =>
                    current && next.some((m) => m.name === current) ? current : null
                  );
                })
                .catch(() => undefined);
            }}
          />
        ) : activeTab === "workbench" ? (
          <WorkbenchView activeProfile={activeProfile} isTauri={isTauri} />
        ) : activeTab === "research" ? (
          <ResearchView
            profile={selectedProfile}
            activeProfile={activeProfile}
            providers={providers}
            apiProviders={apiProviders}
            isTauri={isTauri}
          />
        ) : activeTab === "knowledge" ? (
          <KnowledgeView
            profile={selectedProfile}
            isTauri={isTauri}
            onAskAiAboutPage={(ctx) => void handleAskAiAboutPage(ctx)}
          />
        ) : (
          <div className="usage-view">
            <div className="usage-container">
              <UsagePanel
                usageSummary={usageSummary}
                isLoading={isLoadingUsage}
                isTauri={isTauri}
                onRefresh={() => void loadUsageSummary()}
              />
            </div>
          </div>
        )}
        </ErrorBoundary>
      </main>

      <QuickAskModal
        isOpen={isQuickAskOpen}
        onClose={() => setIsQuickAskOpen(false)}
        activeProfile={activeProfile}
        providers={providers}
        apiProviders={apiProviders}
        selectedMod={selectedMod}
        isTauri={isTauri}
        onOpenInChat={handleOpenFromQuickAsk}
      />

      <SettingsModal
        isOpen={isSettingsOpen}
        onClose={closeSettings}
        hasUnsavedChanges={settingsDirty}
        closeRequest={settingsCloseRequest}
      >
        <SettingsView
          isTauri={isTauri}
          homeDir={appInfo?.home ?? "~/.omegaz"}
          apiProviders={apiProviders}
          themes={themes}
          activeThemeId={activeThemeId}
          onSelectTheme={(theme) => void handleSelectTheme(theme)}
          onThemesUpdated={handleThemesUpdated}
          onDirtyChange={setSettingsDirty}
          uiSettings={uiSettings}
          systemDark={systemDark}
          onUiSettingsChange={(next) => void handleUiSettingsChange(next)}
          onSaved={(info) => {
            setAppInfo(info);
            void loadWorkspaceData();
          }}
        />
      </SettingsModal>
      {/* "Are you sure?" dialogs (window.confirm doesn't show on macOS) */}
      <ConfirmHost />
    </div>
  );
}

/** Prompts still waiting when the turn ends can no longer be answered */
function expirePrompts(prompts: PermissionPrompt[] | undefined): PermissionPrompt[] | undefined {
  return prompts?.map((p) =>
    p.state === "pending" || p.state === "sending" ? { ...p, state: "expired" } : p
  );
}
