import {
  isValidElement,
  memo,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import ReactMarkdown, {
  defaultUrlTransform,
  type Components,
} from "react-markdown";
import remarkGfm from "remark-gfm";
import { openLocalFile } from "../ipc";
import { DiffBlock, StreamingContext, looksLikeUnifiedDiff } from "./DiffBlock";

export interface MarkdownRendererProps {
  content: string;
  isStreaming?: boolean;
  className?: string;
}

const REMARK_PLUGINS = [remarkGfm];

function markdownUrlTransform(url: string): string {
  if (/^file:\/\//i.test(url)) {
    return url;
  }
  return defaultUrlTransform(url);
}

function extractText(node: ReactNode): string {
  if (typeof node === "string") return node;
  if (typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(extractText).join("");
  if (isValidElement<{ children?: ReactNode }>(node)) {
    return extractText(node.props.children);
  }
  return "";
}

function parseLocalFilePath(href: string): string {
  const withoutScheme = href
    .replace(/^file:\/\//i, "")
    .replace(/^localhost(?=\/)/i, "");
  const withoutAnchor = withoutScheme.replace(/#.*$/, "");
  let decoded: string;
  try {
    decoded = decodeURIComponent(withoutAnchor);
  } catch {
    decoded = withoutAnchor;
  }
  return decoded.replace(/^\/([A-Za-z]:)/, "$1");
}

async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const el = document.createElement("textarea");
    el.value = text;
    el.style.position = "fixed";
    el.style.opacity = "0";
    document.body.appendChild(el);
    el.select();
    document.execCommand("copy");
    document.body.removeChild(el);
  }
}

interface CodeBlockProps {
  language: string;
  code: string;
}

function CodeBlock({ language, code }: CodeBlockProps) {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    };
  }, []);

  const handleCopy = async () => {
    await copyText(code);
    setCopied(true);
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
    }
    timerRef.current = window.setTimeout(() => {
      setCopied(false);
      timerRef.current = null;
    }, 1500);
  };

  return (
    <div className="md-code-block">
      <div className="md-code-header">
        <span className="md-code-lang">{language}</span>
        <button
          type="button"
          className={`md-code-copy${copied ? " is-copied" : ""}`}
          onClick={() => void handleCopy()}
          aria-label={`Copy ${language} code`}
        >
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <pre className="md-code-pre">
        <code>{code}</code>
      </pre>
    </div>
  );
}

const MARKDOWN_COMPONENTS: Components = {
  pre({ children }) {
    if (
      isValidElement<{ className?: string; children?: ReactNode }>(children)
    ) {
      const className = children.props.className ?? "";
      const langMatch = /language-([^\s]+)/.exec(className);
      const language = langMatch ? langMatch[1] : "text";
      const raw = extractText(children.props.children).replace(/\n$/, "");
      if (/^(diff|patch|udiff)$/i.test(language) && looksLikeUnifiedDiff(raw)) {
        return <DiffBlock code={raw} />;
      }
      return <CodeBlock language={language} code={raw} />;
    }
    return <pre className="md-code-pre">{children}</pre>;
  },

  code({ children }) {
    return <code className="md-inline-code">{children}</code>;
  },

  a({ href, children }) {
    if (href && /^file:\/\//i.test(href)) {
      const localPath = parseLocalFilePath(href);
      return (
        <button
          type="button"
          className="md-file-link"
          onClick={() => void openLocalFile(localPath)}
          title={localPath}
        >
          <svg
            className="md-file-link-icon"
            width="12"
            height="12"
            viewBox="0 0 16 16"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M9.5 1.75H4a1.25 1.25 0 0 0-1.25 1.25v10A1.25 1.25 0 0 0 4 14.25h8A1.25 1.25 0 0 0 13.25 13V5.5L9.5 1.75Z" />
            <path d="M9.5 1.75V5.5h3.75" />
          </svg>
          <span>{children}</span>
        </button>
      );
    }

    if (href && /^https?:\/\//i.test(href)) {
      return (
        <a
          className="md-link"
          href={href}
          target="_blank"
          rel="noreferrer"
        >
          {children}
        </a>
      );
    }

    return (
      <a className="md-link" href={href}>
        {children}
      </a>
    );
  },

  table({ children }) {
    return (
      <div className="md-table-wrap">
        <table className="md-table">{children}</table>
      </div>
    );
  },
};

export const MarkdownRenderer = memo(function MarkdownRenderer({
  content,
  isStreaming = false,
  className,
}: MarkdownRendererProps) {
  // a parent (ChatView) may know the turn is still streaming even when the cursor is hidden
  const parentStreaming = useContext(StreamingContext);
  return (
    <div className={className ? `md-prose ${className}` : "md-prose"}>
      <StreamingContext.Provider value={parentStreaming || isStreaming}>
        <ReactMarkdown
          remarkPlugins={REMARK_PLUGINS}
          urlTransform={markdownUrlTransform}
          components={MARKDOWN_COMPONENTS}
        >
          {content}
        </ReactMarkdown>
      </StreamingContext.Provider>
      {isStreaming && (
        <span className="streaming-cursor" aria-hidden="true" />
      )}
    </div>
  );
});
