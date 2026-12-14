package main

import (
	"context"
	"fmt"
	"net"
	"strconv"
	"strings"
	"time"
)

func serverIP(host Host) string {
	if address := net.ParseIP(strings.Trim(host.Host, "[]")); address != nil {
		return address.String()
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	addresses, err := net.DefaultResolver.LookupIPAddr(ctx, host.Host)
	if err != nil || len(addresses) == 0 {
		return "无法解析"
	}
	return addresses[0].IP.String()
}

func (output *shellOutput) layout(host Host, width, height int, initial bool) {
	bar := connectionBar(host, "CONNECTED", width, height)
	output.Lock()
	defer output.Unlock()
	output.rows, output.bar = height, bar
	if bar == "" || height < 4 {
		output.bar = ""
		fmt.Print("\x1b[r")
		return
	}
	region := fmt.Sprintf("\x1b[3;%dr", height)
	if initial {
		fmt.Print(region, "\x1b[3;1H\x1b[J", bar)
	} else {
		fmt.Print("\x1b7", region, "\x1b8", bar)
	}
}

func (output *shellOutput) render(data string) string {
	data = output.partial + data
	output.partial = ""
	if output.bar == "" || !strings.Contains(data, "\x1b") {
		return data
	}
	var result strings.Builder
	for len(data) > 0 {
		before, rest, found := strings.Cut(data, "\x1b")
		result.WriteString(before)
		if !found {
			break
		}
		if rest == "" {
			output.partial = "\x1b"
			break
		}
		if rest[0] != '[' {
			result.WriteByte(27)
			data = rest
			continue
		}
		end := 1
		for end < len(rest) && end < 128 && rest[end] >= 0x20 && rest[end] <= 0x3f {
			end++
		}
		if end == len(rest) && end < 128 {
			output.partial = "\x1b" + rest
			break
		}
		if end >= 128 || rest[end] < 0x40 || rest[end] > 0x7e {
			result.WriteString("\x1b[")
			data = rest[1:]
			continue
		}
		result.WriteString(output.control(rest[1:end], rest[end]))
		data = rest[end+1:]
	}
	return result.String()
}

func (output *shellOutput) control(params string, command byte) string {
	sequence := "\x1b[" + params + string(command)
	switch command {
	case 'H', 'f', 'd', 'r':
		first, second, hasSecond := strings.Cut(params, ";")
		row, err := strconv.Atoi(first)
		if first != "" && err != nil {
			return sequence
		}
		row = min(max(row, 1), output.rows-2) + 2
		if command == 'r' {
			bottom, err := strconv.Atoi(second)
			if second != "" && err != nil {
				return sequence
			}
			if bottom == 0 {
				bottom = output.rows - 2
			}
			return fmt.Sprintf("\x1b[%d;%dr\x1b[3;1H", row, min(bottom, output.rows-2)+2)
		}
		if hasSecond {
			return fmt.Sprintf("\x1b[%d;%s%c", row, second, command)
		}
		return fmt.Sprintf("\x1b[%d%c", row, command)
	case 'J':
		switch params {
		case "2":
			return "\x1b[3;1H\x1b[J"
		case "1", "3":
			return sequence + output.bar
		}
	}
	return sequence
}
func connectionBar(host Host, status string, width, height int) string {
	if height < 3 || width < 2 {
		return ""
	}
	address := host.display(host.Host) + " → " + net.JoinHostPort(serverIP(host), host.Port)
	info := fit("  ● "+clean(status)+"   "+clean(host.Name)+"   "+clean(address), width-1)
	keys := fit("  F4 文件管理 · Shift+滚轮翻历史", width-1)
	return "\x1b7\x1b[1;1H\x1b[0;30;46m" + info + "\x1b[K" +
		"\x1b[2;1H\x1b[0;97;100m" + keys + "\x1b[K\x1b[0m\x1b8"
}
