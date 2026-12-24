# Code signing policy

> **Status:** Golem releases are not signed yet. This policy describes how they will be signed once the
> project is accepted by SignPath Foundation.

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)

## What is signed

Only programs built from the source code in this repository, on GitHub-hosted runners, by the
[Release workflow](.github/workflows/release.yml): `golem.exe`, `golem-daemon.exe`, `golem-desktop.exe`,
`golem-doc.exe`, `golem-screen.exe`, `golem-voice.exe` and the installer `Golem-Setup-<version>.exe`.
Language models, llama.cpp and other third-party programs are not part of the installer. They are downloaded
from their publishers when the user selects them, and each file is checked against a fixed SHA-256.

## Team roles

| Role | Member |
|---|---|
| Committer and reviewer | [MindForgeSynaptix](https://github.com/MindForgeSynaptix) |
| Approver | [MindForgeSynaptix](https://github.com/MindForgeSynaptix) |

Every release is started by hand and every signing request is approved by hand.

## Privacy policy

Golem runs language models on the user's computer. It has no telemetry, no user accounts and no server of its
own. It connects to other systems only in these cases:

- **Update check, once a day.** Reads the list of llama.cpp releases from GitHub, and in a source checkout runs
  `git fetch`. Nothing is installed automatically. Turn it off with `check = false` in the `[update]` section
  (Settings, Advanced).
- **Model downloads and model search** the user starts, from GitHub and Hugging Face.
- **Web search, web pages and the browser**, when the agent needs them for the user's task. Can be turned off in
  Settings.
- **Accounts and services the user connects:** Claude, OpenAI, Telegram, MCP servers. Messages in chats that use
  them are sent to that provider and its privacy policy applies
  ([Anthropic](https://www.anthropic.com/legal/privacy), [OpenAI](https://openai.com/policies/privacy-policy/),
  [Telegram](https://telegram.org/privacy), [Hugging Face](https://huggingface.co/privacy),
  [GitHub](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement)).

## Changes to the system and removal

The installer needs no administrator rights. It writes to one folder, the Start menu, optionally the
desktop, and the current user's registry key. Uninstall it in Windows Settings, Apps.

## Reporting a problem

Open an [issue](https://github.com/MindForgeSynaptix/Golem/issues). Suspected misuse of the certificate can be
reported to support@signpath.io.
