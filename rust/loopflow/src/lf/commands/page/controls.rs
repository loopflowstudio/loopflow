use scraper::{ElementRef, Html, Selector};
use serde::Serialize;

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

pub(super) fn extract(body: &str, path: &str) -> Vec<Control> {
    let document = Html::parse_fragment(body);
    let controls = Selector::parse("[data-choice], [data-multiselect], [data-question]")
        .expect("static controls selector");
    let button = Selector::parse("button").expect("static button selector");
    document
        .select(&controls)
        .filter(|element| !inside_template(*element))
        .flat_map(|element| {
            let button = &button;
            Kind::ATTRIBUTES
                .into_iter()
                .filter_map(move |(kind, attribute)| {
                    let id = element.attr(attribute)?;
                    let label = element
                        .attr("data-label")
                        .filter(|label| !label.is_empty())
                        .unwrap_or(id);
                    let options = match kind {
                        Kind::Question => Vec::new(),
                        Kind::Choice | Kind::Multiselect => element
                            .select(button)
                            .filter(|element| !inside_template(*element))
                            .map(option)
                            .collect(),
                    };
                    Some(Control {
                        kind,
                        id: id.to_owned(),
                        label: label.to_owned(),
                        reference: format!("`{path}` § {}: ", one_line(label)),
                        options,
                    })
                })
        })
        .collect()
}

fn inside_template(element: ElementRef<'_>) -> bool {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .any(|ancestor| ancestor.value().name() == "template")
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
