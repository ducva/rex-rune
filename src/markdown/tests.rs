use super::*;

fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

#[test]
fn headings_paragraphs_and_styles() {
    let doc = parse("# Title\n\nSome **bold** and *it* `code` ~~gone~~.\n");
    assert_eq!(doc.blocks.len(), 2);
    assert_eq!(doc.blocks[0].kind, Kind::Heading(1));
    assert_eq!(plain(&doc.blocks[0].spans), "Title");
    let spans = &doc.blocks[1].spans;
    assert_eq!(plain(spans), "Some bold and it code gone.");
    let style = |t: &str| spans.iter().find(|s| s.text == t).unwrap().style;
    assert!(style("bold").strong);
    assert!(style("it").emphasis);
    assert!(style("code").code);
    assert!(style("gone").strike);
    assert!(!doc.truncated);
}

#[test]
fn links_carry_their_destination_only() {
    let doc = parse("See [the site](https://example.com) now.");
    let link = doc.blocks[0]
        .spans
        .iter()
        .find(|s| s.text == "the site")
        .unwrap();
    assert_eq!(link.link.as_deref(), Some("https://example.com"));
    assert!(
        doc.blocks[0]
            .spans
            .iter()
            .filter(|s| s.link.is_some())
            .count()
            == 1
    );
}

#[test]
fn lists_number_nest_and_mark_tasks() {
    let doc = parse("3. one\n4. two\n   - inner\n\n- [x] done\n- [ ] todo\n");
    let markers: Vec<_> = doc
        .blocks
        .iter()
        .map(|b| (b.marker.clone(), b.list_depth, plain(&b.spans)))
        .collect();
    assert_eq!(
        markers,
        vec![
            (Some("3.".into()), 1, "one".into()),
            (Some("4.".into()), 1, "two".into()),
            (Some("•".into()), 2, "inner".into()),
            (Some("☑".into()), 1, "done".into()),
            (Some("☐".into()), 1, "todo".into()),
        ]
    );
}

#[test]
fn code_blocks_keep_lines_and_ignore_markup() {
    let doc = parse("```rust\nfn main() {\n    **x**\n}\n```\n");
    assert_eq!(doc.blocks.len(), 1);
    assert_eq!(
        doc.blocks[0].kind,
        Kind::Code {
            language: "rust".into()
        }
    );
    assert_eq!(plain(&doc.blocks[0].spans), "fn main() {\n    **x**\n}");
}

#[test]
fn quotes_rules_tables_html_and_images() {
    let doc = parse(
        "> quoted\n\n---\n\n| a | b |\n|:-:|--:|\n| 1 | **2** |\n\n<div>raw</div>\n\n![alt text](x.png)\n",
    );
    assert_eq!(doc.blocks[0].quote_depth, 1);
    assert_eq!(plain(&doc.blocks[0].spans), "quoted");
    assert_eq!(doc.blocks[1].kind, Kind::Rule);
    let Kind::Table {
        align,
        header,
        rows,
    } = &doc.blocks[2].kind
    else {
        panic!("{:?}", doc.blocks[2]);
    };
    assert_eq!(align, &[Align::Center, Align::Right]);
    assert!(header);
    assert_eq!(rows.len(), 2);
    assert_eq!(plain(&rows[1][1]), "2");
    assert!(rows[1][1][0].style.strong);
    // Raw HTML is text, never markup.
    assert!(plain(&doc.blocks[3].spans).contains("<div>raw</div>"));
    assert_eq!(plain(&doc.blocks[4].spans), "[image: alt text]");
}

#[test]
fn long_documents_are_cut() {
    let text = "para\n\n".repeat(MAX_BLOCKS + 10);
    let doc = parse(&text);
    assert_eq!(doc.blocks.len(), MAX_BLOCKS);
    assert!(doc.truncated);
}

#[test]
fn paths_must_be_absolute_or_home() {
    let home = Path::new("/home/me");
    assert_eq!(path_from("~", home), Some(PathBuf::from("/home/me")));
    assert_eq!(
        path_from(" ~/a.md ", home),
        Some(PathBuf::from("/home/me/a.md"))
    );
    assert_eq!(path_from("/x/y.md", home), Some(PathBuf::from("/x/y.md")));
    assert_eq!(path_from("rel.md", home), None);
    assert_eq!(path_from("~other/a.md", home), None);
    assert_eq!(path_from("", home), None);
    assert_eq!(path_from("/a\n.md", home), None);
}

#[test]
fn reading_refuses_what_is_not_bounded_text() {
    // A folder of this test's own under TMPDIR, made exclusively and removed on drop.
    let temp = tempfile::Builder::new()
        .prefix("rex-markdown-")
        .tempdir()
        .unwrap();
    let file = temp.path().join("a.md");
    std::fs::write(&file, "# hi\n").unwrap();
    assert_eq!(read(&file).unwrap(), "# hi\n");
    assert_eq!(
        read(&temp.path().join("missing.md")),
        Err(ReadError::NotFound)
    );
    assert_eq!(read(temp.path()), Err(ReadError::NotAFile));
    let binary = temp.path().join("b.md");
    std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(read(&binary), Err(ReadError::NotText));
    let big = temp.path().join("big.md");
    std::fs::write(&big, vec![b'a'; MAX_BYTES as usize + 1]).unwrap();
    assert_eq!(read(&big), Err(ReadError::TooLarge));
    let exact = temp.path().join("exact.md");
    std::fs::write(&exact, vec![b'a'; MAX_BYTES as usize]).unwrap();
    assert_eq!(read(&exact).unwrap().len(), MAX_BYTES as usize);
}
