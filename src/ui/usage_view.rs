//! Agent spend in the title bar: the current project's total as a pill, and a popover with each agent's share,
//! the conversation in front of you, a 7 / 30 / 90 day / all-time chart, the daily average and plan limits.
use super::*;
use super::theme::Palette;
use super::view::Tipped as _;
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;

pub(super) fn money(v: f64) -> String {
    let whole = v.trunc() as i64;
    let cents = ((v - v.trunc()) * 100.).round() as i64;
    let (whole, cents) = if cents == 100 { (whole + 1, 0) } else { (whole, cents) };
    let digits = whole.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() { if i > 0 && (digits.len() - i) % 3 == 0 { grouped.push(','); } grouped.push(c); }
    format!("${grouped}.{cents:02}")
}

/// Seconds since 1970, now.
fn now_secs() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }

/// "6:10 PM" today, else "Sun 3 AM" (minutes only when not on the hour), in the local time zone.
fn clock(at: i64) -> String {
    let off = crate::git::utc_offset();
    let local = at + off;
    let (day, secs) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let (h, m) = (secs / 3600, secs / 60 % 60);
    let (h12, ampm) = (if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" });
    let time = if m == 0 && day != crate::git::local_day(now_secs()) { format!("{h12} {ampm}") } else { format!("{h12}:{m:02} {ampm}") };
    if day == crate::git::local_day(now_secs()) { time } else {
        // 1970-01-01 was a Thursday.
        let wd = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][day.rem_euclid(7) as usize];
        format!("{wd} {time}")
    }
}

/// "in 4h 18m", "in 1d 13h", "in 12m".
fn in_time(at: i64) -> String {
    let mins = (at - now_secs()).max(0) / 60;
    if mins >= 1440 { format!("in {}d {}h", mins / 1440, mins / 60 % 24) } else if mins >= 60 { format!("in {}h {}m", mins / 60, mins % 60) } else { format!("in {mins}m") }
}

/// Where a limit stands against an even pace through its window.
struct Pace {
    /// Share of the window gone by, 0..1.
    elapsed: f64,
    /// Points used beyond (positive: behind pace, running out early) or under an even pace.
    over: f64,
    /// When it would run out at the rate so far, if before it resets.
    runs_out: Option<i64>,
}

fn pace(l: &crate::usage::Limit) -> Option<Pace> {
    let (reset, window) = (l.resets_at?, l.window?);
    let now = now_secs();
    if reset <= now || window <= 0 { return None; }
    let start = reset - window;
    let gone = (now - start).max(1) as f64;
    let elapsed = (gone / window as f64).clamp(0., 1.);
    let used = l.used.clamp(0., 100.);
    let rate = used / gone;
    let runs_out = (rate > 0.).then(|| start + (100. / rate) as i64).filter(|t| *t < reset);
    Some(Pace { elapsed, over: used - elapsed * 100., runs_out })
}

/// The limit closest to running out.
fn binding(list: &[crate::usage::Limit]) -> Option<&crate::usage::Limit> {
    let now = now_secs();
    list.iter().filter(|l| l.resets_at.is_none_or(|t| t > now)).max_by(|a, b| a.used.partial_cmp(&b.used).unwrap_or(std::cmp::Ordering::Equal))
}


impl Workspace {
    /// Reads Claude's plan limits again in the background.
    pub(crate) fn set_auto_switch(&mut self, cx: &mut Context<Self>) {
        self.state.settings.auto_switch_accounts = !self.state.settings.auto_switch_accounts;
        self.save_state();
        cx.notify();
    }

    /// Reads agent spend (and Codex's limits) again now.
    pub(crate) fn refresh_usage(&mut self, cx: &mut Context<Self>) {
        if self.usage_refreshing { return; }
        self.usage_refreshing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (usage, history) = cx.background_spawn(async { let u = crate::usage::scan(); let h = crate::limit_history::record("codex", &u.codex_limits); (u, h) }).await;
            let _ = this.update(cx, |ws, cx| { ws.usage_refreshing = false; ws.limit_history = history; ws.usage = Some(usage); cx.notify(); });
        }).detach();
    }

    /// How far the popover's charts have grown in (0..1, eased), restarting when what it shows changes.
    fn usage_progress(&self) -> f32 {
        let key = (self.usage_tab as u64) | (self.usage_chart as u64) << 4 | (self.usage_provider as u64) << 8 | (self.usage_page as u64) << 12;
        let (last, at) = self.usage_anim.get();
        if last != key { self.usage_anim.set((key, std::time::Instant::now())); return 0.; }
        let t = (at.elapsed().as_secs_f32() / 0.55).min(1.);
        1. - (1. - t).powi(3)
    }

    /// The providers with limits to show: (key, name, limits). Codex's come from its logs; Claude's are not read
    /// (that would take Claude Code's sign-in), so its entry only carries its accounts.
    fn limit_providers(&self, usage: &crate::usage::Usage) -> Vec<(&'static str, &'static str, Vec<crate::usage::Limit>)> {
        let mut out = vec![];
        out.push(("claude", "Claude", vec![]));
        // Codex: the account in use as aisw reads it from the provider, which follows a switch at once; else what Codex
        // last wrote in its logs, which is whichever account ran last.
        let now = now_secs();
        let live = self.accounts.iter().find(|a| a.tool == "codex").and_then(|a| a.usage.as_ref()).map(|u| u.at(now)).map(|u| {
            let mut l = vec![];
            if let Some(v) = u.five_hour_percent { l.push(crate::usage::Limit { label: "5-hour".into(), used: v, resets_at: u.five_hour_resets_at.as_deref().and_then(crate::usage::parse_time), window: Some(5 * 3600) }); }
            if let Some(v) = u.week_percent { l.push(crate::usage::Limit { label: "Weekly".into(), used: v, resets_at: u.week_resets, window: Some(7 * 86_400) }); }
            l
        }).filter(|l| !l.is_empty());
        if let Some(l) = live { out.push(("codex", "Codex", l)); }
        else if !usage.codex_limits.is_empty() { out.push(("codex", "Codex", usage.codex_limits.clone())); }
        out
    }

    fn left_color(&self, left: f64, p: &Palette) -> Hsla {
        if left <= 15. { p.danger } else if left <= 45. { p.warning } else { p.success }
    }

    /// One limit: name (and model), what's left, a bar of what's left with a tick where an even pace would be,
    /// and when it starts over. The binding one is tinted.
    fn limit_row(&self, l: &crate::usage::Limit, binding: bool, grow: f32, p: &Palette) -> AnyElement {
        let ui = self.ui_size();
        let now = now_secs();
        let over = l.resets_at.is_some_and(|t| t <= now);
        let left = if over { 100. } else { (100. - l.used).clamp(0., 100.) };
        let color = self.left_color(left, p);
        let (name, model) = l.label.split_once(" · ").map(|(a, b)| (a.to_string(), Some(b.to_string()))).unwrap_or((l.label.clone(), None));
        let tick = pace(l).map(|pc| (1. - pc.elapsed) as f32);
        v_flex().gap_1().px_2().py_1p5().rounded(px(8.)).when(binding && left <= 45., |d| d.bg(color.opacity(0.10)))
            .child(h_flex().gap_1p5().text_size(px(ui - 0.5))
                .child(div().text_color(p.text).child(name))
                .when_some(model, |d, m| d.child(div().text_color(p.muted).child(m)))
                .child(div().flex_1())
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(if left > 45. { p.text } else { color }).child(super::view::ticker(&format!("limit-{}", l.label), &format!("{}% left", left.round() as i64)))))
            .child(div().relative().h(px(4.)).w_full().rounded_full().bg(p.hover_strong)
                .child(div().h_full().rounded_full().bg(color).w(relative((left / 100.) as f32 * grow)))
                .when_some(tick, |d, t| d.child(div().absolute().top(px(-2.)).h(px(8.)).w(px(1.5)).bg(p.muted).left(relative(t)))))
            .when_some(l.resets_at.filter(|_| !over), |d, t| d.child(h_flex().text_size(px(ui - 2.)).text_color(p.faint)
                .child(div().flex_1().child(format!("Resets {}", clock(t))))
                .child(div().child(in_time(t)))))
            .into_any_element()
    }

    /// The binding limit through its window: what's left over time as you used it (recorded samples; a lighter
    /// stretch before the first one, estimated from the window's start), the even pace, and where this pace
    /// leads. Days (or hours, for a 5-hour window) along the bottom.
    fn pace_chart(&self, provider: &str, l: &crate::usage::Limit, grow: f32, p: &Palette) -> Option<AnyElement> {
        let (reset, window) = (l.resets_at?, l.window.filter(|w| *w > 0)?);
        let now = now_secs();
        if now >= reset { return None; }
        let ui = self.ui_size();
        let start = reset - window;
        let x = move |t: i64| ((t - start) as f32 / window as f32).clamp(0., 1.);
        let used = l.used.clamp(0., 100.) as f32;
        let left_now = 100. - used;
        let mut pts: Vec<(f32, f32)> = self.limit_history.get(&crate::limit_history::key(provider, &l.label)).into_iter().flatten()
            .filter(|(t, _)| *t >= start && *t < now).map(|&(t, u)| (x(t), 100. - u.clamp(0., 100.))).collect();
        pts.push((x(now), left_now));
        let color = self.left_color(left_now as f64, p);
        let faint = p.faint;
        let pc = pace(l);
        // Where this pace ends: at zero when it runs out first, else at the reset.
        let end = match pc.as_ref().and_then(|pc| pc.runs_out) {
            Some(t) => (x(t), 0.),
            None => {
                let gone = (now - start).max(1) as f32;
                let per_sec = used / gone;
                (1., (left_now - per_sec * (reset - now) as f32).max(0.))
            }
        };
        let runs_out = pc.as_ref().and_then(|pc| pc.runs_out).is_some();
        // Day starts (local) for a week, hour marks for shorter windows: (x, label).
        let off = crate::git::utc_offset();
        let mut marks: Vec<(f32, String)> = vec![];
        if window >= 2 * 86_400 {
            for day in crate::git::local_day(start)..=crate::git::local_day(reset) {
                let t = day * 86_400 - off;
                if t < start || t > reset { continue; }
                marks.push((x(t), ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][day.rem_euclid(7) as usize].to_string()));
            }
        } else {
            let step = 3600;
            let mut t = (start + off).div_euclid(step) * step - off + step;
            while t < reset { let h = (t + off).rem_euclid(86_400) / 3600; marks.push((x(t), format!("{}{}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "a" } else { "p" }))); t += step; }
        }
        let grid: Vec<f32> = marks.iter().map(|m| m.0).collect();
        let first = pts.first().copied().unwrap_or((0., 100.));
        // Drawn in from the left as the popover opens: everything up to `cut` (a share of the way to now).
        let cut = pts[pts.len() - 1].0 * grow;
        let upto = |line: &[(f32, f32)]| -> Vec<(f32, f32)> {
            let mut out = vec![];
            for (i, &pt) in line.iter().enumerate() {
                if pt.0 <= cut { out.push(pt); continue; }
                if let Some(&prev) = i.checked_sub(1).and_then(|j| line.get(j)) {
                    let k = if pt.0 > prev.0 { (cut - prev.0) / (pt.0 - prev.0) } else { 0. };
                    out.push((cut, prev.1 + (pt.1 - prev.1) * k.clamp(0., 1.)));
                }
                break;
            }
            out
        };
        let est: Vec<(f32, f32)> = upto(&[(0., 100.), first]);
        let pts: Vec<(f32, f32)> = upto(&pts);
        let done = grow >= 0.999;
        let chart = canvas(|_, _, _| {}, move |b, _, window, _| {
            let at = |fx: f32, left: f32| point(b.left() + b.size.width * fx, b.top() + b.size.height * (1. - left / 100.));
            for &gx in &grid {
                let mut g = gpui::PathBuilder::stroke(px(1.));
                g.move_to(point(b.left() + b.size.width * gx, b.top()));
                g.line_to(point(b.left() + b.size.width * gx, b.bottom()));
                if let Ok(path) = g.build() { window.paint_path(path, faint.opacity(0.18)); }
            }
            // Even pace.
            let mut even = gpui::PathBuilder::stroke(px(1.)).dash_array(&[px(3.), px(3.)]);
            even.move_to(at(0., 100.)); even.line_to(at(1., 0.));
            if let Ok(path) = even.build() { window.paint_path(path, faint.opacity(0.8)); }
            // Before the first sample: estimated, a straight line from the window's start.
            if first.0 > 0.01 && est.len() == 2 {
                let e = est[1];
                let mut area = gpui::PathBuilder::fill();
                area.move_to(at(0., 0.)); area.line_to(at(0., 100.)); area.line_to(at(e.0, e.1)); area.line_to(at(e.0, 0.)); area.close();
                if let Ok(path) = area.build() { window.paint_path(path, color.opacity(0.07)); }
                let mut line = gpui::PathBuilder::stroke(px(1.25));
                line.move_to(at(0., 100.)); line.line_to(at(e.0, e.1));
                if let Ok(path) = line.build() { window.paint_path(path, color.opacity(0.35)); }
            }
            // No points yet: wait for the reveal to end, not forever (an empty chart used to redraw every frame).
            if pts.is_empty() { if !done { window.request_animation_frame(); } return; }
            // You: what was left, sample by sample.
            if pts.len() > 1 {
                let mut area = gpui::PathBuilder::fill();
                area.move_to(at(first.0, 0.));
                for &(fx, left) in &pts { area.line_to(at(fx, left)); }
                area.line_to(at(pts[pts.len() - 1].0, 0.)); area.close();
                if let Ok(path) = area.build() { window.paint_path(path, color.opacity(0.16)); }
                let mut line = gpui::PathBuilder::stroke(px(1.5));
                for (i, &(fx, left)) in pts.iter().enumerate() { if i == 0 { line.move_to(at(fx, left)); } else { line.line_to(at(fx, left)); } }
                if let Ok(path) = line.build() { window.paint_path(path, color); }
            }
            if !done { window.request_animation_frame(); return; }
            // Projection, dotted, once the line has reached now.
            let last = pts[pts.len() - 1];
            let mut proj = gpui::PathBuilder::stroke(px(1.5)).dash_array(&[px(1.5), px(3.)]);
            proj.move_to(at(last.0, last.1)); proj.line_to(at(end.0, end.1));
            if let Ok(path) = proj.build() { window.paint_path(path, color.opacity(0.8)); }
            // Now, and where it runs out.
            let dot = at(last.0, last.1);
            window.paint_quad(gpui::fill(Bounds::new(point(dot.x - px(3.5), dot.y - px(3.5)), size(px(7.), px(7.))), color).corner_radii(px(3.5)));
            if runs_out {
                let o = at(end.0, end.1);
                window.paint_quad(gpui::outline(Bounds::new(point(o.x - px(4.5), o.y - px(4.5)), size(px(9.), px(9.))), color, BorderStyle::Solid).corner_radii(px(4.5)).border_widths(px(1.5)));
            }
        }).w_full().h(px(104.));
        let small = (ui - 2.5).max(9.);
        let mut labels = div().relative().h(px(14.)).w_full();
        let every = if marks.len() > 8 { 2 } else { 1 };
        for (i, (fx, label)) in marks.into_iter().enumerate().filter(|(i, _)| i % every == 0) {
            labels = labels.child(div().absolute().top_0().left(relative(fx)).ml(px(-14.)).w(px(28.)).text_center().text_size(px(small)).text_color(p.faint).child(label).id(("pace-mark", i)));
        }
        let key = |line: AnyElement, name: &str| h_flex().gap_1().child(line).child(div().text_size(px(small)).text_color(p.muted).child(name.to_string()));
        let solid = |c: Hsla| div().w(px(10.)).h(px(2.)).rounded_full().bg(c).into_any_element();
        let dashes = |c: Hsla, n: usize| h_flex().w(px(10.)).justify_between().children((0..n).map(move |_| div().w(px(if n > 2 { 1.5 } else { 3. })).h(px(1.5)).bg(c))).into_any_element();
        Some(v_flex().px_2().gap_1()
            .child(div().pt_1().child(chart))
            .child(labels)
            .child(h_flex().flex_wrap().gap_x_3().gap_y_0p5()
                .child(key(solid(color), "You"))
                .when(first.0 > 0.01, |d| d.child(key(solid(color.opacity(0.35)), "Estimated")))
                .child(key(dashes(faint, 2), "Even pace"))
                .child(key(dashes(color, 3), "Projection")))
            .into_any_element())
    }

    /// The binding limit as a half ring: what's left, filled from the left, with a tick where an even pace
    /// would be, and the share and its name in the middle.
    fn gauge(&self, l: &crate::usage::Limit, grow: f32, p: &Palette) -> AnyElement {
        let ui = self.ui_size();
        let full = (100. - l.used).clamp(0., 100.) as f32;
        let left = full * grow;
        let color = self.left_color(left as f64, p);
        let tick = pace(l).map(|pc| (1. - pc.elapsed) as f32);
        let track = p.hover_strong;
        let tick_color = p.muted;
        let ring = canvas(|_, _, _| {}, move |b, _, window, _| {
            let stroke = 7.;
            let r = (f32::from(b.size.width) / 2.).min(f32::from(b.size.height)) - stroke / 2. - 1.;
            let c = point(b.center().x, b.bottom() - px(stroke / 2. + 1.));
            let at = |a: f32, rad: f32| point(c.x + px(rad * a.cos()), c.y + px(rad * a.sin()));
            let rr = point(px(r), px(r));
            let pi = std::f32::consts::PI;
            let mut t = gpui::PathBuilder::stroke(px(stroke));
            t.move_to(at(pi, r)); t.arc_to(rr, px(0.), false, true, at(2. * pi, r));
            if let Ok(path) = t.build() { window.paint_path(path, track); }
            if left > 0.5 {
                let mut v = gpui::PathBuilder::stroke(px(stroke));
                v.move_to(at(pi, r)); v.arc_to(rr, px(0.), false, true, at(pi + pi * left / 100., r));
                if let Ok(path) = v.build() { window.paint_path(path, color); }
            }
            if let Some(f) = tick {
                let a = pi + pi * f;
                let mut k = gpui::PathBuilder::stroke(px(1.5));
                k.move_to(at(a, r - stroke / 2. - 3.)); k.line_to(at(a, r + stroke / 2. + 3.));
                if let Ok(path) = k.build() { window.paint_path(path, tick_color); }
            }
        }).absolute().inset_0();
        div().relative().mx_auto().w(px(196.)).h(px(108.))
            .child(ring)
            .child(v_flex().absolute().left_0().right_0().bottom(px(2.)).items_center()
                .child(div().text_size(px(ui + 18.)).font_weight(FontWeight::BOLD).text_color(p.text).child(format!("{}%", left.round() as i64)))
                .child(div().text_size(px(ui - 1.5)).text_color(p.muted).child(format!("{} left", l.label.replace(" · ", " ")))))
            .into_any_element()
    }

    /// The Limits tab: a provider (Claude ▾ opens Accounts), the binding limit large with its pace, every
    /// limit as a row, and the projection under Usage details.
    fn render_limits(&self, usage: &crate::usage::Usage, grow: f32, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let providers = self.limit_providers(usage);
        let pick = providers.iter().position(|x| x.0 == if self.usage_provider == 1 { "codex" } else { "claude" }).unwrap_or(0);
        let (key, name, list) = providers[pick].clone();
        let several = providers.len() > 1;
        let has_limits = !list.is_empty();
        let this_view = cx.entity().downgrade();
        let view_toggle = metrics::segmented("limits-view", &["Now", "Pace"], self.usage_chart as usize, ui - 2., p, window, cx,
            move |i, _, cx| { let _ = this_view.update(cx, |ws, cx| { ws.usage_chart = i == 1; cx.notify(); }); });
        let head = h_flex().gap_1()
            .child(h_flex().id("limits-provider").h(px(28.)).px_1p5().gap_1p5().rounded(px(7.)).when(several, |d| d.cursor_pointer().hover(|d| d.bg(p.hover)))
                .child(cli_icons::tool_icon(key, 15., p))
                .child(div().text_size(px(ui + 0.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(name))
                .when(several, |d| d.child(Icon::new(IconName::ChevronDown).size(px(12.)).text_color(p.faint)).tip_anyway("Accounts")
                    .on_click(cx.listener(|ws, _, _, cx| { ws.usage_page = 3; ws.refresh_saved_limits_if_old(cx); cx.notify(); }))))
            .child(div().flex_1())
            .when(has_limits, |d| d.child(view_toggle))
            ;
        let mut col = v_flex().gap_2().child(head);
        let note = |t: String| div().px_2().text_size(px(ui - 1.5)).line_height(px(ui + 3.)).text_color(p.muted).child(t);
        // Every saved account of this tool (aisw), each on its own row with its limits: the one in use live (or as it
        // was, with its age, when aisw reports none), the others as they were when last in use. A click switches; the box below lets Parcel switch by itself.
        if let Some(acc) = self.accounts.iter().find(|a| a.tool == key).filter(|a| !a.saved.is_empty()) {
            let switching = self.account_switching;
            let now = now_secs();
            let ago = |at: u64| { let m = (now - at as i64).max(0) / 60; if m < 1 { "just now".to_string() } else if m < 60 { format!("{m} min ago") } else if m < 48 * 60 { format!("{} h ago", m / 60) } else { format!("{} days ago", m / 1440) } };
            let mut block = v_flex().mx_2().rounded(px(8.)).bg(p.hover).overflow_hidden();
            for (i, s) in acc.saved.iter().enumerate() {
                let (usage, live) = crate::accounts::shown_usage(s.active, acc.usage.as_ref(), s.usage.as_ref());
                // Limits that aren't live age: a window that has certainly started over since counts as unused.
                let usage = usage.map(|u| if live { u.at(now) } else { u.aged(s.as_of, now) });
                // Two short lines, "5h 50% used · resets 12:09 AM" and "week 38% used · resets Thu 4 AM", each value in
                // its own colour (green, amber from 60 %, red from 85 %), the times faint; a reset that has passed counts
                // as unused. A login the provider refuses keeps its last values, faint, under a warning.
                let refused = s.needs_login || s.problem.is_some();
                let level = |v: f64| if refused { p.faint } else if v >= 85. { p.danger } else if v >= 60. { p.warning } else { p.success };
                let mut lines: Vec<Vec<(String, Hsla)>> = vec![];
                match &usage {
                    // Refused (signed out, a subscription that has ended): its old numbers would only mislead.
                    Some(_) if refused => {}
                    Some(u) => {
                        let mut five: Vec<(String, Hsla)> = vec![];
                        if let Some(f) = u.five_hour_percent {
                            five.push((format!("5h {}% used", f.round() as i64), level(f)));
                            if let Some(t) = u.five_hour_resets_at.as_deref().and_then(crate::usage::parse_time).filter(|t| *t > now) { five.push((format!("resets {}", clock(t)), p.faint)); }
                        }
                        let mut week: Vec<(String, Hsla)> = vec![];
                        if let Some(w) = u.week_percent {
                            week.push((format!("week {}% used", w.round() as i64), level(w)));
                            if let Some(t) = u.week_resets.filter(|t| *t > now) { week.push((format!("resets {}", clock(t)), p.faint)); }
                        }
                        // Free resets the provider gives this account (Codex), where they can be used.
                        if let Some(n) = u.reset_credits.filter(|n| *n > 0) { (if week.is_empty() { &mut five } else { &mut week }).push((if n == 1 { "1 free reset".into() } else { format!("{n} free resets") }, p.success)); }
                        // Limits that aren't live say how old they are, also for the account in use.
                        if !live { if let Some(at) = s.as_of { if week.is_empty() { five.push((ago(at), p.faint)) } else { week.push((ago(at), p.faint)) } } }
                        lines.extend([five, week].into_iter().filter(|l| !l.is_empty()));
                    }
                    None if s.active => lines.push(vec![("No limits reported".into(), p.faint)]),
                    None if refused => {}
                    None => lines.push(vec![("Limits show once it has been in use".into(), p.faint)]),
                }
                if s.needs_login { lines.push(vec![("Signed out: sign in to this account again".into(), p.warning)]); }
                else if s.problem.is_some() { lines.push(vec![("Can't be used now: the provider refuses this login".into(), p.warning)]); }
                let lines: Vec<_> = lines.into_iter().map(|parts| {
                    let mut line = h_flex().min_w_0().overflow_hidden().whitespace_nowrap().text_size(px(ui - 2.));
                    for (i, (t, c)) in parts.into_iter().enumerate() {
                        if i > 0 { line = line.child(div().flex_shrink_0().px(px(4.)).text_color(p.faint).child("·")); }
                        line = line.child(div().flex_shrink_0().text_color(c).child(t));
                    }
                    line
                }).collect();
                let (tool, profile, active) = (acc.tool.clone(), s.profile.clone(), s.active);
                let target = self.account_switch_to.as_ref().is_some_and(|(t, pr)| *t == tool && *pr == profile);
                // Opened with the chevron: the account in full (the row cuts it), what the provider said, how fresh.
                let open = self.accounts_open.contains(&format!("{tool}|{profile}"));
                let mut details: Vec<(&'static str, String)> = vec![("Account", s.account.clone())];
                if let Some(pr) = &s.problem { details.push(("Provider", pr.clone())); }
                details.push(("Read", if live { "just now".to_string() } else { s.as_of.map(ago).unwrap_or_else(|| "not yet".to_string()) }));
                let toggle_key = format!("{tool}|{profile}");
                block = block.child(h_flex().id(("account-row", i)).px_2p5().py(px(6.)).gap_2().items_start().when(i > 0, |d| d.border_t_1().border_color(p.border))
                    .when(!active && !switching, |d| d.cursor_pointer().hover(|d| d.bg(p.hover_strong)).tip(if refused { "Switch to this account (the provider refuses it now)" } else { "Switch to this account" }))
                    // The account in use is marked by its own icon (a person with a check, a spinner while switching), so the
                    // right end keeps only the chevron.
                    // The account being switched to shows the spinner; the one in use a green check until it's done.
                    .child(div().pt(px(1.)).child(if target { icons::spinner(13., p.muted).into_any_element() }
                        else { Icon::new(if active { IconName::UserRoundCheck } else { IconName::UserRound }).size(px(13.)).text_color(if active { p.success } else { p.faint }).into_any_element() }))
                    .child(v_flex().flex_1().min_w_0().gap(px(1.))
                        .child(h_flex().gap_1p5().min_w_0()
                            .child(div().flex_shrink_0().text_size(px(ui - 1.)).font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM }).text_color(p.text).child(s.profile.clone()))
                            .when(active, |d| d.child(div().flex_shrink_0().px(px(5.)).rounded(px(4.)).bg(p.success.opacity(0.14)).text_size(px(ui - 3.)).text_color(p.success).child("in use")))
                            .child(div().min_w_0().truncate().text_size(px(ui - 1.5)).text_color(p.muted).child(s.account.clone())))
                        .children(lines)
                        .when(open, |d| d.child(v_flex().pt(px(3.)).gap(px(1.)).children(details.into_iter().map(|(k, v)| h_flex().gap_2().items_start().text_size(px(ui - 2.))
                            .child(div().flex_shrink_0().w(px(64.)).text_color(p.faint).child(k))
                            .child(div().flex_1().min_w_0().text_color(p.muted).child(v)))))))
                    .child(super::view::hover_action(("account-more", i), if open { IconName::ChevronDown } else { IconName::ChevronRight }, if open { "Hide details" } else { "Details" }, p,
                        cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); if !ws.accounts_open.remove(&toggle_key) { ws.accounts_open.insert(toggle_key.clone()); } cx.notify(); })))
                    .when(!active && !switching, |d| d.on_click(cx.listener(move |ws, _, _, cx| ws.switch_account(tool.clone(), profile.clone(), cx)))));
            }
            let auto = self.state.settings.auto_switch_accounts;
            block = block.child(h_flex().id("account-auto").px_2p5().py(px(6.)).gap_2().border_t_1().border_color(p.border).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                .tip("When the account in use reaches 90% of its 5-hour limit or 95% of its week, Parcel switches to the saved account with the most left")
                .child(super::view::checkbox("account-auto-box".into(), auto, p, cx.listener(|ws, _, _, cx| { cx.stop_propagation(); ws.set_auto_switch(cx); })))
                .child(div().text_size(px(ui - 1.5)).text_color(p.text).child("Switch automatically near a limit"))
                .on_click(cx.listener(|ws, _, _, cx| ws.set_auto_switch(cx))));
            col = col.child(block);
        }
        if key == "claude" {
            // With accounts above, their limits are there (aisw reads them); Parcel itself never uses the sign-in.
            let read_by_aisw = self.accounts.iter().any(|a| a.tool == "claude" && !a.saved.is_empty());
            return col.child(note(if read_by_aisw { "Limits come from aisw. Parcel never uses Claude Code's sign-in. Spend comes from Claude Code's own logs." } else { "Claude's plan limits aren't shown: Parcel never uses Claude Code's sign-in. Spend comes from Claude Code's own logs." }.into())).into_any_element();
        }
        if list.is_empty() { return col.child(note("No limits reported for this account.".into())).into_any_element(); }

        let bind = binding(&list).cloned();
        if let Some(b) = &bind {
            let left = (100. - b.used).clamp(0., 100.);
            let pc = pace(b);
            let chart = if self.usage_chart { self.pace_chart(key, b, grow, p) } else { None };
            let big = ui + 10.;
            let gauge = chart.is_none().then(|| self.gauge(b, grow, p));
            let compact = chart.is_some();
            col = col.children(gauge).child(v_flex().px_2().gap_0p5().when(!compact, |d| d.items_center())
                .when(compact, |d| d.child(h_flex().items_baseline().gap_2()
                    .child(div().text_size(px(big)).font_weight(FontWeight::BOLD).text_color(p.text).child(super::view::ticker("limit-hero", &format!("{}%", left.round() as i64))))
                    .child(div().text_size(px(ui)).text_color(p.muted).child(format!("{} left", b.label.replace(" · ", " "))))))
                .when_some(pc, |d, pc| d.child(h_flex().gap_2().text_size(px(ui - 1.))
                    .child(div().text_color(if pc.over > 2. { p.warning } else { p.muted }).child(
                        if pc.over > 2. { format!("{}% behind pace", pc.over.round() as i64) }
                        else if pc.over < -2. { format!("{}% ahead of pace", (-pc.over).round() as i64) } else { "On pace".to_string() }))
                    .when_some(pc.runs_out, |d, t| d.child(div().text_color(p.muted).child(format!("Runs out {}", clock(t))))))));
            col = col.children(chart);
        }
        for l in &list { col = col.child(self.limit_row(l, bind.as_ref() == Some(l), grow, p)); }

        // The estimate behind "Runs out", on request.
        let open = self.usage_details;
        let mut details = v_flex().gap_1()
            .child(h_flex().id("usage-details").h(px(30.)).px_2().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover)).text_size(px(ui - 0.5)).text_color(p.text)
                .child(div().flex_1().child("Usage details"))
                .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(13.)).text_color(p.faint))
                .on_click(cx.listener(|ws, _, _, cx| { ws.usage_details = !ws.usage_details; cx.notify(); })));
        if open {
            let runs = bind.as_ref().and_then(pace).and_then(|pc| pc.runs_out);
            details = details
                .child(div().px_2().text_size(px(ui - 0.5)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(match runs {
                    Some(t) => format!("At this pace, it may run out {}", clock(t)),
                    None => "At this pace, it lasts until it resets".to_string(),
                }))
                .child(note("An estimate from your average use since this window began. It moves as your use changes; the reset time doesn't.".into()))
                .child(note(format!("Limits and reset times come from {name}. A limit shows only when it's reported for this account.")));
        }
        col.child(div().h(px(1.)).mx_2().bg(p.border)).child(details).into_any_element()
    }

    /// Accounts: every provider with its binding limit, the one shown marked; tools with no limits yet below.
    fn render_accounts(&self, usage: &crate::usage::Usage, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let grow = self.usage_progress();
        let mut list = v_flex().gap_0p5();
        for (i, (key, name, limits)) in self.limit_providers(usage).into_iter().enumerate() {
            let chosen = (self.usage_provider == 1) == (key == "codex");
            let mut b = binding(&limits).cloned();
            // Every window reported has started over since: nothing is used (the same as the rows count it).
            let started_over = b.is_none() && !limits.is_empty();
            // Claude's limits aren't read by Parcel: aisw reads them for the account in use, and when it reports none
            // this round (the provider asked to wait) the last ones known stand in, with their age.
            let claude = self.accounts.iter().find(|a| a.tool == "claude" && !a.saved.is_empty());
            let mut age = None;
            if key == "claude" && b.is_none() {
                if let Some(a) = claude {
                    let now = now_secs();
                    let active = a.saved.iter().find(|s| s.active);
                    let (u, live) = crate::accounts::shown_usage(true, a.usage.as_ref(), active.and_then(|s| s.usage.as_ref()));
                    if let Some(u) = u.map(|u| if live { u.at(now) } else { u.aged(active.and_then(|s| s.as_of), now) }) {
                        let five = u.five_hour_percent.map(|v| crate::usage::Limit { label: "5-hour".into(), used: v, resets_at: u.five_hour_resets_at.as_deref().and_then(crate::usage::parse_time).filter(|t| *t > now), window: Some(5 * 3600) });
                        let week = u.week_percent.map(|v| crate::usage::Limit { label: "Weekly".into(), used: v, resets_at: u.week_resets.filter(|t| *t > now), window: Some(7 * 86_400) });
                        // The one with the least left binds; on a tie the week, which lasts longer.
                        b = match (five, week) { (Some(f), Some(w)) => Some(if f.used > w.used { f } else { w }), (f, w) => f.or(w) };
                        if !live { age = active.and_then(|s| s.as_of); }
                    }
                }
            }
            let left = if started_over { Some(100.) } else { b.as_ref().map(|b| (100. - b.used).clamp(0., 100.)) };
            let color = left.map(|l| self.left_color(l, p)).unwrap_or(p.muted);
            let ago = |at: u64| { let m = (now_secs() - at as i64).max(0) / 60; if m < 60 { format!("{m} min ago") } else if m < 48 * 60 { format!("{} h ago", m / 60) } else { format!("{} days ago", m / 1440) } };
            let sub = match &b { Some(b) => format!("{}{}{}", b.label.split(" · ").next().unwrap_or_default(), b.resets_at.map(|t| format!(", until {}", clock(t))).unwrap_or_default(),
                    age.map(|at| format!(" · {}", ago(at))).unwrap_or_default()),
                None if started_over => "Limits have reset".into(),
                None if key == "claude" && claude.is_some() => "Limits can't be read right now".into(),
                None if key == "claude" => "Plan limits aren't shown".into(),
                None => "No limits reported".into() };
            list = list.child(h_flex().id(("account", i)).px_2().py_2().gap_3().rounded(px(8.)).cursor_pointer().when(chosen, |d| d.bg(p.hover)).hover(|d| d.bg(p.hover_strong))
                .child(cli_icons::tool_icon(key, 22., p))
                .child(v_flex().flex_1().min_w_0()
                    .child(h_flex().gap_1p5().text_size(px(ui)).text_color(p.text).child(name).when(chosen, |d| d.child(div().size(px(6.)).rounded_full().bg(p.success))))
                    .child(div().text_size(px(ui - 1.5)).text_color(p.muted).truncate().child(sub)))
                .when_some(left, |d, l| d.child(v_flex().w(px(68.)).items_end().gap_1()
                    .child(div().text_size(px(ui)).font_weight(FontWeight::SEMIBOLD).text_color(if l > 45. { p.text } else { color }).child(super::view::ticker(&format!("acct-{key}"), &format!("{}%", l.round() as i64))))
                    .child(div().h(px(3.)).w_full().rounded_full().bg(p.hover_strong).child(div().h_full().rounded_full().bg(color).w(relative((l / 100.) as f32 * grow))))))
                .on_click(cx.listener(move |ws, _, _, cx| { ws.usage_provider = if key == "codex" { 1 } else { 0 }; ws.usage_page = 0; ws.usage_tab = 1; cx.notify(); })));
        }
        // Antigravity: who is signed in; it reports its limit only once it is reached, with when it resets.
        if let Some(a) = &usage.agy {
            // Read at the last scan: once the reset has passed the limit is over, whatever the scan said.
            let (sub, warn) = match a.resets_at.filter(|t| *t > now_secs()) { Some(t) => (format!("Limit reached, until {}", clock(t)), true), None => ("No limits reported".to_string(), false) };
            list = list.child(h_flex().id("account-agy").px_2().py_2().gap_3().rounded(px(8.))
                .child(cli_icons::tool_icon("agy", 22., p))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_size(px(ui)).text_color(p.text).child("Antigravity"))
                    .child(div().text_size(px(ui - 1.5)).text_color(if warn { p.warning } else { p.muted }).truncate().child(sub))
                    .child(div().text_size(px(ui - 1.5)).text_color(p.faint).truncate().child(a.email.clone()))));
        }
        let quiet: Vec<String> = self.cli_tools.iter().map(|t| crate::resume::base(&t.command))
            .filter(|b| !matches!(b.as_str(), "claude" | "codex" | "ssh") && !(usage.agy.is_some() && b == "agy"))
            .map(|b| notifications::agent_name(&b)).collect();
        v_flex().gap_1().child(list)
            .when(!quiet.is_empty(), |d| d.child(div().h(px(1.)).mx_2().bg(p.border)).child(div().px_2().py_1().text_size(px(ui - 1.5)).text_color(p.muted).child(format!("No usage yet from {}", quiet.join(", ")))))
            .into_any_element()
    }

    /// The current agent tab's conversation, when the active tab is a Claude Code session.
    fn active_conversation(&self, cx: &App) -> Option<String> {
        match &self.active()?.kind { TabKind::Terminal { view, .. } => view.read(cx).agent_session.clone(), _ => None }
    }

    /// "$170.20" for the current project, in the title bar. Nothing when the project has no spend.
    pub(super) fn render_usage_pill(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let usage = self.usage.as_ref()?;
        let root = self.current()?.root.clone();
        let total = usage.for_root(&root);
        // The limit closest to running out (of the provider the Limits tab shows), as a ring beside the spend.
        let limit = {
            let providers = self.limit_providers(usage);
            let pick = providers.iter().position(|x| x.0 == if self.usage_provider == 1 { "codex" } else { "claude" }).unwrap_or(0);
            providers.get(pick).filter(|x| !x.2.is_empty()).or_else(|| providers.iter().find(|x| !x.2.is_empty())).and_then(|(_, name, list)| binding(list).cloned().map(|l| (name.to_string(), l)))
        };
        if total < 0.01 && limit.is_none() { return None; }
        let ring = limit.map(|(name, l)| {
            let left = (100. - l.used).clamp(0., 100.);
            let color = self.left_color(left, p);
            div().id("usage-ring").flex().items_center().pl_1().h_full()
                .tip(format!("{name} {}: {}% left. Click for limits", l.label.replace(" · ", " "), left.round() as i64))
                .child(icons::ring(13., (left / 100.) as f32, color))
                .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
                .on_click(cx.listener(|ws, _, _, cx| { cx.stop_propagation(); ws.usage_open = !(ws.usage_open && ws.usage_tab == 1); ws.usage_tab = 1; ws.usage_page = 0; if ws.usage_open { ws.refresh_saved_limits_if_old(cx); } cx.notify(); }))
        });
        let ui = metrics::small();
        let anchor = self.usage_anchor.clone();
        // Odometer state is per id and shared by every window; a second window (⌘⌥N) showing another project
        // would otherwise reset this one's turn every frame, so the id carries this workspace.
        let me = cx.entity().entity_id();
        // Flat and tight, like a title-bar control: no shadow, 22 px tall, 7 px either side of the text.
        Some(h_flex().id("usage-pill").relative().h(px(22.)).px(px(7.)).rounded(px(6.)).bg(p.card).cursor_pointer().hover(|d| d.bg(p.window_solid))
            .child(canvas(move |b, _, _| anchor.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
            .tip("Agent spend in this project, estimated at API rates")
            .when(total >= 0.01, |d| d.child(div().text_size(px(ui)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(super::view::odometer(&format!("pill-total-{me}"), &money(total), ui))))
            .children(ring)
            .on_click(cx.listener(move |ws, _, _, cx| { ws.usage_open = !(ws.usage_open && ws.usage_tab == 0); ws.usage_tab = 0; ws.usage_page = 0; cx.notify(); }))
            .into_any_element())
    }

    /// The agent conversations open in this window's tabs and what each has cost: (tab, name, dollars).
    fn tab_conversations(&self, usage: &crate::usage::Usage, cx: &App) -> Vec<(u64, String, f64)> {
        let mut out = vec![];
        for tab in &self.tabs {
            let TabKind::Terminal { view, title, .. } = &tab.kind else { continue };
            let r = view.read(cx);
            let Some(session) = r.agent_session.as_ref() else { continue };
            let name = r.title.as_deref().map(|t| t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| title.clone());
            out.push((tab.id, name, usage.sessions.get(session).copied().unwrap_or(0.)));
        }
        out
    }

    /// Days the chosen range covers; "All" runs from the first day with spend (at least a week, at most a year).
    fn usage_days(&self, usage: &crate::usage::Usage, today: &str) -> usize {
        match [7usize, 30, 90, 0][self.usage_range.min(3)] {
            0 => usage.days.keys().next().and_then(|first| crate::usage::last_days(today, 3650).iter().position(|d| d == first)).map(|i| 3650 - i).unwrap_or(30).clamp(7, 365),
            n => n,
        }
    }

    /// Spend per sidebar project over the last `n` days, largest first: (project key, name, dollars). Folders that
    /// belong to no project are summed as "Other folders", last.
    fn project_spend(&self, usage: &crate::usage::Usage, n: usize, today: &str) -> Vec<(Option<String>, String, f64)> {
        let mut by_project: HashMap<String, f64> = HashMap::new();
        let mut other = 0.;
        for day in crate::usage::last_days(today, n) {
            let Some(folders) = usage.days.get(&day) else { continue };
            for (cwd, v) in folders {
                let cwd = Path::new(cwd);
                // The project whose folder (or one of its worktrees) holds this one most closely.
                let owner = self.projects.iter()
                    .flat_map(|pr| std::iter::once(pr.root.as_path()).chain(pr.worktrees.iter().map(|w| w.path.as_path())).map(move |r| (pr, r)))
                    .filter(|(_, r)| !r.as_os_str().is_empty() && cwd.starts_with(r))
                    .max_by_key(|(_, r)| r.as_os_str().len());
                match owner { Some((pr, _)) => *by_project.entry(pr.key.clone()).or_default() += v, None => other += v }
            }
        }
        let mut out: Vec<(Option<String>, String, f64)> = self.projects.iter()
            .filter_map(|pr| by_project.get(&pr.key).filter(|v| **v >= 0.01).map(|v| (Some(pr.key.clone()), pr.name.clone(), *v))).collect();
        out.sort_by(|a, b| b.2.total_cmp(&a.2));
        out.dedup_by(|a, b| a.0 == b.0);
        if other >= 0.01 { out.push((None, "Other folders".into(), other)); }
        out
    }

    pub(super) fn render_usage(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let usage = self.usage.clone().unwrap_or_default();
        let me = cx.entity().entity_id();
        // Under the pill, its right edge on the pill's.
        let vw = self.viewport_w.get();
        let (top, right) = match self.usage_anchor.get() {
            Some(b) => (b.bottom() + px(6.), (vw - b.right()).max(px(8.))),
            None => (px(super::view::TITLE_H - 2.), px(16.)),
        };
        let width = 340.;
        let max_h = (self.viewport_h.get() - top - px(12.)).max(px(160.));
        let pop = v_flex().id("usage-pop").absolute().top(top).right(right).w(px(width)).max_w(vw - px(16.)).max_h(max_h).overflow_y_scroll().p_4().gap_3()
            .rounded(px(metrics::POPUP_RADIUS)).bg(p.peek).border_1().border_color(p.card_border).occlude()
            .shadow(super::view::popup_shadow(p));
        let grow = self.usage_progress();
        let tabs = self.tab_conversations(&usage, cx);
        let today = crate::usage::today();
        let n = self.usage_days(&usage, &today);
        let range_label = if self.usage_range.min(3) == 3 { "All time".to_string() } else { format!("Last {n} days") };
        let back = |title: String, cx: &mut Context<Self>| h_flex().h(px(32.)).px_1().gap_1()
            .child(div().id("usage-back").size(px(24.)).flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(Icon::new(IconName::ChevronLeft).size(px(14.)).text_color(p.icon))
                .on_click(cx.listener(|ws, _, _, cx| { ws.usage_page = 0; cx.notify(); })))
            .child(div().text_size(px(ui + 0.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title));

        // Accounts: the providers whose limits can be shown.
        if self.usage_page == 3 {
            let grow = self.usage_progress();
            // Read again: the limits Parcel scans, and every saved account's through aisw.
            let reading = self.usage_refreshing || self.accounts_asked;
            let refresh = div().id("accounts-refresh").size(px(24.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).tip_anyway("Read again")
                .child(if reading { icons::spinner(12., p.icon).into_any_element() } else { Icon::new(IconName::RefreshCw).size(px(13.)).text_color(p.icon).into_any_element() })
                .on_click(cx.listener(|ws, _, _, cx| {
                    ws.refresh_usage(cx);
                    if crate::accounts::available() && !ws.accounts_refreshing { ws.accounts_asked = true; ws.refresh_accounts_with(true, cx); }
                    cx.notify();
                }));
            let head = h_flex().pr_1().child(div().flex_1().min_w_0().child(back("Accounts".into(), cx))).child(refresh);
            return pop.p_2().gap_1().child(head).child(self.render_accounts(&usage, p, cx))
                .child(canvas(|_, _, _| {}, move |_, _, window, _| if grow < 1. { window.request_animation_frame(); }).size_0())
                .into_any_element();
        }

        // Every project's spend in the chosen range.
        if self.usage_page == 2 {
            let rows = self.project_spend(&usage, n, &today);
            let top = rows.first().map(|r| r.2).unwrap_or(0.).max(0.01);
            let mut list = v_flex().gap_0p5();
            for (i, (key, name, dollars)) in rows.into_iter().enumerate() {
                let current = key.is_some() && key == self.selected;
                let row = v_flex().id(("usage-project", i)).px_2().py_1p5().gap_1().rounded(px(7.)).when(current, |d| d.bg(p.hover))
                    .child(h_flex().gap_3().text_size(px(ui))
                        .child(div().flex_1().min_w_0().truncate().text_color(if key.is_some() { p.text } else { p.muted }).child(name))
                        .child(div().flex_shrink_0().text_color(p.text).child(money(dollars))))
                    .child(div().h(px(3.)).w_full().rounded_full().bg(p.hover_strong)
                        .child(div().h_full().rounded_full().bg(p.muted.opacity(0.6)).w(relative((dollars / top) as f32))));
                list = list.child(match key {
                    Some(key) => row.cursor_pointer().hover(|d| d.bg(p.hover))
                        .on_click(cx.listener(move |ws, _, _, cx| { ws.usage_open = false; ws.select_project(key.clone(), cx); cx.notify(); })).into_any_element(),
                    None => row.into_any_element(),
                });
            }
            let total: f64 = usage.daily(n, None, &today).iter().map(|(_, v)| v).sum();
            return pop.p_2().gap_1()
                .child(back("All projects".into(), cx))
                .child(h_flex().px_2().pb_1().justify_between().text_size(px(ui - 1.)).text_color(p.muted).child(range_label).child(div().text_color(p.text).child(money(total))))
                .child(list)
                .into_any_element();
        }

        // The open conversations, one by one.
        if self.usage_page == 1 {
            let mut list = v_flex().gap_0p5();
            for (i, (tab, name, dollars)) in tabs.iter().cloned().enumerate() {
                list = list.child(h_flex().id(("usage-tab", i)).h(px(32.)).px_2().gap_3().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(name))
                    .child(div().flex_shrink_0().text_size(px(ui)).text_color(p.muted).child(money(dollars)))
                    .on_click(cx.listener(move |ws, _, _, cx| { ws.usage_open = false; ws.activate_tab(tab, cx); cx.notify(); })));
            }
            if tabs.is_empty() { list = list.child(div().px_2().py_2().text_size(px(ui - 1.)).text_color(p.faint).child("No agent conversations open in tabs.")); }
            return pop.p_2().gap_1()
                .child(back("This workspace".into(), cx))
                .child(list)
                .into_any_element();
        }

        // Spend and Limits on tabs, so neither makes the other long.
        let this_tab = cx.entity().downgrade();
        let tab = self.usage_tab.min(1);
        let tabs_seg = metrics::segmented_wide("usage-tab", &["Spend", "Limits"], tab, ui - 1., p, window, cx,
            move |i, _, cx| { let _ = this_tab.update(cx, |ws, cx| { ws.usage_tab = i; if i == 1 { ws.refresh_saved_limits_if_old(cx); } cx.notify(); }); });
        // The tabs, a refresh beside them, and a frame clock while the charts grow in.
        let reading = self.usage_refreshing || self.accounts_asked;
        let tabs_seg = h_flex().gap_1p5()
            .child(div().flex_1().min_w_0().child(tabs_seg))
            .child(div().id("usage-refresh").size(px(26.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover)).tip_anyway("Read again")
                .child(if reading { icons::spinner(12., p.icon).into_any_element() } else { Icon::new(IconName::RefreshCw).size(px(13.)).text_color(p.icon).into_any_element() })
                .on_click(cx.listener(|ws, _, _, cx| {
                    ws.usage_anim.set((u64::MAX, std::time::Instant::now()));
                    ws.refresh_usage(cx);
                    // The accounts' limits too, the ones not in use included (a request to the provider for each).
                    if crate::accounts::available() && !ws.accounts_refreshing { ws.accounts_asked = true; ws.refresh_accounts_with(true, cx); }
                })))
            .child(canvas(|_, _, _| {}, move |_, _, window, _| if grow < 1. { window.request_animation_frame(); }).size_0());
        if tab == 1 {
            let limits = self.render_limits(&usage, grow, p, window, cx);
            return pop.child(tabs_seg).child(limits).into_any_element();
        }

        let project = self.current();
        let root = project.map(|pr| pr.root.clone());
        // A worktree in use is "this worktree"; otherwise the project's name.
        let name = match project {
            Some(pr) if pr.worktrees.iter().any(|w| w.path == pr.root && !w.main) => "This worktree".to_string(),
            Some(pr) => pr.name.clone(),
            None => "This project".into(),
        };
        let total = root.as_ref().map(|r| usage.for_root(r)).unwrap_or(0.);
        let tools = root.as_ref().map(|r| usage.tools_for_root(r)).unwrap_or_default();
        let conversation = self.active_conversation(cx).and_then(|id| usage.sessions.get(&id).copied());
        let days = usage.daily(n, root.as_deref(), &today);
        let all_projects: f64 = usage.daily(n, None, &today).iter().map(|(_, v)| v).sum();
        let period: f64 = days.iter().map(|(_, v)| v).sum();
        let average = period / n as f64;
        let max = days.iter().map(|(_, v)| *v).fold(0., f64::max).max(0.01);
        let this = cx.entity().downgrade();
        let range = metrics::segmented_wide("usage-range", &["7D", "30D", "90D", "All"], self.usage_range.min(3), ui - 1., p, window, cx,
            move |i, _, cx| { let _ = this.update(cx, |ws, cx| { ws.usage_range = i; cx.notify(); }); });
        // Daily bars to scale; today's is darker.
        let mut bars = h_flex().h(px(84.)).w_full().items_end().gap(px(if n > 60 { 1. } else { 2. }));
        for (i, (day, v)) in days.iter().enumerate() {
            let h = ((v / max * 84.) as f32 * grow).max(if *v > 0. { 2. } else { 1. }) as f64;
            let last = i + 1 == days.len();
            bars = bars.child(div().id(("usage-bar", i)).flex_1().min_w(px(1.)).h(px(h as f32)).rounded_t(px(2.))
                .bg(if *v <= 0. { p.border } else if last { p.text.opacity(0.7) } else { p.muted.opacity(0.45) })
                .tip(format!("{} · {}", short_date(day), money(*v))));
        }
        let first = days.first().map(|(d, _)| short_date(d)).unwrap_or_default();
        let tab_total: f64 = tabs.iter().map(|t| t.2).sum();
        let row = |id: &'static str| h_flex().id(id).px_3().py_2().gap_3().rounded(px(8.)).bg(p.hover).text_size(px(ui - 0.5));
        pop
            .child(tabs_seg)
            .child(v_flex().gap_0p5()
                .child(div().text_size(px(ui - 1.)).text_color(p.muted).truncate().child(name))
                .child(div().text_size(px(ui + 14.)).font_weight(FontWeight::BOLD).text_color(p.text).child(super::view::odometer(&format!("usage-total-{me}"), &money(total), ui + 14.)))
                .when(!tools.is_empty(), |d| d.child(h_flex().flex_wrap().gap_x_3().gap_y_0p5().text_size(px(ui - 1.))
                    .children(tools.iter().map(|(tool, v)| h_flex().gap_1p5()
                        .child(cli_icons::tool_icon(match tool.as_str() { "Codex" => "codex", "OpenCode" => "opencode", _ => "claude" }, 12., p))
                        .child(div().text_color(p.muted).child(tool.clone()))
                        .child(div().text_color(p.text).child(super::view::odometer(&format!("usage-tool-{me}-{tool}"), &money(*v), ui - 1.)))))))
                .when_some(conversation, |d, c| d.child(h_flex().gap_1p5().text_size(px(ui - 1.)).child(div().text_color(p.muted).child("This conversation")).child(div().text_color(p.text).child(money(c))))))
            .child(div().h(px(1.)).bg(p.border))
            .child(range)
            .child(h_flex().items_end().gap_3()
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_size(px(ui - 1.)).text_color(p.muted).child(range_label))
                    .child(div().text_size(px(ui + 6.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(super::view::odometer(&format!("usage-period-{me}"), &money(period), ui + 6.))))
                .child(v_flex().flex_shrink_0().items_end()
                    .child(div().text_size(px(ui - 1.)).text_color(p.muted).child("Daily average"))
                    .child(div().text_size(px(ui + 1.)).text_color(p.text).child(super::view::odometer(&format!("usage-average-{me}"), &money(average), ui + 1.)))))
            .child(bars)
            .child(h_flex().justify_between().text_size(px(ui - 2.)).text_color(p.faint).child(first).child("Today"))
            .child(row("usage-workspace").cursor_pointer().hover(|d| d.bg(p.hover_strong))
                .child(div().flex_1().min_w_0().truncate().text_color(p.text).child("This workspace"))
                .child(div().flex_shrink_0().text_color(p.muted).child(format!("{} tab{}", tabs.len(), if tabs.len() == 1 { "" } else { "s" })))
                .child(div().flex_shrink_0().text_color(p.text).child(money(tab_total)))
                .child(Icon::new(IconName::ChevronRight).size(px(13.)).text_color(p.faint))
                .on_click(cx.listener(|ws, _, _, cx| { ws.usage_page = 1; cx.notify(); })))
            .child(row("usage-all").cursor_pointer().hover(|d| d.bg(p.hover_strong))
                .child(div().flex_1().min_w_0().truncate().text_color(p.text).child("All projects"))
                .child(div().flex_shrink_0().text_color(p.text).child(money(all_projects)))
                .child(Icon::new(IconName::ChevronRight).size(px(13.)).text_color(p.faint))
                .on_click(cx.listener(|ws, _, _, cx| { ws.usage_page = 2; cx.notify(); })))
            .child(h_flex().items_start().gap_1p5().text_size(px(ui - 2.)).text_color(p.faint)
                .child(div().pt(px(1.)).child(Icon::new(IconName::Info).size(px(12.))))
                .child(div().flex_1().min_w_0().child("Estimated at API rates. Spend from logs since deleted is kept.")))
            .into_any_element()
    }
}

/// "Oct 5" for "2026-10-05".
fn short_date(day: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m = day.get(5..7).and_then(|m| m.parse::<usize>().ok()).filter(|m| (1..=12).contains(m));
    let d = day.get(8..10).and_then(|d| d.parse::<u32>().ok());
    match (m, d) { (Some(m), Some(d)) => format!("{} {d}", MONTHS[m - 1]), _ => day.to_string() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn money_has_thousands_and_cents() {
        assert_eq!(super::money(7021.284), "$7,021.28");
        assert_eq!(super::money(0.999), "$1.00");
        assert_eq!(super::money(170.2), "$170.20");
    }

    #[test]
    fn short_dates() {
        assert_eq!(super::short_date("2026-10-05"), "Oct 5");
        assert_eq!(super::short_date("unknown"), "unknown");
    }
}
