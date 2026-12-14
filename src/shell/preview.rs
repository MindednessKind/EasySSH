use super::*;
use std::{collections::VecDeque, time::Instant};

// Only the server feeds vt100. This overlay lives for one simple command line.
#[derive(Default)]
pub(super) struct Preview(Option<Line>);

struct Line {
    row: u16,
    start: u16,
    text: String,
    expected: VecDeque<u8>,
    confirmed: bool,
    submitted: bool,
    last_progress: Instant,
}

fn eligible(view: &vt100::Screen) -> bool {
    !view.alternate_screen() && !view.hide_cursor() && view.scrollback() == 0
}

impl Line {
    fn begin(view: &vt100::Screen) -> Option<Self> {
        let (row, start) = view.cursor_position();
        let prompt = view.rows(0, start).nth(row as usize)?;
        if !prompt.trim_end().ends_with(['$', '#', '%', '❯'])
            || (start..view.size().1).any(|x| view.cell(row, x).is_some_and(|c| c.has_contents()))
        {
            return None;
        }
        Some(Self {
            row,
            start,
            text: String::new(),
            expected: VecDeque::new(),
            confirmed: false,
            submitted: false,
            last_progress: Instant::now(),
        })
    }

    fn end(&self) -> u16 {
        self.start + self.text.len() as u16
    }

    fn visible(&self) -> bool {
        self.confirmed && !self.expected.is_empty()
    }
}

impl Preview {
    pub(super) fn reset(&mut self) {
        self.0 = None;
    }

    pub(super) fn expire(&mut self) -> bool {
        if self.0.as_ref().is_some_and(|l| {
            !l.expected.is_empty() && l.last_progress.elapsed() >= Duration::from_millis(1200)
        }) {
            self.reset();
            return true;
        }
        false
    }

    pub(super) fn input(&mut self, view: &vt100::Screen, data: &[u8], typing: bool) -> bool {
        if !typing || !eligible(view) || self.0.as_ref().is_some_and(|l| l.submitted) {
            return self.0.take().is_some();
        }
        if self.0.is_none() && matches!(data, [32..=126]) {
            self.0 = Line::begin(view);
        }
        let Some(line) = &mut self.0 else {
            return false;
        };
        if line.expected.is_empty() {
            line.last_progress = Instant::now();
        }
        match data {
            [byte @ 32..=126] if line.end().saturating_add(1) < view.size().1 => {
                line.text.push(*byte as char);
                line.expected.push_back(*byte);
            }
            [127] if line.text.pop().is_some() => line.expected.extend(b"\x08 \x08"),
            [13] if line.visible() => line.submitted = true,
            _ => return self.0.take().is_some(),
        }
        line.visible()
    }

    pub(super) fn receive(&mut self, bytes: &[u8], view: &vt100::Screen) {
        let Some(line) = &mut self.0 else { return };
        if bytes.is_empty() {
            return;
        }
        if !eligible(view)
            || bytes.iter().any(|&b| line.expected.pop_front() != Some(b))
            || view.cursor_position().0 != line.row
            || (line.expected.is_empty()
                && (line.submitted || view.cursor_position().1 != line.end()))
        {
            self.reset();
            return;
        }
        line.confirmed = true;
        line.last_progress = Instant::now();
    }

    pub(super) fn paint(&self, frame: &mut Frame, view: &vt100::Screen) -> (u16, u16) {
        let (row, col) = view.cursor_position();
        if let Some(line) = &self.0
            && line.visible()
            && eligible(view)
            && row == line.row
            && row + 2 < frame.area().height
            && line.end().max(col) < frame.area().width
        {
            let buffer = frame.buffer_mut();
            buffer.set_string(line.start, row + 2, &line.text, Style::default());
            for x in line.end()..col {
                buffer[(x, row + 2)].reset();
            }
            return (row, line.end());
        }
        (row, col)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn feed(parser: &mut vt100::Parser, preview: &mut Preview, bytes: &[u8]) {
        parser.process(bytes);
        preview.receive(bytes, parser.screen());
    }

    fn render(parser: &vt100::Parser, preview: &Preview, expected: &str) {
        let mut terminal = Terminal::new(TestBackend::new(20, 3)).unwrap();
        terminal
            .draw(|frame| {
                frame
                    .buffer_mut()
                    .set_string(0, 2, parser.screen().contents(), Style::default());
                assert_eq!(
                    preview.paint(frame, parser.screen()),
                    (0, expected.len() as u16)
                );
            })
            .unwrap();
        terminal.backend().assert_buffer(&Buffer::with_lines([
            " ".repeat(20),
            " ".repeat(20),
            format!("{expected:20}"),
        ]));
    }

    #[test]
    fn split_echo_and_backspace() {
        let mut p = vt100::Parser::new(1, 20, 0);
        let mut v = Preview::default();
        p.process(b"$ ");
        for b in b"cat" {
            v.input(p.screen(), &[*b], true);
        }
        render(&p, &v, "$ ");
        feed(&mut p, &mut v, b"c");
        render(&p, &v, "$ cat");
        assert_eq!(p.screen().contents(), "$ c");
        feed(&mut p, &mut v, b"at");
        render(&p, &v, "$ cat");
        v.input(p.screen(), &[127], true);
        render(&p, &v, "$ ca");
        feed(&mut p, &mut v, b"\x08 ");
        render(&p, &v, "$ ca");
        feed(&mut p, &mut v, b"\x08");
        render(&p, &v, "$ ca");
    }

    #[test]
    fn abandon_on_mismatch_timeout_or_paste() {
        for case in 0..3 {
            let mut p = vt100::Parser::new(1, 20, 0);
            let mut v = Preview::default();
            p.process(b"# ");
            v.input(p.screen(), b"l", true);
            feed(&mut p, &mut v, b"l");
            assert!(v.input(p.screen(), b"s", true));
            match case {
                0 => feed(&mut p, &mut v, b"X"),
                1 => {
                    v.0.as_mut().unwrap().last_progress -= Duration::from_secs(2);
                    assert!(v.expire());
                }
                _ => {
                    v.input(p.screen(), b"paste", false);
                }
            }
            assert!(v.0.is_none());
        }
    }

    #[test]
    fn skip_non_shell_and_wrapping_input() {
        for prompt in [
            "Password: ",
            "\x1b[?1049h$ ",
            "\x1b[?25l$ ",
            "12345678901234567$ ",
        ] {
            let mut p = vt100::Parser::new(1, 20, 0);
            p.process(prompt.as_bytes());
            let mut v = Preview::default();
            v.input(p.screen(), b"x", true);
            assert!(v.0.is_none());
        }
    }
}
