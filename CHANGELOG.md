# Changelog

All notable changes to Marsa are listed here. Versions follow
[Semantic Versioning](https://semver.org/).

## v0.4.0 (2026-12-28)

- Remote desktops in a tab: VNC and RDP (Windows, xrdp) are kinds in "New session",
  and `vnc host` and `rdp user@host` work in quick connect. The desktop takes the size
  of its pane, is scaled to it or shown pixel for pixel; it has full screen, a menu for
  keys such as Ctrl+Alt+Del, a clipboard shared as text, and can go through SSH
  servers. Marsa asks before it trusts an RDP server's certificate.
- X11 forwarding without setting anything up: when no `DISPLAY` is set, Marsa uses the
  X server that runs, or starts the one installed (VcXsrv or Xming on Windows, XQuartz
  on macOS, Xwayland under Wayland).
- X11 forwarding finds XQuartz's socket on macOS.
- tmux windows as tabs: "Open tmux windows as tabs" in the Terminal menu, or type
  `tmux -CC`, here or on a server. tmux's windows and panes become tabs and panes of
  Marsa with their scrollback, and follow changes made elsewhere.
- Mosh: tick "Run the shell over Mosh" in an SSH session, or use `mosh user@host` in
  quick connect and `marsa mosh` on the command line. The shell stays through sleep, a
  new network and lost packets; files and tunnels keep using SSH. The server needs the
  `mosh` package.
- Building Marsa needs Rust 1.94 or later (it was 1.89).
- "All commands" closes when you press its button again or click anywhere else, such
  as the terminal; before, only running a command or Esc closed it.
- The SFTP panel no longer misses a server reached with `ssh` inside a session when
  Enter was pressed again while it connected, on a slow link, when the command was
  pasted with its newline, or when it wrapped in a narrow pane.

## v0.3.0 (2026-12-28)

- New start page: a radar of your servers (which answer, and how fast), what needs
  attention, this computer live with its IP addresses and the programs listening on
  its ports, and the processor, memory and disk of the Linux servers you have open.
  Watching servers is off until you switch it on; "Ping" on the radar asks each
  server once without it. The connect field, the new session cards and the recent
  sessions are gone from it (`recent.txt` is no longer used); quick connect and
  "New session" are in the toolbar.
- Post-quantum SSH: `sntrup761x25519-sha512` beside `mlkem768x25519-sha256`, so
  servers from OpenSSH 8.9 on are covered; login and server keys of the type
  `ssh-mldsa44-ed25519` (OpenSSH 10.6).
- "New SSH key" in Tools, and `marsa keygen`, make post-quantum and Ed25519 keys.
- The status bar says whether an SSH session is post-quantum, and with what it is
  protected.
- "Refuse a server without it" (`post_quantum_only`) in a session's settings.
- A known server is asked for the type of key it is known by.
- A session that lost its connection stops trying to reconnect after 10 minutes and
  waits for Enter.
- Lock screen: after an hour away (or another time), or with Ctrl+Shift+L, Marsa
  shows a black window until you type your password. Sessions go on behind it.
  Off until you choose a password in Settings ▸ Lock screen.
- `profiles.toml` is written so that only you can read it (Linux, macOS).

## v0.2.1 (2026-12-25)

- Windows: Marsa opens without a terminal window behind it. The command line is
  `marsa.com`, beside `marsa.exe`; typing `marsa` in a terminal finds it.
- Windows: the installer has pages: it asks for the folder and whether to put a
  shortcut on the desktop. An update keeps both choices.
- The window has Marsa's own icon in its title bar.

## v0.2.0 (2026-12-24)

- New session window in pages (General, Connection, Forwarding, Terminal,
  Automation), each kind with the pages it needs: what every session needs is on
  the first, a dot marks pages with settings, and a mistake opens its page. Folders
  can be chosen from a list.
- SSH tunnels as a kind of new session: local, remote and SOCKS tunnels that run
  without a tab, made in a form drawn as the way connections go, listed in Tools ▸
  SSH tunnels. A key file can be chosen for the SSH server, and for the host behind
  it, which Marsa then logs in to as well. They share a
  login per server, reconnect by themselves, can start with Marsa, and show their
  connections and traffic. Kept as `[[tunnel]]` in the profile file.
- Forwards on `localhost` take connections on both 127.0.0.1 and ::1; before, only
  on the one the system names first.
- "Reconnect" in a tab's right-click menu (also "Reconnect tab" in the Session
  menu and the command palette) connects the tab's remote sessions again in
  place, even one that still looks alive, as after the computer slept.
- `ssh` typed inside a session opens that server's files in the SFTP panel
  too, beside the session's own; `exit` closes them.
- Files dragged from a file manager are uploaded under Wayland as well. While
  dragging, a large "Drop to upload" over the SFTP panel and a frame around the
  window show that they can be dropped anywhere in it.
- Selecting text with the mouse scrolls when the pointer goes above or below
  the pane, faster the further out and the longer it is held there (up to 16
  times).
- The mouse wheel scrolls the history faster the longer it is turned without a
  pause, up to 16 times. Programs that use the wheel themselves get it as before.
- Selected text keeps its colours, on a rounded band from teal to violet with a
  label counting the lines or characters.
- Plain text is shown in many colours in `less`, `vi` and other full-screen
  programs too.
- Every package includes the license and `THIRD-PARTY-LICENSES.txt`, the licenses
  of the libraries and fonts Marsa is built with.
- `marsa.exe` has an icon, and Windows shows its name, version and publisher.

## v0.1.0 (2026-12-18)

The first release.

### Sessions

- SSH (password, key file, agent; `~/.ssh/config` with `Include`, `Match` and
  `ProxyJump`), host key checks against `known_hosts`, jump hosts, SOCKS5 and
  HTTP proxies, local/remote/dynamic tunnels, X11 forwarding.
- Serial (baud, data bits, parity, stop bits, flow control, port list), raw
  TCP, Telnet, and local shells.
- Sessions that stay up: SSH keep-alives that never give up, and dropped
  sessions reconnect by themselves.
- Miftah: answers password prompts inside a session (sudo, su, nested SSH)
  from saved users.

### Window

- Tabs named after their profile, split panes, a session tree with folders,
  quick connect bar, command palette, menus and toolbar, start page.
- GPU-drawn terminal: 256 and true colour, bold/italic/underline, cursor
  shapes and blink settings, scrollbar with search hits, Ctrl+wheel zoom.
- Colour schemes: built-in (Solarized, Dracula, Gruvbox, Nord, One Dark,
  Tango) and imported iTerm2 `.itermcolors` files; colours in plain output.
- Scrollback search (plain and regex), right-click menu, middle-click paste,
  a confirmation window for pastes of several lines.
- Settings in pages (General, Appearance, Output colours, Mouse, Keyboard
  shortcuts, Miftah), with shortcuts you can record yourself.
- Broadcast input, snippets, macros, triggers, session logging.

### Files

- SFTP panel that follows the shell's directory, with a transfer queue and
  editing of remote files in a local editor.
- SCP, and XMODEM, YMODEM and ZMODEM (with auto-start) over any session.

### Moving in

- Import from OpenSSH config, PuTTY and MobaXterm; encrypted export and
  import of profiles.
- Optional check for a newer release at start (off by default; nothing is
  downloaded by itself).

### Known limitations

- Packages are not signed: macOS needs right-click > Open the first time,
  and Windows SmartScreen may ask for confirmation.
- x86_64 only on Linux and Windows (macOS builds are universal).
- WindTerm session import and MobaXterm serial bookmarks are not supported
  yet; font ligatures are not drawn.
