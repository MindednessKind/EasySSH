use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, KeyInit},
};
use anyhow::{Context, Result, ensure};
use argon2::{Argon2, Params};
use base64::{Engine, engine::general_purpose::STANDARD};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Serialize, Deserialize)]
struct Envelope {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    local_key: String,
    version: u32,
    salt: String,
    nonce: String,
    ciphertext: String,
}
pub(crate) fn windows_key(input: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into()?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let success = if protect {
            CryptProtectData(
                &source,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &source,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        ensure!(
            success != 0 && !output.pbData.is_null(),
            "Windows 账户无法访问本地密钥，请使用原账户或加密导出文件"
        );
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}
#[derive(Clone)]
pub struct Vault {
    revision: Option<Vec<u8>>,
    path: PathBuf,
    salt: Vec<u8>,
    key: Zeroizing<Vec<u8>>,
    data: Value,
}

fn derive(password: &str, salt: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let params = Params::new(65536, 3, 1, Some(32))
        .map_err(|error| anyhow::anyhow!("Argon2 parameters: {error}"))?;
    let mut key = Zeroizing::new(vec![0; 32]);
    Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|error| anyhow::anyhow!("Argon2id key derivation: {error}"))?;
    Ok(key)
}
#[cfg(all(test, feature = "local-only"))]
#[test]
fn local_login_survives_restart_until_last_reference_is_deleted() -> Result<()> {
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let mut vault = Vault::open(&root)?;
    let mut host = crate::Host {
        name: "fixture".into(),
        protocol: "SSH".into(),
        host: "localhost".into(),
        port: "22".into(),
        user: "demo".into(),
        auth: "local".into(),
        setup_login: true,
        ..Default::default()
    };
    host.validate()?;
    vault.save_login(std::slice::from_mut(&mut host), 0, "fixture-secret")?;
    host.validate()?;
    let mut other = host.clone();
    other.name = "second".into();
    vault.set_hosts(&[host.clone(), other.clone()])?;
    let mut reopened = Vault::open(&root)?;
    reopened.set_hosts(&[other])?;
    assert!(vault.set_hosts(&[]).is_err());
    assert_eq!(vault.local_login(&host.item)?, "fixture-secret");
    assert_eq!(reopened.local_login(&host.item)?, "fixture-secret");
    reopened.set_hosts(&[])?;
    assert!(Vault::open(&root)?.local_login(&host.item).is_err());
    for auth in ["bw", "agent"] {
        host.auth = auth.into();
        host.item.clear();
        assert!(host.validate().is_err());
    }
    fs::remove_dir_all(root)?;
    Ok(())
}

#[cfg(test)]
#[test]
fn migration_restart_and_authenticated_import() -> Result<()> {
    use crate::Host;
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    fs::create_dir(&root)?;
    let path = root.join("vault.local.enc");
    let password = "test-master-12345";
    let mut host = Host {
        name: "fixture".into(),
        protocol: "SSH".into(),
        host: "127.0.0.1".into(),
        port: "22".into(),
        user: "test".into(),
        auth: if crate::LOCAL_ONLY { "password" } else { "bw" }.into(),
        item: uuid::Uuid::new_v4().to_string(),
        favorite: true,
        remote: "/work".into(),
        proxy: "SOCKS5".into(),
        proxy_addr: "localhost:8888".into(),
        ..Default::default()
    };
    fs::write(root.join("connections.json"), serde_json::to_vec(&[&host])?)?;
    fs::write(root.join("settings.json"), br#"{"Last":"demo"}"#)?;
    let mut vault = Vault::open(&root)?;
    assert!(vault.needs_password());
    let backup_path = root.join("first.enc");
    fs::write(&backup_path, b"existing")?;
    assert!(vault.export(password, &backup_path).is_err());
    assert_eq!(fs::read(&backup_path)?, b"existing");
    assert!(vault.needs_password() && Vault::open(&root)?.needs_password());
    fs::remove_file(&backup_path)?;
    let mut outdated = Vault::open(&root)?;
    vault.export(password, &root.join("backup.enc"))?;
    assert!(outdated.export(password, &backup_path).is_err());
    assert!(outdated.needs_password() && !backup_path.exists());
    for name in ["connections", "settings"] {
        let backup = root.join(format!("{name}.pre-vault.json"));
        let permissions = backup.metadata()?.permissions();
        assert!(permissions.readonly());
        fs::set_permissions(&backup, path.metadata()?.permissions())?;
        fs::remove_file(backup)?;
    }
    assert_eq!(vault.last().as_deref(), Some("demo"));
    let saved = vault.hosts()?.remove(0);
    assert!(
        saved.favorite
            && saved.item == host.item
            && saved.remote == host.remote
            && saved.proxy == host.proxy
    );
    host.proxy_auth = "password".into();
    host.proxy_user = "test".into();
    host.proxy_secret = "private-fixture".into();
    host.validate()?;
    assert!(!serde_json::to_string(&host)?.contains("private-fixture"));
    vault.stage_proxy(&mut host);
    vault.set_hosts(&[host.clone()])?;
    assert!(vault.export("wrong", &root.join("wrong.enc")).is_err());
    vault.export(password, &root.join("vault.enc"))?;
    let bytes = fs::read(root.join("vault.enc"))?;
    assert!(!std::str::from_utf8(&bytes)?.contains("fixture"));
    vault.set_appearance(crate::ui::Appearance {
        line: true,
        bounce: true,
    })?;
    let mut stale = vault;
    let mut vault = Vault::open(&root)?;
    assert!(vault.appearance().line && vault.appearance().bounce);
    vault.set_hosts(&[])?;
    let before = stale.data.clone();
    assert!(stale.set_last("other window").is_err());
    assert!(stale.set_hosts(&[]).is_err());
    assert!(stale.data == before);
    assert_eq!(stale.secret(&host.proxy_secret_ref)?, "private-fixture");
    let old = fs::read(&path)?;
    assert!(vault.import(&bytes, "wrong").is_err());
    let mut damaged: Envelope = serde_json::from_slice(&bytes)?;
    let mut cipher = STANDARD.decode(&damaged.ciphertext)?;
    cipher[0] ^= 1;
    damaged.ciphertext = STANDARD.encode(cipher);
    assert!(
        vault
            .import(&serde_json::to_vec(&damaged)?, password)
            .is_err()
    );
    damaged.nonce.clear();
    assert!(
        vault
            .import(&serde_json::to_vec(&damaged)?, password)
            .is_err()
    );
    assert_eq!(fs::read(&path)?, old);
    assert!(vault.hosts()?.is_empty());
    vault.import(&bytes, password)?;
    assert_eq!(vault.secret(&host.proxy_secret_ref)?, "private-fixture");
    fs::remove_file(path.with_extension("lock"))?;
    fs::remove_file(path)?;
    let mut fresh = Vault::open(&root)?;
    assert!(fresh.hosts()?.is_empty());
    let legacy = fresh.legacy_path().unwrap();
    fresh.import(&fs::read(&legacy)?, password)?;
    assert_eq!(Vault::open(&root)?.hosts()?.len(), 1);
    assert_eq!(fs::read(&legacy)?, bytes);
    fs::remove_file(legacy)?;
    fs::remove_file(root.join("backup.enc"))?;
    fs::remove_file(fresh.path.with_extension("lock"))?;
    fs::remove_file(fresh.path)?;
    fs::remove_dir(root)?;
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn proxy_negotiation() -> Result<()> {
    use crate::{Host, network};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut vault = Vault {
        revision: None,
        path: PathBuf::new(),
        salt: vec![],
        key: Zeroizing::new(vec![]),
        data: serde_json::json!({"secrets":{}}),
    };
    for socks in [false, true] {
        for auth in [false, true] {
            for data_channel in [false, true] {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
                let mut host = Host {
                    host: "example.test".into(),
                    proxy_addr: listener.local_addr()?.to_string(),
                    proxy: if socks { "SOCKS5" } else { "HTTP CONNECT" }.into(),
                    proxy_user: "demo".into(),
                    proxy_auth: if auth { "password" } else { "none" }.into(),
                    proxy_secret: "test".into(),
                    ..Default::default()
                };
                vault.stage_proxy(&mut host);
                let server = tokio::spawn(async move {
                    let (mut socket, _) = listener.accept().await?;
                    if socks {
                        let mut greeting = [0; 3];
                        socket.read_exact(&mut greeting).await?;
                        assert_eq!(greeting, [5, 1, if auth { 2 } else { 0 }]);
                        socket.write_all(&[5, greeting[2]]).await?;
                        if auth {
                            let mut packet = [0; 11];
                            socket.read_exact(&mut packet).await?;
                            assert_eq!(&packet, b"\x01\x04demo\x04test");
                            socket.write_all(&[1, 0]).await?;
                        }
                        let mut request = [0; 19];
                        socket.read_exact(&mut request).await?;
                        assert_eq!(&request, b"\x05\x01\x00\x03\x0cexample.test\x00\x16");
                        socket.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 22]).await?;
                    } else {
                        let mut bytes = vec![];
                        while !bytes.ends_with(b"\r\n\r\n") {
                            bytes.push(socket.read_u8().await?)
                        }
                        let request = String::from_utf8(bytes)?;
                        assert!(request.starts_with("CONNECT example.test:22 "));
                        assert_eq!(request.contains("Proxy-Authorization:"), auth);
                        if auth {
                            assert!(
                                request
                                    .contains(&format!("Basic {}", STANDARD.encode("demo:test")))
                            )
                        }
                        socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
                    }
                    socket.write_all(b"!").await?;
                    Ok::<_, anyhow::Error>(())
                });
                let mut stream = if data_channel {
                    network::dial_data(&host, "test", 22).await?
                } else {
                    network::dial(&host, 22, &vault).await?
                };
                assert_eq!(stream.read_u8().await?, b'!');
                server.await??;
            }
        }
    }
    Ok(())
}
impl Vault {
    pub fn open(root: &Path) -> Result<Self> {
        fs::create_dir_all(root)?;
        let path = root.join("vault.local.enc");
        if path.try_exists()? {
            let bytes = fs::read(&path)?;
            return Self::decode(path, &bytes, None);
        }
        Self::migrate(root, path)
    }
    pub fn legacy_path(&self) -> Option<PathBuf> {
        let path = self.path.with_file_name("vault.enc");
        path.is_file().then_some(path)
    }
    fn migrate(root: &Path, path: PathBuf) -> Result<Self> {
        let legacy = root.join("connections.json");
        let legacy_settings = root.join("settings.json");
        let hosts = if legacy.exists() {
            serde_json::from_slice(&fs::read(&legacy)?)?
        } else {
            serde_json::json!([])
        };
        let settings = if legacy_settings.exists() {
            serde_json::from_slice::<Value>(&fs::read(&legacy_settings)?)?
        } else {
            serde_json::json!({})
        };
        let mut vault = Self {
            revision: None,
            path,
            salt: Vec::new(),
            key: Zeroizing::new(vec![]),
            data: serde_json::json!({"version":1,"hosts":hosts,"settings":settings,"secrets":{}}),
        };
        ensure!(vault.data["settings"].is_object(), "旧设置无效");
        let mut hosts = vault.hosts()?;
        for host in &mut hosts {
            vault.stage_proxy(host)
        }
        vault.data["hosts"] = serde_json::to_value(hosts)?;
        let originals = [legacy, legacy_settings];
        for original in &originals {
            ensure!(
                !original.exists() || !original.with_extension("pre-vault.json").exists(),
                "备份已存在，请先归档"
            )
        }
        vault.key.resize(32, 0);
        OsRng.fill_bytes(&mut vault.key);
        vault.store()?;
        for original in originals.into_iter().filter(|file| file.exists()) {
            let backup = original.with_extension("pre-vault.json");
            fs::rename(original, &backup)?;
            let mut permissions = fs::metadata(&backup)?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(backup, permissions)?;
        }
        Ok(vault)
    }
    fn decode(path: PathBuf, bytes: &[u8], password: Option<&str>) -> Result<Self> {
        let envelope: Envelope = serde_json::from_slice(bytes)?;
        let salt = STANDARD.decode(envelope.salt)?;
        let nonce = STANDARD.decode(envelope.nonce)?;
        ensure!(nonce.len() == 12, "保险库头部损坏");
        let key = if let Some(password) = password {
            ensure!(
                envelope.version == 1 && salt.len() == 16 && envelope.local_key.is_empty(),
                "需要可移植加密导出文件"
            );
            derive(password, &salt)?
        } else {
            ensure!(envelope.version == 2, "本地保险库格式错误");
            let mut wrapped = windows_key(&STANDARD.decode(envelope.local_key)?, false)?;
            ensure!(wrapped.len() >= 32 && wrapped[32..] == salt, "本地密钥损坏");
            wrapped.truncate(32);
            wrapped
        };
        let ciphertext = STANDARD.decode(envelope.ciphertext)?;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key));
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(Nonce::from_slice(&nonce), ciphertext.as_ref())
                .map_err(|_| anyhow::anyhow!("主密码错误或保险库损坏"))?,
        );
        let data: Value = serde_json::from_slice(&plaintext)?;
        ensure!(
            data["version"] == 1
                && data["hosts"].is_array()
                && data["settings"].is_object()
                && data["secrets"].is_object()
                && (data["settings"]["recent"].is_null() || data["settings"]["recent"].is_object()),
            "无效保险库"
        );
        Ok(Self {
            revision: Some(bytes.to_vec()),
            path,
            salt,
            key,
            data,
        })
    }
    pub fn needs_password(&self) -> bool {
        self.salt.is_empty()
    }

    pub fn export(&mut self, password: &str, path: &Path) -> Result<()> {
        use std::io::Write;
        let mut staged = self.clone();
        if self.needs_password() {
            ensure!(password.chars().count() >= 12, "导出密码至少 12 位");
            staged.salt.resize(16, 0);
            OsRng.fill_bytes(&mut staged.salt);
            staged.key = derive(password, &staged.salt)?;
        }
        let bytes = staged.seal(false)?;
        Self::decode(self.path.clone(), &bytes, Some(password))?;
        let mut file = fs::File::create_new(path)?;
        let result = (|| -> Result<()> {
            file.write_all(&bytes)?;
            file.sync_all()?;
            if self.needs_password() {
                staged.store()?;
                *self = staged;
            }
            Ok(())
        })();
        drop(file);
        if result.is_err() {
            fs::remove_file(path).context("导出失败，未能清理目标文件")?;
        }
        result
    }
    fn seal(&self, local: bool) -> Result<Vec<u8>> {
        let mut nonce = [0; 12];
        OsRng.fill_bytes(&mut nonce);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.key));
        let ciphertext = Zeroizing::new(
            cipher
                .encrypt(
                    Nonce::from_slice(&nonce),
                    Zeroizing::new(serde_json::to_vec(&self.data)?).as_slice(),
                )
                .map_err(|_| anyhow::anyhow!("加密失败"))?,
        );
        let envelope = Envelope {
            version: if local { 2 } else { 1 },
            local_key: if local {
                let mut wrapped = self.key.clone();
                wrapped.extend_from_slice(&self.salt);
                STANDARD.encode(&*windows_key(&wrapped, true)?)
            } else {
                String::new()
            },
            salt: STANDARD.encode(&self.salt),
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(&*ciphertext),
        };
        Ok(serde_json::to_vec(&envelope)?)
    }
    fn store(&mut self) -> Result<()> {
        use std::io::Write;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path.with_extension("lock"))?;
        lock.lock()?;
        let disk = if self.path.try_exists()? {
            Some(fs::read(&self.path)?)
        } else {
            None
        };
        ensure!(
            disk == self.revision,
            "保险库已由其他窗口修改，已阻止覆盖，请重新打开"
        );
        let tmp = self
            .path
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        let result = (|| -> Result<()> {
            let bytes = self.seal(true)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, &self.path)?;
            self.revision = Some(bytes);
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
    pub fn hosts(&self) -> Result<Vec<crate::Host>> {
        Ok(serde_json::from_value(self.data["hosts"].clone())?)
    }
    pub fn ignored_aliases(&self) -> Vec<String> {
        serde_json::from_value(self.data["settings"]["IgnoredOpenSSH"].clone()).unwrap_or_default()
    }
    pub fn update(&mut self, edit: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let mut staged = self.clone();
        edit(&mut staged)?;
        staged.store()?;
        *self = staged;
        Ok(())
    }
    pub fn ignore_alias(&mut self, alias: &str) {
        let mut ignored = self.ignored_aliases();
        ignored.push(alias.into());
        self.data["settings"]["IgnoredOpenSSH"] = serde_json::json!(ignored);
    }
    pub fn set_hosts(&mut self, hosts: &[crate::Host]) -> Result<()> {
        self.update(|next| next.stage_hosts(hosts))
    }
    pub fn stage_hosts(&mut self, hosts: &[crate::Host]) -> Result<()> {
        if let Some(values) = self.data["secrets"].as_object_mut() {
            values.retain(|id, _| hosts.iter().any(|host| host.proxy_secret_ref == *id))
        }
        if let Some(values) = self.data["localLogins"].as_object_mut() {
            values.retain(|id, _| hosts.iter().any(|h| h.auth == "local" && h.item == *id));
        }
        self.data["hosts"] = serde_json::to_value(hosts)?;
        Ok(())
    }
    pub fn local_login(&self, id: &str) -> Result<String> {
        self.data["localLogins"][id]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .context("未找到本地密码，请重新创建凭据")
    }
    pub fn save_login(
        &mut self,
        hosts: &mut [crate::Host],
        index: usize,
        password: &str,
    ) -> Result<()> {
        ensure!(
            crate::LOCAL_ONLY
                && hosts[index].auth == "local"
                && hosts[index].setup_login
                && !password.is_empty(),
            "本地登录凭据状态无效"
        );
        let id = uuid::Uuid::new_v4().to_string();
        hosts[index].item = id.clone();
        hosts[index].setup_login = false;
        if let Err(err) = self.update(|next| {
            next.data["localLogins"][&id] = Value::String(password.into());
            next.stage_hosts(hosts)
        }) {
            hosts[index].item.clear();
            hosts[index].setup_login = true;
            return Err(err);
        }
        Ok(())
    }
    pub fn appearance(&self) -> crate::ui::Appearance {
        serde_json::from_value(self.data["settings"]["Appearance"].clone()).unwrap_or_default()
    }
    pub fn set_appearance(&mut self, value: crate::ui::Appearance) -> Result<()> {
        self.update(|next| {
            next.data["settings"]["Appearance"] = serde_json::to_value(value)?;
            Ok(())
        })
    }
    pub fn last(&self) -> Option<String> {
        self.data["settings"]["Last"].as_str().map(str::to_owned)
    }
    pub fn set_last(&mut self, last: &str) -> Result<()> {
        self.update(|next| {
            next.data["settings"]["Last"] = Value::String(last.into());
            Ok(())
        })
    }
    pub fn stage_proxy(&mut self, host: &mut crate::Host) {
        if host.proxy.is_empty() || host.proxy_auth != "password" {
            host.proxy_secret_ref.clear();
            host.proxy_auth.clear()
        } else if !host.proxy_secret.is_empty() {
            host.proxy_secret_ref = uuid::Uuid::new_v4().to_string();
            self.data["secrets"][&host.proxy_secret_ref] =
                Value::String(std::mem::take(&mut host.proxy_secret))
        }
        host.proxy_secret.zeroize();
    }
    pub fn secret(&self, id: &str) -> Result<String> {
        self.data["secrets"][id]
            .as_str()
            .map(str::to_owned)
            .context("保险库中找不到该凭据")
    }
    pub fn import(&mut self, bytes: &[u8], password: &str) -> Result<()> {
        let staged = Self::decode(self.path.clone(), bytes, Some(password))?;
        for host in staged.hosts()? {
            host.validate()?;
            if host.auth == "local" && !host.item.is_empty() {
                staged.local_login(&host.item)?;
            }
            ensure!(host.proxy_secret.is_empty(), "无效凭据字段");
            if host.proxy_auth == "password" {
                staged.secret(&host.proxy_secret_ref)?;
            }
        }
        let data = staged.data;
        let previous = if self.needs_password() {
            Some((
                std::mem::replace(&mut self.key, staged.key),
                std::mem::replace(&mut self.salt, staged.salt),
            ))
        } else {
            None
        };
        let old = std::mem::replace(&mut self.data, data);
        if let Err(error) = self.store() {
            if let Some((key, salt)) = previous {
                self.key = key;
                self.salt = salt
            }
            self.data = old;
            return Err(error);
        }
        Ok(())
    }
}
