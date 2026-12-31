<div align="center">

<img src="packaging/linux/wharfterm.svg" width="96" alt="Wharfterm icon">

# Wharfterm

**One harbor for all your servers.**

SSH, SFTP, tunnels, remote desktops, serial, Telnet and local shells in one fast native app.<br>
Written in Rust, for Linux, Windows and macOS.

[![Release](https://img.shields.io/github/v/release/majidninja/wharfterm?color=138072)](https://github.com/majidninja/wharfterm/releases/latest)
[![License: GPL v3+](https://img.shields.io/badge/license-GPLv3%2B-138072)](LICENSE)
![Platforms](https://img.shields.io/badge/Linux%20%C2%B7%20Windows%20%C2%B7%20macOS-2b3a55)

[**Download**](#download) · [**Post-quantum**](#post-quantum-ssh-ready-for-the-computers-of-tomorrow) · [**Compare**](#wharfterm-mobaxterm-and-windterm) · [**Features**](#features) · [**Manual**](docs/manual.md) · [**Changelog**](CHANGELOG.md)

<img src="docs/images/demo.gif" width="100%" alt="Wharfterm in 20 seconds: the start page with a radar of the saved servers, a log read on one server, a second pane on another, its files in the SFTP panel beside the shell, the command list, and the light theme">

</div>

Wharfterm is a terminal and remote-access client for system administrators,
developers and network engineers. Your servers, routers and console cables sit
in one session tree, and tabs, splits, search and logging work the same way for
all of them.

## Post-quantum SSH: ready for the computers of tomorrow

<img src="docs/images/post-quantum.svg" alt="Animation: someone records an SSH session today. Years later a quantum computer breaks the X25519 lock, but the ML-KEM lock holds and the recording stays unreadable" width="100%">

Someone can record your encrypted traffic today and keep it until a quantum
computer can open it. It is called *harvest now, decrypt later*, and passwords,
keys and customer data are worth waiting for. Wharfterm closes that door now:

- **Nothing to set up.** Every connection asks for a post-quantum key exchange
  first: ML-KEM, or sntrup761 on servers back to OpenSSH 8.9.
- **Post-quantum login keys.** Make an ML-DSA key in the app with a few clicks,
  for servers with OpenSSH 10.6 or later.
- **See it, don't guess.** A badge on every SSH session says whether it is
  post-quantum, and with what.
- **Be strict where it matters.** One tick makes a session refuse any server
  without it, for its files and tunnels too.
- **Two locks, not one.** Each new method works together with a proven classical
  one. An attacker has to break both.

<img src="docs/images/post-quantum-session.png" alt="A session in Wharfterm with the Post-quantum badge in the status bar, and the details: key exchange mlkem768x25519-sha256, server key and login key ssh-mldsa44-ed25519">

## Highlights

### Miftah: passwords at the prompt

<img src="docs/images/miftah.png" alt="A key label after a password prompt, offering to fill the password of postgres">

You run `su - postgres`, and Wharfterm already knows whose password is wanted. Press
Enter and it is typed for you, from your system's keychain. It works for `sudo`,
`su` and `ssh` inside a session, and in several languages. A prompt is only text
the server printed, so Enter fills a password only in a session where you saved
or used it before; anywhere else Wharfterm says so and waits for Shift+Enter. When a
connection drops, Wharfterm reconnects and takes you back to the user you had become.
[How it works](docs/manual.md#miftah-passwords-inside-a-session)

### Tunnels you can see

<img src="docs/images/tunnel.png" alt="The SSH tunnel form, with a picture of the connection from this computer through the SSH server to a database">

Local, remote and SOCKS tunnels are drawn the way the connection goes, so there
is no `-L` or `-R` to remember. They run without a tab, reconnect by themselves
and can start with Wharfterm.

### Output that is easy to read

<img src="docs/images/colours.png" alt="Plain server output with addresses, dates, sizes, warnings and errors in colour">

Errors, warnings, addresses, paths and dates get colours even when the program
prints plain text, in `less` and `vi` too. Choose the colours and add words of
your own.

### Files beside the shell

<img src="docs/images/sftp.png" alt="The SFTP panel beside a terminal, with several files selected">

The SFTP panel follows the shell's directory. Drag files in, queue transfers, or
edit a remote file in your own editor.

### Remote desktops in a tab

<img src="docs/images/desktop.png" alt="A Linux desktop open in a Wharfterm tab over VNC, with buttons for its size, special keys and full screen above it">

Windows and Linux desktops open beside your shells, over RDP or VNC. A desktop can
take the size of its tab, be scaled to it or fill the screen. Copy and paste text
both ways, and reach desktops behind an SSH server without making a tunnel first.
[How it works](docs/manual.md#remote-desktops)

### Shells that survive the train

With **Mosh**, a shell stays open through sleep, a new network and lost packets.
With **tmux**, windows and panes on the server become tabs and panes here, and are
still there tomorrow.
[Mosh](docs/manual.md#mosh) · [tmux](docs/manual.md#tmux-windows-as-tabs)

## What makes Wharfterm powerful

- **Passwords at the prompt.** Miftah fills `sudo`, `su` and `ssh` passwords
  inside a session, from your system's keychain.
- **Back where you were.** After a dropped connection, Wharfterm reconnects and
  becomes the same user again, with the passwords you saved.
- **Files follow you from server to server.** Type `ssh db1` inside a session and
  the SFTP panel opens the files of `db1` too.
- **Post-quantum from end to end.** Key exchange, login keys, a badge that shows
  it, and a switch that refuses servers without it.
- **Tunnels that look after themselves.** Drawn as a picture, reconnecting on
  their own, with no tab to keep open.
- **A start page that works for you.** A radar of your servers, this computer's
  load and listening ports, and the health of the Linux servers you have open.
- **Desktops, shells and files in one window.** RDP and VNC desktops sit in the same
  tabs, splits and session tree as SSH, and go through the same SSH servers.
- **Windows of remote programs, without setup.** X11 forwarding starts the X server
  you have installed when it is needed.
- **No limits and no paid edition.** Every feature, any number of sessions and
  tunnels, at home and at work, with all of the source open.

## Wharfterm, MobaXterm and WindTerm

| | **Wharfterm** | **MobaXterm** | **WindTerm** |
|---|---|---|---|
| **Runs on** | Linux, Windows, macOS | Windows | Linux, Windows, macOS |
| **Price** | Free | Free Home edition; Professional $69 per user | Free |
| **Limits when free** | None | 12 sessions, 2 SSH tunnels, 4 macros | None |
| **Source code** | All open, GPL-3.0+ | Closed | Partly open, Apache-2.0 |
| **SSH, Telnet, serial, SFTP** | ✅ | ✅ | ✅ |
| **Post-quantum key exchange** | ✅ ML-KEM, sntrup761 | ✅ ML-KEM | Not listed |
| **Post-quantum login keys (ML-DSA)** | ✅ | Not listed | Not listed |
| **Refuse servers that are not post-quantum** | ✅ | Not listed | Not listed |
| **Fills `sudo` and `su` passwords at the prompt** | ✅ | Not listed | Not listed |
| **SFTP on a server reached by typing `ssh` in a session** | ✅ | Not listed | Not listed |
| **Saved passwords** | System keychain | Master password | Master password |
| **SSH tunnels** | ✅ | ✅ | ✅ |
| **Type into many sessions at once** | ✅ | ✅ | ✅ |
| **Colours in plain output** | ✅ | ✅ | ✅ |
| **Lock screen** | ✅ | Not listed | ✅ |
| **X11 forwarding** | ✅ | ✅ | ✅ |
| **X server** | Starts VcXsrv, XQuartz or Xwayland for you | ✅ Built in | Not listed |
| **Remote desktop (RDP, VNC)** | ✅ | ✅ | Not listed |
| **Mosh** | ✅ | ✅ | Planned |
| **tmux integration** | ✅ | Not listed | ✅ |

<sub>Checked in December 2026 against MobaXterm 26.7
([features](https://mobaxterm.mobatek.net/features.html),
[editions](https://mobaxterm.mobatek.net/download.html)) and WindTerm 2.7.0
([README](https://github.com/kingToolbox/WindTerm),
[releases](https://github.com/kingToolbox/WindTerm/releases),
[guide](https://kingtoolbox.github.io/)). "Not listed" means we
did not find it there, not that it is impossible. Something wrong or out of date?
Please [open an issue](https://github.com/majidninja/wharfterm/issues). MobaXterm and
WindTerm belong to their owners, who have no part in Wharfterm.</sub>

## Features

| | |
|---|---|
| **Connect** | SSH, Mosh, serial, Telnet, raw TCP, local shells, RDP and VNC desktops |
| **SSH** | Passwords, keys and agent, `~/.ssh/config`, jump hosts, SOCKS5 and HTTP proxies, X11 forwarding that starts your X server |
| **Post-quantum** | ML-KEM and sntrup761 key exchange whenever the server has it, ML-DSA login keys made in the app, and a badge that shows what protects each session |
| **Lock screen** | A black window that asks for your password after a while away; sessions keep running behind it |
| **Transfer files** | SFTP, SCP, XMODEM, YMODEM, ZMODEM |
| **Organise** | Session folders, tabs, split panes, quick connect, command palette |
| **Automate** | Type into many panes at once, snippets, macros, login steps, highlight and notify rules |
| **Terminal** | GPU-drawn, true colour, regex search, links, session logs, timestamps, hex view |
| **Make it yours** | Built-in colour schemes, iTerm2 and Windows Terminal imports, your own shortcuts |

**Careful with secrets.** Saved passwords live in the operating system's
keychain, never in Wharfterm's config files. Unknown host keys are never accepted
silently. The check for new versions is off until you turn it on. Found a
security problem? Please [report it privately](SECURITY.md).

## Download

| System | File |
|---|---|
| **Windows** | [Installer (.msi)](https://github.com/majidninja/wharfterm/releases/latest/download/wharfterm-windows-x86_64.msi) · [Portable (.zip)](https://github.com/majidninja/wharfterm/releases/latest/download/wharfterm-windows-x86_64.zip) |
| **macOS 11+** | [Apple silicon and Intel (.dmg)](https://github.com/majidninja/wharfterm/releases/latest/download/wharfterm-macos-universal.dmg) |
| **Debian, Ubuntu** | [.deb](https://github.com/majidninja/wharfterm/releases/latest/download/wharfterm-linux-x86_64.deb) |
| **Fedora, RHEL 10, openSUSE** | [.rpm](https://github.com/majidninja/wharfterm/releases/latest/download/wharfterm-linux-x86_64.rpm) |
| **Other Linux** | [AppImage](https://github.com/majidninja/wharfterm/releases/latest/download/wharfterm-linux-x86_64.AppImage) · [.tar.gz](https://github.com/majidninja/wharfterm/releases/latest/download/wharfterm-linux-x86_64.tar.gz) |

Or with a package manager:

```sh
# Windows (Scoop)
scoop bucket add majidninja https://github.com/majidninja/scoop-bucket
scoop install wharfterm

# macOS (Homebrew)
brew install --cask majidninja/tap/wharfterm
```

Linux and Windows builds are for x86_64. On Linux, Wharfterm needs glibc 2.35 or later
(Ubuntu 22.04, Debian 12, RHEL 10 or newer). More in the
[manual](docs/manual.md#installing).

> [!IMPORTANT]
> **The packages are not signed yet.**
> - **Windows 11 with Smart App Control on** blocks Wharfterm ("we could not verify its
>   publisher"), and has no way to allow a single app. We are working on signed
>   releases.
> - **Other Windows PCs** may ask first: choose *More info*, then *Run anyway*.
> - **macOS**: open Wharfterm the first time with right-click > Open.

### Code signing policy

What will be signed, by whom, and what Wharfterm sends over the network:
[Code signing policy](docs/code-signing.md).

## Moving from another client?

Bring your sessions with you:

```sh
wharfterm import openssh                    # hosts from ~/.ssh/config
wharfterm import putty sessions.reg         # a PuTTY registry export
wharfterm import mobaxterm export.mxtsessions
```

## Also on the command line

```sh
wharfterm ssh admin@10.0.0.5
wharfterm serial /dev/ttyUSB0 115200
wharfterm scp backup.tar.gz admin@10.0.0.5:/tmp/
```

## Build from source

With Rust 1.94 or later:

```sh
git clone https://github.com/majidninja/wharfterm.git
cd wharfterm
cargo build --release    # the program is target/release/wharfterm
```

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how the code is laid out.

## Contributing

Wharfterm is young and moving fast. Bug reports and ideas are welcome in the
[issues](https://github.com/majidninja/wharfterm/issues). For code, please read
[CONTRIBUTING.md](CONTRIBUTING.md) and the [Contributor License Agreement](CLA.md)
first.

## License

Copyright (C) 2026 Majid Ali

Wharfterm is free software under the
[GNU General Public License v3.0 or later](LICENSE), and comes without any
warranty. The libraries and fonts it is built with keep their own licenses, listed
in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
