use super::*;
use base64::Engine;
use russh_sftp::{
    client::{SftpSession, error::Error},
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use tokio::io::AsyncSeekExt;

fn fingerprint(key: &keys::PrivateKey) -> String {
    key.public_key().fingerprint(HashAlg::Sha256).to_string()
}

fn local_path(folder: &Path, id: &str) -> Result<PathBuf> {
    let id = uuid::Uuid::parse_str(id).context("本机密钥编号无效")?;
    Ok(folder.join("keys").join(format!("{id}.dpapi")))
}

fn store_local(folder: &Path, host: &mut Host, key: &keys::PrivateKey) -> Result<()> {
    let id = uuid::Uuid::new_v4().to_string();
    let protected = vault::windows_key(&key.to_bytes()?, true)?;
    save(&local_path(folder, &id)?, &*protected)?;
    host.managed_key = id;
    host.key = fingerprint(key);
    Ok(())
}

fn local(folder: &Path, host: &Host) -> Result<keys::PrivateKey> {
    let path = local_path(folder, &host.managed_key)?;
    let encrypted: Vec<u8> = serde_json::from_slice(
        &fs::read(path).context("找不到本机密钥，请检查 Windows 用户和设备")?,
    )?;
    let bytes = vault::windows_key(&encrypted, false)?;
    let key = keys::PrivateKey::from_bytes(&bytes)?;
    ensure!(fingerprint(&key) == host.key, "本机密钥指纹不匹配");
    Ok(key)
}

async fn load_agent(host: &Host) -> Result<Option<(AgentClient<NamedPipeClient>, PublicKey)>> {
    if LOCAL_ONLY || env::var_os("EASYSSH_NO_AGENT").is_some() {
        return Ok(None);
    }
    let Ok(mut signer) = agent().await else {
        return Ok(None);
    };
    let find = |keys: Vec<PublicKey>| {
        keys.into_iter()
            .find(|k| k.fingerprint(HashAlg::Sha256).to_string() == host.key)
    };
    let Ok(keys) = signer.request_identities().await else {
        return Ok(None);
    };
    if let Some(key) = find(keys) {
        return Ok(Some((signer, key)));
    }
    let private = local(&root(), host)?;
    if signer.add_identity(&private, &[]).await.is_err() {
        return Ok(None);
    }
    let Ok(keys) = signer.request_identities().await else {
        return Ok(None);
    };
    Ok(find(keys).map(|key| (signer, key)))
}

pub(super) async fn authenticate(client: &mut Session, host: &Host) -> Result<()> {
    // Only fall back before signing. Never bypass a denied signature request.
    let identity = timeout(Duration::from_secs(3), load_agent(host))
        .await
        .unwrap_or(Ok(None))?;
    let result = if let Some((mut signer, key)) = identity {
        client
            .authenticate_publickey_with(&host.user, key, None, &mut signer)
            .await?
    } else {
        let private = local(&root(), host)?;
        client
            .authenticate_publickey(
                &host.user,
                keys::PrivateKeyWithHashAlg::new(Arc::new(private), None),
            )
            .await?
    };
    ensure!(
        result.success(),
        "SSH 拒绝已配置的密钥，请检查用户名及服务端授权"
    );
    Ok(())
}

fn item_input(name: &str, key: &keys::PrivateKey) -> Result<Zeroizing<String>> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Ssh<'a> {
        private_key: &'a str,
        public_key: String,
        key_fingerprint: String,
    }
    #[derive(Serialize)]
    struct Item<'a> {
        r#type: u8,
        name: &'a str,
        #[serde(rename = "sshKey")]
        ssh_key: Ssh<'a>,
    }
    let private = key.to_openssh(keys::ssh_key::LineEnding::LF)?;
    let item = Item {
        r#type: 5,
        name,
        ssh_key: Ssh {
            private_key: &private,
            public_key: key.public_key().to_openssh()?,
            key_fingerprint: fingerprint(key),
        },
    };
    let bytes = Zeroizing::new(serde_json::to_vec(&item)?);
    Ok(Zeroizing::new(
        base64::engine::general_purpose::STANDARD.encode(&*bytes),
    ))
}

fn login_input(host: &Host, password: &str) -> Result<Zeroizing<String>> {
    #[derive(Serialize)]
    struct Login<'a> {
        username: &'a str,
        password: &'a str,
        uris: [Uri; 1],
    }
    #[derive(Serialize)]
    struct Uri {
        uri: String,
    }
    #[derive(Serialize)]
    struct Item<'a> {
        r#type: u8,
        name: String,
        login: Login<'a>,
    }
    let item = Item {
        r#type: 1,
        name: format!("EasySSH · {} · {}@{}", host.name, host.user, host.address()),
        login: Login {
            username: &host.user,
            password,
            uris: [Uri {
                uri: format!(
                    "{}://{}",
                    host.protocol.to_ascii_lowercase(),
                    host.address()
                ),
            }],
        },
    };
    let bytes = Zeroizing::new(serde_json::to_vec(&item)?);
    Ok(Zeroizing::new(
        base64::engine::general_purpose::STANDARD.encode(&*bytes),
    ))
}

fn check_login(item: &BwItem, host: &Host) -> Result<()> {
    ensure!(
        item.kind == 1
            && item
                .login
                .as_ref()
                .and_then(|login| login.username.as_deref())
                == Some(host.user.as_str()),
        "Bitwarden 返回的凭据类型或账号不匹配"
    );
    uuid::Uuid::parse_str(&item.id).context("Bitwarden 未返回有效条目编号")?;
    Ok(())
}

// Persist the returned ID before syncing. A failed sync must not create a second login.
pub(super) fn finish_login(
    hosts: &mut [Host],
    index: usize,
    vault: &mut vault::Vault,
    loading: &Loading,
    verified: Option<&str>,
) -> Result<()> {
    if LOCAL_ONLY {
        loading.stage("正在加密保存本地凭据")?;
        return vault.save_login(hosts, index, verified.context("没有已验证的密码")?);
    }
    let mut screen = loading.screen.lock().unwrap();
    let mut wait = bitwarden::Wait(Some(&mut screen));
    let host = &mut hosts[index];
    ensure!(
        host.setup_login && host.auth == "bw" && !host.bw_key(),
        "新建登录凭据状态无效"
    );
    if host.item.is_empty() {
        let password = verified
            .filter(|v| !v.is_empty())
            .context("没有已验证的密码，未创建条目")?;
        let item: BwItem = bw_command(
            &["create", "item"],
            bitwarden::load(&root())?,
            false,
            &mut wait,
            Some(login_input(host, password)?),
        )?;
        check_login(&item, host)?;
        host.item = item.id;
        host.extra.insert(
            "BitwardenLabel".into(),
            format!("[Login] {}", clean(&item.name)).into(),
        );
    }
    vault.set_hosts(hosts)?;
    let host = &hosts[index];
    let item: BwItem = bw(
        &["get", "item", &host.item],
        bitwarden::load(&root())?,
        true,
        &mut wait,
    )?;
    check_login(&item, host)?;
    ensure!(item.id == host.item, "同步后登录条目编号不匹配");
    hosts[index].setup_login = false;
    if let Err(error) = vault.set_hosts(hosts) {
        hosts[index].setup_login = true;
        return Err(error);
    }
    clear_passwords();
    Ok(())
}

#[test]
fn login_payload_is_separate_from_host_metadata() -> Result<()> {
    let host = Host {
        auth: "bw".into(),
        protocol: "SSH".into(),
        user: "demo".into(),
        host: "::1".into(),
        port: "22".into(),
        name: "test".into(),
        setup_login: true,
        ..Host::default()
    };
    if LOCAL_ONLY {
        assert!(host.validate().is_err());
        return Ok(());
    }
    host.validate()?;
    let input = login_input(&host, "fixture-only")?;
    let bytes = Zeroizing::new(base64::engine::general_purpose::STANDARD.decode(input.as_bytes())?);
    let json: serde_json::Value = serde_json::from_slice(&bytes)?;
    assert_eq!(json["type"], 1);
    assert_eq!(json["login"]["username"], "demo");
    assert_eq!(json["login"]["password"], "fixture-only");
    assert_eq!(json["login"]["uris"][0]["uri"], "ssh://[::1]:22");
    assert!(!serde_json::to_string(&host)?.contains("fixture-only"));
    assert!(
        Host {
            setup_key: true,
            ..host
        }
        .validate()
        .is_err()
    );
    Ok(())
}

fn create_item(host: &mut Host, key: &keys::PrivateKey, loading: &Loading) -> Result<()> {
    let name = format!("EasySSH · {} · {}@{}", host.name, host.user, host.address());
    let mut screen = loading.screen.lock().unwrap();
    let item: BwItem = bw_command(
        &["create", "item"],
        bitwarden::load(&root())?,
        false,
        &mut bitwarden::Wait(Some(&mut screen)),
        Some(item_input(&name, key)?),
    )?;
    ensure!(
        item.kind == 5 && item.identity()?.1 == fingerprint(key),
        "Bitwarden 返回的密钥不匹配"
    );
    uuid::Uuid::parse_str(&item.id).context("Bitwarden 未返回有效条目编号")?;
    host.item = item.id;
    host.bitwarden_fingerprint = fingerprint(key);
    host.extra
        .insert("BitwardenLabel".into(), format!("[SSH Key] {name}").into());
    Ok(())
}

fn sync_item(host: &Host, loading: &Loading) -> Result<PublicKey> {
    let mut screen = loading.screen.lock().unwrap();
    let item: BwItem = bw(
        &["get", "item", &host.item],
        bitwarden::load(&root())?,
        true,
        &mut bitwarden::Wait(Some(&mut screen)),
    )?;
    ensure!(
        item.id == host.item && item.kind == 5 && item.identity()?.1 == host.bitwarden_fingerprint,
        "同步后密钥指纹不匹配，未写入远端"
    );
    Ok(PublicKey::from_openssh(
        item.ssh_key
            .and_then(|k| k.public_key)
            .context("同步后缺少公钥")?
            .trim(),
    )?)
}

async fn attrs(sftp: &SftpSession, path: &str) -> Result<Option<FileAttributes>> {
    match sftp.symlink_metadata(path).await {
        Ok(meta) => Ok(Some(meta)),
        Err(Error::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
        Err(error) => Err(error.into()),
    }
}

async fn install(client: &Session, key: &PublicKey) -> Result<()> {
    const DIR: &str = ".ssh";
    const FILE: &str = ".ssh/authorized_keys";
    let channel = client.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    let files = SftpSession::new(channel.into_stream())
        .await
        .context("自动配置需要 SFTP 子系统")?;
    let mode = |permissions| FileAttributes {
        permissions: Some(permissions),
        ..Default::default()
    };
    if let Some(meta) = attrs(&files, DIR).await? {
        ensure!(meta.is_dir(), "远端 .ssh 不是普通目录");
    } else {
        files.create_dir(DIR).await?;
        files.set_metadata(DIR, mode(0o700)).await?;
    }
    let line = key.to_openssh()?;
    let mut flags = OpenFlags::WRITE | OpenFlags::APPEND;
    let mut old = vec![];
    if let Some(meta) = attrs(&files, FILE).await? {
        ensure!(meta.is_regular(), "远端授权文件不是普通文件");
        const MAX: u64 = 4 * 1024 * 1024;
        files
            .open(FILE)
            .await?
            .take(MAX + 1)
            .read_to_end(&mut old)
            .await?;
        ensure!(old.len() <= MAX as usize, "远端授权文件过大");
        if old
            .split(|b| *b == b'\n')
            .any(|v| v.trim_ascii() == line.as_bytes())
        {
            return Ok(());
        }
    } else {
        flags |= OpenFlags::CREATE | OpenFlags::EXCLUDE;
    }
    let mut file = files
        .open_with_flags_and_attributes(FILE, flags, mode(0o600))
        .await?;
    let end = file.seek(std::io::SeekFrom::End(0)).await?;
    ensure!(end == old.len() as u64, "授权文件已变更，请重新连接");
    let prefix = if old.is_empty() || old.ends_with(b"\n") {
        ""
    } else {
        "\n"
    };
    file.write_all(format!("{prefix}{line}\n").as_bytes())
        .await?;
    file.shutdown().await?;
    Ok(())
}

pub(super) async fn configure(
    client: &Session,
    hosts: &mut [Host],
    index: usize,
    vault: &mut vault::Vault,
    loading: &Loading,
) -> Result<()> {
    loading.stage("准备 Ed25519 密钥")?;
    let host = &mut hosts[index];
    let bw = !LOCAL_ONLY && host.auth == "bw";
    if (bw && host.item.is_empty()) || (!bw && host.managed_key.is_empty()) {
        let key = keys::PrivateKey::random(&mut rand::rngs::OsRng, keys::Algorithm::Ed25519)?;
        if bw {
            create_item(host, &key, loading)?;
        } else {
            store_local(&root(), host, &key)?;
        }
    }
    // Commit the reference before modifying the server. Retry the same key after interruption.
    vault.set_hosts(hosts)?;
    let host = &hosts[index];
    let public = if bw {
        sync_item(host, loading)?
    } else {
        local(&root(), host)?.public_key().clone()
    };
    loading
        .during("正在配置远端公钥", async {
            timeout(Duration::from_secs(30), install(client, &public))
                .await
                .context("写入公钥超时")?
        })
        .await
        .context("远端公钥配置失败，重连将复用现有密钥")?;
    if !bw && !LOCAL_ONLY {
        // A disabled or read-only agent is fine: DPAPI remains available.
        let _ = timeout(Duration::from_secs(3), load_agent(host)).await;
    }
    hosts[index].setup_key = false;
    if let Err(error) = vault.set_hosts(hosts) {
        hosts[index].setup_key = true;
        return Err(error.context("公钥已写入，保存连接状态失败"));
    }
    Ok(())
}

#[test]
fn local_and_bitwarden_key_roundtrip() -> Result<()> {
    let folder = env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let mut host = Host::default();
    let key = keys::PrivateKey::random(&mut rand::rngs::OsRng, keys::Algorithm::Ed25519)?;
    store_local(&folder, &mut host, &key)?;
    assert_eq!(local(&folder, &host)?.public_key(), key.public_key());
    host.key.clear();
    assert!(local(&folder, &host).is_err());
    assert!(local_path(&folder, "../file").is_err());
    let input = item_input("测试", &key)?;
    let bytes = Zeroizing::new(base64::engine::general_purpose::STANDARD.decode(input.as_bytes())?);
    let item: serde_json::Value = serde_json::from_slice(&bytes)?;
    assert_eq!(item["type"], 5);
    assert_eq!(item["sshKey"]["keyFingerprint"], fingerprint(&key));
    assert_eq!(
        keys::PrivateKey::from_openssh(item["sshKey"]["privateKey"].as_str().unwrap())?
            .public_key(),
        key.public_key()
    );
    fs::remove_dir_all(folder)?;
    Ok(())
}
