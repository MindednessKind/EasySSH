package main

import (
	"errors"
	"fmt"
	"github.com/jlaffaye/ftp"
	"github.com/muesli/cancelreader"
	"github.com/pkg/sftp"
	"golang.org/x/crypto/ssh"
	"golang.org/x/sys/windows"
	"golang.org/x/term"
	"io"
	"net"
	"net/netip"
	"os"
	"strings"
	"sync"
	"time"
)

func dialSSH(host Host) (*ssh.Client, error) {
	var pipe net.Conn
	defer func() {
		if pipe != nil {
			pipe.Close()
		}
	}()
	var auth []ssh.AuthMethod
	if host.Auth == "key" || host.Auth == "agent" {
		auth = append(auth, ssh.PublicKeysCallback(func() ([]ssh.Signer, error) { signers, conn, err := keys(host); pipe = conn; return signers, err }))
	} else {
		auth = append(auth, ssh.PasswordCallback(func() (string, error) { return passwordFor(host) }))
	}
	socket, err := host.dial("tcp", host.address())
	if err != nil {
		return nil, err
	}
	socket.SetDeadline(time.Now().Add(3 * time.Minute))
	conn, channels, requests, err := ssh.NewClientConn(socket, host.address(), &ssh.ClientConfig{User: host.User, Auth: auth, HostKeyCallback: verifyHost})
	if err != nil {
		socket.Close()
		return nil, err
	}
	socket.SetDeadline(time.Time{})
	return ssh.NewClient(conn, channels, requests), nil
}
func connect(host Host) error {
	if original, err := windows.GetConsoleCP(); err == nil && original != 65001 {
		if err = windows.SetConsoleCP(65001); err != nil {
			return err
		}
		defer windows.SetConsoleCP(original)
	}
	if err := host.valid(); err != nil {
		return err
	}
	fmt.Println("EasySSH  / ", host.target())
	if host.Protocol == "Telnet" {
		return telnetSession(host)
	}
	if host.Protocol == "FTP" {
		if !confirm("FTP 将明文发送密码和文件，建议使用 SFTP。继续？") {
			return cancelled
		}
		password, err := passwordFor(host)
		if err != nil {
			return err
		}
		if strings.ContainsAny(password, "\r\n\x00") {
			return errors.New("FTP 密码包含不支持的字符")
		}
		client, err := ftp.Dial(host.address(), ftp.DialWithDialFunc(host.dial))
		if err != nil {
			return err
		}
		defer client.Quit()
		if client.Login(host.User, password) != nil {
			return errors.New("FTP 登录失败")
		}
		home, err := client.CurrentDir()
		if err != nil {
			return err
		}
		return browse(host, storage{ftp: client}, home)
	}
	client, err := dialSSH(host)
	if err != nil {
		return err
	}
	defer client.Close()
	if host.Protocol == "SSH" {
		return shell(client, host)
	}
	return sshFiles(client, host, nil)
}
func sshFiles(client *ssh.Client, host Host, drop []string) error {
	files, err := sftp.NewClient(client)
	if err != nil {
		return err
	}
	defer files.Close()
	home, err := files.Getwd()
	if err != nil {
		return err
	}
	return browseDrop(host, storage{sftp: files}, home, drop)
}
func shell(client *ssh.Client, host Host) error {
	session, err := client.NewSession()
	if err != nil {
		return err
	}
	defer session.Close()
	stdout := int(os.Stdout.Fd())
	width, height, err := term.GetSize(stdout)
	if err != nil {
		return err
	}
	var original uint32
	if windows.GetConsoleMode(windows.Stdout, &original) == nil {
		windows.SetConsoleMode(windows.Stdout, original|windows.ENABLE_VIRTUAL_TERMINAL_PROCESSING)
		defer windows.SetConsoleMode(windows.Stdout, original)
	}
	var inputMode uint32
	if err := windows.GetConsoleMode(windows.Stdin, &inputMode); err == nil {
		windows.SetConsoleMode(windows.Stdin, inputMode|windows.ENABLE_MOUSE_INPUT|windows.ENABLE_EXTENDED_FLAGS|windows.ENABLE_WINDOW_INPUT)
		defer windows.SetConsoleMode(windows.Stdin, inputMode)
	}
	if err = session.RequestPty("xterm-256color", max(1, height-2), width, ssh.TerminalModes{ssh.ECHO: 1}); err != nil {
		return err
	}
	writer, err := session.StdinPipe()
	if err != nil {
		return err
	}
	output := &shellOutput{}
	output.layout(host, width, height, true)
	defer fmt.Print("\x1b[r\x1b[0m\x1b[?25h\x1b[?1049l\r\n")
	session.Stdout = output
	session.Stderr = output
	if err = session.Shell(); err != nil {
		return err
	}
	done := make(chan error, 1)
	go func() { done <- session.Wait() }()
	defer writer.Close()
	input, closeInput, err := shellReader()
	if err != nil {
		return err
	}
	defer func() { closeInput() }()
	var pending string
	var flush <-chan time.Time
	ticker := time.NewTicker(200 * time.Millisecond)
	defer ticker.Stop()
	for {
		select {
		case err := <-done:
			return err
		case data, open := <-input:
			if !open {
				return io.EOF
			}
			if strings.ContainsRune(data, '\x00') {
				data = strings.ReplaceAll(data, "\x00", "")
			}
			if pending != "" || strings.ContainsAny(data, "\x1b\"'") || len(data) <= 2 && data[0] >= 'A' && data[0] <= 'z' || len(data) > 2 && data[1] == ':' {
				pending += data
				flush = time.After(65 * time.Millisecond)
			} else if _, err = io.WriteString(writer, data); err != nil {
				return err
			}
		case <-flush:
			data := pending
			pending = ""
			flush = nil
			text := strings.TrimSuffix(strings.TrimPrefix(data, "\x1b[200~"), "\x1b[201~")
			paths := dropPaths(text)
			if data != "\x1bOS" && data != "\x1b[14~" && len(paths) == 0 {
				if _, err = io.WriteString(writer, data); err != nil {
					return err
				}
				continue
			}
			closeInput()
			output.Lock()
			output.paused = true
			fmt.Print("\x1b7\x1b[r\x1b8")
			output.Unlock()
			fileErr := sshFiles(client, host, paths)
			output.layout(host, width, height, false)
			output.Lock()
			output.paused = false
			fmt.Print(output.render(output.buffer.String()))
			output.buffer.Reset()
			output.Unlock()
			if fileErr != nil {
				fmt.Println("\r\nSFTP ·", clean(fileErr.Error()))
			}
			input, closeInput, err = shellReader()
			if err != nil {
				return err
			}
		case <-ticker.C:
			cols, rows, err := term.GetSize(stdout)
			if err == nil && (cols != width || rows != height) {
				if err = session.WindowChange(max(1, rows-2), cols); err != nil && !errors.Is(err, io.EOF) {
					return err
				}
				width, height = cols, rows
				output.layout(host, width, height, false)
			}
		}
	}
}
func remoteIP(address net.Addr) (netip.Addr, bool) {
	switch value := address.(type) {
	case *net.TCPAddr:
		if ip, ok := netip.AddrFromSlice(value.IP); ok {
			return ip.Unmap(), true
		}
	case *net.UDPAddr:
		if ip, ok := netip.AddrFromSlice(value.IP); ok {
			return ip.Unmap(), true
		}
	}
	host, _, err := net.SplitHostPort(address.String())
	if err != nil {
		return netip.Addr{}, false
	}
	ip, err := netip.ParseAddr(host)
	return ip, err == nil
}

type shellOutput struct {
	sync.Mutex
	bar, partial string
	rows         int
	paused       bool
	buffer       strings.Builder
}

func (output *shellOutput) Write(data []byte) (int, error) {
	output.Lock()
	defer output.Unlock()
	if !output.paused {
		_, err := io.WriteString(os.Stdout, output.render(string(data)))
		if err != nil {
			return 0, err
		}
		return len(data), nil
	}
	if output.buffer.Len() < 1<<20 {
		output.buffer.Write(data)
	}
	return len(data), nil
}
func shellReader() (<-chan string, func(), error) {
	reader, err := cancelreader.NewReader(os.Stdin)
	if err != nil {
		return nil, func() {}, err
	}
	input := make(chan string)
	stop := make(chan struct{})
	go func() {
		defer close(input)
		buffer := make([]byte, 8192)
		for {
			count, err := reader.Read(buffer)
			if err != nil {
				return
			}
			if count > 0 {
				select {
				case input <- string(buffer[:count]):
				case <-stop:
					return
				}
			}
		}
	}()
	return input, sync.OnceFunc(func() { close(stop); reader.Cancel(); reader.Close() }), nil
}
