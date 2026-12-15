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
    /// A link: the index of its URL in `Rich::urls`.
    Link(u16),
    Quote,
    /// Table text, in a fixed-width font so the columns line up.
    Cell,
    CellBold,
    CellLink(u16),
    /// A table's lines between columns and under its head.
    CellRule,
    /// A file's path in code, opened with a click (its URL: the path).
    CodeLink(u16),
}

/// Spans per line: byte ranges within the line.
type Spans = Vec<Vec<(Range<usize>, Sty)>>;

pub struct Rich {
    pub content: text_editor::Content,
    pub spans: Settings,
    pub urls: Vec<String>,
}

impl Rich {
    #[cfg(test)]
    pub fn new(md: &str) -> Self {
        Self::with_site(md, None)
    }

    /// With bare ticket keys ("PROJ-5761") linked to a Jira site's pages.
    pub fn with_site(md: &str, site: Option<&str>) -> Self {
        let (text, spans, urls) = render_with(md, site);
        Rich { content: text_editor::Content::with_text(&text), spans: Settings(Arc::new(spans)), urls }
    }

    /// The link under the cursor (where a click put it), if any.
    pub fn link_at_cursor(&self) -> Option<String> {
        let p = self.content.cursor().position;
        let spans = self.spans.0.get(p.line)?;
        spans.iter().find_map(|(r, s)| match s {
            // A click right after the last letter still counts.
            Sty::Link(u) | Sty::CellLink(u) | Sty::CodeLink(u) if r.start <= p.column && p.column <= r.end => self.urls.get(*u as usize).cloned(),
            _ => None,
        })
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
        Sty::Link(_) => (Some(BLUE), None),
        Sty::Quote => (Some(MUTED), None),
        Sty::Cell => (None, Some(MONO)),
        Sty::CellBold => (None, Some(Font { weight: iced::font::Weight::Bold, ..MONO })),
        Sty::CellLink(_) | Sty::CodeLink(_) => (Some(BLUE), Some(MONO)),
        Sty::CellRule => (Some(MUTED), Some(MONO)),
    };
    highlighter::Format { color, font }
}

/// A code review's findings printed as a JSON block ([{file, line,
/// summary, failure_scenario, severity}]) as a short numbered list instead:
/// the raw block filled the window.
pub fn findings(md: &str) -> std::borrow::Cow<'_, str> {
    let mut out = String::new();
    let mut rest = md;
    let mut changed = false;
    while let Some(i) = rest.find("```") {
        let after = &rest[i + 3..];
        let Some(nl) = after.find('\n') else { break };
        let lang = after[..nl].trim();
        let Some(end) = after[nl..].find("\n```") else { break };
        let body = &after[nl + 1..nl + end];
        let close = i + 3 + nl + end + 4;
        let list: Option<Vec<serde_json::Value>> = (lang.is_empty() || lang == "json").then(|| serde_json::from_str(body.trim()).ok()).flatten();
        match list.filter(|l| !l.is_empty() && l.iter().all(|f| f["summary"].is_string())) {
            Some(list) => {
                out.push_str(&rest[..i]);
                out.push_str(&format!("**{} finding{}**\n\n", list.len(), if list.len() == 1 { "" } else { "s" }));
                for (n, f) in list.iter().enumerate() {
                    let s = |k: &str| f[k].as_str().unwrap_or("").trim().replace('\n', " ");
                    let at = match (s("file"), f["line"].as_u64()) {
                        (file, _) if file.is_empty() => String::new(),
                        (file, Some(l)) => format!("`{file}:{l}`"),
                        (file, None) => format!("`{file}`"),
                    };
                    let sev = s("severity");
                    let sev = if sev.is_empty() { String::new() } else { format!("**{sev}**") };
                    let head = [sev, at].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                    out.push_str(&if head.is_empty() { format!("{}. {}\n\n", n + 1, s("summary")) } else { format!("{}. {head}\n\n   {}\n\n", n + 1, s("summary")) });
                    if !s("failure_scenario").is_empty() {
                        out.push_str(&format!("   *When:* {}\n\n", s("failure_scenario")));
                    }
                }
                changed = true;
            }
            None => out.push_str(&rest[..close.min(rest.len())]),
        }
        rest = &rest[close.min(rest.len())..];
    }
    if !changed {
        return std::borrow::Cow::Borrowed(md);
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// Markdown → (text, spans per line, link URLs).
#[cfg(test)]
pub fn render(md: &str) -> (String, Spans, Vec<String>) {
    render_with(md, None)
}

/// As `render`, and bare ticket keys linked to `site`'s pages.
pub fn render_with(md: &str, site: Option<&str>) -> (String, Spans, Vec<String>) {
    let md = &*findings(md);
    let mut out = Out::default();
    let mut urls: Vec<String> = vec![];
    let mut lists: Vec<Option<u64>> = vec![];
    let mut styles: Vec<Sty> = vec![];
    let mut code_block = false;
    let mut quote = 0usize;
    // A table's rows, cells and styled pieces, laid out at its end.
    let mut table: Option<Vec<Vec<Vec<(String, Sty)>>>> = None;
    let mut in_head = false;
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
                if let CodeBlockKind::Fenced(lang) = kind
                    && !lang.is_empty() {
                        out.push(&format!("  {lang}"), &[Sty::Quote]);
                        out.newline();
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
                urls.push(dest_url.to_string());
                styles.push(Sty::Link((urls.len() - 1) as u16));
                link_url.push(dest_url.to_string());
            }
            Event::End(TagEnd::Link) => {
                styles.pop();
                link_url.pop();
            }
            Event::Start(Tag::Table(_)) => {
                out.block();
                table = Some(vec![]);
            }
            Event::End(TagEnd::Table) => {
                if let Some(rows) = table.take() {
                    lay_out_table(&mut out, rows);
                }
                out.newline();
            }
            Event::Start(Tag::TableHead) => {
                in_head = true;
                if let Some(t) = table.as_mut() {
                    t.push(vec![]);
                }
            }
            Event::End(TagEnd::TableHead) => in_head = false,
            Event::Start(Tag::TableRow) => {
                if let Some(t) = table.as_mut() {
                    t.push(vec![]);
                }
            }
            Event::Start(Tag::TableCell) => {
                if let Some(row) = table.as_mut().and_then(|t| t.last_mut()) {
                    row.push(vec![]);
                }
            }
            Event::Text(t) if table.is_some() => cell_push(&mut table, &t, cell_style(&styles, in_head)),
            Event::Code(t) if table.is_some() => cell_push(&mut table, &t, Sty::Code),
            Event::SoftBreak | Event::HardBreak if table.is_some() => cell_push(&mut table, " ", Sty::Cell),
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
    let (text, mut spans) = out.finish();
    autolink(&text, &mut spans, &mut urls);
    link_paths(&text, &mut spans, &mut urls, |p| std::path::Path::new(&crate::ops::expand(p)).exists());
    if let Some(site) = site {
        link_tickets(&text, &mut spans, &mut urls, site);
    }
    (text, spans, urls)
}

/// Paths of files that exist ("/Users/me/report.pdf", "~/notes.md", in code
/// or not) become links that open the file; not inside another link.
fn link_paths(text: &str, spans: &mut Spans, urls: &mut Vec<String>, exists: impl Fn(&str) -> bool) {
    for (line, s) in text.split('\n').zip(spans.iter_mut()) {
        let mut from = 0;
        while let Some(i) = line[from..].find(['/', '~']).map(|i| i + from) {
            let rest = &line[i..];
            // A path starts a word: at the line's start, after a space,
            // a quote or a bracket.
            let starts = line[..i].chars().next_back().is_none_or(|c| c.is_whitespace() || "\"'`([{<:".contains(c));
            let shape = rest.starts_with('/') || rest.starts_with("~/");
            let mut end = i + rest.find(|c: char| c.is_whitespace() || "\"'`<>()[]{},;|".contains(c)).unwrap_or(rest.len());
            while end > i && line[..end].ends_with(['.', ':', '!', '?']) {
                end -= 1;
            }
            let path = &line[i..end];
            let parts = path.trim_start_matches('~').split('/').filter(|p| !p.is_empty()).count();
            if !(starts && shape && parts >= 2) || path.contains("://") {
                from = i + 1;
                continue;
            }
            let taken = s.iter().any(|(r, st)| matches!(st, Sty::Link(_) | Sty::CellLink(_) | Sty::CodeLink(_)) && r.start < end && i < r.end);
            if taken || !exists(path) {
                from = end.max(i + 1);
                continue;
            }
            urls.push(path.to_string());
            let u = (urls.len() - 1) as u16;
            let code = s.iter().any(|(r, st)| matches!(st, Sty::Code | Sty::Cell | Sty::CellBold) && r.start < end && i < r.end);
            // The link takes those letters (split a span around it).
            let mut kept = vec![];
            for (x, st) in s.drain(..) {
                if x.end <= i || x.start >= end {
                    kept.push((x, st));
                    continue;
                }
                if x.start < i {
                    kept.push((x.start..i, st));
                }
                if x.end > end {
                    kept.push((end..x.end, st));
                }
            }
            kept.push((i..end, if code { Sty::CodeLink(u) } else { Sty::Link(u) }));
            kept.sort_by_key(|(x, _)| x.start);
            *s = kept;
            from = end;
        }
    }
}

/// Bare ticket keys become links to their page on the Jira site, but not
/// in code or inside another link (outputs::ticket_keys).
fn link_tickets(text: &str, spans: &mut Spans, urls: &mut Vec<String>, site: &str) {
    for (line, s) in text.split('\n').zip(spans.iter_mut()) {
        for (r, key) in crate::outputs::ticket_keys(line) {
            let over = |st: &Sty| matches!(st, Sty::Code | Sty::Link(_) | Sty::CellLink(_));
            if s.iter().any(|(x, st)| over(st) && x.start < r.end && r.start < x.end) {
                continue;
            }
            urls.push(format!("{site}/browse/{key}"));
            let u = (urls.len() - 1) as u16;
            let cell = s.iter().any(|(x, st)| matches!(st, Sty::Cell | Sty::CellBold) && x.start < r.end && r.start < x.end);
            // Split a span the key sits in (bold text, a table cell).
            let mut kept = vec![];
            for (x, st) in s.drain(..) {
                if x.end <= r.start || x.start >= r.end {
                    kept.push((x, st));
                    continue;
                }
                if x.start < r.start {
                    kept.push((x.start..r.start, st));
                }
                if x.end > r.end {
                    kept.push((r.end..x.end, st));
                }
            }
            kept.push((r, if cell { Sty::CellLink(u) } else { Sty::Link(u) }));
            kept.sort_by_key(|(x, _)| x.start);
            *s = kept;
        }
    }
}

/// Markdown in pieces for a rich_text (the side panel's descriptions and
/// comments): (text, style, link).
pub fn pieces(md: &str, site: Option<&str>) -> Vec<(String, Option<Sty>, Option<String>)> {
    let (text, spans, urls) = render_with(md, site);
    let mut out = vec![];
    for (n, (line, sp)) in text.split('\n').zip(spans).enumerate() {
        if n > 0 {
            out.push(("\n".to_string(), None, None));
        }
        let mut at = 0;
        for (r, st) in sp {
            if r.start < at || r.end > line.len() {
                continue;
            }
            if r.start > at {
                out.push((line[at..r.start].to_string(), None, None));
            }
            let link = match st {
                Sty::Link(u) | Sty::CellLink(u) | Sty::CodeLink(u) => urls.get(u as usize).cloned(),
                _ => None,
            };
            out.push((line[r.clone()].to_string(), Some(st), link));
            at = r.end;
        }
        if at < line.len() {
            out.push((line[at..].to_string(), None, None));
        }
    }
    out
}

/// A table's text style: fixed-width, bold in the head, links kept.
fn cell_style(styles: &[Sty], head: bool) -> Sty {
    match styles.last() {
        Some(Sty::Link(u)) => Sty::CellLink(*u),
        Some(Sty::Bold | Sty::Heading) => Sty::CellBold,
        _ if head => Sty::CellBold,
        _ => Sty::Cell,
    }
}

fn cell_push(table: &mut Option<Vec<Vec<Vec<(String, Sty)>>>>, t: &str, sty: Sty) {
    if let Some(cell) = table.as_mut().and_then(|t| t.last_mut()).and_then(|r| r.last_mut()) {
        cell.push((t.replace('\n', " "), sty));
    }
}

/// Characters a table may take on one line (it is drawn in a fixed-width
/// font, so wider tables would wrap and lose their columns).
const TABLE_WIDTH: usize = 92;

/// Column widths: narrow columns keep their width, the rest share what is
/// left, at least 6 each.
fn column_widths(natural: &[usize], room: usize) -> Vec<usize> {
    if natural.iter().sum::<usize>() <= room {
        return natural.to_vec();
    }
    let mut widths = vec![0usize; natural.len()];
    let mut open: Vec<usize> = (0..natural.len()).collect();
    let mut left = room;
    loop {
        let share = (left / open.len().max(1)).max(6);
        let fits: Vec<usize> = open.iter().copied().filter(|&i| natural[i] <= share).collect();
        if fits.is_empty() {
            for &i in &open {
                widths[i] = share;
            }
            return widths;
        }
        for i in fits {
            widths[i] = natural[i];
            left = left.saturating_sub(natural[i]);
            open.retain(|&j| j != i);
        }
        if open.is_empty() {
            return widths;
        }
    }
}

/// A cell's pieces wrapped at word ends into lines of at most `w` characters.
fn wrap_cell(cell: &[(String, Sty)], w: usize) -> Vec<Vec<(String, Sty)>> {
    let mut words: Vec<(String, Sty, bool)> = vec![]; // (word, style, space before)
    let mut space = false;
    for (t, sty) in cell {
        let mut first = true;
        for part in t.split(' ') {
            if !first {
                space = true;
            }
            first = false;
            if part.is_empty() {
                continue;
            }
            // A word longer than the column is cut.
            let chars: Vec<char> = part.chars().collect();
            for (n, chunk) in chars.chunks(w.max(1)).enumerate() {
                words.push((chunk.iter().collect(), *sty, space && n == 0));
                space = false;
            }
        }
    }
    let mut lines: Vec<Vec<(String, Sty)>> = vec![vec![]];
    let mut len = 0usize;
    for (word, sty, sp) in words {
        let n = word.chars().count();
        let gap = usize::from(sp && len > 0);
        if len > 0 && len + gap + n > w {
            lines.push(vec![]);
            len = 0;
        }
        let line = lines.last_mut().unwrap();
        if sp && len > 0 {
            line.push((" ".into(), sty));
            len += 1;
        }
        line.push((word, sty));
        len += n;
    }
    lines
}

/// The table as aligned columns: cells wrap inside their column, a rule
/// under the head.
fn lay_out_table(out: &mut Out, rows: Vec<Vec<Vec<(String, Sty)>>>) {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return;
    }
    let len = |c: &[(String, Sty)]| c.iter().map(|(t, _)| t.chars().count()).sum::<usize>();
    let natural: Vec<usize> = (0..cols).map(|i| rows.iter().filter_map(|r| r.get(i)).map(|c| len(c)).max().unwrap_or(0).max(1)).collect();
    let widths = column_widths(&natural, TABLE_WIDTH.saturating_sub(3 * (cols - 1)));
    let empty: Vec<(String, Sty)> = vec![];
    let laid: Vec<Vec<Vec<Vec<(String, Sty)>>>> = rows.iter().map(|row| (0..cols).map(|i| wrap_cell(row.get(i).unwrap_or(&empty), widths[i])).collect()).collect();
    // Rows that wrap get a faint line between them, so each row reads as one.
    let wraps = laid.iter().skip(1).any(|r: &Vec<Vec<_>>| r.iter().any(|c| c.len() > 1));
    let rule = |ch: &str, cross: &str| widths.iter().map(|w| ch.repeat(*w)).collect::<Vec<_>>().join(cross);
    for (n, wrapped) in laid.iter().enumerate() {
        if n > 1 && wraps {
            out.line_start();
            out.push(&rule("┈", "┈┼┈"), &[Sty::CellRule]);
        }
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
        for k in 0..height {
            out.line_start();
            for (i, cell) in wrapped.iter().enumerate() {
                if i > 0 {
                    out.push(" │ ", &[Sty::CellRule]);
                }
                let mut used = 0;
                for (t, sty) in cell.get(k).into_iter().flatten() {
                    out.push(t, &[*sty]);
                    used += t.chars().count();
                }
                // Padding in the same font keeps the next column in place;
                // the last column needs none.
                if i + 1 < cols && used < widths[i] {
                    out.push(&" ".repeat(widths[i] - used), &[Sty::Cell]);
                }
            }
        }
        if n == 0 {
            out.line_start();
            out.push(&rule("─", "─┼─"), &[Sty::CellRule]);
        }
    }
}

/// Bare http(s) URLs in the text become links too (Claude often writes
/// them without markdown), unless already inside a link.
fn autolink(text: &str, spans: &mut Spans, urls: &mut Vec<String>) {
    for (line, s) in text.split('\n').zip(spans.iter_mut()) {
        let mut from = 0;
        while let Some(i) = line[from..].find("http").map(|i| i + from) {
            let rest = &line[i..];
            if !(rest.starts_with("https://") || rest.starts_with("http://")) {
                from = i + 4;
                continue;
            }
            let mut end = i + rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`')).unwrap_or(rest.len());
            // Trailing punctuation belongs to the sentence.
            while end > i && line[..end].ends_with(['.', ',', ';', ':', ')', ']', '!', '?', '\'']) {
                end -= 1;
            }
            let inside = s.iter().any(|(r, st)| matches!(st, Sty::Link(_) | Sty::CellLink(_)) && r.start < end && i < r.end);
            if !inside && end > i + 8 {
                urls.push(line[i..end].to_string());
                // The link wins over any other style on those letters
                // (in a table, still in its fixed-width font).
                let cell = s.iter().any(|(r, st)| matches!(st, Sty::Cell | Sty::CellBold) && r.start < end && i < r.end);
                s.retain(|(r, _)| r.end <= i || r.start >= end);
                let u = (urls.len() - 1) as u16;
                s.push((i..end, if cell { Sty::CellLink(u) } else { Sty::Link(u) }));
                s.sort_by_key(|(r, _)| r.start);
            }
            from = end.max(i + 1);
        }
    }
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

/// A question's text in pieces, each with the link it opens (if any): a
/// URL, a [text](url) link, or a pull request named `repo#123` /
/// `owner/repo#123` (its link among `known`, the chat's links, else built
/// on github.com when the owner is given), and bare ticket keys on the
/// chat's Jira `site` ("PROJ-5761 and 5774": both).
pub fn question_spans(text: &str, known: &[String], site: Option<&str>) -> Vec<(String, Option<String>)> {
    let keys = site.map(|_| crate::outputs::ticket_keys(text)).unwrap_or_default();
    let mut out: Vec<(String, Option<String>)> = vec![];
    let mut plain = String::new();
    let flush = |plain: &mut String, out: &mut Vec<(String, Option<String>)>| {
        if !plain.is_empty() {
            out.push((std::mem::take(plain), None));
        }
    };
    let b = text.as_bytes();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let at_word = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'/' | b'-' | b'_' | b'.'));
        // [text](https://…)
        if rest.starts_with('[')
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close + 2..].find(')')
        {
            let url = &rest[close + 2..close + 2 + end];
            if url.starts_with("http") && !rest[1..close].contains('\n') {
                flush(&mut plain, &mut out);
                out.push((rest[1..close].to_string(), Some(url.to_string())));
                i += close + 3 + end;
                continue;
            }
        }
        if at_word && (rest.starts_with("https://") || rest.starts_with("http://")) {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let link = rest[..end].trim_end_matches(['.', ',', ';', ':', ')', ']', '>', '!', '?', '"', '\'']);
            flush(&mut plain, &mut out);
            out.push((link.to_string(), Some(link.to_string())));
            i += link.len();
            continue;
        }
        if let (Some(site), Some((r, key))) = (site, keys.iter().find(|(r, _)| r.start == i)) {
            flush(&mut plain, &mut out);
            out.push((text[r.clone()].to_string(), Some(format!("{site}/browse/{key}"))));
            i = r.end;
            continue;
        }
        // repo#123 or owner/repo#123
        if at_word {
            let word_end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | '#'))).unwrap_or(rest.len());
            let w = &rest[..word_end];
            if let Some((name, num)) = w.split_once('#')
                && !name.is_empty()
                && !num.is_empty()
                && num.chars().all(|c| c.is_ascii_digit())
                && name.chars().any(|c| c.is_ascii_alphabetic())
            {
                let (owner, repo) = match name.rsplit_once('/') {
                    Some((o, r)) => (Some(o), r),
                    None => (None, name),
                };
                let tail = format!("/{repo}/pull/{num}");
                // A known link to that PR (any of its pages): the PR's own page.
                let url = known
                    .iter()
                    .filter(|u| owner.is_none_or(|o| u.contains(&format!("/{o}/{repo}/"))))
                    .find_map(|u| {
                        let at = u.find(&tail)?;
                        let after = &u[at + tail.len()..];
                        (after.is_empty() || after.starts_with(['/', '?', '#'])).then(|| u[..at + tail.len()].to_string())
                    })
                    .or_else(|| owner.map(|o| format!("https://github.com/{o}/{repo}/pull/{num}")));
                if let Some(url) = url {
                    flush(&mut plain, &mut out);
                    out.push((w.to_string(), Some(url)));
                    i += word_end;
                    continue;
                }
            }
        }
        let ch = rest.chars().next().unwrap_or(' ');
        plain.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut plain, &mut out);
    out
}

/// A piece of a message you sent, for its colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Plain,
    /// `/code-review` at the start of a line: a command or skill.
    Command,
    /// `@src/main.rs`: a file.
    Mention,
    Link,
}

/// Splits a message into plain text, commands, @-mentions and links.
#[cfg(test)]
pub fn message_parts(text: &str) -> Vec<(String, Part)> {
    message_parts_with(text, &[])
}

/// Like `message_parts`, and a known command or skill (`known`, without
/// "/") stands out anywhere in a line too ("… and do /code-review"); any
/// other "/word" mid-line is a path or "and/or".
pub fn message_parts_with(text: &str, known: &[String]) -> Vec<(String, Part)> {
    let mut out: Vec<(String, Part)> = vec![];
    let mut push = |s: &str, p: Part| {
        if s.is_empty() {
            return;
        }
        match out.last_mut() {
            Some((t, q)) if *q == p && p == Part::Plain => t.push_str(s),
            _ => out.push((s.to_string(), p)),
        }
    };
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            push("\n", Part::Plain);
        }
        let mut rest = line;
        // A command: "/name" first on the line ("/Users/…" is a path).
        let lead = rest.len() - rest.trim_start().len();
        let word = rest[lead..].split_whitespace().next().unwrap_or("");
        if word.len() > 1 && word.starts_with('/') && !word[1..].contains('/') && word[1..].chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')) {
            push(&rest[..lead], Part::Plain);
            push(word, Part::Command);
            rest = &rest[lead + word.len()..];
        }
        // Links and @-mentions, word by word (whitespace kept).
        let mut i = 0;
        while i < rest.len() {
            let tail = &rest[i..];
            let at_word = i == 0 || rest[..i].ends_with(char::is_whitespace);
            let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
            let w = &tail[..end];
            if at_word && (w.starts_with("https://") || w.starts_with("http://")) {
                // Trailing punctuation is the sentence's, not the link's.
                let link = w.trim_end_matches(['.', ',', ';', ':', ')', ']', '>', '!', '?', '"', '\'']);
                push(link, Part::Link);
                push(&w[link.len()..], Part::Plain);
                i += end;
            } else if at_word && w.len() > 1 && w.starts_with('@') {
                push(w, Part::Mention);
                i += end;
            } else if let Some(name) = w.strip_prefix('/').map(|n| n.trim_end_matches(['.', ',', ';', ':', ')', '!', '?'])).filter(|n| at_word && known.iter().any(|k| k == n)) {
                push(&w[..name.len() + 1], Part::Command);
                push(&w[name.len() + 1..], Part::Plain);
                i += end;
            } else {
                let step = if end == 0 { tail.chars().next().map_or(1, char::len_utf8) } else { end };
                push(&tail[..step], Part::Plain);
                i += step;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_requests_in_a_question_open() {
        let known = vec!["https://github.com/acme/ci-automation/pull/660".to_string(), "https://github.com/acme/ci-jobs/pull/276/files".to_string()];
        let s = question_spans("My ci-automation#660 (tests green), my ci-jobs#276, Lee's acme/lib#173 and other#9. See [the build](https://ci.example.com/7) or https://x.dev/a.", &known, None);
        let links: Vec<(&str, &str)> = s.iter().filter_map(|(t, u)| u.as_deref().map(|u| (t.as_str(), u))).collect();
        assert_eq!(links, [
            ("ci-automation#660", "https://github.com/acme/ci-automation/pull/660"),
            ("ci-jobs#276", "https://github.com/acme/ci-jobs/pull/276"),
            ("acme/lib#173", "https://github.com/acme/lib/pull/173"),
            ("the build", "https://ci.example.com/7"),
            ("https://x.dev/a", "https://x.dev/a"),
        ]);
        assert!(s.iter().any(|(t, u)| t.contains("other#9") && u.is_none()), "unknown and no owner: plain");
        assert_eq!(s.iter().map(|(t, _)| t.as_str()).collect::<String>(), "My ci-automation#660 (tests green), my ci-jobs#276, Lee's acme/lib#173 and other#9. See the build or https://x.dev/a.");
    }

    #[test]
    fn parts_of_a_message() {
        use Part::*;
        let p = |t: &str| message_parts(t).into_iter().collect::<Vec<_>>();
        let s = |x: &str, k| (x.to_string(), k);
        assert_eq!(p("/code-review https://github.com/acme-ops/tools/pull/8/changes"),
                   [s("/code-review", Command), s(" ", Plain), s("https://github.com/acme-ops/tools/pull/8/changes", Link)]);
        assert_eq!(p("look at @src/main.rs (see https://x.dev/a)."),
                   [s("look at ", Plain), s("@src/main.rs", Mention), s(" (see ", Plain), s("https://x.dev/a", Link), s(").", Plain)]);
        assert_eq!(p("/Users/me/file.png is a path"), [s("/Users/me/file.png is a path", Plain)]);
        assert_eq!(p("first line\n  /compact now"), [s("first line\n  ", Plain), s("/compact", Command), s(" now", Plain)]);
        assert_eq!(p("mail me@x.dev, not a mention; café ✓"), [s("mail me@x.dev, not a mention; café ✓", Plain)]);
        // A known command mid-line stands out; a path or "and/or" does not.
        let known = vec!["code-review".to_string()];
        let k = |t: &str| message_parts_with(t, &known);
        assert_eq!(k("make it ready and do /code-review."), [s("make it ready and do ", Plain), s("/code-review", Command), s(".", Plain)]);
        assert_eq!(k("copy to /tmp and/or /code-reviews"), [s("copy to /tmp and/or /code-reviews", Plain)]);
    }

    fn styled<'a>(text: &'a str, spans: &Spans, sty: Sty) -> Vec<&'a str> {
        text.split('\n').zip(spans).flat_map(|(l, s)| s.iter().filter(|(_, x)| *x == sty).map(move |(r, _)| &l[r.clone()])).collect()
    }

    #[test]
    fn renders_the_reply_shapes() {
        let md = "## Plan\n\nWe **must** check `plan.json` first.\n\n- one\n- two with [a link](https://x.y)\n  - nested\n\n1. first\n2. second\n\n```rust\nfn main() {}\n```\n\nDone.";
        let (text, spans, urls) = render(md);
        assert_eq!(urls, ["https://x.y"]);
        assert_eq!(
            text,
            "Plan\n\nWe must check plan.json first.\n\n• one\n• two with a link\n    ◦ nested\n\n1. first\n2. second\n\n  rust\n  fn main() {}\n\nDone."
        );
        assert_eq!(styled(&text, &spans, Sty::Heading), ["Plan"]);
        assert_eq!(styled(&text, &spans, Sty::Bold), ["must"]);
        assert_eq!(styled(&text, &spans, Sty::Code), ["plan.json", "  fn main() {}"]);
        assert_eq!(styled(&text, &spans, Sty::Link(0)), ["a link"]);
    }

    #[test]
    fn findings_as_a_list() {
        let md = "The PR is your own.\n\n```json\n[\n  {\"file\": \"tool/ccsw\", \"line\": 203, \"summary\": \"Worktree sessions are not compacted.\", \"failure_scenario\": \"`ccsw run -w feat` hits the limit.\", \"severity\": \"important\"},\n  {\"file\": \"tool/ccsw\", \"summary\": \"A decode error can crash it.\"}\n]\n```\n\nDone.";
        let out = findings(md);
        assert!(out.starts_with("The PR is your own.\n\n**2 findings**"), "{out}");
        assert!(out.contains("1. **important** · `tool/ccsw:203`\n\n   Worktree sessions are not compacted.\n\n   *When:* `ccsw run -w feat` hits the limit."), "{out}");
        assert!(out.contains("2. `tool/ccsw`\n\n   A decode error") && out.ends_with("Done."), "{out}");
        let (text, _, _) = render(md);
        assert!(!text.contains("\"summary\"") && text.contains("Worktree sessions"), "{text}");
        let code = "```json\n{\"a\": 1}\n```";
        assert_eq!(findings(code), code, "other JSON stays as it is");
    }

    /// A file's path that exists opens with a click, in code or not; a path
    /// that does not exist, or part of a URL, is left as it is.
    #[test]
    fn file_paths_are_links() {
        let md = "Exported to:\n\n`/Users/me/projects/design.pdf`\n\nAlso ~/notes/todo.md. Not /nope/gone.txt or https://x.io/a/b, nor a/b/c.";
        let (text, mut spans, mut urls) = render(md);
        // render() checked the real disk; check again with a fake one.
        for s in spans.iter_mut() {
            s.retain(|(_, st)| !matches!(st, Sty::CodeLink(_)) );
        }
        urls.retain(|u| u.starts_with("http"));
        let exists = |p: &str| p == "/Users/me/projects/design.pdf" || p == "~/notes/todo.md";
        link_paths(&text, &mut spans, &mut urls, exists);
        assert!(urls.contains(&"/Users/me/projects/design.pdf".to_string()) && urls.contains(&"~/notes/todo.md".to_string()), "{urls:?}");
        assert!(!urls.iter().any(|u| u.contains("nope") || u == "a/b/c"));
        assert_eq!(styled(&text, &spans, Sty::CodeLink(urls.iter().position(|u| u.ends_with("design.pdf")).unwrap() as u16)), ["/Users/me/projects/design.pdf"]);
    }

    #[test]
    fn tables_and_breaks() {
        let (text, _, _) = render("| a | b |\n|---|---|\n| 1 | 2 |");
        assert_eq!(text, "a │ b\n──┼──\n1 │ 2");
        // Columns line up; a long cell wraps inside its column; links stay links.
        let md = "| Repo | PR | Status |\n|---|---|---|\n| rma-core | [rma-core#429](https://x.io/429) | Approved by one reviewer; it needs a second approver or a code owner, and its base branch has moved since, so it needs a rebuild before merge. |\n| cas | cas#137 | Build #8 passed. |";
        let (text, spans, urls) = render(md);
        let lines: Vec<&str> = text.lines().collect();
        let bar = |l: &str| l.char_indices().filter(|(_, c)| *c == '│').map(|(i, _)| l[..i].chars().count()).collect::<Vec<_>>();
        assert!(lines.iter().all(|l| l.chars().count() <= TABLE_WIDTH), "{text}");
        let first = bar(lines[0]);
        assert!(lines.iter().filter(|l| !l.contains('┼')).all(|l| bar(l) == first), "columns line up:\n{text}");
        assert!(lines.iter().any(|l| l.starts_with('┈')), "a line between wrapped rows:\n{text}");
        assert!(lines.len() > 4, "the long status wraps:\n{text}");
        assert_eq!(urls, ["https://x.io/429"]);
        assert_eq!(styled(&text, &spans, Sty::CellLink(0)), ["rma-core#429"]);
        assert!(styled(&text, &spans, Sty::CellBold).contains(&"Repo"));
        // Every letter of a table line is in the fixed-width font.
        for (l, sp) in text.lines().zip(spans.iter()) {
            let covered: usize = sp.iter().map(|(r, _)| l[r.clone()].chars().count()).sum();
            assert_eq!(covered, l.chars().count(), "{l:?}");
        }
        let (text, _, _) = render("line one\nline two");
        assert_eq!(text, "line one line two");
    }

    /// Ticket keys link to their page on the chat's Jira site, but not in
    /// code or inside a link; "PROJ-5761 and 5774": both.
    #[test]
    fn ticket_keys_are_links() {
        let site = Some("https://acme.atlassian.net");
        let (text, spans, urls) = render_with("Close **PROJ-5761 and 5774**, not `PROJ-1` or [PROJ-2](https://x.example.com/PROJ-2).\n\n| Ticket |\n|---|\n| OPS-9 |", site);
        let links: Vec<&str> = spans.iter().zip(text.split('\n')).flat_map(|(s, l)| s.iter().filter(|(_, st)| matches!(st, Sty::Link(_) | Sty::CellLink(_))).map(move |(r, _)| &l[r.clone()])).collect();
        assert_eq!(links, ["PROJ-5761", "5774", "PROJ-2", "OPS-9"]);
        assert!(urls.contains(&"https://acme.atlassian.net/browse/PROJ-5774".to_string()) && !urls.iter().any(|u| u.ends_with("/PROJ-1")));
        assert_eq!(styled(&text, &spans, Sty::Bold), [" and "], "the bold around them stays");
        assert!(render_with("PROJ-5761", None).2.is_empty(), "no site: no links");
        let q = question_spans("Close PROJ-5761 and 5774?", &[], site);
        assert_eq!(q.iter().filter_map(|(t, u)| u.as_ref().map(|u| (t.as_str(), u.as_str()))).collect::<Vec<_>>(), [
            ("PROJ-5761", "https://acme.atlassian.net/browse/PROJ-5761"),
            ("5774", "https://acme.atlassian.net/browse/PROJ-5774"),
        ]);
        let p = pieces("See PROJ-1.", site);
        assert_eq!(p[1], ("PROJ-1".to_string(), Some(Sty::Link(0)), Some("https://acme.atlassian.net/browse/PROJ-1".to_string())));
    }

    #[test]
    fn bare_urls_are_links() {
        let (text, spans, urls) = render("It's here: https://github.com/acme/widgets/pull/583. And [x](https://a.b/c) too.");
        assert_eq!(urls, ["https://a.b/c", "https://github.com/acme/widgets/pull/583"]);
        assert_eq!(styled(&text, &spans, Sty::Link(1)), ["https://github.com/acme/widgets/pull/583"]);
        let mut r = Rich::new("see https://x.io/a now");
        r.content.move_to(text_editor::Cursor { position: text_editor::Position { line: 0, column: 8 }, selection: None });
        assert_eq!(r.link_at_cursor().as_deref(), Some("https://x.io/a"));
        r.content.move_to(text_editor::Cursor { position: text_editor::Position { line: 0, column: 1 }, selection: None });
        assert_eq!(r.link_at_cursor(), None);
    }
}

/// Shows the hand pointer over a link in a reply. The text editor always
/// asks for the text cursor; this wrapper asks for the hand instead while
/// `on` (the view sets it when the pointer is over a link, see
/// `Rich::link_under`), and passes everything else through.
pub struct Hand<'a, Message> {
    content: iced::Element<'a, Message>,
    on: bool,
}

impl<'a, Message> Hand<'a, Message> {
    pub fn new(content: impl Into<iced::Element<'a, Message>>, on: bool) -> Self {
        Hand { content: content.into(), on }
    }
}

mod hand_widget {
    use iced::advanced::widget::{Operation, Tree};
    use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
    use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

    use super::Hand;

    impl<Message> Widget<Message, Theme, Renderer> for Hand<'_, Message> {
        fn children(&self) -> Vec<Tree> {
            vec![Tree::new(&self.content)]
        }
        fn diff(&self, tree: &mut Tree) {
            tree.diff_children(std::slice::from_ref(&self.content));
        }
        fn size(&self) -> Size<Length> {
            self.content.as_widget().size()
        }
        fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
            self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
        }
        fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
            self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
        }
        fn update(
            &mut self,
            tree: &mut Tree,
            event: &Event,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            renderer: &Renderer,
            clipboard: &mut dyn Clipboard,
            shell: &mut Shell<'_, Message>,
            viewport: &Rectangle,
        ) {
            self.content.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
        }
        fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &Renderer) -> mouse::Interaction {
            if self.on && cursor.is_over(layout.bounds()) {
                return mouse::Interaction::Pointer;
            }
            self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
        }
        fn draw(
            &self,
            tree: &Tree,
            renderer: &mut Renderer,
            theme: &Theme,
            style: &renderer::Style,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            viewport: &Rectangle,
        ) {
            self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
        }
        fn overlay<'b>(
            &'b mut self,
            tree: &'b mut Tree,
            layout: Layout<'b>,
            renderer: &Renderer,
            viewport: &Rectangle,
            translation: Vector,
        ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
            self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
        }
    }

    impl<'a, Message: 'a> From<Hand<'a, Message>> for Element<'a, Message> {
        fn from(h: Hand<'a, Message>) -> Self {
            Element::new(h)
        }
    }
}

impl Rich {
    /// The link at a point of the reply (relative to its text), if any,
    /// leaving the cursor and selection as they were: the editor has no
    /// hit test of its own, so this clicks there and puts the cursor back.
    pub fn link_under(&mut self, at: iced::Point) -> Option<String> {
        let saved = self.content.cursor();
        self.content.perform(text_editor::Action::Click(at));
        let link = self.link_at_cursor();
        self.content.move_to(saved);
        link
    }
}
