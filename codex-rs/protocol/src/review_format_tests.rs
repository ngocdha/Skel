//! Saved sessions can hold reviews that stock Codex wrote. Their text must stay the same.

use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

#[test]
fn a_saved_review_keeps_its_findings_and_text() {
    let finding = |title: &str, body: &str, start: u32| {
        json!({
            "title": title,
            "body": body,
            "confidence_score": 0.5,
            "priority": 1,
            "code_location": {
                "absolute_file_path": "/tmp/file.rs",
                "line_range": {"start": start, "end": start + 10},
            },
        })
    };
    let first = finding("Prefer a helper", "Line one.\nLine two.", 10);
    let second = finding("Drop the clone", "It is not needed.", 30);

    for (explanation, findings, expected) in [
        (
            " Mostly good. ",
            vec![first.clone()],
            "Mostly good.\n\nReview comment:\n\n- Prefer a helper — /tmp/file.rs:10-20\n  Line one.\n  Line two.",
        ),
        (
            "",
            vec![first, second],
            "Full review comments:\n\n- Prefer a helper — /tmp/file.rs:10-20\n  Line one.\n  Line two.\n\n- Drop the clone — /tmp/file.rs:30-40\n  It is not needed.",
        ),
        ("", vec![], REVIEW_FALLBACK_MESSAGE),
    ] {
        let saved = json!({
            "findings": findings,
            "overall_correctness": "patch is correct",
            "overall_explanation": explanation,
            "overall_confidence_score": 0.5,
        });
        let output: ReviewOutputEvent =
            serde_json::from_value(saved.clone()).expect("read a saved review");
        assert_eq!(render_review_output_text(&output), expected);
        assert_eq!(serde_json::to_value(&output).expect("save it again"), saved);
    }
}
