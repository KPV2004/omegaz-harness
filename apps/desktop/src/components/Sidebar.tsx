import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import type {
  CoworkLiveRun,
  CoworkTask,
  ModSummaryDto,
  ProfileSummaryDto,
  SessionSummary,
  UsageDashboardDto,
} from "../types";
import { formatCostUsd, formatTokens } from "./UsagePanel";
import { Icon } from "./Icon";
import { ProviderIcon } from "./ProviderPicker";
import { useFloatingMenu } from "./useFloatingMenu";
import appIcon from "../assets/app-icon.svg";
import { MOD_KEY, MOD_SHIFT } from "../platform";

const PROVIDER_LABELS: Record<string, string> = {
  "agy-cli": "Antigravity",
  "claude-code": "Claude Code",
  "gemini-cli": "Gemini CLI",
  opencode: "OpenCode",
  ollama: "Ollama",
  gemini: "Gemini API",
  anthropic: "Anthropic API",
  openai: "OpenAI API",
};

export type WorkspaceView =
  | "chat"
  | "cowork"
  | "compare"
  | "mods"
  | "knowledge"
  | "research"
  | "workbench"
  | "usage";

interface SidebarProps {
  activeView: WorkspaceView;
  onSelectView: (view: WorkspaceView) => void;
  profiles: ProfileSummaryDto[];
  selectedProfile: string | null;
  onSelectProfile: (name: string) => void;
  sessions: SessionSummary[];
  activeSessionId: string | null;
  isLoadingSessions: boolean;
  sessionSearchQuery: string;
  onSearchSessions: (query: string) => void;
  onSelectSession: (sessionId: string) => void;
  onRenameSession: (sessionId: string, title: string) => void;
  onExportSession: (sessionId: string) => void;
  onDeleteSession: (sessionId: string) => void;
  onNewChat: () => void;
  coworkTasks: CoworkTask[];
  /** background runs by task id (running / waiting on an Allow / Deny) */
  coworkRuns?: Record<string, CoworkLiveRun>;
  activeCoworkTaskId: string | null;
  onSelectCoworkTask: (taskId: string) => void;
  onNewCoworkTask: () => void;
  onOpenQuickAsk: () => void;
  mods: ModSummaryDto[];
  selectedMod: string | null;
  onSelectMod: (modName: string | null) => void;
  onRefresh: () => void;
  isRefreshing: boolean;
  isTauri: boolean;
  isSettingsOpen: boolean;
  onOpenSettings: () => void;
  activeThemeName?: string;
  activeThemeAccent?: string;
  usageSummary?: UsageDashboardDto | null;
  /** Narrow icon-only rail instead of the full sidebar */
  collapsed: boolean;
  onToggleCollapsed: () => void;
}

export function Sidebar({
  activeView,
  onSelectView,
  profiles,
  selectedProfile,
  onSelectProfile,
  sessions,
  activeSessionId,
  isLoadingSessions,
  sessionSearchQuery,
  onSearchSessions,
  onSelectSession,
  onRenameSession,
  onExportSession,
  onDeleteSession,
  onNewChat,
  coworkTasks,
  coworkRuns = {},
  activeCoworkTaskId,
  onSelectCoworkTask,
  onNewCoworkTask,
  onOpenQuickAsk,
  mods,
  selectedMod,
  onSelectMod,
  onRefresh,
  isRefreshing,
  isTauri,
  isSettingsOpen,
  onOpenSettings,
  activeThemeName,
  activeThemeAccent: _activeThemeAccent,
  usageSummary,
  collapsed,
  onToggleCollapsed,
}: SidebarProps) {
  const profileMenu = useFloatingMenu({ minWidth: 220, maxHeight: 320 });

  const activeProfile =
    profiles.find((p) => p.name === selectedProfile) ?? profiles[0] ?? null;

  const isWaiting = (id: string) =>
    coworkRuns[id]?.prompts.some((p) => p.state === "pending") ?? false;
  const runningTaskCount = coworkTasks.filter(
    (t) => coworkRuns[t.id]?.running ?? false
  ).length;
  // needs you: an open Allow / Deny, a step awaiting approval, or a changeset to review
  const approvalTaskCount = coworkTasks.filter(
    (t) => isWaiting(t.id) || t.status === "needs_approval" || t.status === "review"
  ).length;
  const coworkBadgeCount = runningTaskCount + approvalTaskCount;

  const getTaskStatusIcon = (status: CoworkTask["status"]) => {
    switch (status) {
      case "running":
        return "●";
      case "done":
        return "✓";
      case "paused":
        return "⏸";
      case "needs_approval":
        return "⚠";
      case "review":
        return "◎";
      case "failed":
        return "✕";
      default:
        return "○";
    }
  };

  const getTaskTitle = (goal: string) => {
    const first = goal
      .split("\n")
      .map((l) => l.trim())
      .find((l) => l.length > 0);
    if (!first) return "Untitled task";
    return first.length > 34 ? `${first.slice(0, 31)}…` : first;
  };

  const [searchDraft, setSearchDraft] = useState(sessionSearchQuery);
  const [renamingSessionId, setRenamingSessionId] = useState<string | null>(
    null
  );
  const [renameDraft, setRenameDraft] = useState("");
  const renameInputRef = useRef<HTMLInputElement | null>(null);
  const debounceRef = useRef<number | null>(null);

  useEffect(() => {
    setSearchDraft(sessionSearchQuery);
  }, [sessionSearchQuery]);

  useEffect(() => {
    if (!renamingSessionId) return;
    window.requestAnimationFrame(() => {
      renameInputRef.current?.focus();
      renameInputRef.current?.select();
    });
  }, [renamingSessionId]);

  useEffect(() => {
    return () => {
      if (debounceRef.current !== null) {
        window.clearTimeout(debounceRef.current);
      }
    };
  }, []);

  const handleSearchChange = (value: string) => {
    setSearchDraft(value);
    if (debounceRef.current !== null) {
      window.clearTimeout(debounceRef.current);
    }
    debounceRef.current = window.setTimeout(() => {
      onSearchSessions(value);
      debounceRef.current = null;
    }, 160);
  };

  const handleClearSearch = () => {
    if (debounceRef.current !== null) {
      window.clearTimeout(debounceRef.current);
      debounceRef.current = null;
    }
    setSearchDraft("");
    onSearchSessions("");
  };

  const startRename = (session: SessionSummary) => {
    setRenamingSessionId(session.id);
    setRenameDraft(session.title || "");
  };

  const cancelRename = () => {
    setRenamingSessionId(null);
    setRenameDraft("");
  };

  const commitRename = (session: SessionSummary) => {
    const trimmed = renameDraft.trim();
    setRenamingSessionId(null);
    setRenameDraft("");
    if (trimmed.length > 0 && trimmed !== session.title) {
      onRenameSession(session.id, trimmed);
    }
  };

  const handleRenameKeyDown = (
    e: KeyboardEvent<HTMLInputElement>,
    session: SessionSummary
  ) => {
    if (e.key === "Enter") {
      e.preventDefault();
      commitRename(session);
    } else if (e.key === "Escape") {
      e.preventDefault();
      cancelRename();
    }
  };

  return (
    <aside className={`sidebar ${collapsed ? "is-collapsed" : ""}`}>
      <div className="sidebar-header">
        {collapsed ? (
          <button
            type="button"
            className="sidebar-rail-brand"
            onClick={onToggleCollapsed}
            aria-label="Expand sidebar"
            aria-expanded={false}
            data-tip={`Expand sidebar (${MOD_KEY}B)`}
          >
            <img
              className="brand-icon sidebar-rail-logo"
              src={appIcon}
              alt=""
              width={22}
              height={22}
            />
            <span className="sidebar-rail-expand-icon" aria-hidden="true">
              <Icon name="panel-left" size={16} />
            </span>
          </button>
        ) : (
          <>
            <div className="brand">
              <img className="brand-icon" src={appIcon} alt="" width={22} height={22} />
              <span className="brand-name">omegaZ</span>
            </div>
            <div className="sidebar-header-actions">
              <button
                type="button"
                className="icon-btn sidebar-refresh-btn"
                onClick={onRefresh}
                disabled={!isTauri || isRefreshing}
                aria-label="Refresh workspace"
                title="Refresh workspace, providers, and mods"
              >
                <svg
                  width="14"
                  height="14"
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.5"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  className={isRefreshing ? "is-spinning" : undefined}
                  aria-hidden="true"
                >
                  <path d="M13.5 8a5.5 5.5 0 1 1-1.4-3.68" />
                  <path d="M13.5 2.75v2.5h-2.5" />
                </svg>
              </button>
              <button
                type="button"
                className="icon-btn sidebar-collapse-btn"
                onClick={onToggleCollapsed}
                aria-label="Collapse sidebar"
                aria-expanded={true}
                title={`Collapse sidebar (${MOD_KEY}B)`}
              >
                <Icon name="panel-left" size={15} />
              </button>
            </div>
          </>
        )}
      </div>

      {/* Profile: the context everything else belongs to */}
      {!collapsed && profiles.length > 0 && (
        <div className="sidebar-profile" ref={profileMenu.containerRef}>
          <button
            type="button"
            ref={profileMenu.triggerRef}
            className={`sidebar-profile-btn ${profileMenu.open ? "is-open" : ""}`}
            onClick={() => profileMenu.setOpen((o) => !o)}
            aria-haspopup="listbox"
            aria-expanded={profileMenu.open}
            title="Switch profile"
          >
            <span className="sidebar-profile-avatar" aria-hidden="true">
              {(activeProfile?.name ?? "?").slice(0, 1).toUpperCase()}
            </span>
            <span className="sidebar-profile-text">
              <span className="sidebar-profile-name">
                {activeProfile?.name ?? "Choose profile"}
                {activeProfile?.privacy === "strict" && (
                  <Icon name="lock" size={11} label="Strict privacy" />
                )}
              </span>
              {activeProfile && (
                <span className="sidebar-profile-sub">
                  {PROVIDER_LABELS[activeProfile.provider] ?? activeProfile.provider}
                  {activeProfile.model && activeProfile.model !== "auto"
                    ? ` · ${activeProfile.model}`
                    : ""}
                </span>
              )}
            </span>
            <Icon name="chevron-down" size={12} />
          </button>
          {profileMenu.renderMenu(
            <div
              ref={profileMenu.menuRef}
              className="sc-menu"
              style={profileMenu.menuStyle ?? undefined}
              role="listbox"
              aria-label="Profiles"
            >
              <div className="sc-menu-label">Profiles</div>
              {profiles.map((p) => (
                <button
                  key={p.name}
                  type="button"
                  role="option"
                  aria-selected={p.name === selectedProfile}
                  className={`sc-menu-item ${p.name === selectedProfile ? "is-selected" : ""}`}
                  onClick={() => {
                    onSelectProfile(p.name);
                    profileMenu.setOpen(false);
                  }}
                >
                  <ProviderIcon providerId={p.provider} size={14} />
                  <span className="sc-menu-item-label">
                    {p.name}
                    {p.privacy === "strict" && (
                      <span className="sidebar-profile-strict"> · strict</span>
                    )}
                  </span>
                  {p.name === selectedProfile && <Icon name="check" size={13} />}
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Quick Ask Spotlight Trigger */}
      <div className="sidebar-quick-ask-wrap">
        <button
          type="button"
          className="sidebar-quick-ask-btn"
          onClick={onOpenQuickAsk}
          aria-label="Quick Ask"
          title={collapsed ? undefined : `Open Quick Ask popup (${MOD_KEY}K or global ${MOD_SHIFT}Space)`}
          data-tip={collapsed ? `Quick Ask (${MOD_KEY}K)` : undefined}
        >
          <span className="sidebar-quick-ask-left">
            <svg
              className="sidebar-nav-icon"
              width="14"
              height="14"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.5"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <path d="M9 1.75 3.75 9h4L7 14.25 12.25 7h-4L9 1.75Z" />
            </svg>
            <span className="sidebar-quick-ask-label">Quick Ask</span>
          </span>
          <kbd className="kbd-hint">{MOD_KEY}K</kbd>
        </button>
      </div>

      {/* Primary Navigation */}
      <nav className="sidebar-nav" aria-label="Primary Navigation">
        <button
          type="button"
          className={`sidebar-nav-item ${
            activeView === "chat" ? "is-active" : ""
          }`}
          onClick={() => onSelectView("chat")}
          aria-current={activeView === "chat" ? "page" : undefined}
          aria-label="Chat"
          data-tip={collapsed ? "Chat" : undefined}
        >
          <svg
            className="sidebar-nav-icon"
            width="15"
            height="15"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M2.5 3.75A1.75 1.75 0 0 1 4.25 2h7.5a1.75 1.75 0 0 1 1.75 1.75v6A1.75 1.75 0 0 1 11.75 11.5H6.5l-3 2.5v-2.5H4.25A1.75 1.75 0 0 1 2.5 9.75v-6Z" />
          </svg>
          <span className="sidebar-nav-label">Chat</span>
        </button>

        <button
          type="button"
          className={`sidebar-nav-item ${
            activeView === "cowork" ? "is-active" : ""
          }`}
          onClick={() => onSelectView("cowork")}
          aria-current={activeView === "cowork" ? "page" : undefined}
          aria-label="Cowork"
          data-tip={collapsed ? "Cowork" : undefined}
        >
          <svg
            className="sidebar-nav-icon"
            width="15"
            height="15"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <rect x="2.25" y="2.25" width="11.5" height="11.5" rx="2" />
            <path d="M5 6.25 6.5 7.75 9.25 5" />
            <path d="M5 10.75h6" />
          </svg>
          <span className="sidebar-nav-label">Cowork</span>
          {coworkBadgeCount > 0 && (
            <>
              <span
                className={`sidebar-nav-badge ${
                  approvalTaskCount > 0 ? "is-approval" : "is-running"
                }`}
                title={
                  approvalTaskCount > 0
                    ? `${approvalTaskCount} task(s) need you`
                    : `${runningTaskCount} task(s) running`
                }
              >
                {approvalTaskCount > 0 ? approvalTaskCount : coworkBadgeCount}
              </span>
              {collapsed && (
                <span
                  className={`sidebar-rail-dot ${
                    approvalTaskCount > 0 ? "is-approval" : "is-running"
                  }`}
                  aria-hidden="true"
                />
              )}
            </>
          )}
        </button>

        <button
          type="button"
          className={`sidebar-nav-item ${
            activeView === "compare" ? "is-active" : ""
          }`}
          onClick={() => onSelectView("compare")}
          aria-current={activeView === "compare" ? "page" : undefined}
          aria-label="Compare"
          data-tip={collapsed ? "Compare" : undefined}
        >
          <svg
            className="sidebar-nav-icon"
            width="15"
            height="15"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <rect x="2" y="2.5" width="5" height="11" rx="1.25" />
            <rect x="9" y="2.5" width="5" height="11" rx="1.25" />
          </svg>
          <span className="sidebar-nav-label">Compare</span>
        </button>

        {collapsed && <div className="sidebar-rail-divider" aria-hidden="true" />}

        <button
          type="button"
          className={`sidebar-nav-item ${
            activeView === "mods" ? "is-active" : ""
          }`}
          onClick={() => onSelectView("mods")}
          aria-current={activeView === "mods" ? "page" : undefined}
          aria-label="Mods"
          data-tip={collapsed ? "Mods" : undefined}
        >
          <svg
            className="sidebar-nav-icon"
            width="15"
            height="15"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M8 2 2.5 5 8 8l5.5-3L8 2Z" />
            <path d="M2.5 8 8 11l5.5-3" />
            <path d="M2.5 11 8 14l5.5-3" />
          </svg>
          <span className="sidebar-nav-label">Mods</span>
          {mods.length > 0 && (
            <span className="sidebar-nav-count">{mods.length}</span>
          )}
        </button>

        <button
          type="button"
          className={`sidebar-nav-item ${
            activeView === "workbench" ? "is-active" : ""
          }`}
          onClick={() => onSelectView("workbench")}
          aria-current={activeView === "workbench" ? "page" : undefined}
          aria-label="Workbench"
          data-tip={collapsed ? "Workbench" : undefined}
        >
          <svg
            className="sidebar-nav-icon"
            width="15"
            height="15"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <rect x="2" y="2.5" width="12" height="11" rx="1.75" />
            <path d="M5 6.5 7 8l-2 1.5" />
            <path d="M8.5 9.5H11" />
          </svg>
          <span className="sidebar-nav-label">Workbench</span>
        </button>

        <button
          type="button"
          className={`sidebar-nav-item ${
            activeView === "knowledge" ? "is-active" : ""
          }`}
          onClick={() => onSelectView("knowledge")}
          aria-current={activeView === "knowledge" ? "page" : undefined}
          aria-label="Knowledge"
          data-tip={collapsed ? "Knowledge" : undefined}
        >
          <Icon name="book" size={15} className="sidebar-nav-icon" />
          <span className="sidebar-nav-label">Knowledge</span>
        </button>

        <button
          type="button"
          className={`sidebar-nav-item ${activeView === "research" ? "is-active" : ""}`}
          onClick={() => onSelectView("research")}
          aria-current={activeView === "research" ? "page" : undefined}
          aria-label="Research"
          data-tip={collapsed ? "Deep Research" : undefined}
        >
          <Icon name="search" size={15} className="sidebar-nav-icon" />
          <span className="sidebar-nav-label">Research</span>
        </button>

        <button
          type="button"
          className={`sidebar-nav-item ${
            activeView === "usage" ? "is-active" : ""
          }`}
          onClick={() => onSelectView("usage")}
          aria-current={activeView === "usage" ? "page" : undefined}
          aria-label="Usage"
          data-tip={collapsed ? "Usage" : undefined}
        >
          <svg
            className="sidebar-nav-icon"
            width="15"
            height="15"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M2.5 13.5h11" />
            <rect x="3.5" y="8" width="2" height="4" rx="0.5" />
            <rect x="7" y="5" width="2" height="7" rx="0.5" />
            <rect x="10.5" y="2.5" width="2" height="9.5" rx="0.5" />
          </svg>
          <span className="sidebar-nav-label">Usage</span>
        </button>
      </nav>

      {collapsed ? (
        <div className="sidebar-rail">
          <div className="sidebar-rail-divider" aria-hidden="true" />
          <button
            type="button"
            className="sidebar-nav-item sidebar-rail-new-btn"
            onClick={onNewChat}
            disabled={!isTauri || !selectedProfile}
            aria-label="New chat"
            data-tip="New chat"
          >
            <Icon name="plus" size={16} className="sidebar-nav-icon" />
          </button>
        </div>
      ) : (
        <div className="sidebar-scroll">
          {/* Cowork Tasks */}
          <section
            className="sidebar-section sidebar-tasks-section"
            aria-label="Tasks"
          >
            <div className="section-header">
              <span className="section-title">Tasks</span>
              <button
                type="button"
                className="section-action is-accent"
                onClick={onNewCoworkTask}
                disabled={!isTauri || !selectedProfile}
                title="New Cowork task"
                aria-label="New Cowork task"
              >
                <Icon name="plus" size={13} />
              </button>
            </div>

            {coworkTasks.length === 0 ? (
              <div className="sidebar-empty">No cowork tasks yet</div>
            ) : (
              <div className="sidebar-list sidebar-task-list">
                {coworkTasks.map((task) => {
                  const active =
                    activeView === "cowork" && activeCoworkTaskId === task.id;
                  return (
                    <button
                      key={task.id}
                      type="button"
                      className={`sidebar-task-item ${
                        active ? "is-active" : ""
                      }`}
                      onClick={() => onSelectCoworkTask(task.id)}
                      title={`${task.goal} (${task.status.replace("_", " ")})`}
                    >
                      {(() => {
                        const run = coworkRuns[task.id];
                        const shown: CoworkTask["status"] = isWaiting(task.id)
                          ? "needs_approval"
                          : run?.running
                            ? "running"
                            : task.status;
                        return (
                          <span
                            className={`sidebar-task-status is-${shown}`}
                            aria-hidden="true"
                          >
                            {getTaskStatusIcon(shown)}
                          </span>
                        );
                      })()}
                      <span className="sidebar-task-title">
                        {getTaskTitle(task.goal)}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
          </section>

          {/* Sessions */}
          <section className="sidebar-section" aria-label="Sessions">
            <div className="section-header">
              <span className="section-title">Chats</span>
              <button
                type="button"
                className="section-action is-accent"
                onClick={onNewChat}
                disabled={!isTauri || !selectedProfile}
                title="New chat"
                aria-label="New chat"
              >
                <Icon name="plus" size={13} />
              </button>
            </div>

            <div className="sidebar-search-wrap">
              <input
                type="search"
                className="sidebar-search-input"
                value={searchDraft}
                onChange={(e) => handleSearchChange(e.target.value)}
                placeholder="Search chats…"
                aria-label="Search sessions"
                disabled={!isTauri || !selectedProfile}
              />
              {searchDraft.length > 0 && (
                <button
                  type="button"
                  className="sidebar-search-clear"
                  onClick={handleClearSearch}
                  aria-label="Clear session search"
                  title="Clear search"
                >
                  <Icon name="x" size={12} />
                </button>
              )}
            </div>

            {isLoadingSessions && sessions.length === 0 ? (
              <div className="sidebar-empty">Loading sessions…</div>
            ) : sessions.length === 0 ? (
              <div className="sidebar-empty">
                {searchDraft.trim().length > 0
                  ? "No matching sessions"
                  : "No saved sessions"}
              </div>
            ) : (
              <div className="sidebar-list">
                {sessions.map((session) => {
                  const active = activeSessionId === session.id;
                  const isRenaming = renamingSessionId === session.id;

                  if (isRenaming) {
                    return (
                      <div
                        key={session.id}
                        className={`sidebar-session-row is-editing ${
                          active ? "is-active" : ""
                        }`}
                      >
                        <input
                          ref={renameInputRef}
                          type="text"
                          className="sidebar-session-rename-input"
                          value={renameDraft}
                          onChange={(e) => setRenameDraft(e.target.value)}
                          onKeyDown={(e) => handleRenameKeyDown(e, session)}
                          onBlur={() => commitRename(session)}
                          aria-label="Rename session"
                        />
                      </div>
                    );
                  }

                  return (
                    <div
                      key={session.id}
                      className={`sidebar-session-row ${
                        active ? "is-active" : ""
                      }`}
                    >
                      <button
                        type="button"
                        className={`sidebar-session-item ${
                          active ? "is-active" : ""
                        }`}
                        onClick={() => onSelectSession(session.id)}
                        title={`${session.title || "Untitled session"} (${
                          session.message_count
                        } messages)`}
                      >
                        <span className="sidebar-session-title">
                          {session.title || "Untitled session"}
                        </span>
                        <span className="sidebar-session-count">
                          {session.message_count}
                        </span>
                      </button>

                      <div
                        className="sidebar-session-actions"
                        aria-label="Session actions"
                      >
                        <button
                          type="button"
                          className="sidebar-session-action-btn"
                          onClick={(e) => {
                            e.stopPropagation();
                            startRename(session);
                          }}
                          title="Rename session"
                          aria-label={`Rename ${session.title || "session"}`}
                        >
                          <svg
                            width="12"
                            height="12"
                            viewBox="0 0 16 16"
                            fill="none"
                            stroke="currentColor"
                            strokeWidth="1.5"
                            strokeLinecap="round"
                            strokeLinejoin="round"
                            aria-hidden="true"
                          >
                            <path d="M11.5 2.5a1.8 1.8 0 0 1 2.5 2.5L5.75 13.25 2.5 14l.75-3.25L11.5 2.5Z" />
                          </svg>
                        </button>

                        <button
                          type="button"
                          className="sidebar-session-action-btn"
                          onClick={(e) => {
                            e.stopPropagation();
                            onExportSession(session.id);
                          }}
                          title="Export session to Markdown (.md)"
                          aria-label={`Export ${session.title || "session"} to Markdown`}
                        >
                          <svg
                            width="12"
                            height="12"
                            viewBox="0 0 16 16"
                            fill="none"
                            stroke="currentColor"
                            strokeWidth="1.5"
                            strokeLinecap="round"
                            strokeLinejoin="round"
                            aria-hidden="true"
                          >
                            <path d="M8 2.5v7.25" />
                            <path d="M5.25 7.25 8 10l2.75-2.75" />
                            <path d="M2.75 11.75v1a1 1 0 0 0 1 1h8.5a1 1 0 0 0 1-1v-1" />
                          </svg>
                        </button>

                        <button
                          type="button"
                          className="sidebar-session-action-btn is-danger"
                          onClick={(e) => {
                            e.stopPropagation();
                            onDeleteSession(session.id);
                          }}
                          title="Delete session"
                          aria-label={`Delete ${session.title || "session"}`}
                        >
                          <svg
                            width="12"
                            height="12"
                            viewBox="0 0 16 16"
                            fill="none"
                            stroke="currentColor"
                            strokeWidth="1.5"
                            strokeLinecap="round"
                            strokeLinejoin="round"
                            aria-hidden="true"
                          >
                            <path d="M2.75 4.25h10.5" />
                            <path d="M6 4.25V3a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.25" />
                            <path d="M4.25 4.25 4.9 13a1 1 0 0 0 1 .95h4.2a1 1 0 0 0 1-.95l.65-8.75" />
                          </svg>
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          {/* Active Mod */}
          <section className="sidebar-section" aria-label="Active Mod">
            <div className="section-header">
              <span className="section-title">Active Mod</span>
            </div>
            <div className="sidebar-list">
              <button
                type="button"
                className={`sidebar-mod-item ${
                  selectedMod === null ? "is-active" : ""
                }`}
                onClick={() => onSelectMod(null)}
                title="No mod active"
              >
                <span className="sidebar-mod-name">None</span>
              </button>
              {mods.map((mod) => {
                const active = selectedMod === mod.name;
                return (
                  <button
                    key={mod.name}
                    type="button"
                    className={`sidebar-mod-item ${active ? "is-active" : ""}`}
                    onClick={() => onSelectMod(active ? null : mod.name)}
                    title={mod.description}
                  >
                    <span className="sidebar-mod-name">{mod.name}</span>
                    <span className="sidebar-mod-meta">v{mod.version}</span>
                  </button>
                );
              })}
            </div>
          </section>
        </div>
      )}

      {/* Pinned Sidebar Footer */}
      <div className="sidebar-footer">
        {collapsed && profiles.length > 0 && (
          <div className="sidebar-rail-profile" ref={profileMenu.containerRef}>
            <button
              type="button"
              ref={profileMenu.triggerRef}
              className={`sidebar-rail-avatar-btn ${profileMenu.open ? "is-open" : ""}`}
              onClick={() => profileMenu.setOpen((o) => !o)}
              aria-haspopup="listbox"
              aria-expanded={profileMenu.open}
              aria-label={`Profile: ${activeProfile?.name ?? "Choose profile"}`}
              data-tip={`Profile: ${activeProfile?.name ?? "Choose"}${activeProfile?.privacy === "strict" ? " (strict)" : ""}`}
            >
              <span className="sidebar-profile-avatar" aria-hidden="true">
                {(activeProfile?.name ?? "?").slice(0, 1).toUpperCase()}
              </span>
              {activeProfile?.privacy === "strict" && (
                <span className="sidebar-rail-lock-dot" aria-hidden="true" />
              )}
            </button>
            {profileMenu.renderMenu(
              <div
                ref={profileMenu.menuRef}
                className="sc-menu"
                style={profileMenu.menuStyle ?? undefined}
                role="listbox"
                aria-label="Profiles"
              >
                <div className="sc-menu-label">Profiles</div>
                {profiles.map((p) => (
                  <button
                    key={p.name}
                    type="button"
                    role="option"
                    aria-selected={p.name === selectedProfile}
                    className={`sc-menu-item ${p.name === selectedProfile ? "is-selected" : ""}`}
                    onClick={() => {
                      onSelectProfile(p.name);
                      profileMenu.setOpen(false);
                    }}
                  >
                    <ProviderIcon providerId={p.provider} size={14} />
                    <span className="sc-menu-item-label">
                      {p.name}
                      {p.privacy === "strict" && (
                        <span className="sidebar-profile-strict"> · strict</span>
                      )}
                    </span>
                    {p.name === selectedProfile && <Icon name="check" size={13} />}
                  </button>
                ))}
              </div>
            )}
          </div>
        )}
        <button
          type="button"
          className={`sidebar-settings-btn ${isSettingsOpen ? "is-active" : ""}`}
          onClick={onOpenSettings}
          aria-label="Settings"
          title={collapsed ? undefined : `Settings (${MOD_KEY},)${activeThemeName ? ` · theme: ${activeThemeName}` : ""}`}
          data-tip={collapsed ? `Settings (${MOD_KEY},)` : undefined}
        >
          <span className="sidebar-settings-left">
            <svg
              className="sidebar-settings-icon"
              width="15"
              height="15"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.5"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <circle cx="8" cy="8" r="2.25" />
              <path d="M13.2 9.9a1.2 1.2 0 0 0 .24 1.32l.04.04a1.45 1.45 0 1 1-2.05 2.05l-.04-.04a1.2 1.2 0 0 0-1.32-.24 1.2 1.2 0 0 0-.73 1.1v.12a1.45 1.45 0 1 1-2.9 0v-.06a1.2 1.2 0 0 0-.78-1.1 1.2 1.2 0 0 0-1.32.24l-.04.04a1.45 1.45 0 1 1-2.05-2.05l.04-.04a1.2 1.2 0 0 0 .24-1.32 1.2 1.2 0 0 0-1.1-.73h-.12a1.45 1.45 0 1 1 0-2.9h.06a1.2 1.2 0 0 0 1.1-.78 1.2 1.2 0 0 0-.24-1.32l-.04-.04a1.45 1.45 0 1 1 2.05-2.05l.04.04a1.2 1.2 0 0 0 1.32.24h.06a1.2 1.2 0 0 0 .73-1.1v-.12a1.45 1.45 0 1 1 2.9 0v.06a1.2 1.2 0 0 0 .73 1.1 1.2 1.2 0 0 0 1.32-.24l.04-.04a1.45 1.45 0 1 1 2.05 2.05l-.04.04a1.2 1.2 0 0 0-.24 1.32v.06a1.2 1.2 0 0 0 1.1.73h.12a1.45 1.45 0 1 1 0 2.9h-.06a1.2 1.2 0 0 0-1.1.73Z" />
            </svg>
            <span className="sidebar-settings-label">Settings</span>
          </span>
        </button>
        {!collapsed && (
          <button
            type="button"
            className="sidebar-usage-mini"
            onClick={() => onSelectView("usage")}
            title={`Today: ${formatTokens(usageSummary?.today_tokens ?? 0)} tokens · ${formatCostUsd(usageSummary?.today_cost_usd)}. Open Usage`}
          >
            {compactTokens(usageSummary?.today_tokens ?? 0)} today
          </button>
        )}
      </div>
    </aside>
  );
}

function compactTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M tok`;
  if (n >= 1000) return `${Math.round(n / 1000)}k tok`;
  return `${n} tok`;
}
