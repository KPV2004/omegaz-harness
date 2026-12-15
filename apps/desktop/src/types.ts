export interface ProfileSummaryDto {
  name: string;
  provider: string;
  model: string;
  privacy: string;
  allowed_providers: string[];
  api_key_env: string;
}

export interface ApiProviderStatusDto {
  id: string;
  label: string;
  api_key_env: string;
  configured: boolean;
  base_url: string | null;
  default_model: string | null;
}

export interface ProviderSettings {
  api_key_env?: string | null;
  base_url?: string | null;
  default_model?: string | null;
  effort?: string | null;
  timeout_secs?: number | null;
}

export interface ProfileConfigDto {
  provider: string;
  model: string;
  api_key_env: string;
  knowledge_dir: string;
  privacy: "standard" | "strict";
  allowed_providers: string[];
}

/** `[ui]` in config.toml; saved the moment it changes, not with the Settings save bar */
export interface UiSettings {
  follow_system_theme: boolean;
  light_theme: string;
  dark_theme: string;
  /** percent: one of UI_SCALES */
  ui_scale: number;
  /** Chat / Cowork reading column */
  content_width: ContentWidth;
  notifications: boolean;
}

export const UI_SCALES = [90, 100, 110, 125, 150] as const;

export type ContentWidth = "comfortable" | "wide" | "full";

export const DEFAULT_UI_SETTINGS: UiSettings = {
  follow_system_theme: false,
  light_theme: "paper-light",
  dark_theme: "obsidian-dark",
  ui_scale: 100,
  content_width: "comfortable",
  notifications: true,
};

export interface ConfigDto {
  default_profile: string;
  theme?: string;
  profiles: Record<string, ProfileConfigDto>;
  providers: Record<string, ProviderSettings>;
  ui?: UiSettings;
}

export interface ThemeTokens {
  bg_app: string;
  bg_sidebar: string;
  bg_surface: string;
  bg_input: string;
  bg_hover: string;
  text_primary: string;
  text_secondary: string;
  text_muted: string;
  border_subtle: string;
  border_default: string;
  accent: string;
  accent_soft: string;
  accent_border: string;
  radius_sm: string;
  radius_md: string;
  font_sans: string;
  font_mono: string;
  background_image?: string | null;
  glass_mode?: boolean;
  glass_blur?: number;
  surface_opacity?: number;
  bg_overlay_opacity?: number;
}

export type ThemeMode = "dark" | "light";

export interface ThemeDefinition {
  id: string;
  name: string;
  mode: ThemeMode | string;
  description: string;
  tokens: ThemeTokens;
}

export interface AppInfoDto {
  home: string;
  initialized: boolean;
  default_profile: string;
  profiles: ProfileSummaryDto[];
}

export interface DetectedCliProvider {
  id: string;
  display_name: string;
  binary: string;
  installed: boolean;
  path: string | null;
  version: string | null;
  wired_in_omegaz: boolean;
}

export interface ModSummaryDto {
  id: string;
  /** "local" | "link" */
  source: string;
  /** Profiles allowed to use this mod (empty = all) */
  profiles: string[];
  name: string;
  version: string;
  description: string;
  category: string;
  tags: string[];
  knowledge_count: number;
  cag_preview: string;
  ui_panel_title: string | null;
  ui_panel_html: string | null;
}

export interface TurnMetrics {
  provider: string;
  model: string;
  latency_ms: number;
  prompt_tokens: number;
  cached_tokens: number;
  output_tokens: number;
  cache_hit_ratio: number;
  redactions: number;
  estimated_cost_usd?: number;
}

export interface AgentStep {
  step_index: number;
  tool_name: string;
  command: string;
  input: string;
  stdout: string;
  stderr: string;
  success: boolean;
  duration_ms: number;
  status: string;
}

export interface PendingToolCallDto {
  mod_name: string;
  tool_name: string;
  description: string;
  command: string;
  input: string;
  diff_preview?: string | null;
}

export interface ToolOutputDto {
  stdout: string;
  stderr: string;
  success: boolean;
}

export interface SessionSummary {
  id: string;
  profile: string;
  title: string;
  message_count: number;
}

export type ChatRole = "user" | "assistant";

export interface AttachmentDto {
  id: string;
  name: string;
  path: string;
  mime: string;
  kind: "file" | "image";
  size: number;
}

export interface ChatMessageDto {
  role: ChatRole;
  content: string;
  attachments?: AttachmentDto[];
}

export interface RagHit {
  path: string;
  title: string;
  snippet: string;
  score: number;
  source_mode?: string;
}

export interface LearningProposal {
  title: string;
  tags: string[];
  content: string;
}

export interface SuggestLearningsRequestDto {
  profile: string;
  provider_override: string | null;
  model_override?: string | null;
  messages: ChatMessageDto[];
}

export interface CitationChunk {
  id: number;
  source: string;
  location: string;
  excerpt: string;
}

export interface ResearchPromptDto {
  prompt: string;
  chunks: CitationChunk[];
}

export interface RepoSearchMatchDto {
  path: string;
  line_number: number;
  line: string;
}

export interface FileMentionContextDto {
  path: string;
  abs_path: string;
  content: string;
  truncated: boolean;
}

export interface AskRequestDto {
  profile: string;
  mod_name: string | null;
  provider_override: string | null;
  model_override?: string | null;
  effort_override?: string | null;
  messages: ChatMessageDto[];
  use_rag?: boolean;
  session_id?: string | null;
  /** project folder: CLI providers run here and propose changes as diffs */
  workspace?: string | null;
}

export interface AskResponseDto {
  text: string;
  provider: string;
  model: string;
  tools_used: string[];
  rag_hits: RagHit[];
  steps?: AgentStep[];
  pending_tool_call: PendingToolCallDto | null;
  metrics: TurnMetrics;
}

/** Backend progress while no tokens are arriving (see ChatStreamEvent::Status in Rust). */
export type StreamPhase = "preparing" | "waiting" | "toolDone";

export interface StreamActivity {
  phase: StreamPhase;
  /** preparing: what is being prepared; waiting: provider id; toolDone: tool name */
  detail: string | null;
}

/** Raw activity from an agentic CLI provider (see ChatStreamEvent::Activity in Rust). */
export interface ProviderActivityEvent {
  kind: "toolStart" | "toolEnd";
  tool: string | null;
  detail: string | null;
  /** the agent's own one-line description of the step */
  summary: string | null;
  ok: boolean | null;
  /** why the step failed */
  error: string | null;
}

/** One action an agentic provider took during a turn, e.g. Read src/main.rs */
export interface ProviderAction {
  tool: string;
  detail: string | null;
  summary?: string | null;
  state: "running" | "done" | "failed";
  error?: string | null;
}

export type ChatStreamEvent =
  | { event: "status"; data: StreamActivity }
  | { event: "activity"; data: ProviderActivityEvent }
  | { event: "token"; data: { text: string } }
  | { event: "step"; data: AgentStep }
  | { event: "pendingApproval"; data: PendingToolCallDto }
  | { event: "permissionRequest"; data: PermissionRequestEvent }
  | { event: "permissionAuto"; data: { tool: string; detail: string | null } }
  | { event: "done"; data: AskResponseDto }
  | { event: "cancelled" }
  | { event: "error"; data: { message: string } };

export interface DailyUsageSummary {
  date: string;
  profile: string;
  turns: number;
  prompt_tokens: number;
  cached_tokens: number;
  output_tokens: number;
  total_cost_usd: number;
  avg_latency_ms: number;
}

export interface ProfileUsageTotals {
  profile: string;
  turns: number;
  total_tokens: number;
  cached_tokens: number;
  total_cost_usd: number;
  avg_latency_ms: number;
}

export interface UsageDashboardDto {
  daily: DailyUsageSummary[];
  by_profile: ProfileUsageTotals[];
  today_tokens: number;
  today_cost_usd: number;
}

export interface ModelUsageTotals {
  model: string;
  turns: number;
  prompt_tokens: number;
  output_tokens: number;
  total_cost_usd: number;
  avg_latency_ms: number;
}

export interface ProviderUsageTotals {
  provider: string;
  turns: number;
  prompt_tokens: number;
  cached_tokens: number;
  output_tokens: number;
  total_cost_usd: number;
  avg_latency_ms: number;
  /** unix seconds */
  last_used_at: number;
  /** turns where the provider reported no token counts */
  turns_without_tokens: number;
  models: ModelUsageTotals[];
}

export interface DailyProviderUsage {
  date: string;
  provider: string;
  turns: number;
  total_tokens: number;
  total_cost_usd: number;
}

export interface QuotaBucket {
  /** models that share this limit, e.g. "Gemini Models" */
  group: string | null;
  /** "5h" | "weekly" */
  window: string;
  /** 0 – 1 */
  remaining_fraction: number;
  /** unix seconds */
  resets_at: number | null;
}

export interface ProviderQuota {
  provider: string;
  status: "ok" | "not_applicable" | "unavailable";
  buckets: QuotaBucket[];
  note: string | null;
  /** unix seconds the reading was taken */
  as_of: number | null;
}

export interface ProviderUsageDto {
  days: number;
  profile: string | null;
  providers: ProviderUsageTotals[];
  daily: DailyProviderUsage[];
}

export interface SaveLearningDto {
  profile: string;
  title: string;
  content: string;
  tags: string[];
}

export interface SqlCheckDto {
  allowed: boolean;
  message: string;
  statement_kinds: string[];
}

export interface GitFileStatusDto {
  status: string;
  path: string;
}

export interface GitModStatusDto {
  repo_root: string;
  branch: string;
  files: GitFileStatusDto[];
  diff_preview: string;
}

export interface CompareRequestDto {
  profile: string;
  prompt: string;
  mod_name?: string | null;
  providers: string[];
}

export interface CompareResultDto {
  provider: string;
  model: string;
  text: string;
  error: string | null;
  latency_ms: number;
  redactions: number;
  metrics: TurnMetrics | null;
}

export interface ExportedSessionDto {
  path: string;
  markdown: string;
}

export interface AutoTitleDto {
  profile: string;
  session_id: string;
  provider_override?: string | null;
  model_override?: string | null;
  user_message: string;
  assistant_message: string;
}

/** A CLI agent asking to use a tool (see ChatStreamEvent::PermissionRequest in Rust). */
export interface PermissionRequestEvent {
  id: string;
  provider: string;
  tool: string;
  detail: string | null;
  description: string | null;
  /** the tool's full input: file content, old/new strings, command… */
  input: Record<string, unknown> | null;
  /** "Always allow Write" / "Always allow `cargo test …`"; null = can't remember safely */
  alwaysLabel: string | null;
  /** what "Always allow" would remember, in words; absent on prompts saved by older versions */
  alwaysScope?: string | null;
}

export type PermissionAnswer = "allow" | "always" | "deny";

export interface PermissionPrompt extends PermissionRequestEvent {
  state: "pending" | "sending" | "allowed" | "always" | "denied" | "auto" | "expired";
  error?: string | null;
}

/** A remembered "always allow" for a profile */
export interface PermissionRule {
  tool: string;
  command_prefix?: string | null;
}

export interface ChatTurn extends ChatMessageDto {
  id: string;
  provider?: string;
  model?: string;
  tools_used?: string[];
  rag_hits?: RagHit[];
  citations?: CitationChunk[];
  searchMatches?: RepoSearchMatchDto[];
  sqlCheckResult?: SqlCheckDto;
  steps?: AgentStep[];
  pending_tool_call?: PendingToolCallDto | null;
  metrics?: TurnMetrics;
  redactions?: number;
  isStreaming?: boolean;
  wasCancelled?: boolean;
  /** latest backend status; cleared when tokens start flowing */
  activity?: StreamActivity | null;
  /** files read / commands run by an agentic CLI provider, in order */
  actions?: ProviderAction[];
  /** tool-permission prompts from the agent during this turn */
  permissions?: PermissionPrompt[];
  createdAt: number;
}

// ---------- Mod Marketplace ----------

export type MarketSort = "stars" | "updated" | "relevance";

export interface RepoCard {
  owner: string;
  repo: string;
  description: string | null;
  stars: number;
  language: string | null;
  pushed_at: string | null;
  html_url: string;
  default_branch: string;
}

export interface RemoteMod {
  path: string;
  /** Pass to install: owner/repo[/subdir] */
  source: string;
  id: string;
  name: string;
  version: string;
  description: string;
  category: string;
  tags: string[];
  tools: number;
  has_ui: boolean;
  has_build: boolean;
  platforms: string[];
  min_omegaz_version: string | null;
  html_url: string;
  installed: boolean;
}

export interface InstallToolDto {
  name: string;
  description: string;
  command: string;
}

export interface InstallPreviewDto {
  /** null when already up to date (nothing to confirm) */
  token: string | null;
  id: string;
  name: string;
  version: string;
  description: string;
  source: string;
  code_url: string;
  commit: string;
  action: "new" | "update" | "up_to_date";
  previous_commit: string | null;
  build_steps: string[];
  knowledge_files: number;
  knowledge_bytes: number;
  tools: InstallToolDto[];
  panel_title: string | null;
  warnings: string[];
  /** null = keep existing (update); [] = all profiles */
  suggested_profiles: string[] | null;
  strict_profiles: string[];
  /** update only: what differs from the installed copy */
  changes: UpdateChangesDto | null;
  /** update only: diff of the two commits on the git host */
  compare_url: string | null;
}

export interface UpdateChangesDto {
  new_build_steps: string[];
  added_tools: string[];
  changed_tools: string[];
  removed_tools: string[];
  /** "Always allow" grants dropped because the command changed or the tool is gone */
  revoked_trust: string[];
}

export interface ManagedToolDto {
  name: string;
  description: string;
  command: string;
  require_approval: boolean;
  trusted: boolean;
  /** local / link mods: the user made this tool ask first, over its manifest */
  asked: boolean;
}

export interface ManagedModDto {
  id: string;
  name: string;
  version: string;
  description: string;
  source: "local" | "link" | "github";
  path: string;
  enabled: boolean;
  /** empty = all profiles */
  profiles: string[];
  repo: string | null;
  subdir: string | null;
  git_ref: string | null;
  commit: string | null;
  has_ui: boolean;
  knowledge_count: number;
  tools: ManagedToolDto[];
  warnings: string[];
}

export interface ManagedModsDto {
  mods: ManagedModDto[];
  errors: { path: string; message: string }[];
  profiles: { name: string; strict: boolean }[];
}

// ---------- Diff apply ----------

export type PatchMode = "check" | "apply" | "revert";

export interface PatchReport {
  mode: PatchMode;
  ok: boolean;
  files: { path: string; added: number; removed: number }[];
  message: string;
}

// ---------- Knowledge ----------

export interface KnowledgeDoc {
  /** relative to the profile's knowledge folder */
  path: string;
  absolute_path: string;
  title: string;
  size: number;
  /** seconds since epoch */
  modified: number;
  indexed: boolean;
  embedded: boolean;
}

export interface EmbeddingHealth {
  host: string;
  model: string;
  reachable: boolean;
  installed: boolean;
  error: string | null;
}

export interface KnowledgeOverview {
  profile: string;
  dir: string;
  files: KnowledgeDoc[];
  embedding: EmbeddingHealth;
}

export interface KnowledgeSyncReport {
  indexed: number;
  unchanged: number;
  removed: number;
  embedded: number;
  total: number;
  embedded_total: number;
  embed_error: string | null;
  /** chunks embedded in this run (documents are split into ~1,200-character pieces) */
  chunks: number;
}

export interface KnowledgeImportResult {
  added: string[];
  skipped: string[];
}

export type DocStatus = KnowledgeDoc;

export interface DocFrontmatter {
  title?: string | null;
  kind?: string | null;
  scope?: string | null;
  projects: string[];
  tags: string[];
  sources: string[];
  updated_at?: string | null;
}

export interface WikiNodeDto {
  path: string;
  kind: string;
  title: string;
  summary: string;
  scope: string;
  projects: string[];
  tags: string[];
  sources: string[];
  compiled_at?: number | null;
  updated_at: number;
  backlink_count: number;
  outlink_count: number;
}

export interface WikiBacklinkDto {
  src_path: string;
  src_title: string;
  src_kind: string;
  edge_type: string;
}

export interface WikiOverviewDto {
  profile: string;
  dir: string;
  nodes: WikiNodeDto[];
  projects: string[];
  files: DocStatus[];
  embedding: EmbeddingHealth;
}

export interface WikiDocDetailDto {
  rel_path: string;
  abs_path: string;
  frontmatter: DocFrontmatter;
  body: string;
  raw: string;
  is_editable: boolean;
  backlinks: WikiBacklinkDto[];
  wikilinks: string[];
}

export interface WikiAskContext {
  title: string;
  relPath: string;
  body: string;
  projects: string[];
}

// ---------- Cowork Mode (Phase 1) ----------

export type CoworkAutonomy = "ask_every_step" | "sandbox" | "trusted";

/** What a Cowork agent may do without asking (crates/omegaz-core/src/cowork.rs) */
export type PermissionLevel = "read_only" | "ask" | "half" | "full";

export type TaskStatus =
  | "planning"
  | "awaiting_plan_approval"
  | "running"
  | "paused"
  | "needs_approval"
  | "review"
  | "done"
  | "failed";

export type StepStatus =
  | "pending"
  | "running"
  | "needs_approval"
  | "done"
  | "failed"
  | "skipped";

export interface CoworkStep {
  id: string;
  title: string;
  status: StepStatus;
  output: string;
  actions: string[];
  started_at: number | null;
  finished_at: number | null;
  /** extra instructions for this step, e.g. a verification fix's error summary */
  detail?: string | null;
}

export interface VerifyResult {
  command: string;
  success: boolean;
  exit_code: number | null;
  timed_out: boolean;
  duration_ms: number;
  output_tail: string;
}

/** The Cowork verification gate's latest result */
export interface VerificationState {
  status: "running" | "passed" | "failed" | "fixing" | "skipped";
  /** "file" = .omegaz/verify.toml, "detected" = from Cargo.toml / package.json */
  source: "file" | "detected";
  runs: number;
  max_fix_attempts: number;
  results: VerifyResult[];
  note?: string | null;
}

export interface CoworkTask {
  id: string;
  profile: string;
  goal: string;
  workspace: string;
  constraints: string;
  attachments?: AttachmentDto[];
  provider: string;
  model: string;
  effort?: string | null;
  autonomy: CoworkAutonomy;
  /** absent on tasks from before permission levels: "half" */
  permission_level?: PermissionLevel;
  status: TaskStatus;
  plan: CoworkStep[];
  steering: string[];
  summary: string | null;
  /** true = works directly in the workspace (no sandbox copy) */
  sandbox_disabled?: boolean;
  /** the private copy the agent works in, once the first step ran */
  sandbox?: SandboxInfo | null;
  review_log?: ReviewEntry[];
  verification?: VerificationState | null;
  /** sandbox files the user changed in the Files tab */
  user_edited?: string[];
  created_at: number;
  updated_at: number;
}

export interface SandboxInfo {
  root: string;
  work_dir: string;
  files: number;
  bytes: number;
  from_git: boolean;
  created_at: number;
}

export interface ReviewEntry {
  path: string;
  action: "accepted" | "overwritten" | "rejected" | "partially_accepted";
  at: number;
}

export interface SandboxFileChange {
  path: string;
  kind: "added" | "modified" | "deleted";
  added: number;
  removed: number;
  binary: boolean;
  diff: string;
  truncated: boolean;
}

export interface CoworkChangeset {
  task: CoworkTask;
  has_sandbox: boolean;
  files: SandboxFileChange[];
}

export type SandboxAcceptOutcome =
  | { result: "applied" }
  | { result: "conflict"; message: string };

export interface CreateCoworkTaskDto {
  profile: string;
  goal: string;
  workspace?: string;
  constraints?: string;
  provider?: string | null;
  model?: string | null;
  effort?: string | null;
  autonomy?: CoworkAutonomy;
  /** default "half" */
  permission_level?: PermissionLevel;
  /** false = edit the workspace directly; default true (sandbox copy) */
  sandbox?: boolean;
  attachments?: AttachmentDto[];
}

export type CoworkStepEvent =
  | { event: "token"; data: { text: string } }
  | { event: "activity"; data: ProviderActivityEvent }
  | { event: "permissionRequest"; data: PermissionRequestEvent }
  | { event: "permissionAuto"; data: { tool: string; detail: string | null } }
  | { event: "stepUpdated"; data: CoworkTask }
  | { event: "done"; data: CoworkTask }
  | { event: "error"; data: { message: string } };

// ---------- Cowork background runs (phase 3) ----------

export type CoworkRunEvent =
  | { kind: "stepStarted"; stepIndex: number }
  | { kind: "step"; event: CoworkStepEvent }
  | {
      kind: "finished";
      /** review | needs_approval | paused | stopped | failed | done */
      reason: string;
      task: CoworkTask | null;
      error: string | null;
    };

export interface CoworkRunEventDto {
  taskId: string;
  event: CoworkRunEvent;
}

export interface CoworkActiveRun {
  taskId: string;
  stepIndex: number;
  pausing: boolean;
}

/** Live view of one task's background run */
export interface CoworkLiveRun {
  running: boolean;
  pausing: boolean;
  /** step currently (or last) running */
  stepIndex: number | null;
  tokens: string;
  actions: ProviderAction[];
  prompts: PermissionPrompt[];
  error: string | null;
  /** how the last run ended */
  finishedReason: string | null;
}

// ---------- Deep research (crates/omegaz-core/src/research/pipeline.rs) ----------

export interface SubQuestion {
  id: number;
  question: string;
  queries: string[];
}

export interface ReportSource {
  number: number;
  url: string;
  title: string;
  excerpt: string;
}

export interface ResearchReport {
  question: string;
  /** report Markdown, including a generated "## Sources" section */
  markdown: string;
  sub_questions: SubQuestion[];
  sources: ReportSource[];
  evidence_count: number;
  critic_rounds: number;
  open_gaps: string[];
  warnings: string[];
}

export type ResearchEvent =
  | { kind: "planned"; subQuestions: SubQuestion[] }
  | { kind: "searching"; subQuestionId: number; query: string }
  | { kind: "reading"; subQuestionId: number; url: string }
  | { kind: "extracted"; subQuestionId: number; claims: number }
  | { kind: "critic"; round: number; gaps: string[] }
  | { kind: "followUp"; subQuestions: SubQuestion[] }
  | { kind: "writing" }
  | { kind: "warning"; message: string };

export interface DeepResearchRequest {
  profile: string;
  question: string;
  providerOverride?: string | null;
  modelOverride?: string | null;
  attachments?: AttachmentDto[];
}

export interface DeepResearchResult {
  report: ResearchReport;
  searchProvider: string;
  provider: string;
  model: string;
  durationMs: number;
  redactions: number;
}

export interface ResearchStatus {
  searchProvider: string | null;
  problem: string | null;
}

// ---------- Cowork Files tab (src-tauri/src/cowork_files.rs) ----------

export interface DirEntry {
  name: string;
  /** relative to the task folder, "/"-separated */
  path: string;
  is_dir: boolean;
  size: number;
}

export interface FolderListing {
  /** "sandbox" = the task's copy (editable); "workspace" = the real project, read-only */
  root: "sandbox" | "workspace";
  editable: boolean;
  entries: DirEntry[];
}

export interface FileContent {
  path: string;
  /** null for binary or too-large files */
  content: string | null;
  binary: boolean;
  too_large: boolean;
  size: number;
  version: string;
}

export interface FileVersions {
  original: string | null;
  current: string | null;
  binary: boolean;
}

export interface SavedFile {
  version: string;
  task: CoworkTask;
}

/** One @@ hunk of a sandbox file's diff (apply part of a file) */
export interface DiffHunk {
  index: number;
  header: string;
  /** the hunk with its header, as a patch */
  text: string;
  added: number;
  removed: number;
}
