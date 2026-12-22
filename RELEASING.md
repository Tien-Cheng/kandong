# Releasing

Pushing a `v*` tag runs [`release.yml`](.github/workflows/release.yml): it tests, builds `Kandong.app`, signs it with the "Kandong Self-Signed" certificate, publishes `Kandong-<version>.zip` and `Kandong.dmg` as a GitHub Release with an `appcast.xml` for self-update (see [ADR 0007](docs/adr/0007-self-update-with-sparkle.md)), and updates the cask in [Tien-Cheng/homebrew-tap](https://github.com/Tien-Cheng/homebrew-tap). Installed copies (0.4.0 and later) find the new release within a day through `releases/latest/download/appcast.xml`.

```sh
git tag v0.2.0 && git push origin v0.2.0
```

Tags with a `-` (`v0.2.0-beta.1`) are published as prereleases with no appcast, and leave the cask alone, so installed copies don't update to them.

## The disk image

`Kandong.dmg` is for installing by hand: its window shows how to get past Gatekeeper (`scripts/make-dmg.sh`; edit the steps in `scripts/dmg/make-background.swift`). Its name has no version, so `releases/latest/download/Kandong.dmg` always works. Self-update and Homebrew use the zip.

To test the first launch as a new user, download the DMG in a browser, which marks it as quarantined; one built locally isn't blocked.

## macOS 26

Kandong runs on macOS 26 but builds with Xcode 27, and no hosted runner has both, so CI only checks that the app launches on macOS 26 (`scripts/launch-check.sh`); its tests run on macOS 27. Before a release that changes Apple Intelligence or other OS-version-specific code, try a Lookup, a screenshot and a long text on a macOS 26 Mac.

## Why self-signed

Releases aren't notarized, since that needs a paid Apple Developer account, so users click **Open Anyway** on first launch. Signing every release with the same certificate still matters: macOS ties Accessibility and Screen Recording grants to the signing identity, so an update signed with the same certificate keeps them, while ad-hoc builds would make users re-grant on every update. **Don't lose the certificate.** A new one makes every user re-grant permissions once.

## One-time setup

Secrets on this repo (Settings → Secrets and variables → Actions):

| Secret | What |
|---|---|
| `SIGNING_P12_BASE64` | The "Kandong Self-Signed" identity as a base64 `.p12`. Create it with `scripts/make-signing-identity.sh --export id.p12`, which prints the `gh secret set` commands. |
| `SIGNING_P12_PASSWORD` | That `.p12`'s password (printed by the same script). |
| `TAP_DEPLOY_KEY` | Private half of an SSH key whose public half is a **write** deploy key on `Tien-Cheng/homebrew-tap`. |
| `SPARKLE_ED_PRIVATE_KEY` | Sparkle's EdDSA private key, which signs each update. Export it with Sparkle's `generate_keys --account kandong -x key.txt`, then `gh secret set SPARKLE_ED_PRIVATE_KEY < key.txt` and delete the file. |

## The feedback relay

Feedback goes through a Cloudflare Worker, `kandong-reports` (`worker/`), which files it as issues on the private `Tien-Cheng/kandong-reports` (see [ADR 0012](docs/adr/0012-feedback-through-a-relay.md)). Releases don't deploy it. After changing it, **deploy it before releasing an app that needs the change**:

```sh
cd worker && pnpm install && pnpm test && pnpm run deploy
```

- **The token:** the `GITHUB_TOKEN` secret is a fine-grained token with only Issues: read and write, on only `kandong-reports`. When it expires, Feedback fails with "Kandong's report service isn't working right now": make a new one and run `pnpm wrangler secret put GITHUB_TOKEN`.
- **Spam:** set `ACCEPTING_REPORTS` to `"false"` in `wrangler.jsonc` and deploy.
- **Its address** is in every installed copy (`KandongReportURL` in `scripts/build-app.sh`), so it has to keep working. To try a local relay, run `pnpm dev` and build with `KANDONG_REPORT_URL=http://localhost:8787`.

## The update key

Installed copies only accept an update signed by the EdDSA key whose public half is `SUPublicEDKey` in `scripts/build-app.sh`. The private half is in your login Keychain (account `kandong`, created by Sparkle's `generate_keys`). **Don't lose it either:** without it, installed copies can't update, and users would have to download a new version by hand. Back it up with `generate_keys --account kandong -x` and store the file somewhere safe. Sparkle's tools come in its release tarball (`Sparkle-2.10.0.tar.xz`, `bin/`).

To try an update locally, build with `KANDONG_FEED_URL=http://127.0.0.1:8765/appcast.xml` and a `KANDONG_BUILD` number, then serve a higher-numbered build's zip and `scripts/make-appcast.sh` output with `python3 -m http.server 8765`.

The identity also lives in your login keychain, so local `scripts/build-app.sh` builds use the same certificate. To move it to another Mac, export it from Keychain Access (My Certificates → Kandong Self-Signed → Export).
