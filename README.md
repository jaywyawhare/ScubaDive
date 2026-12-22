![ScubaDive. Next-gen computer use. For all. A diving helmet with a cursor in its porthole.](assets/banner.png)

# ScubaDive

**Next-gen computer use. For all.** Runs on the Claude Code or Codex you already have. No API key.
macOS, Windows and Linux.

![The bar: type a task, watch it work, allow each action](assets/bar.png)

```sh
curl -fsSL https://github.com/jaywyawhare/ScubaDive/releases/latest/download/install.sh | sh
scubadive                  # set up once
```

Windows: `irm https://github.com/jaywyawhare/ScubaDive/releases/latest/download/install.ps1 | iex`. From source: `cargo install --path .` (Rust 1.95+).

Or tell Claude Code or Codex:

```text
Install ScubaDive from https://github.com/jaywyawhare/ScubaDive with its install script, add it as an
MCP server with `claude mcp add scubadive -- scubadive mcp` (or `codex mcp add`), then run
`scubadive doctor` and tell me what to allow.
```

Tap Right Option (Right Control on Windows and Linux) and type a task. Hold Escape to stop. Use it [from your
phone](docs/usage.md#phone) too.

> **Early version.** [20 of 20 simple tasks](docs/usage.md#tested) done on Linux. Barely tried on macOS,
> not on Windows. It sees your whole screen, so use a virtual machine.

[Usage](docs/usage.md) · [Security](SECURITY.md) · [Contributing](CONTRIBUTING.md) · [Apache 2.0](LICENSE) · Not affiliated with any
model provider.
