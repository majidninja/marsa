//! Expect/send scripts: wait for a text in a session's output, then answer it, step by step
//! (login automation).

/// One step: when `on` shows up in the output, send `send`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub on: String,
    pub send: Answer,
}

/// What a step sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// These bytes, as they are.
    Bytes(Vec<u8>),
    /// The session's saved password (from the keychain, never from the profile), then Enter.
    Password,
}

/// Steps run in order over output arriving in chunks; a text split across chunks is found.
#[derive(Debug, Clone)]
pub struct Script {
    steps: Vec<Step>,
    /// The next step to wait for.
    next: usize,
    /// The end of the output seen so far, as long as the awaited text minus one byte.
    tail: Vec<u8>,
}

impl Script {
    pub fn new(steps: Vec<Step>) -> Script {
        Script { steps, next: 0, tail: Vec::new() }
    }

    /// Answer nothing more.
    pub fn stop(&mut self) {
        self.next = self.steps.len();
        self.tail.clear();
    }

    /// Every step has been answered.
    pub fn is_done(&self) -> bool {
        self.next >= self.steps.len()
    }

    /// Look at `output`; returns the answers due, in order (several steps can be met by
    /// one chunk; each step answers once, and only text after the previous match counts).
    pub fn feed(&mut self, output: &[u8]) -> Vec<Answer> {
        let mut answers = Vec::new();
        let mut seen = std::mem::take(&mut self.tail);
        seen.extend_from_slice(output);
        let mut from = 0;
        while let Some(step) = self.steps.get(self.next) {
            let wanted = step.on.as_bytes();
            let found = match wanted.is_empty() {
                true => Some(from),
                false => find(&seen[from..], wanted).map(|at| from + at + wanted.len()),
            };
            let Some(end) = found else { break };
            answers.push(step.send.clone());
            self.next += 1;
            from = end;
        }
        if let Some(step) = self.steps.get(self.next) {
            let keep = step.on.len().saturating_sub(1).min(seen.len() - from);
            self.tail = seen[seen.len() - keep..].to_vec();
        }
        answers
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(on: &str, send: &str) -> Step {
        Step { on: on.into(), send: bytes(send) }
    }

    fn bytes(text: &str) -> Answer {
        Answer::Bytes(text.as_bytes().to_vec())
    }

    #[test]
    fn steps_answer_in_order_once() {
        let password = Step { on: "Password: ".into(), send: Answer::Password };
        let mut script = Script::new(vec![step("login: ", "ada\r"), password, step("$ ", "w\r")]);
        assert!(script.feed(b"Welcome\r\n$ ").is_empty(), "the prompt before login does not count");
        assert_eq!(script.feed(b"login: "), [bytes("ada\r")]);
        assert_eq!(script.feed(b"Password: "), [Answer::Password]);
        assert!(!script.is_done());
        assert_eq!(script.feed(b"Last login...\r\n$ "), [bytes("w\r")]);
        assert!(script.is_done());
        assert!(script.feed(b"login: $ ").is_empty());
    }

    #[test]
    fn text_split_across_chunks_is_found() {
        let mut script = Script::new(vec![step("Password:", "x")]);
        assert!(script.feed(b"ada@host's Pass").is_empty());
        assert!(script.feed(b"wo").is_empty());
        assert_eq!(script.feed(b"rd: "), [bytes("x")]);
    }

    #[test]
    fn one_chunk_meets_several_steps() {
        let mut script = Script::new(vec![step("a", "1"), step("b", "2"), step("b", "3")]);
        assert_eq!(script.feed(b"xaxbx"), [bytes("1"), bytes("2")]);
        // The second "b" must come after the first one.
        assert_eq!(script.feed(b"b"), [bytes("3")]);
        // An empty `on` answers at once.
        let mut now = Script::new(vec![step("", "go")]);
        assert_eq!(now.feed(b""), [bytes("go")]);
    }
}
