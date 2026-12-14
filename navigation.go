package main

import "strings"

type fileClip struct {
	side  int
	store storage
	dir   string
	items []entry
}

func (app *browser) capture() *fileClip {
	pane := app.panels[app.active]
	items := pane.selection()
	if len(items) == 0 {
		return nil
	}
	return &fileClip{app.active, pane.store, pane.dir, items}
}

func (pane *panel) move(target int) {
	pane.pos = min(len(pane.items)-1, max(1, target))
	if pane.anchor == 0 {
		return
	}
	clear(pane.marked)
	for index := min(pane.anchor, pane.pos); index <= max(pane.anchor, pane.pos); index++ {
		pane.marked[pane.items[index].name] = true
	}
}

func (app *browser) find(direction int) {
	pane := &app.panels[app.active]
	app.notice = ""
	if pane.query == "" {
		return
	}
	count := len(pane.items) - 1
	for step := 1; step <= count; step++ {
		index := 1 + (pane.pos-1+step*direction+2*count)%count
		if strings.Contains(strings.ToLower(pane.items[index].name), strings.ToLower(pane.query)) {
			pane.move(index)
			return
		}
	}
	app.notice = "未找到匹配项"
}
