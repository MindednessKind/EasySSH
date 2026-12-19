use super::{ui::*, *};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub struct Loading {
    pub screen: Option<Arc<Mutex<Screen>>>,
    name: String,
    target: String,
    start: Instant,
}

impl Loading {
    pub fn new(screen: Screen, host: &Host) -> Self {
        Self {
            screen: Some(Arc::new(Mutex::new(screen))),
            name: clean(&host.name),
            target: clean(&host.target()),
            start: Instant::now(),
        }
    }

    pub fn unattended() -> Self {
        Self {
            screen: None,
            name: String::new(),
            target: String::new(),
            start: Instant::now(),
        }
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.screen
            .is_none()
            .then(|| self.start + Duration::from_secs(90))
    }
    pub fn lock_screen(&self) -> Result<std::sync::MutexGuard<'_, Screen>> {
        Ok(self
            .screen
            .as_ref()
            .context("需要交互验证")?
            .lock()
            .unwrap())
    }
    pub fn finish(self) -> Result<Screen> {
        Arc::try_unwrap(self.screen.context("需要交互窗口")?)
            .map_err(|_| anyhow::anyhow!("连接窗口仍在使用"))?
            .into_inner()
            .map_err(|_| anyhow::anyhow!("连接窗口不可用"))
    }
    pub fn stage(&self, stage: &str) -> Result<()> {
        let elapsed = self.start.elapsed();
        let Some(screen) = &self.screen else {
            if env::var("EASYSSH_CLI_PROGRESS").as_deref() == Ok("1") {
                eprintln!("{}", serde_json::json!({"stage":stage}));
            }
            return Ok(());
        };
        let Ok(mut screen) = screen.try_lock() else {
            return Ok(());
        };
        screen.draw(|frame| {
            let area = popup(frame, 68, 10, &format!("{APP_NAME}   正在连接"));
            frame.render_widget(
                Paragraph::new(self.name.as_str()).centered().bold(),
                row(area, 1),
            );
            frame.render_widget(
                Paragraph::new(self.target.as_str()).centered().fg(DIM),
                row(area, 2),
            );
            let width = area.width.saturating_sub(8) as usize;
            if width > 0 {
                let step = (elapsed.as_millis() / 65) as usize % (2 * width);
                let at = step.min(2 * width - step);
                let line = Line::from(vec![
                    "─".repeat(at).fg(DIM),
                    "━━".fg(ACCENT),
                    "─".repeat(width - at).fg(DIM),
                ])
                .centered();
                frame.render_widget(line, row(area, 4));
            }
            frame.render_widget(
                Paragraph::new(format!("{stage}   {} s", elapsed.as_secs()))
                    .centered()
                    .fg(ACCENT),
                row(area, 6),
            );
        })?;
        Ok(())
    }

    pub async fn during<T>(&self, label: &str, task: impl Future<Output = Result<T>>) -> Result<T> {
        self.stage(label)?;
        if self.screen.is_none() {
            return task.await;
        }
        tokio::pin!(task);
        loop {
            tokio::select! {
                result=&mut task=>return result,
                _=tokio::time::sleep(Duration::from_millis(80))=>self.stage(label)?,
            }
        }
    }

    pub fn prompt(&self, label: &str) -> Result<String> {
        prompt(&mut *self.lock_screen()?, &self.target, label, true)
    }

    pub fn confirm(&self, label: &str) -> Result<()> {
        confirm(&mut *self.lock_screen()?, &self.target, label)
    }
}

pub fn confirm(screen: &mut Screen, target: &str, label: &str) -> Result<()> {
    ensure!(
        prompt(screen, target, label, false)?.eq_ignore_ascii_case("y"),
        "已取消连接"
    );
    Ok(())
}

fn prompt(screen: &mut Screen, target: &str, label: &str, secret: bool) -> Result<String> {
    let mut value = Zeroizing::new(String::new());
    let mut input = Input::default();
    loop {
        let mut hits = vec![];
        screen.draw(|frame| {
            let area = popup(
                frame,
                82,
                12,
                if secret {
                    "身份验证"
                } else {
                    "连接确认"
                },
            );
            frame.render_widget(clean(target).fg(ACCENT).bold(), row(area, 0));
            let mut detail = row(area, 2);
            detail.height = area.height.saturating_sub(6).min(4);
            frame.render_widget(
                Paragraph::new(clean(label)).wrap(ratatui::widgets::Wrap { trim: false }),
                detail,
            );
            if !secret {
                frame.render_widget("核对后输入 y 并按 Enter，默认取消".yellow(), row(area, 6));
            }
            let text = if secret {
                masked(&value)
            } else {
                value.to_string()
            };
            input.input_line(frame, row(area, 7), &text);
            hits = buttons(frame, row(area, 9), &[("Enter", "确认"), ("Esc", "取消")]);
        })?;
        let Some(event) = input.input_event()? else {
            continue;
        };
        let action = match event {
            Event::Key(k) => key_name(k),
            Event::Mouse(m) if m.kind == Mouse::Down(Button::Left) => {
                hit(&hits, m.column, m.row).unwrap_or_default()
            }
            _ => String::new(),
        };
        match action.as_str() {
            "Esc" | "Ctrl+C" => bail!("已取消连接"),
            "Enter" => {
                ensure!(!value.is_empty(), "已取消连接");
                return Ok(std::mem::take(&mut value));
            }
            _ => input.edit(&mut value, &event),
        }
    }
}
