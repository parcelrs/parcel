# Security

## Reporting a problem

Please report security problems privately, through GitHub's
[private vulnerability reporting](https://github.com/parcelrs/parcel/security/advisories/new), and not as a
public issue. Say what you found, how to reproduce it and what it could lead to. You will get an answer within a
few days, and a fix or a plan within a few weeks; credit is given if you want it.

## What matters most here

Parcel handles things worth protecting, so these are the areas to look at:

- **Credentials.** Server passwords and passphrases are stored in the system keychain, and only if the user
  chooses to. Private keys are read from the path you give.
- **Host keys.** SFTP connections verify the server's host key; a changed key is refused, not accepted silently.
- **Updates.** The update manifest has to carry an Ed25519 signature from the release key built into the app,
  and each download is checked against the SHA-256 in that manifest.
- **The phone companion.** Frames are encrypted end to end (AES-256-GCM); the relay in `relay/` forwards bytes
  it cannot read.
- **Agents.** Parcel starts coding agents in the user's own folders with the user's own settings. It does not
  read their sign-ins.

## Supported versions

Only the latest release is supported.
