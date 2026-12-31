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
| 1 | A license from its list of open source licenses | **Open.** MITNC-1.0 is not on it. Ask the maintainers, or change the license |
| 2 | A released version without a hyphen, from a fixed address with its SHA-256 | **Open.** Nothing is released |
| 3 | Chat Completions, Anthropic Messages or Gemini. There is no Responses | Chat [sends thinking back](skel/routes.md#chat-completions). **Open:** a live run against a hosted model |
| 4 | A record of each run in ATIF, which Harbor's own check accepts | [`skel sessions export --atif`](skel/sessions.md#list-prune-and-export-sessions) |
| 5 | A binary that starts in the containers of the tasks, whatever their Linux | **Open.** The release needs glibc 2.39 and OpenSSL 3 |
| 6 | The model's context window and longest reply set from outside, no limit on steps, no sandbox beside the container | **Open.** To be written as the manifest and tried |

## In order

1. **Portable binary.** Build the Linux release so that it needs no library of the system, and start it in
   old and small containers in the release workflow.
2. **Manifest.** Write it with its profile, and run it against a stand-in in a bare container: a repair, a
   server left running, a full context.
3. **Live run.** A repair and a resume over hosted Chat with DeepSeek V4.1 Flash, then a few tasks of
   Terminal-Bench. It costs money, so ask first.
4. **Release 0.1.0**, by the [release steps](skel/release.md#publish-a-release).
5. **Enter.** Propose the manifest. The first evaluation costs about $35 by the board's code, paid by
   whoever enters. Its result goes on the board's page for community agents. The main board takes an agent
   that ties for first there.

## What does not count toward it

New features of the desktop window, new routes and new benchmarks of Skel's own wait until Skel is on the
board. Security, data loss and broken tests do not wait. Nothing is tuned to the board's tasks: a change
has to help on other work too.
