package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"github.com/Microsoft/go-winio"
	"golang.org/x/crypto/ssh"
	"golang.org/x/crypto/ssh/agent"
	"golang.org/x/crypto/ssh/knownhosts"
	"golang.org/x/term"
	"net"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"time"
)

var cancelled = errors.New("已取消")

func ask(prompt string) string {
	fmt.Print(prompt + " ")
	line, err := bufio.NewReader(os.Stdin).ReadString('\n')
	if err != nil {
		return ""
	}
	return strings.TrimSpace(line)
}
func confirm(prompt string) bool { return strings.EqualFold(ask(prompt+" [y/N]"), "y") }
func secret(prompt string) ([]byte, error) {
	fmt.Print(prompt + " ")
	value, err := term.ReadPassword(int(os.Stdin.Fd()))
	fmt.Println()
	if err == nil && len(value) == 0 {
		return nil, cancelled
	}
	return value, err
}
func vault(args ...string) ([]byte, error) {
	executable, err := exec.LookPath("bw.exe")
	if err != nil {
		return nil, errors.New("找不到 Bitwarden CLI，请安装 bw 并运行 bw login")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	session := os.Getenv("BW_SESSION")
	if session == "" {
		password, err := secret("解锁 Bitwarden CLI · 主密码（留空取消）")
		if err != nil {
			return nil, err
		}
		defer clear(password)
		command := exec.CommandContext(ctx, executable, "unlock", "--passwordenv", "EASYSSH_UNLOCK", "--raw", "--nointeraction")
		command.Env = append(os.Environ(), "EASYSSH_UNLOCK="+string(password))
		token, err := command.Output()
		defer clear(token)
		if err != nil || len(token) == 0 {
			return nil, errors.New("解锁失败，请检查主密码及 bw login 状态")
		}
		session = strings.TrimSpace(string(token))
	}
	command := exec.CommandContext(ctx, executable, append(args, "--nointeraction")...)
	command.Env = append(os.Environ(), "BW_SESSION="+session)
	output, err := command.Output()
	if err != nil {
		return nil, errors.New("Bitwarden 读取失败，请检查会话、条目及同步状态")
	}
	return output, nil
}
func (app *manager) pick() error {
	query := ask("搜索 Bitwarden 登录条目（留空取消）")
	if query == "" || strings.HasPrefix(query, "-") {
		return cancelled
	}
	raw, err := vault("list", "items", "--search", query)
	if err != nil {
		return err
	}
	defer clear(raw)
	var items []struct {
		ID, Name string
		Type     int
		Login    struct{ Username string }
	}
	if json.Unmarshal(raw, &items) != nil {
		return errors.New("无法读取 Bitwarden 搜索结果")
	}
	var ids []string
	for _, item := range items {
		if item.Type == 1 && itemID.MatchString(item.ID) {
			ids = append(ids, item.ID)
			fmt.Printf("%d   %s   %s\n", len(ids), clean(item.Name), clean(item.Login.Username))
		}
	}
	if len(ids) == 0 {
		return errors.New("没有匹配的登录条目")
	}
	number, err := strconv.Atoi(ask("条目编号"))
	if err != nil || number < 1 || number > len(ids) {
		return cancelled
	}
	app.fields[7].SetValue(ids[number-1])
	app.notice = "已选择条目，Ctrl+S 保存"
	return nil
}
func passwordFor(host Host) (string, error) {
	if host.Auth == "bw" {
		raw, err := vault("get", "item", host.Item)
		defer clear(raw)
		var item struct {
			ID    string
			Login struct{ Password string }
		}
		if err == nil && json.Unmarshal(raw, &item) == nil && strings.EqualFold(item.ID, host.Item) && item.Login.Password != "" {
			return item.Login.Password, nil
		}
		if errors.Is(err, cancelled) {
			return "", err
		}
		if err != nil {
			fmt.Println(err)
		}
		if !confirm("无法获取 Bitwarden 密码，改为手动输入？") {
			return "", cancelled
		}
	}
	raw, err := secret("登录密码（留空取消）")
	defer clear(raw)
	return string(raw), err
}
func agentPipe() (net.Conn, error) {
	timeout := 3 * time.Second
	return winio.DialPipe(`\\.\pipe\openssh-ssh-agent`, &timeout)
}
func keys(host Host) ([]ssh.Signer, net.Conn, error) {
	if host.Auth == "key" {
		raw, err := os.ReadFile(host.Key)
		if err != nil {
			return nil, nil, err
		}
		defer clear(raw)
		signer, err := ssh.ParsePrivateKey(raw)
		var missing *ssh.PassphraseMissingError
		if errors.As(err, &missing) {
			pass, readErr := secret("私钥口令")
			defer clear(pass)
			if readErr != nil {
				return nil, nil, readErr
			}
			signer, err = ssh.ParsePrivateKeyWithPassphrase(raw, pass)
		}
		if err != nil {
			return nil, nil, err
		}
		return []ssh.Signer{signer}, nil, nil
	}
	pipe, err := agentPipe()
	if err != nil {
		return nil, nil, errors.New("请启用 Bitwarden SSH Agent")
	}
	signers, err := agent.NewClient(pipe).Signers()
	if err == nil {
		var result []ssh.Signer
		for _, signer := range signers {
			if host.Key == "" || host.Key == ssh.FingerprintSHA256(signer.PublicKey()) {
				result = append(result, signer)
			}
		}
		if len(result) > 0 {
			return result, pipe, nil
		}
	}
	pipe.Close()
	return nil, nil, errors.New("SSH Agent 未提供匹配密钥，请检查指纹及保险库状态")
}
func verifyHost(address string, remote net.Addr, key ssh.PublicKey) error {
	filename := config("known_hosts")
	file, err := os.OpenFile(filename, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0600)
	if err != nil {
		return err
	}
	defer file.Close()
	check, err := knownhosts.New(filename)
	if err != nil {
		return err
	}
	err = check(address, remote, key)
	if err == nil {
		return nil
	}
	var mismatch *knownhosts.KeyError
	if !errors.As(err, &mismatch) {
		return err
	}
	if len(mismatch.Want) > 0 {
		return errors.New("主机指纹已变化，连接已阻止，请联系管理员核实")
	}
	fmt.Printf("首次连接 %s\n%s  %s\n", address, key.Type(), ssh.FingerprintSHA256(key))
	if !confirm("已核对服务器指纹并信任？") {
		return cancelled
	}
	_, err = fmt.Fprintln(file, knownhosts.Line([]string{address}, key))
	return err
}
