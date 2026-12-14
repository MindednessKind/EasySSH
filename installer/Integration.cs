using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Web.Script.Serialization;
using Microsoft.Win32;
using Map = System.Collections.Generic.Dictionary<string,object>;

// Each write is staged beside its destination. Keep Listary's backup after success.
sealed class Changes : IDisposable {
    readonly Stack<Action> undo = new Stack<Action>();
    readonly List<string> discard = new List<string>();
    bool committed;

    public void Write(string path, byte[] content, bool keepBackup = false) {
        Directory.CreateDirectory(Path.GetDirectoryName(path));
        string temp = path + "." + Guid.NewGuid().ToString("N");
        try {
            using (var output = new FileStream(temp, FileMode.CreateNew))
                output.Write(content, 0, content.Length);
            if (File.Exists(path)) {
                string backup = temp + ".bak";
                File.Replace(temp, path, backup);
                undo.Push(delegate { File.Replace(backup, path, null); });
                if (!keepBackup) discard.Add(backup);
            } else {
                File.Move(temp, path);
                undo.Push(delegate { File.Delete(path); });
            }
        } finally { if (File.Exists(temp)) File.Delete(temp); }
    }
    public void Remove(string path) {
        if (!File.Exists(path)) return;
        string backup = path + "." + Guid.NewGuid().ToString("N");
        File.Move(path, backup);
        undo.Push(delegate { File.Move(backup, path); });
        discard.Add(backup);
    }
    public void Commit() { committed = true; }
    public void Dispose() {
        if (committed) {
            foreach (string f in discard) {
                try { File.Delete(f); } catch (IOException) {} catch (UnauthorizedAccessException) {}
            }
        } else {
            var errors = new List<Exception>();
            while (undo.Count > 0) {
                try { undo.Pop()(); } catch (Exception e) { errors.Add(e); }
            }
            if (errors.Count > 0) throw new AggregateException("回滚未完成，请检查备份", errors);
        }
    }
}

sealed class Integration {
    readonly JavaScriptSerializer json = new JavaScriptSerializer { MaxJsonLength = 16777216 };
    readonly string fragment, preferences, key;
    public readonly string folder, binary, uninstall;
    public Integration(string dir, string wt, string listary, string registry) {
        folder = dir;
        binary = Path.Combine(dir, "EasySSH.exe");
        uninstall = Path.Combine(dir, "Uninstall-EasySSH.exe");
        fragment = wt;
        preferences = listary;
        key = registry;
    }
    static string Get(Map data, string name) {
        object result;
        return data.TryGetValue(name, out result) ? result as string : null;
    }
    Map Read(string path) {
        return json.Deserialize<Map>(File.ReadAllText(path));
    }
    static bool Equal(string a, string b) {
        return string.Equals(a, b, StringComparison.OrdinalIgnoreCase);
    }
    void Terminal(Changes changes, bool add) {
        string command = "\"" + binary + "\"";
        const string guid = "{4093330b-71f2-4d63-920a-941f781d384d}";
        if (File.Exists(fragment)) {
            var profiles = Read(fragment)["profiles"] as System.Collections.ArrayList;
            if (profiles == null || profiles.Count != 1 || !(profiles[0] is Map)
                || !Equal(Get((Map)profiles[0], "guid"), guid)) {
                if (!add) return;
                throw new IOException("已有自定义 Windows Terminal 配置，请先检查 " + fragment);
            }
            if (!add) {
                if (Equal(Get((Map)profiles[0], "commandline"), command)) changes.Remove(fragment);
                return;
            }
        }
        if (add) {
            var profile = new { name = "EasySSH", guid, commandline = command, startingDirectory = "%USERPROFILE%" };
            changes.Write(fragment, Encoding.UTF8.GetBytes(json.Serialize(new { profiles = new[] { profile } })), File.Exists(fragment));
        }
    }
    void Listary(Changes changes, bool add) {
        if (!File.Exists(preferences)) {
            if (add) throw new IOException("请先启动一次 Listary，然后从托盘退出。");
            return;
        }
        var root = Read(preferences);
        if (!root.ContainsKey("Actions")) {
            if (!add) return;
            root["Actions"] = new Map { { "Items", new Map {
                { "Insertions", new object[0] }, { "Deletions", new object[0] },
                { "Moves", new object[0] }, { "Updates", new object[0] }
            } } };
        }
        var items = (Map)((Map)root["Actions"])["Items"];
        var entries = (System.Collections.IList)items["Insertions"];
        var result = new List<object>();
        var template = json.Deserialize<Map>(Setup.ResourceText("action"));
        var action = (Map)template["Item"];
        string parameter = "new-tab -- \"" + binary + "\" action-upload \"{action_path}\"";
        action["Parameter"] = parameter;
        foreach (object entry in entries) {
            var map = entry as Map;
            object item;
            var existing = map != null && map.TryGetValue("Item", out item) ? item as Map : null;
            if (existing == null || !Equal(Get(existing, "Id"), Get(action, "Id"))
                || (!add && !Equal(Get(existing, "Parameter"), parameter))) result.Add(entry);
        }
        if (add) result.Add(template);
        else if (entries.Count == result.Count) return;
        items["Insertions"] = result;
        changes.Write(preferences, Encoding.UTF8.GetBytes(json.Serialize(root)), true);
    }
    public void Apply(bool remove, bool wt, bool listary, byte[] app, byte[] helper, string version) {
        using (var old = Registry.CurrentUser.OpenSubKey(key))
        using (var changes = new Changes()) {
            bool installed = old != null && Equal(old.GetValue("InstallLocation") as string, folder);
            if (old != null && !installed) throw new IOException("请先卸载其他目录中的 EasySSH。");
            if (!installed && (remove || File.Exists(binary) || File.Exists(uninstall)))
                throw new IOException("该目录中已有其他版本，请选择一个新的目录。");
            if (!remove) {
                changes.Write(binary, app);
                changes.Write(uninstall, helper);
            }
            if (wt || (installed && (int)old.GetValue("Terminal", 0) == 1))
                Terminal(changes, !remove && wt);
            if (listary || (installed && (int)old.GetValue("Listary", 0) == 1))
                Listary(changes, !remove && listary);
            if (remove) {
                changes.Remove(binary);
                changes.Remove(uninstall);
                Registry.CurrentUser.DeleteSubKey(key);
            } else {
                using (var reg = Registry.CurrentUser.CreateSubKey(key)) {
                    reg.SetValue("DisplayName", "EasySSH");
                    reg.SetValue("DisplayVersion", version);
                    reg.SetValue("InstallLocation", folder);
                    reg.SetValue("DisplayIcon", binary);
                    reg.SetValue("UninstallString", "\"" + uninstall + "\"");
                    reg.SetValue("NoModify", 1);
                    reg.SetValue("NoRepair", 1);
                    reg.SetValue("Terminal", wt ? 1 : 0);
                    reg.SetValue("Listary", listary ? 1 : 0);
                }
            }
            changes.Commit();
        }
    }
}
