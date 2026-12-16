use super::{ui::*, *};
use russh_sftp::{client::SftpSession, protocol::OpenFlags};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
};

#[derive(Clone, Default)]
struct Entry {
    name: String,
    dir: bool,
    size: u64,
    blocked: bool,
}
#[derive(Default)]
struct Pane {
    dir: String,
    items: Vec<Entry>,
    pos: usize,
    marked: BTreeSet<usize>,
    anchor: Option<usize>,
    shift: Option<(usize, BTreeSet<usize>)>,
    query: String,
}
impl Pane {
    async fn load(&mut self, remote: &mut Remote, side: usize, dir: String) -> Result<()> {
        let items = remote.list(side, &dir).await?;
        let pos = if dir == self.dir {
            self.pos.min(items.len().saturating_sub(1))
        } else {
            items
                .iter()
                .position(|item| join(side, &dir, &item.name) == self.dir)
                .unwrap_or(0)
        };
        *self = Self {
            dir,
            items,
            pos,
            ..Default::default()
        };
        Ok(())
    }
    fn selection(&self) -> Vec<Entry> {
        self.items
            .iter()
            .enumerate()
            .filter(|(index, _)| {
                if self.marked.is_empty() {
                    *index == self.pos
                } else {
                    self.marked.contains(index)
                }
            })
            .map(|(_, item)| item.clone())
            .collect()
    }
    fn jump(&mut self, pos: usize) {
        self.pos = pos.min(self.items.len().saturating_sub(1));
        if let Some(start) = self.anchor {
            self.marked = (start.min(self.pos)..=start.max(self.pos)).collect()
        }
    }
    fn toggle(&mut self) {
        self.shift = None;
        self.anchor = None;
        if !self.items.is_empty() && !self.marked.remove(&self.pos) {
            self.marked.insert(self.pos);
        }
    }
    fn extend(&mut self, down: bool) {
        if self.items.is_empty() {
            return;
        }
        self.anchor = None;
        let (start, prior) = self
            .shift
            .get_or_insert_with(|| (self.pos, self.marked.clone()));
        self.pos = if down {
            (self.pos + 1).min(self.items.len() - 1)
        } else {
            self.pos.saturating_sub(1)
        };
        self.marked.clone_from(prior);
        self.marked
            .extend((*start).min(self.pos)..=(*start).max(self.pos));
    }
    fn find(&mut self, back: bool) {
        let count = self.items.len();
        for offset in 1..=count {
            let index = if back {
                self.pos + count - offset
            } else {
                self.pos + offset
            } % count;
            if self.items[index]
                .name
                .to_lowercase()
                .contains(&self.query.to_lowercase())
            {
                self.jump(index);
                break;
            }
        }
    }
}
#[test]
fn range_selection() {
    let mut pane = Pane {
        items: vec![Entry::default(); 5],
        ..Default::default()
    };
    pane.toggle();
    pane.jump(3);
    pane.extend(false);
    pane.extend(false);
    assert_eq!(pane.marked, BTreeSet::from([0, 1, 2, 3]));
    pane.extend(true);
    assert_eq!(pane.marked, BTreeSet::from([0, 2, 3]));
    pane.extend(true);
    pane.extend(true);
    pane.extend(true);
    assert_eq!(pane.marked, BTreeSet::from([0, 3, 4]));
    pane.toggle();
    assert_eq!(pane.marked, BTreeSet::from([0, 3]));
    let mut empty = Pane::default();
    empty.extend(false);
    assert!(empty.marked.is_empty());
}
fn filesize(bytes: u64) -> String {
    if bytes >= 1048576 {
        format!("{:.1} M", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} K", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}
pub(crate) fn dialog(
    screen: &mut Screen,
    title: &str,
    detail: &str,
    initial: Option<String>,
) -> Result<Option<String>> {
    let editable = initial.is_some();
    let mut value = initial.unwrap_or_default();
    let mut caret = Input::default();
    loop {
        let mut hits = vec![];
        screen.draw(|frame| {
            let inner = popup(frame, 76, 8, title);
            frame.render_widget(
                Paragraph::new(detail.lines().map(clean).collect::<Vec<_>>().join("\n"))
                    .wrap(ratatui::widgets::Wrap { trim: false }),
                Rect::new(inner.x, inner.y, inner.width, inner.height.min(3)),
            );
            if editable {
                caret.input_line(frame, row(inner, 3), &value)
            }
            hits = buttons(
                frame,
                row(inner, inner.height.saturating_sub(1)),
                if editable {
                    &[("Esc", "取消"), ("Enter", "确认")]
                } else {
                    &[("Esc", "取消"), ("y", "确认")]
                },
            );
        })?;
        let Some(event) = caret.input_event()? else {
            continue;
        };
        let action = match event {
            Event::Key(key) => key_name(key),
            Event::Mouse(mouse) if mouse.kind == Mouse::Down(Button::Left) => {
                hit(&hits, mouse.column, mouse.row).unwrap_or_default()
            }
            _ => String::new(),
        };
        match action.as_str() {
            "Esc" | "Ctrl+C" => return Ok(None),
            "Enter" if editable => return Ok(Some(value)),
            "y" | "Y" if !editable => return Ok(Some(value)),
            _ if editable => caret.edit(&mut value, &event),
            _ => {}
        }
    }
}
async fn browse(
    host: &Host,
    peer: &str,
    mut remote: Remote,
    home: String,
    mut upload: Vec<PathBuf>,
    session: Option<&network::Session>,
    mut screen: Screen,
) -> Result<()> {
    let mut panes = [Pane::default(), Pane::default()];
    let local = if host.local.is_empty() {
        env::var("USERPROFILE")?
    } else {
        host.local.clone()
    };
    panes[0].load(&mut remote, 0, local).await?;
    let fallback = home.clone();
    let dest = if host.remote.is_empty() {
        home
    } else {
        join(1, &home, &host.remote)
    };
    let mut upload_title = if host.extra.contains_key("UploadFallback") {
        "未识别 SSH 目录 · 请核对上传路径"
    } else {
        "上传至 · 不覆盖"
    };
    if let Err(error) = panes[1].load(&mut remote, 1, dest).await {
        if upload.is_empty() {
            return Err(error);
        }
        panes[1].load(&mut remote, 1, fallback).await?;
        upload_title = "当前目录不可用 · 请核对上传路径";
    }
    let mut active = 0usize;
    let mut clip: Option<(usize, String, Vec<Entry>)> = None;
    let mut click = Click::default();
    let mut notice = String::new();
    let mut prefix = false;
    loop {
        let mut hits = vec![];
        let mut rows = vec![];
        let mut panels = vec![];
        screen.draw(|frame| {
            let area = frame.area();
            let [header, body, status, footer] = Layout::vertical([
                Constraint::Length(2),
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(area);
            banner(
                frame,
                header,
                &host.name,
                &format!(
                    "● 已连接    {}    {peer}",
                    if host.protocol == "FTP" {
                        "FTP"
                    } else {
                        "SFTP"
                    }
                ),
            );
            let split =
                Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).split(body);
            for (side, pane) in panes.iter().enumerate() {
                if area.width < 72 && side != active {
                    continue;
                }
                let space = if area.width < 72 { body } else { split[side] };
                panels.push((space, side));
                let inner = card(
                    frame,
                    space,
                    &format!(
                        "{}   {} 项",
                        if side == 0 { "本地" } else { "远程" },
                        pane.items.len()
                    ),
                    active == side,
                );
                frame.render_widget(format!("  {}", clean(&pane.dir)).bold(), row(inner, 0));
                let count = inner.height.saturating_sub(2) as usize;
                let start = (pane.pos + 1).saturating_sub(count);
                if pane.items.is_empty() {
                    frame.render_widget(
                        Paragraph::new("空目录").centered().fg(DIM),
                        row(inner, inner.height / 2),
                    )
                }
                for (offset, item) in pane.items.iter().skip(start).take(count).enumerate() {
                    let index = start + offset;
                    let line = row(inner, offset as u16 + 2);
                    let [title, size] =
                        Layout::horizontal([Constraint::Min(1), Constraint::Length(10)])
                            .areas(line);
                    let style = if index == pane.pos && active == side {
                        HOT
                    } else if pane.marked.contains(&index) {
                        Style::new().yellow()
                    } else if item.dir {
                        Style::new().cyan()
                    } else {
                        Style::new()
                    };
                    let marker = if pane.marked.contains(&index) {
                        "◆"
                    } else if item.dir {
                        "›"
                    } else {
                        " "
                    };
                    frame.render_widget(Block::new().style(style), line);
                    frame.render_widget(
                        Paragraph::new(format!(
                            " {marker}  {}{}",
                            clean(&item.name),
                            if item.dir { "/" } else { "" }
                        ))
                        .style(style),
                        title,
                    );
                    frame.render_widget(
                        Paragraph::new(if item.blocked {
                            "受限".into()
                        } else if item.dir {
                            String::new()
                        } else {
                            filesize(item.size)
                        })
                        .style(style)
                        .right_aligned(),
                        size,
                    );
                    rows.push((line, side, index));
                }
            }
            let message = if !notice.is_empty() {
                clean(&notice)
            } else if let Some((_, _, items)) = &clip {
                format!("已复制 {} 项  ·  Tab 切换   p 粘贴", items.len())
            } else {
                format!(
                    "已选 {} 项   Enter 标记   Shift+↑↓ 扩选   l 打开   E 编辑",
                    panes[active].marked.len()
                )
            };
            frame.render_widget(
                format!("  {message}").fg(if notice.is_empty() {
                    DIM
                } else {
                    Color::Yellow
                }),
                status,
            );
            hits = buttons(
                frame,
                footer,
                &[
                    ("q", "返回"),
                    ("F5", "传至对侧"),
                    ("E", "编辑"),
                    ("F10", "运维"),
                    ("L", "日志"),
                    ("s", "索引"),
                    ("Tab", "切换"),
                    ("y", "复制"),
                    ("p", "粘贴"),
                    ("a", "新建"),
                    ("r", "改名"),
                    ("d", "删除"),
                    ("?", "帮助"),
                ],
            );
        })?;
        let mut action = if !upload.is_empty() {
            "drop".to_string()
        } else {
            match read()? {
                Event::Key(key) => {
                    click = Click::default();
                    if key.modifiers == (Mods::CONTROL | Mods::SHIFT)
                        && matches!(key.code, Key::Char('c' | 'C' | 'v' | 'V'))
                    {
                        continue;
                    }
                    let name = key_name(key);
                    if matches!(key.code, Key::Up | Key::Down)
                        && key.modifiers.contains(Mods::SHIFT)
                    {
                        panes[active].extend(key.code == Key::Down);
                        notice.clear();
                        continue;
                    }
                    if matches!(key.code, Key::Char('c' | 'C'))
                        && key.modifiers.contains(Mods::CONTROL | Mods::ALT)
                    {
                        let paths = panes[active]
                            .selection()
                            .into_iter()
                            .map(|item| join(active, &panes[active].dir, &item.name))
                            .collect::<Vec<_>>()
                            .join("\r\n");
                        notice = clipboard(&paths).unwrap_or_else(|error| error.to_string());
                        continue;
                    }
                    if (key.modifiers - Mods::SHIFT).is_empty()
                        && matches!(key.code,Key::Char(ch) if ch.is_ascii_alphabetic()||ch=='"'||ch=='\'')
                        && event::poll(Duration::from_millis(12))?
                    {
                        let mut text = name.clone();
                        let mut pending = vec![];
                        while event::poll(Duration::from_millis(2))? {
                            let next = event::read()?;
                            pending.push(next.clone());
                            match next {
                                Event::Key(key) if key.kind == event::KeyEventKind::Release => {
                                    continue;
                                }
                                Event::Key(event::KeyEvent {
                                    code: Key::Char(ch),
                                    ..
                                }) => text.push(ch),
                                _ => break,
                            }
                            if text.len() == 2
                                && !text.starts_with(['"', '\''])
                                && !text.ends_with(':')
                            {
                                break;
                            }
                        }
                        let paths = dropped(&text);
                        if !paths.is_empty() {
                            upload = paths;
                            "drop".into()
                        } else {
                            replay(pending);
                            name
                        }
                    } else {
                        name
                    }
                }
                Event::Paste(text) => {
                    upload = dropped(&text);
                    "drop".into()
                }
                Event::Mouse(mouse) => {
                    if mouse.kind == Mouse::Down(Button::Left)
                        && let Some(button) = hit(&hits, mouse.column, mouse.row)
                    {
                        button
                    } else if let Some((_, side)) = panels
                        .iter()
                        .find(|(rect, _)| rect.contains((mouse.column, mouse.row).into()))
                    {
                        match mouse.kind {
                            Mouse::ScrollUp => {
                                active = *side;
                                "k".into()
                            }
                            Mouse::ScrollDown => {
                                active = *side;
                                "j".into()
                            }
                            Mouse::Down(button) => {
                                active = *side;
                                if let Some((_, _, index)) = rows.iter().find(|(rect, _, _)| {
                                    rect.contains((mouse.column, mouse.row).into())
                                }) {
                                    panes[active].pos = *index;
                                    panes[active].shift = None;
                                    if mouse.modifiers.contains(Mods::SHIFT) {
                                        panes[active].toggle();
                                        continue;
                                    }
                                    if button == Button::Right
                                        || mouse.modifiers.contains(Mods::CONTROL)
                                    {
                                        panes[active].toggle();
                                        continue;
                                    }
                                    if click.twice(active, *index) {
                                        if panes[active].items[*index].dir
                                            || is_log(&panes[active].items[*index].name)
                                        {
                                            "l".into()
                                        } else {
                                            panes[active].marked.clear();
                                            "F5".into()
                                        }
                                    } else {
                                        continue;
                                    }
                                } else {
                                    continue;
                                }
                            }
                            _ => continue,
                        }
                    } else {
                        continue;
                    }
                }
                _ => continue,
            }
        };
        notice.clear();
        panes[active].shift = None;
        if prefix && action == "g" {
            action = "gg".into()
        }
        prefix = false;
        let mut refresh = false;
        let remote_dir = panes[1].dir.clone();
        let [local, remote_pane] = &mut panes;
        let (pane, other) = if active == 0 {
            (local, remote_pane)
        } else {
            (remote_pane, local)
        };
        let item = pane.items.get(pane.pos).cloned();
        let page = (screen.size()?.height.saturating_sub(8) / 2).max(1) as usize;
        if matches!(action.as_str(), "q" | "Q") {
            return Ok(());
        }
        let result:Result<()>=async{match action.as_str(){
 "s"|"S"=>if let Some(path)=indexed(&mut screen,active,&pane.dir,session,action=="S").await?{
 let folder=parent(active,&path);pane.load(&mut remote,active,folder).await?;
 let index=pane.items.iter().position(|entry|join(active,&pane.dir,&entry.name)==path).context("索引已过期，请刷新")?;pane.jump(index)
 },
 "Tab"|"["|"]"=>active=1-active,"j"|"Down"=>pane.jump(pane.pos+1),"k"|"Up"=>pane.jump(pane.pos.saturating_sub(1)),"Ctrl+U"|"PageUp"=>pane.jump(pane.pos.saturating_sub(page)),"Ctrl+D"|"PageDown"=>pane.jump(pane.pos+page),"gg"|"Home"=>pane.jump(0),"g"=>{prefix=true;notice="g … 再按 g 到首项".into()},"G"|"End"=>pane.jump(pane.items.len()),
 "F10"=>ops::view(&mut screen,Some(session.context("需要 SSH")?),host,vec![]).await?,
 "Enter"=>pane.toggle(),
 "e"|"E"=>{let file=item.context("请选择文件")?;ensure!(!file.dir&&!file.blocked,"请选择普通文件");let path=join(active,&pane.dir,&file.name);let original=remote.text(active,&path).await?;if let Some(message)=editor::run(&mut screen,&path,&original,async |content: &str| remote.save_text(active,&path,&original,content).await).await?{notice=message;refresh=true}},
 "L"|"l"|"Right"=>if let Some(item)=item&&!item.blocked{if item.dir{pane.load(&mut remote,active,join(active,&pane.dir,&item.name)).await?}else if action=="L"||is_log(&item.name){let paths=pane.selection().into_iter().filter(|entry|!entry.dir&&!entry.blocked).map(|entry|join(active,&pane.dir,&entry.name)).collect::<Vec<_>>();ensure!(!paths.is_empty()&&paths.len()<=12,"请选择 1–12 个日志文件");ops::view(&mut screen,if active==0{None}else{Some(session.context("远程日志需要 SSH")?)},host,paths).await?}},
 "h"|"Left"|"Backspace"=>pane.load(&mut remote,active,parent(active,&pane.dir)).await?,
 "Space"=>{pane.toggle();pane.jump(pane.pos+1)},"v" if !pane.items.is_empty()=>{pane.anchor=if pane.anchor.is_some(){None}else{Some(pane.pos)};pane.jump(pane.pos)},"Ctrl+A"=>pane.marked=(0..pane.items.len()).collect(),"Ctrl+R"=>pane.marked=(0..pane.items.len()).filter(|index|!pane.marked.contains(index)).collect(),"Esc"=>{pane.anchor=None;pane.marked.clear();pane.query.clear()},
 "Ctrl+L"=>if let Some(path)=dialog(&mut screen,"跳转目录","输入路径",Some(pane.dir.clone()))?{pane.load(&mut remote,active,join(active,&pane.dir,&path)).await?},"F9"=>refresh=true,
 "/"|"f"|"Ctrl+F"=>if let Some(filter)=dialog(&mut screen,"查找","n 下一个   N 上一个",Some(String::new()))?{pane.query=filter;pane.find(false)},"n"|"N"=>pane.find(action=="N"),
 "a"|"F7"|"r"|"F6"|"F2"=>{let rename=matches!(action.as_str(),"r"|"F6"|"F2");let initial=if rename{item.filter(|entry|!entry.blocked).context("无可改名条目")?.name}else{String::new()};if let Some(value)=dialog(&mut screen,if rename{"重命名"}else{"新建"},"目录名称以 / 结尾",Some(initial.clone()))?{let name=value.trim_end_matches('/');ensure!(valid(name),"名称无效");ensure!(!remote.list(active,&pane.dir).await?.iter().any(|entry|entry.name.eq_ignore_ascii_case(name)),"名称已存在");let target=join(active,&pane.dir,name);if rename{remote.change(active,"rename",&join(active,&pane.dir,&initial),&target).await?}else{remote.change(active,if value.ends_with('/')||action=="F7"{"mkdir"}else{"create"},&target,"").await?}refresh=true}},
 "d"|"D"|"F8"|"Delete"=>{if let Some(plan)=remote.confirm_delete(&mut screen,active,pane).await?{refresh=true;for (path,dir,_) in plan.into_iter().rev(){remote.change(active,if dir{"rmdir"}else{"delete"},&path,"").await.with_context(||format!("删除中断 · {path}"))?}notice="删除完成".into()}},
 "y"|"Ctrl+C"=>{let selected=pane.selection();if !selected.is_empty(){notice=format!("已复制 {} 项，切换面板后按 Ctrl+V 传输",selected.len());clip=Some((active,pane.dir.clone(),selected));pane.marked.clear();pane.anchor=None}},"Y"|"X"=>clip=None,
 "p"|"P"|"Ctrl+V"|"F5"=>{
 let (side,dir,items)=if action=="F5"{(active,pane.dir.clone(),pane.selection())}else{let copied=clip.clone().context("先按 y 复制")?;ensure!(copied.0!=active,"按 Tab 切换到目标面板");copied};
 let target=if side==active{&*other}else{&*pane};let dest=target.dir.clone();let exists=items.iter().any(|file|target.items.iter().any(|other|file.name.eq_ignore_ascii_case(&other.name)));
 if !exists||dialog(&mut screen,"覆盖确认","合并目录并替换所有同名文件？",None)?.is_some(){refresh=true;let queue=items.into_iter().map(|file|(join(side,&dir,&file.name),dest.clone(),file)).collect();notice=remote.transfer(&mut screen,side,queue,exists).await?}},
 "drop"=>{let paths=std::mem::take(&mut upload);let title=std::mem::replace(&mut upload_title,"上传至 · 不覆盖");if !paths.is_empty()&&let Some(dest)=dialog(&mut screen,title,&format!("{} 项   {}",paths.len(),paths[0].display()),Some(remote_dir.clone()))?{let mut queue=vec![];for source in paths{let meta=fs::symlink_metadata(&source)?;let name=source.file_name().context("文件名无效")?.to_string_lossy().into_owned();queue.push((source.to_string_lossy().into_owned(),join(1,&remote_dir,&dest),Entry{name,dir:meta.is_dir(),size:meta.len(),blocked:meta.is_symlink()}))}refresh=true;notice=remote.transfer(&mut screen,0,queue,false).await?}},
 "?"|"~"=>{dialog(&mut screen,"文件管理   /   按 Esc 返回","hjkl 导航  Enter 标记  Shift+↑↓ 扩选  E 编辑  Shift+单击 标记\nCtrl+C 复制  Tab 切换  Ctrl+V 粘贴  F5 传至对侧\na 新建  F2 改名  Del 删除  Ctrl+F 查找  s 索引  L 日志  F10 运维",None)?;},_=>{}}
 Ok(())}.await;
        if let Err(error) = result {
            notice = error.to_string()
        }
        if refresh {
            for (side, pane) in panes.iter_mut().enumerate() {
                if let Err(error) = pane.load(&mut remote, side, pane.dir.clone()).await {
                    bail!("{notice} · 刷新失败：{error}");
                }
            }
        }
    }
}
fn program(folder: &str, exe: &str) -> Option<PathBuf> {
    let mut dirs = vec![];
    for key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(base) = env::var_os(key) {
            let root = PathBuf::from(base);
            dirs.push(root.join(folder));
            dirs.push(root.join("Programs").join(folder));
        }
    }
    if let Some(path) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path).filter(|path| path.is_absolute()))
    }
    dirs.into_iter()
        .map(|dir| dir.join(exe))
        .find(|path| path.is_file())
}
async fn indexed(
    screen: &mut Screen,
    side: usize,
    dir: &str,
    session: Option<&network::Session>,
    alternate: bool,
) -> Result<Option<String>> {
    if side == 0
        && !alternate
        && let Some(exe) = program("Listary", "Listary.exe")
    {
        std::process::Command::new(exe).spawn()?;
        let value = dialog(
            screen,
            "Listary · 本地索引",
            "双击 Ctrl 搜索后使用 EasySSH 上传动作；或将结果路径粘贴到此处。Shift+S 使用 Everything。",
            Some(String::new()),
        )?;
        return Ok(value
            .map(|path| path.trim_matches('"').to_owned())
            .filter(|path| Path::new(path).is_absolute()));
    }
    let Some(query) = dialog(
        screen,
        "索引搜索",
        "文件名关键词 · 远端无索引时仅搜索当前目录下 4 层",
        Some(String::new()),
    )?
    else {
        return Ok(None);
    };
    ensure!(
        !query.trim().is_empty() && !query.starts_with('-') && clean(&query) == query,
        "关键词无效"
    );
    let text = if side == 0 {
        if let Some(exe) = program("Everything", "es.exe") {
            let output = tokio::process::Command::new(exe)
                .args(["-n", "100", "-utf8", &query])
                .output()
                .await?;
            ensure!(output.status.success(), "Everything 索引不可用");
            String::from_utf8(output.stdout)?
        } else {
            let exe = program("Everything", "Everything.exe")
                .context("请安装 Listary 并添加上传动作或安装 Everything")?;
            std::process::Command::new(exe)
                .args(["-search", &query])
                .spawn()?;
            return Ok(None);
        }
    } else {
        let client = session.context("远端索引需要 SSH")?;
        ensure!(dir.starts_with('/'), "需要绝对路径");
        let command = format!(
            "if command -v locate >/dev/null; then timeout 6 locate -i -l 100 -- {}; else timeout 6 find {} -xdev -maxdepth 4 -print 2>/dev/null | grep -iF -- {} | head -100; fi",
            ops::quote(&query),
            ops::quote(dir),
            ops::quote(&query)
        );
        network::exec(client, &command).await?
    };
    let results = text
        .lines()
        .filter(|line| {
            clean(line) == *line
                && if side == 0 {
                    Path::new(line).is_absolute()
                } else {
                    line.starts_with('/')
                }
        })
        .collect::<Vec<_>>();
    Ok(
        choose(screen, "搜索结果 · Enter 定位 / Esc 返回", &results)?
            .map(|index| results[index].to_owned()),
    )
}
pub fn choose(screen: &mut Screen, title: &str, results: &[&str]) -> Result<Option<usize>> {
    ensure!(!results.is_empty(), "未找到匹配项");
    let mut pos = 0usize;
    loop {
        let mut hits = vec![];
        screen.draw(|frame| {
            let area = popup(frame, 110, 24, title);
            let count = area.height as usize;
            let start = (pos + 1).saturating_sub(count);
            for (offset, path) in results.iter().skip(start).take(count).enumerate() {
                let index = start + offset;
                let rect = row(area, offset as u16);
                frame.render_widget(
                    Paragraph::new(*path).style(if index == pos { HOT } else { Style::default() }),
                    rect,
                );
                hits.push((rect, index));
            }
        })?;
        let action = match read()? {
            Event::Key(key) => key_name(key),
            Event::Mouse(mouse) => match mouse.kind {
                Mouse::ScrollUp => "k".into(),
                Mouse::ScrollDown => "j".into(),
                Mouse::Down(Button::Left) => {
                    if let Some((_, index)) = hits
                        .iter()
                        .find(|(area, _)| area.contains((mouse.column, mouse.row).into()))
                    {
                        pos = *index;
                        "Enter".into()
                    } else {
                        continue;
                    }
                }
                _ => continue,
            },
            _ => continue,
        };
        match action.as_str() {
            "k" | "Up" => pos = pos.saturating_sub(1),
            "j" | "Down" => pos = (pos + 1).min(results.len() - 1),
            "Enter" => return Ok(Some(pos)),
            "q" | "Esc" => return Ok(None),
            _ => {}
        }
    }
}
fn is_log(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".log")
        || lower.contains(".log.")
        || matches!(lower.as_str(), "syslog" | "messages")
}
fn valid(name: &str) -> bool {
    !name.is_empty()
        && clean(name) == name
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.ends_with([' ', '.'])
        && !std::path::Path::new(name).is_absolute()
        && !matches!(
            name.split('.')
                .next()
                .unwrap_or("")
                .trim()
                .to_uppercase()
                .as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "CONIN$"
                | "CONOUT$"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
}
fn join(side: usize, dir: &str, name: &str) -> String {
    if side == 0 {
        Path::new(dir).join(name).to_string_lossy().into_owned()
    } else if name.starts_with('/') {
        name.into()
    } else {
        format!("{}/{name}", dir.trim_end_matches('/'))
    }
}
fn parent(side: usize, dir: &str) -> String {
    if side == 0 {
        Path::new(dir)
            .parent()
            .unwrap_or(Path::new(dir))
            .to_string_lossy()
            .into_owned()
    } else {
        let up = dir
            .trim_end_matches('/')
            .rsplit_once('/')
            .map(|pair| pair.0)
            .unwrap_or("");
        if up.is_empty() { "/".into() } else { up.into() }
    }
}
pub fn dropped(text: &str) -> Vec<PathBuf> {
    let mut result = vec![];
    let mut rest = text.trim();
    while !rest.is_empty() {
        let name;
        if rest.starts_with(['"', '\'']) {
            let Some((part, after)) = rest[1..].split_once(&rest[..1]) else {
                return vec![];
            };
            name = part;
            rest = after.trim_start()
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            name = &rest[..end];
            rest = rest[end..].trim_start()
        }
        if !Path::new(name).is_absolute()
            || name.as_bytes().get(1) != Some(&b':')
            || clean(name) != name
        {
            return vec![];
        }
        result.push(PathBuf::from(name))
    }
    result
}
fn idle_limit() -> Duration {
    Duration::from_secs(
        env::var("EASYSSH_TRANSFER_TIMEOUT")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(30) as u64,
    )
}

async fn bounded<T>(op: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(idle_limit(), op)
        .await
        .context("文件操作超时")?
}

async fn transfer_io<T>(
    op: impl Future<Output = io::Result<T>>,
    limit: Duration,
    mut cancel: impl FnMut() -> Result<bool>,
) -> Result<T> {
    tokio::pin!(op);
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    loop {
        if cancel()? {
            bail!("已取消");
        }
        tokio::select! {
            result = &mut op => return Ok(result?),
            _ = &mut deadline => bail!("传输超时"),
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
    }
}
fn cancelled() -> Result<bool> {
    Ok(event::poll(Duration::ZERO)?
        && matches!(event::read()?, Event::Key(key) if key.code == Key::Esc && key.kind != event::KeyEventKind::Release))
}

pub(crate) struct Ftp {
    pending_reply: bool,
    stream: BufReader<TcpStream>,
    host: Host,
    proxy_secret: String,
}
impl Ftp {
    async fn reply(&mut self) -> Result<(u16, String)> {
        let reply = bounded(self.read_reply()).await?;
        // A preliminary reply still has a completion reply outstanding.
        self.pending_reply = reply.0 < 200;
        Ok(reply)
    }
    async fn read_reply(&mut self) -> Result<(u16, String)> {
        let mut line = String::new();
        self.stream.read_line(&mut line).await?;
        let code: u16 = line.get(..3).context("FTP 已断开")?.parse()?;
        if line.as_bytes().get(3) == Some(&b'-') {
            loop {
                line.clear();
                ensure!(self.stream.read_line(&mut line).await? > 0, "FTP 已断开");
                if line.starts_with(&format!("{code} ")) {
                    break;
                }
            }
        }
        Ok((code, line))
    }
    async fn command(&mut self, request: &str) -> Result<(u16, String)> {
        ensure!(!self.pending_reply, "FTP 响应未完成，请重新连接");
        ensure!(clean(request) == request, "无效 FTP 参数");
        self.pending_reply = true;
        tokio::time::timeout(
            idle_limit(),
            self.stream
                .get_mut()
                .write_all(format!("{request}\r\n").as_bytes()),
        )
        .await
        .context("FTP 命令写入超时")??;
        self.reply().await
    }
    async fn ok(&mut self, request: &str) -> Result<String> {
        let (code, line) = self.command(request).await?;
        ensure!(code < 400, "FTP 请求失败 ({code})");
        Ok(line)
    }
    async fn data(&mut self, command: &str) -> Result<TcpStream> {
        let (code, line) = self.command("EPSV").await?;
        let port = if code == 229 {
            line.split('|').nth(3).context("EPSV")?.parse()?
        } else {
            let pasv = self.ok("PASV").await?;
            let values = pasv
                .split('(')
                .nth(1)
                .context("PASV")?
                .split(')')
                .next()
                .unwrap_or("")
                .split(',')
                .map(|byte| byte.trim().parse::<u8>())
                .collect::<std::result::Result<Vec<_>, _>>()?;
            ensure!(values.len() == 6, "无效 PASV");
            u16::from_be_bytes([values[4], values[5]])
        };
        let socket = bounded(async {
            Ok(if self.host.proxy.is_empty() {
                TcpStream::connect((self.host.host.as_str(), port)).await?
            } else {
                network::dial_data(&self.host, &self.proxy_secret, port).await?
            })
        })
        .await?;
        let (code, _) = self.command(command).await?;
        ensure!(matches!(code, 125 | 150), "FTP 数据请求失败 ({code})");
        Ok(socket)
    }
    async fn finish(&mut self) -> Result<()> {
        let (code, _) = self.reply().await?;
        ensure!(matches!(code, 226 | 250), "FTP 传输失败 ({code})");
        Ok(())
    }
    async fn list(&mut self, dir: &str) -> Result<Vec<Entry>> {
        let mut socket = self.data(&format!("MLSD {dir}")).await?;
        let mut data = String::new();
        tokio::time::timeout(idle_limit(), socket.read_to_string(&mut data))
            .await
            .context("FTP 读取目录超时")??;
        self.finish().await?;
        let mut entries = vec![];
        for line in data.lines() {
            let Some((facts, name)) = line.split_once(' ') else {
                continue;
            };
            let mut entry = Entry {
                name: name.into(),
                blocked: true,
                ..Default::default()
            };
            for fact in facts.to_ascii_lowercase().split(';') {
                match fact {
                    "type=dir" => {
                        entry.dir = true;
                        entry.blocked = false
                    }
                    "type=file" => entry.blocked = false,
                    _ => {
                        if let Some(size) = fact.strip_prefix("size=") {
                            entry.size = size.parse().unwrap_or(0)
                        }
                    }
                }
            }
            if !matches!(name, "." | "..") {
                entries.push(entry)
            }
        }
        Ok(entries)
    }
}
enum Remote {
    Sftp(SftpSession),
    Ftp(Box<Ftp>),
}
pub(crate) async fn ftp_login(
    host: &Host,
    socket: TcpStream,
    password: &str,
    proxy_secret: String,
) -> Result<Ftp> {
    let mut ftp = Ftp {
        pending_reply: true,
        stream: BufReader::new(socket),
        host: host.clone(),
        proxy_secret,
    };
    ensure!(ftp.reply().await?.0 == 220, "FTP 服务不可用");
    let (code, _) = ftp.command(&format!("USER {}", host.user)).await?;
    if code == 331 {
        ensure!(
            ftp.command(&format!("PASS {password}")).await?.0 == 230,
            "FTP 登录失败"
        )
    } else {
        ensure!(code == 230, "FTP 登录失败");
        ensure!(
            !host.setup_login,
            "服务器没有验证密码，未创建 Bitwarden 条目"
        );
    };
    Ok(ftp)
}
pub(crate) async fn ftp(
    host: &Host,
    peer: &str,
    mut ftp: Ftp,
    upload: Vec<PathBuf>,
    screen: Screen,
) -> Result<String> {
    ftp.ok("TYPE I").await?;
    let home = ftp
        .ok("PWD")
        .await?
        .split('"')
        .nth(1)
        .context("无法读取远程目录")?
        .to_owned();
    browse(
        host,
        peer,
        Remote::Ftp(Box::new(ftp)),
        home.clone(),
        upload,
        None,
        screen,
    )
    .await?;
    Ok(home)
}
pub async fn home(client: &network::Session) -> Result<String> {
    let channel = client.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    Ok(SftpSession::new(channel.into_stream())
        .await?
        .canonicalize(".")
        .await?)
}
pub async fn sftp(
    host: &Host,
    peer: &str,
    client: &network::Session,
    drop: Vec<PathBuf>,
    screen: Screen,
) -> Result<String> {
    let channel = client.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    let files = SftpSession::new(channel.into_stream()).await?;
    files.set_timeout(idle_limit().as_secs());
    let home = files.canonicalize(".").await?;
    browse(
        host,
        peer,
        Remote::Sftp(files),
        home.clone(),
        drop,
        Some(client),
        screen,
    )
    .await?;
    Ok(home)
}
impl Remote {
    async fn text(&mut self, side: usize, path: &str) -> Result<String> {
        let limit = editor::LIMIT as u64;
        let reader: Box<dyn AsyncRead + Unpin> = if side == 0 {
            ensure!(fs::symlink_metadata(path)?.is_file(), "仅支持普通文件");
            Box::new(tokio::fs::File::open(path).await?)
        } else {
            match self {
                Self::Sftp(files) => {
                    ensure!(
                        files.symlink_metadata(path).await?.is_regular(),
                        "仅支持普通文件"
                    );
                    Box::new(files.open(path).await?)
                }
                Self::Ftp(ftp) => {
                    let size = ftp.ok(&format!("SIZE {path}")).await?;
                    ensure!(
                        size.split_whitespace()
                            .nth(1)
                            .context("FTP SIZE")?
                            .parse::<u64>()?
                            <= limit,
                        "文件超过 1 MiB"
                    );
                    Box::new(ftp.data(&format!("RETR {path}")).await?)
                }
            }
        };
        let mut bytes = vec![];
        tokio::time::timeout(idle_limit(), reader.take(limit + 1).read_to_end(&mut bytes))
            .await
            .context("读取文件超时")??;
        if side == 1
            && let Self::Ftp(ftp) = self
        {
            ftp.finish().await?
        }
        ensure!(bytes.len() <= editor::LIMIT, "文件超过 1 MiB");
        ensure!(!bytes.contains(&0), "不支持二进制文件");
        String::from_utf8(bytes).context("仅支持 UTF-8 文本")
    }
    async fn save_text(
        &mut self,
        side: usize,
        path: &str,
        original: &str,
        content: &str,
    ) -> Result<String> {
        let dir = parent(side, path);
        let token = uuid::Uuid::new_v4();
        let tmp = join(side, &dir, &format!(".easyssh-{token}.tmp"));

        let mut writer: Box<dyn AsyncWrite + Unpin> = if side == 0 {
            Box::new(tokio::fs::File::create_new(&tmp).await?)
        } else {
            match self {
                Self::Ftp(ftp) => Box::new(ftp.data(&format!("STOR {tmp}")).await?),
                Self::Sftp(files) => {
                    let attrs = russh_sftp::protocol::FileAttributes {
                        permissions: Some(
                            files
                                .symlink_metadata(path)
                                .await?
                                .permissions
                                .unwrap_or(0o600)
                                & 0o777,
                        ),
                        ..Default::default()
                    };
                    let handle = files
                        .open_with_flags(
                            &tmp,
                            OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE,
                        )
                        .await?;
                    if let Err(error) = files.set_metadata(&tmp, attrs).await {
                        drop(handle);
                        let _ = files.remove_file(&tmp).await;
                        return Err(error.into());
                    }
                    Box::new(handle)
                }
            }
        };
        let result: Result<String> = async {
            bounded(async {
                writer.write_all(content.as_bytes()).await?;
                writer.shutdown().await?;
                Ok(())
            })
            .await?;
            drop(writer);
            if side == 1
                && let Self::Ftp(ftp) = self
            {
                ftp.finish().await?
            }
            ensure!(
                self.text(side, path).await? == original,
                "文件已在外部更改，未覆盖"
            );
            let warning = self.install(side, &tmp, path, true).await?;
            Ok(warning.unwrap_or_else(|| "文件已保存".into()))
        }
        .await;
        if result.is_err() {
            let _ = self.change(side, "delete", &tmp, "").await;
        }
        result
    }
    // Once installed, a leftover backup is a warning, not a failed save.
    async fn install(
        &mut self,
        side: usize,
        tmp: &str,
        path: &str,
        replace: bool,
    ) -> Result<Option<String>> {
        if side == 0 || !replace {
            self.change(side, "rename", tmp, path).await?;
            return Ok(None);
        }
        let backup = join(
            side,
            &parent(side, path),
            &format!(".easyssh-{}.bak", uuid::Uuid::new_v4()),
        );
        self.change(side, "rename", path, &backup).await?;
        if let Err(error) = self.change(side, "rename", tmp, path).await {
            self.change(side, "rename", &backup, path)
                .await
                .with_context(|| format!("恢复失败，原文件位于 {backup}"))?;
            return Err(error);
        }
        Ok(self
            .change(side, "delete", &backup, "")
            .await
            .err()
            .map(|_| format!("已保存，备份未删除：{backup}")))
    }
    async fn delete_plan(&mut self, side: usize, pane: &Pane) -> Result<Vec<(String, bool, u64)>> {
        let roots = pane.selection();
        let current = self.list(side, &pane.dir).await?;
        let mut queue = vec![];
        for root in roots {
            let entry = current
                .iter()
                .find(|entry| entry.name == root.name && entry.dir == root.dir && !entry.blocked)
                .context("选择已变化或含链接，请刷新")?;
            queue.push((join(side, &pane.dir, &entry.name), entry.clone(), 0));
        }
        let mut result = vec![];
        while let Some((path, entry, depth)) = queue.pop() {
            ensure!(
                !entry.blocked,
                "目录包含链接或不支持的名称，未删除 · {path}"
            );
            ensure!(
                depth < 128 && result.len() < 100000,
                "目录过深或超过十万项，未删除"
            );
            if entry.dir {
                for child in self.list(side, &path).await? {
                    queue.push((join(side, &path, &child.name), child, depth + 1));
                }
            }
            result.push((path, entry.dir, entry.size));
        }
        Ok(result)
    }
    async fn confirm_delete(
        &mut self,
        screen: &mut Screen,
        side: usize,
        pane: &Pane,
    ) -> Result<Option<Vec<(String, bool, u64)>>> {
        let selected = pane.selection();
        if selected.is_empty() {
            return Ok(None);
        }
        let target = if side == 0 { "本地" } else { "远程" };
        let names = selected
            .iter()
            .take(3)
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>()
            .join("、");
        if dialog(
            screen,
            "永久删除",
            &format!("{target} · {} 项 · {names}\n{}", selected.len(), pane.dir),
            None,
        )?
        .is_none()
        {
            return Ok(None);
        }
        let plan = self.delete_plan(side, pane).await?;
        let dirs = plan.iter().filter(|entry| entry.1).count();
        if dirs > 0 {
            let message = format!(
                "{target} · 将永久删除 {dirs} 个目录和 {} 个文件，无法撤销。\n{names}\n输入 DELETE 再按 Enter 确认",
                plan.len() - dirs
            );
            if dialog(screen, "二次确认 · 递归删除", &message, Some(String::new()))?.as_deref()
                != Some("DELETE")
            {
                return Ok(None);
            }
            ensure!(
                plan == self.delete_plan(side, pane).await?,
                "目录已变化，请重新确认"
            );
        }
        Ok(Some(plan))
    }
    async fn list(&mut self, side: usize, dir: &str) -> Result<Vec<Entry>> {
        ensure!(clean(dir) == dir, "无效目录");
        let mut items = if side == 0 {
            let mut entries = vec![];
            for file in fs::read_dir(dir)? {
                let file = file?;
                let meta = file.metadata()?;
                let Ok(name) = file.file_name().into_string() else {
                    continue;
                };
                entries.push(Entry {
                    name,
                    dir: meta.is_dir(),
                    size: meta.len(),
                    blocked: std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0,
                })
            }
            entries
        } else {
            match self {
                Self::Sftp(files) => files
                    .read_dir(dir)
                    .await?
                    .map(|file| {
                        let meta = file.metadata();
                        Entry {
                            name: file.file_name(),
                            dir: meta.is_dir(),
                            size: meta.len(),
                            blocked: meta.is_symlink(),
                        }
                    })
                    .collect(),
                Self::Ftp(ftp) => ftp.list(dir).await?,
            }
        };
        items.retain(|entry| !matches!(entry.name.as_str(), "." | ".."));
        for entry in &mut items {
            entry.blocked |= !valid(&entry.name)
        }
        items.sort_by_cached_key(|entry| (!entry.dir, entry.name.to_lowercase()));
        Ok(items)
    }
    async fn change(&mut self, side: usize, op: &str, name: &str, target: &str) -> Result<()> {
        if side == 0 {
            match op {
                "mkdir" => fs::create_dir(name)?,
                "rmdir" => fs::remove_dir(name)?,
                "delete" => fs::remove_file(name)?,
                "rename" => fs::rename(name, target)?,
                _ => {
                    fs::File::create_new(name)?;
                }
            }
        } else {
            match self {
                Self::Sftp(files) => match op {
                    "mkdir" => files.create_dir(name).await?,
                    "rmdir" => files.remove_dir(name).await?,
                    "delete" => files.remove_file(name).await?,
                    "rename" => files.rename(name, target).await?,
                    _ => {
                        files
                            .open_with_flags(
                                name,
                                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                            )
                            .await?
                            .shutdown()
                            .await?
                    }
                },
                Self::Ftp(ftp) => {
                    let cmd = match op {
                        "mkdir" => "MKD",
                        "rmdir" => "RMD",
                        "delete" => "DELE",
                        "rename" => "RNFR",
                        _ => "STOR",
                    };
                    if cmd == "STOR" {
                        ftp.data(&format!("STOR {name}")).await?.shutdown().await?;
                        ftp.finish().await?
                    } else {
                        ftp.ok(&format!("{cmd} {name}")).await?;
                        if cmd == "RNFR" {
                            ftp.ok(&format!("RNTO {target}")).await?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
    async fn copy_file(
        &mut self,
        screen: &mut Screen,
        side: usize,
        source: &str,
        dest: &str,
        entry: &Entry,
    ) -> Result<()> {
        let mut reader: Box<dyn AsyncRead + Unpin> = if side == 0 {
            Box::new(tokio::fs::File::open(source).await?)
        } else {
            match self {
                Self::Ftp(ftp) => Box::new(ftp.data(&format!("RETR {source}")).await?),
                Self::Sftp(files) => Box::new(files.open(source).await?),
            }
        };
        let mut writer: Box<dyn AsyncWrite + Unpin> = if side == 1 {
            Box::new(tokio::fs::File::create_new(dest).await?)
        } else {
            match self {
                Self::Ftp(ftp) => Box::new(ftp.data(&format!("STOR {dest}")).await?),
                Self::Sftp(files) => Box::new(
                    files
                        .open_with_flags(
                            dest,
                            OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE,
                        )
                        .await?,
                ),
            }
        };
        let mut bytes = vec![0; 65536];
        let mut sent = 0u64;
        let start = Instant::now();
        let mut previous = None;
        let limit = idle_limit();
        let result: Result<()> = async {
            loop {
                let len = transfer_io(reader.read(&mut bytes), limit, cancelled).await?;
                if len == 0 {
                    break;
                }
                let mut offset = 0;
                while offset < len {
                    let written =
                        transfer_io(writer.write(&bytes[offset..len]), limit, cancelled).await?;
                    ensure!(written > 0, "写入中断");
                    offset += written;
                }
                sent += len as u64;
                if previous.is_none_or(|time: Instant| time.elapsed() > Duration::from_millis(100))
                {
                    previous = Some(Instant::now());
                    screen.draw(|frame| {
                        let area = popup(frame, 62, 6, "传输中 · Esc 取消");
                        frame.render_widget(format!("  {}", entry.name), row(area, 0));
                        frame.render_widget(
                            ratatui::widgets::Gauge::default()
                                .ratio((sent as f64 / entry.size.max(1) as f64).min(1.))
                                .gauge_style(HOT),
                            row(area, 2),
                        );
                        frame.render_widget(
                            format!(
                                "  {:.1} MB/s",
                                sent as f64 / start.elapsed().as_secs_f64() / 1048576.
                            )
                            .fg(DIM),
                            row(area, 3),
                        );
                    })?;
                }
            }
            transfer_io(writer.shutdown(), limit, cancelled).await
        }
        .await;
        drop(writer);
        drop(reader);
        if let Self::Ftp(ftp) = self {
            if result.is_ok() {
                ftp.finish().await?;
            } else {
                // Do not wait another full idle period after cancellation.
                let _ = tokio::time::timeout(Duration::from_secs(1), ftp.finish()).await;
            }
        }
        result?;
        ensure!(sent == entry.size, "文件大小发生变化");
        Ok(())
    }
    async fn transfer(
        &mut self,
        screen: &mut Screen,
        side: usize,
        mut queue: Vec<(String, String, Entry)>,
        overwrite: bool,
    ) -> Result<String> {
        let mut done = 0usize;
        let mut warnings = vec![];
        while let Some((source, dest, entry)) = queue.pop() {
            let result: Result<()> = async {
                ensure!(!entry.blocked && valid(&entry.name), "不支持链接或该文件名");
                let to = 1 - side;
                let target = join(to, &dest, &entry.name);
                let other = self
                    .list(to, &dest)
                    .await?
                    .into_iter()
                    .find(|item| item.name.to_lowercase() == entry.name.to_lowercase());
                if let Some(old) = &other {
                    ensure!(
                        overwrite && !old.blocked && old.dir == entry.dir && old.name == entry.name,
                        "目标已存在或类型冲突 · {}",
                        entry.name
                    )
                }
                if entry.dir {
                    let children = self.list(side, &source).await?;
                    if other.is_none() {
                        self.change(to, "mkdir", &target, "").await?
                    }
                    for child in children {
                        queue.push((join(side, &source, &child.name), target.clone(), child))
                    }
                    return Ok(());
                }
                let tmp = join(
                    to,
                    &dest,
                    &format!(".easyssh-{}.part", uuid::Uuid::new_v4()),
                );
                let result = async {
                    self.copy_file(screen, side, &source, &tmp, &entry).await?;
                    self.install(to, &tmp, &target, other.is_some()).await
                }
                .await;
                match result {
                    Ok(warning) => {
                        done += 1;
                        warnings.extend(warning);
                    }
                    Err(error) => {
                        let _ = self.change(to, "delete", &tmp, "").await;
                        return Err(error);
                    }
                }
                Ok(())
            }
            .await;
            if let Err(error) = result {
                let message = format!(
                    "完成 {done} 个文件 · 待处理 {} 项 · {error} · {}",
                    queue.len(),
                    entry.name
                );
                if matches!(self, Self::Ftp(ftp) if ftp.pending_reply) {
                    bail!("{message} · FTP 需重新连接");
                }
                if error.to_string() == "已取消"
                    || dialog(screen, "传输中断 · 重试当前项？", &message, None)?.is_none()
                {
                    return Ok(message);
                }
                queue.push((source, dest, entry));
            }
        }
        Ok(format!("传输完成 · {done} 个文件 {}", warnings.join(" ")))
    }
}

#[tokio::test]
async fn stalled_transfer_can_be_cancelled_or_time_out() {
    let stalled = std::future::pending::<io::Result<usize>>;
    let mut polls = 0;
    let err = transfer_io(stalled(), Duration::from_secs(1), || {
        polls += 1;
        Ok(polls > 1)
    })
    .await
    .unwrap_err();
    assert_eq!(err.to_string(), "已取消");
    let err = transfer_io(stalled(), Duration::from_millis(5), || Ok(false))
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "传输超时");
}
