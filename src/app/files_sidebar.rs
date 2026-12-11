//! The optional right-side Files sidebar: shows files and folders in the active terminal's
//! current working directory via Rex's read-only `list_dir` protocol, works on both local
//! and remote hosts, follows the active pane's cwd automatically, and provides native OS
//! file actions (open, reveal in file manager, create folder/file, rename, delete) on local
//! hosts plus terminal/clipboard actions everywhere.
use super::{
    directory::{quote, refused},
    panel::{Entry, Form, Intent, PanelKind},
    panes::divider_handle,
    theme::*,
    widgets::{chrome_button, glyph},
    workspace::Workspace,
};
use rex_rune::{
    connection::{
        HostCommand,
        directory::{Failure, Request},
    },
    ports::HostLocality,
};
use rexrs::api::terminal::{ListDir, ListDirResponse};
use rune::{Cursor, Cx, Edge, El, ScrollSpec, SpringPair, Transition, Tx, col, el, row, text};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const FILE_ROW: f32 = 28.;
const NOTE_ROW: f32 = 28.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub directory: bool,
    pub symlink: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileMenuTarget {
    File { path: String, name: String },
    Folder { path: String, name: String },
    CurrentDir { path: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileAction {
    OpenSystem(String),
    PreviewMarkdown(String),
    RevealInFileManager(String),
    OpenInSidebar(String),
    GoToDirectory(String),
    InsertPath(String),
    CopyPath(String),
    NewFolder(String),
    NewFile(String),
    Rename {
        path: String,
        name: String,
        directory: bool,
    },
    Delete {
        path: String,
        name: String,
        directory: bool,
    },
    Refresh,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SyncKey {
    host: usize,
    epoch: u64,
    session: String,
    block: String,
    cwd: Option<String>,
}

#[derive(Clone, Debug)]
pub struct FilesState {
    open: Arc<()>,
    synced: Option<SyncKey>,
    /// When `Some`, the user navigated to a specific folder in the sidebar rather than
    /// following the pane's cwd directly. Reset whenever the active pane or its cwd changes.
    browse_path: Option<String>,
    pending: Option<(u64, usize, u64)>,
    pub loading: bool,
    pub show_hidden: bool,
    pub path: Option<String>,
    pub home: String,
    pub entries: Vec<FileEntry>,
    pub truncated: bool,
    pub error: Option<String>,
    #[cfg(test)]
    pub desktop_actions: Vec<(String, PathBuf)>,
}

impl Default for FilesState {
    fn default() -> Self {
        Self {
            open: Arc::new(()),
            synced: None,
            browse_path: None,
            pending: None,
            loading: false,
            show_hidden: false,
            path: None,
            home: String::new(),
            entries: Vec::new(),
            truncated: false,
            error: None,
            #[cfg(test)]
            desktop_actions: Vec::new(),
        }
    }
}

impl FilesState {
    pub fn reset(&mut self) {
        self.open = Arc::new(());
        self.synced = None;
        self.browse_path = None;
        self.pending = None;
        self.loading = false;
        self.path = None;
        self.home.clear();
        self.entries.clear();
        self.truncated = false;
        self.error = None;
    }

    pub fn visible_entries(&self) -> Vec<&FileEntry> {
        self.entries
            .iter()
            .filter(|e| self.show_hidden || !e.name.starts_with('.'))
            .collect()
    }
}

pub fn display_path(path: &str, home: &str) -> String {
    if !home.is_empty() && path == home {
        "~".into()
    } else if !home.is_empty()
        && let Some(rest) = path.strip_prefix(&format!("{}/", home.trim_end_matches('/')))
    {
        format!("~/{rest}")
    } else {
        path.to_owned()
    }
}

pub fn parent_dir(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rfind('/') {
        Some(0) => Some("/".to_owned()),
        Some(pos) => Some(trimmed[..pos].to_owned()),
        None => None,
    }
}

fn join(directory: &str, name: &str) -> String {
    if name.is_empty() {
        directory.to_owned()
    } else {
        format!("{}/{name}", directory.trim_end_matches('/'))
    }
}

fn is_markdown(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

pub fn validate_entry_name(raw: &str) -> Result<&str, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if matches!(name, "." | "..") {
        return Err("Name cannot be '.' or '..'.".into());
    }
    if name.contains('/') || name.contains('\\') {
        return Err("Name cannot contain path separators.".into());
    }
    if name.chars().any(refused) {
        return Err("Name contains invalid control characters.".into());
    }
    Ok(name)
}

pub fn sort_entries(reply: &ListDirResponse) -> Vec<FileEntry> {
    let mut entries: Vec<FileEntry> = reply
        .entries
        .iter()
        .filter(|e| {
            !e.name.is_empty()
                && !matches!(e.name.as_str(), "." | "..")
                && !e.name.contains('/')
                && !e.name.chars().any(refused)
        })
        .map(|e| FileEntry {
            name: e.name.clone(),
            path: join(&reply.path, &e.name),
            directory: e.file != Some(true),
            symlink: e.symlink == Some(true),
        })
        .collect();
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    entries
}

impl Workspace {
    pub fn files_host_is_local(&self) -> bool {
        let host = self
            .files
            .synced
            .as_ref()
            .map_or(self.active, |key| key.host);
        self.settings
            .hosts
            .get(host)
            .is_some_and(|h| HostLocality::from_endpoint(&h.endpoint) == HostLocality::Local)
    }

    pub fn toggle_files_sidebar(&mut self) {
        self.clear_focus_history_walk();
        self.cancel_rearrange();
        self.files_sidebar.toggle();
        if self.files_sidebar.is_open() {
            self.files.synced = None;
            self.sync_files_sidebar();
        } else {
            self.files.reset();
        }
        self.save();
    }

    /// Synchronize the Files sidebar with the active pane's current working directory.
    /// Returns true if the sidebar's visible state changed.
    pub fn sync_files_sidebar(&mut self) -> bool {
        if !self.files_sidebar.is_open() {
            return false;
        }
        let host = self.active;
        let Some(host_state) = self.hosts.get(host) else {
            let changed = self.files.error.as_deref() != Some("No host selected.");
            self.files.reset();
            self.files.error = Some("No host selected.".into());
            return changed;
        };
        let model = &host_state.model;
        if !model.connected {
            let msg = "Host is disconnected.";
            let changed = self.files.error.as_deref() != Some(msg) || self.files.loading;
            if changed {
                self.files.pending = None;
                self.files.loading = false;
                self.files.synced = None;
                self.files.error = Some(msg.into());
            }
            return changed;
        }
        let Some(session) = model.selected.clone() else {
            let msg = "No active session.";
            let changed = self.files.error.as_deref() != Some(msg) || self.files.loading;
            if changed {
                self.files.reset();
                self.files.error = Some(msg.into());
            }
            return changed;
        };
        let Some(block) = self.focused_block() else {
            let msg = "No active terminal.";
            let changed = self.files.error.as_deref() != Some(msg) || self.files.loading;
            if changed {
                self.files.reset();
                self.files.error = Some(msg.into());
            }
            return changed;
        };
        let cwd = model.places.get(&block).and_then(|p| p.cwd.clone());
        let key = SyncKey {
            host,
            epoch: model.connection_epoch,
            session,
            block,
            cwd,
        };
        if self.files.synced.as_ref() == Some(&key) {
            return false;
        }
        self.files.synced = Some(key);
        self.files.browse_path = None;
        self.request_files_listing();
        true
    }

    pub fn refresh_files_sidebar(&mut self) {
        if !self.files_sidebar.is_open() {
            return;
        }
        if self.files.synced.is_none() {
            self.sync_files_sidebar();
        } else {
            self.request_files_listing();
        }
    }

    pub fn files_navigate(&mut self, path: String) {
        if !self.files_sidebar.is_open() {
            return;
        }
        self.files.browse_path = Some(path);
        self.request_files_listing();
    }

    pub fn files_go_up(&mut self) {
        let Some(current) = self.files.path.as_deref() else {
            return;
        };
        if let Some(parent) = parent_dir(current) {
            self.files_navigate(parent);
        }
    }

    pub fn files_reset_to_cwd(&mut self) {
        if self.files.browse_path.take().is_some() {
            self.request_files_listing();
        }
    }

    pub fn files_toggle_hidden(&mut self) {
        self.files.show_hidden = !self.files.show_hidden;
    }

    pub fn files_insert_path(&mut self, path: &str) {
        let Some(block) = self.focused_block() else {
            return;
        };
        let Some(target) = self.target(&block) else {
            return;
        };
        match quote(path) {
            Ok(quoted) => {
                self.paste_text(&target, quoted);
            }
            Err(error) => {
                self.inform(error);
            }
        }
    }

    pub fn files_go_to_directory(&mut self, path: &str) {
        let Some(block) = self.focused_block() else {
            return;
        };
        let Some(target) = self.target(&block) else {
            return;
        };
        match quote(path) {
            Ok(quoted) => {
                self.paste_text(&target, format!("cd {quoted}"));
            }
            Err(error) => {
                self.inform(error);
            }
        }
    }

    /// Open a context menu for a file, folder, or the current directory in the Files sidebar.
    pub fn file_menu(&mut self, target: FileMenuTarget, anchor: Option<(f32, f32)>) {
        let title = match &target {
            FileMenuTarget::File { name, .. } | FileMenuTarget::Folder { name, .. } => name.clone(),
            FileMenuTarget::CurrentDir { path } => display_path(path, &self.files.home),
        };
        let scale = self.ui_scale();
        self.open_panel(PanelKind::FileMenu(target), &title, &[]);
        if let Some(panel) = self.panel.as_mut() {
            panel.target = None;
            panel.anchor = anchor.map(|(x, y)| (x / scale, y / scale));
        }
    }

    pub fn file_menu_entries(&self, target: &FileMenuTarget) -> Vec<Entry> {
        let local = self.files_host_is_local();
        let mut entries = Vec::new();
        match target {
            FileMenuTarget::File { path, name } => {
                if local {
                    entries.push(Entry::new(
                        "Open",
                        "Default app",
                        "",
                        Intent::FileAction(FileAction::OpenSystem(path.clone())),
                    ));
                    if is_markdown(name) {
                        entries.push(Entry::new(
                            "Preview Markdown",
                            "Built-in viewer",
                            "",
                            Intent::FileAction(FileAction::PreviewMarkdown(path.clone())),
                        ));
                    }
                    entries.push(Entry::new(
                        "Show in file manager",
                        "",
                        "",
                        Intent::FileAction(FileAction::RevealInFileManager(path.clone())),
                    ));
                }
                entries.push(
                    Entry::new(
                        "Insert path in terminal",
                        "",
                        "",
                        Intent::FileAction(FileAction::InsertPath(path.clone())),
                    )
                    .in_section(1),
                );
                entries.push(
                    Entry::new(
                        "Copy path",
                        "",
                        "",
                        Intent::FileAction(FileAction::CopyPath(path.clone())),
                    )
                    .in_section(1),
                );
                if local {
                    entries.push(
                        Entry::new(
                            "Rename…",
                            "",
                            "",
                            Intent::FileAction(FileAction::Rename {
                                path: path.clone(),
                                name: name.clone(),
                                directory: false,
                            }),
                        )
                        .in_section(2),
                    );
                    entries.push(
                        Entry::new(
                            "Delete…",
                            "",
                            "",
                            Intent::FileAction(FileAction::Delete {
                                path: path.clone(),
                                name: name.clone(),
                                directory: false,
                            }),
                        )
                        .in_section(2)
                        .destructive(),
                    );
                }
            }
            FileMenuTarget::Folder { path, name } => {
                entries.push(Entry::new(
                    "Open in sidebar",
                    "",
                    "",
                    Intent::FileAction(FileAction::OpenInSidebar(path.clone())),
                ));
                if local {
                    entries.push(Entry::new(
                        "Open in file manager",
                        "",
                        "",
                        Intent::FileAction(FileAction::OpenSystem(path.clone())),
                    ));
                }
                entries.push(Entry::new(
                    "Go to directory in terminal",
                    "cd",
                    "",
                    Intent::FileAction(FileAction::GoToDirectory(path.clone())),
                ));
                if local {
                    entries.push(
                        Entry::new(
                            "New folder inside…",
                            "",
                            "",
                            Intent::FileAction(FileAction::NewFolder(path.clone())),
                        )
                        .in_section(1),
                    );
                    entries.push(
                        Entry::new(
                            "New file inside…",
                            "",
                            "",
                            Intent::FileAction(FileAction::NewFile(path.clone())),
                        )
                        .in_section(1),
                    );
                }
                entries.push(
                    Entry::new(
                        "Insert path in terminal",
                        "",
                        "",
                        Intent::FileAction(FileAction::InsertPath(path.clone())),
                    )
                    .in_section(2),
                );
                entries.push(
                    Entry::new(
                        "Copy path",
                        "",
                        "",
                        Intent::FileAction(FileAction::CopyPath(path.clone())),
                    )
                    .in_section(2),
                );
                if local {
                    entries.push(
                        Entry::new(
                            "Rename…",
                            "",
                            "",
                            Intent::FileAction(FileAction::Rename {
                                path: path.clone(),
                                name: name.clone(),
                                directory: true,
                            }),
                        )
                        .in_section(3),
                    );
                    entries.push(
                        Entry::new(
                            "Delete…",
                            "",
                            "",
                            Intent::FileAction(FileAction::Delete {
                                path: path.clone(),
                                name: name.clone(),
                                directory: true,
                            }),
                        )
                        .in_section(3)
                        .destructive(),
                    );
                }
            }
            FileMenuTarget::CurrentDir { path } => {
                if local {
                    entries.push(Entry::new(
                        "New folder…",
                        "",
                        "",
                        Intent::FileAction(FileAction::NewFolder(path.clone())),
                    ));
                    entries.push(Entry::new(
                        "New file…",
                        "",
                        "",
                        Intent::FileAction(FileAction::NewFile(path.clone())),
                    ));
                    entries.push(
                        Entry::new(
                            "Open in file manager",
                            "",
                            "",
                            Intent::FileAction(FileAction::OpenSystem(path.clone())),
                        )
                        .in_section(1),
                    );
                }
                entries.push(
                    Entry::new(
                        "Go to directory in terminal",
                        "cd",
                        "",
                        Intent::FileAction(FileAction::GoToDirectory(path.clone())),
                    )
                    .in_section(1),
                );
                entries.push(
                    Entry::new(
                        "Copy folder path",
                        "",
                        "",
                        Intent::FileAction(FileAction::CopyPath(path.clone())),
                    )
                    .in_section(1),
                );
                entries.push(
                    Entry::new("Refresh", "", "", Intent::FileAction(FileAction::Refresh))
                        .in_section(2),
                );
            }
        }
        entries
    }

    pub fn open_new_folder_form(&mut self, dir: String) {
        self.open_panel(
            PanelKind::Form(Form::NewFolder(dir)),
            "New folder",
            &[("Folder name", "my-folder", "")],
        );
    }

    pub fn open_new_file_form(&mut self, dir: String) {
        self.open_panel(
            PanelKind::Form(Form::NewFile(dir)),
            "New file",
            &[("File name", "notes.txt", "")],
        );
    }

    pub fn perform_file_action(&mut self, action: FileAction, tx: &mut Tx) {
        match action {
            FileAction::OpenSystem(path) => self.open_path_on_desktop(PathBuf::from(path)),
            FileAction::PreviewMarkdown(path) => {
                if let Err(error) = self.open_markdown(&path) {
                    self.notify(error);
                }
            }
            FileAction::RevealInFileManager(path) => {
                self.reveal_path_on_desktop(PathBuf::from(path))
            }
            FileAction::OpenInSidebar(path) => self.files_navigate(path),
            FileAction::GoToDirectory(path) => self.files_go_to_directory(&path),
            FileAction::InsertPath(path) => self.files_insert_path(&path),
            FileAction::CopyPath(path) => {
                tx.copy(path);
                self.inform("Copied path.");
            }
            FileAction::NewFolder(dir) => self.open_new_folder_form(dir),
            FileAction::NewFile(dir) => self.open_new_file_form(dir),
            FileAction::Rename {
                path,
                name,
                directory,
            } => {
                let title = if directory {
                    "Rename folder"
                } else {
                    "Rename file"
                };
                self.open_panel(
                    PanelKind::Form(Form::RenameFile(path)),
                    title,
                    &[("Name", &name, &name)],
                );
            }
            FileAction::Delete {
                path,
                name,
                directory,
            } => {
                let title = if directory {
                    format!("Delete folder “{name}”?")
                } else {
                    format!("Delete “{name}”?")
                };
                self.open_panel(
                    PanelKind::DeleteFile {
                        path,
                        name,
                        directory,
                    },
                    &title,
                    &[],
                );
            }
            FileAction::Refresh => self.refresh_files_sidebar(),
        }
    }

    pub fn create_local_folder(&mut self, dir: &str, raw_name: &str) -> Result<(), String> {
        let name = validate_entry_name(raw_name)?;
        let target = Path::new(dir).join(name);
        if target.exists() {
            return Err("Already exists.".into());
        }
        std::fs::create_dir(&target).map_err(|e| format!("Couldn't create folder: {e}"))?;
        self.refresh_files_sidebar();
        self.inform(format!("Created folder {name}."));
        Ok(())
    }

    pub fn create_local_file(&mut self, dir: &str, raw_name: &str) -> Result<(), String> {
        let name = validate_entry_name(raw_name)?;
        let target = Path::new(dir).join(name);
        if target.exists() {
            return Err("Already exists.".into());
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|e| format!("Couldn't create file: {e}"))?;
        self.refresh_files_sidebar();
        self.inform(format!("Created {name}."));
        Ok(())
    }

    pub fn rename_local_entry(&mut self, old_path: &str, raw_name: &str) -> Result<(), String> {
        let name = validate_entry_name(raw_name)?;
        let old = Path::new(old_path);
        let parent = old
            .parent()
            .ok_or_else(|| "Cannot determine parent folder.".to_owned())?;
        let new = parent.join(name);
        if new == old {
            return Ok(());
        }
        if new.exists() {
            return Err("Already exists.".into());
        }
        std::fs::rename(old, &new).map_err(|e| format!("Couldn't rename: {e}"))?;
        self.refresh_files_sidebar();
        self.inform(format!("Renamed to {name}."));
        Ok(())
    }

    pub fn delete_local_entry(&mut self, path: &str, name: &str, directory: bool) {
        let target = Path::new(path);
        #[cfg(all(unix, not(target_os = "macos"), not(test)))]
        let trashed = std::process::Command::new("gio")
            .arg("trash")
            .arg(target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        #[cfg(any(not(unix), target_os = "macos", test))]
        let trashed = false;

        if trashed {
            self.refresh_files_sidebar();
            self.inform(format!("Moved {name} to Trash."));
            return;
        }
        let result = if directory {
            std::fs::remove_dir_all(target)
        } else {
            std::fs::remove_file(target)
        };
        match result {
            Ok(()) => {
                self.refresh_files_sidebar();
                self.inform(format!("Deleted {name}."));
            }
            Err(error) => self.notify(format!("Couldn't delete {name}: {error}")),
        }
    }

    #[cfg(test)]
    pub fn open_path_on_desktop(&mut self, path: PathBuf) {
        self.files.desktop_actions.push(("open".into(), path));
    }

    #[cfg(not(test))]
    pub fn open_path_on_desktop(&mut self, path: PathBuf) {
        self.run_file_desktop("open", move || {
            let cmd = super::platform::open::path_command(&path)
                .ok_or_else(|| "not an absolute path".to_owned())?;
            super::platform::open::run(cmd)
        });
    }

    #[cfg(test)]
    pub fn reveal_path_on_desktop(&mut self, path: PathBuf) {
        self.files.desktop_actions.push(("reveal".into(), path));
    }

    #[cfg(not(test))]
    pub fn reveal_path_on_desktop(&mut self, path: PathBuf) {
        self.run_file_desktop("show", move || super::platform::open::reveal(&path));
    }

    #[cfg(not(test))]
    fn run_file_desktop(
        &mut self,
        what: &'static str,
        f: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        let handle = self.handle.clone();
        let _ = std::thread::Builder::new()
            .name(format!("rex-{what}-file"))
            .spawn(move || {
                if let Err(error) = f() {
                    handle.update(move |s, _| s.notify(format!("Couldn't {what}: {error}")));
                }
            });
    }

    fn request_files_listing(&mut self) {
        let Some(key) = self.files.synced.clone() else {
            return;
        };
        let Some(host_state) = self.hosts.get(key.host) else {
            return;
        };
        if !host_state.model.connected || host_state.model.connection_epoch != key.epoch {
            self.files.pending = None;
            self.files.loading = false;
            self.files.error = Some("Host is disconnected.".into());
            return;
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = self.files.browse_path.as_deref().unwrap_or("");
        let request = Request {
            id,
            epoch: key.epoch,
            session: key.session,
            block: key.block,
            args: ListDir::new().path(path).files(true),
            deadline: Instant::now() + Duration::from_secs(8),
            open: Arc::downgrade(&self.files.open),
        };
        self.files.pending = Some((id, key.host, key.epoch));
        self.files.loading = true;
        self.files.error = None;
        if host_state
            .connection
            .commands
            .send(HostCommand::ListFiles(Box::new(request)))
            .is_err()
        {
            self.files.pending = None;
            self.files.loading = false;
            self.files.error = Some("Host is disconnected.".into());
        }
    }

    pub fn process_files_directory(&mut self, host: usize) {
        if !self.files_sidebar.is_open() {
            return;
        }
        let Some((id, pending_host, epoch)) = self.files.pending else {
            return;
        };
        if pending_host != host {
            return;
        }
        let model = &self.hosts[host].model;
        if !model.connected || model.connection_epoch != epoch {
            self.files.pending = None;
            self.files.loading = false;
            self.files.error = Some("Host is disconnected.".into());
            return;
        }
        let Some(reply) = &model.files_directory else {
            return;
        };
        if reply.id != id || reply.epoch != epoch {
            return;
        }
        self.files.pending = None;
        self.files.loading = false;
        match &reply.result {
            Err(error) => {
                self.files.error = Some(match error {
                    Failure::Disconnected => "Host is disconnected.".into(),
                    Failure::Unsupported => {
                        "This Rex server can't list files. Update Rex on the host.".into()
                    }
                    Failure::Timeout => "Rex didn't answer in time.".into(),
                    Failure::Request => "Couldn't list this folder.".into(),
                });
            }
            Ok(list) => {
                let err = match list.status.as_str() {
                    "ok" => None,
                    "missing" => Some("That folder doesn't exist.".into()),
                    "not_dir" => Some("That path isn't a folder.".into()),
                    "denied" => Some("Rex isn't allowed to read that folder.".into()),
                    _ => Some("Couldn't list this folder.".into()),
                };
                if let Some(err) = err {
                    self.files.error = Some(err);
                    return;
                }
                self.files.error = None;
                self.files.path = Some(list.path.clone());
                self.files.home = list.home.clone();
                self.files.entries = sort_entries(list);
                self.files.truncated = list.truncated;
            }
        }
    }
}

fn note(label: &str, color: u32) -> El {
    row().h(NOTE_ROW).px(10.).center_y().child(
        text(label.to_owned())
            .font(ui(12.))
            .color(rgb(color))
            .truncate(),
    )
}

fn file_row(entry: &FileEntry, index: usize, local: bool) -> El {
    let hidden = entry.name.starts_with('.');
    let icon_color = if entry.directory {
        if hidden { muted_on_rail() } else { accent() }
    } else {
        muted_on_rail()
    };
    let text_color = if hidden { muted_on_rail() } else { ink() };
    let path = entry.path.clone();
    let menu_path = entry.path.clone();
    let menu_name = entry.name.clone();
    let click_name = entry.name.clone();
    let help = if entry.directory {
        format!("Open {} · Right-click for actions", entry.path)
    } else if local {
        format!(
            "Double-click to open {} · Right-click for actions",
            entry.path
        )
    } else {
        format!("Double-click or right-click for actions on {}", entry.path)
    };
    let is_dir = entry.directory;
    let mut r = row()
        .key(format!("file-row:{index}"))
        .role("button")
        .label(entry.name.clone())
        .help(help)
        .h(FILE_ROW)
        .px(8.)
        .gap(8.)
        .center_y()
        .radius(6.)
        .hover(tint(0.06))
        .press(tint(0.10))
        .cursor(Cursor::Pointer)
        .preserve_focus_on_press(true)
        .tab_index(-1)
        .on_press(move |s: &mut Workspace, tx: &mut Tx| {
            if is_dir {
                s.files_navigate(path.clone());
            }
            tx.blur();
        });
    if !is_dir {
        let dbl_path = entry.path.clone();
        r = r.on_double_press(move |s: &mut Workspace, tx: &mut Tx| {
            if s.files_host_is_local() {
                s.open_path_on_desktop(PathBuf::from(&dbl_path));
            } else {
                s.file_menu(
                    FileMenuTarget::File {
                        path: dbl_path.clone(),
                        name: click_name.clone(),
                    },
                    None,
                );
            }
            tx.blur();
        });
    }
    r = r
        .on_secondary_press(move |s: &mut Workspace, p, _| {
            let target = if is_dir {
                FileMenuTarget::Folder {
                    path: menu_path.clone(),
                    name: menu_name.clone(),
                }
            } else {
                FileMenuTarget::File {
                    path: menu_path.clone(),
                    name: menu_name.clone(),
                }
            };
            s.file_menu(target, Some((p.x, p.y)));
        })
        .child(glyph(
            if entry.directory { &FOLDER } else { &FILE },
            13.,
            rgb(icon_color),
        ))
        .child(
            text(entry.name.clone())
                .font(if entry.directory {
                    medium(12.5)
                } else {
                    ui(12.5)
                })
                .color(rgb(text_color))
                .truncate()
                .grow(1.)
                .shrink(),
        );
    if entry.symlink {
        r = r.child(text("→").font(ui(11.)).color(rgb(muted_on_rail())));
    }
    if entry.directory {
        r = r.child(glyph(&RIGHT, 11., rgb(muted_on_rail())));
    }
    r
}

fn item_count(shown: usize, truncated: bool) -> String {
    let base = if shown == 1 {
        "1 item".to_owned()
    } else {
        format!("{shown} items")
    };
    if truncated {
        format!("{base} · truncated")
    } else {
        base
    }
}

pub fn sidebar(s: &Workspace, cx: &mut Cx<Workspace>) -> El {
    let local = s.files_host_is_local();
    let visible = s.files.visible_entries();
    let mut list = col().key("files-sidebar-content").px(8.).gap(1.);
    let mut height = 0.;
    if let Some(error) = &s.files.error {
        list = list.child(
            note(error, muted_on_rail())
                .key("files-sidebar-error")
                .label(error.clone()),
        );
        height += NOTE_ROW;
    } else if s.files.loading && s.files.entries.is_empty() {
        list = list.child(note("Loading…", muted_on_rail()).key("files-sidebar-loading"));
        height += NOTE_ROW;
    } else if visible.is_empty() {
        let msg = if !s.files.entries.is_empty() && !s.files.show_hidden {
            "Only hidden files"
        } else {
            "Empty folder"
        };
        list = list.child(note(msg, muted_on_rail()).key("files-sidebar-empty"));
        height += NOTE_ROW;
    } else {
        for (index, entry) in visible.iter().enumerate() {
            list = list.child(file_row(entry, index, local));
            height += FILE_ROW + 1.;
        }
    }

    let viewport = cx.layout_size("files-sidebar-list").map_or(0., |[_, h]| h);
    let overflow = viewport > 0. && height > viewport + 1.;
    let width = s.files_sidebar.width();
    let fx = &s.files_sidebar_fx;
    let mut scroller = col()
        .key("files-sidebar-list")
        .grow(1.)
        .min_h(0.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(12.)
        .child(list);
    if let Some(dir) = s.files.path.clone() {
        scroller = scroller.on_secondary_press(move |s: &mut Workspace, p, _| {
            s.file_menu(
                FileMenuTarget::CurrentDir { path: dir.clone() },
                Some((p.x, p.y)),
            );
        });
    }
    if overflow {
        scroller = scroller.on_scroll_offset(fx.watch(width, viewport, |offset, max| {
            if offset < max - 1. {
                "More files below".into()
            } else {
                "Earlier files above".into()
            }
        }));
    }
    let mut area = col().grow(1.).min_h(0.).child(scroller);
    if overflow {
        area = area.child(fx.thumb_el());
    }

    let can_up = s.files.path.as_deref().and_then(parent_dir).is_some();
    let up_button = if can_up {
        chrome_button("files-up", &ARROW_UP, "Parent folder", 26., |s, tx| {
            s.files_go_up();
            tx.blur();
        })
    } else {
        el().key("files-up-disabled")
            .size(26., 26.)
            .center()
            .child(glyph(&ARROW_UP, 13., rgb(muted_on_rail()).alpha(0.35)))
    };

    let new_folder_btn = (local && s.files.path.is_some()).then(|| {
        let dir = s.files.path.clone().unwrap();
        chrome_button(
            "files-new-folder",
            &PLUS,
            "New folder…",
            26.,
            move |s, tx| {
                s.open_new_folder_form(dir.clone());
                tx.blur();
            },
        )
    });

    let mut hidden_btn = el()
        .key("files-hidden")
        .role("button")
        .label(if s.files.show_hidden {
            "Hide hidden files"
        } else {
            "Show hidden files"
        })
        .help(if s.files.show_hidden {
            "Hide dotfiles"
        } else {
            "Show dotfiles"
        })
        .size(26., 26.)
        .center()
        .radius(6.)
        .cursor(Cursor::Pointer)
        .preserve_focus_on_press(true)
        .tab_index(-1)
        .on_press(|s: &mut Workspace, tx: &mut Tx| {
            s.files_toggle_hidden();
            tx.blur();
        })
        .child(glyph(
            &EYE,
            13.,
            rgb(if s.files.show_hidden {
                filter_ink()
            } else {
                muted_on_rail()
            }),
        ));
    if s.files.show_hidden {
        hidden_btn = hidden_btn
            .fill(tint(0.10))
            .hover(tint(0.11))
            .border(1., rgb(filter_ink()).alpha(0.55));
    } else {
        hidden_btn = hidden_btn.hover(tint(0.08));
    }

    let refresh_btn = chrome_button("files-refresh", &REFRESH, "Refresh files", 26., |s, tx| {
        s.refresh_files_sidebar();
        tx.blur();
    });

    let path_display = s
        .files
        .path
        .as_deref()
        .map(|p| display_path(p, &s.files.home))
        .unwrap_or_else(|| "Current directory".into());
    let path_full = s
        .files
        .path
        .clone()
        .unwrap_or_else(|| "Current directory".into());
    let mut path_bar = row()
        .key("files-sidebar-path")
        .mx(8.)
        .px(8.)
        .h(26.)
        .gap(6.)
        .center_y()
        .radius(6.)
        .fill(tint(0.04))
        .help(path_full)
        .child(glyph(&FOLDER, 12., rgb(muted_on_rail())))
        .child(
            text(path_display)
                .font(ui(11.5))
                .color(rgb(muted_on_rail()))
                .truncate()
                .grow(1.)
                .shrink(),
        );
    if let Some(dir) = s.files.path.clone() {
        path_bar = path_bar.on_secondary_press(move |s: &mut Workspace, p, _| {
            s.file_menu(
                FileMenuTarget::CurrentDir { path: dir.clone() },
                Some((p.x, p.y)),
            );
        });
    }
    if s.files.browse_path.is_some() {
        path_bar = path_bar.child(
            el().key("files-reset-cwd")
                .role("button")
                .label("Back to current directory")
                .help("Back to terminal's current directory")
                .px(6.)
                .h(18.)
                .center()
                .radius(4.)
                .fill(tint(0.08))
                .hover(tint(0.14))
                .cursor(Cursor::Pointer)
                .preserve_focus_on_press(true)
                .tab_index(-1)
                .on_press(|s: &mut Workspace, tx: &mut Tx| {
                    s.files_reset_to_cwd();
                    tx.blur();
                })
                .child(text("cwd").font(medium(10.5)).color(rgb(accent()))),
        );
    }

    let p = palette();
    let classic_rail = p.sidebar == p.ground;
    let mut panel = col()
        .w_full()
        .grow(1.)
        .min_h(0.)
        .radius(CARD_RADIUS)
        .continuous_corners()
        .fill(if classic_rail {
            tint(0.025)
        } else {
            rgb(p.sidebar)
        })
        .border(if classic_rail { 1. } else { 0. }, tint(0.07))
        .pt(8.)
        .gap(6.)
        .child(
            row()
                .h(30.)
                .pl(14.)
                .pr(6.)
                .gap(2.)
                .center_y()
                .child(text("Files").font(strong(13.)).color(rgb(ink())).grow(1.))
                .children(new_folder_btn)
                .child(up_button)
                .child(hidden_btn)
                .child(refresh_btn),
        )
        .child(path_bar)
        .child(area);
    if overflow {
        panel = panel.child(fx.hint_el());
    }
    panel = panel.child(
        row().h(34.).px(14.).center_y().justify_between().child(
            text(item_count(visible.len(), s.files.truncated))
                .key("files-sidebar-count")
                .font(ui(11.))
                .color(rgb(muted_on_rail())),
        ),
    );
    col()
        .key("files-sidebar")
        .fill(rgb(p.sidebar))
        .w(width)
        .h_full()
        .pb(MARGIN)
        .pr(MARGIN)
        .transition(
            Transition::move_edge(Edge::Trailing)
                .combined(Transition::opacity())
                .springs(SpringPair::new(SNAPPY, SNAPPY)),
        )
        .child(panel)
        .children((!classic_rail).then(|| {
            el().pin(Some(0.), Some(0.), None, Some(0.))
                .w(1.)
                .fill(p.border_subtle.map_or_else(|| tint(0.10), rgb))
                .inert()
        }))
}

/// The right-side Files sidebar's resize edge, in the gutter beside it.
pub fn edge(s: &Workspace) -> El {
    divider_handle(
        el().key("files-sidebar-edge")
            .w(10.)
            .ml(-9.)
            .mr(-1.)
            .h_full(),
        true,
        s.files_sidebar_drag_start.is_some(),
        false,
    )
    .on_drag(|s: &mut Workspace, d, tx| {
        let start = *s
            .files_sidebar_drag_start
            .get_or_insert(s.files_sidebar.width());
        s.files_sidebar.drag_to(start - d.dx / s.ui_scale());
        tx.instant();
        if d.phase == rune::Phase::Up {
            s.files_sidebar_drag_start = None;
            s.save();
        }
    })
    .on_double_press(|s: &mut Workspace| {
        s.files_sidebar.reset_width();
        s.save();
    })
}
