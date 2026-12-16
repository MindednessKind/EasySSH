// Isolated smoke fixture. Only public fields reach disk.
using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Web.Script.Serialization;

class BitwardenStub {
    static int Main(string[] args) {
        string dir = Environment.GetEnvironmentVariable("EASYSSH_BW_FIXTURE");
        if (String.IsNullOrEmpty(dir) || Environment.GetEnvironmentVariable("BW_SESSION") != "fixture-only")
            return 2;
        var json = new JavaScriptSerializer();
        string password = Path.GetFileName(dir) == "bw-ftp" ? "localtest" : "fixture-only";
        string file = Path.Combine(dir, "public.json");
        string log = Path.Combine(dir, "calls.txt");
        File.AppendAllText(log, args[0] + Environment.NewLine);
        if (args[0] == "create" && args[1] == "item" && args.Length == 3) {
            byte[] decoded = Convert.FromBase64String(Console.In.ReadToEnd());
            var item = json.Deserialize<Dictionary<string, object>>(Encoding.UTF8.GetString(decoded));
            if (File.Exists(file)) return 3;
            if ((int)item["type"] == 5) {
                var key = (Dictionary<string, object>)item["sshKey"];
                if (!key.Remove("privateKey")) return 3;
            } else if ((int)item["type"] == 1) {
                var login = (Dictionary<string, object>)item["login"];
                if ((string)login["password"] != password || !login.Remove("password")) return 3;
            } else return 3;
            item["id"] = Guid.NewGuid().ToString();
            item["name"] = "smoke";
            File.WriteAllText(file, json.Serialize(item));
        } else if (args[0] == "sync") {
            // Fail the first sync to verify that retry reuses the same item.
            return File.ReadAllLines(log).Length == 2 ? 4 : 0;
        } else if (args[0] == "list") {
            Console.Write("[" + File.ReadAllText(file) + "]");
            return 0;
        } else if (args[0] != "get" || args[1] != "item") return 5;
        var saved = json.Deserialize<Dictionary<string, object>>(File.ReadAllText(file));
        if ((int)saved["type"] == 1)
            ((Dictionary<string, object>)saved["login"])["password"] = password;
        Console.Write(json.Serialize(saved));
        return 0;
    }
}
