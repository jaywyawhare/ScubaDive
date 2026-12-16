# Contributing

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test --test agent -- --ignored           # one small task with your claude
cargo test --test native -- --ignored          # moves the pointer
cargo test --test speech -- --ignored          # plays silence
dbus-run-session -- tests/linux/run.sh x11     # or wayland, in a virtual machine
```

## Benchmark

20 tasks in a throwaway Linux desktop. Uses paid API calls.

```sh
docker build -f bench/Dockerfile -t scubadive-bench .
mkdir -p results && chmod 777 results
docker run --rm --shm-size 1g -e ANTHROPIC_API_KEY -v ./results:/results scubadive-bench
```

To use your own Claude Code, run `python3 bench/claude_cli.py`. Pass its key as `SCUBADIVE_API_KEY` and add
`--relay host.docker.internal:PORT --provider custom --base-url http://127.0.0.1:4000
--model claude-opus-5-5 --text-actions`.

## Release

Push a tag such as `v0.1.0`. CI drafts the release. The programs are not signed.

## Website

Plain files in `site/`. On Vercel, set it as the root directory. Put the Umami ID and repository URL in
`site/config.js`, and the full address in `og:image`.

## Rules

- Safety checks run locally. A timeout, error or unclear answer means no.
- The model can make a check stricter, never looser.
- Approvals are never taken by voice.
- Only the user writes notes.
- No key or button stays held after an action.
- Pass untrusted text by stdin, environment or argument, never inside a script.
- Tests that touch the real desktop are `#[ignore]`.
- Original work only.
