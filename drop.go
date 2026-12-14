package main

import (
	"context"
	"errors"
	"fmt"
	tea "github.com/charmbracelet/bubbletea"
	"os"
	"path"
	"path/filepath"
	"strings"
	"time"
)

func dropPaths(text string) []string {
	text = strings.TrimSpace(text)
	var paths []string
	for text != "" {
		var name string
		if text[0] == '"' || text[0] == '\'' {
			quote := text[:1]
			var found bool
			name, text, found = strings.Cut(text[1:], quote)
			if !found {
				return nil
			}
		} else {
			end := strings.IndexAny(text, " \t\r\n")
			if end < 0 {
				end = len(text)
			}
			name, text = text[:end], text[end:]
		}
		if !filepath.IsAbs(name) || len(filepath.VolumeName(name)) != 2 || clean(name) != name {
			return nil
		}
		paths = append(paths, filepath.Clean(name))
		text = strings.TrimSpace(text)
	}
	return paths
}

type dropReady int

func (app *browser) prepareDrop(paths []string) {
	app.dropped = paths
	app.mode = "上传至"
	app.field = input(app.panels[1].dir)
	app.notice = ""
}
func (app *browser) collectDrop(event tea.KeyMsg) tea.Cmd {
	if event.Type == tea.KeySpace {
		app.pending += " "
	} else {
		app.pending += string(event.Runes)
	}
	app.sequence++
	sequence := app.sequence
	return tea.Tick(100*time.Millisecond, func(time.Time) tea.Msg { return dropReady(sequence) })
}
func (app *browser) upload() tea.Cmd {
	destination := app.field.Value()
	paths := app.dropped
	app.dropped = nil
	app.mode = ""
	if destination == "" || clean(destination) != destination {
		app.notice = "请输入有效的远程目录"
		return nil
	}
	if !path.IsAbs(destination) {
		destination = path.Join(app.panels[1].dir, destination)
	}
	ctx, stop := context.WithCancel(context.Background())
	job := &transfer{ctx: ctx, to: app.panels[1].store}
	app.job = job
	app.stop = stop
	return tea.Batch(pulse(), func() tea.Msg {
		for _, name := range paths {
			info, err := os.Lstat(name)
			if err != nil {
				return finished{err}
			}
			if !info.Mode().IsRegular() && !info.IsDir() {
				return finished{errors.New("无法上传链接或特殊文件")}
			}
			source := entry{name: info.Name(), dir: info.IsDir(), size: info.Size()}
			if err = job.copy(filepath.Dir(name), destination, []entry{source}, 0); err != nil {
				return finished{fmt.Errorf("上传 %s 失败 · %w", info.Name(), err)}
			}
		}
		return finished{}
	})
}
