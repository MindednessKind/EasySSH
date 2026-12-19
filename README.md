# EasySSH 2.5.2 · Rust · Windows x64

## CLI 和 Codex Skill

在项目目录运行 `cargo build --locked --release` 构建标准版。首次使用请先打开同一版本的 EasySSH，保存连接、核实主机指纹，并完成一次登录。请给连接起不含敏感信息的名称。项目技能位于 [easyssh](.agents/skills/easyssh/SKILL.md)，重新打开项目后可用 `$easyssh 列出测试机 /srv 下的文件` 等指令。

~~~powershell
$exe = (Resolve-Path .\target\release\easyssh.exe).Path
& $exe cli list
$target = '替换为上一步返回的连接 ID'
& $exe cli check $target
& $exe cli exec $target 'df -h'
& $exe cli ls $target /srv
& $exe cli put $target '.\build.zip' /srv/build.zip
& $exe cli get $target /srv/report.csv '.\report.csv'
~~~

- `cli help` 列出完整语法。标准版使用原有 Bitwarden、SSH Agent、已绑定的密钥或无需口令的私钥。本地版使用下节构建的 EasySSH-Local.exe，支持已保存的本地密码或密钥。CLI 不接受登录账号、密码或私钥参数。需要临时密码、首次配置、未知或变更的指纹、额外交互验证时停止。Bitwarden 登录条目须能通过现有会话或本机已保存的解锁配置读取。
- `list` 只列 SSH/SFTP 条目。ID 根据连接名称、协议、地址、端口和用户生成，修改后需重新查询。configured 仅表示配置符合非交互使用条件，使用 check 验证实际登录。连接失败时回到界面检查指纹、认证和网络。cli 不迁移旧数据或同步 OpenSSH 配置。
- 排查连接超时时可在 PowerShell 设置 `$env:EASYSSH_CLI_PROGRESS = '1'`，再次运行命令时 stderr 会输出各登录阶段的 JSON，不包含目标或凭据。若停在 SSH 协商阶段，尚未进入身份验证。用 `Remove-Item Env:EASYSSH_CLI_PROGRESS` 关闭。
- 成功返回 JSON，退出码为 0。参数错误为 2，操作失败为 1。exec 仅用于 SSH，返回远端 status 和合并的标准输出、错误输出 output，远端非零状态也会使 CLI 返回 1。命令限 15 秒和 2 MiB 输出，超时后请先检查远端是否仍在执行。
- 文件操作通过 SFTP 完成。get 和 put 只传单文件，拒绝覆盖，传输中断可能留下不完整文件。mv 采用服务器的重命名语义。rm 和 rmdir 必须附带 --yes，后者只删除空目录。
- 同一 Windows 用户下能运行 CLI 的程序可使用已授权连接。ID 不是访问令牌。命令和路径可能进入系统历史，请勿传入秘密。CLI 对命令输出和目录项中与已知账号、此次提交的密码完全匹配的文本做替换。无法过滤变形、编码或其他敏感数据，传输的文件保持原样。不要执行会输出敏感信息的命令。

### 在 Magpie 中使用

将已构建的标准版和可选的本地版分别复制到 `%LOCALAPPDATA%\Programs\EasySSH-CLI\easyssh.exe` 和 `%LOCALAPPDATA%\Programs\EasySSH-CLI\EasySSH-Local.exe`。将 `.agents/skills/easyssh` 文件夹导入 Magpie 的技能库，即可从其他工作目录调用。升级时同步更新 CLI 和技能副本。技能不包含连接或凭据。

## EasySSH Local 本地版

本地版使用独立的 Windows Terminal 配置和 `%LOCALAPPDATA%\EasySSH Local` 数据目录，不调用 Bitwarden 或 SSH Agent，也不会自动迁移标准版的连接。以下安装向导说明适用于标准版。

- 新建 SSH 或 SFTP 连接时，填写主机和用户名，默认首次登录时输入密码，验证成功后生成密钥并通过 SFTP 将公钥追加到服务器的 `authorized_keys`。私钥使用 Windows DPAPI 加密保存在本机。后续连接直接用本机密钥签名。
- 选择「本地保险库 → 创建新凭据 → 账号密码」后，首次验证成功才保存密码。FTP 默认使用账号密码。只想临时输入密码时，可切换认证方式。
- 按 F2 可复用已有连接的凭据。复用密钥时，目标账号须已授权对应公钥。删除最后一个引用某密码的连接后，该密码也从当前保险库移除。
- F7 手动导出的加密备份包含保存的登录密码，不包含本机 DPAPI 私钥。请妥善保管备份和导出密码。

在项目根目录用 PowerShell 单独构建本地版。注册前把程序放到长期保留的位置，执行 `install` 后重启 Windows Terminal 即可选择「EasySSH Local」。

```powershell
cargo build --locked --release --features local-only --target-dir target/local
Copy-Item target/local/release/easyssh.exe .\EasySSH-Local.exe
.\EasySSH-Local.exe install
```

## 安装

在 [GitHub Releases](https://github.com/MindednessKind/EasySSH/releases/latest) 下载 `EasySSH-<版本号>-Setup-x64.exe`。安装包内含主程序，使用 Windows 自带的 .NET Framework 4.x。默认安装到当前用户的 `%LOCALAPPDATA%\Programs\EasySSH`，首次安装可点「浏览」选择位置。也可以点「保存便携版」选择单文件保存位置，不注册入口，也不下载可选工具。

未检测到 Bitwarden CLI 或 Listary 时，可分别勾选「下载安装 Bitwarden CLI」和「下载安装 Listary」。默认均不勾选。点击安装并确认后，向导通过 [WinGet](https://learn.microsoft.com/zh-cn/windows/package-manager/winget/install) 的 winget 源依次安装 `Bitwarden.CLI` 和 `Bopsoft.Listary` 中选中的工具，完成后重新检测。已检测到的工具不会重复安装或升级。安装可能需要管理员确认，第三方工具使用各自的默认安装位置。

缺少 WinGet 时可从 Microsoft Store 安装或更新「应用安装程序」。下载失败时可重试、跳过该工具或返回向导。取消或卸载 EasySSH 不会移除已装好的第三方工具。

- **Windows Terminal** 默认添加 EasySSH 配置文件。重启终端后从下拉菜单打开，也可运行 `wt -p EasySSH`。
- **Listary** 检测到 Listary、默认用户配置和 wt.exe 后默认添加「EasySSH 上传」。首次使用请先启动一次 Listary，从托盘退出后点「重新检测」。安装完成后重新打开 Listary。修改前会在 Preferences.json 旁保留备份，同一动作只注册一次。
- **Bitwarden CLI** 显示 PATH 中的 bw.exe 位置。未找到时仍可安装 EasySSH。安装器不会读取保险库。

再次运行安装包可更新原目录和集成选项。要更换安装位置，请先从 Windows「设置 → 应用」卸载 EasySSH。卸载会移除安装器注册且仍指向此目录的入口，保留连接、保险库和备份。已有手动注册的同名 EasySSH 入口在勾选对应集成后会指向新位置，卸载时不会自动恢复旧入口。

## SSH 输入预览

在以 $、#、% 或 ❯ 结尾的常见命令提示符下，收到本行首个匹配的回显后，连续输入的可打印 ASCII 字符和退格会在本地先显示。按键仍发往服务器，预览不写入终端历史。远端输出不匹配或等待回显超过 1.2 秒时，立即恢复服务器画面。

粘贴、中文输入、补全、跨行编辑、备用屏幕和 Telnet 沿用远端回显。预览默认开启，独立于 F2 光标动画。终端每 8 毫秒检查一次输入。首次输入的单个英文字母会等待约 16 毫秒以识别拖入路径。连续打字时，间隔小于 200 毫秒且无排队事件的单个字母可直接发送。`Ctrl+←/→` 和 `Ctrl+Backspace` 分别发送按词移动和向前删词的按键序列，实际行为由远端程序决定。

## 自动读取 OpenSSH 配置

打开连接中心或导入保险库后自动读取 `%USERPROFILE%\.ssh\config`，按 `F9` 可重新同步。自定义路径可设置环境变量 `EASYSSH_SSH_CONFIG`，运行 `EasySSH.exe doctor` 查看实际路径。源文件只读，不主动连接服务器，不读取私钥内容。

每个明确的 `Host` 别名生成一个 SSH 连接。支持多个别名、通配符与否定条件、`Include`、`HostName`、`User`、`Port` 和首个 `IdentityFile`。未指定用户名或端口时使用当前 Windows 用户和 22 端口；默认走 SSH Agent。依赖 `ProxyJump`、`ProxyCommand` 或 `HostKeyAlias` 的条目跳过；不执行配置里的命令，不支持复杂 `Match` 条件。

同名手动连接或同一 SSH 目标不会重复创建。自动导入的连接随同名配置更新，手动编辑保存后停止覆盖。删除导入项后不再自动添加该别名。移除源配置不会删除 EasySSH 中已保存的连接。

连接中心按 `F2` 打开外观设置。上下键选项、左右键或空格切换，`Enter` 保存，`Esc` 取消。默认资源柱状图、光标滑动与闪烁关闭。沿用原打字淡入开关。开启后，输入框、编辑器及 SSH/Telnet 光标按 easeOutCubic 滑动 90 ms，输入期间光标常亮，静止 1.5 秒后每 1.2 秒闪烁一次（显示、隐藏各 600 ms）。关闭动画时，SSH 和 Telnet 输入期间也保持光标常亮，停止输入 1.5 秒后恢复系统光标。连续输入从动画当前位置接续，SSH 预览时光标跟随本地输入，其他情况跟随远程光标。空白区域使用分块字符细化横向移动，文字区域按终端单元格显示。

新版用 Ratatui 和 Crossterm 绘制界面。窗口达到 92 列时显示连接详情。SSH 和 Telnet 的远程画面与顶部状态栏独立，`clear` 只清除远程内容。鼠标滚轮查看历史，`Ctrl+]` 断开，SSH 中按 `F4` 进入文件管理。

**从 2.2 升级：** 启动不再询问主密码。按 `F8`，路径直接按 Enter，输入原主密码并确认导入。旧版 `vault.enc` 保持不变。导入是替换而非合并，建议先导入再新建连接。旧版明文配置仍在首次启动时迁移并留下只读的 `*.pre-vault.json` 备份，请妥善保管。指纹继续保存在独立的 `known_hosts` 中。

在 Windows Terminal 内运行 `D:\Projects\EasySSH\EasySSH.exe`。在程序目录执行 `./EasySSH.exe install` 后重启 WT，从下拉菜单选择 EasySSH 或执行 `wt -p EasySSH`。移动 EXE 后重新注册。`uninstall` 仅移除菜单入口，`doctor` 检查环境，`version` 查看版本。

在 WT 设置 → EasySSH → 外观中选择配色方案，或沿用默认配置。程序使用终端 ANSI 色和反色高亮，无需特殊字体。

## 连接

鼠标单击选择连接，双击连接，右键编辑，滚轮移动选择。可直接左键点击底部操作文字。文件页双击目录进入，双击普通文件向另一面板传输，右键切换多选。覆盖和删除需要单独确认。

Telnet 默认端口 23，在远程提示符输入登录信息，Ctrl+] 断开。Telnet 传输明文，不提供文件管理。

每个连接可以在「代理」选择直连、SOCKS5 或 HTTP CONNECT。代理认证可选账密，秘密存入加密保险库。代理失败不会切换为直连，FTP 的被动数据连接也使用所选代理。

按 N 新建，Tab 切换字段，左右键选择协议与认证方式，Ctrl+S 保存。主机只填域名或 IP，IPv6 不加方括号。端口随协议重置。SFTP、FTP 的目录留空时使用当前用户主目录和服务器登录目录。

方向键选择，Enter 连接，Space 收藏，Home / End 跳到首尾，PageUp / PageDown 翻页。`Ctrl+N` 新建，`Ctrl+E` 编辑，`Delete` 打开删除确认。原有 N、E、D、? 和 Q 快捷键保留。

按 `Ctrl+F` 或 `/` 搜索名称、协议、地址或用户名。搜索中可用上下键选择结果，Enter 或 Tab 应用筛选，Esc 清空。

连接设置、搜索和文件对话框的单行输入支持鼠标定位、左右移动、Home / End、Shift 扩选、Ctrl+A 全选、Ctrl+U 清空。Ctrl 加左右键按词跳转，Ctrl 加 Backspace 或 Delete 按词删除。选中后输入或粘贴会替换选区。SSH 内输入 `exit` 返回。首次连接通过独立渠道核对主机指纹，变化时会阻止连接。确认服务器确已更换密钥后再手动更新 `%APPDATA%\EasySSH\known_hosts`。

## 首次登录与自动配置密钥

按 `N` 新建 SSH 或 SFTP 连接，填写主机和用户名，端口默认 22，名称留空时使用主机地址。选择 SSH Agent 后，「首次登录」默认设为密码登录并生成密钥。Bitwarden 在「凭据来源」中选择「使用已有凭据」或「创建新凭据」，左右键或空格切换。已有连接和 OpenSSH 自动导入的连接保留原认证方式。

连接窗口显示目标、阶段和耗时。第一次连接请核对主机指纹，确认后输入 `y` 并按 Enter。在密码框输入服务器密码，按 Esc 可取消。使用自动生成密钥时，EasySSH 不保存这次登录密码。密码验证成功后，为此连接生成独立的 Ed25519 密钥，通过 SFTP 追加公钥到登录目录下的 `.ssh/authorized_keys`，保留原有内容。下次连接只使用对应指纹的密钥。服务器要求的额外验证仍然适用。

- **SSH Agent** 将私钥用当前 Windows 用户的 DPAPI 加密保存在 `%APPDATA%\EasySSH\keys`，并尝试加入 SSH Agent。Agent 不可用或不支持添加密钥时，使用本机加密副本签名。设置环境变量 `EASYSSH_NO_AGENT=1` 可让自动生成的本机密钥只使用 DPAPI 副本。连接导出不包含这些私钥，换机前请保留其他可用的登录方式。
- **Bitwarden · 创建新凭据 → SSH 密钥** 是 SSH 和 SFTP 的默认选项，需要已登录的官方 CLI。解锁后创建 SSH Key 条目，同步并核对指纹后才向服务器写入公钥。本机不保存该私钥的 DPAPI 副本。下次连接需要 Bitwarden 桌面端已同步并启用 SSH Agent。若提示 Agent 找不到密钥，请同步并解锁桌面端。
- **Bitwarden · 创建新凭据 → 账号密码** 适用于 SSH、SFTP 和 FTP。首次登录验证成功后，自动将用户名、登录密码及连接地址保存到 Bitwarden 的 Login 条目并同步，验证码不会保存。若已创建条目但同步失败，下次连接先重试同步并核对账号和编号。FTP 只支持账号密码。删除连接不会删除 Bitwarden 中的条目。
- **密钥配置条件** 首次配置需要密码或键盘交互式密码认证、SFTP 子系统、可写的用户主目录，并且 SSH 服务需支持 Ed25519 和标准授权文件。仅允许公钥登录的服务器请使用已有凭据。已保存密钥引用后，若同步或写入中断，重连会要求再次验证密码并复用该密钥。删除连接不会自动撤销服务器授权或删除密钥。

## 认证

Bitwarden 选择「使用已有凭据」后，在「认证条目」按 Enter，或直接按 `F2` 打开搜索。输入名称后按 `Enter` 或 `F5` 自动联网同步并搜索，按 `F3` 仅搜索本地缓存。留空显示所有可用类型，密钥排在前面。等待时显示当前步骤和耗时，按 `Esc` 可取消，每条非交互式 CLI 命令最多等待 30 秒。交互式登录按官方 CLI 提示操作，不受此限制。SSH 拒绝密码后仍需强制同步。已有密码绑定不会自动改成密钥。连接中心按 `E` → `F2` 重选，`Ctrl+S` 后确认保存。

- `[SSH Key]`（类型 5）：用于仅支持 `publickey` 的服务器。保留连接中的 SSH 用户名，绑定所选公钥的 SHA256 指纹。请在 Bitwarden 桌面端登录对应保险库、解锁、启用 SSH Agent 并授权签名。CLI 负责选择，Windows SSH Agent 负责签名；同一管道可能由 Windows OpenSSH 提供。仅使用指纹匹配的密钥，不会尝试其他密钥或回退密码。EasySSH 不保存私钥。换钥后请重新绑定。
- `[Login]`（类型 1）：使用登录密码，不会回退到 Agent。用户名不同时会提示选择。仅支持交互式登录时，自动填写识别出的隐藏密码提示；验证码需单独输入。SSH 拒绝密码后清除缓存，不自动重试。FTP 只显示此类型。

连接中心按 `F2` → `B` 设置 Bitwarden。程序依次查找进程、系统、用户 PATH 下的 `bw.exe`，`doctor` 显示实际路径。默认读取 `bw status` 中的服务器和账号。旧版已保存的凭据首次使用时需重新确认地址和密码。

自部署 Bitwarden 或兼容的 Vaultwarden：在「服务器」按 `Ctrl+U` 清空并输入 HTTPS 服务器根地址，如 `https://vault.example.com:8443`，不要填 `/api` 或网页的 `/#/` 地址。证书必须受 CLI 信任。Tab 切换账号和主密码，`Ctrl+S` 核对服务器和程序路径后保存。主密码留空则使用手动解锁，再次保存时留空会移除原保存的密码。

若当前 CLI 登录的服务器和邮箱匹配，直接复用；否则在 `%APPDATA%\EasySSH\bw-profiles` 按服务器和邮箱分隔 CLI 数据，通过官方 CLI 登录，按提示完成双因素认证。切换不会注销默认 CLI 账号，验证失败不覆盖原设置。`F8` 清除 EasySSH 保存的服务器及凭据并恢复默认 CLI，不会注销独立 CLI 或删除服务器上的条目。

账号与主密码由 Windows DPAPI 加密，独立存放在 `%APPDATA%\EasySSH\bitwarden.local.enc`，不随连接导入导出。同一 Windows 账户下的其他程序也可以解密；不希望保存主密码时，保留手动解锁或使用 `BW_SESSION`。保存凭据不会跳过 CLI 登录和双因素认证。

- SSH Agent：在 Bitwarden 桌面版设置中启用 SSH Agent，解锁保险库并授权签名。Windows OpenSSH Agent 共用同一管道，`doctor` 只能检测管道，不能识别提供者。可填 `SHA256:...` 指纹限定密钥。
- 本地私钥：填写绝对路径，加密密钥在连接时要求输入口令。
- 临时密码：连接时输入，不回显。FTP 会明文传输凭据和文件，优先选择 SFTP。
- Bitwarden 密码：安装官方 CLI（`winget install --id Bitwarden.CLI -e`），重开终端执行 `bw login`，必要时 `bw sync`。只有桌面端、PATH 中没有 `bw.exe` 时，密码条目选择不可用。切换到 Bitwarden 后按 `F2` 搜索，留空列出全部登录条目，上下键和 Enter 或鼠标选择，F2 重选。没有 `BW_SESSION` 时仍需解锁 CLI。选定条目认证失败不会回退 Agent，条目密码只在进程内缓存。

连接、设置和代理密码以 AES-256-GCM 存放在 `%APPDATA%\EasySSH\vault.local.enc`，密钥由当前 Windows 账户的 DPAPI 保护。同一账户下程序可解锁，离开电脑请锁屏。换机前请加密导出，不要仅复制本地文件。`F7` 导出、`F8` 导入，或执行 `EasySSH.exe export` / `EasySSH.exe import`。首次导出设置至少 12 字符密码；若先导入，则沿用首次导入密码。导出使用 Argon2id（64 MiB、3 轮）及 AES-256-GCM，不包含本地密钥、私钥文件、Bitwarden 密码或会话。EasySSH 密码仅在导入导出时要求，不替代服务器、私钥或 Bitwarden 认证。

## Listary 与搜索

退出 Listary 6，在项目目录用 PowerShell 7 运行 `./Import-ListaryAction.ps1 -WhatIf` 预演，再运行 `./Import-ListaryAction.ps1`。脚本从 `Listary-EasySSH-Upload.action.json` 添加动作并备份 Preferences.json，可用 `-Executable` 指定程序路径。重启 Listary，选中文件使用「EasySSH 上传」动作，选择服务器按 Enter，确认目标目录后才上传。该动作新开 WT 标签，不使用 HTTP API。

本地 `s` 优先启动 Listary，可双击 Ctrl 搜索并使用上传动作，或将路径粘贴回 EasySSH 定位。`Shift+S` 优先使用 Everything CLI `es.exe`，仅有 Everything.exe 时打开其搜索窗口。远端 `s` 使用 SSH 执行 `locate`；无索引时用 `find` 搜当前目录，限同一文件系统、四层、六秒、100 项。

## Linux 运维

连接中心 `F6`、SSH 终端或 SSH/SFTP 文件页 `F10`。点击顶部页签或按 `1`–`6` 切换；`j/k`、滚轮、右侧拖动导轨移动，进程与端口表头固定，左右键横向查看，`/` 过滤，`F5` 刷新，`q` 返回。默认普通权限，`Shift+S` 切换非交互 `sudo -n`，不会保存 sudo 密码。需要已有授权，拒绝时显示错误。远端不安装常驻程序。

- `1` CPU、内存、逐网卡收发及 GPU，每秒采样，保留 120 秒。柱状图与折线图可在连接中心 F2 切换；百分比纵轴为 0–100%，网卡按各自窗口峰值缩放。滚轮或 j/k 查看更多指标。GPU 依次检测 nvidia-smi、rocm-smi、intel_gpu_top。首个差分值需两次采样。网络或命令慢时采样可能延迟。
- `2` 选中进程按 `x` 确认发送 TERM；`3` 查看 `ss -lntup` 端口和进程。`4` 查看 UFW、firewalld 或 nftables。仅 UFW 支持 `a/d` 增删 `allow 443` 形式的 TCP 规则，逐项确认。操作前保留独立恢复通道。
- `5` 用 `w` 切换 Caddy/nginx，`s/t` 启停，`b` 备份并检查，`r` 检查后确认重载，`l` 看日志。`e` 从本地 UTF-8 文件更新标准路径 `/etc/caddy/Caddyfile` 或 `/etc/nginx/nginx.conf`，先备份再校验，写入后再次校验，失败尝试恢复。取消重载不撤销已写入的有效配置。仅适用于 systemd 标准安装。
- `6` 查看 journal，`u` 输入空格分隔的服务名。文件页 `.log` 用 `l` 或双击打开，`L` 打开选中的本地或 SSH 文件（最多 12 个）。`Space` 暂停或恢复，`/` 过滤。每秒重新读取各文件最后 64 KiB 中的 250 行，按来源标注，能跟随轮转，不保证完整记录突发日志。

## 文件管理

在列表中选中 SSH、SFTP 或 FTP 后按 F4 打开文件管理。SSH 会话内按 F4 可复用现有连接打开 SFTP，`q` 返回会话。首次正常退出会话时只补录空目录，使用本地工作目录及服务器登录目录。SSH 服务器禁用 SFTP 时不补录远端路径。

`Enter`、`Shift+左键`、右键切换标记；`Shift+↑/↓` 从光标开始连续扩选，反向移动收缩选区并保留原先已标记的项目。`l` 或 `→` 进入目录、打开日志。`Ctrl+Alt+C` 复制所选路径，`Ctrl+Shift+C` 留给 WT。`F5` 将选中项传至另一侧当前目录，同名时确认覆盖。远端替换时先将原文件改名为备份，替换失败时尝试恢复。传输读写时按 `Esc` 取消，默认连续 30 秒无进展即超时，可将环境变量 `EASYSSH_TRANSFER_TIMEOUT` 设为正整数秒。批量传输中断时显示已完成文件数和队列剩余项数（未展开的目录按一项计），连接仍可用时按 `y` 重试当前项。若 WT 拦截 Shift 鼠标事件，请使用右键或 Space。

`E` 编辑光标所在的本地、SFTP 或 FTP 文件，仅支持 1 MiB 以内的 UTF-8 文本。方向键或鼠标定位，`Ctrl+S` 保存并返回，`Esc` 退出，未保存时确认丢弃。保存前重新核对原文，发现外部改动拒绝覆盖。保存失败时保留编辑内容和光标，可按 `Ctrl+S` 重试或按 `F6` 另存到本地新文件。远端通过临时文件和重命名替换，需要目录写入权限；替换可能改变所有者、ACL 等元数据，重要文件先备份。FTP 需支持 SIZE。

从资源管理器拖入文件或目录后，先核对来源和目标，再按 Enter 上传，Esc 取消，不自动覆盖。SSH 依次尝试 OSC 7 目录报告、Linux 同会话终端进程的工作目录和常见提示符。tmux、嵌套 shell、权限限制或 SFTP 路径隔离可能导致识别偏差。无法识别时提示核对连接默认目录或登录目录。文件页使用远程面板当前目录。粘贴带盘符的绝对路径也可触发；含空格时请用双引号包裹。

左本地右远程，窄屏只显示活动面板。文件页使用 Yazi 风格按键。`h` 回上层，`j/k` 下移或上移，`l` 进入目录，`gg/G` 首项或末项，`Ctrl+U/D` 半页移动。`/` 查找当前目录，`n/N` 下一个或上一个。`Ctrl+L` 输入路径，`F9` 刷新。

文件页支持 `Ctrl+F` 查找、`F2` 改名、`Delete` 打开删除确认。`Ctrl+C` 在文件页复制选中项，切换面板后用 `Ctrl+V` 传输，按 `Q` 退出。若 Windows Terminal 拦截组合键，可用下列单键操作。

`Space` 多选，`v` 范围选择，`Ctrl+A` 全选，`Ctrl+R` 反选。`y` 复制后用 `Tab` 切换到另一侧，进入目标目录按 `p` 传输。`Y` 取消复制。`a` 新建文件，名称末尾加 `/` 建目录，`r` 重命名，`d` 永久删除。含目录时先确认所选项，再核对递归统计并输入 `DELETE` 后按 Enter。检测到链接、受限名称或目录清单变化时中止。删除开始后发生错误可能部分完成，不可撤销。`Esc` 清除选择，`q` 返回，`?` 查看帮助。

目录按层复制。覆盖确认适用于整批同名文件；不跟随链接，不支持 Windows 不兼容名称。文件先写临时文件再改名，服务器不允许替换时会提示失败。取消会在下一次读写之间生效，不撤销已完成的文件；断网时可能残留 `.easyssh-*.part`。仅支持普通 FTP，不支持 FTPS。

## 构建

生成安装包并运行隔离测试请在项目根目录执行 `pwsh -NoProfile -File installer/build.ps1`。脚本使用系统 .NET Framework 64 位 C# 编译器，输出到 `target\installer`。

Windows x64，安装 Rust 和对应的 C 编译工具链。在项目目录运行 `cargo build --locked --release`，生成 `target\release\easyssh.exe`。退出旧实例后将构建产物复制为项目根目录的 `EasySSH.exe`，即可沿用 WT 入口。

`cargo clippy --locked --release -- -D warnings` 检查 Rust 代码。构建完成后，用 `uv run --with pyftpdlib --with asyncssh --with pywinpty python -X utf8 smoke.py` 在临时目录中测试四种协议。测试仅监听本机回环地址。FTP 文件列表依赖服务器支持 MLSD。
