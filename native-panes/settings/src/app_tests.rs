use super::{App, Focus, Section};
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
        row: 0,
        list_top: 0,
        general_top: 0,
        general_size: (0, 0),
        feedback: String::new(),
        feedback_top: 0,
        dialog: None,
        busy: false,
        protected: BTreeSet::new(),
        protection_valid: true,
        tx,
        rx,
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
