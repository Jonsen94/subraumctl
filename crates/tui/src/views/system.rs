use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, Paragraph};

use crate::app::{App, FocusZone};
use crate::hits::{Hit, list_rows};

use super::{focused_border, list_state, panel, selection_style};

/// Below this height the panels shrink so that all of them stay visible at
/// the 80x24 minimum.
const ROOMY_HEIGHT: u16 = 20;

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let roomy = area.height >= ROOMY_HEIGHT;
    let network_height = match (cfg!(feature = "netdetect"), roomy) {
        (false, _) => 0,
        (true, true) => 4,
        (true, false) => 3,
    };
    #[cfg(feature = "self-update")]
    let area = draw_update(frame, area, app, roomy);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(if roomy { 7 } else { 1 }),
            Constraint::Length(network_height),
            Constraint::Min(4),
        ])
        .split(area);
    #[cfg(feature = "netdetect")]
    draw_network(frame, rows[1], app);
    let actions = rows[2];

    if roomy {
        let warning = vec![
            Line::from(Span::styled(
                "telinit off sends {\"args\":\"0\"} and stops services.",
                Style::default().fg(app.theme.error),
            )),
            Line::from("telinit on sends {\"args\":\"4\"}."),
            Line::from("Safe mode asks for confirmation before sending."),
        ];
        frame.render_widget(
            Paragraph::new(warning)
                .block(panel("Warning").border_style(focused_border(&app.theme, false))),
            rows[0],
        );
    } else {
        frame.render_widget(
            Paragraph::new(" telinit off stops services; safe mode asks first.")
                .style(Style::default().fg(app.theme.error)),
            rows[0],
        );
    }

    let items = vec![
        ListItem::new(Line::from(vec![
            Span::styled("on  ", Style::default().fg(app.theme.success)),
            Span::raw("telinit 4"),
        ])),
        ListItem::new(Line::from(vec![
            Span::styled("off ", Style::default().fg(app.theme.error)),
            Span::raw("telinit 0 (destructive)"),
        ])),
    ];
    let list = List::new(items)
        .block(
            panel("telinit")
                .border_style(focused_border(&app.theme, app.zone == FocusZone::Content)),
        )
        .highlight_style(selection_style(&app.theme))
        .highlight_symbol("> ");
    let mut state = list_state(Some(app.system.focus));
    frame.render_stateful_widget(list, actions, &mut state);
    app.hits
        .set_rows(Hit::SystemActions, list_rows(actions), state.offset());
}

#[cfg(feature = "netdetect")]
fn draw_network(frame: &mut Frame, area: Rect, app: &App) {
    use crate::network::NetworkState;

    let muted = Style::default().fg(app.theme.muted);
    let network = &app.network;
    let mut lines = Vec::new();
    if !app.options.network.is_active() {
        lines.push(Line::from(Span::styled(
            "not checked: detection is off",
            muted,
        )));
    } else if let Some(report) = &network.report {
        let color = match report.state {
            NetworkState::Inside => app.theme.success,
            NetworkState::Outside => app.theme.warning,
            NetworkState::Unknown => app.theme.muted,
        };
        lines.push(Line::from(vec![
            Span::styled(report.state.name(), Style::default().fg(color)),
            Span::raw(format!(" — {}", report.summary())),
        ]));
        let wifi = report.ssid.as_ref().map(|hint| {
            let verdict = if hint.matches {
                "expected"
            } else {
                "not expected"
            };
            format!("WiFi {} ({verdict})  ", hint.ssid)
        });
        lines.push(Line::from(vec![
            Span::raw(wifi.unwrap_or_default()),
            Span::styled(
                if network.busy {
                    "checking…"
                } else {
                    "r checks again"
                },
                muted,
            ),
        ]));
    } else {
        lines.push(Line::from(Span::styled("checking…", muted)));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .block(panel("Network").border_style(focused_border(&app.theme, false))),
        area,
    );
}

/// Draws the version and update panel at the bottom and returns the area
/// above it.
#[cfg(feature = "self-update")]
fn draw_update(frame: &mut Frame, area: Rect, app: &App, roomy: bool) -> Rect {
    use ratatui::widgets::Wrap;

    let lines = app.update_status_lines();
    // Reasons and errors are sentences; leave room for them to wrap when the
    // other panels can spare it.
    let height = if roomy {
        (lines.len() as u16 + 4).min(area.height / 2)
    } else {
        (lines.len() as u16 + 2).min(6)
    };
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(height)])
        .split(area);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(panel("Version").border_style(focused_border(&app.theme, false))),
        rows[1],
    );
    rows[0]
}
