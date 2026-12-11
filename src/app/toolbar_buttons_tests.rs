use super::pane_verb_tests::{Camera, framed_terminal, rect, studio};
use super::*;
use crate::app::panel::SettingsSection;
use rex_rune::settings::interface::ToolbarBehavior;

const BUTTONS: [&str; 5] = [
    "toggle-sidebar",
    "identity",
    "commands",
    "new-tab",
    "settings",
];
const SWITCH: &str = "hide-toolbar-buttons";

fn settle(rt: &mut Runtime<Workspace>) {
    for _ in 0..90 {
        rt.frame(1. / 60.);
    }
}

fn settings_row(rt: &mut Runtime<Workspace>) {
    rt.update(|s, tx| s.perform(Intent::Settings, tx));
    rt.update(|s, _| {
        s.settings_nav.search.text = "Hide toolbar buttons".into();
        s.settings_search_changed();
    });
    let hit = &rt.state.settings_nav.hits()[0];
    assert_eq!(hit.label, "Hide toolbar buttons");
    assert_eq!(hit.page, SettingsSection::Interface);
    rt.update(|s, tx| s.open_settings_hit(0, tx));
    settle(rt);
    // The real fonts can make Appearance taller and put the switch below the clip.
    rt.update(|_, tx| tx.scroll_center(SWITCH));
    settle(rt);
    let switch = rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(SWITCH))
        .unwrap();
    assert_eq!(switch.rect, switch.visible, "the whole switch is in view");
}

#[test]
fn toolbar_button_switch_is_searchable_and_saved_only_when_on() {
    let (ws, host) = tabbed_workspace("single");
    let mut rt = polled_runtime_at(ws, (640., 480.));
    assert!(!rt.state.settings.interface.hide_toolbar_buttons);
    settings_row(&mut rt);
    for on in [true, false] {
        click(&mut rt, SWITCH);
        settle(&mut rt);
        let path = &rt.state.settings_path;
        assert_eq!(
            Settings::load(path).unwrap().interface.hide_toolbar_buttons,
            on
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(
            saved["interface"].get("hide_toolbar_buttons"),
            on.then_some(&serde_json::Value::Bool(true))
        );
    }
    assert!(host.is_empty());
}

#[test]
fn hiding_buttons_reclaims_tab_width_without_losing_scroll_or_window_controls() {
    let (mut ws, host) = tabbed_workspace("single");
    add_tabs(&mut ws, 8);
    ws.settings.interface.tabs_fill_available_space = true;
    let mut rt = polled_runtime_at(ws, (640., 480.));
    settle(&mut rt);
    for key in BUTTONS {
        assert!(has(&rt, key), "default: {key}");
    }
    assert!(has(&rt, "toolbar-divider"));
    let [_, _, track_before, _] = rect(&rt, "tab-track");
    let pane = rect(&rt, "pane:block:a");
    let close = rect(&rt, "close-app");
    rt.update(|s, _| s.settings.interface.hide_toolbar_buttons = true);
    settle(&mut rt);
    for key in BUTTONS.into_iter().chain(["toolbar-divider"]) {
        assert!(!has(&rt, key), "hidden: {key}");
    }
    for key in ["tab:single", "previous-tabs", "next-tabs", "title-drag"] {
        assert!(has(&rt, key), "retained: {key}");
    }
    let track = rect(&rt, "tab-track");
    assert_eq!(track[0], 10., "no gap left where the buttons were");
    assert!(track[2] > track_before + 250.);
    assert_eq!(rect(&rt, "title-drag")[2], 48.);
    assert_eq!(rect(&rt, "close-app"), close);
    assert_eq!(rect(&rt, "pane:block:a"), pane);
    assert!(host.is_empty());
}

#[test]
fn hidden_buttons_stay_out_of_the_revealed_toolbar_and_unified_title_strip() {
    for unified in [false, true] {
        for behavior in [ToolbarBehavior::OnHover, ToolbarBehavior::Hidden] {
            let (mut ws, _host) = tabbed_workspace("single");
            ws.unified_title = unified;
            ws.settings.interface.toolbar = behavior;
            ws.settings.interface.hide_toolbar_buttons = true;
            let mut rt = polled_runtime_at(ws, (640., 480.));
            if unified {
                let mut insets = rune::ChromeInsets::default();
                insets.leading = 76.;
                insets.height = crate::app::platform::chrome::TITLE_ROW;
                rt.set_chrome_insets(insets);
            }
            settle(&mut rt);
            assert!(!has(&rt, "toolbar"));
            assert_eq!(has(&rt, "title-strip"), unified);
            assert!(!has(&rt, "toggle-sidebar"));

            rt.update(|s, _| match behavior {
                ToolbarBehavior::OnHover => s.toolbar_reveal.hover = true,
                _ => s.toggle_toolbar(),
            });
            settle(&mut rt);
            assert!(has(&rt, "toolbar-float"));
            for key in BUTTONS {
                assert!(!has(&rt, key), "{behavior:?}, unified {unified}: {key}");
            }
            assert_eq!(has(&rt, "close-app"), !unified);
            if unified {
                assert!(
                    rect(&rt, "tab-track")[0] >= 76.,
                    "leave the traffic lights clear"
                );
                assert!(has(&rt, "pane-close:block:a"));
            }
        }
    }
}

#[test]
fn activity_chip_keeps_its_entry_point_with_buttons_hidden() {
    let (mut ws, _) = super::activity_list_tests::fixture();
    ws.settings.interface.hide_toolbar_buttons = true;
    let mut rt = polled_runtime(ws);
    settle(&mut rt);
    assert!(has(&rt, "activity-chip"));
    click(&mut rt, "activity-chip");
    assert!(matches!(
        rt.state.panel.as_ref().map(|panel| &panel.kind),
        Some(PanelKind::Activity)
    ));
}

fn add_tabs(ws: &mut Workspace, count: usize) {
    let view = ws.hosts[0].model.views.get_mut("s").unwrap();
    let template = view.windows[0].clone();
    for i in 0..count {
        let mut tab = template.clone();
        tab.window_id = Some(format!("extra-{i}"));
        tab.label = Some(format!("Build output {i}"));
        view.windows.push(tab);
    }
}

fn toolbar_buttons_draw(settings: bool) {
    let Some(mut camera) = Camera::new() else {
        return;
    };
    let (mut ws, _host) = tabbed_workspace("single");
    let (sender, _sent) = flume::unbounded();
    framed_terminal(
        &mut ws,
        "block:a",
        &sender,
        b"$ cargo test\r\n\r\ntest result: ok. 42 passed; 0 failed\r\n\r\n$ ",
    );
    add_tabs(&mut ws, 3);
    ws.settings.interface.hide_toolbar_buttons = true;
    ws.enter_key_mode("resize", false);
    let size = if std::env::var_os("REX_M323_MINIMUM").is_some() {
        (640., 480.)
    } else {
        (1024., 700.)
    };
    let mut rt = studio(ws, size, Env::new(true, 1.), true);
    rt.poll = Some(crate::app::poll);
    if settings {
        settings_row(&mut rt);
        camera.snap(&mut rt, "hide-toolbar-buttons-settings");
    } else {
        settle(&mut rt);
        camera.snap(&mut rt, "hide-toolbar-buttons");
    }
}

// Run each capture alone with REX_TEST_SNAP_DIR; the app's real fonts are process-global.
#[test]
#[ignore = "real-font capture"]
fn hidden_toolbar_buttons_draw() {
    toolbar_buttons_draw(false);
}

#[test]
#[ignore = "real-font capture"]
fn toolbar_buttons_setting_draw() {
    toolbar_buttons_draw(true);
}
