use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState, Wrap};

use crate::app::{App, FocusZone};
use crate::display::UNKNOWN;
use crate::hits::{Hit, table_rows};
use subraumctl_config::Source;

use super::{focused_border, panel, selection_style};

/// Shown where an option has no value.
const UNSET: &str = "-";

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let rows = Layout::vertical([Constraint::Min(4), Constraint::Length(4)]).split(area);
    let state = &app.settings;
    let muted = Style::default().fg(app.theme.muted);

    let items: Vec<Row> = state
        .rows
        .iter()
        .map(|setting| {
            let source_style = match setting.source {
                Source::Flag | Source::Env => Style::default().fg(app.theme.warning),
                Source::File => Style::default().fg(app.theme.accent),
                Source::Default => muted,
            };
            let file = setting.file_shown();
            // The file was edited since the start: the next start differs.
            // A flag or environment value hides the file either way.
            let pending = match setting.source {
                Source::Flag | Source::Env => false,
                Source::File => file != setting.shown(),
                Source::Default => file.is_some(),
            };
            Row::new(vec![
                Cell::from(setting.option.name()),
                Cell::from(setting.shown().unwrap_or_else(|| UNSET.into())),
                Cell::from(Span::styled(setting.source.as_str(), source_style)),
                Cell::from(Span::styled(
                    format!(
                        "{}{}",
                        file.unwrap_or_else(|| UNSET.into()),
                        if pending { " *" } else { "" }
                    ),
                    if pending {
                        Style::default().fg(app.theme.accent)
                    } else {
                        muted
                    },
                )),
            ])
        })
        .collect();
    let widths = [
        Constraint::Length(24),
        Constraint::Fill(1),
        Constraint::Length(7),
        Constraint::Fill(1),
    ];
    let header = Row::new(["Option", "In effect", "Source", "Config file"])
        .style(muted.add_modifier(Modifier::BOLD));
    let table = Table::new(items, widths)
        .header(header)
        .block(
            panel("Settings")
                .border_style(focused_border(&app.theme, app.zone == FocusZone::Content)),
        )
        .row_highlight_style(selection_style(&app.theme));
    let mut table_state = TableState::default();
    table_state.select((!state.rows.is_empty()).then_some(state.focus));
    frame.render_stateful_widget(table, rows[0], &mut table_state);
    app.hits
        .set_rows(Hit::SettingsRows, table_rows(rows[0]), table_state.offset());

    let context = &app.options.config;
    let file = match &context.path {
        _ if context.disabled => "Config file: not used (--no-config); nothing can be saved".into(),
        Some(path) => format!("Config file: {}", path.display()),
        None => format!("Config file: {UNKNOWN} (neither XDG_CONFIG_HOME nor HOME is set)"),
    };
    let help = state
        .rows
        .get(state.focus)
        .map(|setting| {
            let option = &setting.option;
            let mut help = format!("{}: {}", option.flag(), option.help);
            if !option.possible.is_empty() {
                help.push_str(&format!(" [{}]", option.possible.join(", ")));
            }
            help
        })
        .unwrap_or_default();
    let hint = vec![
        Line::from(help),
        Line::from(Span::styled(file, muted)),
        Line::from(
            "Edits are written to the config file and apply at the next start (* = pending).",
        ),
        Line::from("This session keeps the values under \"In effect\"; a flag or env value wins."),
    ];
    frame.render_widget(Paragraph::new(hint).wrap(Wrap { trim: true }), rows[1]);
}
