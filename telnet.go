package main

import (
	"bufio"
	"bytes"
	"errors"
	"fmt"
	"github.com/muesli/cancelreader"
	"golang.org/x/sys/windows"
	"io"
	"net"
	"os"
)

const (
	iac     byte = 255
	telDo   byte = 253
	telDont byte = 254
	telWill byte = 251
	telWont byte = 252
)

func telnetOutput(socket net.Conn) error {
	reader := bufio.NewReader(socket)
	for {
		value, err := reader.ReadByte()
		if err != nil {
			return err
		}
		if value == iac {
			command, err := reader.ReadByte()
			if err != nil {
				return err
			}
			switch command {
			case iac:
			case telDo, telDont, telWill, telWont:
				option, err := reader.ReadByte()
				if err != nil {
					return err
				}
				if command == telWill || command == telDo {
					reply := telWont
					if command == telWill {
						reply = telDont
						if option == 1 || option == 3 {
							reply = telDo
						}
					} else if option == 3 || option == 24 {
						reply = telWill
					}
					if _, err = socket.Write([]byte{iac, reply, option}); err != nil {
						return err
					}
				}
				continue
			case 250:
				option, err := reader.ReadByte()
				if err != nil {
					return err
				}
				for {
					part, err := reader.ReadByte()
					if err != nil {
						return err
					}
					if part == iac {
						end, err := reader.ReadByte()
						if err != nil {
							return err
						}
						if end == 240 {
							break
						}
					}
				}
				if option == 24 {
					if _, err = socket.Write([]byte("\xff\xfa\x18\x00XTERM\xff\xf0")); err != nil {
						return err
					}
				}
				continue
			default:
				continue
			}
		}
		if value != 0 {
			if _, err = os.Stdout.Write([]byte{value}); err != nil {
				return err
			}
		}
	}
}
func telnetSession(host Host) error {
	if !confirm("Telnet 明文发送登录信息和会话内容，继续？") {
		return cancelled
	}
	socket, err := host.dial("tcp", host.address())
	if err != nil {
		return err
	}
	defer socket.Close()
	reader, err := cancelreader.NewReader(os.Stdin)
	if err != nil {
		return err
	}
	defer reader.Close()
	defer reader.Cancel()
	var mode uint32
	if windows.GetConsoleMode(windows.Stdout, &mode) == nil {
		windows.SetConsoleMode(windows.Stdout, mode|windows.ENABLE_VIRTUAL_TERMINAL_PROCESSING)
		defer windows.SetConsoleMode(windows.Stdout, mode)
	}
	fmt.Println("Telnet · Ctrl+] 断开")
	defer fmt.Print("\x1b[0m\x1b[?25h\r\n")
	done := make(chan error, 2)
	go func() { done <- telnetOutput(socket) }()
	go func() {
		buffer := make([]byte, 4096)
		for {
			count, err := reader.Read(buffer)
			if err != nil {
				done <- err
				return
			}
			data := buffer[:count]
			if bytes.Contains(data, []byte{29}) {
				done <- nil
				return
			}
			data = bytes.ReplaceAll(data, []byte{iac}, []byte{iac, iac})
			data = bytes.ReplaceAll(data, []byte("\r\n"), []byte("\r"))
			data = bytes.ReplaceAll(data, []byte("\r"), []byte("\r\n"))
			if _, err = socket.Write(data); err != nil {
				done <- err
				return
			}
		}
	}()
	err = <-done
	if errors.Is(err, io.EOF) {
		return nil
	}
	return err
}
