import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";

const MENU_GAP = 6;
const VIEWPORT_MARGIN = 8;

interface FloatingMenuOptions {
  /** Width the menu needs; used to decide when to align it to the trigger's right edge. */
  minWidth: number;
  /** Upper bound for the menu height (it shrinks further when the viewport is tight). */
  maxHeight: number;
}

/**
 * Place a menu next to its trigger with fixed coordinates. It opens toward whichever side
 * has more room (up from the chat composer, down from a dialog header) and grows inward
 * from right-side triggers.
 */
function computeMenuStyle(
  trigger: HTMLElement,
  { minWidth, maxHeight }: FloatingMenuOptions
): CSSProperties {
  const rect = trigger.getBoundingClientRect();
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const spaceAbove = rect.top - MENU_GAP - VIEWPORT_MARGIN;
  const spaceBelow = vh - rect.bottom - MENU_GAP - VIEWPORT_MARGIN;
  const openUp = spaceAbove > spaceBelow;
  const height = Math.max(120, Math.min(maxHeight, openUp ? spaceAbove : spaceBelow));
  const alignRight =
    rect.left + rect.width / 2 > vw / 2 || rect.left + minWidth > vw - VIEWPORT_MARGIN;

  return {
    position: "fixed",
    top: openUp ? "auto" : rect.bottom + MENU_GAP,
    bottom: openUp ? vh - rect.top + MENU_GAP : "auto",
    left: alignRight ? "auto" : Math.max(VIEWPORT_MARGIN, rect.left),
    right: alignRight ? Math.max(VIEWPORT_MARGIN, vw - rect.right) : "auto",
    maxHeight: height,
    zIndex: 1000,
  };
}

/**
 * Dropdown behaviour shared by the provider and model pickers.
 *
 * The menu renders in a portal on `document.body`, so an `overflow: hidden` ancestor
 * (Quick Ask, modals) can never clip it. Clicking outside or pressing Escape closes it;
 * Escape is stopped so it closes only the menu, not the dialog hosting the picker.
 */
export function useFloatingMenu(options: FloatingMenuOptions) {
  const { minWidth, maxHeight } = options;
  const [open, setOpen] = useState(false);
  const [menuStyle, setMenuStyle] = useState<CSSProperties | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);

  const reposition = useCallback(() => {
    if (triggerRef.current) {
      setMenuStyle(computeMenuStyle(triggerRef.current, { minWidth, maxHeight }));
    }
  }, [minWidth, maxHeight]);

  useLayoutEffect(() => {
    if (open) reposition();
    else setMenuStyle(null);
  }, [open, reposition]);

  useEffect(() => {
    if (!open) return;
    const handlePointerDown = (e: MouseEvent) => {
      if (document.querySelector(".confirm-backdrop")) return;
      const target = e.target as Node;
      if (containerRef.current?.contains(target) || menuRef.current?.contains(target)) {
        return;
      }
      setOpen(false);
    };
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (document.querySelector(".confirm-backdrop")) return;
      e.stopPropagation();
      setOpen(false);
      triggerRef.current?.focus();
    };
    const handleScroll = (e: Event) => {
      // scrolling inside the menu is fine; anything else may have moved the trigger
      if (menuRef.current?.contains(e.target as Node)) return;
      reposition();
    };
    window.addEventListener("mousedown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("resize", reposition);
    window.addEventListener("scroll", handleScroll, true);
    return () => {
      window.removeEventListener("mousedown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("resize", reposition);
      window.removeEventListener("scroll", handleScroll, true);
    };
  }, [open, reposition]);

  const renderMenu = (menu: ReactNode) =>
    open && menuStyle ? createPortal(menu, document.body) : null;

  return { open, setOpen, containerRef, triggerRef, menuRef, menuStyle, renderMenu };
}
