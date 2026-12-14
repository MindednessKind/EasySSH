package main

import (
	"encoding/json"
	"errors"
	"fmt"
	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"
	"github.com/muesli/termenv"
	"net"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"unicode"
)

type Host struct {
	Name, Protocol, Host, Port, User, Auth string
	Key, Item, Local, Remote               string `json:",omitempty"`
	Proxy, ProxyAddr                       string `json:",omitempty"`
	Favorite                               bool
}

var protocols = []string{"SSH", "SFTP", "FTP", "Telnet"}
var proxies = []string{"", "SOCKS5", "HTTP CONNECT"}
var methods = []string{"agent", "key", "password", "bw"}
var itemID = regexp.MustCompile(`(?i)^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$`)
var dataDir string

func config(name string) string { return filepath.Join(dataDir, name) }
func port(protocol string) string {
	if protocol == "Telnet" {
		return "23"
	}
	if protocol == "FTP" {
		return "21"
	}
	return "22"
}
func (host Host) address() string { return net.JoinHostPort(host.Host, host.Port) }
func (host Host) display(address string) string {
	if host.User == "" {
		return address
	}
	return host.User + "@" + address
}
func (host Host) target() string { return host.Protocol + "  " + host.display(host.address()) }
func clean(value string) string {
	return strings.Map(func(char rune) rune {
		if unicode.IsControl(char) || unicode.Is(unicode.Cf, char) {
			return '�'
		}
		return char
	}, value)
}
func (host Host) valid() error {
	for _, value := range []string{host.Name, host.Host, host.User, host.Local, host.Remote, host.Key} {
		if clean(value) != value {
			return errors.New("字段包含控制字符")
		}
	}
	if host.Name == "" || host.User == "" && host.Protocol != "Telnet" || host.Host == "" || strings.ContainsAny(host.Host, " /\\@,[]*?!|#") || strings.Contains(host.Host, ":") && net.ParseIP(host.Host) == nil {
		return errors.New("请填写名称、用户名和有效主机名（不含协议或端口）")
	}
	number, err := strconv.Atoi(host.Port)
	if err != nil || number < 1 || number > 65535 || strconv.Itoa(number) != host.Port {
		return errors.New("端口应为 1–65535")
	}
	if host.Proxy != "" {
		name, portText, err := net.SplitHostPort(host.ProxyAddr)
		number, parseErr := strconv.ParseUint(portText, 10, 16)
		if !slices.Contains(proxies, host.Proxy) || err != nil || parseErr != nil || number == 0 || name == "" || clean(name) != name || strings.ContainsAny(name, " /\\@?#") {
			return errors.New("代理地址请填写 主机:端口，例如 127.0.0.1:7890")
		}
	}
	if host.Protocol == "Telnet" {
		return nil
	}
	if !slices.Contains(protocols, host.Protocol) || !slices.Contains(methods, host.Auth) || host.Protocol == "FTP" && slices.Index(methods, host.Auth) < 2 {
		return errors.New("协议或认证方式无效")
	}
	if host.Auth == "key" && !filepath.IsAbs(host.Key) {
		return errors.New("请输入私钥绝对路径")
	}
	if host.Auth == "bw" && !itemID.MatchString(host.Item) {
		return errors.New("请按 F2 选择 Bitwarden 条目或输入完整 UUID")
	}
	return nil
}
func save(name string, value any) error {
	if err := os.MkdirAll(filepath.Dir(name), 0700); err != nil {
		return err
	}
	file, err := os.CreateTemp(filepath.Dir(name), ".easy-*")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	encoder := json.NewEncoder(file)
	encoder.SetIndent("", "  ")
	err = encoder.Encode(value)
	closeErr := file.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	return os.Rename(file.Name(), name)
}
func load(name string, value any) error {
	raw, err := os.ReadFile(name)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	return json.Unmarshal(raw, value)
}
func run() error {
	root, err := os.UserConfigDir()
	if err != nil {
		return err
	}
	dataDir = filepath.Join(root, "EasySSH")
	fragment := filepath.Join(os.Getenv("LOCALAPPDATA"), "Microsoft", "Windows Terminal", "Fragments", "EasySSH", "easyssh.json")
	if len(os.Args) > 1 {
		switch os.Args[1] {
		case "version":
			fmt.Println("EasySSH 1.1.1 windows/amd64")
		case "install":
			exe, err := os.Executable()
			if err != nil {
				return err
			}
			profile := map[string]string{"name": "EasySSH", "guid": "{4093330b-71f2-4d63-920a-941f781d384d}", "commandline": `"` + exe + `"`, "startingDirectory": "%USERPROFILE%"}
			if err = save(fragment, map[string]any{"profiles": []any{profile}}); err != nil {
				return err
			}
			fmt.Println("已注册 EasySSH，请重启 Windows Terminal")
		case "uninstall":
			if err = os.Remove(fragment); err != nil && !errors.Is(err, os.ErrNotExist) {
				return err
			}
			fmt.Println("入口已移除，连接已保留")
		case "doctor":
			fmt.Println("配置", dataDir)
			for _, name := range []string{"wt.exe", "bw.exe"} {
				path, err := exec.LookPath(name)
				if err != nil {
					path = "未找到"
				}
				fmt.Println(name, path)
			}
			pipe, err := agentPipe()
			if err == nil {
				pipe.Close()
				fmt.Println("SSH Agent 管道可用")
			} else {
				fmt.Println("SSH Agent 不可用")
			}
			if _, err = os.Stat(fragment); err == nil {
				fmt.Println("WT 入口已注册")
			} else {
				fmt.Println("WT 入口未注册")
			}
		default:
			return errors.New("easyssh [install | uninstall | doctor | version]")
		}
		return nil
	}
	lipgloss.SetColorProfile(termenv.ANSI)
	if err = os.MkdirAll(dataDir, 0700); err != nil {
		return err
	}
	app := &manager{width: 80, height: 24}
	if err = load(config("connections.json"), &app.hosts); err != nil {
		return err
	}
	if err = load(config("settings.json"), &app.settings); err != nil {
		return err
	}
	for pos, index := range app.visible() {
		if app.hosts[index].target() == app.settings.Last {
			app.pos = pos
			break
		}
	}
	for {
		app.action = ""
		if _, err = tea.NewProgram(app, tea.WithAltScreen(), mouseProgram()).Run(); err != nil {
			return err
		}
		switch app.action {
		case "connect", "files":
			host := app.hosts[app.current()]
			if app.action == "files" && host.Protocol == "SSH" {
				host.Protocol = "SFTP"
			}
			err = connect(host)
			app.notice = "已断开连接"
		case "pick":
			err = app.pick()
		default:
			return nil
		}
		if err != nil {
			app.notice = clean(err.Error())
		}
	}
}
func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, clean(err.Error()))
		os.Exit(1)
	}
}
