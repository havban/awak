//! Claude's replies as selectable text that still looks formatted: the
//! markdown becomes plain lines (bullets, numbers, indented code) shown in a
//! read-only text editor, and a highlighter paints the spans (bold, code,
//! headings, links). iced's markdown widget cannot be selected; this can,
//! with a drag and Cmd/Ctrl+C, without a "Select text" step.

use std::ops::Range;
use std::sync::Arc;

use iced::advanced::text::highlighter::{self, Highlighter};
use iced::widget::text_editor;
use iced::{Font, Theme};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::view::{ACCENT, BLUE, BOLD, MONO, MUTED};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sty {
    Bold,
    Italic,
    Code,
    Heading,
    Link,
    Quote,
}

/// Spans per line: byte ranges within the line.
type Spans = Vec<Vec<(Range<usize>, Sty)>>;

pub struct Rich {
    pub content: text_editor::Content,
    pub spans: Settings,
}

impl Rich {
    pub fn new(md: &str) -> Self {
        let (text, spans) = render(md);
        Rich { content: text_editor::Content::with_text(&text), spans: Settings(Arc::new(spans)) }
    }
}

/// The highlighter's settings: the spans, compared by identity (each reply
/// has its own).
#[derive(Clone, Debug)]
pub struct Settings(Arc<Spans>);

impl PartialEq for Settings {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

pub struct Hl {
    spans: Arc<Spans>,
    line: usize,
}

impl Highlighter for Hl {
    type Settings = Settings;
    type Highlight = Sty;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, Sty)>;

    fn new(s: &Settings) -> Self {
        Hl { spans: s.0.clone(), line: 0 }
    }

    fn update(&mut self, s: &Settings) {
        self.spans = s.0.clone();
        self.line = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.line = self.line.min(line);
    }

    fn highlight_line(&mut self, _line: &str) -> Self::Iterator<'_> {
        let v = self.spans.get(self.line).cloned().unwrap_or_default();
        self.line += 1;
        v.into_iter()
    }

    fn current_line(&self) -> usize {
        self.line
    }
}

pub fn format(s: &Sty, _: &Theme) -> highlighter::Format<Font> {
    let (color, font) = match s {
        Sty::Bold => (None, Some(BOLD)),
        Sty::Italic => (None, Some(Font { style: iced::font::Style::Italic, ..Font::DEFAULT })),
        Sty::Code => (Some(ACCENT), Some(MONO)),
        Sty::Heading => (None, Some(BOLD)),
        Sty::Link => (Some(BLUE), None),
        Sty::Quote => (Some(MUTED), None),
    };
    highlighter::Format { color, font }
}

/// Markdown → (text, spans per line).
pub fn render(md: &str) -> (String, Spans) {
    let mut out = Out::default();
    let mut lists: Vec<Option<u64>> = vec![];
    let mut styles: Vec<Sty> = vec![];
    let mut code_block = false;
    let mut quote = 0usize;
    let mut table_cell = 0usize;
    let mut link_url: Vec<String> = vec![];
    for ev in Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH) {
        match ev {
            Event::Start(Tag::Paragraph) => out.block(),
            Event::End(TagEnd::Paragraph) => out.newline(),
            Event::Start(Tag::Heading { level, .. }) => {
                out.block();
                styles.push(Sty::Heading);
                if level <= HeadingLevel::H2 {
                    out.blank_before = true;
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                styles.pop();
                out.newline();
            }
            Event::Start(Tag::BlockQuote(_)) => {
                quote += 1;
                styles.push(Sty::Quote);
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                quote -= 1;
                styles.pop();
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                out.block();
                code_block = true;
                if let CodeBlockKind::Fenced(lang) = kind {
                    if !lang.is_empty() {
                        out.push(&format!("  {lang}"), &[Sty::Quote]);
                        out.newline();
                    }
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                code_block = false;
                out.trim_trailing_newline();
                out.newline();
            }
            Event::Start(Tag::List(start)) => {
                if lists.is_empty() {
                    out.block();
                } else {
                    out.newline();
                }
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                if lists.is_empty() {
                    out.newline();
                }
            }
            Event::Start(Tag::Item) => {
                out.line_start();
                let depth = lists.len().saturating_sub(1);
                let marker = match lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}. ");
                        *n += 1;
                        m
                    }
                    _ => if depth == 0 { "• " } else { "◦ " }.to_string(),
                };
                out.push(&format!("{}{marker}", "    ".repeat(depth)), &[]);
                out.indent = 4 * depth + marker.chars().count();
            }
            Event::End(TagEnd::Item) => {
                out.indent = 0;
                out.line_start();
            }
            Event::Start(Tag::Emphasis) => styles.push(Sty::Italic),
            Event::Start(Tag::Strong) => styles.push(Sty::Bold),
            Event::Start(Tag::Strikethrough) => styles.push(Sty::Quote),
            Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough) => {
                styles.pop();
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                styles.push(Sty::Link);
                link_url.push(dest_url.to_string());
            }
            Event::End(TagEnd::Link) => {
                styles.pop();
                link_url.pop();
            }
            Event::Start(Tag::Table(_)) => out.block(),
            Event::End(TagEnd::Table) => out.newline(),
            Event::Start(Tag::TableHead) => styles.push(Sty::Bold),
            Event::End(TagEnd::TableHead) => {
                styles.pop();
                out.newline();
            }
            Event::Start(Tag::TableRow) => table_cell = 0,
            Event::End(TagEnd::TableRow) => out.newline(),
            Event::Start(Tag::TableCell) => {
                if table_cell > 0 {
                    out.push("  │  ", &[Sty::Quote]);
                }
                table_cell += 1;
            }
            Event::Text(t) => {
                if code_block {
                    for (n, l) in t.split('\n').enumerate() {
                        if n > 0 {
                            out.newline();
                        }
                        if !l.is_empty() {
                            out.push(&format!("  {l}"), &[Sty::Code]);
                        }
                    }
                } else {
                    let pre = if quote > 0 && out.at_line_start() { "▏ " } else { "" };
                    out.push(&format!("{pre}{t}"), &styles);
                }
            }
            Event::Code(t) => {
                let mut s = styles.clone();
                s.push(Sty::Code);
                out.push(&t, &s);
            }
            Event::SoftBreak => out.push(" ", &[]),
            Event::HardBreak => out.newline(),
            Event::Rule => {
                out.block();
                out.push("────────", &[Sty::Quote]);
                out.newline();
            }
            Event::Html(t) | Event::InlineHtml(t) => out.push(&t, &styles),
            Event::TaskListMarker(done) => out.push(if done { "☑ " } else { "☐ " }, &[]),
            _ => {}
        }
    }
    out.finish()
}

#[derive(Default)]
struct Out {
    lines: Vec<(String, Vec<(Range<usize>, Sty)>)>,
    /// Continuation lines of a list item start this far in.
    indent: usize,
    blank_before: bool,
}

impl Out {
    fn cur(&mut self) -> &mut (String, Vec<(Range<usize>, Sty)>) {
        if self.lines.is_empty() {
            self.lines.push(Default::default());
        }
        self.lines.last_mut().unwrap()
    }

    fn at_line_start(&self) -> bool {
        self.lines.last().is_none_or(|l| l.0.is_empty())
    }

    /// Appends text with the innermost style (and bold if any is bold).
    fn push(&mut self, t: &str, styles: &[Sty]) {
        let indent = self.indent;
        for (n, part) in t.split('\n').enumerate() {
            if n > 0 {
                self.newline();
                if indent > 0 {
                    let pad = " ".repeat(indent);
                    self.cur().0.push_str(&pad);
                }
            }
            if part.is_empty() {
                continue;
            }
            let line = self.cur();
            let start = line.0.len();
            line.0.push_str(part);
            let end = line.0.len();
            // The innermost style wins; nested bold in a link stays a link.
            if let Some(s) = styles.last() {
                line.1.push((start..end, *s));
            }
        }
    }

    fn newline(&mut self) {
        self.lines.push(Default::default());
    }

    /// A new line unless already at the start of one.
    fn line_start(&mut self) {
        if !self.at_line_start() {
            self.newline();
        }
    }

    /// A blank line between blocks (not at the very top, not twice).
    fn block(&mut self) {
        self.line_start();
        let n = self.lines.len();
        let prev_blank = n < 2 || self.lines[n - 2].0.is_empty();
        if n > 1 && !prev_blank {
            self.newline();
        }
        self.blank_before = false;
    }

    fn trim_trailing_newline(&mut self) {
        if self.lines.last().is_some_and(|l| l.0.is_empty()) && self.lines.len() > 1 {
            self.lines.pop();
        }
    }

    fn finish(mut self) -> (String, Spans) {
        while self.lines.last().is_some_and(|l| l.0.trim().is_empty()) {
            self.lines.pop();
        }
        while self.lines.first().is_some_and(|l| l.0.trim().is_empty()) {
            self.lines.remove(0);
        }
        // No more than one blank line in a row.
        let mut lines: Vec<(String, Vec<(Range<usize>, Sty)>)> = vec![];
        for l in self.lines {
            if l.0.trim().is_empty() && lines.last().is_some_and(|p: &(String, _)| p.0.trim().is_empty()) {
                continue;
            }
            lines.push(l);
        }
        let text = lines.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join("\n");
        (text, lines.into_iter().map(|l| l.1).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled<'a>(text: &'a str, spans: &Spans, sty: Sty) -> Vec<&'a str> {
        text.split('\n').zip(spans).flat_map(|(l, s)| s.iter().filter(|(_, x)| *x == sty).map(move |(r, _)| &l[r.clone()])).collect()
    }

    #[test]
    fn renders_the_reply_shapes() {
        let md = "## Plan\n\nWe **must** check `plan.json` first.\n\n- one\n- two with [a link](https://x.y)\n  - nested\n\n1. first\n2. second\n\n```rust\nfn main() {}\n```\n\nDone.";
        let (text, spans) = render(md);
        assert_eq!(
            text,
            "Plan\n\nWe must check plan.json first.\n\n• one\n• two with a link\n    ◦ nested\n\n1. first\n2. second\n\n  rust\n  fn main() {}\n\nDone."
        );
        assert_eq!(styled(&text, &spans, Sty::Heading), ["Plan"]);
        assert_eq!(styled(&text, &spans, Sty::Bold), ["must"]);
        assert_eq!(styled(&text, &spans, Sty::Code), ["plan.json", "  fn main() {}"]);
        assert_eq!(styled(&text, &spans, Sty::Link), ["a link"]);
    }

    #[test]
    fn tables_and_breaks() {
        let (text, _) = render("| a | b |\n|---|---|\n| 1 | 2 |");
        assert_eq!(text, "a  │  b\n1  │  2");
        let (text, _) = render("line one\nline two");
        assert_eq!(text, "line one line two");
    }
}
