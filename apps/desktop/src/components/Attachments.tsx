import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ChangeEvent,
  type ClipboardEvent,
} from "react";
import { formatIpcError, saveAttachment } from "../ipc";
import type { AttachmentDto } from "../types";
import { Icon } from "./Icon";

export const MAX_ATTACHMENTS = 5;
export const MAX_IMAGE_BYTES = 10 * 1024 * 1024;
export const MAX_FILE_BYTES = 20 * 1024 * 1024;
export const ATTACHMENT_ACCEPT =
  "image/png,image/jpeg,image/webp,image/gif,.txt,.md,.markdown,.rs,.ts,.tsx,.js,.jsx,.json,.yaml,.yml,.toml,.csv,.tsv,.log,.html,.htm,.css,.scss,.xml,.pdf,.py,.sh,.bash,.zsh,.sql,.go,.java,.c,.h,.cpp,.hpp,.rb,.php,.swift,.kt,.gradle,.ini,.cfg,.conf";

function readAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.onerror = () => reject(reader.error ?? new Error("Could not read file"));
    reader.readAsDataURL(file);
  });
}

export function formatAttachmentSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

export function useAttachments(profile: string | null, isTauri: boolean) {
  const [attachments, setAttachments] = useState<AttachmentDto[]>([]);
  const [previews, setPreviews] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const previewsRef = useRef<Record<string, string>>({});
  const attachmentsRef = useRef<AttachmentDto[]>([]);
  attachmentsRef.current = attachments;

  useEffect(
    () => () => {
      Object.values(previewsRef.current).forEach((url) => URL.revokeObjectURL(url));
      previewsRef.current = {};
    },
    []
  );

  const addFiles = useCallback(
    async (input: FileList | File[]) => {
      const files = Array.from(input);
      if (files.length === 0) return;
      if (!isTauri || !profile) {
        setError("Attachments need the omegaZ desktop app with a profile selected.");
        return;
      }
      setError(null);
      const remaining = MAX_ATTACHMENTS - attachmentsRef.current.length;
      if (remaining <= 0) {
        setError(`You can attach up to ${MAX_ATTACHMENTS} files per message.`);
        return;
      }
      const toAdd = files.slice(0, remaining);
      if (files.length > remaining) {
        setError(`Only ${remaining} more attachment${remaining === 1 ? "" : "s"} can be added.`);
      }
      setBusy(true);
      try {
        for (const file of toAdd) {
          const looksImage = file.type.startsWith("image/");
          const limit = looksImage ? MAX_IMAGE_BYTES : MAX_FILE_BYTES;
          if (file.size > limit) {
            setError(
              `${file.name || "attachment"} is too large (${formatAttachmentSize(limit)} max).`
            );
            continue;
          }
          try {
            const name =
              file.name ||
              (looksImage
                ? `pasted-image.${file.type.split("/")[1] || "png"}`
                : "attachment.txt");
            const dataUrl = await readAsDataUrl(file);
            const saved = await saveAttachment(profile, name, file.type, dataUrl);
            setAttachments((prev) =>
              prev.length >= MAX_ATTACHMENTS ? prev : [...prev, saved]
            );
            if (saved.kind === "image") {
              const preview = URL.createObjectURL(file);
              previewsRef.current[saved.id] = preview;
              setPreviews({ ...previewsRef.current });
            }
          } catch (err) {
            setError(formatIpcError(err));
          }
        }
      } finally {
        setBusy(false);
      }
    },
    [isTauri, profile]
  );

  const handlePaste = useCallback(
    (e: ClipboardEvent<HTMLElement>) => {
      const items = e.clipboardData?.items;
      const files: File[] = [];
      if (items && items.length > 0) {
        for (const item of Array.from(items)) {
          if (item.kind === "file") {
            const file = item.getAsFile();
            if (file) files.push(file);
          }
        }
      }
      const clipboardFiles = e.clipboardData?.files;
      if (clipboardFiles && clipboardFiles.length > 0) {
        for (const file of Array.from(clipboardFiles)) {
          if (!files.includes(file)) files.push(file);
        }
      }
      if (files.length === 0) return;
      e.preventDefault();
      void addFiles(files);
    },
    [addFiles]
  );

  const removeAttachment = useCallback((id: string) => {
    setAttachments((prev) => prev.filter((att) => att.id !== id));
    const preview = previewsRef.current[id];
    if (preview) {
      URL.revokeObjectURL(preview);
      delete previewsRef.current[id];
      setPreviews({ ...previewsRef.current });
    }
  }, []);

  const clearAttachments = useCallback(() => {
    Object.values(previewsRef.current).forEach((url) => URL.revokeObjectURL(url));
    previewsRef.current = {};
    setPreviews({});
    setAttachments([]);
    setError(null);
  }, []);

  return {
    attachments,
    previews,
    error,
    setError,
    busy,
    addFiles,
    handlePaste,
    removeAttachment,
    clearAttachments,
  };
}

export function AttachmentChips({
  attachments,
  previews = {},
  onRemove,
  compact = false,
}: {
  attachments: AttachmentDto[];
  previews?: Record<string, string>;
  onRemove?: (id: string) => void;
  compact?: boolean;
}) {
  if (attachments.length === 0) return null;
  return (
    <div className={`attachment-chips ${compact ? "is-compact" : ""}`} aria-label="Attachments">
      {attachments.map((att) => (
        <span key={att.id} className={`attachment-chip ${att.kind === "image" ? "is-image" : "is-file"}`} title={att.path}>
          {att.kind === "image" && previews[att.id] ? (
            <img className="attachment-thumb" src={previews[att.id]} alt="" />
          ) : (
            <Icon name={att.kind === "image" ? "image" : "file-text"} size={14} />
          )}
          <span className="attachment-chip-main">
            <span className="attachment-chip-name">{att.name}</span>
            <span className="attachment-chip-meta">
              {att.kind === "image" ? "Image" : "File"} · {formatAttachmentSize(att.size)}
            </span>
          </span>
          {onRemove && (
            <button
              type="button"
              className="attachment-remove"
              onClick={() => onRemove(att.id)}
              aria-label={`Remove ${att.name}`}
              title={`Remove ${att.name}`}
            >
              <Icon name="x" size={12} />
            </button>
          )}
        </span>
      ))}
    </div>
  );
}

export function AttachmentButton({
  onFiles,
  disabled,
  label = "Attach",
}: {
  onFiles: (files: File[]) => void;
  disabled?: boolean;
  label?: string;
}) {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const handleChange = (e: ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files ? Array.from(e.target.files) : [];
    if (files.length > 0) onFiles(files);
    e.target.value = "";
  };
  return (
    <>
      <input
        ref={inputRef}
        type="file"
        multiple
        accept={ATTACHMENT_ACCEPT}
        className="attachment-input"
        onChange={handleChange}
        disabled={disabled}
        tabIndex={-1}
      />
      <button
        type="button"
        className="attachment-btn"
        disabled={disabled}
        onClick={() => inputRef.current?.click()}
        title="Attach files or images"
        aria-label="Attach files or images"
      >
        <Icon name="paperclip" size={14} />
        {label && <span>{label}</span>}
      </button>
    </>
  );
}
