# Reporting security issues in Skel

Report a suspected vulnerability privately, with [GitHub's
form](https://github.com/ngocdha/Skel/security/advisories/new). Don't open an issue for it. Include:

- the version that `skel --version` prints and, if you built Skel yourself, the commit that
  `git rev-parse HEAD` prints in your checkout
- your operating system, and what the session was allowed to do: its sandbox, network access and approvals
- the fewest steps that show the problem, with made-up data

Leave out keys, logins, session files and private code.

For a vulnerability in Codex itself, follow [OpenAI's security
policy](https://github.com/openai/codex/security/policy). Skel [takes over Codex's security
fixes](docs/skel/upstream.md) one at a time. If one is missing here, report that with the form above.
