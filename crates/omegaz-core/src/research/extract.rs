//! Clean content extraction: turns a web page into readable Markdown before it is chunked
//! for citations. Page chrome (navigation, footers, sidebars, scripts, forms…) is dropped;
//! headings, lists, paragraphs, code and quotes keep their structure, so a chunk reads like
//! the article instead of one long run of words. No HTML parser dependency: a small
//! tag scanner is enough for this, and malformed HTML degrades to plain text.

/// Elements removed together with everything inside them.
const NOISE_TAGS: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "nav", "footer", "aside", "form", "iframe",
    "button", "select", "dialog", "canvas", "header",
];

/// Elements that end a block of text.
const BLOCK_TAGS: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "main",
    "table",
    "tr",
    "ul",
    "ol",
    "dl",
    "dd",
    "dt",
    "figure",
    "figcaption",
    "details",
    "summary",
    "hr",
    "address",
];

/// Page `<title>`, if any (entities decoded, whitespace collapsed).
pub fn extract_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open_end = start + lower[start..].find('>')? + 1;
    let close = open_end + lower[open_end..].find("</title")?;
    let title = collapse_spaces(&decode_entities(&html[open_end..close]));
    (!title.is_empty()).then_some(title)
}

/// The main readable content of `html` as Markdown. Uses `<main>` or the largest
/// `<article>` when the page has one, otherwise `<body>` (or the whole document).
pub fn html_to_markdown(html: &str) -> String {
    let region = main_region(html);
    let mut out = Renderer::default();
    out.render(region);
    out.finish()
}

/// `<main>`, else the longest `<article>`, else `<body>`, else everything.
fn main_region(html: &str) -> &str {
    let lower = html.to_ascii_lowercase();
    if let Some(inner) = element_inner(html, &lower, "main", 0) {
        return inner;
    }
    let mut best: Option<&str> = None;
    let mut from = 0;
    while let Some((inner, next)) = element_inner_at(html, &lower, "article", from) {
        if best.is_none_or(|b| inner.len() > b.len()) {
            best = Some(inner);
        }
        from = next;
    }
    if let Some(article) = best {
        return article;
    }
    element_inner(html, &lower, "body", 0).unwrap_or(html)
}

fn element_inner<'a>(html: &'a str, lower: &str, tag: &str, from: usize) -> Option<&'a str> {
    element_inner_at(html, lower, tag, from).map(|(inner, _)| inner)
}

/// Inner HTML of the first `<tag>` at or after `from`, and the index after its close tag.
/// Nested same-name elements are counted.
fn element_inner_at<'a>(
    html: &'a str,
    lower: &str,
    tag: &str,
    from: usize,
) -> Option<(&'a str, usize)> {
    let open = find_tag_start(lower, tag, from)?;
    let inner_start = open + lower[open..].find('>')? + 1;
    let mut depth = 1;
    let mut i = inner_start;
    while depth > 0 {
        let next_open = find_tag_start(lower, tag, i);
        let next_close = lower[i..].find(&format!("</{tag}")).map(|p| p + i);
        match (next_open, next_close) {
            (Some(o), Some(c)) if o < c => {
                depth += 1;
                i = o + 1;
            }
            (_, Some(c)) => {
                depth -= 1;
                if depth == 0 {
                    let end = c + lower[c..].find('>').map_or(0, |p| p + 1);
                    return Some((&html[inner_start..c], end));
                }
                i = c + 1;
            }
            _ => return Some((&html[inner_start..], html.len())),
        }
    }
    None
}

/// Index of `<tag` followed by whitespace, `>` or `/`, at or after `from`.
fn find_tag_start(lower: &str, tag: &str, from: usize) -> Option<usize> {
    let needle = format!("<{tag}");
    let mut at = from;
    while let Some(pos) = lower.get(at..)?.find(&needle) {
        let abs = at + pos;
        match lower.as_bytes().get(abs + needle.len()) {
            Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r') | None => return Some(abs),
            _ => at = abs + needle.len(),
        }
    }
    None
}

#[derive(Default)]
struct Renderer {
    out: String,
    /// open list kinds, innermost last; `Some(n)` = ordered with next number n
    lists: Vec<Option<usize>>,
    in_pre: bool,
    /// a link's href while inside `<a>`
    link: Option<String>,
    link_text_start: usize,
}

impl Renderer {
    fn render(&mut self, html: &str) {
        let lower = html.to_ascii_lowercase();
        let bytes = html.as_bytes();
        let mut i = 0;
        while i < html.len() {
            if bytes[i] == b'<' {
                if lower[i..].starts_with("<!--") {
                    i = lower[i..].find("-->").map_or(html.len(), |e| i + e + 3);
                    continue;
                }
                let Some(end_rel) = html[i..].find('>') else {
                    break;
                };
                let raw_tag = &html[i + 1..i + end_rel];
                let tag_end = i + end_rel + 1;
                let (closing, name) = tag_name(raw_tag);
                if !closing && NOISE_TAGS.contains(&name.as_str()) {
                    // skip the element and everything in it
                    i = skip_element(&lower, &name, tag_end);
                    continue;
                }
                self.handle_tag(closing, &name, raw_tag);
                i = tag_end;
                continue;
            }
            let next = html[i..].find('<').map_or(html.len(), |p| i + p);
            self.text(&decode_entities(&html[i..next]));
            i = next;
        }
    }

    fn handle_tag(&mut self, closing: bool, name: &str, raw: &str) {
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.block();
                if !closing {
                    let level = name[1..].parse::<usize>().unwrap_or(2);
                    self.out.push_str(&"#".repeat(level));
                    self.out.push(' ');
                }
            }
            "br" => self.out.push('\n'),
            "li" => {
                if closing {
                    return;
                }
                self.line();
                let depth = self.lists.len().saturating_sub(1);
                self.out.push_str(&"  ".repeat(depth));
                match self.lists.last_mut() {
                    Some(Some(n)) => {
                        self.out.push_str(&format!("{n}. "));
                        *n += 1;
                    }
                    _ => self.out.push_str("- "),
                }
            }
            "ul" | "ol" => {
                // a nested list continues its parent item: no blank lines around it
                let nested = if closing {
                    self.lists.len() > 1
                } else {
                    !self.lists.is_empty()
                };
                if closing {
                    self.lists.pop();
                }
                if nested {
                    self.line();
                } else {
                    self.block();
                }
                if !closing {
                    self.lists.push((name == "ol").then_some(1));
                }
            }
            "pre" => {
                if closing {
                    self.line();
                    self.out.push_str("```");
                    self.block();
                } else {
                    self.block();
                    self.out.push_str("```\n");
                }
                self.in_pre = !closing;
            }
            "code" if !self.in_pre => self.out.push('`'),
            "strong" | "b" => self.out.push_str("**"),
            "em" | "i" => self.out.push('*'),
            "blockquote" => {
                self.block();
                if !closing {
                    self.out.push_str("> ");
                }
            }
            "td" | "th" if !closing => self.out.push_str(" | "),
            "a" => {
                if closing {
                    if let Some(href) = self.link.take()
                        && self.out.len() > self.link_text_start
                        && href.starts_with("http")
                    {
                        let text = self.out[self.link_text_start..].trim().to_string();
                        self.out.truncate(self.link_text_start);
                        self.out.push_str(&format!("[{text}]({href})"));
                    }
                } else {
                    self.link = attr(raw, "href");
                    self.link_text_start = self.out.len();
                }
            }
            n if BLOCK_TAGS.contains(&n) => self.block(),
            _ => {}
        }
    }

    fn text(&mut self, s: &str) {
        if self.in_pre {
            self.out.push_str(s);
            return;
        }
        let collapsed = collapse_spaces_keep_edges(s);
        if collapsed.trim().is_empty() {
            if !self.out.ends_with([' ', '\n']) && !self.out.is_empty() && !collapsed.is_empty() {
                self.out.push(' ');
            }
            return;
        }
        if self.out.ends_with('\n') || self.out.is_empty() {
            self.out.push_str(collapsed.trim_start());
        } else {
            self.out.push_str(&collapsed);
        }
    }

    /// End the current line.
    fn line(&mut self) {
        trim_trailing_spaces(&mut self.out);
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    /// End the current block (blank line after it).
    fn block(&mut self) {
        self.line();
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }

    fn finish(mut self) -> String {
        trim_trailing_spaces(&mut self.out);
        // at most one blank line in a row, no trailing spaces on lines
        let mut result = String::with_capacity(self.out.len());
        let mut blank_run = 0;
        for line in self.out.lines() {
            let line = line.trim_end();
            if line.trim().is_empty() {
                blank_run += 1;
                if blank_run > 1 {
                    continue;
                }
                result.push('\n');
            } else {
                blank_run = 0;
                result.push_str(line);
                result.push('\n');
            }
        }
        result.trim().to_string()
    }
}

/// `(is_closing, lowercase name)` of a tag's inside, e.g. `/div` → `(true, "div")`.
fn tag_name(raw: &str) -> (bool, String) {
    let raw = raw.trim();
    let (closing, rest) = match raw.strip_prefix('/') {
        Some(r) => (true, r),
        None => (false, raw),
    };
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    (closing, name)
}

/// Index just past the end of the element `name` whose open tag ends at `from`
/// (nested same-name elements counted). Unclosed: the rest of the document.
fn skip_element(lower: &str, name: &str, from: usize) -> usize {
    let mut depth = 1;
    let mut i = from;
    let close = format!("</{name}");
    while depth > 0 {
        let next_open = find_tag_start(lower, name, i);
        let Some(c) = lower[i..].find(&close).map(|p| p + i) else {
            return lower.len();
        };
        match next_open {
            Some(o) if o < c => {
                depth += 1;
                i = o + 1;
            }
            _ => {
                depth -= 1;
                i = c + lower[c..].find('>').map_or(close.len(), |p| p + 1);
            }
        }
    }
    i
}

/// Value of attribute `name` in a tag's inside (quoted or bare).
fn attr(raw: &str, name: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let mut from = 0;
    while let Some(pos) = lower[from..].find(name) {
        let at = from + pos;
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = raw[at + name.len()..].trim_start();
        if before_ok && let Some(value) = rest.strip_prefix('=') {
            let value = value.trim_start();
            let v = match value.chars().next() {
                Some(q @ ('"' | '\'')) => value[1..].split(q).next().unwrap_or(""),
                _ => value.split_whitespace().next().unwrap_or(""),
            };
            return Some(decode_entities(v));
        }
        from = at + name.len();
    }
    None
}

fn trim_trailing_spaces(s: &mut String) {
    while s.ends_with(' ') || s.ends_with('\t') {
        s.pop();
    }
}

fn collapse_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whitespace runs become one space, keeping a leading / trailing space if there was one.
fn collapse_spaces_keep_edges(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

pub(crate) fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';').filter(|&s| s <= 10) else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            "rsquo" => Some('’'),
            "lsquo" => Some('‘'),
            "rdquo" => Some('”'),
            "ldquo" => Some('“'),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<!doctype html><html><head><title>Rust &amp; WebAssembly</title>
<style>body{color:red}</style><script>var x = "<p>not text</p>";</script></head>
<body>
<header><nav><a href="/">Home</a> <a href="/docs">Docs</a></nav></header>
<aside>Sponsored: buy stuff</aside>
<main>
  <h1>Getting   started</h1>
  <p>Install the <code>wasm-pack</code> tool. See <a href="https://rustwasm.github.io/">the book</a>.</p>
  <h2>Steps</h2>
  <ol><li>Install Rust</li><li>Run <strong>wasm-pack build</strong></li></ol>
  <ul><li>fast<ul><li>really</li></ul></li><li>safe</li></ul>
  <pre><code>fn main() {
    println!("hi");
}</code></pre>
  <blockquote>Quoted &ldquo;text&rdquo; &#8212; done&#x21;</blockquote>
  <form><input name="q"><button>Search</button></form>
</main>
<footer>© 2026 Example · Privacy</footer>
</body></html>"#;

    #[test]
    fn keeps_the_article_and_drops_page_chrome() {
        let md = html_to_markdown(PAGE);
        assert!(md.starts_with("# Getting started"), "{md}");
        for noise in [
            "Home",
            "Sponsored",
            "© 2026",
            "not text",
            "color:red",
            "Search",
        ] {
            assert!(!md.contains(noise), "{noise} should be gone:\n{md}");
        }
    }

    #[test]
    fn converts_structure_to_markdown() {
        let md = html_to_markdown(PAGE);
        assert!(md.contains("## Steps"));
        assert!(md.contains("1. Install Rust"));
        assert!(md.contains("2. Run **wasm-pack build**"));
        assert!(md.contains("- fast\n  - really\n- safe"), "{md}");
        assert!(md.contains("`wasm-pack`"));
        assert!(md.contains("[the book](https://rustwasm.github.io/)"));
        assert!(
            md.contains("```\nfn main() {\n    println!(\"hi\");\n}\n```"),
            "{md}"
        );
        assert!(md.contains("> Quoted “text” — done!"), "{md}");
    }

    #[test]
    fn title_and_fallbacks() {
        assert_eq!(extract_title(PAGE).as_deref(), Some("Rust & WebAssembly"));
        assert_eq!(
            html_to_markdown("just <b>text</b> &amp; more"),
            "just **text** & more"
        );
        // no <main>: the longest <article> wins over the rest of the body
        let html = "<body><p>menu</p><article><p>short</p></article><article><p>the long real story</p></article></body>";
        assert_eq!(html_to_markdown(html), "the long real story");
        // unclosed noise element: the rest is dropped, nothing panics
        assert_eq!(html_to_markdown("<p>keep</p><script>let a = 1;"), "keep");
    }
}
