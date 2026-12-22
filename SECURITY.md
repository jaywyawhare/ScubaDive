# Security

Report problems privately: [new advisory](https://github.com/jaywyawhare/ScubaDive/security/advisories/new).
Leave out keys, screenshots of your screen and private text. Fixes go into the latest release only.

## What goes where

| Data | Goes to | Kept |
| --- | --- | --- |
| Screenshots, controls on screen, task, notes | The model service you chose. Nothing for "open Notes" and other steps that need no model | By that service, under its terms |
| Voice | macOS: the system recognizer, on your Mac. Elsewhere: whisper.cpp, or the service you set with `--listen-url` | Not kept |
| Spoken replies | The system voice, or the service you set with `--speech-url` | Not kept |
| Keys | Your system password store | Until `scubadive key` removes them |
| Settings, notes, saved tasks | Files in your user folder | Until you delete them |
| `--log` | A file you name. Typed text only as a length | Until you delete it |
| Phone | Your own devices, through Tailscale. Nothing goes through a ScubaDive server | Not kept |
| Website | Umami counts visits, without cookies. The program sends nothing | By Umami |

## Rules every change keeps

- Approvals and safety checks run on your computer. A timeout, error or unclear answer means no.
- The model can make a check stricter, never looser. Approvals are never taken by voice.
- Password fields are blacked out before a screenshot goes to a model. Shortcuts that lock the computer or log out
  are never sent.
- The phone link needs the secret from the code on your screen and your own Tailscale account. Without
  both it shows nothing. It ends when you stop sharing or quit.
- No key or private text in logs, issues or the repository.
