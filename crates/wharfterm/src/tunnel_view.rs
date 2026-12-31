//! The tunnel list of an SSH tab, without the toolkit: one line per
//! forward with its counts, and which ones can be stopped from here.

use wharfterm_core::transport::ssh::Running;
use wharfterm_core::tunnel::Spec;

use crate::ssh::Tunnel;

/// One forward as the tab menu shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    /// What the button next to it says, if there is one: listeners can be
    /// stopped, failed entries removed. A remote forward ends with the
    /// connection.
    pub action: Option<&'static str>,
}

/// The menu line for a forward and its start.
pub fn row((spec, started): &Tunnel) -> Row {
    match started {
        Ok(Running::Listener(forward)) => {
            let (opened, failed) = (forward.opened(), forward.failed());
            let mut text = format!("{spec}: on {}, {opened} opened", forward.local_addr());
            if failed > 0 {
                text.push_str(&format!(", {failed} failed"));
            }
            Row { text, action: Some("Stop") }
        }
        Ok(Running::Remote { address, port, .. }) => {
            Row { text: format!("{spec}: server port {address}:{port}"), action: Some("Stop") }
        }
        Err(e) => Row { text: format!("{spec}: failed: {e}"), action: Some("Remove") },
    }
}

/// Take the forward at `index` out of the list. Dropping a listener stops
/// it; a remote forward comes back as (address, port) for the caller to
/// cancel on the server. The note is for the screen.
pub fn stop(tunnels: &mut Vec<Tunnel>, index: usize) -> Option<(String, Option<(String, u16)>)> {
    if index >= tunnels.len() {
        return None;
    }
    let (spec, started) = tunnels.remove(index);
    let remote = match started {
        Ok(Running::Remote { address, port, .. }) => Some((address, port)),
        _ => None,
    };
    Some((format!("{spec}: stopped"), remote))
}

/// The spec typed in the menu's field: `-L 8080:db:5432`, or without the
/// dash (`L 8080:db:5432`). The error is a message for the user.
pub fn parse_typed(text: &str) -> Result<Spec, String> {
    let text = text.trim();
    if text.starts_with('-') { text.parse() } else { format!("-{text}").parse() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(text: &str) -> Spec {
        text.parse().unwrap()
    }

    #[test]
    fn rows_and_stopping() {
        let traffic = Default::default();
        let remote = Running::Remote { address: "0.0.0.0".into(), port: 9000, traffic };
        let mut tunnels = vec![
            (spec("-R 9000:localhost:22"), Ok(remote)),
            (spec("-L 8080:db:5432"), Err("address in use".into())),
        ];
        let rows: Vec<Row> = tunnels.iter().map(row).collect();
        assert_eq!(rows[0].text, "-R localhost:9000:localhost:22: server port 0.0.0.0:9000");
        assert_eq!(rows[0].action, Some("Stop"));
        assert_eq!(rows[1].text, "-L localhost:8080:db:5432: failed: address in use");
        assert_eq!(rows[1].action, Some("Remove"));

        assert_eq!(stop(&mut tunnels, 5), None);
        let failed = ("-L localhost:8080:db:5432: stopped".to_owned(), None);
        assert_eq!(stop(&mut tunnels, 1), Some(failed));
        let remote = Some(("0.0.0.0".to_owned(), 9000));
        let stopped = stop(&mut tunnels, 0).unwrap();
        assert_eq!(stopped.1, remote, "the server is asked to stop listening");
        assert!(tunnels.is_empty());
    }

    #[test]
    fn typed_specs() {
        assert_eq!(parse_typed(" -D 1080 "), Ok(spec("-D 1080")));
        assert_eq!(parse_typed("L8080:db:5432"), Ok(spec("-L 8080:db:5432")));
        assert!(parse_typed("8080").is_err());
        assert!(parse_typed("").is_err());
    }
}
