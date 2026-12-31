# Upstream Codex

Skel was forked from [OpenAI Codex](https://github.com/openai/codex) at `e783d554bf`. **Since 27 December 2026
it takes only security fixes from upstream.** It neither merges nor tracks features, refactoring, performance
work or changes to upstream's model catalog. Skel has never merged upstream's branch, and no script or
workflow does it.

A fix qualifies if it repairs a security fault in code that Skel kept. Fixes are picked one at a time. The
sandbox, approvals, the network proxy and the handling of credentials come first, along with whatever reads
files or a model's answer.

## Find a fix

- **Upstream's commits.** The latest review in the [changelog](../../CHANGELOG.md) names the commit to start
  from. On 28 December 2026 that was `966b4b198f`. Read the crates that enforce the sandbox in full:

  ```sh
  git remote add upstream https://github.com/openai/codex.git
  git fetch --no-tags upstream main
  git log --oneline LAST_REVIEWED..upstream/main -- \
    codex-rs/sandboxing codex-rs/linux-sandbox codex-rs/execpolicy \
    codex-rs/process-hardening codex-rs/network-proxy codex-rs/arg0
  ```

  Then read the subjects of the rest, limited to the folders that Skel still has:

  ```sh
  git log --oneline --no-merges LAST_REVIEWED..upstream/main -- \
    $(git ls-tree -d --name-only --full-tree HEAD codex-rs/)
  ```

- **Upstream's [security advisories](https://github.com/openai/codex/security/advisories).** A commit doesn't
  always say that it fixes a security fault.
- **Third-party crates** don't come through upstream. Dependabot [proposes
  updates](../../.github/dependabot.yaml), and `cargo deny` [checks the lock
  file](release.md#audit-dependencies-and-security-fixes) for known vulnerabilities.

## Bring it over

1. Check whether Skel can reach the fault. Port a fix to code that Skel links but cannot reach only if that is
   cheap, and say so. Skel uses Codex's MCP code for the tools of [local servers](mcp.md), so faults there are
   reachable. Fixes to MCP over HTTP, sign-in, apps or elicitations can wait.
2. Run `git cherry-pick -x COMMIT`. This keeps the author and the message, and adds
   `(cherry picked from commit ...)`. If you have to change the fix, add a paragraph that begins "Adapted for
   Skel:". If you port only part of it or rewrite it, name the upstream commit in the message.
3. Bring its tests, and run the [suite](testing.md#verify-without-a-model). For a change to Core, add
   `--integration`.
4. Record the review in the changelog: the range you read, each fix with its commit, what you left out and
   why, and the commit to start from next time.

`git log --grep 'cherry picked'` lists the commits that were picked, including those adapted for Skel.

## When Skel's code differs

- **Skel deleted the file.** The cherry-pick stops with "deleted by us". Keep the file deleted with
  `git rm FILE` and port the rest. This happens with the stores for goals, logs, memories and the message
  queue in `codex-rs/state`. If code that Skel kept has the same fault, fix it by hand.
- **Skel rewrote the code.** Write a test that shows whether the fault is there too, then fix it in Skel's
  version. If the fault is gone, say so in the changelog.

## What was removed

Skel removed upstream's CI workflows, Bazel files, npm workspace and SDKs. The last commit that has them is
[`bdd6510c89`](https://github.com/ngocdha/Skel/tree/bdd6510c89). The issue forms and ownership rules went
later, and are in [`85a2f29688`](https://github.com/ngocdha/Skel/tree/85a2f29688/.github/upstream).
