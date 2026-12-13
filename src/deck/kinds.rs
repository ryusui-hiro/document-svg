//! The page kinds of an approval deck: what each page is for, and a
//! starter page a model can follow.
//!
//! A starter is a valid visual spec for the deck's canvas that uses only
//! the built-in fields (`{{page_title}}`, `{{deck_title}}`, `{{page}}`,
//! `{{pages}}`) and words without numbers, so it passes every check of
//! [`super::check_page`] on any deck. It shows the layout — a title band,
//! the body, a footer with the page number — not the content.

use serde_json::{Value, json};

use super::model::PageKind;

/// What a page of `kind` shows, for the model.
#[must_use]
pub fn guidance(kind: PageKind) -> &'static str {
    match kind {
        PageKind::Purpose => {
            "Why the request is made and what it asks the approvers to decide, in a few short statements."
        }
        PageKind::CurrentState => {
            "How things are now: the problem and the figures that show it, each figure a {{field}}."
        }
        PageKind::Proposal => {
            "The options considered side by side, each with its main figures as {{field}}, and which one is proposed and why."
        }
        PageKind::Cost => {
            "A comparison table: one row per option, one column per cost; every amount is a {{field}}, never typed."
        }
        PageKind::Effect => {
            "What changes if the proposal is approved: before and after, each figure a {{field}}."
        }
        PageKind::Risk => {
            "What could go wrong and how each risk is handled, as a two-column table."
        }
        PageKind::Approval => {
            "What the approvers are asked to decide: the amount, the date and the items, each value a {{field}}."
        }
    }
}

fn card(id: &str, text: &str) -> Value {
    json!({"id": id, "type": "shape", "shape": "rounded_rect", "text": text,
           "style": {"fill": "surface", "stroke": "border", "valign": "top", "align": "start"}})
}

fn cell(id: &str, text: Option<&str>, header: bool) -> Value {
    let mut cell = json!({"id": id, "type": "shape", "shape": "rect",
        "style": {"fill": if header { "primary" } else { "background" }, "stroke": "border",
                  "text_color": if header { "on_primary" } else { "text" }}});
    if let Some(text) = text {
        cell["text"] = json!(text);
    }
    cell
}

/// A starter page of `kind` for a canvas of `width` × `height` with
/// `margin` around the text, as visual spec JSON.
#[must_use]
pub fn starter(kind: PageKind, width: f64, height: f64, margin: f64) -> Value {
    let band = margin + 64.0;
    let top = band + 24.0;
    let footer_y = height - margin - 20.0;
    let bottom = footer_y - 16.0;
    let inner = width - 2.0 * margin;
    let body = bottom - top;
    let mut elements = vec![
        json!({"id": "band", "type": "shape", "shape": "rect", "style": {"fill": "primary", "stroke": "none"}}),
        json!({"id": "title", "type": "text", "text": "{{page_title}}",
               "style": {"font_size": 24, "font_weight": "bold", "text_color": "on_primary", "valign": "middle"}}),
    ];
    let mut placement = serde_json::Map::new();
    placement.insert(
        "band".into(),
        json!({"x": 0, "y": 0, "width": width, "height": band}),
    );
    placement.insert(
        "title".into(),
        json!({"x": margin, "y": margin, "width": inner, "height": 40}),
    );
    let mut row = |ids: &[(&str, &str)], gap: f64, elements: &mut Vec<Value>| {
        let count = ids.len() as f64;
        let each = (inner - gap * (count - 1.0)) / count;
        for (index, (id, text)) in ids.iter().enumerate() {
            elements.push(card(id, text));
            placement.insert(
                (*id).into(),
                json!({"x": margin + index as f64 * (each + gap), "y": top, "width": each, "height": body}),
            );
        }
    };
    match kind {
        PageKind::Purpose => row(
            &[("background", "Background"), ("request", "What we ask")],
            24.0,
            &mut elements,
        ),
        PageKind::CurrentState => row(
            &[
                ("issue-a", "Issue"),
                ("issue-b", "Issue"),
                ("issue-c", "Issue"),
            ],
            24.0,
            &mut elements,
        ),
        PageKind::Proposal => row(
            &[
                ("option-a", "Option A"),
                ("option-b", "Option B"),
                ("option-c", "Option C"),
            ],
            24.0,
            &mut elements,
        ),
        PageKind::Effect => {
            row(
                &[("before", "Before"), ("after", "After")],
                96.0,
                &mut elements,
            );
            elements.push(
                json!({"id": "change", "type": "connector", "from": "before", "to": "after"}),
            );
        }
        PageKind::Approval => row(
            &[
                ("decision", "Decision requested"),
                ("sign-off", "Approvers"),
            ],
            24.0,
            &mut elements,
        ),
        PageKind::Cost | PageKind::Risk => {
            let columns: &[&str] = if kind == PageKind::Cost {
                &["Option", "Initial cost", "Running cost", "Total"]
            } else {
                &["Risk", "Response"]
            };
            let rows = 3;
            let cell_width = inner / columns.len() as f64;
            let cell_height = (body / (rows as f64 + 1.0)).min(56.0);
            let mut children = Vec::new();
            for (column, name) in columns.iter().enumerate() {
                children.push(cell(&format!("head-{}", column + 1), Some(name), true));
            }
            for row in 1..=rows {
                for column in 1..=columns.len() {
                    children.push(cell(&format!("cell-{row}-{column}"), None, false));
                }
            }
            for child in &children {
                if let Some(id) = child["id"].as_str() {
                    placement.insert(
                        id.into(),
                        json!({"width": cell_width, "height": cell_height}),
                    );
                }
            }
            elements.push(json!({"id": "table", "type": "group", "children": children}));
            placement.insert(
                "table".into(),
                json!({"x": margin, "y": top,
                       "layout": {"direction": "grid", "columns": columns.len(), "gap": 0, "padding": 0}}),
            );
        }
    }
    elements.push(
        json!({"id": "footer", "type": "text", "text": "{{deck_title}}",
                         "style": {"font_size": 12, "text_color": "muted"}}),
    );
    elements.push(
        json!({"id": "page-number", "type": "text", "text": "{{page}} / {{pages}}",
                         "style": {"font_size": 12, "text_color": "muted", "align": "end"}}),
    );
    placement.insert(
        "footer".into(),
        json!({"x": margin, "y": footer_y, "width": inner / 2.0, "height": 20}),
    );
    placement.insert(
        "page-number".into(),
        json!({"x": width / 2.0, "y": footer_y, "width": inner / 2.0, "height": 20}),
    );
    json!({
        "version": "1.0",
        "canvas": {"width": width, "height": height},
        "elements": elements,
        "placement": placement,
    })
}
