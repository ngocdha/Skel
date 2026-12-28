# Skills

Part of [Skel's guide](README.md).

A skill is a folder that tells the model how to do one kind of task: a `SKILL.md`, and the texts and
scripts that it names. It is an [extension](extensions.md), in the format of
[agentskills.io](https://agentskills.io/specification). **Skills are off** until you switch them on,
and each one needs your yes.

## Add one

Put the folder in your Skel home:

```text
~/.skel/extensions/skill/release-notes/SKILL.md
~/.skel/extensions/skill/release-notes/scripts/changes.sh
```

`SKILL.md` begins with a header. The model sees the description from the start and decides by it, so
say when to use the skill:

```markdown
---
name: release-notes
description: Write release notes from merged changes. Use it for a changelog or a release.
---

Run scripts/changes.sh with the last tag. Group what it prints by ...
```

Switch skills on in your own `config.toml`, or in a profile:

```toml
[skel]
skills = true
```

A session then says how many are on and which wait for you. The terminal interface and the window ask
about one after the other, until you say no. A yes counts at once if the model was asked nothing yet,
and from the next session on otherwise. For scripts and the plain prompt there is
`skel extensions approve release-notes`. A no is not kept: take the folder away if you do not want it.

The name is that of the folder: `a-z`, `0-9` and single hyphens, 64 at most, and not that of a tool.

## What the model gets

- **A list** of the names and descriptions, once, marked as text that is not from you. It has room for
  64 skills in 8 KB. Where descriptions do not fit, all are cut to the same length.
- **`read_skill`**, a tool that reads `SKILL.md`, or another text of the skill, from the approved copy
  that the session has in memory. It takes a name and never a path. Characters that draw nothing are
  numbers there, as they were when you approved it, except where an emoji or a script such as Arabic
  or Hindi uses them.
- **The files, for commands**, in a folder under `~/.skel/extension-files` that no command in the
  sandbox can write. Only `danger-full-access` lets commands change them. As a session starts, and
  whenever the model reads `SKILL.md`, Skel puts back what is not as you approved it.

**Skel runs nothing of a skill**, and a skill has no rights of its own. When the model runs one of its
scripts, that is a command like any other, with your sandbox and approvals.

Commands cannot open the files [on another machine](routes.md#run-commands-on-another-machine), or with
a profile that lets them read the project alone, as the examples for Claude and ChatGPT do. The model
is told so. In such a profile this line allows it:

```toml
[permissions.project.filesystem]
"~/.skel/extension-files" = "read"
```

## When something changes

| What you do | What happens |
| --- | --- |
| Change the folder, or take it away | A session that runs goes on with what you approved. The next one does not have it, and asks about one that changed |
| `skel extensions revoke NAME`, or a yes to another version | A session that runs reads it no more, and tells the model at its next step not to follow what it read |
| Go on with a session under other skills than it had | You are told in one line, and the model gets the new list |
| Switch skills off, or use `--codex-defaults` | There is no list and no tool |

A project can neither switch skills on nor bring any. The settings and folders that Codex has for
skills, such as `[skills]` and `~/.skel/skills`, [do nothing](tools.md).

## Do they help?

That depends on the model and the skill, so [measure it](testing.md#do-skills-help). Skel does not write
skills for itself: in that benchmark, skills that models wrote made results worse.
