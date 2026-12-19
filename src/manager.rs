use super::{ui::*, *};
const PROTOCOLS: [&str; 4] = ["SSH", "SFTP", "FTP", "Telnet"];
const AUTH: &[&str] = if LOCAL_ONLY {
    &["local", "key", "password"]
} else {
    &["agent", "key", "password", "bw"]
};
const FTP_AUTH: &[&str] = if LOCAL_ONLY {
    &["local", "password"]
} else {
    &["password", "bw"]
};
fn cycle(value: &mut String, choices: &[&str], back: bool) {
    let index = choices
        .iter()
        .position(|choice| choice == value)
        .unwrap_or(0);
    *value = choices[(index + if back { choices.len() - 1 } else { 1 }) % choices.len()].into()
}
fn label(value: &str) -> &str {
    match value {
        "local" => "本地保险库",
        "agent" => "SSH Agent",
        "key" => "本地私钥",
        "password" => "临时密码",
        "bw" if network::bw_path().is_none() => "Bitwarden · 不可用（缺少 bw.exe）",
        "bw" => "Bitwarden",
        "" => "直连",
        other => other,
    }
}
fn pick_credential(screen: &mut Screen, host: &mut Host, hosts: &[Host]) -> Result<()> {
    if !LOCAL_ONLY {
        return network::pick(screen, host);
    }
    let mut seen = std::collections::HashSet::new();
    let candidates: Vec<_> = hosts
        .iter()
        .filter(|entry| {
            entry.auth == "local"
                && !entry.setup_key
                && !entry.setup_login
                && ((!entry.managed_key.is_empty() && host.protocol != "FTP")
                    || !entry.item.is_empty())
                && seen.insert((&entry.managed_key, &entry.item))
        })
        .collect();
    ensure!(
        !candidates.is_empty(),
        "暂无本地凭据，请选择「创建新凭据」并完成首次登录"
    );
    let names = candidates
        .iter()
        .map(|entry| {
            format!(
                "{}   {}   {}",
                if entry.item.is_empty() {
                    "SSH 密钥"
                } else {
                    "账号密码"
                },
                clean(&entry.name),
                clean(&entry.target())
            )
        })
        .collect::<Vec<_>>();
    let index = files::choose(
        screen,
        "使用已有本地凭据",
        &names.iter().map(String::as_str).collect::<Vec<_>>(),
    )?
    .context("已取消选择")?;
    let chosen = candidates[index];
    if host.user.is_empty() {
        host.user = chosen.user.clone();
    }
    host.item = chosen.item.clone();
    host.managed_key = chosen.managed_key.clone();
    host.key = chosen.key.clone();
    host.extra
        .insert("LocalLabel".into(), names[index].clone().into());
    Ok(())
}

fn form(screen: &mut Screen, mut host: Host, new: bool, hosts: &[Host]) -> Result<Option<Host>> {
    let mut automatic = new || host.setup_key || host.setup_login;
    let mut create_login = host.setup_login;
    let original_key = host.key.clone();
    let has_bw = !LOCAL_ONLY && network::bw_path().is_some();
    let mut focus = 0usize;
    let mut last_focus = 0;
    let mut note = String::new();
    let mut binding = false;
    let mut caret = Input::default();
    loop {
        if focus != last_focus {
            caret = Input::default();
            last_focus = focus;
        }
        let supports_setup = matches!(host.protocol.as_str(), "SSH" | "SFTP")
            && matches!(host.auth.as_str(), "agent" | "bw" | "local");
        let credential_mode =
            matches!(host.auth.as_str(), "bw" | "local") && host.protocol != "Telnet";
        host.setup_login = credential_mode && automatic && (create_login || host.protocol == "FTP");
        host.setup_key = supports_setup && automatic && !host.setup_login;
        let mut fields = vec!["名称", "协议", "主机", "端口"];
        if host.protocol != "Telnet" {
            fields.extend(["用户名", "认证"]);
            if credential_mode {
                fields.push("凭据来源");
                if automatic && supports_setup {
                    fields.push("凭据类型");
                }
            } else if supports_setup {
                fields.push("首次登录");
            }
            match host.auth.as_str() {
                _ if host.setup_key || host.setup_login => {}
                "agent" => fields.push("密钥指纹"),
                "key" => fields.push("私钥路径"),
                "bw" | "local" => fields.push("认证条目"),
                _ => {}
            }
            fields.extend(["本地目录", "远程目录"])
        }
        fields.push("代理");
        if !host.proxy.is_empty() {
            fields.push("代理地址");
            fields.push("代理认证");
            if host.proxy_auth == "password" {
                fields.extend(["代理用户名", "代理密码"])
            }
        }
        let mut hits = vec![];
        let mut rows = vec![];
        screen.draw(|frame| {
            let area = popup(frame, 72, fields.len() as u16 + 7, "连接设置");
            let count = area.height.saturating_sub(5) as usize;
            let start = (focus + 1).saturating_sub(count);
            for (offset, &field) in fields.iter().skip(start).take(count).enumerate() {
                let active = focus == offset + start;
                let line = row(area, offset as u16 + 1);
                let value = match field {
                    "名称" => &host.name,
                    "协议" => &host.protocol,
                    "主机" => &host.host,
                    "端口" => &host.port,
                    "用户名" => &host.user,
                    "认证" => &host.auth,
                    "认证条目" => &host.item,
                    "本地目录" => &host.local,
                    "远程目录" => &host.remote,
                    "代理" => &host.proxy,
                    "代理地址" => &host.proxy_addr,
                    "代理认证" => &host.proxy_auth,
                    "代理用户名" => &host.proxy_user,
                    "代理密码" => &host.proxy_secret,
                    _ => &host.key,
                };
                let shown = if field == "凭据来源" {
                    if automatic {
                        "‹ 创建新凭据 ›".into()
                    } else {
                        "‹ 使用已有凭据 ›".into()
                    }
                } else if field == "凭据类型" {
                    if LOCAL_ONLY {
                        if create_login {
                            "‹ 账号密码 · 本地加密保存 ›".into()
                        } else {
                            "‹ SSH 密钥 · 本机生成并加密 ›".into()
                        }
                    } else if create_login {
                        "‹ 账号密码 · 验证成功后同步 ›".into()
                    } else {
                        "‹ SSH 密钥 · 自动生成并同步 ›".into()
                    }
                } else if field == "首次登录" {
                    if automatic {
                        "‹ 密码登录后生成密钥 · Agent / DPAPI ›".into()
                    } else {
                        "‹ 使用已有凭据 ›".into()
                    }
                } else if matches!(field, "协议" | "认证" | "代理" | "代理认证") {
                    format!(
                        "‹  {}  ›",
                        if field == "代理认证" {
                            if host.proxy_auth == "password" {
                                "需要账密"
                            } else {
                                "无需认证"
                            }
                        } else {
                            label(value)
                        }
                    )
                } else if field == "认证条目" && LOCAL_ONLY {
                    host.extra
                        .get("LocalLabel")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            if !host.managed_key.is_empty() {
                                format!("SSH 密钥 · {}", host.key)
                            } else if !host.item.is_empty() {
                                "已保存账号密码 · Enter 重选".into()
                            } else {
                                "Enter 选择本地凭据".into()
                            }
                        })
                } else if field == "认证条目" {
                    let saved = host
                        .extra
                        .get("BitwardenLabel")
                        .and_then(|value| value.as_str())
                        .unwrap_or(if host.item.is_empty() {
                            "Enter 选择"
                        } else {
                            "已绑定 · Enter 重选"
                        })
                        .to_owned();
                    if host.item.is_empty() || saved.starts_with(host.bw_type()) {
                        saved
                    } else {
                        format!("{} {saved}", host.bw_type())
                    }
                } else if field == "代理密码" {
                    if !active && value.is_empty() && !host.proxy_secret_ref.is_empty() {
                        "已保存 · 输入替换".into()
                    } else {
                        masked(value)
                    }
                } else if active {
                    value.clone()
                } else if value.is_empty() {
                    "—".into()
                } else {
                    value.clone()
                };
                let [name, content] =
                    Layout::horizontal([Constraint::Length(16), Constraint::Min(0)]).areas(line);
                frame.render_widget(
                    format!("  {field}").fg(if active { ACCENT } else { DIM }),
                    name,
                );
                if active
                    && !matches!(
                        field,
                        "协议"
                            | "认证"
                            | "代理"
                            | "代理认证"
                            | "认证条目"
                            | "首次登录"
                            | "凭据来源"
                            | "凭据类型"
                    )
                {
                    caret.input_line(frame, content, &clean(&shown));
                } else {
                    frame.render_widget(
                        Paragraph::new(clean(&shown)).style(if active {
                            HOT
                        } else {
                            Style::default()
                        }),
                        content,
                    );
                }
                rows.push((line, offset + start));
            }
            frame.render_widget(
                format!(
                    "  {}",
                    if note.is_empty() && new && fields[focus] == "名称" {
                        "留空使用主机地址 · Tab 切换 · Ctrl+S 保存"
                    } else if note.is_empty()
                        && credential_mode
                        && matches!(fields[focus], "认证" | "凭据来源" | "凭据类型" | "认证条目")
                    {
                        if LOCAL_ONLY {
                            if automatic {
                                "验证成功后加密保存到本机 · 左右键切换选项"
                            } else {
                                "F2 选择本地凭据 · Ctrl+S 保存"
                            }
                        } else if !automatic {
                            "F2 同步并选择已有凭据 · Ctrl+S 保存"
                        } else if host.setup_login {
                            "首次登录验证成功后，将账号密码保存到 Bitwarden"
                        } else {
                            "首次密码登录后生成 SSH 密钥并同步到 Bitwarden"
                        }
                    } else if note.is_empty() && !LOCAL_ONLY && !has_bw && fields[focus] == "认证"
                    {
                        "Bitwarden 不可用 · 需要官方 bw.exe"
                    } else if note.is_empty() {
                        "Tab 切换   ← → 移动或选择   Ctrl+A 全选   F2 搜索条目"
                    } else {
                        &note
                    }
                )
                .yellow(),
                row(area, area.height.saturating_sub(3)),
            );
            hits = buttons(
                frame,
                row(area, area.height.saturating_sub(1)),
                if binding {
                    &[("y", "确认绑定"), ("Esc", "返回")]
                } else {
                    &[("Ctrl+S", "保存"), ("Esc", "取消")]
                },
            );
        })?;
        let Some(event) = caret.input_event()? else {
            continue;
        };
        let action = match event {
            Event::Key(key) => key_name(key),
            Event::Mouse(mouse) => match mouse.kind {
                Mouse::Down(Button::Left) => {
                    if let Some(action) = hit(&hits, mouse.column, mouse.row) {
                        action
                    } else if !binding
                        && let Some((rect, index)) = rows
                            .iter()
                            .find(|(rect, _)| rect.contains((mouse.column, mouse.row).into()))
                    {
                        if focus == *index && caret.click(mouse.column, mouse.row) {
                            continue;
                        }
                        focus = *index;
                        if !matches!(
                            fields[focus],
                            "协议"
                                | "认证"
                                | "代理"
                                | "代理认证"
                                | "认证条目"
                                | "首次登录"
                                | "凭据来源"
                                | "凭据类型"
                        ) {
                            last_focus = focus;
                            caret.focus_at(mouse.column);
                            continue;
                        }
                        if mouse.column < rect.x + 16 {
                            continue;
                        }
                        if mouse.column < rect.x + 18 {
                            "Left".into()
                        } else {
                            "Right".into()
                        }
                    } else {
                        continue;
                    }
                }
                Mouse::ScrollDown => "Down".into(),
                Mouse::ScrollUp => "Up".into(),
                _ => continue,
            },
            Event::Paste(_) => String::new(),
            _ => continue,
        };
        if binding {
            if action == "y" {
                return Ok(Some(host));
            }
            if action == "Esc" {
                binding = false;
                note.clear()
            }
            continue;
        }
        note.clear();
        let field = fields[focus];
        match action.as_str() {
            "Esc" | "Ctrl+C" => return Ok(None),
            "Enter" | "Left" | "Right" | "Space" if field == "认证条目" => {
                if let Err(error) = pick_credential(screen, &mut host, hosts) {
                    note = error.to_string()
                }
            }
            "Tab" | "Down" | "Enter" => focus = (focus + 1) % fields.len(),
            "BackTab" | "Up" => focus = (focus + fields.len() - 1) % fields.len(),
            "Ctrl+S" => {
                if new && host.name.trim().is_empty() {
                    host.name = host.host.clone();
                }
                if !host.setup_key
                    && !host.setup_login
                    && host.auth == "bw"
                    && host.protocol != "Telnet"
                    && host.item.is_empty()
                {
                    note = "请先选择可用的 Bitwarden 认证条目".into();
                    continue;
                }
                if !host.managed_key.is_empty()
                    && host.auth == "agent"
                    && !host.setup_key
                    && host.key != original_key
                {
                    host.managed_key.clear();
                }
                if let Err(error) = host.validate() {
                    note = error.to_string();
                    continue;
                }
                if !host.setup_key
                    && !host.setup_login
                    && host.auth == "bw"
                    && host.protocol != "Telnet"
                {
                    binding = true;
                    note = format!("{} 绑定到 {}？", host.bw_type(), host.target());
                    continue;
                }
                return Ok(Some(host));
            }
            "F2" if credential_mode => match pick_credential(screen, &mut host, hosts) {
                Ok(()) => automatic = false,
                Err(error) => note = error.to_string(),
            },
            "Left" | "Right" | "Space" if field == "凭据类型" => {
                create_login = !create_login;
                host.item.clear();
                host.key.clear();
                host.managed_key.clear();
                host.bitwarden_fingerprint.clear();
                host.extra.remove("BitwardenLabel");
                host.extra.remove("LocalLabel");
            }
            "Left" | "Right" | "Space" if matches!(field, "首次登录" | "凭据来源") => {
                automatic = !automatic;
                if automatic {
                    host.key.clear();
                    host.managed_key.clear();
                    host.item.clear();
                    host.bitwarden_fingerprint.clear();
                    host.extra.remove("BitwardenLabel");
                    host.extra.remove("LocalLabel");
                }
            }
            "Left" | "Right" | "Space"
                if matches!(field, "协议" | "认证" | "代理" | "代理认证") =>
            {
                let back = action == "Left";
                match field {
                    "协议" => {
                        cycle(&mut host.protocol, &PROTOCOLS, back);
                        host.port = match host.protocol.as_str() {
                            "Telnet" => "23",
                            "FTP" => "21",
                            _ => "22",
                        }
                        .into();
                        if host.protocol == "FTP" {
                            if LOCAL_ONLY {
                                if host.auth != "password" {
                                    host.auth = "local".into();
                                    host.managed_key.clear();
                                    host.key.clear();
                                    automatic = host.item.is_empty();
                                    if automatic {
                                        host.extra.remove("LocalLabel");
                                    }
                                }
                            } else if !FTP_AUTH.contains(&host.auth.as_str())
                                || host.bw_key()
                                || host.item.is_empty()
                            {
                                host.auth = "password".into();
                            }
                            if !LOCAL_ONLY {
                                automatic = false;
                            }
                        }
                    }
                    "认证" => {
                        let choices = if host.protocol == "FTP" {
                            FTP_AUTH
                        } else {
                            AUTH
                        };
                        cycle(&mut host.auth, choices, back);
                        if host.auth == "bw" && !has_bw {
                            cycle(&mut host.auth, choices, back);
                            note = "Bitwarden 不可用 · 需要官方 bw.exe".into();
                        }
                        if matches!(host.auth.as_str(), "bw" | "local") {
                            automatic = new || LOCAL_ONLY;
                            create_login = false;
                        }
                        host.key.clear();
                        host.managed_key.clear();
                        host.item.clear();
                        host.bitwarden_fingerprint.clear();
                        host.extra.remove("BitwardenLabel");
                        host.extra.remove("LocalLabel");
                    }
                    "代理" => cycle(&mut host.proxy, &["", "SOCKS5", "HTTP CONNECT"], back),
                    "代理认证" => {
                        host.proxy_auth = if host.proxy_auth == "password" {
                            "none".into()
                        } else {
                            "password".into()
                        };
                        host.proxy_secret_ref.clear();
                        host.proxy_secret.clear()
                    }
                    _ => {}
                }
            }
            _ => {
                let value = match field {
                    "名称" => &mut host.name,
                    "主机" => &mut host.host,
                    "端口" => &mut host.port,
                    "用户名" => &mut host.user,
                    "本地目录" => &mut host.local,
                    "远程目录" => &mut host.remote,
                    "代理地址" => &mut host.proxy_addr,
                    "代理用户名" => &mut host.proxy_user,
                    "代理密码" => &mut host.proxy_secret,
                    "密钥指纹" | "私钥路径" => &mut host.key,
                    _ => continue,
                };
                caret.edit(value, &event)
            }
        }
    }
}
const GOLD: Color = Color::Rgb(247, 198, 107);

fn matching_hosts(hosts: &[Host], query: &str, favorites: bool) -> Vec<usize> {
    let query = query.to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut list: Vec<_> = hosts
        .iter()
        .enumerate()
        .filter(|(_, host)| !favorites || host.favorite)
        .filter(|(_, host)| {
            if terms.is_empty() {
                return true;
            }
            let text = format!("{} {}", host.name, host.target()).to_lowercase();
            terms.iter().all(|term| text.contains(term))
        })
        .map(|(index, _)| index)
        .collect();
    list.sort_by_key(|index| !hosts[*index].favorite);
    list
}

fn viewport_start(start: usize, pos: usize, count: usize, len: usize) -> usize {
    start
        .min(pos)
        .min(len.saturating_sub(count))
        .max((pos + 1).saturating_sub(count.max(1)))
}

pub async fn run(
    mut vault: crate::vault::Vault,
    mut pending_upload: Option<PathBuf>,
) -> Result<()> {
    let mut hosts: Vec<Host> = vault.hosts()?;
    let mut note = sshconfig::sync(&mut vault, &mut hosts, false)
        .unwrap_or_else(|error| format!("SSH config · {error:#}"));
    apply_appearance(vault.appearance());
    let last = vault.last();
    let mut selected = hosts
        .iter()
        .position(|host| last.as_deref() == Some(&host.target()));
    let mut screen = Screen::open()?;
    let mut pos = 0usize;
    let mut query = String::new();
    let mut search = false;
    let mut favorites = false;
    let mut start = 0;
    let mut click = Click::default();
    let mut modal = "";
    let mut caret = Input::default();
    let legacy = vault.legacy_path().is_some();
    if hosts.is_empty() && legacy {
        note = "已检测到旧版保险库 · 按 F8 后直接 Enter 导入原连接".into()
    }
    if let Some(path) = &pending_upload {
        note = format!("等待上传 {} · 选择连接后 Enter", path.display())
    }
    loop {
        let list = matching_hosts(&hosts, &query, favorites);
        if let Some(target) = selected.take() {
            pos = list.iter().position(|index| *index == target).unwrap_or(0)
        }
        pos = pos.min(list.len().saturating_sub(1));
        let current = list.get(pos).copied();
        let mut hits = vec![];
        let mut rows = vec![];
        let mut page = 1;
        let mut render = |frame: &mut Frame| {
            let area = frame.area();
            let [header, filter, body, message, footer] = Layout::vertical([
                Constraint::Length(2),
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(area);
            banner(
                frame,
                header,
                "连接中心",
                &format!(
                    "{} / {} 个连接    ★ {} 收藏",
                    list.len(),
                    hosts.len(),
                    hosts.iter().filter(|host| host.favorite).count()
                ),
            );
            let [icon, field, hint, toggle] = Layout::horizontal([
                Constraint::Length(9),
                Constraint::Min(1),
                Constraint::Length(if area.width >= 72 { 20 } else { 0 }),
                Constraint::Length(if area.width >= 40 { 15 } else { 0 }),
            ])
            .areas(filter);
            frame.render_widget(Block::new().bg(PANEL), filter);
            frame.render_widget("  / 搜索 ".fg(ACCENT).bold(), icon);
            if search {
                caret.input_line(frame, field, &query)
            } else if query.is_empty() {
                frame.render_widget("名称 / 地址 / 用户 / 协议".fg(DIM), field);
            } else {
                frame.render_widget(query.as_str().fg(ACCENT), field);
            }
            frame.render_widget(
                if search {
                    "↑ ↓ 选择   ↵ 应用"
                } else if query.is_empty() && !favorites {
                    "Ctrl+F  搜索连接"
                } else {
                    "Esc  清除筛选"
                }
                .fg(DIM),
                hint,
            );
            let toggle_style = if favorites {
                HOT
            } else {
                Style::new().fg(GOLD).bg(PANEL)
            };
            frame.render_widget(
                if favorites {
                    " F3 ★ 查看全部 "
                } else {
                    " F3 ☆ 只看收藏 "
                }
                .set_style(toggle_style),
                toggle,
            );
            let [table, side] = Layout::horizontal([
                Constraint::Min(1),
                Constraint::Length(if area.width >= 92 { 32 } else { 0 }),
            ])
            .areas(body);
            let title = if favorites {
                "收藏连接"
            } else {
                "我的连接"
            };
            let title = format!(
                "{title}  {}/{}",
                pos + usize::from(current.is_some()),
                list.len()
            );
            let inner = card(frame, table, &title, !search);
            let count = inner.height.saturating_sub(1) as usize;
            page = count.max(1);
            start = viewport_start(start, pos, count, list.len());
            let columns = [
                Constraint::Percentage(37),
                Constraint::Length(if inner.width >= 48 { 9 } else { 7 }),
                Constraint::Min(1),
            ];
            let [name, proto, address] = Layout::horizontal(columns).areas(row(inner, 0));
            frame.render_widget(Block::new().bg(PANEL), row(inner, 0));
            frame.render_widget("    名称".fg(DIM), name);
            frame.render_widget("协议".fg(DIM), proto);
            frame.render_widget("目标地址".fg(DIM), address);
            if list.is_empty() {
                frame.render_widget(
                    Paragraph::new(if hosts.is_empty() && legacy {
                        "F8 导入旧版连接 · N 新建"
                    } else if hosts.is_empty() {
                        "按 N 添加第一个连接"
                    } else if favorites && query.is_empty() {
                        "暂无收藏 · F3 查看全部，Space 收藏"
                    } else {
                        "没有匹配的连接 · Esc 清空筛选"
                    })
                    .centered()
                    .fg(ACCENT),
                    row(inner, inner.height / 2),
                )
            }
            for (offset, index) in list.iter().skip(start).take(count).enumerate() {
                let host = &hosts[*index];
                let line = row(inner, offset as u16 + 1);
                let active = pos == offset + start;
                let [name, proto, address] = Layout::horizontal(columns).areas(line);
                let style = if active { SELECTED } else { Style::default() };
                frame.render_widget(Block::new().style(style), line);
                frame.render_widget(
                    Line::from(vec![
                        if active {
                            "▌ ".fg(ACCENT)
                        } else {
                            "  ".into()
                        },
                        if host.favorite {
                            "★ ".fg(GOLD)
                        } else {
                            "☆ ".fg(DIM)
                        },
                        clean(&host.name).into(),
                    ]),
                    name,
                );
                frame.render_widget(
                    clean(&host.protocol).fg(match host.protocol.as_str() {
                        "SSH" => ACCENT,
                        "SFTP" => Color::Rgb(144, 190, 255),
                        _ => Color::Yellow,
                    }),
                    proto,
                );
                let target = if side.width == 0 && !host.user.is_empty() {
                    format!("{}@{}", host.user, host.address())
                } else {
                    host.address()
                };
                frame.render_widget(clean(&target).set_style(style), address);
                rows.push((line, offset + start));
            }
            if side.width > 0 {
                let inner = card(frame, side, "连接详情", false);
                if let Some(index) = current {
                    let host = &hosts[index];
                    let auth = if host.auth == "local" {
                        if host.setup_login {
                            "新建本地账号密码"
                        } else if host.setup_key {
                            "新建本地 SSH 密钥"
                        } else if !host.item.is_empty() {
                            "本地账号密码"
                        } else {
                            "本地 SSH 密钥"
                        }
                        .to_owned()
                    } else if host.setup_login {
                        "新建账号密码 · Bitwarden".into()
                    } else if host.setup_key {
                        format!("首次生成 · {}", label(&host.auth))
                    } else if host.auth == "bw" {
                        format!("{} Bitwarden", host.bw_type())
                    } else {
                        label(&host.auth).to_owned()
                    };
                    let step = if inner.height >= 18 { 3 } else { 2 };
                    for (offset, (title, value)) in [
                        ("服务器", host.name.as_str()),
                        ("目标地址", &host.address()),
                        ("用户名", &host.user),
                        ("认证方式", &auth),
                        ("网络", label(&host.proxy)),
                        ("远程目录", &host.remote),
                    ]
                    .iter()
                    .enumerate()
                    {
                        frame.render_widget(
                            format!("  {title}").fg(DIM),
                            row(inner, offset as u16 * step),
                        );
                        frame.render_widget(
                            format!(
                                "  {}",
                                if value.is_empty() {
                                    "—".into()
                                } else {
                                    clean(value)
                                }
                            )
                            .bold(),
                            row(inner, 1 + offset as u16 * step),
                        );
                    }
                }
            }
            frame.render_widget(
                if note.is_empty() {
                    if search {
                        "  空格分隔多个关键词   Ctrl+A 全选   ↑ ↓ 选择   Tab 返回列表"
                    } else {
                        "  双击连接   右键编辑   Space 收藏   Ctrl+Alt+C 复制地址"
                    }
                    .to_string()
                    .fg(DIM)
                } else {
                    format!("  {}", clean(&note)).yellow()
                },
                message,
            );
            hits = buttons(
                frame,
                footer,
                if search {
                    &[
                        ("Enter", "应用"),
                        ("Esc", "清空"),
                        ("F4", "文件"),
                        ("F6", "运维"),
                    ]
                } else {
                    &[
                        ("Enter", "连接"),
                        ("N", "新建"),
                        ("E", "编辑"),
                        ("F4", "文件"),
                        ("F6", "运维"),
                        ("F2", "设置"),
                        ("?", "帮助"),
                        ("Q", "退出"),
                        ("D", "删除"),
                        ("F7", "导出"),
                        ("F8", "导入"),
                    ]
                },
            );
            hits.push((toggle, "F3".into()));
            if !search && (favorites || !query.is_empty()) {
                hits.push((hint, "Esc".into()));
            }
            if !modal.is_empty() {
                let panel = popup(frame, 56, if modal == "帮助" { 11 } else { 8 }, modal);
                let text = if modal == "帮助" {
                    "  ↑ ↓ 选择   PgUp/PgDn 翻页   Home/End 首尾\n  Ctrl+F 搜索   空格分词   Esc 清空筛选\n  Space 收藏   F3 切换收藏列表\n  Enter 连接   F4 文件   F6 运维\n  N 新建   E 编辑   Del 删除   Ctrl+Alt+C 复制地址\n  F7 导出   F8 导入   F9 同步 SSH config\n  F2 设置   Q 退出".into()
                } else {
                    format!("  确认删除「{}」？", clean(&hosts[current.unwrap()].name))
                };
                frame.render_widget(Paragraph::new(text), panel);
                hits = buttons(
                    frame,
                    row(panel, panel.height.saturating_sub(1)),
                    if modal == "帮助" {
                        &[("Esc", "返回")]
                    } else {
                        &[("Esc", "取消"), ("y", "删除")]
                    },
                )
            }
        };
        screen.draw(&mut render)?;
        let Some(event) = caret.input_event()? else {
            continue;
        };
        let action = match event {
            Event::Key(key) => {
                click = Click::default();
                key_name(key)
            }
            Event::Mouse(mouse) => match mouse.kind {
                Mouse::Down(button) => {
                    if let Some(action) = hit(&hits, mouse.column, mouse.row) {
                        action
                    } else if !modal.is_empty() {
                        continue;
                    } else if mouse.row == 2 {
                        click = Click::default();
                        if search {
                            caret.click(mouse.column, mouse.row);
                        } else {
                            caret.focus_at(mouse.column);
                            search = true;
                        }
                        continue;
                    } else if let Some((line, index)) = rows
                        .iter()
                        .find(|(rect, _)| rect.contains((mouse.column, mouse.row).into()))
                    {
                        // A star click can reorder or remove this row before the second press.
                        let star =
                            button == Button::Left && (2..4).contains(&(mouse.column - line.x));
                        if star && click.twice(1, usize::from(mouse.row)) {
                            continue;
                        }
                        search = false;
                        caret = Input::default();
                        pos = *index;
                        if button == Button::Right {
                            click = Click::default();
                            "e".into()
                        } else if star {
                            "Space".into()
                        } else if button == Button::Left && click.twice(0, list[pos]) {
                            "Enter".into()
                        } else {
                            continue;
                        }
                    } else {
                        continue;
                    }
                }
                Mouse::ScrollDown | Mouse::ScrollUp => {
                    click = Click::default();
                    if !modal.is_empty() {
                        continue;
                    }
                    if mouse.kind == Mouse::ScrollDown {
                        "Down".into()
                    } else {
                        "Up".into()
                    }
                }
                _ => continue,
            },
            Event::Paste(_) => String::new(),
            _ => continue,
        };
        note.clear();
        if modal.is_empty() && action == "F3" {
            favorites = !favorites;
            selected = current;
            click = Click::default();
            continue;
        }
        if search && matches!(action.as_str(), "F4" | "F6") && current.is_some() {
            search = false;
            caret = Input::default();
        }
        if search {
            match action.as_str() {
                "Enter" | "Tab" => {
                    search = false;
                    caret = Input::default();
                }
                "Up" => pos = pos.saturating_sub(1),
                "Down" => pos += 1,
                "PageUp" => pos = pos.saturating_sub(page),
                "PageDown" => pos += page,
                "Ctrl+F" => caret.select_all(&query),
                "Esc" => {
                    selected = current;
                    query.clear();
                    favorites = false;
                    caret = Input::default();
                    search = false
                }
                _ => {
                    let old = query.clone();
                    caret.edit(&mut query, &event);
                    if query != old {
                        pos = 0;
                    }
                }
            }
            continue;
        }
        if !modal.is_empty() {
            if modal == "删除连接" && action == "y" {
                let removed = hosts.remove(current.unwrap());
                vault.update(|next| {
                    if let Some(alias) = sshconfig::source(&removed) {
                        next.ignore_alias(alias)
                    }
                    next.stage_hosts(&hosts)
                })?
            } else if modal == "删除连接" && action.eq_ignore_ascii_case("n") {
                modal = "";
                continue;
            }
            modal = "";
            continue;
        }
        let current = list.get(pos).copied();
        match action.as_str() {
            "Q" | "q" | "Ctrl+C" => break,
            "?" => modal = "帮助",
            "F9" => {
                note = sshconfig::sync(&mut vault, &mut hosts, true)
                    .unwrap_or_else(|error| format!("SSH config · {error:#}"));
                selected = current;
            }
            "F2" => {
                if let Err(error) = settings(&mut screen, &mut vault) {
                    note = error.to_string()
                }
            }
            "F7" | "F8" => {
                drop(screen);
                let importing = action == "F8";
                note = match exchange(&mut vault, importing) {
                    Ok(()) if importing => {
                        hosts = vault.hosts()?;
                        apply_appearance(vault.appearance());
                        pos = 0;
                        query.clear();
                        favorites = false;
                        let sync = sshconfig::sync(&mut vault, &mut hosts, false)
                            .unwrap_or_else(|error| format!("SSH config · {error:#}"));
                        format!("导入完成  {sync}")
                    }
                    Ok(()) => "加密导出完成".into(),
                    Err(error) => format!("{error:#}"),
                };
                screen = Screen::open()?;
            }
            "/" | "Ctrl+F" => {
                search = true;
                caret = Input::default();
                if action == "Ctrl+F" {
                    caret.select_all(&query);
                }
            }
            "Home" => pos = 0,
            "End" => pos = list.len().saturating_sub(1),
            "PageUp" => pos = pos.saturating_sub(page),
            "PageDown" => pos += page,
            "Esc" => {
                selected = current;
                query.clear();
                favorites = false;
            }
            "Up" | "k" => pos = pos.saturating_sub(1),
            "Down" | "j" => pos += 1,
            "N" | "n" | "Ctrl+N" | "E" | "e" | "Ctrl+E" => {
                let index = if action.eq_ignore_ascii_case("n") || action == "Ctrl+N" {
                    None
                } else if current.is_some() {
                    current
                } else {
                    continue;
                };
                let host = index
                    .map(|index| hosts[index].clone())
                    .unwrap_or_else(|| Host {
                        protocol: "SSH".into(),
                        port: "22".into(),
                        auth: if LOCAL_ONLY { "local" } else { "agent" }.into(),
                        ..Default::default()
                    });
                if let Some(mut updated) = form(&mut screen, host, index.is_none(), &hosts)? {
                    sshconfig::pin(&mut updated);
                    vault.update(|next| {
                        next.stage_proxy(&mut updated);
                        selected = Some(index.unwrap_or(hosts.len()));
                        if let Some(index) = index {
                            hosts[index] = updated
                        } else {
                            hosts.push(updated)
                        }
                        next.stage_hosts(&hosts)
                    })?;
                    favorites = false;
                    query.clear()
                }
            }
            _ => {
                if let Some(index) = current {
                    match action.as_str() {
                        "Space" => {
                            hosts[index].favorite = !hosts[index].favorite;
                            if !favorites {
                                selected = current;
                            }
                            vault.set_hosts(&hosts)?
                        }
                        "d" | "D" | "Delete" => modal = "删除连接",
                        "Enter" | "F4" | "F6" => {
                            let host = &hosts[index];
                            let ops = action == "F6";
                            if ops && !matches!(host.protocol.as_str(), "SSH" | "SFTP") {
                                note = "该协议不支持服务器运维面板".into();
                                continue;
                            }
                            if let Err(error) = host.validate() {
                                note = error.to_string();
                                continue;
                            }
                            if pending_upload.is_none()
                                && vault.last().as_deref() != Some(&host.target())
                            {
                                vault.set_last(&host.target())?;
                            }
                            let upload = pending_upload.clone().into_iter().collect();
                            note = match network::connect_with_upload(
                                screen,
                                &mut hosts,
                                index,
                                &mut vault,
                                action == "F4" || pending_upload.is_some(),
                                ops,
                                upload,
                            )
                            .await
                            {
                                Ok(directories) => {
                                    if !ops {
                                        pending_upload = None;
                                    }
                                    let mut changed = false;
                                    if let Some((local, remote)) = directories {
                                        if hosts[index].local.is_empty() {
                                            changed = true;
                                            hosts[index].local = local
                                        }
                                        if hosts[index].remote.is_empty() && !remote.is_empty() {
                                            changed = true;
                                            hosts[index].remote = remote
                                        }
                                    }
                                    if changed {
                                        vault.set_hosts(&hosts)?
                                    }
                                    "已断开连接".into()
                                }
                                Err(error) => format!("{error:#}"),
                            };
                            screen = Screen::open()?
                        }
                        "Ctrl+Alt+C" => {
                            note = clipboard(&hosts[index].address())
                                .unwrap_or_else(|error| error.to_string())
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_combines_fields_and_favorites() {
        let mut host = Host {
            name: "上海 Web".into(),
            protocol: "SSH".into(),
            user: "admin".into(),
            host: "example.org".into(),
            port: "2222".into(),
            ..Default::default()
        };
        let first = host.clone();
        host.favorite = true;
        host.user = "ops".into();
        let hosts = [first, host];
        assert_eq!(
            matching_hosts(&hosts, "  2222 上海   ssh WEB ", false),
            [1, 0]
        );
        assert_eq!(matching_hosts(&hosts, "org ADMIN", false), [0]);
        assert!(matching_hosts(&hosts, "admin", true).is_empty());
        assert_eq!(matching_hosts(&hosts, "   ", true), [1]);
    }

    #[test]
    fn scrolling_moves_only_at_edges_and_fills_resized_window() {
        assert_eq!(viewport_start(5, 7, 5, 20), 5);
        assert_eq!(viewport_start(5, 4, 5, 20), 4);
        assert_eq!(viewport_start(5, 10, 5, 20), 6);
        assert_eq!(viewport_start(15, 19, 12, 20), 8);
        assert_eq!(viewport_start(15, 0, 0, 0), 0);
    }
}
