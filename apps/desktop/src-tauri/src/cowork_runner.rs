//! Cowork phase 3: tasks run in the background, in the Rust side, so they keep going
//! when you switch pages, and you get a system notification when one needs you.
//!
//! Every event is broadcast as the app event `cowork-run` with the task id, so any view
//! (the Cowork page, the sidebar badge) can follow along.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use omegaz_core::config;
use omegaz_core::cowork::{CoworkAutonomy, CoworkTask, StepStatus, TaskStatus};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::commands::{
    CoworkEmit, CoworkStepEvent, execute_cowork_step, now_unix_secs, open_cowork_store,
};
use crate::permissions::PermissionBroker;

pub const EVENT: &str = "cowork-run";

struct RunHandle {
    pause: Arc<AtomicBool>,
    step: Arc<AtomicUsize>,
    task: tauri::async_runtime::JoinHandle<()>,
}

/// Background runs in progress, by task id.
#[derive(Default, Clone)]
pub struct CoworkRunner {
    runs: Arc<Mutex<HashMap<String, RunHandle>>>,
}

impl CoworkRunner {
    /// A background run is working on this task right now.
    pub fn is_running(&self, task_id: &str) -> bool {
        self.runs
            .lock()
            .map(|runs| runs.contains_key(task_id))
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RunEvent {
    /// a step started
    #[serde(rename_all = "camelCase")]
    StepStarted { step_index: usize },
    /// something happened inside the running step (tokens, activity, permission…)
    Step { event: CoworkStepEvent },
    /// the run ended; `reason`: review | needs_approval | paused | stopped | failed | done
    #[serde(rename_all = "camelCase")]
    Finished {
        reason: String,
        task: Option<CoworkTask>,
        error: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunEventDto {
    pub task_id: String,
    pub event: RunEvent,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveRunDto {
    pub task_id: String,
    pub step_index: usize,
    pub pausing: bool,
}

fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

fn emit(app: &AppHandle, task_id: &str, event: RunEvent) {
    let _ = app.emit(
        EVENT,
        RunEventDto {
            task_id: task_id.to_string(),
            event,
        },
    );
}

fn window_focused(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|w| w.is_focused().ok())
        .unwrap_or(false)
}

/// Settings → General → Notifications (`[ui] notifications`); on when the config can't be read.
fn notifications_enabled() -> bool {
    omegaz_core::config::omegaz_home()
        .and_then(|home| omegaz_core::config::load_config(&home))
        .map(|cfg| cfg.ui.notifications)
        .unwrap_or(true)
}

/// A system notification, only when the user isn't looking at omegaZ.
fn notify(app: &AppHandle, title: &str, body: &str) {
    if window_focused(app) || !notifications_enabled() {
        return;
    }
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        tracing::warn!("notification failed: {e}");
    }
}

fn short_goal(task: &CoworkTask) -> String {
    let goal = task.goal.trim();
    let cut: String = goal.chars().take(60).collect();
    if goal.chars().count() > 60 {
        format!("{cut}…")
    } else {
        cut
    }
}

fn next_runnable(task: &CoworkTask) -> Option<usize> {
    task.plan.iter().position(|s| {
        matches!(
            s.status,
            StepStatus::Pending | StepStatus::NeedsApproval | StepStatus::Running
        )
    })
}

fn status_reason(status: TaskStatus) -> Option<&'static str> {
    match status {
        TaskStatus::Review => Some("review"),
        TaskStatus::Done => Some("done"),
        TaskStatus::Failed => Some("failed"),
        TaskStatus::Paused => Some("paused"),
        TaskStatus::NeedsApproval => Some("needs_approval"),
        _ => None,
    }
}

fn set_status(task_id: &str, status: TaskStatus) -> Option<CoworkTask> {
    let home = config::omegaz_home().ok()?;
    let store = open_cowork_store(&home).ok()?;
    let mut task = store.get_task(task_id).ok()??;
    task.status = status;
    task.updated_at = now_unix_secs();
    store.upsert_task(&task).ok()?;
    Some(task)
}

async fn run_loop(
    app: AppHandle,
    task_id: String,
    mut index: usize,
    pause: Arc<AtomicBool>,
    step: Arc<AtomicUsize>,
    broker: PermissionBroker,
) {
    let (reason, task, error) = loop {
        if pause.load(Ordering::SeqCst) {
            break (
                "paused".to_string(),
                set_status(&task_id, TaskStatus::Paused),
                None,
            );
        }
        step.store(index, Ordering::SeqCst);
        emit(&app, &task_id, RunEvent::StepStarted { step_index: index });

        let app2 = app.clone();
        let id2 = task_id.clone();
        let step_emit: CoworkEmit = Arc::new(move |ev: CoworkStepEvent| {
            if let CoworkStepEvent::PermissionRequest { tool, detail, .. } = &ev {
                let what = detail.clone().unwrap_or_else(|| tool.clone());
                notify(&app2, "Cowork needs your OK", &format!("{tool}: {what}"));
            }
            emit(&app2, &id2, RunEvent::Step { event: ev });
        });

        match execute_cowork_step(task_id.clone(), index, step_emit, broker.clone()).await {
            Err(e) => break ("failed".to_string(), None, Some(e)),
            Ok(task) => {
                if pause.load(Ordering::SeqCst) {
                    let task = if matches!(task.status, TaskStatus::Review | TaskStatus::Done) {
                        Some(task)
                    } else {
                        set_status(&task_id, TaskStatus::Paused)
                    };
                    let reason = task
                        .as_ref()
                        .and_then(|t| status_reason(t.status))
                        .unwrap_or("paused");
                    break (reason.to_string(), task, None);
                }
                if let Some(reason) = status_reason(task.status) {
                    break (reason.to_string(), Some(task), None);
                }
                if task.autonomy == CoworkAutonomy::AskEveryStep {
                    break ("needs_approval".to_string(), Some(task), None);
                }
                match next_runnable(&task) {
                    Some(i) => index = i,
                    None => break ("done".to_string(), Some(task), None),
                }
            }
        }
    };

    let goal = task.as_ref().map(short_goal).unwrap_or_default();
    match reason.as_str() {
        "review" => notify(&app, "Cowork task ready for review", &goal),
        "needs_approval" => notify(&app, "Cowork is waiting for your approval", &goal),
        "failed" => notify(
            &app,
            "Cowork task failed",
            error.as_deref().unwrap_or(&goal),
        ),
        _ => {}
    }
    // unregister before announcing, so a new run can start right away
    if let Some(runner) = app.try_state::<CoworkRunner>()
        && let Ok(mut runs) = runner.runs.lock()
    {
        runs.remove(&task_id);
    }
    emit(
        &app,
        &task_id,
        RunEvent::Finished {
            reason,
            task,
            error,
        },
    );
}

/// Start (or resume) a task in the background from `start_index` (default: the next
/// pending step).
#[tauri::command]
pub fn cowork_start_run(
    app: AppHandle,
    task_id: String,
    start_index: Option<usize>,
    runner: tauri::State<'_, CoworkRunner>,
    broker: tauri::State<'_, PermissionBroker>,
) -> Result<(), String> {
    let home = config::omegaz_home().map_err(err)?;
    let task = open_cowork_store(&home)?
        .get_task(&task_id)
        .map_err(err)?
        .ok_or_else(|| format!("ไม่พบงาน Cowork '{task_id}'"))?;
    let index = match start_index {
        Some(i) if i < task.plan.len() => i,
        Some(i) => return Err(format!("ไม่มี step ที่ {i}")),
        None => next_runnable(&task)
            .or_else(|| {
                task.plan
                    .iter()
                    .position(|s| s.status == StepStatus::Failed)
            })
            .ok_or("ไม่มี step ที่ต้องทำต่อ")?,
    };

    let mut runs = runner.runs.lock().map_err(err)?;
    if runs.contains_key(&task_id) {
        return Err("งานนี้กำลังทำอยู่แล้ว".to_string());
    }
    let pause = Arc::new(AtomicBool::new(false));
    let step = Arc::new(AtomicUsize::new(index));
    let handle = tauri::async_runtime::spawn(run_loop(
        app.clone(),
        task_id.clone(),
        index,
        pause.clone(),
        step.clone(),
        broker.inner().clone(),
    ));
    runs.insert(
        task_id,
        RunHandle {
            pause,
            step,
            task: handle,
        },
    );
    Ok(())
}

/// Pause after the current step finishes.
#[tauri::command]
pub fn cowork_pause_run(
    task_id: String,
    runner: tauri::State<'_, CoworkRunner>,
) -> Result<bool, String> {
    let runs = runner.runs.lock().map_err(err)?;
    match runs.get(&task_id) {
        Some(run) => {
            run.pause.store(true, Ordering::SeqCst);
            Ok(true)
        }
        None => Ok(false),
    }
}

/// Stop now: kills the agent mid-step (any open permission prompt is withdrawn) and
/// puts that step back to pending so it can be re-run.
#[tauri::command]
pub fn cowork_stop_run(
    app: AppHandle,
    task_id: String,
    runner: tauri::State<'_, CoworkRunner>,
) -> Result<Option<CoworkTask>, String> {
    let run = runner.runs.lock().map_err(err)?.remove(&task_id);
    let Some(run) = run else {
        return Ok(None);
    };
    run.task.abort();
    let step = run.step.load(Ordering::SeqCst);

    let home = config::omegaz_home().map_err(err)?;
    let store = open_cowork_store(&home)?;
    let task = match store.get_task(&task_id).map_err(err)? {
        Some(mut task) => {
            if let Some(s) = task.plan.get_mut(step)
                && s.status == StepStatus::Running
            {
                s.status = StepStatus::Pending;
                s.started_at = None;
            }
            task.status = TaskStatus::Paused;
            task.updated_at = now_unix_secs();
            store.upsert_task(&task).map_err(err)?;
            Some(task)
        }
        None => None,
    };
    emit(
        &app,
        &task_id,
        RunEvent::Finished {
            reason: "stopped".to_string(),
            task: task.clone(),
            error: None,
        },
    );
    Ok(task)
}

/// Runs in progress (after a page reload / remount the UI picks them up again).
#[tauri::command]
pub fn cowork_active_runs(
    runner: tauri::State<'_, CoworkRunner>,
) -> Result<Vec<ActiveRunDto>, String> {
    let runs = runner.runs.lock().map_err(err)?;
    Ok(runs
        .iter()
        .map(|(id, run)| ActiveRunDto {
            task_id: id.clone(),
            step_index: run.step.load(Ordering::SeqCst),
            pausing: run.pause.load(Ordering::SeqCst),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_events_serialize_for_the_ui() {
        let ev = RunEventDto {
            task_id: "t1".into(),
            event: RunEvent::StepStarted { step_index: 2 },
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["taskId"], "t1");
        assert_eq!(v["event"]["kind"], "stepStarted");
        assert_eq!(v["event"]["stepIndex"], 2);

        let ev = RunEvent::Step {
            event: CoworkStepEvent::Token { text: "hi".into() },
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["kind"], "step");
        assert_eq!(v["event"]["event"], "token");
        assert_eq!(v["event"]["data"]["text"], "hi");
    }
}
