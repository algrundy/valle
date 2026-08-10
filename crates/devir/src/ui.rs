use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap},
};

use crate::{
    app::{App, Editor, Screen},
    theme::*,
};

pub fn render(frame: &mut Frame, app: &App) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(10),
        Constraint::Length(2),
    ])
    .areas(frame.area());
    frame.render_widget(
        Block::default().style(Style::default().bg(VOID)),
        frame.area(),
    );
    render_header(frame, app, header);
    let [nav, main, inspector] = Layout::horizontal([
        Constraint::Length(23),
        Constraint::Min(44),
        Constraint::Length(34),
    ])
    .areas(body);
    render_nav(frame, app, nav);
    render_main(frame, app, main);
    render_inspector(frame, app, inspector);
    let color = if app.status_error { DANGER } else { MUTED };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" ● ", Style::default().fg(color)),
            Span::styled(&app.status, Style::default().fg(color)),
        ]))
        .style(Style::default().bg(PANEL)),
        footer,
    );
    if let Some(editor) = &app.editor {
        render_editor(frame, editor);
    }
}

fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let title = match app.screen {
        Screen::Components => "Components",
        Screen::Subsystems => "Subsystems",
        Screen::Deployments => "Deployments",
        Screen::Topology => "Topology",
    };
    let line = Line::from(vec![
        Span::styled(
            " ◆ ",
            Style::default().fg(MAGENTA).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "devir",
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled("  /  ", Style::default().fg(BORDER)),
        Span::styled(title, Style::default().fg(PURPLE)),
        Span::styled(
            "                         DEVELOPMENT ONLY",
            Style::default().fg(WARNING),
        ),
    ]);
    frame.render_widget(
        Paragraph::new(line)
            .block(
                Block::default()
                    .borders(Borders::BOTTOM)
                    .border_style(Style::default().fg(BORDER)),
            )
            .style(Style::default().bg(PANEL))
            .alignment(Alignment::Left),
        area,
    );
}

fn render_nav(frame: &mut Frame, app: &App, area: Rect) {
    let entries = [
        (Screen::Components, "1", "Components"),
        (Screen::Subsystems, "2", "Subsystems"),
        (Screen::Deployments, "3", "Deployments"),
        (Screen::Topology, "4", "Topology"),
    ];
    let items = entries.into_iter().map(|(screen, key, label)| {
        let selected = screen == app.screen;
        ListItem::new(Line::from(vec![
            Span::styled(
                format!(" {key} "),
                Style::default().fg(if selected { MAGENTA } else { MUTED }),
            ),
            Span::styled(
                label,
                Style::default()
                    .fg(if selected { TEXT } else { MUTED })
                    .add_modifier(if selected {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ),
        ]))
        .style(Style::default().bg(if selected { PANEL_RAISED } else { PANEL }))
    });
    let help = "\n\n  n  new draft\n  e  edit\n  d  publish + deploy\n  4  load topology\n  j/k navigate\n  q  quit";
    let [menu, keys] = Layout::vertical([Constraint::Length(9), Constraint::Min(8)]).areas(area);
    frame.render_widget(
        List::new(items)
            .block(
                Block::default()
                    .title(" WORKSPACE ")
                    .borders(Borders::RIGHT)
                    .border_style(Style::default().fg(BORDER)),
            )
            .style(Style::default().bg(PANEL)),
        menu,
    );
    frame.render_widget(
        Paragraph::new(help)
            .style(Style::default().fg(MUTED).bg(PANEL))
            .block(
                Block::default()
                    .borders(Borders::RIGHT)
                    .border_style(Style::default().fg(BORDER)),
            ),
        keys,
    );
}

fn render_main(frame: &mut Frame, app: &App, area: Rect) {
    let rows: Vec<ListItem<'static>> = match app.screen {
        Screen::Components => app
            .components
            .iter()
            .enumerate()
            .map(|(index, value)| {
                row(
                    index == app.selected,
                    &value.id,
                    &format!("{}  ·  {}", value.version, value.abi),
                )
            })
            .collect(),
        Screen::Subsystems => app
            .subsystems
            .iter()
            .enumerate()
            .map(|(index, value)| {
                row(
                    index == app.selected,
                    &value.id,
                    &format!(
                        "{}  ·  {}  ·  {} components",
                        value.version,
                        value.scope,
                        value.components.len()
                    ),
                )
            })
            .collect(),
        Screen::Deployments => app
            .deployments
            .iter()
            .enumerate()
            .map(|(index, value)| {
                row(
                    index == app.selected,
                    &format!("{}  generation {}", value.subsystem_id, value.ordinal),
                    &short(&value.manifest_digest),
                )
            })
            .collect(),
        Screen::Topology => app
            .topology
            .as_ref()
            .map(|topology| {
                topology
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(index, value)| row(index == app.selected, &value.id, &value.kind))
                    .collect()
            })
            .unwrap_or_default(),
    };
    frame.render_widget(
        List::new(rows)
            .block(
                Block::default()
                    .title(" DRAFTS & IMMUTABLE SNAPSHOTS ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(BORDER)),
            )
            .style(Style::default().bg(VOID)),
        area,
    );
}

fn row(selected: bool, title: &str, detail: &str) -> ListItem<'static> {
    ListItem::new(vec![
        Line::from(Span::styled(
            format!("  {title}"),
            Style::default()
                .fg(if selected { TEXT } else { MUTED })
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("  {detail}"),
            Style::default().fg(if selected { MAGENTA } else { BORDER }),
        )),
        Line::raw(""),
    ])
    .style(Style::default().bg(if selected { PANEL_RAISED } else { VOID }))
}

fn render_inspector(frame: &mut Frame, app: &App, area: Rect) {
    let text = match app.screen {
        Screen::Components => app.components.get(app.selected).map(|value| format!("COMPONENT DRAFT\n\n{}\n{}\n\nABI\n{}\n\nACCEPTS\n{}\n\nEMITS\n{}", value.id, value.version, value.abi, value.accepts.join("\n"), value.emits.join("\n"))).unwrap_or_else(|| "No component selected".into()),
        Screen::Subsystems => app.subsystems.get(app.selected).map(|value| format!("SUBSYSTEM DRAFT\n\n{}\n{}\n\nSCOPE\n{}\n\nDOCUMENT TYPES\n{}\n\nCOMPONENTS\n{}\n\n[d] validate + deploy", value.id, value.version, value.scope, value.document_types.join("\n"), value.components.join("\n"))).unwrap_or_else(|| "No subsystem selected".into()),
        Screen::Deployments => app.deployments.get(app.selected).map(|value| format!("DEPLOYMENT\n\n{}\ngeneration {}\n\nSTATUS\n{}\n\nREQUEST\n{}\n\nSOURCE BLOB\n{}\n\nMANIFEST BLOB\n{}\n\n[4] load Postgres topology", value.subsystem_id, value.ordinal, value.status, value.deployment_id.as_deref().unwrap_or("local only"), value.source_digest, value.manifest_digest)).unwrap_or_else(|| "No deployment selected".into()),
        Screen::Topology => app.topology.as_ref().map(|topology| {
            let node = topology.nodes.get(app.selected);
            let mut text = match node { Some(value) => format!("{}\n{}\n\n{}", value.id, value.kind.to_uppercase(), serde_json::to_string_pretty(&value.detail).unwrap_or_default()), None => "No topology node selected".into() };
            text.push_str("\n\nEDGES\n");
            for edge in &topology.edges { text.push_str(&format!("{} —[{}]→ {}\n", edge.producer, edge.contract, edge.consumer)); }
            text.push_str("\nRESOURCE AUTHORITY\n");
            for owner in &topology.resources { text.push_str(&format!("{} → {} ({})\n", owner.resource, owner.owner_id, owner.owner_kind)); }
            text
        }).unwrap_or_else(|| "No topology loaded".into()),
    };
    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .style(Style::default().fg(TEXT).bg(PANEL))
            .block(
                Block::default()
                    .title(" INSPECTOR ")
                    .borders(Borders::LEFT)
                    .border_style(Style::default().fg(BORDER))
                    .padding(ratatui::widgets::Padding::new(2, 1, 1, 1)),
            ),
        area,
    );
}

fn render_editor(frame: &mut Frame, editor: &Editor) {
    let area = centered(
        frame.area(),
        72,
        (editor.fields.len() as u16 * 3 + 7).min(28),
    );
    frame.render_widget(Clear, area);
    frame.render_widget(
        Block::default()
            .title(" EDIT DRAFT ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(PURPLE))
            .style(Style::default().bg(PANEL)),
        area,
    );
    let inner = area.inner(ratatui::layout::Margin {
        horizontal: 2,
        vertical: 2,
    });
    let mut constraints = vec![Constraint::Length(3); editor.fields.len()];
    constraints.push(Constraint::Length(2));
    let regions = Layout::vertical(constraints).split(inner);
    for (index, field) in editor.fields.iter().enumerate() {
        let focused = index == editor.focused;
        frame.render_widget(
            Paragraph::new(field.value.as_str())
                .style(
                    Style::default()
                        .fg(TEXT)
                        .bg(if focused { PANEL_RAISED } else { VOID }),
                )
                .block(
                    Block::default()
                        .title(format!(" {} ", field.label))
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(if focused { MAGENTA } else { BORDER })),
                ),
            regions[index],
        );
    }
    frame.render_widget(
        Paragraph::new("Tab fields  ·  Ctrl-S save + validate  ·  Esc discard")
            .style(Style::default().fg(MUTED)),
        regions[editor.fields.len()],
    );
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width.saturating_sub(4));
    let height = height.min(area.height.saturating_sub(2));
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}
fn short(value: &str) -> String {
    if value.len() > 26 {
        format!("{}…", &value[..26])
    } else {
        value.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn renders_the_three_panel_workspace() -> anyhow::Result<()> {
        let mut terminal = Terminal::new(TestBackend::new(120, 38))?;
        terminal.draw(|frame| render(frame, &App::demo()))?;
        let screen = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(screen.contains("devir"));
        assert!(screen.contains("Components"));
        assert!(screen.contains("INSPECTOR"));
        assert!(screen.contains("DEVELOPMENT ONLY"));
        Ok(())
    }
}
