use super::{
    files::dialog,
    network::{Session, exec},
    ui::*,
    *,
};
use std::{
    io::{Read, Seek, SeekFrom},
    time::{Duration, Instant},
};

pub async fn run(host: &Host, vault: &vault::Vault) -> Result<()> {
    let (session, _peer) = network::login(host, vault).await?;
    view(&mut Screen::open()?, Some(&session), host, vec![]).await
}
pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
fn privileged(command: &str, sudo: bool) -> String {
    if sudo {
        format!("sudo -n -- sh -c {}", quote(command))
    } else {
        command.into()
    }
}
fn tail(path: &str) -> Result<String> {
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(
        file.metadata()?.len().saturating_sub(65536),
    ))?;
    let mut bytes = vec![];
    file.take(65536).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
async fn logs(
    session: Option<&Session>,
    paths: &[String],
    units: &str,
    sudo: bool,
) -> Result<Vec<String>> {
    let mut rows = vec![];
    if paths.is_empty() {
        let mut command = "journalctl --no-pager -n 300 -o short-iso".to_owned();
        for unit in units.split_whitespace() {
            ensure!(
                unit.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_@.".contains(&byte)),
                "服务名无效"
            );
            command.push_str(&format!(" -u {}", quote(unit)))
        }
        let text = exec(session.context("需要 SSH")?, &privileged(&command, sudo)).await?;
        return Ok(text
            .lines()
            .map(|line| format!("[journal] {line}"))
            .collect());
    }
    for path in paths {
        let text = if let Some(client) = session {
            exec(
                client,
                &privileged(&format!("tail -c 65536 -- {}", quote(path)), sudo),
            )
            .await
        } else {
            tail(path)
        }
        .unwrap_or_else(|error| error.to_string());
        let label = path.rsplit(['/', '\\']).next().unwrap_or(path);
        rows.push(
            text.lines()
                .rev()
                .take(250)
                .map(|line| format!("[{label}] {line}"))
                .collect::<Vec<_>>(),
        );
    }
    let mut merged = vec![];
    for index in (0..250).rev() {
        for source in &rows {
            if let Some(line) = source.get(index) {
                merged.push(line.clone())
            }
        }
    }
    Ok(merged)
}
const PAGES: [(&str, &str); 6] = [
    ("1", "资源"),
    ("2", "进程"),
    ("3", "端口"),
    ("4", "防火墙"),
    ("5", "Web"),
    ("6", "日志"),
];
#[derive(Default)]
struct Panel {
    page: usize,
    sudo: bool,
    nginx: bool,
    units: String,
    paths: Vec<String>,
    metrics: metrics::Metrics,
}
impl Panel {
    fn web(&self) -> (&'static str, &'static str, &'static str) {
        if self.nginx {
            ("nginx", "/etc/nginx/nginx.conf", "nginx -t")
        } else {
            (
                "caddy",
                "/etc/caddy/Caddyfile",
                "caddy validate --config /etc/caddy/Caddyfile",
            )
        }
    }
    async fn query(&mut self, session: Option<&Session>) -> Result<Vec<String>> {
        if self.page == 5 {
            return logs(session, &self.paths, &self.units, self.sudo).await;
        }
        let client = session.context("需要 SSH")?;
        let (service, path, _check) = self.web();
        let command=match self.page{
            0=>return self.metrics.sample(&exec(client,metrics::SAMPLE).await?),
            1=>"LC_ALL=C ps -eo pid,user,%cpu,%mem,comm --sort=-%cpu".into(),
            2=>"LC_ALL=C ss -lntup".into(),
            3=>"if command -v ufw >/dev/null; then ufw status numbered; elif command -v firewall-cmd >/dev/null; then firewall-cmd --list-all; else nft list ruleset; fi".into(),
            _=>format!("systemctl show {service} -p ActiveState -p SubState -p FragmentPath; head -c 65536 {path}"),
        };
        let output = exec(client, &privileged(&command, self.sudo)).await?;
        if self.page == 2
            && output
                .lines()
                .next()
                .is_some_and(|line| line.contains("Recv-Q"))
        {
            let format_row = |fields: &[&str]| {
                format!(
                    "{:<6} {:<8} {:>6} {:>6}  {:<24}  {:<24}  {}",
                    fields[0],
                    fields[1],
                    fields[2],
                    fields[3],
                    fields[4],
                    fields[5],
                    fields[6..].join(" ")
                )
            };
            let mut rows = vec![format_row(&[
                "Netid",
                "State",
                "Recv-Q",
                "Send-Q",
                "Local Address:Port",
                "Peer Address:Port",
                "Process",
            ])];
            for line in output.lines().skip(1) {
                let fields = line.split_whitespace().collect::<Vec<_>>();
                rows.push(if fields.len() >= 6 {
                    format_row(&fields)
                } else {
                    line.to_owned()
                })
            }
            return Ok(rows);
        }
        Ok(output.lines().map(str::to_owned).collect())
    }
    async fn change(
        &self,
        screen: &mut Screen,
        client: &Session,
        key: &str,
        line: &str,
    ) -> Result<String> {
        let (service, path, check) = self.web();
        let command = match (self.page, key) {
            (1, "x") => {
                let pid = line
                    .split_whitespace()
                    .next()
                    .context("请选择进程")?
                    .parse::<u32>()?;
                ensure!(pid > 1 && pid <= i32::MAX as u32, "不能结束该 PID");
                let identity = format!("awk '{{print $22}}' /proc/{pid}/stat");
                let start = exec(client, &identity).await?.trim().parse::<u64>()?;
                format!("test \"$({identity})\" = {start} && kill -TERM {pid}")
            }
            (3, "a" | "d") => {
                let Some(rule) = dialog(
                    screen,
                    "UFW · TCP 规则",
                    "输入 allow 或 deny 和端口，如 allow 443",
                    Some(String::new()),
                )?
                else {
                    return Ok("已取消".into());
                };
                let fields = rule.split_whitespace().collect::<Vec<_>>();
                ensure!(
                    fields.len() == 2 && matches!(fields[0], "allow" | "deny"),
                    "仅接受 allow/deny 和端口"
                );
                let port = fields[1].parse::<u16>()?;
                ensure!(port > 0, "端口无效");
                format!(
                    "ufw {}{} {port}/tcp",
                    if key == "d" { "delete " } else { "" },
                    fields[0]
                )
            }
            (4, "e") => {
                let Some(local) = dialog(
                    screen,
                    "更新 Web 配置",
                    "输入本地 UTF-8 配置文件路径（最多 1 MiB）",
                    Some(String::new()),
                )?
                else {
                    return Ok("已取消".into());
                };
                let source = Path::new(local.trim_matches('"'));
                ensure!(
                    source.is_absolute() && source.is_file() && source.metadata()?.len() <= 1048576,
                    "请选择不超过 1 MiB 的本地文件"
                );
                let content = Zeroizing::new(fs::read_to_string(source)?);
                ensure!(
                    !content.trim().is_empty() && !content.contains('\0'),
                    "配置内容无效"
                );
                ensure!(
                    dialog(
                        screen,
                        "确认写入配置",
                        &format!("{} → {path} · 备份并验证，暂不重载", source.display()),
                        None
                    )?
                    .is_some(),
                    "已取消"
                );
                let backup = format!("{path}.easyssh-{}", uuid::Uuid::new_v4());
                let validate = if self.nginx {
                    "nginx -t -c \"$tmp\""
                } else {
                    "caddy validate --adapter caddyfile --config \"$tmp\""
                };
                let stage = format!(
                    r#"set -eu
test -f {path} && test ! -L {path} || exit 1
umask 077
tmp=$(mktemp {path}.new.XXXXXXXX)
trap 'rm -f -- "$tmp"' EXIT
cp -p -- {path} {backup}
cp -p -- {backup} "$tmp"
cat > "$tmp"
{validate}
cmp -s {path} {backup}
mv -f -- "$tmp" {path}
if ! {check}; then cp -p -- {backup} {path}; exit 1; fi"#
                );
                network::exec_input(client, &privileged(&stage, self.sudo), content.as_bytes())
                    .await
                    .with_context(|| format!("配置未重载，请核对 {backup}"))?;
                if dialog(
                    screen,
                    "重载确认",
                    &format!("校验通过，已写入 {path}。现在重载 {service}？"),
                    None,
                )?
                .is_some()
                {
                    exec(
                        client,
                        &privileged(&format!("{check} && systemctl reload {service}"), self.sudo),
                    )
                    .await?;
                    return Ok(format!("已重载 · {backup}"));
                }
                return Ok(format!("已保存，未重载 · {backup}"));
            }
            (4, "b" | "r") => {
                let backup = format!("{path}.easyssh-{}", uuid::Uuid::new_v4());
                let prepare =
                    format!("set -e; cp -p -- {path} {backup}; cmp -s {path} {backup}; {check}");
                exec(client, &privileged(&prepare, self.sudo))
                    .await
                    .with_context(|| format!("备份/校验失败，未重载 · {backup}"))?;
                if key == "b" {
                    return Ok(format!("校验通过 · {backup}"));
                }
                format!("cmp -s {path} {backup} && {check} && systemctl reload {service}")
            }
            (4, "s" | "t") => format!(
                "systemctl {} {service}",
                if key == "s" { "start" } else { "stop" }
            ),
            _ => return Ok(String::new()),
        };
        let message = match self.page {
            1 => format!("结束进程 · {line}"),
            4 if key == "r" => format!("{service} 已备份，语法检查通过。确认重新校验并重载？"),
            _ => command.clone(),
        };
        let title = if self.sudo {
            "确认操作 · sudo"
        } else {
            "确认操作"
        };
        ensure!(dialog(screen, title, &message, None)?.is_some(), "已取消");
        exec(client, &privileged(&command, self.sudo)).await?;
        Ok("操作成功".into())
    }
}
pub async fn view(
    screen: &mut Screen,
    session: Option<&Session>,
    host: &Host,
    paths: Vec<String>,
) -> Result<()> {
    let mut panel = Panel {
        page: if paths.is_empty() { 0 } else { 5 },
        paths,
        ..Default::default()
    };
    let mut rows = vec![];
    let mut filter = String::new();
    let mut note = String::new();
    let mut pos = 0usize;
    let mut horizontal = 0usize;
    let mut paused = false;
    let mut refresh = true;
    let mut next = Instant::now();
    let mut dragging = false;
    let mut offset = 0usize;
    loop {
        let live = matches!(panel.page, 0 | 5) && !paused;
        if refresh || live && Instant::now() >= next {
            next = Instant::now() + Duration::from_secs(1);
            rows = panel
                .query(session)
                .await
                .unwrap_or_else(|error| vec![format!("{error:#}")])
                .into_iter()
                .map(|line| clean(&line.replace('\t', "    ")))
                .collect::<Vec<_>>();
            if panel.page == 5 && !paused {
                pos = usize::MAX
            }
            refresh = false;
        }
        let (header, body_rows) = match rows.split_first() {
            Some((first, rest))
                if (panel.page == 1 && first.trim_start().starts_with("PID"))
                    || (panel.page == 2 && first.contains("Recv-Q")) =>
            {
                (Some(first), rest)
            }
            _ => (None, rows.as_slice()),
        };
        let visible = body_rows
            .iter()
            .filter(|line| filter.is_empty() || line.to_lowercase().contains(&filter))
            .collect::<Vec<_>>();
        pos = pos.min(visible.len().saturating_sub(1));
        let mut hits = vec![];
        let mut cells = vec![];
        let mut rail = Rect::default();
        screen.draw(|frame| {
            let [head, tabs, body, status, actions, foot] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(frame.area());
            banner(
                frame,
                head,
                &host.name,
                &format!(
                    "● {} · {}",
                    host.address(),
                    if panel.sudo {
                        "sudo -n"
                    } else {
                        "普通权限"
                    }
                ),
            );
            if session.is_some() {
                hits = buttons(frame, tabs, &PAGES)
            }
            let title = match panel.page {
                0 if appearance().line => "资源 · 折线图",
                0 => "资源 · 柱状图",
                4 => panel.web().0,
                5 if paused => "日志 · 暂停",
                5 => "日志 · 跟随",
                _ => PAGES[panel.page].1,
            };
            let mut inner = card(frame, body, title, true);
            if let Some(header) = header
                && inner.height > 0
            {
                frame.render_widget(
                    Paragraph::new(header.chars().skip(horizontal).collect::<String>())
                        .style(Style::new().bold().cyan().on_dark_gray()),
                    row(inner, 0),
                );
                inner.y += 1;
                inner.height -= 1;
            }
            inner.width = inner.width.saturating_sub(1);
            rail = Rect::new(inner.right(), inner.y, 1, inner.height);
            let thumb = track(pos, visible.len(), rail.height as usize);
            for index in 0..rail.height {
                frame.render_widget(
                    if index as usize == thumb {
                        "█".cyan()
                    } else {
                        "│".dark_gray()
                    },
                    row(rail, index),
                );
            }
            if panel.page == 0 {
                panel.metrics.draw(frame, inner, &visible, pos, &mut cells)
            } else {
                offset = offset
                    .min(pos)
                    .max((pos + 1).saturating_sub(inner.height as usize))
                    .min(visible.len().saturating_sub(inner.height as usize));
                let start = offset;
                for (offset, line) in visible
                    .iter()
                    .skip(start)
                    .take(inner.height as usize)
                    .enumerate()
                {
                    let index = start + offset;
                    let area = row(inner, offset as u16);
                    let style = if pos == index { HOT } else { Style::default() };
                    frame.render_widget(
                        Paragraph::new(line.chars().skip(horizontal).collect::<String>())
                            .style(style),
                        area,
                    );
                    cells.push((area, index));
                }
            }
            frame.render_widget(
                format!(
                    " {}/{}  /{}  {}",
                    if visible.is_empty() { 0 } else { pos + 1 },
                    visible.len(),
                    filter,
                    clean(&note)
                )
                .yellow(),
                status,
            );
            hits.extend(buttons(
                frame,
                actions,
                match panel.page {
                    1 => &[("x", "结束进程")],
                    3 => &[("a", "UFW 添加"), ("d", "UFW 移除")],
                    4 => &[
                        ("w", "切换"),
                        ("e", "更新"),
                        ("b", "备份检查"),
                        ("r", "重载"),
                        ("s", "启动"),
                        ("t", "停止"),
                        ("l", "日志"),
                    ],
                    5 if session.is_some() => &[("Space", "暂停/跟随"), ("u", "Journal 来源")],
                    _ => &[("Space", "暂停/继续")],
                },
            ));
            hits.extend(buttons(
                frame,
                foot,
                &[
                    ("q", "返回"),
                    ("/", "过滤"),
                    ("F5", "刷新"),
                    ("S", "sudo"),
                    ("Tab", "下一页"),
                ],
            ));
        })?;
        if live && !event::poll(next.saturating_duration_since(Instant::now()))? {
            continue;
        }
        let key = match event::read()? {
            Event::Key(key) if key.kind != event::KeyEventKind::Release => key_name(key),
            Event::Mouse(mouse) => match mouse.kind {
                Mouse::Up(Button::Left) => {
                    dragging = false;
                    continue;
                }
                Mouse::Down(Button::Left) | Mouse::Drag(Button::Left)
                    if rail.contains((mouse.column, mouse.row).into())
                        || dragging && mouse.kind == Mouse::Drag(Button::Left) =>
                {
                    dragging = true;
                    let index = mouse.row.saturating_sub(rail.y) as usize;
                    pos = track(index, rail.height as usize, visible.len());
                    offset = pos.saturating_sub(rail.height as usize / 2);
                    if panel.page == 5 {
                        paused = true
                    }
                    continue;
                }
                Mouse::ScrollUp => "k".into(),
                Mouse::ScrollDown => "j".into(),
                Mouse::Down(Button::Left) => {
                    if let Some((_, index)) = cells
                        .iter()
                        .find(|(area, _)| area.contains((mouse.column, mouse.row).into()))
                    {
                        pos = *index;
                        if panel.page == 5 {
                            paused = true
                        }
                        continue;
                    }
                    hit(&hits, mouse.column, mouse.row).unwrap_or_default()
                }
                _ => continue,
            },
            _ => continue,
        };
        let mut page = panel.page;
        match key.as_str() {
            "q" | "Esc" | "Ctrl+C" => return Ok(()),
            "Tab" if session.is_some() => page = (page + 1) % 6,
            "1" | "2" | "3" | "4" | "5" | "6" if session.is_some() => {
                page = key.parse::<usize>()? - 1
            }
            "k" | "Up" | "PageUp" => {
                pos = pos.saturating_sub(if key == "PageUp" { 10 } else { 1 });
                if page == 5 {
                    paused = true
                }
            }
            "j" | "Down" | "PageDown" => pos += if key == "PageDown" { 10 } else { 1 },
            "Left" | "h" => horizontal = horizontal.saturating_sub(12),
            "Right" => horizontal += 12,
            "Space" if matches!(page, 0 | 5) => {
                paused = !paused;
                refresh = !paused
            }
            "F5" => refresh = true,
            "/" => {
                if let Some(value) =
                    dialog(screen, "关键词过滤", "Ctrl+U 清空", Some(filter.clone()))?
                {
                    filter = value.to_lowercase();
                    pos = if page == 5 { usize::MAX } else { 0 }
                }
            }
            "S" if session.is_some() => {
                panel.sudo = !panel.sudo;
                refresh = true
            }
            "w" if page == 4 => {
                panel.nginx = !panel.nginx;
                refresh = true
            }
            "l" if page == 4 => {
                panel.units = panel.web().0.into();
                panel.paths.clear();
                page = 5
            }
            "u" if page == 5 && session.is_some() => {
                if let Some(value) = dialog(
                    screen,
                    "Journal",
                    "服务名以空格分隔，留空查看全部",
                    Some(panel.units.clone()),
                )? {
                    panel.paths.clear();
                    panel.units = value;
                    refresh = true
                }
            }
            "a" | "d" | "b" | "r" | "x" | "s" | "t" | "e" if session.is_some() => {
                note = panel
                    .change(
                        screen,
                        session.context("需要 SSH")?,
                        &key,
                        visible.get(pos).map_or("", |line| line.as_str()),
                    )
                    .await
                    .unwrap_or_else(|error| format!("{error:#}"));
                refresh = true;
            }
            _ => {}
        }
        if page != panel.page {
            offset = 0;
            dragging = false;
            panel.page = page;
            refresh = true;
            paused = false;
            pos = 0;
            horizontal = 0;
            filter.clear();
            note.clear()
        }
    }
}
fn track(index: usize, from: usize, to: usize) -> usize {
    if from < 2 || to < 2 {
        return 0;
    }
    (index.min(from - 1) * (to - 1) + (from - 1) / 2) / (from - 1)
}
#[test]
fn rail_mapping() {
    assert_eq!(track(0, 20, 1000), 0);
    assert_eq!(track(19, 20, 1000), 999);
    assert_eq!(track(999, 1000, 20), 19);
    assert_eq!(track(999, 0, 0), 0)
}
