//! A session's screen: alacritty's terminal state, fed with what the
//! program writes, read back as text (capture) or as the bytes that draw it
//! again (for a new viewer, or a new host).

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor, Rgb};

/// Scrollback kept per session, in lines.
const HISTORY: usize = 5000;

/// What the terminal answers the program (cursor position, colors, …):
/// the host is the terminal, so it answers, not its viewers.
#[derive(Clone)]
struct Replies {
    out: Arc<Mutex<Vec<u8>>>,
    size: Arc<Mutex<(u16, u16)>>,
}

impl EventListener for Replies {
    fn send_event(&self, e: Event) {
        let s = match e {
            Event::PtyWrite(s) => s,
            // A dark terminal: 257 is the background, 256 the foreground.
            Event::ColorRequest(i, f) => f(match i {
                257 => Rgb { r: 0x16, g: 0x16, b: 0x16 },
                _ => Rgb { r: 0xd8, g: 0xd8, b: 0xd8 },
            }),
            Event::TextAreaSizeRequest(f) => {
                let (cols, rows) = *self.size.lock().unwrap();
                f(WindowSize { num_lines: rows, num_cols: cols, cell_width: 8, cell_height: 16 })
            }
            _ => return,
        };
        self.out.lock().unwrap().extend_from_slice(s.as_bytes());
    }
}

pub struct Screen {
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Screen {
        let replies = Replies { out: Default::default(), size: Arc::new(Mutex::new((cols, rows))) };
        let config = Config { scrolling_history: HISTORY, ..Config::default() };
        let term = Term::new(config, &TermSize::new(cols.max(2) as usize, rows.max(2) as usize), replies.clone());
        Screen { term, parser: Processor::new(), replies }
    }

    /// Takes the program's output; returns what the terminal answers it.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.parser.advance(&mut self.term, bytes);
        self.tick();
        std::mem::take(&mut *self.replies.out.lock().unwrap())
    }

    /// Ends a synchronized update the program left open past its timeout.
    pub fn tick(&mut self) {
        if self.parser.sync_timeout().sync_timeout().is_some_and(|t| t <= std::time::Instant::now()) {
            self.parser.stop_sync(&mut self.term);
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        *self.replies.size.lock().unwrap() = (cols, rows);
        self.term.resize(TermSize::new(cols.max(2) as usize, rows.max(2) as usize));
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// The visible screen and up to `lines` of scrollback, as text: wrapped
    /// lines joined, trailing blanks dropped (as `tmux capture-pane -p -J`).
    pub fn text(&self, lines: usize) -> String {
        let g = self.term.grid();
        let top = -(lines.min(g.history_size()) as i32);
        let mut out = String::new();
        for l in top..g.screen_lines() as i32 {
            let row = &g[Line(l)];
            let mut s = String::new();
            for c in 0..g.columns() {
                let cell = &row[Column(c)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                s.push(cell.c);
                s.extend(cell.zerowidth().into_iter().flatten());
            }
            if row[Column(g.columns() - 1)].flags.contains(Flags::WRAPLINE) {
                out.push_str(&s);
            } else {
                out.push_str(s.trim_end_matches(' '));
                out.push('\n');
            }
        }
        out
    }

    /// Bytes that draw this screen on an empty terminal of its size: up to
    /// `history` lines of scrollback (they scroll off into the viewer's
    /// own), the screen with its colors, the cursor and the modes the
    /// program set.
    pub fn redraw(&self, history: usize) -> Vec<u8> {
        let g = self.term.grid();
        let mode = self.mode();
        let mut o = String::from("\x1b[0m");
        if mode.contains(TermMode::ALT_SCREEN) {
            o.push_str("\x1b[?1049h");
        }
        o.push_str("\x1b[H\x1b[2J");
        let top = -(history.min(g.history_size()) as i32);
        let last = g.screen_lines() as i32 - 1;
        let mut pen = String::new();
        for l in top..=last {
            let row = &g[Line(l)];
            let wrapped = row[Column(g.columns() - 1)].flags.contains(Flags::WRAPLINE);
            // Up to its last cell that shows something (all of a wrapped one).
            let end = if wrapped { g.columns() } else { (0..g.columns()).rev().find(|&c| !blank(&row[Column(c)])).map_or(0, |c| c + 1) };
            for c in 0..end {
                let cell = &row[Column(c)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                let p = sgr(cell);
                if p != pen {
                    o.push_str(&p);
                    pen = p;
                }
                o.push(cell.c);
                o.extend(cell.zerowidth().into_iter().flatten());
            }
            if l != last && !wrapped {
                if !pen.is_empty() && pen != "\x1b[0m" {
                    o.push_str("\x1b[0m");
                    pen = "\x1b[0m".into();
                }
                o.push_str("\r\n");
            }
        }
        let cur = g.cursor.point;
        o.push_str(&format!("\x1b[0m\x1b[{};{}H", cur.line.0 + 1, cur.column.0 + 1));
        for (flag, on) in [
            (TermMode::APP_CURSOR, "\x1b[?1h"),
            (TermMode::APP_KEYPAD, "\x1b="),
            (TermMode::BRACKETED_PASTE, "\x1b[?2004h"),
            (TermMode::MOUSE_REPORT_CLICK, "\x1b[?1000h"),
            (TermMode::MOUSE_DRAG, "\x1b[?1002h"),
            (TermMode::MOUSE_MOTION, "\x1b[?1003h"),
            (TermMode::SGR_MOUSE, "\x1b[?1006h"),
            (TermMode::FOCUS_IN_OUT, "\x1b[?1004h"),
        ] {
            if mode.contains(flag) {
                o.push_str(on);
            }
        }
        if !mode.contains(TermMode::SHOW_CURSOR) {
            o.push_str("\x1b[?25l");
        }
        o.into_bytes()
    }
}

/// A cell that shows nothing: a space in the default colors.
fn blank(c: &Cell) -> bool {
    c.c == ' ' && c.bg == Color::Named(NamedColor::Background) && !c.flags.intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
}

/// The SGR sequence that sets a cell's colors and attributes.
fn sgr(c: &Cell) -> String {
    let mut s = String::from("\x1b[0");
    for (f, n) in [(Flags::BOLD, "1"), (Flags::DIM, "2"), (Flags::ITALIC, "3"), (Flags::UNDERLINE, "4"), (Flags::INVERSE, "7"), (Flags::HIDDEN, "8"), (Flags::STRIKEOUT, "9")] {
        if c.flags.contains(f) {
            s.push(';');
            s.push_str(n);
        }
    }
    color(&mut s, c.fg, 30, 90, 38);
    color(&mut s, c.bg, 40, 100, 48);
    s.push('m');
    s
}

fn color(s: &mut String, c: Color, base: u8, bright: u8, ext: u8) {
    match c {
        Color::Named(n) => {
            let i = n as usize;
            // The dim colors follow the bright ones in alacritty's list.
            let i = if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) { i - NamedColor::DimBlack as usize } else { i };
            if i < 8 {
                s.push_str(&format!(";{}", base as usize + i));
            } else if i < 16 {
                s.push_str(&format!(";{}", bright as usize + i - 8));
            }
        }
        Color::Indexed(i) => s.push_str(&format!(";{ext};5;{i}")),
        Color::Spec(Rgb { r, g, b }) => s.push_str(&format!(";{ext};2;{r};{g};{b}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_joins_wrapped_lines_and_keeps_scrollback() {
        let mut s = Screen::new(10, 3);
        s.feed(b"one\r\ntwo\r\nthree\r\nfour\r\n0123456789abc");
        assert_eq!(s.text(0).trim_end(), "four\n0123456789abc", "the screen, its wrapped line joined");
        assert_eq!(s.text(100).trim_end(), "one\ntwo\nthree\nfour\n0123456789abc", "with the scrollback");
    }

    #[test]
    fn a_redraw_draws_the_same_screen() {
        let mut a = Screen::new(20, 4);
        a.feed("\x1b[31mred\x1b[0m plain\r\n\x1b[1;44m blue \x1b[0m\r\nwide 漢字\x1b[?2004h\x1b[?25l\x1b[2;3H".as_bytes());
        let mut b = Screen::new(20, 4);
        b.feed(&a.redraw(100));
        assert_eq!(a.text(0), b.text(0));
        assert!(b.mode().contains(TermMode::BRACKETED_PASTE) && !b.mode().contains(TermMode::SHOW_CURSOR));
        assert_eq!(b.term.grid().cursor.point, a.term.grid().cursor.point);
        assert_eq!(sgr(&b.term.grid()[Line(0)][Column(0)]), "\x1b[0;31m", "colors kept");
    }

    #[test]
    fn the_terminal_answers_a_cursor_query() {
        let mut s = Screen::new(20, 4);
        assert_eq!(s.feed(b"ab\x1b[6n"), b"\x1b[1;3R");
    }
}
