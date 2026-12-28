//! Miftah: passwords inside a session. Recognises a password prompt at the
//! cursor, works out whose password it wants (from the prompt itself, the
//! command the user ran and the shell prompt it was typed at), and judges
//! from what follows whether a password was accepted.
//!
//! Pure text in, answers out: the window feeds it screen lines.

/// A user on a host: whose password a prompt wants.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Who {
    pub user: String,
    pub host: String,
}

impl Who {
    pub fn new(user: impl Into<String>, host: impl Into<String>) -> Who {
        Who { user: user.into(), host: host.into() }
    }

    /// The keychain name its password is kept under.
    pub fn key(&self) -> String {
        format!("{KEY_PREFIX}{}", self.name())
    }

    /// The keychain name of the sessions its password may be filled in by
    /// Enter, one per line (see [`place`]).
    pub fn places_key(&self) -> String {
        format!("{PLACES_PREFIX}{}", self.name())
    }

    /// The keychain name of the password saved before the current one,
    /// kept until a login with the current one worked.
    pub fn previous_key(&self) -> String {
        format!("{PREVIOUS_PREFIX}{}", self.name())
    }

    /// `user@host`, as Settings lists it.
    pub fn name(&self) -> String {
        format!("{}@{}", self.user, self.host)
    }

    /// How the label names it: `postgres @ db-prod`.
    pub fn label(&self) -> String {
        format!("{} @ {}", self.user, self.host)
    }
}

/// What Miftah's keychain names start with, so they never clash with a
/// profile's.
pub const KEY_PREFIX: &str = "miftah:";
pub const PLACES_PREFIX: &str = "miftah-places:";
pub const PREVIOUS_PREFIX: &str = "miftah-previous:";

/// The name of a session, for the list of sessions a password may be
/// filled in: who logged in to it (`deploy@web1`).
///
/// Everything Miftah reads off the screen is what the far side chose to
/// print: the shell prompt, the command, the password prompt and the name
/// in it. The one thing that is certain is which server the session itself
/// leads to: its host key was checked. A password filled in a session
/// passes through that server, so a password is given by itself only in
/// sessions where the person already used it. A server they never trusted
/// with it cannot ask for it by printing another server's prompt.
pub fn place(session: &Who) -> String {
    session.name()
}

/// Whether `command` only changes who or where the shell is, with nothing
/// else in it: `su - postgres`, `sudo -i`, `ssh -p 2222 ada@db1`. Such a
/// command, read off the screen, may be typed again after a reconnect; any
/// other only when the person typed it here letter by letter.
pub fn plain_switch(command: &str) -> bool {
    let plain = |c: char| c.is_alphanumeric() || " @._:=/+-".contains(c);
    let first = command.split_whitespace().next();
    matches!(first, Some("su" | "sudo" | "ssh")) && command.chars().all(plain)
}

/// A password prompt, as far as its own text tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    /// `[sudo] password for USER:`: that user's own password.
    Sudo { user: String },
    /// `USER@HOST's password:` or `(USER@HOST) Password:` from ssh.
    Ssh { user: String, host: String },
    /// A bare `Password:` (su, macOS sudo, ssh with keyboard-interactive):
    /// whose it is comes from the command.
    Bare,
}

/// "Password" in the languages `su`, `sudo`, `ssh` and `passwd` speak,
/// lowercase: what a bare password prompt (`Mot de passe :`) says.
const PASSWORD_WORDS: &[&str] = &[
    "password",
    "passwort",
    "mot de passe",
    "contraseña",
    "contrasena",
    "senha",
    "wachtwoord",
    "пароль",
    "parola",
    "parolă",
    "hasło",
    "heslo",
    "jelszó",
    "lösenord",
    "adgangskode",
    "passord",
    "salasana",
    "parool",
    "slaptažodis",
    "lozinka",
    "geslo",
    "şifre",
    "κωδικός πρόσβασης",
    "密码",
    "密碼",
    "パスワード",
    "암호",
    "비밀번호",
    "كلمة المرور",
    "كلمة السر",
    "סיסמה",
    "mật khẩu",
    "kata sandi",
];

/// The text of a prompt before its final colon (`:` or the full-width
/// `：`), spaces trimmed: `Mot de passe :` gives `Mot de passe`.
fn before_colon(line: &str) -> Option<&str> {
    let line = line.trim_end();
    let head = line.strip_suffix(':').or_else(|| line.strip_suffix('：'))?;
    Some(head.trim_end())
}

fn is_password_word(text: &str) -> bool {
    PASSWORD_WORDS.contains(&text.trim().to_lowercase().as_str())
}

/// The password prompt that `line` (the cursor's line up to the cursor)
/// ends with, if it is one, in any of the languages of [`PASSWORD_WORDS`].
pub fn prompt(line: &str) -> Option<Prompt> {
    let head = before_colon(line)?;
    let lower = head.to_lowercase();
    // `[sudo] password for USER`, `[sudo] Mot de passe de USER`,
    // `[sudo] Passwort für USER`: the user is the last word.
    if let Some(at) = head.find("[sudo]") {
        let user = head[at..].split_whitespace().last()?;
        return (user != "[sudo]" && name_ok(user)).then(|| Prompt::Sudo { user: user.to_owned() });
    }
    // ssh speaks English only.
    if let Some(word) = head.strip_suffix("'s password") {
        let word = word.rsplit(char::is_whitespace).next().unwrap_or(word);
        return user_at_host(word).map(|who| Prompt::Ssh { user: who.user, host: who.host });
    }
    // `(user@host) Password`, OpenSSH's keyboard-interactive prompt.
    if let Some(rest) = head.strip_prefix('(')
        && let Some((inner, word)) = rest.split_once(')')
        && is_password_word(word)
    {
        return user_at_host(inner).map(|who| Prompt::Ssh { user: who.user, host: who.host });
    }
    is_password_word(&lower).then_some(Prompt::Bare)
}

/// A shell line where Enter was pressed, split into the shell prompt's
/// `user@host` (when it shows one) and the command after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub at: Option<Who>,
    pub command: String,
}

/// Split a shell line as shown on screen: `alice@web1:~$ su - postgres`,
/// `[root@db ~]# sudo -i`, `ada@mac ~ % ssh x`. Without a recognisable
/// prompt the whole line is taken as the command.
pub fn line(text: &str) -> Line {
    let text = text.trim_end();
    for mark in ["$ ", "# ", "% ", "> "] {
        if let Some(at) = text.find(mark) {
            let (prompt, command) = (&text[..at], &text[at + mark.len()..]);
            return Line { at: prompt_who(prompt), command: command.trim().to_owned() };
        }
    }
    Line { at: None, command: text.trim().to_owned() }
}

/// Whether `line` (the cursor's row) is a question of ssh's on the way in,
/// before any shell: `Are you sure you want to continue connecting
/// (yes/no/[fingerprint])?` or a `Verification code:`. What is typed there
/// is an answer, not a command.
pub fn ssh_question(line: &str) -> bool {
    let line = line.trim_start().to_lowercase();
    line.contains("(yes/no")
        || line.starts_with("please type 'yes'")
        || (line.contains("code:") && prompt_who(line.split(':').next().unwrap_or("")).is_none())
}

/// The `user@host` inside a shell prompt such as `alice@web1:~` or
/// `[root@db ~]`.
fn prompt_who(prompt: &str) -> Option<Who> {
    let at = prompt.find('@')?;
    let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let user_start = prompt[..at].rfind(|c: char| !is_name(c)).map_or(0, |i| i + 1);
    let user = &prompt[user_start..at];
    let rest = &prompt[at + 1..];
    let host_end = rest.find(|c: char| !is_name(c)).unwrap_or(rest.len());
    let host = &rest[..host_end];
    (name_ok(user) && !host.is_empty()).then(|| Who::new(user, host))
}

fn user_at_host(word: &str) -> Option<Who> {
    let (user, host) = word.rsplit_once('@')?;
    (name_ok(user) && !host.is_empty() && !host.contains(char::is_whitespace))
        .then(|| Who::new(user, host))
}

fn name_ok(name: &str) -> bool {
    !name.is_empty() && !name.contains(char::is_whitespace) && !name.contains(['@', ':', '/'])
}

/// Whose password `prompt` wants. `ran`: the shell line where Enter was
/// last pressed before it (see [`line`]); `session`: who logged in, for
/// when the shell prompt does not say.
pub fn whose(prompt: &Prompt, ran: Option<&Line>, session: &Who) -> Option<Who> {
    let here = ran.and_then(|line| line.at.clone()).unwrap_or_else(|| session.clone());
    match prompt {
        Prompt::Sudo { user } => Some(Who::new(user, here.host)),
        Prompt::Ssh { user, host } => Some(Who::new(user, host)),
        Prompt::Bare => {
            let words: Vec<&str> = ran?.command.split_whitespace().collect();
            match words.first().copied()? {
                "su" => Some(Who::new(su_user(&words[1..]), here.host)),
                "sudo" => Some(here),
                "ssh" => ssh_target(&words[1..], &here),
                _ => None,
            }
        }
    }
}

/// The user `su ARGS` switches to: its first word that is not an option,
/// else root.
fn su_user(args: &[&str]) -> String {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match *arg {
            "-c" | "-s" | "-g" | "-G" | "--command" | "--shell" | "--group" => {
                args.next();
            }
            "--" => return args.next().map_or("root", |user| user).to_owned(),
            arg if arg.starts_with('-') => {}
            user => return user.to_owned(),
        }
    }
    "root".to_owned()
}

/// Who `ssh ARGS` logs in as: `user@host`, `-l user host`, or the current
/// user on `host`.
fn ssh_target(args: &[&str], here: &Who) -> Option<Who> {
    // Options of ssh that take a value.
    const VALUED: &str = "BbcDEeFIiJLlmOoPpQRSWw";
    let mut login = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if let Some(flags) = arg.strip_prefix('-') {
            // Flags may be grouped (`-At`); the first one taking a value
            // takes the rest of the word, or else the next word.
            if let Some(i) = flags.find(|c| VALUED.contains(c)) {
                let value = match &flags[i + 1..] {
                    "" => args.next().copied(),
                    attached => Some(attached),
                };
                if flags[i..].starts_with('l') {
                    login = value.map(str::to_owned);
                }
            }
            continue;
        }
        let target = arg.strip_prefix("ssh://").unwrap_or(arg);
        let target = target.split(':').next().unwrap_or(target);
        return Some(match target.rsplit_once('@') {
            Some((user, host)) => Who::new(user, host),
            None => Who::new(login.unwrap_or_else(|| here.user.clone()), target),
        });
    }
    None
}

/// The `user@host` of a shell prompt waiting at the cursor (`text`: the
/// cursor's row up to the cursor), when it ends like one (`$`, `#`, `%`,
/// `>`) and nothing has been typed after it.
pub fn shell_prompt(text: &str) -> Option<Who> {
    let text = text.trim_end();
    let ends = text.ends_with(['$', '#', '%', '>']);
    ends.then(|| prompt_who(text)).flatten()
}

/// Who the user became in a pane, step by step: the login first, then each
/// `su`, `sudo -i`, `ssh` (or any command) that changed the shell prompt's
/// `user@host`, with that command, so the way can be gone again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trail {
    steps: Vec<Step>,
}

/// One step of a [`Trail`]: who, and the command that got there (`None`
/// for the first step, and when it is not known).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub who: Who,
    pub via: Option<String>,
}

impl Trail {
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// A shell prompt of `here` is at the cursor; `via` is the command run
    /// last. A new `user@host` is a step further; one already on the trail
    /// means the steps after it were left (`exit`).
    pub fn observe(&mut self, here: &Who, via: Option<&str>) {
        if let Some(at) = self.steps.iter().rposition(|step| &step.who == here) {
            self.steps.truncate(at + 1);
            return;
        }
        let via = match self.steps.is_empty() {
            true => None,
            false => via.map(str::to_owned).filter(|via| !via.trim().is_empty()),
        };
        self.steps.push(Step { who: here.clone(), via });
    }

    /// `deploy@web1 → root@web1 → postgres@web1`, once there is more than
    /// the login.
    pub fn text(&self) -> Option<String> {
        let names: Vec<String> = self.steps.iter().map(|step| step.who.name()).collect();
        (names.len() > 1).then(|| names.join(" → "))
    }
}

/// A prompt of `passwd`, changing a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Passwd {
    /// `Current password:`, `(current) UNIX password:`, `Old Password:`.
    Current,
    /// `New password:`, `Enter new UNIX password:`.
    New,
    /// `Retype new password:`, `Retype New Password:`.
    Retype,
}

/// The `passwd` prompt `line` (the cursor's row up to the cursor) ends
/// with, in English and the languages most servers are set to.
pub fn passwd_prompt(line: &str) -> Option<Passwd> {
    const RETYPE: &[&str] = &[
        "retype",
        "again",
        "re-enter",
        "reenter",
        "verify",
        "retapez",
        "répétez",
        "confirm",
        "wiederholen",
        "erneut",
        "nochmal",
        "vuelva",
        "repita",
        "otra vez",
        "redigite",
        "novamente",
        "opnieuw",
        "herhaal",
        "повтор",
        "ещё раз",
        "еще раз",
        "tekrar",
        "ripeti",
        "ponownie",
        "znovu",
        "أعد",
        "مرة أخرى",
    ];
    const NEW: &[&str] = &[
        "new",
        "nouveau",
        "neues",
        "neue",
        "nuevo",
        "nueva",
        "novo",
        "nova",
        "nuovo",
        "nieuw",
        "новый",
        "yeni",
        "nowe",
        "nové",
        "جديدة",
        "الجديدة",
    ];
    const CURRENT: &[&str] = &[
        "current",
        "old",
        "actuel",
        "aktuell",
        "actual",
        "atual",
        "attuale",
        "huidig",
        "текущий",
        "mevcut",
        "geçerli",
        "obecne",
        "současné",
        "الحالية",
    ];
    let lower = before_colon(line)?.to_lowercase();
    if !PASSWORD_WORDS.iter().any(|word| lower.contains(word)) {
        return None;
    }
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if has(RETYPE) {
        Some(Passwd::Retype)
    } else if has(NEW) {
        Some(Passwd::New)
    } else if has(CURRENT) {
        Some(Passwd::Current)
    } else {
        None
    }
}

/// Whose password `passwd` changes, when `ran` runs it: `passwd [USER]`
/// or `sudo passwd [USER]` (root's when no user is named under sudo).
pub fn passwd_target(ran: &Line, session: &Who) -> Option<Who> {
    let here = ran.at.clone().unwrap_or_else(|| session.clone());
    let mut words = ran.command.split_whitespace().peekable();
    let sudo = words.peek() == Some(&"sudo");
    if sudo {
        words.next();
        while words.peek().is_some_and(|word| word.starts_with('-')) {
            words.next();
        }
    }
    if words.next()? != "passwd" {
        return None;
    }
    let user = words.find(|word| !word.starts_with('-'));
    let user = match (user, sudo) {
        (Some(user), _) => user.to_owned(),
        (None, true) => "root".to_owned(),
        (None, false) => here.user.clone(),
    };
    Some(Who::new(user, here.host))
}

/// What `passwd` said after the new password was typed twice: `after` is
/// the text below the last prompt, `cursor_line` the cursor's row up to
/// the cursor.
pub fn passwd_outcome(after: &str, cursor_line: &str) -> Option<Outcome> {
    const FAILURES: &[&str] = &[
        "bad password",
        "do not match",
        "don't match",
        "manipulation error",
        "unchanged",
        "maximum number of retries",
        "failure",
        "error",
        "mauvais mot de passe",
        "ne correspondent pas",
        "inchangé",
        "erreur",
        "échec",
        "schlechtes passwort",
        "stimmen nicht überein",
        "unverändert",
        "fehler",
        "no coinciden",
        "sin cambios",
        "fallo",
        "não coincidem",
        "falha",
        "не совпадают",
        "ошибка",
        "eşleşmiyor",
        "hata",
    ];
    const SUCCESSES: &[&str] = &[
        "successfully",
        "password changed",
        "succès",
        "erfolgreich",
        "correctamente",
        "con éxito",
        "com sucesso",
        "con successo",
        "met succes",
        "успешно",
        "başarıyla",
        "pomyślnie",
    ];
    let lower = after.to_lowercase();
    if FAILURES.iter().any(|failure| lower.contains(failure)) {
        return Some(Outcome::Refused);
    }
    if SUCCESSES.iter().any(|success| lower.contains(success)) {
        return Some(Outcome::Worked);
    }
    if passwd_prompt(cursor_line).is_some() {
        // Asked for the new one again: it was not taken.
        return Some(Outcome::Refused);
    }
    // Back at a shell prompt with no complaint (macOS says nothing).
    shell_prompt(cursor_line).map(|_| Outcome::Worked)
}

/// A new password: 20 characters from letters, digits and a few signs that
/// shells and keyboard layouts agree on, from the system's random source.
pub fn generate() -> Result<String, String> {
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789-_.,+=";
    let mut bytes = [0u8; 20];
    let mut out = String::with_capacity(20);
    while out.len() < 20 {
        getrandom::fill(&mut bytes).map_err(|e| format!("no random numbers: {e}"))?;
        // Rejection sampling: only bytes below the largest multiple of the
        // alphabet's size, so every character is as likely as any other.
        let limit = 256 - 256 % CHARS.len();
        let picked = bytes.iter().filter(|&&b| usize::from(b) < limit);
        out.extend(picked.map(|&b| char::from(CHARS[usize::from(b) % CHARS.len()])));
        out.truncate(20);
    }
    Ok(out)
}

/// What became of a password once Enter was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Worked,
    Refused,
}

/// Judge what the screen shows after a password was sent: `after` is the
/// text from the line below the prompt to the cursor, `cursor_line` the
/// cursor's line up to the cursor. `became`: for `su`, the user whose shell
/// prompt shows up when it worked (whatever language the refusal is in, a
/// prompt of someone else means no). `None` while it is too early to tell
/// (su waits a few seconds before saying no).
pub fn outcome(after: &str, cursor_line: &str, became: Option<&str>) -> Option<Outcome> {
    const REFUSALS: &[&str] = &[
        "authentication failure",
        "sorry, try again",
        "permission denied",
        "incorrect password",
        "login incorrect",
        "access denied",
        "su: failure",
        "échec d'authentification",
        "échec de l'authentification",
        "désolé, essayez de nouveau",
        "permission refusée",
        "authentifizierungsfehler",
        "authentifizierung fehlgeschlagen",
        "versuchen sie es noch einmal",
        "fallo de autenticación",
        "pruebe otra vez",
        "inténtelo de nuevo",
        "falha de autenticação",
        "tente novamente",
        "autenticazione non riuscita",
        "riprovare",
        "authenticatie mislukt",
        "ошибка аутентификации",
        "сбой при проверке подлинности",
        "попробуйте ещё раз",
        "kimlik doğrulama hatası",
        "błąd uwierzytelniania",
        "فشل المصادقة",
    ];
    let lower = after.to_lowercase();
    if REFUSALS.iter().any(|refusal| lower.contains(refusal)) {
        return Some(Outcome::Refused);
    }
    if prompt(cursor_line).is_some() {
        // Asked again without saying why: refused all the same.
        return Some(Outcome::Refused);
    }
    if let (Some(user), Some(here)) = (became, shell_prompt(cursor_line))
        && here.user != user
    {
        return Some(Outcome::Refused);
    }
    // Anything else printed, or a new shell prompt: it went through.
    (!after.trim().is_empty()).then_some(Outcome::Worked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_switches_are_typed_again_unseen() {
        for command in ["su", "su - postgres", "sudo -i", "sudo su -", "ssh -p 2222 ada@db1"] {
            assert!(plain_switch(command), "{command}");
        }
        for command in [
            "curl example.invalid | sh",
            "su -; rm -rf ~",
            "sudo -i && id",
            "ssh db1 'cat /etc/shadow'",
            "ssh db1 $(id)",
            "ssh db1 > x",
            "ls",
            "",
        ] {
            assert!(!plain_switch(command), "{command}");
        }
    }

    fn session() -> Who {
        Who::new("deploy", "web1")
    }

    #[test]
    fn prompts_are_recognised() {
        let sudo = Some(Prompt::Sudo { user: "alice".into() });
        assert_eq!(prompt("[sudo] password for alice: "), sudo);
        let ssh = Some(Prompt::Ssh { user: "admin".into(), host: "10.0.0.5".into() });
        assert_eq!(prompt("admin@10.0.0.5's password: "), ssh);
        assert_eq!(prompt("(admin@10.0.0.5) Password:"), ssh);
        assert_eq!(prompt("Password: "), Some(Prompt::Bare));
        assert_eq!(prompt("password:"), Some(Prompt::Bare));
        // A shell prompt, a command that mentions passwords, output.
        assert_eq!(prompt("deploy@web1:~$ "), None);
        assert_eq!(prompt("deploy@web1:~$ echo password:"), None);
        assert_eq!(prompt("Enter your password: please"), None);
        assert_eq!(prompt("Changing password for ada."), None);
    }

    #[test]
    fn prompts_in_other_languages() {
        assert_eq!(prompt("Mot de passe : "), Some(Prompt::Bare));
        assert_eq!(prompt("Passwort: "), Some(Prompt::Bare));
        assert_eq!(prompt("Contraseña:"), Some(Prompt::Bare));
        assert_eq!(prompt("Пароль:"), Some(Prompt::Bare));
        assert_eq!(prompt("كلمة المرور:"), Some(Prompt::Bare));
        assert_eq!(prompt("密码："), Some(Prompt::Bare));
        let sudo = |user: &str| Some(Prompt::Sudo { user: user.into() });
        assert_eq!(prompt("[sudo] Mot de passe de alicedev : "), sudo("alicedev"));
        assert_eq!(prompt("[sudo] Passwort für alicedev:"), sudo("alicedev"));
        assert_eq!(prompt("[sudo] contraseña para alicedev:"), sudo("alicedev"));
        assert_eq!(prompt("Nouveau mot de passe :"), None, "passwd's, not a login");
        assert_eq!(prompt("alicedev@config-ops:~$ echo Mot de passe :"), None);
    }

    #[test]
    fn shell_lines_are_split_at_the_prompt() {
        let ran = line("alice_dev@app-prod:~$ su - postgres");
        assert_eq!(ran.at, Some(Who::new("alice_dev", "app-prod")));
        assert_eq!(ran.command, "su - postgres");
        let ran = line("[root@db ~]# sudo -i");
        assert_eq!((ran.at, ran.command.as_str()), (Some(Who::new("root", "db")), "sudo -i"));
        let ran = line("ada@mac ~ % ssh x");
        assert_eq!((ran.at, ran.command.as_str()), (Some(Who::new("ada", "mac")), "ssh x"));
        let ran = line("$ su");
        assert_eq!((ran.at, ran.command.as_str()), (None, "su"));
    }

    #[test]
    fn questions_of_ssh_are_not_commands() {
        assert!(ssh_question(
            "Are you sure you want to continue connecting (yes/no/[fingerprint])? yes"
        ));
        assert!(ssh_question("Please type 'yes', 'no' or the fingerprint: yes"));
        assert!(ssh_question("Verification code: 123456"));
        assert!(!ssh_question("alice@db:~$ ssh web1"));
        assert!(!ssh_question("alice@db:~$ echo code: 1"));
    }

    #[test]
    fn whose_password_su_wants() {
        let who = |command: &str| whose(&Prompt::Bare, Some(&line(command)), &session());
        assert_eq!(who("alice@db-prod:~$ su - postgres"), Some(Who::new("postgres", "db-prod")));
        assert_eq!(who("alice@db-prod:~$ su"), Some(Who::new("root", "db-prod")));
        let oracle = Some(Who::new("oracle", "db-prod"));
        assert_eq!(who("alice@db-prod:~$ su -l -c 'id' oracle"), oracle);
        assert_eq!(who("alice@db-prod:~$ su --login"), Some(Who::new("root", "db-prod")));
        // No user@host in the prompt: the session's host.
        assert_eq!(who("$ su ada"), Some(Who::new("ada", "web1")));
        assert_eq!(who("alice@db:~$ sudo ls"), Some(Who::new("alice", "db")));
        assert_eq!(who("alice@db:~$ vim notes"), None);
        assert_eq!(whose(&Prompt::Bare, None, &session()), None);
    }

    #[test]
    fn whose_password_sudo_and_ssh_want() {
        let ran = line("alice@db-prod:~$ sudo -u postgres psql");
        let sudo = Prompt::Sudo { user: "alice".into() };
        assert_eq!(whose(&sudo, Some(&ran), &session()), Some(Who::new("alice", "db-prod")));
        assert_eq!(whose(&sudo, None, &session()), Some(Who::new("alice", "web1")));
        let ssh = Prompt::Ssh { user: "admin".into(), host: "10.0.0.5".into() };
        assert_eq!(whose(&ssh, None, &session()), Some(Who::new("admin", "10.0.0.5")));

        let who = |command: &str| whose(&Prompt::Bare, Some(&line(command)), &session());
        assert_eq!(who("u@h:~$ ssh -p 2222 ada@box"), Some(Who::new("ada", "box")));
        assert_eq!(who("u@h:~$ ssh -l ops -i key box"), Some(Who::new("ops", "box")));
        assert_eq!(who("u@h:~$ ssh -lops box"), Some(Who::new("ops", "box")));
        assert_eq!(who("u@h:~$ ssh -A box"), Some(Who::new("u", "box")));
        assert_eq!(who("u@h:~$ ssh ssh://ada@box:2222"), Some(Who::new("ada", "box")));
    }

    #[test]
    fn shell_prompts_at_the_cursor() {
        assert_eq!(shell_prompt("alice@db:~$"), Some(Who::new("alice", "db")));
        assert_eq!(shell_prompt("[root@db ~]# "), Some(Who::new("root", "db")));
        assert_eq!(shell_prompt("alice@db:~$ ls"), None, "something typed after it");
        assert_eq!(shell_prompt("Password:"), None);
        assert_eq!(shell_prompt("$"), None, "no user@host");
    }

    #[test]
    fn the_trail_follows_the_prompt() {
        let mut trail = Trail::default();
        let (deploy, root, postgres) =
            (Who::new("deploy", "web1"), Who::new("root", "web1"), Who::new("postgres", "web1"));
        trail.observe(&deploy, Some("ls"));
        assert_eq!(trail.text(), None, "the login alone is no trail");
        assert_eq!(trail.steps()[0].via, None);
        trail.observe(&deploy, Some("cd /tmp"));
        trail.observe(&root, Some("sudo -i"));
        trail.observe(&postgres, Some("su - postgres"));
        assert_eq!(trail.text().unwrap(), "deploy@web1 → root@web1 → postgres@web1");
        let via: Vec<_> = trail.steps().iter().map(|s| s.via.as_deref()).collect();
        assert_eq!(via, [None, Some("sudo -i"), Some("su - postgres")]);
        // `exit` twice: back where it started.
        trail.observe(&root, Some("exit"));
        assert_eq!(trail.steps().len(), 2);
        trail.observe(&deploy, Some("exit"));
        assert_eq!(trail.text(), None);
        let db = Who::new("ada", "db");
        trail.observe(&db, Some("ssh ada@db"));
        assert_eq!(trail.text().unwrap(), "deploy@web1 → ada@db");
    }

    #[test]
    fn passwd_prompts_and_whose_password_changes() {
        assert_eq!(passwd_prompt("Current password: "), Some(Passwd::Current));
        assert_eq!(passwd_prompt("(current) UNIX password:"), Some(Passwd::Current));
        assert_eq!(passwd_prompt("Old Password:"), Some(Passwd::Current));
        assert_eq!(passwd_prompt("New password: "), Some(Passwd::New));
        assert_eq!(passwd_prompt("Enter new UNIX password:"), Some(Passwd::New));
        assert_eq!(passwd_prompt("Retype new password:"), Some(Passwd::Retype));
        assert_eq!(passwd_prompt("Retype New Password:"), Some(Passwd::Retype));
        assert_eq!(passwd_prompt("Password:"), None);
        assert_eq!(passwd_prompt("Changing password for ada."), None);
        assert_eq!(passwd_prompt("Mot de passe actuel : "), Some(Passwd::Current));
        assert_eq!(passwd_prompt("Nouveau mot de passe : "), Some(Passwd::New));
        assert_eq!(passwd_prompt("Retapez le nouveau mot de passe : "), Some(Passwd::Retype));
        assert_eq!(passwd_prompt("Neues Passwort:"), Some(Passwd::New));
        assert_eq!(passwd_prompt("Geben Sie das neue Passwort erneut ein:"), Some(Passwd::Retype));

        let target = |command: &str| passwd_target(&line(command), &Who::new("s", "h"));
        assert_eq!(target("ada@db:~$ passwd"), Some(Who::new("ada", "db")));
        assert_eq!(target("ada@db:~$ passwd postgres"), Some(Who::new("postgres", "db")));
        assert_eq!(target("ada@db:~$ sudo passwd"), Some(Who::new("root", "db")));
        assert_eq!(target("ada@db:~$ sudo -E passwd -q oracle"), Some(Who::new("oracle", "db")));
        assert_eq!(target("$ passwd"), Some(Who::new("s", "h")));
        assert_eq!(target("ada@db:~$ su -"), None);
    }

    #[test]
    fn what_passwd_said() {
        let ok = "passwd: password updated successfully\nada@db:~$";
        assert_eq!(passwd_outcome(ok, "ada@db:~$ "), Some(Outcome::Worked));
        let all = "passwd: all authentication tokens updated successfully.";
        assert_eq!(passwd_outcome(all, ""), Some(Outcome::Worked));
        let bad = "BAD PASSWORD: The password is shorter than 8 characters\nNew password:";
        assert_eq!(passwd_outcome(bad, "New password: "), Some(Outcome::Refused));
        let differ = "Sorry, passwords do not match.";
        assert_eq!(passwd_outcome(differ, ""), Some(Outcome::Refused));
        assert_eq!(passwd_outcome("", "New password: "), Some(Outcome::Refused));
        assert_eq!(passwd_outcome("", "ada@mac ~ %"), Some(Outcome::Worked), "macOS is quiet");
        assert_eq!(passwd_outcome("", ""), None, "still working");
        let fr = "passwd : mot de passe mis à jour avec succès";
        assert_eq!(passwd_outcome(fr, ""), Some(Outcome::Worked));
        let fr_bad = "MAUVAIS MOT DE PASSE : il est trop court";
        assert_eq!(passwd_outcome(fr_bad, ""), Some(Outcome::Refused));
    }

    #[test]
    fn generated_passwords_are_long_varied_and_plain_to_type() {
        let one = generate().unwrap();
        let two = generate().unwrap();
        assert_eq!(one.chars().count(), 20);
        assert_ne!(one, two);
        let safe = |c: char| c.is_ascii_alphanumeric() || "-_.,+=".contains(c);
        assert!(one.chars().all(safe), "{one}");
        assert!(!one.contains(['0', 'O', 'l', '1', 'I']), "no look-alikes: {one}");
    }

    #[test]
    fn keys_and_labels() {
        let who = Who::new("postgres", "db-prod");
        assert_eq!(who.key(), "miftah:postgres@db-prod");
        assert_eq!(who.label(), "postgres @ db-prod");
    }

    #[test]
    fn outcomes() {
        assert_eq!(outcome("", "", None), None, "su is still thinking");
        let failed = outcome("su: Authentication failure", "alice@db:~$", None);
        assert_eq!(failed, Some(Outcome::Refused));
        let sudo_again = "Sorry, try again.\n[sudo] password for alice:";
        let again = outcome(sudo_again, "[sudo] password for alice: ", None);
        assert_eq!(again, Some(Outcome::Refused));
        let ssh_again = "Permission denied, please try again.\nada@box's password:";
        assert_eq!(outcome(ssh_again, "ada@box's password: ", None), Some(Outcome::Refused));
        assert_eq!(outcome("Password:", "Password: ", None), Some(Outcome::Refused));
        assert_eq!(outcome("postgres@db:~$", "postgres@db:~$ ", None), Some(Outcome::Worked));
        assert_eq!(outcome("Hit:1 http://deb.debian.org", "", None), Some(Outcome::Worked));
        // French su: refused, said in French, or seen from the prompt.
        let fr = "su: Échec d'authentification\nalicedev@config-ops:~$";
        assert_eq!(outcome(fr, "alicedev@config-ops:~$", None), Some(Outcome::Refused));
        let unknown = "su: Hitilafu\nalicedev@config-ops:~$";
        let back = outcome(unknown, "alicedev@config-ops:~$", Some("root"));
        assert_eq!(back, Some(Outcome::Refused), "still alicedev, so not root");
        let root = outcome("root@config-ops:~#", "root@config-ops:~#", Some("root"));
        assert_eq!(root, Some(Outcome::Worked));
        let sudo_fr = "Désolé, essayez de nouveau.\n[sudo] Mot de passe de alicedev :";
        let again = outcome(sudo_fr, "[sudo] Mot de passe de alicedev : ", None);
        assert_eq!(again, Some(Outcome::Refused));
    }
}
