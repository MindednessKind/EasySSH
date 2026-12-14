use super::{ui::*, *};
const PROTOCOLS: [&str; 4] = ["SSH", "SFTP", "FTP", "Telnet"];
const AUTH: [&str; 4] = ["agent", "key", "password", "bw"];
fn cycle(value: &mut String, choices: &[&str], back: bool) {
    let index = choices
        .iter()
        .position(|choice| choice == value)
        .unwrap_or(0);
    *value = choices[(index + if back { choices.len() - 1 } else { 1 }) % choices.len()].into()
}
fn label(value: &str) -> &str {
    match value {
        "agent" => "SSH Agent",
        "key" => "本地私钥",
        "password" => "临时密码",
        "bw" if network::bw_path().is_none() => "Bitwarden · 不可用（缺少 bw.exe）",
        "bw" => "Bitwarden",
        "" => "直连",
        other => other,
    }
}
fn form(screen: &mut Screen, mut host: Host) -> Result<Option<Host>> {
    let has_bw = network::bw_path().is_some();
    let mut focus = 0usize;
    let mut note = String::new();
    let mut binding = false;
    let mut caret = Caret::default();
    loop {
        let mut fields = vec!["名称", "协议", "主机", "端口"];
        if host.protocol != "Telnet" {
            fields.extend(["用户名", "认证"]);
            match host.auth.as_str() {
                "agent" => fields.push("密钥指纹"),
                "key" => fields.push("私钥路径"),
                "bw" => fields.push("认证条目"),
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
                let shown = if matches!(field, "协议" | "认证" | "代理" | "代理认证") {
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
                    if value.is_empty() && !host.proxy_secret_ref.is_empty() {
                        "已保存 · 输入替换".into()
                    } else {
                        "•".repeat(value.chars().count())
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
                        "协议" | "认证" | "代理" | "代理认证" | "认证条目" | "代理密码"
                    )
                {
                    caret.input_line(frame, content, &clean(&shown), HOT);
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
                    if note.is_empty() && !has_bw && fields[focus] == "认证" {
                        "Bitwarden 不可用 · 需要官方 bw.exe"
                    } else if note.is_empty() {
                        "Tab 切换   ← → 选择   Ctrl+U 清空   F2 搜索条目"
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
                        focus = *index;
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
                if let Err(error) = network::pick(screen, &mut host) {
                    note = error.to_string()
                }
            }
            "Tab" | "Down" | "Enter" => focus = (focus + 1) % fields.len(),
            "BackTab" | "Up" => focus = (focus + fields.len() - 1) % fields.len(),
            "Ctrl+S" => {
                if host.auth == "bw" && host.protocol != "Telnet" && host.item.is_empty() {
                    note = "请先选择可用的 Bitwarden 认证条目".into();
                    continue;
                }
                if let Err(error) = host.validate() {
                    note = error.to_string();
                    continue;
                }
                if host.auth == "bw" && host.protocol != "Telnet" {
                    binding = true;
                    note = format!("{} 绑定到 {}？", host.bw_type(), host.target());
                    continue;
                }
                return Ok(Some(host));
            }
            "F2" if host.auth == "bw" => {
                if let Err(error) = network::pick(screen, &mut host) {
                    note = error.to_string()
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
                        if host.protocol == "FTP" && !AUTH[2..].contains(&host.auth.as_str()) {
                            host.auth = "password".into()
                        }
                    }
                    "认证" => {
                        let old = host.auth.clone();
                        let choices = if host.protocol == "FTP" {
                            &AUTH[2..]
                        } else {
                            &AUTH[..]
                        };
                        cycle(&mut host.auth, choices, back);
                        if host.auth == "bw" && !has_bw {
                            cycle(&mut host.auth, choices, back);
                            note = "Bitwarden 不可用 · 需要官方 bw.exe".into();
                            continue;
                        }
                        if host.auth == "bw"
                            && let Err(error) = network::pick(screen, &mut host)
                        {
                            note = error.to_string();
                            host.auth = old;
                            continue;
                        }
                        host.key.clear()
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
                edit(value, &event)
            }
        }
    }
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
    let mut click = Click::default();
    let mut modal = "";
    let mut caret = Caret::default();
    let legacy = vault.legacy_path().is_some();
    if hosts.is_empty() && legacy {
        note = "已检测到旧版保险库 · 按 F8 后直接 Enter 导入原连接".into()
    }
    if let Some(path) = &pending_upload {
        note = format!("等待上传 {} · 选择连接后 Enter", path.display())
    }
    loop {
        let mut list: Vec<_> = hosts
            .iter()
            .enumerate()
            .filter(|(_, host)| {
                format!("{} {}", host.name, host.target())
                    .to_lowercase()
                    .contains(&query.to_lowercase())
            })
            .map(|(index, _)| index)
            .collect();
        list.sort_by_key(|index| !hosts[*index].favorite);
        if let Some(target) = selected.take() {
            pos = list.iter().position(|index| *index == target).unwrap_or(0)
        }
        pos = pos.min(list.len().saturating_sub(1));
        let current = list.get(pos).copied();
        let mut hits = vec![];
        let mut rows = vec![];
        screen.draw(|frame|{let area=frame.area();let [header,filter,body,message,footer]=Layout::vertical([Constraint::Length(2),Constraint::Length(1),Constraint::Min(1),Constraint::Length(1),Constraint::Length(1)]).areas(area);
 banner(frame,header,"连接中心",&format!("{} 个连接   ·   {} 个收藏",list.len(),hosts.iter().filter(|host|host.favorite).count()));
 if search{caret.input_line(frame,filter,&format!("  /  {query}"),Style::new().cyan())}else{frame.render_widget(if query.is_empty(){"  /  搜索连接、地址或用户名".to_string().dark_gray()}else{format!("  /  {query}   ·   Esc 清除").cyan()},filter);}
 let [table,side]=Layout::horizontal([Constraint::Min(1),Constraint::Length(if area.width>=92{32}else{0})]).areas(body);
 let inner=card(frame,table,"我的连接",true);let count=inner.height.saturating_sub(2) as usize;let start=(pos+1).saturating_sub(count);
 let columns=[Constraint::Percentage(37),Constraint::Length(10),Constraint::Min(1)];let [name,proto,address]=Layout::horizontal(columns).areas(row(inner,0));frame.render_widget("    名称".fg(DIM),name);frame.render_widget("协议".fg(DIM),proto);frame.render_widget("目标地址".fg(DIM),address);
 if list.is_empty(){frame.render_widget(Paragraph::new(if hosts.is_empty()&&legacy{"F8 导入旧版连接 · N 新建"}else if hosts.is_empty(){"＋  按 N 添加第一个连接"}else{"无匹配结果 · Esc 清空"}).centered().cyan(),row(inner,inner.height/2))}
 for (offset,index) in list.iter().skip(start).take(count).enumerate(){let host=&hosts[*index];let line=row(inner,offset as u16+2);let active=pos==offset+start;let [name,proto,address]=Layout::horizontal(columns).areas(line);let style=if active{HOT}else{Style::default()};frame.render_widget(Block::new().style(style),line);frame.render_widget(format!(" {}  {}",if host.favorite{"★"}else if active{"›"}else{" "},clean(&host.name)).set_style(style),name);frame.render_widget(clean(&host.protocol).fg(if active{Color::Black}else{match host.protocol.as_str(){"SSH"=>Color::Green,"SFTP"=>ACCENT,_=>Color::Yellow}}),proto);frame.render_widget(clean(&host.address()).set_style(style),address);rows.push((line,offset+start));}
 if side.width>0{let inner=card(frame,side,"连接详情",false);if let Some(index)=current{let host=&hosts[index];let auth=if host.auth=="bw"{format!("{} Bitwarden",host.bw_type())}else{label(&host.auth).to_owned()};for (offset,(title,value)) in [("服务器",host.name.as_str()),("用户名",&host.user),("认证方式",&auth),("网络",label(&host.proxy)),("远程目录",&host.remote)].iter().enumerate(){frame.render_widget(format!("  {title}").fg(DIM),row(inner,1+offset as u16*3));frame.render_widget(format!("  {}",if value.is_empty(){"—".into()}else{clean(value)}).bold(),row(inner,2+offset as u16*3));}}}
            frame.render_widget(if note.is_empty(){"  双击连接   ·   右键编辑   ·   Space 收藏   ·   F9 同步 SSH config".to_string().fg(DIM)}else{format!("  {}",clean(&note)).yellow()},message);
 hits=buttons(frame,footer,if search{&[("Enter","应用"),("Esc","清空")]}else{&[("N","新建"),("Enter","连接"),("F2","设置"),("F4","文件"),("F6","运维"),("/","搜索"),("E","编辑"),("D","删除"),("F7","导出"),("F8","导入"),("?","帮助"),("Q","退出")]});
 if !modal.is_empty(){
 let panel=popup(frame,56,8,modal);
 let text=if modal=="帮助"{"  j/k 移动   Space 收藏   / 搜索\n  Enter 连接   F4 文件管理   Q 退出\n  文件页按 ? 查看 Yazi 操作".into()}else{format!("  确认删除「{}」？",clean(&hosts[current.unwrap()].name))};
 frame.render_widget(Paragraph::new(text),panel);
 hits=buttons(frame,row(panel,4),if modal=="帮助"{&[("Esc","返回")]}else{&[("Esc","取消"),("y","删除")]})
 }
 })?;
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
                        "/".into()
                    } else if let Some((_, index)) = rows
                        .iter()
                        .find(|(rect, _)| rect.contains((mouse.column, mouse.row).into()))
                    {
                        search = false;
                        pos = *index;
                        if button == Button::Right {
                            "e".into()
                        } else if click.twice(0, pos) {
                            "Enter".into()
                        } else {
                            continue;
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
        note.clear();
        if search {
            match action.as_str() {
                "Enter" => search = false,
                "Esc" => {
                    query.clear();
                    search = false
                }
                _ => {
                    edit(&mut query, &event);
                    pos = 0
                }
            }
            continue;
        }
        if !modal.is_empty() {
            if modal == "删除连接" && action == "y" {
                let removed = hosts.remove(current.unwrap());
                if let Some(alias) = sshconfig::source(&removed) {
                    vault.ignore_alias(alias)
                }
                vault.set_hosts(&hosts)?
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
                        let sync = sshconfig::sync(&mut vault, &mut hosts, false)
                            .unwrap_or_else(|error| format!("SSH config · {error:#}"));
                        format!("导入完成  {sync}")
                    }
                    Ok(()) => "加密导出完成".into(),
                    Err(error) => format!("{error:#}"),
                };
                screen = Screen::open()?;
            }
            "/" => search = true,
            "Esc" => query.clear(),
            "Up" | "k" => pos = pos.saturating_sub(1),
            "Down" | "j" => pos += 1,
            "N" | "n" | "E" | "e" => {
                let index = if action.eq_ignore_ascii_case("n") {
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
                        auth: "agent".into(),
                        ..Default::default()
                    });
                if let Some(mut updated) = form(&mut screen, host)? {
                    sshconfig::pin(&mut updated);
                    vault.stage_proxy(&mut updated);
                    selected = Some(index.unwrap_or(hosts.len()));
                    if let Some(index) = index {
                        hosts[index] = updated
                    } else {
                        hosts.push(updated)
                    }
                    vault.set_hosts(&hosts)?;
                    query.clear()
                }
            }
            _ => {
                if let Some(index) = current {
                    match action.as_str() {
                        "Space" => {
                            hosts[index].favorite = !hosts[index].favorite;
                            selected = current;
                            vault.set_hosts(&hosts)?
                        }
                        "d" | "D" => modal = "删除连接",
                        "F6" => {
                            let host = hosts[index].clone();
                            if host.protocol == "SSH" || host.protocol == "SFTP" {
                                drop(screen);
                                note = match crate::ops::run(&host, &vault).await {
                                    Ok(_) => "已返回连接列表".into(),
                                    Err(error) => format!("运维面板 · {error:#}"),
                                };
                                screen = Screen::open()?;
                            } else {
                                note = "该协议不支持服务器运维面板".into();
                            }
                        }
                        "Enter" | "F4" => {
                            let mut host = hosts[index].clone();
                            if let Err(error) = host.validate() {
                                note = error.to_string();
                                continue;
                            }
                            if pending_upload.is_none()
                                && vault.last().as_deref() != Some(&host.target())
                            {
                                vault.set_last(&host.target())?;
                            }
                            drop(screen);
                            let drop = pending_upload.clone().into_iter().collect();
                            note = match network::connect_with_upload(
                                &mut host,
                                action == "F4" || pending_upload.is_some(),
                                &vault,
                                drop,
                            )
                            .await
                            {
                                Ok(directories) => {
                                    pending_upload = None;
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
