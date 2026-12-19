use super::*;
use russh_sftp::{client::SftpSession, protocol::OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{fs::File, io::AsyncWriteExt, time::timeout_at};

const HELP: &str = "easyssh cli list
easyssh cli check ID
easyssh cli exec ID COMMAND
easyssh cli ls ID [REMOTE]
easyssh cli get ID REMOTE LOCAL
easyssh cli put ID LOCAL REMOTE
easyssh cli mkdir ID REMOTE
easyssh cli mv ID OLD NEW
easyssh cli rm ID REMOTE --yes
easyssh cli rmdir ID REMOTE --yes";

fn valid(args: &[String]) -> bool {
    if args.iter().any(|a| a.trim().is_empty()) {
        return false;
    }
    match args {
        [op] => op == "list",
        [op, _] => matches!(op.as_str(), "check" | "ls"),
        [op, _, _] => matches!(op.as_str(), "ls" | "exec" | "mkdir"),
        [op, _, _, last] => {
            matches!(op.as_str(), "put" | "get" | "mv")
                || (matches!(op.as_str(), "rm" | "rmdir") && last == "--yes")
        }
        _ => false,
    }
}

fn id(h: &Host) -> String {
    let mut hash = Sha256::new();
    for field in [&h.name, &h.protocol, &h.host, &h.port, &h.user] {
        hash.update(field);
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())[..16].to_owned()
}

fn ready(h: &Host) -> bool {
    !h.setup_login && !h.setup_key && h.auth != "password" && h.validate().is_ok()
}

fn masked(text: &str, secrets: &[&str]) -> String {
    let mut keys = secrets
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    keys.sort_by_key(|s| std::cmp::Reverse(s.len()));
    keys.into_iter()
        .fold(text.to_owned(), |s, k| s.replace(k, "***"))
}

fn summary(h: &Host) -> Value {
    json!({"id":id(h),"name":masked(&h.name,&[&h.user,&h.proxy_user]),"protocol":h.protocol,"configured":ready(h)})
}

pub async fn run(args: &[String]) -> u8 {
    if args.is_empty() || (args.len() == 1 && matches!(args[0].as_str(), "help" | "-h" | "--help"))
    {
        println!("{HELP}");
        return 0;
    }
    if !valid(args) {
        eprintln!(
            "{}",
            json!({"error":"invalid_arguments","hint":"easyssh cli help"})
        );
        return 2;
    }
    match execute(args).await {
        Ok(data) => {
            let failed = data.get("status").is_some_and(|s| s != 0);
            println!("{data}");
            u8::from(failed)
        }
        Err(code) => {
            eprintln!("{}", json!({"error":code}));
            1
        }
    }
}

// Only fixed error codes cross this boundary. Library errors may contain account details.
async fn execute(args: &[String]) -> std::result::Result<Value, &'static str> {
    if !root().join("vault.local.enc").is_file() {
        return Err("vault_missing");
    }
    let vault = vault::Vault::open(&root()).map_err(|_| "vault_unavailable")?;
    let hosts = vault.hosts().map_err(|_| "vault_unavailable")?;
    let hosts = hosts
        .iter()
        .filter(|h| matches!(h.protocol.as_str(), "SSH" | "SFTP"));
    let op = args[0].as_str();
    if op == "list" {
        return Ok(Value::Array(hosts.map(summary).collect()));
    }
    let mut found = hosts.filter(|h| id(h) == args[1]);
    let host = found.next().ok_or("unknown_id")?;
    if found.next().is_some() {
        return Err("ambiguous_id");
    }
    if !ready(host) {
        return Err("interactive_setup_required");
    }
    if op == "exec" && host.protocol != "SSH" {
        return Err("sftp_only");
    }
    let loading = loading::Loading::unattended();
    let deadline = loading.deadline().expect("CLI deadline");
    let result = timeout_at(deadline.into(), network::login(host, &vault, &loading)).await;
    if std::time::Instant::now() >= deadline {
        return Err("connection_timeout");
    }
    let (client, _, login) = result
        .map_err(|_| "connection_timeout")?
        .map_err(|_| "connection_failed")?;
    if op == "check" {
        return Ok(json!({"ok":true}));
    }
    let proxy = if host.proxy_auth == "password" {
        Some(Zeroizing::new(
            network::proxy_secret(host, &vault).map_err(|_| "vault_unavailable")?,
        ))
    } else {
        None
    };
    let mut secrets = vec![host.user.as_str(), host.proxy_user.as_str()];
    secrets.extend(login.iter().chain(&proxy).map(|s| s.as_str()));
    if op == "exec" {
        let (status, output) = network::command_output(&client, &args[2], &[])
            .await
            .map_err(|_| "exec_failed")?;
        return Ok(json!({"status":status,"output":masked(&output,&secrets)}));
    }
    files(&client, op, &args[2..], &secrets)
        .await
        .map_err(|_| "sftp_failed")
}

async fn files(
    client: &network::Session,
    op: &str,
    paths: &[String],
    secrets: &[&str],
) -> Result<Value> {
    let channel = client.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    let sftp = SftpSession::new(channel.into_stream()).await?;
    let path = paths.first().map(String::as_str).unwrap_or(".");
    match op {
        "ls" => {
            let entries=sftp.read_dir(path).await?.map(|entry|{
                let meta=entry.metadata();
                json!({"name":masked(&entry.file_name(),secrets),"directory":meta.is_dir(),"symlink":meta.is_symlink(),"size":meta.len()})
            }).collect();
            return Ok(Value::Array(entries));
        }
        "mkdir" => sftp.create_dir(path).await?,
        "mv" => sftp.rename(path, paths[1].as_str()).await?,
        "rm" => sftp.remove_file(path).await?,
        "rmdir" => sftp.remove_dir(path).await?,
        "get" => {
            let mut src = sftp.open(path).await?;
            let mut dst = File::create_new(&paths[1]).await?;
            let bytes = tokio::io::copy(&mut src, &mut dst).await?;
            dst.sync_all().await?;
            return Ok(json!({"bytes":bytes}));
        }
        "put" => {
            let mut src = File::open(path).await?;
            ensure!(src.metadata().await?.is_file(), "file required");
            let mut dst = sftp
                .open_with_flags(
                    paths[1].as_str(),
                    OpenFlags::CREATE | OpenFlags::WRITE | OpenFlags::EXCLUDE,
                )
                .await?;
            let bytes = tokio::io::copy(&mut src, &mut dst).await?;
            dst.shutdown().await?;
            return Ok(json!({"bytes":bytes}));
        }
        _ => unreachable!(),
    }
    Ok(json!({"ok":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_entry_omits_credentials_and_binds_target() {
        let mut host = Host {
            name: "work-privateuser".into(),
            user: "privateuser".into(),
            protocol: "SSH".into(),
            host: "internal.example".into(),
            port: "22".into(),
            auth: "password".into(),
            key: "private-key-path".into(),
            item: "secret-item".into(),
            proxy_user: "proxy-account".into(),
            proxy_secret: "secret-password".into(),
            ..Default::default()
        };
        let original = id(&host);
        assert_eq!(
            summary(&host),
            json!({"id":original, "name":"work-***","protocol":"SSH","configured":false})
        );
        host.user = "other".into();
        assert_ne!(original, id(&host));
        assert!(loading::Loading::unattended().prompt("test").is_err());
    }

    #[test]
    fn delete_requires_explicit_flag_and_exact_arity() {
        for op in ["rm", "rmdir"] {
            let mut args = vec![op.to_owned(), "id".into(), "path".into()];
            assert!(!valid(&args));
            args.push("--yes".into());
            assert!(valid(&args));
            args.push("extra".into());
            assert!(!valid(&args));
        }
    }
}
