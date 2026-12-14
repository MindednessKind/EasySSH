package main

import (
	"context"
	"errors"
	"fmt"
	"github.com/charmbracelet/bubbles/textinput"
	tea "github.com/charmbracelet/bubbletea"
	"os"
	"path"
	"path/filepath"
	"strings"
	"time"
)

type panel struct {
	store  storage
	dir    string
	items  []entry
	marked map[string]bool
	pos    int
	query  string
	anchor int
}

func (pane *panel) load(dir string) error {
	items, err := pane.store.list(dir)
	if err != nil {
		return err
	}
	if dir != pane.dir {
		pane.pos = min(1, len(items))
		pane.query = ""
	}
	pane.anchor = 0
	pane.dir = dir
	pane.items = append([]entry{{name: "..", dir: true}}, items...)
	pane.pos = min(pane.pos, len(items))
	pane.marked = map[string]bool{}
	return nil
}
func (pane *panel) selection() []entry {
	var result []entry
	for index, item := range pane.items {
		if index > 0 && (pane.marked[item.name] || len(pane.marked) == 0 && index == pane.pos) {
			result = append(result, item)
		}
	}
	return result
}

type browser struct {
	clip                  *fileClip
	confirm               *fileClip
	goPrefix              bool
	panels                [2]panel
	active, width, height int
	title, mode, notice   string
	serverIP              string
	field                 textinput.Model
	dropped               []string
	pending               string
	sequence              int
	lastClick             clickState
	job                   *transfer
	stop                  context.CancelFunc
}

func browse(host Host, remote storage, home string) error {
	return browseDrop(host, remote, home, nil)
}
func browseDrop(host Host, remote storage, home string, drop []string) error {
	local := host.Local
	var err error
	if local == "" {
		local, err = os.UserHomeDir()
	} else {
		local, err = filepath.Abs(local)
	}
	if err != nil {
		return err
	}
	if path.IsAbs(host.Remote) {
		home = host.Remote
	} else {
		home = path.Join(home, host.Remote)
	}
	app := &browser{title: host.Name + "  /  " + host.Protocol, serverIP: serverIP(host), width: 80, height: 24}
	app.panels[1].store = remote
	if err = app.panels[0].load(local); err != nil {
		return err
	}
	if err = app.panels[1].load(home); err != nil {
		return err
	}
	if len(drop) > 0 {
		app.prepareDrop(drop)
	}
	_, err = tea.NewProgram(app, tea.WithAltScreen(), mouseProgram()).Run()
	return err
}
func (app *browser) Init() tea.Cmd { return nil }

type finished struct{ err error }
type tick struct{}

func pulse() tea.Cmd {
	return tea.Tick(120*time.Millisecond, func(time.Time) tea.Msg { return tick{} })
}
func (app *browser) refresh(err error) {
	for index := range app.panels {
		pane := &app.panels[index]
		err = errors.Join(err, pane.load(pane.dir))
	}
	app.notice = "已完成"
	if err != nil {
		app.notice = clean(err.Error())
	}
}
func (app *browser) start(overwrite bool) tea.Cmd {
	if overwrite {
		return app.paste(app.confirm, true)
	}
	return app.paste(app.capture(), false)
}
func (app *browser) paste(source *fileClip, overwrite bool) tea.Cmd {
	app.confirm = nil
	if source == nil {
		return nil
	}
	dest := app.panels[1-source.side]
	items := source.items
	if len(items) == 0 {
		return nil
	}
	if !overwrite {
		for _, item := range items {
			for _, other := range dest.items {
				if strings.EqualFold(item.name, other.name) {
					app.mode = "覆盖"
					app.confirm = source
					app.notice = "Y 确认 / Esc 取消  ·  合并目录并覆盖所有同名文件？"
					return nil
				}
			}
		}
	}
	ctx, stop := context.WithCancel(context.Background())
	job := &transfer{ctx: ctx, from: source.store, to: dest.store, overwrite: overwrite}
	app.stop = stop
	app.job = job
	return tea.Batch(pulse(), func() tea.Msg { return finished{job.copy(source.dir, dest.dir, items, 0)} })
}
func (app *browser) apply(value string) error {
	pane := &app.panels[app.active]
	store := pane.store
	if app.mode == "路径" {
		if store.local() && filepath.IsAbs(value) || !store.local() && path.IsAbs(value) {
			return pane.load(value)
		}
		return pane.load(store.join(pane.dir, value))
	}
	if app.mode == "新建" && strings.HasSuffix(value, "/") {
		app.mode = "新建目录"
		value = strings.TrimSuffix(value, "/")
	}
	if !safeName(value) {
		return errors.New("文件名无效")
	}
	for _, item := range pane.items {
		if strings.EqualFold(item.name, value) {
			return errors.New("名称已存在")
		}
	}
	target := store.join(pane.dir, value)
	if app.mode == "新建" {
		return store.write(target, strings.NewReader(""))
	}
	if app.mode == "新建目录" {
		return store.mkdir(target)
	}
	return store.rename(store.join(pane.dir, pane.items[pane.pos].name), target)
}
func (app *browser) Update(msg tea.Msg) (tea.Model, tea.Cmd) {
	switch event := msg.(type) {
	case dropReady:
		if int(event) == app.sequence && app.pending != "" {
			text := app.pending
			paths := dropPaths(text)
			app.pending = ""
			if len(text) == 1 && text[0] >= 'A' && text[0] <= 'Z' {
				return app.command(text)
			}
			if len(paths) > 0 {
				app.prepareDrop(paths)
			} else {
				app.notice = "无法识别本地路径，请从资源管理器拖入文件"
			}
		}
		return app, nil
	case tea.WindowSizeMsg:
		app.width, app.height = event.Width, event.Height
		return app, nil
	case tick:
		if app.job != nil {
			return app, pulse()
		}
		return app, nil
	case finished:
		app.stop()
		app.job = nil
		app.refresh(event.err)
		return app, nil
	}
	if event, ok := msg.(tea.MouseMsg); ok {
		msg = app.lastClick.normalize(event)
	}
	if _, ok := msg.(tea.KeyMsg); ok {
		app.lastClick = clickState{}
	}
	if mouse, ok := click(msg); ok {
		if app.mode == "帮助" {
			app.mode = ""
			return app, nil
		}
		if mouse.Y == app.height-1 && mouseClickMatches(mouse) {
			if action, hit := toolbarKey(app.View(), mouse); hit {
				return app.Update(action)
			}
		}
		if app.job != nil || app.mode != "" || app.pending != "" {
			return app, nil
		}
		if mouse.Type == tea.MouseRelease || mouse.Action == tea.MouseActionRelease {
			return app, nil
		}
		panelIndex := app.active
		if app.width >= 70 {
			middle := (app.width - 3) / 2
			if mouse.X == middle {
				return app, nil
			}
			panelIndex = 0
			if mouse.X > middle {
				panelIndex = 1
			}
		}
		if mouse.Button == tea.MouseButtonWheelUp || mouse.Type == tea.MouseWheelUp {
			app.active = panelIndex
			pane := &app.panels[panelIndex]
			pane.pos = max(0, pane.pos-3)
			app.panels[panelIndex].pos = pane.pos
			return app, nil
		}
		if mouse.Button == tea.MouseButtonWheelDown || mouse.Type == tea.MouseWheelDown {
			app.active = panelIndex
			app.panels[panelIndex].pos = min(len(app.panels[panelIndex].items)-1, app.panels[panelIndex].pos+3)
			return app, nil
		}
		if mouse.Y == 3 {
			app.active = panelIndex
			return app, nil
		}
		if mouseClickMatches(mouse) && mouse.Y >= 5 && mouse.Y < app.height-3 {
			pane := &app.panels[panelIndex]
			count := max(1, app.height-8)
			row := max(0, pane.pos-count+1) + mouse.Y - 5
			if row >= 0 && row < len(pane.items) {
				app.active = panelIndex
				pane.pos = row
				item := pane.items[row]
				if rightClick(mouse) || mouse.Ctrl {
					app.lastClick = clickState{}
					if row > 0 {
						if pane.marked[item.name] {
							delete(pane.marked, item.name)
						} else {
							pane.marked[item.name] = true
						}
					}
					return app, nil
				}
				if app.lastClick.double(time.Now(), panelIndex, row) && !item.blocked {
					if item.dir {
						return app.Update(tea.KeyMsg{Type: tea.KeyEnter})
					}
					clear(pane.marked)
					return app, app.start(false)
				}
			}
			return app, nil
		}
		return app, nil
	}
	event, ok := msg.(tea.KeyMsg)
	key := ""
	if ok {
		key = event.String()
	}
	if app.job != nil {
		if key == "esc" || key == "ctrl+c" {
			app.stop()
		}
		return app, nil
	}
	pane := &app.panels[app.active]
	if app.mode == "帮助" {
		if ok {
			app.mode = ""
		}
		return app, nil
	}
	if app.mode == "" && ok && app.pending != "" && len(app.pending) == 1 && app.pending[0] >= 'A' && app.pending[0] <= 'Z' && !strings.HasPrefix(key, ":") {
		prefix := app.pending
		app.pending = ""
		app.command(prefix)
	}
	if app.mode == "" && ok && (event.Type == tea.KeyRunes && (event.Paste || app.pending != "" || strings.HasPrefix(key, `"`) || strings.HasPrefix(key, "'") || len(key) == 1 && key[0] >= 'A' && key[0] <= 'Z' || len(key) > 1 && key[1] == ':') || app.pending != "" && key == " ") {
		return app, app.collectDrop(event)
	}
	if app.pending != "" && ok {
		app.pending = ""
		return app, nil
	}
	if key == "esc" || key == "ctrl+c" {
		if app.mode == "" {
			app.goPrefix = false
			pane.anchor = 0
			clear(pane.marked)
			pane.query = ""
			app.notice = ""
			return app, nil
		}
		app.confirm = nil
		app.mode = ""
		app.notice = ""
		return app, nil
	}
	if app.mode == "删除" || app.mode == "覆盖" {
		if !ok {
			return app, nil
		}
		action := app.mode
		app.mode = ""
		app.notice = ""
		if strings.EqualFold(key, "y") {
			if action == "覆盖" {
				return app, app.start(true)
			}
			var err error
			for _, file := range pane.selection() {
				if file.blocked {
					err = errors.New("无法删除链接或不兼容文件名")
					break
				}
				err = pane.store.remove(pane.store.join(pane.dir, file.name), file.dir)
				if err != nil {
					break
				}
			}
			app.refresh(err)
		}
		app.confirm = nil
		return app, nil
	}
	if app.mode != "" {
		if key == "enter" {
			if app.mode == "查找" {
				pane.query = app.field.Value()
				app.mode = ""
				app.find(1)
				return app, nil
			}
			if app.mode == "上传至" {
				return app, app.upload()
			}
			err := app.apply(app.field.Value())
			app.mode = ""
			app.refresh(err)
			return app, nil
		}
		var cmd tea.Cmd
		app.field, cmd = app.field.Update(msg)
		return app, cmd
	}
	if !ok {
		return app, nil
	}
	return app.command(key)
}
func (app *browser) command(key string) (tea.Model, tea.Cmd) {
	pane := &app.panels[app.active]
	item := pane.items[pane.pos]
	app.notice = ""
	if app.goPrefix {
		app.goPrefix = false
		if key == "g" {
			key = "gg"
		}
	}
	switch key {
	case "q", "Q":
		return app, tea.Quit
	case "?", "~":
		app.mode = "帮助"
	case "tab", "[", "]":
		app.active = 1 - app.active
	case "g":
		app.goPrefix = true
		app.notice = "g … 再按 g 到首项"
	case "gg", "home":
		pane.move(1)
	case "G", "end":
		pane.move(len(pane.items) - 1)
	case "up", "k":
		pane.move(pane.pos - 1)
	case "down", "j":
		pane.move(pane.pos + 1)
	case "ctrl+u", "pgup":
		pane.move(pane.pos - max(1, (app.height-8)/2))
	case "ctrl+d", "pgdown":
		pane.move(pane.pos + max(1, (app.height-8)/2))
	case "enter", "backspace", "h", "l", "left", "right":
		parent := key == "backspace" || key == "h" || key == "left"
		if parent {
			item = pane.items[0]
		}
		if pane.pos == 0 && !parent && key != "enter" {
			return app, nil
		}
		if item.dir && !item.blocked {
			old := pane.dir
			if err := pane.load(pane.store.join(pane.dir, item.name)); err != nil {
				app.notice = clean(err.Error())
			} else if item.name == ".." {
				for index, child := range pane.items {
					if pane.store.join(pane.dir, child.name) == old {
						pane.pos = index
						break
					}
				}
			}
		}
	case "v":
		if pane.anchor != 0 {
			pane.anchor = 0
		} else if pane.pos > 0 {
			pane.anchor = pane.pos
			pane.move(pane.pos)
		}
	case "ctrl+a", "ctrl+r":
		pane.anchor = 0
		for _, file := range pane.items[1:] {
			if key == "ctrl+r" && pane.marked[file.name] {
				delete(pane.marked, file.name)
			} else {
				pane.marked[file.name] = true
			}
		}
	case "y":
		app.clip = app.capture()
		pane.anchor = 0
		clear(pane.marked)
	case "p", "P":
		if app.clip == nil {
			app.notice = "先按 y 复制"
		} else if app.clip.side == app.active {
			app.notice = "按 Tab 切换到目标面板，再按 p"
		} else {
			return app, app.paste(app.clip, false)
		}
	case "Y", "X":
		app.clip = nil
	case "/", "f":
		app.mode = "查找"
		app.field = input("")
	case "n":
		app.find(1)
	case "N":
		app.find(-1)
	case "a":
		app.mode = "新建"
		app.field = input("")
		app.notice = "名称末尾加 / 创建目录"
	case " ":
		pane.anchor = 0
		if pane.pos > 0 {
			if pane.marked[item.name] {
				delete(pane.marked, item.name)
			} else {
				pane.marked[item.name] = true
			}
			pane.pos = min(len(pane.items)-1, pane.pos+1)
		}
	case "f9":
		app.refresh(nil)
	case "ctrl+l":
		app.mode = "路径"
		app.field = input(pane.dir)
	case "f5":
		return app, app.start(false)
	case "f6", "r":
		if pane.pos > 0 && !item.blocked {
			app.mode = "重命名"
			app.field = input(item.name)
		}
	case "f7":
		app.mode = "新建目录"
		app.field = input("")
	case "f8", "d", "D":
		if count := len(pane.selection()); count > 0 {
			app.mode = "删除"
			app.notice = fmt.Sprintf("Y 确认 / Esc 取消  ·  永久删除所选 %d 项？仅支持空目录", count)
		}
	}
	return app, nil
}
func sizeText(size int64) string {
	value := float64(size)
	for _, unit := range []string{"B", "KB", "MB", "GB", "TB"} {
		if value < 1024 || unit == "TB" {
			return fmt.Sprintf("%.3g %s", value, unit)
		}
		value /= 1024
	}
	return ""
}
func (pane panel) render(active bool, width, count int) []string {
	title := "远程  "
	if pane.store.local() {
		title = "本地  "
	}
	title = fit(" "+title+clean(pane.dir), width)
	if active {
		title = accent.Render(title)
	}
	lines := []string{title, dim.Render(strings.Repeat("─", width))}
	start := max(0, pane.pos-count+1)
	for offset := 0; offset < count; offset++ {
		index := start + offset
		row := ""
		if index < len(pane.items) {
			file := pane.items[index]
			prefix := "  "
			if pane.marked[file.name] {
				prefix = "+ "
			}
			name := clean(file.name)
			size := sizeText(file.size)
			if file.dir {
				name += "/"
				size = ""
			}
			if file.blocked {
				size = "不可用"
			}
			row = prefix + fit(name, width-13) + " " + size
		}
		row = fit(row, width)
		if active && index == pane.pos {
			row = selected.Render(row)
		}
		lines = append(lines, row)
	}
	return lines
}
func (app *browser) View() string {
	if app.mode == "帮助" {
		return frame([]string{"", accent.Render("  文件管理 · 按任意键返回"), "", "  h 上层   j 下移   k 上移   l 进入   gg 首项   G 末项", "  Ctrl+U/D 半页   Tab 或 [ ] 切换面板   Ctrl+L 路径", "  Space 标记   v 范围选择   Ctrl+A 全选   Ctrl+R 反选", "  y 复制   p 粘贴到当前面板   Y 取消复制   F5 直接传输", "  / 查找   n 下一个   N 上一个   F9 刷新", "  a 新建（目录以 / 结尾）   r 重命名   d 永久删除（需确认）", "  Esc 取消   q 返回会话"}, app.width, app.height)
	}
	lines := []string{" " + accent.Render("EasySSH") + dim.Render("  /  "+app.title), "  ● CONNECTED    IP " + clean(app.serverIP) + "    单击选择 · 双击打开 · 滚轮浏览", ""}
	width := max(16, app.width-2)
	count := max(1, app.height-8)
	if width < 68 {
		lines = append(lines, app.panels[app.active].render(true, width, count)...)
	} else {
		left := app.panels[0].render(app.active == 0, (width-1)/2, count)
		right := app.panels[1].render(app.active == 1, (width-1)/2, count)
		for index, line := range left {
			lines = append(lines, line+dim.Render("│")+right[index])
		}
	}
	status := warning.Render(app.notice)
	hint := "q 返回   Tab 切换   y 复制   p 粘贴   a 新建   r 改名   d 删除   ? 帮助"
	if app.notice == "" {
		pane := app.panels[app.active]
		status = dim.Render("h 上层 · j/k 移动 · l 进入 · / 查找")
		if app.clip != nil {
			status = accent.Render(fmt.Sprintf("已复制 %d 项 · %s · p 粘贴", len(app.clip.items), clean(app.clip.dir)))
		}
		if len(pane.marked) > 0 {
			status = accent.Render(fmt.Sprintf("已选 %d 项  ", len(pane.marked))) + status
		}
	}
	if app.job != nil {
		hint = "Esc 取消传输"
		status = "准备传输…"
		if meter := app.job.current.Load(); meter != nil {
			written := meter.written.Load()
			percent := min(100, int(float64(written)*100/float64(max(1, meter.total))))
			speed := sizeText(int64(float64(written) / max(0.001, time.Since(meter.start).Seconds())))
			status = accent.Render(fmt.Sprintf("%3d%%  %s/s  ", percent, speed)) + meter.name
		}
		if app.job.ctx.Err() != nil {
			status = "正在取消…"
		}
	} else if app.mode == "删除" || app.mode == "覆盖" {
		hint = "Esc 取消   Y 确认"
	} else if app.mode != "" {
		app.field.Width = max(5, width-14)
		status = app.mode + "  " + app.field.View()
		if app.mode == "新建" {
			status = "新建（目录加 /）  " + app.field.View()
		}
		hint = "Esc 取消   Enter 确认"
		if app.mode == "上传至" {
			hint = "Esc 取消   Enter 上传 · 不覆盖"
			lines[1] = fmt.Sprintf(" %d 项  %s", len(app.dropped), strings.Join(app.dropped, "  "))
		}
	}
	return frame(append(lines, "", " "+status, " "+dim.Render(hint)), app.width, app.height)
}
