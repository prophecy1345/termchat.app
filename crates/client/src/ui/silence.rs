//! ADR-106: the windows of "If I go silent".

use termchat_core::proto::Ed25519Key;
use termchat_engine::engine::silence::{MAX_SILENCE_CONTACTS, SILENCE_NOTICE};

use super::*;
use crate::app::plain::local;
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
            let lines = plain(
                "This device keeps the message for when you go silent. Once it locks, it sends nothing, unless \"termchat daemon\" runs here.",
            );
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

fn when(at: u64) -> String {
    let (day, time) = local(at);
    format!("{day}, {time}")
}

fn person(m: &Main, k: &Ed25519Key) -> String {
    let i = m.engine.index(k);
    i.map_or("a deleted contact".into(), |i| {
        name(m, &m.engine.data.contacts[i])
    })
}

fn people(m: &Main, keys: &[Ed25519Key]) -> String {
    let names: Vec<_> = keys.iter().map(|k| person(m, k)).collect();
    names.join(", ")
}

/// Our device `k`, by its label.
fn device(m: &Main, k: &Ed25519Key) -> String {
    let rows = m.engine.device_rows();
    let label = rows.into_iter().find(|(x, _)| x == k).map(|(_, l)| l);
    (label.filter(|l| !l.is_empty())).unwrap_or_else(|| fingerprint(k)[..11].into())
}

fn deaf(m: &Main) -> Option<String> {
    let names: Vec<_> = (m.engine.silence_deaf().iter())
        .map(|k| device(m, k))
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "Update termchat.app there, or using it will not count: {}.",
            names.join(", ")
        )
    })
}

fn error(t: &Palette, plan: &Plan) -> Option<Line<'static>> {
    (!plan.error.is_empty()).then(|| Line::styled(plan.error.clone(), Style::new().fg(t.red)))
}

fn show(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main) {
    let Some(on) = m.engine.silence() else { return };
    let mut text = match m.engine.silence_plan() {
        Some(plan) => {
            let mut text = format!("This device keeps the message for {}.", people(m, &plan.to));
            if let Some(seen) = on.seen {
                text += &format!("\nLast sign of you: {}", when(seen));
            }
            text
        }
        None => format!(
            "Your device {} keeps the message. It has to be on, online and unlocked.",
            device(m, &on.keeper)
        ),
    };
    text += &format!(
        "\nThe warning starts: {}. The message goes a day later.",
        when(on.due)
    );
    if m.engine.silence_plan().is_some() {
        text += &format!("\n\n{SILENCE_NOTICE}");
    }
    if let Some(deaf) = deaf(m) {
        text += &format!("\n\n{deaf}");
    }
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
    let mut lines = vec![Line::from("You were silent, so your message went to:")];
    for (k, at) in m.engine.silence_sent() {
        lines.push(Line::from(format!("{} · {}", person(m, k), when(*at))));
    }
    lines.push(Line::from(
        "It is off now. \"I am back\" sends them one line saying so.",
    ));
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
    // First, so that a small screen shows it without scrolling.
    let mut lines = plain(SILENCE_NOTICE);
    lines.push(Line::from(""));
    let other = (m.engine.silence()).filter(|s| s.keeper != m.engine.me());
    if let Some(on) = other {
        lines.extend(plain(&format!(
            "Your device {} keeps one now: it turns off once it hears of this.\n ",
            device(m, &on.keeper)
        )));
    }
    if let Some(deaf) = deaf(m) {
        lines.extend(plain(&format!("{deaf}\n ")));
    }
    lines.extend(plain(&format!(
        "After {} days without you every device of yours warns for a day, then this goes to {}:",
        plan.days,
        people(m, &plan.to)
    )));
    let grey = Style::new().fg(t.subtext0);
    lines.extend((plan.message().lines()).map(|l| Line::styled(clean(l), grey)));
    lines.push(Line::from(
        "They are not told now. Tell them yourself what to do then.",
    ));
    let buttons = [
        ("y turn on", true, key(KeyCode::Char('y'))),
        ("esc back", false, key(KeyCode::Esc)),
    ];
    window(f, t, h, "turn it on?", lines, &buttons, 64, false);
}
