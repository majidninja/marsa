# Changelog

All notable changes to Wharfterm are listed here. Versions follow
[Semantic Versioning](https://semver.org/).

## v0.5.0 (2026-12-31)

The app has a new name: **Wharfterm**. Nothing else changes in how it works.

- The program is `wharfterm` (`wharfterm.exe` on Windows, `Wharfterm.app` on
  macOS), the packages are `wharfterm-linux-x86_64.deb` and so on, and the
  project lives at <https://github.com/majidninja/wharfterm>.
- Your settings come with you. At its first start Wharfterm moves the
  profiles, snippets, appearance and session logs of an earlier version to
  its own directories, and a password saved in the keychain is found again
  the first time its session needs it. Files made with `export` before this
  version still import.
- Windows: the installer replaces the earlier version. On Linux and macOS
  remove the earlier package or app yourself; the two do not share files.
- Scoop: `scoop install wharfterm`. Homebrew:
  `brew install --cask majidninja/tap/wharfterm`.
- Environment variables that began with the earlier name begin with
  `WHARFTERM_` (`WHARFTERM_CONFIG_DIR`, `WHARFTERM_DEBUG_MIFTAH`).

## v0.4.4 (2026-12-29)

- Windows: Wharfterm starts on a computer without the Visual C++ Redistributable.
  The program needed `vcruntime140.dll`, which a fresh Windows does not have,
  and would not start there. The C runtime is now part of `wharfterm.exe` and
  `wharfterm.com`, and the release build checks that it stays so.
- Wharfterm can be installed with Scoop on Windows
  (`scoop bucket add majidninja https://github.com/majidninja/scoop-bucket`,
  then `scoop install wharfterm`) and with Homebrew on macOS
  (`brew install --cask majidninja/tap/wharfterm`).

## v0.4.3 (2026-12-29)

Faster to connect and lighter on the processor.

- SSH logs in on one connection. Every way of logging in (the agent's keys,
  a key file, the saved password) used to get a connection of its own, so a
  profile with a saved password connected three times before the shell was
  there. Now they are tried one after the other on the same connection, as
  OpenSSH does; on a link with 64 ms round trips that took about 1.3 s off
  the 2.8 s a login needed. A server that ends the connection meanwhile (too
  many refused tries, or a password question left open for long) is
  connected to again without a word.
- A server that says it takes no keys is not offered any, and one that wants
  a key and then a password gets both on its one connection.
- The tab opens at the click. It says "Connecting to ..." until the session
  is there; closing it meanwhile gives the connection up. A connection that
  cannot be made takes the tab away again and says why, as before.
- Output in a tab that is not shown no longer draws the window for every
  piece of it: at most four times a second, for the tab's name and marks. A
  busy program in a background tab had the window drawing about 20 frames a
  second.
- Menus and popups are there at once, without fading in.

## v0.4.2 (2026-12-29)

- The start page asks your servers only when you click "Ping". With "Watch
  servers" on, it used to connect once to every saved server each time Wharfterm
  started; now Wharfterm connects to none of them by itself. Until you click
  "Ping" the radar shows the button in its middle.
- "Watch servers" now only reads the load, memory and disk of servers with an
  open session. Switching it on or off no longer asks the servers again, and
  the answers of the last ping stay.

## v0.4.1 (2026-12-29)

Security: the findings of a review of the code. Update if you connect to servers
you do not fully trust, or import files from other people.

- Miftah gives a saved password by itself only in a session where you saved or
  used it before. Everything it reads at a prompt is text the server printed,
  so a server could show another server's prompt and be given its password. In
  any other session the label says so, and Shift+Enter allows it there. Passwords
  saved before ask once in each session.
- After a reconnect, Miftah fills only the password the step it walks asks for,
  and types a command again only if it does nothing but switch (`su`, `sudo`,
  `ssh` with plain words) or you typed it there yourself.
- A password changed with `passwd`, or saved over another, keeps the one before
  it until a login with the new one worked; if that is refused, "Put it back"
  restores it.
- A password you type at a prompt Miftah recognised goes to the focused pane
  only, like a filled one: not to a broadcast, not into a recorded macro.
- SFTP: a server can no longer place downloaded files outside the folder you
  chose by listing names with `../` or a path in them.
- SFTP after `ssh` inside a session: a host key the server in between vouches
  for no longer overrules a different one in your `known_hosts`, a saved
  password is only sent to a server whose key this computer knows or you
  accept, and a host name that server reports cannot add a line to
  `known_hosts` that trusts the key for other servers.
- ZMODEM no longer receives by itself: `sz` on the other side (or the same
  bytes in any output) opens "Receive files (ZMODEM)", and nothing is received
  before you press Start. Received files (ZMODEM, YMODEM) never replace a file:
  a taken name gets a number. Windows device names are refused.
- Importing a Wharfterm export from someone else takes nothing that runs by itself:
  the command of local shells, profiles that run a local program, login steps,
  X11 forwarding and settings other than the looks. Tick "I made this file
  myself" (`wharfterm import --own <file>`) to take a file of your own whole.
- "Edit on this machine" keeps its copy in a folder of your own instead of the
  shared temporary folder and removes it afterwards, opens scripts and
  shortcuts as text instead of running them, and on Windows no longer passes
  the file's name through `cmd`.
- Links: `file:` addresses that lead to another computer (`file:////server/...`)
  or to a program are refused in more forms.
- A profile cannot be named like another kind of keychain entry (`miftah:...`,
  `ssh://...`), which would have given it that entry's password.
- Login steps are switched off when their text has not come a minute after the
  step before, so the same words in a later output get no answer.
- When a server known by one type of host key shows a key of another type, the
  question says so instead of asking as for a new server.
- Session logs, exports and their folders are made readable by you alone; the
  profile file is no longer written through a link or a leftover file.
- A key file other users can read gets a warning.
- New setting "Programs may not put text on the clipboard (OSC 52)"; programs
  never write the clipboard while the window is locked, and a tab out of sight
  that does it is named in the status bar.
- `scp` downloads replace the local file only once the download is whole.
- Output can no longer slow the window down with very many shell marks, long
  runs of brackets after a link, or (in `known_hosts` and `~/.ssh/config`)
  patterns of many `*`.
- Secrets are wiped from memory when they are no longer needed.
- X11 forwarding is described as what it is: trusted, like `ssh -Y`.
- Releases: the build tools are fixed versions checked against their checksums,
  and each downloadable file gets a signed statement of where it was built
  (`gh attestation verify <file> --repo majidninja/wharfterm`).

## v0.4.0 (2026-12-28)

- Remote desktops in a tab: VNC and RDP (Windows, xrdp) are kinds in "New session",
  and `vnc host` and `rdp user@host` work in quick connect. The desktop takes the size
  of its pane, is scaled to it or shown pixel for pixel; it has full screen, a menu for
  keys such as Ctrl+Alt+Del, a clipboard shared as text, and can go through SSH
  servers. Wharfterm asks before it trusts an RDP server's certificate.
- X11 forwarding without setting anything up: when no `DISPLAY` is set, Wharfterm uses the
  X server that runs, or starts the one installed (VcXsrv or Xming on Windows, XQuartz
  on macOS, Xwayland under Wayland).
- X11 forwarding finds XQuartz's socket on macOS.
- tmux windows as tabs: "Open tmux windows as tabs" in the Terminal menu, or type
  `tmux -CC`, here or on a server. tmux's windows and panes become tabs and panes of
  Wharfterm with their scrollback, and follow changes made elsewhere.
- Mosh: tick "Run the shell over Mosh" in an SSH session, or use `mosh user@host` in
  quick connect and `wharfterm mosh` on the command line. The shell stays through sleep, a
  new network and lost packets; files and tunnels keep using SSH. The server needs the
  `mosh` package.
- Building Wharfterm needs Rust 1.94 or later (it was 1.89).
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
- "New SSH key" in Tools, and `wharfterm keygen`, make post-quantum and Ed25519 keys.
- The status bar says whether an SSH session is post-quantum, and with what it is
  protected.
- "Refuse a server without it" (`post_quantum_only`) in a session's settings.
- A known server is asked for the type of key it is known by.
- A session that lost its connection stops trying to reconnect after 10 minutes and
  waits for Enter.
- Lock screen: after an hour away (or another time), or with Ctrl+Shift+L, Wharfterm
  shows a black window until you type your password. Sessions go on behind it.
  Off until you choose a password in Settings ▸ Lock screen.
- `profiles.toml` is written so that only you can read it (Linux, macOS).

## v0.2.1 (2026-12-25)

- Windows: Wharfterm opens without a terminal window behind it. The command line is
  `wharfterm.com`, beside `wharfterm.exe`; typing `wharfterm` in a terminal finds it.
- Windows: the installer has pages: it asks for the folder and whether to put a
  shortcut on the desktop. An update keeps both choices.
- The window has Wharfterm's own icon in its title bar.

## v0.2.0 (2026-12-24)

- New session window in pages (General, Connection, Forwarding, Terminal,
  Automation), each kind with the pages it needs: what every session needs is on
  the first, a dot marks pages with settings, and a mistake opens its page. Folders
  can be chosen from a list.
- SSH tunnels as a kind of new session: local, remote and SOCKS tunnels that run
  without a tab, made in a form drawn as the way connections go, listed in Tools ▸
  SSH tunnels. A key file can be chosen for the SSH server, and for the host behind
  it, which Wharfterm then logs in to as well. They share a
  login per server, reconnect by themselves, can start with Wharfterm, and show their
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
  of the libraries and fonts Wharfterm is built with.
- `wharfterm.exe` has an icon, and Windows shows its name, version and publisher.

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
