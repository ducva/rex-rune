//! Open Markdown file…: the path form, the read-only viewer, its links, and that nothing goes
//! to a host.
use super::*;
use crate::app::{markdown_view, panel::Form};

fn settle(rt: &mut Runtime<Workspace>) {
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
}

fn shows(rt: &Runtime<Workspace>, words: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| !e.exiting && e.text.as_deref() == Some(words))
}

/// The form opened from its action, with `path` typed and submitted.
fn submit_path(ws: &mut Workspace, path: &str) {
    let mut tx = rune::Tx::default();
    assert!(crate::app::actions::run(
        ws,
        markdown_view::ACTION,
        &serde_json::Value::Null,
        &mut tx
    ));
    assert!(matches!(
        ws.panel.as_ref().map(|p| &p.kind),
        Some(PanelKind::Form(Form::MarkdownFile))
    ));
    ws.panel.as_mut().unwrap().inputs[0] = rune::TextEdit::new(path);
    ws.submit(&mut tx);
}

#[test]
fn opens_a_local_file_read_only_and_sends_nothing() {
    // A folder of this test's own under TMPDIR, made exclusively and removed on drop.
    let temp = tempfile::Builder::new()
        .prefix("rex-markdown-view-")
        .tempdir()
        .unwrap();
    let file = temp.path().join("notes.md");
    std::fs::write(
        &file,
        "# Release notes\n\nSome **bold** text.\n\n- one\n- two\n\n```sh\necho hi\n```\n\n\
         | a | b |\n|---|---|\n| 1 | 2 |\n\n\
         [site](https://example.com) and [local](file:///etc/passwd)\n",
    )
    .unwrap();
    let mut ws = workspace();
    let rx = capture_host(&mut ws, 0);
    submit_path(&mut ws, file.to_str().unwrap());
    let Some(PanelKind::Markdown(viewer)) = ws.panel.as_ref().map(|p| &p.kind) else {
        panic!("viewer not open: {:?}", ws.panel.as_ref().map(|p| &p.kind));
    };
    assert_eq!(viewer.path, file);
    assert_eq!(ws.last_markdown.as_deref(), file.to_str());
    let mut rt = runtime_at(ws, (1024., 700.));
    settle(&mut rt);
    assert!(shows(&rt, "Release notes"));
    assert!(shows(&rt, "Some bold text."));
    assert!(shows(&rt, "echo hi"));
    assert!(shows(&rt, "https://example.com"));
    // Only a web link gets an Open button; a file link is listed, never opened.
    assert!(has(&rt, "md-link-0"));
    assert!(!has(&rt, "md-link-1"));
    click(&mut rt, "md-link-0");
    settle(&mut rt);
    assert_eq!(
        rt.state.opened_links,
        vec!["https://example.com".to_owned()]
    );
    click(&mut rt, "md-done");
    settle(&mut rt);
    assert!(rt.state.panel.is_none());
    assert!(rx.try_iter().next().is_none(), "nothing goes to a host");
    std::fs::remove_file(&rt.state.settings_path).ok();
}

#[test]
fn a_path_it_cannot_read_stays_on_the_form_with_the_reason() {
    let temp = tempfile::Builder::new()
        .prefix("rex-markdown-view-")
        .tempdir()
        .unwrap();
    let mut ws = workspace();
    for (path, error) in [
        (
            "notes.md".to_owned(),
            "Enter an absolute file path, or one starting with ~/",
        ),
        (
            temp.path().join("missing.md").display().to_string(),
            "There is no file at that path.",
        ),
        (
            temp.path().display().to_string(),
            "That path is not a file.",
        ),
    ] {
        submit_path(&mut ws, &path);
        let panel = ws.panel.as_ref().unwrap();
        assert!(matches!(panel.kind, PanelKind::Form(Form::MarkdownFile)));
        assert_eq!(panel.error.as_deref(), Some(error), "{path}");
        assert!(ws.last_markdown.is_none());
    }
    std::fs::remove_file(&ws.settings_path).ok();
}

#[test]
fn only_web_and_mail_links_open() {
    assert!(markdown_view::openable("https://example.com/a"));
    assert!(markdown_view::openable("http://example.com"));
    assert!(markdown_view::openable("mailto:someone@example.com"));
    assert!(!markdown_view::openable("file:///etc/passwd"));
    assert!(!markdown_view::openable("javascript:alert(1)"));
    assert!(!markdown_view::openable("relative/page.md"));
    assert!(!markdown_view::openable("#heading"));
}

/// The viewer in the app's fonts: `REX_TEST_SNAP_DIR=… cargo test --all-features
/// markdown_view_draw -- --ignored`; `REX_MARKDOWN_MINIMUM=1` for 640×480.
#[test]
#[ignore]
fn markdown_view_draw() {
    use super::pane_verb_tests::{Camera, studio};
    let Some(mut camera) = Camera::new() else {
        return;
    };
    let size = if std::env::var_os("REX_MARKDOWN_MINIMUM").is_some() {
        (640., 480.)
    } else {
        (1024., 700.)
    };
    let mut ws = workspace();
    ws.show_markdown(
        std::path::PathBuf::from("/home/me/notes/RELEASE.md"),
        rex_rune::markdown::parse(
            "# Release notes\n\nThis release adds a **Markdown viewer**, *read-only*, with \
             `inline code`, ~~old words~~ and [a link](https://example.com).\n\n\
             ## Changes\n\n1. First item\n2. Second item\n   - nested bullet\n   - [x] a done task\n\n\
             > A quoted line that is long enough to wrap onto a second line in the dialog.\n\n\
             ```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n---\n\n\
             | Name | Kind | Size |\n|:-----|:----:|-----:|\n| notes.md | text | 2 KiB |\n| logo.png | image | 40 KiB |\n",
        ),
    );
    let mut rt = studio(ws, size, Env::new(true, 1.), true);
    settle(&mut rt);
    camera.snap(&mut rt, "markdown-view");
    std::fs::remove_file(&rt.state.settings_path).ok();
}
