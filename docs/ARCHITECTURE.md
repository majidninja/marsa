# Architecture

## Crates

| Crate | Role |
|-------|------|
| `wharfterm-core` | Sessions, transports, profiles. No UI code. |
| `wharfterm` | The application binary (window and command line). |
| `wharfterm-term` | Terminal emulation: wraps a VT parser/grid behind our own API (`Terminal`: feed bytes, read cells). No other crate uses `alacritty_terminal` types. |

### Command marks (OSC 133) in `wharfterm-term`

alacritty has no per-line attributes and does not count lines scrolled into
the history, so marks are kept in a side table (`marks.rs`) as absolute lines.
Scrolling is measured with an anchor: before each advance the newest history
line's first cell gets a fresh, unique underline colour (Wharfterm never draws
underline colours), and afterwards the distance it moved up is the number of
lines scrolled, even with a full history; the cell then gets its old data
back. History cells are never rewritten, so the anchor cannot be overwritten.
This runs only while marks exist. Chosen over zero-width characters (they
would show up in copied text) and over wrapping alacritty's `Handler` (about
70 methods to forward).

## The session model

Every connection type returns the same `wharfterm_core::Session`:

- UI to transport: `Input::Data`, `Input::Resize`, `Input::Close`
- transport to UI: `Event::Data`, then exactly one final `Event::Closed`

Anything that is a plain byte stream (TCP, serial, Telnet after option
handling) is run by `Session::from_stream`. Transports with their own event
loop (SSH channels, local PTY) build a `Session::channel()` pair and drive the
`Backend` half themselves. The UI never knows which transport it is talking to.

## Chosen building blocks

These are decisions, not suggestions. Change one only with a written reason in
the commit message.

| Need | Choice | Why |
|------|--------|-----|
| Async runtime | `tokio` | Required by the SSH stack; mature on all three platforms. |
| SSH | `russh` | Pure Rust: no OpenSSL or libssh to ship or cross-compile. |
| SFTP | `russh-sftp` | Runs over a `russh` channel. |
| tmux | own code (`wharfterm_core::tmux`) | Control mode (`tmux -CC`) is lines of text over any session. A pane looks for its start in the output; from there the client answers for tmux and makes one `Session` per tmux pane. `window/tmux_tabs.rs` keeps the tabs in step with what tmux reports: tmux decides the windows and sizes, the window only tells it the room and the focus. |
| Mosh | own code (`transport::mosh`) with `ocb3` + `aes` (AES-128-OCB) and `miniz_oxide` (zlib) | The protocol is small once SSH does the login. A server screen that does not start at the one shown is left unacknowledged instead of being kept beside it, so no second terminal grid is needed. Pure Rust on all three platforms. |
| Remote desktops | `wharfterm_core::desktop` | A desktop is a `Session` (its end, and an empty `Event::Data` for "something new") with a `Desktop` beside it: the picture (`Frame`) and what is done in it (`Act`). `desktop_view.rs` draws both protocols the same way. |
| VNC | own code (`transport::vnc`), `des` for its password | The protocol is small. No encryption of its own is offered: it goes through an SSH server where that matters. |
| RDP | `ironrdp` (with `-tokio`, `-tls`), TLS by `rustls` + ring; `sha2` for fingerprints | Pure Rust with network level authentication; FreeRDP would be a C library to ship on every platform. Its futures cannot move between threads, so each session has its own. Accepted certificates are kept in `known_desktops`. Needs Rust 1.94. |
| X server | the user's (`wharfterm_core::x_server`) | Found or started, not written: an X server of our own would be larger than Wharfterm. |
| SCP | own code over an SSH exec channel | The protocol is small. |
| Serial | `tokio-serial` (`serialport`) | Works on Linux, Windows, macOS. |
| Local shell | `portable-pty` | ConPTY on Windows, openpty elsewhere. |
| Terminal emulation | `alacritty_terminal` | Proven VT parser and grid; we do not write our own. |
| GUI | `egui` / `eframe` (wgpu) | One native binary per platform, GPU text, no webview. |
| Secrets | `keyring` | OS keychain / Credential Manager / Secret Service. |
| Clipboard reads, primary selection | `arboard` | Already in the build through egui-winit; egui itself only reads the clipboard inside Paste events. |
| Right-to-left text | own `rtl.rs` (no crate) | Arabic joining via the Unicode presentation forms and reversed right-to-left stretches, cell for cell; egui has no shaper, and a full one (`rustybuzz`) is the ligatures decision under "Needs owner". Glyphs from system fonts (`fonts::MONO_FALLBACKS`), none bundled. |
| Colour emoji | `ttf-parser` + `png` (own `emoji.rs`) | egui draws outlines in one colour; the system's bitmap emoji font (CBDT/sbix PNGs) gives the pictures. Both crates were already in the build through egui; none bundled. |
| Window icons | `egui-phosphor` (regular) | Phosphor icon font (MIT) as egui glyphs; replaces emoji-font symbols, same look on every OS. |
| File dialogs | `rfd` (default features) | The system's open-file dialog: the XDG desktop portal on Linux (pure Rust, no GTK at build time), native on Windows and macOS; MIT. |
| Local time (SFTP dates) | `chrono` (no default features, `clock`) | The system's time zone on all three platforms (tz database on Unix, the Windows API on Windows); already in the build through a dependency, adding it pulled in no new crates. Logs and timestamps stay UTC (`session_log::timestamp`). |
| This computer's name (`file://` links) | `gethostname` | `ls --hyperlink` names the host in `file://host/path`; links to files of other hosts are refused. Already in the build through x11rb; Windows, macOS and Linux. |
| This computer's processor, memory, disks, network | `sysinfo` (`system`, `disk`, `network`) | One API on all three platforms; MIT. Held at 0.38: later versions need a newer Rust than ours. |
| Programs listening on ports | `listeners` | Ports with their programs on Linux, Windows and macOS; MIT. |
| Config paths | `directories` | Correct per-OS config and data locations. |
| TCP keep-alive timing | `socket2` | tokio cannot set it; already in the build through tokio; same API on all three platforms. |
| HTTPS for the opt-in update check | `ureq` 3 (`rustls` + ring, webpki-roots, `json`) | Blocking and small (one GET in `spawn_blocking`); pure Rust TLS with built-in roots, nothing to install or ship on any platform. |
| Encrypted export (`bundle`) | `argon2` (Argon2id) + `aes-gcm` (AES-256-GCM) | Audited RustCrypto crates, pure Rust on all three platforms, already in the build through russh. |
| Files dropped under Wayland (`wharfterm-drop`) | `wayland-client`, `wayland-backend`, `rustix`, `raw-window-handle` | winit 0.30 reports drops on X11, Windows and macOS only. All four already in the build through winit; Linux and BSD only. Remove the crate once winit does it. |
| Icon and details in `wharfterm.exe` | `winresource` (build only, no default features) | Runs the platform's resource compiler (`rc.exe`, or `windres` for mingw); MIT; nothing of it ends up in the program. The icon is made from the SVG by `scripts/windows-icon.py`. |

## Rules

- `unsafe` is forbidden workspace-wide. If a dependency boundary truly needs
  it, isolate it in its own crate and justify it in the commit message.
- Passwords and passphrases are never written to profiles, logs or crash output.
- Unknown SSH host keys and RDP certificates are never accepted silently.
- Network and disk work never runs on the UI thread.
- Platform-specific code goes behind `cfg` in one module per concern, with the
  same public API on every platform.
