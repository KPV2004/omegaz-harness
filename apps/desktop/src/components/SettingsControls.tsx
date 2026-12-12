import type { ReactNode } from "react";
import { Icon } from "./Icon";
import { ProviderIcon } from "./ProviderPicker";
import { useFloatingMenu } from "./useFloatingMenu";

export interface ProviderOption {
  id: string;
  label: string;
  kind: "cli" | "local" | "api";
}

const GROUP_LABEL: Record<ProviderOption["kind"], string> = {
  cli: "CLI agents",
  local: "Local",
  api: "API",
};

/** Provider dropdown with icons and friendly names (instead of a raw <select> of ids). */
export function ProviderSelect({
  value,
  options,
  onChange,
  disabled,
  ariaLabel,
}: {
  value: string;
  options: ProviderOption[];
  onChange: (id: string) => void;
  disabled?: boolean;
  ariaLabel: string;
}) {
  const menu = useFloatingMenu({ minWidth: 240, maxHeight: 360 });
  const current = options.find((o) => o.id === value);
  const groups = (["cli", "local", "api"] as const)
    .map((kind) => ({ kind, items: options.filter((o) => o.kind === kind) }))
    .filter((g) => g.items.length > 0);

  return (
    <div className="sc-select-wrap" ref={menu.containerRef}>
      <button
        type="button"
        ref={menu.triggerRef}
        className={`sc-select ${menu.open ? "is-open" : ""}`}
        onClick={() => menu.setOpen((o) => !o)}
        disabled={disabled}
        aria-haspopup="listbox"
        aria-expanded={menu.open}
        aria-label={ariaLabel}
      >
        <ProviderIcon providerId={value} size={14} />
        <span className="sc-select-label">{current?.label ?? (value || "Choose…")}</span>
        <Icon name="chevron-down" size={12} />
      </button>
      {menu.renderMenu(
        <div
          ref={menu.menuRef}
          className="sc-menu"
          style={menu.menuStyle ?? undefined}
          role="listbox"
          aria-label={ariaLabel}
        >
          {groups.map((g) => (
            <div key={g.kind} className="sc-menu-group">
              <div className="sc-menu-label">{GROUP_LABEL[g.kind]}</div>
              {g.items.map((o) => (
                <button
                  key={o.id}
                  type="button"
                  role="option"
                  aria-selected={o.id === value}
                  className={`sc-menu-item ${o.id === value ? "is-selected" : ""}`}
                  onClick={() => {
                    onChange(o.id);
                    menu.setOpen(false);
                  }}
                >
                  <ProviderIcon providerId={o.id} size={14} />
                  <span className="sc-menu-item-label">{o.label}</span>
                  {o.id === value && <Icon name="check" size={13} />}
                </button>
              ))}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

/** Small segmented control (2–4 choices). */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
  disabled,
  ariaLabel,
}: {
  value: T;
  options: { id: T; label: ReactNode }[];
  onChange: (id: T) => void;
  disabled?: boolean;
  ariaLabel: string;
}) {
  return (
    <div className="sc-seg" role="radiogroup" aria-label={ariaLabel}>
      {options.map((o) => (
        <button
          key={o.id}
          type="button"
          role="radio"
          aria-checked={value === o.id}
          className={value === o.id ? "is-selected" : ""}
          onClick={() => onChange(o.id)}
          disabled={disabled}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

/** Multi-select chips, e.g. the providers a strict profile may use. */
export function ProviderChips({
  options,
  selected,
  onToggle,
  disabled,
}: {
  options: ProviderOption[];
  selected: string[];
  onToggle: (id: string) => void;
  disabled?: boolean;
}) {
  return (
    <div className="sc-chips">
      {options.map((o) => {
        const on = selected.includes(o.id);
        return (
          <button
            key={o.id}
            type="button"
            className={`sc-chip ${on ? "is-on" : ""}`}
            aria-pressed={on}
            onClick={() => onToggle(o.id)}
            disabled={disabled}
          >
            <ProviderIcon providerId={o.id} size={12} />
            {o.label}
            {on && <Icon name="check" size={11} />}
          </button>
        );
      })}
    </div>
  );
}
