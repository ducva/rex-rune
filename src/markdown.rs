//! Markdown files read from this computer, parsed for the read-only viewer.
//!
//! Pure and UI-free: [`read`] reads one bounded UTF-8 file and [`parse`] turns its text into a
//! flat list of [`Block`]s the app draws. Nothing here runs, opens or follows anything the
//! document names: raw HTML is shown as text, images as their alt text, and links are only
//! carried as their destination.
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::io::Read;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

/// The largest file the viewer reads.
pub const MAX_BYTES: u64 = 1024 * 1024;
/// The most blocks a document keeps; the rest is dropped and [`Document::truncated`] is set.
pub const MAX_BLOCKS: usize = 4000;

/// A run of text with one style.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    /// The destination of the link the text is in.
    pub link: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub strong: bool,
    pub emphasis: bool,
    pub strike: bool,
    pub code: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Level 1 to 6.
    Heading(u8),
    Paragraph,
    /// A fenced or indented code block: its text is in one unstyled span, lines kept.
    Code {
        language: String,
    },
    Rule,
    /// Header row first when `header` is true. Each cell is a list of spans.
    Table {
        align: Vec<Align>,
        header: bool,
        rows: Vec<Vec<Vec<Span>>>,
    },
}

/// One block of the document, with where it sits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    pub spans: Vec<Span>,
    /// How many lists it is inside.
    pub list_depth: usize,
    /// How many block quotes it is inside.
    pub quote_depth: usize,
    /// The list marker (`•`, `3.`, `☐`, `☑`) on an item's first block.
    pub marker: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
    /// The file had more than [`MAX_BLOCKS`] blocks.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadError {
    NotFound,
    NotAFile,
    TooLarge,
    NotText,
    Denied,
    Other(String),
}

impl ReadError {
    pub fn message(&self) -> String {
        match self {
            ReadError::NotFound => "There is no file at that path.".into(),
            ReadError::NotAFile => "That path is not a file.".into(),
            ReadError::TooLarge => format!(
                "That file is larger than {} MiB, the most the viewer reads.",
                MAX_BYTES / (1024 * 1024)
            ),
            ReadError::NotText => "That file is not UTF-8 text.".into(),
            ReadError::Denied => "This user may not read that file.".into(),
            ReadError::Other(error) => format!("The file could not be read: {error}"),
        }
    }
}

/// A path as a person types it: absolute, or starting with `~`.
pub fn path_from(text: &str, home: &Path) -> Option<PathBuf> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    match text.strip_prefix('~') {
        Some("") => Some(home.to_owned()),
        Some(rest) if rest.starts_with('/') => Some(home.join(rest.trim_start_matches('/'))),
        Some(_) => None,
        None => Path::new(text).is_absolute().then(|| PathBuf::from(text)),
    }
}

/// Reads at most [`MAX_BYTES`] of UTF-8 text from a regular file.
pub fn read(path: &Path) -> Result<String, ReadError> {
    let error = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => ReadError::NotFound,
        std::io::ErrorKind::PermissionDenied => ReadError::Denied,
        _ => ReadError::Other(e.to_string()),
    };
    let meta = std::fs::metadata(path).map_err(error)?;
    if !meta.is_file() {
        return Err(ReadError::NotAFile);
    }
    if meta.len() > MAX_BYTES {
        return Err(ReadError::TooLarge);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(error)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    // The file may have grown since it was measured.
    if bytes.len() as u64 > MAX_BYTES {
        return Err(ReadError::TooLarge);
    }
    String::from_utf8(bytes).map_err(|_| ReadError::NotText)
}

/// One list being built: the next number, or `None` for bullets.
struct List(Option<u64>);

/// One table being built.
struct Table {
    align: Vec<Align>,
    header: bool,
    rows: Vec<Vec<Vec<Span>>>,
}

struct Builder {
    doc: Document,
    style: Style,
    links: Vec<String>,
    lists: Vec<List>,
    quote_depth: usize,
    /// The marker of an item whose first block has not been made yet.
    marker: Option<String>,
    /// The block being filled.
    open: Option<(Kind, Vec<Span>)>,
    table: Option<Table>,
    /// Text of a code block; it ignores inline styles.
    code: Option<(String, String)>,
    /// Inside an image: its alt text is collected as plain text.
    image: usize,
}

impl Builder {
    fn full(&self) -> bool {
        self.doc.blocks.len() >= MAX_BLOCKS
    }

    fn push(&mut self, kind: Kind, spans: Vec<Span>) {
        if self.full() {
            self.doc.truncated = true;
            return;
        }
        self.doc.blocks.push(Block {
            kind,
            spans,
            list_depth: self.lists.len(),
            quote_depth: self.quote_depth,
            marker: self.marker.take(),
        });
    }

    fn start(&mut self, kind: Kind) {
        self.finish();
        self.open = Some((kind, Vec::new()));
    }

    fn finish(&mut self) {
        if let Some((kind, spans)) = self.open.take()
            && !(kind == Kind::Paragraph && spans.iter().all(|s| s.text.trim().is_empty()))
        {
            self.push(kind, spans);
        }
    }

    /// The spans text goes to now: the table cell being built, or the open block (a tight
    /// list item's text has no paragraph of its own, so one is opened for it).
    fn target(&mut self) -> &mut Vec<Span> {
        if let Some(table) = &mut self.table
            && let Some(cell) = table.rows.last_mut().and_then(|row| row.last_mut())
        {
            return cell;
        }
        &mut self
            .open
            .get_or_insert_with(|| (Kind::Paragraph, Vec::new()))
            .1
    }

    fn text(&mut self, text: &str, code: bool) {
        if let Some((_, body)) = &mut self.code {
            body.push_str(text);
            return;
        }
        let mut style = self.style;
        style.code |= code;
        let link = self.links.last().cloned();
        let spans = self.target();
        match spans.last_mut() {
            Some(last) if last.style == style && last.link == link => last.text.push_str(text),
            _ => spans.push(Span {
                text: text.to_owned(),
                style,
                link,
            }),
        }
    }

    fn start_tag(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => self.start(Kind::Paragraph),
            Tag::Heading { level, .. } => self.start(Kind::Heading(heading(level))),
            Tag::BlockQuote(_) => {
                self.finish();
                self.quote_depth += 1;
            }
            Tag::CodeBlock(kind) => {
                self.finish();
                let language = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((language, String::new()));
            }
            Tag::HtmlBlock => self.start(Kind::Code {
                language: String::new(),
            }),
            Tag::List(start) => {
                self.finish();
                self.lists.push(List(start));
            }
            Tag::Item => {
                self.finish();
                let marker = match self.lists.last_mut() {
                    Some(List(Some(n))) => {
                        let marker = format!("{n}.");
                        *n += 1;
                        marker
                    }
                    _ => "•".to_owned(),
                };
                self.marker = Some(marker);
            }
            Tag::Table(align) => {
                self.finish();
                self.table = Some(Table {
                    align: align
                        .into_iter()
                        .map(|a| match a {
                            Alignment::Center => Align::Center,
                            Alignment::Right => Align::Right,
                            Alignment::Left | Alignment::None => Align::Left,
                        })
                        .collect(),
                    header: false,
                    rows: Vec::new(),
                });
            }
            Tag::TableHead => {
                if let Some(table) = &mut self.table {
                    table.header = true;
                    table.rows.push(Vec::new());
                }
            }
            Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(Vec::new());
                }
            }
            Tag::TableCell => {
                if let Some(row) = self.table.as_mut().and_then(|t| t.rows.last_mut()) {
                    row.push(Vec::new());
                }
            }
            Tag::Emphasis => self.style.emphasis = true,
            Tag::Strong => self.style.strong = true,
            Tag::Strikethrough => self.style.strike = true,
            Tag::Link { dest_url, .. } => self.links.push(dest_url.into_string()),
            Tag::Image { .. } => {
                if self.image == 0 {
                    self.text("[image: ", false);
                }
                self.image += 1;
            }
            _ => {}
        }
    }

    fn end_tag(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::HtmlBlock | TagEnd::Item => {
                self.finish()
            }
            TagEnd::BlockQuote(_) => {
                self.finish();
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                if let Some((language, mut body)) = self.code.take() {
                    if body.ends_with('\n') {
                        body.pop();
                    }
                    self.push(
                        Kind::Code { language },
                        vec![Span {
                            text: body,
                            ..Span::default()
                        }],
                    );
                }
            }
            TagEnd::List(_) => {
                self.finish();
                self.lists.pop();
                // An empty item's marker never reached a block.
                self.marker = None;
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.push(
                        Kind::Table {
                            align: table.align,
                            header: table.header,
                            rows: table.rows,
                        },
                        Vec::new(),
                    );
                }
            }
            TagEnd::Emphasis => self.style.emphasis = false,
            TagEnd::Strong => self.style.strong = false,
            TagEnd::Strikethrough => self.style.strike = false,
            TagEnd::Link => {
                self.links.pop();
            }
            TagEnd::Image => {
                self.image = self.image.saturating_sub(1);
                if self.image == 0 {
                    self.text("]", false);
                }
            }
            _ => {}
        }
    }
}

fn heading(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// CommonMark with GitHub's tables, strikethrough and task lists.
pub fn parse(text: &str) -> Document {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let mut b = Builder {
        doc: Document::default(),
        style: Style::default(),
        links: Vec::new(),
        lists: Vec::new(),
        quote_depth: 0,
        marker: None,
        open: None,
        table: None,
        code: None,
        image: 0,
    };
    for event in Parser::new_ext(text, options) {
        if b.full() {
            b.doc.truncated = true;
            break;
        }
        match event {
            Event::Start(tag) => b.start_tag(tag),
            Event::End(tag) => b.end_tag(tag),
            Event::Text(text) => b.text(&text, false),
            Event::Code(text) => b.text(&text, true),
            Event::Html(text) | Event::InlineHtml(text) => b.text(&text, false),
            Event::InlineMath(text) | Event::DisplayMath(text) => b.text(&text, true),
            Event::SoftBreak => b.text(" ", false),
            Event::HardBreak => b.text("\n", false),
            Event::Rule => {
                b.finish();
                b.push(Kind::Rule, Vec::new());
            }
            Event::TaskListMarker(done) => {
                b.marker = Some(if done { "☑" } else { "☐" }.to_owned());
            }
            Event::FootnoteReference(name) => b.text(&format!("[{name}]"), false),
        }
    }
    b.finish();
    b.doc
}
