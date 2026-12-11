//! Right-side Files sidebar: cwd tracking, sorting, navigation, hidden files, and UI layout.
use super::pane_verb_tests::{framed_terminal, rect};
use super::*;
use crate::app::{actions, files_sidebar};
use rex_rune::connection::{
    directory::{Failure, Reply, Request},
    titles::Place,
};
use rexrs::api::terminal::{Entry, ListDirResponse};
use std::sync::Arc;

fn sample_response(path: &str) -> ListDirResponse {
    ListDirResponse {
        path: path.into(),
        home: "/home/dev".into(),
        status: "ok".into(),
        truncated: false,
        entries: [
            ("z.txt", true, false),
            ("Cargo.toml", true, false),
            ("src", false, false),
            ("docs", false, true),
            (".git", false, false),
            (".env", true, false),
            ("bad\nname", true, false),
        ]
        .into_iter()
        .map(|(name, file, symlink)| Entry {
            name: name.into(),
            file: Some(file),
            symlink: symlink.then_some(true),
        })
        .collect(),
    }
}

fn fixture() -> (Workspace, flume::Receiver<HostCommand>) {
    let (mut ws, rx) = tabbed_workspace("split");
    let sender = ws.hosts[0].connection.commands.clone();
    framed_terminal(&mut ws, "block:b", &sender, b"dev@build:~$ ");
    framed_terminal(&mut ws, "block:c", &sender, b"other pane");
    // Drain any commands emitted during fixture setup.
    let _ = rx.try_iter().count();
    (ws, rx)
}

fn next_list_files(rx: &flume::Receiver<HostCommand>) -> Box<Request> {
    let mut found = None;
    for cmd in rx.try_iter() {
        if let HostCommand::ListFiles(req) = cmd {
            found = Some(req);
        }
    }
    found.expect("expected HostCommand::ListFiles")
}

fn deliver(ws: &mut Workspace, id: u64, result: Result<ListDirResponse, Failure>) {
    let epoch = ws.hosts[0].model.connection_epoch;
    ws.hosts[0].model.files_directory = Some(Arc::new(Reply { id, epoch, result }));
    ws.process_files_directory(0);
}

#[test]
fn files_sidebar_toggles_lists_cwd_and_renders_on_the_right() {
    let (mut ws, rx) = fixture();
    assert!(!ws.files_sidebar.is_open());

    assert!(actions::run(
        &mut ws,
        "client.files_sidebar.toggle",
        &serde_json::Value::Null,
        &mut rune::Tx::default(),
    ));
    assert!(ws.files_sidebar.is_open());

    let req = next_list_files(&rx);
    assert_eq!(req.block, "block:b");
    assert_eq!(req.args.path.as_deref(), Some(""));
    assert_eq!(req.args.files, Some(true));

    deliver(&mut ws, req.id, Ok(sample_response("/home/dev/project")));

    // Directories first, then files, case-insensitive, dotfiles hidden by default, bad names dropped.
    let visible: Vec<&str> = ws
        .files
        .visible_entries()
        .into_iter()
        .map(|e| e.name.as_str())
        .collect();
    assert_eq!(visible, ["docs", "src", "Cargo.toml", "z.txt"]);

    // Render and verify the Files sidebar sits to the right of the pane area.
    let mut rt = runtime_at(ws, (1200., 800.));
    for _ in 0..30 {
        rt.frame(1. / 60.);
    }
    assert!(has(&rt, "files-sidebar"));
    assert!(has(&rt, "files-sidebar-edge"));
    assert!(has(&rt, "file-row:0"));
    let sidebar_rect = rect(&rt, "files-sidebar");
    assert!(
        sidebar_rect[0] > 800.,
        "files sidebar must sit on the right side, got x={}",
        sidebar_rect[0]
    );
    assert!(
        (sidebar_rect[0] + sidebar_rect[2] - 1200.).abs() < 1.5,
        "files sidebar reaches the right edge"
    );

    // Toggle hidden files on -> dotfiles appear (dirs first, then files).
    rt.update(|s, _| s.files_toggle_hidden());
    let all_visible: Vec<String> = rt
        .state
        .files
        .visible_entries()
        .into_iter()
        .map(|e| e.name.clone())
        .collect();
    assert_eq!(
        all_visible,
        [".git", "docs", "src", ".env", "Cargo.toml", "z.txt"]
    );
}

#[test]
fn files_sidebar_navigates_subfolders_parent_and_follows_pane_cwd_changes() {
    let (mut ws, rx) = fixture();
    ws.toggle_files_sidebar();
    let req = next_list_files(&rx);
    deliver(&mut ws, req.id, Ok(sample_response("/home/dev/project")));

    // Navigate into a subfolder.
    ws.files_navigate("/home/dev/project/src".into());
    let req = next_list_files(&rx);
    assert_eq!(req.args.path.as_deref(), Some("/home/dev/project/src"));
    deliver(
        &mut ws,
        req.id,
        Ok(sample_response("/home/dev/project/src")),
    );
    assert_eq!(ws.files.path.as_deref(), Some("/home/dev/project/src"));

    // Go up to parent directory.
    ws.files_go_up();
    let req = next_list_files(&rx);
    assert_eq!(req.args.path.as_deref(), Some("/home/dev/project"));
    deliver(&mut ws, req.id, Ok(sample_response("/home/dev/project")));

    // Reset back to terminal's cwd.
    ws.files_reset_to_cwd();
    let req = next_list_files(&rx);
    assert_eq!(req.args.path.as_deref(), Some(""));
    deliver(&mut ws, req.id, Ok(sample_response("/home/dev/project")));

    // Navigate into subfolder again, then simulate the shell changing cwd via process_changed.
    ws.files_navigate("/home/dev/project/docs".into());
    let req = next_list_files(&rx);
    deliver(
        &mut ws,
        req.id,
        Ok(sample_response("/home/dev/project/docs")),
    );

    ws.hosts[0].model.places.insert(
        "block:b".into(),
        Place {
            cwd: Some("/tmp/other".into()),
            home: Some("/home/dev".into()),
            shell: Some(42),
        },
    );
    assert!(ws.sync_files_sidebar());
    let req = next_list_files(&rx);
    assert_eq!(
        req.args.path.as_deref(),
        Some(""),
        "cwd change resets manual navigation and re-lists the pane's current directory"
    );
}

#[test]
fn files_sidebar_handles_errors_and_parent_dir_helper() {
    assert_eq!(files_sidebar::parent_dir("/"), None);
    assert_eq!(files_sidebar::parent_dir("/home"), Some("/".into()));
    assert_eq!(
        files_sidebar::parent_dir("/home/dev/project/"),
        Some("/home/dev".into())
    );
    assert_eq!(
        files_sidebar::display_path("/home/dev/project", "/home/dev"),
        "~/project"
    );
    assert_eq!(files_sidebar::display_path("/home/dev", "/home/dev"), "~");

    let (mut ws, rx) = fixture();
    ws.toggle_files_sidebar();
    let req = next_list_files(&rx);
    deliver(&mut ws, req.id, Err(Failure::Unsupported));
    assert!(
        ws.files
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Update Rex"))
    );
}

#[test]
fn file_menus_expose_os_actions_on_local_hosts_and_hide_them_on_remote_hosts() {
    let (mut ws, rx) = fixture();
    ws.settings.hosts[0].endpoint = "unix:///tmp/test-rex.sock".into();
    ws.toggle_files_sidebar();
    let req = next_list_files(&rx);
    deliver(&mut ws, req.id, Ok(sample_response("/home/dev/project")));

    // Local Markdown file menu: Open, Preview Markdown, Show in file manager, terminal/clipboard, Rename, Delete.
    ws.file_menu(
        files_sidebar::FileMenuTarget::File {
            path: "/home/dev/project/README.md".into(),
            name: "README.md".into(),
        },
        Some((900., 200.)),
    );
    let labels: Vec<String> = ws.entries().into_iter().map(|e| e.label).collect();
    assert!(labels.contains(&"Open".to_owned()));
    assert!(labels.contains(&"Preview Markdown".to_owned()));
    assert!(labels.contains(&"Show in file manager".to_owned()));
    assert!(labels.contains(&"Insert path in terminal".to_owned()));
    assert!(labels.contains(&"Copy path".to_owned()));
    assert!(labels.contains(&"Rename…".to_owned()));
    assert!(labels.contains(&"Delete…".to_owned()));

    // Trigger Open & Show in file manager -> recorded as desktop actions.
    let mut tx = rune::Tx::default();
    ws.perform_file_action(
        files_sidebar::FileAction::OpenSystem("/home/dev/project/README.md".into()),
        &mut tx,
    );
    ws.perform_file_action(
        files_sidebar::FileAction::RevealInFileManager("/home/dev/project/README.md".into()),
        &mut tx,
    );
    assert_eq!(
        ws.files.desktop_actions,
        vec![
            (
                "open".into(),
                std::path::PathBuf::from("/home/dev/project/README.md")
            ),
            (
                "reveal".into(),
                std::path::PathBuf::from("/home/dev/project/README.md")
            ),
        ]
    );

    // Local folder menu includes Open in file manager and New folder inside….
    ws.file_menu(
        files_sidebar::FileMenuTarget::Folder {
            path: "/home/dev/project/src".into(),
            name: "src".into(),
        },
        None,
    );
    let folder_labels: Vec<String> = ws.entries().into_iter().map(|e| e.label).collect();
    assert!(folder_labels.contains(&"Open in file manager".to_owned()));
    assert!(folder_labels.contains(&"New folder inside…".to_owned()));
    assert!(folder_labels.contains(&"New file inside…".to_owned()));
    assert!(folder_labels.contains(&"Go to directory in terminal".to_owned()));

    // Remote SSH host: hides local OS actions, keeps terminal/clipboard actions.
    ws.settings.hosts[0].endpoint = "ssh://dev@remote".into();
    ws.file_menu(
        files_sidebar::FileMenuTarget::File {
            path: "/srv/app/Cargo.toml".into(),
            name: "Cargo.toml".into(),
        },
        None,
    );
    let remote_labels: Vec<String> = ws.entries().into_iter().map(|e| e.label).collect();
    assert!(!remote_labels.contains(&"Open".to_owned()));
    assert!(!remote_labels.contains(&"Show in file manager".to_owned()));
    assert!(!remote_labels.contains(&"Rename…".to_owned()));
    assert!(!remote_labels.contains(&"Delete…".to_owned()));
    assert!(remote_labels.contains(&"Insert path in terminal".to_owned()));
    assert!(remote_labels.contains(&"Copy path".to_owned()));
}

#[test]
fn local_fs_actions_create_rename_delete_and_validate_names() {
    assert!(files_sidebar::validate_entry_name("").is_err());
    assert!(files_sidebar::validate_entry_name("..").is_err());
    assert!(files_sidebar::validate_entry_name("a/b").is_err());
    assert_eq!(
        files_sidebar::validate_entry_name("  notes.txt  ").unwrap(),
        "notes.txt"
    );

    let dir = std::env::temp_dir().join(format!("rex-files-sidebar-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();

    let (mut ws, _rx) = fixture();
    ws.settings.hosts[0].endpoint = "unix:///tmp/test-rex.sock".into();
    ws.toggle_files_sidebar();

    // Create folder + duplicate rejection.
    ws.create_local_folder(&dir_str, "sub").unwrap();
    assert!(dir.join("sub").is_dir());
    assert!(ws.create_local_folder(&dir_str, "sub").is_err());

    // Create file + rename + delete.
    ws.create_local_file(&dir_str, "hello.txt").unwrap();
    assert!(dir.join("hello.txt").is_file());

    let old_path = dir.join("hello.txt").to_string_lossy().into_owned();
    ws.rename_local_entry(&old_path, "world.txt").unwrap();
    assert!(!dir.join("hello.txt").exists());
    assert!(dir.join("world.txt").is_file());

    let renamed_path = dir.join("world.txt").to_string_lossy().into_owned();
    ws.delete_local_entry(&renamed_path, "world.txt", false);
    assert!(!dir.join("world.txt").exists());

    let sub_path = dir.join("sub").to_string_lossy().into_owned();
    ws.delete_local_entry(&sub_path, "sub", true);
    assert!(!dir.join("sub").exists());

    let _ = std::fs::remove_dir_all(&dir);
}
