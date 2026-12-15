use crate::config::{Config, TargetConfig, TrayTextColor};
use crate::ddc::{calculate_target_brightness, DdcManager};
use rune::{col, el, row, text, Align, AppSpec, Color, Cx, El, ScrollSpec, TextStyle, Tx};
use rune_kit::{Kit, Slider};
use std::collections::HashMap;

struct Display {
    id: String,
    name: String,
    brightness: Option<u8>,
}

#[derive(Default)]
struct Settings {
    draft: Config,
    saved: Config,
    displays: Vec<Display>,
    disabled: HashMap<String, TargetConfig>,
    error: Option<String>,
    show_other: bool,
    scan_result: rune::Latest<anyhow::Result<Vec<Display>>>,
    scanning: bool,
}

impl Settings {
    fn scan(&mut self) {
        if !self.scanning {
            self.scanning = true;
            self.scan_result.request((), |_| read_displays());
        }
    }

    fn finish_scan(&mut self, result: anyhow::Result<Vec<Display>>) {
        self.scanning = false;
        match result {
            Ok(displays) => self.displays = displays,
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn disable(&mut self, id: &str) {
        if let Some(t) = self.draft.get_target(id) {
            self.disabled.insert(id.to_owned(), t.clone());
            self.draft.remove_target(id);
        }
    }

    fn select_source(&mut self, id: String) {
        self.disable(&id);
        self.draft.source_monitor = Some(id);
    }

    fn follow(&mut self, id: String) {
        if self.draft.source_monitor.as_ref() == Some(&id) {
            return;
        }
        if self.draft.is_target(&id) {
            self.disable(&id);
        } else if let Some(t) = self.disabled.remove(&id) {
            self.draft.targets.push(t);
        } else {
            self.draft.set_target(id, 0, 1.0);
        }
    }

    fn save(&mut self) -> bool {
        if let Err(e) = self.draft.save() {
            self.error = Some(format!("Could not save settings. {e}"));
            return false;
        }
        self.saved = self.draft.clone();
        if let Err(e) = update_auto_launch(self.draft.start_with_windows) {
            self.error = Some(format!("Settings saved. Windows startup failed. {e}"));
            return false;
        }
        self.error = None;
        true
    }
}

fn read_displays() -> anyhow::Result<Vec<Display>> {
    let mut ddc = DdcManager::new()?;
    Ok(ddc
        .get_monitors()
        .into_iter()
        .map(|m| Display {
            brightness: ddc.get_brightness(&m).ok(),
            id: m.id,
            name: m.name,
        })
        .collect())
}

pub fn run() -> anyhow::Result<()> {
    let mut warning = None;
    let saved = Config::load().unwrap_or_else(|e| {
        warning = Some(format!("{e}. Saving will replace the file."));
        Config::default()
    });
    let mut state = Settings {
        draft: saved.clone(),
        saved,
        ..Settings::default()
    };
    state.error = warning;
    let mut spec = AppSpec::without_init("Brightness Sync", (560.0, 720.0), view);
    spec.setup = Some(|s, waker| {
        s.scan_result.set_waker(waker);
        // Snapshots use a virtual clock and must start with a complete display list.
        if cfg!(debug_assertions) && std::env::args().any(|arg| arg == "--snap" || arg == "--tree")
        {
            if !std::env::args().any(|arg| arg == "--scene") {
                s.finish_scan(read_displays());
            }
        } else {
            s.scan();
        }
    });
    spec.poll = Some(|s, _, tx| {
        let Some(result) = s.scan_result.take() else {
            return false;
        };
        s.finish_scan(result);
        tx.instant();
        true
    });
    spec.min_size = Some((460.0, 420.0));
    #[cfg(debug_assertions)]
    {
        spec.scenes = &[
            ("pair", |s| *s = pair()),
            ("empty", |s| *s = Settings::default()),
        ];
    }
    spec.with_state(state)
        .args(std::env::args().skip(1).filter(|v| v != "--settings"))
        .run();
    Ok(())
}

const FG: u32 = 0xf4f5ff;
const MUTED: u32 = 0xa6aec5;
const ACCENT: u32 = 0xffbe81;
const BG: u32 = 0x10121b;
const PANEL: u32 = 0x1b1e2c;
const LINE: u32 = 0x303446;
const COOL: u32 = 0xb4aeff;

fn c(hex: u32) -> Color {
    let ch = |shift: u32| rune::color::srgb_decode(((hex >> shift) & 255) as f32 / 255.0);
    Color {
        r: ch(16),
        g: ch(8),
        b: ch(0),
        a: 1.0,
    }
}

fn label(s: impl rune::IntoTextStr, size: f32, color: u32) -> El {
    text(s)
        .font(TextStyle::new(
            size,
            if color == MUTED { 450.0 } else { 600.0 },
        ))
        .color(c(color))
}

fn button(title: &'static str, primary: bool) -> El {
    el().key(title)
        .role("button")
        .label(title)
        .focusable(true)
        .h(36.0)
        .px(16.0)
        .center()
        .radius(10.0)
        .fill(c(if primary { ACCENT } else { LINE }))
        .hover_fill(c(if primary { 0xffd5aa } else { 0x434960 }))
        .press(c(0xffffff).alpha(0.12))
        .child(label(title, 13.0, if primary { BG } else { FG }))
}

fn switch(key: &str, on: bool) -> El {
    el().key(key.to_owned())
        .role("switch")
        .label(key.to_owned())
        .checked(on)
        .focusable(true)
        .size(40.0, 23.0)
        .radius(12.0)
        .fill(c(if on { COOL } else { 0x424860 }))
        .hover(c(0xffffff).alpha(0.1))
        .motion(rune::tok::motion::SNAPPY)
        .child(
            el().key("thumb")
                .size(17.0, 17.0)
                .radius(9.0)
                .fill(c(if on { BG } else { FG }))
                .absolute(if on { 20.0 } else { 3.0 }, 3.0),
        )
}

fn monitor_icon(source: bool) -> El {
    let (top, bottom) = if source {
        (0xf47869, 0xffd48d)
    } else {
        (0x6264de, 0xb6afff)
    };
    el().size(54.0, 42.0)
        .child(
            el().size(54.0, 34.0)
                .radius(5.0)
                .border(2.0, c(0x080b13))
                .linear_gradient(1.57, [(0.0, c(top)), (1.0, c(bottom))])
                .child(
                    el().absolute(28.0, 7.0)
                        .size(13.0, 13.0)
                        .radius(7.0)
                        .fill(c(0xfff5da)),
                )
                .child(
                    el().absolute(2.0, 21.0)
                        .size(46.0, 7.0)
                        .radius(2.0)
                        .fill(c(0x222340).alpha(0.65)),
                ),
        )
        .child(el().absolute(24.0, 34.0).size(6.0, 5.0).fill(c(MUTED)))
        .child(
            el().absolute(16.0, 39.0)
                .size(22.0, 2.0)
                .radius(1.0)
                .fill(c(MUTED)),
        )
}

fn line() -> El {
    el().h(1.0).fill(c(LINE))
}

fn control(title: &'static str, slider: El, value: String) -> El {
    row()
        .center_y()
        .gap(14.0)
        .h(34.0)
        .child(label(title, 13.0, FG).w(102.0))
        .child(slider)
        .child(label(value, 13.0, COOL).w(56.0).align(Align::End))
}

fn display_card(s: &Settings, m: &Display, k: &Kit, source_level: Option<u8>) -> El {
    let source = s.draft.source_monitor.as_ref() == Some(&m.id);
    let target = s.draft.targets.iter().position(|t| t.monitor_id == m.id);
    let id = m.id.clone();
    let role = if source {
        label("Source", 13.0, ACCENT)
    } else {
        let follow_id = id.clone();
        row()
            .center_y()
            .gap(12.0)
            .child(
                button("Set source", false)
                    .on_press(move |s: &mut Settings| s.select_source(id.clone())),
            )
            .child(
                switch("Follow", target.is_some())
                    .on_press(move |s: &mut Settings| s.follow(follow_id.clone())),
            )
    };
    let level = m
        .brightness
        .map_or_else(|| "Unavailable".to_owned(), |v| format!("{v}%"));
    let detail = match (source, target, source_level) {
        (true, _, _) => format!("{level}   ·   At last refresh"),
        (false, Some(i), Some(v)) => {
            let t = &s.draft.targets[i];
            format!(
                "{level}   →   {}% target",
                calculate_target_brightness(v, t.offset, t.scale)
            )
        }
        (false, Some(_), None) => format!("{level}   ·   Following"),
        _ => format!("{level}   ·   Independent"),
    };
    let mut card = col()
        .key(m.id.clone())
        .animate_layout()
        .radius(16.0)
        .padding(16.0)
        .gap(12.0)
        .fill(c(if source { 0x2b2224 } else { PANEL }))
        .border(1.0, c(if source { 0x654436 } else { LINE }))
        .child(
            row()
                .center_y()
                .gap(14.0)
                .child(monitor_icon(source))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(label(m.name.clone(), 15.0, FG).w_full().wrap())
                        .child(
                            label(detail, 12.0, if source { ACCENT } else { MUTED })
                                .w_full()
                                .wrap(),
                        ),
                )
                .child(role),
        );
    if let Some(i) = target.filter(|_| !source) {
        let t = &s.draft.targets[i];
        let offset = Slider::new("offset", t.offset as f32)
            .range(-100.0..=100.0)
            .step(1.0)
            .label("Offset")
            .hide_label()
            .fill()
            .on_change(move |s: &mut Settings, v, _| s.draft.targets[i].offset = v.round() as i8)
            .build(k);
        let scale = Slider::new("scale", t.scale)
            .range(0.1..=2.0)
            .step(0.1)
            .label("Scale")
            .hide_label()
            .fill()
            .on_change(move |s: &mut Settings, v, _| {
                s.draft.targets[i].scale = (v * 10.0).round() / 10.0
            })
            .build(k);
        card = card.child(line()).child(
            col()
                .child(control(
                    "Offset",
                    offset,
                    if t.offset == 0 {
                        "0%".into()
                    } else {
                        format!("{:+}%", t.offset)
                    },
                ))
                .child(control("Scale", scale, format!("{:.1}×", t.scale))),
        );
    }
    card
}

fn preferences(s: &Settings, k: &Kit) -> El {
    let cfg = &s.draft;
    let interval = Slider::new("interval", cfg.poll_interval_secs as f32)
        .range(1.0..=60.0)
        .step(1.0)
        .label("Poll interval")
        .hide_label()
        .fill()
        .on_change(|s: &mut Settings, v, _| s.draft.poll_interval_secs = v.round() as u32)
        .build(k);
    let mut palette = row().center_y().gap(8.0);
    for &color in TrayTextColor::ALL {
        let [r, g, b, _] = color.rgba();
        let mut badge = el()
            .size(24.0, 24.0)
            .radius(7.5)
            .linear_gradient(0.8, [(0.0, c(0xffe49a)), (1.0, c(0xff7863))])
            .center();
        let dark = 0x141524;
        if color == TrayTextColor::Black {
            badge = badge.child(label("85", 14.0, dark));
        } else {
            let ink = u32::from_be_bytes([0, r, g, b]);
            badge = badge.child(
                el().size(21.0, 20.0)
                    .radius(6.0)
                    .fill(c(dark))
                    .center()
                    .child(label("85", 14.0, ink)),
            );
        }
        palette = palette.child(
            el().key(color.display_name())
                .role("radio")
                .label(color.display_name())
                .focusable(true)
                .checked(cfg.tray_text_color == color)
                .size(32.0, 32.0)
                .radius(10.5)
                .center()
                .border(
                    2.0,
                    if cfg.tray_text_color == color {
                        c(COOL)
                    } else {
                        c(PANEL)
                    },
                )
                .hover(c(LINE))
                .child(badge)
                .on_press(move |s: &mut Settings| s.draft.tray_text_color = color),
        );
    }
    col()
        .radius(16.0)
        .px(16.0)
        .py(8.0)
        .fill(c(PANEL))
        .border(1.0, c(LINE))
        .child(
            control(
                "Poll interval",
                interval,
                format!("{} s", cfg.poll_interval_secs),
            )
            .h(44.0),
        )
        .child(line())
        .child(
            row()
                .center_y()
                .justify_between()
                .h(46.0)
                .child(label("Start with Windows", 13.0, FG))
                .child(
                    switch("Start with Windows", cfg.start_with_windows).on_press(
                        |s: &mut Settings| s.draft.start_with_windows = !s.draft.start_with_windows,
                    ),
                ),
        )
        .child(line())
        .child(
            row()
                .center_y()
                .justify_between()
                .h(46.0)
                .child(label("Tray icon text", 13.0, FG))
                .child(palette),
        )
}

fn view(s: &Settings, _: &mut Cx<Settings>) -> El {
    let mut k = Kit::neutral(true);
    k.c.bg_accent = c(COOL);
    k.c.border_focus = c(COOL);
    let source = s
        .displays
        .iter()
        .find(|m| Some(&m.id) == s.draft.source_monitor.as_ref());
    let hint = if s.scanning {
        "Reading display brightness…"
    } else if s.displays.is_empty() {
        "No displays found. Check DDC/CI, then refresh."
    } else if source.is_none() && s.draft.source_monitor.is_some() {
        "Source disconnected. Reconnect it or choose another display."
    } else if source.is_none() {
        "Choose a source display to share its brightness."
    } else if s.displays.len() == 1 {
        "Connect another display to start syncing."
    } else {
        "Choose which displays follow the source brightness."
    };
    let header = row()
        .center_y()
        .justify_between()
        .px(24.0)
        .h(82.0)
        .child(
            row()
                .center_y()
                .gap(13.0)
                .child(
                    el().size(42.0, 42.0)
                        .radius(14.0)
                        .linear_gradient(1.2, [(0.0, c(0xffda89)), (1.0, c(0xff8060))])
                        .center()
                        .child(
                            el().size(23.0, 23.0)
                                .radius(12.0)
                                .border(2.5, c(BG))
                                .center()
                                .child(el().size(11.0, 11.0).radius(6.0).fill(c(BG))),
                        ),
                )
                .child(label("Brightness Sync", 23.0, FG))
                .child(label(concat!("v", env!("CARGO_PKG_VERSION")), 12.0, MUTED)),
        )
        .child(
            button(if s.scanning { "Scanning…" } else { "Refresh" }, false)
                .key("Refresh")
                .on_press(Settings::scan),
        );
    let mut body = col()
        .key("content")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .px(24.0)
        .pb(20.0)
        .gap(10.0)
        .child(label("Displays", 16.0, FG))
        .child(label(hint, 13.0, MUTED).w_full().wrap());
    let level = source.and_then(|m| m.brightness);
    if let Some(m) = source {
        body = body.child(display_card(s, m, &k, level));
    }
    let (followers, others): (Vec<_>, Vec<_>) = s
        .displays
        .iter()
        .filter(|m| Some(&m.id) != s.draft.source_monitor.as_ref())
        .partition(|m| s.draft.is_target(&m.id));
    let grouped = source.is_some() && !followers.is_empty() && !others.is_empty();
    for m in followers {
        body = body.child(display_card(s, m, &k, level));
    }
    if grouped {
        let caption = if s.show_other {
            "Hide other displays"
        } else {
            "Show other displays"
        };
        body = body.child(
            row()
                .key("other-displays")
                .center_y()
                .justify_between()
                .child(label(format!("{} independent", others.len()), 12.0, MUTED))
                .child(
                    button(caption, false)
                        .h(30.0)
                        .on_press(|s: &mut Settings| s.show_other = !s.show_other),
                ),
        );
    }
    if !grouped || s.show_other {
        for m in others {
            body = body.child(display_card(s, m, &k, level));
        }
    }
    body = body
        .child(
            label("Preferences", 16.0, FG)
                .key("preferences-title")
                .mt(10.0),
        )
        .child(preferences(s, &k).key("preferences"));
    let mut footer = col().gap(8.0).px(24.0).py(15.0).fill(c(0x161824));
    if let Some(err) = &s.error {
        footer = footer.child(label(err.clone(), 12.0, 0xff9a91).w_full().wrap());
    }
    footer = footer.child(
        row()
            .center_y()
            .gap(10.0)
            .child(
                if s.draft != s.saved {
                    label("Unsaved changes", 12.0, ACCENT)
                } else {
                    label("Up to date", 12.0, MUTED)
                }
                .grow(1.0),
            )
            .child(button("Apply", false).on_press(|s: &mut Settings| {
                s.save();
            }))
            .child(
                button("Save & Hide", true).on_press(|s: &mut Settings, tx: &mut Tx| {
                    if s.save() {
                        tx.quit();
                    }
                }),
            ),
    );
    col()
        .w_full()
        .h_full()
        .fill(c(BG))
        .child(header)
        .child(body)
        .child(line())
        .child(footer)
}
/// Update Windows auto-launch setting
fn update_auto_launch(enable: bool) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?.to_string_lossy().into_owned();
    let app_path = if cfg!(windows) {
        format!("\"{exe}\"")
    } else {
        exe
    };
    let auto_launch = auto_launch::AutoLaunchBuilder::new()
        .set_app_name("brightness-sync")
        .set_app_path(&app_path)
        .build()?;

    if enable {
        auto_launch.enable()?;
        log::info!("Auto-launch enabled");
    } else if auto_launch.is_enabled()? {
        auto_launch.disable()?;
        log::info!("Auto-launch disabled");
    }

    Ok(())
}

#[cfg(debug_assertions)]
fn pair() -> Settings {
    let mut s = Settings::default();
    for (id, name, level) in [("a", "Dell U2723QE", 68), ("b", "LG UltraGear", 52)] {
        s.displays.push(Display {
            id: id.into(),
            name: name.into(),
            brightness: Some(level),
        });
    }
    s.select_source("a".into());
    s.draft.set_target("b".into(), -5, 0.9);
    s.saved = s.draft.clone();
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_never_follows_itself_and_tuning_survives_switches() {
        let mut s = Settings::default();
        s.draft.set_target("b".into(), -5, 0.9);
        s.select_source("b".into());
        s.follow("b".into());
        assert!(s.draft.targets.is_empty());
        s.select_source("a".into());
        s.follow("b".into());
        assert_eq!(s.draft.targets[0].offset, -5);
        assert_eq!(s.draft.targets[0].scale, 0.9);
    }

    #[test]
    #[cfg(debug_assertions)]
    fn pointer_changes_draft_without_applying() {
        let mut rt = rune::Runtime::new(
            pair(),
            view,
            (560.0, 672.0),
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        rt.frame(0.0);
        let (x, y) = rt.find("Follow").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert!(rt.state.draft.targets.is_empty());
        assert!(rt.state.saved.is_target("b"));
    }
}
