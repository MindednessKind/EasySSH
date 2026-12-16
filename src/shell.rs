use super::{network::Session, ui::*, *};
use russh::{Channel, ChannelMsg, client::Msg};
use std::time::Duration;
mod preview;
use preview::Preview;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

fn color(value: vt100::Color) -> Color {
    match value {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(index) => Color::Indexed(index),
        vt100::Color::Rgb(red, green, blue) => Color::Rgb(red, green, blue),
    }
}
fn draw(
    screen: &mut Screen,
    host: &Host,
    peer: &str,
    parser: &vt100::Parser,
    note: &str,
    caret: &mut Caret,
    preview: &Preview,
) -> Result<()> {
    let view = parser.screen();
    screen.draw(|frame| {
        let area = frame.area();
        frame.render_widget(Block::new().bg(PANEL), row(area, 0));
        frame.render_widget(
            Line::from(vec![
                "  ● 已连接  ".fg(ACCENT).bold(),
                format!(" {} ", host.protocol).set_style(HOT),
                format!("  {}  ", clean(&host.name)).white().bold(),
                format!("{}:{}", peer, host.port).fg(DIM),
            ]),
            row(area, 0),
        );
        let hint = if !note.is_empty() {
            note
        } else if host.protocol == "SSH" {
            "  F4 文件管理    F10 运维    拖入上传    Ctrl+] 断开    滚轮查看历史"
        } else {
            "  Telnet 明文会话    Ctrl+] 断开"
        };
        frame.render_widget(
            Paragraph::new(hint).fg(if note.is_empty() { DIM } else { Color::Yellow }),
            row(area, 1),
        );
        for line in 0..area.height.saturating_sub(2) {
            for column in 0..area.width {
                if let Some(cell) = view.cell(line, column) {
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    let mut style = Style::new()
                        .fg(color(cell.fgcolor()))
                        .bg(color(cell.bgcolor()));
                    if cell.bold() {
                        style = style.bold()
                    }
                    if cell.inverse() {
                        style = style.reversed()
                    }
                    if cell.italic() {
                        style = style.italic()
                    }
                    if cell.underline() {
                        style = style.underlined()
                    }
                    let target = &mut frame.buffer_mut()[(column, line + 2)];
                    if cell.has_contents() {
                        target.set_symbol(&cell.contents());
                    }
                    target.set_style(style);
                }
            }
        }
        let (line, column) = preview.paint(frame, view);
        if !view.hide_cursor()
            && view.scrollback() == 0
            && line + 2 < area.height
            && column < area.width
        {
            caret.show(frame, Position::new(column, line + 2))
        } else {
            *caret = Caret::default();
        }
    })?;
    Ok(())
}
fn encode(event: Event, application: bool) -> Vec<u8> {
    match event {
        Event::Paste(text) => text.into_bytes(),
        Event::Key(key) => {
            let mut data = match key.code {
                Key::Char(ch) if key.modifiers.contains(Mods::CONTROL) && ch.is_ascii() => {
                    vec![ch as u8 & 31]
                }
                Key::Char(ch) => ch.to_string().into_bytes(),
                Key::Enter => vec![13],
                Key::Tab => vec![9],
                Key::Backspace if key.modifiers.contains(Mods::CONTROL) => vec![23],
                Key::Backspace => vec![127],
                Key::Left | Key::Right if key.modifiers.contains(Mods::CONTROL) => {
                    if key.code == Key::Left {
                        b"\x1b[1;5D".to_vec()
                    } else {
                        b"\x1b[1;5C".to_vec()
                    }
                }
                Key::Esc => vec![27],
                Key::F(index) if (1..=4).contains(&index) => vec![27, 79, 79 + index],
                Key::F(index) if (5..=12).contains(&index) => format!(
                    "\x1b[{}~",
                    [15, 17, 18, 19, 20, 21, 23, 24][index as usize - 5]
                )
                .into_bytes(),
                code => {
                    let suffix = match code {
                        Key::Up => "A",
                        Key::Down => "B",
                        Key::Right => "C",
                        Key::Left => "D",
                        Key::Home => "H",
                        Key::End => "F",
                        Key::Delete => "3~",
                        Key::Insert => "2~",
                        Key::PageUp => "5~",
                        Key::PageDown => "6~",
                        Key::BackTab => "Z",
                        _ => return vec![],
                    };
                    format!(
                        "\x1b{}{suffix}",
                        if application && suffix.len() == 1 {
                            "O"
                        } else {
                            "["
                        }
                    )
                    .into_bytes()
                }
            };
            if key.modifiers.contains(Mods::ALT) {
                data.insert(0, 27)
            }
            data
        }
        _ => vec![],
    }
}

enum Link {
    Ssh(Channel<Msg>),
    Telnet(TcpStream, u8),
}
impl Link {
    async fn receive(&mut self) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Ssh(channel) => match channel.wait().await {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    Ok(Some(data.to_vec()))
                }
                None | Some(ChannelMsg::Close | ChannelMsg::Eof) => Ok(None),
                _ => Ok(Some(vec![])),
            },
            Self::Telnet(socket, state) => {
                let mut bytes = [0u8; 8192];
                let len = socket.read(&mut bytes).await?;
                if len == 0 {
                    return Ok(None);
                }
                let mut text = vec![];
                for &value in &bytes[..len] {
                    match *state {
                        0 if value == 255 => *state = 255,
                        0 if value != 0 => text.push(value),
                        255 => match value {
                            250..=254 => *state = value,
                            255 => {
                                text.push(value);
                                *state = 0
                            }
                            _ => *state = 0,
                        },
                        250 => {
                            if value == 255 {
                                *state = 249
                            }
                        }
                        249 => *state = if value == 240 { 0 } else { 250 },
                        251 | 253 => {
                            let reply = match (*state, value) {
                                (251, 1 | 3) => 253,
                                (251, _) => 254,
                                (253, 3) => 251,
                                _ => 252,
                            };
                            socket.write_all(&[255, reply, value]).await?;
                            *state = 0
                        }
                        _ => *state = 0,
                    }
                }
                Ok(Some(text))
            }
        }
    }
    async fn send(&mut self, mut data: Vec<u8>) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        match self {
            Self::Ssh(channel) => channel.data(data.as_slice()).await?,
            Self::Telnet(socket, _) => {
                if data == [13] {
                    data.push(10)
                }
                socket.write_all(&data).await?
            }
        }
        Ok(())
    }
}
pub async fn run(host: &Host, peer: &str, client: &Session, screen: Screen) -> Result<()> {
    let channel = client.channel_open_session().await?;
    let (width, height) = crossterm::terminal::size()?;
    channel
        .request_pty(
            true,
            "xterm-256color",
            width.into(),
            height.saturating_sub(2).max(1).into(),
            0,
            0,
            &[],
        )
        .await?;
    channel.request_shell(true).await?;
    interact(host, peer, Some(client), Link::Ssh(channel), screen).await
}
pub async fn telnet(host: &Host, peer: &str, socket: TcpStream, screen: Screen) -> Result<()> {
    interact(host, peer, None, Link::Telnet(socket, 0), screen).await
}
#[derive(Default)]
struct Directory {
    pending: Vec<u8>,
    reported: Option<String>,
}
impl Directory {
    fn receive(&mut self, data: &[u8]) {
        for &byte in data {
            if self.pending.ends_with(b"\x1b") && byte == b'\\' || byte == 7 {
                if self.pending.last() == Some(&27) {
                    self.pending.pop();
                }
                if let Some(uri) = self.pending.strip_prefix(b"\x1b]7;file://")
                    && let Some(start) = uri.iter().position(|byte| *byte == b'/')
                {
                    self.reported = decode_path(&uri[start..]);
                }
                self.pending.clear();
                continue;
            }
            if byte == 27 && !self.pending.starts_with(b"\x1b]7;") {
                self.pending.clear()
            }
            if byte == 27 || !self.pending.is_empty() {
                self.pending.push(byte)
            }
            if self.pending.len() > 8192
                || self.pending.len() <= 4 && !b"\x1b]7;".starts_with(&self.pending)
            {
                self.pending.clear()
            }
        }
    }
    async fn resolve(&self, client: &Session, view: &vt100::Screen) -> Option<String> {
        if let Some(path) = &self.reported {
            return Some(path.clone());
        }
        let command = r#"set -- $(ps --ppid "$PPID" -o pid=,tty= | awk '$2 ~ /^pts\// {print $1}'); [ "$#" = 1 ] && readlink "/proc/$1/cwd""#;
        if let Ok(Ok(result)) =
            tokio::time::timeout(Duration::from_secs(2), network::exec(client, command)).await
        {
            let path = result.trim_end_matches('\n');
            if path.starts_with('/') && clean(path) == path {
                return Some(path.into());
            }
        }
        let (line, column) = view.cursor_position();
        let prompt = view.rows(0, column).nth(line as usize)?;
        let prefix = prompt
            .trim_end()
            .strip_suffix(['$', '#', '%', '❯'])?
            .trim_end();
        let path = prefix.rsplit_once(':').map_or(prefix, |pair| pair.1);
        if let Some(dir) = path.strip_prefix('~')
            && (dir.is_empty() || dir.starts_with('/'))
        {
            let home = files::home(client).await.ok()?;
            return Some(if dir.is_empty() {
                home
            } else {
                format!("{}{dir}", home.trim_end_matches('/'))
            });
        }
        path.starts_with('/').then(|| path.to_owned())
    }
}
fn decode_path(bytes: &[u8]) -> Option<String> {
    let mut decoded = vec![];
    let mut iter = bytes.iter().copied();
    while let Some(byte) = iter.next() {
        decoded.push(if byte == b'%' {
            let hex = [iter.next()?, iter.next()?];
            u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
        } else {
            byte
        })
    }
    let path = String::from_utf8(decoded).ok()?;
    (path.starts_with('/') && clean(&path) == path).then_some(path)
}
#[test]
fn osc_directory() {
    let mut directory = Directory::default();
    directory.receive(b"abc\x1b]7;file://server/home/a%");
    directory.receive(b"20b\x1b\\");
    assert_eq!(directory.reported.as_deref(), Some("/home/a b"));
    assert!(decode_path(b"/tmp/%00").is_none());
}
// Only wait for more input while this could still be a local drive path.
fn possible_drop(text: &str) -> bool {
    if text.bytes().any(|b| b.is_ascii_control()) {
        return false;
    }
    let path = text.strip_prefix(['"', '\'']).unwrap_or(text).as_bytes();
    match path {
        [] => !text.is_empty(),
        [drive, tail @ ..] => {
            drive.is_ascii_alphabetic() && matches!(tail, [] | [b':'] | [b':', b'\\' | b'/', ..])
        }
    }
}

#[test]
fn drop_probe_releases_ordinary_shell_input() {
    for text in ["'hello", "\"ab", "X:1", "a\r", "'\x1b[D", "C:\\tmp\x7f"] {
        assert!(!possible_drop(text), "{text:?}");
    }
    for text in [
        r"C:\work\demo",
        r#""D:\work dir\a.txt""#,
        "'E:/data' 'D:/test'",
    ] {
        for end in 1..=text.len() {
            assert!(possible_drop(&text[..end]), "{text:?} at {end}");
        }
    }
}

async fn interact(
    host: &Host,
    peer: &str,
    client: Option<&Session>,
    mut link: Link,
    mut screen: Screen,
) -> Result<()> {
    let (width, height) = crossterm::terminal::size()?;
    let mut parser = vt100::Parser::new(height.saturating_sub(2).max(1), width, 5000);
    let mut dirty = true;
    let mut note = String::new();
    let mut tick = tokio::time::interval(Duration::from_millis(8));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut drop_buffer = String::new();
    let mut last = std::time::Instant::now();
    let mut directory = Directory::default();
    let mut last_key: Option<std::time::Instant> = None;
    let mut caret = Caret::default();
    let mut preview = Preview::default();
    loop {
        tokio::select! {data=link.receive()=>{
        let Some(data)=data? else{break};directory.receive(&data);
        parser.process(&data);
        preview.receive(&data, parser.screen());
        dirty=true;continue},_=tick.tick()=>{}}
        dirty |= preview.expire();
        let mut upload = None;
        let mut operations = false;
        while event::poll(Duration::ZERO)? {
            let event = event::read()?;
            if matches!(event, Event::Key(key) if key.kind == event::KeyEventKind::Release) {
                continue;
            }
            if matches!(event,Event::Key(key) if key_name(key)=="Ctrl+]") {
                return Ok(());
            }
            match event {
                Event::Resize(cols, rows) => {
                    let rows = rows.saturating_sub(2).max(1);
                    if parser.screen().size() == (rows, cols) {
                        continue;
                    }
                    parser.set_size(rows, cols);
                    preview.reset();
                    caret = Caret::default();
                    if let Link::Ssh(channel) = &link {
                        channel
                            .window_change(cols.into(), rows.into(), 0, 0)
                            .await?
                    }
                    dirty = true
                }
                Event::Mouse(mouse) => match mouse.kind {
                    Mouse::Down(Button::Left)
                        if mouse.row == 1
                            && (17..29).contains(&mouse.column)
                            && client.is_some() =>
                    {
                        operations = true;
                        break;
                    }
                    Mouse::ScrollUp => {
                        preview.reset();
                        parser.set_scrollback(parser.screen().scrollback() + 4);
                        dirty = true
                    }
                    Mouse::ScrollDown => {
                        preview.reset();
                        parser.set_scrollback(parser.screen().scrollback().saturating_sub(4));
                        dirty = true
                    }
                    Mouse::Down(Button::Left)
                        if mouse.row == 1 && mouse.column < 16 && client.is_some() =>
                    {
                        upload = Some(vec![])
                    }
                    _ => {}
                },
                Event::Key(key) if key.code == Key::F(4) && client.is_some() => {
                    upload = Some(vec![])
                }
                Event::Key(key) if key.code == Key::F(10) && client.is_some() => {
                    operations = true;
                    break;
                }
                _ => {
                    note.clear();
                    if matches!(
                        event,
                        Event::Key(event::KeyEvent {
                            code: Key::Enter,
                            ..
                        })
                    ) {
                        directory.reported = None
                    }
                    dirty |= parser.screen().scrollback() != 0;
                    parser.set_scrollback(0);
                    let typing = matches!(&event, Event::Key(key) if (key.modifiers - Mods::SHIFT).is_empty());
                    let data = encode(event, parser.screen().application_cursor());
                    if !data.is_empty() {
                        caret.activity();
                        dirty = true;
                    }
                    if client.is_some() && !data.is_empty() {
                        dirty |= preview.input(parser.screen(), &data, typing);
                    }
                    // Preserve the drive-letter probe for a new burst, paste or queued path.
                    // Single letters in an ongoing stream can go straight to SSH.
                    let continuous = typing
                        && data.len() == 1
                        && last_key.is_some_and(|t| t.elapsed() < Duration::from_millis(200))
                        && !event::poll(Duration::ZERO)?;
                    last_key = (typing && matches!(data.as_slice(), [32..=126]))
                        .then(std::time::Instant::now);
                    if client.is_some()
                        && (!drop_buffer.is_empty()
                            || data.first().is_some_and(|byte| {
                                (byte.is_ascii_alphabetic() && !continuous)
                                    || matches!(byte, b'"' | b'\'')
                            }))
                    {
                        drop_buffer.push_str(&String::from_utf8_lossy(&data));
                        last = std::time::Instant::now();
                        if !possible_drop(&drop_buffer) {
                            link.send(std::mem::take(&mut drop_buffer).into_bytes())
                                .await?
                        }
                    } else {
                        link.send(data).await?
                    }
                }
            }
            if upload.is_some() {
                break;
            }
        }
        // A drive letter needs only a short wait for the ':' of a dropped path.
        let wait = if drop_buffer.len() == 1 && drop_buffer.as_bytes()[0].is_ascii_alphabetic() {
            16
        } else {
            65
        };
        if !drop_buffer.is_empty()
            && (operations || upload.is_some() || last.elapsed() >= Duration::from_millis(wait))
        {
            let text = std::mem::take(&mut drop_buffer);
            let paths = files::dropped(&text);
            if paths.is_empty() {
                link.send(text.into_bytes()).await?
            } else {
                operations = false;
                upload = Some(paths)
            }
        }
        if let Some(client) = client
            && (operations || upload.is_some())
        {
            preview.reset();
            if operations {
                if let Err(error) = ops::view(&mut screen, Some(client), host, vec![]).await {
                    note = clean(&error.to_string())
                }
                screen.clear()?;
            } else if let Some(paths) = upload {
                let mut target = host.clone();
                if !paths.is_empty() {
                    if let Some(path) = directory.resolve(client, parser.screen()).await {
                        target.remote = path
                    } else {
                        target.extra.insert("UploadFallback".into(), true.into());
                    }
                }
                if let Err(error) = files::sftp(&target, peer, client, paths, screen).await {
                    note = clean(&error.to_string())
                }
                screen = Screen::open()?;
            }
            let (cols, rows) = crossterm::terminal::size()?;
            let rows = rows.saturating_sub(2).max(1);
            parser.set_size(rows, cols);
            caret = Caret::default();
            if let Link::Ssh(channel) = &link {
                channel
                    .window_change(cols.into(), rows.into(), 0, 0)
                    .await?
            }
            dirty = true
        }
        if dirty || caret.due() {
            draw(
                &mut screen,
                host,
                peer,
                &parser,
                &note,
                &mut caret,
                &preview,
            )?;
            dirty = false
        }
    }
    Ok(())
}
