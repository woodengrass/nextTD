use super::{App, Focus, Plugin, Section};
use crate::preferences::{self, Appearance, IconMode};
use crate::ui::{Hit, Targets};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
use std::{collections::BTreeSet, sync::mpsc};

fn general_app(root: &std::path::Path) -> App {
    let (tx, rx) = mpsc::channel();
    App {
        root: root.to_path_buf(),
        appearance: Some(Appearance::default()),
        editor: None,
        plugins: Vec::new(),
        section: Section::General,
        focus: Focus::Provider,
        row: Some(0),
        list_top: 0,
        general_top: 0,
        general_size: (0, 0),
        general_follow_focus: true,
        feedback: String::new(),
        feedback_top: 0,
        catalog_error: None,
        dialog: None,
        busy: false,
        protected: BTreeSet::new(),
        protection_valid: true,
        tx,
        rx,
    }
}

#[test]
fn plugins_shows_bundled_opencode_before_installation() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    app.refresh_plugins(tdnext_manager::Manager::at(dir.path().to_path_buf()));
    app.switch_section(Section::Plugins);

    let (screen, _) = settings_frame(&mut app, 120, 38);
    assert!(
        (0..screen.area.height).any(|y| {
            let row: String = (0..screen.area.width)
                .map(|x| screen[(x, y)].symbol())
                .collect();
            row.contains("OpenCode  Available")
        }),
        "Settings should show the bundled OpenCode plugin as Available on fresh state"
    );
}

#[test]
fn plugin_selection_follows_the_id_after_a_catalog_insertion() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let catalog = || tdnext_manager::Manager::at(root.to_path_buf());
    let mut app = general_app(root);
    app.refresh_plugins(catalog());
    app.switch_section(Section::Plugins);
    let (_, targets) = settings_frame(&mut app, 58, 20);
    for _ in 0..2 {
        crate::input::handle(
            &mut app,
            Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            &targets,
        );
    }
    let (before, _) = settings_frame(&mut app, 58, 20);
    assert!(screen_contains(&before, "Optional compatibility text"));

    std::fs::write(
        root.join("plugins.json"),
        r#"{"installed":["aaa","desktop","files","icons"],"enabled":["desktop","files","icons"]}"#,
    )
    .unwrap();
    app.refresh_plugins(catalog());
    let (after, _) = settings_frame(&mut app, 58, 20);
    assert!(
        screen_contains(&after, "Optional compatibility text"),
        "refresh selected another plugin: {after:?}"
    );
}

#[test]
fn removing_the_selected_plugin_does_not_select_a_different_action_target() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let state = root.join("plugins.json");
    std::fs::write(
        &state,
        r#"{"installed":["aaa","desktop","files"],"enabled":["desktop","files"]}"#,
    )
    .unwrap();
    let mut app = general_app(root);
    app.refresh_plugins(tdnext_manager::Manager::at(root.to_path_buf()));
    app.switch_section(Section::Plugins);
    let (before, _) = settings_frame(&mut app, 58, 20);
    assert!(screen_contains(&before, "Manifest missing"));

    std::fs::write(
        &state,
        r#"{"installed":["desktop","files"],"enabled":["desktop","files"]}"#,
    )
    .unwrap();
    app.refresh_plugins(tdnext_manager::Manager::at(root.to_path_buf()));
    assert!(!app.action_available(tdnext_manager::Action::Disable));
}

fn screen_contains(buffer: &Buffer, text: &str) -> bool {
    (0..buffer.area.height).any(|y| {
        let row: String = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        row.contains(text)
    })
}

#[test]
fn opening_plugins_keeps_a_known_catalog_error_visible() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("plugins.json"), "{not json").unwrap();
    let mut app = general_app(dir.path());
    app.refresh_plugins(tdnext_manager::Manager::at(dir.path().to_path_buf()));
    let (_, targets) = settings_frame(&mut app, 120, 38);
    assert!(app.feedback.starts_with("Cannot load plugins"));
    for (key, modifiers) in [
        (KeyCode::BackTab, KeyModifiers::SHIFT),
        (KeyCode::Enter, KeyModifiers::NONE),
    ] {
        crate::input::handle(
            &mut app,
            Event::Key(KeyEvent::new(key, modifiers)),
            &targets,
        );
    }
    let (screen, _) = settings_frame(&mut app, 120, 38);
    let feedback: String = (0..screen.area.height)
        .flat_map(|y| (0..screen.area.width).map(move |x| (x, y)))
        .map(|pos| screen[pos].symbol())
        .collect();
    assert!(app.section == Section::Plugins);
    assert!(
        feedback.contains("Cannot load plugins"),
        "Plugins lost the known catalog error: {:?}",
        app.feedback
    );
}

#[test]
fn catalog_recovery_replaces_only_the_catalog_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plugins.json");
    let load = || tdnext_manager::Manager::at(dir.path().to_path_buf());
    for save_preference in [true, false] {
        std::fs::write(&path, "{not json").unwrap();
        let mut app = general_app(dir.path());
        app.refresh_plugins(load());
        app.switch_section(Section::Plugins);
        assert!(app.feedback.starts_with("Cannot load plugins"));

        let expected = if save_preference {
            app.choose(Focus::Style, "codicons");
            "Appearance saved. Restart desktop to apply."
        } else {
            "Changes apply after restarting the desktop."
        };
        std::fs::write(&path, r#"{"installed":[],"enabled":[]}"#).unwrap();
        app.refresh_plugins(load());

        assert!(app.plugins.iter().any(|plugin| plugin.id == "icons"));
        assert_eq!(app.feedback, expected);
    }
}

#[test]
fn general_heading_after_resize_matches_direct_start() {
    fn body_top(app: &mut App, w: u16, h: u16) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        terminal
            .draw(|frame| {
                crate::ui::draw(frame, app);
            })
            .unwrap();
        (0..w)
            .map(|x| terminal.backend().buffer()[(x, 6)].symbol())
            .collect()
    }
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    let expected = body_top(&mut app, 98, 36);
    assert!(expected.contains("Icon appearance"));
    let mut resized = general_app(dir.path());
    body_top(&mut resized, 60, 10);
    assert_eq!(body_top(&mut resized, 98, 36), expected);
}

#[test]
fn changing_provider_preserves_the_latest_saved_style() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("appearance.json");
    preferences::save(
        &path,
        &Appearance {
            provider_id: None,
            icon_mode: IconMode::Codicons,
        },
    )
    .unwrap();
    let mut app = general_app(dir.path());
    app.choose(Focus::Provider, "icons");
    let saved = preferences::appearance(dir.path()).unwrap();
    assert_eq!(saved.provider_id.as_deref(), Some("icons"));
    assert_eq!(saved.icon_mode, IconMode::Codicons);
}

fn settings_frame(app: &mut App, width: u16, height: u16) -> (Buffer, Targets) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut targets = Targets(Vec::new());
    let frame = terminal
        .draw(|frame| targets = crate::ui::draw(frame, app))
        .unwrap();
    (frame.buffer.clone(), targets)
}

#[test]
fn general_mouse_wheel_reaches_editor_and_returns_to_provider() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    let (_, mut targets) = settings_frame(&mut app, 58, 19);
    for kind in [MouseEventKind::ScrollDown, MouseEventKind::ScrollUp] {
        let control = match kind {
            MouseEventKind::ScrollDown => Focus::Editor,
            _ => Focus::Provider,
        };
        for _ in 0..13 {
            crate::input::handle(
                &mut app,
                Event::Mouse(MouseEvent {
                    kind,
                    column: 22,
                    row: 10,
                    modifiers: KeyModifiers::NONE,
                }),
                &targets,
            );
            (_, targets) = settings_frame(&mut app, 58, 19);
        }
        assert!(
            targets
                .0
                .iter()
                .any(|(_, hit)| matches!(hit, Hit::Focus(focus) if *focus == control)),
            "{kind:?} did not reveal the requested dropdown"
        );
    }
}

#[test]
fn compact_plugins_keeps_a_clickable_row_when_feedback_needs_two_lines() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    app.section = Section::Plugins;
    app.plugins.push(Plugin {
        id: "monitor".into(),
        name: "Monitor".into(),
        description: "Launch the real btop system monitor".into(),
        role: "desktop.view".into(),
        installed: true,
        enabled: false,
        missing: false,
        diagnostic: None,
    });
    app.feedback = "Disable: monitor; affected: monitor. Restart desktop to apply.".into();
    let (buffer, targets) = settings_frame(&mut app, 58, 19);
    let row = (0..19).find(|&y| {
        let line: String = (0..58).map(|x| buffer[(x, y)].symbol()).collect();
        line.contains("Monitor  Installed")
    });
    assert!(
        row.is_some_and(|y| matches!(targets.at(5, y), Some(Hit::Row(0)))),
        "the installed Monitor row should remain visible and clickable beside feedback"
    );
}

#[test]
fn wide_plugin_names_leave_room_for_the_state_column() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    app.switch_section(Section::Plugins);
    app.plugins = vec![
        plugin("long", "寬".repeat(60)),
        plugin("short", "Short".into()),
    ];
    let (buffer, targets) = settings_frame(&mut app, 58, 20);
    let (rect, _) = targets
        .0
        .iter()
        .find(|(_, hit)| matches!(hit, Hit::Row(0)))
        .unwrap();
    let state_column = (rect.x..rect.right())
        .find(|&x| buffer[(x, rect.y - 1)].symbol() == "S")
        .expect("the State heading should fit");
    let row = (rect.x..rect.right())
        .map(|x| buffer[(x, rect.y)].symbol())
        .collect::<String>();
    assert_eq!(row.matches('寬').count(), 20);
    assert!(row.contains('…'));
    assert_eq!(buffer[(state_column, rect.y)].symbol(), "E");
    assert!(row.trim_end().ends_with("Enabled"));

    crate::input::handle(
        &mut app,
        Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
        &targets,
    );
    let (buffer, _) = settings_frame(&mut app, 58, 20);
    assert_eq!(buffer[(state_column, rect.y)].symbol(), "E");
    assert!(screen_contains(&buffer, "Short"));
}

#[test]
fn plugins_with_the_same_display_name_show_their_ids() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    app.switch_section(Section::Plugins);
    app.plugins = vec![
        plugin("aaa", "Same Name".into()),
        plugin("aaab", "Same Name".into()),
    ];
    let (buffer, targets) = settings_frame(&mut app, 58, 24);
    for (index, id) in ["aaa:", "aaab:"].into_iter().enumerate() {
        let (rect, _) = targets
            .0
            .iter()
            .find(|(_, hit)| matches!(hit, Hit::Row(row) if *row == index))
            .unwrap();
        let row: String = (rect.x..rect.right())
            .map(|x| buffer[(x, rect.y)].symbol())
            .collect();
        assert!(row.contains(id) && row.contains("Same Name"), "{row:?}");
    }
}

fn plugin(id: &str, name: String) -> Plugin {
    Plugin {
        id: id.into(),
        name,
        description: String::new(),
        role: "desktop.view".into(),
        installed: true,
        enabled: true,
        missing: false,
        diagnostic: None,
    }
}

#[test]
fn compact_plugin_feedback_stays_on_the_last_line_at_the_scroll_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    app.section = Section::Plugins;
    app.feedback = "Disable: monitor; affected: monitor. Restart desktop to apply.".into();
    let (_, mut targets) = settings_frame(&mut app, 58, 19);

    for kind in [
        MouseEventKind::ScrollDown,
        MouseEventKind::ScrollDown,
        MouseEventKind::ScrollUp,
    ] {
        crate::input::handle(
            &mut app,
            Event::Mouse(MouseEvent {
                kind,
                column: 30,
                row: 17,
                modifiers: KeyModifiers::NONE,
            }),
            &targets,
        );
        let (buffer, next_targets) = settings_frame(&mut app, 58, 19);
        let feedback: String = (2..56).map(|x| buffer[(x, 17)].symbol()).collect();
        let expected = match kind {
            MouseEventKind::ScrollDown => "to apply.",
            _ => "Disable: monitor; affected: monitor. Restart desktop",
        };
        assert_eq!(feedback.trim_end(), expected);
        targets = next_targets;
    }
}

#[test]
fn widening_the_scrolled_plugin_list_shows_all_rows_that_fit() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    app.section = Section::Plugins;
    app.focus = Focus::List;
    for name in [
        "Desktop", "Files", "Codicons", "Monitor", "Settings", "Shell",
    ] {
        app.plugins.push(Plugin {
            id: name.to_ascii_lowercase(),
            name: name.into(),
            description: String::new(),
            role: "desktop.view".into(),
            installed: true,
            enabled: true,
            missing: false,
            diagnostic: None,
        });
    }
    let visible_rows = |targets: &Targets| {
        targets
            .0
            .iter()
            .filter_map(|(_, hit)| match hit {
                Hit::Row(row) => Some(*row),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (_, mut targets) = settings_frame(&mut app, 58, 19);
    for _ in 0..4 {
        crate::input::handle(
            &mut app,
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 30,
                row: 10,
                modifiers: KeyModifiers::NONE,
            }),
            &targets,
        );
        (_, targets) = settings_frame(&mut app, 58, 19);
    }
    assert_eq!(visible_rows(&targets), [4]);

    let (buffer, targets) = settings_frame(&mut app, 138, 40);
    assert_eq!(visible_rows(&targets), [0, 1, 2, 3, 4, 5]);
    let (selected, _) = targets
        .0
        .iter()
        .find(|(_, hit)| matches!(hit, Hit::Row(4)))
        .unwrap();
    assert_eq!(
        buffer[(selected.x, selected.y)].bg,
        ratatui::style::Color::Cyan
    );
}

#[test]
fn plugin_detail_uses_the_last_cell_for_an_ellipsis_only_when_clipped() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    app.section = Section::Plugins;
    app.plugins.push(Plugin {
        id: "settings".into(),
        name: "Settings".into(),
        description: "Manage installed and enabled plugins".into(),
        role: "desktop.view".into(),
        installed: true,
        enabled: true,
        missing: false,
        diagnostic: None,
    });
    app.protected.insert("settings".into());
    let detail = |app: &mut App, width, height, prefix: &str| {
        let (buffer, _) = settings_frame(app, width, height);
        (0..height)
            .map(|y| {
                (1..width - 1)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .find(|line| line.starts_with(prefix))
            .unwrap()
            .trim_end()
            .to_owned()
    };
    assert_eq!(
        detail(&mut app, 58, 19, "Protected"),
        "Protected (running Desktop / Settings): Manage installe…"
    );
    assert_eq!(
        detail(&mut app, 98, 33, "Protected"),
        "Protected (running Desktop / Settings): Manage installed and enabled plugins"
    );
    app.plugins[0].description = "xxxxxxxxxxxxxx界ending".into();
    assert_eq!(
        detail(&mut app, 58, 19, "Protected"),
        "Protected (running Desktop / Settings): xxxxxxxxxxxxxx …"
    );
    app.protected.clear();
    app.plugins[0].description =
        "Optional compatibility text and Nerd Font Codicons service".into();
    assert_eq!(
        detail(&mut app, 58, 19, "Optional"),
        "Optional compatibility text and Nerd Font Codicons serv…"
    );
    app.plugins[0].description = "Browse and manage local files".into();
    assert_eq!(
        detail(&mut app, 58, 19, "Browse"),
        "Browse and manage local files"
    );
}

#[test]
fn feedback_renders_each_line_of_a_message() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    app.feedback = "monitor\nRestart desktop to apply plugin changes.".into();
    let (buffer, _) = settings_frame(&mut app, 98, 33);
    let line = |y| {
        let cells: String = (2..96).map(|x| buffer[(x, y)].symbol()).collect();
        cells.trim_end().to_owned()
    };
    assert_eq!(line(30), "monitor");
    assert_eq!(line(31), "Restart desktop to apply plugin changes.");
}

#[test]
fn provider_choices_open_in_place_under_the_provider_control() {
    let dir = tempfile::tempdir().unwrap();
    for (width, height) in [(98, 34), (44, 22)] {
        let mut app = general_app(dir.path());
        let (_, targets) = settings_frame(&mut app, width, height);
        crate::input::handle(
            &mut app,
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &targets,
        );
        let (buffer, targets) = settings_frame(&mut app, width, height);
        let first_option: String = (2..16).map(|x| buffer[(x, 10)].symbol()).collect();
        assert!(
            first_option.contains("None (text)")
                && matches!(targets.at(2, 10), Some(Hit::Choice(0))),
            "expected a visible, clickable Provider choice directly below the value; saw {first_option:?} at width {width}"
        );
    }
}

#[test]
fn clicking_provider_does_not_draw_or_target_editor_choices() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = general_app(dir.path());
    let (_, mut targets) = settings_frame(&mut app, 98, 34);
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        crate::input::handle(
            &mut app,
            Event::Mouse(MouseEvent {
                kind,
                column: 10,
                row: 9,
                modifiers: KeyModifiers::NONE,
            }),
            &targets,
        );
        let (buffer, next_targets) = settings_frame(&mut app, 98, 34);
        let left_editor_edge: String = (2..12).map(|x| buffer[(x, 19)].symbol()).collect();
        assert!(
            !left_editor_edge.contains("Neovim")
                && !matches!(next_targets.at(3, 19), Some(Hit::Choice(_))),
            "{kind:?} on Provider leaked an Editor option: {left_editor_edge:?}"
        );
        targets = next_targets;
    }
}
