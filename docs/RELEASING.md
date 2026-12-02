# Releasing Parcel

For maintainers. A release is a set of files on a GitHub release, plus a signed manifest the app reads.

## 1. Build

```sh
cargo test --locked
scripts/bundle-macos.sh dist            # Parcel.app in ./dist
```

Sign the app with a **Developer ID Application** certificate (`PARCEL_SIGN_IDENTITY="Developer ID Application: ..."`)
and notarize it, or macOS shows a warning on first launch:

```sh
ditto -c -k --keepParent dist/Parcel.app dist/Parcel-aarch64-apple-darwin.zip
xcrun notarytool submit dist/Parcel-aarch64-apple-darwin.zip --keychain-profile <profile> --wait
xcrun stapler staple dist/Parcel.app
ditto -c -k --keepParent dist/Parcel.app dist/Parcel-aarch64-apple-darwin.zip   # the stapled one
shasum -a 256 dist/Parcel-aarch64-apple-darwin.zip
```

## 2. The manifest

`latest.json`, one entry per channel (`stable`, and others if you use them), one artifact per target triple:

```json
{
  "stable": {
    "version": "0.2.0",
    "date": "2026-12-20",
    "changes": [{ "kind": "new", "title": "What changed, in a short line", "detail": "", "icon": "folder-sync" }],
    "artifacts": {
      "aarch64-apple-darwin": {
        "url": "https://github.com/parcelrs/parcel/releases/download/v0.2.0/Parcel-aarch64-apple-darwin.zip",
        "sha256": "<the shasum above>"
      }
    }
  }
}
```

`kind` is one of `new`, `fixed`, `faster`, `improved`.

## 3. Sign it

The app refuses a manifest at its own address unless `latest.json.sig` beside it is a valid Ed25519 signature
of the exact bytes of `latest.json`, made with the release key whose public half is `UPDATE_KEY` in
`src/update.rs`.

```sh
cargo run --release --example release_sign -- sign ~/.parcel-release/update-signing.key dist/latest.json
```

Upload `latest.json`, `latest.json.sig` and the artifacts to the GitHub release (`gh release create`).
Sign again after any edit to `latest.json`, even a space.

## The signing key

The private key is `~/.parcel-release/update-signing.key` on the maintainer's machine. It is **not** in the
repository and must never be. Back it up somewhere private (a password manager): without it no update can be
published to existing installs, and anyone who has it can publish one. To make a new key:

```sh
cargo run --release --example release_sign -- keygen <new-key-file>
```

then put the printed public key in `UPDATE_KEY`. Installs that carry the old key will not accept updates signed by
the new one, so they need one manual install of a build that has it.

## Notices

When dependencies change, regenerate the third-party notices (CI checks this):

```sh
python3 scripts/third-party-notices.py
```
