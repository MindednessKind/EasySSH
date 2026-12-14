use anyhow::Result;
pub use crossterm::event::{
    self, Event, KeyCode as Key, KeyModifiers as Mods, MouseButton as Button,
    MouseEventKind as Mouse,
};
use crossterm::{
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
pub use ratatui::style::Styled;
pub use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Clear, Paragraph},
};
use std::{
    io::{self, Stdout},
    ops::{Deref, DerefMut},
    time::{Duration, Instant},
};
pub const DIM: Color = Color::DarkGray;
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub line: bool,
    pub bounce: bool,
}
thread_local! {
    static LOOK:std::cell::Cell<Appearance>=std::cell::Cell::default();
}
pub fn appearance() -> Appearance {
    LOOK.get()
}
pub fn apply_appearance(value: Appearance) {
    LOOK.set(value)
}
const SLIDE: Duration = Duration::from_millis(90);
const HALF_BLINK: Duration = Duration::from_millis(600);
const INPUT_HOLD: Duration = Duration::from_millis(1500);

struct Motion {
    origin: (f32, f32),
    target: Position,
    started: Instant,
}
impl Motion {
    fn new(target: Position, now: Instant) -> Self {
        Self {
            origin: (target.x as f32, target.y as f32),
            target,
            started: now,
        }
    }
    fn position(&self, now: Instant) -> (f32, f32) {
        let phase = (now.duration_since(self.started).as_secs_f32() / SLIDE.as_secs_f32()).min(1.);
        let ease = 1. - (1. - phase).powi(3);
        (
            self.origin.0 + (self.target.x as f32 - self.origin.0) * ease,
            self.origin.1 + (self.target.y as f32 - self.origin.1) * ease,
        )
    }
    fn update(&mut self, target: Position, now: Instant) {
        if self.target != target {
            self.origin = self.position(now);
            self.target = target;
            self.started = now;
        }
    }
}

#[derive(Default)]
pub struct Caret {
    motion: Option<Motion>,
    next: Option<Instant>,
    steady_until: Option<Instant>,
}
impl Caret {
    pub fn activity(&mut self) {
        self.steady_until = Some(Instant::now() + INPUT_HOLD);
    }

    fn blink(&self, now: Instant, started: Instant) -> (bool, Instant) {
        let first_hide = self.steady_until.unwrap_or(started + INPUT_HOLD);
        if now < first_hide {
            return (true, first_hide);
        }
        let elapsed = now - first_hide;
        let phase = elapsed.as_nanos() / HALF_BLINK.as_nanos();
        let remainder = (elapsed.as_nanos() % HALF_BLINK.as_nanos()) as u64;
        (
            phase % 2 == 1,
            now + HALF_BLINK - Duration::from_nanos(remainder),
        )
    }
    pub fn due(&self) -> bool {
        self.next.is_some_and(|deadline| Instant::now() >= deadline)
    }
    pub fn show(&mut self, frame: &mut Frame, target: Position) {
        let now = Instant::now();
        if !appearance().bounce {
            // The terminal's native cursor can blink independently of our timer.
            if let Some(until) = self.steady_until.filter(|&until| now < until) {
                self.next = Some(until);
                if let Some(cell) = frame.buffer_mut().cell_mut(target) {
                    cell.modifier.toggle(Modifier::REVERSED);
                }
                return;
            }
            *self = Self::default();
            frame.set_cursor_position(target);
            return;
        }
        let motion = self.motion.get_or_insert_with(|| Motion::new(target, now));
        if !frame.area().contains(motion.target) {
            *motion = Motion::new(target, now);
        }
        if motion.target != target {
            self.steady_until = Some(now + INPUT_HOLD);
        }
        motion.update(target, now);
        let (column, line) = motion.position(now);
        let moving_until = motion.started + SLIDE;
        let sliding = now < moving_until && motion.origin != (target.x as f32, target.y as f32);
        let started = motion.started;
        let (visible, blink) = self.blink(now, started);
        self.next = Some(if sliding {
            blink.min(now + Duration::from_millis(12)).min(moving_until)
        } else {
            blink
        });
        if visible {
            let position = Position::new(column.round() as u16, line.round() as u16);
            if line == target.y as f32 && column.fract() != 0. {
                let left = column.floor() as u16;
                let eighths = (column.fract() * 8.).round() as usize;
                if (1..8).contains(&eighths) {
                    let bars = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
                    for offset in 0..=1 {
                        let point = Position::new(left + offset, target.y);
                        if let Some(cell) = frame.buffer_mut().cell_mut(point) {
                            if cell.symbol() == " " {
                                cell.set_symbol(bars[eighths]);
                                if offset == 0 {
                                    cell.modifier.toggle(Modifier::REVERSED);
                                }
                            } else if point == position {
                                cell.modifier.toggle(Modifier::REVERSED);
                            }
                        }
                    }
                    return;
                }
            }
            if let Some(cell) = frame.buffer_mut().cell_mut(position) {
                cell.modifier.toggle(Modifier::REVERSED);
            }
        }
    }
    pub fn input_line(&mut self, frame: &mut Frame, area: Rect, value: &str, style: Style) {
        if area.is_empty() {
            return;
        }
        if !appearance().bounce {
            frame.render_widget(Paragraph::new(format!("{value}▏")).style(style), area);
            return;
        }
        if self
            .motion
            .as_ref()
            .is_some_and(|motion| motion.target.y != area.y)
        {
            *self = Self::default();
        }
        let width = Span::raw(value).width();
        let scroll = width.saturating_sub(area.width as usize - 1);
        frame.render_widget(
            Paragraph::new(value)
                .style(style)
                .scroll((0, scroll.min(u16::MAX as usize) as u16)),
            area,
        );
        self.show(
            frame,
            Position::new(area.x + (width - scroll) as u16, area.y),
        );
    }
    pub fn input_event(&mut self) -> Result<Option<Event>> {
        let event = self.wait_event()?;
        if matches!(event, Some(Event::Key(_) | Event::Paste(_))) {
            self.activity();
        }
        Ok(event)
    }
    fn wait_event(&mut self) -> Result<Option<Event>> {
        let Some(deadline) = self.next.take() else {
            self.motion = None;
            return read().map(Some);
        };
        loop {
            if !PENDING.with(|pending| pending.borrow().is_empty()) {
                return read().map(Some);
            }
            if !event::poll(deadline.saturating_duration_since(Instant::now()))? {
                return Ok(None);
            }
            let event = event::read()?;
            if !matches!(event,Event::Key(key) if key.kind==event::KeyEventKind::Release) {
                return Ok(Some(event));
            }
        }
    }
}
#[test]
fn cursor_slide_and_retarget() {
    let start = Instant::now();
    let mut motion = Motion::new(Position::new(0, 2), start);
    motion.update(Position::new(80, 10), start);
    let halfway = start + SLIDE / 2;
    assert_eq!(motion.position(start), (0., 2.));
    assert_eq!(motion.position(halfway), (70., 9.));
    assert_eq!(motion.position(start + SLIDE), (80., 10.));
    motion.update(Position::new(12, 3), halfway);
    assert_eq!(motion.position(halfway), (70., 9.));
    assert_eq!(motion.position(halfway + SLIDE), (12., 3.));
}
#[test]
fn typing_keeps_cursor_visible_in_both_modes() {
    let original = appearance();
    for bounce in [false, true] {
        apply_appearance(Appearance { bounce, ..original });
        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(4, 1)).unwrap();
        let mut caret = Caret::default();
        caret.steady_until = Some(Instant::now() - Duration::from_millis(100));
        let target = Position::new(1, 0);
        terminal.draw(|frame| caret.show(frame, target)).unwrap();
        caret.activity();
        terminal.draw(|frame| caret.show(frame, target)).unwrap();
        assert!(
            terminal.backend().buffer()[target]
                .modifier
                .contains(Modifier::REVERSED)
        );
        assert_eq!(caret.next, caret.steady_until);
    }
    apply_appearance(original);
}
#[test]
fn cursor_blink_cycle() {
    let start = Instant::now();
    let mut caret = Caret::default();
    for (millis, visible) in [
        (0, true),
        (1499, true),
        (1500, false),
        (2099, false),
        (2100, true),
        (2700, false),
    ] {
        assert_eq!(
            caret.blink(start + Duration::from_millis(millis), start).0,
            visible
        );
    }
    for millis in [1600, 2500, 3600, 4800] {
        let now = start + Duration::from_millis(millis);
        caret.steady_until = Some(now + INPUT_HOLD);
        assert_eq!(caret.blink(now, start), (true, now + INPUT_HOLD));
    }
}
pub fn settings(screen: &mut Screen, vault: &mut crate::vault::Vault) -> Result<()> {
    let mut value = appearance();
    let mut focus = 0;
    loop {
        let mut hits = vec![];
        screen.draw(|frame| {
            let area = popup(frame, 56, 10, "外观设置");
            for (index, (name, choice)) in [
                ("资源图表", if value.line { "折线图" } else { "柱状图" }),
                ("光标滑动与闪烁", if value.bounce { "开启" } else { "关闭" }),
            ]
            .iter()
            .enumerate()
            {
                let rect = row(area, 1 + index as u16 * 2);
                frame.render_widget(
                    Paragraph::new(format!("  {name}              ‹  {choice}  ›")).style(
                        if focus == index {
                            HOT
                        } else {
                            Style::default()
                        },
                    ),
                    rect,
                );
                hits.push((rect, index.to_string()));
            }
            frame.render_widget("  ↑↓ 选择 · ← → / Space 切换".fg(DIM), row(area, 5));
            hits.extend(buttons(
                frame,
                row(area, area.height.saturating_sub(1)),
                &[("B", "Bitwarden"), ("Enter", "保存"), ("Esc", "取消")],
            ));
        })?;
        let action = match read()? {
            Event::Key(key) => key_name(key),
            Event::Mouse(mouse) if mouse.kind == Mouse::Down(Button::Left) => {
                hit(&hits, mouse.column, mouse.row).unwrap_or_default()
            }
            _ => continue,
        };
        match action.as_str() {
            "Esc" | "q" => return Ok(()),
            "b" | "B" => crate::bitwarden::settings(screen)?,
            "Enter" | "Ctrl+S" => {
                vault.set_appearance(value)?;
                apply_appearance(value);
                return Ok(());
            }
            "Up" | "Down" | "j" | "k" | "Tab" => focus = 1 - focus,
            "Left" | "Right" | "Space" | "h" | "l" | "0" | "1" => {
                if let Ok(index) = action.parse::<usize>() {
                    focus = index
                }
                if focus == 0 {
                    value.line = !value.line
                } else {
                    value.bounce = !value.bounce
                }
            }
            _ => {}
        }
    }
}
pub fn clipboard(text: &str) -> Result<String> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    anyhow::ensure!(!text.is_empty(), "没有可复制的路径");
    let root = std::env::var("SystemRoot")?;
    let mut child = Command::new(std::path::Path::new(&root).join(r"System32\clip.exe"))
        .stdin(Stdio::piped())
        .spawn()?;
    let bytes = text
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("剪贴板不可用"))?
        .write_all(&bytes)?;
    anyhow::ensure!(child.wait()?.success(), "复制失败");
    Ok("已复制到剪贴板".into())
}
pub const ACCENT: Color = Color::Cyan;
pub const HOT: Style = Style::new()
    .bg(ACCENT)
    .fg(Color::Black)
    .add_modifier(Modifier::BOLD);
pub struct Screen(Terminal<CrosstermBackend<Stdout>>);
impl Screen {
    pub fn open() -> Result<Self> {
        let mut screen = Self(Terminal::new(CrosstermBackend::new(io::stdout()))?);
        enable_raw_mode()?;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            event::EnableMouseCapture,
            event::EnableBracketedPaste
        )?;
        screen.clear()?;
        Ok(screen)
    }
}
impl Deref for Screen {
    type Target = Terminal<CrosstermBackend<Stdout>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl DerefMut for Screen {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            event::DisableBracketedPaste,
            event::DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let _ = disable_raw_mode();
    }
}
thread_local! {static PENDING:std::cell::RefCell<std::collections::VecDeque<Event>>=const{std::cell::RefCell::new(std::collections::VecDeque::new())};}
pub fn replay(events: Vec<Event>) {
    PENDING.with(|queue| queue.borrow_mut().extend(events))
}
pub fn read() -> Result<Event> {
    loop {
        let event = match PENDING.with(|queue| queue.borrow_mut().pop_front()) {
            Some(event) => event,
            None => event::read()?,
        };
        if !matches!(event,Event::Key(key) if key.kind==event::KeyEventKind::Release) {
            return Ok(event);
        }
    }
}
pub fn row(area: Rect, index: u16) -> Rect {
    Rect::new(
        area.x,
        area.y + index,
        area.width,
        u16::from(index < area.height),
    )
}
pub fn card(frame: &mut Frame, area: Rect, title: &str, active: bool) -> Rect {
    let color = if active { ACCENT } else { DIM };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(color)
        .title(format!("  {title}  ").fg(color).bold());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}
pub fn banner(frame: &mut Frame, area: Rect, name: &str, detail: &str) {
    frame.render_widget(
        Line::from(vec![
            "  ◈  EasySSH  ".set_style(HOT),
            format!("   {name}   ").bold(),
            detail.to_string().fg(DIM),
        ]),
        area,
    )
}
pub fn popup(frame: &mut Frame, width: u16, height: u16, title: &str) -> Rect {
    let area = frame.area();
    let width = width.min(area.width);
    let height = height.min(area.height);
    let rect = Rect::new(
        (area.width - width) / 2,
        (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    card(frame, rect, title, true)
}
pub fn buttons(frame: &mut Frame, area: Rect, actions: &[(&str, &str)]) -> Vec<(Rect, String)> {
    let mut left = area.x;
    let mut hits = vec![];
    for &(key, label) in actions {
        let line = Line::from(vec![
            format!(" {key} ").set_style(HOT),
            format!(" {label}  ").bold(),
        ]);
        let rect = Rect::new(
            left,
            area.y,
            (line.width() as u16).min(area.right().saturating_sub(left)),
            1,
        );
        if rect.width < 2 {
            break;
        }
        frame.render_widget(line, rect);
        left = rect.right();
        hits.push((rect, key.to_string()));
    }
    hits
}
pub fn hit(hits: &[(Rect, String)], x: u16, y: u16) -> Option<String> {
    hits.iter()
        .find(|(rect, _)| rect.contains((x, y).into()))
        .map(|pair| pair.1.clone())
}
pub fn key_name(key: event::KeyEvent) -> String {
    if key.modifiers.contains(Mods::CONTROL)
        && let Key::Char(ch) = key.code
    {
        return format!(
            "Ctrl+{}{}",
            if key.modifiers.contains(Mods::ALT) {
                "Alt+"
            } else {
                ""
            },
            ch.to_ascii_uppercase()
        );
    }
    match key.code {
        Key::Char(' ') => "Space".into(),
        Key::Char(ch) => ch.to_string(),
        Key::F(num) => format!("F{num}"),
        other => format!("{other:?}"),
    }
}
#[derive(Default)]
pub struct Click(Option<(Instant, usize, usize)>);
impl Click {
    pub fn twice(&mut self, side: usize, index: usize) -> bool {
        if self.0.take().is_some_and(|(time, panel, row)| {
            time.elapsed() < Duration::from_millis(450) && side == panel && row == index
        }) {
            true
        } else {
            self.0 = Some((Instant::now(), side, index));
            false
        }
    }
}
pub fn edit(value: &mut String, event: &Event) {
    match event {
        Event::Key(key) => match key.code {
            Key::Char('u') if key.modifiers.contains(Mods::CONTROL) => value.clear(),
            Key::Char(ch) if !ch.is_control() => value.push(ch),
            Key::Backspace => {
                value.pop();
            }
            _ => {}
        },
        Event::Paste(text) => value.push_str(&crate::clean(text)),
        _ => {}
    }
}
