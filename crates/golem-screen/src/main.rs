//! `golem-screen`: ovládání oken Windows pro nástroje `screen_*` (docs/10 kap. 8). Běží jako
//! samostatný proces, aby zaseknutý program na druhé straně nezdržel démona.
//!
//! Na každý řádek JSON ze stdin odpoví jedním řádkem JSON; se zavřeným stdin skončí. Které aplikace
//! se smí ovládat, hlídá volající (`golem-tools::screen`).

#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod win;

#[cfg(windows)]
mod serve {
    use std::collections::HashMap;
    use std::io::{BufRead, Write};
    use std::path::{Path, PathBuf};

    use anyhow::{Context, Result, bail, ensure};
    use serde::Deserialize;
    use serde_json::{Value, json};

    use crate::{ui, win};

    /// Delší strana snímku pro model.
    const MAX_SIDE: u32 = 1568;

    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
    enum Request {
        Windows,
        Look {
            window: String,
            find: Option<String>,
            max: usize,
            image: Option<PathBuf>,
        },
        Click {
            window: String,
            r#ref: Option<String>,
            x: Option<f64>,
            y: Option<f64>,
            #[serde(default)]
            right: bool,
            #[serde(default)]
            double: bool,
        },
        Type {
            window: String,
            r#ref: Option<String>,
            text: String,
            append: Option<bool>,
            #[serde(default)]
            enter: bool,
        },
        Key {
            window: String,
            keys: String,
        },
        Scroll {
            window: String,
            r#ref: Option<String>,
            amount: i32,
        },
        Drag {
            window: String,
            points: Vec<(f64, f64)>,
        },
    }

    #[derive(Default)]
    struct Ids {
        by_window: HashMap<isize, String>,
        last: u32,
    }

    impl Ids {
        fn id(&mut self, hwnd: isize) -> String {
            let last = &mut self.last;
            self.by_window
                .entry(hwnd)
                .or_insert_with(|| {
                    *last += 1;
                    format!("w{last}")
                })
                .clone()
        }

        fn window(&self, id: &str) -> Result<isize> {
            let hwnd = self
                .by_window
                .iter()
                .find(|(_, i)| *i == id)
                .map(|(h, _)| *h);
            hwnd.filter(|h| win::exists(*h))
                .with_context(|| format!("okno {id} není otevřené"))
        }
    }

    /// Souřadnice 0–1000 podle šířky a výšky okna → obrazovka.
    fn place(hwnd: isize, x: f64, y: f64) -> Result<(i32, i32)> {
        ensure!(
            (0.0..=1000.0).contains(&x) && (0.0..=1000.0).contains(&y),
            "souřadnice jsou 0–1000 podle šířky a výšky okna"
        );
        let (left, top, w, h) = win::bounds(hwnd)?;
        let at = |start: i32, size: i32, v: f64| {
            start + (f64::from(size - 1) * v / 1000.0).round() as i32
        };
        Ok((at(left, w, x), at(top, h, y)))
    }

    /// Zmenší snímek průměrováním a uloží PNG.
    fn save(p: &win::Picture, out: &Path) -> Result<(u32, u32)> {
        let (w, h) = (p.width, p.height);
        let k = (f64::from(MAX_SIDE) / f64::from(w.max(h))).min(1.0);
        let (nw, nh) = (
            ((f64::from(w) * k) as u32).max(1),
            ((f64::from(h) * k) as u32).max(1),
        );
        let mut rgb = Vec::with_capacity((nw * nh * 3) as usize);
        for y in 0..nh {
            let (y0, y1) = (y * h / nh, ((y + 1) * h / nh).max(y * h / nh + 1));
            for x in 0..nw {
                let (x0, x1) = (x * w / nw, ((x + 1) * w / nw).max(x * w / nw + 1));
                let mut sum = [0u32; 3];
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let i = ((sy * w + sx) * 3) as usize;
                        for c in 0..3 {
                            sum[c] += u32::from(p.rgb[i + c]);
                        }
                    }
                }
                let n = (y1 - y0) * (x1 - x0);
                rgb.extend(sum.map(|s| (s / n) as u8));
            }
        }
        let file = std::io::BufWriter::new(std::fs::File::create(out)?);
        let mut enc = png::Encoder::new(file, nw, nh);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(&rgb)?;
        Ok((nw, nh))
    }

    fn handle(req: Request, ids: &mut Ids, ui: &mut ui::Ui) -> Result<Value> {
        Ok(match req {
            Request::Windows => {
                ids.by_window.retain(|h, _| win::exists(*h));
                let list: Vec<Value> = win::windows()
                    .into_iter()
                    .map(|w| json!({"id": ids.id(w.hwnd), "app": w.app, "pid": w.pid, "title": w.title, "minimized": w.minimized, "active": w.active}))
                    .collect();
                json!({"windows": list})
            }
            Request::Look {
                window,
                find,
                max,
                image,
            } => {
                let hwnd = ids.window(&window)?;
                win::restore(hwnd);
                let look = ui.look(hwnd, find.as_deref(), max.clamp(1, 1000))?;
                let mut out = json!({"items": look.items, "more": look.more});
                if let Some(path) = image {
                    let (w, h) = save(&win::picture(hwnd)?, &path)?;
                    out["size"] = json!([w, h]);
                }
                out
            }
            Request::Click {
                window,
                r#ref,
                x,
                y,
                right,
                double,
            } => {
                let hwnd = ids.window(&window)?;
                let how = match (r#ref, x, y) {
                    (Some(r), _, _) => ui.click(hwnd, &r, right, double)?,
                    (None, Some(x), Some(y)) => {
                        win::restore(hwnd);
                        let (x, y) = place(hwnd, x, y)?;
                        win::click(hwnd, x, y, right, double)?;
                        "kliknuto myší"
                    }
                    _ => bail!("chybí ref, nebo x a y"),
                };
                json!({"how": how})
            }
            Request::Type {
                window,
                r#ref,
                text,
                append,
                enter,
            } => {
                json!({"how": ui.type_text(ids.window(&window)?, r#ref.as_deref(), &text, append, enter)?})
            }
            Request::Key { window, keys } => {
                let (hwnd, keys) = (ids.window(&window)?, win::parse_keys(&keys)?);
                win::focus(hwnd)?;
                win::press(hwnd, &keys)?;
                json!({"how": "stisknuto"})
            }
            Request::Scroll {
                window,
                r#ref,
                amount,
            } => {
                let hwnd = ids.window(&window)?;
                win::focus(hwnd)?;
                let (x, y) = match r#ref {
                    Some(r) => ui.point(hwnd, &r)?,
                    None => place(hwnd, 500.0, 500.0)?,
                };
                win::wheel(hwnd, x, y, amount)?;
                json!({"how": "posunuto"})
            }
            Request::Drag { window, points } => {
                let hwnd = ids.window(&window)?;
                win::focus(hwnd)?;
                let points = points
                    .into_iter()
                    .map(|(x, y)| place(hwnd, x, y))
                    .collect::<Result<Vec<_>>>()?;
                win::drag(hwnd, &points)?;
                json!({"how": "přetaženo"})
            }
        })
    }

    pub fn run() -> Result<()> {
        win::per_monitor_dpi();
        let mut ui = ui::Ui::new().context("Windows UI Automation se nespustila")?;
        let mut ids = Ids::default();
        for line in std::io::stdin().lock().lines() {
            let line = line?;
            let answer = serde_json::from_str::<Request>(&line)
                .map_err(anyhow::Error::from)
                .and_then(|r| handle(r, &mut ids, &mut ui));
            let answer = answer.unwrap_or_else(|e| json!({"error": format!("{e:#}")}));
            let mut out = std::io::stdout().lock();
            writeln!(out, "{answer}")?;
            out.flush()?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    serve::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("golem-screen umí jen Windows");
    std::process::exit(2);
}
