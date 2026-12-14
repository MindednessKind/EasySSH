package main

import (
	tea "github.com/charmbracelet/bubbletea"
	"os"
	"path/filepath"
	"testing"
)

func TestYaziKeys(test *testing.T) {
	app := &browser{width: 90, height: 24}
	source := test.TempDir()
	for _, name := range []string{"first", "second", "third"} {
		if err := os.WriteFile(filepath.Join(source, name), []byte(name), 0600); err != nil {
			test.Fatal(err)
		}
	}
	if err := app.panels[0].load(source); err != nil {
		test.Fatal(err)
	}
	dest := test.TempDir()
	if err := app.panels[1].load(dest); err != nil {
		test.Fatal(err)
	}
	press := func(keys string) tea.Cmd {
		var cmd tea.Cmd
		for _, key := range keys {
			_, cmd = app.Update(tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune{key}})
		}
		return cmd
	}
	press("G")
	app.Update(dropReady(app.sequence))
	if app.panels[0].pos != 3 {
		test.Fatal("G")
	}
	press("ggvj")
	if len(app.panels[0].selection()) != 2 {
		test.Fatal("range")
	}
	press("yj")
	app.Update(tea.KeyMsg{Type: tea.KeyTab})
	cmd := press("p")
	if cmd == nil {
		test.Fatal("missing paste")
	}
	for _, run := range cmd().(tea.BatchMsg) {
		app.Update(run())
	}
	for _, name := range []string{"first", "second"} {
		content, err := os.ReadFile(filepath.Join(dest, name))
		if err != nil || string(content) != name {
			test.Fatalf("copy %s: %v", name, err)
		}
	}
	press("p")
	if app.mode != "覆盖" {
		test.Fatal("missing conflict prompt")
	}
	app.Update(tea.KeyMsg{Type: tea.KeyEsc})
	if app.mode != "" || app.job != nil {
		test.Fatal("cancel")
	}
	press("/second")
	app.Update(tea.KeyMsg{Type: tea.KeyEnter})
	if app.panels[1].pos != 2 {
		test.Fatal("search")
	}
	press(`C:\Temp\demo.txt`)
	app.Update(dropReady(app.sequence))
	if app.mode != "上传至" {
		test.Fatal("drop")
	}
	app.Update(tea.KeyMsg{Type: tea.KeyEsc})
	if press("q") == nil {
		test.Fatal("quit")
	}
}
