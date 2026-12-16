use super::*;
use glob::{MatchOptions, Pattern};
use std::collections::{HashMap, HashSet};

const SOURCE: &str = "OpenSshAlias";
const PINNED: &str = "OpenSshEdited";

struct Config {
    home: PathBuf,
    path: PathBuf,
    username: String,
    lines: Vec<(String, Vec<String>)>,
    aliases: Vec<String>,
    seen: HashSet<String>,
    active: HashSet<PathBuf>,
    bytes: usize,
}

fn words(line: &str) -> Result<Vec<String>> {
    let mut result = vec![];
    let mut word = String::new();
    let mut quote = None;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && chars
                .peek()
                .is_some_and(|next| matches!(next, '"' | '\'' | ' ' | '#'))
        {
            word.push(chars.next().unwrap());
            continue;
        }
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None
            } else {
                word.push(ch)
            }
        } else if matches!(ch, '"' | '\'') {
            quote = Some(ch)
        } else if ch == '#' && word.is_empty() {
            break;
        } else if ch.is_whitespace()
            || ch == '=' && (result.is_empty() || result.len() == 1 && word.is_empty())
        {
            if !word.is_empty() {
                result.push(std::mem::take(&mut word))
            }
        } else {
            word.push(ch)
        }
    }
    ensure!(quote.is_none(), "引号未闭合");
    if !word.is_empty() {
        result.push(word)
    }
    Ok(result)
}

fn pattern(value: &str) -> Result<Pattern> {
    Ok(Pattern::new(&value.replace('[', "[[]"))?)
}
fn matches_host(patterns: &[String], alias: &str) -> Result<bool> {
    let mut positive = false;
    for item in patterns {
        let name = item.strip_prefix('!').unwrap_or(item);
        if pattern(&name.to_ascii_lowercase())?.matches(&alias.to_ascii_lowercase()) {
            if name != item {
                return Ok(false);
            }
            positive = true;
        }
    }
    Ok(positive)
}
fn expand(home: &Path, value: &str) -> PathBuf {
    if let Some(relative) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        home.join(relative)
    } else {
        PathBuf::from(value)
    }
}
impl Config {
    fn local() -> Result<Self> {
        let home = PathBuf::from(env::var_os("USERPROFILE").context("USERPROFILE")?);
        let path = env::var("EASYSSH_SSH_CONFIG")
            .ok()
            .filter(|path| !path.is_empty())
            .map(|path| expand(&home, &path))
            .unwrap_or_else(|| home.join(r".ssh\config"));
        Self::read(home, path, env::var("USERNAME").unwrap_or_default())
    }
    fn read(home: PathBuf, path: PathBuf, username: String) -> Result<Self> {
        let mut config = Self {
            home,
            path: path.clone(),
            username,
            lines: vec![],
            aliases: vec![],
            seen: HashSet::new(),
            active: HashSet::new(),
            bytes: 0,
        };
        if path.try_exists()? {
            config.parse(&path)?
        }
        Ok(config)
    }
    fn parse(&mut self, path: &Path) -> Result<()> {
        ensure!(
            self.active.len() < 16 && self.active.insert(path.canonicalize()?),
            "Include 循环或过深"
        );
        let bytes = fs::metadata(path)?.len();
        ensure!(
            bytes <= 4194304 && self.bytes + bytes as usize <= 4194304,
            "SSH 配置超过 4 MiB"
        );
        self.bytes += bytes as usize;
        let text =
            fs::read_to_string(path).with_context(|| format!("读取 {} 失败", path.display()))?;
        for (number, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let keyword = line
                .trim_start()
                .split([' ', '\t', '='])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if !matches!(
                keyword.as_str(),
                "include"
                    | "host"
                    | "match"
                    | "hostname"
                    | "port"
                    | "user"
                    | "identityfile"
                    | "preferredauthentications"
                    | "pubkeyauthentication"
                    | "proxyjump"
                    | "proxycommand"
                    | "hostkeyalias"
            ) {
                continue;
            }
            let mut tokens =
                words(line).with_context(|| format!("{}:{}", path.display(), number + 1))?;
            if tokens.is_empty() {
                continue;
            }
            let key = tokens.remove(0).to_ascii_lowercase();
            ensure!(
                !tokens.is_empty(),
                "{}:{} 缺少参数",
                path.display(),
                number + 1
            );
            if key == "include" {
                self.lines.push(("begin-include".into(), vec![]));
                for item in tokens {
                    let file = expand(&self.home, &item);
                    let file = if file.is_absolute() {
                        file
                    } else {
                        self.home.join(".ssh").join(file)
                    };
                    ensure!(
                        !file.to_string_lossy().starts_with("\\\\")
                            && !file.to_string_lossy().starts_with("//"),
                        "不读取网络 Include"
                    );
                    for entry in glob::glob_with(
                        file.to_str().context("Include 路径无效")?,
                        MatchOptions {
                            case_sensitive: false,
                            ..Default::default()
                        },
                    )? {
                        let file = entry?;
                        if file.is_file() {
                            self.parse(&file)?
                        }
                    }
                }
                self.lines.push(("end-include".into(), vec![]));
                continue;
            }
            if key == "host" {
                for alias in &tokens {
                    if !alias.contains(['*', '?', '!'])
                        && !alias.starts_with('-')
                        && self.seen.insert(alias.to_ascii_lowercase())
                    {
                        self.aliases.push(alias.clone())
                    }
                }
            }
            self.lines.push((key, tokens));
        }
        self.active.remove(&path.canonicalize()?);
        Ok(())
    }
    fn resolve(&self, alias: &str) -> Result<Host> {
        let mut enabled = true;
        let mut declared = false;
        let mut values = HashMap::new();
        let mut scopes = vec![];
        for (key, args) in &self.lines {
            match key.as_str() {
                "begin-include" => scopes.push(enabled),
                "end-include" => enabled = scopes.pop().context("Include 层级异常")?,
                _ if scopes.last() == Some(&false) => continue,
                "host" => {
                    enabled = matches_host(args, alias)?;
                    declared |= enabled && args.iter().any(|name| name.eq_ignore_ascii_case(alias));
                }
                "match" => enabled = args.len() == 1 && args[0].eq_ignore_ascii_case("all"),
                _ if enabled && !args.is_empty() => {
                    values.entry(key.as_str()).or_insert(args[0].as_str());
                }
                _ => {}
            }
        }
        ensure!(declared, "未匹配到有效 Host");
        for key in ["proxyjump", "proxycommand", "hostkeyalias"] {
            ensure!(
                values
                    .get(key)
                    .is_none_or(|value| value.eq_ignore_ascii_case("none")),
                "不支持 {key}"
            )
        }
        let mut host = Host {
            name: alias.into(),
            protocol: "SSH".into(),
            host: values
                .get("hostname")
                .unwrap_or(&alias)
                .replace("%h", alias),
            port: values.get("port").copied().unwrap_or("22").into(),
            user: values.get("user").copied().unwrap_or(&self.username).into(),
            auth: if crate::LOCAL_ONLY {
                "password"
            } else {
                "agent"
            }
            .into(),
            ..Default::default()
        };
        if let Some(identity) = values
            .get("identityfile")
            .filter(|path| !path.eq_ignore_ascii_case("none"))
        {
            let path = identity
                .replace("%d", &self.home.to_string_lossy())
                .replace("%h", &host.host)
                .replace("%r", &host.user)
                .replace("%p", &host.port)
                .replace("%n", alias)
                .replace("%u", &self.username);
            let key = expand(&self.home, &path);
            ensure!(
                !key.to_string_lossy().starts_with("\\\\")
                    && !key.to_string_lossy().starts_with("//"),
                "不使用网络私钥路径"
            );
            host.key = if key.is_absolute() {
                key
            } else {
                self.home.join(key)
            }
            .to_string_lossy()
            .into_owned();
            host.auth = "key".into();
        } else if values
            .get("preferredauthentications")
            .is_some_and(|value| value.split(',').next() == Some("password"))
            || values.get("pubkeyauthentication") == Some(&"no")
        {
            host.auth = "password".into()
        }
        host.extra.insert(SOURCE.into(), alias.into());
        host.validate()?;
        Ok(host)
    }
    fn merge(&self, hosts: &mut Vec<Host>, ignored: &[String]) -> (usize, usize, usize) {
        let mut added = 0;
        let mut changed = 0;
        let mut skipped = 0;
        for alias in &self.aliases {
            if ignored.iter().any(|item| item.eq_ignore_ascii_case(alias)) {
                continue;
            }
            let Ok(mut candidate) = self.resolve(alias) else {
                skipped += 1;
                continue;
            };
            if let Some(existing) = hosts
                .iter_mut()
                .find(|host| source(host).is_some_and(|name| name.eq_ignore_ascii_case(alias)))
            {
                if existing.extra.contains_key(PINNED) {
                    continue;
                }
                if existing.target() != candidate.target()
                    || existing.key != candidate.key
                    || existing.auth != candidate.auth
                {
                    candidate.favorite = existing.favorite;
                    candidate.local.clone_from(&existing.local);
                    if existing.target() == candidate.target() {
                        candidate.remote.clone_from(&existing.remote)
                    }
                    *existing = candidate;
                    changed += 1;
                }
            } else if !hosts.iter().any(|host| {
                host.protocol == "SSH"
                    && (host.name.eq_ignore_ascii_case(alias)
                        || source(host).is_none() && host.target() == candidate.target())
            }) {
                hosts.push(candidate);
                added += 1;
            }
        }
        (added, changed, skipped)
    }
}
pub fn source(host: &Host) -> Option<&str> {
    host.extra.get(SOURCE)?.as_str()
}
pub fn pin(host: &mut Host) {
    if source(host).is_some() {
        host.extra.insert(PINNED.into(), true.into());
    }
}
pub fn diagnose() -> Result<String> {
    let config = Config::local()?;
    if !config.path.is_file() {
        return Ok(format!("SSH config {} · 文件不存在", config.path.display()));
    }
    Ok(format!(
        "SSH config {} · {} 个别名",
        config.path.display(),
        config.aliases.len()
    ))
}

#[test]
fn imports_and_preserves_overrides() -> Result<()> {
    let home = env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let dir = home.join(".ssh");
    let parts = dir.join("parts");
    fs::create_dir_all(&parts)?;
    let path = dir.join("config");
    let include = parts.join("dev.conf");
    let load = || Config::read(home.clone(), path.clone(), "default".into());
    fs::write(
        &path,
        "\u{feff}Include parts/*.conf\nHost blocked\n ProxyJump gateway\nHost *.test !skip.test\n User pat\nHost *\n Port 2222\n",
    )?;
    fs::write(
        &include,
        "Host dev.test skip.test\n HostName=%h.example.org\n IdentityFile \"~/.ssh/key %r\" # comment\nHost dev.test\n Port 2200\n",
    )?;
    let config = load()?;
    let mut hosts = vec![];
    assert_eq!(config.merge(&mut hosts, &[]), (2, 0, 1));
    assert_eq!(hosts[0].host, "dev.test.example.org");
    assert_eq!(hosts[0].user, "pat");
    assert_eq!(hosts[0].port, "2200");
    assert_eq!(Path::new(&hosts[0].key), dir.join("key pat"));
    assert_eq!(hosts[1].user, "default");
    assert_eq!(hosts[1].port, "2222");
    assert_eq!(config.merge(&mut hosts, &[]), (0, 0, 1));
    hosts[0].favorite = true;
    pin(&mut hosts[1]);
    hosts[1].user = "manual".into();
    fs::write(
        &include,
        "Host dev.test skip.test\n HostName changed.test\n",
    )?;
    assert_eq!(load()?.merge(&mut hosts, &[]), (0, 1, 1));
    assert!(hosts[0].favorite);
    assert_eq!(hosts[0].host, "changed.test");
    assert_eq!(hosts[1].user, "manual");
    hosts.remove(0);
    assert_eq!(load()?.merge(&mut hosts, &["dev.test".into()]), (0, 0, 1));
    fs::write(&include, "Include config\n")?;
    assert!(load().is_err());
    fs::remove_file(include)?;
    fs::remove_file(path)?;
    fs::remove_dir(parts)?;
    fs::remove_dir(dir)?;
    fs::remove_dir(home)?;
    Ok(())
}
pub fn sync(vault: &mut vault::Vault, hosts: &mut Vec<Host>, manual: bool) -> Result<String> {
    let config = Config::local()?;
    if config.aliases.is_empty() {
        return Ok(if manual {
            format!("未找到明确的 Host · {}", config.path.display())
        } else {
            String::new()
        });
    }
    let mut staged = hosts.clone();
    let (added, updated, skipped) = config.merge(&mut staged, &vault.ignored_aliases());
    if added + updated > 0 {
        vault.set_hosts(&staged)?;
        *hosts = staged;
    }
    Ok(if manual || added + updated + skipped > 0 {
        format!("SSH config · 新增 {added} · 更新 {updated} · 跳过 {skipped}")
    } else {
        String::new()
    })
}
