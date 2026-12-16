# Usage

Run `scubadive doctor` to check your setup.

- **macOS:** allow Accessibility and Screen Recording, then reopen it. After an update, remove
  ScubaDive from both lists and allow it again.
- **Linux:** install the packages in [`ci.yml`](../.github/workflows/ci.yml), plus `zenity`.
- **Wayland:** needs XWayland and usually access to `/dev/uinput`. Use `scubadive run`; the key, holding
  Escape and the overlay do not work.

## The bar

| | |
| --- | --- |
| Tap Right Option | type a task, or talk to the running one |
| Hold Right Option | say a task (needs a whisper.cpp model file) |
| Hold Escape | stop |

On Windows and Linux the key is Right Control.

## Models

It uses Claude Code if installed, or else Codex. Sign in with `claude auth login` or `codex login`. Their
own tools stay off. Your plan's limits and terms apply. With `ANTHROPIC_API_KEY` set, Claude Code may bill
that key.

No coding agent? Use a key or a local model:

| `--provider` | Key | `--model` |
| --- | --- | --- |
| `anthropic` | `ant auth login` or `ANTHROPIC_API_KEY` | optional |
| `openai` | `OPENAI_API_KEY` | needed |
| `gemini` | `GEMINI_API_KEY` | needed |
| `openrouter` | `OPENROUTER_API_KEY` | needed |
| `ollama` | none | needed |
| `custom`, with `--base-url` | `SCUBADIVE_API_KEY` | needed |

`scubadive key openai` saves a key in your password store. The model must accept images. If it has no tool
use, add `--text-actions`.

## Terminal

```sh
scubadive run "Make a shopping list in the notes app"
```

| | |
| --- | --- |
| `--approve each` | asks before every action (default) |
| `--approve risky` | asks before sending, deleting and other risky actions |
| `--approve auto` | never asks; only for disposable machines |
| `--afk` | a second model approves while you are away |
| `--show-me` | points at each step; you do it |
| `--chat` | type to steer it while it works |
| `--app Notes` | uses only that window; in the background on macOS |
| `--dry-run` | shows actions without doing them |
| `--log FILE` | records actions; typed text only as a length |

`scubadive run --help` lists the rest. Moving the pointer pauses it.

## More

```sh
claude mcp add scubadive -- scubadive mcp     # give your coding agent the computer
codex mcp add scubadive -- scubadive mcp
scubadive save standup "Read me today's meetings"
scubadive run @standup
scubadive remember "I use Firefox"            # a note for every task
scubadive dictate --whisper-model FILE        # hold the key, speak, and it types
scubadive say "Hello"
```

Notes are sent to the model, so keep secrets out.

## Limits

- Text on the screen can trick the model, and the second model too. Your approval is the protection.
- `risky` partly trusts the model's own judgement.
- Screenshots are not redacted. Keep private things closed.

## Tested

Claude Opus 5.5 did 20 of 20 [short tasks](../bench/run.py) on Linux X11, median 15 s, one run each, through
the `claude` command.

| | |
| --- | --- |
| macOS | one small test window and a simulated desktop; not the whole screen |
| Codex | one task in the test window |
| Wayland | Sway only, with a scripted model |
| API keys | mock servers only |
| Voice | virtual microphone on Linux |
| Windows | not run |
