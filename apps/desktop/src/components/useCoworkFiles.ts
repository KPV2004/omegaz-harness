import { useCallback, useEffect, useMemo, useState } from "react";
import { confirmDialog } from "./ConfirmDialog";
import {
  coworkChanges,
  coworkFileVersions,
  coworkFindFiles,
  coworkListDir,
  coworkReadFile,
  coworkWriteFile,
  formatIpcError,
} from "../ipc";
import type {
  CoworkTask,
  DirEntry,
  FileContent,
  FileVersions,
  SandboxFileChange,
} from "../types";

export type ChangeKind = SandboxFileChange["kind"];

export interface OpenFile {
  file: FileContent | null;
  /** editor text; differs from file.content when there are unsaved edits */
  draft: string;
  error: string | null;
  loading: boolean;
  /** bumped to remount the editor after a (re)load */
  generation: number;
}

interface Options {
  task: CoworkTask | null;
  isTauri: boolean;
  /** the agent is running a step: files are read-only meanwhile */
  agentRunning: boolean;
  /** bump to reload the tree and markers (after each step) */
  refreshKey: number;
  onTaskUpdated: (task: CoworkTask) => void;
}

/**
 * State of a Cowork task's files, shared by the tree panel (left of the Cowork page) and
 * the editor / diff pane (the page's centre). Kept free of CodeMirror, so the tree shows
 * without loading the editor.
 */
export function useCoworkFiles({ task, isTauri, agentRunning, refreshKey, onTaskUpdated }: Options) {
  const taskId = task?.id ?? null;
  const [dirs, setDirs] = useState<Record<string, DirEntry[]>>({});
  const [expanded, setExpanded] = useState<Set<string>>(new Set([""]));
  const [root, setRoot] = useState<{ kind: "sandbox" | "workspace"; editable: boolean } | null>(null);
  const [treeError, setTreeError] = useState<string | null>(null);
  const [changes, setChanges] = useState<Record<string, ChangeKind>>({});
  const [changedOnly, setChangedOnly] = useState(false);
  const [tabs, setTabs] = useState<string[]>([]);
  const [active, setActive] = useState<string | null>(null);
  /** the centre shows the open file instead of the task timeline */
  const [showingFile, setShowingFile] = useState(false);
  const [open, setOpen] = useState<Record<string, OpenFile>>({});
  const [mode, setMode] = useState<"edit" | "diff">("edit");
  const [against, setAgainst] = useState<"baseline" | "workspace">("baseline");
  const [layout, setLayout] = useState<"split" | "unified">("split");
  const [versions, setVersions] = useState<FileVersions | null>(null);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  // the tree's search box: matches across the whole folder, not only loaded levels
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<DirEntry[] | null>(null);

  // another task: start fresh
  useEffect(() => {
    setDirs({});
    setExpanded(new Set([""]));
    setRoot(null);
    setTreeError(null);
    setChanges({});
    setTabs([]);
    setActive(null);
    setShowingFile(false);
    setOpen({});
    setVersions(null);
    setQuery("");
    setFound(null);
  }, [taskId]);

  useEffect(() => {
    const q = query.trim();
    if (!q || !taskId || !isTauri) {
      setFound(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      coworkFindFiles(taskId, q)
        .then((hits) => !cancelled && setFound(hits))
        .catch(() => !cancelled && setFound([]));
    }, 150);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [query, taskId, isTauri, refreshKey]);

  const loadDir = useCallback(
    async (path: string) => {
      if (!isTauri || !taskId) return;
      try {
        const listing = await coworkListDir(taskId, path);
        setRoot({ kind: listing.root, editable: listing.editable });
        setDirs((d) => ({ ...d, [path]: listing.entries }));
        setTreeError(null);
      } catch (e) {
        setTreeError(formatIpcError(e));
      }
    },
    [isTauri, taskId]
  );

  const refreshChanges = useCallback(() => {
    if (!isTauri || !taskId || !task?.sandbox) return;
    coworkChanges(taskId)
      .then((cs) => setChanges(Object.fromEntries(cs.files.map((f) => [f.path, f.kind]))))
      .catch(() => setChanges({}));
  }, [isTauri, taskId, task?.sandbox]);

  // (re)load the expanded folders and the change markers after each step
  useEffect(() => {
    for (const path of expanded) void loadDir(path);
    refreshChanges();
    // expanded folders are reloaded on refresh, not on every toggle
  }, [loadDir, refreshChanges, refreshKey]);

  const refresh = () => {
    for (const path of expanded) void loadDir(path);
    refreshChanges();
  };

  const toggleDir = (path: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else {
        next.add(path);
        if (!dirs[path]) void loadDir(path);
      }
      return next;
    });
  };

  const loadFile = useCallback(
    async (path: string) => {
      if (!taskId) return;
      const bump = (o: Record<string, OpenFile>) => (o[path]?.generation ?? 0) + 1;
      setOpen((o) => ({
        ...o,
        [path]: { file: null, draft: "", error: null, loading: true, generation: bump(o) },
      }));
      try {
        const file = await coworkReadFile(taskId, path);
        setOpen((o) => ({
          ...o,
          [path]: { file, draft: file.content ?? "", error: null, loading: false, generation: bump(o) },
        }));
      } catch (e) {
        setOpen((o) => ({
          ...o,
          [path]: { file: null, draft: "", error: formatIpcError(e), loading: false, generation: bump(o) },
        }));
      }
    },
    [taskId]
  );

  const openFile = (path: string) => {
    setTabs((t) => (t.includes(path) ? t : [...t, path]));
    setActive(path);
    setShowingFile(true);
    if (!open[path]) void loadFile(path);
  };

  const isDirty = (path: string) => {
    const f = open[path];
    return Boolean(f?.file && f.draft !== (f.file.content ?? ""));
  };

  const closeTab = async (path: string) => {
    if (
      isDirty(path) &&
      !(await confirmDialog({
        title: "Discard unsaved edits?",
        message: `Your changes to ${path} haven't been saved.`,
        confirmLabel: "Discard",
        danger: true,
      }))
    ) {
      return;
    }
    setTabs((t) => {
      const next = t.filter((p) => p !== path);
      if (active === path) setActive(next[next.length - 1] ?? null);
      if (next.length === 0) setShowingFile(false);
      return next;
    });
    setOpen((o) => {
      const next = { ...o };
      delete next[path];
      return next;
    });
  };

  const setDraft = (path: string, text: string) =>
    setOpen((o) => ({ ...o, [path]: { ...o[path], draft: text } }));

  const current = active ? open[active] ?? null : null;
  const editable = Boolean(root?.editable) && !agentRunning;

  const save = useCallback(async () => {
    if (!taskId || !active || !current?.file || !editable || saving) return;
    setSaving(true);
    try {
      const saved = await coworkWriteFile(taskId, active, current.draft, current.file.version);
      setOpen((o) => ({
        ...o,
        [active]: {
          ...o[active],
          file: { ...current.file!, content: current.draft, version: saved.version },
          error: null,
        },
      }));
      onTaskUpdated(saved.task);
      refreshChanges();
    } catch (e) {
      setOpen((o) => ({ ...o, [active]: { ...o[active], error: formatIpcError(e) } }));
    } finally {
      setSaving(false);
    }
  }, [taskId, active, current, editable, saving, onTaskUpdated, refreshChanges]);

  // the diff for the active file
  const activeVersion = current?.file?.version;
  useEffect(() => {
    if (!showingFile || mode !== "diff" || !active || !taskId || root?.kind !== "sandbox") {
      setVersions(null);
      return;
    }
    let cancelled = false;
    setDiffError(null);
    setVersions(null);
    coworkFileVersions(taskId, active, against)
      .then((v) => !cancelled && setVersions(v))
      .catch((e) => !cancelled && setDiffError(formatIpcError(e)));
    return () => {
      cancelled = true;
    };
  }, [showingFile, mode, active, against, root?.kind, taskId, refreshKey, activeVersion]);

  const changedPaths = useMemo(() => Object.keys(changes).sort(), [changes]);
  const userEdited = useMemo(() => new Set(task?.user_edited ?? []), [task?.user_edited]);

  const readOnlyReason = !root
    ? null
    : root.kind === "workspace"
      ? "Read-only: this is your project. The sandbox copy you can edit is made when the first step runs."
      : agentRunning
        ? "Read-only while the agent works. Pause the task to edit."
        : null;

  return {
    dirs,
    expanded,
    root,
    treeError,
    changes,
    changedPaths,
    changedOnly,
    setChangedOnly,
    query,
    setQuery,
    found,
    userEdited,
    tabs,
    active,
    setActive,
    showingFile,
    showTask: () => setShowingFile(false),
    showFile: () => tabs.length > 0 && setShowingFile(true),
    open,
    current,
    mode,
    setMode,
    against,
    setAgainst,
    layout,
    setLayout,
    versions,
    diffError,
    saving,
    editable,
    readOnlyReason,
    refresh,
    toggleDir,
    openFile,
    closeTab,
    isDirty,
    setDraft,
    loadFile,
    save,
  };
}

export type CoworkFilesState = ReturnType<typeof useCoworkFiles>;
