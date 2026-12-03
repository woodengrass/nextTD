use chrono::{Local, TimeZone};
use std::{
    ffi::OsStr,
    fmt, fs,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};
use unicase::UniCase;
use unicode_general_category::{GeneralCategory as G, get_general_category};
use unicode_width::UnicodeWidthStr;

#[derive(Default, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub directory: bool,
    pub size: String,
    pub modified: String,
}
#[derive(Clone, Debug)]
pub struct Directory {
    // Operations never resolve their target through the breadcrumb spelling.
    physical: PathBuf,
    logical: PathBuf,
}

#[cfg(test)]
thread_local! {
    pub(crate) static FORBID_BREADCRUMB_LOOKUP: std::cell::Cell<bool> = const {
        std::cell::Cell::new(false)
    };
}

impl Directory {
    pub fn open(target: &Path, logical: Option<PathBuf>) -> io::Result<Self> {
        let physical = target.canonicalize()?;
        Ok(Self {
            physical,
            logical: logical.unwrap_or_else(|| target.to_owned()),
        }
        .refreshed())
    }

    #[cfg(test)]
    pub fn for_test(physical: &Path) -> Self {
        Self {
            physical: physical.to_owned(),
            logical: physical.to_owned(),
        }
    }

    pub fn physical(&self) -> &Path {
        &self.physical
    }

    #[cfg(test)]
    pub fn accepted_spelling(&self) -> &Path {
        &self.logical
    }

    pub fn refreshed(mut self) -> Self {
        if self.logical != self.physical {
            let mut shortened = PathBuf::new();
            for part in self.logical.components() {
                if part == Component::ParentDir {
                    shortened.pop();
                } else {
                    shortened.push(part);
                }
            }
            // Shortening `..` can change the meaning after a symlink.
            if shortened
                .canonicalize()
                .is_ok_and(|path| path == self.physical)
            {
                self.logical = shortened;
            } else {
                self.logical.clone_from(&self.physical);
            }
        }
        self
    }

    fn breadcrumb_path(&self) -> &Path {
        if self.logical == self.physical {
            return self.physical();
        }
        #[cfg(test)]
        FORBID_BREADCRUMB_LOOKUP.with(|forbidden| {
            assert!(!forbidden.get(), "breadcrumb lookup on the UI thread");
        });
        // Follow the logical spelling, without following a final link on the
        // physical side. Redraws can happen without refreshing the listing.
        if fs::metadata(&self.logical).is_ok_and(|logical| {
            logical.is_dir()
                && fs::symlink_metadata(&self.physical).is_ok_and(|physical| {
                    physical.is_dir()
                        && (logical.dev(), logical.ino()) == (physical.dev(), physical.ino())
                })
        }) {
            &self.logical
        } else {
            self.physical()
        }
    }

    pub fn child(&self, name: &OsStr) -> io::Result<Self> {
        Self::open(&self.physical.join(name), Some(self.logical.join(name)))
    }

    pub fn neighbour(&self, path: &Path) -> io::Result<Self> {
        let logical = if path == self.physical {
            self.logical.clone()
        } else if let (Some(parent), Some(name)) = (self.logical.parent(), path.file_name()) {
            parent.join(name)
        } else {
            path.to_owned()
        };
        Self::open(path, Some(logical))
    }

    pub fn parent(&self) -> Option<io::Result<Self>> {
        let parent = self.physical.parent()?;
        let logical = self.logical.parent().unwrap_or(parent).to_owned();
        Some(Self::open(parent, Some(logical)))
    }

    pub fn go_prefill(&self) -> String {
        // Keep the accepted spelling in the editable input even if the
        // breadcrumb now falls back to the physical directory.
        single_line(&self.logical)
    }

    pub fn go_to(&self, path: &Path) -> Result<Self, String> {
        let target = self.physical.join(path);
        let logical = self.logical.join(path);
        if !target.is_dir() {
            return Err(format!("Not a directory: {}", single_line(&logical)));
        }
        Self::open(&target, Some(logical)).map_err(|e| e.to_string())
    }
}

#[derive(Debug)]
pub struct Listing {
    directory: Directory,
    entries: Vec<Entry>,
    neighbours: Vec<PathBuf>,
    error: String,
    neighbour_error: String,
}
impl Listing {
    pub fn empty(directory: Directory) -> Self {
        Self {
            directory,
            entries: Vec::new(),
            neighbours: Vec::new(),
            error: String::new(),
            neighbour_error: String::new(),
        }
    }

    pub fn directory(&self) -> &Directory {
        &self.directory
    }

    pub fn breadcrumb(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(|f| f.write_str(&single_line(self.directory.breadcrumb_path())))
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    #[cfg(test)]
    pub fn test_entries(&mut self) -> &mut Vec<Entry> {
        &mut self.entries
    }

    pub fn neighbours(&self) -> &[PathBuf] {
        &self.neighbours
    }

    pub fn error(&self) -> &str {
        &self.error
    }

    pub fn neighbour_error(&self) -> &str {
        &self.neighbour_error
    }
}
#[derive(Debug)]
pub struct Preview {
    pub meta: Vec<String>,
    lines: Vec<String>,
    content_width: usize,
}
impl Preview {
    pub fn new(meta: Vec<String>, lines: Vec<String>) -> Self {
        let content_width = lines.iter().map(|line| line.width()).max().unwrap_or(0);
        Self {
            meta,
            lines,
            content_width,
        }
    }
    pub fn lines(&self) -> &[String] {
        &self.lines
    }
    pub fn content_width(&self) -> usize {
        self.content_width
    }
}

pub fn single_line(s: impl AsRef<std::ffi::OsStr>) -> String {
    escape_text(s.as_ref(), true)
}
pub fn message(text: &str) -> String {
    escape_text(text.as_ref(), false)
}
fn escape_text(s: &std::ffi::OsStr, escape_slash: bool) -> String {
    use std::{fmt::Write as _, os::unix::ffi::OsStrExt as _};
    let mut out = String::new();
    for chunk in s.as_bytes().utf8_chunks() {
        for c in chunk.valid().chars() {
            match get_general_category(c) {
                _ if escape_slash && c == '\\' => out.push_str("\\\\"),
                G::Control
                | G::Format
                | G::Surrogate
                | G::PrivateUse
                | G::Unassigned
                | G::LineSeparator
                | G::ParagraphSeparator
                | G::SpaceSeparator
                    if c != ' ' =>
                {
                    write!(out, "\\u{{{:x}}}", c as u32).unwrap();
                }
                _ => out.push(c),
            }
        }
        for b in chunk.invalid() {
            write!(out, "\\x{b:02x}").unwrap();
        }
    }
    out
}
/// Decode the visible name after an edit, retaining incomplete escapes literally.
pub fn edited_name(mut text: &str) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    let mut bytes = Vec::with_capacity(text.len());
    while !text.is_empty() {
        if let Some(rest) = text.strip_prefix("\\\\") {
            bytes.push(b'\\');
            text = rest;
        } else if let Some(rest) = text.strip_prefix("\\x")
            && let Some(hex) = rest.get(..2)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            bytes.push(b);
            text = &rest[2..];
        } else if let Some(rest) = text.strip_prefix("\\u{")
            && let Some((hex, tail)) = rest.split_once('}')
            && let Ok(code) = u32::from_str_radix(hex, 16)
            && let Some(c) = char::from_u32(code)
        {
            bytes.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
            text = tail;
        } else {
            let c = text.chars().next().unwrap();
            bytes.extend_from_slice(&text.as_bytes()[..c.len_utf8()]);
            text = &text[c.len_utf8()..];
        }
    }
    std::ffi::OsString::from_vec(bytes)
}
fn bytes(size: u64) -> String {
    let digits = size.to_string();
    let mut s = String::new();
    for (i, c) in digits.char_indices() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            s.push(',')
        }
        s.push(c)
    }
    s.push_str(" B");
    s
}
fn size_label(size: u64) -> String {
    let exact = bytes(size);
    if exact.len() <= 9 {
        return exact;
    }
    let mut v = size as f64;
    for unit in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        v /= 1024.;
        if v < 1024. {
            return if v >= 100. {
                format!("{v:.0} {unit}")
            } else {
                format!("{v:.1} {unit}")
            };
        }
    }
    exact
}
fn mtime(m: &fs::Metadata) -> String {
    Local
        .timestamp_opt(m.mtime(), 0)
        .single()
        .map_or_else(|| "–".into(), |d| d.format("%Y-%m-%d %H:%M").to_string())
}
fn visible_entries(
    dir: &Path,
    hidden: bool,
) -> io::Result<impl Iterator<Item = io::Result<fs::DirEntry>>> {
    Ok(fs::read_dir(dir)?.filter_map(move |e| match e {
        Ok(e) if !hidden && e.file_name().as_encoded_bytes().starts_with(b".") => None,
        r => Some(r),
    }))
}
fn sort_name(p: &Path) -> (UniCase<String>, std::ffi::OsString) {
    let name = p.file_name().unwrap_or_default();
    (
        UniCase::new(name.to_string_lossy().into_owned()),
        name.to_owned(),
    )
}
pub fn list(directory: Directory, hidden: bool) -> Listing {
    let mut out = Listing::empty(directory);
    let working_directory = out.directory.physical();
    let scan = || -> io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        for entry in visible_entries(working_directory, hidden)? {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path).ok();
            let directory = meta
                .as_ref()
                .is_some_and(|m| m.is_dir() || m.is_symlink() && path.is_dir());
            let size = meta
                .as_ref()
                .filter(|_| !directory)
                .map_or_else(|| "–".into(), |m| size_label(m.len()));
            let modified = meta.as_ref().map_or_else(|| "–".into(), mtime);
            out.push(Entry {
                path,
                directory,
                size,
                modified,
            })
        }
        out.sort_by_cached_key(|e| (!e.directory, sort_name(&e.path)));
        Ok(out)
    };
    match scan() {
        Ok(entries) => out.entries = entries,
        Err(e) => {
            out.error = format!(
                "Cannot read directory: {}",
                os_error(&e, &out.directory.logical)
            );
            return out;
        }
    }
    if let Some(parent) = working_directory.parent() {
        let siblings = || -> io::Result<Vec<PathBuf>> {
            let mut v = Vec::new();
            for entry in visible_entries(parent, hidden)? {
                let entry = entry?;
                if entry
                    .file_type()
                    .is_ok_and(|kind| !kind.is_dir() && !kind.is_symlink())
                {
                    continue;
                }
                // Check accessibility for directories and follow symlinks.
                let path = entry.path();
                if path.is_dir() {
                    v.push(path)
                }
            }
            Ok(v)
        };
        match siblings() {
            Ok(v) => out.neighbours = v,
            Err(e) => out.neighbour_error = e.to_string(),
        }
    }
    if !out.neighbours.iter().any(|p| p == working_directory) {
        out.neighbours.push(working_directory.to_owned())
    }
    out.neighbours.sort_by_cached_key(|p| sort_name(p));
    out
}
fn os_error(e: &io::Error, path: &Path) -> String {
    let Some(n) = e.raw_os_error() else {
        return e.to_string();
    };
    let text = e.to_string();
    format!(
        "[Errno {n}] {}: '{}'",
        text.split(" (os error").next().unwrap_or(&text),
        single_line(path)
    )
}

#[cfg(test)]
thread_local! {
    static BEFORE_PREVIEW_OPEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

pub fn preview(path: &Path) -> Preview {
    let name = single_line(path.file_name().unwrap_or_default());
    let make = |kind: &str,
                size: Option<u64>,
                meta: Option<&fs::Metadata>,
                short: bool,
                lines: Vec<String>| {
        Preview::new(
            vec![
                name.clone(),
                format!(
                    "{kind}  ·  {}{}",
                    size.map_or_else(|| "–".into(), bytes),
                    if short { "  ·  truncated" } else { "" }
                ),
                format!("Modified {}", meta.map_or_else(|| "–".into(), mtime)),
            ],
            lines,
        )
    };
    let read = || -> io::Result<Preview> {
        let m = fs::symlink_metadata(path)?;
        if m.is_symlink() {
            return Ok(make(
                "Link",
                Some(m.len()),
                Some(&m),
                false,
                vec![format!("Link to {}", single_line(fs::read_link(path)?))],
            ));
        }
        if m.is_dir() {
            return Ok(make(
                "Folder",
                None,
                Some(&m),
                false,
                vec!["Press Enter to open this folder.".into()],
            ));
        }
        if !m.is_file() {
            return Ok(make(
                "Special file",
                None,
                Some(&m),
                false,
                vec!["Preview unavailable.".into()],
            ));
        }
        #[cfg(test)]
        BEFORE_PREVIEW_OPEN.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let live = file.metadata()?;
        if !live.is_file() || (m.dev(), m.ino()) != (live.dev(), live.ino()) {
            return Ok(make(
                "Unavailable",
                None,
                None,
                false,
                vec!["File changed while opening; refresh to try again.".into()],
            ));
        }
        const LIMIT: usize = 64 * 1024;
        let mut data = Vec::new();
        file.take((LIMIT + 1) as u64).read_to_end(&mut data)?;
        let mut short = data.len() > LIMIT;
        data.truncate(LIMIT);
        let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
        let binary = || {
            make(
                "Binary file",
                Some(live.len()),
                Some(&live),
                false,
                vec!["Text preview unavailable.".into()],
            )
        };
        let text = match std::str::from_utf8(data) {
            Ok(s) => s,
            Err(e) if short && e.error_len().is_none() => {
                std::str::from_utf8(&data[..e.valid_up_to()]).map_err(io::Error::other)?
            }
            Err(_) => return Ok(binary()),
        };
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Ok(binary());
        }
        let normalized = text.replace("\r\n", "\n");
        let mut lines = Vec::new();
        for (i, line) in normalized
            .split_terminator(['\n', '\r', '\u{2028}', '\u{2029}'])
            .enumerate()
        {
            if i == 300 {
                short = true;
                break;
            }
            let mut buf = Vec::new();
            for c in line.chars() {
                if c == '\t' {
                    buf.resize(buf.len() + (4 - buf.len() % 4), ' ')
                } else {
                    buf.push(c)
                }
                if buf.len() > 512 {
                    buf.truncate(511);
                    buf.push('…');
                    short = true;
                    break;
                }
            }
            lines.push(format!(
                "{:>3} │ {}",
                i + 1,
                buf.into_iter().collect::<String>()
            ))
        }
        if lines.is_empty() {
            lines.push("Empty file.".into())
        }
        if short {
            lines.push("… Preview truncated (64 KiB / 300 lines / 512 characters per line).".into())
        }
        Ok(make(
            "Text file",
            Some(live.len()),
            Some(&live),
            short,
            lines,
        ))
    };
    read().unwrap_or_else(|e| {
        make(
            "Unavailable",
            None,
            None,
            false,
            vec![format!("Cannot preview: {}", os_error(&e, path))],
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{Directory, list, preview};
    use std::{fs, os::unix::fs::symlink, path::Path};

    #[test]
    fn listing_sorts_directories_before_files_and_filters_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("z-folder")).unwrap();
        fs::write(tmp.path().join("a-file"), "a").unwrap();
        fs::write(tmp.path().join(".hidden"), "h").unwrap();
        let names = |hidden| {
            list(Directory::for_test(tmp.path()), hidden)
                .entries
                .into_iter()
                .map(|entry| {
                    entry
                        .path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(names(false), ["z-folder", "a-file"]);
        assert_eq!(names(true), ["z-folder", ".hidden", "a-file"]);
    }

    #[test]
    fn root_listing_has_only_root_as_neighbour() {
        let result = list(Directory::for_test(Path::new("/")), false);
        assert!(result.error.is_empty());
        assert_eq!(result.neighbours, [Path::new("/")]);
    }

    #[test]
    fn listing_formats_real_file_sizes_without_losing_units() {
        let tmp = tempfile::tempdir().unwrap();
        for (name, size) in [("a", 999_999), ("b", 1_000_000), ("c", 1_234_567)] {
            fs::File::create(tmp.path().join(name))
                .unwrap()
                .set_len(size)
                .unwrap();
        }
        let entries = list(Directory::for_test(tmp.path()), false).entries;
        let sizes: Vec<_> = entries.iter().map(|entry| entry.size.as_str()).collect();
        assert_eq!(sizes, ["999,999 B", "977 KiB", "1.2 MiB"]);
    }

    #[test]
    fn preview_shows_utf8_lines_and_byte_size() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("notes.txt");
        fs::write(&path, "first\n第二行\nlast\n").unwrap();
        let result = preview(&path);
        assert_eq!(result.lines, ["  1 │ first", "  2 │ 第二行", "  3 │ last"]);
        assert!(result.meta[1].contains("21 B"));
        assert!(!result.meta[1].contains("truncated"));
    }

    #[test]
    fn preview_rejects_binary_and_terminal_controls() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("binary");
        for bytes in [
            &b"text\0binary"[..],
            &b"\xff\xfe"[..],
            &b"hello\x1b[31m"[..],
        ] {
            fs::write(&path, bytes).unwrap();
            let result = preview(&path);
            assert!(result.meta[1].starts_with("Binary file"));
            assert!(!result.lines.iter().any(|line| line.contains('\x1b')));
        }
    }

    #[test]
    fn preview_limits_lines_and_long_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("long");
        fs::write(&path, "x".repeat(513)).unwrap();
        let long = preview(&path);
        assert!(long.meta[1].contains("truncated"));
        assert_eq!(
            long.lines[0].split_once("│ ").unwrap().1.chars().count(),
            512
        );
        assert!(long.lines[0].ends_with('…'));
        fs::write(&path, "line\n".repeat(301)).unwrap();
        let many = preview(&path);
        assert!(many.meta[1].contains("truncated"));
        assert_eq!(many.lines.len(), 301);
        assert!(many.lines[299].starts_with("300 │ "));
    }

    #[test]
    fn preview_truncates_bytes_at_utf8_boundary() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("large");
        let mut bytes = format!("{}\n", "a".repeat(511)).repeat(127).into_bytes();
        bytes.extend_from_slice(&[b'a'; 511]);
        bytes.extend_from_slice("界more".as_bytes());
        fs::write(&path, bytes).unwrap();
        let result = preview(&path);
        assert!(result.meta[1].starts_with("Text file"));
        assert!(result.meta[1].contains("truncated"));
        assert_eq!(result.lines[127], format!("128 │ {}", "a".repeat(511)));
    }

    #[test]
    fn preview_symlink_and_missing_path_do_not_expose_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("secret");
        fs::write(&target, "not shown").unwrap();
        let link = tmp.path().join("link");
        symlink(&target, &link).unwrap();
        let result = preview(&link);
        assert!(result.meta[1].starts_with("Link"));
        assert!(result.lines[0].contains(target.to_str().unwrap()));
        assert!(!result.lines.iter().any(|line| line.contains("not shown")));
        let missing = preview(&tmp.path().join("missing"));
        assert!(missing.meta[1].starts_with("Unavailable"));
        assert!(missing.lines[0].starts_with("Cannot preview:"));
    }

    #[test]
    fn preview_fifo_returns_without_blocking() {
        let tmp = tempfile::tempdir().unwrap();
        let fifo = tmp.path().join("pipe");
        crate::actions_tests::make_fifo(&fifo).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(preview(&fifo)).unwrap());
        let result = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert!(result.meta[1].starts_with("Special file"));
    }

    #[test]
    fn preview_rejects_file_swapped_to_fifo_before_open() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("changing");
        fs::write(&path, "ordinary").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let swapped = path.clone();
            super::BEFORE_PREVIEW_OPEN.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    fs::remove_file(&swapped).unwrap();
                    crate::actions_tests::make_fifo(&swapped).unwrap();
                }));
            });
            tx.send(preview(&path)).unwrap();
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert!(result.meta[1].starts_with("Unavailable"));
        assert!(!result.lines.iter().any(|line| line.contains("ordinary")));
    }
}
