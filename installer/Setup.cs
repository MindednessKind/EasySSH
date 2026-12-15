using System;
using System.Diagnostics;
using System.IO;
using System.Drawing;
using System.Reflection;
using System.Windows.Forms;
using Microsoft.Win32;
using System.Threading.Tasks;

sealed class Setup : Form {
    const string Key = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\EasySSH";
    static readonly string Local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
    static readonly string Preferences = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
        @"Listary\UserProfile\Settings\Preferences.json");
    static readonly string Fragment = Path.Combine(Local, @"Microsoft\Windows Terminal\Fragments\EasySSH\easyssh.json");
    static readonly string Version = Assembly.GetExecutingAssembly().GetName().Version.ToString(3);
    static readonly string Installed = ReadSetting("InstallLocation", null) as string;
    static object ReadSetting(string name, object fallback) {
        return Registry.GetValue(@"HKEY_CURRENT_USER\" + Key, name, fallback) ?? fallback;
    }
    static byte[] Resource(string name) {
        using (var input = Assembly.GetExecutingAssembly().GetManifestResourceStream(name))
        using (var buffer = new MemoryStream()) {
            input.CopyTo(buffer);
            return buffer.ToArray();
        }
    }
    public static string ResourceText(string name) {
        return System.Text.Encoding.UTF8.GetString(Resource(name)).TrimStart('\uFEFF');
    }
    public static string Find(string name) {
        foreach (var scope in new[] { EnvironmentVariableTarget.Process, EnvironmentVariableTarget.User, EnvironmentVariableTarget.Machine }) {
            foreach (string part in (Environment.GetEnvironmentVariable("PATH", scope) ?? "").Split(';')) {
                string dir = Environment.ExpandEnvironmentVariables(part.Trim().Trim('"'));
                if (dir.Length < 3 || dir[1] != ':' || dir[2] != '\\') continue;
                string file = Path.Combine(dir, name);
                if (File.Exists(file)) return file;
            }
        }
        return null;
    }
    public static bool HasListary() {
        foreach (var place in new[] { Environment.SpecialFolder.ProgramFiles, Environment.SpecialFolder.ProgramFilesX86,
                Environment.SpecialFolder.LocalApplicationData }) {
            string dir = Environment.GetFolderPath(place);
            if (File.Exists(Path.Combine(dir, @"Listary\Listary.exe")) ||
                File.Exists(Path.Combine(dir, @"Programs\Listary\Listary.exe"))) return true;
        }
        if (Running("Listary") || Find("Listary.exe") != null ||
            Registry.GetValue(@"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\App Paths\Listary.exe", "", null) != null ||
            Registry.GetValue(@"HKEY_LOCAL_MACHINE\Software\Microsoft\Windows\CurrentVersion\App Paths\Listary.exe", "", null) != null) return true;
        foreach (var hive in new[] { Registry.CurrentUser, Registry.LocalMachine })
            foreach (var prefix in new[] { @"Software\", @"Software\WOW6432Node\" })
                using (var programs = hive.OpenSubKey(prefix + @"Microsoft\Windows\CurrentVersion\Uninstall")) {
                    if (programs == null) continue;
                    foreach (var name in programs.GetSubKeyNames()) {
                        if (!name.StartsWith("Listary", StringComparison.OrdinalIgnoreCase)) continue;
                        using (var record = programs.OpenSubKey(name)) {
                            if (record != null && record.GetValue("DisplayName") != null) return true;
                        }
                    }
                }
        return false;
    }
    static bool Running(string name) {
        using (var current = Process.GetCurrentProcess())
            foreach (var process in Process.GetProcessesByName(name)) {
                using (process) {
                    try { if (process.SessionId == current.SessionId) return true; }
                    catch (InvalidOperationException) {}
                }
            }
        return false;
    }
    static bool Ready(bool listary) {
        while (listary && Running("Listary")) {
            if (MessageBox.Show("请从系统托盘退出 Listary，再点「重试」。\n这样可避免 Listary 覆盖上传动作的更改。",
                "EasySSH", MessageBoxButtons.RetryCancel, MessageBoxIcon.Information) != DialogResult.Retry) return false;
        }
        return true;
    }
    static void Error(Exception ex) {
        MessageBox.Show(ex.Message, "EasySSH · 操作未完成", MessageBoxButtons.OK, MessageBoxIcon.Error);
    }
    [STAThread]
    static void Main(string[] args) {
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        try {
#if UNINSTALL
            if (Installed == null) throw new IOException("未找到当前用户的 EasySSH 安装记录。");
            if (args.Length == 0) {
                if (MessageBox.Show("卸载 EasySSH 并移除安装器注册的入口？\n连接、保险库和配置备份将保留。", "EasySSH",
                    MessageBoxButtons.OKCancel, MessageBoxIcon.Question) != DialogResult.OK) return;
                string copy = Path.Combine(Path.GetTempPath(), "EasySSH-" + Guid.NewGuid().ToString("N") + ".exe");
                File.Copy(Application.ExecutablePath, copy);
                Process.Start(copy, "/remove " + Process.GetCurrentProcess().Id);
                return;
            }
            if (args.Length != 2 || args[0] != "/remove") return;
            try { using (var parent = Process.GetProcessById(int.Parse(args[1]))) parent.WaitForExit(5000); }
            catch (ArgumentException) {}
            if (!Ready((int)ReadSetting("Listary", 0) == 1)) return;
            new Integration(Installed, Fragment, Preferences, Key).Apply(true, false, false, null, null, Version);
            MessageBox.Show("已卸载 EasySSH。请重新打开 Windows Terminal 和 Listary。", "EasySSH");
#else
            Application.Run(new Setup());
#endif
        } catch (Exception ex) { Error(ex); }
    }
#if !UNINSTALL
    readonly TextBox path = new TextBox();
    readonly CheckBox wt = new CheckBox(), listary = new CheckBox();
    readonly CheckBox getBw = new CheckBox(), getListary = new CheckBox();
    readonly Label hint = new Label();
    bool busy, hasTerminal, hasListary, hasPreferences;
    readonly Label status = new Label();
    readonly Color ink = Color.FromArgb(25, 45, 66);
    readonly Color accent = Color.FromArgb(0, 106, 103);
    T Place<T>(T item, string text, int x, int y, int width, int height) where T : Control {
        item.Text = text;
        item.SetBounds(x, y, width, height);
        Controls.Add(item);
        return item;
    }
    Button ButtonAt(string label, int x, int y, int width, EventHandler action) {
        var button = Place(new Button(), label, x, y, width, 36);
        button.FlatStyle = FlatStyle.Flat;
        button.FlatAppearance.BorderColor = Color.LightSlateGray;
        button.Click += action;
        return button;
    }
    Setup() {
        Text = "EasySSH 安装程序";
        AutoScaleDimensions = new SizeF(96,96);
        AutoScaleMode = AutoScaleMode.Dpi;
        Font = new Font("Microsoft YaHei UI", 10F);
        BackColor = Color.White;
        ForeColor = ink;
        FormBorderStyle = FormBorderStyle.FixedDialog;
        StartPosition = FormStartPosition.CenterScreen;
        MaximizeBox = false;
        ClientSize = new Size(604, 472);
        Place(new Label(), "EasySSH", 28, 20, 240, 48).Font = new Font("Segoe UI", 23, FontStyle.Bold);
        Place(new Label(), Version + "   /   Windows x64", 382, 38, 200, 26).ForeColor = accent;
        Place(new Label(), "安装位置  ·  仅当前用户", 30, 90, 530, 26);
        Place(path, Installed ?? Path.Combine(Local, @"Programs\EasySSH"), 32, 124, 436, 32);
        path.ReadOnly = Installed != null;
        ButtonAt("浏览…", 478, 119, 94, delegate {
            using (var dialog = new FolderBrowserDialog { Description = "选择安装位置，将在其中创建 EasySSH 文件夹" }) {
                if (dialog.ShowDialog(this) == DialogResult.OK)
                    path.Text = Path.Combine(dialog.SelectedPath, "EasySSH");
            }
        }).Enabled = Installed == null;
        Place(new Label(), "终端与工具集成", 30, 184, 400, 26).Font = new Font(Font, FontStyle.Bold);
        Place(wt, "", 32, 218, 544, 32);
        Place(listary, "", 32, 255, 544, 32);
        Place(status, "", 32, 300, 540, 52);
        status.AutoEllipsis = true;
        status.ForeColor = accent;
        Place(getBw, "下载安装 Bitwarden CLI", 32, 352, 280, 32);
        Place(getListary, "下载安装 Listary", 320, 352, 250, 32);
        getListary.CheckedChanged += delegate { UpdateAction(); };
        Place(hint, "", 30, 358, 542, 46).ForeColor = Color.DimGray;
        var portable = ButtonAt("保存便携版…", 32, 404, 146, Export);
        var refresh = ButtonAt("重新检测", 310, 404, 112, Detect);
        var install = ButtonAt(Installed == null ? "安装" : "更新安装", 432, 404, 140, Install);
        install.BackColor = accent;
        install.ForeColor = Color.White;
        install.FlatAppearance.BorderSize = 0;
        AcceptButton = install;
        foreach (var button in new[] { portable, refresh, install })
            button.Anchor = AnchorStyles.Left | AnchorStyles.Bottom;
        FormClosing += delegate(object sender, FormClosingEventArgs e) {
            if (busy && e.CloseReason == CloseReason.UserClosing) e.Cancel = true;
        };
        Detect(null, null);
    }
    void Detect(object sender, EventArgs args) {
        bool terminal = Find("wt.exe") != null || File.Exists(Path.Combine(Local, @"Microsoft\WindowsApps\wt.exe"));
        ShowTools(terminal, HasListary(), File.Exists(Preferences), Find("bw.exe"));
        if (sender == null) wt.Checked = (int)ReadSetting("Terminal", 1) == 1;
    }
    void ShowTools(bool terminal, bool found, bool configured, string bw) {
        hasTerminal = terminal;
        hasListary = found;
        hasPreferences = configured;
        wt.Text = "Windows Terminal  ·  " + (terminal ? "已检测到，添加 EasySSH 配置文件" : "未检测到，可预先注册入口");
        status.Text = "Bitwarden CLI  ·  " + (bw ?? "未在 PATH 中找到 bw.exe，仍可使用其他认证方式");
        if (bw != null) getBw.Checked = false;
        if (found) getListary.Checked = false;
        getBw.Visible = bw == null;
        getListary.Visible = !found;
        getListary.Left = bw == null ? 320 : 32;
        bool missing = !found || bw == null;
        ClientSize = new Size(604, missing ? 540 : 472);
        hint.Top = missing ? 396 : 358;
        hint.Text = missing ? "可选工具通过 WinGet 安装，可能需要管理员确认。\n仅保存便携版不会下载工具或注册入口。" : "仅保存便携版不会注册任何入口。";
        UpdateAction();
    }
    void UpdateAction() {
        listary.Enabled = hasTerminal && ((hasListary && hasPreferences) || getListary.Checked);
        listary.Text = "Listary  ·  " + (!hasTerminal ? "上传需要 wt.exe" :
            getListary.Checked ? "安装后添加「EasySSH 上传」动作" :
            !hasListary ? "未检测到" : !hasPreferences ? "请先启动一次，再重新检测" : "已检测到，添加「EasySSH 上传」动作");
        listary.Checked = listary.Enabled && (int)ReadSetting("Listary", 1) == 1;
    }
    static int RunWinget(string id) {
        string winget = Path.Combine(Local, @"Microsoft\WindowsApps\winget.exe");
        if (!File.Exists(winget)) winget = Find("winget.exe");
        if (winget == null) throw new IOException("未找到 WinGet，请从 Microsoft Store 安装或更新「应用安装程序」。");
        var start = new ProcessStartInfo(winget, "install --id " + id +
            " --exact --source winget --silent --no-upgrade --disable-interactivity --accept-package-agreements --accept-source-agreements") {
            UseShellExecute = false, CreateNoWindow = true
        };
        using (var process = Process.Start(start)) {
            process.WaitForExit();
            return process.ExitCode;
        }
    }
    Task<bool> InstallTool(string id, Func<bool> detected) {
        status.Text = "正在通过 WinGet 下载并安装 " + id + "，请留意系统确认窗口…";
        return Download(detected, () => RunWinget(id), error => MessageBox.Show(this,
            id + "\n" + error + "\n重试安装此工具？选择「否」可跳过，选择「取消」返回向导。",
            Text, MessageBoxButtons.YesNoCancel, MessageBoxIcon.Warning));
    }
    internal static async Task<bool> Download(Func<bool> detected, Func<int> install, Func<string, DialogResult> retry) {
        while (!detected()) {
            string error;
            try {
                int code = await Task.Run(install);
                if (detected()) return true;
                error = code == 0 ? "安装完成但尚未检测到，请重新打开安装程序。" :
                    "WinGet 返回 0x" + code.ToString("X8") + "，请检查网络或更新「应用安装程序」。";
            } catch (Exception ex) { error = ex.Message; }
            var choice = retry(error);
            if (choice != DialogResult.Yes) return choice == DialogResult.No;
        }
        return true;
    }
    void Export(object sender, EventArgs args) {
        using (var dialog = new SaveFileDialog { FileName = "EasySSH.exe", Filter = "Windows 应用程序|*.exe" }) {
            if (dialog.ShowDialog(this) != DialogResult.OK) return;
            try {
                using (var changes = new Changes()) {
                    changes.Write(dialog.FileName, Resource("app"));
                    changes.Commit();
                }
                MessageBox.Show("已保存到 " + dialog.FileName, Text);
            } catch (Exception ex) { Error(ex); }
        }
    }
    async void Install(object sender, EventArgs args) {
        try {
            string dir = path.Text.Trim();
            if (dir.Length < 4 || dir[1] != ':' || dir[2] != '\\' || Path.GetPathRoot(Path.GetFullPath(dir)) == Path.GetFullPath(dir))
                throw new IOException("请选择本地磁盘中的安装文件夹。");
            if (getBw.Checked || getListary.Checked) {
                string names = (getBw.Checked ? "\n• Bitwarden CLI" : "") + (getListary.Checked ? "\n• Listary" : "");
                if (MessageBox.Show(this, "即将通过 WinGet 下载并安装：" + names +
                    "\n\n继续表示同意所选软件及 WinGet 源的协议。卸载 EasySSH 会保留这些工具。", Text,
                    MessageBoxButtons.OKCancel, MessageBoxIcon.Information) != DialogResult.OK) return;
                bool action = listary.Checked;
                busy = true;
                var disabled = new System.Collections.Generic.List<Control>();
                foreach (Control control in Controls) if (control.Enabled && control != status) {
                    disabled.Add(control);
                    control.Enabled = false;
                }
                try {
                    if (getBw.Checked && !await InstallTool("Bitwarden.CLI", () => Find("bw.exe") != null)) return;
                    if (getListary.Checked && !await InstallTool("Bopsoft.Listary", HasListary)) return;
                    while (action && HasListary() && !File.Exists(Preferences)) {
                        if (MessageBox.Show(this, "请启动一次 Listary，从托盘退出后点「重试」。\n点「取消」可跳过上传动作，稍后重新运行安装程序即可添加。",
                            Text, MessageBoxButtons.RetryCancel) != DialogResult.Retry) { action = false; break; }
                    }
                } finally {
                    busy = false;
                    foreach (var control in disabled) control.Enabled = true;
                    Detect(this, EventArgs.Empty);
                    listary.Checked = listary.Enabled && action;
                }
            }
            if (!Ready(listary.Checked || (int)ReadSetting("Listary", 0) == 1)) return;
            var integration = new Integration(Path.GetFullPath(dir), Fragment, Preferences, Key);
            integration.Apply(false, wt.Checked, listary.Checked, Resource("app"), Resource("helper"), Version);
            MessageBox.Show("已安装到 " + integration.folder + (wt.Checked ? "\n重启 Windows Terminal 后，在下拉菜单选择 EasySSH。" : "") +
                (listary.Checked ? "\n重新打开 Listary 即可使用「EasySSH 上传」。" : ""), Text);
            Close();
        } catch (Exception ex) { Error(ex); }
    }
#endif
}
