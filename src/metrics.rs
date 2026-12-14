use super::*;
use std::collections::{BTreeMap, VecDeque};
use ui::*;

pub const SAMPLE: &str = r#"export LC_ALL=C
head -1 /proc/uptime
head -1 /proc/stat
awk '/^MemTotal:|^MemAvailable:/{print $1,$2}' /proc/meminfo
awk 'NR>2{sub(":"," ");print "net",$1,$2,$10}' /proc/net/dev
if command -v nvidia-smi >/dev/null; then timeout 1 nvidia-smi --query-gpu=utilization.gpu --format=csv,noheader,nounits | awk '{print "gpu NVIDIA" NR,$1}'
elif command -v rocm-smi >/dev/null; then timeout 1 rocm-smi --showuse | awk '/GPU use/{print "gpu AMD" NR,$NF+0}'
elif command -v intel_gpu_top >/dev/null; then timeout 0.6 intel_gpu_top -s 200 -J -o - | awk '/"busy" *:/{if ($3+0>max) max=$3+0;seen=1} END{if(seen)print "gpu Intel",max+0}'
fi"#;

#[derive(Default)]
pub struct Metrics {
    previous: BTreeMap<String, (f64, f64)>,
    series: BTreeMap<String, VecDeque<(f64, f64)>>,
    time: f64,
}
impl Metrics {
    fn add(&mut self, key: String, value: f64) {
        let series = self.series.entry(key).or_default();
        series.push_back((self.time, value));
        while series.len() > 120
            || series
                .front()
                .is_some_and(|point| self.time - point.0 >= 120.)
        {
            series.pop_front();
        }
    }
    pub fn sample(&mut self, text: &str) -> Result<Vec<String>> {
        let mut lines = text.lines();
        let now = lines
            .next()
            .and_then(|line| line.split_whitespace().next())
            .context("需要 Linux /proc")?
            .parse::<f64>()?;
        let elapsed = now - self.time;
        self.time = now;
        let mut total = 0.;
        let mut available = None;
        let mut next = BTreeMap::new();
        let mut gpu = false;
        for line in lines {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            match fields.as_slice() {
                ["cpu", values @ ..] if values.len() >= 4 => {
                    let ticks = values
                        .iter()
                        .take(8)
                        .map(|value| value.parse::<f64>())
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    let all = ticks.iter().sum::<f64>();
                    let idle = ticks[3] + ticks.get(4).unwrap_or(&0.);
                    if let Some(&(old, wait)) = self.previous.get("cpu")
                        && all > old
                    {
                        self.add(
                            "CPU".into(),
                            (100. - 100. * (idle - wait) / (all - old)).clamp(0., 100.),
                        )
                    }
                    next.insert("cpu".into(), (all, idle));
                }
                ["MemTotal:", value] => total = value.parse::<f64>()?,
                ["MemAvailable:", value] => available = Some(value.parse::<f64>()?),
                ["net", device, rx, tx] => {
                    let pair = (rx.parse::<f64>()?, tx.parse::<f64>()?);
                    let key = format!("net:{device}");
                    if let Some(&(old_rx, old_tx)) = self.previous.get(&key)
                        && elapsed > 0.
                    {
                        for (label, delta) in [("↓", pair.0 - old_rx), ("↑", pair.1 - old_tx)] {
                            self.add(
                                format!("网卡 {device} {label}"),
                                delta.max(0.) / elapsed / 1024.,
                            )
                        }
                    }
                    next.insert(key, pair);
                }
                ["gpu", name, value] => {
                    if let Ok(percent) = value.parse::<f64>() {
                        gpu = true;
                        self.add(format!("GPU {name}"), percent)
                    }
                }
                _ => {}
            }
        }
        if let Some(free) = available
            && total > 0.
        {
            self.add("内存".into(), 100. * (1. - free / total))
        }
        self.previous = next;
        self.series
            .retain(|_, points| points.back().is_some_and(|point| point.0 == now));
        let mut rows = vec![format!(
            "每秒采样 · 最近 120 秒 · 内存总量 {:.2} GiB",
            total / 1048576.
        )];
        if !self.series.contains_key("CPU") {
            rows.push("CPU / 网卡 · 等待第二次采样".into())
        }
        if !gpu {
            rows.push("GPU 指标不可用 · 检查驱动、工具或权限".into())
        }
        for (name, points) in &self.series {
            let network = name.starts_with("网卡");
            let peak = if network {
                points.iter().map(|point| point.1).fold(1., f64::max)
            } else {
                100.
            };
            rows.push(format!(
                "{name}  {:.1} {}{}",
                points.back().unwrap().1,
                if network { "KiB/s" } else { "%" },
                if network {
                    format!(" · 峰值 {peak:.1}")
                } else {
                    String::new()
                }
            ));
        }
        Ok(rows)
    }
    pub fn draw(
        &self,
        frame: &mut Frame,
        mut area: Rect,
        visible: &[&String],
        pos: usize,
        cells: &mut Vec<(Rect, usize)>,
    ) {
        let mut charts = vec![];
        for (index, label) in visible.iter().enumerate() {
            if let Some((name, points)) = self
                .series
                .iter()
                .find(|(name, _)| label.starts_with(&format!("{name}  ")))
            {
                charts.push((index, label, name, points))
            } else if area.height > 0 {
                frame.render_widget(label.as_str().fg(DIM), row(area, 0));
                area.y += 1;
                area.height -= 1;
            }
        }
        if area.height == 0 || area.width < 2 {
            return;
        }
        let columns = if area.width >= 88 { 2 } else { 1 };
        let count = (area.height as usize / 6).clamp(1, 4);
        let selected = charts.iter().position(|entry| entry.0 == pos).unwrap_or(0);
        let start = (selected / columns + 1).saturating_sub(count) * columns;
        let width = area.width / columns as u16;
        let height = area.height / count as u16;
        for (offset, (index, label, name, points)) in charts
            .into_iter()
            .skip(start)
            .take(count * columns)
            .enumerate()
        {
            let tile = Rect::new(
                area.x + (offset % columns) as u16 * width,
                area.y + (offset / columns) as u16 * height,
                width,
                height,
            );
            cells.push((tile, index));
            let color = if name.starts_with("GPU") {
                Color::Magenta
            } else if name == "内存" {
                Color::Yellow
            } else if name.ends_with('↑') {
                Color::Green
            } else {
                ACCENT
            };
            let border = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(if index == pos { color } else { DIM })
                .title(format!(" {label} ").fg(color).bold());
            let inner = border.inner(tile);
            frame.render_widget(border, tile);
            let tile = inner;
            if tile.height < 2 || tile.width == 0 {
                continue;
            }
            let graph = Rect::new(tile.x, tile.y, tile.width, tile.height - 1);
            let peak = if name.starts_with("网卡") {
                points.iter().map(|point| point.1).fold(1., f64::max)
            } else {
                100.
            };
            let values = points
                .iter()
                .map(|(time, value)| {
                    (
                        (time - self.time).clamp(-120., 0.),
                        (value / peak).clamp(0., 1.),
                    )
                })
                .collect::<Vec<_>>();
            if appearance().line {
                use ratatui::widgets::{Axis, Chart, Dataset, GraphType};
                let dataset = Dataset::default()
                    .marker(ratatui::symbols::Marker::Braille)
                    .graph_type(GraphType::Line)
                    .style(Style::new().fg(color))
                    .data(&values);
                frame.render_widget(
                    Chart::new(vec![dataset])
                        .x_axis(Axis::default().bounds([-120., 0.]))
                        .y_axis(Axis::default().bounds([0., 1.])),
                    graph,
                );
            } else {
                let mut bars = vec![0; graph.width as usize];
                for (time, value) in values {
                    let column = ((time + 120.) / 120. * (graph.width - 1) as f64).round() as usize;
                    bars[column] = bars[column].max((value * 10000.).round() as u64)
                }
                frame.render_widget(
                    ratatui::widgets::Sparkline::default()
                        .data(&bars)
                        .max(10000)
                        .style(Style::new().fg(color)),
                    graph,
                );
            }
            let axis = row(tile, tile.height - 1);
            if axis.width >= 12 {
                let [left, right] =
                    Layout::horizontal([Constraint::Length(5), Constraint::Min(0)]).areas(axis);
                frame.render_widget("−120s".fg(DIM), left);
                frame.render_widget(Paragraph::new("现在  ").right_aligned().fg(DIM), right);
            }
        }
    }
}

#[test]
fn graph_modes() -> Result<()> {
    use ratatui::backend::TestBackend;
    let mut metrics = Metrics::default();
    let mut rows = Vec::new();
    for second in 1..=120 {
        rows = metrics.sample(&format!(
            "{second} 0\ncpu {second} 0 0 {second}\nMemTotal: 100\nMemAvailable: 25"
        ))?;
    }
    for line in [false, true] {
        apply_appearance(Appearance {
            line,
            bounce: false,
        });
        for width in [45, 100] {
            let mut screen = Terminal::new(TestBackend::new(width, 20))?;
            screen.draw(|frame| {
                metrics.draw(
                    frame,
                    frame.area(),
                    &rows.iter().collect::<Vec<_>>(),
                    0,
                    &mut vec![],
                )
            })?;
            let rendered = screen
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(rendered.contains("−120s") && rendered.replace(' ', "").contains("现在"));
            assert!(if line {
                rendered.chars().any(|ch| ('⠁'..='⣿').contains(&ch))
            } else {
                rendered.contains('█')
            });
        }
    }
    apply_appearance(Appearance::default());
    Ok(())
}
#[test]
fn deltas_and_window() -> Result<()> {
    let mut metrics = Metrics::default();
    for second in 1..=130 {
        let rows=metrics.sample(&format!("{second} 0\ncpu {second} 0 0 {second}\nMemTotal: 100\nMemAvailable: 25\nnet eth0 {} 0\nnet eth1 0 {}",second*1024,second*2048))?;
        assert!(rows.iter().any(|line| line.contains("GPU 指标不可用")));
    }
    assert_eq!(metrics.series["CPU"].len(), 120);
    for (name, value) in [
        ("CPU", 50.),
        ("内存", 75.),
        ("网卡 eth0 ↓", 1.),
        ("网卡 eth1 ↑", 2.),
    ] {
        assert_eq!(metrics.series[name][119].1, value)
    }
    Ok(())
}
