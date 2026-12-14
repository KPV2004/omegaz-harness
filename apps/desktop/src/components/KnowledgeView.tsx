import { confirmDialog } from "./ConfirmDialog";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
} from "react";
import {
  formatIpcError,
  knowledgeAddPaths,
  knowledgeDelete,
  knowledgePickFiles,
  knowledgePullEmbedModel,
  knowledgeReadDoc,
  knowledgeSync,
  knowledgeWikiOverview,
  knowledgeWriteDoc,
  openLocalFile,
  ragSearch,
  saveLearning,
} from "../ipc";
import type {
  DocFrontmatter,
  DocStatus,
  KnowledgeSyncReport,
  RagHit,
  WikiAskContext,
  WikiDocDetailDto,
  WikiNodeDto,
  WikiOverviewDto,
} from "../types";
import { fileVisual } from "./fileIcons";
import { useDialogFocus } from "./useDialogFocus";
import { Icon } from "./Icon";
import { MarkdownRenderer } from "./MarkdownRenderer";

interface KnowledgeViewProps {
  profile: string | null;
  isTauri: boolean;
  onAskAiAboutPage?: (ctx: WikiAskContext) => void;
}

type KbTab = "wiki" | "sources";
type Notice = { tone: "ok" | "warn" | "error"; text: string } | null;

const WIKILINK_HREF_PREFIX = "#kb-wikilink:";

/**
 * Profile-scoped LLM Wiki & Sources workspace.
 */
export function KnowledgeView({
  profile,
  isTauri,
  onAskAiAboutPage,
}: KnowledgeViewProps) {
  const [activeTab, setActiveTab] = useState<KbTab>("wiki");
  const [projectFilter, setProjectFilter] = useState<string | null>(null);
  const [overview, setOverview] = useState<WikiOverviewDto | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<null | "sync" | "add" | "pull" | "save">(null);
  const [notice, setNotice] = useState<Notice>(null);
  const [dragging, setDragging] = useState(false);

  // Header status popover
  const [statusOpen, setStatusOpen] = useState(false);
  const statusWrapRef = useRef<HTMLDivElement | null>(null);

  // Selected document & editor state
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [docDetail, setDocDetail] = useState<WikiDocDetailDto | null>(null);
  const [docLoading, setDocLoading] = useState(false);
  const [docError, setDocError] = useState<string | null>(null);
  const [isEditing, setIsEditing] = useState(false);

  // Edit form fields
  const [editTitle, setEditTitle] = useState("");
  const [editScopeMode, setEditScopeMode] = useState<"shared" | "project">("shared");
  const [editScopeProject, setEditScopeProject] = useState("");
  const [editProjects, setEditProjects] = useState("");
  const [editTags, setEditTags] = useState("");
  const [editBody, setEditBody] = useState("");

  // Sidebar search & RAG search
  const [searchQuery, setSearchQuery] = useState("");
  const [ragHits, setRagHits] = useState<RagHit[] | null>(null);
  const [ragLoading, setRagLoading] = useState(false);
  const [ragError, setRagError] = useState<string | null>(null);

  // New Wiki Page dialog
  const [newPageOpen, setNewPageOpen] = useState(false);
  const newPageDialogRef = useRef<HTMLFormElement>(null);
  const newPageTrapTab = useDialogFocus(newPageDialogRef, newPageOpen);
  const [newPageTitle, setNewPageTitle] = useState("");
  const [newPageScopeMode, setNewPageScopeMode] = useState<"shared" | "project">("shared");
  const [newPageScopeProject, setNewPageScopeProject] = useState("");
  const [newPageProjects, setNewPageProjects] = useState("");
  const [newPageTags, setNewPageTags] = useState("");

  // Sources tab inline controls
  const [noteOpen, setNoteOpen] = useState(false);
  const [noteTitle, setNoteTitle] = useState("");
  const [noteContent, setNoteContent] = useState("");
  const [manualPathOpen, setManualPathOpen] = useState(false);
  const [manualPath, setManualPath] = useState("");

  // Close status popover on outside click / Escape
  useEffect(() => {
    if (!statusOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (statusWrapRef.current && !statusWrapRef.current.contains(e.target as Node)) {
        setStatusOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setStatusOpen(false);
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [statusOpen]);

  const loadOverview = useCallback(
    async (filterOverride?: string | null) => {
      if (!isTauri || !profile) return null;
      const effectiveFilter =
        filterOverride !== undefined ? filterOverride : projectFilter;
      try {
        const data = await knowledgeWikiOverview(profile, effectiveFilter);
        setOverview(data);
        setLoadError(null);
        return data;
      } catch (err) {
        setLoadError(formatIpcError(err));
        return null;
      }
    },
    [isTauri, profile, projectFilter]
  );

  const openDoc = useCallback(
    async (relPath: string, startEditing = false) => {
      if (!isTauri || !profile) return;
      setSelectedPath(relPath);
      setDocLoading(true);
      setDocError(null);
      setIsEditing(false);
      try {
        const detail = await knowledgeReadDoc(profile, relPath);
        setDocDetail(detail);
        if (startEditing && detail.is_editable) {
          populateEditorFields(detail);
          setIsEditing(true);
        }
      } catch (err) {
        setDocDetail(null);
        setDocError(formatIpcError(err));
      } finally {
        setDocLoading(false);
      }
    },
    [isTauri, profile]
  );

  const populateEditorFields = (detail: WikiDocDetailDto) => {
    const fm = detail.frontmatter;
    setEditTitle(fm.title ?? deriveTitleFromPath(detail.rel_path));
    const scopeStr = (fm.scope ?? "shared").trim();
    if (scopeStr.startsWith("project:")) {
      setEditScopeMode("project");
      setEditScopeProject(scopeStr.slice("project:".length).trim());
    } else if (scopeStr === "project") {
      setEditScopeMode("project");
      setEditScopeProject(fm.projects[0] ?? "");
    } else {
      setEditScopeMode("shared");
      setEditScopeProject("");
    }
    setEditProjects(fm.projects.join(", "));
    setEditTags(fm.tags.join(", "));
    setEditBody(detail.body);
  };

  const sync = useCallback(
    async (quiet = false) => {
      if (!profile) return;
      setBusy("sync");
      try {
        const report = await knowledgeSync(profile);
        if (!quiet || report.indexed || report.removed) {
          setNotice(describeSync(report));
        }
      } catch (err) {
        setNotice({ tone: "error", text: formatIpcError(err) });
      } finally {
        setBusy(null);
        await loadOverview();
      }
    },
    [profile, loadOverview]
  );

  // Reset state when profile changes
  useEffect(() => {
    setOverview(null);
    setProjectFilter(null);
    setSelectedPath(null);
    setDocDetail(null);
    setDocError(null);
    setIsEditing(false);
    setNotice(null);
    setRagHits(null);
    setSearchQuery("");
    if (!isTauri || !profile) return;
    void loadOverview(null).then(() => sync(true));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isTauri, profile]);

  // Reload overview when projectFilter changes
  useEffect(() => {
    if (!isTauri || !profile) return;
    void loadOverview(projectFilter);
  }, [isTauri, profile, projectFilter, loadOverview]);

  // Auto-select default doc (index.md -> first wiki page -> first node) when overview loads
  useEffect(() => {
    if (!overview) return;
    const nodes = overview.nodes;
    if (nodes.length === 0) {
      if (selectedPath !== null) {
        setSelectedPath(null);
        setDocDetail(null);
      }
      return;
    }
    const stillExists =
      selectedPath !== null && nodes.some((n) => n.path === selectedPath);
    if (stillExists) return;

    const pinned = nodes.find((n) => n.path.toLowerCase() === "index.md");
    const firstWiki = nodes.find(
      (n) => n.kind === "wiki" || n.kind === "concept"
    );
    const target = pinned ?? firstWiki ?? nodes[0];
    if (target) {
      void openDoc(target.path);
    }
  }, [overview, selectedPath, openDoc]);

  const addPaths = useCallback(
    async (paths: string[], targetSubdir: string | null = "sources") => {
      if (!profile || paths.length === 0) return;
      setBusy("add");
      try {
        const r = await knowledgeAddPaths(profile, paths, targetSubdir);
        const parts = [
          `Added ${r.added.length} ${r.added.length === 1 ? "file" : "files"}`,
        ];
        if (r.skipped.length) {
          parts.push(`skipped ${r.skipped.length}: ${r.skipped.join("; ")}`);
        }
        setNotice({
          tone: r.skipped.length ? "warn" : "ok",
          text: parts.join(" · "),
        });
      } catch (err) {
        setNotice({ tone: "error", text: formatIpcError(err) });
      } finally {
        setBusy(null);
      }
      await sync(true);
    },
    [profile, sync]
  );

  const handlePickAndImport = useCallback(
    async (allowDirectories = false) => {
      if (!profile || busy !== null) return;
      try {
        const paths = await knowledgePickFiles(allowDirectories);
        if (paths.length > 0) {
          await addPaths(paths, "sources");
        }
      } catch (err) {
        setNotice({ tone: "error", text: formatIpcError(err) });
      }
    },
    [profile, busy, addPaths]
  );

  // Drag-and-drop from Finder / Explorer
  useEffect(() => {
    if (!isTauri) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void import("@tauri-apps/api/webview").then(({ getCurrentWebview }) =>
      getCurrentWebview()
        .onDragDropEvent((event) => {
          const p = event.payload;
          if (p.type === "enter" || p.type === "over") setDragging(true);
          else if (p.type === "leave") setDragging(false);
          else if (p.type === "drop") {
            setDragging(false);
            void addPaths(p.paths, "sources");
          }
        })
        .then((fn) => {
          if (disposed) fn();
          else unlisten = fn;
        })
    );
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [isTauri, addPaths]);

  const nodes = overview?.nodes ?? [];
  const files = overview?.files ?? [];
  const projects = overview?.projects ?? [];
  const emb = overview?.embedding;

  const nodeByPath = useMemo(() => {
    const map = new Map<string, WikiNodeDto>();
    for (const n of nodes) map.set(n.path, n);
    return map;
  }, [nodes]);

  const fileByPath = useMemo(() => {
    const map = new Map<string, DocStatus>();
    for (const f of files) map.set(f.path, f);
    return map;
  }, [files]);

  // Filtered nodes for the left sidebar
  const filteredNodes = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return nodes;
    return nodes.filter(
      (n) =>
        n.title.toLowerCase().includes(q) ||
        n.path.toLowerCase().includes(q) ||
        n.summary.toLowerCase().includes(q) ||
        n.tags.some((t) => t.toLowerCase().includes(q)) ||
        n.projects.some((p) => p.toLowerCase().includes(q))
    );
  }, [nodes, searchQuery]);

  const groupedNodes = useMemo(() => {
    const pinned: WikiNodeDto[] = [];
    const wikiPages: WikiNodeDto[] = [];
    const sourceNodes: WikiNodeDto[] = [];

    for (const n of filteredNodes) {
      if (n.path.toLowerCase() === "index.md") {
        pinned.push(n);
      } else if (n.kind === "wiki" || n.kind === "concept") {
        wikiPages.push(n);
      } else {
        sourceNodes.push(n);
      }
    }
    return { pinned, wikiPages, sourceNodes };
  }, [filteredNodes]);

  // Source items for the Sources tab
  const sourceRows = useMemo(() => {
    const seen = new Set<string>();
    const rows: Array<{
      path: string;
      title: string;
      absolutePath: string | null;
      size: number;
      modified: number;
      indexed: boolean;
      embedded: boolean;
      projects: string[];
      kind: string;
    }> = [];

    for (const f of files) {
      const node = nodeByPath.get(f.path);
      const isSource =
        node?.kind === "source" ||
        f.path.startsWith("sources/") ||
        /\.(pdf|txt)$/i.test(f.path) ||
        (!node && !f.path.startsWith("wiki/") && f.path.toLowerCase() !== "index.md");
      if (!isSource) continue;
      seen.add(f.path);
      rows.push({
        path: f.path,
        title: node?.title || f.title,
        absolutePath: f.absolute_path,
        size: f.size,
        modified: f.modified,
        indexed: f.indexed,
        embedded: f.embedded,
        projects: node?.projects ?? [],
        kind: node?.kind ?? "source",
      });
    }

    // Include any source nodes not present in overview.files
    for (const n of nodes) {
      if (seen.has(n.path)) continue;
      if (n.kind === "source" || n.path.startsWith("sources/")) {
        const file = fileByPath.get(n.path);
        rows.push({
          path: n.path,
          title: n.title,
          absolutePath: file?.absolute_path ?? null,
          size: file?.size ?? 0,
          modified: file?.modified ?? n.updated_at,
          indexed: file?.indexed ?? true,
          embedded: file?.embedded ?? false,
          projects: n.projects,
          kind: n.kind,
        });
      }
    }

    return rows;
  }, [files, nodes, nodeByPath, fileByPath]);

  const handleRunRagSearch = async () => {
    if (!profile || !searchQuery.trim()) return;
    setRagLoading(true);
    setRagError(null);
    try {
      const hits = await ragSearch(profile, searchQuery.trim());
      setRagHits(hits);
    } catch (err) {
      setRagError(formatIpcError(err));
    } finally {
      setRagLoading(false);
    }
  };

  const handleOpenNewPageForm = (prefillTitle = "") => {
    setNewPageTitle(prefillTitle);
    if (projectFilter) {
      setNewPageScopeMode("project");
      setNewPageScopeProject(projectFilter);
      setNewPageProjects(projectFilter);
    } else {
      setNewPageScopeMode("shared");
      setNewPageScopeProject("");
      setNewPageProjects("");
    }
    setNewPageTags("");
    setNewPageOpen(true);
    setActiveTab("wiki");
  };

  const handleCreateWikiPage = async () => {
    if (!profile || !newPageTitle.trim()) return;
    const title = newPageTitle.trim();
    const slug = slugify(title);
    const relPath = `wiki/${slug}.md`;
    const parsedProjects = parseCsv(newPageProjects);
    const scopeProj = newPageScopeProject.trim() || parsedProjects[0] || "";
    const scope =
      newPageScopeMode === "project" && scopeProj
        ? `project:${scopeProj}`
        : "shared";
    if (
      newPageScopeMode === "project" &&
      scopeProj &&
      !parsedProjects.includes(scopeProj)
    ) {
      parsedProjects.unshift(scopeProj);
    }

    const frontmatter: DocFrontmatter = {
      title,
      kind: "wiki",
      scope,
      projects: parsedProjects,
      tags: parseCsv(newPageTags),
      sources: [],
      updated_at: new Date().toISOString().slice(0, 10),
    };
    const initialBody = `# ${title}\n\n`;

    setBusy("save");
    try {
      const created = await knowledgeWriteDoc(
        profile,
        relPath,
        frontmatter,
        initialBody
      );
      setNewPageOpen(false);
      setNewPageTitle("");
      setNewPageTags("");
      setNotice({ tone: "ok", text: `Created wiki page "${title}"` });
      await loadOverview();
      setSelectedPath(created.rel_path);
      setDocDetail(created);
      populateEditorFields(created);
      setIsEditing(true);
    } catch (err) {
      setNotice({ tone: "error", text: formatIpcError(err) });
    } finally {
      setBusy(null);
    }
  };

  const handleSaveDoc = useCallback(async () => {
    if (!profile || !docDetail) return;
    const title = editTitle.trim() || deriveTitleFromPath(docDetail.rel_path);
    const parsedProjects = parseCsv(editProjects);
    const scopeProj = editScopeProject.trim() || parsedProjects[0] || "";
    const scope =
      editScopeMode === "project" && scopeProj
        ? `project:${scopeProj}`
        : "shared";
    if (
      editScopeMode === "project" &&
      scopeProj &&
      !parsedProjects.includes(scopeProj)
    ) {
      parsedProjects.unshift(scopeProj);
    }

    const frontmatter: DocFrontmatter = {
      title,
      kind: docDetail.frontmatter.kind ?? inferKindFromPath(docDetail.rel_path),
      scope,
      projects: parsedProjects,
      tags: parseCsv(editTags),
      sources: docDetail.frontmatter.sources ?? [],
      updated_at: new Date().toISOString().slice(0, 10),
    };

    setBusy("save");
    try {
      const updated = await knowledgeWriteDoc(
        profile,
        docDetail.rel_path,
        frontmatter,
        editBody
      );
      setDocDetail(updated);
      setIsEditing(false);
      setNotice({ tone: "ok", text: `Saved "${title}"` });
      await loadOverview();
    } catch (err) {
      setNotice({ tone: "error", text: formatIpcError(err) });
    } finally {
      setBusy(null);
    }
  }, [
    profile,
    docDetail,
    editTitle,
    editScopeMode,
    editScopeProject,
    editProjects,
    editTags,
    editBody,
    loadOverview,
  ]);

  // Cmd/Ctrl+S shortcut while editing
  useEffect(() => {
    if (!isEditing) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void handleSaveDoc();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isEditing, handleSaveDoc]);

  const handleDeleteDoc = async (relPath: string, displayTitle: string) => {
    if (!profile) return;
    const ok = await confirmDialog({
      title: `Delete "${displayTitle}"?`,
      message: `${relPath} is removed from ${profile}'s knowledge folder and the search index.`,
      confirmLabel: "Delete",
      danger: true,
    });
    if (!ok) return;
    try {
      await knowledgeDelete(profile, relPath);
      if (selectedPath === relPath) {
        setSelectedPath(null);
        setDocDetail(null);
        setIsEditing(false);
      }
      setNotice({ tone: "ok", text: `Deleted "${relPath}"` });
      await sync(true);
    } catch (err) {
      setNotice({ tone: "error", text: formatIpcError(err) });
    }
  };

  const resolveWikilinkTarget = useCallback(
    (target: string): WikiNodeDto | null => {
      const cleaned = target.split("|")[0].trim();
      const lower = cleaned.toLowerCase();
      const slug = slugify(cleaned);

      return (
        nodes.find((n) => n.path.toLowerCase() === lower) ??
        nodes.find((n) => n.path.toLowerCase() === `${lower}.md`) ??
        nodes.find((n) => n.path.toLowerCase() === `wiki/${slug}.md`) ??
        nodes.find((n) => n.title.toLowerCase() === lower) ??
        nodes.find((n) => stemOf(n.path).toLowerCase() === lower) ??
        nodes.find((n) => stemOf(n.path).toLowerCase() === slug) ??
        null
      );
    },
    [nodes]
  );

  const handleNavigateWikilink = useCallback(
    (rawTarget: string) => {
      const target = rawTarget.split("|")[0].trim();
      if (!target) return;
      const match = resolveWikilinkTarget(target);
      if (match) {
        setActiveTab("wiki");
        void openDoc(match.path);
      } else {
        handleOpenNewPageForm(target);
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [resolveWikilinkTarget, openDoc, projectFilter]
  );

  const handleViewerClick = (e: ReactMouseEvent<HTMLDivElement>) => {
    const anchor = (e.target as HTMLElement).closest("a");
    if (!anchor) return;
    const href = anchor.getAttribute("href");
    if (href && href.startsWith(WIKILINK_HREF_PREFIX)) {
      e.preventDefault();
      const decoded = decodeURIComponent(href.slice(WIKILINK_HREF_PREFIX.length));
      handleNavigateWikilink(decoded);
    }
  };

  const handleOpenSourceRef = (sourceRef: string) => {
    const match =
      nodes.find((n) => n.path === sourceRef) ??
      nodes.find((n) => n.path.endsWith(`/${sourceRef}`)) ??
      resolveWikilinkTarget(sourceRef);
    if (match) {
      setActiveTab("wiki");
      void openDoc(match.path);
      return;
    }
    const file =
      files.find((f) => f.path === sourceRef) ??
      files.find((f) => f.path.endsWith(`/${sourceRef}`));
    if (file) {
      void openLocalFile(file.absolute_path).catch(() => undefined);
    }
  };

  const handlePullEmbedModel = async () => {
    if (!emb) return;
    setBusy("pull");
    setNotice({
      tone: "ok",
      text: `Downloading ${emb.model}… this can take a few minutes.`,
    });
    try {
      await knowledgePullEmbedModel();
      setNotice({
        tone: "ok",
        text: `${emb.model} installed. Embedding your documents…`,
      });
    } catch (err) {
      setNotice({ tone: "error", text: formatIpcError(err) });
      setBusy(null);
      return;
    }
    setBusy(null);
    await sync();
  };

  if (!isTauri) {
    return (
      <div className="kb-shell">
        <div className="kb-empty-state">
          The Knowledge workspace needs the omegaZ desktop app.
        </div>
      </div>
    );
  }

  if (!profile) {
    return (
      <div className="kb-shell">
        <div className="kb-empty-state">
          Select a profile to view its Knowledge wiki and sources.
        </div>
      </div>
    );
  }

  const indexedCount = files.filter((f) => f.indexed).length;
  const embeddedCount = files.filter((f) => f.embedded).length;
  const vectorOn = Boolean(emb?.installed) && embeddedCount > 0;
  const totalPages = nodes.length || files.length;
  const activeNode = selectedPath ? nodeByPath.get(selectedPath) ?? null : null;
  const activeDocTitle =
    docDetail?.frontmatter.title ||
    activeNode?.title ||
    (docDetail ? deriveTitleFromPath(docDetail.rel_path) : "");
  // the header already shows the title: drop a first heading that only repeats it
  const renderedMarkdown = docDetail
    ? preprocessWikilinks(stripTitleHeading(docDetail.body, activeDocTitle))
    : "";
  const isGeneratedIndex = docDetail?.rel_path.toLowerCase() === "index.md" &&
    docDetail.body.includes("omegaz:index");
  const connectionCount = docDetail
    ? docDetail.backlinks.length +
      docDetail.wikilinks.length +
      docDetail.frontmatter.sources.length
    : 0;
  const readMinutes = docDetail
    ? Math.max(1, Math.round(docDetail.body.length / 1100))
    : 0;
  const activeDocScope =
    docDetail?.frontmatter.scope || activeNode?.scope || "shared";
  const activeDocProjects =
    docDetail?.frontmatter.projects.length
      ? docDetail.frontmatter.projects
      : activeNode?.projects ?? [];
  const activeDocTags =
    docDetail?.frontmatter.tags.length
      ? docDetail.frontmatter.tags
      : activeNode?.tags ?? [];

  return (
    <div className={`kb-shell ${dragging ? "is-dragging" : ""}`}>
      {/* Header */}
      <header className="kb-header">
        <div className="kb-header-left">
          <div className="kb-title-group">
            <h2 className="kb-title">Knowledge</h2>
            <span className="kb-profile-badge">{profile}</span>
          </div>

          <select
            className="kb-project-select"
            value={projectFilter ?? ""}
            onChange={(e) =>
              setProjectFilter(e.target.value ? e.target.value : null)
            }
            aria-label="Filter by project scope"
          >
            <option value="">All Projects</option>
            {projects.map((p) => (
              <option key={p} value={p}>
                {p}
              </option>
            ))}
          </select>

          <nav className="kb-tabs" role="tablist" aria-label="Knowledge views">
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "wiki"}
              className={`kb-tab ${activeTab === "wiki" ? "is-active" : ""}`}
              onClick={() => setActiveTab("wiki")}
            >
              <Icon name="book" size={13} />
              Wiki
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "sources"}
              className={`kb-tab ${activeTab === "sources" ? "is-active" : ""}`}
              onClick={() => setActiveTab("sources")}
            >
              <Icon name="folder" size={13} />
              Sources
              <span className="kb-tab-count">{sourceRows.length}</span>
            </button>
          </nav>
        </div>

        <div className="kb-header-right">
          <div className="kb-status-wrap" ref={statusWrapRef}>
            <button
              type="button"
              className={`kb-status-pill ${statusOpen ? "is-open" : ""}`}
              onClick={() => setStatusOpen((v) => !v)}
              aria-expanded={statusOpen}
              title="Knowledge index and embedding status"
            >
              <span
                className={`kb-status-dot ${
                  busy === "sync" || busy === "pull"
                    ? "is-busy"
                    : vectorOn
                      ? "is-hybrid"
                      : "is-keyword"
                }`}
              />
              <span>
                {busy === "sync"
                  ? "Indexing…"
                  : busy === "pull"
                    ? "Downloading model…"
                    : `${totalPages} ${totalPages === 1 ? "page" : "pages"} · ${
                        vectorOn ? "Hybrid" : "Keyword"
                      }`}
              </span>
              <Icon name="chevron-down" size={12} />
            </button>

            {statusOpen && (
              <div className="kb-status-popover" role="dialog" aria-label="Knowledge status">
                <div className="kb-status-popover-head">
                  <span className="kb-status-popover-title">Index Status</span>
                  <button
                    type="button"
                    className="kb-icon-btn"
                    onClick={() => setStatusOpen(false)}
                    aria-label="Close status popover"
                  >
                    <Icon name="x" size={13} />
                  </button>
                </div>

                {overview && (
                  <button
                    type="button"
                    className="kb-status-dir"
                    onClick={() =>
                      void openLocalFile(overview.dir).catch(() => undefined)
                    }
                    title="Open knowledge directory"
                  >
                    <Icon name="folder" size={12} />
                    <span>{overview.dir}</span>
                  </button>
                )}

                <div className="kb-status-metrics">
                  <div className="kb-status-metric">
                    <span className="kb-status-metric-label">Indexed</span>
                    <span className="kb-status-metric-value">
                      {indexedCount}/{files.length}
                    </span>
                  </div>
                  <div className="kb-status-metric">
                    <span className="kb-status-metric-label">Embedded</span>
                    <span className="kb-status-metric-value">
                      {embeddedCount}/{files.length}
                    </span>
                  </div>
                  <div className="kb-status-metric">
                    <span className="kb-status-metric-label">Search</span>
                    <span className="kb-status-metric-value">
                      {vectorOn ? "Hybrid" : "Keyword"}
                    </span>
                  </div>
                </div>

                <div className="kb-status-actions">
                  <button
                    type="button"
                    className="kb-btn"
                    onClick={() => void sync()}
                    disabled={busy !== null}
                  >
                    <Icon
                      name="refresh"
                      size={13}
                      className={busy === "sync" ? "is-spinning" : undefined}
                    />
                    {busy === "sync" ? "Syncing…" : "Sync now"}
                  </button>
                </div>

                {emb && !emb.installed && (
                  <div className="kb-status-embed">
                    <p className="kb-status-embed-text">
                      {emb.reachable ? (
                        <>
                          Embedding model <code>{emb.model}</code> is not
                          installed. Install it for semantic + Thai hybrid
                          search.
                        </>
                      ) : (
                        <>
                          Ollama is offline at <code>{emb.host}</code>. Start
                          Ollama to enable vector search with{" "}
                          <code>{emb.model}</code>.
                        </>
                      )}
                    </p>
                    {emb.reachable && (
                      <button
                        type="button"
                        className="kb-btn kb-btn-primary"
                        onClick={() => void handlePullEmbedModel()}
                        disabled={busy !== null}
                      >
                        {busy === "pull"
                          ? "Downloading…"
                          : `Install ${emb.model} (~1.2 GB)`}
                      </button>
                    )}
                  </div>
                )}
              </div>
            )}
          </div>

          <button
            type="button"
            className="kb-btn kb-btn-primary"
            onClick={() => void handlePickAndImport(false)}
            disabled={busy !== null}
          >
            <Icon name="plus" size={13} />
            {busy === "add" ? "Importing…" : "Add Source"}
          </button>
        </div>
      </header>

      {/* Inline errors / notices */}
      {loadError && (
        <div className="kb-notice is-error" role="alert">
          <span>{loadError}</span>
          <button
            type="button"
            className="kb-icon-btn"
            onClick={() => setLoadError(null)}
            aria-label="Dismiss error"
          >
            <Icon name="x" size={12} />
          </button>
        </div>
      )}

      {notice && (
        <div className={`kb-notice is-${notice.tone}`} role="status">
          <span>{notice.text}</span>
          <button
            type="button"
            className="kb-icon-btn"
            onClick={() => setNotice(null)}
            aria-label="Dismiss notice"
          >
            <Icon name="x" size={12} />
          </button>
        </div>
      )}

      {/* Main Content */}
      {activeTab === "wiki" ? (
        <div className={`kb-wiki-layout ${docDetail && connectionCount > 0 ? "has-inspector" : ""}`}>
          {/* Left Sidebar */}
          <aside className="kb-wiki-sidebar" aria-label="Wiki navigation">
            <form
              className="kb-search-box"
              onSubmit={(e) => {
                e.preventDefault();
                void handleRunRagSearch();
              }}
            >
              <Icon name="search" size={13} className="kb-search-icon" />
              <input
                className="kb-search-input"
                type="text"
                placeholder="Search wiki & docs…"
                value={searchQuery}
                onChange={(e) => {
                  setSearchQuery(e.target.value);
                  if (!e.target.value.trim()) {
                    setRagHits(null);
                    setRagError(null);
                  }
                }}
                aria-label="Search wiki and documents"
              />
              {searchQuery.trim() && (
                <button
                  type="submit"
                  className="kb-search-rag-btn"
                  disabled={ragLoading}
                  title="Run deep RAG content search"
                >
                  {ragLoading ? "…" : "RAG"}
                </button>
              )}
            </form>

            <button
              type="button"
              className="kb-new-page-btn"
              onClick={() => handleOpenNewPageForm("")}
            >
              <Icon name="plus" size={13} />
              New Wiki Page
            </button>

            <datalist id="kb-projects-datalist">
              {projects.map((p) => (
                <option key={p} value={p} />
              ))}
            </datalist>

            {/* Deep RAG Search Results */}
            {ragError && <div className="kb-rag-error">{ragError}</div>}
            {ragHits !== null && (
              <div className="kb-rag-results">
                <div className="kb-rag-results-head">
                  <span>Deep Search ({ragHits.length})</span>
                  <button
                    type="button"
                    className="kb-link-toggle"
                    onClick={() => setRagHits(null)}
                  >
                    Clear
                  </button>
                </div>
                {ragHits.length === 0 ? (
                  <p className="kb-muted-text">No content matches found.</p>
                ) : (
                  <ul className="kb-rag-list">
                    {ragHits.map((hit, idx) => (
                      <li key={`${hit.path}-${idx}`}>
                        <button
                          type="button"
                          className="kb-rag-item"
                          onClick={() => {
                            const matchedNode =
                              nodes.find((n) => n.path === hit.path) ??
                              nodes.find((n) => hit.path.endsWith(n.path));
                            if (matchedNode) {
                              void openDoc(matchedNode.path);
                            } else {
                              void openDoc(hit.path);
                            }
                          }}
                        >
                          <div className="kb-rag-item-head">
                            <span className="kb-rag-item-title">{hit.title}</span>
                            <span className="kb-chip kb-chip-muted">
                              {hit.source_mode ?? "bm25"}
                            </span>
                          </div>
                          <p className="kb-rag-item-snippet">{hit.snippet}</p>
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            )}

            {/* Grouped Navigation */}
            <div className="kb-nav-groups">
              {groupedNodes.pinned.length > 0 && (
                <NavGroup
                  label="Pinned"
                  nodes={groupedNodes.pinned}
                  selectedPath={selectedPath}
                  onSelect={(p) => void openDoc(p)}
                />
              )}

              {groupedNodes.wikiPages.length > 0 && (
                <NavGroup
                  label="Wiki Pages"
                  nodes={groupedNodes.wikiPages}
                  selectedPath={selectedPath}
                  onSelect={(p) => void openDoc(p)}
                />
              )}

              {groupedNodes.sourceNodes.length > 0 && (
                <NavGroup
                  label="Sources"
                  nodes={groupedNodes.sourceNodes}
                  selectedPath={selectedPath}
                  onSelect={(p) => void openDoc(p)}
                />
              )}

              {filteredNodes.length === 0 && nodes.length > 0 && (
                <p className="kb-muted-text">
                  No pages match “{searchQuery}”. Press Enter for deep RAG
                  search.
                </p>
              )}
            </div>
          </aside>

          {/* Center Reader / Editor */}
          <section className="kb-wiki-main" aria-label="Document reader">
            {nodes.length === 0 && files.length === 0 ? (
              <div className="kb-empty-state">
                <h3 className="kb-empty-title">
                  Build {profile}&rsquo;s Knowledge Wiki
                </h3>
                <p className="kb-empty-sub">
                  Keep project docs, notes, and PDFs organized in one
                  profile-scoped wiki that AI can cite.
                </p>
                <ol className="kb-onboarding-steps">
                  <li className="kb-onboarding-step">
                    <span className="kb-step-num">1</span>
                    <div>
                      <strong>Add Sources</strong>
                      <span>Import Markdown, text, or PDF files</span>
                    </div>
                  </li>
                  <li className="kb-onboarding-step">
                    <span className="kb-step-num">2</span>
                    <div>
                      <strong>Organize as Wiki</strong>
                      <span>Link concepts with [[wikilinks]] &amp; scopes</span>
                    </div>
                  </li>
                  <li className="kb-onboarding-step">
                    <span className="kb-step-num">3</span>
                    <div>
                      <strong>Ask AI</strong>
                      <span>Launch a chat grounded in any wiki page</span>
                    </div>
                  </li>
                </ol>
                <div className="kb-empty-actions">
                  <button
                    type="button"
                    className="kb-btn kb-btn-primary"
                    onClick={() => void handlePickAndImport(false)}
                    disabled={busy !== null}
                  >
                    <Icon name="upload" size={14} />
                    Choose Files
                  </button>
                  <button
                    type="button"
                    className="kb-btn"
                    onClick={() => handleOpenNewPageForm("")}
                  >
                    <Icon name="plus" size={14} />
                    New Wiki Page
                  </button>
                </div>
              </div>
            ) : docLoading ? (
              <div className="kb-empty-state">Loading document…</div>
            ) : docError ? (
              <div className="kb-empty-state is-error">{docError}</div>
            ) : !docDetail ? (
              <div className="kb-empty-state">
                Select a wiki page or source from the sidebar.
              </div>
            ) : (
              <>
                <div className="kb-doc-header">
                  <div className="kb-doc-meta">
                    <h1 className="kb-doc-title">{activeDocTitle}</h1>
                    <div className="kb-doc-sub">
                      <code className="kb-doc-path">{docDetail.rel_path}</code>
                      {activeNode?.updated_at ? (
                        <span>Updated {relativeTime(activeNode.updated_at)}</span>
                      ) : null}
                      <span>{readMinutes} min read</span>
                    </div>
                    {isGeneratedIndex && (
                      <p className="kb-doc-note">
                        Made by omegaZ from your pages, and updated whenever a page is added, edited or
                        deleted. Edit the pages, not this list.
                      </p>
                    )}
                    <div className="kb-doc-chips">
                      <span className="kb-chip kb-chip-scope">
                        {activeDocScope}
                      </span>
                      {activeDocProjects.map((proj) => (
                        <button
                          key={proj}
                          type="button"
                          className="kb-chip kb-chip-project"
                          onClick={() => setProjectFilter(proj)}
                          title={`Filter by project ${proj}`}
                        >
                          {proj}
                        </button>
                      ))}
                      {activeDocTags.map((tag) => (
                        <span key={tag} className="kb-chip kb-chip-tag">
                          #{tag}
                        </span>
                      ))}
                    </div>
                  </div>

                  <div className="kb-doc-actions">
                    {isEditing ? (
                      <>
                        <button
                          type="button"
                          className="kb-btn kb-btn-primary"
                          onClick={() => void handleSaveDoc()}
                          disabled={busy === "save"}
                        >
                          <Icon name="check" size={13} />
                          {busy === "save" ? "Saving…" : "Save"}
                        </button>
                        <button
                          type="button"
                          className="kb-btn"
                          onClick={() => setIsEditing(false)}
                          disabled={busy === "save"}
                        >
                          Cancel
                        </button>
                      </>
                    ) : (
                      <>
                        <button
                          type="button"
                          className="kb-btn kb-btn-primary"
                          onClick={() =>
                            onAskAiAboutPage?.({
                              title: activeDocTitle,
                              relPath: docDetail.rel_path,
                              body: docDetail.body,
                              projects: activeDocProjects,
                            })
                          }
                          disabled={!onAskAiAboutPage}
                          title="Open a new chat with this page attached"
                        >
                          <Icon name="sparkles" size={13} />
                          Ask AI
                        </button>
                        {docDetail.is_editable && !isGeneratedIndex && (
                          <button
                            type="button"
                            className="kb-btn"
                            onClick={() => {
                              populateEditorFields(docDetail);
                              setIsEditing(true);
                            }}
                          >
                            Edit
                          </button>
                        )}
                        <button
                          type="button"
                          className="kb-btn"
                          onClick={() =>
                            void openLocalFile(docDetail.abs_path).catch(
                              () => undefined
                            )
                          }
                          title="Open in default external editor"
                        >
                          <Icon name="external-link" size={13} />
                          Open
                        </button>
                        {!isGeneratedIndex && <button
                          type="button"
                          className="kb-btn kb-btn-danger-ghost"
                          onClick={() =>
                            void handleDeleteDoc(
                              docDetail.rel_path,
                              activeDocTitle
                            )
                          }
                          title="Delete document"
                        >
                          <Icon name="trash" size={13} />
                          Delete
                        </button>}
                      </>
                    )}
                  </div>
                </div>

                {isEditing ? (
                  <div className="kb-editor">
                    <div className="kb-editor-frontmatter">
                      <label className="kb-field">
                        <span className="kb-field-label">Title</span>
                        <input
                          className="kb-input"
                          value={editTitle}
                          onChange={(e) => setEditTitle(e.target.value)}
                        />
                      </label>

                      <label className="kb-field">
                        <span className="kb-field-label">Scope</span>
                        <div className="kb-field-row">
                          <select
                            className="kb-select"
                            value={editScopeMode}
                            onChange={(e) =>
                              setEditScopeMode(
                                e.target.value as "shared" | "project"
                              )
                            }
                          >
                            <option value="shared">shared</option>
                            <option value="project">project</option>
                          </select>
                          {editScopeMode === "project" && (
                            <input
                              className="kb-input"
                              placeholder="Project name"
                              value={editScopeProject}
                              onChange={(e) =>
                                setEditScopeProject(e.target.value)
                              }
                              list="kb-projects-datalist"
                            />
                          )}
                        </div>
                      </label>

                      <label className="kb-field">
                        <span className="kb-field-label">
                          Projects (comma-separated)
                        </span>
                        <input
                          className="kb-input"
                          value={editProjects}
                          onChange={(e) => setEditProjects(e.target.value)}
                          placeholder="e.g. omegaz, billing"
                        />
                      </label>

                      <label className="kb-field">
                        <span className="kb-field-label">
                          Tags (comma-separated)
                        </span>
                        <input
                          className="kb-input"
                          value={editTags}
                          onChange={(e) => setEditTags(e.target.value)}
                          placeholder="e.g. architecture, decisions"
                        />
                      </label>
                    </div>

                    <textarea
                      className="kb-editor-body"
                      value={editBody}
                      onChange={(e) => setEditBody(e.target.value)}
                      placeholder="Write Markdown here… Use [[Page Title]] to link other wiki pages."
                      aria-label="Markdown document body"
                    />
                  </div>
                ) : (
                  <div
                    className="kb-doc-viewer"
                    onClick={handleViewerClick}
                  >
                    <MarkdownRenderer
                      content={renderedMarkdown || "*Empty page*"}
                      className="kb-prose"
                    />
                  </div>
                )}
              </>
            )}
          </section>

          {/* Right Inspector */}
          {docDetail && connectionCount > 0 && (
          <aside className="kb-wiki-inspector" aria-label="Connections">
              <>
                <div className="kb-inspector-title">Connections</div>

                {docDetail.backlinks.length > 0 && (
                <section className="kb-inspector-section">
                  <div className="kb-inspector-head">
                    <span>Backlinks</span>
                    <span className="kb-inspector-count">
                      {docDetail.backlinks.length}
                    </span>
                  </div>
                  {docDetail.backlinks.length === 0 ? (
                    <p className="kb-muted-text">No pages link here yet.</p>
                  ) : (
                    <ul className="kb-inspector-list">
                      {docDetail.backlinks.map((bl) => (
                        <li key={`${bl.src_path}-${bl.edge_type}`}>
                          <button
                            type="button"
                            className="kb-inspector-link"
                            onClick={() => void openDoc(bl.src_path)}
                          >
                            <span className="kb-inspector-link-title">
                              {bl.src_title}
                            </span>
                            <span className="kb-chip kb-chip-muted">
                              {bl.edge_type}
                            </span>
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                </section>
                )}

                {docDetail.wikilinks.length > 0 && (
                <section className="kb-inspector-section">
                  <div className="kb-inspector-head">
                    <span>Outbound Links</span>
                    <span className="kb-inspector-count">
                      {docDetail.wikilinks.length}
                    </span>
                  </div>
                  {docDetail.wikilinks.length === 0 ? (
                    <p className="kb-muted-text">No [[wikilinks]] in this page.</p>
                  ) : (
                    <div className="kb-chip-list">
                      {docDetail.wikilinks.map((link) => {
                        const exists = Boolean(resolveWikilinkTarget(link));
                        return (
                          <button
                            key={link}
                            type="button"
                            className={`kb-chip kb-chip-link ${
                              exists ? "" : "is-missing"
                            }`}
                            onClick={() => handleNavigateWikilink(link)}
                            title={
                              exists
                                ? `Open ${link}`
                                : `Create wiki page "${link}"`
                            }
                          >
                            [[{link}]]
                          </button>
                        );
                      })}
                    </div>
                  )}
                </section>
                )}

                {docDetail.frontmatter.sources.length > 0 && (
                <section className="kb-inspector-section">
                  <div className="kb-inspector-head">
                    <span>Linked Sources</span>
                    <span className="kb-inspector-count">
                      {docDetail.frontmatter.sources.length}
                    </span>
                  </div>
                  {docDetail.frontmatter.sources.length === 0 ? (
                    <p className="kb-muted-text">No linked sources.</p>
                  ) : (
                    <ul className="kb-inspector-list">
                      {docDetail.frontmatter.sources.map((src) => (
                        <li key={src}>
                          <button
                            type="button"
                            className="kb-inspector-link"
                            onClick={() => handleOpenSourceRef(src)}
                          >
                            <Icon name="external-link" size={12} />
                            <span className="kb-inspector-link-title">{src}</span>
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                </section>
                )}
              </>
          </aside>
          )}
        </div>
      ) : (
        /* Sources Tab */
        <div className="kb-sources-view">
          <section className={`kb-dropzone ${dragging ? "is-dragging" : ""}`}>
            <div className="kb-dropzone-prompt">
              <Icon name="upload" size={18} />
              <span>
                {dragging
                  ? `Drop files or folders to import into ${profile}/sources/`
                  : "Drop .md, .txt, or .pdf files or folders here"}
              </span>
            </div>

            <div className="kb-dropzone-actions">
              <button
                type="button"
                className="kb-btn kb-btn-primary"
                onClick={() => void handlePickAndImport(false)}
                disabled={busy !== null}
              >
                <Icon name="upload" size={13} />
                Choose Files
              </button>
              <button
                type="button"
                className="kb-btn"
                onClick={() => void handlePickAndImport(true)}
                disabled={busy !== null}
              >
                <Icon name="folder" size={13} />
                Choose Folder
              </button>
              <button
                type="button"
                className="kb-btn"
                onClick={() => setNoteOpen((v) => !v)}
              >
                <Icon name="plus" size={13} />
                New Note
              </button>
              <button
                type="button"
                className="kb-link-toggle"
                onClick={() => setManualPathOpen((v) => !v)}
              >
                {manualPathOpen ? "Hide manual path" : "Paste path manually"}
              </button>
            </div>

            {manualPathOpen && (
              <form
                className="kb-manual-path-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (!manualPath.trim()) return;
                  void addPaths([manualPath.trim()], "sources");
                  setManualPath("");
                }}
              >
                <input
                  className="kb-input"
                  placeholder="Paste file or folder path, e.g. ~/notes/spec.pdf"
                  value={manualPath}
                  onChange={(e) => setManualPath(e.target.value)}
                  aria-label="Manual file or folder path"
                />
                <button
                  type="submit"
                  className="kb-btn"
                  disabled={busy !== null || !manualPath.trim()}
                >
                  Import
                </button>
              </form>
            )}

            {noteOpen && (
              <form
                className="kb-note-form"
                onSubmit={async (e) => {
                  e.preventDefault();
                  if (!noteTitle.trim() || !noteContent.trim()) return;
                  try {
                    await saveLearning({
                      profile,
                      title: noteTitle.trim(),
                      content: noteContent,
                      tags: projectFilter ? [projectFilter] : [],
                    });
                    setNotice({
                      tone: "ok",
                      text: `Saved note "${noteTitle.trim()}"`,
                    });
                    setNoteTitle("");
                    setNoteContent("");
                    setNoteOpen(false);
                    await sync(true);
                  } catch (err) {
                    setNotice({ tone: "error", text: formatIpcError(err) });
                  }
                }}
              >
                <input
                  className="kb-input"
                  placeholder="Note title"
                  value={noteTitle}
                  onChange={(e) => setNoteTitle(e.target.value)}
                  aria-label="Note title"
                />
                <textarea
                  className="kb-textarea"
                  placeholder="Write note content (Markdown)…"
                  rows={4}
                  value={noteContent}
                  onChange={(e) => setNoteContent(e.target.value)}
                  aria-label="Note content"
                />
                <div className="kb-form-actions">
                  <button
                    type="button"
                    className="kb-btn"
                    onClick={() => setNoteOpen(false)}
                  >
                    Cancel
                  </button>
                  <button
                    type="submit"
                    className="kb-btn kb-btn-primary"
                    disabled={!noteTitle.trim() || !noteContent.trim()}
                  >
                    Save Note
                  </button>
                </div>
              </form>
            )}
          </section>

          <section className="kb-table-wrap">
            {sourceRows.length === 0 ? (
              <div className="kb-empty-state">
                No source documents yet. Use <strong>Choose Files</strong> or
                drop documents above.
              </div>
            ) : (
              <table className="kb-table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Project(s)</th>
                    <th>Status</th>
                    <th className="kb-table-col-actions">Actions</th>
                  </tr>
                </thead>
                <tbody>
                  {sourceRows.map((row) => (
                    <tr key={row.path} className="kb-table-row">
                      <td>
                        <button
                          type="button"
                          className="kb-source-name"
                          onClick={() => {
                            setActiveTab("wiki");
                            void openDoc(row.path);
                          }}
                        >
                          {row.title}
                        </button>
                        <div className="kb-source-meta">
                          {row.path}
                          {row.size > 0 ? ` · ${formatSize(row.size)}` : ""}
                          {row.modified > 0
                            ? ` · ${formatDate(row.modified)}`
                            : ""}
                        </div>
                      </td>
                      <td>
                        {row.projects.length > 0 ? (
                          <div className="kb-chip-list">
                            {row.projects.map((p) => (
                              <span key={p} className="kb-chip kb-chip-project">
                                {p}
                              </span>
                            ))}
                          </div>
                        ) : (
                          <span className="kb-muted-text">—</span>
                        )}
                      </td>
                      <td>
                        {row.embedded ? (
                          <span className="kb-badge is-hybrid">Hybrid</span>
                        ) : row.indexed ? (
                          <span className="kb-badge is-indexed">Indexed</span>
                        ) : (
                          <span className="kb-badge is-raw">Raw</span>
                        )}
                      </td>
                      <td className="kb-table-actions">
                        {row.absolutePath && (
                          <button
                            type="button"
                            className="kb-icon-btn"
                            title="Open locally"
                            aria-label={`Open ${row.title}`}
                            onClick={() =>
                              void openLocalFile(row.absolutePath!).catch(
                                () => undefined
                              )
                            }
                          >
                            <Icon name="external-link" size={13} />
                          </button>
                        )}
                        <button
                          type="button"
                          className="kb-icon-btn is-danger"
                          title="Delete"
                          aria-label={`Delete ${row.title}`}
                          onClick={() =>
                            void handleDeleteDoc(row.path, row.title)
                          }
                        >
                          <Icon name="trash" size={13} />
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
        </div>
      )}
      {newPageOpen && (
        <div
          className="modal-backdrop kb-new-page-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) setNewPageOpen(false);
          }}
        >
              <form
                className="kb-new-page-form"
                ref={newPageDialogRef}
                role="dialog"
                aria-modal="true"
                aria-labelledby="kb-new-page-title"
                tabIndex={-1}
                onKeyDown={(e) => {
                  newPageTrapTab(e);
                  if (e.key === "Escape") {
                    e.preventDefault();
                    setNewPageOpen(false);
                  }
                }}
                onSubmit={(e) => {
                  e.preventDefault();
                  void handleCreateWikiPage();
                }}
              >
                <div className="kb-new-page-head">
                  <span id="kb-new-page-title">New wiki page</span>
                  <button
                    type="button"
                    className="kb-icon-btn"
                    onClick={() => setNewPageOpen(false)}
                    aria-label="Close new page form"
                  >
                    <Icon name="x" size={12} />
                  </button>
                </div>

                <input
                  className="kb-input"
                  placeholder="Page title (e.g. Auth Architecture)"
                  value={newPageTitle}
                  onChange={(e) => setNewPageTitle(e.target.value)}
                  autoFocus
                  required
                />

                {newPageTitle.trim() && (
                  <div className="kb-slug-preview">
                    wiki/{slugify(newPageTitle.trim())}.md
                  </div>
                )}

                <div className="kb-field-row">
                  <select
                    className="kb-select"
                    value={newPageScopeMode}
                    onChange={(e) =>
                      setNewPageScopeMode(e.target.value as "shared" | "project")
                    }
                    aria-label="Page scope"
                  >
                    <option value="shared">shared</option>
                    <option value="project">project</option>
                  </select>
                  {newPageScopeMode === "project" && (
                    <input
                      className="kb-input"
                      placeholder="Project name"
                      value={newPageScopeProject}
                      onChange={(e) => setNewPageScopeProject(e.target.value)}
                      list="kb-projects-datalist"
                    />
                  )}
                </div>

                <input
                  className="kb-input"
                  placeholder="Projects (comma-separated)"
                  value={newPageProjects}
                  onChange={(e) => setNewPageProjects(e.target.value)}
                />

                <input
                  className="kb-input"
                  placeholder="Tags (comma-separated)"
                  value={newPageTags}
                  onChange={(e) => setNewPageTags(e.target.value)}
                />

                <div className="kb-form-actions">
                  <button
                    type="button"
                    className="kb-btn"
                    onClick={() => setNewPageOpen(false)}
                  >
                    Cancel
                  </button>
                  <button
                    type="submit"
                    className="kb-btn kb-btn-primary"
                    disabled={!newPageTitle.trim() || busy !== null}
                  >
                    Create
                  </button>
                </div>
              </form>
        </div>
      )}
    </div>
  );
}

function NavGroup({
  label,
  nodes,
  selectedPath,
  onSelect,
}: {
  label: string;
  nodes: WikiNodeDto[];
  selectedPath: string | null;
  onSelect: (path: string) => void;
}) {
  return (
    <div className="kb-nav-group">
      <div className="kb-nav-group-label">
        {label}
        <span className="kb-nav-group-count">{nodes.length}</span>
      </div>
      <ul className="kb-nav-list">
        {nodes.map((node) => {
          const isIndex = node.path.toLowerCase() === "index.md";
          const visual = isIndex
            ? { icon: "book" as const, tone: "md" }
            : fileVisual(node.path.split(/[\\/]/).pop() ?? node.path);
          const meta = [
            node.updated_at ? relativeTime(node.updated_at) : null,
            node.projects[0] ?? (node.tags[0] ? `#${node.tags[0]}` : null),
          ].filter(Boolean);
          return (
            <li key={node.path}>
              <button
                type="button"
                className={`kb-nav-item ${selectedPath === node.path ? "is-active" : ""} ${
                  isIndex ? "is-index" : ""
                }`}
                onClick={() => onSelect(node.path)}
                title={node.path}
                aria-current={selectedPath === node.path ? "page" : undefined}
              >
                <span className={`kb-nav-icon cf-tone-${visual.tone}`} aria-hidden="true">
                  <Icon name={visual.icon} size={14} />
                </span>
                <span className="kb-nav-text">
                  <span className="kb-nav-item-title">{node.title}</span>
                  {meta.length > 0 && <span className="kb-nav-meta">{meta.join(" · ")}</span>}
                </span>
                {node.backlink_count > 0 && (
                  <span
                    className="kb-nav-backlinks"
                    title={`${node.backlink_count} page${node.backlink_count === 1 ? "" : "s"} link here`}
                  >
                    {node.backlink_count}
                  </span>
                )}
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** "just now", "5m ago", "3h ago", "2d ago", or a date, from Unix seconds. */
function relativeTime(unixSecs: number): string {
  const diff = Math.max(0, Date.now() / 1000 - unixSecs);
  if (diff < 60) return "just now";
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  if (diff < 86400 * 14) return `${Math.floor(diff / 86400)}d ago`;
  return new Date(unixSecs * 1000).toLocaleDateString();
}

/** Body without a leading `# Heading` that only repeats the page title. */
function stripTitleHeading(body: string, title: string): string {
  const norm = (t: string) => t.replace(/[*_`]/g, "").replace(/\s+/g, " ").trim().toLowerCase();
  const match = /^\s*#\s+(.+?)\s*(\n|$)/.exec(body);
  if (match && norm(match[1]) === norm(title)) return body.slice(match[0].length);
  return body;
}

/**
 * Convert `[[Target]]` or `[[Target|Display]]` outside fenced/inline code blocks
 * into markdown links pointing to `#kb-wikilink:<encoded-target>` so clicks can
 * be intercepted by the wiki viewer.
 */
function preprocessWikilinks(markdown: string): string {
  const segments = markdown.split(/(```[\s\S]*?```|`[^`\n]+`)/g);
  return segments
    .map((seg, idx) => {
      if (idx % 2 === 1) return seg;
      return seg.replace(
        /\[\[([^\]|]+?)(?:\|([^\]]+?))?\]\]/g,
        (_match, rawTarget: string, rawLabel?: string) => {
          const target = rawTarget.trim();
          const label = (rawLabel ?? rawTarget).trim();
          if (!target) return _match;
          return `[${label}](${WIKILINK_HREF_PREFIX}${encodeURIComponent(target)})`;
        }
      );
    })
    .join("");
}

function slugify(value: string): string {
  const ascii = value
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9\u0E00-\u0E7F]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return ascii || "untitled";
}

function parseCsv(value: string): string[] {
  return value
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
}

function stemOf(relPath: string): string {
  const base = relPath.split(/[\\/]/).pop() ?? relPath;
  return base.replace(/\.[^.]+$/, "");
}

function deriveTitleFromPath(relPath: string): string {
  return stemOf(relPath).replace(/[-_]+/g, " ");
}

function inferKindFromPath(relPath: string): string {
  if (relPath.startsWith("sources/")) return "source";
  if (relPath.startsWith("wiki/") || relPath.toLowerCase() === "index.md") {
    return "wiki";
  }
  return "wiki";
}

function describeSync(r: KnowledgeSyncReport): Notice {
  const parts: string[] = [];
  if (r.indexed) parts.push(`indexed ${r.indexed}`);
  if (r.removed) parts.push(`removed ${r.removed}`);
  if (r.embedded) {
    parts.push(
      `embedded ${r.embedded} (${r.chunks} ${r.chunks === 1 ? "chunk" : "chunks"})`
    );
  }
  if (parts.length === 0) parts.push("everything is up to date");
  const text = `${parts.join(" · ")} — ${r.total} ${
    r.total === 1 ? "document" : "documents"
  } in the index`;
  if (r.embed_error) {
    return {
      tone: "warn",
      text: `${text}. Vector embedding skipped: ${r.embed_error}`,
    };
  }
  return { tone: "ok", text };
}

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function formatDate(seconds: number): string {
  if (!seconds) return "";
  return new Date(seconds * 1000).toLocaleDateString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
  });
}
