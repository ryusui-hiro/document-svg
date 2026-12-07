//! Cell comments (notes), and the list of them Excel prints after a sheet
//! whose page setup says `cellComments="atEnd"`.

use quick_xml::Reader;
use quick_xml::events::Event;

use crate::error::{Error, Result};
use crate::ir::{IDENTITY, Node, Page, SourceMeta, Stroke, TextAnchor, TextRun};
use crate::ooxml::{attribute, decode_xml_reference, local_name};

/// One comment: the cell it belongs to, who wrote it and what it says.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct CellComment {
    pub reference: String,
    pub row: usize,
    pub column: usize,
    pub author: String,
    pub text: String,
}

/// Read `xl/comments*.xml`, in sheet order: row by row, left to right.
pub(super) fn parse_comments(
    xml: &[u8],
    parse_cell: impl Fn(&str) -> Option<(usize, usize)>,
    max_events: usize,
) -> Result<Vec<CellComment>> {
    let mut reader = Reader::from_reader(xml);
    let mut buffer = Vec::new();
    let mut authors = Vec::<String>::new();
    let mut comments = Vec::new();
    let mut current = None::<(CellComment, usize)>;
    let mut in_author = false;
    let mut in_text = false;
    // Phonetic guides (`rPh`) are not part of the comment's text.
    let mut in_phonetic = false;
    let mut text = String::new();
    let mut events = 0usize;
    loop {
        events += 1;
        if events > max_events {
            return Err(Error::LimitExceeded(format!(
                "comments XML exceeds {max_events} events"
            )));
        }
        match reader.read_event_into(&mut buffer)? {
            Event::Start(start) => match local_name(start.name().as_ref()) {
                b"author" => {
                    in_author = true;
                    text.clear();
                }
                b"comment" => {
                    let reference = attribute(&start, b"ref").unwrap_or_default();
                    let (row, column) = parse_cell(&reference).unwrap_or((0, 0));
                    let author = attribute(&start, b"authorId")
                        .and_then(|id| id.parse::<usize>().ok())
                        .unwrap_or(usize::MAX);
                    current = Some((
                        CellComment {
                            reference,
                            row,
                            column,
                            ..CellComment::default()
                        },
                        author,
                    ));
                }
                b"rPh" => in_phonetic = true,
                b"t" if current.is_some() && !in_phonetic => in_text = true,
                _ => {}
            },
            Event::Text(value) if in_author || in_text => {
                let value = value.decode().map_err(|error| {
                    Error::InvalidInput(format!("invalid comment text: {error}"))
                })?;
                if in_author {
                    text.push_str(&value);
                } else if let Some((comment, _)) = current.as_mut() {
                    comment.text.push_str(&value);
                }
            }
            Event::GeneralRef(reference) if in_author || in_text => {
                let value = decode_xml_reference(&reference, "comment text")?;
                if in_author {
                    text.push_str(&value);
                } else if let Some((comment, _)) = current.as_mut() {
                    comment.text.push_str(&value);
                }
            }
            Event::End(end) => match local_name(end.name().as_ref()) {
                b"author" => {
                    in_author = false;
                    authors.push(std::mem::take(&mut text));
                }
                b"t" => in_text = false,
                b"rPh" => in_phonetic = false,
                b"comment" => {
                    if let Some((mut comment, author)) = current.take() {
                        comment.author = authors.get(author).cloned().unwrap_or_default();
                        // Excel starts a note's text with "Author:" in bold
                        // when it writes one; the list prints the author
                        // separately, so that prefix is not repeated.
                        let prefix = format!("{}:", comment.author);
                        if !comment.author.is_empty()
                            && let Some(rest) = comment.text.strip_prefix(&prefix)
                        {
                            comment.text = rest.trim_start_matches(['\n', '\r']).to_string();
                        }
                        comments.push(comment);
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    comments.sort_by_key(|comment| (comment.row, comment.column));
    Ok(comments)
}

/// The paper and margins the comment pages are printed with.
pub(super) struct CommentPaper {
    pub width: f64,
    pub height: f64,
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
    pub font_family: String,
    pub font_size: f64,
}

/// Lay the comments out as Excel prints them at the end of a sheet: for
/// each one, `Cell:` with its address and `Comment:` with the author and
/// the text, a blank line between them. Returns one page per sheet of
/// paper, numbered from `first_number`.
pub(super) fn comment_pages(
    sheet_name: &str,
    comments: &[CellComment],
    paper: &CommentPaper,
    first_number: usize,
    wrap: impl Fn(&str, f64, f64) -> Vec<String>,
) -> Vec<Page> {
    let size = paper.font_size;
    let line_height = size * 1.3;
    let label_width = size * 5.5;
    let text_width = (paper.width - paper.left - paper.right - label_width).max(size * 4.0);
    // Each comment as (label, lines), the label printed beside the first.
    let mut blocks = Vec::new();
    for comment in comments {
        let mut lines = vec![(String::from("Cell:"), comment.reference.clone())];
        let body = if comment.author.is_empty() {
            comment.text.clone()
        } else {
            format!("{}:\n{}", comment.author, comment.text)
        };
        for (index, line) in wrap(body.trim_end(), size, text_width)
            .into_iter()
            .enumerate()
        {
            let label = if index == 0 { "Comment:" } else { "" };
            lines.push((label.to_string(), line));
        }
        blocks.push(lines);
    }
    let bottom = paper.height - paper.bottom;
    let mut pages = Vec::new();
    let mut page = None::<Page>;
    let mut y = paper.top;
    for (block_index, block) in blocks.iter().enumerate() {
        let block_height = block.len() as f64 * line_height;
        let fits = y + block_height <= bottom;
        if page.is_none() || (!fits && y > paper.top) {
            if let Some(full) = page.take() {
                pages.push(full);
            }
            let mut fresh = Page::new(
                first_number + pages.len(),
                paper.width,
                paper.height,
                "xlsx",
            );
            fresh.title = format!("{sheet_name} comments");
            fresh.description = format!("Comments on {sheet_name}");
            page = Some(fresh);
            y = paper.top;
        }
        let Some(page) = page.as_mut() else { break };
        for (line_index, (label, text)) in block.iter().enumerate() {
            let baseline = y + line_height * (line_index as f64 + 1.0) - (line_height - size) / 2.0;
            let id = format!("comment-{}-{line_index}", block_index + 1);
            if !label.is_empty() {
                page.nodes.push(text_node(
                    format!("{id}-label"),
                    paper.left,
                    baseline,
                    label,
                    paper,
                    &comments[block_index].reference,
                ));
            }
            page.nodes.push(text_node(
                id,
                paper.left + label_width,
                baseline,
                text,
                paper,
                &comments[block_index].reference,
            ));
        }
        y += block_height + line_height;
    }
    pages.extend(page);
    pages
}

fn text_node(id: String, x: f64, y: f64, text: &str, paper: &CommentPaper, cell: &str) -> Node {
    Node::Text {
        id,
        x,
        y,
        runs: vec![TextRun {
            text: text.to_string(),
            font_family: paper.font_family.clone(),
            font_size: paper.font_size,
            ..TextRun::default()
        }],
        anchor: TextAnchor::Start,
        transform: IDENTITY,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id: None,
        meta: SourceMeta {
            kind: "cell-comment".into(),
            source_id: cell.to_string(),
            ..SourceMeta::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(reference: &str) -> Option<(usize, usize)> {
        let column = reference.chars().next()? as usize - 'A' as usize + 1;
        Some((reference[1..].parse().ok()?, column))
    }

    #[test]
    fn reads_comments_in_sheet_order_without_the_author_prefix() {
        let xml = br#"<comments><authors><author>Kim</author><author>Lee</author></authors><commentList><comment ref="C3" authorId="1"><text><r><rPr><b/></rPr><t>Lee:</t></r><r><t xml:space="preserve">
Check &amp; confirm</t></r><rPh><t>ignored</t></rPh></text></comment><comment ref="B2" authorId="0"><text><t>First</t></text></comment></commentList></comments>"#;
        let comments = parse_comments(xml, cell, 1_000).unwrap();
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0].reference, "B2");
        assert_eq!(comments[0].author, "Kim");
        assert_eq!(comments[1].text, "Check & confirm");
        assert_eq!(comments[1].author, "Lee");
    }
}
