package main

import (
	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/x/ansi"
	"strings"
	"time"
)

func mouseProgram() tea.ProgramOption { return tea.WithMouseCellMotion() }
func click(msg tea.Msg) (tea.MouseMsg, bool) {
	event, ok := msg.(tea.MouseMsg)
	return event, ok && (event.Button == tea.MouseButtonWheelUp || event.Button == tea.MouseButtonWheelDown || event.Type == tea.MouseWheelUp || event.Type == tea.MouseWheelDown || mouseClickMatches(event))
}
func rightClick(event tea.MouseMsg) bool {
	return event.Action == tea.MouseActionPress && (event.Button == tea.MouseButtonRight || event.Type == tea.MouseRight)
}

type clickState struct {
	at         time.Time
	panel, row int
	afterWheel bool
}

func (last *clickState) normalize(event tea.MouseMsg) tea.MouseMsg {
	if event.Button == tea.MouseButtonWheelUp || event.Button == tea.MouseButtonWheelDown || event.Type == tea.MouseWheelUp || event.Type == tea.MouseWheelDown {
		*last = clickState{afterWheel: true}
	} else if event.Action != tea.MouseActionMotion {
		if last.afterWheel && event.Action == tea.MouseActionRelease && event.Button == tea.MouseButtonLeft {
			event.Action = tea.MouseActionPress
			event.Type = tea.MouseLeft
		}
		last.afterWheel = false
	}
	return event
}

func toolbarKey(view string, event tea.MouseMsg) (tea.KeyMsg, bool) {
	lines := strings.Split(view, "\n")
	if event.Y != len(lines)-1 || rightClick(event) || !mouseClickMatches(event) {
		return tea.KeyMsg{}, false
	}
	line := ansi.Strip(lines[event.Y])
	offset := 0
	for _, part := range strings.Split(line, "   ") {
		end := offset + ansi.StringWidth(part)
		if event.X >= offset && event.X < end {
			label, _, _ := strings.Cut(strings.TrimSpace(part), " ")
			keys := map[string]tea.KeyType{"Enter": tea.KeyEnter, "Esc": tea.KeyEsc, "Ctrl+S": tea.KeyCtrlS, "Tab": tea.KeyTab, "F2": tea.KeyF2, "F4": tea.KeyF4, "F5": tea.KeyF5, "F6": tea.KeyF6, "F7": tea.KeyF7, "F8": tea.KeyF8}
			if key, ok := keys[label]; ok {
				return tea.KeyMsg{Type: key}, true
			}
			switch label {
			case "N", "E", "/", "?", "Y", "D", "q", "y", "p", "a", "r", "d":
				return tea.KeyMsg{Type: tea.KeyRunes, Runes: []rune{[]rune(strings.ToLower(label))[0]}}, true
			}
		}
		offset = end + 3
	}
	return tea.KeyMsg{}, false
}

func (last *clickState) double(now time.Time, panel, row int) bool {
	if !last.at.IsZero() && last.panel == panel && last.row == row && now.Sub(last.at) <= 450*time.Millisecond {
		*last = clickState{}
		return true
	}
	*last = clickState{at: now, panel: panel, row: row}
	return false
}
func mouseClickMatches(event tea.MouseMsg) bool {
	return event.Action == tea.MouseActionPress && (event.Button == tea.MouseButtonLeft || event.Button == tea.MouseButtonRight || event.Type == tea.MouseLeft || event.Type == tea.MouseRight)
}
