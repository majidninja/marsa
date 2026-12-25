# Code signing policy

**Today, no Marsa download is signed.** This page says how Windows releases are to
be signed, who may do it, and how to check a download in the meantime.

We plan to sign the Windows files through the SignPath Foundation, which signs open
source projects for free. That needs their approval, which Marsa does not have yet.
If it is given, this line will apply, and Windows will name SignPath Foundation as
the publisher:

> Free code signing provided by [SignPath.io](https://about.signpath.io/),
> certificate by [SignPath Foundation](https://signpath.org/)

## What gets signed

- Only Marsa's own Windows files: `marsa.exe`, `marsa.com` and the `.msi` installer.
- Only files built by [GitHub Actions](../.github/workflows/release.yml) from a
  version tag of this repository. Nothing built on somebody's own computer.
- Each release is approved by hand before it is signed.

## Who does what

| Role | Who |
|---|---|
| Authors: may change the code | [majidninja](https://github.com/majidninja) |
| Reviewers: check every change sent by others | [majidninja](https://github.com/majidninja) |
| Approvers: allow a release to be signed | [majidninja](https://github.com/majidninja) |

Everyone with a role must use two-step login (multi-factor authentication) on GitHub
and on SignPath.

## Privacy

This program will not transfer any information to other networked systems unless
specifically requested by the user or the person installing or operating it.

- Marsa connects to the servers you tell it to, including those of saved tunnels you
  set to start with it.
- The check for a newer version is off until you turn it on. It then asks GitHub for
  the latest release when Marsa starts; GitHub sees your IP address, as with any
  visit, under [its own privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
- There is no telemetry, no account and no advertising.

## Check a download

Every release has a `SHA256SUMS` file. Compare its line with what you get from:

```sh
sha256sum marsa-linux-x86_64.AppImage                    # Linux
shasum -a 256 marsa-macos-universal.dmg                  # macOS
certutil -hashfile marsa-windows-x86_64.msi SHA256       # Windows
```

This shows that the file is the one on the release page. It does not make Windows
trust it.

## Report a problem

If a file that claims to be Marsa looks wrong, please open an
[issue](https://github.com/majidninja/marsa/issues).
