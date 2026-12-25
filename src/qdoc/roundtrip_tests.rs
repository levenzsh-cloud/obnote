//! ObNote's own round-trip fidelity tests for the ported engine (the
//! upstream in-file tests came along with their files; these pin the
//! pilot's contract): parse -> serialize -> parse is semantically
//! equal, unknown elements survive verbatim, and saving an unedited
//! document loses nothing.

use super::docxml::{parse, serialize};
use super::model::{same_but_ids, BlockKind, Document};

fn assert_semantically_equal(a: &Document, b: &Document) {
    assert_eq!(a.title, b.title, "title");
    assert_eq!(a.icon, b.icon, "icon");
    assert_eq!(a.cover, b.cover, "cover");
    assert_eq!(a.props, b.props, "props");
    assert_eq!(a.comments, b.comments, "comments");
    assert_eq!(a.blocks.len(), b.blocks.len(), "block count");
    for (x, y) in a.blocks.iter().zip(&b.blocks) {
        assert!(same_but_ids(x, y), "block differs:\n{x:?}\nvs\n{y:?}");
    }
}

/// Headings, lists, todos, quote, code, table, plus elements this
/// engine does not know: the unknown ones must come back verbatim.
const SAMPLE: &str = "\
<title icon=\"\u{1f4d8}\">往返保真</title>\n\
<h1>一级标题</h1>\n\
<h2>二级 <b>加粗</b></h2>\n\
<p>普通段落 <a href=\"https://a.com/?x=1&amp;y=2\">链接</a> 与 <code>code</code></p>\n\
<ul>\n  <li>无序一</li>\n  <li>无序二\n    <ul>\n      <li>嵌套</li>\n    </ul>\n  </li>\n</ul>\n\
<ol>\n  <li>有序一</li>\n  <li>有序二</li>\n</ol>\n\
<checkbox done=\"true\">已完成</checkbox>\n\
<checkbox done=\"false\">未完成</checkbox>\n\
<blockquote>\n  <p>引用里的话</p>\n</blockquote>\n\
<pre lang=\"rust\"><code>fn main() {\n    println!(\"hi &lt;&amp;&gt;\");\n}</code></pre>\n\
<table><colgroup><col width=\"120\"/><col width=\"80\"/></colgroup><tbody><tr><td><p>甲</p></td><td><p><b>乙</b></p></td></tr><tr><td><p>丙</p></td><td><p></p></td></tr></tbody></table>\n\
<sheet token=\"shtcnXYZ\" sheet-id=\"0\"/>\n\
<future-block data-x=\"1\" custom=\"保留我\"><inner a=\"b\">未知内容 &amp; 实体</inner></future-block>\n\
<p>结尾段落</p>\n";

#[test]
fn sample_round_trips_semantically() {
    let doc = parse(SAMPLE).unwrap();
    let saved = serialize(&doc);
    let again = parse(&saved).unwrap();
    assert_semantically_equal(&doc, &again);
    // And the saved form is a fixed point: saving again changes nothing.
    assert_eq!(serialize(&again), saved);
}

#[test]
fn unknown_elements_survive_verbatim() {
    let doc = parse(SAMPLE).unwrap();
    let raw: Vec<&str> = doc
        .blocks
        .iter()
        .filter_map(|b| match &b.kind {
            BlockKind::Raw { xml, .. } => Some(xml.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(raw.len(), 2, "sheet + future-block stay Raw: {raw:?}");
    let saved = serialize(&doc);
    assert!(
        saved.contains("<sheet token=\"shtcnXYZ\" sheet-id=\"0\"/>"),
        "{saved}"
    );
    assert!(
        saved.contains("<future-block data-x=\"1\" custom=\"保留我\"><inner a=\"b\">未知内容 &amp; 实体</inner></future-block>"),
        "{saved}"
    );
    // Still Raw, still verbatim, after a second round trip.
    let again = parse(&saved).unwrap();
    assert_eq!(serialize(&again), saved);
}

#[test]
fn unedited_save_loses_nothing() {
    // A canonical document (the upstream all-blocks fixture, which the
    // in-file test already round-trips) plus our sample: every piece of
    // visible text is still there after parse -> serialize -> parse.
    for src in [SAMPLE, include_str!("fixtures/all-blocks.xml")] {
        let doc = parse(src).unwrap();
        let again = parse(&serialize(&doc)).unwrap();
        assert_eq!(again.plain_text(), doc.plain_text());
        assert_semantically_equal(&doc, &again);
    }
}

#[test]
fn board_scene_and_datatable_and_comments_round_trip() {
    // The degraded neighbours: a board's scene JSON is kept verbatim
    // (not re-serialized), a datatable keeps its TableRef, and comment
    // threads with anchors survive untouched.
    let scene = "{\"elements\":[{\"id\":\"a\",\"type\":\"text\",\"originalText\":\"画板字\",\"isDeleted\":false},{\"id\":\"b\",\"type\":\"rectangle\",\"isDeleted\":true}],\"files\":{},\"appState\":{\"viewBackgroundColor\":\"#fff\"}}";
    let src = format!(
        "<title>T</title>\n<p>评论 <span comment-ids=\"ctext00000001\">锚点文字</span> 之后</p>\n<comments>\n  <comment id=\"ctext00000001\" quote=\"锚点文字\">\n    <reply id=\"r000000000001\" author=\"李雷\" at=\"2026-12-06T09:00:00.000Z\">说得对</reply>\n    <reaction reply=\"r000000000001\" emoji=\"👍\" by=\"韩梅梅\"/>\n  </comment>\n</comments>\n<whiteboard type=\"excalidraw\" height=\"300\">{}</whiteboard>\n<datatable src=\".assets/t.sqlite\" table=\"任务\" view=\"看板\" height=\"420\"/>\n<whiteboard type=\"blank\"/>\n",
        scene.replace('&', "&amp;")
    );
    let doc = parse(&src).unwrap();
    let board = doc.blocks.iter().find_map(|b| match &b.kind {
        BlockKind::Board(bd) => Some(bd),
        _ => None,
    });
    let board = board.expect("excalidraw board parses as Board");
    assert_eq!(board.elements.len(), 1, "deleted element not counted");
    assert_eq!(board.height, 300.);
    assert_eq!(board.plain_text(), "画板字");
    let saved = serialize(&doc);
    assert!(
        saved.contains(scene),
        "scene verbatim in saved form:\n{saved}"
    );
    assert!(
        saved.contains(
            "<datatable src=\".assets/t.sqlite\" table=\"任务\" view=\"看板\" height=\"420\"/>"
        ),
        "{saved}"
    );
    assert!(
        saved.contains("<whiteboard type=\"blank\"/>"),
        "feishu blank board stays Raw:\n{saved}"
    );
    assert_eq!(doc.comments.len(), 1);
    assert_eq!(doc.comments[0].replies[0].reactions.len(), 1);
    let again = parse(&saved).unwrap();
    assert_semantically_equal(&doc, &again);
    assert_eq!(serialize(&again), saved);
}

#[test]
fn datatable_unknown_attrs_round_trip() {
    // A newer tool's datatable attributes must survive our save.
    let src = "<title>T</title>\n<datatable src=\"项目/项目管理.sqlite\" table=\"项目管理\" view=\"表格\" height=\"320\" data-future=\"x&amp;y\" custom-flag=\"1\"/>\n";
    let doc = parse(src).unwrap();
    let saved = serialize(&doc);
    assert!(saved.contains("data-future=\"x&amp;y\""), "{saved}");
    assert!(saved.contains("custom-flag=\"1\""), "{saved}");
    let again = parse(&saved).unwrap();
    assert_semantically_equal(&doc, &again);
    assert_eq!(serialize(&again), saved, "serialize is a fixed point");
}
