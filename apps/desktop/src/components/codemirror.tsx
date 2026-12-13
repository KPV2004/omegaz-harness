import { useEffect, useRef } from "react";
import { basicSetup } from "codemirror";
import { Compartment, EditorState, type Extension } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import {
  HighlightStyle,
  LanguageDescription,
  syntaxHighlighting,
} from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { MergeView, unifiedMergeView } from "@codemirror/merge";
import { tags as t } from "@lezer/highlight";

/**
 * CodeMirror 6 for the Cowork Files tab. Colours come from the app theme's CSS variables
 * (no fixed light/dark palette), so the editor follows every theme.
 */
const appTheme = EditorView.theme({
  "&": {
    height: "100%",
    color: "var(--text-primary)",
    backgroundColor: "var(--bg-input)",
    fontSize: "12.5px",
  },
  ".cm-scroller": { fontFamily: "var(--font-mono)", lineHeight: "1.55" },
  ".cm-content": { caretColor: "var(--text-primary)" },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--text-primary)" },
  "&.cm-focused": { outline: "none" },
  ".cm-gutters": {
    backgroundColor: "var(--bg-input)",
    color: "var(--text-muted)",
    border: "none",
    borderRight: "1px solid var(--border-subtle)",
  },
  ".cm-activeLine": { backgroundColor: "color-mix(in srgb, var(--accent) 6%, transparent)" },
  ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--text-secondary)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
    backgroundColor: "color-mix(in srgb, var(--accent) 28%, transparent) !important",
  },
  ".cm-matchingBracket": {
    backgroundColor: "color-mix(in srgb, var(--accent) 20%, transparent)",
    outline: "none",
  },
  ".cm-searchMatch": { backgroundColor: "color-mix(in srgb, var(--status-warn) 30%, transparent)" },
  ".cm-panels": { backgroundColor: "var(--bg-surface)", color: "var(--text-primary)" },
  ".cm-tooltip": {
    backgroundColor: "var(--bg-surface)",
    border: "1px solid var(--border-default)",
    color: "var(--text-primary)",
  },
  // diff colours
  ".cm-changedLine, .cm-insertedLine": {
    backgroundColor: "color-mix(in srgb, var(--status-ok) 12%, transparent)",
  },
  ".cm-deletedChunk, .cm-deletedLine": {
    backgroundColor: "color-mix(in srgb, var(--status-err) 12%, transparent)",
  },
  ".cm-changedText, .cm-insertedText": {
    background: "color-mix(in srgb, var(--status-ok) 30%, transparent)",
  },
  ".cm-deletedText": { background: "color-mix(in srgb, var(--status-err) 30%, transparent)" },
});

/** Syntax colours from theme tokens, readable on light and dark themes alike. */
const highlight = HighlightStyle.define([
  { tag: [t.keyword, t.controlKeyword, t.moduleKeyword, t.operatorKeyword], color: "var(--accent)" },
  { tag: [t.string, t.special(t.string), t.regexp], color: "var(--status-ok-text)" },
  { tag: [t.number, t.bool, t.null, t.atom], color: "var(--status-warn-text)" },
  { tag: [t.comment, t.lineComment, t.blockComment], color: "var(--text-muted)", fontStyle: "italic" },
  { tag: [t.function(t.variableName), t.function(t.propertyName)], color: "var(--text-primary)", fontWeight: "600" },
  { tag: [t.typeName, t.className, t.namespace], color: "var(--status-err-text)" },
  { tag: [t.propertyName, t.attributeName], color: "var(--text-secondary)" },
  { tag: [t.heading], fontWeight: "700", color: "var(--text-primary)" },
  { tag: [t.link, t.url], color: "var(--accent)", textDecoration: "underline" },
  { tag: [t.emphasis], fontStyle: "italic" },
  { tag: [t.strong], fontWeight: "700" },
  { tag: [t.invalid], color: "var(--status-err-text)" },
]);

const BASE: Extension[] = [basicSetup, appTheme, syntaxHighlighting(highlight)];

/** Loads the language for `filename` (by extension) into `compartment`, when known. */
function loadLanguage(views: EditorView[], compartment: Compartment, filename: string) {
  const desc = LanguageDescription.matchFilename(languages, filename);
  if (!desc) return;
  void desc.load().then((support) => {
    for (const v of views) {
      v.dispatch({ effects: compartment.reconfigure(support) });
    }
  });
}

interface CodeEditorProps {
  /** initial text; remount (change `key`) to load another file */
  value: string;
  filename: string;
  readOnly: boolean;
  onChange?: (text: string) => void;
  /** ⌘S / Ctrl+S */
  onSave?: () => void;
}

export function CodeEditor({ value, filename, readOnly, onChange, onSave }: CodeEditorProps) {
  const host = useRef<HTMLDivElement>(null);
  const onChangeRef = useRef(onChange);
  const onSaveRef = useRef(onSave);
  onChangeRef.current = onChange;
  onSaveRef.current = onSave;

  useEffect(() => {
    if (!host.current) return;
    const language = new Compartment();
    const view = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: value,
        extensions: [
          ...BASE,
          language.of([]),
          EditorState.readOnly.of(readOnly),
          EditorView.editable.of(!readOnly),
          keymap.of([
            {
              key: "Mod-s",
              preventDefault: true,
              run: () => {
                onSaveRef.current?.();
                return true;
              },
            },
          ]),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) onChangeRef.current?.(u.state.doc.toString());
          }),
        ],
      }),
    });
    loadLanguage([view], language, filename);
    return () => view.destroy();
    // `value` is only the initial text: the parent remounts (new key) to load other content
  }, [filename, readOnly]);

  return <div className="cf-editor" ref={host} />;
}

interface DiffViewProps {
  /** null = the file didn't exist on that side */
  original: string | null;
  current: string | null;
  filename: string;
  layout: "split" | "unified";
}

/** Read-only diff: side by side (MergeView) or one column with changes inline. */
export function DiffView({ original, current, filename, layout }: DiffViewProps) {
  const host = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!host.current) return;
    const readOnly = [EditorState.readOnly.of(true), EditorView.editable.of(false)];
    if (layout === "split") {
      const langA = new Compartment();
      const langB = new Compartment();
      const merge = new MergeView({
        parent: host.current,
        a: { doc: original ?? "", extensions: [...BASE, ...readOnly, langA.of([])] },
        b: { doc: current ?? "", extensions: [...BASE, ...readOnly, langB.of([])] },
        collapseUnchanged: { margin: 3, minSize: 6 },
        gutter: true,
      });
      loadLanguage([merge.a], langA, filename);
      loadLanguage([merge.b], langB, filename);
      return () => merge.destroy();
    }
    const language = new Compartment();
    const view = new EditorView({
      parent: host.current,
      state: EditorState.create({
        doc: current ?? "",
        extensions: [
          ...BASE,
          ...readOnly,
          language.of([]),
          unifiedMergeView({
            original: original ?? "",
            mergeControls: false,
            collapseUnchanged: { margin: 3, minSize: 6 },
          }),
        ],
      }),
    });
    loadLanguage([view], language, filename);
    return () => view.destroy();
  }, [original, current, filename, layout]);

  return <div className={`cf-diff is-${layout}`} ref={host} />;
}
