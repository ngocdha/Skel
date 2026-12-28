# Upstream Codex

Skel forked from [OpenAI Codex](https://github.com/openai/codex) at `e783d554bf`. **Since
27 December 2026 it formally follows upstream for nothing but security.** Features, refactors,
performance work and changes to upstream's model catalog are neither merged nor tracked. Skel has
never merged upstream's branch, and no script or workflow does it.

**What is still taken:** a fix for a security fault in code that Skel kept, picked one at a time.
First come the sandbox, the approvals, the network proxy, the handling of credentials, and what
reads files or a model's answer.

## Find a fix

- **Upstream's commits.** The latest review in the [changelog](../../CHANGELOG.md) names the commit
  to start from, on 28 December 2026 `966b4b198f`. Look at the crates that enforce the sandbox first:

  ```sh
  git remote add upstream https://github.com/openai/codex.git
  git fetch --no-tags upstream main
  git log --oneline LAST_REVIEWED..upstream/main -- \
    codex-rs/sandboxing codex-rs/linux-sandbox codex-rs/bwrap codex-rs/execpolicy \
    codex-rs/process-hardening codex-rs/network-proxy codex-rs/arg0
  ```

  Then go through the subjects of the rest, limited to the folders Skel still has:

  ```sh
  git log --oneline --no-merges LAST_REVIEWED..upstream/main -- \
    $(git ls-tree -d --name-only --full-tree HEAD codex-rs/)
  ```

- **Upstream's [security advisories](https://github.com/openai/codex/security/advisories).** A fix
  does not always say in its commit that it is one.
- **Crates from elsewhere** do not come through upstream. Dependabot
  [proposes updates](../../.github/dependabot.yaml), and `cargo deny`
  [checks the lock file](release.md#audit-dependencies-and-security-fixes) for known faults.

## Bring it over

1. Check that Skel can reach the fault. Port a fix to linked code that it cannot reach today if
   that is cheap, and say so. Skel uses Codex's MCP code for the tools of local servers
   ([mcp.md](mcp.md)): a fix to that is one to reachable code. One to HTTP, sign-in, apps or
   elicitations can wait.
2. `git cherry-pick -x COMMIT` keeps the author and the message, and adds
   `(cherry picked from commit ...)`. If Skel needs it otherwise, add a paragraph that begins
   "Adapted for Skel:". A fix ported in part or written again names its upstream commit in the
   message.
3. Bring its tests, and run the [suite](testing.md#verify-without-a-model), with `--integration`
   as well for a change to Core.
4. Record the review in the changelog: the range that was read, each fix with its commit, what was
   left out and why, and the commit to start from next time.

`git log --grep 'cherry picked'` lists the commits that came over whole.

## When Skel's code is another

- **Skel deleted the file.** The cherry-pick stops with "deleted by us". Keep it deleted with
  `git rm FILE` and port the rest. The stores for goals, logs, memories and the message queue in
  `codex-rs/state` are such files. If code that stayed has the same fault, fix it by hand.
- **Skel rewrote the code.** Find out whether the fault is there too, with a test that shows it. Then
  write the fix for Skel's code. If the fault is gone, the changelog says so.
