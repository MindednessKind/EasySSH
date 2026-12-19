use super::{ui::*, *};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use zeroize::Zeroize;

pub struct Wait<'a> {
    pub screen: Option<&'a mut Screen>,
    pub deadline: Option<Instant>,
}

impl<'a> Wait<'a> {
    pub fn new(screen: Option<&'a mut Screen>) -> Self {
        Self {
            screen,
            deadline: None,
        }
    }
    pub fn progress(&mut self, stage: &str, elapsed: Duration) -> Result<()> {
        if let Some(screen) = self.screen.as_deref_mut() {
            screen.draw(|frame| {
                let area = popup(frame, 62, 6, "Bitwarden");
                frame.render_widget(
                    format!("  {stage}…  {} 秒", elapsed.as_secs()).cyan(),
                    row(area, 1),
                );
                frame.render_widget("  Esc 取消", row(area, 2));
            })?;
        }
        Ok(())
    }

    pub fn run(
        &mut self,
        cmd: &mut std::process::Command,
        stage: &str,
        failure: &str,
    ) -> Result<Zeroizing<Vec<u8>>> {
        self.run_until(cmd, stage, failure, Duration::from_secs(30), None)
    }

    pub(crate) fn run_until(
        &mut self,
        cmd: &mut std::process::Command,
        stage: &str,
        failure: &str,
        limit: Duration,
        input: Option<Zeroizing<String>>,
    ) -> Result<Zeroizing<Vec<u8>>> {
        use std::{io::Read, process::Stdio};
        self.progress(stage, Duration::ZERO)?;
        let start = Instant::now();
        let end = start + limit;
        let deadline = self.deadline.map_or(end, |d| d.min(end));
        ensure!(Instant::now() < deadline, "Bitwarden {stage}超时");
        let mut child = cmd
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .context("无法启动 Bitwarden CLI")?;
        let mut pipe = child.stdout.take().expect("piped stdout");
        // Drain concurrently: a vault listing can exceed the Windows pipe buffer.
        let result = (|| -> Result<_> {
            let writer = if let Some(input) = input {
                let mut stdin = child.stdin.take().context("未打开 CLI 输入管道")?;
                Some(std::thread::Builder::new().spawn(move || stdin.write_all(input.as_bytes()))?)
            } else {
                None
            };
            let reader = std::thread::Builder::new().spawn(move || -> io::Result<_> {
                let mut bytes = Zeroizing::new(Vec::new());
                pipe.read_to_end(&mut bytes)?;
                Ok(bytes)
            })?;

            let mut shown = 0;
            loop {
                let now = Instant::now();
                let elapsed = now.duration_since(start);
                ensure!(
                    now < deadline,
                    "Bitwarden {stage}超时，请检查 CLI 或网络后重试"
                );
                if let Some(status) = child.try_wait()? {
                    ensure!(status.success(), "{failure}");
                    if reader.is_finished() && writer.as_ref().is_none_or(|w| w.is_finished()) {
                        if let Some(w) = writer {
                            w.join().map_err(|_| anyhow::anyhow!("CLI 输入中断"))??;
                        }
                        return Ok(reader
                            .join()
                            .map_err(|_| anyhow::anyhow!("Bitwarden 输出读取中断"))??);
                    }
                }
                if elapsed.as_secs() != shown {
                    shown = elapsed.as_secs();
                    self.progress(stage, elapsed)?;
                }
                let tick = Duration::from_millis(40)
                    .min(deadline.saturating_duration_since(Instant::now()));
                if self.screen.is_none() {
                    std::thread::sleep(tick);
                } else if event::poll(tick)?
                    && let Event::Key(key) = event::read()?
                    && key.kind != event::KeyEventKind::Release
                    && matches!(key_name(key).as_str(), "Esc" | "Ctrl+C")
                {
                    bail!("已取消 Bitwarden 操作");
                }
            }
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

#[test]
fn cli_wait_bounds_and_drains_stdout() -> Result<()> {
    let shell = PathBuf::from(env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut wait = Wait::new(None);
    let output = wait.run(
        std::process::Command::new(&shell).args([
            "-NoProfile",
            "-Command",
            "[Console]::Write(('a' * 262144))",
        ]),
        "读取测试",
        "测试失败",
    )?;
    assert_eq!(output.len(), 262144);
    let start = Instant::now();
    wait.deadline = Some(start + Duration::from_millis(250));
    let error = wait
        .run_until(
            std::process::Command::new(shell).args([
                "-NoProfile",
                "-Command",
                "Start-Sleep -Seconds 20",
            ]),
            "同步测试",
            "测试失败",
            Duration::from_secs(15),
            None,
        )
        .unwrap_err();
    assert!(error.to_string().contains("超时"));
    assert!(start.elapsed() < Duration::from_secs(5));
    let expired = wait
        .run(
            &mut std::process::Command::new("missing-test-command"),
            "读取",
            "失败",
        )
        .unwrap_err();
    assert!(expired.to_string().contains("超时"));
    Ok(())
}

const FILE: &str = "bitwarden.local.enc";

fn normalize(value: &str) -> Result<String> {
    let value = value.trim();
    ensure!(
        value.starts_with("https://")
            && !value.contains(['\\', '@', '?', '#'])
            && !value.chars().any(char::is_whitespace)
            && clean(value) == value,
        "请输入 HTTPS 根地址，不含账号、查询或片段"
    );
    let url = url::Url::parse(value).context("服务器地址无效")?;
    ensure!(
        url.has_host() && url.port() != Some(0) && !value[8..].starts_with('/'),
        "服务器地址无效"
    );
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Status {
    server_url: Option<String>,
    user_email: Option<String>,
    status: String,
}
impl Status {
    fn server(&self) -> Result<String> {
        normalize(
            self.server_url
                .as_deref()
                .unwrap_or("https://vault.bitwarden.com"),
        )
    }
    fn logged_in(&self) -> bool {
        matches!(self.status.as_str(), "locked" | "unlocked")
    }
}
pub fn command(binary: &Path, profile: Option<&Path>) -> std::process::Command {
    let mut cmd = std::process::Command::new(binary);
    if let Some(path) = profile {
        cmd.env("BITWARDENCLI_APPDATA_DIR", path)
            .env_remove("BW_SESSION");
    }
    cmd
}

#[derive(Serialize, Deserialize)]
pub struct Credentials {
    #[serde(default)]
    server: String,
    #[serde(default)]
    isolated: bool,
    email: String,
    password: String,
    binary: PathBuf,
    digest: String,
}
impl Drop for Credentials {
    fn drop(&mut self) {
        self.password.zeroize();
        self.email.zeroize()
    }
}
fn fingerprint(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
fn checked_status(binary: &Path, profile: Option<&Path>, wait: &mut Wait<'_>) -> Result<Status> {
    let bytes = wait.run(
        command(binary, profile).args(["status", "--nointeraction"]),
        "检查登录状态",
        "无法读取 Bitwarden 登录状态",
    )?;
    Ok(serde_json::from_slice(&bytes)?)
}
impl Credentials {
    pub fn scope(&self) -> String {
        format!(
            "{}\n{}\n{}",
            self.server,
            self.email.to_ascii_lowercase(),
            self.isolated
        )
    }
    pub fn profile(&self) -> Option<PathBuf> {
        self.isolated.then(|| {
            root().join("bw-profiles").join(format!(
                "{:x}",
                Sha256::digest(format!(
                    "{}\n{}",
                    self.server,
                    self.email.to_ascii_lowercase()
                ))
            ))
        })
    }
    fn login(&self, screen: &mut Screen) -> Result<()> {
        let Some(path) = self.profile() else {
            return Ok(());
        };
        fs::create_dir_all(&path)?;
        let exe = &self.binary;
        let mut wait = Wait::new(Some(screen));
        let state = checked_status(exe, Some(&path), &mut wait)?;
        if state.logged_in() {
            return Ok(());
        }
        ensure!(state.status == "unauthenticated", "CLI 登录状态异常");
        if state.server()? != self.server {
            wait.run(
                command(exe, Some(&path)).args([
                    "config",
                    "server",
                    &self.server,
                    "--nointeraction",
                ]),
                "配置服务器",
                "无法配置服务器，请检查地址和证书",
            )?;
            ensure!(
                checked_status(exe, Some(&path), &mut wait)?.server()? == self.server,
                "无法确认服务器配置，请检查地址和证书"
            );
        }
        screen.clear()?;
        crossterm::terminal::disable_raw_mode()?;
        println!("Bitwarden · {} · 请按官方 CLI 提示完成认证", self.server);
        let mut cmd = command(exe, Some(&path));
        cmd.args(["login", &self.email, "--quiet"]);
        if !self.password.is_empty() {
            cmd.args(["--passwordenv", "EASYSSH_UNLOCK"])
                .env("EASYSSH_UNLOCK", &self.password);
        }
        let result = cmd.status();
        crossterm::terminal::enable_raw_mode()?;
        screen.clear()?;
        ensure!(result?.success(), "登录失败，请检查服务器、证书和账号验证");
        Ok(())
    }
    pub fn check(&self, binary: &Path, wait: &mut Wait<'_>) -> Result<()> {
        wait.progress("校验 bw.exe", Duration::ZERO)?;
        ensure!(
            self.binary == binary && self.digest == fingerprint(binary)?,
            "bw.exe 路径或版本已变化，请在 F2 → B 核对并重新保存"
        );
        let state = checked_status(binary, self.profile().as_deref(), wait)?;
        ensure!(state.logged_in(), "请在 F2 → B 登录 Bitwarden");
        ensure!(
            !self.server.is_empty() && self.server == state.server()?,
            "请在 F2 → B 重新确认 Bitwarden 服务器并保存"
        );
        ensure!(
            state
                .user_email
                .is_some_and(|email| self.email.eq_ignore_ascii_case(&email)),
            "Bitwarden 登录账号与保存账号不一致，请检查 F2 → B"
        );
        Ok(())
    }
    pub fn master(mut self) -> Option<Zeroizing<String>> {
        (!self.password.is_empty()).then(|| Zeroizing::new(std::mem::take(&mut self.password)))
    }
    fn store(&self, folder: &Path) -> Result<()> {
        let bytes = Zeroizing::new(serde_json::to_vec(self)?);
        let protected = vault::windows_key(&bytes, true)?;
        save(&folder.join(FILE), &*protected)
    }
}
pub fn load(folder: &Path) -> Result<Option<Credentials>> {
    let path = folder.join(FILE);
    if !path.try_exists()? {
        return Ok(None);
    }
    let encrypted: Vec<u8> = serde_json::from_slice(&fs::read(path)?)?;
    let bytes = vault::windows_key(&encrypted, false)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}
pub fn settings(screen: &mut Screen) -> Result<()> {
    let folder = root();
    let saved = folder.join(FILE).try_exists()?;
    let binary = network::bw_path();
    let mut note = String::new();
    let default = match binary
        .as_deref()
        .map(|exe| checked_status(exe, None, &mut Wait::new(Some(screen))))
    {
        Some(Ok(state)) => state,
        Some(Err(error)) => {
            note = error.to_string();
            Status::default()
        }
        None => {
            note = "PATH 中未找到 bw.exe".into();
            Status::default()
        }
    };
    let previous = load(&folder)?;
    let mut email = previous
        .as_ref()
        .map(|item| item.email.clone())
        .or_else(|| default.user_email.clone())
        .unwrap_or_default();
    let mut server = previous
        .as_ref()
        .map(|item| item.server.clone())
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| default.server().unwrap_or_default());
    let mut password = Zeroizing::new(String::new());
    let mut focus = 0usize;
    let mut last_focus = 0;
    let mut caret = Input::default();
    loop {
        if focus != last_focus {
            caret = Input::default();
            last_focus = focus;
        }
        let mut hits = vec![];
        screen.draw(|frame| {
            let area = popup(frame, 88, 16, "Bitwarden · 服务器与账号");
            frame.render_widget(
                format!(
                    "  {}",
                    binary
                        .as_deref()
                        .map_or_else(|| "不可用".into(), |path| path.display().to_string())
                )
                .fg(DIM),
                row(area, 0),
            );
            for (index, (title, value)) in [
                ("服务器", clean(&server)),
                ("账号", clean(&email)),
                ("主密码", masked(&password)),
            ]
            .into_iter()
            .enumerate()
            {
                let rect = row(area, 2 + index as u16 * 2);
                let [label, field] =
                    Layout::horizontal([Constraint::Length(12), Constraint::Min(0)]).areas(rect);
                frame.render_widget(
                    format!("  {title}").fg(if focus == index { ACCENT } else { DIM }),
                    label,
                );
                if focus == index {
                    caret.input_line(frame, field, &value);
                } else {
                    frame.render_widget(Paragraph::new(value), field);
                }
                hits.push((rect, index.to_string()));
            }
            frame.render_widget(
                if saved {
                    "  已保存 · 留空主密码并保存将改为手动解锁"
                } else {
                    "  HTTPS 根地址，如 https://vault.example.com · 可留空主密码"
                }
                .cyan(),
                row(area, 8),
            );
            frame.render_widget(
                "  Tab 切换 · Ctrl+U 清空 · 新服务器使用独立 CLI 登录".fg(DIM),
                row(area, 9),
            );
            frame.render_widget(clean(&note).yellow(), row(area, 10));
            hits.extend(buttons(
                frame,
                row(area, area.height.saturating_sub(1)),
                &[("Ctrl+S", "验证并保存"), ("F8", "清除"), ("Esc", "返回")],
            ));
        })?;
        let Some(event) = caret.input_event()? else {
            continue;
        };
        let action = match event {
            Event::Key(key) => key_name(key),
            Event::Mouse(mouse) if mouse.kind == Mouse::Down(Button::Left) => {
                let Some(action) = hit(&hits, mouse.column, mouse.row) else {
                    continue;
                };
                if let Ok(index) = action.parse() {
                    if focus == index {
                        caret.click(mouse.column, mouse.row);
                    } else {
                        last_focus = index;
                        caret.focus_at(mouse.column);
                    }
                    focus = index;
                    continue;
                }
                action
            }
            Event::Paste(_) => String::new(),
            _ => continue,
        };
        match action.as_str() {
            "Esc" | "Ctrl+C" => return Ok(()),
            "Up" | "BackTab" => focus = (focus + 2) % 3,
            "Down" | "Tab" | "Enter" => focus = (focus + 1) % 3,
            "F8" if saved => {
                if files::dialog(
                    screen,
                    "清除 Bitwarden 凭据",
                    "删除 EasySSH 保存的服务器和凭据，恢复默认 CLI。独立 CLI 登录不会注销。",
                    None,
                )?
                .is_some()
                {
                    fs::remove_file(folder.join(FILE))?;
                    network::clear_bw();
                    return Ok(());
                }
            }
            "Ctrl+S" => {
                let Some(exe) = &binary else { continue };
                let endpoint = match normalize(&server) {
                    Ok(url) => url,
                    Err(error) => {
                        note = error.to_string();
                        continue;
                    }
                };
                if !email.contains('@') || email.trim().starts_with('-') {
                    note = String::from("请填写 Bitwarden 登录邮箱");
                    continue;
                }
                if files::dialog(
                    screen,
                    "确认 Bitwarden 服务器与登录",
                    &format!(
                        "{}\n{} · {}\n{}",
                        endpoint,
                        email.trim(),
                        exe.display(),
                        if password.is_empty() {
                            "仅保存服务器和账号"
                        } else {
                            "同时保存主密码 · 当前 Windows 账户可解密"
                        }
                    ),
                    None,
                )?
                .is_none()
                {
                    continue;
                }
                let credentials = Credentials {
                    isolated: !(default.logged_in()
                        && default.server().is_ok_and(|url| url == endpoint)
                        && default
                            .user_email
                            .as_ref()
                            .is_some_and(|user| user.eq_ignore_ascii_case(email.trim()))),
                    server: endpoint,
                    email: email.trim().into(),
                    password: std::mem::take(&mut *password),
                    binary: exe.clone(),
                    digest: fingerprint(exe)?,
                };
                let result = (|| -> Result<()> {
                    credentials.login(screen)?;
                    credentials.check(exe, &mut Wait::new(Some(screen)))?;
                    let session = if credentials.password.is_empty() {
                        None
                    } else {
                        Some(network::unlock_bw(
                            exe,
                            &credentials.password,
                            credentials.profile().as_deref(),
                            &mut Wait::new(Some(screen)),
                        )?)
                    };
                    credentials.store(&folder)?;
                    if let Some(session) = session {
                        network::remember_bw(&session, &credentials.scope())?
                    } else {
                        network::clear_bw()
                    }
                    Ok(())
                })();
                match result {
                    Ok(()) => {
                        return Ok(());
                    }
                    Err(error) => note = error.to_string(),
                }
            }
            _ => {
                if focus == 0 {
                    caret.edit(&mut server, &event)
                } else if focus == 1 {
                    caret.edit(&mut email, &event)
                } else {
                    caret.edit(&mut password, &event)
                }
            }
        }
    }
}

#[test]
fn server_urls() -> Result<()> {
    assert_eq!(
        normalize(" https://Vault.Example.org:8443/bitwarden/ ")?,
        "https://vault.example.org:8443/bitwarden"
    );
    assert_eq!(normalize("https://[::1]:8443/")?, "https://[::1]:8443");
    for invalid in [
        "http://vault.example.org",
        "https://user:password@vault.example.org",
        "https://host/?token=secret",
        "https://host/#fragment",
        "https:///host",
        "https://host:0",
        "file:///vault",
    ] {
        assert!(normalize(invalid).is_err())
    }
    let status: Status = serde_json::from_str(
        r#"{"serverUrl":"https://vault.example.org/","status":"locked","userEmail":"test@example.org"}"#,
    )?;
    assert!(status.logged_in());
    assert_eq!(status.server()?, "https://vault.example.org");
    Ok(())
}
#[test]
fn encrypted_credentials_roundtrip() -> Result<()> {
    let dir = env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&dir)?;
    let item = Credentials {
        server: "https://vault.example.invalid".into(),
        isolated: true,
        email: "test@example.invalid".into(),
        password: uuid::Uuid::new_v4().to_string(),
        binary: PathBuf::from("bw.exe"),
        digest: "fixture".into(),
    };
    item.store(&dir)?;
    let encrypted: Vec<u8> = serde_json::from_slice(&fs::read(dir.join(FILE))?)?;
    for value in [&item.email, &item.password] {
        assert!(
            !encrypted
                .windows(value.len())
                .any(|window| window == value.as_bytes())
        )
    }
    let mut restored = load(&dir)?.unwrap();
    assert_eq!(item.server, restored.server);
    assert_eq!(item.profile(), restored.profile());
    assert_eq!(item.email, restored.email);
    assert!(item.password == restored.password);
    restored.server = "https://another.example.invalid".into();
    assert_ne!(item.scope(), restored.scope());
    assert_ne!(item.profile(), restored.profile());
    let cmd = command(&item.binary, item.profile().as_deref());
    assert!(
        cmd.get_envs()
            .any(|(key, value)| key == "BITWARDENCLI_APPDATA_DIR"
                && value == item.profile().as_deref().map(Path::as_os_str))
    );
    fs::remove_file(dir.join(FILE))?;
    assert!(load(&dir)?.is_none());
    fs::remove_dir(dir)?;
    Ok(())
}
