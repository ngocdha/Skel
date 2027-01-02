//! Unit tests for inline and block TeX math detection and fallback rendering (`markdown/math.rs`).

use super::*;
use crate::markdown::growing;
use crate::markdown::last_block;
use crate::markdown::render;
use crate::wrap::NO_BREAK;
use crate::wrap::line_width;

fn shown(text: &str, width: usize) -> String {
    let rows = render(text, width);
    for row in &rows {
        assert!(line_width(row) <= width, "{row:?}");
    }
    let rows: Vec<String> = rows.iter().map(Line::plain).collect();
    rows.join("\n").replace(NO_BREAK, " ")
}

#[test]
fn a_formula_in_a_line_is_drawn_there() {
    for (text, expected) in [
        ("Energy is $E=mc^2$ here.", "Energy is E = mc² here."),
        (
            "Sorting is $O(n \\log n)$, so for $n \\le 10^6$ it is fast.",
            "Sorting is O(n log n), so for n ≤ 10⁶ it is fast.",
        ),
        (
            "Then \\(\\alpha \\le \\frac{1}{2}\\) holds.",
            "Then α ≤ 1/2 holds.",
        ),
        ("Where $$x^2$$ is.", "Where x² is."),
        ("**The $x_i$** and ($n$).", "The xᵢ and (n)."),
        ("# About $x^2$", "About x²"),
        ("- one $a_1$\n- two $a_2$", "• one a₁\n• two a₂"),
        ("cost \\$5 and $x^2$ now", "cost $5 and x² now"),
        ("$f(x)$-values, $2n$.", "f(x)-values, 2n."),
        ("a $x$ b $y$ c", "a x b y c"),
        ("So $P(A | B)$ and $$ a + b $$.", "So P(A|B) and a + b."),
        ("$\\{x | x > 0\\}$", "{x|x > 0}"),
    ] {
        assert_eq!(shown(text, 80), expected, "{text}");
    }
    assert_eq!(
        shown("| a | b |\n|---|---|\n| $x^2$ | $|y|$ |", 40),
        "a   b\n──  ───\nx²  |y|"
    );
}

#[test]
fn a_dollar_that_begins_no_formula_stays() {
    for text in [
        "It costs $5 and $10 today.",
        "From $5-$10, or $1,000–$2,000.",
        "US$5, A$6 and $7.",
        "Set $HOME and $PATH first.",
        "PATH=$HOME/bin:$PATH",
        "In $HOME/$USER/x or $HOME$ alone.",
        "A lone $ sign, $$ two, $$$ three.",
        "Spaced $ x $ stays.",
        "Broken $\\frac{1}{x$ here.",
        "at https://e.com/$a_b$/c",
        "an $open formula",
        "In ${HOME}/${USER} or $(BUILD_DIR)/$(TARGET).",
        "US dollars ($) and Canadian dollars ($)",
        "The PID is $$ and $$ is replaced.",
    ] {
        assert_eq!(shown(text, 90), text, "{text}");
    }
    for (text, expected) in [
        ("Run `echo $a_b$` now.", "Run echo $a_b$ now."),
        (
            "```sh\n$a_b$\n```",
            "── sh ──────────────────\n$a_b$\n────────────────────────",
        ),
        ("Escaped \\$x\\$ stays.", "Escaped $x$ stays."),
        (
            "A note \\(see below\\) and \\[this one\\].",
            "A note (see below) and [this one].",
        ),
        ("\\[a note alone\\]", "[a note alone]"),
    ] {
        assert_eq!(shown(text, 90), expected, "{text}");
    }
}

#[test]
fn a_formula_on_its_own_lines_has_rows() {
    let drawn = " 1\n───\n 2";
    for text in [
        "$$\\frac{1}{2}$$",
        "$$\n\\frac{1}{2}\n$$",
        "\\[\n\\frac{1}{2}\n\\]",
        "```math\n\\frac{1}{2}\n```",
    ] {
        assert_eq!(shown(text, 60), drawn, "{text}");
    }
    assert_eq!(
        shown("The half is\n$$\n\\frac{1}{2}\n$$\nof it.", 60),
        format!("The half is\n\n{drawn}\n\nof it.")
    );
    // In a list it stays under its item.
    assert_eq!(
        shown("1. Half:\n   $$\\frac{1}{2}$$\n2. Next", 60),
        "1. Half:\n\n    1\n   ───\n    2\n2. Next"
    );
    // Markdown would see a list and a heading in these.
    assert_eq!(shown("$$\na\n- b\n= c^2\n$$", 60), "a - b = c²");
}

#[test]
fn a_formula_without_room_or_sense_is_as_it_was_written() {
    let wide = "$$x_1 + x_2 + x_3 + x_4 + x_5$$";
    assert_eq!(shown(wide, 60), "x₁ + x₂ + x₃ + x₄ + x₅");
    assert_eq!(shown(wide, 14), "$$x_1 + x_2 +\nx_3 + x_4 +\nx_5$$");
    assert_eq!(shown("$$\n\\nonsense{x}\n$$", 60), "$$\n\\nonsense{x}\n$$");
    assert_eq!(shown("$$\nx\n\ny\n$$", 60), "$$ x\n\ny $$");
}

/// The places of the marks belong to nobody's text.
#[test]
fn a_mark_from_the_model_is_only_text() {
    let forged = format!("{OPEN}0{CLOSE} and $x^2$");
    assert!(found(&forged).is_none());
    assert!(shown(&forged, 60).contains("$x^2$"));
    // Nor does one show where a formula is not text.
    for text in [
        "[$x^2$]: http://e.com",
        "[a $x^2$ b](http://e.com/$y^2$)",
        "![$x^2$](http://e.com)",
        "<b title=\"$x^2$\">b</b> $x^2$",
        "[a]: http://e.com '$x^2$'",
    ] {
        assert!(!shown(text, 60).contains([OPEN, CLOSE]), "{text}");
    }
    let deep = format!("{}$x^2$", "> ".repeat(60));
    assert!(!shown(&deep, 60).contains([OPEN, CLOSE]));
}

#[test]
fn a_formula_is_not_parted_while_it_is_written() {
    // What was printed can no longer change, so a piece never ends inside one.
    assert_eq!(last_block("One.\n\n$$\na\n- b\n"), Some(6));
    assert_eq!(last_block("$$\na\n- b\n"), None);
    assert_eq!(last_block("$$\na\n- b\n$$\n\nTwo"), Some(13));
    // Two dollars that no formula follows hold nothing back.
    assert_eq!(last_block("$$ is a PID\n\nTwo\n\nThree"), Some(18));
    // Nor is there one in code, whatever follows.
    let sql = "```sql\nCREATE FUNCTION f() AS $$\nBEGIN\nEND;\n$$ LANGUAGE plpgsql;\n```\nThen call it:\n";
    assert_eq!(last_block(sql), sql.find("Then"));
    let live = |text: &str| {
        growing(text, 60)
            .iter()
            .map(Line::plain)
            .collect::<String>()
    };
    assert_eq!(live("Energy $E=mc^"), "Energy $E=mc^");
    assert_eq!(
        live("Energy $E=mc^2$ is").replace(NO_BREAK, " "),
        "Energy E = mc² is"
    );
}

#[test]
fn any_text_is_drawn_without_a_fault() {
    let bits = [
        "$", "$$", "\\(", "\\)", "\\[", "\\]", "\\", "\n", "\n\n", " ", "x^2", "é", "日", "`",
        "```\n", "|", "- ", "> ", "[a](b)", "\t",
    ];
    // Each three of them in a row, among words.
    for a in bits {
        for b in bits {
            for c in bits {
                let text = format!("w {a}{b}x{c} y{a}");
                for row in render(&text, 20) {
                    assert!(!row.plain().contains([OPEN, CLOSE]), "{text:?}");
                }
                let _ = last_block(&text);
            }
        }
    }
}
