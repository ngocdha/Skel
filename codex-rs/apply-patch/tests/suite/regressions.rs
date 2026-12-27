//! Patches that once reported success while editing the wrong place or
//! losing a file, and patches whose approval differed from the applied diff.

use codex_apply_patch::apply_patch;
use codex_apply_patch::parse_patch;
use codex_apply_patch::verify_apply_patch_args;
use codex_exec_server::LOCAL_FS;
use codex_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;
use std::fs;
use tempfile::TempDir;

fn setup(files: &[(&str, &str)]) -> anyhow::Result<(TempDir, PathUri)> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    for (name, contents) in files {
        fs::write(root.join(name), contents)?;
    }
    let cwd = PathUri::from_host_native_path(&root)?;
    Ok((temp, cwd))
}

fn read(temp: &TempDir, name: &str) -> String {
    fs::read_to_string(temp.path().join(name)).unwrap_or_else(|_| "<missing>".to_string())
}

async fn apply(cwd: &PathUri, body: &str) -> bool {
    let patch = format!("*** Begin Patch\n{body}\n*** End Patch");
    apply_patch(
        &patch,
        cwd,
        &mut Vec::new(),
        &mut Vec::new(),
        LOCAL_FS.as_ref(),
        /*sandbox*/ None,
    )
    .await
    .is_ok()
}

async fn verifies(cwd: &PathUri, body: &str) -> anyhow::Result<bool> {
    let patch = format!("*** Begin Patch\n{body}\n*** End Patch");
    Ok(
        verify_apply_patch_args(parse_patch(&patch)?, cwd, LOCAL_FS.as_ref(), None)
            .await
            .is_ok(),
    )
}

/// Apply `body` to one file and return its contents, or `None` on failure.
async fn edit(original: &str, body: &str) -> anyhow::Result<Option<String>> {
    let (temp, cwd) = setup(&[("f.py", original)])?;
    let ok = apply(&cwd, &format!("*** Update File: f.py\n{body}")).await;
    let after = read(&temp, "f.py");
    if !ok {
        assert_eq!(after, original, "a failed patch changed the file");
    }
    Ok(ok.then_some(after))
}

#[tokio::test]
async fn a_move_onto_the_source_is_refused_and_keeps_the_file() -> anyhow::Result<()> {
    let mut destinations = vec!["a.txt", "./a.txt"];
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        destinations.push("A.txt");
    }
    if cfg!(unix) {
        destinations.push("link.txt");
    }
    for dest in destinations {
        let (temp, cwd) = setup(&[("a.txt", "x\n")])?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(temp.path().join("a.txt"), temp.path().join("link.txt"))?;
        let body = format!("*** Update File: a.txt\n*** Move to: {dest}\n@@\n-x\n+y");
        assert!(!verifies(&cwd, &body).await?, "{dest} verified");
        assert!(!apply(&cwd, &body).await, "{dest} applied");
        assert_eq!(read(&temp, "a.txt"), "x\n", "{dest}");
    }
    Ok(())
}

#[tokio::test]
async fn verification_refuses_two_operations_on_one_file() -> anyhow::Result<()> {
    let (temp, cwd) = setup(&[("a.txt", "x\n"), ("b.txt", "x\n"), ("c.txt", "x\n")])?;
    let update_b = "*** Update File: b.txt\n@@\n-x\n+z";
    let move_a = "*** Update File: a.txt\n*** Move to: b.txt\n@@\n-x\n+y";
    let delete_b = "*** Delete File: b.txt";
    let move_c = "*** Update File: c.txt\n*** Move to: b.txt\n@@\n-x\n+w";
    for body in [
        format!("{update_b}\n{move_a}"),
        format!("{move_a}\n{update_b}"),
        format!("{move_a}\n{delete_b}"),
        format!("{delete_b}\n{move_a}\n{move_c}"),
    ] {
        assert!(!verifies(&cwd, &body).await?, "{body}");
    }
    // Delete followed by a single move overwrite is unambiguous and allowed.
    assert!(verifies(&cwd, &format!("{delete_b}\n{move_a}")).await?);

    // Case-folded duplicate targets are refused on case-insensitive platforms.
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        assert!(!verifies(&cwd, "*** Delete File: a.txt\n*** Add File: A.txt\n+new").await?);
    }

    // Nonexistent destination reached through a symlinked directory still collides.
    #[cfg(unix)]
    {
        fs::create_dir(temp.path().join("real"))?;
        std::os::unix::fs::symlink(temp.path().join("real"), temp.path().join("link"))?;
        let via_link = "*** Update File: a.txt\n*** Move to: link/out.txt\n@@\n-x\n+y";
        let via_real = "*** Add File: real/out.txt\n+z";
        assert!(!verifies(&cwd, &format!("{via_link}\n{via_real}")).await?);
    }
    Ok(())
}

#[tokio::test]
async fn a_header_repeating_the_removed_line_edits_that_line() -> anyhow::Result<()> {
    let original = "class A:\n  def foo():\n    pass\nclass B:\n  def foo():\n    pass\n";
    let after = edit(original, "@@ def foo():\n-  def foo():\n+  def bar():").await?;
    assert_eq!(
        after.as_deref(),
        Some("class A:\n  def bar():\n    pass\nclass B:\n  def foo():\n    pass\n")
    );
    Ok(())
}

#[tokio::test]
async fn an_absent_blank_line_fails_instead_of_being_inserted() -> anyhow::Result<()> {
    for (original, body) in [
        ("import os\nimport re\n", "@@\n import os\n \n+import sys"),
        ("a\nc\n", "@@\n-a\n \n+b"),
        ("x\ny\nz\n", "@@\n-x\n-\n+X"),
        ("a\nb\n", "@@\n-\n+x"),
    ] {
        assert_eq!(edit(original, body).await?, None, "{body:?}");
    }
    // The blank line still stands for the final newline at the end of a file.
    assert_eq!(
        edit("a\nb\n", "@@\n-b\n-\n+c").await?.as_deref(),
        Some("a\nc\n")
    );
    Ok(())
}

#[tokio::test]
async fn an_addition_under_a_header_goes_after_the_header() -> anyhow::Result<()> {
    let original = "def a():\n    pass\ndef b():\n    pass\n";
    assert_eq!(
        edit(original, "@@ def a():\n+    # added")
            .await?
            .as_deref(),
        Some("def a():\n    # added\n    pass\ndef b():\n    pass\n")
    );
    Ok(())
}

#[tokio::test]
async fn an_addition_under_a_header_at_end_of_file_goes_to_the_end() -> anyhow::Result<()> {
    let original = "def a():\n    pass\ndef b():\n    pass\n";
    assert_eq!(
        edit(original, "@@ def a():\n+# end\n*** End of File")
            .await?
            .as_deref(),
        Some("def a():\n    pass\ndef b():\n    pass\n# end\n")
    );
    Ok(())
}

#[tokio::test]
async fn an_ambiguous_loose_match_fails() -> anyhow::Result<()> {
    let original = "x = 1\ndef f():\n    if y:\n        x = 1\n";
    assert_eq!(edit(original, "@@\n-    x = 1\n+    x = 2").await?, None);
    // A single loose match is still accepted, and an exact one always wins.
    assert_eq!(
        edit("def f():\n        x = 1\n", "@@\n-    x = 1\n+    x = 2")
            .await?
            .as_deref(),
        Some("def f():\n    x = 2\n")
    );
    assert_eq!(
        edit(original, "@@\n-        x = 1\n+        x = 2")
            .await?
            .as_deref(),
        Some("x = 1\ndef f():\n    if y:\n        x = 2\n")
    );
    Ok(())
}

#[tokio::test]
async fn one_stray_carriage_return_does_not_set_the_line_ending() -> anyhow::Result<()> {
    assert_eq!(
        edit("a\rb\nc\nd\n", "@@\n c\n+e").await?.as_deref(),
        Some("a\rb\nc\ne\nd\n")
    );
    Ok(())
}

/// A model cannot see a byte-order mark, so line 1 must match without it. The file keeps it.
#[tokio::test]
async fn line_one_of_a_file_with_a_byte_order_mark_can_be_edited() -> anyhow::Result<()> {
    let cases = [
        (
            "context on line 1",
            "@@\n using System;\n+using System.Linq;\n using System.IO;",
            "using System;\nusing System.Linq;\nusing System.IO;\n",
        ),
        (
            "replacing line 1",
            "@@\n-using System;\n+using System.Linq;",
            "using System.Linq;\nusing System.IO;\n",
        ),
        (
            "inserting before line 1",
            "@@\n+using A;\n using System;",
            "using A;\nusing System;\nusing System.IO;\n",
        ),
        (
            "a header on line 1",
            "@@ using System;\n+using System.Linq;",
            "using System;\nusing System.Linq;\nusing System.IO;\n",
        ),
        (
            "a patch that has the mark",
            "@@\n-\u{feff}using System;\n+\u{feff}using System.Linq;",
            "using System.Linq;\nusing System.IO;\n",
        ),
        (
            "a hunk below line 1",
            "@@\n-using System.IO;\n+using System.Text;",
            "using System;\nusing System.Text;\n",
        ),
    ];
    let original = "using System;\nusing System.IO;\n";
    for (case, body, expected) in cases {
        for (mark, ending) in [("\u{feff}", "\n"), ("\u{feff}", "\r\n"), ("", "\n")] {
            if mark.is_empty() && body.contains('\u{feff}') {
                continue;
            }
            let file = |text: &str| format!("{mark}{}", text.replace('\n', ending));
            let after = edit(&file(original), body).await?;
            assert_eq!(after, Some(file(expected)), "{case}, {ending:?}");
        }
    }
    Ok(())
}
