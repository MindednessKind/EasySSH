# EasySSH

在 Windows Terminal 中管理 SSH 连接、传输文件和查看 Linux 服务状态。登录后按 **F4** 即可在同一条 SSH 连接上打开双栏文件管理器，按 **F10** 查看资源、进程和日志。脚本和 AI 助手可以通过 CLI 使用已保存的连接，无需在命令行传入登录密码。

**Windows x64** · [下载 Windows 版](https://github.com/MindednessKind/EasySSH/releases/latest) · [快速开始](#快速开始) · [文件管理](#文件管理) · [命令行](#命令行) · [Magpie 与 Codex](#magpie-与-codex) · [构建与测试](#构建与测试)

## 快速开始

### 选择版本

| | 标准版 EasySSH | 本地版 EasySSH Local |
|---|---|---|
| 适合 | 使用 SSH Agent、Bitwarden 或已有私钥 | 只在本机管理密码和密钥 |
| 新建 SSH 连接时默认选择 | SSH Agent | 本地保险库 |
| 数据目录 | `%APPDATA%\EasySSH` | `%LOCALAPPDATA%\EasySSH Local` |
| 获取方式 | [安装包或便携版](https://github.com/MindednessKind/EasySSH/releases/latest) | [本地便携版](https://github.com/MindednessKind/EasySSH/releases/latest) |

两个版本有独立的 Windows Terminal 入口和保险库。本地版不调用 Bitwarden 或 SSH Agent，也不会自动迁移标准版的连接。两版都支持 SSH、SFTP、FTP 和 Telnet。**FTP 和 Telnet 使用明文传输**，优先选择 SSH 和 SFTP。

### 安装并启动

1. 从 Releases 下载 `EasySSH-<版本号>-Setup-x64.exe`。默认安装目录为 `%LOCALAPPDATA%\Programs\EasySSH`。
2. 保留 Windows Terminal 集成，按需选择 Bitwarden CLI 和 Listary。也可选「保存便携版」，直接在终端运行保存的 EXE。
3. 重启 Windows Terminal，从下拉菜单选择 **EasySSH**，或运行 `wt -p EasySSH`。

已有 OpenSSH 配置的用户可以先查看连接中心。EasySSH 会自动读取 [SSH 配置中的主机别名](#导入-openssh-配置)。

### 第一次连接

> **先决定是否要写入公钥。** 新建 SSH 或 SFTP 连接时，默认的首次登录流程会在密码验证成功后生成 Ed25519 密钥，通过 SFTP 将公钥追加到远端的 `.ssh/authorized_keys`。如果只想临时登录，选择「临时密码」。服务器已有授权密钥时，直接选择已有凭据或关闭首次生成密钥的选项。

1. 按 `N` 新建连接。用 `Tab` 切换字段，左右键选择协议和认证方式。选 SSH 可进入终端，选 SFTP 可直接管理文件。
2. 输入主机、端口和用户名。主机只填域名或 IP，IPv6 不加方括号。SSH 和 SFTP 默认端口为 `22`。建议填写便于识别且不含敏感信息的名称，留空时会使用主机地址。
3. 按 `Ctrl+S` 保存，选中连接后按 `Enter`。首次连接请通过服务器控制台或管理员提供的信息核对指纹，确认一致后输入 `y` 并回车。
4. 按提示完成认证。进入 SSH 终端后，可运行 `pwd` 查看当前目录，按 `F4` 打开文件管理，按 `q` 返回终端。输入 `exit` 或按 `Ctrl+]` 断开。

自动生成密钥需要服务器允许密码或键盘交互式密码认证，支持 SFTP 和 Ed25519，并允许写入用户的授权文件。EasySSH 会保留已有公钥，不保存这次用于生成密钥的登录密码。**删除连接不会撤销服务器上的公钥授权。**

## 连接与认证

| 想做什么 | 如何设置 |
|---|---|
| 使用 SSH Agent 中的密钥 | 选择 SSH Agent，关闭首次生成密钥。可填写 `SHA256:…` 指纹限定密钥 |
| 使用本地私钥文件 | 填写私钥绝对路径。加密私钥在连接时需要口令 |
| 使用 Bitwarden 已有条目 | 选择 Bitwarden → 使用已有凭据，按 `F2` 搜索并绑定 |
| 验证后保存密码 | 在 Bitwarden 或本地保险库选择「创建新凭据 → 账号密码」 |
| 仅本次输入密码 | 选择临时密码，每次连接时手动输入 |
| 通过代理连接 | 选择 SOCKS5 或 HTTP CONNECT，可配置代理认证。代理失败时不会改用直连 |

标准版通过 SSH Agent 模式生成的私钥由 Windows DPAPI 加密，保存在数据目录的 `keys` 下。程序会尝试加入 Agent，Agent 不可用或无法添加时可用本机副本签名。设置 `EASYSSH_NO_AGENT=1` 可让这类密钥只使用本机副本。本地版直接使用本机密钥。

<details>
<summary>配置 Bitwarden 或自部署的 Vaultwarden</summary>

安装官方 Bitwarden CLI 后重新打开终端。仅安装桌面端无法搜索保险库条目。

~~~powershell
winget install --id Bitwarden.CLI -e
bw login
bw sync
~~~

在连接中心按 `F2` → `B`。默认读取 CLI 当前服务器和账号。自部署时输入受信任的 HTTPS 根地址，例如 `https://vault.example.com:8443`，不要附加 `/api` 或 `/#/`。按 `Ctrl+S` 核对并保存。主密码留空表示手动解锁，再次留空保存会移除原先保存的密码。

- **SSH Key** 由 CLI 选择条目，桌面端 SSH Agent 签名。请同步并解锁桌面端，启用 SSH Agent。EasySSH 只使用绑定指纹对应的密钥，换钥后需重新绑定。新建 Bitwarden 密钥时，程序先同步并核对指纹，再写入远端公钥，不保留本机 DPAPI 私钥副本。
- **Login** 使用条目中的密码。服务器要求的验证码须单独输入。密码被拒绝后清除缓存，不自动改用其他认证方式。删除连接会保留 Bitwarden 条目。
- **搜索** 在连接编辑页按 `F2`，用 `Enter` 或 `F5` 同步后搜索，`F3` 只搜索本地缓存。留空可查看所有适用条目。

账号或服务器与默认 CLI 不同时，EasySSH 在 `bw-profiles` 下隔离配置。Bitwarden 设置页中的 `F8` 清除 EasySSH 保存的服务器和凭据，恢复默认 CLI。此操作不会注销独立 CLI 或删除云端条目。

</details>

### 导入 OpenSSH 配置

打开连接中心或导入保险库时自动读取 `%USERPROFILE%\.ssh\config`，按 `F9` 手动同步。可通过 `EASYSSH_SSH_CONFIG` 指定路径。同步过程不连接服务器、不执行配置命令，也不读取私钥内容。

- 每个明确的 `Host` 别名生成一条连接。支持通配符、否定条件、`Include`、`HostName`、`User`、`Port` 和首个 `IdentityFile`。缺省用户名为当前 Windows 用户，端口为 `22`。
- 未指定私钥时，标准版使用 SSH Agent，本地版使用临时密码。依赖 `ProxyJump`、`ProxyCommand` 或 `HostKeyAlias` 的条目会跳过，不支持复杂的 `Match` 条件。
- 手动编辑并保存后，该连接不再随源配置更新。删除导入项会忽略该别名。删除源配置不会删除已保存的连接。

## 终端与快捷键

| 位置 | 按键 | 操作 |
|---|---|---|
| 连接中心 | `↑` / `↓`、`Enter`、`Space` | 选择、连接、收藏 |
| 连接中心 | `N`、`E`、`Delete` | 新建、编辑、确认删除 |
| 连接中心 | `Ctrl+F` 或 `/` | 按名称、协议、地址或用户名搜索，空格分隔的关键词需同时匹配。按 `Enter` 应用，`Esc` 清空所有筛选 |
| 连接中心 | `F3` | 切换全部和收藏，保留搜索词。点击行首星标或按 `Space` 可切换收藏 |
| 连接中心 | `F2`、`F4`、`F6` | 外观设置、文件管理、Linux 运维 |
| 连接中心 | `F7`、`F8`、`F9` | 导出、导入、同步 SSH 配置 |
| SSH 终端 | `F4`、`F10` | 复用当前连接打开文件管理或运维页 |
| SSH / Telnet | 滚轮、`Ctrl+]` | 查看历史、断开连接 |

窗口宽度达到 92 列时，连接中心会显示详情。双击连接，右键编辑，也可点击底部操作栏。配色跟随 Windows Terminal，图表和光标动画可在 `F2` 中调整。

SSH 输入预览默认开启。收到匹配的回显后，连续输入的 ASCII 字符和退格可以先在本地显示。回显不匹配或超过 1.2 秒未返回时，恢复远端画面。中文输入、粘贴、补全、跨行编辑和 Telnet 使用远端回显。

## 文件管理

左侧是本地目录，右侧是远程目录。窄窗口只显示活动面板。**上传文件**时，在左侧选中文件，按 `Tab` 到右侧确认目标目录，再切回左侧按 `F5`。下载时反向操作。

| 操作 | 按键 |
|---|---|
| 切换面板、回上级、进入目录 | `Tab`、`h`、`l` 或 `→` |
| 移动、跳到首尾、输入路径、刷新 | `j/k`、`gg/G`、`Ctrl+L`、`F9` |
| 标记、连续扩选、全选、反选 | `Space` 或 `Enter`、`Shift+↑/↓`、`Ctrl+A`、`Ctrl+R` |
| 查找当前目录、下一个或上一个结果 | `/` 或 `Ctrl+F`、`n/N` |
| 传至另一侧、复制后粘贴、复制路径 | `F5`、`y` 后切换面板按 `p`、`Ctrl+Alt+C` |
| 新建、改名、编辑、删除 | `a`（目录名末尾加 `/`）、`F2`、`E`、`Delete` |
| 取消传输或清除选择、帮助、返回 | `Esc`、`?`、`q` |

- **拖放上传** 将文件或目录拖入 SSH 终端或文件页，核对目标后按 `Enter`。在 tmux、嵌套 shell 或受限 SFTP 环境中，自动识别的目录可能与当前目录不同。
- **批量传输** 覆盖确认适用于整批同名文件。取消不会撤销已完成的传输，断线可能留下 `.easyssh-*.part`。交互界面默认连续 30 秒无进展即超时，可将 `EASYSSH_TRANSFER_TIMEOUT` 设为正整数秒。
- **编辑文本** 支持 1 MiB 以内的 UTF-8 文件。`Ctrl+S` 保存，发现外部修改时拒绝覆盖。保存失败可按 `F6` 另存到本地。远端替换需要目录写权限，可能改变所有者或 ACL。
- **永久删除** 删除目录前需核对递归统计并输入 `DELETE`。中途出错可能只有部分文件被删除，无法撤销。

<details>
<summary>Listary 上传、Everything 搜索和 FTP 限制</summary>

安装器可通过 WinGet 安装 Listary 和 Bitwarden CLI。要注册「EasySSH 上传」，先启动一次 Listary，再从托盘退出，回到安装器重新检测。安装完成后重启 Listary，选中文件并执行上传动作，在新终端标签页选择服务器并确认目录。

手动注册时，退出 Listary 6，在项目根目录使用 PowerShell 7 运行 `./Import-ListaryAction.ps1 -WhatIf` 预览，再去掉 `-WhatIf` 执行。可用 `-Executable` 指定程序路径，脚本会备份 `Preferences.json`。

文件页本地按 `s` 启动 Listary，`Shift+S` 优先使用 Everything CLI。远端按 `s` 通过 SSH 调用 `locate`，无索引时使用 `find` 在当前目录搜索，限同一文件系统、四层、六秒和 100 项。

仅支持普通 FTP，不支持 FTPS。列目录需要服务器支持 MLSD，编辑文件需要 SIZE。FTP 被动数据连接沿用所选代理。

</details>

## Linux 运维

在连接中心按 `F6`，或在 SSH 终端、SSH/SFTP 文件页按 `F10`。按 `1`–`6` 切换页面，`/` 过滤，`F5` 刷新，`q` 返回。运维页使用远端已有命令，无需安装常驻程序。

| 页面 | 功能 |
|---|---|
| `1` 资源 | 查看 CPU、内存、各网卡流量和 GPU，保留最近 120 秒的采样 |
| `2` 进程 | 选择进程，按 `x` 确认发送 TERM |
| `3` 端口 | 用 `ss -lntup` 查看监听端口及关联进程 |
| `4` 防火墙 | 查看 UFW、firewalld 或 nftables。只有 UFW 支持用 `a/d` 增删 TCP 放行规则 |
| `5` Web 服务 | `w` 切换 Caddy/nginx，`s/t` 启停，`b` 备份并检查，`e` 更新配置，`r` 校验后重载，`l` 查看日志 |
| `6` 日志 | 查看 journal，`u` 输入空格分隔的服务名。文件页按 `L` 可跟踪最多 12 个本地或 SSH 日志文件 |

默认使用普通权限。`Shift+S` 切换到 `sudo -n`，需要已有授权。修改防火墙前请保留独立恢复通道。Web 服务配置管理适用于 systemd 标准安装，取消重载不会撤销已写入的配置。

## 命令行

先在同一版本的交互界面完成一次登录并核实主机指纹。CLI 只使用已保存的 SSH/SFTP 连接，不会同步 OpenSSH 配置、迁移旧数据或要求输入登录密码。SSH Agent 仍可能弹出签名授权窗口。

以下示例使用标准版默认安装路径。便携版或源码构建请替换第一行。若 `cli help` 不可用，请[构建当前源码](#构建与测试)。

~~~powershell
$exe = Join-Path $env:LOCALAPPDATA 'Programs\EasySSH\EasySSH.exe'
& $exe cli help
& $exe cli list
~~~

从列表中确认目标的 `id`，再执行需要的操作。每次调用会独立登录，执行命令前无需额外运行 `check`。

~~~powershell
$target = Read-Host '输入连接 ID'
& $exe cli exec $target 'df -h'
& $exe cli ls $target '/srv'
~~~

| 命令（省略 `easyssh cli`） | 行为 |
|---|---|
| `list` | 列出 ID、名称、协议和配置状态，不连接服务器 |
| `check ID` | 验证 SSH 登录 |
| `exec ID COMMAND` | 仅限 SSH。把完整命令作为一个参数传入 |
| `ls ID [REMOTE]` | 列出远端目录，默认使用 SFTP 会话初始目录 |
| `get ID REMOTE LOCAL` | 下载单个文件到指定本地文件路径 |
| `put ID LOCAL REMOTE` | 上传单个文件到指定远端文件路径 |
| `mkdir ID REMOTE` | 新建远端目录 |
| `mv ID OLD NEW` | 移动或重命名，目标已存在时的行为由 SFTP 服务器决定 |
| `rm ID REMOTE --yes` | 删除远端文件 |
| `rmdir ID REMOTE --yes` | 删除远端空目录 |

`configured: true` 表示配置满足基本条件，实际登录仍取决于网络、主机指纹和凭据可用性。修改名称、协议、地址、端口或用户名后，请重新运行 `list` 获取 ID。上传和下载拒绝覆盖，中断时可能留下不完整的目标文件。

### 脚本中的返回值

除帮助外，CLI 返回 JSON。成功退出码为 `0`，操作失败为 `1`，参数错误为 `2`。本地错误写入标准错误流。远端命令即使返回非零状态，也会在标准输出中提供 `status` 和合并了 stdout、stderr 的 `output`。

~~~powershell
$result = & $exe cli exec $target 'uname -s'
$code = $LASTEXITCODE
if ($result) {
    $reply = $result | ConvertFrom-Json
    $reply.output
}
if ($code -ne 0) { throw "EasySSH 执行失败，退出码 $code" }
~~~

登录总超时为 90 秒，远端命令限 15 秒和 2 MiB 输出。超时后远端任务可能仍在运行，重试写操作前先核实结果。

## Magpie 与 Codex

项目自带 [easyssh 技能](.agents/skills/easyssh/SKILL.md)。在支持项目技能的 Codex 中打开此仓库，或把 `.agents/skills/easyssh` 文件夹导入 Magpie 技能库。若要在其他工作目录调用，请将构建产物复制到技能约定的路径。

~~~powershell
# 在项目根目录构建后执行
$dir = Join-Path $env:LOCALAPPDATA 'Programs\EasySSH-CLI'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
Copy-Item .\target\release\easyssh.exe $dir
# 使用本地版时再执行下一行
Copy-Item .\target\local\release\easyssh.exe (Join-Path $dir 'EasySSH-Local.exe')
~~~

可以直接描述目标和任务，例如：

- `$easyssh 查看已保存的服务器列表`
- `$easyssh 查看测试机的磁盘使用情况`
- `$easyssh 把测试机上的 /srv/report.csv 下载到当前目录`

**连接 ID 只用于选取目标。** 同一 Windows 账户下能运行 CLI 的程序也可能使用这些连接。请只向可信工具开放执行权限，不要在命令、连接名称或路径中写入秘密。CLI 会在命令输出和目录项中遮蔽匹配的账号和本次提交的密码，因此 `whoami` 可能返回 `***`。其他敏感内容、经过编码的值和传输文件的内容仍可能原样保留。

## 备份与迁移

连接、设置和代理凭据保存在版本对应目录的 `vault.local.enc` 中，使用 AES-256-GCM 加密，密钥由当前 Windows 账户的 DPAPI 保护。换机前请使用加密导出，并确认有备用登录方式。

1. 在连接中心按 `F7`，或执行 `EasySSH.exe export`。首次设置导出密码时至少输入 12 个字符。导出使用 Argon2id 和 AES-256-GCM。
2. 保管好导出文件和密码。本地版备份包含已保存的登录密码。备份不包含本机生成的私钥、外部私钥文件、Bitwarden 主密码或会话。主机指纹另存于 `known_hosts`。
3. 在目标机器按 `F8`，或执行 `EasySSH.exe import`。**导入会替换当前连接和凭据**，请先备份目标机器上的数据。

从 2.2 升级时，按 `F8` 后在路径处直接回车，输入旧版主密码并确认。原 `vault.enc` 会保留。更早的明文配置迁移后会留下只读的 `*.pre-vault.json`，请按敏感文件保管。

标准版单独将 Bitwarden 设置保存在 `bitwarden.local.enc` 中。若不希望保存主密码，请使用手动解锁。CLI 读取密码条目时需要可用的解锁配置，未设置独立凭据时也可使用已有的 `BW_SESSION`。

## 常见问题

**连接超时，Bitwarden 没有弹出授权窗口？**

在 PowerShell 中临时开启阶段诊断。诊断信息以 JSON 写入标准错误流。

~~~powershell
$env:EASYSSH_CLI_PROGRESS = '1'
try {
    & $exe cli check $target
} finally {
    Remove-Item Env:EASYSSH_CLI_PROGRESS
}
~~~

若停在「协商 SSH · 核对主机指纹」，连接还没有进入身份验证。先检查服务器 SSH 服务、端口和代理。若已进入 Agent 授权阶段，请检查桌面端是否已同步、解锁并启用 SSH Agent。`EasySSH.exe doctor` 可检查 Agent 管道、Bitwarden CLI 和 SSH 配置路径，但不能识别由哪个程序提供 Agent。

**主机指纹发生变化？**

停止连接，通过独立渠道核对新指纹。只有确认服务器确实更换密钥后，才更新相应数据目录中 `known_hosts` 的对应记录。CLI 不会自动接受未知指纹。

**CLI 提示 `vault_missing` 或 `interactive_setup_required`？**

确认打开的是同一版本、同一 Windows 账户下的 EasySSH。先在交互界面保存连接并完成首次登录。临时密码、需要现场输入口令的私钥和额外验证码不适合非交互调用。

**移动程序后，Windows Terminal 入口失效？**

在新目录运行 `.\EasySSH.exe install` 并重启终端。`uninstall` 子命令只移除终端入口。安装版可重新运行安装器更新，或从 Windows「设置 → 应用」卸载。卸载会保留连接、保险库、备份和已安装的第三方工具。

## 构建与测试

在 Windows x64 上安装 Rust 和配套 C/C++ 构建工具，在仓库根目录使用 PowerShell 运行以下命令。

~~~powershell
# 标准版
cargo build --locked --release
.\target\release\easyssh.exe version

# 本地版使用独立输出目录
cargo build --locked --release --features local-only --target-dir target/local
.\target\local\release\easyssh.exe version

# 注册本地版终端入口前，先把程序放到长期保留的位置
Copy-Item .\target\local\release\easyssh.exe .\EasySSH-Local.exe
.\EasySSH-Local.exe install
~~~

### 自动化测试

~~~powershell
cargo fmt --check
cargo test --locked
cargo test --locked --features local-only

# 冒烟测试会启动本机回环服务，使用临时数据目录
uv run --with pyftpdlib --with asyncssh --with pywinpty python -X utf8 smoke.py
Copy-Item .\target\local\release\easyssh.exe .\target\release\EasySSH-Local.exe
uv run --with pyftpdlib --with asyncssh --with pywinpty python -X utf8 smoke.py --local
~~~

### 生成标准版安装包

运行 `pwsh -NoProfile -File installer/build.ps1`。脚本使用系统 .NET Framework 4.x 的 64 位 C# 编译器，运行隔离测试并将安装包写入 `target\installer`。


### 持续集成与发布

分支推送和拉取请求会运行 [CI](https://github.com/MindednessKind/EasySSH/actions/workflows/ci.yml)，检查 Go 和两种 Rust 构建、安装器以及回环冒烟测试。可在运行页面下载 `windows-x64` 产物，保留 14 天。

1. 更新 `Cargo.toml` 和 `Cargo.lock` 中的版本号，编写对应的 `releases/vX.Y.Z.md`，将改动推送到 `main`。
2. 确认该提交的 push CI 成功，再执行 `git tag vX.Y.Z <提交SHA>` 和 `git push origin vX.Y.Z`。将示例版本替换成实际版本。
3. [Release](https://github.com/MindednessKind/EasySSH/actions/workflows/release.yml) 会取回同一提交的 CI 产物，核对文件名、版本和 SHA-256，上传安装包、两个便携版和校验清单，全部上传后公开发布。普通分支推送不会发布版本。
