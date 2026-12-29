//! ADR-106: the windows of "If I go silent".

use termchat_engine::engine::silence::{MAX_SILENCE_CONTACTS, SILENCE_LOCK};

use super::*;
use crate::app::silence::{Plan, Silence};

const TITLE: &str = "if I go silent";

pub(super) fn draw(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, window_: &Silence) {
    match window_ {
        Silence::Show if m.engine.silence().is_none() => sent(f, t, h, m),
        Silence::Show => show(f, t, h, m),
        Silence::To(plan, at) => to(f, t, h, m, (plan, *at)),
        Silence::Write(plan) => {
            let mut lines = vec![
                Line::from(format!("After {} days without me", plan.days)),
                Line::from("Your words, after the first line:"),
                field(t, &plan.text, Some(plan.text.cursor_chars()), 56),
            ];
            lines.extend(error(t, plan));
            let buttons = [
                ("↵ next", true, key(KeyCode::Enter)),
                ("tab days", false, key(KeyCode::Tab)),
                ("esc back", false, key(KeyCode::Esc)),
            ];
            window(f, t, h, TITLE, lines, &buttons, 60, false);
        }
        Silence::Ask(plan) => ask(f, t, h, m, plan),
        Silence::Lock => {
            let lines = plain(SILENCE_LOCK);
            let buttons = [
                ("y lock anyway", false, key(KeyCode::Char('y'))),
                ("esc cancel", true, key(KeyCode::Esc)),
            ];
            window(f, t, h, "lock by itself?", lines, &buttons, 60, true);
        }
    }
}

fn plain(text: &str) -> Vec<Line<'static>> {
    text.lines().map(|l| Line::from(l.to_string())).collect()
}

fn error(t: &Palette, plan: &Plan) -> Option<Line<'static>> {
    (!plan.error.is_empty()).then(|| Line::styled(plan.error.clone(), Style::new().fg(t.red)))
}

fn show(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main) {
    let text = m.engine.silence_says();
    let close = ("esc close", true, key(KeyCode::Esc));
    let keeper = [
        ("s change", false, key(KeyCode::Char('s'))),
        ("o turn off", false, key(KeyCode::Char('o'))),
        close,
    ];
    let other = [
        ("s keep it here instead", false, key(KeyCode::Char('s'))),
        close,
    ];
    let buttons: &[Button] = match m.engine.silence_plan() {
        Some(_) => &keeper,
        None => &other,
    };
    window(f, t, h, TITLE, plain(&text), buttons, 64, false);
}

fn sent(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main) {
    let lines = plain(&m.engine.silence_went());
    let buttons = [
        ("b I am back", true, key(KeyCode::Char('b'))),
        ("d do not write", false, key(KeyCode::Char('d'))),
        ("esc later", false, key(KeyCode::Esc)),
    ];
    window(f, t, h, "your message went out", lines, &buttons, 60, false);
}

fn to(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, (plan, at): (&Plan, usize)) {
    let rows: Vec<_> = (m.silence_people().into_iter())
        .map(|i| {
            let c = &m.engine.data.contacts[i];
            let mark = if plan.to.contains(&c.key) { 'x' } else { '·' };
            (mark, fit(&name(m, c), 48))
        })
        .collect();
    // Only what fits, the highlighted row always in it.
    let page = usize::from(f.area().height.saturating_sub(8)).max(1);
    let from = (at + 1).saturating_sub(page).min(rows.len());
    let shown = &rows[from..rows.len().min(from + page)];
    let mut lines = vec![Line::from(format!(
        "Who gets it: {} of {MAX_SILENCE_CONTACTS}",
        plan.to.len()
    ))];
    if rows.is_empty() {
        lines.push(Line::from("No contact can get it yet."));
    }
    lines.extend(menu_rows(t, shown, at - from, 52));
    lines.extend(error(t, plan));
    let buttons = [
        ("↵ next", true, key(KeyCode::Enter)),
        ("space switch", false, key(KeyCode::Char(' '))),
        ("esc cancel", false, key(KeyCode::Esc)),
    ];
    window(f, t, h, TITLE, lines, &buttons, 56, false);
}

fn ask(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, plan: &Plan) {
    // The notice first, so that a small screen shows it without scrolling.
    let mut lines = plain(&m.engine.silence_asks(&plan.to, plan.days));
    let grey = Style::new().fg(t.subtext0);
    lines.extend((plan.message().lines()).map(|l| Line::styled(clean(l), grey)));
    let buttons = [
        ("y turn on", true, key(KeyCode::Char('y'))),
        ("esc back", false, key(KeyCode::Esc)),
    ];
    window(f, t, h, "turn it on?", lines, &buttons, 64, false);
}
