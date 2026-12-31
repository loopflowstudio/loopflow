use std::collections::HashMap;

use anyhow::{bail, Result};
use scraper::{ElementRef, Html, Selector};
use serde::Serialize;

use super::html::{self, inside_template, Source};

#[derive(Debug, Serialize)]
pub(super) struct Control {
    kind: Kind,
    id: String,
    label: String,
    /// Prefix of the runtime's reply reference, followed by selected values
    /// joined with ", ", or by the answer to a question.
    reference: String,
    options: Vec<OptionRow>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Choice,
    Multiselect,
    Question,
}

impl Kind {
    const ATTRIBUTES: [(Self, &'static str); 3] = [
        (Self::Choice, "data-choice"),
        (Self::Multiselect, "data-multiselect"),
        (Self::Question, "data-question"),
    ];
}

#[derive(Debug, Serialize)]
struct OptionRow {
    value: String,
    label: String,
    /// The value as it appears in a reply. The stored value is kept verbatim.
    reply: String,
}

pub(super) fn extract(document: &Html, source: &Source, path: &str) -> Result<Vec<Control>> {
    let selector = Selector::parse("[data-choice], [data-multiselect], [data-question]")
        .expect("static controls selector");
    let button = Selector::parse("button").expect("static button selector");
    let mut controls = Vec::new();
    let mut picks = HashMap::new();
    let mut replies = HashMap::new();
    for element in document.select(&selector).filter(|e| !inside_template(*e)) {
        for (kind, attribute) in Kind::ATTRIBUTES {
            let Some(id) = element.attr(attribute) else {
                continue;
            };
            let label = element
                .attr("data-label")
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            let reply = one_line(label);

            // The runtime shares a pick by kind and ID. Replies lose both.
            if let Some(first) = picks.insert((attribute, id), element) {
                let repeated_tag =
                    first.value().name() == element.value().name() && !in_example(first);
                bail!(
                    "{} repeats the control on {}. A pick in one selects both. Give each control a distinct id",
                    describe(source, element, attribute, id, usize::from(repeated_tag)),
                    describe(source, first, attribute, id, 0),
                );
            }
            let reference = format!("`{path}` § {reply}: ");
            if let Some((first, attr, key)) = replies.insert(reply, (element, attribute, id)) {
                bail!(
                    "{} and {} both reply as {:?}. Give each control a distinct data-label",
                    describe(source, element, attribute, id, 0),
                    describe(source, first, attr, key, 0),
                    one_line(label),
                );
            }
            let options = match kind {
                Kind::Question => Vec::new(),
                Kind::Choice | Kind::Multiselect => element
                    .select(&button)
                    .filter(|element| !inside_template(*element))
                    .map(option)
                    .collect(),
            };
            controls.push(Control {
                kind,
                id: id.to_owned(),
                label: label.to_owned(),
                reference,
                options,
            });
        }
    }
    Ok(controls)
}

// The compiler scanner skips examples in pre/code. A missing line must
// never suppress a collision found in the rendered DOM.
fn in_example(element: ElementRef<'_>) -> bool {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| matches!(ancestor.value().name(), "pre" | "code"))
}

fn describe(
    source: &Source,
    control: ElementRef<'_>,
    attribute: &str,
    id: &str,
    occurrence: usize,
) -> String {
    let tag = control.value().name();
    let element = format!("<{tag} {attribute}={id:?}>");
    if in_example(control) {
        return element;
    }
    let site = html::tags(source)
        .filter(|t| !t.closing && t.site.name.eq_ignore_ascii_case(tag))
        .filter(|t| {
            t.attribute(attribute)
                .is_some_and(|(_, value)| html::unescape_html_attr(value) == id)
        })
        .nth(occurrence);
    match site {
        Some(t) => format!("line {}: {element}", t.site.line),
        None => element,
    }
}

fn option(button: ElementRef<'_>) -> OptionRow {
    let label = one_line(&button.text().collect::<String>());
    let value = button
        .attr("data-value")
        .filter(|value| !value.is_empty())
        .unwrap_or(&label)
        .to_owned();
    OptionRow {
        reply: one_line(&value),
        label,
        value,
    }
}

/// Match oneLine in the page runtime, including JavaScript's whitespace set.
fn one_line(text: &str) -> String {
    text.split(|ch: char| {
        ch <= '\u{1f}' || (ch.is_whitespace() && ch != '\u{85}') || ch == '\u{feff}'
    })
    .filter(|word| !word.is_empty())
    .collect::<Vec<_>>()
    .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Vec<Control>> {
        extract(
            &Html::parse_fragment(text),
            &Source::authored(text),
            "review.html",
        )
    }

    #[test]
    fn reply_labels_collide_after_html_decoding_and_single_line_formatting() {
        for second in [
            r#"<div data-choice="b" data-label="Retry budget"></div>"#,
            r#"<section DATA-MULTISELECT=b data-label=" Retry&nbsp; &#10;budget "></section>"#,
            r#"<div data-question="Retry budget"></div>"#,
        ] {
            let error = parse(&format!(
                r#"<div data-choice="a" data-label="Retry budget"></div>
{second}"#
            ))
            .unwrap_err()
            .to_string();
            assert!(error.contains(r#"both reply as "Retry budget""#), "{error}");
        }
    }

    #[test]
    fn a_copied_control_reports_the_shared_pick_first() {
        let error = parse("<div data-choice=a></div>\n<section data-choice=a></section>")
            .unwrap_err()
            .to_string();
        assert!(error.contains(r#"line 2: <section data-choice="a"> repeats the control on line 1: <div data-choice="a">"#), "{error}");
    }

    #[test]
    fn one_element_can_emit_two_indistinguishable_replies() {
        let error = parse(r#"<div data-choice="a" data-question="b" data-label="Same"></div>"#)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(r#"line 1: <div data-question="b"> and line 1: <div data-choice="a">"#),
            "{error}"
        );
    }

    #[test]
    fn missing_source_line_does_not_hide_a_live_control() {
        let error = parse("<pre><div data-choice=a></div></pre>\n<div data-choice=a></div>")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(
                r#"line 2: <div data-choice="a"> repeats the control on <div data-choice="a">"#
            ),
            "{error}"
        );
    }

    #[test]
    fn only_live_controls_share_replies_and_each_kind_has_its_own_picks() {
        let controls = parse(
            r#"<!-- <div data-choice=x></div> -->
            <template><div data-choice=x></div></template>
            <div data-choice=x></div>
            <div data-question=x data-label="Why"></div>"#,
        )
        .unwrap();
        assert_eq!(controls.len(), 2);
        assert_eq!(controls[0].reference, "`review.html` § x: ");
        assert_eq!(controls[1].reference, "`review.html` § Why: ");
    }
}
