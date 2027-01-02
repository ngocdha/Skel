# Skel development plan

31 December 2026. The remaining work has one goal: **a released Skel that the
[Harness Leaderboard](https://huggingface.co/spaces/harness-hub/harness-leaderboard) can run.**
Earlier plans and their phases are dropped. What still holds of them is in the
[design decisions](skel/decisions.md), and the rest is
[in the history](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md).

The board runs coding agents on Terminal-Bench 2.1 and DeepSWE, each with the same open models. An agent
enters as a folder with a manifest, which its
[checker](https://huggingface.co/spaces/harness-hub/harness-leaderboard/blob/main/hlb/community.py) reads.
What follows is from that code on 31 December 2026. The board's own guide for contributors could not be read.

| | What the board asks | Skel |
| --- | --- | --- |
| 1 | A license from its list of open source licenses | MIT, since 1 January 2027. Code from Codex stays under Apache-2.0. Both are on the list |
| 2 | A released version without a hyphen, from a fixed address with its SHA-256 | **Open.** Nothing is released |
| 3 | Chat Completions, Anthropic Messages or Gemini. There is no Responses | Chat [sends thinking back](skel/routes.md#chat-completions). A repair and a resume with DeepSeek V4.1 Flash through OpenRouter passed on 1 January 2027 |
| 4 | A record of each run in ATIF, which Harbor's own check accepts | [`skel sessions export --atif`](skel/sessions.md#list-prune-and-export-sessions) |
| 5 | A binary that starts in the containers of the tasks, whatever their Linux | A static one. A rehearsal of the release started it in bare Debian, Ubuntu 18.04 and Alpine on 31 December 2026 |
| 6 | The model, its context window and the effort set from outside, no limit on steps, no sandbox beside the container | [The manifest](skel/leaderboard/README.md), run against a stand-in. **Open:** the board's own checker |

## In order

1. **Portable binary.** Done: the release workflow builds it and starts it in old and small containers.
2. **Manifest.** Written, and run against a stand-in: a repair, a server left running, a full context. Still to
   do: the same in bare containers, in the next rehearsal of the release.
3. **Live run.** A repair and a resume over hosted Chat with DeepSeek V4.1 Flash passed. Still to do: a few
   tasks of Terminal-Bench. It costs money, so ask first.
4. **Release 0.1.0**, by the [release steps](skel/release.md#publish-a-release).
5. **Enter.** Propose the manifest. The first evaluation costs about $35 by the board's code, paid by
   whoever enters. Its result goes on the board's page for community agents. The main board takes an agent
   that ties for first there.

## What does not count toward it

New features of the desktop window, new routes and new benchmarks of Skel's own wait until Skel is on the
board. Security, data loss and broken tests do not wait. Nothing is tuned to the board's tasks: a change
has to help on other work too.
