import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  coworkActiveRuns,
  coworkPauseRun,
  coworkStartRun,
  coworkStopRun,
  formatIpcError,
  respondPermission,
} from "./ipc";
import { applyProviderActivity, settleActions } from "./components/ThinkingIndicator";
import type {
  CoworkLiveRun,
  CoworkRunEventDto,
  CoworkTask,
  PermissionAnswer,
  PermissionPrompt,
} from "./types";

const EMPTY: CoworkLiveRun = {
  running: false,
  pausing: false,
  stepIndex: null,
  tokens: "",
  actions: [],
  prompts: [],
  error: null,
  finishedReason: null,
};

function expire(prompts: PermissionPrompt[]): PermissionPrompt[] {
  return prompts.map((p) =>
    p.state === "pending" || p.state === "sending" ? { ...p, state: "expired" } : p
  );
}

/**
 * Follows every background Cowork run (the `cowork-run` app event), so progress,
 * permission prompts and results survive switching pages. Lives in App.
 */
export function useCoworkRuns(isTauri: boolean, onTaskUpserted: (task: CoworkTask) => void) {
  const [runs, setRuns] = useState<Record<string, CoworkLiveRun>>({});
  const upsertRef = useRef(onTaskUpserted);
  upsertRef.current = onTaskUpserted;

  const patch = useCallback((taskId: string, fn: (run: CoworkLiveRun) => CoworkLiveRun) => {
    setRuns((prev) => ({ ...prev, [taskId]: fn(prev[taskId] ?? EMPTY) }));
  }, []);

  useEffect(() => {
    if (!isTauri) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;

    void coworkActiveRuns()
      .then((active) => {
        if (disposed) return;
        setRuns((prev) => {
          const next = { ...prev };
          for (const a of active) {
            next[a.taskId] = {
              ...(next[a.taskId] ?? EMPTY),
              running: true,
              pausing: a.pausing,
              stepIndex: a.stepIndex,
            };
          }
          return next;
        });
      })
      .catch(() => undefined);

    void import("@tauri-apps/api/event").then(({ listen }) =>
      listen<CoworkRunEventDto>("cowork-run", ({ payload }) => {
        const { taskId, event } = payload;
        if (event.kind === "stepStarted") {
          patch(taskId, (r) => ({
            ...r,
            running: true,
            stepIndex: event.stepIndex,
            tokens: "",
            actions: [],
            prompts: [],
            error: null,
            finishedReason: null,
          }));
          return;
        }
        if (event.kind === "finished") {
          patch(taskId, (r) => ({
            ...r,
            running: false,
            pausing: false,
            actions: settleActions(r.actions) ?? [],
            prompts: expire(r.prompts),
            error: event.error,
            finishedReason: event.reason,
          }));
          if (event.task) upsertRef.current(event.task);
          return;
        }
        const ev = event.event;
        switch (ev.event) {
          case "token":
            patch(taskId, (r) => ({ ...r, tokens: r.tokens + ev.data.text }));
            break;
          case "activity":
            patch(taskId, (r) => ({ ...r, actions: applyProviderActivity(r.actions, ev.data) }));
            break;
          case "permissionRequest":
            patch(taskId, (r) => ({
              ...r,
              prompts: [...r.prompts, { ...ev.data, state: "pending" }],
            }));
            break;
          case "permissionAuto":
            patch(taskId, (r) => ({
              ...r,
              prompts: [
                ...r.prompts,
                {
                  id: `auto-${Date.now()}-${r.prompts.length}`,
                  provider: "",
                  tool: ev.data.tool,
                  detail: ev.data.detail,
                  description: null,
                  input: null,
                  alwaysLabel: null,
                  state: "auto",
                },
              ],
            }));
            break;
          case "stepUpdated":
          case "done":
            upsertRef.current(ev.data);
            break;
          case "error":
            patch(taskId, (r) => ({ ...r, error: ev.data.message }));
            break;
        }
      })
    ).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [isTauri, patch]);

  const start = useCallback(
    async (taskId: string, startIndex?: number) => {
      patch(taskId, (r) => ({ ...r, error: null, finishedReason: null }));
      try {
        await coworkStartRun(taskId, startIndex);
        patch(taskId, (r) => ({ ...r, running: true, stepIndex: startIndex ?? r.stepIndex }));
      } catch (err) {
        patch(taskId, (r) => ({ ...r, error: formatIpcError(err) }));
      }
    },
    [patch]
  );

  const pause = useCallback(
    async (taskId: string) => {
      patch(taskId, (r) => ({ ...r, pausing: true }));
      try {
        await coworkPauseRun(taskId);
      } catch (err) {
        patch(taskId, (r) => ({ ...r, pausing: false, error: formatIpcError(err) }));
      }
    },
    [patch]
  );

  const stop = useCallback(
    async (taskId: string) => {
      try {
        const task = await coworkStopRun(taskId);
        if (task) upsertRef.current(task);
      } catch (err) {
        patch(taskId, (r) => ({ ...r, error: formatIpcError(err) }));
      }
    },
    [patch]
  );

  const answer = useCallback(
    async (taskId: string, promptId: string, ans: PermissionAnswer) => {
      const set = (state: PermissionPrompt["state"], error: string | null = null) =>
        patch(taskId, (r) => ({
          ...r,
          prompts: r.prompts.map((p) => (p.id === promptId ? { ...p, state, error } : p)),
        }));
      set("sending");
      try {
        await respondPermission(promptId, ans);
        set(ans === "deny" ? "denied" : ans === "always" ? "always" : "allowed");
      } catch (err) {
        set("expired", formatIpcError(err));
      }
    },
    [patch]
  );

  /** for the sidebar: runs in progress, and runs waiting on an Allow / Deny */
  const summary = useMemo(() => {
    const values = Object.values(runs);
    return {
      running: values.filter((r) => r.running).length,
      waiting: values.filter((r) => r.prompts.some((p) => p.state === "pending")).length,
    };
  }, [runs]);

  return { runs, start, pause, stop, answer, summary };
}
