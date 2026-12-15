using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Diagnostics;
using Microsoft.Win32;
using System.Windows.Forms;

class Tests {
    static Assembly package;
    static void Check(bool ok, string step) {
        if (!ok) throw new Exception(step);
        Console.WriteLine("OK " + step);
    }
    static byte[] Payload(string name) {
        using (var stream = package.GetManifestResourceStream(name))
        using (var bytes = new MemoryStream()) {
            stream.CopyTo(bytes);
            return bytes.ToArray();
        }
    }
    [STAThread]
    static int Main(string[] args) {
        System.Windows.Forms.Application.EnableVisualStyles();
        string id = "EasySSH-Test-" + Guid.NewGuid().ToString("N");
        string key = @"Software\" + id;
        string root = Path.Combine(Path.GetTempPath(), id);
        Directory.CreateDirectory(root);
        try {
            int attempts = 0;
            Check(Setup.Download(() => true, () => ++attempts, e => DialogResult.Cancel).Result && attempts == 0, "skip installed");
            Check(Setup.Download(() => attempts == 2, () => ++attempts == 1 ? 1 : 0, e => DialogResult.Yes).Result &&
                attempts == 2, "retry and detect");
            Check(Setup.Download(() => false, () => 1, e => DialogResult.No).Result, "skip unavailable");
            Check(!Setup.Download(() => false, () => 0, e => DialogResult.Cancel).Result, "cancel unconfirmed install");
            package = Assembly.Load(File.ReadAllBytes(args[0]));
            Console.WriteLine("bw={0} wt={1} Listary={2}", Setup.Find("bw.exe"), Setup.Find("wt.exe"), Setup.HasListary());
            using (var window = (System.Windows.Forms.Form)Activator.CreateInstance(package.GetType("Setup"), true)) {
                Check(window.Controls.Count >= 10, "wizard");
                window.ShowInTaskbar = false;
                window.Opacity = 0;
                window.Show();
                var show = window.GetType().GetMethod("ShowTools", BindingFlags.NonPublic | BindingFlags.Instance);
                show.Invoke(window, new object[] { true, false, false, null });
                var boxes = window.Controls.OfType<CheckBox>().ToArray();
                var bw = boxes.Single(b => b.Text.StartsWith("下载安装 Bitwarden"));
                var listary = boxes.Single(b => b.Text == "下载安装 Listary");
                var action = boxes.Single(b => b.Text.StartsWith("Listary"));
                Check(bw.Visible && listary.Visible && !bw.Checked && !listary.Checked && !action.Enabled, "opt in only");
                listary.Checked = true;
                Check(action.Enabled && !bw.Checked, "independent Listary selection");
                using (var image = new System.Drawing.Bitmap(window.Width, window.Height)) {
                    window.DrawToBitmap(image, new System.Drawing.Rectangle(0, 0, window.Width, window.Height));
                    image.Save(@"target\installer\preview.png");
                }
                show.Invoke(window, new object[] { true, true, true, null });
                Check(!listary.Visible && !listary.Checked && bw.Visible, "only CLI missing");
                show.Invoke(window, new object[] { true, false, false, "bw.exe" });
                Check(!bw.Visible && listary.Visible, "only Listary missing");
                show.Invoke(window, new object[] { true, true, true, "bw.exe" });
                Check(!bw.Visible && !listary.Visible, "hide downloads after detection");
            }
            string folder = Path.Combine(root, "中文 Local Apps");
            string wt = Path.Combine(root, "WT", "easyssh.json");
            string prefs = Path.Combine(root, "Preferences.json");
            var installer = new Integration(folder, wt, prefs, key);
            byte[] app = Payload("app"), helper = Payload("helper");
            Check(app.SequenceEqual(File.ReadAllBytes(args[1])) && helper.SequenceEqual(File.ReadAllBytes(args[2])), "packaged binaries");
            string version = Assembly.GetExecutingAssembly().GetName().Version.ToString(3);
            File.WriteAllText(prefs, @"{""Actions"":{""Items"":{""Insertions"":[{""Item"":{""Id"":""Other""}}]}},""keep"":true}");
            for (int i = 0; i < 2; ++i) {
                installer.Apply(false, true, true, app, helper, version);
                string action = File.ReadAllText(prefs);
                Check(action.Contains("Other") && action.Contains("keep") &&
                    action.Split(new [] {"action-upload"}, StringSplitOptions.None).Length == 2, "Listary merge");
                Check(File.ReadAllText(wt).Contains(installer.binary.Replace(@"\", @"\\")), "WT path");
            }
            using (var process = Process.Start(new ProcessStartInfo(installer.binary, "version") {
                UseShellExecute = false, RedirectStandardOutput = true, CreateNoWindow = true
            })) Check(process.StandardOutput.ReadToEnd().Contains(version), "installed version");
            Check(Directory.GetFiles(root, "*.bak").Length >= 1, "preferences backup");
            File.WriteAllText(prefs, "{");
            bool failed = false;
            try { installer.Apply(false, false, true, new byte[1], helper, version); }
            catch (Exception) { failed = true; }
            Check(failed && File.Exists(wt) && File.ReadAllBytes(installer.binary).SequenceEqual(app), "rollback");
            File.WriteAllText(prefs, "{}");
            installer.Apply(false, true, true, app, helper, version);
            File.WriteAllText(wt, File.ReadAllText(wt).Replace("EasySSH.exe", "other.exe"));
            installer.Apply(true, false, false, null, null, version);
            Check(!File.Exists(installer.binary) && !File.Exists(installer.uninstall) &&
                File.Exists(wt) && !File.ReadAllText(prefs).Contains("action-upload") &&
                Registry.CurrentUser.OpenSubKey(key) == null, "uninstall preserves reassigned WT");
            File.Delete(wt);
            installer.Apply(false, true, false, app, helper, version);
            installer.Apply(true, false, false, null, null, version);
            Check(!File.Exists(wt), "uninstall removes owned WT");
            return 0;
        } catch (Exception e) { Console.Error.WriteLine(e); return 1; }
        finally {
            Registry.CurrentUser.DeleteSubKey(key, false);
            Directory.Delete(root, true);
        }
    }
}
