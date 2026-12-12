import { useFloatingMenu } from "./useFloatingMenu";
import type {
  ApiProviderStatusDto,
  DetectedCliProvider,
  ProfileSummaryDto,
} from "../types";
import { Icon } from "./Icon";

export interface ApiProviderOption {
  id: string;
  label: string;
}

export const API_PROVIDERS: ApiProviderOption[] = [
  { id: "gemini", label: "Gemini API" },
  { id: "anthropic", label: "Anthropic API" },
  { id: "openai", label: "OpenAI API" },
];

export function ProviderIcon({
  providerId,
  size = 14,
}: {
  providerId: string;
  size?: number;
}) {
  switch (providerId) {
    case "agy-cli":
      // Geometric orbit / triangle-star for Antigravity
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 16 16"
          fill="none"
          className="provider-svg is-agy"
          aria-hidden="true"
        >
          <path
            d="M8 1.75L13.75 13.25H10.9L8 7.3L5.1 13.25H2.25L8 1.75Z"
            fill="currentColor"
          />
          <circle cx="8" cy="11.5" r="1.4" fill="currentColor" />
        </svg>
      );
    case "claude-code":
    case "anthropic":
      // Warm 8-ray starburst for Claude / Anthropic
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 16 16"
          fill="none"
          className="provider-svg is-claude"
          aria-hidden="true"
        >
          <path
            d="M8 1.5V14.5M1.5 8H14.5M3.4 3.4L12.6 12.6M12.6 3.4L3.4 12.6"
            stroke="currentColor"
            strokeWidth="1.7"
            strokeLinecap="round"
          />
        </svg>
      );
    case "gemini-cli":
    case "gemini":
      // 4-point diamond star for Gemini
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 16 16"
          fill="none"
          className="provider-svg is-gemini"
          aria-hidden="true"
        >
          <path
            d="M8 1.2C8.6 5.2 10.8 7.4 14.8 8C10.8 8.6 8.6 10.8 8 14.8C7.4 10.8 5.2 8.6 1.2 8C5.2 7.4 7.4 5.2 8 1.2Z"
            fill="currentColor"
          />
        </svg>
      );
    case "opencode":
      // Terminal code chevrons for OpenCode
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 16 16"
          fill="none"
          className="provider-svg is-opencode"
          aria-hidden="true"
        >
          <rect
            x="1.5"
            y="2.5"
            width="13"
            height="11"
            rx="2.2"
            stroke="currentColor"
            strokeWidth="1.4"
          />
          <path
            d="M4.8 6.2L7 8L4.8 9.8M8.3 9.8H11.2"
            stroke="currentColor"
            strokeWidth="1.4"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      );
    case "ollama":
      // Local Llama silhouette / dual-ear node for Ollama
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 16 16"
          fill="none"
          className="provider-svg is-ollama"
          aria-hidden="true"
        >
          <path
            d="M5 2.5C4.2 2.5 3.8 3.4 4.1 4.5L4.6 6.1C3.7 7 3.2 8.2 3.2 9.5C3.2 12.1 5.3 14 8 14C10.7 14 12.8 12.1 12.8 9.5C12.8 8.2 12.3 7 11.4 6.1L11.9 4.5C12.2 3.4 11.8 2.5 11 2.5C10.2 2.5 9.7 3.2 9.4 4.3L9.1 5.2C8.7 5.1 8.4 5 8 5C7.6 5 7.3 5.1 6.9 5.2L6.6 4.3C6.3 3.2 5.8 2.5 5 2.5Z"
            stroke="currentColor"
            strokeWidth="1.35"
            strokeLinejoin="round"
          />
          <circle cx="6.4" cy="9.2" r="0.9" fill="currentColor" />
          <circle cx="9.6" cy="9.2" r="0.9" fill="currentColor" />
        </svg>
      );
    case "openai":
      // Geometric hex-aperture for OpenAI
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 16 16"
          fill="none"
          className="provider-svg is-openai"
          aria-hidden="true"
        >
          <polygon
            points="8,1.5 13.6,4.75 13.6,11.25 8,14.5 2.4,11.25 2.4,4.75"
            stroke="currentColor"
            strokeWidth="1.4"
            strokeLinejoin="round"
          />
          <circle cx="8" cy="8" r="2.2" stroke="currentColor" strokeWidth="1.3" />
        </svg>
      );
    default:
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 16 16"
          fill="none"
          className="provider-svg"
          aria-hidden="true"
        >
          <circle cx="8" cy="8" r="5.5" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      );
  }
}

interface ProviderPickerProps {
  providers: DetectedCliProvider[];
  apiProviders: ApiProviderStatusDto[];
  activeProfile: ProfileSummaryDto | null;
  value: string;
  disabled?: boolean;
  onChange: (providerId: string) => void;
}

export function ProviderPicker({
  providers,
  apiProviders,
  activeProfile,
  value,
  disabled,
  onChange,
}: ProviderPickerProps) {
  const { open, setOpen, containerRef, triggerRef, menuRef, menuStyle, renderMenu } =
    useFloatingMenu({ minWidth: 245, maxHeight: 320 });

  const isStrict = activeProfile?.privacy === "strict";
  const isBlockedByStrict = (id: string) =>
    isStrict && !(activeProfile?.allowed_providers ?? []).includes(id);

  const apiStatusById = new Map(apiProviders.map((a) => [a.id, a]));
  const apiList: ApiProviderOption[] =
    apiProviders.length > 0
      ? apiProviders.map((a) => ({ id: a.id, label: a.label }))
      : API_PROVIDERS;

  const currentCli = providers.find((p) => p.id === value);
  const currentApi = apiList.find((p) => p.id === value);
  const currentLabel = currentCli?.display_name ?? currentApi?.label ?? value;

  return (
    <div className="provider-picker" ref={containerRef}>
      <button
        ref={triggerRef}
        type="button"
        className={`provider-trigger ${open ? "is-open" : ""}`}
        disabled={disabled}
        onClick={() => setOpen((prev) => !prev)}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={`Provider: ${currentLabel} (${value})`}
      >
        <ProviderIcon providerId={value} size={14} />
        <span className="provider-trigger-label">{currentLabel}</span>
        <span className="provider-chevron" aria-hidden="true">
          <Icon name="chevron-down" size={12} />
        </span>
      </button>

      {renderMenu(
        <div
          ref={menuRef}
          className="provider-menu"
          role="listbox"
          aria-label="Providers"
          style={menuStyle ?? undefined}
        >
          <div className="provider-menu-group">Local CLIs</div>
          {providers.map((p) => {
            const isSelected = p.id === value;
            const blocked = isBlockedByStrict(p.id);
            const unwired = !p.wired_in_omegaz;
            const isDisabled = !p.installed || unwired || blocked;
            const optionTitle = blocked
              ? "Blocked by strict privacy policy"
              : unwired
              ? "Coming soon"
              : !p.installed
              ? `${p.binary} not installed`
              : `${p.display_name} (${p.id})`;

            return (
              <button
                key={p.id}
                type="button"
                role="option"
                aria-selected={isSelected}
                disabled={isDisabled}
                title={optionTitle}
                className={`provider-option ${isSelected ? "is-selected" : ""}`}
                onClick={() => {
                  onChange(p.id);
                  setOpen(false);
                }}
              >
                <ProviderIcon providerId={p.id} size={15} />
                <span className="provider-option-text">
                  <span className="provider-option-name">{p.display_name}</span>
                  <span className="provider-option-sub">
                    {p.installed ? p.version ?? p.id : "not installed"}
                  </span>
                </span>
                <span className="provider-option-badges">
                  {blocked && (
                    <span className="provider-badge is-strict">strict</span>
                  )}
                  {unwired ? (
                    <span className="provider-badge is-soon">soon</span>
                  ) : (
                    <span
                      className={`status-dot ${
                        p.installed ? "is-installed" : ""
                      }`}
                      aria-hidden="true"
                    />
                  )}
                </span>
              </button>
            );
          })}

          <div className="provider-menu-divider" />
          <div className="provider-menu-group">HTTP APIs</div>
          {apiList.map((p) => {
            const isSelected = p.id === value;
            const blocked = isBlockedByStrict(p.id);
            const status = apiStatusById.get(p.id);
            const optionTitle = blocked
              ? "Blocked by strict privacy policy"
              : status
              ? status.configured
                ? `${p.label} (${status.api_key_env} is set)`
                : `${p.label} — set ${status.api_key_env} in environment`
              : `${p.label} (${p.id})`;

            return (
              <button
                key={p.id}
                type="button"
                role="option"
                aria-selected={isSelected}
                disabled={blocked}
                title={optionTitle}
                className={`provider-option ${isSelected ? "is-selected" : ""}`}
                onClick={() => {
                  onChange(p.id);
                  setOpen(false);
                }}
              >
                <ProviderIcon providerId={p.id} size={15} />
                <span className="provider-option-text">
                  <span className="provider-option-name">{p.label}</span>
                  <span className="provider-option-sub">{p.id}</span>
                </span>
                <span className="provider-option-badges">
                  {blocked && (
                    <span className="provider-badge is-strict">strict</span>
                  )}
                  {status &&
                    (status.configured ? (
                      <span className="provider-badge is-ready">
                        <Icon name="check" size={11} /> key set
                      </span>
                    ) : (
                      <span className="provider-badge is-missing">
                        Missing {status.api_key_env}
                      </span>
                    ))}
                </span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
