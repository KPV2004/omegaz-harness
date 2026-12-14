import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { askLlmStream, cancelStream, formatIpcError } from "../ipc";
import { MOD_KEY, MOD_SHIFT } from "../platform";
import type {
  ApiProviderStatusDto,
  DetectedCliProvider,
  ProfileSummaryDto,
  ProviderAction,
  StreamActivity,
  TurnMetrics,
} from "../types";
import { MarkdownRenderer } from "./MarkdownRenderer";
import { ProviderPicker } from "./ProviderPicker";
import { formatCostUsd, formatTokens } from "./UsagePanel";
import { Icon } from "./Icon";
import {
  ThinkingIndicator,
  applyProviderActivity,
  describeActivity,
} from "./ThinkingIndicator";

interface QuickAskModalProps {
  isOpen: boolean;
  onClose: () => void;
  activeProfile: ProfileSummaryDto | null;
  providers: DetectedCliProvider[];
  apiProviders: ApiProviderStatusDto[];
  selectedMod: string | null;
  isTauri: boolean;
  onOpenInChat: (
    providerId: string | null,
    prompt: string,
    reply: string,
    metrics?: TurnMetrics
  ) => void;
}

export function QuickAskModal({
  isOpen,
  onClose,
  activeProfile,
  providers,
  apiProviders,
  selectedMod,
  isTauri,
  onOpenInChat,
}: QuickAskModalProps) {
  const [prompt, setPrompt] = useState("");
  const [submittedPrompt, setSubmittedPrompt] = useState("");
  const [providerOverride, setProviderOverride] = useState<string | null>(null);
  const [responseText, setResponseText] = useState("");
  const [metrics, setMetrics] = useState<TurnMetrics | null>(null);
  const [isStreaming, setIsStreaming] = useState(false);
  const [activity, setActivity] = useState<StreamActivity | null>(null);
  const [actions, setActions] = useState<ProviderAction[]>([]);
  const [askStartedAt, setAskStartedAt] = useState(() => Date.now());
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const activeReqIdRef = useRef<string | null>(null);

  const effectiveProvider =
    providerOverride ?? activeProfile?.provider ?? "agy-cli";
  const providerName = (id: string) =>
    providers.find((p) => p.id === id)?.display_name ??
    apiProviders.find((a) => a.id === id)?.label ??
    id;
  // what to show while streaming: the CLI's current action, backend phase, or "Thinking"
  const quickActivity = describeActivity(
    { content: responseText, isStreaming, activity, actions },
    providerName
  );

  const stopActiveStream = useCallback(async () => {
    const reqId = activeReqIdRef.current;
    if (!isTauri || !reqId) return;
    activeReqIdRef.current = null;
    try {
      await cancelStream(reqId);
    } catch {
      // Stream may already be finished
    }
  }, [isTauri]);

  const handleClose = useCallback(() => {
    void stopActiveStream();
    setIsStreaming(false);
    onClose();
  }, [onClose, stopActiveStream]);

  useEffect(() => {
    if (!isOpen) return;
    const frame = window.requestAnimationFrame(() => {
      inputRef.current?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [isOpen]);

  useEffect(() => {
    if (!isOpen) return;
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        handleClose();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [handleClose, isOpen]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1800);
    return () => window.clearTimeout(timer);
  }, [copied]);

  if (!isOpen) return null;

  const handleAsk = async () => {
    const trimmed = prompt.trim();
    if (!trimmed || !isTauri || isStreaming) return;

    const reqId = `quick-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    activeReqIdRef.current = reqId;
    setSubmittedPrompt(trimmed);
    setResponseText("");
    setMetrics(null);
    setError(null);
    setActivity(null);
    setActions([]);
    setAskStartedAt(Date.now());
    setIsStreaming(true);

    try {
      await askLlmStream(
        {
          profile: activeProfile?.name ?? "",
          mod_name: selectedMod,
          provider_override: providerOverride,
          model_override: null,
          messages: [{ role: "user", content: trimmed }],
          use_rag: false,
          session_id: null,
        },
        reqId,
        (ev) => {
          switch (ev.event) {
            case "status":
              setActivity(ev.data);
              break;
            case "activity":
              setActions((prev) => applyProviderActivity(prev, ev.data));
              break;
            case "token":
              setActivity(null);
              setResponseText((prev) => prev + ev.data.text);
              break;
            case "done":
              setResponseText(ev.data.text);
              setMetrics(ev.data.metrics);
              setIsStreaming(false);
              break;
            case "cancelled":
              setIsStreaming(false);
              break;
            case "error":
              setError(ev.data.message);
              setIsStreaming(false);
              break;
          }
        }
      );
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      if (activeReqIdRef.current === reqId) {
        activeReqIdRef.current = null;
      }
      setIsStreaming(false);
    }
  };

  const handleInputKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void handleAsk();
    }
  };

  const handleCopy = async () => {
    if (!responseText) return;
    try {
      await navigator.clipboard.writeText(responseText);
      setCopied(true);
    } catch {
      const el = document.createElement("textarea");
      el.value = responseText;
      el.style.position = "fixed";
      el.style.opacity = "0";
      document.body.appendChild(el);
      el.select();
      document.execCommand("copy");
      document.body.removeChild(el);
      setCopied(true);
    }
  };

  const handleOpenInChat = () => {
    const finalPrompt = submittedPrompt || prompt.trim();
    if (!finalPrompt) return;
    void stopActiveStream();
    onOpenInChat(
      providerOverride,
      finalPrompt,
      responseText,
      metrics ?? undefined
    );
    setPrompt("");
    setSubmittedPrompt("");
    setResponseText("");
    setMetrics(null);
    setError(null);
    onClose();
  };

  const totalTokens = metrics
    ? metrics.prompt_tokens + metrics.output_tokens
    : 0;

  return (
    <div
      className="quick-ask-backdrop"
      role="presentation"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) {
          handleClose();
        }
      }}
    >
      <div
        className="quick-ask-dialog"
        role="dialog"
        aria-modal="true"
        aria-label="Quick Ask"
      >
        <header className="quick-ask-header">
          <div className="quick-ask-title-group">
            <svg
              className="quick-ask-icon"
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
              <path d="M9 1.75 3.75 9h4L7 14.25 12.25 7h-4L9 1.75Z" />
            </svg>
            <span className="quick-ask-title">Quick Ask</span>
            {activeProfile && (
              <span className="pill is-muted">{activeProfile.name}</span>
            )}
          </div>

          <div className="quick-ask-header-right">
            <ProviderPicker
              providers={providers}
              apiProviders={apiProviders}
              activeProfile={activeProfile}
              value={effectiveProvider}
              disabled={!isTauri || isStreaming}
              onChange={(nextId) => setProviderOverride(nextId)}
            />
            <kbd className="kbd-hint">Esc</kbd>
            <button
              type="button"
              className="icon-btn quick-ask-close-btn"
              onClick={handleClose}
              aria-label="Close Quick Ask"
              title="Close (Esc)"
            >
              <Icon name="x" size={15} />
            </button>
          </div>
        </header>

        <div className="quick-ask-form">
          <textarea
            ref={inputRef}
            className="quick-ask-input"
            rows={2}
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            onKeyDown={handleInputKeyDown}
            placeholder="Ask omegaZ anything… (Enter to send, Shift+Enter for newline)"
            disabled={!isTauri}
          />
          <div className="quick-ask-form-actions">
            {isStreaming ? (
              <button
                type="button"
                className="btn quick-ask-stop-btn"
                onClick={() => void stopActiveStream()}
              >
                Stop
              </button>
            ) : (
              <button
                type="button"
                className="btn btn-primary quick-ask-submit-btn"
                onClick={() => void handleAsk()}
                disabled={!isTauri || prompt.trim().length === 0}
              >
                Ask
              </button>
            )}
          </div>
        </div>

        {error && (
          <div className="quick-ask-error" role="alert">
            {error}
          </div>
        )}

        {(isStreaming || responseText.length > 0) && (
          <div className="quick-ask-response">
            {metrics && metrics.redactions > 0 && (
              <div className="privacy-redaction-pill" role="status">
                <Icon name="shield" size={13} />
                <span>
                  {metrics.redactions}{" "}
                  {metrics.redactions === 1 ? "secret" : "secrets"} redacted
                  before sending
                </span>
              </div>
            )}

            {responseText.length > 0 && (
              <div className="quick-ask-prose">
                <MarkdownRenderer
                  content={responseText}
                  isStreaming={isStreaming && !quickActivity}
                />
              </div>
            )}

            {quickActivity && (
              <ThinkingIndicator
                label={quickActivity.label}
                detail={quickActivity.detail}
                startedAt={askStartedAt}
              />
            )}
          </div>
        )}

        <footer className="quick-ask-footer">
          <div className="quick-ask-metrics">
            {metrics ? (
              <>
                <span>{metrics.latency_ms}ms</span>
                <span>·</span>
                <span>{formatTokens(totalTokens)} tok</span>
                {metrics.estimated_cost_usd !== undefined && (
                  <>
                    <span>·</span>
                    <span>{formatCostUsd(metrics.estimated_cost_usd)}</span>
                  </>
                )}
              </>
            ) : (
              <span className="quick-ask-hint">
                Global hotkey: {MOD_SHIFT}Space · In-app: {MOD_KEY}K
              </span>
            )}
          </div>

          <div className="quick-ask-footer-actions">
            {responseText.length > 0 && (
              <button
                type="button"
                className="btn"
                onClick={() => void handleCopy()}
              >
                {copied ? (
                  <>
                    <Icon name="check" size={13} /> Copied
                  </>
                ) : (
                  "Copy"
                )}
              </button>
            )}
            <button
              type="button"
              className="btn btn-primary quick-ask-open-btn"
              onClick={handleOpenInChat}
              disabled={
                (!submittedPrompt && prompt.trim().length === 0) ||
                (isStreaming && responseText.length === 0)
              }
            >
              Open in Chat <Icon name="arrow-right" size={13} />
            </button>
          </div>
        </footer>
      </div>
    </div>
  );
}
