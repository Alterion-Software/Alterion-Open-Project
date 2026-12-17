//! DuneSpan as a place a plan can live.
//!
//! DuneSpan's PM plugin mounts the same sync protocol Alterion Collaborate
//! speaks, once for the whole site, under a fixed path. So a DuneSpan plan is
//! an ordinary shared plan on an ordinary Collaborate server whose address
//! happens to end in that path, and everything that syncs, streams and queues
//! a shared plan works on it unchanged. What is different is the key:
//!
//! ```text
//!   https://dunespan.example.com/api/plugins/coraldune.pm/collab
//!   \__________________________/\______________________________/
//!     the origin the person types      fixed: where the plugin
//!     on the Options page               mounts the protocol
//!
//!   server under a connected origin   ->  the DuneSpan token
//!   server that names the plugin,
//!     with no matching connection     ->  ask to connect DuneSpan first
//!   any other server                  ->  the Alterion sign in
//! ```
//!
//! **Why a pasted token and not a sign in.** The shell already knows how to
//! sign in through a browser (authorization code with PKCE) and how to bind a
//! session to this machine. Neither applies: DuneSpan has no OAuth client for
//! desktop applications, so there is no provider to send the browser to and no
//! refresh token to keep. What it offers is a personal access token, created by
//! the person on DuneSpan's PM projects page under "Desktop app", scoped to the
//! PM plugin and revocable there. Pasting it is the smallest flow that exists,
//! and it is the one DuneSpan supports.
//!
//! **Where the token is kept.** Not in `config.cfg`, which is plain text meant
//! to be read and edited by hand. It is sealed to this machine with the same
//! key derivation the Alterion session uses (see `alterion_shell::cloud::tokens`)
//! and written to a file of its own beside the settings, readable only by this
//! account on Unix. A copied file opens nowhere else, because the key is worked
//! out from the hardware and never written down.
//!
//! The token cannot go into the shell's platform store itself: the Keychain
//! entry and the registry value there are named for the one Alterion session
//! and hold exactly one record.

use serde::{Deserialize, Serialize};

use crate::cloud::collab::{self, CollabError, Listed};

/// Where DuneSpan's PM plugin mounts the sync protocol, under its origin.
pub const PLUGIN_PATH: &str = "/api/plugins/coraldune.pm/collab";

/// What every DuneSpan PM token starts with.
///
/// Checked before anything is sent, so that pasting the wrong thing (a
/// password, an Alterion token, half a token) is answered at once rather than
/// by a server that can only say "no".
pub const TOKEN_PREFIX: &str = "dsp_pm_";

/// Where somebody makes a token, said the same way everywhere it is said.
const WHERE_TOKENS_ARE_MADE: &str =
    "on DuneSpan's PM projects page, in the Desktop app panel";

/// A DuneSpan this copy is connected to.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    /// The address DuneSpan is opened at, scheme and all, with no slash at
    /// the end. Not a secret.
    pub origin: String,
    token: String,
}

/// Written out by hand so the token cannot reach a log through a stray `{:?}`.
impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("origin", &self.origin)
            .field("token", &"(withheld)")
            .finish()
    }
}

impl Connection {
    pub fn new(origin: String, token: String) -> Connection {
        Connection { origin, token }
    }

    /// The token, for a request header and for nothing else.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The Collaborate address this DuneSpan answers at.
    pub fn base(&self) -> String {
        base_for(&self.origin)
    }
}

// ---------------------------------------------------------- addresses

/// The Collaborate address under a DuneSpan origin.
pub fn base_for(origin: &str) -> String {
    format!("{}{PLUGIN_PATH}", origin.trim().trim_end_matches('/'))
}

/// Read what somebody typed as a DuneSpan address.
///
/// Forgiving about what people paste and strict about where a token may go.
/// A bare host gets `https://`, because that is what DuneSpan is served on and
/// asking somebody to type it is asking for a mistake. The whole Collaborate
/// address, pasted from a link, is cut back to its origin, since it names the
/// same place. Plain HTTP is refused except on this machine, by the same rule
/// every other address in the application follows: a token sent in the clear
/// is a token somebody else has.
pub fn origin(typed: &str) -> Result<String, String> {
    // Trailing slashes come off after the scheme is found, not before, so
    // an address that is nothing but a scheme is left with no host rather
    // than read as a host called "https:".
    let typed = typed.trim();
    if typed.trim_end_matches('/').is_empty() {
        return Err(
            "Type the address you open DuneSpan at, for example https://dunespan.example.com."
                .into(),
        );
    }
    if typed.contains(char::is_whitespace) || typed.contains(['?', '#']) {
        return Err(format!(
            "{typed} is not an address DuneSpan can be at. Type just the address you open it \
             at, for example https://dunespan.example.com."
        ));
    }
    let with_scheme = if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    };
    let with_scheme = with_scheme.trim_end_matches('/');
    let origin = with_scheme
        .strip_suffix(PLUGIN_PATH)
        .unwrap_or(with_scheme)
        .trim_end_matches('/')
        .to_string();
    let host = origin
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
        .unwrap_or_default();
    if host.is_empty() {
        return Err(format!("{typed} has no host in it. Type the address you open DuneSpan at."));
    }
    match collab::base(&origin) {
        Ok(origin) => Ok(origin),
        Err(_) => Err(format!(
            "{origin} is not an encrypted address, and connecting would send your DuneSpan token \
             over it. Use the https address DuneSpan is served on."
        )),
    }
}

/// Whether a Collaborate address is the one under this DuneSpan origin.
///
/// On a path boundary, so a DuneSpan at `/pm` is not mistaken for one at
/// `/pm-old`, and a token for one site is never sent to another.
pub fn is_under(server: &str, origin: &str) -> bool {
    let server = server.trim().trim_end_matches('/');
    let base = base_for(origin);
    server == base || server.starts_with(&format!("{base}/"))
}

/// Whether a Collaborate address is a DuneSpan one, connected or not.
///
/// Read off the path alone, which is fixed by the plugin. This is how a link
/// to a DuneSpan this copy has never been connected to is recognised, so the
/// person can be asked to connect it rather than having their Alterion sign in
/// sent to a site that never issued it.
pub fn names_dunespan(server: &str) -> bool {
    let server = server.trim().trim_end_matches('/');
    server.ends_with(PLUGIN_PATH) || server.contains(&format!("{PLUGIN_PATH}/"))
}

/// The origin a DuneSpan Collaborate address belongs to, for saying which
/// DuneSpan to connect.
pub fn origin_of(server: &str) -> String {
    let server = server.trim().trim_end_matches('/');
    match server.find(PLUGIN_PATH) {
        Some(at) => server[..at].to_string(),
        None => server.to_string(),
    }
}

/// Which key opens a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// The Alterion sign in, as for every server before DuneSpan.
    Account,
    /// The connected DuneSpan's token.
    DuneSpan,
    /// A DuneSpan this copy is not connected to. Nothing is sent: the Alterion
    /// token means nothing there, and handing it over would give a site that
    /// never issued it a token for one that did.
    ConnectFirst,
}

/// Which key a server takes, given the DuneSpan this copy is connected to.
pub fn key_for(server: &str, connected: Option<&str>) -> Key {
    if let Some(origin) = connected
        && is_under(server, origin)
    {
        return Key::DuneSpan;
    }
    if names_dunespan(server) {
        Key::ConnectFirst
    } else {
        Key::Account
    }
}

/// What to tell somebody whose plan is on a DuneSpan this copy is not
/// connected to.
pub fn connect_first(server: &str) -> String {
    format!(
        "This plan is kept on DuneSpan at {}, and this copy is not connected to it. Connect it \
         first: File, then Options, then Alterion Collaborate, under DuneSpan. You need the \
         address and a token, which you create {WHERE_TOKENS_ARE_MADE}. Then try again.",
        origin_of(server)
    )
}

/// What a pasted token amounts to, or why it is not one.
pub fn token(typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err(format!("Paste a token. You create one {WHERE_TOKENS_ARE_MADE}."));
    }
    if !typed.starts_with(TOKEN_PREFIX)
        || typed.len() == TOKEN_PREFIX.len()
        || typed.contains(char::is_whitespace)
    {
        return Err(format!(
            "That is not a DuneSpan desktop token. They start with {TOKEN_PREFIX} and are \
             created {WHERE_TOKENS_ARE_MADE}."
        ));
    }
    Ok(typed.to_string())
}

// ------------------------------------------------------------ the wire

/// Put a DuneSpan refusal in DuneSpan's terms.
///
/// The general messages talk about signing in and the Options page's server
/// address, neither of which is what is wrong when a DuneSpan token stops
/// working. These say what is.
fn in_dunespan_terms(error: CollabError, origin: &str) -> String {
    match error {
        CollabError::NotSignedIn => format!(
            "DuneSpan at {origin} did not accept the token. It may have been revoked, or made for \
             a different DuneSpan. Create a new one {WHERE_TOKENS_ARE_MADE}, then disconnect and \
             connect again with it."
        ),
        CollabError::NoSuchProject => format!(
            "{origin} answered, but there is no DuneSpan PM plugin at {}. Check the address: it \
             is the one you open DuneSpan at in a browser.",
            base_for(origin)
        ),
        CollabError::NotAllowed => format!(
            "DuneSpan at {origin} recognised the token but would not list your projects with it. \
             Check that it was made {WHERE_TOKENS_ARE_MADE}, which scopes it to the PM plugin."
        ),
        CollabError::NotReached { why, .. } => {
            format!("DuneSpan at {origin} could not be reached: {why}.")
        }
        other => other.to_string(),
    }
}

/// Connecting worked: what to keep, and what was found.
#[derive(Debug, Clone)]
pub struct Connected {
    pub connection: Connection,
    pub projects: Vec<Listed>,
    /// Whether the connection could be kept for next time. A failure here
    /// still leaves this run connected; it only means connecting again after
    /// a restart.
    pub kept: Result<(), String>,
}

/// Check a token against a DuneSpan, and keep it if it works.
///
/// The projects list is the check: it answers 200 for a good token and 401
/// for a bad or revoked one, and what it answers with is the first thing the
/// person will want to see anyway. Blocking, so it runs on a worker.
pub async fn connect(origin: String, token: String) -> Result<Connected, String> {
    let connection = Connection::new(origin, token);
    let projects = collab::projects(&connection.base(), connection.token())
        .await
        .map_err(|error| in_dunespan_terms(error, &connection.origin))?;
    let kept = save(&connection);
    Ok(Connected {
        connection,
        projects,
        kept,
    })
}

/// The projects this connection can open. Blocking, so it runs on a worker.
pub async fn projects(connection: Connection) -> Result<Vec<Listed>, String> {
    collab::projects(&connection.base(), connection.token())
        .await
        .map_err(|error| in_dunespan_terms(error, &connection.origin))
}

/// What the server calls a role, in the words the list shows.
pub fn role_words(role: &str) -> &'static str {
    match role {
        "owner" => "Owner",
        "editor" => "Can edit",
        "viewer" => "Can only look",
        _ => "Member",
    }
}

// -------------------------------------------------------- keeping it

/// The file the sealed connection lives in, beside the settings.
fn path() -> Option<std::path::PathBuf> {
    crate::settings::config_root().map(|dir| dir.join("dunespan.connection"))
}

/// The key a connection is sealed with: this machine's exact hardware tier,
/// as the Alterion session uses.
fn key_material() -> Result<Vec<u8>, String> {
    crate::cloud::device::components()
        .map(crate::cloud::device::DeviceComponents::key_material)
        .map_err(|absent| absent.to_string())
}

/// The connection as the bytes that are sealed. Split out so the shape can be
/// checked without a machine to seal it to.
fn encode(connection: &Connection) -> Option<Vec<u8>> {
    serde_json::to_vec(connection).ok()
}

fn decode(plain: &[u8]) -> Option<Connection> {
    serde_json::from_slice(plain).ok()
}

/// Write the sealed bytes where only this account can read them.
#[cfg(unix)]
fn write_blob(path: std::path::PathBuf, blob: &[u8]) -> Result<(), String> {
    use crate::cloud::tokens::TokenStore;
    crate::cloud::tokens::FileStore::at(path)
        .save(blob)
        .map_err(|error| error.to_string())
}

/// The same where there is no file mode to set. What is written is sealed to
/// this machine either way, so the file on its own opens nowhere else.
#[cfg(not(unix))]
fn write_blob(path: std::path::PathBuf, blob: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        alterion_fs::create_dir_all(parent)
            .map_err(|error| format!("{} ({error})", parent.display()))?;
    }
    alterion_fs::write(&path, blob).map_err(|error| format!("{} ({error})", path.display()))
}

/// Keep a connection for next time, sealed to this machine.
pub fn save(connection: &Connection) -> Result<(), String> {
    let path = path().ok_or("there is no settings folder to keep it in")?;
    let material = key_material()?;
    let plain = encode(connection).ok_or("it could not be prepared")?;
    let sealed = crate::cloud::tokens::seal(&material, &plain)
        .ok_or("the system random number generator could not be read")?;
    write_blob(path, &sealed)
}

/// The connection from last time, if this machine can still open it.
///
/// Every way this can come to nothing means the same thing, that DuneSpan is
/// not connected, so none of them is worth a dialog. Reads a file and works
/// out a key, and sends nothing anywhere.
pub fn load() -> Option<Connection> {
    let sealed = alterion_fs::read(path()?).ok()?;
    let material = key_material().ok()?;
    let plain = crate::cloud::tokens::unseal(&material, &sealed)?;
    decode(&plain)
}

/// Forget the connection on this machine.
///
/// The token itself stays valid on DuneSpan until it is revoked there, which
/// is said where Disconnect is offered.
pub fn forget() {
    if let Some(path) = path() {
        let _ = alterion_fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0198f0c2-1111-4222-8333-444455556666";

    #[test]
    fn the_collaborate_address_is_the_origin_and_the_plugin_path() {
        assert_eq!(
            base_for("https://dunespan.example.com"),
            "https://dunespan.example.com/api/plugins/coraldune.pm/collab"
        );
        // A slash typed at the end is not a second path segment.
        assert_eq!(
            base_for("https://dunespan.example.com/"),
            "https://dunespan.example.com/api/plugins/coraldune.pm/collab"
        );
        let connection = Connection::new("https://ds.example.org/pm".into(), "dsp_pm_x".into());
        assert_eq!(connection.base(), "https://ds.example.org/pm/api/plugins/coraldune.pm/collab");
    }

    #[test]
    fn what_people_type_as_an_origin_is_tidied_rather_than_refused() {
        assert_eq!(origin("dunespan.example.com").unwrap(), "https://dunespan.example.com");
        assert_eq!(origin(" https://dunespan.example.com/ ").unwrap(), "https://dunespan.example.com");
        // The whole Collaborate address, copied from a link, names the same place.
        assert_eq!(
            origin("https://dunespan.example.com/api/plugins/coraldune.pm/collab/").unwrap(),
            "https://dunespan.example.com"
        );
        assert_eq!(origin("http://localhost:8080").unwrap(), "http://localhost:8080");
    }

    #[test]
    fn an_origin_a_token_must_not_be_sent_to_is_refused() {
        assert!(origin("").is_err());
        assert!(origin("http://dunespan.example.com").is_err(), "plain http off this machine");
        assert!(origin("https://").is_err());
        assert!(origin("https://dunespan.example.com/?next=evil").is_err());
        assert!(origin("dune span.example.com").is_err());
    }

    #[test]
    fn a_server_is_under_an_origin_only_on_a_path_boundary() {
        let origin = "https://dunespan.example.com";
        assert!(is_under("https://dunespan.example.com/api/plugins/coraldune.pm/collab", origin));
        assert!(is_under("https://dunespan.example.com/api/plugins/coraldune.pm/collab/", origin));
        assert!(!is_under("https://dunespan.example.com", origin), "the origin is not the base");
        assert!(!is_under(
            "https://dunespan.example.com/api/plugins/coraldune.pm/collabx",
            origin
        ));
        // Another site whose name starts the same way is another site.
        assert!(!is_under(
            "https://dunespan.example.com.evil.org/api/plugins/coraldune.pm/collab",
            origin
        ));
        assert!(!is_under("https://collaborate.example.org", origin));
    }

    #[test]
    fn the_token_is_chosen_by_the_server_it_is_for() {
        let connected = Some("https://dunespan.example.com");
        let dunespan = "https://dunespan.example.com/api/plugins/coraldune.pm/collab";
        assert_eq!(key_for(dunespan, connected), Key::DuneSpan);
        assert_eq!(key_for("https://collaborate.example.org", connected), Key::Account);
        assert_eq!(key_for("https://collaborate.example.org", None), Key::Account);
        // A DuneSpan with no connection, or a different one from the one
        // connected, gets neither key.
        assert_eq!(key_for(dunespan, None), Key::ConnectFirst);
        assert_eq!(
            key_for("https://other.example.net/api/plugins/coraldune.pm/collab", connected),
            Key::ConnectFirst
        );
    }

    #[test]
    fn a_dunespan_link_is_recognised_as_one() {
        let share = crate::cloud::share::read(&format!(
            "aop://dunespan.example.com/api/plugins/coraldune.pm/collab/plan/{ID}"
        ))
        .expect("DuneSpan's Open in Open Project link is an ordinary link");
        assert_eq!(share.server, "https://dunespan.example.com/api/plugins/coraldune.pm/collab");
        assert_eq!(share.project, ID);
        assert!(names_dunespan(&share.server));
        assert_eq!(origin_of(&share.server), "https://dunespan.example.com");
        assert_eq!(key_for(&share.server, Some("https://dunespan.example.com")), Key::DuneSpan);
        assert_eq!(key_for(&share.server, None), Key::ConnectFirst);
        assert!(connect_first(&share.server).contains("https://dunespan.example.com"));

        let alterion = crate::cloud::share::read(&format!("aop://sync.example.org/plan/{ID}")).unwrap();
        assert!(!names_dunespan(&alterion.server));
    }

    #[test]
    fn only_something_shaped_like_a_desktop_token_is_taken() {
        assert_eq!(token("  dsp_pm_abc123  ").unwrap(), "dsp_pm_abc123");
        assert!(token("").is_err());
        assert!(token("dsp_pm_").is_err(), "the prefix alone is not a token");
        assert!(token("hunter2").is_err());
        assert!(token("dsp_pm_abc 123").is_err());
    }

    #[test]
    fn a_connection_never_prints_its_token() {
        let connection = Connection::new("https://dunespan.example.com".into(), "dsp_pm_secret".into());
        let printed = format!("{connection:?}");
        assert!(!printed.contains("dsp_pm_secret"), "got {printed}");
        assert!(printed.contains("dunespan.example.com"));
    }

    #[test]
    fn a_connection_survives_being_encoded_for_sealing() {
        let connection = Connection::new("https://dunespan.example.com".into(), "dsp_pm_abc".into());
        let plain = encode(&connection).expect("it serialises");
        assert_eq!(decode(&plain), Some(connection));
        assert_eq!(decode(b"not json"), None);
    }

    #[test]
    fn a_revoked_token_is_said_in_dunespan_terms() {
        let said = in_dunespan_terms(CollabError::NotSignedIn, "https://dunespan.example.com");
        assert!(said.contains("revoked") && said.contains("Desktop app"), "got {said}");
        let said = in_dunespan_terms(CollabError::NoSuchProject, "https://dunespan.example.com");
        assert!(said.contains("/api/plugins/coraldune.pm/collab"), "got {said}");
    }
}
