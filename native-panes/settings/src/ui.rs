use crate::app::{App, Dialog, Focus, Plugin, Section};
use ratatui::{
    Frame,
    buffer::{Buffer, CellWidth},
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use std::{borrow::Cow, collections::BTreeMap};
use tdnext_manager::Action;

const PLUGIN_LIST_MIN_HEIGHT: u16 = 4;
const PLUGIN_DETAIL_HEIGHT: u16 = 1;
const PLUGIN_ACTIONS_HEIGHT: u16 = 3;

fn plugin_intro_height(width: u16) -> u16 {
    if width < 46 { 3 } else { 2 }
}

#[derive(Clone, Copy)]
pub enum Hit {
    Focus(Focus),
    Row(usize),
    Choice(usize),
    Cancel,
    Confirm,
}
pub struct Targets(pub Vec<(Rect, Hit)>);
impl Targets {
    pub fn at(&self, x: u16, y: u16) -> Option<Hit> {
        self.0
            .iter()
            .rev()
            .find(|(r, _)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom())
            .map(|(_, hit)| *hit)
    }
}
fn control(
    frame: &mut Frame,
    targets: &mut Targets,
    rect: Rect,
    text: &str,
    focused: bool,
    hit: Hit,
) {
    let selected = focused && matches!(hit, Hit::Confirm | Hit::Cancel);
    let background = if selected {
        Color::DarkGray
    } else {
        Color::Black
    };
    let style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    let style = if selected {
        style.add_modifier(Modifier::REVERSED)
    } else {
        style
    };
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .style(Style::default().fg(Color::Gray).bg(background)),
        rect,
    );
    frame.render_widget(
        Paragraph::new(Span::styled(format!(" {text} "), style))
            .style(Style::default().fg(Color::Reset).bg(background))
            .alignment(ratatui::layout::Alignment::Center),
        rect.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 1,
        }),
    );
    targets.0.push((rect, hit));
}
pub fn draw(frame: &mut Frame, app: &mut App) -> Targets {
    let mut targets = Targets(Vec::new());
    let area = frame.area();
    frame.render_widget(
        Block::default().style(Style::default().bg(Color::Black)),
        area,
    );
    let area = Rect::new(
        area.x.saturating_add(1),
        area.y,
        area.width.saturating_sub(2),
        area.height,
    );
    let [header, tabs, content] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Min(0),
    ])
    .areas(area);
    let min_body_height = match app.section {
        Section::General => 1,
        Section::Plugins => {
            plugin_intro_height(content.width)
                + PLUGIN_LIST_MIN_HEIGHT
                + PLUGIN_DETAIL_HEIGHT
                + PLUGIN_ACTIONS_HEIGHT
        }
    };
    // Let compact Plugins scroll the second feedback line rather than losing its only list row.
    let multiline = app.feedback.contains('\n')
        || app.feedback.chars().count() > usize::from(content.width.saturating_sub(2));
    let feedback_height = if multiline && content.height >= min_body_height + 4 {
        4
    } else {
        3
    };
    let [body, feedback] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(feedback_height)]).areas(content);
    let [title, back] =
        Layout::horizontal([Constraint::Min(1), Constraint::Length(12)]).areas(header);
    frame.render_widget(
        Paragraph::new(Span::styled(
            "Settings",
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )),
        title,
    );
    control(
        frame,
        &mut targets,
        back,
        "Back",
        app.focus == Focus::Back,
        Hit::Focus(Focus::Back),
    );
    let [general, plugins, _] = Layout::horizontal([
        Constraint::Length(15),
        Constraint::Length(15),
        Constraint::Min(0),
    ])
    .areas(tabs);
    control(
        frame,
        &mut targets,
        general,
        if app.section == Section::General {
            "> General"
        } else {
            "  General"
        },
        app.focus == Focus::General,
        Hit::Focus(Focus::General),
    );
    control(
        frame,
        &mut targets,
        plugins,
        if app.section == Section::Plugins {
            "> Plugins"
        } else {
            "  Plugins"
        },
        app.focus == Focus::Plugins,
        Hit::Focus(Focus::Plugins),
    );
    match app.section {
        Section::General => draw_general(frame, app, body, &mut targets),
        Section::Plugins => draw_plugins(frame, app, body, &mut targets),
    }
    let feedback_style = if app.focus == Focus::Feedback {
        Style::default()
            .bg(Color::Black)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    let confirmation = match &app.dialog {
        Some(Dialog::Confirm { text, yes, .. } | Dialog::Consent { text, yes, .. }) => {
            Some((text, *yes))
        }
        _ => None,
    };
    let block = Block::bordered().border_style(Style::default().fg(Color::Gray));
    let inner = block.inner(feedback);
    let message =
        Paragraph::new(Text::raw(app.feedback.as_str()).style(Style::default().fg(Color::White)))
            .wrap(Wrap { trim: false })
            .style(feedback_style);
    let top = if confirmation.is_some() {
        // While a confirmation is open, the offset belongs to its message.
        0
    } else {
        let max_top = message
            .line_count(inner.width)
            .saturating_sub(usize::from(inner.height));
        app.feedback_top = app
            .feedback_top
            .min(u16::try_from(max_top).unwrap_or(u16::MAX));
        app.feedback_top
    };
    frame.render_widget(message.scroll((top, 0)).block(block), feedback);
    targets.0.push((feedback, Hit::Focus(Focus::Feedback)));
    if let Some((text, yes)) = confirmation {
        draw_confirmation(frame, app, text, yes, &mut targets);
    }
    targets
}
fn draw_general(frame: &mut Frame, app: &mut App, area: Rect, targets: &mut Targets) {
    let visible = usize::from(area.height);
    let stacked = area.width < 50;
    let open_choice = match app.dialog {
        Some(Dialog::Choice { focus, index }) => Some((focus, index, app.choices(focus))),
        _ => None,
    };
    let height_for = |focus| {
        3 + open_choice
            .as_ref()
            .filter(|(owner, _, _)| *owner == focus)
            .map_or(0, |(_, _, options)| {
                options.len().min(visible.saturating_sub(3))
            })
    };
    let provider_height = height_for(Focus::Provider);
    let style_height = height_for(Focus::Style);
    let editor_height = height_for(Focus::Editor);
    let provider_y = 2;
    let style_y = if stacked {
        provider_y + provider_height
    } else {
        provider_y
    };
    let last_icon_height = if stacked {
        style_height
    } else {
        provider_height.max(style_height)
    };
    let help_y = style_y + last_icon_height + 1;
    let help = "Compatibility uses plain text. Codicons requires a compatible Nerd Font.";
    let wrapped_lines = |text: &str| {
        text.split_whitespace()
            .fold((0_usize, 1_usize), |(column, lines), word| {
                let length = word.len();
                if column > 0 && column + 1 + length > usize::from(area.width) {
                    (length, lines + 1)
                } else {
                    (column + usize::from(column > 0) + length, lines)
                }
            })
            .1
    };
    let help_lines = wrapped_lines(help);
    let editor_y = help_y + help_lines + 3;
    let size = (area.width, area.height);
    if size != app.general_size {
        app.general_size = size;
        app.general_top = 0;
        app.general_follow_focus = true;
    }
    let focused_control = match app.focus {
        Focus::Provider => Some((provider_y, provider_height)),
        Focus::Style => Some((style_y, style_height)),
        Focus::Editor => Some((editor_y, editor_height)),
        _ => None,
    };
    if app.general_follow_focus
        && let Some((y, height)) = focused_control
    {
        app.general_top = app
            .general_top
            .min(y)
            .max((y + height).saturating_sub(visible));
    }
    let editor_help_y = editor_y + editor_height + 1;
    let editor_help = "Environment uses $EDITOR, or vi if unset. Changes apply on the next file open. Editors are not installed automatically; unavailable commands are reported when opened.";
    let content_height = editor_help_y + wrapped_lines(editor_help);
    app.general_top = app.general_top.min(content_height.saturating_sub(visible));
    let lines = [
        (0, "Icon appearance"),
        (help_y, help),
        (editor_y - 2, "File editor"),
        (editor_help_y, editor_help),
    ];
    for (y, text) in lines {
        let heading = y == 0 || y == editor_y - 2;
        let start = y.max(app.general_top);
        let end =
            (y + if heading { 1 } else { wrapped_lines(text) }).min(app.general_top + visible);
        if start < end {
            frame.render_widget(
                Paragraph::new(Span::styled(
                    text,
                    if heading {
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::Gray)
                    },
                ))
                .wrap(Wrap { trim: false })
                .scroll((u16::try_from(start - y).unwrap_or(0), 0)),
                Rect::new(
                    area.x,
                    area.y + u16::try_from(start - app.general_top).unwrap_or(0),
                    area.width,
                    u16::try_from(end - start).unwrap_or(1),
                ),
            );
            if heading && y + 1 < app.general_top + visible {
                frame.render_widget(
                    Block::default().style(
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Rect::new(
                        area.x,
                        area.y + u16::try_from(y + 1 - app.general_top).unwrap_or(0),
                        area.width,
                        1,
                    ),
                );
            }
        }
    }
    for (y, height, focus, label) in [
        (provider_y, provider_height, Focus::Provider, "Provider"),
        (style_y, style_height, Focus::Style, "Style"),
        (editor_y, editor_height, Focus::Editor, "Editor"),
    ] {
        if y < app.general_top || y + height > app.general_top + visible {
            continue;
        }
        let choice = open_choice.as_ref().filter(|(owner, _, _)| *owner == focus);
        let value = if (focus == Focus::Editor && app.editor.is_none())
            || (focus != Focus::Editor && app.appearance.is_none())
        {
            "Unavailable".to_owned()
        } else {
            app.choices(focus)
                .into_iter()
                .find(|(_, v)| *v == app.current(focus))
                .map_or_else(|| "Unavailable".into(), |(s, _)| s)
        };
        let style_width = area.width.min(26);
        let (x, width) = if !stacked && focus == Focus::Provider {
            (area.x, area.width.saturating_sub(style_width))
        } else if !stacked && focus == Focus::Style {
            (area.right().saturating_sub(style_width), style_width)
        } else {
            (area.x, area.width)
        };
        let rect = Rect::new(
            x,
            area.y + u16::try_from(y - app.general_top).unwrap_or(0),
            width,
            u16::try_from(height).unwrap_or(3),
        );
        frame.render_widget(
            Block::bordered().style(Style::default().fg(Color::Gray).bg(Color::Black)),
            rect,
        );
        let value_row = Rect::new(rect.x + 1, rect.y + 1, rect.width.saturating_sub(2), 1);
        let label_width = u16::try_from(label.len() + 2)
            .unwrap_or(value_row.width)
            .min(value_row.width);
        let [label_rect, value_rect] =
            Layout::horizontal([Constraint::Length(label_width), Constraint::Min(0)])
                .areas(value_row);
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!("{label}:"),
                Style::default().fg(Color::White),
            ))
            .style(Style::default().fg(Color::Reset)),
            label_rect,
        );
        let focused = app.focus == focus;
        let value_style = Style::default().fg(Color::White);
        let value_style = if focused {
            value_style.add_modifier(Modifier::BOLD)
        } else {
            value_style
        };
        let text = ratatui::text::Line::from(vec![
            Span::styled(value.as_str(), value_style),
            Span::raw(
                " ".repeat(usize::from(value_rect.width).saturating_sub(value.chars().count() + 2)),
            ),
            Span::styled(
                if choice.is_some() { "▲" } else { "▼" },
                Style::default()
                    .fg(if focused {
                        Color::Gray
                    } else {
                        Color::DarkGray
                    })
                    .add_modifier(if focused {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ),
            Span::raw(" "),
        ]);
        frame.render_widget(
            Paragraph::new(text).style(Style::default().fg(Color::Reset).bg(Color::Black)),
            value_rect,
        );
        targets.0.push((rect, Hit::Focus(focus)));
        if let Some((_, index, options)) = choice {
            let visible_options = height - 3;
            let first = (index + 1).saturating_sub(visible_options);
            for (offset, (option, _)) in
                options.iter().skip(first).take(visible_options).enumerate()
            {
                let i = first + offset;
                let row = Rect::new(
                    rect.x + 1,
                    rect.y + 2 + u16::try_from(offset).unwrap_or(0),
                    rect.width.saturating_sub(2),
                    1,
                );
                frame.render_widget(
                    Paragraph::new(format!("{} {option}", if i == *index { ">" } else { " " }))
                        .style(if i == *index {
                            Style::default().add_modifier(Modifier::REVERSED)
                        } else {
                            Style::default()
                        }),
                    row,
                );
                targets.0.push((row, Hit::Choice(i)));
            }
        }
    }
}
fn draw_plugins(frame: &mut Frame, app: &mut App, area: Rect, targets: &mut Targets) {
    let [intro, list, detail, actions] = Layout::vertical([
        Constraint::Length(plugin_intro_height(area.width)),
        Constraint::Min(PLUGIN_LIST_MIN_HEIGHT),
        Constraint::Length(PLUGIN_DETAIL_HEIGHT),
        Constraint::Length(PLUGIN_ACTIONS_HEIGHT),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(ratatui::text::Text::from(vec![
            ratatui::text::Line::from(Span::styled(
                "Manage trusted local plugins.",
                Style::default().fg(Color::Gray),
            )),
            ratatui::text::Line::from(Span::styled(
                "a Add  e Enable  d Disable   r Remove",
                Style::default().fg(Color::Gray),
            )),
        ]))
        .wrap(Wrap { trim: false }),
        intro,
    );
    frame.render_widget(
        Block::bordered()
            .style(Style::default().fg(Color::White).bg(Color::Black))
            .border_style(Style::default().fg(Color::Gray)),
        list,
    );
    let inner = list.inner(ratatui::layout::Margin {
        vertical: 1,
        horizontal: 1,
    });
    let name_budget = inner.width.saturating_sub(3 + "Available".len() as u16);
    let labels = plugin_labels(&app.plugins, usize::from(name_budget));
    let name_width = labels
        .iter()
        .map(|label| cell_width(label))
        .max()
        .unwrap_or_default()
        .max("Plugin".len())
        .min(usize::from(name_budget)) as u16;
    draw_plugin_row(
        frame.buffer_mut(),
        Rect::new(inner.x, inner.y, inner.width, inner.height.min(1)),
        name_width,
        "Plugin",
        "State",
        Style::default()
            .fg(Color::White)
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
    );
    let visible = usize::from(list.height.saturating_sub(3));
    if let Some(row) = app.row {
        app.list_top = app
            .list_top
            .clamp(row.saturating_sub(visible.saturating_sub(1)), row);
    }
    app.list_top = app.list_top.min(app.plugins.len().saturating_sub(visible));
    for (index, plugin) in app
        .plugins
        .iter()
        .enumerate()
        .skip(app.list_top)
        .take(visible)
    {
        let rect = Rect::new(
            list.x.saturating_add(1),
            list.y
                .saturating_add(2)
                .saturating_add(u16::try_from(index - app.list_top).unwrap_or(0)),
            list.width.saturating_sub(2),
            1,
        );
        let state = if let Some(reason) = &plugin.diagnostic {
            reason.as_str()
        } else if plugin.missing {
            "Missing"
        } else if plugin.enabled {
            "Enabled"
        } else if plugin.installed {
            "Installed"
        } else {
            "Available"
        };
        let style = if Some(index) == app.row {
            Style::default()
                .fg(Color::White)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White).bg(Color::Black)
        };
        draw_plugin_row(
            frame.buffer_mut(),
            rect,
            name_width,
            &labels[index],
            state,
            style,
        );
        targets.0.push((rect, Hit::Row(index)));
    }
    draw_plugin_detail(frame, app, detail);
    let buttons = [
        (Focus::Add, "Add", Action::Add),
        (Focus::Enable, "Enable", Action::Enable),
        (Focus::Disable, "Disable", Action::Disable),
        (Focus::Remove, "Remove", Action::Remove),
    ];
    let width = if actions.width >= 44 {
        actions.width / 4
    } else {
        13
    };
    let count = usize::from((actions.width / width).max(1)).min(buttons.len());
    let focused = buttons
        .iter()
        .position(|(focus, _, _)| *focus == app.focus)
        .unwrap_or(0);
    let start = focused.saturating_add(1).saturating_sub(count);
    for (i, (focus, label, action)) in buttons.into_iter().skip(start).take(count).enumerate() {
        let x = actions
            .x
            .saturating_add(u16::try_from(i).unwrap_or(0).saturating_mul(width));
        let rect = Rect::new(
            x,
            actions.y,
            width.min(actions.right().saturating_sub(x)),
            actions.height,
        );
        let available = app.action_available(action);
        if available {
            control(
                frame,
                targets,
                rect,
                label,
                app.focus == focus,
                Hit::Focus(focus),
            );
        } else {
            frame.render_widget(
                Block::bordered().style(Style::default().fg(Color::DarkGray).bg(Color::Black)),
                rect,
            );
            frame.render_widget(
                Paragraph::new(ratatui::text::Line::from(vec![
                    Span::raw(" ".repeat(
                        usize::from(rect.width.saturating_sub(2)).saturating_sub(label.len() + 2)
                            / 2,
                    )),
                    Span::styled(
                        format!(" {label} "),
                        Style::default()
                            .fg(Color::DarkGray)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]))
                .style(Style::default().fg(Color::Reset).bg(Color::Black)),
                rect.inner(ratatui::layout::Margin {
                    vertical: 1,
                    horizontal: 1,
                }),
            );
        }
    }
}

fn draw_plugin_row(
    buffer: &mut Buffer,
    row: Rect,
    name_width: u16,
    label: &str,
    state: &str,
    style: Style,
) {
    buffer.set_style(row, style);
    let name_x = row.x.saturating_add(1);
    let state_x = name_x.saturating_add(name_width).saturating_add(2);
    if row.is_empty() {
        return;
    }
    draw_clipped_line(
        buffer,
        Rect::new(name_x, row.y, name_width, 1),
        label,
        style,
    );
    buffer.set_stringn(
        state_x,
        row.y,
        state,
        usize::from(row.right().saturating_sub(state_x)),
        style,
    );
}

fn plugin_labels(plugins: &[Plugin], name_budget: usize) -> Vec<Cow<'_, str>> {
    let names: Vec<_> = plugins
        .iter()
        .map(|plugin| plugin.name.lines().next().unwrap_or_default())
        .collect();
    let mut counts = BTreeMap::new();
    for &name in &names {
        *counts.entry(name).or_insert(0) += 1;
    }
    names
        .into_iter()
        .zip(plugins)
        .enumerate()
        .map(|(index, (name, plugin))| {
            if counts[name] == 1 {
                Cow::Borrowed(name)
            } else if cell_width(&plugin.id) + 2 <= name_budget {
                Cow::Owned(format!("{}: {name}", plugin.id))
            } else {
                // Long IDs can share a clipped prefix; the row number still distinguishes them.
                Cow::Owned(format!("{}: {}: {name}", index + 1, plugin.id))
            }
        })
        .collect()
}

fn draw_plugin_detail(frame: &mut Frame, app: &App, area: Rect) {
    let description = app.selected_plugin().map_or_else(
        || {
            if app.plugins.is_empty() {
                "No plugins found.".into()
            } else {
                "Select a plugin.".into()
            }
        },
        |plugin| {
            let prefix = if app.protected.contains(&plugin.id) {
                "Protected (running Desktop / Settings): "
            } else {
                ""
            };
            format!("{prefix}{}", plugin.description)
        },
    );
    draw_clipped_line(
        frame.buffer_mut(),
        area,
        description.lines().next().unwrap_or_default(),
        Style::default().fg(Color::Gray),
    );
}

fn cell_width(text: &str) -> usize {
    Span::raw(text)
        .styled_graphemes(Style::default())
        .filter(|grapheme| !grapheme.symbol.contains(char::is_control))
        .map(|grapheme| usize::from(grapheme.symbol.cell_width()))
        .sum()
}

fn draw_clipped_line(buffer: &mut Buffer, area: Rect, text: &str, style: Style) {
    if area.is_empty() {
        return;
    }
    let width = usize::from(area.width);
    let clipped = cell_width(text) > width;
    buffer.set_stringn(area.x, area.y, text, width - usize::from(clipped), style);
    if clipped {
        buffer.set_string(area.right() - 1, area.y, "…", style);
    }
}

fn draw_confirmation(frame: &mut Frame, app: &App, text: &str, yes: bool, targets: &mut Targets) {
    let area = frame.area();
    let width = area.width.saturating_sub(2).min(70);
    let height = area.height.saturating_sub(2).min(14);
    let rect = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    frame.render_widget(Block::bordered().title("Settings"), rect);
    let inner = rect.inner(ratatui::layout::Margin {
        vertical: 1,
        horizontal: 1,
    });
    let [message, buttons] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(3)]).areas(inner);
    frame.render_widget(
        Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .scroll((app.feedback_top, 0)),
        message,
    );
    let [cancel, confirm] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(buttons);
    control(frame, targets, cancel, "Cancel", !yes, Hit::Cancel);
    control(frame, targets, confirm, "Confirm", yes, Hit::Confirm);
}
