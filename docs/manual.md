# Wharfterm user manual

Wharfterm is a terminal and remote-access client: local shells, SSH, serial
ports, Telnet and raw TCP in tabs and split panes, with SFTP, SCP and
X/Y/ZMODEM file transfer. One program, the same on Linux, Windows and macOS.

Contents: [Installing](#installing) · [The command line](#the-command-line) ·
[The window](#the-window) · [File transfer](#file-transfer) ·
[Power features](#power-features) · [Where settings live](#where-settings-live)

## Installing

Each release on the project's GitHub page has these files:

| File | For |
|------|-----|
| `wharfterm-linux-x86_64.tar.gz` | Any 64-bit Linux: unpack and run `wharfterm/wharfterm` |
| `wharfterm-linux-x86_64.deb` | Debian, Ubuntu: `sudo apt install ./wharfterm-linux-x86_64.deb` |
| `wharfterm-linux-x86_64.rpm` | Fedora, RHEL, openSUSE: `sudo dnf install ./wharfterm-linux-x86_64.rpm` |
| `wharfterm-linux-x86_64.AppImage` | Any 64-bit Linux desktop: `chmod +x` it and run it |
| `wharfterm-windows-x86_64.msi` | Windows installer: asks for the folder and a desktop shortcut, and adds Wharfterm to the Start menu |
| `wharfterm-windows-x86_64.zip` | Windows without installing: unpack and run `wharfterm.exe` |
| `wharfterm-macos-universal.dmg` | macOS 11 or later (Apple silicon and Intel): drag Wharfterm to Applications |
| `wharfterm-macos-universal.tar.gz` | macOS command line: unpack and run `wharfterm/wharfterm` |
| `SHA256SUMS` | Checksums of the files above (`sha256sum -c SHA256SUMS`) |

Each file also has a signed statement that it was built by the project's own
workflow from the tagged commit. With GitHub's `gh` installed, check a download
with `gh attestation verify <file> --repo majidninja/wharfterm`.

The Linux files need glibc 2.35 or later: Ubuntu 22.04, Debian 12, RHEL 10 or
newer.

The packages are not signed yet (see the [code signing policy](code-signing.md)):

- **macOS**: open Wharfterm the first time with right-click > Open.
- **Windows, "Windows protected your PC"**: choose *More info*, then *Run anyway*.
- **Windows 11, "Smart App Control blocked an app that may be unsafe"**: Windows has
  no way to allow a single app here. Wharfterm runs only where Smart App Control is off
  (Windows Security ▸ App & browser control ▸ Smart App Control). Turning it off
  lowers the protection of the whole computer, and on some versions of Windows it
  cannot be turned on again without resetting Windows. If in doubt, leave it on and
  wait for a signed release.

On Windows, `wharfterm.exe` opens the window and `wharfterm.com`, beside it, is the
[command line](#the-command-line). In Wharfterm's folder, `.\wharfterm ssh admin@10.0.0.5`
finds the right one by itself. To install without the installer's pages:
`msiexec /i wharfterm-windows-x86_64.msi /qn INSTALLFOLDER="D:\Wharfterm" DESKTOPSHORTCUT=""`
(both are optional; an empty `DESKTOPSHORTCUT` means no shortcut).

To build from source instead: install Rust (stable) and run
`cargo build --release`; the program is `target/release/wharfterm`.

## The command line

`wharfterm` with no arguments opens the window. With arguments it runs one
session in the terminal you started it from:

| Command | What it does |
|---------|--------------|
| `wharfterm shell [program [args...]]` | The local shell (or a program) in a pseudo-terminal |
| `wharfterm ssh [user@]host[:port]` | An SSH session; reads `~/.ssh/config` |
| `wharfterm mosh [user@]host[:port]` | The same over [Mosh](#mosh), with the options of `ssh` |
| `wharfterm keygen` | Makes an SSH key, post-quantum unless told otherwise (see [Post-quantum SSH](#post-quantum-ssh)) |
| `wharfterm scp <from> <to>` | Copies one file; the remote side is `[user@]host[:port]:path` |
| `wharfterm serial <device> [baud]` | A serial port, 8N1, 9600 baud unless given |
| `wharfterm serial --list` | Lists this machine's serial ports |
| `wharfterm telnet <host> [port]` | A Telnet session (port 23 unless given) |
| `wharfterm tcp <host> <port>` | A raw TCP session in line mode |
| `wharfterm connect <profile-name>` | Opens a saved profile from `profiles.toml` (not VNC and RDP, which need the window) |
| `wharfterm import openssh [file]` | Adds the hosts of `~/.ssh/config` (or `file`) as profiles |
| `wharfterm import putty [file.reg]` | Adds PuTTY sessions from a registry export (Windows: from the registry when no file is given) |
| `wharfterm import mobaxterm <file>` | Adds the sessions of a MobaXterm `.mxtsessions` export |
| `wharfterm export [--with-secrets] <file>` | Writes profiles, snippets, highlight rules and appearance to `file`, encrypted with a passphrase you type twice; `--with-secrets` adds the passwords saved in the keychain |
| `wharfterm import <file>` | Adds what a Wharfterm export holds; names already there are kept. Nothing that runs by itself is taken (commands of local shells, login steps, X11 forwarding, settings other than the looks) |
| `wharfterm import --own <file>` | The same for a file you made yourself: it is taken whole |
| `wharfterm --version` | Prints the version |

Options for `ssh`:

| Option | Meaning |
|--------|---------|
| `-L [bind:]port:host:hostport` | Local forward: connections to `bind:port` here go to `host:hostport` from the server |
| `-R [bind:]port:host:hostport` | Remote forward: the server listens on `port` and sends connections here to `host:hostport` |
| `-D [bind:]port` | A SOCKS5 proxy here whose connections leave from the server |
| `-i keyfile` | Logs in with this private key first (before the agent and the other keys) |
| `-J host1,host2` | Connects through these jump hosts (`none` ignores `ProxyJump` from `~/.ssh/config`) |
| `-X` | Shows X11 programs of the server on this machine ([X11](#x11-programs)) |

Options for every session: `--log <file>` also writes the output to `file`;
add `--log-text` to write it as text with a UTC time per line.

In serial and Telnet sessions, Ctrl+] ends the session.

Unknown SSH host keys are never accepted silently: Wharfterm shows the key's
fingerprint and asks. A changed or revoked key (per `~/.ssh/known_hosts`)
refuses the connection.

## The window

The window opens on the start page (the Home tab, always first in the tab
bar) with the session tree on the left. It shows:

- **Radar**: your saved servers. The nearer the middle, the faster the answer
  (each ring is ten times slower than the one inside it); red at the rim is no
  answer. A ring instead of a dot means that only the gateway in front of the
  server could be asked (a login such as `me@server@gateway`), or that nothing is
  known. Click a server to connect, or to go to its tab when it is open. "Ping" in
  its corner asks every server once; nothing is asked until you click it.
- **What needs attention**: servers that do not answer, and disks and memory more
  than 90% full.
- **This computer**: processor (and each core), memory, the disk with your home
  directory, the network, its IP addresses (click one to copy it; the button beside
  them reads addresses and ports again at once), and the programs listening on a TCP
  port. "network" beside a port means that it does not listen on this computer only.
  Click a port to open it in the browser; right-click to copy its address or process number.
  Without administrator rights some systems list only your own programs.
- **Sessions**: a card for each, with its last answers if it was checked more than
  once (taller is slower, red is none) or, while a session to a Linux server is open,
  its processor, memory and disk. USB serial adapters show above them when plugged in.

Wharfterm asks the servers only when you click "Ping": it then connects once to each
server's port and hangs up, without logging in; servers may log that. It never does
so by itself, not when it starts either. With "Watch servers" on (also in Settings ▸
General; off at first), while the start page is shown, on servers
with an open session it reads `/proc` and `df` every 5 seconds over the same
connection; nothing is installed, and logins through a gateway are left alone.
Servers behind a jump host or a proxy are not asked. To open a local shell instead
of this page, choose "a local shell" on the General page of Settings.

Every session, whatever its protocol, is a terminal pane: tabs, splits,
search, logging and selection work the same for all of them. Each tab shows
the icon and colour of its kind of connection (red when the connection
dropped) and its close button; closing the last tab shows the start page.
A profile can have a tab colour ("Tab colour" in its form: none, or one of
eight swatches): its tabs get a stripe of it along the bottom, and the status
bar shows a square of it beside the connection.

Along the top, the menu bar (Session, Edit, View, Terminal, Tools, Help)
holds every command with its shortcut (once one menu is open, pointing at
another title opens it), and the toolbar holds the most used
ones: show or hide the sessions, new tab, new saved session, the quick
connect field, splits, SFTP for an SSH tab, find, and "All commands" (the
palette). The status bar along the bottom shows what the focused pane is
connected to, logging and broadcast, messages, and the terminal's size.

On macOS, Cmd replaces Ctrl+Shift in the shortcuts below.

| Keys | Action |
|------|--------|
| Ctrl+Shift+T / Ctrl+Shift+W | New tab / close pane |
| Ctrl+PageDown / Ctrl+PageUp | Next / previous tab |
| Ctrl+Shift+PageUp / PageDown | Move the tab left / right |
| Ctrl+Shift+E / Ctrl+Shift+O | Split the pane side by side / above and below |
| Alt+arrows | Focus the pane in that direction |
| Alt+Shift+arrows | Move the divider |
| Ctrl+Shift+C / Ctrl+Shift+V | Copy the selection / paste |
| Ctrl+Shift+F | Find in scrollback (Enter next, Shift+Enter previous, Esc closes) |
| Ctrl+Shift+B | Show or hide the session tree |
| Ctrl+Shift+L | Lock Wharfterm until you type your password (see [Lock screen](#lock-screen)) |
| Ctrl+Shift+P | The command palette |

The easiest way to change them is Edit ▸ Wharfterm settings ▸ Keyboard
shortcuts: search for a command, click its keys and press the new ones
(Esc cancels; the old key then goes to the program). Keys another command
has are asked about first, the X leaves a command without keys, and Reset
brings back the built-in ones. Save writes them to `[keys]`.

Your own keys go in the `[keys]` table of the profile file: a chord to a
command's name, or to `"none"` to leave the key to the program in the pane:

```toml
[keys]
"F2" = "new-tab"
"Ctrl+Shift+W" = "none"
```

Chords are `Ctrl`, `Alt`, `Shift` and `Cmd` (macOS) joined with `+` before
one key (`T`, `5`, `F2`, `Left`, `PageUp`, `Space`...). The names are the
palette's commands in lower case with dashes (`new-tab`, `close-pane`,
`split-side-by-side`, `find`, `session-tree`, `settings`, ...). A command's
own default keeps working too unless it is freed or given to another
command; menus and the palette show your key. A mistake in `[keys]` is
named once when the window opens. The copy and paste keys (Ctrl/Cmd with
C, X, V) can be freed or given to another command too, and `"palette"`
names the command palette (`"F1" = "palette"`).

Arabic, Persian and Hebrew are drawn with a system font that has them
(DejaVu Sans Mono and Liberation Mono on Linux, Courier New on Windows and
macOS): Arabic letters are joined and each stretch of right-to-left text
reads right to left, one letter per cell. Numbers inside right-to-left text
stay where they are, and lam-alef is not merged into one glyph.

Cursor: a filled yellow block by default; Settings ▸ Appearance ▸ Cursor
makes it a bar or an underline and can make it blink (`cursor = "bar"`,
`cursor_blink = true` in `[appearance]`). It never blinks while you type or
while the window is in the background, and a program's own choice (`vim`
asking for a bar in insert mode) wins while it runs.

Mouse: drag to select, double-click for a word, triple-click for a line,
Alt-drag for a block; middle-click pastes the selection. Hold the pointer
above or below the pane while dragging and the view scrolls that way and
selects on, faster the further out and the longer it is held, up to 16 times.
The marked text keeps its colours on a
band from teal to violet, with a label counting the lines or characters.
A paste of more
than one line (Ctrl+Shift+V, Paste in the menus, right or middle click)
first opens a "Paste N lines?" window: read or edit the text, then Paste
(Ctrl+Enter, Cmd+Enter on macOS) or Cancel (Esc). Settings ▸ Mouse turns
this off. Programs that use
the mouse (`htop`, `vim` with `:set mouse=a`) get it; the wheel scrolls
back, faster the longer it is turned without a pause (up to 16 times), and so
does dragging or clicking the scrollbar at the pane's right
(Settings ▸ Appearance ▸ Scrollbar hides it). Right-click in the terminal for a menu: Copy selection, Paste, Find,
Log, Transfer Binary (ZMODEM, YMODEM, XMODEM), a row of colour dots (with
text selected: every occurrence of that text gets that background, saved as
a window-wide highlight rule), Highlight Text... (the highlight editor with
the selection filled in), Select All (history and
screen), Clear Scrollback (the history), Clear Screen (keeps the line the
cursor is on at the top; the rest goes into the history), Clear All (both
cleared), Reset (Soft reset: cursor shown, modes, margins, colours and
character sets back to normal, mouse reporting off, text kept; Hard reset:
like a new terminal, text and history cleared) and Session Triggers... (the
session's profile in the form, for its login automation). While a program
uses the mouse, a plain right click is the program's: Shift+right-click
opens the menu. Links: hold Ctrl (Cmd on macOS) and point at an address
(`http://`, `https://`, `ftp://`, `file://`, `mailto:`, also one wrapped over
several rows) to underline it; Ctrl+click (Cmd+click) opens it in the
desktop's browser or mail program. Links programs make (OSC 8, as from
`ls --hyperlink` or `gcc`) work the same, and pointing at any link shows its
address in the status bar. Only those five kinds of address are opened, and
a `file://` one only when the file is on this computer and is not a program
(`.exe`, `.bat`, `.sh`, ...). Programs can copy to the clipboard (OSC 52:
tmux with `set -g set-clipboard on`, neovim's `clipboard=unnamedplus` over
SSH, `vim` with an OSC 52 plugin). Reading it is refused unless Settings ▸
Mouse ▸ "Programs may read the clipboard" is ticked (`osc52_read = true` in
`[appearance]`); then each request asks, naming the tab: Allow once or Deny
(Escape). To keep programs from copying as well, tick "Programs may not put
text on the clipboard" there (`osc52_no_write = true`). Nothing is copied while
the window is locked, and when a tab you are not looking at copies, the status
bar names it. Tabs: "+" opens one, "x" or a middle click closes it, a double click
renames it, drag to reorder, right-click for a menu (Duplicate, Browse files,
Broadcast input, Snippets, Transfer files, Send break).

### The command palette

Ctrl+Shift+P (Cmd+Shift+P) lists every command; type a few letters to
filter, Up/Down to choose, Enter to run. Esc, a click elsewhere in the window
or "All commands" again closes it. The commands:

| Command | What it does |
|---------|--------------|
| New tab | A new tab on the local shell |
| Close pane | Closes the focused pane (and its tab when it was the last) |
| Next tab | Switches to the tab on the right |
| Previous tab | Switches to the tab on the left |
| Move tab left | Moves the current tab one place left |
| Move tab right | Moves the current tab one place right |
| Duplicate tab | Opens the current tab's session again in a new tab |
| Reconnect tab | Connects the current tab's remote sessions again, in place (also in the tab's right-click menu): for a session that looks alive but is not, such as after the computer slept |
| Rename tab | Edits the tab's name |
| Split pane side by side | A new pane on the right of the focused one |
| Split pane above and below | A new pane below the focused one |
| Focus pane on the left | Moves the focus left |
| Focus pane on the right | Moves the focus right |
| Focus pane above | Moves the focus up |
| Focus pane below | Moves the focus down |
| Move divider left | Moves the divider next to the focused pane left |
| Move divider right | Moves the divider next to the focused pane right |
| Move divider up | Moves the divider next to the focused pane up |
| Move divider down | Moves the divider next to the focused pane down |
| Show or hide the session tree | The sidebar with saved profiles in folders |
| New saved session | The profile form for a new profile |
| Find in scrollback | The search bar of the focused pane |
| Copy selection | Copies the selected text |
| Paste | Pastes the clipboard into the focused pane |
| Log session to a file (raw) | Writes the pane's output, byte for byte, to a file |
| Log session to a file (text with times) | Writes the output as text with a UTC time per line |
| Stop logging | Stops the pane's log |
| Browse files (SFTP) | The file panel for the focused SSH session |
| Send a file (XMODEM) | Sends one file to the program on the other end |
| Send files (YMODEM) | Sends files with YMODEM |
| Receive files (YMODEM) | Receives files with YMODEM |
| Send files (ZMODEM) | Sends files with ZMODEM |
| Receive files (ZMODEM) | Receives files with ZMODEM (also opens by itself on `sz`) |
| Broadcast input to all panes of this tab | Typing goes to every pane of the tab |
| Broadcast input to all tabs | Typing goes to every pane |
| Broadcast input: add or remove this pane | Picks panes, in any tab, that share typing |
| Stop broadcasting input | Typing goes to the focused pane only |
| Edit snippets for every session | Named texts to send, shared by all sessions |
| Record typing into a new snippet (macro) | Records what you type in the focused pane |
| Stop recording and save the snippet | Opens the snippet window with the recording |
| Edit highlight and notify rules | Words to colour in the output, or to be told about |
| SSH tunnels | The Tunnels window: saved tunnels that run without a tab, see "Tunnels" |
| New SSH key (post-quantum) | Makes a key pair to log in with and shows the line for the server (see [Post-quantum SSH](#post-quantum-ssh)) |
| Lock Wharfterm | Hides the window behind a black screen until you type your password (Ctrl+Shift+L, Cmd+L on macOS); without one yet, opens the page to choose it (see [Lock screen](#lock-screen)) |
| Wharfterm settings | The settings window (Edit menu, or the gear at the right of the toolbar), in pages: General (start page or local shell, the local shell, SFTP, the update check), Appearance (theme, terminal colours, font size and file), Output colours, Mouse, Keyboard shortcuts, Miftah (its switches and saved users), Lock screen |
| Miftah: saved passwords and their settings | The settings window, where Miftah's label and save offer are switched and saved passwords are listed and deleted (see "Miftah: passwords inside a session") |
| Line timestamps on/off | Starts each output line with its time |
| Colours in plain output on/off | Shows text the program left uncoloured in many colours (numbers, paths, addresses, times, errors, successes); see "Colours in plain output" |
| Zoom in: bigger terminal text (Ctrl+wheel up) | Makes the terminal text a point bigger in every tab of the window; also Ctrl+mouse wheel (Cmd on macOS) or a pinch over a terminal. The status bar shows the size; click it to reset. Not saved: the size in Settings stays |
| Zoom out: smaller terminal text (Ctrl+wheel down) | A point smaller, down to 6 points |
| Reset zoom: terminal text at the Settings size | Back to the font size chosen in Settings |
| Hex view of the output on/off | Shows the output as hex bytes with text beside |
| Send break (serial, Telnet) | Sends a break signal |
| Open tmux windows as tabs | Starts tmux in the focused session, its windows as tabs of Wharfterm |
| Export profiles to an encrypted file | Like `wharfterm export`, from the window |
| Import profiles from an encrypted export | Like `wharfterm import <file>`, from the window; tick "I made this file myself" for `--own` |
| Check for a newer release at start on/off | Opt-in check of the project's latest release (nothing is downloaded) |

Snippets also appear, as "Send snippet: <name>".

### Sessions and quick connect

The session tree (on the left; Ctrl+Shift+B or "Sessions" in the toolbar
hides and shows it) lists the profiles of `profiles.toml` in folders, with
a search field. Click a profile to select it, double-click to open it in a
new tab; right-click to edit, duplicate
or delete it. "Duplicate" adds a copy named "name (copy)" just below it,
with the same saved password or passphrase. Right-click the empty part of the tree for "New session..."
and "New folder" (type the name in its submenu). Right-click a folder for
"New session here...", "New folder here", "Rename folder"
(its sub-folders and sessions follow) and "Delete folder" (what was in it
goes to the folder above). A folder made this way is kept in
`profiles.toml` as `folders = ["prod/web", ...]`, so it stays while empty. In the session form, "Test connection" connects
once with what is typed (SSH logs in, asking about a new host key and a
password as usual), says how it went and how long it took, and closes. Drag a session or a folder onto a folder (or
onto one of its sessions) to move it there, or below the last row for the
top level. "New" opens the profile form and "Import..." reads the
sessions of OpenSSH, PuTTY or MobaXterm. The toolbar's quick connect field
takes one line such as `ssh me@web:2222`, `mosh me@web`, `telnet switch.lan`,
`tcp 192.0.2.1:7`, `serial COM3 9600`, `vnc pi.lan:5901`, `rdp ada@pc-17`
(`rdp CORP\ada@pc-17` for a Windows domain) or `shell`.

When an SSH server asks for a password, Wharfterm asks you and offers to save it
in the operating system's keychain (never in `profiles.toml`). When a
connection drops, the pane says so and reconnects in place by itself, waiting
a little longer after each failed try (1, 2, 4 ... 30 s); Enter reconnects at
once. After 10 minutes without success it stops trying: the pane stays open with
its text, and Enter tries again, for another 10 minutes. A try that would need a password or an answer from you waits for Enter.
A profile can turn this off (`reconnect = false`, or the checkbox in its form).

### The session form

"New session" has the kinds along the top and the options in pages:

| Page | Options |
|------|---------|
| General | Server, login, name, folder and tab colour: enough for most sessions |
| Connection | Jump hosts, proxy, Mosh, reconnecting, keep-alive |
| Forwarding (SSH) | Tunnels of the session, X11 |
| Terminal | What Enter sends, logging to a file |
| Automation | Login steps, snippets |

VNC and RDP sessions have only the first two pages.

A dot marks a page where something is set. A mistake opens the page it is on.

### Tunnels

A tunnel runs without a terminal tab. Make one with "New session", kind
"SSH tunnel": the form shows the way connections go, with each field under the
machine it belongs to. The saved ones are listed by "Saved tunnels" in that
form, Tools ▸ SSH tunnels, or the count in the status bar.

| Kind | Use |
|------|-----|
| Local | A port here leads to a service behind the SSH server (`ssh -L`) |
| Remote | A port on the server leads to a service here (`ssh -R`) |
| Dynamic (SOCKS) | A SOCKS5 proxy here whose connections go out from the server (`ssh -D`) |

The server is a saved SSH session, whose password, key, jump hosts and proxy
are used, or another one typed in the form. "Use a key file" logs in with a
private key ("Browse" chooses the file); for a saved session, "Use another key
file" takes the place of its own key, and its saved password is not used then.

When the host a local tunnel leads to wants a login of its own, tick "This host
needs a key or password" under it and give its user, SSH port and key file.
Wharfterm then logs in to it over SSH, through the server, and connects to the port
on that host itself, so the port may be closed to everyone else.

Tunnels to the same server share one login. A port opened here takes connections from this computer only,
unless "Other computers may connect" is ticked.

Each tunnel shows whether it runs, for how long, its connections and its
traffic. A lost connection is made again by itself, waiting longer after each
try, for as long as it takes (untick "Reconnect by itself" to leave it down). Stop also ends the
connections the tunnel carries. Restart is for a tunnel that looks alive but
is not, as after the computer slept. "Start when Wharfterm opens" starts it with
the window. Double click edits a tunnel; the right click menu copies its
address, opens it in the browser, duplicates or deletes it. The status bar
counts the running tunnels. Tunnels stop when Wharfterm closes.

The forwards of open SSH tabs are listed below, and can be stopped there.

### Mosh

An SSH session dies with its connection. Over Mosh the shell stays: through
sleep, a change of network, and links that lose many packets. Tick "Run the
shell over Mosh" on the Connection page of an SSH session (`mosh = true` in
`profiles.toml`), type `mosh me@web` in the quick connect field, or run
`wharfterm mosh me@web`.

- **What the server needs**: the `mosh` package, and UDP ports 60000 to 61000
  open to you. Nothing has to run there beforehand.
- **How it goes**: Wharfterm logs in with SSH as always (keys, agent, jump hosts),
  starts `mosh-server`, and the shell then runs over UDP, encrypted with a key
  that came through SSH.
- **When the server is silent**, the status bar says for how long. What you type
  is kept and sent when the network is back. Wharfterm never gives up by itself; if
  the server was restarted, choose "Reconnect" in the tab's menu.
- **Files and tunnels** use the SSH connection. When that one is lost the shell
  goes on without them.
- **Behind a jump host**, the server's own address must be reachable from here:
  Mosh's UDP does not go through SSH.
- **What Mosh does not carry**: X11, and the shell's reports of its folder, so
  the SFTP panel does not follow `cd`. Fast output may skip lines on its way to
  the last screen, so they are missing in the scrollback and in logs.

### tmux windows as tabs

Terminal ▸ **Open tmux windows as tabs** types `tmux -CC attach || tmux -CC
new-session` in the focused session, on this computer or on a server. You can also type
`tmux -CC` yourself, with any options. Every tmux window becomes a tab and every tmux
pane a pane, with its own scrollback, search, selection and mouse.

- New windows, splits, names and closed panes follow in both directions, also when they
  are made from another terminal.
- In a tmux tab, "Split" and "Duplicate tab" make a tmux pane or window. The focus
  shortcuts work as usual; the "Move divider" shortcuts resize the tmux pane. Dividers
  cannot be dragged with the mouse there.
- Closing a tmux tab or pane asks first: **End it** ends what runs in it, **Detach**
  closes all of tmux's tabs and leaves everything running.
- The tab tmux was started in stays open and carries the connection. Press Esc in it to
  detach. When that tab closes or loses its connection, tmux keeps running on its side;
  open it again to get the tabs back.

### Remote desktops

A VNC or RDP session shows a desktop in its tab or pane. Make one with "New session"
▸ RDP or VNC, or type `vnc host` or `rdp user@host` in quick connect. Above the desktop:

| Button | What it does |
|--------|--------------|
| Match pane | The far side changes its size to the pane's, when it can (RDP starts with this) |
| Fit | The picture is scaled to the pane (VNC starts with this) |
| Actual size | Pixel for pixel, with scroll bars |
| Send keys | Ctrl+Alt+Del, the Windows key, Alt+Tab and others that this computer keeps for itself |
| Full screen | Only the desktop on the whole screen; the same button leads back |

- **Keyboard**: what you type goes there, except Wharfterm's own shortcuts. To free one,
  set it to `"none"` in `[keys]`.
- **Clipboard**: text copied there can be pasted here at once. Text copied here goes
  there when you press Ctrl+V in the desktop (Cmd+V on macOS), not before. Files and
  pictures are not shared.
- **Through SSH**: with servers in "Through SSH" (page Connection), the connection goes
  through them, and the host is a name the last one knows. A VNC server that listens
  only on its own machine is `localhost`.
- **When it ends**: a lost connection is made again like any other. If somebody else
  takes the desktop over, Wharfterm does not take it back until you press Enter.

**RDP** is always encrypted. Windows makes its own certificate, which nobody vouches
for, so Wharfterm shows the fingerprint and asks once per server; what you accept is kept in
`known_desktops` beside `profiles.toml`. If it changes later, Wharfterm asks again and says
so. The password goes with network level authentication (NTLM) where the server has it;
Kerberos, sound, drives and printers are not supported. An xrdp server
without its Unicode input method types only the letters of a US keyboard.

**VNC** is not encrypted, and its password is weak. Across a network you do not trust,
go through SSH. Logins other than the VNC password (macOS accounts, VeNCrypt) are not
supported.

### X11 programs

With "Forward X11" (page Forwarding of an SSH session) or `wharfterm ssh -X`, windows of
programs on the server open on this computer. That needs an X server here:

- **Linux**: your desktop has one. Under a Wayland desktop without one, Wharfterm starts
  Xwayland, which shows the programs in one window.
- **Windows**: install [VcXsrv](https://github.com/marchaesen/vcxsrv) (or Xming).
- **macOS**: install [XQuartz](https://www.xquartz.org).

Forward X11 only from servers you trust. A program shown on your screen this way has
the rights of any program on it, as with `ssh -Y`: it can read what you type into
other windows and look at them.

Wharfterm uses `DISPLAY` when it is set, else the X server that runs already, else it
starts the one installed. It stays open when Wharfterm closes. A server that Wharfterm started
lets in only programs that know its key, kept in `x-server-0.auth` beside `profiles.toml`.

### Post-quantum SSH

A large quantum computer could one day break the encryption SSH has used until
now, also for traffic recorded today. Wharfterm protects against that in two parts:

- **What is sent.** Wharfterm asks every server for a post-quantum key exchange
  first: `mlkem768x25519-sha256` (OpenSSH 9.9 and later) or
  `sntrup761x25519-sha512` (OpenSSH 8.9 and later). There is nothing to set up.
  Older servers still work, with the classical methods.
- **Who logs in.** Keys of the type `ssh-mldsa44-ed25519` cannot be forged with
  a quantum computer. The server needs OpenSSH 10.6 or later for them.

Both are hybrids: a post-quantum and a classical method together, and an
attacker has to break both.

The status bar says "Post-quantum" or "Classical" for the SSH session in the
focused pane; point at it for the key exchange, the cipher and the types of the
server's key and yours. With jump hosts it is about the server at the end.

To make a key, choose Tools ▸ New SSH key, or run `wharfterm keygen`:

| Option | Meaning |
|--------|---------|
| `-t mldsa44-ed25519` or `-t ed25519` | The type; post-quantum (the first) unless given |
| `-f file` | Where the private key goes (`~/.ssh/id_mldsa44_ed25519` or `~/.ssh/id_ed25519`); the public one goes beside it, with `.pub` |
| `-C comment` | A word to tell your keys apart |
| `--no-passphrase` | Do not ask for a passphrase: whoever has the file can use the key |

Files that exist are never overwritten. Add the line it shows to
`~/.ssh/authorized_keys` on the server, and choose the key file in the session's
settings.

"Refuse a server without it", on the Connection page of a session, connects only
with a post-quantum key exchange. It holds for the session's files and tunnels
too, but not for its jump hosts, which only pass on what is encrypted already.

A server you know is still asked for the type of key you know it by, so a
post-quantum key added to it raises no question.

### Miftah: passwords inside a session

When a password prompt shows up inside a session, Wharfterm works out whose
password it wants and, if it has that password saved, shows a key label
right after the cursor: `postgres @ db-prod · Enter`. Press Enter with
nothing typed and Wharfterm types the password for you; Esc hides the label and
you type it yourself.

Wharfterm recognises:

| Prompt | Whose password |
|---|---|
| `[sudo] password for alice:` | alice's, on the host the shell prompt names |
| `admin@10.0.0.5's password:` (ssh inside the session) | admin's, on 10.0.0.5 |
| `Password:` after `su - postgres` (or `su` alone: root) | postgres's, on the host the shell prompt names |
| `Password:` after `sudo ...` or `ssh [user@]host` | yours here, or that user's on that host |

Prompts are recognised in the server's language too: `Mot de passe :`,
`Passwort:`, `Contraseña:`, `Пароль:`, `كلمة المرور:` and others, any
`[sudo] ...` prompt, and `passwd`'s prompts in the common languages. After
`su`, Wharfterm counts a password as accepted only when the shell prompt that
follows is the new user's, whatever language the server answers in.

The host comes from a shell prompt of the usual `user@host` form
(`alice@db-prod:~$`, `[root@db ~]#`); without one, the session's host.

**A password is given only where you used it before.** Everything Wharfterm reads
at a prompt (the prompt, the name in it, the shell prompt, the command) is text
the server printed, and a server could print another server's prompt to be
given that server's password. So each saved password remembers the sessions it
was used in, by the user and host the session logs in to. In those, Enter fills
it. In any other session the label reads `not used in this session before ·
Shift+Enter allows it here`: press Shift+Enter if you did ask for it, then
Enter. A password filled in a session passes through the server that session
leads to, so allow it only where you would type it yourself. Passwords saved
before this rule (version 0.4.0 and earlier) ask once in each session.

You never set passwords up in advance. When you type a password yourself at
such a prompt and it works, Wharfterm asks under the cursor whether to save it
(**Save** / **Not now**). When a saved password is refused (`Authentication
failure`, `Sorry, try again`), it offers to forget it. Esc, or running two
more commands, puts the question away.

Passwords are kept in the operating system's keychain as `miftah:user@host`,
never in `profiles.toml` (the sessions a password was used in are beside it,
as `miftah-places:user@host`). A password, filled or typed by you at a prompt
Miftah recognised, goes to the focused pane only: never to the other panes of
a broadcast and never into a recorded macro. The
prompt does not echo it, so it reaches neither the screen nor a session log.
The label never shows in full-screen programs (vim, less) or while you are
scrolled back.

Miftah checks that a prompt really hides what is typed before it sends the
rest of a password: it types the first character alone and waits a moment. If
that character shows on screen, the prompt was not a real password prompt:
Wharfterm erases the character, sends nothing more, offers nothing more at that
prompt, and tells you so. That one character was sent and shown, so change
the password if you do not trust what you saw. A prompt that shows `*` for
each character is fine.

Wharfterm also follows who you become in a pane. Each time the shell prompt's
`user@host` changes (after `su`, `sudo -i`, `ssh`, or any other command), the
status bar shows the way there, e.g. `deploy@web1 → root@web1 →
postgres@web1`; `exit` back to an earlier prompt shortens it again.

When the connection drops and Wharfterm reconnects, it walks that way again by
itself: at the login prompt it types the first step's command (`sudo -i`,
`su - postgres`, `ssh db`), fills each password from the keychain (with the
same echo check), and goes on until you are back where you were, even in a
pane you are not looking at. It stops, and says why, at the first step that
has no saved password, whose password is refused, or whose prompt does not
come within 20 seconds. On the way it fills only the password its step asks
for, and only one used in this session before. It types a command again only
if it does nothing but switch (`su`, `sudo` or `ssh` with plain words), or if
you typed it here letter by letter: a command brought back from the shell's
history, or one with `;`, `|` or `&&` in it that was not typed here, stops the
walk at that step.

Miftah also changes passwords for you. Run `passwd` (or `passwd postgres`,
`sudo passwd`) and, when the current password is saved, the label at
`Current password:` reads `Enter: fill it, then set a new one`. Press Enter:
Wharfterm fills the current password, makes a new one (20 letters, digits and
`-_.,+=`, from the system's random source), types it at `New password:` and
again at `Retype new password:`, and saves it only once `passwd` says it was
updated. If `passwd` refuses it (`BAD PASSWORD`, `do not match`), the saved
password stays as it was. The password saved before is kept until a login
with the new one worked: if the new one is refused instead, Wharfterm offers to
**Put it back**. Where no current password is asked (root setting
another user's), the label at `New password:` offers to set a generated one.

If Miftah does not react to a prompt, start Wharfterm from a terminal with
`WHARFTERM_DEBUG_MIFTAH=1`: it then writes what it reads at the cursor, the
command it saw, its keychain lookups and its decisions to standard error
(never a password).

**Settings ▸ Miftah** (also "Miftah: saved passwords and their settings" in
the Edit menu and the command palette, which open on that page) turns the label
off and turns the offer to save off. Below, **Saved users** lists whose
passwords are saved, by user and host, with a filter and **Delete** on each;
deletions take effect when you press Save (Undo or Cancel keeps them). The list
(names only, never passwords) is kept in
`profiles.toml`:

```toml
[appearance.miftah]
offer = true          # the key label at password prompts (default true)
offer_saving = true   # ask to save a password that worked (default true)
restore = true        # after a reconnect, go back to the user you had become
saved = ["postgres@db-prod", "root@web-1"]
```

### Lock screen

Wharfterm can hide your sessions while you are away. Choose a password in
**Settings ▸ Lock screen**; there is no lock until you do. Then a black window
asks for it:

- after 60 minutes without a key or the mouse in Wharfterm, whether you left the
  computer or work in another program. Choose other minutes, or 0 for never;
- when you choose **Tools ▸ Lock Wharfterm** (`Ctrl+Shift+L`, `Cmd+L` on macOS);
- when Wharfterm opens, unless you untick it.

Sessions, tunnels and transfers go on while it is locked; no key, paste or
dropped file reaches them. After three wrong passwords you wait before the next
try, longer each time.

Wharfterm keeps only a salted Argon2id hash, in the `[lock]` table of
`profiles.toml`, and leaves it out of exports. **Forgot the password?** Close
Wharfterm (this ends its sessions) and delete the `[lock]` table. So the lock stops
people who walk up to your computer, not someone who can already open your
files: lock the computer itself too.

## File transfer

### The SFTP panel

When an SSH session connects, its SFTP panel opens on the right with the
server's home directory, over the session's own connection (nothing is asked
again). Each SSH tab has its own panel; the panel shown is the focused
tab's. "x" closes it, and "SFTP" in the toolbar, "Browse files (SFTP)" in the
tab's menu or the palette opens it again. To open it only when asked, choose
"when asked" under SFTP on the General page of Settings (`[appearance] sftp = "manual"`).

- **Moving around**: double-click a folder, or use Up, Refresh and the parts
  of the path above the list.
- **Selecting**: click an entry; Ctrl+click (Cmd+click on macOS) or a click
  on the check box at the left of a row adds or removes one; Shift+click
  selects a range; press on a row (or below the rows) and drag up or down
  to select the rows passed over, shown by a yellow band (hold Ctrl or Cmd
  to add them). On a row already selected, press beside the name, not on
  it: a press on the icon or name moves the files instead. "Select all" is in the
  right-click menu. The chip above the list counts what is selected; its "x",
  or a click below the rows, clears the selection.
- **Sorting and hidden files**: click "Name", "Size" or "Modified" above the
  list to sort by it (again: the other way round; folders stay first). Names
  starting with a dot are hidden; the eye button in the toolbar (or
  right-click below the rows, "Show hidden files") shows them. Hovering a row
  shows its permissions.
- **Keys**: while the pointer is over the list (or it was clicked last), Up
  and Down move, Shift+Up/Down extend, Ctrl+A (Cmd+A) selects all, Enter
  opens the folder or edits the file, Delete asks to delete, F2 renames,
  Backspace goes up a folder and Esc clears. These keys do not reach the
  terminal then; everything else does.
- **Download**: select files and folders, then "Download" (or right-click,
  "Download..."). Choose the local folder; folders are copied with everything
  in them. The folder is remembered for the next download (the first time,
  your Downloads folder is offered).
- **Upload**: "Upload" picks files (several at once), the button beside it a
  whole folder; both go into the folder shown. Or drag files and folders
  from the desktop's file manager anywhere onto the window (a frame around it
  and "Drop to upload" over the panel show while dragging).
- **Servers further on**: type `ssh db1` in the session and, once its prompt
  shows, the panel opens the files of `db1` too. The servers are listed above
  the path in the order you went (`deploy@web1 › ada@db1`): click one to see
  its files. `exit` closes that server's files, after its transfers and edits
  end, and shows the one before. "Follow the shell's folder" follows on the
  server the shell is on. Wharfterm logs in there with the keys on the server where
  you typed `ssh`, or else through it with the password you typed (kept in
  memory only, and only while Miftah offers passwords) or one saved; when that
  is not enough, "Log in" in the panel asks. A host key that server's
  `known_hosts` lists is taken as accepted. The shell prompt must show
  `user@host`, and the command must be a plain `ssh` (not an alias).
- **Right-click menu**: Download, Open (a folder), Edit on this machine,
  Rename, Delete (asks first; a folder goes with everything in it), Copy
  path, Select all, New folder. Right-click the empty space under the list
  for Upload, New folder and Refresh.
- **Edit**: double-click a file (or "Edit on this machine"): it opens in the
  desktop's program for it (`xdg-open`, `open` or `start`), and every save
  is uploaded until you press "Stop". The copy is kept
  in a folder of your own while you edit it and removed afterwards. A file the
  desktop would run instead of opening (a script, a shortcut) is copied with
  `.txt` after its name, so that it opens in an editor; it is uploaded under
  its own name.
- **The transfer list** under the files runs two transfers at a time, with a
  progress bar each: Pause, Resume, Cancel, Retry (after a failure) and
  "Clear finished".
- **A file that is there already**: before an upload or download writes
  over a file, the panel asks: Overwrite, Skip, or Rename (copies it as
  `name (1).txt`, the first free number). Tick "Do the same for the others"
  to answer once for every such file of that transfer.
- **Move on the server**: press on a selected row's icon or name and drag the selection onto
  a folder row or onto a parent folder in the path above the list. The
  folder is outlined while the pointer is over it; release to move (more
  than one item: the panel asks first).
- **Follow the shell's folder**: when ticked, the panel follows the shell's
  `cd`. The shell must report its directory (OSC 7, as Fedora's bash and fish
  do).

### SCP

`wharfterm scp <from> <to>` copies one file; the remote side is written
`[user@]host[:port]:path`, for example `wharfterm scp notes.txt me@web:` or
`wharfterm scp me@web:/var/log/syslog /tmp/`. It shows a progress line and
checks host keys like `wharfterm ssh`.

### XMODEM, YMODEM and ZMODEM

For serial lines and shells without SFTP: right-click the tab, "Transfer
files", then

- "Send a file (XMODEM)" after starting `rx file` on the other end;
- "Send files (YMODEM)" after `rb`; "Receive files (YMODEM)" after
  `sb file1 file2`;
- ZMODEM opens by itself: `sz file1 file2` on the other end opens "Receive
  files (ZMODEM)" with your Downloads folder filled in, and `rz` opens "Send
  files (ZMODEM)". Nothing is received before you press Start (any output can
  start such an offer), and a received file never replaces one you have: a
  taken name gets a number.

A progress window shows each transfer, with Cancel.

## Power features

**Broadcast input.** Tab menu "Broadcast input" (or the palette): "This tab"
sends typing and pastes to every pane of the tab, "All tabs" to every pane,
"Picked panes" to the panes you add one by one (in any tab). Panes that
receive are framed in orange. "Off" stops it.

**Snippets and macros.** "Edit snippets for every session" in the palette
keeps named texts; a profile can have its own (session form, "Automation" page).
Send one from the tab menu "Snippets" or the palette ("Send snippet: name").
"Record typing into a new snippet" records what you type in the focused pane
until "Stop recording and save the snippet", which opens the snippet window
with the recording as a new row to name.

**Highlight and notify rules.** "Edit highlight and notify rules": a text
(optionally in any case) and a colour paints it in every session; "notify"
puts a dot on the tab and asks the desktop for attention when the text
arrives in a tab you are not looking at.

**Login steps.** On the "Automation" page of the session form, "Login steps" answer prompts in order:
when the output shows the awaited text, Wharfterm sends your answer or the saved
password. Without a saved password, the pane asks you to type it. A step whose
text has not come a minute after the one before it is switched off, with those
after it: the same words in the output of a later command get no answer.

**Logging.** "Log session to a file" (raw or text with times) from the
palette, `--log` on the command line, or `log` in a profile for every
session of it.

**Colours in plain output.** Text a program prints without colours of its
own is shown in many colours: numbers, sizes and versions in purple, quoted
text in yellow, `ok` / `success` / `active` in green, `error` / `failed` /
`denied` / `refused` in red, warnings in amber, `password` / `root` /
`sudo` / `INFO` in blue, paths in cyan, IP addresses (IPv4 and IPv6), MAC
addresses, URLs and `user@host` in teal, dates and times in blue, file modes
(`-rw-r--r--`) in magenta, UUIDs, hashes and commit ids (`fd3beea`) in
magenta, the key of `key=value` (`PATH=`, `--port=`) in blue, punctuation in
amber. After `HTTP/1.1` (a response, `curl -I`, a web server's access log)
the status code is green for 1xx to 3xx, amber for 4xx and red for 5xx. Text in
full-screen programs such as less and vi is coloured the same way. Text the
program coloured itself is shown as the program drew it. Turn it
off with "Colours in plain output on/off" (View menu, palette) or in
Settings; in `profiles.toml`, `[appearance] plain_output = true`.

**Your own colours and words.** The **Output colours** page of Settings
shows sample lines in the current colours and each kind with its
colour and an example: click the colour to choose another, **Default** to go
back to the theme's. Below, add words of your own to the good, bad, warning
and keyword lists (separated by spaces, any case), and list words that should
never be coloured (for instance `no not up down`, which are coloured as good or
bad by default). Your words come before the built-in ones. They are kept in
`profiles.toml`:

```toml
[appearance.colorize]
good = ["healthy", "synced"]
bad = ["degraded"]
warn = ["slow"]
keywords = ["kubectl"]
plain = ["no", "not"]   # never coloured

[appearance.colorize.colors]   # #rrggbb; kinds left out keep the theme's
number = "#ff79c6"             # number, quoted, good, bad, warn, keyword,
bad = "#ff5555"                # path, address, time, mode, id, key, punct
```

**Timestamps and hex view.** "Line timestamps on/off" starts each line with
`[hh:mm:ss.mmmZ]` (UTC); "Hex view of the output on/off" shows 16 bytes a
line with the text beside them. Both are per pane.

**Send break.** For serial ports (and Telnet), the tab menu or palette sends
a break signal, e.g. to reach a router's ROM monitor.

**Encrypted export.** `wharfterm export <file>` (or the palette) writes your
profiles, snippets, highlight rules and appearance to one file encrypted
with a passphrase (Argon2id and AES-256-GCM); "Include passwords" /
`--with-secrets` adds the passwords saved in the keychain. Importing never
replaces a profile or password you already have.

**Update check.** Off unless you turn it on with "Check for a newer release
at start on/off". When on, Wharfterm asks GitHub for the latest release at
start and shows a notice with a link if it is newer. Nothing is downloaded
or installed.

## Where settings live

Everything is in one file, `profiles.toml`, in the configuration directory:

| System | Directory |
|--------|-----------|
| Linux | `~/.config/wharfterm/` |
| macOS | `~/Library/Application Support/wharfterm/` |
| Windows | `%APPDATA%\wharfterm\config\` |

Set `WHARFTERM_CONFIG_DIR` to use another directory. Passwords and key
passphrases are kept in the keychain (Secret Service on Linux, Keychain on
macOS, Credential Manager on Windows), never in the file.

Session logs go to `logs` in the data directory unless you pick a file:
`~/.local/share/wharfterm/logs/` on Linux, `~/Library/Application Support/wharfterm/logs/`
on macOS, `%APPDATA%\wharfterm\data\logs\` on Windows.

### The profile file

The window writes `profiles.toml` when you save a profile, snippet, rule or
appearance; you can also edit it by hand while Wharfterm is closed. An example
with every kind of entry:

<!-- profiles.toml example: crates/wharfterm-core tests parse this block -->
```toml
[appearance]
theme = "dark"              # "system" (default), "dark" or "light"
font_size = 15              # points, 6 to 72
font = "/home/me/fonts/JetBrainsMono-Regular.ttf"
colors = "wharfterm"            # terminal colours: "wharfterm" (default), "xterm", "solarized-dark",
                            # "solarized-light", "dracula", "gruvbox", "nord", "one-dark", "tango";
                            # Settings ▸ Appearance ▸ Import... adds iTerm2 .itermcolors schemes
                            # and Windows Terminal JSON ones (a scheme, a list, or settings.json)
                            # ([[appearance.scheme]], chosen with custom_colors = "name")
start = "home"              # at start: "home" (the start page, default) or "shell"
watch_servers = true        # the start page reads the load of servers with an open session (off by default)
shell = "/usr/bin/fish"     # "Local shell" program; $SHELL (%ComSpec% on Windows) when left out
shell_args = ["-l"]         # its arguments
copy_on_select = true       # selected text goes to the clipboard at once (off by default)
right_click_paste = true    # right click pastes; Shift+right-click (Ctrl on macOS) opens the menu
paste_without_asking = true # paste several lines at once, without the "Paste N lines?" window
osc52_no_write = true       # programs may not put text on the clipboard (off by default)

[updates]
check = true                # look for a newer release at start (off by default)

[[snippet]]                 # snippets for every session
name = "disk"
text = "df -h\n"            # a line end is sent as Enter

[[highlight]]
text = "error"
ignore_case = true
color = "#ff5050"

[[highlight]]
text = "BUILD DONE"
notify = true               # mark the tab and ask for attention

[[tunnel]]                  # a tunnel of the Tunnels window
name = "database"
forward = "-L 5432:db.internal:5432"  # or "-R 9000:localhost:3000", "-D 1080"
profile = "web-1"           # log in like this SSH session
start = true                # start when Wharfterm opens (off by default)

[tunnel.login]              # log in to db.internal too, through web-1
user = "dba"
key = "~/.ssh/database"

[[profile]]
name = "web-1"
group = "prod/web"          # folder path in the session tree
protocol = "ssh"
host = "web-1.example.com"
port = 22
user = "deploy"
key = "~/.ssh/deploy_ed25519"  # private key tried first; optional
keepalive = 30              # seconds; 0 turns keep-alives off
tunnels = ["-L 8080:localhost:80", "-D 1080"]
jump = "ops@bastion.example.com:2222"
reconnect = true            # the default; false waits for Enter instead
log = "text"                # "raw" or "text"
x11 = true
mosh = false                # true runs the shell over Mosh
color = "#d9534f"           # this profile's tabs

[[profile.snippet]]         # snippets of this profile only
name = "logs"
text = "cd /var/log\nls -t | head\n"

[[profile]]
name = "core-switch"
group = "network"
protocol = "telnet"
host = "192.0.2.10"
proxy = "socks5://jump.example.com:1080"

[[profile.expect]]          # login steps, in order
on = "Username: "
send = "admin\n"

[[profile.expect]]
on = "Password: "
password = true             # the password saved in the keychain

[[profile]]
name = "console"
protocol = "serial"
device = "/dev/ttyUSB0"     # COM3 on Windows
baud = 9600
line_ending = "crlf"

[[profile]]
name = "echo"
protocol = "tcp"
host = "192.0.2.1"
port = 7

[[profile]]
name = "python"
protocol = "shell"
program = "python3"

[[profile]]
name = "lab screen"
protocol = "vnc"
host = "localhost"          # as the SSH server sees it
port = 5901
jump = "ops@lab.example.com"

[[profile]]
name = "office pc"
protocol = "rdp"
host = "pc-17.example.com"
user = "ada"
domain = "CORP"             # only for an account of a Windows domain
```

Fields of every profile:

| Field | Meaning |
|-------|---------|
| `name` | Shown in the session tree; used by `wharfterm connect` |
| `group` | Folder path, `/` between folders (optional) |
| `protocol` | `ssh`, `telnet`, `tcp`, `serial`, `shell`, `vnc` or `rdp` |
| `reconnect` | Reconnect by itself after a failure, waiting longer after each try (default `true`; `false` waits for Enter) |
| `log` | Log every session of the profile: `raw` (every byte) or `text` (readable, a UTC time per line) |
| `line_ending` | What Enter (and each pasted line) sends: `cr` (default), `lf` or `crlf` |
| `x11` | SSH only: forward X11, like `ssh -Y` (the server's programs are trusted with your screen) |
| `color` | `"#rrggbb"`: the colour of this profile's tabs (a stripe on the tab, a square in the status bar); any colour works here, the form offers eight |
| `[[profile.snippet]]` | `name` and `text` of snippets for this profile |
| `[[profile.expect]]` | Login steps: when the output shows `on`, send `send`, or the saved password when `password = true` |

Fields per protocol:

| Protocol | Fields |
|----------|--------|
| `ssh` | `host`; `port` (22); `user`; `key` (private key file tried first, `~/` for the home directory); `keepalive` (seconds, 30; 0 = off); `tunnels` (OpenSSH-style `-L`, `-R`, `-D` strings); `jump` (jump hosts `user@host:port,host2`, or `none` to ignore `ProxyJump` in `~/.ssh/config`); `proxy`; `post_quantum_only` (`true`: refuse a server without a post-quantum key exchange) |
| `telnet` | `host`; `port` (23); `proxy` |
| `tcp` | `host`; `port`; `proxy` |
| `serial` | `device`; `baud` (115200) |
| `shell` | `program` (the default shell when left out) |
| `vnc` | `host`; `port` (5900); `jump` (SSH servers to go through, `user@host:port,host2`; `host` is then a name the last one knows); `proxy` |
| `rdp` | `host`; `port` (3389); `user`; `domain`; `jump` and `proxy` as for `vnc` |

`proxy` is `socks5://host:port` or `http://host:port` (HTTP `CONNECT`).
Proxies that ask for a login are not supported yet. With jump hosts, the
proxy is used for the connection to the first one.

SSH profiles also use `~/.ssh/config` for the host (user, port, identity
files, `ProxyJump`), like `wharfterm ssh`. Host keys are checked against
`~/.ssh/known_hosts`. Logging in tries, in order: the profile's key file
(only when "Use a key file" is ticked in the form; "Browse" opens the
system's file dialog, "~/.ssh" lists the private keys there),
the SSH agent, the `IdentityFile`s of `~/.ssh/config` for that host, then
a password. Profiles and quick connect in the window never guess the
default `~/.ssh/id_*` keys, so a host that only wants a password asks for
no key passphrase; `wharfterm ssh` on the command line does try them, like
OpenSSH. A key's passphrase and the password are asked for, and can be
saved in the system keychain.

Tunnels (`[[tunnel]]`) have a `name` and a `forward` (OpenSSH's `-L`, `-R`
or `-D` option). The server is an SSH `profile`, or `host` with `port` (22),
`user`; `key` is a private key file, tried in the place of the profile's.
A `[tunnel.login]` table (`user`, `port`, `key`, all optional) logs in to the
host a `-L` forward leads to as well, and connects from there. `start = true` starts it when Wharfterm opens;
`reconnect = false` leaves it down when the connection is lost.

Highlight rules (`[[highlight]]`) apply to every session: `text` to look
for, `ignore_case`, a `color` (`#rrggbb`) to paint it, and `notify` to mark
the tab and ask the desktop for attention when it shows up.
