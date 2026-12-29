# Releasing Octopus

A release is made by pushing a tag. The workflow `release` builds everything, and publishes it as a GitHub release.

```bash
node scripts/release.mjs set 1.2.0        # or 1.2.0-rc.1 for a release candidate
cargo update --workspace
(cd apps/desktop/src-tauri && cargo update --workspace)
(cd apps/desktop && npm install)
git commit -am "chore: 1.2.0" && git tag v1.2.0 && git push --follow-tags
```

To see that everything builds without publishing it, run the workflow by hand (`workflow_dispatch`) and look at its artifacts.

On every system the workflow starts the app it built, and publishes nothing when one does not stay open. The desktop app of 0.2.0 did not start, because it had no update key.

## What a release has

| File | For |
|---|---|
| `octopus-<cpu>-<system>` | The command line, for Linux, macOS and Windows |
| `Octopus_…-setup.exe`, `.msi`, `.dmg`, `.deb`, `.AppImage` | The desktop app, with `octopus` in it. The `.dmg` is for both kinds of Mac. A release candidate has no `.msi`, which cannot have such a version |
| `latest.json`, `Octopus.app.tar.gz` | What the app updates itself from |
| `SHA256SUMS`, `SHA256SUMS.sig`, `VERSION` | What `octopus update` checks |
| `octopus.rb`, `octopus-app.rb` | The Homebrew formula and cask |

## The key that updates are signed with

Without this key a release works, but the app does not install updates by itself: it says that there is one and opens its page. `octopus update` then checks the checksum only, and says so.

1. Make the key once, on a computer you trust, and keep a copy of it somewhere safe. **When it is lost, installed apps can never be updated again.**

   ```bash
   cd apps/desktop && npm run tauri -- signer generate -w ~/octopus-update.key
   ```

2. In the repository's settings, under *Secrets and variables, Actions*:
   - the variable `OCTOPUS_UPDATE_KEY`: what is in `octopus-update.key.pub`;
   - the secret `TAURI_SIGNING_PRIVATE_KEY`: what is in `octopus-update.key`;
   - the secret `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: its password.

Every build after that carries the public half, and takes only updates that this key signed, for the version they say they are.

## What the systems want to see

| Secret | What it is for |
|---|---|
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD` | A *Developer ID Application* certificate as base64 of the `.p12`, and its password. Without it macOS says that the app is from nobody it knows |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Notarization, which spares users that question |

Signing for Windows (Authenticode) is not in the workflow, because it depends on where the certificate is kept: see `bundle.windows` in [Tauri's documentation](https://v2.tauri.app/distribute/sign/windows/). Without it, SmartScreen asks when the installer is started by hand.

## Homebrew

Make a repository named `homebrew-<something>`, and set the variable `HOMEBREW_TAP` to `owner/homebrew-<something>` and the secret `HOMEBREW_TAP_TOKEN` to a token that may write there. Each release then goes into it, and users install with:

```bash
brew install owner/something/octopus              # the command line
brew install --cask owner/something/octopus-app   # the desktop app
```

Release candidates do not go there.

## How it is tried

`desktop-e2e` builds two versions of the app with a key made for that run, installs the first on a clean Windows computer, uses it, refuses an update that was changed on its way, and updates to the second.
