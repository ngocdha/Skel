//! What upstream's own fixtures expect, with Skel's heads and dashes, and the bounds that Skel adds.

use serde_json::Value;

use super::*;

fn text(rows: &[Row]) -> Vec<String> {
    let row = |row: &Row| row.iter().map(|run| run.text.as_str()).collect::<String>();
    rows.iter().map(row).collect()
}

fn cases(fixture: &str) -> Vec<Value> {
    serde_json::from_str(fixture).unwrap()
}

#[test]
fn diagrams_are_laid_out_as_upstream() {
    for case in cases(include_str!("fixtures/diagrams.json")) {
        let source = case["source"].as_str().unwrap();
        let width = usize::try_from(case["width"].as_u64().unwrap()).unwrap();
        let expected = case["lines"].as_array().map(|lines| {
            let lines = lines.iter().map(|line| line.as_str().unwrap().to_owned());
            lines.collect::<Vec<_>>()
        });
        let drawn = diagram(source, width).map(|rows| text(&rows).join("\n"));
        let solid = drawn.map(|text| text.replace('╌', "─").replace('╎', "│"));
        assert_eq!(solid, expected.map(|lines| lines.join("\n")), "{source}");
    }
}

#[test]
fn formulas_are_laid_out_as_upstream() {
    for case in cases(include_str!("fixtures/formulas.json")) {
        let source = case["source"].as_str().unwrap();
        let drawn = formula(source, 200).map(|rows| text(&rows).join("\n"));
        assert_eq!(drawn.as_deref(), case["text"].as_str(), "{source}");
    }
}

#[test]
fn what_is_not_drawn_here_is_none() {
    for source in [
        "",
        "graph",
        "stateDiagram-v2\n  A --> B",
        "gantt\n  title x",
        "pie\n  \"a\": 1",
        // Something in it is not understood, so what is missing would not be seen.
        "flowchart LR\n  A --> B\n  A --o B",
        "sequenceDiagram\n  A->>B: hi\n  opt later",
    ] {
        assert_eq!(diagram(source, 80), None, "{source}");
    }
    assert!(diagram("flowchart LR\n  A[A long name] --> B", 12).is_none());
    for tex in ["", " ", "\\frac{1}{x", "x^", "\\nonsense{x}", "{}"] {
        assert_eq!(formula(tex, 80), None, "{tex}");
        assert_eq!(inline_formula(tex), None, "{tex}");
    }
    assert!(formula("x + y + z", 5).is_none());
}

/// Upstream moves a subgraph once for each time its ID comes, and then walks millions of cells.
#[test]
fn a_diagram_that_takes_too_much_work_is_given_up() {
    let twice = "  subgraph Web [Web App]\n    UI[UI] --> API[API]\n  end\n  subgraph Platform\n    \
                 API --> DB[(Database)]\n  end\n";
    let first = "flowchart LR\n  subgraph CF[Cloudflare]\n    Web[Worker]\n  end\n  subgraph AWS[AWS]\n    \
                 API[pod]\n  end\n  DB[(PlanetScale)]\n  Web -->|/auth| API\n  API --> DB\n";
    assert!(diagram(first, 110).is_some());
    assert_eq!(
        diagram(&format!("{first}{twice}flowchart LR\n{twice}"), 110),
        None
    );
    assert!(!drawing());
    // The next one has all of the budget again.
    assert!(diagram(first, 110).is_some());
}

/// Upstream looks it up among what is laid out, where it is not.
#[test]
fn an_empty_subgraph_can_have_the_id_of_a_node() {
    let source = "flowchart TD\n  subgraph G [g]\n  end\n  subgraph Verse [verse]\n    direction LR\n    \
                  F --> G\n  end\n  Worker --> Response([Response])";
    assert!(mermaid::render(source, 110).is_some());
}

#[test]
fn a_formula_in_a_line_means_what_it_does_on_its_own() {
    for (tex, expected) in [
        ("E=mc^2", "E = mc²"),
        ("\\alpha \\le \\frac{1}{2}", "α ≤ 1/2"),
        ("\\frac{a+b}{c}", "(a + b)/c"),
        ("\\frac{1}{2}mv^2", "1/2 mv²"),
        ("x\\frac{1}{y}z", "x 1/y z"),
        ("\\frac{1}{2}(a+b)", "1/2 (a + b)"),
        ("(\\frac{1}{2})", "(1/2)"),
        ("f(x)\\frac{1}{2}", "f(x) 1/2"),
        ("\\frac{1}{2}\\frac{3}{4}", "1/2 3/4"),
        ("\\frac{1}{2}\\sqrt{x}\\sin x", "1/2 √x sin x"),
        ("a\\,\\frac{1}{2}", "a 1/2"),
        ("\\frac{1}{2} + \\frac{3}{4}", "1/2 + 3/4"),
        ("\\underbrace{a+b}_{n}", "(a + b)ₙ"),
        ("\\sqrt{x+1}", "√(x + 1)"),
        ("\\sum_{i=1}^n i", "∑ⁿᵢ₌₁ i"),
    ] {
        let row = inline_formula(tex).unwrap();
        assert_eq!(text(&[row]), [expected], "{tex}");
    }
}

#[test]
fn a_reply_and_a_dotted_edge_are_dashed() {
    let drawn = |source: &str| text(&diagram(source, 80).unwrap()).join("\n");
    let sequence = drawn("sequenceDiagram\n  A->>B: ask\n  B-->>A: answer");
    assert!(
        sequence.contains("─── ask") && sequence.contains("╌ answer ╌"),
        "{sequence}"
    );
    let dotted = drawn("flowchart LR\n  A -.-> B\n  B --> C");
    assert!(dotted.contains("╌→") && dotted.contains("─→"), "{dotted}");
    // Skel's sign for what waits for the person.
    let up = drawn("flowchart BT\n  A --> B");
    assert!(up.contains('↑') && !up.contains('▲'), "{up}");
}

#[test]
fn names_lines_and_words_are_told_apart() {
    let look = |source: &str, word: &str| {
        let rows = diagram(source, 80).unwrap();
        let run = rows
            .into_iter()
            .flatten()
            .find(|run| run.text.contains(word))
            .unwrap();
        (run.ink, run.bold)
    };
    let flowchart = "flowchart LR\n  A[Lexer] -->|yes| B[<b>Parser</b>]";
    assert_eq!(look(flowchart, "Lexer"), (Ink::Name, false));
    assert_eq!(look(flowchart, "Parser"), (Ink::Name, true));
    assert_eq!(look(flowchart, "yes"), (Ink::Words, false));
    assert_eq!(look(flowchart, "╭"), (Ink::Line, false));
    // Where an arrow leads is not to be overlooked.
    assert_eq!(look(flowchart, "→"), (Ink::Words, false));
    let sequence = "sequenceDiagram\n  A->>B: ask\n  B-->>A: answer\n  A->>A: think";
    assert_eq!(look(sequence, "A"), (Ink::Name, false));
    assert_eq!(look(sequence, "→"), (Ink::Words, false));
    assert_eq!(look(sequence, "←"), (Ink::Words, false));
    assert_eq!(look(sequence, "╌"), (Ink::Line, false));
}
