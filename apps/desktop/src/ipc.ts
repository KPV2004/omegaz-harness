import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  DiffHunk,
  DirEntry,
  FileContent,
  FileVersions,
  FolderListing,
  SavedFile,
  DeepResearchRequest,
  DeepResearchResult,
  ResearchEvent,
  ResearchReport,
  ResearchStatus,
  UiSettings,
  ApiProviderStatusDto,
  AppInfoDto,
  AttachmentDto,
  AskRequestDto,
  AskResponseDto,
  AutoTitleDto,
  ChatMessageDto,
  ChatStreamEvent,
  CompareRequestDto,
  CompareResultDto,
  ConfigDto,
  CoworkStepEvent,
  CoworkTask,
  CreateCoworkTaskDto,
  DetectedCliProvider,
  DocFrontmatter,
  ExportedSessionDto,
  FileMentionContextDto,
  GitModStatusDto,
  LearningProposal,
  InstallPreviewDto,
  KnowledgeImportResult,
  KnowledgeOverview,
  KnowledgeSyncReport,
  ManagedModDto,
  ManagedModsDto,
  MarketSort,
  PatchMode,
  PatchReport,
  ModSummaryDto,
  RemoteMod,
  RepoCard,
  RagHit,
  RepoSearchMatchDto,
  ResearchPromptDto,
  SaveLearningDto,
  SessionSummary,
  SqlCheckDto,
  SuggestLearningsRequestDto,
  TaskStatus,
  ThemeDefinition,
  ToolOutputDto,
  UsageDashboardDto,
  ProviderUsageDto,
  ProviderQuota,
  PermissionAnswer,
  CoworkChangeset,
  CoworkActiveRun,
  SandboxAcceptOutcome,
  PermissionRule,
  WikiDocDetailDto,
  WikiOverviewDto,
} from "./types";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);
}

export function formatIpcError(err: unknown): string {
  if (typeof err === "string") return err;
  if (err instanceof Error) return err.message;
  try {
    return JSON.stringify(err);
  } catch {
    return "Unknown IPC error";
  }
}

export async function saveAttachment(
  profile: string,
  name: string,
  mime: string,
  dataBase64: string
): Promise<AttachmentDto> {
  return invoke<AttachmentDto>("save_attachment", {
    profile,
    name,
    mime,
    dataBase64,
  });
}

export async function getAppInfo(): Promise<AppInfoDto> {
  return invoke<AppInfoDto>("get_app_info");
}

export async function initWorkspace(): Promise<AppInfoDto> {
  return invoke<AppInfoDto>("init_workspace");
}

export async function listProviders(): Promise<DetectedCliProvider[]> {
  return invoke<DetectedCliProvider[]>("list_providers");
}

export async function listMods(): Promise<ModSummaryDto[]> {
  return invoke<ModSummaryDto[]>("list_mods");
}

export async function askLlm(req: AskRequestDto): Promise<AskResponseDto> {
  return invoke<AskResponseDto>("ask_llm", { req });
}

export async function askLlmStream(
  req: AskRequestDto,
  requestId: string,
  onEvent: (ev: ChatStreamEvent) => void
): Promise<void> {
  const channel = new Channel<ChatStreamEvent>();
  channel.onmessage = onEvent;
  return invoke("ask_llm_stream", { req, requestId, onEvent: channel });
}

/** Deep research (Planner → Workers → Critic → Report) with live progress events. */
export async function deepResearch(
  req: DeepResearchRequest,
  onEvent: (ev: ResearchEvent) => void
): Promise<DeepResearchResult> {
  const channel = new Channel<ResearchEvent>();
  channel.onmessage = onEvent;
  return invoke<DeepResearchResult>("deep_research", { req, onEvent: channel });
}

export async function researchStatus(): Promise<ResearchStatus> {
  return invoke<ResearchStatus>("research_status");
}

/** Saves a report to the profile's knowledge folder; returns the file path. */
export async function saveResearchToKnowledge(
  profile: string,
  report: ResearchReport
): Promise<string> {
  return invoke<string>("save_research_to_knowledge", { profile, report });
}

export async function cancelStream(requestId: string): Promise<boolean> {
  return invoke<boolean>("cancel_stream", { requestId });
}

export async function getUsageSummary(days?: number): Promise<UsageDashboardDto> {
  return invoke<UsageDashboardDto>("get_usage_summary", { days: days ?? 14 });
}

/** Run a Cowork task in the background (keeps going when you leave the page). */
export async function coworkStartRun(taskId: string, startIndex?: number): Promise<void> {
  return invoke<void>("cowork_start_run", { taskId, startIndex: startIndex ?? null });
}

/** Pause after the current step. */
export async function coworkPauseRun(taskId: string): Promise<boolean> {
  return invoke<boolean>("cowork_pause_run", { taskId });
}

/** Stop now (kills the agent; the current step goes back to pending). */
export async function coworkStopRun(taskId: string): Promise<CoworkTask | null> {
  return invoke<CoworkTask | null>("cowork_stop_run", { taskId });
}

export async function coworkActiveRuns(): Promise<CoworkActiveRun[]> {
  return invoke<CoworkActiveRun[]>("cowork_active_runs");
}

/** What the Cowork agent changed in its sandbox, not yet reviewed. */
export async function coworkChanges(taskId: string): Promise<CoworkChangeset> {
  return invoke<CoworkChangeset>("cowork_changes", { taskId });
}

/** One folder of a Cowork task (path "" = the top). */
export async function coworkListDir(taskId: string, path: string): Promise<FolderListing> {
  return invoke<FolderListing>("cowork_list_dir", { taskId, path });
}

export async function coworkReadFile(taskId: string, path: string): Promise<FileContent> {
  return invoke<FileContent>("cowork_read_file", { taskId, path });
}

/** Both sides of a file's diff; against "baseline" (task start) or "workspace" (real project). */
export async function coworkFileVersions(
  taskId: string,
  path: string,
  against: "baseline" | "workspace"
): Promise<FileVersions> {
  return invoke<FileVersions>("cowork_file_versions", { taskId, path, against });
}

/** Saves into the sandbox copy; fails if the file changed since `expectedVersion`. */
export async function coworkWriteFile(
  taskId: string,
  path: string,
  content: string,
  expectedVersion: string | null
): Promise<SavedFile> {
  return invoke<SavedFile>("cowork_write_file", { taskId, path, content, expectedVersion });
}

export async function coworkAcceptFile(
  taskId: string,
  path: string,
  overwrite = false
): Promise<{ outcome: SandboxAcceptOutcome; changeset: CoworkChangeset }> {
  return invoke("cowork_accept_file", { taskId, path, overwrite });
}

/** The hunks of one changed file, to apply part of it. */
export async function coworkFileHunks(taskId: string, path: string): Promise<DiffHunk[]> {
  return invoke<DiffHunk[]>("cowork_file_hunks", { taskId, path });
}

/** Apply only some hunks of a file; the rest stays in review. */
export async function coworkAcceptHunks(
  taskId: string,
  path: string,
  hunks: number[]
): Promise<{ outcome: SandboxAcceptOutcome; changeset: CoworkChangeset }> {
  return invoke("cowork_accept_hunks", { taskId, path, hunks });
}

/** Files of a task whose path contains every word of `query`. */
export async function coworkFindFiles(taskId: string, query: string): Promise<DirEntry[]> {
  return invoke<DirEntry[]>("cowork_find_files", { taskId, query });
}

export async function coworkRejectFile(taskId: string, path: string): Promise<CoworkChangeset> {
  return invoke<CoworkChangeset>("cowork_reject_file", { taskId, path });
}

/** Mark the task done and delete its sandbox (unreviewed changes are discarded). */
export async function coworkFinishReview(taskId: string): Promise<CoworkTask> {
  return invoke<CoworkTask>("cowork_finish_review", { taskId });
}

/** Answer a tool-permission card shown in the chat. */
export async function respondPermission(id: string, answer: PermissionAnswer): Promise<void> {
  return invoke<void>("respond_permission", { id, answer });
}

export async function listPermissionRules(profile: string): Promise<PermissionRule[]> {
  return invoke<PermissionRule[]>("list_permission_rules", { profile });
}

export async function removePermissionRule(profile: string, rule: PermissionRule): Promise<void> {
  return invoke<void>("remove_permission_rule", { profile, rule });
}

/** How much of each provider's plan is left (5-hour / weekly windows). */
export async function getProviderQuotas(providers: string[]): Promise<ProviderQuota[]> {
  return invoke<ProviderQuota[]>("get_provider_quotas", { providers });
}

/** Usage split by provider/model. `days` 0 = all time; `profile` null = every profile. */
export async function getProviderUsage(
  days: number,
  profile: string | null
): Promise<ProviderUsageDto> {
  return invoke<ProviderUsageDto>("get_provider_usage", { days, profile });
}

export async function saveLearning(req: SaveLearningDto): Promise<string> {
  return invoke<string>("save_learning", { req });
}

export async function ragSearch(
  profile: string,
  query: string
): Promise<RagHit[]> {
  return invoke<RagHit[]>("rag_search", { profile, query });
}

export async function sqlCheck(sql: string): Promise<SqlCheckDto> {
  return invoke<SqlCheckDto>("sql_check", { sql });
}

export async function gitModStatus(
  repoPath?: string | null
): Promise<GitModStatusDto> {
  return invoke<GitModStatusDto>("git_mod_status", {
    repoPath: repoPath ?? null,
  });
}

export async function listSessions(profile: string): Promise<SessionSummary[]> {
  return invoke<SessionSummary[]>("list_sessions", { profile });
}

export async function createSession(
  profile: string,
  title: string
): Promise<string> {
  return invoke<string>("create_session", { profile, title });
}

export async function loadSessionMessages(
  profile: string,
  sessionId: string
): Promise<ChatMessageDto[]> {
  return invoke<ChatMessageDto[]>("load_session_messages", {
    profile,
    sessionId,
  });
}

export async function executeApprovedTool(
  modName: string,
  toolName: string,
  input: string
): Promise<ToolOutputDto> {
  return invoke<ToolOutputDto>("execute_approved_tool", {
    modName,
    toolName,
    input,
  });
}

export async function listProviderModels(provider: string): Promise<string[]> {
  return invoke<string[]>("list_provider_models", { provider });
}

export async function listApiProviderStatus(): Promise<ApiProviderStatusDto[]> {
  return invoke<ApiProviderStatusDto[]>("list_api_provider_status");
}

export async function getConfig(): Promise<ConfigDto> {
  return invoke<ConfigDto>("get_config");
}

export async function saveConfig(cfg: ConfigDto): Promise<AppInfoDto> {
  return invoke<AppInfoDto>("save_config", { cfg });
}

export async function listThemes(): Promise<ThemeDefinition[]> {
  return invoke<ThemeDefinition[]>("list_themes");
}

export async function saveTheme(
  theme: ThemeDefinition
): Promise<ThemeDefinition[]> {
  return invoke<ThemeDefinition[]>("save_theme", { theme });
}

export async function deleteTheme(id: string): Promise<ThemeDefinition[]> {
  return invoke<ThemeDefinition[]>("delete_theme", { id });
}

export async function setActiveTheme(id: string): Promise<ConfigDto> {
  return invoke<ConfigDto>("set_active_theme", { id });
}

export async function setUiSettings(ui: UiSettings): Promise<ConfigDto> {
  return invoke<ConfigDto>("set_ui_settings", { ui });
}

export async function listBuiltinThemeIds(): Promise<string[]> {
  return invoke<string[]>("builtin_theme_ids");
}

/** Deletes a built-in theme's file so the shipped version comes back. */
export async function resetTheme(id: string): Promise<ThemeDefinition[]> {
  return invoke<ThemeDefinition[]>("reset_theme", { id });
}

export async function openLocalFile(path: string): Promise<void> {
  return invoke<void>("open_local_file", { path });
}

export async function suggestLearnings(
  req: SuggestLearningsRequestDto
): Promise<LearningProposal[]> {
  return invoke<LearningProposal[]>("suggest_learnings", { req });
}

export async function prepareResearchPrompt(
  source: string,
  question?: string | null
): Promise<ResearchPromptDto> {
  return invoke<ResearchPromptDto>("prepare_research_prompt", {
    source,
    question: question ?? null,
  });
}

export async function searchRepoFiles(
  query: string,
  maxResults?: number,
  workspace?: string | null
): Promise<RepoSearchMatchDto[]> {
  return invoke<RepoSearchMatchDto[]>("search_repo_files", {
    query,
    workspace: workspace ?? null,
    maxResults: maxResults ?? 20,
  });
}

export async function listWorkspaceFiles(
  query: string,
  limit?: number,
  workspace?: string | null
): Promise<string[]> {
  return invoke<string[]>("list_workspace_files", {
    query,
    workspace: workspace ?? null,
    limit: limit ?? 12,
  });
}

export async function resolveFileMentions(
  paths: string[],
  workspace?: string | null
): Promise<FileMentionContextDto[]> {
  return invoke<FileMentionContextDto[]>("resolve_file_mentions", {
    paths,
    workspace: workspace ?? null,
  });
}

export async function compareProviders(
  req: CompareRequestDto
): Promise<CompareResultDto[]> {
  return invoke<CompareResultDto[]>("compare_providers", { req });
}

export async function renameSession(
  profile: string,
  sessionId: string,
  title: string
): Promise<void> {
  return invoke<void>("rename_session", { profile, sessionId, title });
}

export async function deleteSession(
  profile: string,
  sessionId: string
): Promise<boolean> {
  return invoke<boolean>("delete_session", { profile, sessionId });
}

export async function searchSessions(
  profile: string,
  query: string
): Promise<SessionSummary[]> {
  return invoke<SessionSummary[]>("search_sessions", { profile, query });
}

export async function exportSessionMarkdown(
  profile: string,
  sessionId: string
): Promise<ExportedSessionDto> {
  return invoke<ExportedSessionDto>("export_session_markdown", {
    profile,
    sessionId,
  });
}

export async function autoTitleSession(req: AutoTitleDto): Promise<string> {
  return invoke<string>("auto_title_session", { req });
}

// ---------- Mod Marketplace ----------

export async function modMarketSearch(
  query: string,
  sort: MarketSort,
  refresh = false
): Promise<RepoCard[]> {
  return invoke<RepoCard[]>("mod_market_search", { query, sort, refresh });
}

export async function modMarketRepoMods(
  card: RepoCard,
  refresh = false
): Promise<RemoteMod[]> {
  return invoke<RemoteMod[]>("mod_market_repo_mods", { card, refresh });
}

export async function modInstallPrepare(
  source: string,
  gitRef?: string
): Promise<InstallPreviewDto> {
  return invoke<InstallPreviewDto>("mod_install_prepare", {
    source,
    gitRef: gitRef?.trim() || null,
  });
}

/** profiles: null = keep default/existing, [] = all profiles */
export async function modInstallConfirm(
  token: string,
  profiles: string[] | null
): Promise<ManagedModDto> {
  return invoke<ManagedModDto>("mod_install_confirm", { token, profiles });
}

export async function modInstallCancel(token: string): Promise<boolean> {
  return invoke<boolean>("mod_install_cancel", { token });
}

export async function listManagedMods(): Promise<ManagedModsDto> {
  return invoke<ManagedModsDto>("list_managed_mods");
}

/** profiles: null = unchanged, [] = all profiles */
export async function modSetEnabled(
  id: string,
  enabled: boolean,
  profiles: string[] | null = null
): Promise<void> {
  return invoke("mod_set_enabled", { id, enabled, profiles });
}

export async function modSetToolTrust(
  id: string,
  tool: string,
  trusted: boolean
): Promise<void> {
  return invoke("mod_set_tool_trust", { id, tool, trusted });
}

export async function modUninstall(id: string): Promise<string> {
  return invoke<string>("mod_uninstall", { id });
}

export async function openExternalUrl(url: string): Promise<void> {
  return invoke("open_external_url", { url });
}

export async function modUnlink(id: string): Promise<string> {
  return invoke<string>("mod_unlink", { id });
}

/** Local / linked mods: make a tool ask first even if its manifest auto-approves it. */
export async function modSetToolAsk(id: string, tool: string, ask: boolean): Promise<void> {
  return invoke<void>("mod_set_tool_ask", { id, tool, ask });
}

/** Link a mod folder on this computer; returns the mod id. */
export async function modLink(path: string): Promise<string> {
  return invoke<string>("mod_link", { path });
}

// ---------- Workspace & diff apply ----------

/** Return the app's current working directory. */
export async function getCurrentWorkspace(): Promise<string> {
  return invoke<string>("get_current_workspace");
}

/** Open the native OS folder picker dialog; returns null if cancelled. */
export async function pickWorkspaceFolder(): Promise<string | null> {
  return invoke<string | null>("pick_workspace_folder");
}

/** Validate a folder path (supports ~); returns the canonical path. */
export async function resolveWorkspace(path: string): Promise<string> {
  return invoke<string>("resolve_workspace", { path });
}

export async function applyPatch(
  workspace: string,
  patch: string,
  mode: PatchMode
): Promise<PatchReport> {
  return invoke<PatchReport>("apply_patch", { workspace, patch, mode });
}

// ---------- Knowledge ----------

export async function knowledgeOverview(profile: string): Promise<KnowledgeOverview> {
  return invoke<KnowledgeOverview>("knowledge_overview", { profile });
}

export async function knowledgeWikiOverview(
  profile: string,
  projectFilter?: string | null
): Promise<WikiOverviewDto> {
  return invoke<WikiOverviewDto>("knowledge_wiki_overview", {
    profile,
    projectFilter: projectFilter ?? null,
  });
}

export async function knowledgeReadDoc(
  profile: string,
  relPath: string
): Promise<WikiDocDetailDto> {
  return normalizeDocDetail(
    await invoke<WikiDocDetailDto>("knowledge_read_doc", { profile, relPath })
  );
}

/**
 * Rust omits empty frontmatter lists (`skip_serializing_if = "Vec::is_empty"`),
 * so fill them back in — the UI reads `.length` on them directly.
 */
function normalizeDocDetail(d: WikiDocDetailDto): WikiDocDetailDto {
  const fm = d.frontmatter ?? ({} as DocFrontmatter);
  return {
    ...d,
    frontmatter: {
      ...fm,
      projects: fm.projects ?? [],
      tags: fm.tags ?? [],
      sources: fm.sources ?? [],
    },
    backlinks: d.backlinks ?? [],
    wikilinks: d.wikilinks ?? [],
  };
}

export async function knowledgeWriteDoc(
  profile: string,
  relPath: string,
  frontmatter: DocFrontmatter,
  body: string
): Promise<WikiDocDetailDto> {
  return normalizeDocDetail(
    await invoke<WikiDocDetailDto>("knowledge_write_doc", {
      profile,
      relPath,
      frontmatter,
      body,
    })
  );
}

export async function knowledgePickFiles(
  allowDirectories?: boolean
): Promise<string[]> {
  return invoke<string[]>("knowledge_pick_files", {
    allowDirectories: allowDirectories ?? false,
  });
}

/** Re-index new/changed files, drop deleted ones, embed what is missing. */
export async function knowledgeSync(profile: string): Promise<KnowledgeSyncReport> {
  return invoke<KnowledgeSyncReport>("knowledge_sync", { profile });
}

export async function knowledgeAddPaths(
  profile: string,
  paths: string[],
  targetSubdir?: string | null
): Promise<KnowledgeImportResult> {
  return invoke<KnowledgeImportResult>("knowledge_add_paths", {
    profile,
    paths,
    targetSubdir: targetSubdir ?? null,
  });
}

export async function knowledgeDelete(profile: string, path: string): Promise<void> {
  return invoke("knowledge_delete", { profile, path });
}

/** Runs `ollama pull` for the embedding model; can take minutes. */
export async function knowledgePullEmbedModel(): Promise<string> {
  return invoke<string>("knowledge_pull_embed_model");
}

// ---------- Cowork Mode (Phase 1) ----------

export async function listCoworkTasks(profile: string): Promise<CoworkTask[]> {
  return invoke<CoworkTask[]>("list_cowork_tasks", { profile });
}

export async function createCoworkTask(
  req: CreateCoworkTaskDto
): Promise<CoworkTask> {
  return invoke<CoworkTask>("create_cowork_task", { req });
}

export async function updateCoworkPlan(
  taskId: string,
  steps: string[]
): Promise<CoworkTask> {
  return invoke<CoworkTask>("update_cowork_plan", { taskId, steps });
}

export async function steerCoworkTask(
  taskId: string,
  message: string
): Promise<CoworkTask> {
  return invoke<CoworkTask>("steer_cowork_task", { taskId, message });
}

export async function runCoworkStep(
  taskId: string,
  stepIndex: number,
  onEvent: (ev: CoworkStepEvent) => void
): Promise<CoworkTask> {
  const channel = new Channel<CoworkStepEvent>();
  channel.onmessage = onEvent;
  return invoke<CoworkTask>("run_cowork_step", {
    taskId,
    stepIndex,
    onEvent: channel,
  });
}

export async function setCoworkStatus(
  taskId: string,
  status: TaskStatus
): Promise<CoworkTask> {
  return invoke<CoworkTask>("set_cowork_status", { taskId, status });
}

export async function deleteCoworkTask(taskId: string): Promise<boolean> {
  return invoke<boolean>("delete_cowork_task", { taskId });
}
