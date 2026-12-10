//! Open Markdown file…: a Markdown file on this computer, drawn read-only in a dialog.
//!
//! Local only: it reads one file the person names (`rex_rune::markdown::read`, bounded and
//! UTF-8), sends nothing to any host and never touches a terminal. Nothing in the document runs:
//! raw HTML is text, images are their alt text, and a link opens only when its Open button is
//! pressed, and only for `http`, `https` and `mailto`.
use super::{
    dialogs,
    panel::{Form, PanelKind},
    theme::*,
    widgets::{Pill, pill},
    workspace::Workspace,
};
use rex_rune::markdown::{self, Align, Block, Document, Kind, ReadError};
use rune::{El, Span, col, el, row, text};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const ACTION: &str = "client.markdown.open";

#[derive(Clone, Debug)]
pub struct Viewer {
    pub path: PathBuf,
    /// Shared, so cloning the panel kind never copies the document.
    pub doc: Arc<Document>,
}

impl Workspace {
    /// The path form, filled with the last file opened this launch.
    pub fn open_markdown_form(&mut self) {
        let last = self.last_markdown.clone().unwrap_or_default();
        self.open_panel(
            PanelKind::Form(Form::MarkdownFile),
            "Open Markdown file",
            &[("File", "/path/to/file.md or ~/file.md", &last)],
        );
    }

    /// Reads and parses `text`'s file and shows it, or says why it can't.
    pub fn open_markdown(&mut self, text: &str) -> Result<(), String> {
        let home = rex_rune::platform::dirs::home();
        let path = markdown::path_from(text, &home)
            .ok_or_else(|| "Enter an absolute file path, or one starting with ~/".to_owned())?;
        let source = markdown::read(&path).map_err(|e: ReadError| e.message())?;
        self.last_markdown = Some(text.trim().to_owned());
        self.show_markdown(path, markdown::parse(&source));
        Ok(())
    }

    pub fn show_markdown(&mut self, path: PathBuf, doc: Document) {
        let title = file_name(&path);
        self.open_panel(
            PanelKind::Markdown(Viewer {
                path,
                doc: Arc::new(doc),
            }),
            &title,
            &[],
        );
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Whether the viewer offers to open `link` in the desktop's handler.
pub fn openable(link: &str) -> bool {
    url::Url::parse(link).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "mailto"))
}

/// The document's link destinations, each once, in order.
pub fn links(doc: &Document) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |spans: &[markdown::Span]| {
        for span in spans {
            if let Some(link) = &span.link
                && !out.contains(link)
            {
                out.push(link.clone());
            }
        }
    };
    for block in &doc.blocks {
        add(&block.spans);
        if let Kind::Table { rows, .. } = &block.kind {
            rows.iter().flatten().for_each(|cell| add(cell));
        }
    }
    out
}

/// `spans` as one string with Rune spans for their styles.
fn rich(spans: &[markdown::Span], font: rune::TextStyle, color: u32) -> El {
    let mut content = String::new();
    let mut styles = Vec::new();
    let mut strikes = Vec::new();
    for span in spans {
        let start = content.len();
        content.push_str(&span.text);
        let end = content.len();
        if start == end {
            continue;
        }
        let style = span.style;
        let mut s = Span::new(start, end);
        let mut styled = false;
        if style.strong {
            s = s.weight(680.);
            styled = true;
        }
        if style.emphasis {
            s = s.italic();
            styled = true;
        }
        if style.code {
            s = s.mono().bg(tint(0.09), 2.);
            styled = true;
        }
        if span.link.is_some() {
            s = s.color(rgb(accent())).underline(rgb(accent()));
            styled = true;
        }
        if styled {
            styles.push(s);
        }
        if style.strike {
            strikes.push((start, end, None));
        }
    }
    text(content)
        .font(font)
        .color(rgb(color))
        .spans(styles)
        .strikes(strikes)
        .wrap()
        .selectable(true)
}

fn heading_size(level: u8) -> f32 {
    match level {
        1 => 22.,
        2 => 18.,
        3 => 15.5,
        _ => 14.,
    }
}

fn block_el(block: &Block, index: usize) -> El {
    let body = match &block.kind {
        Kind::Heading(level) => rich(&block.spans, strong(heading_size(*level)), ink())
            .role("heading")
            .pt(if index == 0 { 0. } else { 6. }),
        Kind::Paragraph => rich(&block.spans, ui(13.5), ink()),
        Kind::Code { .. } => {
            let code: String = block.spans.iter().map(|s| s.text.as_str()).collect();
            el().w_full()
                .padding(10.)
                .radius(6.)
                .fill(tint(0.06))
                .border(1., tint(0.1))
                .child(
                    text(code)
                        .font(mono(12.5))
                        .color(rgb(ink()))
                        .selectable(true),
                )
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
        }
        Kind::Rule => el().w_full().h(1.).fill(tint(0.16)),
        Kind::Table {
            align,
            header,
            rows,
        } => table(align, *header, rows),
    };
    let mut line = row().w_full().gap(6.);
    if block.list_depth > 0 {
        line = line.pl((block.list_depth - 1) as f32 * 18.);
        line = line.child(
            text(block.marker.clone().unwrap_or_default())
                .font(ui(13.5))
                .color(rgb(muted()))
                .w(18.),
        );
    }
    line = line.child(col().grow(1.).min_w(0.).child(body));
    let mut out = line;
    for _ in 0..block.quote_depth {
        out = row()
            .w_full()
            .gap(10.)
            .child(el().w(3.).h_full().radius(1.5).fill(tint(0.2)))
            .child(col().grow(1.).min_w(0.).opacity(0.85).child(out));
    }
    out.key(format!("md-block-{index}"))
}

fn table(align: &[Align], header: bool, rows: &[Vec<Vec<markdown::Span>>]) -> El {
    let mut grid = col().w_full().border(1., tint(0.12)).radius(6.);
    for (r, cells) in rows.iter().enumerate() {
        let head = header && r == 0;
        let mut line = el().w_full().equal_columns(cells.len().max(1));
        if head {
            line = line.fill(tint(0.05));
        }
        if r > 0 {
            line = line.border_sides([1., 0., 0., 0.], tint(0.1));
        }
        for (c, cell) in cells.iter().enumerate() {
            let content = rich(cell, if head { strong(13.) } else { ui(13.) }, ink());
            let mut slot = row().min_w(0.).padding(6.);
            slot = match align.get(c) {
                Some(Align::Center) => slot.justify_center(),
                Some(Align::Right) => slot.justify_end(),
                _ => slot,
            };
            line = line.child(slot.child(content));
        }
        grid = grid.child(line);
    }
    grid
}

pub fn dialog(s: &Workspace, v: &Viewer, viewport: [f32; 2]) -> El {
    let mut page = col().w_full().gap(10.).padding(4.);
    for (i, block) in v.doc.blocks.iter().enumerate() {
        page = page.child(block_el(block, i));
    }
    if v.doc.blocks.is_empty() {
        page = page.child(
            text("This file is empty.")
                .font(ui(13.))
                .color(rgb(muted())),
        );
    }
    if v.doc.truncated {
        page = page.child(
            text(format!(
                "Only the first {} blocks are shown.",
                markdown::MAX_BLOCKS
            ))
            .font(ui(12.))
            .color(rgb(warning()))
            .wrap(),
        );
    }
    let links = links(&v.doc);
    if !links.is_empty() {
        let mut list = col()
            .w_full()
            .gap(4.)
            .child(text("Links").font(label_caps()).color(rgb(muted())).pt(8.));
        for (i, link) in links.into_iter().enumerate() {
            let mut line = row().w_full().gap(8.).items_center().child(
                text(link.clone())
                    .font(mono(12.))
                    .color(rgb(muted()))
                    .truncate()
                    .help_when_truncated(link.clone())
                    .grow(1.)
                    .min_w(0.),
            );
            if openable(&link) {
                line = line.child(pill(
                    &format!("md-link-{i}"),
                    "Open",
                    Pill::Neutral,
                    26.,
                    move |s, _| s.open_link(link.clone()),
                ));
            }
            list = list.child(line);
        }
        page = page.child(list);
    }
    let path = super::downloads::tilde(&v.path);
    let body = col()
        .w(760f32.min(viewport[0] * 0.92))
        .h(viewport[1] * 0.86 - 24.)
        .padding(16.)
        .gap(8.)
        .child(dialogs::title(&file_name(&v.path)))
        .child(
            text(path.clone())
                .font(mono(11.5))
                .color(rgb(muted()))
                .truncate()
                .help_when_truncated(path),
        )
        .child(
            col()
                .key("md-page")
                .w_full()
                .grow(1.)
                .min_h(0.)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(page),
        )
        .child(
            row().justify_end().child(
                pill("md-done", "Done", Pill::Primary, 32., |s, tx| {
                    s.cancel_panel(tx)
                })
                .default_button(),
            ),
        );
    dialogs::modal_frame(s, body)
}
