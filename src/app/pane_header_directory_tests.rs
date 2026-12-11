//! Directory in pane headers: off by default, and when chosen each split header shows its own
//! pane's whole working directory after the name, absolute or from home, never shortened.
use super::pane_verb_tests::{framed_terminal, rect};
use super::*;
use rex_rune::connection::titles::Place;
use rex_rune::settings::interface::PaneHeaderDirectory;

const DEEP: &str = "/home/u/work/clients/acme/services/billing/src";

fn settle(rt: &mut Runtime<Workspace>) {
    for _ in 0..90 {
        rt.frame(1. / 60.);
    }
}

fn texts(rt: &Runtime<Workspace>, key: &str) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.key.as_deref() == Some(key))
        .filter_map(|e| e.text)
        .collect()
}

fn workspace(choice: PaneHeaderDirectory) -> Workspace {
    let (mut ws, _host) = tabbed_workspace("split");
    ws.settings.interface.pane_header_directory = choice;
    let model = &mut ws.hosts[0].model;
    for (block, cwd) in [("block:b", DEEP), ("block:c", "/srv/app")] {
        model.places.insert(
            block.into(),
            Place {
                cwd: Some(cwd.into()),
                home: Some("/home/u".into()),
                shell: None,
            },
        );
    }
    let (sender, _sent) = flume::unbounded();
    for block in ["block:b", "block:c"] {
        framed_terminal(&mut ws, block, &sender, b"$ ");
    }
    ws
}

#[test]
fn headers_show_no_directory_by_default() {
    assert_eq!(
        rex_rune::settings::Settings::default()
            .interface
            .pane_header_directory,
        PaneHeaderDirectory::Off
    );
    let mut rt = runtime(workspace(PaneHeaderDirectory::Off));
    settle(&mut rt);
    assert!(texts(&rt, "pane-cwd:block:b").is_empty());
    assert!(texts(&rt, "pane-cwd:block:c").is_empty());
}

#[test]
fn headers_show_each_panes_whole_directory_after_its_name() {
    for (choice, b) in [
        (PaneHeaderDirectory::Full, DEEP),
        (
            PaneHeaderDirectory::Home,
            "~/work/clients/acme/services/billing/src",
        ),
    ] {
        let mut rt = runtime(workspace(choice));
        settle(&mut rt);
        assert_eq!(texts(&rt, "pane-cwd:block:b"), [b]);
        assert_eq!(texts(&rt, "pane-cwd:block:c"), ["/srv/app"]);
        for block in ["block:b", "block:c"] {
            let header = rect(&rt, &format!("pane-header:{block}"));
            let name = rect(&rt, &format!("pane-name:{block}"));
            let cwd = rect(&rt, &format!("pane-cwd:{block}"));
            assert!(cwd[0] >= name[0] + name[2], "{block}: after the name");
            assert!(
                cwd[0] + cwd[2] <= header[0] + header[2],
                "{block}: inside the header"
            );
        }
    }
}
