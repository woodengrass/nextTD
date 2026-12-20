use crate::data::{Listing, Preview, message, single_line};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::{Block, Paragraph, Wrap},
};
use std::borrow::Cow;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Table,
    Folders,
    Preview,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}
#[derive(Clone, PartialEq, Eq)]
pub enum Dialog {
    Help {
        scroll: u16,
    },
    OpenWith {
        path: std::path::PathBuf,
        directory: bool,
        handlers: Vec<crate::open_with::Choice>,
        selected: usize,
        failure: Option<String>,
    },
    Name {
        title: String,
        value: String,
        cursor: usize,
        selected: bool,
        button: usize,
        instruction: bool,
    },
    Delete {
        name: String,
        button: usize,
        ready: bool,
    },
}
#[derive(Clone, Copy)]
pub enum Hit {
    None,
    Table(usize),
    TableScrollbar,
    Folder(usize),
    Handler(usize),
    Preview,
    Input,
    Cancel,
    Submit,
}
pub struct Ui {
    pub icons: std::collections::HashMap<String, String>,
    pub listing: Listing,
    pub preview: Option<Preview>,
    pub row: usize,
    pub top: usize,
    pub neighbour: usize,
    pub neighbour_top: usize,
    pub preview_x: usize,
    pub preview_y: usize,
    pub focus: Focus,
    pub compact_preview: bool,
    pub dialog: Option<Dialog>,
    pub toast: Option<(String, Severity)>,
    pub loading: bool,
}
fn style() -> Style {
    Style::default().fg(Color::Reset).bg(Color::Reset)
}
fn selected(focus: bool) -> Style {
    if focus {
        style().reversed()
    } else {
        style().underlined()
    }
}
fn text(f: &mut Frame, r: Rect, s: &str, st: Style) {
    f.render_widget(Paragraph::new(s).style(st), r.intersection(f.area()))
}
fn wrapped_notice(s: &str) -> Paragraph<'_> {
    Paragraph::new(s)
        .wrap(Wrap { trim: true })
        .style(style().dim())
}
fn line(r: Rect, n: u16) -> Rect {
    Rect::new(r.x, r.y + n, r.width, u16::from(n < r.height))
}
fn inset(r: Rect, n: u16) -> Rect {
    Rect::new(r.x + n, r.y, r.width.saturating_sub(n * 2), r.height)
}
fn ellipsis(s: &str, w: u16) -> String {
    if w == 0 {
        return String::new();
    }
    if s.width() <= usize::from(w) {
        return s.into();
    }
    let mut v = String::new();
    let mut len = 0;
    for c in s.chars() {
        len += c.width().unwrap_or(0);
        if len >= usize::from(w) {
            break;
        }
        v.push(c)
    }
    v.push('…');
    v
}
pub fn panes(width: u16, height: u16, ui: &Ui) -> [Rect; 3] {
    let w = width.saturating_sub(2);
    let folders = if w >= 96 { 20 } else { 0 };
    let left = folders + u16::from(folders > 0);
    let remaining = w.saturating_sub(left);
    let preview = if w < 58 {
        if ui.compact_preview { w } else { 0 }
    } else {
        (u32::from(remaining.saturating_sub(1)) * 40 / 100) as u16
    };
    let table = remaining.saturating_sub(preview + u16::from(w >= 58));
    let h = height.saturating_sub(2);
    [
        Rect::new(1, 2, folders, h),
        Rect::new(1 + left, 2, table, h),
        Rect::new(1 + w - preview, 2, preview, h),
    ]
}
pub fn preview_rows(ui: &Ui, pane: Rect) -> usize {
    let width = usize::from(pane.width.saturating_sub(2));
    let has_bar = ui
        .preview
        .as_ref()
        .is_some_and(|preview| width > 0 && pane.height > 5 && preview.content_width() > width);
    usize::from(pane.height.saturating_sub(5 + u16::from(has_bar)))
}

pub struct TableScrollbar {
    pub track: Rect,
    pub thumb: Rect,
    pub max_top: usize,
}

impl TableScrollbar {
    pub fn top_for_thumb_y(&self, y: u16) -> usize {
        let travel = self.track.height.saturating_sub(self.thumb.height);
        if travel == 0 {
            return 0;
        }
        let offset = usize::from(y.saturating_sub(self.track.y).min(travel));
        (self.max_top as u128 * offset as u128 / u128::from(travel)) as usize
    }
}

pub fn table_scrollbar(ui: &Ui, w: u16, h: u16) -> Option<TableScrollbar> {
    let table = panes(w, h, ui)[1];
    let rows = table.height.saturating_sub(3);
    let count = ui.listing.entries().len();
    if table.width < 2 || rows == 0 || count <= usize::from(rows) {
        return None;
    }
    let max_top = count - usize::from(rows);
    let thumb_height = ((u128::from(rows) * u128::from(rows) / count as u128) as u16)
        .clamp(1, rows.saturating_sub(1).max(1));
    let travel = rows - thumb_height;
    let offset = (ui.top.min(max_top) as u128 * u128::from(travel) / max_top as u128) as u16;
    let track = Rect::new(table.right() - 2, table.y + 3, 2, rows);
    let thumb = Rect::new(track.x, track.y + offset, track.width, thumb_height);
    Some(TableScrollbar {
        track,
        thumb,
        max_top,
    })
}
fn heading(f: &mut Frame, r: Rect, s: &str, focused: bool) {
    text(
        f,
        inset(line(r, 0), 1),
        s,
        if focused { selected(true) } else { style() }.bold(),
    );
    text(f, line(r, 1), &"─".repeat(r.width.into()), style().dim())
}
fn table_row(f: &mut Frame, r: Rect, cols: [&str; 3], st: Style) {
    f.render_widget(Block::default().style(st), r);
    let avail = r.width.saturating_sub(6);
    let widths = if avail >= 45 {
        [avail - 25, 9, 16]
    } else if avail >= 27 {
        [avail - 9, 9, 0]
    } else {
        [avail, 0, 0]
    };
    let mut x = r.x;
    for (s, w) in cols.into_iter().zip(widths) {
        if w > 0 {
            text(f, Rect::new(x + 1, r.y, w, r.height), &ellipsis(s, w), st)
        }
        x += w + 2
    }
}
fn help_text() -> Paragraph<'static> {
    Paragraph::new(concat!(
        "File shortcuts\n",
        "Arrows/j/k: select   Enter/l: open   Backspace/h: parent\n",
        "v: preview / list   b: folders   Tab: desktop focus   g: go to path\n",
        "n: new folder   f: new file   r: rename   e: edit   o: open with\n",
        "y: copy   x: cut   p: paste   d: delete permanently\n",
        ".: hidden files   Ctrl+r: refresh\n\n",
        "Escape: close",
    ))
    .wrap(Wrap { trim: false })
    .style(style())
}

pub(crate) fn dialog_area(area: Rect, d: &Dialog) -> Rect {
    let width_limit = (u32::from(area.width) * 9 / 10) as u16;
    let (w, h) = match d {
        Dialog::OpenWith {
            handlers, failure, ..
        } => (
            area.width.saturating_sub(2).min(160),
            handlers.len().max(1) + 3 + usize::from(failure.is_some()),
        ),
        Dialog::Help { .. } => {
            let w = 68.min(width_limit);
            (w, help_text().line_count(w.saturating_sub(4)) + 2)
        }
        Dialog::Name {
            instruction: true, ..
        } if area.height < 11 => (width_limit, 7),
        Dialog::Name { .. } => (60.min(width_limit), 11),
        Dialog::Delete { .. } => (64.min(width_limit), 9),
    };
    let h = h.min(usize::from(area.height)) as u16;
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

pub(crate) fn dialogs(area: Rect, d: &Dialog) -> (Rect, Rect, Rect, Rect) {
    let r = dialog_area(area, d);
    let instruction = matches!(
        d,
        Dialog::Name {
            instruction: true,
            ..
        }
    );
    let compact = instruction && area.height < 11;
    let pad = u16::from(!compact && r.height > 2);
    let body = Rect::new(
        r.x + 2,
        r.y + pad,
        r.width.saturating_sub(4),
        r.height.saturating_sub(2 * pad),
    );
    let btn = 16.min(body.width / 2);
    if instruction && (body.height < 7 || btn < 10) {
        return (body, Rect::ZERO, Rect::ZERO, Rect::ZERO);
    }
    let input = Rect::new(body.x, body.y + if compact { 1 } else { 2 }, body.width, 3);
    let submit = Rect::new(
        body.right() - btn,
        body.y
            + if compact {
                4
            } else if matches!(d, Dialog::Name { .. }) {
                6
            } else {
                4
            },
        btn,
        3,
    );
    let cancel = Rect::new(submit.x - btn, submit.y, btn, 3);
    (body, input, cancel, submit)
}

pub(crate) fn action_rows(body: Rect, failure: bool) -> u16 {
    if body.width < 16 {
        return 0;
    }
    body.height.saturating_sub(1 + u16::from(failure))
}

fn action_list(body: Rect, failure: bool, selected: usize) -> (Rect, usize) {
    let visible = action_rows(body, failure);
    let rows = Rect::new(body.x, body.y + 1 + u16::from(failure), body.width, visible);
    (rows, (selected + 1).saturating_sub(usize::from(visible)))
}

pub(crate) fn help_max_scroll(body: Rect) -> u16 {
    u16::try_from(
        help_text()
            .line_count(body.width)
            .saturating_sub(usize::from(body.height)),
    )
    .unwrap_or(u16::MAX)
}

pub(crate) fn name_text(value: &str, cursor: usize, instruction: bool) -> (Cow<'_, str>, usize) {
    let prefix = value
        .char_indices()
        .nth(cursor)
        .map_or(value.len(), |(i, _)| i);
    if instruction {
        return (
            Cow::Owned(message(value)),
            message(&value[..prefix]).width(),
        );
    }
    (Cow::Borrowed(value), value[..prefix].width())
}

fn button(f: &mut Frame, r: Rect, s: &str, primary: bool, enabled: bool, focus: bool) {
    let st = if !enabled {
        style().dim()
    } else if primary {
        style().bold()
    } else {
        style()
    };
    f.render_widget(Block::default().style(st), r.intersection(f.area()));
    text(f, line(r, 0), &"▔".repeat(r.width.into()), st);
    text(f, line(r, 2), &"▁".repeat(r.width.into()), st);
    let label = format!(" {s} ");
    let x = r.x + r.width.saturating_sub(label.len() as u16) / 2;
    text(
        f,
        Rect::new(x, r.y + 1, label.len() as u16, 1),
        &label,
        if focus {
            st.bold().reversed()
        } else {
            st.bold()
        },
    )
}
fn modal(f: &mut Frame, d: &Dialog) {
    let (body, input, cancel, submit) = dialogs(f.area(), d);
    match d {
        Dialog::OpenWith {
            directory,
            handlers,
            selected,
            failure,
            ..
        } => {
            let header = u16::from(failure.is_some());
            if let Some(failure) = failure {
                text(
                    f,
                    line(body, 0),
                    &ellipsis(failure, body.width),
                    style().bold().underlined(),
                );
            }
            let (rows, top) = action_list(body, failure.is_some(), *selected);
            let title = if rows.is_empty() {
                "Resize menu"
            } else if *directory {
                "Open directory with"
            } else {
                "File actions"
            };
            let hint = format!("{title}   ↑/↓ select   Enter open");
            text(
                f,
                line(body, header),
                &ellipsis(
                    if hint.width() <= usize::from(body.width) {
                        &hint
                    } else {
                        title
                    },
                    body.width,
                ),
                style().bold(),
            );
            if rows.is_empty() {
                return;
            }
            if handlers.is_empty() {
                text(
                    f,
                    line(rows, 0),
                    &ellipsis("Looking for handlers…", body.width),
                    style(),
                );
            }
            for (index, choice) in handlers
                .iter()
                .enumerate()
                .skip(top)
                .take(rows.height.into())
            {
                let marker = if index == *selected { "> " } else { "  " };
                let action = match choice.kind {
                    tdnext_sdk::open_with::Action::Directory => "Open",
                    tdnext_sdk::open_with::Action::Explain => "Explain",
                    tdnext_sdk::open_with::Action::Edit => "Edit",
                };
                let provider = &choice.handler.provider;
                let label = &choice.handler.label;
                let identity = if provider.is_empty() {
                    Cow::Borrowed(label.as_str())
                } else {
                    Cow::Owned(format!("{provider} · {label}"))
                };
                let row = format!("{marker}{} {action} {identity}", index + 1);
                text(
                    f,
                    line(rows, (index - top) as u16),
                    &ellipsis(&row, rows.width),
                    style(),
                );
            }
        }
        Dialog::Help { scroll } => f.render_widget(
            help_text().scroll(((*scroll).min(help_max_scroll(body)), 0)),
            body.intersection(f.area()),
        ),
        Dialog::Name {
            title,
            value,
            cursor,
            selected,
            button: b,
            instruction,
        } => {
            if *instruction && input.is_empty() {
                text(
                    f,
                    line(body, 0),
                    &ellipsis("Resize to edit", body.width),
                    style().bold(),
                );
                return;
            }
            text(f, line(body, 0), title, style());
            let border = if *b == 0 {
                style().bold()
            } else {
                style().dim()
            };
            for y in 0..input.height {
                let middle = match y {
                    0 => "▔",
                    2 => "▁",
                    _ => " ",
                };
                let edge = format!("▊{}▎", middle.repeat(input.width.saturating_sub(2).into()));
                text(f, line(input, y), &edge, border);
                if input.width > 0 {
                    text(
                        f,
                        Rect::new(input.x, input.y + y, 1, 1),
                        "▊",
                        border.reversed(),
                    );
                }
            }
            let r = inset(line(input, 1), 3);
            let (display, x) = name_text(value, *cursor, *instruction);
            let off = x.saturating_sub(r.width.saturating_sub(1).into());
            f.render_widget(
                Paragraph::new(display.as_ref())
                    .scroll((0, off.min(65535) as u16))
                    .style(if *selected {
                        style().reversed()
                    } else {
                        style()
                    }),
                r.intersection(f.area()),
            );
            let cursor = (r.x + (x - off) as u16, r.y);
            if *b == 0 && r.width > 0 && r.height > 0 && f.area().contains(cursor.into()) {
                f.buffer_mut()[cursor].set_style(if *selected {
                    style().remove_modifier(Modifier::REVERSED)
                } else {
                    style().reversed()
                });
            }
            button(f, cancel, "Cancel", false, true, *b == 1);
            button(f, submit, "Continue", true, true, *b == 2);
        }
        Dialog::Delete {
            name,
            button: b,
            ready,
        } => {
            text(f, line(body, 0), "Delete permanently?", style());
            text(f, line(body, 1), name, style());
            if *ready {
                text(
                    f,
                    line(body, 2),
                    "Directories and their contents will be removed.",
                    style(),
                )
            }
            button(f, cancel, "Cancel", false, true, *b == 0);
            button(f, submit, "Delete", true, *ready, *b == 1);
        }
    }
}
pub fn breadcrumb(path: &std::path::Path, width: u16, height: u16) -> String {
    if height < 2 || width <= 2 {
        return String::new();
    }
    ellipsis(&format!("Files  /  {}", single_line(path)), width - 2)
}

#[cfg(test)]
pub fn draw(f: &mut Frame, ui: &Ui) {
    let a = f.area();
    let path = ui.listing.directory().breadcrumb_path();
    draw_with_breadcrumb(f, ui, &breadcrumb(path, a.width, a.height));
}

pub fn draw_with_breadcrumb(f: &mut Frame, ui: &Ui, breadcrumb: &str) {
    let a = f.area();
    f.render_widget(Block::default().style(style()), a);
    text(f, inset(line(a, 1), 1), breadcrumb, style().bold());
    let [folders, table, prev] = panes(a.width, a.height, ui);
    if folders.width > 0 {
        heading(
            f,
            folders,
            if ui.listing.neighbour_error().is_empty() {
                "FOLDERS"
            } else {
                "FOLDERS (unavailable)"
            },
            ui.focus == Focus::Folders,
        );
        let physical = ui.listing.directory().physical();
        let parent = usize::from(physical.parent().is_some());
        for row in 0..folders.height.saturating_sub(2) {
            let i = ui.neighbour_top + usize::from(row);
            let label = if parent == 1 && i == 0 && !ui.loading {
                "  ..  Parent".into()
            } else if let Some(p) = i
                .checked_sub(parent)
                .and_then(|i| ui.listing.neighbours().get(i))
            {
                format!(
                    "{} {}",
                    if p == physical { ">" } else { " " },
                    single_line(p.file_name().unwrap_or(p.as_os_str()))
                )
            } else {
                break;
            };
            text(
                f,
                line(folders, row + 2),
                &ellipsis(&label, folders.width),
                if ui.neighbour == i {
                    selected(ui.focus == Focus::Folders)
                } else {
                    style()
                },
            )
        }
    }
    let err = ui.listing.error();
    let directory_error = (!ui.loading && !err.is_empty()).then_some(err);
    let empty = ui.listing.entries().is_empty();
    if table.width > 0 {
        heading(
            f,
            table,
            &if !ui.loading && err.is_empty() {
                format!("FILES  ·  {}", ui.listing.entries().len())
            } else {
                "FILES".into()
            },
            ui.focus == Focus::Table,
        );
        let scrollbar = table_scrollbar(ui, a.width, a.height);
        let mut rows = table;
        rows.width = rows
            .width
            .saturating_sub(if scrollbar.is_some() { 2 } else { 0 });
        table_row(
            f,
            line(rows, 2),
            ["Name", "Size", "Modified"],
            selected(false).bold(),
        );
        for (n, e) in ui
            .listing
            .entries()
            .iter()
            .skip(ui.top)
            .take(table.height.saturating_sub(3).into())
            .enumerate()
        {
            let mut name = single_line(e.path.file_name().unwrap_or_default())
                + if e.directory { "/" } else { "" };
            if let Some(icon) = ui.icons.get(if e.directory { "folder" } else { "file" }) {
                name = format!("{icon} {name}");
            }
            table_row(
                f,
                line(rows, 3 + n as u16),
                [&name, &e.size, &e.modified],
                if n + ui.top == ui.row {
                    selected(ui.focus == Focus::Table).bold()
                } else {
                    style()
                },
            )
        }
        if let Some(bar) = scrollbar {
            for y in bar.track.y..bar.track.bottom() {
                let thumb = y >= bar.thumb.y && y < bar.thumb.bottom();
                text(
                    f,
                    line(bar.track, y - bar.track.y),
                    if thumb { "██" } else { "░░" },
                    if thumb { style() } else { style().dim() },
                );
            }
        }
        if empty {
            if let Some(error) = directory_error {
                let error = wrapped_notice(error);
                let height = error
                    .line_count(table.width)
                    .min(usize::from(table.height.saturating_sub(3)))
                    as u16;
                let status = Rect::new(table.x, table.bottom() - height, table.width, height);
                f.render_widget(error, status);
            } else {
                let status = if ui.loading {
                    "Loading folder…"
                } else {
                    "Empty folder — n: folder, f: file"
                };
                text(
                    f,
                    line(table, table.height.saturating_sub(1)),
                    status,
                    style().dim(),
                )
            }
        }
    }
    if prev.width > 0 {
        heading(f, prev, "PREVIEW", ui.focus == Focus::Preview);
        let r = inset(prev, 1);
        let preview_notice = directory_error.or((!ui.loading && empty)
            .then_some("This folder is empty. Press n or f to create an item."));
        if let Some(p) = &ui.preview {
            for (i, s) in p.meta.iter().enumerate() {
                text(
                    f,
                    line(r, 2 + i as u16),
                    &ellipsis(s, r.width),
                    style().dim(),
                )
            }
            let content_width = p.content_width();
            let viewport = usize::from(r.width);
            let rows = preview_rows(ui, prev);
            let needs_bar = rows < usize::from(r.height.saturating_sub(5));
            if needs_bar {
                let thumb = (viewport * viewport).max(content_width);
                let start = ((viewport * content_width - thumb)
                    * ui.preview_x.min(content_width - viewport)
                    * 8)
                    / (content_width * (content_width - viewport));
                let end = start + (thumb * 8).div_ceil(content_width);
                let row = line(r, r.height - 1);
                let fractions = [" ", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
                for cell in start / 8..end.div_ceil(8).min(viewport) {
                    let thumb = Rect::new(row.x + cell as u16, row.y, 1, 1);
                    if cell == start / 8 && start % 8 != 0 {
                        text(f, thumb, fractions[8 - start % 8], style().reversed());
                    } else if cell == end / 8 {
                        text(f, thumb, fractions[end % 8], style());
                    } else {
                        text(f, thumb, " ", style().reversed());
                    }
                }
            }
            for (i, s) in p.lines().iter().skip(ui.preview_y).take(rows).enumerate() {
                let mut parts = ratatui::text::Line::raw(s.as_str());
                if let Some((num, content)) = s.split_once(" │ ") {
                    parts = ratatui::text::Line::from(vec![
                        ratatui::text::Span::styled(format!("{num} │ "), style().dim()),
                        content.into(),
                    ])
                }
                f.render_widget(
                    Paragraph::new(parts)
                        .scroll((0, ui.preview_x.min(65535) as u16))
                        .style(style()),
                    line(r, 5 + i as u16),
                )
            }
        } else if let Some(notice) = preview_notice {
            let body = Rect::new(r.x, r.y + 2, r.width, r.height.saturating_sub(2));
            f.render_widget(wrapped_notice(notice), body);
        } else {
            let loading_preview;
            text(
                f,
                line(r, 2),
                if ui.loading {
                    "Loading folder…"
                } else {
                    let name = ui
                        .listing
                        .entries()
                        .get(ui.row)
                        .and_then(|e| e.path.file_name())
                        .unwrap_or_default();
                    loading_preview = format!("Loading preview: {}", single_line(name));
                    &loading_preview
                },
                style().dim(),
            )
        }
    }
    if let Some((s, sev)) = &ui.toast {
        let toast_style = match sev {
            Severity::Info => style(),
            Severity::Warning => style().bold(),
            Severity::Error => style().bold().underlined(),
        };
        let w = (s.width() + 4).min(usize::from(a.width)) as u16;
        let r = Rect::new(a.width - w, a.height.saturating_sub(4), w, 3);
        f.render_widget(Block::default().style(style()), r.intersection(a));
        text(f, inset(line(r, 1), 1), s, toast_style)
    }
    let desktop =
        std::env::var_os("TDNEXT_ZELLIJ").is_some() && std::env::var_os("ZELLIJ_PANE_ID").is_some();
    if desktop {
        crate::desktop_ui::paint(f, ui);
    }
    if let Some(d) = &ui.dialog {
        let buffer = f.buffer_mut();
        for y in a.y..a.bottom() {
            for x in a.x..a.right() {
                let cell = &mut buffer[(x, y)];
                if desktop {
                    let table = panes(a.width, a.height, ui)[1];
                    crate::desktop_ui::dim(cell, table.contains((x, y).into()) && y == table.y + 2);
                } else {
                    cell.modifier.insert(Modifier::DIM);
                }
            }
        }
        let area = dialog_area(a, d);
        f.render_widget(ratatui::widgets::Clear, area);
        f.render_widget(Block::default().style(style()), area);
        modal(f, d);
        if desktop {
            crate::desktop_ui::paint_modal(f, d);
        }
    }
}
pub fn hit(ui: &Ui, w: u16, h: u16, x: u16, y: u16) -> Hit {
    let pt = (x, y).into();
    if let Some(d) = &ui.dialog {
        let (body, input, cancel, submit) = dialogs(Rect::new(0, 0, w, h), d);
        if let Dialog::OpenWith {
            handlers,
            selected,
            failure,
            ..
        } = d
        {
            let (rows, top) = action_list(body, failure.is_some(), *selected);
            if rows.contains(pt) {
                let index = top + usize::from(y - rows.y);
                if index < handlers.len() {
                    return Hit::Handler(index);
                }
            }
            return Hit::None;
        }
        return if matches!(d, Dialog::Help { .. }) {
            Hit::None
        } else if cancel.contains(pt) {
            Hit::Cancel
        } else if submit.contains(pt) {
            Hit::Submit
        } else if matches!(d, Dialog::Name { .. }) && input.contains(pt) {
            Hit::Input
        } else {
            Hit::None
        };
    }
    let [folder, table, prev] = panes(w, h, ui);
    if table_scrollbar(ui, w, h).is_some_and(|bar| bar.track.contains(pt)) {
        return Hit::TableScrollbar;
    }
    if table.contains(pt) && y >= table.y + 3 {
        let idx = ui.top + usize::from(y - table.y - 3);
        if idx < ui.listing.entries().len() {
            return Hit::Table(idx);
        }
    }
    if folder.contains(pt) && y >= folder.y + 2 {
        let idx = ui.neighbour_top + usize::from(y - folder.y - 2);
        let parent = usize::from(ui.listing.directory().physical().parent().is_some());
        if (parent == 1 && idx == 0 && !ui.loading)
            || (parent..parent + ui.listing.neighbours().len()).contains(&idx)
        {
            return Hit::Folder(idx);
        }
    }
    if prev.contains(pt) {
        Hit::Preview
    } else {
        Hit::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Directory;
    use ratatui::{Terminal, backend::TestBackend};
    use std::path::Path;

    fn ui() -> Ui {
        Ui {
            icons: Default::default(),
            listing: Listing::empty(Directory::for_test(Path::new("/"))),
            preview: None,
            row: 0,
            top: 0,
            neighbour: 0,
            neighbour_top: 0,
            preview_x: 0,
            preview_y: 0,
            focus: Focus::Table,
            compact_preview: false,
            dialog: None,
            toast: None,
            loading: false,
        }
    }

    #[test]
    fn focused_header_remains_visible_with_empty_or_loading_list() {
        let mut ui = ui();
        for width in [80, 100] {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
            for loading in [false, true] {
                ui.loading = loading;
                ui.top = 100;
                ui.neighbour_top = 100;
                for focus in [Focus::Table, Focus::Folders, Focus::Preview] {
                    ui.focus = focus;
                    terminal.draw(|frame| draw(frame, &ui)).unwrap();
                    let buffer = terminal.backend().buffer();
                    let panes = panes(width, 24, &ui);
                    for (pane, pane_focus) in
                        panes
                            .into_iter()
                            .zip([Focus::Folders, Focus::Table, Focus::Preview])
                    {
                        if pane.width == 0 {
                            continue;
                        }
                        let cell = &buffer[(pane.x + 1, pane.y)];
                        assert_eq!(
                            cell.modifier.contains(Modifier::REVERSED),
                            focus == pane_focus
                        );
                        assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
                    }
                }
            }
        }
    }

    #[test]
    fn empty_folder_preview_shows_the_full_message() {
        let ui = ui();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let buffer = terminal.backend().buffer();
        let preview = panes(80, 24, &ui)[2];
        let message = (preview.y + 2..preview.bottom())
            .map(|y| {
                (preview.x + 1..preview.right() - 1)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .filter(|row| !row.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            message,
            "This folder is empty. Press n or f to create an item."
        );
    }

    #[test]
    fn name_modal_survives_tiny_terminal() {
        let mut ui = ui();
        ui.dialog = Some(Dialog::Name {
            title: "Name".into(),
            value: "example".into(),
            cursor: 7,
            selected: false,
            button: 0,
            instruction: false,
        });
        for (w, h) in [(50, 4), (50, 3), (2, 1), (0, 0)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| draw(frame, &ui)).unwrap();
        }
    }

    #[test]
    fn scrollbar_renders_and_captures_both_columns_at_every_track_row() {
        let mut ui = ui();
        *ui.listing.test_entries() = (0..30)
            .map(|i| crate::data::Entry {
                path: format!("file{i}").into(),
                ..Default::default()
            })
            .collect();
        ui.top = 10;
        let bar = table_scrollbar(&ui, 80, 15).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(80, 15)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let buffer = terminal.backend().buffer();
        for y in bar.track.y..bar.track.bottom() {
            for x in bar.track.x..bar.track.right() {
                assert!(matches!(hit(&ui, 80, 15, x, y), Hit::TableScrollbar));
                let expected = if bar.thumb.contains((x, y).into()) {
                    "█"
                } else {
                    "░"
                };
                assert_eq!(buffer[(x, y)].symbol(), expected);
                assert_eq!(buffer[(x, y)].fg, Color::Reset);
                assert_eq!(buffer[(x, y)].bg, Color::Reset);
            }
        }
        assert!(matches!(
            hit(&ui, 80, 15, bar.track.x - 1, bar.track.y),
            Hit::Table(10)
        ));
        assert_eq!(bar.top_for_thumb_y(0), 0);
        assert_eq!(bar.top_for_thumb_y(u16::MAX), 20);
        ui.top = 20;
        let bottom = table_scrollbar(&ui, 80, 15).unwrap();
        assert_eq!(bottom.thumb.bottom(), bottom.track.bottom());
        ui.listing.test_entries().truncate(10);
        assert!(table_scrollbar(&ui, 80, 15).is_none());
    }

    #[test]
    fn wide_preview_last_line_fits_above_horizontal_scrollbar() {
        let mut ui = ui();
        ui.preview = Some(Preview::new(
            vec![],
            (0..12)
                .map(|i| format!("{i:02} {}", "x".repeat(100)))
                .collect(),
        ));
        let pane = panes(80, 15, &ui)[2];
        assert_eq!(preview_rows(&ui, pane), 7);
        ui.preview_y = 12 - preview_rows(&ui, pane);
        let mut terminal = Terminal::new(TestBackend::new(80, 15)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(pane.x + 1, pane.y + 11)].symbol(), "1");
        assert_eq!(buffer[(pane.x + 2, pane.y + 11)].symbol(), "1");
    }

    #[test]
    fn desktop_preview_scrollbar_thumb_is_visible_and_moves() {
        let mut ui = ui();
        ui.preview = Some(Preview::new(vec![], vec!["x".repeat(100)]));
        let pane = panes(80, 24, &ui)[2];
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let capture = |terminal: &mut Terminal<TestBackend>, ui: &Ui| {
            terminal
                .draw(|frame| {
                    draw(frame, ui);
                    crate::desktop_ui::paint(frame, ui);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let y = pane.bottom() - 1;
            (pane.x + 1..pane.right() - 1)
                .filter(|&x| {
                    let cell = &buffer[(x, y)];
                    cell.modifier.contains(Modifier::REVERSED) || cell.symbol() != " "
                })
                .collect::<Vec<_>>()
        };
        let before = capture(&mut terminal, &ui);
        assert!(
            before.len() > 1,
            "whole-cell scrollbar thumb must be visible: {before:?}"
        );
        ui.preview_x = 100 - usize::from(pane.width - 2);
        let after = capture(&mut terminal, &ui);
        assert!(
            after.len() > 1,
            "scrolled thumb must remain visible: {after:?}"
        );
        assert!(after[0] > before[0], "thumb must move right");
    }

    #[test]
    fn desktop_pending_delete_is_visibly_disabled_until_ready() {
        let mut ui = ui();
        ui.dialog = Some(Dialog::Delete {
            name: "entry".into(),
            button: 0,
            ready: false,
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let render = |terminal: &mut Terminal<TestBackend>, ui: &Ui| {
            terminal
                .draw(|frame| {
                    draw(frame, ui);
                    crate::desktop_ui::paint_modal(frame, ui.dialog.as_ref().unwrap());
                })
                .unwrap();
            let (body, _, _, submit) =
                dialogs(Rect::new(0, 0, 80, 24), ui.dialog.as_ref().unwrap());
            let buffer = terminal.backend().buffer();
            (
                buffer[(submit.x + 5, submit.y + 1)].clone(),
                buffer[(body.x, body.y)].clone(),
            )
        };
        let (pending, surface) = render(&mut terminal, &ui);
        assert!(
            pending.modifier.contains(Modifier::DIM),
            "pending delete must be dimmed: {pending:?}"
        );
        assert_eq!(
            pending.bg, surface.bg,
            "pending delete must not use the active destructive surface"
        );
        if let Some(Dialog::Delete { ready, .. }) = &mut ui.dialog {
            *ready = true;
        }
        let (ready, _) = render(&mut terminal, &ui);
        assert_ne!(
            ready.bg, pending.bg,
            "ready delete must regain its destructive surface"
        );
        assert!(!ready.modifier.contains(Modifier::DIM));
    }

    #[test]
    fn terminal_defaults_and_semantic_selection_are_used_for_table_and_preview() {
        let mut ui = ui();
        ui.listing.test_entries().push(crate::data::Entry {
            path: "file".into(),
            ..Default::default()
        });
        ui.preview = Some(Preview::new(
            vec!["metadata".into()],
            vec!["content".into()],
        ));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let buffer = terminal.backend().buffer();
        let [_, table, preview] = panes(80, 24, &ui);
        for cell in &buffer.content {
            assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
        }
        assert!(
            buffer[(table.x + 1, table.y + 3)]
                .modifier
                .contains(Modifier::REVERSED)
        );
        assert!(
            buffer[(preview.x + 1, preview.y + 2)]
                .modifier
                .contains(Modifier::DIM)
        );
        assert!(
            !buffer[(preview.x + 1, preview.y + 5)]
                .modifier
                .contains(Modifier::REVERSED)
        );
    }

    #[test]
    fn modal_uses_default_colors_and_semantic_focus() {
        let mut ui = ui();
        ui.dialog = Some(Dialog::Name {
            title: "Name".into(),
            value: "abc".into(),
            cursor: 1,
            selected: false,
            button: 0,
            instruction: false,
        });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let buffer = terminal.backend().buffer();
        let (body, input, _, submit) =
            dialogs(Rect::new(0, 0, 80, 24), ui.dialog.as_ref().unwrap());
        for cell in &buffer.content {
            assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
        }
        assert!(buffer[(0, 0)].modifier.contains(Modifier::DIM));
        assert!(!buffer[(body.x, body.y)].modifier.contains(Modifier::DIM));
        assert!(
            buffer[(input.x + 4, input.y + 1)]
                .modifier
                .contains(Modifier::REVERSED)
        );
        assert!(
            buffer[(submit.x, submit.y)]
                .modifier
                .contains(Modifier::BOLD)
        );
    }
    fn buffer_row(buffer: &ratatui::buffer::Buffer, y: u16, x0: u16, x1: u16) -> String {
        (x0..x1)
            .map(|x| buffer[(x, y)].symbol().to_owned())
            .collect()
    }

    #[test]
    fn help_displays_every_shortcut_in_compact_desktop_pane() {
        let mut ui = ui();
        ui.dialog = Some(Dialog::Help { scroll: 0 });
        let (w, h) = (58, 19);
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let screen = (0..h)
            .map(|y| buffer_row(terminal.backend().buffer(), y, 0, w))
            .collect::<Vec<_>>()
            .join(" ");
        let words = screen.split_whitespace().collect::<Vec<_>>().join(" ");
        for shortcut in [
            "Arrows/j/k: select",
            "Enter/l: open",
            "Backspace/h: parent",
            "v: preview / list",
            "b: folders",
            "Tab: desktop focus",
            "g: go to path",
            "n: new folder",
            "f: new file",
            "r: rename",
            "e: edit",
            "o: open with",
            "y: copy",
            "x: cut",
            "p: paste",
            "d: delete permanently",
            ".: hidden files",
            "Ctrl+r: refresh",
            "Escape: close",
        ] {
            assert!(words.contains(shortcut), "{shortcut} is missing: {words}");
        }
    }

    fn rows_rect(ui: &Ui, w: u16, h: u16) -> Rect {
        let table = panes(w, h, ui)[1];
        let shrink = u16::from(table_scrollbar(ui, w, h).is_some()) * 2;
        Rect::new(
            table.x,
            table.y,
            table.width.saturating_sub(shrink),
            table.height,
        )
    }
    fn find_text_x(
        buffer: &ratatui::buffer::Buffer,
        y: u16,
        x0: u16,
        x1: u16,
        needle: &str,
    ) -> Option<u16> {
        // Cell-exact search: each ASCII glyph occupies exactly one cell, so a
        // preceding CJK name cannot skew the column offset the way a
        // string `find` on joined symbols would.
        let want: Vec<String> = needle.chars().map(|c| c.to_string()).collect();
        if want.is_empty() || (x1 - x0) < want.len() as u16 {
            return None;
        }
        for start in x0..=x1 - want.len() as u16 {
            let mut ok = true;
            for (i, w) in want.iter().enumerate() {
                if buffer[(start + i as u16, y)].symbol() != *w {
                    ok = false;
                    break;
                }
            }
            if ok {
                return Some(start);
            }
        }
        None
    }
    fn entry_with(name: &str, size: &str, modified: &str) -> crate::data::Entry {
        crate::data::Entry {
            path: std::path::PathBuf::from(name),
            directory: false,
            size: size.into(),
            modified: modified.into(),
        }
    }

    #[test]
    fn filename_with_markup_is_rendered_literally() {
        let tmp = tempfile::tempdir().unwrap();
        let filename = "[bold]literal.txt";
        std::fs::write(tmp.path().join(filename), b"contents").unwrap();
        let mut ui = ui();
        ui.listing = crate::data::list(Directory::for_test(tmp.path()), false);
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let rows = rows_rect(&ui, 120, 30);
        let row = buffer_row(
            terminal.backend().buffer(),
            rows.y + 3,
            rows.x,
            rows.right(),
        );
        assert!(row.contains(filename), "filename was altered: {row:?}");
    }

    #[test]
    fn horizontal_preview_offset_reveals_hidden_file_content() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("long.txt");
        std::fs::write(&file, format!("{}ENDMARK", "x".repeat(60))).unwrap();
        let mut ui = ui();
        ui.preview = Some(crate::data::preview(&file));
        let pane = panes(80, 24, &ui)[2];
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let row = buffer_row(
            terminal.backend().buffer(),
            pane.y + 5,
            pane.x,
            pane.right(),
        );
        assert!(!row.contains("ENDMARK"));
        ui.preview_x = 50;
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let row = buffer_row(
            terminal.backend().buffer(),
            pane.y + 5,
            pane.x,
            pane.right(),
        );
        assert!(row.contains("ENDMARK"), "scrolled preview: {row:?}");
    }

    #[test]
    fn truncated_file_preview_discloses_status_on_screen() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("long.txt");
        std::fs::write(&file, "x".repeat(513)).unwrap();
        let mut ui = ui();
        ui.preview = Some(crate::data::preview(&file));
        let pane = panes(120, 30, &ui)[2];
        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let meta = buffer_row(
            terminal.backend().buffer(),
            pane.y + 3,
            pane.x,
            pane.right(),
        );
        assert!(meta.contains("truncated"), "preview metadata: {meta:?}");
    }

    #[test]
    fn preview_displays_numbered_file_contents_on_screen() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("note.txt");
        std::fs::write(&file, "first\nsecond\n").unwrap();
        let mut ui = ui();
        ui.preview = Some(crate::data::preview(&file));
        let pane = panes(80, 24, &ui)[2];
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let buffer = terminal.backend().buffer();
        let first = buffer_row(buffer, pane.y + 5, pane.x, pane.right());
        let second = buffer_row(buffer, pane.y + 6, pane.x, pane.right());
        assert!(first.contains("1 │ first"), "{first}");
        assert!(second.contains("2 │ second"), "{second}");
    }

    #[test]
    fn directory_error_is_readable_in_full_in_table_and_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("missing-directory-with-a-long-name");
        let mut ui = ui();
        ui.listing = crate::data::list(Directory::for_test(&missing), false);
        let error = ui.listing.error();
        assert!(error.starts_with("Cannot read directory: "), "{error}");
        let expected = error.split_whitespace().collect::<String>();

        for (w, h, compact_preview) in [(58, 19, false), (58, 19, true), (98, 33, false)] {
            ui.compact_preview = compact_preview;
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| draw(frame, &ui)).unwrap();
            let [_, table, preview] = panes(w, h, &ui);
            for pane in [table, preview].into_iter().filter(|pane| pane.width > 0) {
                let screen = (pane.y + 2..pane.bottom())
                    .map(|y| buffer_row(terminal.backend().buffer(), y, pane.x, pane.right()))
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(
                    screen
                        .split_whitespace()
                        .collect::<String>()
                        .contains(&expected),
                    "expected {error:?} in pane {pane:?}:\n{screen}"
                );
            }
        }
    }

    #[test]
    fn long_names_and_full_metadata_share_row_without_overlap() {
        for name in [
            "a-very-long-filename-with-room-to-spare.txt",
            "資料報告書-完整的檔案名稱-2026.txt",
        ] {
            let mut ui = ui();
            *ui.listing.test_entries() = vec![entry_with(name, "12,345 B", "2023-11-14 22:13")];
            let (w, h) = (200, 30);
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| draw(frame, &ui)).unwrap();
            let buffer = terminal.backend().buffer().clone();
            let rows = rows_rect(&ui, w, h);
            let header = buffer_row(&buffer, rows.y + 2, rows.x, rows.right());
            let row = buffer_row(&buffer, rows.y + 3, rows.x, rows.right());
            assert!(header.contains("Name"), "header {header:?} for {name}");
            assert!(header.contains("Size"), "header {header:?}");
            assert!(header.contains("Modified"), "header {header:?}");
            assert!(row.contains("12,345 B"), "row {row:?}");
            // Full-name presence is checked spaceless below for CJK correctness.
            assert!(row.contains("2023-11-14 22:13"), "row {row:?}");
            // NOTE: TestBackend stores one symbol per cell, so wide CJK glyphs read
            // back with a padding cell between graphemes; compare spaceless.
            let flat: String = row.chars().filter(|c| *c != ' ').collect();
            assert!(
                flat.contains(&name.replace(' ', "")),
                "row {row:?} should show {name}"
            );
            assert!(
                !row.contains('…'),
                "wide table must not ellipsis {name:?}: {row:?}"
            );
            let size_header =
                find_text_x(&buffer, rows.y + 2, rows.x, rows.right(), "Size").unwrap();
            let size_value =
                find_text_x(&buffer, rows.y + 3, rows.x, rows.right(), "12,345 B").unwrap();
            assert_eq!(size_header, size_value, "size column starts under header");
            let date_header =
                find_text_x(&buffer, rows.y + 2, rows.x, rows.right(), "Modified").unwrap();
            let date_value = find_text_x(
                &buffer,
                rows.y + 3,
                rows.x,
                rows.right(),
                "2023-11-14 22:13",
            )
            .unwrap();
            assert_eq!(date_header, date_value, "date column starts under header");
            assert_eq!(date_header - size_header, 11, "size field keeps 9 + 2 gap");
            // Overlap check on display cells: name area ends before size starts.
            // For CJK use display width rather than byte length.
            let name_width: usize = unicode_width::UnicodeWidthStr::width(name);
            // spaceless flat check already proves full name fits; here only the
            // ASCII name has a byte-exact end offset worth asserting.
            if name.is_ascii() {
                let name_end = row.find(name).unwrap() + name.len();
                assert!(name_end as u16 + 1 < size_value, "name must not touch size");
            } else {
                assert!(
                    (name_width as u16) < size_value - rows.x,
                    "CJK name width {name_width} must fit before size at {size_value}"
                );
            }
            assert!(
                size_value + "12,345 B".len() as u16 + 1 < date_value,
                "size must not touch date"
            );
        }
    }

    #[test]
    fn compact_widths_give_remaining_cells_to_filename() {
        for (w, name) in [(30u16, "a".repeat(22)), (50u16, "b".repeat(27))] {
            let mut ui = ui();
            *ui.listing.test_entries() = vec![entry_with(&name, "5 B", "2023-11-14 22:13")];
            let h = 24u16;
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| draw(frame, &ui)).unwrap();
            let buffer = terminal.backend().buffer().clone();
            let rows = rows_rect(&ui, w, h);
            let header = buffer_row(&buffer, rows.y + 2, rows.x, rows.right());
            let row = buffer_row(&buffer, rows.y + 3, rows.x, rows.right());
            assert!(header.contains("Name"), "compact header {header:?} at {w}");
            assert!(
                !header.contains("Modified"),
                "date hidden at {w}: {header:?}"
            );
            assert!(row.contains(&name), "name fits at {w}: {row:?}");
            assert!(!row.contains("2023-11-14"), "date hidden at {w}: {row:?}");
            if w == 50 {
                assert!(header.contains("Size"), "size shown at 50: {header:?}");
                assert!(row.contains("5 B"), "size shown at 50: {row:?}");
            } else {
                assert!(!header.contains("Size"), "size hidden at 30: {header:?}");
            }
        }
    }

    #[test]
    fn resize_moves_modified_column_right_and_keeps_selection() {
        let mut ui = ui();
        *ui.listing.test_entries() = vec![
            entry_with("a-first.txt", "1 B", "2023-11-14 22:13"),
            entry_with("b-second-longer-than-twenty.txt", "2 B", "2023-11-14 22:13"),
        ];
        ui.row = 1;
        ui.focus = Focus::Table;
        let h = 30u16;
        let mut before = Terminal::new(TestBackend::new(160, h)).unwrap();
        before.draw(|frame| draw(frame, &ui)).unwrap();
        let before_buf = before.backend().buffer().clone();
        let before_rows = rows_rect(&ui, 160, h);
        let before_header = buffer_row(
            &before_buf,
            before_rows.y + 2,
            before_rows.x,
            before_rows.right(),
        );
        let before_row = buffer_row(
            &before_buf,
            before_rows.y + 4,
            before_rows.x,
            before_rows.right(),
        );
        let mut after = Terminal::new(TestBackend::new(200, h)).unwrap();
        after.draw(|frame| draw(frame, &ui)).unwrap();
        let after_buf = after.backend().buffer().clone();
        let after_rows = rows_rect(&ui, 200, h);
        let after_header = buffer_row(
            &after_buf,
            after_rows.y + 2,
            after_rows.x,
            after_rows.right(),
        );
        let after_row = buffer_row(
            &after_buf,
            after_rows.y + 4,
            after_rows.x,
            after_rows.right(),
        );
        let before_date = before_header.find("Modified").unwrap();
        let after_date = after_header.find("Modified").unwrap();
        assert!(after_date > before_date, "date moves right on widen");
        assert!(after_row.contains("b-second-longer-than-twenty.txt"));
        assert!(before_row.contains("b-second-longer-than-twenty.txt"));
        assert_ne!(before_row, after_row, "wider table reflows spacing");
        for (term_rows, buf) in [(before_rows, &before_buf), (after_rows, &after_buf)] {
            let selected = &buf[(term_rows.x + 1, term_rows.y + 4)];
            assert!(
                selected.modifier.contains(Modifier::REVERSED),
                "selected row keeps focus style"
            );
            let unselected = &buf[(term_rows.x + 1, term_rows.y + 3)];
            assert!(!unselected.modifier.contains(Modifier::REVERSED));
        }
    }

    #[test]
    fn scrollbar_leaves_complete_modified_date_visible() {
        let mut ui = ui();
        *ui.listing.test_entries() = (0..40)
            .map(|i| entry_with(&format!("file-{i:02}.txt"), "4 B", "2023-11-14 22:13"))
            .collect();
        let (w, h) = (180, 24);
        let bar = table_scrollbar(&ui, w, h).expect("40 rows must scroll at h=24");
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|frame| draw(frame, &ui)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let rows = rows_rect(&ui, w, h);
        let header = buffer_row(&buffer, rows.y + 2, rows.x, rows.right());
        let row = buffer_row(&buffer, rows.y + 3, rows.x, rows.right());
        assert!(
            header.contains("Modified"),
            "date header survives scrollbar"
        );
        assert!(
            row.contains("2023-11-14 22:13"),
            "first date not clipped by scrollbar: {row:?}"
        );
        let date_x = rows.x as usize + row.find("2023-11-14 22:13").unwrap();
        assert!(
            date_x + "2023-11-14 22:13".len() <= bar.track.x as usize,
            "date ends before scrollbar track"
        );
        let size_x = rows.x as usize + row.find("4 B").unwrap();
        let date_start = rows.x as usize + row.find("2023-11-14 22:13").unwrap();
        assert!(size_x + "4 B".len() < date_start);
    }

    #[test]
    fn scrollbar_appearance_shrinks_name_column_and_keeps_selection() {
        let mut ui = ui();
        *ui.listing.test_entries() = (0..40)
            .map(|i| entry_with(&format!("file-{i:02}.txt"), "4 B", "2023-11-14 22:13"))
            .collect();
        ui.row = 1;
        ui.focus = Focus::Table;
        let w = 180u16;
        assert!(
            table_scrollbar(&ui, w, 80).is_none(),
            "tall pane has no scrollbar"
        );
        assert!(
            table_scrollbar(&ui, w, 24).is_some(),
            "short pane must scroll"
        );
        let tall_rows = rows_rect(&ui, w, 80);
        let short_rows = rows_rect(&ui, w, 24);
        assert_eq!(
            tall_rows.width,
            short_rows.width + 2,
            "track steals two cells from name area"
        );
        let mut tall = Terminal::new(TestBackend::new(w, 80)).unwrap();
        tall.draw(|frame| draw(frame, &ui)).unwrap();
        let tall_buf = tall.backend().buffer().clone();
        let tall_header = buffer_row(&tall_buf, tall_rows.y + 2, tall_rows.x, tall_rows.right());
        let mut short = Terminal::new(TestBackend::new(w, 24)).unwrap();
        short.draw(|frame| draw(frame, &ui)).unwrap();
        let short_buf = short.backend().buffer().clone();
        let short_header = buffer_row(
            &short_buf,
            short_rows.y + 2,
            short_rows.x,
            short_rows.right(),
        );
        let short_row = buffer_row(
            &short_buf,
            short_rows.y + 4,
            short_rows.x,
            short_rows.right(),
        );
        assert_eq!(
            tall_header.find("Modified").unwrap(),
            short_header.find("Modified").unwrap() + 2,
            "date shifts left by scrollbar width"
        );
        assert!(short_header.contains("Modified"));
        assert!(short_row.contains("2023-11-14 22:13"));
        assert!(short_row.contains("file-01.txt"));
        let selected = &short_buf[(short_rows.x + 1, short_rows.y + 4)];
        assert!(
            selected.modifier.contains(Modifier::REVERSED),
            "selection survives scrollbar change"
        );
    }

    #[test]
    fn size_units_fit_inside_size_column_without_clipping() {
        for visible in ["999,999 B", "977 KiB", "1.2 MiB"] {
            let mut ui = ui();
            *ui.listing.test_entries() =
                vec![entry_with("sparse-file", visible, "2023-11-14 22:13")];
            let (w, h) = (180, 24);
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|frame| draw(frame, &ui)).unwrap();
            let buffer = terminal.backend().buffer().clone();
            let rows = rows_rect(&ui, w, h);
            let row = buffer_row(&buffer, rows.y + 3, rows.x, rows.right());
            assert!(row.contains(visible), "size {visible} visible in {row:?}");
            assert!(
                row.contains("2023-11-14 22:13"),
                "date still visible with {visible}"
            );
            let start = row.find(visible).unwrap();
            assert!(
                row[start + visible.len()..].starts_with(' '),
                "unit not cut off in {row:?}"
            );
        }
    }

    #[test]
    fn separator_lines_stay_static_across_focus() {
        for w in [50u16, 180u16] {
            let h = 24u16;
            let mut snapshots = Vec::new();
            for focus in [Focus::Table, Focus::Folders, Focus::Preview] {
                let mut ui = ui();
                *ui.listing.test_entries() =
                    vec![entry_with("file.txt", "4 B", "2023-11-14 22:13")];
                ui.focus = focus;
                let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                terminal.draw(|frame| draw(frame, &ui)).unwrap();
                let buffer = terminal.backend().buffer().clone();
                let mut separators = Vec::new();
                for pane in panes(w, h, &ui) {
                    if pane.width == 0 {
                        continue;
                    }
                    let line = buffer_row(&buffer, pane.y + 1, pane.x, pane.right());
                    assert!(line.contains("────────"), "pane separator at {w}: {line:?}");
                    assert!(
                        line.chars().all(|c| c == '─'),
                        "separator is only dashes: {line:?}"
                    );
                    for x in pane.x..pane.right() {
                        assert!(buffer[(x, pane.y + 1)].modifier.contains(Modifier::DIM));
                    }
                    separators.push(line);
                }
                assert!(!separators.is_empty());
                snapshots.push(separators);
            }
            assert_eq!(snapshots[0], snapshots[1]);
            assert_eq!(snapshots[1], snapshots[2]);
        }
    }
}
