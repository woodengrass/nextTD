use std::io;
use tdnext_sdk::open_with::{Action, Request, new_pane, serve_actions};

pub fn serve() -> io::Result<()> {
    serve_actions(
        &[
            (Action::Directory, "OpenCode"),
            (Action::Explain, "Explain with OpenCode"),
            (Action::Edit, "Edit with OpenCode"),
        ],
        launch,
    )
}
fn launch(action: Action, request: Request) -> io::Result<()> {
    let executable = tdnext_manager::find_on_path("opencode").ok_or_else(|| {
        io::Error::other("opencode not found on PATH. Install OpenCode to use this action.")
    })?;
    let executable = std::path::absolute(executable)?;
    let path = request.path();
    if action == Action::Directory {
        if !path.is_dir() {
            return Err(io::Error::other("directory no longer exists"));
        }
        return new_pane(path, &executable, &[]);
    }
    if !path.is_file() {
        return Err(io::Error::other("file no longer exists"));
    }
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::other("file has no parent directory"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("OpenCode needs a UTF-8 filename"))?;
    let quoted = serde_json::to_string(name)?;
    let prompt = if action == Action::Explain {
        format!("Explain the file {quoted}.")
    } else {
        let instruction = request
            .instruction
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| io::Error::other("missing edit instruction"))?;
        format!("Edit the file {quoted}: {instruction}")
    };
    new_pane(directory, &executable, &["--prompt", &prompt])
}
