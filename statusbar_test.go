package main

import (
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
)

func TestHUDClear(t *testing.T) {
	for _, test := range []struct{ input, want string }{
		{"\x1b[H\x1b[2J\x1b[3J$ ", "\x1b[3H\x1b[3;1H\x1b[J\x1b[3JHUD$ "},
		{"\x1b[1;1H\x1b[J$ ", "\x1b[3;1H\x1b[J$ "},
		{"\x1b[2J\x1b[H$ ", "\x1b[3;1H\x1b[J\x1b[3H$ "},
		{"\x1b[r\x1b[22;5H", "\x1b[3;24r\x1b[3;1H\x1b[24;5H"},
		{"\x1b[32m中文\x1b[0m", "\x1b[32m中文\x1b[0m"},
	} {
		for split := 0; split <= len(test.input); split++ {
			output := shellOutput{bar: "HUD", rows: 24}
			actual := output.render(test.input[:split]) + output.render(test.input[split:])
			if actual != test.want {
				t.Fatalf("split %d: got %q, want %q", split, actual, test.want)
			}
		}
	}
}

func TestHUDColorsAndWidth(t *testing.T) {
	host := Host{Name: "测试服务器", Host: "127.0.0.1", Port: "22"}
	for _, width := range []int{24, 80} {
		bar := connectionBar(host, "CONNECTED", width, 24)
		info, keys, found := strings.Cut(bar, "\x1b[2;1H")
		if !found || !strings.Contains(info, "\x1b[0;30;46m") || !strings.Contains(keys, "\x1b[0;97;100m") || !strings.HasSuffix(bar, "\x1b[0m\x1b8") {
			t.Fatal("missing HUD colors or terminal reset")
		}
		if ansi.StringWidth(info) >= width || ansi.StringWidth(keys) >= width {
			t.Fatalf("HUD wraps at width %d", width)
		}
	}
}
