use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Style,
    widgets::{List, ListItem, Paragraph},
};

use super::{busy_label, focused_border, list_state, panel, selection_style};
use crate::heizung::Room;
use crate::tui::app::{App, FocusZone};
use crate::tui::display;

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let rows = Layout::vertical([Constraint::Min(3), Constraint::Length(2)]).split(area);
    let state = &app.heizung;
    // The service reports the time left at the moment of the reading; count
    // it down from there instead of freezing it until the next refresh.
    let elapsed = state.updated.map_or(0, |at| at.elapsed().as_secs());
    let mut items: Vec<ListItem> = Room::ALL
        .iter()
        .enumerate()
        .map(|(index, room)| {
            let selection = if state.selected[index] { 'x' } else { ' ' };
            let reading = match state.readings[index] {
                Some(reading) => format!(
                    "{:4.1} °C   {}",
                    reading.target,
                    display::countdown(reading.remaining_seconds.saturating_sub(elapsed))
                ),
                None => format!("{UNKNOWN:>4} °C   {UNKNOWN:>8}", UNKNOWN = display::UNKNOWN),
            };
            ListItem::new(format!("[{selection}] {:<7} {reading}", room.name()))
        })
        .collect();
    items.extend([
        ListItem::new(format!("Target: {:.1} °C", state.temperature())),
        ListItem::new(format!("Duration: {} min", state.duration)),
        ListItem::new(format!(
            "Apply to {} selected room(s)",
            state.selected_rooms().len()
        )),
        ListItem::new("Refresh status (all rooms)"),
    ]);
    frame.render_stateful_widget(
        List::new(items)
            .block(
                panel(if state.busy {
                    busy_label("Heizung — waiting…", state.queued.is_some())
                } else {
                    "Heizung — target / time remaining".into()
                })
                .border_style(focused_border(&app.theme, app.zone == FocusZone::Content)),
            )
            .highlight_style(selection_style(&app.theme))
            .highlight_symbol("> "),
        rows[0],
        &mut list_state(Some(state.focus)),
    );
    let age = display::refreshed(state.updated);
    frame.render_widget(
        Paragraph::new(format!("{age} — targets, not measured\n{}", state.message)).style(
            Style::default().fg(if state.error {
                app.theme.error
            } else {
                app.theme.muted
            }),
        ),
        rows[1],
    );
}
