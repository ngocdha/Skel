# Skills

Part of [Skel Documentation](README.md) · Next: [MCP Servers](mcp.md)

A skill is a folder containing focused task instructions (`SKILL.md`) and any supporting text files or scripts, following the [agentskills.io](https://agentskills.io/specification) format. Skel injects only each skill's name and short description into the initial prompt and lets the model load the full files on demand with `read_skill`.

Skel runs nothing from a skill by itself, and a skill can't have permissions. But the model may do what a
skill says. If it runs one of the scripts, that is a command like any other, with the sandbox and your
approvals. Skills are off until you turn them on, and you approve each one as an [extension](extensions.md).

## Add one

1. Make a folder for the skill in the Skel home, here with one script:

   ```sh
   mkdir -p ~/.skel/extensions/skill/release-notes/scripts
   cd ~/.skel/extensions/skill/release-notes
   cat > scripts/changes.sh <<'END'
   #!/bin/sh
   git log --merges --format=%s "$1"..HEAD
   END
   chmod u+x scripts/changes.sh
   ```

   Without `chmod`, the script fails with "Permission denied" when the model runs it by its path.

2. Write the instructions into `SKILL.md`, in the same folder:

   ```markdown
   ---
   name: release-notes
   description: Write release notes from merged changes. Use it for a changelog or a release.
   ---

   Run scripts/changes.sh with the last tag. Group what it prints into features and fixes.
   ```

   The model always sees the name and the description, and reads the rest only for a task that fits. So say in
   the description when to use the skill.

3. Turn skills on, in your own `config.toml` or in a profile:

   ```toml
   [skel]
   skills = true
   ```

4. Look at what Skel shows you, and approve the skill:

   ```sh
   skel extensions approve skill/release-notes
   ```

When a session starts, Skel says how many skills are on and which need your approval. The terminal interface
and the window also [ask you](extensions.md#in-a-session) about those. After a yes the skill is on at once—or
from the next session on if the model has already been sent something or the session already holds the maximum
of 64 skills.

The name is that of the folder. It can have up to 64 characters from `a-z` and `0-9`, with single hyphens
between them, and it can't be `read` or `checkpoint`, because Skel has tools of that name. In the header,
`name` can be left out, but if it is there, it has to be the same. Other fields of the header, such as
`allowed-tools`, do nothing.

## What the model gets

- **A list** of names and descriptions, marked as text that isn't from you. The model gets it at the start,
  and again if older conversation was compacted or the skills changed. The list has room for 64 skills in 8
  KB. Of more than 64, Skel takes the first by name. It cuts a description at 1,024 bytes, or earlier if the
  list would get too long. Invisible and unprintable characters are stripped from descriptions (and a skill
  whose description consists solely of invisible characters is refused).
- **The tool `read_skill`**, which takes `skill` (required), `file` (optional, defaults to `SKILL.md`), and a
  1-based byte `offset` (optional; `0` is rejected). It reads UTF-8 text files from the approved copy kept in
  memory (refusing binary or NUL-containing files) and nothing else. Invisible characters appear as `\u{...}`
  escapes, as they did when you approved the skill, except where an emoji or a script such as Arabic or Hindi
  needs them.
- **The other files, for commands,** in a folder under `~/.skel/extension-files`. Sandboxed commands can't
  write there. A command outside the sandbox can, so Skel restores the files when a session starts and
  whenever the model reads `SKILL.md`.

Commands can't open these files if they run [on another machine](routes.md#run-commands-on-another-machine),
or if the profile lets them read only the project, as the examples for [Claude](claude-code.md) and
[ChatGPT](chatgpt.md) do. Skel tells the model so. To allow it in such a profile, add this line:

```toml
[permissions.project.filesystem]
"~/.skel/extension-files" = "read"
```

## When something changes

| What you do | What happens |
| --- | --- |
| Change or delete the folder | Sessions that are running keep what you approved. The next one doesn't have the skill, and asks about it if it changed |
| Run `skel extensions revoke`, or approve another version | Sessions that are running can't read the old version any more. At the model's next step, Skel tells it not to follow what it read |
| Resume a session after its skills changed | Skel tells you in one line, and the model gets the new list |
| Turn skills off, or use `--codex-defaults` | The model gets neither the list nor the tool |

Only you can add skills or turn them on. A project can't, and Skel never writes any itself. Codex's own
settings and folders for skills, such as `[skills]` and `~/.skel/skills`, [do
nothing](tools.md#other-features-and-settings).

## Do they help?

Nobody has measured skills with Skel yet. It depends on the model and the skill, and you can [measure it
yourself](testing.md#do-skills-help).
