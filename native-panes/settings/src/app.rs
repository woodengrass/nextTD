use crate::preferences::{self, Appearance, Editor, IconMode};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};
use tdnext_manager::{Action, Manager};

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;

#[derive(Clone)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub description: String,
    pub role: String,
    pub installed: bool,
    pub enabled: bool,
    pub missing: bool,
    pub diagnostic: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Section {
    General,
    Plugins,
}

impl Section {
    fn reminder(self) -> &'static str {
        match self {
            Self::General => "Icons: restart. Editor: next file open.",
            Self::Plugins => "Changes apply after restarting the desktop.",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Provider,
    Style,
    Feedback,
    Editor,
    Back,
    General,
    Plugins,
    List,
    Add,
    Enable,
    Disable,
    Remove,
}
pub enum Dialog {
    Choice {
        focus: Focus,
        index: usize,
    },
    Confirm {
        text: String,
        action: Action,
        id: String,
        affected: BTreeSet<String>,
        yes: bool,
    },
    Consent {
        text: String,
        reply: Sender<bool>,
        yes: bool,
    },
}
pub enum Message {
    Back,
    Consent(String, Sender<bool>),
    Changed(Action, String, BTreeSet<String>),
    Done(Result<String, String>),
}

pub struct App {
    pub root: PathBuf,
    pub appearance: Option<Appearance>,
    pub editor: Option<Editor>,
    pub plugins: Vec<Plugin>,
    pub section: Section,
    pub focus: Focus,
    pub row: Option<usize>,
    pub list_top: usize,
    pub general_top: usize,
    pub general_size: (u16, u16),
    pub general_follow_focus: bool,
    pub feedback: String,
    pub feedback_top: u16,
    catalog_error: Option<String>,
    pub dialog: Option<Dialog>,
    pub busy: bool,
    pub protected: BTreeSet<String>,
    pub protection_valid: bool,
    pub tx: Sender<Message>,
    pub rx: Receiver<Message>,
}

impl App {
    pub fn new() -> anyhow::Result<Self> {
        let manager = Manager::load()?;
        let (tx, rx) = mpsc::channel();
        let mut protected: BTreeSet<String> = ["TDNEXT_PLUGIN_ID", "TDNEXT_HOST_ID"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .collect();
        let mut error = None;
        if let Ok(value) = std::env::var("TDNEXT_PROTECTED_PLUGINS") {
            match serde_json::from_str::<Vec<String>>(&value) {
                Ok(ids) => protected.extend(ids),
                Err(err) => error = Some(format!("Invalid TDNEXT_PROTECTED_PLUGINS: {err}")),
            }
        }
        let protection_valid = error.is_none();
        let mut app = Self {
            root: manager.root.clone(),
            appearance: None,
            editor: None,
            plugins: Vec::new(),
            section: Section::General,
            focus: Focus::Provider,
            row: None,
            list_top: 0,
            general_top: 0,
            general_size: (0, 0),
            general_follow_focus: true,
            feedback: error.unwrap_or_else(|| Section::General.reminder().into()),
            feedback_top: 0,
            catalog_error: None,
            dialog: None,
            busy: false,
            protected,
            protection_valid,
            tx,
            rx,
        };
        app.refresh_preferences();
        app.refresh_plugins(Ok(manager));
        Ok(app)
    }

    pub fn refresh(&mut self) {
        self.refresh_preferences();
        self.refresh_plugins(Manager::load());
    }

    pub fn refresh_preferences(&mut self) {
        match preferences::appearance(&self.root) {
            Ok(value) => self.appearance = Some(value),
            Err(e) => {
                self.appearance = None;
                self.feedback = format!("{e:#}. Repair the file to change appearance.");
            }
        }
        match preferences::editor(&self.root) {
            Ok(value) => self.editor = Some(value.editor),
            Err(e) => {
                self.editor = None;
                self.feedback = format!("{e:#}. Repair the file to change editor.");
            }
        }
    }

    pub fn switch_section(&mut self, section: Section) {
        self.section = section;
        self.feedback_top = 0;
        self.feedback = section.reminder().into();
        match section {
            Section::General => {
                self.focus = Focus::Provider;
                self.general_follow_focus = true;
            }
            Section::Plugins => {
                self.focus = Focus::List;
            }
        }
        self.refresh_preferences();
        if let Some(error) = &self.catalog_error {
            self.feedback.clone_from(error);
        }
    }

    fn refresh_plugins(&mut self, manager: anyhow::Result<Manager>) {
        self.catalog_error = match manager.and_then(|manager| {
            let state = manager.state()?;
            let (_, blocked) = tdnext_manager::graph::readiness(&manager.manifests, &state.enabled);
            let mut ids: BTreeSet<_> = manager.manifests.keys().cloned().collect();
            ids.extend(state.installed.iter().cloned());
            ids.extend(manager.errors.keys().cloned());
            Ok(ids
                .into_iter()
                .map(|id| {
                    let manifest = manager.manifests.get(&id);
                    Plugin {
                        name: manifest.map_or_else(|| id.clone(), |m| m.name.clone()),
                        description: manifest.map_or_else(
                            || {
                                manager
                                    .errors
                                    .get(&id)
                                    .cloned()
                                    .unwrap_or_else(|| "Manifest missing".into())
                            },
                            |m| {
                                let mut detail = m.description.clone();
                                if let Some(source) =
                                    state.sources.get(&id).filter(|s| s.as_str() != "release")
                                {
                                    detail = format!("{source}: {detail}");
                                } else if state.installed.contains(&id)
                                    && !state.sources.contains_key(&id)
                                {
                                    detail = format!("Legacy package: {detail}");
                                }
                                detail
                            },
                        ),
                        role: manifest.map_or_else(String::new, |m| m.role().to_owned()),
                        installed: state.installed.contains(&id),
                        enabled: state.enabled.contains(&id),
                        missing: manifest.is_none(),
                        diagnostic: if manager
                            .errors
                            .get(&id)
                            .is_some_and(|e| e.starts_with("Duplicate plugin id"))
                        {
                            Some("Conflict".into())
                        } else {
                            blocked.get(&id).cloned()
                        },
                        id,
                    }
                })
                .collect::<Vec<_>>())
        }) {
            Ok(plugins) => {
                self.row = if self.plugins.is_empty() {
                    (!plugins.is_empty()).then_some(0)
                } else {
                    self.selected_plugin().and_then(|selected| {
                        plugins.iter().position(|plugin| plugin.id == selected.id)
                    })
                };
                self.plugins = plugins;
                if self.catalog_error.as_ref() == Some(&self.feedback) {
                    self.feedback = self.section.reminder().into();
                    self.feedback_top = 0;
                }
                None
            }
            Err(e) => {
                let error = format!("Cannot load plugins: {e:#}");
                self.feedback.clone_from(&error);
                Some(error)
            }
        };
    }

    pub fn selected_plugin(&self) -> Option<&Plugin> {
        self.row.and_then(|row| self.plugins.get(row))
    }

    pub fn move_selection(&mut self, step: isize) {
        if let Some(last) = self.plugins.len().checked_sub(1) {
            self.row = Some(
                self.row
                    .map_or(0, |row| row.saturating_add_signed(step).min(last)),
            );
        }
    }

    pub fn choices(&self, focus: Focus) -> Vec<(String, String)> {
        match focus {
            Focus::Provider => {
                let mut options = vec![("None (text)".into(), String::new())];
                let mut providers: Vec<_> = self
                    .plugins
                    .iter()
                    .filter(|p| p.enabled && p.role == "icons.provider")
                    .map(|p| (p.name.clone(), p.id.clone()))
                    .collect();
                providers.sort();
                options.extend(providers);
                if let Some(id) = self
                    .appearance
                    .as_ref()
                    .and_then(|a| a.provider_id.as_ref())
                    && !options.iter().any(|(_, value)| value == id)
                {
                    options.push((format!("{id} (unavailable)"), id.clone()));
                }
                options
            }
            Focus::Style => vec![
                ("Compatibility".into(), "compatibility".into()),
                ("Codicons".into(), "codicons".into()),
            ],
            Focus::Editor => vec![
                ("Environment".into(), "environment".into()),
                ("Neovim (nvim)".into(), "nvim".into()),
                ("Vi (vi)".into(), "vi".into()),
            ],
            _ => Vec::new(),
        }
    }

    pub fn current(&self, focus: Focus) -> String {
        match focus {
            Focus::Provider => self
                .appearance
                .as_ref()
                .and_then(|a| a.provider_id.clone())
                .unwrap_or_default(),
            Focus::Style => match self.appearance.as_ref().map(|a| a.icon_mode) {
                Some(IconMode::Codicons) => "codicons",
                _ => "compatibility",
            }
            .into(),
            Focus::Editor => match self.editor {
                Some(Editor::Nvim) => "nvim",
                Some(Editor::Vi) => "vi",
                _ => "environment",
            }
            .into(),
            _ => String::new(),
        }
    }

    pub fn choose(&mut self, focus: Focus, value: &str) {
        let result = (|| -> anyhow::Result<()> {
            match focus {
                Focus::Provider | Focus::Style => {
                    let store =
                        tdnext_manager::state::StateStore::new(self.root.join("appearance.json"));
                    let lock = store.lock()?;
                    let mut appearance = preferences::read_appearance(lock.path())?;
                    let before = appearance.clone();
                    if focus == Focus::Provider {
                        appearance.provider_id = (!value.is_empty()).then(|| value.to_owned());
                    } else {
                        appearance.icon_mode = if value == "codicons" {
                            IconMode::Codicons
                        } else {
                            IconMode::Compatibility
                        };
                    }
                    if appearance != before {
                        lock.replace(&appearance)?.sync()?;
                        self.feedback = "Appearance saved. Restart desktop to apply.".into();
                    }
                    self.appearance = Some(appearance);
                }
                Focus::Editor => {
                    let store =
                        tdnext_manager::state::StateStore::new(self.root.join("editor.json"));
                    let lock = store.lock()?;
                    let mut editor = preferences::read_editor(lock.path())?;
                    let before = editor.clone();
                    editor.editor = match value {
                        "nvim" => Editor::Nvim,
                        "vi" => Editor::Vi,
                        _ => Editor::Environment,
                    };
                    if editor != before {
                        lock.replace(&editor)?.sync()?;
                        self.feedback = "Editor saved. Applies on the next file open.".into();
                    }
                    self.editor = Some(editor.editor);
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.refresh();
            self.feedback = format!("Cannot save preference: {error:#}");
        }
    }

    pub fn action_available(&self, action: Action) -> bool {
        let Some(plugin) = self.selected_plugin() else {
            return false;
        };
        if self.busy || !self.protection_valid {
            return false;
        }
        match action {
            Action::Add => !plugin.missing && !self.protected.contains(&plugin.id),
            Action::Enable => plugin.installed && !plugin.enabled && !plugin.missing,
            Action::Disable => plugin.enabled && !self.protected.contains(&plugin.id),
            Action::Remove => plugin.installed && !self.protected.contains(&plugin.id),
        }
    }

    pub fn request(&mut self, action: Action) {
        if !self.protection_valid {
            self.feedback =
                "Invalid TDNEXT_PROTECTED_PLUGINS; plugin operations are disabled.".into();
            return;
        }
        if !self.action_available(action) {
            return;
        }
        let Some(id) = self.selected_plugin().map(|plugin| plugin.id.clone()) else {
            return;
        };
        if matches!(action, Action::Disable | Action::Remove) {
            match Manager::load().and_then(|m| m.affected(&id)) {
                Ok(affected) => {
                    if action == Action::Remove {
                        self.show_preview(action, id, affected);
                    } else {
                        self.start(action, id, Some(affected));
                    }
                    return;
                }
                Err(error) => {
                    self.feedback = format!("Cannot preview change: {error:#}");
                    return;
                }
            }
        }
        self.start(action, id, None);
    }

    fn show_preview(&mut self, action: Action, id: String, affected: BTreeSet<String>) {
        self.dialog = Some(Dialog::Confirm {
            text: format!("Remove {id} and delete its installed files?"),
            action,
            id,
            affected,
            yes: false,
        });
        self.feedback_top = 0;
    }

    pub fn start(&mut self, action: Action, id: String, preview: Option<BTreeSet<String>>) {
        self.busy = true;
        self.feedback_top = 0;
        self.feedback = format!("Working on {id}... (operations cannot run concurrently)");
        let tx = self.tx.clone();
        let protected = self.protected.clone();
        thread::spawn(move || {
            let result = Manager::load().and_then(|manager| {
                manager.apply_previewed(action, &id, &protected, preview.as_ref(), |prompt| {
                    let (reply, response) = mpsc::channel();
                    if tx.send(Message::Consent(prompt.to_owned(), reply)).is_err() {
                        return false;
                    }
                    response.recv().unwrap_or(false)
                })
            });
            let message = match result {
                Err(error) => match error.downcast::<tdnext_manager::ChangedPreview>() {
                    Ok(changed) => Message::Changed(action, id, changed.0),
                    Err(error) => Message::Done(Err(format!("{error:#}"))),
                },
                Ok(affected) => {
                    let names = if affected.is_empty() {
                        "none".into()
                    } else {
                        affected.join(", ")
                    };
                    Message::Done(Ok(format!(
                        "{action:?}: {id}; affected: {names}. Restart desktop to apply."
                    )))
                }
            };
            if let Err(error) = tx.send(message) {
                eprintln!("Cannot deliver operation result: {error}");
            }
        });
    }

    pub fn poll(&mut self, back: &mut Option<crate::back::Back>) -> bool {
        let mut redraw = false;
        if let Some(command) = back {
            match command.finished() {
                Ok(false) => {}
                Ok(true) => *back = None,
                Err(error) => {
                    self.feedback = format!("Cannot return to origin: {error}");
                    *back = None;
                    redraw = true;
                }
            }
        }
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Back => {
                    if back.is_none() {
                        match crate::back::Back::start() {
                            Ok(command) => *back = Some(command),
                            Err(error) => {
                                self.feedback = format!("Cannot return to origin: {error}");
                                redraw = true;
                            }
                        }
                    }
                }
                Message::Consent(text, reply) => {
                    self.feedback_top = 0;
                    self.dialog = Some(Dialog::Consent {
                        text,
                        reply,
                        yes: false,
                    });
                    redraw = true;
                }
                Message::Changed(action, id, affected) => {
                    self.busy = false;
                    self.feedback = "Affected plugins changed. Review the new list.".into();
                    self.show_preview(action, id, affected);
                    redraw = true;
                }
                Message::Done(result) => {
                    self.busy = false;
                    self.refresh();
                    self.feedback_top = 0;
                    self.feedback = match result {
                        Ok(text) => text,
                        Err(error) => format!("Operation failed: {error}"),
                    };
                    redraw = true;
                }
            }
        }
        redraw
    }

    pub fn back(&mut self) {
        if let Err(error) = self.tx.send(Message::Back) {
            self.feedback = format!("Cannot return to origin: {error}");
        }
    }
}
