package main

import (
	"fmt"
	"github.com/charmbracelet/bubbles/cursor"
	"github.com/charmbracelet/bubbles/textinput"
	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/lipgloss"
	"github.com/charmbracelet/x/ansi"
	"slices"
	"strings"
	"time"
)

var accent = lipgloss.NewStyle().Foreground(lipgloss.Color("6")).Bold(true)
var dim = lipgloss.NewStyle().Foreground(lipgloss.Color("8"))
var warning = lipgloss.NewStyle().Foreground(lipgloss.Color("3"))
var selected = lipgloss.NewStyle().Reverse(true)

func fit(value string, width int) string {
	width = max(1, width)
	value = ansi.Truncate(value, width, "…")
	return value + strings.Repeat(" ", max(0, width-ansi.StringWidth(value)))
}
func frame(lines []string, width, height int) string {
	for index, line := range lines {
		lines[index] = ansi.Truncate(line, max(1, width), "…")
	}
	return strings.Join(lines[:min(len(lines), max(1, height))], "\n")
}
func input(value string) textinput.Model {
	field := textinput.New()
	field.Prompt = ""
	field.Cursor.SetMode(cursor.CursorStatic)
	field.SetValue(value)
	field.Focus()
	return field
}

type manager struct {
	hosts                              []Host
	settings                           struct{ Last string }
	width, height, pos, editing, focus int
	mode, notice, action, query        string
	fields                             []textinput.Model
	search                             textinput.Model
	lastClick                          clickState
}

func (app *manager) Init() tea.Cmd { return nil }
func (app *manager) visible() []int {
	var result []int
	for _, star := range []bool{true, false} {
		for index, host := range app.hosts {
			if host.Favorite == star && strings.Contains(strings.ToLower(host.Name+" "+host.target()), strings.ToLower(app.query)) {
				result = append(result, index)
			}
		}
	}
	return result
}
func (app *manager) current() int {
	list := app.visible()
	if len(list) == 0 {
		return -1
	}
	return list[min(app.pos, len(list)-1)]
}
func (app *manager) edit(index int) {
	host := Host{Protocol: "SSH", Port: "22", Auth: "agent"}
	if index >= 0 {
		host = app.hosts[index]
	}
	app.editing = index
	app.mode = "edit"
	app.focus = 0
	app.fields = nil
	if host.Auth == "" {
		host.Auth = "agent"
	}
	for _, value := range []string{host.Name, host.Protocol, host.Host, host.Port, host.User, host.Auth, host.Key, host.Item, host.Local, host.Remote, host.Proxy, host.ProxyAddr} {
		app.fields = append(app.fields, input(value))
	}
}
func (app *manager) rows() []int {
	rows := []int{0, 1, 2, 3, 4, 5}
	switch app.fields[5].Value() {
	case "key", "agent":
		rows = append(rows, 6)
	case "bw":
		rows = append(rows, 7)
	}
	if app.fields[1].Value() != "Telnet" {
		rows = append(rows, 8, 9)
	} else {
		rows = rows[:4]
	}
	rows = append(rows, 10)
	if app.fields[10].Value() != "" {
		rows = append(rows, 11)
	}
	return rows
}
func (app *manager) commit(hosts []Host, index int) {
	if err := save(config("connections.json"), hosts); err != nil {
		app.notice = clean(err.Error())
		return
	}
	app.hosts = hosts
	app.mode = ""
	list := app.visible()
	if index >= 0 && !slices.Contains(list, index) {
		app.query = ""
		list = app.visible()
	}
	if index >= 0 {
		app.pos = slices.Index(list, index)
	} else {
		app.pos = max(0, min(app.pos, len(list)-1))
	}
	app.notice = "已保存"
}
func (app *manager) submit(confirm bool) {
	var host Host
	for index, target := range []*string{&host.Name, &host.Protocol, &host.Host, &host.Port, &host.User, &host.Auth, &host.Key, &host.Item, &host.Local, &host.Remote, &host.Proxy, &host.ProxyAddr} {
		if slices.Contains(app.rows(), index) {
			*target = strings.TrimSpace(app.fields[index].Value())
		}
	}
	if err := host.valid(); err != nil {
		app.notice = err.Error()
		return
	}
	hosts := slices.Clone(app.hosts)
	index := app.editing
	if index < 0 {
		index = len(hosts)
		hosts = append(hosts, host)
	} else {
		old := hosts[index]
		host.Favorite = old.Favorite
		hosts[index] = host
	}
	if !confirm && host.Auth == "bw" {
		app.mode = "bind"
		app.notice = "绑定到 " + host.target() + " ？ Y 确认 / Esc 返回"
		return
	}
	app.commit(hosts, index)
}
func cycle(field *textinput.Model, values []string, step int) {
	field.SetValue(values[(slices.Index(values, field.Value())+len(values)+step)%len(values)])
}
func (app *manager) form(msg tea.Msg, key string) tea.Cmd {
	rows := app.rows()
	index := rows[app.focus]
	fields := app.fields
	field := &fields[index]
	switch key {
	case "esc":
		app.mode = ""
	case "ctrl+s":
		app.submit(false)
	case "tab", "down", "enter":
		app.focus = (app.focus + 1) % len(rows)
	case "up", "shift+tab":
		app.focus = (app.focus + len(rows) - 1) % len(rows)
	case "f2":
		if fields[5].Value() == "bw" && fields[1].Value() != "Telnet" {
			app.action = "pick"
			return tea.Quit
		}
	default:
		if index == 1 || index == 5 || index == 10 {
			if key != "left" && key != "right" && key != " " {
				return nil
			}
			step := 1
			if key == "left" {
				step = -1
			}
			if index == 10 {
				cycle(field, proxies, step)
			} else if index == 1 {
				cycle(field, protocols, step)
				fields[3].SetValue(port(field.Value()))
				if field.Value() == "FTP" && slices.Index(methods, fields[5].Value()) < 2 {
					fields[5].SetValue("password")
				}
			} else {
				choices := methods
				if fields[1].Value() == "FTP" {
					choices = methods[2:]
				}
				cycle(field, choices, step)
				fields[6].Reset()
			}
		} else {
			var cmd tea.Cmd
			*field, cmd = field.Update(msg)
			return cmd
		}
	}
	return nil
}
func (app *manager) Update(msg tea.Msg) (tea.Model, tea.Cmd) {
	if size, ok := msg.(tea.WindowSizeMsg); ok {
		app.width, app.height = size.Width, size.Height
		return app, nil
	}
	key := ""
	if event, ok := msg.(tea.KeyMsg); ok {
		app.lastClick = clickState{}
		key = event.String()
		app.notice = ""
	}
	if key == "ctrl+c" {
		return app, tea.Quit
	}
	if event, ok := msg.(tea.MouseMsg); ok {
		msg = app.lastClick.normalize(event)
	}
	if mouse, ok := click(msg); ok {
		if app.mode == "help" {
			app.mode = ""
			return app, nil
		}
		if mouseClickMatches(mouse) {
			if action, hit := toolbarKey(app.View(), mouse); hit {
				return app.Update(action)
			}
		}
		if app.mode != "" && app.mode != "edit" {
			return app, nil
		}
		if app.mode == "edit" && tea.MouseEvent(mouse).IsWheel() {
			if mouse.Button == tea.MouseButtonWheelUp {
				app.focus = max(0, app.focus-1)
			} else if mouse.Button == tea.MouseButtonWheelDown {
				app.focus = min(len(app.rows())-1, app.focus+1)
			}
			return app, nil
		}
		if mouse.Type == tea.MouseRelease || mouse.Action == tea.MouseActionRelease {
			return app, nil
		}
		if mouse.Type == tea.MouseWheelUp || mouse.Button == tea.MouseButtonWheelUp {
			app.pos = max(0, app.pos-3)
			return app, nil
		}
		if mouse.Type == tea.MouseWheelDown || mouse.Button == tea.MouseButtonWheelDown {
			app.pos = min(max(0, len(app.visible())-1), app.pos+3)
			return app, nil
		}
		if app.mode == "edit" {
			if mouse.Y < 4 || mouse.Y >= app.height-3 {
				return app, nil
			}
			rows := app.rows()
			start := max(0, app.focus-max(1, app.height-7)+1)
			row := mouse.Y - 4 + start
			if row >= 0 && row < len(rows) {
				app.focus = row
				if rows[row] == 1 || rows[row] == 5 || rows[row] == 10 {
					if mouse.X < 16 {
						return app, nil
					}
					if mouse.X < 18 {
						return app.Update(tea.KeyMsg{Type: tea.KeyLeft})
					}
					return app.Update(tea.KeyMsg{Type: tea.KeyRight})
				} else {
					app.fields[rows[row]].CursorEnd()
				}
			}
			return app, nil
		}
		list := app.visible()
		row := mouse.Y - 5
		count := max(1, app.height-8)
		index := max(0, app.pos-count+1) + row
		if mouseClickMatches(mouse) && row < count && row >= 0 && index < len(list) {
			app.pos = index
			if rightClick(mouse) {
				app.edit(list[index])
				return app, nil
			}
			if app.lastClick.double(time.Now(), 0, list[index]) {
				return app.Update(tea.KeyMsg{Type: tea.KeyEnter})
			}
		}
		return app, nil
	}
	index := app.current()
	switch app.mode {
	case "edit":
		return app, app.form(msg, key)
	case "search":
		switch key {
		case "esc":
			app.mode = ""
			app.query = ""
		case "enter":
			app.mode = ""
		default:
			var cmd tea.Cmd
			app.search, cmd = app.search.Update(msg)
			app.query = app.search.Value()
			app.pos = 0
			return app, cmd
		}
	case "bind":
		if key != "" {
			app.mode = "edit"
			if strings.EqualFold(key, "y") {
				app.submit(true)
			}
		}
	case "help":
		if key != "" {
			app.mode = ""
		}
	case "delete":
		if key != "" {
			app.mode = ""
			if strings.EqualFold(key, "y") {
				app.commit(slices.Delete(slices.Clone(app.hosts), index, index+1), -1)
			}
		}
	default:
		switch strings.ToLower(key) {
		case "q":
			return app, tea.Quit
		case "n":
			app.edit(-1)
		case "?":
			app.mode = "help"
		case "/":
			app.mode = "search"
			app.search = input(app.query)
		case "esc":
			app.query = ""
			app.pos = 0
		case "up":
			app.pos = max(0, app.pos-1)
		case "down":
			app.pos = max(0, min(app.pos+1, len(app.visible())-1))
		default:
			if index >= 0 {
				switch strings.ToLower(key) {
				case "e":
					app.edit(index)
				case "d":
					app.mode = "delete"
				case " ":
					hosts := slices.Clone(app.hosts)
					hosts[index].Favorite = !hosts[index].Favorite
					app.commit(hosts, index)
				case "enter", "f4":
					host := app.hosts[index]
					if key == "f4" && host.Protocol == "Telnet" {
						app.notice = "Telnet 没有文件通道，请使用 SFTP 或 FTP 连接"
						break
					}
					if err := host.valid(); err != nil {
						app.notice = err.Error()
						break
					}
					app.settings.Last = host.target()
					if err := save(config("settings.json"), app.settings); err != nil {
						app.notice = clean(err.Error())
						break
					}
					app.action = "connect"
					if key == "f4" {
						app.action = "files"
					}
					return app, tea.Quit
				}
			}
		}
	}
	return app, nil
}
func (app *manager) View() string {
	width := max(10, app.width-4)
	title := accent.Render("EasySSH")
	lines := []string{"", "  " + title, ""}
	hint := "N 新建   E 编辑   F4 文件   / 搜索   D 删除   ? 帮助   双击连接"
	notice := app.notice
	switch app.mode {
	case "edit", "bind":
		heading := "新建连接"
		if app.editing >= 0 {
			heading = "编辑连接"
		}
		lines[1] += dim.Render("  /  " + heading)
		labels := []string{"名称", "协议", "主机", "端口", "用户名", "认证方式", "私钥路径", "条目 ID", "本地目录", "远程目录", "代理", "代理地址"}
		rows := app.rows()
		hint = "Tab 切换   ←→ 选择   Ctrl+S 保存   Esc 取消"
		if app.fields[5].Value() == "agent" {
			labels[6] = "指纹 (选填)"
		}
		if app.fields[1].Value() == "Telnet" {
			hint = "明文 · 交互登录   " + hint
		} else if app.fields[5].Value() == "bw" {
			hint = "F2 搜索 Bitwarden   " + hint
		}
		count := max(1, app.height-7)
		start := max(0, app.focus-count+1)
		lines = append(lines, "  点击字段编辑 · 点击选项左右切换")
		for offset, index := range rows[start:min(len(rows), start+count)] {
			field := &app.fields[index]
			field.Width = max(4, width-16)
			value := clean(field.Value())
			label := fit(labels[index], 14)
			active := offset+start == app.focus
			if index == 1 || index == 5 || index == 10 {
				if index == 10 && value == "" {
					value = "直连"
				}
				if index == 5 {
					if choice := slices.Index(methods, value); choice >= 0 {
						value = []string{"Bitwarden / SSH Agent", "本地私钥", "临时密码", "Bitwarden 密码"}[choice]
					}
				}
				value = "‹ " + value + " ›"
			} else if active {
				value = field.View()
			}
			prefix := "  "
			if active {
				prefix = "› "
				label = accent.Render(label)
			}
			lines = append(lines, prefix+label+value)
		}
	case "help":
		lines = append(lines, "  F4      文件管理（列表或 SSH 内） · 拖入文件上传")
		lines = append(lines, "  Enter   连接        /       搜索（Enter 应用）", "  N       新建        E       编辑", "  Space   收藏        D       删除", "  Esc     清除搜索    Q       退出", "", "  文件管理", "  hjkl    导航        Space   多选", "  y       复制        Tab     切换面板   p 粘贴", "  a       新建        r       改名       d 删除", "  Esc     取消        q       返回       ? 帮助")
		hint = "按任意键返回"
	default:
		list := app.visible()
		total := fmt.Sprintf("%d 个连接", len(list))
		lines[1] = "  " + fit(title, max(8, width-ansi.StringWidth(total))) + dim.Render(total)
		if app.mode == "search" {
			app.search.Width = width - 4
			lines[2] = "  / " + app.search.View()
			hint = "Enter 应用   Esc 清空"
		} else if app.query != "" {
			lines[2] = "  / " + clean(app.query)
		}
		column := max(9, min(26, width/3))
		lines = append(lines, dim.Render("   "+fit("名称", column)+"协议    地址"), dim.Render("  "+strings.Repeat("─", width)))
		if len(list) == 0 {
			message := "没有匹配项，按 Esc 清除搜索"
			if len(app.hosts) == 0 {
				message = "按 N 添加第一个连接"
			}
			lines = append(lines, "", "   "+message)
		}
		count := max(1, app.height-8)
		start := max(0, app.pos-count+1)
		for offset, index := range list[start:min(len(list), start+count)] {
			host := app.hosts[index]
			name := host.Name
			if host.Favorite {
				name = "★ " + name
			}
			address := host.Host
			if host.Port != port(host.Protocol) {
				address = host.address()
			}
			proto := fit(clean(host.Protocol), 8)
			active := offset+start == app.pos
			if !active {
				proto = accent.Render(proto)
			}
			row := fit(clean(name), column-1) + " " + proto + clean(host.display(address))
			if host.Proxy != "" {
				row += "  · " + clean(host.Proxy)
			}
			if active {
				row = selected.Render(fit(" › "+row, width+2))
			} else {
				row = "   " + row
			}
			lines = append(lines, row)
		}
		if app.mode == "delete" {
			notice = "删除「" + clean(app.hosts[app.current()].Name) + "」？"
		}
	}
	if app.mode == "bind" || app.mode == "delete" {
		hint = "Esc 取消   Y 确认"
	}
	lines = append(lines, "", "  "+warning.Render(notice), "  "+dim.Render(hint))
	return frame(lines, app.width, app.height)
}
