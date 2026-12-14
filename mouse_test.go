package main

import (
	tea "github.com/charmbracelet/bubbletea"
	"testing"
	"time"
)

func TestWindowsConsoleMouseMessages(t *testing.T) {
	left := tea.MouseMsg{Type: tea.MouseLeft, Button: tea.MouseButtonLeft, Action: tea.MouseActionPress, X: 5, Y: 8}
	if _, ok := click(left); !ok {
		t.Fatal("Windows Console left click was not recognized")
	}
	right := tea.MouseMsg{Type: tea.MouseRight, Button: tea.MouseButtonRight, Action: tea.MouseActionPress}
	if !rightClick(right) {
		t.Fatal("Windows Console right click was not recognized")
	}
	wheel := tea.MouseMsg{Type: tea.MouseWheelDown, Button: tea.MouseButtonWheelDown, Action: tea.MouseActionPress}
	if _, ok := click(wheel); !ok {
		t.Fatal("Windows Console wheel was not recognized")
	}
}

func TestClickOutsideFileListDoesNotSelectEntry(t *testing.T) {
	app := &browser{width: 100, height: 24}
	app.panels[0].items = []entry{{name: "..", dir: true}, {name: "file.txt"}}
	app.panels[0].pos = 0
	app.Update(tea.MouseMsg{Type: tea.MouseLeft, Button: tea.MouseButtonLeft, Action: tea.MouseActionPress, X: 8, Y: 3})
	if app.panels[0].pos != 0 {
		t.Fatalf("click outside rows selected item %d", app.panels[0].pos)
	}
}

func TestDoubleClickRowMustMatch(t *testing.T) {
	var previous clickState
	first := time.Now()
	if previous.double(first, 0, 2) {
		t.Fatal("first click was treated as double click")
	}
	if !previous.double(first.Add(80*time.Millisecond), 0, 2) {
		t.Fatal("same row double click was missed")
	}
	if previous.double(first.Add(90*time.Millisecond), 0, 2) || previous.double(first.Add(100*time.Millisecond), 0, 3) || previous.double(first.Add(120*time.Millisecond), 1, 3) || previous.double(first.Add(time.Second), 1, 3) {
		t.Fatal("unrelated clicks became a double click")
	}
}
