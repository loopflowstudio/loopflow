use std::collections::HashMap;

use serde_json::Value;

use super::super::html::Source;

fn expand(source: &str) -> anyhow::Result<String> {
    super::expand_and_check_panels(&Source::authored(source))
}

fn source(nodes: &[&str], tiers: &[&str], edges: &[(&str, &str)]) -> String {
    let mut source = "<h1>Architecture</h1>\n<lf-map>\n".to_owned();
    for node in nodes {
        source.push_str(&format!(r#"<lf-node key="{node}" title="{node}"/>"#));
        source.push('\n');
    }
    for tier in tiers {
        source.push_str(&format!("<lf-tier>{tier}</lf-tier>\n"));
    }
    for (from, to) in edges {
        source.push_str(&format!(r#"<lf-edge from="{from}" to="{to}"/>"#));
        source.push('\n');
    }
    source.push_str("</lf-map>\n");
    for node in nodes {
        source.push_str(&format!(
            r#"<section data-panel="node:{node}">{node}</section>"#
        ));
        source.push('\n');
    }
    source
}

fn route_data(output: &str) -> impl Iterator<Item = Vec<Value>> + '_ {
    output
        .split("data-lf-edges='")
        .skip(1)
        .map(|tail| serde_json::from_str(tail.split_once('\'').unwrap().0).unwrap())
}

#[test]
fn renders_loopflow_and_manabot_with_crossing_free_wires_in_each_arrangement() {
    let examples = [
        (
            &["work", "session", "run", "surfaces", "config"][..],
            &[
                ("core", &["work session", "run", "surfaces config"][..]),
                ("ux", &["surfaces", "config run", "session work"][..]),
            ],
            &[
                ("work", "session"),
                ("work", "run"),
                ("session", "run"),
                ("work", "surfaces"),
                ("run", "surfaces"),
                ("run", "config"),
                ("session", "config"),
            ][..],
        ),
        (
            &["training", "eval", "scene", "academy", "managym"][..],
            &[
                ("core", &["managym", "scene academy", "training eval"][..]),
                ("ux", &["training eval", "scene academy", "managym"][..]),
            ],
            &[
                ("training", "scene"),
                ("eval", "scene"),
                ("eval", "managym"),
                ("scene", "managym"),
                ("academy", "managym"),
                ("academy", "scene"),
            ][..],
        ),
    ];

    for (nodes, arrangements, edges) in examples {
        for (_, tiers) in arrangements {
            let output = expand(&source(nodes, tiers, edges)).unwrap();
            assert_eq!(output.matches("class=\"lf-map-node\"").count(), nodes.len());
            assert!(!output.contains("<lf-map>") && !output.contains("lens"));
            let routes: Vec<_> = route_data(&output).collect();
            assert_eq!(routes.len(), 1);
            assert_eq!(routes[0].len(), edges.len());
            assert_clear(tiers, &routes[0]);
        }
    }
}

#[test]
fn routes_overlapping_elbows_and_nested_gutters() {
    let tiers = ["a b", "c d e", "f g", "h i", "j k"];
    let nodes: Vec<_> = tiers
        .iter()
        .flat_map(|tier| tier.split_whitespace())
        .collect();
    let page = source(
        &nodes,
        &tiers,
        &[
            ("a", "d"),
            ("b", "e"),
            ("a", "j"),
            ("c", "h"),
            ("h", "j"),
            ("b", "i"),
        ],
    );
    let output = expand(&page).unwrap();
    let wires = route_data(&output).next().unwrap();
    assert_eq!(wires[0]["track"], 1);
    assert_eq!(wires[1]["track"], 0);
    assert_eq!(wires[2]["side"], "left");
    assert_eq!(wires[2]["lane"], 1);
    assert_eq!(wires[3]["lane"], 0);
    assert_eq!(wires[5]["side"], "right");
    assert_clear(&tiers, &wires);
}

#[test]
fn backtracks_to_route_a_flexible_gutter_edge_on_the_other_side() {
    let tiers = ["a", "b x", "c", "d y"];
    let page = source(
        &["a", "b", "x", "c", "d", "y"],
        &tiers,
        &[("a", "c"), ("b", "d")],
    );
    let output = expand(&page).unwrap();
    let wires = route_data(&output).next().unwrap();
    assert_eq!(wires[0]["side"], "right");
    assert_eq!(wires[1]["side"], "left");
    assert_clear(&tiers, &wires);
}

type Point = (f64, f64);

fn assert_clear(tiers: &[&str], wires: &[Value]) {
    let mut positions = HashMap::new();
    let mut columns = 0;
    for (tier, keys) in tiers.iter().enumerate() {
        for (column, key) in keys.split_whitespace().enumerate() {
            positions.insert(key, (tier, column));
            columns = columns.max(column + 1);
        }
    }
    let port = |port: &Value| {
        let (tier, column) = positions[port["node"].as_str().unwrap()];
        let x = column as f64 * 140.0;
        let y = tier as f64 * 120.0;
        let fraction =
            (port["index"].as_f64().unwrap() + 1.0) / (port["count"].as_f64().unwrap() + 1.0);
        match port["side"].as_str().unwrap() {
            "left" => (x, y + 80.0 * fraction),
            "right" => (x + 100.0, y + 80.0 * fraction),
            "top" => (x + 100.0 * fraction, y),
            "bottom" => (x + 100.0 * fraction, y + 80.0),
            side => panic!("unknown port side {side}"),
        }
    };

    let polylines: Vec<_> = wires
        .iter()
        .map(|wire| {
            let (a, b) = (port(&wire["start"]), port(&wire["end"]));
            match wire["kind"].as_str().unwrap() {
                "same" => vec![a, b],
                "adjacent" => {
                    let fraction = (wire["track"].as_f64().unwrap() + 1.0)
                        / (wire["tracks"].as_f64().unwrap() + 1.0);
                    let y = a.1 + (b.1 - a.1) * fraction;
                    vec![a, (a.0, y), (b.0, y), b]
                }
                "skip" => {
                    let offset = (wire["lane"].as_f64().unwrap() + 1.0) * 10.0;
                    let x = if wire["side"] == "left" {
                        -offset
                    } else {
                        columns as f64 * 140.0 + offset
                    };
                    vec![a, (x, a.1), (x, b.1), b]
                }
                other => panic!("unknown wire kind {other}"),
            }
        })
        .collect();
    for (index, line) in polylines.iter().enumerate() {
        for (other, previous) in polylines[..index].iter().enumerate() {
            for a in line.windows(2) {
                for b in previous.windows(2) {
                    assert!(
                        !intersects(a, b),
                        "wires intersect: {:?} and {:?}",
                        wires[index],
                        wires[other]
                    );
                }
            }
        }
    }
}

fn intersects(a: &[Point], b: &[Point]) -> bool {
    // These are orthogonal segments, so their bounding intervals suffice.
    let overlaps =
        |a: (f64, f64), b: (f64, f64)| a.0.min(a.1) <= b.0.max(b.1) && b.0.min(b.1) <= a.0.max(a.1);
    overlaps((a[0].0, a[1].0), (b[0].0, b[1].0)) && overlaps((a[0].1, a[1].1), (b[0].1, b[1].1))
}

#[test]
fn crossing_error_names_both_source_lines_and_the_tier_to_reorder() {
    let page = source(
        &["a", "b", "c", "d"],
        &["a b", "c d"],
        &[("a", "d"), ("c", "b")],
    );
    let error = expand(&page).unwrap_err().to_string();
    for expected in ["a → d (line 9)", "c → b (line 10)", "Reorder tier 2"] {
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn rejects_edges_that_cannot_be_routed() {
    let tests = [
        (
            &["a b c"][..],
            &[("a", "c")][..],
            &["blocked by \"b\"", "tier 1"][..],
        ),
        (
            &["a x", "b", "y c"][..],
            &[("a", "c")][..],
            &["must share a left or right outer column"][..],
        ),
        (
            &["a x", "b y", "c z", "d w"][..],
            &[("a", "c"), ("b", "d")][..],
            &["non-interleaving gutter lanes", "a → c", "b → d"][..],
        ),
        (
            &["a x", "b y", "c z", "d w", "e k"][..],
            &[("a", "e"), ("b", "e"), ("c", "e")][..],
            &[
                "two non-interleaving gutter lanes",
                "a → e",
                "b → e",
                "c → e",
            ][..],
        ),
        (
            &["a b"][..],
            &[("a", "b"), ("b", "a")][..],
            &["duplicate connection", "dir=\"both\""][..],
        ),
        (&["a"][..], &[("a", "a")][..], &["self-loop"][..]),
    ];
    for (tiers, edges, expected) in tests {
        let nodes: Vec<_> = tiers
            .iter()
            .flat_map(|tier| tier.split_whitespace())
            .collect();
        let error = expand(&source(&nodes, tiers, edges))
            .unwrap_err()
            .to_string();
        for message in expected {
            assert!(error.contains(message), "{error}");
        }
    }
}

#[test]
fn validates_map_structure_and_binds_nodes_at_their_source_lines() {
    let page = source(&["a", "b"], &["a b"], &[("a", "b")]);
    for (original, changed, expected) in [
        (
            "key=\"a\" title",
            "key=\"a\" core=\"1\" title",
            "line 3: <lf-node> unknown attribute \"core\"",
        ),
        (
            "<lf-tier>a b",
            "<lf-tier>a",
            "line 2: <lf-map> is missing node \"b\" from line 4 in its tiers",
        ),
        (
            "<lf-tier>a b",
            "<lf-tier>a b b",
            "line 5: <lf-tier> node \"b\" appears twice",
        ),
        (
            "<lf-tier>a b",
            "<lf-tier>a bet",
            "line 5: <lf-tier> unknown node \"bet\"",
        ),
        ("<lf-tier>a b", "<lf-tier> ", "line 5: <lf-tier> empty tier"),
        (
            "data-panel=\"node:a\"",
            "id=\"a\"",
            "line 3: <lf-node> data-show targets missing data-panel=\"node:a\"",
        ),
    ] {
        let error = expand(&page.replace(original, changed))
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn reverses_wire_arrow_placement_without_reversing_ports_and_escapes_attributes() {
    let page = source(&["a", "b", "c"], &["a b c"], &[("b", "a"), ("c", "b")])
        .replace(
            "title=\"a\"",
            "title=\"A &amp; &lt;B&gt;\" kicker=\"&quot;hint&quot;\"",
        )
        .replace("to=\"b\"/>", "to=\"b\" style=\"dashed\" dir=\"both\"/>");
    let output = expand(&page).unwrap();
    assert!(output.contains("A &amp; &lt;B&gt;"));
    assert!(output.contains("&quot;hint&quot;"));
    let wires = route_data(&output).next().unwrap();
    assert_eq!(wires[0]["start"]["node"], "a");
    assert_eq!(wires[0]["start_arrow"], true);
    assert_eq!(wires[0]["end_arrow"], false);
    assert_eq!(wires[1]["start_arrow"], true);
    assert_eq!(wires[1]["end_arrow"], true);
    assert_eq!(wires[1]["dashed"], true);
}

#[test]
fn validates_focus_bindings_without_reading_html_examples_or_attribute_values() {
    let body = r#"<p title='literal <button data-show="bad:in-attr"> here'>Hello</p>
<!-- <button data-show="bad:in-comment"> <lf-map> -->
<pre><code>&lt;button data-show="bad:escaped"&gt;</code><a data-show="bad:in-pre">example</a></pre>
<textarea><a data-show="bad:unterminated-literal</textarea>
<button DATA-SHOW="view:map node:work">Go</button>
<section data-panel=view:map></section>
<section data-panel="node:work"></section>"#;
    assert_eq!(expand(body).unwrap(), body);
    for (original, changed, expected) in [
        (
            "view:map node:work",
            "view:map node:missing",
            "line 5: <button> data-show targets missing data-panel=\"node:missing\"",
        ),
        (
            "view:map node:work",
            "view:map",
            "line 7: <section> unreachable data-panel=\"node:work\"",
        ),
        (
            "view:map node:work",
            "",
            "line 5: <button> data-show requires",
        ),
        (
            "view:map node:work",
            "view:map:extra node:work",
            "line 5: <button> invalid data-show target",
        ),
        (
            "view:map node:work",
            "view:map view:topics",
            "line 5: <button> data-show targets group \"view\" more than once",
        ),
        (
            "data-panel=view:map",
            "data-panel=\"node:work\"",
            "line 7: <section> duplicate data-panel=\"node:work\" (first declared on line 6)",
        ),
        (
            "data-panel=view:map",
            "data-panel",
            "line 6: <section> data-panel must be one group:key",
        ),
    ] {
        let error = expand(&body.replace(original, changed))
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn diff_marks_reach_nodes_and_wires_and_unknown_values_name_the_line() {
    let marked = source(&["a", "b"], &["a b"], &[("a", "b")])
        .replace(r#"key="a" title="a""#, r#"key="a" title="a" diff="added""#)
        .replace(r#"from="a" to="b""#, r#"from="a" to="b" diff="removed""#);
    let output = expand(&marked).unwrap();
    assert!(output.contains(r#"data-lf-node="a" data-show="node:a" data-lf-diff="added""#));
    assert!(!output.contains(r#"data-lf-node="b" data-show="node:b" data-lf-diff"#));
    let wires = route_data(&output).next().unwrap();
    assert_eq!(wires[0]["diff"], "removed");

    let unmarked = expand(&source(&["a", "b"], &["a b"], &[("a", "b")])).unwrap();
    assert!(!unmarked.contains("data-lf-diff"));
    assert!(route_data(&unmarked).next().unwrap()[0]
        .get("diff")
        .is_none());

    let bad = marked.replace(r#"diff="added""#, r#"diff="moved""#);
    let error = expand(&bad).unwrap_err().to_string();
    assert!(
        error.contains("diff=\"moved\"") && error.contains("line 3"),
        "{error}"
    );
}

#[test]
fn duplicate_panels_only_suggest_distinct_groups_for_maps_sharing_that_group() {
    for (attrs, group) in [("", "node"), (r#" group="detail""#, "detail")] {
        let map =
            format!(r#"<lf-map{attrs}><lf-node key="a" title="A"/><lf-tier>a</lf-tier></lf-map>"#);
        let panel = format!(r#"<section data-panel="{group}:a"></section>"#);
        let duplicate = format!(
            r#"line 3: <section> duplicate data-panel="{group}:a" (first declared on line 2)"#
        );
        let page = format!("{map}\n{panel}\n{panel}");
        assert_eq!(expand(&page).unwrap_err().to_string(), duplicate);

        let error = expand(&format!("{page}\n{map}")).unwrap_err().to_string();
        assert!(error.starts_with(&duplicate), "{error}");
        assert!(
            error.contains(&format!("lines 1, 4 share group {group:?}")),
            "{error}"
        );
        assert!(error.contains(r#"distinct group="...""#), "{error}");

        expand(&format!("{map}\n{map}\n{panel}")).unwrap();
        assert_eq!(
            expand(&format!("{map}\n{map}")).unwrap_err().to_string(),
            format!(r#"line 1: <lf-node> data-show targets missing data-panel="{group}:a""#)
        );
    }
}
