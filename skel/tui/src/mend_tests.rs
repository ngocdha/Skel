//! Unit tests for streaming Markdown mending of open emphasis, code fences, and tables (`mend.rs`).

use super::*;

#[test]
fn an_open_strong_run_and_code_span_are_closed() {
    assert_eq!(mended("Use **care"), "Use **care**");
    assert_eq!(mended("Run `cargo te"), "Run `cargo te`");
    assert_eq!(mended("Done **well**"), "Done **well**");
    // A marker still being written waits, so no `****` flashes.
    assert_eq!(mended("Use **"), "Use ");
    assert_eq!(mended("Use **care*"), "Use **care**");
}

#[test]
fn a_line_whose_shape_its_end_decides_waits_for_it() {
    assert_eq!(mended("Intro.\n\n> [!TI"), "Intro.\n");
    assert_eq!(mended("Intro.\n\n```ru"), "Intro.\n");
    assert_eq!(mended("Intro.\n\n--"), "Intro.\n");
    assert_eq!(mended("Intro.\n\n- an item"), "Intro.\n\n- an item");
}

#[test]
fn a_fence_open_is_drawn_as_it_comes() {
    let open = "Code:\n\n```rust\nlet a = **b";
    assert_eq!(mended(open), open);
}

#[test]
fn a_tables_rows_wait_for_its_rule_and_then_grow_row_by_row() {
    assert_eq!(mended("Specs:\n\n| a | b |\n"), "Specs:\n\n");
    let ruled = "Specs:\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
    assert_eq!(mended(ruled), ruled);
    assert_eq!(mended(&format!("{ruled}| 3 |")), ruled.trim_end());
}
