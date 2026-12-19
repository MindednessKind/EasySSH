use super::{loading::Loading, ui::*, *};
mod enrollment;
use russh::{
    client,
    keys::{self, HashAlg, PublicKey, agent::client::AgentClient},
};
use std::sync::Arc;
use std::sync::{OnceLock, RwLock};
use zeroize::Zeroize;
type BwSession = (String, Zeroizing<String>);
static BW_SESSION: OnceLock<RwLock<Option<BwSession>>> = OnceLock::new();
static NEED_SYNC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub struct CacheGuard;
impl Drop for CacheGuard {
    fn drop(&mut self) {
        clear_bw()
    }
}
pub fn clear_bw() {
    clear_passwords();
    if let Some(cache) = BW_SESSION.get()
        && let Ok(mut token) = cache.write()
    {
        *token = None
    }
}
fn clear_passwords() {
    if let Some(cache) = BW_PASSWORDS.get()
        && let Ok(mut passwords) = cache.lock()
    {
        passwords.clear()
    }
}
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, windows::named_pipe::NamedPipeClient},
    time::{Duration, timeout},
};
pub async fn agent() -> Result<AgentClient<NamedPipeClient>> {
    ensure!(!LOCAL_ONLY, "本地版不使用 SSH Agent");
    Ok(AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await?)
}
fn find_bw(path: &std::ffi::OsStr) -> Option<PathBuf> {
    env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("bw.exe"))
        .find(|path| path.is_file())
}
pub fn bw_path() -> Option<PathBuf> {
    if LOCAL_ONLY {
        return None;
    }
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::{Win32::System::Registry::*, core::w};
    if let Some(path) = env::var_os("PATH").as_deref().and_then(find_bw) {
        return Some(path);
    }
    let mut buffer = vec![0u16; 32768];
    for (root, subkey) in [
        (
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
        ),
        (HKEY_CURRENT_USER, w!("Environment")),
    ] {
        let mut size = (buffer.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                root,
                subkey,
                w!("Path"),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status == 0 && size >= 2 {
            let value = std::ffi::OsString::from_wide(&buffer[..size as usize / 2 - 1]);
            if let Some(path) = find_bw(&value) {
                return Some(path);
            }
        }
    }
    None
}
#[test]
fn cli_path_search() -> Result<()> {
    let dir = env::temp_dir().join(format!("bw test {}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir)?;
    let exe = dir.join("bw.exe");
    fs::File::create_new(&exe)?;
    let paths = env::join_paths([Path::new("."), dir.as_path()])?;
    assert_eq!(find_bw(&paths), Some(exe.clone()));
    fs::remove_file(exe)?;
    fs::remove_dir(dir)?;
    assert!(find_bw(&paths).is_none());
    Ok(())
}
pub fn unlock_bw(
    exe: &Path,
    master: &str,
    profile: Option<&Path>,
    wait: &mut bitwarden::Wait<'_>,
) -> Result<Zeroizing<String>> {
    let bytes = wait.run(
        bitwarden::command(exe, profile)
            .args([
                "unlock",
                "--raw",
                "--nointeraction",
                "--passwordenv",
                "EASYSSH_UNLOCK",
            ])
            .env_remove("BW_SESSION")
            .env("EASYSSH_UNLOCK", master),
        "解锁保险库",
        "解锁失败，请核对 Bitwarden 主密码和 CLI 登录状态",
    )?;
    let token = std::str::from_utf8(&bytes)?.trim();
    ensure!(!token.is_empty(), "Bitwarden 未返回会话");
    Ok(Zeroizing::new(token.to_owned()))
}
pub fn remember_bw(token: &str, scope: &str) -> Result<()> {
    clear_bw();
    *BW_SESSION
        .get_or_init(|| RwLock::new(None))
        .write()
        .map_err(|_| anyhow::anyhow!("Bitwarden 锁状态异常"))? =
        Some((scope.to_owned(), Zeroizing::new(token.to_owned())));
    Ok(())
}
fn bw<T: serde::de::DeserializeOwned>(
    args: &[&str],
    stored: Option<bitwarden::Credentials>,
    sync: bool,
    wait: &mut bitwarden::Wait<'_>,
) -> Result<T> {
    bw_command(args, stored, sync, wait, None)
}
fn bw_command<T: serde::de::DeserializeOwned>(
    args: &[&str],
    stored: Option<bitwarden::Credentials>,
    sync: bool,
    wait: &mut bitwarden::Wait<'_>,
    input: Option<Zeroizing<String>>,
) -> Result<T> {
    let exe = bw_path().context("Bitwarden 不可用 · 需要官方 bw.exe")?;
    let scope = stored
        .as_ref()
        .map(bitwarden::Credentials::scope)
        .unwrap_or_default();
    let profile = stored.as_ref().and_then(bitwarden::Credentials::profile);
    if let Some(credentials) = &stored {
        credentials.check(&exe, wait)?;
    }
    let session = match env::var("BW_SESSION") {
        Ok(token) if stored.is_none() && !token.is_empty() => Zeroizing::new(token),
        _ => {
            let cached = BW_SESSION
                .get_or_init(|| RwLock::new(None))
                .read()
                .map_err(|_| anyhow::anyhow!("Bitwarden 锁状态异常"))?
                .as_ref()
                .filter(|(key, _)| key == &scope)
                .map(|(_, token)| token.clone());
            if let Some(token) = cached {
                token
            } else {
                let mut master =
                    if let Some(secret) = stored.and_then(bitwarden::Credentials::master) {
                        secret
                    } else if let Some(screen) = wait.screen.as_deref_mut() {
                        bw_input(screen, true, "请输入 Bitwarden 主密码以解锁保险库")?.0
                    } else {
                        bail!("需要在 EasySSH 中解锁 Bitwarden")
                    };
                let token = unlock_bw(&exe, &master, profile.as_deref(), wait)?;
                master.zeroize();
                remember_bw(&token, &scope)?;
                token
            }
        }
    };
    if sync || NEED_SYNC.load(std::sync::atomic::Ordering::Relaxed) {
        wait.run(
            bitwarden::command(&exe, profile.as_deref())
                .args(["sync", "--nointeraction"])
                .env("BW_SESSION", &*session),
            "同步保险库",
            "Bitwarden 同步失败，请检查网络和登录状态",
        )?;
        NEED_SYNC.store(false, std::sync::atomic::Ordering::Relaxed)
    }
    let create = input.is_some();
    let bytes = wait.run_until(
        bitwarden::command(&exe, profile.as_deref())
            .args(args)
            .arg("--nointeraction")
            .env("BW_SESSION", &*session),
        if create {
            "创建 Bitwarden 凭据"
        } else {
            "读取本地条目"
        },
        if create {
            "Bitwarden 创建失败，请核对保险库和 CLI 版本"
        } else {
            "Bitwarden 条目读取失败，请检查 CLI 登录状态"
        },
        Duration::from_secs(30),
        input,
    )?;
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Bitwarden 返回的数据格式无效"))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BwItem {
    id: String,
    #[serde(rename = "type")]
    kind: u8,
    name: String,
    login: Option<BwLogin>,
    ssh_key: Option<BwKey>,
}
#[derive(Deserialize)]
struct BwLogin {
    username: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BwKey {
    public_key: Option<String>,
    #[serde(alias = "fingerprint", alias = "keyFingerPrint")]
    key_fingerprint: Option<String>,
}
pub fn valid_fingerprint(value: &str) -> bool {
    use base64::Engine;
    value.strip_prefix("SHA256:").is_some_and(|data| {
        base64::engine::general_purpose::STANDARD_NO_PAD
            .decode(data)
            .is_ok_and(|bytes| bytes.len() == 32)
    })
}
impl BwKey {
    fn identity(&self) -> Result<(String, String)> {
        if let Some(text) = self
            .public_key
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            let public =
                PublicKey::from_openssh(text.trim()).context("无法解析 Bitwarden SSH 公钥")?;
            let fingerprint = public.fingerprint(HashAlg::Sha256).to_string();
            if let Some(saved) = self
                .key_fingerprint
                .as_deref()
                .filter(|value| valid_fingerprint(value))
            {
                ensure!(saved == fingerprint, "Bitwarden 公钥与指纹不一致");
            }
            return Ok((public.algorithm().to_string(), fingerprint));
        }
        let fingerprint = self
            .key_fingerprint
            .as_deref()
            .filter(|value| valid_fingerprint(value))
            .context("条目缺少可验证的 SSH 公钥或 SHA256 指纹")?;
        Ok(("SSH".into(), fingerprint.into()))
    }
}
impl BwItem {
    fn user(&self) -> String {
        if self.kind != 1 {
            return String::new();
        }
        clean(
            self.login
                .as_ref()
                .and_then(|login| login.username.as_deref())
                .unwrap_or_default(),
        )
    }
    fn identity(&self) -> Result<(String, String)> {
        self.ssh_key
            .as_ref()
            .context("CLI 未提供 SSH 公钥，请更新 bw.exe 并同步")?
            .identity()
    }
    fn label(&self) -> String {
        let name = clean(&self.name);
        if self.kind == 5 {
            match self.identity() {
                Ok((algorithm, fingerprint)) => {
                    format!("[SSH Key] {name} · {algorithm} · {fingerprint}")
                }
                Err(_) => format!("[SSH Key] {name} · 公钥不可用"),
            }
        } else {
            format!("[Login] {name} · {}", self.user())
        }
    }
}
fn selectable(mut items: Vec<BwItem>, protocol: &str) -> Vec<BwItem> {
    items.retain(|item| item.kind == 1 || item.kind == 5 && matches!(protocol, "SSH" | "SFTP"));
    items.sort_by_key(|item| item.kind != 5);
    items
}
#[test]
fn bw_picker_types_and_binding() -> Result<()> {
    let data = serde_json::json!([
        {"type":1,"id":"login","name":"demo","login":{"username":"user"}},
        {"type":2,"id":"note","name":"note"},
        {"type":5,"id":uuid::Uuid::new_v4().to_string(),"name":"demo","sshKey":{"publicKey":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ fixture"}}
    ]);
    let ftp = selectable(serde_json::from_value(data.clone())?, "FTP");
    assert_eq!(ftp.len(), 1);
    assert_eq!(ftp[0].label(), "[Login] demo · user");
    let ssh = selectable(serde_json::from_value(data)?, "SSH");
    assert_eq!(ssh.len(), 2);
    assert!(
        ssh[0]
            .label()
            .starts_with("[SSH Key] demo · ssh-ed25519 · SHA256:")
    );
    let fingerprint = ssh[0].identity()?.1;
    let mut host = Host {
        protocol: "SFTP".into(),
        name: "demo".into(),
        host: "localhost".into(),
        port: "22".into(),
        user: "demo".into(),
        auth: "bw".into(),
        item: ssh[0].id.clone(),
        bitwarden_fingerprint: fingerprint.clone(),
        ..Default::default()
    };
    if LOCAL_ONLY {
        assert!(host.validate().is_err());
        return Ok(());
    }
    host.validate()?;
    let loaded: Host = serde_json::from_slice(&serde_json::to_vec(&host)?)?;
    assert!(loaded.bw_key());
    assert_eq!(loaded.bitwarden_fingerprint, fingerprint);
    host.protocol = "FTP".into();
    assert!(host.validate().is_err());
    host.bitwarden_fingerprint.clear();
    assert!(!host.bw_key());
    assert_eq!(host.bw_type(), "[Login]");
    Ok(())
}
#[test]
fn bw_invalid_key_never_selects_another_identity() {
    for data in [
        serde_json::json!({}),
        serde_json::json!({"keyFingerprint":"SHA256:short"}),
        serde_json::json!({"publicKey":"bad"}),
    ] {
        let key: BwKey = serde_json::from_value(data).unwrap();
        assert!(key.identity().is_err())
    }
}
fn bw_input(screen: &mut Screen, secret: bool, detail: &str) -> Result<(Zeroizing<String>, bool)> {
    let mut value = Zeroizing::new(String::new());
    let mut caret = Input::default();
    loop {
        let mut hits = vec![];
        screen.draw(|frame| {
            let title = if secret {
                "Bitwarden · 解锁"
            } else {
                "Bitwarden · 选择认证条目"
            };
            let area = popup(frame, 76, 8, title);
            frame.render_widget(detail, row(area, 0));
            let display = if secret {
                masked(&value)
            } else {
                value.to_string()
            };
            caret.input_line(frame, row(area, 2), &display);
            hits = buttons(
                frame,
                row(area, area.height.saturating_sub(1)),
                if secret {
                    &[("Enter", "解锁"), ("Esc", "取消")]
                } else {
                    &[("Enter", "同步后搜索"), ("F3", "仅搜本地"), ("Esc", "取消")]
                },
            );
        })?;
        let Some(event) = caret.input_event()? else {
            continue;
        };
        let action = match event {
            Event::Key(key) => key_name(key),
            Event::Mouse(m) if m.kind == Mouse::Down(Button::Left) => {
                hit(&hits, m.column, m.row).unwrap_or_default()
            }
            _ => String::new(),
        };
        match action.as_str() {
            "Esc" | "Ctrl+C" => bail!("已取消选择"),
            "Enter" => return Ok((value, !secret)),
            "F3" if !secret => return Ok((value, false)),
            "F5" if !secret => return Ok((value, true)),
            _ => caret.edit(&mut value, &event),
        }
    }
}
pub fn pick(screen: &mut Screen, host: &mut Host) -> Result<()> {
    ensure!(bw_path().is_some(), "Bitwarden 不可用 · 需要官方 bw.exe");
    let (query, sync) = bw_input(
        screen,
        false,
        if host.protocol == "FTP" {
            "FTP 仅支持 [Login]，留空列出全部"
        } else {
            "按名称搜索，留空列出 [SSH Key] 和 [Login]"
        },
    )?;
    ensure!(!query.starts_with('-'), "搜索词不能以 - 开头");
    let stored = bitwarden::load(&root())?;
    let mut wait = bitwarden::Wait::new(Some(screen));
    let result = if query.is_empty() {
        bw(&["list", "items"], stored, sync, &mut wait)
    } else {
        bw(
            &["list", "items", "--search", &query],
            stored,
            sync,
            &mut wait,
        )
    };
    let mut entries = selectable(result?, &host.protocol);
    ensure!(
        !entries.is_empty(),
        "未找到匹配条目，可在搜索框按 F5 同步后搜索"
    );
    let names = entries.iter().map(BwItem::label).collect::<Vec<_>>();
    let labels = names.iter().map(String::as_str).collect::<Vec<_>>();
    let index = files::choose(screen, "Bitwarden · Enter 绑定 / Esc 取消", &labels)?
        .context("已取消选择")?;
    let entry = entries.swap_remove(index);
    let fingerprint = if entry.kind == 5 {
        entry.identity()?.1
    } else {
        String::new()
    };
    let user = entry.user();
    if !user.is_empty() && host.user != user {
        if host.user.is_empty() {
            host.user = user
        } else {
            let configured = format!("保留连接用户名 · {}", host.user);
            let from_item = format!("使用条目用户名 · {user}");
            if files::choose(
                screen,
                "登录用户名不同 · 请选择",
                &[&configured, &from_item],
            )?
            .context("已取消选择")?
                == 1
            {
                host.user = user
            }
        }
    }
    clear_passwords();
    host.bitwarden_fingerprint = fingerprint;
    host.item = entry.id;
    host.extra.insert(
        "BitwardenLabel".into(),
        format!("{} {}", host.bw_type(), clean(&entry.name)).into(),
    );
    Ok(())
}
fn bw_password(item: &str, wait: &mut bitwarden::Wait<'_>) -> Result<String> {
    let stored = bitwarden::load(&root())?;
    let cache_key = format!(
        "{}\n{}",
        stored
            .as_ref()
            .map(bitwarden::Credentials::scope)
            .unwrap_or_default(),
        item
    );
    if let Some(secret) = cached_bw_password(&cache_key) {
        return Ok(secret);
    }
    let value: serde_json::Value = bw(&["get", "item", item], stored, false, wait)
        .context("Bitwarden 读取失败 · 不会切换到其他认证方式")?;
    ensure!(
        value["id"] == item && value["type"] == 1,
        "Bitwarden 返回了错误条目或类型，请按 E → F2 重选"
    );
    let secret = value["login"]["password"]
        .as_str()
        .context("Bitwarden 条目没有密码")?;
    ensure!(!secret.is_empty(), "Bitwarden 条目密码为空");
    cache_bw_password(&cache_key, secret.to_owned());
    Ok(secret.to_owned())
}

async fn password(host: &Host, loading: &Loading, vault: &vault::Vault) -> Result<String> {
    if LOCAL_ONLY && host.auth == "local" && !host.setup_key && !host.setup_login {
        return vault.local_login(&host.item);
    }
    if !LOCAL_ONLY && host.auth == "bw" && !host.setup_key && !host.setup_login {
        loading.stage("读取 Bitwarden 登录条目")?;
        if let Some(deadline) = loading.deadline() {
            let item = host.item.clone();
            return tokio::task::spawn_blocking(move || {
                let mut wait = bitwarden::Wait {
                    screen: None,
                    deadline: Some(deadline),
                };
                bw_password(&item, &mut wait)
            })
            .await?;
        }
        let mut screen = loading.lock_screen()?;
        return bw_password(&host.item, &mut bitwarden::Wait::new(Some(&mut screen)));
    }
    let secret = loading.prompt(if LOCAL_ONLY && host.setup_login {
        "首次登录密码 · 服务器验证成功后，仅保存在本机加密保险库。"
    } else if LOCAL_ONLY && host.setup_key {
        "首次登录密码 · 将在本机生成并加密保存 Ed25519 密钥，在远端 .ssh/authorized_keys 添加公钥。"
    } else if host.setup_login {
        "首次登录密码 · 验证成功后，将此账号和密码保存到 Bitwarden 并同步。按 Esc 取消。"
    } else if host.setup_key {
        if host.auth=="bw" {"首次登录密码 · 验证成功后将 Ed25519 密钥同步到 Bitwarden，并在远端 .ssh/authorized_keys 添加公钥。"}
        else {"首次登录密码 · 验证成功后将生成 Ed25519 密钥，由本机 DPAPI 加密，并在远端 .ssh/authorized_keys 添加公钥。"}
    } else {"登录密码"})?;
    loading.stage("验证登录密码")?;
    ensure!(!secret.is_empty(), "已取消");
    Ok(secret)
}
pub async fn dial(host: &Host, port: u16, vault: &crate::vault::Vault) -> Result<TcpStream> {
    timeout(Duration::from_secs(15), async {
        if host.proxy.is_empty() {
            return Ok(TcpStream::connect((host.host.as_str(), port)).await?);
        }
        let mut stream = TcpStream::connect(&host.proxy_addr).await?;
        if host.proxy == "SOCKS5" {
            let authenticate = host.proxy_auth == "password";
            stream
                .write_all(if authenticate { &[5, 1, 2] } else { &[5, 1, 0] })
                .await?;
            let mut greeting = [0; 2];
            stream.read_exact(&mut greeting).await?;
            ensure!(greeting[0] == 5, "无效 SOCKS5 响应");
            if greeting[1] == 2 {
                ensure!(authenticate, "代理要求账密，但该连接配置未启用账密");
                let password = proxy_password(host, vault)?;
                let user_len = u8::try_from(host.proxy_user.len())?;
                let pass_len = u8::try_from(password.len())?;
                stream.write_all(&[1, user_len]).await?;
                stream.write_all(host.proxy_user.as_bytes()).await?;
                stream.write_all(&[pass_len]).await?;
                stream.write_all(password.as_bytes()).await?;
                let mut result = [0; 2];
                stream.read_exact(&mut result).await?;
                ensure!(result == [1, 0], "SOCKS5 代理认证失败")
            } else {
                ensure!(
                    !authenticate && greeting[1] == 0,
                    "SOCKS5 选择了不支持的认证方式"
                )
            }
            let mut packet = vec![5, 1, 0];
            match host.host.parse::<std::net::IpAddr>() {
                Ok(std::net::IpAddr::V4(ip)) => {
                    packet.push(1);
                    packet.extend(ip.octets())
                }
                Ok(std::net::IpAddr::V6(ip)) => {
                    packet.push(4);
                    packet.extend(ip.octets())
                }
                _ => {
                    packet.extend([3, u8::try_from(host.host.len())?]);
                    packet.extend(host.host.as_bytes())
                }
            }
            packet.extend(port.to_be_bytes());
            stream.write_all(&packet).await?;
            let mut result = [0; 4];
            stream.read_exact(&mut result).await?;
            ensure!(
                result[0] == 5 && result[1] == 0,
                "SOCKS5 连接失败 ({})",
                result[1]
            );
            let size = match result[3] {
                1 => 4,
                3 => stream.read_u8().await? as usize,
                4 => 16,
                _ => bail!("无效代理响应"),
            };
            stream.read_exact(&mut vec![0; size + 2]).await?;
        } else {
            let address = format!(
                "{}:{port}",
                if host.host.contains(':') {
                    format!("[{}]", host.host)
                } else {
                    host.host.clone()
                }
            );
            let auth = if host.proxy_auth == "password" {
                let token = base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    format!("{}:{}", host.proxy_user, proxy_password(host, vault)?),
                );
                format!("Proxy-Authorization: Basic {token}\r\n")
            } else {
                String::new()
            };
            stream
                .write_all(
                    format!("CONNECT {address} HTTP/1.1\r\nHost: {address}\r\n{auth}\r\n")
                        .as_bytes(),
                )
                .await?;
            let mut response = vec![];
            while !response.ends_with(b"\r\n\r\n") {
                ensure!(response.len() < 16384, "无效代理响应");
                response.push(stream.read_u8().await?)
            }
            ensure!(
                std::str::from_utf8(&response)?.split_whitespace().nth(1) == Some("200"),
                "HTTP 代理拒绝连接"
            )
        }
        Ok(stream)
    })
    .await
    .context("连接超时")?
}
fn proxy_password(host: &Host, vault: &crate::vault::Vault) -> Result<String> {
    if !host.proxy_secret_ref.is_empty() {
        vault.secret(&host.proxy_secret_ref)
    } else {
        anyhow::bail!("保险库中缺少代理凭据")
    }
}
pub(crate) fn proxy_secret(host: &Host, vault: &crate::vault::Vault) -> Result<String> {
    proxy_password(host, vault)
}
pub(crate) async fn dial_data(host: &Host, password: &str, port: u16) -> Result<TcpStream> {
    let mut stream = TcpStream::connect(&host.proxy_addr).await?;
    if host.proxy == "SOCKS5" {
        let auth = host.proxy_auth == "password";
        stream
            .write_all(if auth { &[5, 1, 2] } else { &[5, 1, 0] })
            .await?;
        let mut greeting = [0; 2];
        stream.read_exact(&mut greeting).await?;
        ensure!(greeting[0] == 5, "无效 SOCKS5 响应");
        if greeting[1] == 2 {
            ensure!(auth, "SOCKS5 要求认证");
            let username_len = u8::try_from(host.proxy_user.len())?;
            let password_len = u8::try_from(password.len())?;
            stream.write_all(&[1, username_len]).await?;
            stream.write_all(host.proxy_user.as_bytes()).await?;
            stream.write_all(&[password_len]).await?;
            stream.write_all(password.as_bytes()).await?;
            let mut response = [0; 2];
            stream.read_exact(&mut response).await?;
            ensure!(response == [1, 0], "SOCKS5 代理认证失败")
        } else {
            ensure!(!auth && greeting[1] == 0, "SOCKS5 认证方式不匹配")
        }
        let mut request = vec![5, 1, 0];
        match host.host.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(ip)) => {
                request.push(1);
                request.extend(ip.octets())
            }
            Ok(std::net::IpAddr::V6(ip)) => {
                request.push(4);
                request.extend(ip.octets())
            }
            _ => {
                request.extend([3, u8::try_from(host.host.len())?]);
                request.extend(host.host.as_bytes())
            }
        }
        request.extend(port.to_be_bytes());
        stream.write_all(&request).await?;
        let mut response = [0; 4];
        stream.read_exact(&mut response).await?;
        ensure!(response[1] == 0, "SOCKS5 数据代理连接失败");
        let size = match response[3] {
            1 => 4,
            3 => stream.read_u8().await? as usize,
            4 => 16,
            _ => bail!("无效 SOCKS5 响应"),
        };
        stream.read_exact(&mut vec![0; size + 2]).await?;
    } else {
        let address = if host.host.contains(':') {
            format!("[{}]:{port}", host.host)
        } else {
            format!("{}:{port}", host.host)
        };
        let authorization = if host.proxy_auth == "password" {
            let token = base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                format!("{}:{password}", host.proxy_user),
            );
            format!("Proxy-Authorization: Basic {token}\r\n")
        } else {
            String::new()
        };
        stream
            .write_all(
                format!("CONNECT {address} HTTP/1.1\r\nHost: {address}\r\n{authorization}\r\n")
                    .as_bytes(),
            )
            .await?;
        let mut response = vec![];
        while !response.ends_with(b"\r\n\r\n") {
            ensure!(response.len() < 16384, "HTTP 代理响应过长");
            response.push(stream.read_u8().await?)
        }
        ensure!(
            std::str::from_utf8(&response)?.split_whitespace().nth(1) == Some("200"),
            "HTTP 数据代理连接失败"
        )
    }
    Ok(stream)
}
pub struct Verify(
    String,
    u16,
    Vec<(usize, PublicKey)>,
    std::sync::Weak<Mutex<Screen>>,
);

impl Verify {
    fn load(host: &str, port: u16) -> Result<Self> {
        let path = root().join("known_hosts");
        let known = if path.try_exists()? {
            fs::File::open(&path).context("无法读取已保存的主机指纹")?;
            keys::known_hosts::known_host_keys_path(host, port, path)?
        } else {
            Vec::new()
        };
        Ok(Self(host.to_owned(), port, known, Default::default()))
    }

    fn config(&self) -> client::Config {
        let mut config = client::Config::default();
        if !self.2.is_empty() {
            config.preferred.key.to_mut().sort_by_key(|algorithm| {
                !self.2.iter().any(|(_, key)| {
                    key.algorithm() == *algorithm
                        || (matches!(algorithm, keys::Algorithm::Rsa { .. })
                            && key.algorithm().is_rsa())
                })
            });
        }
        config
    }
}
impl client::Handler for Verify {
    type Error = anyhow::Error;
    async fn check_server_key(&mut self, key: &PublicKey) -> Result<bool> {
        let path = root().join("known_hosts");
        if !self.2.is_empty() {
            ensure!(
                self.2
                    .iter()
                    .any(|(_, other)| other.key_data() == key.key_data()),
                "主机指纹不匹配，已阻止连接 · 收到 {} {} · 请向管理员核实",
                key.algorithm(),
                key.fingerprint(HashAlg::Sha256)
            );
            return Ok(true);
        }
        let screen = self.3.upgrade().context("连接窗口已关闭")?;
        loading::confirm(
            &mut screen.lock().unwrap(),
            "SSH 主机指纹",
            &format!(
                "首次连接 {}:{}  {}  已核实指纹？",
                self.0,
                self.1,
                key.fingerprint(HashAlg::Sha256)
            ),
        )?;
        keys::known_hosts::learn_known_hosts_path(&self.0, self.1, key, path)?;
        Ok(true)
    }
}
pub type Session = client::Handle<Verify>;
fn resolve_local_directory(host: &mut Host) -> Result<String> {
    if host.local.is_empty() {
        host.local = env::current_dir()?.to_string_lossy().into_owned();
    }
    Ok(host.local.clone())
}

#[test]
fn first_login_and_saved_directory() -> Result<()> {
    let mut host = Host::default();
    assert_eq!(
        resolve_local_directory(&mut host)?,
        env::current_dir()?.to_string_lossy()
    );
    host.local = "custom".into();
    assert_eq!(resolve_local_directory(&mut host)?, "custom");
    Ok(())
}

pub async fn connect_with_upload(
    screen: Screen,
    hosts: &mut [Host],
    index: usize,
    vault: &mut vault::Vault,
    files_only: bool,
    operations: bool,
    upload: Vec<PathBuf>,
) -> Result<Option<(String, String)>> {
    let mut host = hosts[index].clone();
    let loading = Loading::new(screen, &host);
    if !LOCAL_ONLY && host.setup_login && !host.item.is_empty() {
        enrollment::finish_login(hosts, index, vault, &loading, None)?;
        host = hosts[index].clone();
    }
    let host = &mut host;
    let port: u16 = host.port.parse()?;
    if host.protocol == "Telnet" {
        ensure!(!files_only, "Telnet 不支持文件管理");
        loading.confirm("Telnet 明文连接，继续？")?;
        let socket = loading
            .during("连接服务器", dial(host, port, vault))
            .await?;
        let peer = host.host.clone();
        shell::telnet(host, &peer, socket, loading.finish()?).await?;
        return Ok(None);
    }
    if host.protocol == "FTP" {
        loading.confirm("FTP 明文传输密码和文件，继续？")?;
        let local = resolve_local_directory(host)?;
        let socket = loading
            .during("连接服务器", dial(host, port, vault))
            .await?;
        let peer = host.host.clone();
        let proxy_password = if host.proxy_auth == "password" {
            proxy_secret(host, vault)?
        } else {
            String::new()
        };
        let secret = Zeroizing::new(password(host, &loading, vault).await?);
        loading.stage("登录 FTP · 加载目录")?;
        let ftp = files::ftp_login(host, socket, &secret, proxy_password).await?;
        if host.setup_login {
            enrollment::finish_login(hosts, index, vault, &loading, Some(&secret))?;
        }
        drop(secret);
        let remote = files::ftp(host, &peer, ftp, upload, loading.finish()?).await?;
        return Ok(Some((local, remote)));
    }
    let (client, peer, verified) = login(host, vault, &loading).await?;
    if host.setup_login {
        enrollment::finish_login(
            hosts,
            index,
            vault,
            &loading,
            verified.as_ref().map(|s| s.as_str()),
        )?;
        *host = hosts[index].clone();
    }
    drop(verified);
    if host.setup_key {
        enrollment::configure(&client, hosts, index, vault, &loading).await?;
        *host = hosts[index].clone();
    }
    if operations {
        let mut screen = loading.finish()?;
        ops::view(&mut screen, Some(&client), host, vec![]).await?;
        return Ok(None);
    }
    loading.stage("连接成功 · 加载工作区")?;
    let local = resolve_local_directory(host)?;
    if files_only || host.protocol == "SFTP" {
        let remote = files::sftp(host, &peer, &client, upload, loading.finish()?).await?;
        Ok(Some((local, remote)))
    } else {
        let home = if host.remote.is_empty() {
            tokio::time::timeout(Duration::from_secs(5), files::home(&client))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default()
        } else {
            String::new()
        };
        shell::run(host, &peer, &client, loading.finish()?).await?;
        Ok(Some((local, home)))
    }
}
fn password_prompt(prompt: &client::Prompt) -> bool {
    let text = prompt
        .prompt
        .trim()
        .trim_end_matches([':', '：'])
        .trim()
        .to_ascii_lowercase();
    !prompt.echo
        && (matches!(text.as_str(), "password" | "密码" | "登录密码")
            || text.ends_with("'s password"))
}
fn rejected(host: &Host, methods: &russh::MethodSet, partial: bool) -> anyhow::Error {
    let names = methods
        .iter()
        .map(<&str>::from)
        .collect::<Vec<_>>()
        .join(", ");
    if partial {
        return anyhow::anyhow!("SSH 已接受密码，仍需额外验证：{names}");
    }
    if !LOCAL_ONLY && host.auth == "bw" && !host.setup_key && !host.setup_login {
        clear_passwords();
        NEED_SYNC.store(true, std::sync::atomic::Ordering::Relaxed);
        anyhow::anyhow!(
            "SSH 拒绝 {} 的密码 · E → F2 核对条目及用户名，重连将同步 Bitwarden",
            host.user
        )
    } else {
        anyhow::anyhow!("SSH 拒绝 {} 的密码 · 服务器支持：{names}", host.user)
    }
}
async fn password_login(
    client: &mut Session,
    host: &Host,
    loading: &Loading,
    vault: &vault::Vault,
) -> Result<Option<Zeroizing<String>>> {
    let mut verified = None;
    let mut login_password = async || -> Result<String> {
        let secret = password(host, loading, vault).await?;
        if host.setup_login || loading.screen.is_none() {
            verified = Some(Zeroizing::new(secret.clone()));
        }
        Ok(secret)
    };
    use russh::{
        MethodKind,
        client::{AuthResult, KeyboardInteractiveAuthResponse as Challenge},
    };
    let AuthResult::Failure {
        remaining_methods, ..
    } = client.authenticate_none(&host.user).await?
    else {
        ensure!(
            !host.setup_key && !host.setup_login,
            "服务器未要求密码验证，已停止自动配置"
        );
        return Ok(verified);
    };
    let mut submitted = false;
    if remaining_methods.contains(&MethodKind::Password) {
        let secret = login_password().await?;
        match client.authenticate_password(&host.user, secret).await? {
            AuthResult::Success => return Ok(verified),
            AuthResult::Failure {
                remaining_methods,
                partial_success,
            } => {
                if !partial_success || !remaining_methods.contains(&MethodKind::KeyboardInteractive)
                {
                    return Err(rejected(host, &remaining_methods, partial_success));
                }
                submitted = true;
            }
        }
    } else if !remaining_methods.contains(&MethodKind::KeyboardInteractive) {
        if !host.setup_key
            && !host.setup_login
            && host.auth == "bw"
            && remaining_methods.contains(&MethodKind::PublicKey)
        {
            bail!("SSH 要求公钥 · 按 E → F2 改选 [SSH Key]，当前为 [Login]")
        }
        let names = remaining_methods
            .iter()
            .map(<&str>::from)
            .collect::<Vec<_>>()
            .join(", ");
        bail!("SSH 未提供密码登录 · 服务器支持：{names} · 未提交密码")
    }
    let mut response = client
        .authenticate_keyboard_interactive_start(&host.user, None)
        .await?;
    let accepted = submitted;
    for _ in 0..8 {
        match response {
            Challenge::Success => {
                ensure!(
                    (!host.setup_key && !host.setup_login) || submitted,
                    "未完成密码验证，已停止自动配置"
                );
                return Ok(verified);
            }
            Challenge::Failure {
                remaining_methods,
                partial_success,
            } => {
                ensure!(submitted, "SSH 拒绝交互式认证，未提交登录密码");
                return Err(rejected(
                    host,
                    &remaining_methods,
                    partial_success || accepted,
                ));
            }
            Challenge::InfoRequest { prompts, .. } => {
                ensure!(prompts.len() <= 5, "SSH 验证提示过多");
                let mut answers = Vec::new();
                for prompt in prompts {
                    if password_prompt(&prompt) {
                        if submitted {
                            return Err(rejected(host, &remaining_methods, accepted));
                        }
                        answers.push(login_password().await?);
                        submitted = true;
                    } else {
                        let text = clean(&prompt.prompt);
                        ensure!(
                            !prompt.echo && !text.is_empty(),
                            "SSH 请求不支持的交互验证，未自动填入密码"
                        );
                        let answer = loading.prompt(&format!(
                            "SSH 服务器验证 · {}  ",
                            text.chars().take(100).collect::<String>()
                        ))?;
                        ensure!(!answer.is_empty(), "已取消验证");
                        answers.push(answer);
                    }
                }
                response = client
                    .authenticate_keyboard_interactive_respond(answers)
                    .await?;
            }
        }
    }
    bail!("SSH 交互验证次数超限")
}
#[test]
fn only_fill_hidden_login_prompts() {
    for (text, echo, expected) in [
        ("Password: ", false, true),
        ("登录密码：", false, true),
        ("Password:", true, false),
        ("Verification code:", false, false),
        ("New password:", false, false),
    ] {
        assert_eq!(
            password_prompt(&client::Prompt {
                prompt: text.into(),
                echo
            }),
            expected
        );
    }
}
#[cfg(not(feature = "local-only"))]
#[test]
fn rejected_item_is_invalidated() {
    let host = Host {
        auth: "bw".into(),
        user: "demo".into(),
        ..Default::default()
    };
    cache_bw_password("fixture", "dummy".into());
    let message = rejected(&host, &russh::MethodSet::empty(), false).to_string();
    assert!(message.contains("SSH") && !message.contains("dummy"));
    assert!(cached_bw_password("fixture").is_none());
    assert!(NEED_SYNC.swap(false, std::sync::atomic::Ordering::Relaxed));
}
pub(crate) async fn login(
    host: &Host,
    vault: &vault::Vault,
    loading: &Loading,
) -> Result<(Session, String, Option<Zeroizing<String>>)> {
    host.validate()?;
    ensure!(
        matches!(host.protocol.as_str(), "SSH" | "SFTP"),
        "仅支持 SSH 运维"
    );
    let port = host.port.parse()?;
    let socket = loading
        .during("连接服务器", dial(host, port, vault))
        .await?;
    let peer = if host.proxy.is_empty() {
        socket.peer_addr()?.ip().to_string()
    } else {
        format!("{} · {}", host.host, host.proxy)
    };
    let mut verify = Verify::load(&host.host, port)?;
    if let Some(screen) = &loading.screen {
        verify.3 = Arc::downgrade(screen);
    } else {
        ensure!(!verify.2.is_empty(), "需要先在 EasySSH 中核实指纹");
    }
    let mut client = loading
        .during("协商 SSH · 核对主机指纹", async {
            client::connect_stream(Arc::new(verify.config()), socket, verify).await
        })
        .await?;
    loading.stage("验证身份")?;
    let mut verified = None;
    let authenticated = if host.setup_key
        || host.auth == "password"
        || (LOCAL_ONLY && host.auth == "local" && host.managed_key.is_empty())
        || (!LOCAL_ONLY && host.auth == "bw" && !host.bw_key())
    {
        verified = password_login(&mut client, host, loading, vault).await?;
        true
    } else if matches!(host.auth.as_str(), "agent" | "local") && !host.managed_key.is_empty() {
        loading
            .during(
                "使用已绑定的密钥登录",
                enrollment::authenticate(&mut client, host),
            )
            .await?;
        true
    } else if !LOCAL_ONLY && host.bw_key() {
        loading.stage("查询 Bitwarden SSH Agent")?;
        let mut signer = agent()
            .await
            .context("请启用 Bitwarden 桌面端的 SSH Agent 并解锁保险库")?;
        let key = signer
            .request_identities()
            .await?
            .into_iter()
            .find(|key| key.fingerprint(HashAlg::Sha256).to_string() == host.bitwarden_fingerprint)
            .context("Agent 未提供所选密钥 · 请解锁 Bitwarden 桌面端并检查 SSH Agent")?;
        loading.stage("协商签名算法")?;
        let algorithm = client.best_supported_rsa_hash().await?.flatten();
        let result = loading
            .during("等待 Bitwarden SSH Agent 授权", async {
                client
                    .authenticate_publickey_with(&host.user, key, algorithm, &mut signer)
                    .await
                    .context("所选密钥签名失败，请检查 Bitwarden 桌面端授权")
            })
            .await?;
        if let client::AuthResult::Failure {
            partial_success, ..
        } = result
        {
            ensure!(!partial_success, "SSH 已接受所选公钥，但还要求额外验证");
            bail!(
                "SSH 拒绝所选公钥 · 请核对 {} 的用户名及 authorized_keys",
                host.user
            )
        }
        true
    } else if client.authenticate_none(&host.user).await?.success() {
        true
    } else {
        match host.auth.as_str() {
            "agent" => {
                loading.stage("查询 SSH Agent")?;
                let mut signer = agent().await.context("SSH Agent 不可用")?;
                let mut accepted = false;
                let algorithm = client.best_supported_rsa_hash().await?.flatten();
                for key in signer.request_identities().await? {
                    if !host.key.is_empty()
                        && key.fingerprint(HashAlg::Sha256).to_string() != host.key
                    {
                        continue;
                    }
                    if client
                        .authenticate_publickey_with(&host.user, key, algorithm, &mut signer)
                        .await?
                        .success()
                    {
                        accepted = true;
                        break;
                    }
                }
                accepted
            }
            "key" => {
                let key = match keys::load_secret_key(&host.key, None) {
                    Err(keys::Error::KeyIsEncrypted) => {
                        keys::load_secret_key(&host.key, Some(&loading.prompt("私钥口令")?))?
                    }
                    result => result?,
                };
                let algorithm = client.best_supported_rsa_hash().await?.flatten();
                client
                    .authenticate_publickey(
                        &host.user,
                        keys::PrivateKeyWithHashAlg::new(Arc::new(key), algorithm),
                    )
                    .await?
                    .success()
            }
            _ => bail!("认证方式不支持"),
        }
    };
    ensure!(authenticated, "登录失败，请检查认证方式");
    Ok((client, peer, verified))
}

pub async fn exec(client: &Session, command: &str) -> Result<String> {
    exec_input(client, command, &[]).await
}
pub async fn exec_input(client: &Session, command: &str, input: &[u8]) -> Result<String> {
    let (status, text) = command_output(client, command, input).await?;
    ensure!(
        status == 0,
        "远端状态 Some({status}) · {}",
        clean(&text).chars().take(300).collect::<String>()
    );
    Ok(text)
}
pub async fn command_output(
    client: &Session,
    command: &str,
    input: &[u8],
) -> Result<(u32, String)> {
    use russh::ChannelMsg;
    timeout(Duration::from_secs(15), async {
        let mut channel = client.channel_open_session().await?;
        channel.exec(true, command).await?;
        if !input.is_empty() {
            channel.data(input).await?;
        }
        channel.eof().await?;
        let mut output = Vec::new();
        let mut status = None;
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    ensure!(output.len() + data.len() <= 2_097_152, "输出超过 2 MiB");
                    output.extend_from_slice(&data)
                }
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Failure => bail!("服务器拒绝执行"),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        let text = String::from_utf8_lossy(&output).into_owned();
        Ok((status.context("缺少退出状态")?, text))
    })
    .await
    .context("命令超时，请检查远端状态")?
}
