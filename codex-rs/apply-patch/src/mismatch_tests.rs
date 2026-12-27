use super::hint;
use pretty_assertions::assert_eq;

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

const FILE: &str =
    "fn one() {\n    let total = 1;\n}\n\nfn two() {\n    let total = 2;\n    done();\n}";

fn told(wanted: &str, start: usize, eof: bool) -> String {
    hint(&lines(FILE), &lines(wanted), start, eof)
}

#[test]
fn the_closest_lines_are_shown_as_the_file_has_them() {
    assert_eq!(
        told("fn two() {\n    let totals = 2;", 0, false),
        "\nThe closest text in the file is at lines 5-6:\nfn two() {\n    let total = 2;"
    );
    assert_eq!(
        told("    done(now);", 0, false),
        "\nThe closest text in the file is at line 7:\n    done();"
    );
}

#[test]
fn nothing_is_said_when_nothing_is_close() {
    for wanted in [
        "import numpy as np",
        "}\nimport numpy as np",
        " \n ",
        &format!("{FILE}\nmore"),
    ] {
        assert_eq!(told(wanted, 0, false), "", "{wanted:?}");
    }
    assert_eq!(hint(&[], &lines("a"), 0, false), "");
}

#[test]
fn copied_line_numbers_are_named() {
    let numbers = "\nThe patch has the line numbers that a read shows. Leave out each number and the tab after it.";
    assert_eq!(
        told("5\tfn two() {\n6\t    let total = 2;", 0, false),
        numbers
    );
    assert_eq!(
        told("5: fn two() {\n6:     let total = 2;", 0, false),
        numbers
    );
    // The text can be wrong as well.
    assert_eq!(
        told("7\t    done(now);", 0, false),
        format!("{numbers}\nThe closest text in the file is at line 7:\n    done();")
    );
    // A list and a table are not a page of a read.
    for wanted in ["2\tb\n1\ta", "1. one", "1\tone\ntwo"] {
        assert!(!told(wanted, 0, false).contains("line numbers"), "{wanted}");
    }
}

#[test]
fn text_in_another_place_is_said_to_be_there() {
    assert_eq!(
        told("fn one() {", 4, false),
        "\nThe file has them at line 1, before the place that the patch had reached. Give the changes in the order of the file, without overlap."
    );
    // The last line, which an earlier change of the patch has taken.
    assert_eq!(
        hint(&lines("one"), &lines("one"), 1, true),
        "\nThe file has them at line 1, before the place that the patch had reached. Give the changes in the order of the file, without overlap."
    );
    assert_eq!(
        told("fn one() {\n    let total = 1;", 0, true),
        "\nThe file has them at lines 1-2, which is not its end."
    );
}

#[test]
fn a_long_text_is_cut() {
    let file: Vec<String> = (0..100)
        .map(|n| format!("line number {n} of the file"))
        .collect();
    let mut wanted = file[10..60].to_vec();
    wanted[3].push('!');
    let hint = hint(&file, &wanted, 0, false);
    assert!(hint.contains("lines 11-60"), "{hint}");
    assert!(
        hint.ends_with("line number 29 of the file\n[The rest is not shown. Read the file.]"),
        "{hint}"
    );
}
