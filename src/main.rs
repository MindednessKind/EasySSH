const LOCAL_ONLY: bool = cfg!(feature = "local-only");
const APP_NAME: &str = if LOCAL_ONLY {
    "EasySSH Local"
} else {
    "EasySSH"
};
const PROFILE_GUID: &str = if LOCAL_ONLY {
    "{4ab93d18-dda4-456a-9b70-289c05fc5ae3}"
} else {
    "{4093330b-71f2-4d63-920a-941f781d384d}"
};
mod bitwarden;
mod cli;
mod editor;
mod files;
mod loading;
mod manager;
mod metrics;
mod network;
mod ops;
mod shell;
mod sshconfig;
mod ui;
mod vault;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use zeroize::Zeroizing;

static BW_PASSWORDS: OnceLock<Mutex<std::collections::HashMap<String, Zeroizing<String>>>> =
    OnceLock::new();

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Host {
    name: String,
    protocol: String,
    host: String,
    port: String,
    user: String,
    auth: String,
    key: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    setup_key: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    setup_login: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    managed_key: String,
    item: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    bitwarden_fingerprint: String,
    local: String,
    remote: String,
    proxy: String,
    proxy_addr: String,
    proxy_auth: String,
    proxy_user: String,
    #[serde(skip_serializing)]
    proxy_secret: String,
    proxy_secret_ref: String,
    favorite: bool,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}
fn cache_bw_password(item: &str, password: String) {
    BW_PASSWORDS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(item.to_owned(), Zeroizing::new(password));
}
fn cached_bw_password(item: &str) -> Option<String> {
    BW_PASSWORDS
        .get()?
        .lock()
        .ok()?
        .get(item)
        .map(|secret| secret.to_string())
}
fn clean(value: &str) -> String {
    value
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .collect()
}
impl Host {
    fn bw_key(&self) -> bool {
        self.auth == "bw" && !self.bitwarden_fingerprint.is_empty()
    }
    fn bw_type(&self) -> &'static str {
        if self.bw_key() {
            "[SSH Key]"
        } else {
            "[Login]"
        }
    }
    fn address(&self) -> String {
        let server = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        format!("{server}:{}", self.port)
    }
    fn target(&self) -> String {
        format!(
            "{}  {}{}",
            self.protocol,
            if self.user.is_empty() {
                String::new()
            } else {
                format!("{}@", self.user)
            },
            self.address()
        )
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.trim().is_empty()
                && !self.host.is_empty()
                && !self
                    .host
                    .chars()
                    .any(|ch| ch.is_whitespace() || "/\\@,[]*?!|#".contains(ch)),
            "请填写名称和主机地址"
        );
        if self.host.contains(':') {
            self.host.parse::<std::net::Ipv6Addr>()?;
        }
        for value in [
            &self.host,
            &self.name,
            &self.user,
            &self.port,
            &self.proxy_addr,
            &self.proxy_user,
            &self.remote,
            &self.local,
            &self.key,
        ] {
            ensure!(clean(value) == *value, "字段含控制字符");
        }
        ensure!(self.port.parse::<u16>()? > 0, "端口无效");
        if !self.proxy.is_empty() {
            ensure!(
                matches!(self.proxy.as_str(), "SOCKS5" | "HTTP CONNECT")
                    && self
                        .proxy_addr
                        .rsplit_once(':')
                        .is_some_and(|(server, port)| !server.is_empty()
                            && port.parse::<u16>().unwrap_or(0) > 0),
                "请填写代理主机:端口"
            );
            ensure!(
                matches!(self.proxy_auth.as_str(), "" | "none" | "password"),
                "代理认证方式无效"
            );
            if self.proxy_auth == "password" {
                ensure!(
                    !self.proxy_user.is_empty()
                        && (!self.proxy_secret_ref.is_empty() || !self.proxy_secret.is_empty())
                        && (self.proxy != "HTTP CONNECT" || !self.proxy_user.contains(':')),
                    "请设置代理用户名和保险库凭据"
                )
            }
        }
        ensure!(
            !LOCAL_ONLY || !matches!(self.auth.as_str(), "bw" | "agent"),
            "本地版请重新选择本地凭据、私钥或临时密码"
        );
        if self.protocol == "Telnet" {
            return Ok(());
        }
        ensure!(
            matches!(self.protocol.as_str(), "SSH" | "SFTP" | "FTP")
                && !self.user.trim().is_empty(),
            "请检查协议和用户名"
        );
        if LOCAL_ONLY && self.auth == "local" {
            ensure!(!(self.setup_key && self.setup_login), "凭据类型冲突");
            if self.setup_login {
                ensure!(
                    self.item.is_empty() && self.managed_key.is_empty(),
                    "新凭据不能包含已有凭据编号"
                );
            } else if self.setup_key || !self.managed_key.is_empty() {
                ensure!(
                    self.protocol != "FTP" && self.item.is_empty(),
                    "FTP 仅支持账号密码"
                );
                if !self.managed_key.is_empty() {
                    ensure!(
                        uuid::Uuid::parse_str(&self.managed_key).is_ok()
                            && network::valid_fingerprint(&self.key),
                        "本地密钥引用无效"
                    );
                }
            } else {
                ensure!(
                    uuid::Uuid::parse_str(&self.item).is_ok(),
                    "请按 F2 选择已有本地凭据"
                );
            }
            return Ok(());
        }
        ensure!(
            matches!(self.auth.as_str(), "password" | "bw")
                || self.protocol != "FTP" && matches!(self.auth.as_str(), "key" | "agent"),
            "认证方式不可用"
        );
        if self.setup_login {
            ensure!(
                self.auth == "bw" && !self.setup_key && !self.bw_key(),
                "新建账号密码仅适用于 Bitwarden 登录条目"
            );
            if self.item.is_empty() {
                return Ok(());
            }
        }
        if self.setup_key {
            ensure!(
                self.protocol != "FTP" && matches!(self.auth.as_str(), "agent" | "bw"),
                "该连接不支持自动配置密钥"
            );
            if self.auth == "bw" && self.item.is_empty() {
                ensure!(self.bitwarden_fingerprint.is_empty(), "缺少密钥条目");
                return Ok(());
            }
            ensure!(
                self.auth != "bw" || self.bw_key(),
                "自动配置仅支持 SSH 密钥条目"
            );
        }
        if self.auth == "key" {
            ensure!(Path::new(&self.key).is_absolute(), "请填写私钥绝对路径")
        }
        if self.auth == "bw" {
            if self.bw_key() {
                ensure!(
                    self.protocol != "FTP",
                    "FTP 不支持 SSH 密钥，请按 F2 重新选择 [Login]"
                );
                ensure!(
                    network::valid_fingerprint(&self.bitwarden_fingerprint),
                    "Bitwarden 密钥指纹无效，请按 F2 重新绑定"
                );
            }
            ensure!(
                self.item.len() == 36
                    && self.item.bytes().enumerate().all(|(idx, byte)| {
                        if matches!(idx, 8 | 13 | 18 | 23) {
                            byte == b'-'
                        } else {
                            byte.is_ascii_hexdigit()
                        }
                    }),
                "请选择 Bitwarden 条目"
            )
        }
        Ok(())
    }
}
fn root() -> PathBuf {
    let base = if LOCAL_ONLY {
        "LOCALAPPDATA"
    } else {
        "APPDATA"
    };
    PathBuf::from(env::var_os(base).expect("用户数据目录不可用")).join(APP_NAME)
}
pub(crate) fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    fs::create_dir_all(path.parent().context("无效目录")?)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| -> Result<()> {
        serde_json::to_writer_pretty(&mut file, value)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
fn ask(label: &str) -> Result<String> {
    print!("{label}  ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}
fn confirm(label: &str) -> Result<()> {
    ensure!(
        ask(&format!("{label} [y/N]"))?.eq_ignore_ascii_case("y"),
        "已取消"
    );
    Ok(())
}
struct ConsoleEncoding(u32, u32);
impl ConsoleEncoding {
    fn utf8() -> Self {
        use windows_sys::Win32::System::Console::*;
        unsafe {
            let old = Self(GetConsoleCP(), GetConsoleOutputCP());
            SetConsoleCP(65001);
            SetConsoleOutputCP(65001);
            old
        }
    }
}
impl Drop for ConsoleEncoding {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Console::*;
        unsafe {
            SetConsoleCP(self.0);
            SetConsoleOutputCP(self.1);
        }
    }
}
#[tokio::main]
async fn main() -> Result<std::process::ExitCode> {
    let _cache = network::CacheGuard;
    let _encoding = ConsoleEncoding::utf8();
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("cli")) {
        let args = env::args_os()
            .skip(2)
            .map(|arg| arg.into_string().unwrap_or_default())
            .collect::<Vec<_>>();
        return Ok(cli::run(&args).await.into());
    }
    let fragment = PathBuf::from(env::var_os("LOCALAPPDATA").context("LOCALAPPDATA")?)
        .join(r"Microsoft\Windows Terminal\Fragments")
        .join(APP_NAME)
        .join("easyssh.json");
    match env::args().nth(1).as_deref() {
        Some("action-upload") => {
            let action_path = env::args_os().nth(2).context("Listary 未传入文件路径")?;
            ensure!(Path::new(&action_path).exists(), "文件或目录不存在");
            fs::create_dir_all(root())?;
            manager::run(vault::Vault::open(&root())?, Some(action_path.into())).await?;
        }
        Some("install") => {
            let command = format!("\"{}\"", env::current_exe()?.display());
            save(
                &fragment,
                &serde_json::json!({"profiles":[{"name":APP_NAME,"guid":PROFILE_GUID,"commandline":command,"startingDirectory":"%USERPROFILE%"}]}),
            )?;
            println!("已注册 {APP_NAME}，请重启 WT")
        }
        Some("uninstall") => {
            if fragment.exists() {
                fs::remove_file(fragment)?
            }
            println!("已移除入口，连接数据保留")
        }
        Some("version") => println!(
            "{APP_NAME} {} · Rust / Windows x64",
            env!("CARGO_PKG_VERSION")
        ),
        Some(operation @ ("export" | "import")) => {
            let mut vault = vault::Vault::open(&root())?;
            exchange(&mut vault, operation == "import")?;
            println!("操作完成")
        }
        Some("doctor") => {
            println!(
                "{}",
                sshconfig::diagnose().unwrap_or_else(|error| format!("SSH config · {error:#}"))
            );
            if LOCAL_ONLY {
                println!(
                    "配置 {}\nWT 注册 {}\n凭据仅在本机加密保存",
                    root().display(),
                    fragment.exists()
                );
                return Ok(std::process::ExitCode::SUCCESS);
            }
            println!(
                "配置 {}\nWT 注册 {}\nSSH Agent {}",
                root().display(),
                fragment.exists(),
                network::agent().await.is_ok()
            );
            println!(
                "wt.exe {}",
                std::process::Command::new("where.exe")
                    .arg("wt.exe")
                    .output()?
                    .status
                    .success()
            );
            match network::bw_path() {
                Some(path) => println!("bw.exe {}", path.display()),
                None => println!("bw.exe 未在 PATH 中找到"),
            }
        }
        None => {
            fs::create_dir_all(root())?;
            let vault = vault::Vault::open(&root())?;
            manager::run(vault, None).await?
        }
        _ => bail!(
            "easyssh [install | uninstall | doctor | version | cli help | export | import | action-upload <path>]"
        ),
    }
    Ok(std::process::ExitCode::SUCCESS)
}
fn exchange(vault: &mut vault::Vault, import: bool) -> Result<()> {
    let legacy = vault.legacy_path();
    let input = ask(if import && legacy.is_some() {
        "加密文件路径（直接 Enter 导入旧版 vault.enc）"
    } else if import {
        "加密文件路径"
    } else {
        "保存文件路径"
    })?;
    let path = if import && input.is_empty() {
        legacy.as_deref().context("已取消")?
    } else {
        Path::new(input.trim_matches('"'))
    };
    ensure!(!path.as_os_str().is_empty(), "已取消");
    if import {
        let bytes = fs::read(path)?;
        let password = Zeroizing::new(rpassword::prompt_password("源保险库主密码  ")?);
        confirm("用导入数据替换当前连接和凭据？")?;
        vault.import(&bytes, &password)?;
    } else {
        let password = Zeroizing::new(rpassword::prompt_password(if vault.needs_password() {
            "设置导出密码（至少 12 位）  "
        } else {
            "验证导出密码  "
        })?);
        if vault.needs_password() {
            let again = Zeroizing::new(rpassword::prompt_password("再次输入密码  ")?);
            ensure!(again == password, "两次密码不同");
        }
        let bytes = vault.export(&password)?;
        let mut file = fs::File::create_new(path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    Ok(())
}
