use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::action::AudioRoom;
use crate::app::App;
use crate::display;

use super::{focused_border, selection_style};

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);
    #[cfg(not(feature = "audio-pulse"))]
    draw_maximum_toggle(frame, sections[0], app);
    #[cfg(feature = "audio-pulse")]
    {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1); 3])
            .split(sections[0]);
        draw_maximum_toggle(frame, rows[0], app);
        draw_tunnel_toggles(frame, rows[1], app);
        draw_master(frame, rows[2], app);
    }

    let cards = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(25); 4])
        .split(sections[1]);
    for (index, room) in AudioRoom::ALL.iter().enumerate() {
        draw_room(frame, cards[index], app, index, room.as_str());
    }
}

fn draw_maximum_toggle(frame: &mut Frame, area: Rect, app: &App) {
    let focused = app.audio.focus == AudioRoom::ALL.len() * 4;
    let checked = if app.audio.raise_maximum_volume {
        "[x]"
    } else {
        "[ ]"
    };
    let style = if focused {
        selection_style(&app.theme)
    } else {
        Style::default().fg(app.theme.foreground)
    };
    frame.render_widget(
        Paragraph::new(format!("{checked} Raise maximum volume (allow up to 200%)"))
            .style(style)
            .alignment(Alignment::Left),
        area,
    );
}

/// One toggle per place: whether this computer has a sink that plays there.
#[cfg(feature = "audio-pulse")]
fn draw_tunnel_toggles(frame: &mut Frame, area: Rect, app: &App) {
    use ratatui::text::{Line, Span};
    use subraumctl_audio::Place;

    let first = AudioRoom::ALL.len() * 4 + 1;
    let mut spans = vec![Span::raw("Play to:")];
    for place in Place::ALL {
        let connected = app.audio_pulse.connected(place);
        let has_host = app.options.audio.hosts.get(place).is_some();
        let mark = match connected {
            _ if !has_host => "[-]",
            Some(true) => "[x]",
            Some(false) => "[ ]",
            None => "[?]",
        };
        let name = match place {
            Place::Room(room) => room.as_str(),
            Place::Master => "all",
        };
        let style = if app.audio.focus == first + place.index() {
            selection_style(&app.theme)
        } else if connected == Some(true) {
            // Whatever plays there is audible in the room.
            Style::default()
                .fg(app.theme.warning)
                .add_modifier(Modifier::BOLD)
        } else if has_host {
            Style::default().fg(app.theme.foreground)
        } else {
            Style::default().fg(app.theme.muted)
        };
        spans.push(Span::raw(" "));
        spans.push(Span::styled(format!("{mark} {name}"), style));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().fg(app.theme.foreground)),
        area,
    );
}

#[cfg(feature = "audio-pulse")]
fn draw_master(frame: &mut Frame, area: Rect, app: &App) {
    let color = if app.audio_pulse.unavailable.is_some() {
        app.theme.error
    } else {
        app.theme.muted
    };
    frame.render_widget(
        Paragraph::new(crate::audio::master_note(&app.audio_pulse))
            .style(Style::default().fg(color)),
        area,
    );
}

fn draw_vertical_slider(
    frame: &mut Frame,
    area: Rect,
    volume: Option<u8>,
    focused: bool,
    expanded: bool,
    theme: &crate::color::Theme,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .title("Volume")
        .border_style(focused_border(theme, focused));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height < 2 {
        return;
    }

    // Unknown until a volume was set in this session or read from the room.
    let label = Paragraph::new(display::or_unknown(volume, |volume| format!("{volume}%")))
        .alignment(Alignment::Center)
        .style(
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
    let label_area = Rect::new(inner.x, inner.y, inner.width, 1);
    frame.render_widget(label, label_area);

    let track_y = inner.y.saturating_add(1);
    let track_height = inner.height.saturating_sub(1);
    let scale = if expanded { 200 } else { 100 };
    let filled =
        (track_height as u32 * volume.unwrap_or(0).min(scale) as u32 / scale as u32) as u16;
    let filled_start = track_y + track_height.saturating_sub(filled);
    let track_style = Style::default().fg(theme.border);
    let fill_style = if focused {
        selection_style(theme)
    } else {
        Style::default().fg(theme.accent)
    };
    let center_x = inner.x + inner.width / 2;
    for offset in 0..track_height {
        let y = track_y + offset;
        let filled_cell = y >= filled_start && filled > 0;
        let symbol = if filled_cell { "█" } else { "│" };
        let style = if filled_cell { fill_style } else { track_style };
        frame.buffer_mut().set_string(center_x, y, symbol, style);
    }
}

/// Rows below the room controls for what pactl reads back. They take the
/// place of the card's empty top and bottom rows, so four rooms still fit a
/// 24-row terminal.
#[cfg(feature = "audio-pulse")]
const NOTE_ROWS: u16 = 2;
#[cfg(feature = "audio-pulse")]
const CARD_MARGIN: u16 = 0;
#[cfg(not(feature = "audio-pulse"))]
const NOTE_ROWS: u16 = 0;
#[cfg(not(feature = "audio-pulse"))]
const CARD_MARGIN: u16 = 1;

fn draw_room(frame: &mut Frame, area: Rect, app: &App, index: usize, name: &str) {
    let focused_volume = app.audio.focus == index * 4;
    let focused_mute = app.audio.focus == index * 4 + 1;
    let focused_attach = app.audio.focus == index * 4 + 2;
    let focused_detach = app.audio.focus == index * 4 + 3;
    let inner = Block::default()
        .borders(Borders::ALL)
        .title(name)
        .border_style(focused_border(
            &app.theme,
            focused_volume || focused_mute || focused_attach || focused_detach,
        ))
        .style(
            Style::default()
                .bg(app.theme.background)
                .fg(app.theme.foreground),
        );
    let content = inner.inner(area);
    frame.render_widget(inner, area);

    let parts = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(1)
        .vertical_margin(CARD_MARGIN)
        .constraints([
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(NOTE_ROWS),
        ])
        .split(content);
    let volume = app.audio.volumes[index];
    draw_vertical_slider(
        frame,
        parts[0],
        volume,
        focused_volume,
        app.audio.raise_maximum_volume,
        &app.theme,
    );

    let muted = app.audio.muted[index];
    let detached = app.audio.detached[index];
    let mute_label = match muted {
        Some(true) => "[ MUTED ]",
        Some(false) => "[ MUTE ]",
        None => "[ MUTE ? ]",
    };
    let mute_style = if focused_mute {
        selection_style(&app.theme)
    } else if muted == Some(true) {
        Style::default()
            .fg(app.theme.warning)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(app.theme.foreground)
    };
    frame.render_widget(
        Paragraph::new(mute_label)
            .alignment(Alignment::Center)
            .style(mute_style),
        parts[1],
    );

    let attach_style = if focused_attach {
        selection_style(&app.theme)
    } else if detached == Some(false) {
        Style::default().fg(app.theme.success)
    } else {
        Style::default().fg(app.theme.muted)
    };
    let detach_style = if focused_detach {
        selection_style(&app.theme)
    } else if detached == Some(true) {
        Style::default().fg(app.theme.warning)
    } else {
        Style::default().fg(app.theme.muted)
    };
    frame.render_widget(
        Paragraph::new(if detached.is_none() {
            "[a] Attach ?"
        } else {
            "[a] Attach"
        })
        .alignment(Alignment::Center)
        .style(attach_style),
        parts[2],
    );
    frame.render_widget(
        Paragraph::new(if detached.is_none() {
            "[d] Detach ?"
        } else {
            "[d] Detach"
        })
        .alignment(Alignment::Center)
        .style(detach_style),
        parts[3],
    );

    #[cfg(feature = "audio-pulse")]
    {
        use subraumctl_audio::Reading;

        let reading = app.audio_pulse.readings[index].as_ref();
        let color = match reading {
            Some(Reading::Unreachable(_)) => app.theme.warning,
            _ => app.theme.muted,
        };
        // The full width of the card: a narrow one wraps "host unreachable".
        let area = Rect::new(content.x, parts[4].y, content.width, parts[4].height);
        frame.render_widget(
            Paragraph::new(crate::audio::room_note(reading))
                .alignment(Alignment::Center)
                .wrap(ratatui::widgets::Wrap { trim: true })
                .style(Style::default().fg(color)),
            area,
        );
    }
}
