# Compatibility matrix

What Director runs on and works with, and how each was checked. "Tested" means an automated test in this repository runs it; "stand-in" means the test talks to a local imitation of the real service; "not tried" means nothing here has run it. Spec §129. Last updated 2026-12-23.

## Operating systems

| Platform | CLI and server | Desktop app | How it is checked |
|---|---|---|---|
| Windows 11 x86_64 | Tested | Installed, used and updated by the `desktop-e2e` workflow; also checked by hand | Full suite on every push (`windows-latest`); the developer machine |
| Linux x86_64 (glibc) | Tested | Installers (deb, AppImage) built by the release workflow; not run by hand | Full suite on every push (`ubuntu-latest`); WSL on the developer machine |
| Linux x86_64 (static, musl) | Built, without the OS keychain (keys come from the environment) | No | `linux-static` job runs `director --version`; used by the SWE-bench adapter |
| macOS arm64 | Tested from 2026-12-23 | Installer (dmg) for both kinds of Mac built by the release workflow; not run by hand | Full suite on every push (`macos-latest`) |
| macOS x86_64 | Cross-built by the release workflow | In the same dmg; not run by hand | Build only |

No release has been made with signing keys yet: Windows SmartScreen and macOS Gatekeeper warn on first launch. Signing needs the project's own certificates (backlog B-12).

## Toolchains

| What | Version |
|---|---|
| Rust | 1.97.0 (pinned in `rust-toolchain.toml` and CI), edition 2024 |
| Node.js (desktop UI build) | 24 |
| Tauri | 2 |
| Python (benchmark adapter only) | 3.12 |

## Model providers

All speak HTTP APIs Director calls directly. Each preset is tested against a stand-in server; none was called for real from this repository (no keys here).

| Preset | API | Checked |
|---|---|---|
| anthropic | Anthropic Messages | Stand-in |
| openai | OpenAI Chat Completions | Stand-in |
| gemini | Gemini generateContent | Stand-in |
| openrouter, groq, deepseek, xai, mistral, together, fireworks, cerebras, moonshot, qwen, zai, minimax | OpenAI-compatible | Stand-in (shared client) |
| ollama, lmstudio, vllm, llamacpp | OpenAI-compatible on this computer | Stand-in; local servers were not started by the tests |
| openai-compatible | Any OpenAI-compatible server at a URL you give | Stand-in |

## Agent CLIs

Every agent CLI in Orca's catalogue is in the registry (`director agents`), 46 launch commands. Their launches, arguments, first prompts, permission flags, account folders (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`) and MCP configuration are tested with stand-in programs. None was launched for real by the tests. Session import reads the documented on-disk formats of Claude Code and Codex, tested with sample sessions.

## Storage, compute and connectivity (Phase 9)

| What | Checked |
|---|---|
| A folder (external drive, network share) | Tested |
| S3-compatible storage (Amazon S3, R2, B2, Wasabi, MinIO, GCS interoperability) | Stand-in implementing Signature V4 and conditional writes |
| Director's relay | Tested (real relay in-process); live connections of phones with the page's JavaScript in Node and in headless Edge, not on a real phone |
| SSH hosts with Linux or macOS | Stand-in, and OpenSSH's server on Linux; keys with and without a passphrase, new and changed host keys |
| SSH hosts with Windows | The real OpenSSH server of Windows on GitHub's machine, with `cmd` and with PowerShell as its shell, in the workflow `windows-host`; keys with and without a passphrase |
| WSL | Tested where WSL exists |
| A machine for one workspace | Stand-ins for the provider and for `ssh`; no provider's account was used |
| Hetzner Cloud, DigitalOcean | Stand-ins of their APIs; no machine was created |
| Gmail, Google Calendar | A stand-in of Google's sign-in and APIs; no real account was used |

## Editors, terminals and browsers

| What | Checked |
|---|---|
| Terminal: PowerShell, cmd, bash, zsh through a pseudo-terminal | Tested on Windows and Linux |
| Built-in browser: Chrome, Edge, Brave or Chromium of the computer | Tested with Chrome and Edge on Windows, and with what GitHub's Linux and macOS machines have |
| A profile of it in a window (extensions, saved passwords, passkeys) | A real window on each system, in the workflow `browser-window`. A real passkey and an extension from a store: not checked |
| Languages: English, Spanish, German, French, Japanese, Korean, Brazilian Portuguese, Russian, Turkish, Chinese (simplified, traditional) | Every text is there and fits its place, in the app and on the page for phones. Written by a model; nobody who speaks them has read them yet |
| Other apps: UI Automation (Windows), accessibility (macOS), AT-SPI (Linux with X11) | A real window on each, in the workflow `other-apps`. Wayland: names only, not checked |
| Phones: Android emulator, iOS simulator | Android 14 and the simulator of GitHub's Xcode, in the same workflow. A real phone on a cable: not checked |

## Known gaps

What is not supported or not checked is in `docs/BACKLOG.md`, which is the complete list of remaining requirements.
