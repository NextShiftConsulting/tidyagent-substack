//! Markdown → ProseMirror/TipTap JSON doc for `draft_body`.
//!
//! Node vocabulary follows prosemirror-schema-basic naming (what the
//! maintained Substack clients emit server-side): `paragraph`, `heading`,
//! `bullet_list`, `ordered_list`, `list_item`, `blockquote`, `code_block`,
//! `horizontal_rule`, `hard_break`; marks `strong`, `em`, `link`, `code`,
//! `strike`. Substack may normalize names on ingest — `drafts get <id>`
//! shows the normalized form, so schema drift is observable, not silent.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Parser, Tag, TagEnd};
use serde_json::{Value, json};

struct Frame {
    node: Value,
}

impl Frame {
    fn new(typ: &str) -> Self {
        Self {
            node: json!({"type": typ, "content": []}),
        }
    }
    fn with_attrs(typ: &str, attrs: Value) -> Self {
        Self {
            node: json!({"type": typ, "attrs": attrs, "content": []}),
        }
    }
}

fn content_of(stack: &mut [Frame]) -> &mut Vec<Value> {
    stack
        .last_mut()
        .unwrap()
        .node
        .pointer_mut("/content")
        .unwrap()
        .as_array_mut()
        .unwrap()
}

fn push_inline(stack: &mut [Frame], node: Value) {
    content_of(stack).push(node);
}

fn push_text(stack: &mut [Frame], marks: &[Value], text: &str, extra: Option<Value>) {
    let mut m = marks.to_vec();
    if let Some(e) = extra {
        m.push(e);
    }
    let mut node = json!({"type": "text", "text": text});
    if !m.is_empty() {
        node["marks"] = Value::Array(m);
    }
    push_inline(stack, node);
}

/// Convert Markdown to a ProseMirror doc. Lossy by design: tables flatten
/// to paragraphs, images degrade to a captioned link paragraph, footnote
/// refs render as text. Good enough for drafted posts; refine per real
/// ingest feedback (see `drafts get`).
pub fn markdown_to_doc(md: &str) -> Value {
    let mut stack: Vec<Frame> = vec![Frame::new("doc")];
    let mut marks: Vec<Value> = Vec::new();

    for ev in Parser::new(md) {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => stack.push(Frame::new("paragraph")),
                Tag::Heading { level, .. } => {
                    let lvl = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    stack.push(Frame::with_attrs("heading", json!({"level": lvl})));
                }
                Tag::BlockQuote(_) => stack.push(Frame::new("blockquote")),
                Tag::CodeBlock(kind) => {
                    let attrs = match kind {
                        CodeBlockKind::Fenced(lang) if !lang.is_empty() => {
                            json!({"language": lang.to_string()})
                        }
                        _ => json!({}),
                    };
                    stack.push(Frame::with_attrs("code_block", attrs));
                }
                Tag::List(None) => stack.push(Frame::new("bullet_list")),
                Tag::List(Some(start)) => {
                    stack.push(Frame::with_attrs("ordered_list", json!({"start": start})))
                }
                Tag::Item => stack.push(Frame::new("list_item")),
                Tag::Emphasis => marks.push(json!({"type": "em"})),
                Tag::Strong => marks.push(json!({"type": "strong"})),
                Tag::Strikethrough => marks.push(json!({"type": "strike"})),
                Tag::Link { dest_url, .. } => {
                    marks.push(json!({"type": "link", "attrs": {"href": dest_url.to_string()}}))
                }
                Tag::Image {
                    dest_url, title, ..
                } => {
                    // No upload here — degrade to a captioned-looking
                    // paragraph linking the source URL.
                    stack.push(Frame::new("paragraph"));
                    push_text(
                        &mut stack,
                        &marks,
                        &format!("[image: {title}]"),
                        Some(json!({"type": "link", "attrs": {"href": dest_url.to_string()}})),
                    );
                    let f = stack.pop().unwrap();
                    push_inline(&mut stack, f.node);
                }
                _ => {} // tables/metadata/etc: let inner text flow through
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::BlockQuote(_)
                | TagEnd::CodeBlock
                | TagEnd::List(_)
                | TagEnd::Item => {
                    let f = stack.pop().unwrap();
                    push_inline(&mut stack, f.node);
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link => {
                    marks.pop();
                }
                _ => {}
            },
            Event::Text(t) => push_text(&mut stack, &marks, &t, None),
            Event::Code(t) => push_text(&mut stack, &marks, &t, Some(json!({"type": "code"}))),
            Event::SoftBreak => push_text(&mut stack, &marks, " ", None),
            Event::HardBreak => push_inline(&mut stack, json!({"type": "hard_break"})),
            Event::Rule => push_inline(&mut stack, json!({"type": "horizontal_rule"})),
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                push_text(&mut stack, &marks, &t, Some(json!({"type": "code"})))
            }
            _ => {}
        }
    }

    stack.pop().unwrap().node
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn paragraph_and_marks() {
        let doc = markdown_to_doc("hello **bold** *em* [x](https://a.b)");
        let p = &doc["content"][0];
        assert_eq!(p["type"], "paragraph");
        let texts = p["content"].as_array().unwrap();
        assert_eq!(texts[0]["text"], "hello ");
        let bold = &texts[1];
        assert_eq!(bold["text"], "bold");
        assert!(
            bold["marks"]
                .as_array()
                .unwrap()
                .contains(&json!({"type":"strong"}))
        );
        let link = texts.iter().find(|t| t["text"] == "x").unwrap();
        assert_eq!(link["marks"][0]["attrs"]["href"], "https://a.b");
    }

    #[test]
    fn heading_and_lists() {
        let doc = markdown_to_doc("## Title\n\n- one\n- two");
        let h = &doc["content"][0];
        assert_eq!(h["type"], "heading");
        assert_eq!(h["attrs"]["level"], 2);
        let list = &doc["content"][1];
        assert_eq!(list["type"], "bullet_list");
        assert_eq!(list["content"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn code_block_keeps_verbatim() {
        let doc = markdown_to_doc("```\nfn main() {}\n```");
        let cb = &doc["content"][0];
        assert_eq!(cb["type"], "code_block");
        assert_eq!(cb["content"][0]["text"], "fn main() {}\n");
    }

    #[test]
    fn doc_root_shape() {
        let doc = markdown_to_doc("hi");
        assert_eq!(doc["type"], "doc");
        assert!(doc["content"].is_array());
    }
}
