use super::{ui::*, *};
use unicode_segmentation::UnicodeSegmentation;

pub const LIMIT: usize = 1024 * 1024;

fn width(ch: &str) -> usize {
    if ch == "\t" {
        4
    } else if ch.starts_with(char::is_control) {
        1
    } else {
        Span::raw(ch).width()
    }
}
fn locate(line: &str, column: usize) -> usize {
    let mut used = 0;
    for (offset, ch) in line.grapheme_indices(true) {
        used += width(ch);
        if used > column {
            return offset;
        }
    }
    line.len()
}
fn previous(text: &str, pos: usize) -> usize {
    text[..pos]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i)
}
fn next(text: &str, pos: usize) -> usize {
    pos + text[pos..].graphemes(true).next().map_or(0, str::len)
}
fn display(line: &str, scroll: usize, columns: usize) -> String {
    let mut result = String::new();
    let mut used = 0;
    for ch in line.graphemes(true) {
        let size = width(ch);
        used += size;
        if used <= scroll {
            continue;
        }
        if used > scroll + columns {
            break;
        }
        if used - size < scroll {
            result.push_str(&" ".repeat(used - scroll))
        } else if ch == "\t" {
            result.push_str("    ")
        } else if ch.starts_with(char::is_control) {
            result.push('·')
        } else {
            result.push_str(ch)
        }
    }
    result
}
pub async fn run(
    screen: &mut Screen,
    path: &str,
    original: &str,
    mut save: impl AsyncFnMut(&str) -> Result<String>,
) -> Result<Option<String>> {
    let bom = if original.starts_with('\u{feff}') {
        3
    } else {
        0
    };
    let newline = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut text = original[bom..].to_owned();
    let mut pos = 0usize;
    let mut top = 0usize;
    let mut scroll = 0usize;
    let mut note = String::new();
    let mut caret = Caret::default();
    loop {
        let dirty = text != original[bom..];
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(index, _)| index + 1));
        let current = starts.partition_point(|start| *start <= pos) - 1;
        let line_at = |index: usize| {
            let line =
                &text[starts[index]..starts.get(index + 1).map_or(text.len(), |end| end - 1)];
            line.strip_suffix('\r').unwrap_or(line)
        };
        let column = text[starts[current]..pos]
            .graphemes(true)
            .map(width)
            .sum::<usize>();
        let mut hits = vec![];
        let mut body = Rect::default();
        screen.draw(|frame| {
            let [head, area, status, foot] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(frame.area());
            banner(
                frame,
                head,
                if dirty {
                    "编辑 · 未保存"
                } else {
                    "编辑"
                },
                &clean(path),
            );
            body = card(frame, area, "UTF-8", true);
            let count = body.height as usize;
            let columns = body.width.saturating_sub(7) as usize;
            top = top.min(current).max((current + 1).saturating_sub(count));
            scroll = scroll.min(column).max((column + 1).saturating_sub(columns));
            for index in top..(top + count).min(starts.len()) {
                let rect = row(body, (index - top) as u16);
                let [numbers, content] =
                    Layout::horizontal([Constraint::Length(7), Constraint::Min(0)]).areas(rect);
                frame.render_widget(
                    format!("{:>6} ", index + 1).fg(if index == current { ACCENT } else { DIM }),
                    numbers,
                );
                frame.render_widget(
                    Paragraph::new(display(line_at(index), scroll, columns)),
                    content,
                );
                if index == current && columns > 0 {
                    caret.show(
                        frame,
                        Position::new(content.x + (column - scroll) as u16, content.y),
                    )
                }
            }
            frame.render_widget(
                format!(
                    "  行 {} / {}   列 {}   {}",
                    current + 1,
                    starts.len(),
                    column + 1,
                    note
                )
                .yellow(),
                status,
            );
            hits = buttons(
                frame,
                foot,
                &[
                    ("Ctrl+S", "保存并返回"),
                    ("F6", "另存到本地"),
                    ("Esc", "退出"),
                ],
            );
        })?;
        let Some(event) = caret.input_event()? else {
            continue;
        };
        let mut insert = String::new();
        let action = match event {
            Event::Key(key) => match key.code {
                Key::Char(ch)
                    if !key.modifiers.intersects(Mods::CONTROL | Mods::ALT) && !ch.is_control() =>
                {
                    insert.push(ch);
                    String::new()
                }
                _ => key_name(key),
            },
            Event::Paste(value) => {
                insert = value
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .replace('\n', newline);
                String::new()
            }
            Event::Mouse(mouse) => match mouse.kind {
                Mouse::ScrollUp => "Up".into(),
                Mouse::ScrollDown => "Down".into(),
                Mouse::Down(Button::Left) if body.contains((mouse.column, mouse.row).into()) => {
                    let index = (top + (mouse.row - body.y) as usize).min(starts.len() - 1);
                    pos = starts[index]
                        + locate(
                            line_at(index),
                            scroll + (mouse.column - body.x).saturating_sub(7) as usize,
                        );
                    continue;
                }
                Mouse::Down(Button::Left) => {
                    hit(&hits, mouse.column, mouse.row).unwrap_or_default()
                }
                _ => continue,
            },
            _ => continue,
        };
        note.clear();
        match action.as_str() {
            "Esc" | "Ctrl+C" => {
                if !dirty
                    || files::dialog(screen, "放弃编辑", "丢弃未保存的改动？", None)?.is_some()
                {
                    return Ok(None);
                }
            }
            "Ctrl+S" | "F6" => {
                let content = format!("{}{text}", &original[..bom]);
                let result = if action == "F6" {
                    let Some(dest) = files::dialog(
                        screen,
                        "另存到本地",
                        "输入本地新文件完整路径，不覆盖已有文件",
                        Some(String::new()),
                    )?
                    else {
                        continue;
                    };
                    fs::File::create_new(&dest)
                        .and_then(|mut file| file.write_all(content.as_bytes()))
                        .map(|_| format!("已另存到 {dest}"))
                        .map_err(anyhow::Error::from)
                } else if dirty {
                    save(&content).await
                } else {
                    return Ok(None);
                };
                match result {
                    Ok(message) => return Ok(Some(message)),
                    Err(error) => note = format!("保存失败 · {error}"),
                }
            }
            "Left" => pos = previous(&text, pos),
            "Right" => pos = next(&text, pos),
            "Home" => pos = starts[current],
            "End" => pos = starts[current] + line_at(current).len(),
            "Up" | "Down" | "PageUp" | "PageDown" => {
                let step = if action.starts_with("Page") {
                    body.height.max(1) as usize
                } else {
                    1
                };
                let index = if action.ends_with("Up") {
                    current.saturating_sub(step)
                } else {
                    (current + step).min(starts.len() - 1)
                };
                pos = starts[index] + locate(line_at(index), column);
            }
            "Backspace" => {
                let start = previous(&text, pos);
                text.drain(start..pos);
                pos = start;
            }
            "Delete" => {
                text.drain(pos..next(&text, pos));
            }
            "Enter" => insert = newline.into(),
            "Tab" => insert = "\t".into(),
            _ => {}
        }
        if !insert.is_empty() {
            if text.len() + insert.len() + bom > LIMIT || insert.contains('\0') {
                note = "仅支持 1 MiB 以内的 UTF-8 文本".into();
                continue;
            }
            text.insert_str(pos, &insert);
            pos += insert.len();
        }
    }
}

#[test]
fn cursor_positions() {
    let text = "中\r\nA";
    assert_eq!(next(text, 3), 5);
    assert_eq!(previous(text, 5), 3);
    assert_eq!(locate(text, 2), 3);
    assert_eq!(display("中文", 1, 3), " 文");
    let mixed = "e\u{301}👩‍💻中";
    let emoji = "e\u{301}".len();
    let chinese = mixed.len() - 3;
    assert_eq!(next(mixed, emoji), chinese);
    assert_eq!(previous(mixed, chinese), emoji);
    assert_eq!(locate(mixed, 2), emoji);
    assert_eq!(display(mixed, 1, 2), "👩‍💻");
}
