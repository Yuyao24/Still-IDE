//! What a login prompt asks for, who asks it, and whether a remembered password may answer it.
//!
//! With a jump host several ssh processes sign in one after the other, and all of them send their
//! prompts here. A password must only ever reach the server it was typed for, so it is remembered
//! under the account ssh names in the prompt ("ann@db's password:", "(ann@db) Password:").

use super::program;
use crate::{process::command, run_env::dest::Destination};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Password,
    Passphrase,
    Code,
    /// Anything else. Typed hidden, and never remembered.
    Other,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Password => "password",
            Kind::Passphrase => "passphrase",
            Kind::Code => "code",
            Kind::Other => "other",
        }
    }
}

#[derive(PartialEq, Debug)]
pub struct Question {
    pub kind: Kind,
    /// The account asking, as ssh names it: "user@host".
    pub asker: Option<String>,
    /// For a passphrase, the key it unlocks.
    key: Option<String>,
}

/// ssh asking whether to go on with a server it has no key for yet.
#[derive(Clone, PartialEq, Debug)]
pub struct NewKey {
    /// The server as ssh's known_hosts file names it: "db" or "[db]:2222".
    pub name: String,
    /// "ED25519"
    pub algorithm: String,
    /// "SHA256:…"
    pub fingerprint: String,
}

pub fn new_key(prompt: &str) -> Option<NewKey> {
    let rest = prompt.trim_start().strip_prefix("The authenticity of host '")?;
    if !rest.contains("continue connecting (yes/no") {
        return None;
    }
    let name = rest[..rest.find('\'')?].split(" (").next()?.trim();
    let line = rest.lines().find(|line| line.contains(" key fingerprint is"))?;
    let (algorithm, print) = line.split_once(" key fingerprint is")?;
    let print = print.trim_start_matches(':').trim().trim_end_matches('.');
    let clean = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_graphic());
    (clean(name) && clean(algorithm.trim()) && clean(print) && print.contains(':')).then(|| NewKey { name: name.into(), algorithm: algorithm.trim().into(), fingerprint: print.into() })
}

/// What the "New server key" window shows.
#[derive(serde::Serialize, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct KeyQuestion {
    pub algorithm: String,
    pub fingerprint: String,
    /// The server asked about. With the account to sign in with when nothing is in between.
    pub server: String,
    /// `server` is a jump host on the way to this one.
    pub leads_to: Option<String>,
    /// `server` is behind this jump host.
    pub behind: Option<String>,
}

pub fn key_question(key: &NewKey, route: Option<&Route>) -> KeyQuestion {
    let question = |server: String, leads_to, behind| KeyQuestion { algorithm: key.algorithm.clone(), fingerprint: key.fingerprint.clone(), server, leads_to, behind };
    let Some(route) = route else { return question(key.name.clone(), None, None) };
    let target = &route.machines[0];
    let mut found = route.machines.iter().enumerate().filter(|(_, machine)| machine.known_as.eq_ignore_ascii_case(&key.name));
    match (found.next(), found.next()) {
        (Some((0, _)), None) => match &route.gate {
            Some(gate) => question(target.address.clone(), None, Some(gate.clone())),
            None if route.proxied => question(target.address.clone(), None, None),
            None => question(format!("{}@{}", target.user, target.address), None, None),
        },
        (Some((_, hop)), None) => question(hop.address.clone(), Some(target.address.clone()), None),
        // Not one Still can place on the way: only what ssh says.
        _ => question(key.name.clone(), None, None),
    }
}

pub fn read(prompt: &str) -> Question {
    let text = prompt.trim().trim_end_matches(':').trim_end();
    let question = |kind, asker: Option<&str>, key: Option<&str>| Question { kind, asker: asker.map(account), key: key.map(str::to_owned) };
    // ssh's own wording.
    if let Some(key) = text.strip_prefix("Enter passphrase for ") {
        let key = key.strip_prefix("key ").unwrap_or(key).trim_matches(['\'', '"']);
        return question(Kind::Passphrase, None, Some(key));
    }
    if text.starts_with("Enter PIN for ") {
        return question(Kind::Other, None, None);
    }
    if let Some(name) = text.strip_suffix("'s password").filter(|name| is_account(name)) {
        return question(Kind::Password, Some(name), None);
    }
    // The server's wording, after the account ssh puts in front of it.
    let (asker, words) = match text.strip_prefix('(').and_then(|rest| rest.split_once(')')) {
        Some((name, rest)) if is_account(name) => (Some(name), rest),
        _ => (None, text),
    };
    question(kind_of(words), asker, None)
}

fn is_account(text: &str) -> bool {
    text.split_once('@').is_some_and(|(user, host)| !user.is_empty() && !host.is_empty()) && !text.contains(char::is_whitespace)
}

/// Which kind of answer the server's words ask for. Only whole words count, and never names: a
/// server called "shipping" or an account "me@token-service" says nothing about the answer.
fn kind_of(text: &str) -> Kind {
    let lower = text.to_lowercase();
    if ["one-time password", "one time password"].iter().any(|words| lower.contains(words)) {
        return Kind::Code;
    }
    let mut words = Vec::new();
    let mut quoted = false;
    for part in lower.split_whitespace() {
        let opens = part.starts_with(['\'', '"', '`']);
        if !quoted && !opens && !part.contains('@') {
            words.extend(part.split(|c: char| !c.is_alphanumeric()));
        }
        quoted = (quoted || opens) && !part.trim_end_matches([':', '.', ',', ')']).ends_with(['\'', '"']);
    }
    let has = |list: &[&str]| words.iter().any(|word| list.contains(word));
    let code = has(&["verification", "code", "otp", "totp", "token", "passcode", "authenticator", "2fa", "duo", "pin"]);
    let password = has(&["password", "passwort", "passphrase"]);
    // Changing an expired password asks for the old and the new one: not a login.
    let changing = has(&["new", "old", "current", "retype", "again", "change", "expired"]);
    match (password, code) {
        (true, false) if !changing => Kind::Password,
        (false, true) => Kind::Code,
        _ => Kind::Other,
    }
}

/// "user@host" as ssh writes it in its password prompt: the user cut at 30 characters.
fn account(name: &str) -> String {
    let (user, host) = name.rsplit_once('@').unwrap_or(("", name));
    format!("{}@{}", user.chars().take(30).collect::<String>(), host.to_lowercase().chars().take(128).collect::<String>())
}

/// The accounts on the way to a server.
#[derive(Clone, PartialEq, Debug)]
pub struct Route {
    /// The server itself.
    pub target: String,
    /// Another ssh signs in first (or a proxy command that could be one).
    pub proxied: bool,
    /// Accounts that can't be told apart by name, such as two servers behind one address.
    unclear: Vec<String>,
    /// The server itself and then those on the way.
    machines: Vec<Machine>,
    /// The last jump host before the server.
    gate: Option<String>,
    /// The whole route, for an account it doesn't list.
    whole: String,
    /// Not every server on the way is known.
    unknown: bool,
}

#[derive(Clone, PartialEq, Debug)]
struct Machine {
    account: String,
    /// So that a password isn't used for another machine behind the same name.
    digest: String,
    user: String,
    /// "db" or "db:2222"
    address: String,
    /// The name in the known_hosts file.
    known_as: String,
}

impl Machine {
    fn new(destination: &Destination) -> Machine {
        let Destination { hostname, port, .. } = destination;
        Machine {
            account: name_of(destination),
            digest: destination.digest(),
            user: destination.user.clone(),
            address: if *port == 22 { hostname.clone() } else if hostname.contains(':') { format!("[{hostname}]:{port}") } else { format!("{hostname}:{port}") },
            known_as: match &destination.hostkeyalias {
                Some(alias) => alias.clone(),
                None if *port == 22 => hostname.clone(),
                None => format!("[{hostname}]:{port}"),
            },
        }
    }
}

impl Route {
    /// `resolve` gives the settings ssh would use for one more server (`ssh -G`).
    pub fn new(destination: &Destination, resolve: &dyn Fn(&str) -> Option<Destination>) -> Route {
        let target = name_of(destination);
        let mut route = Route {
            proxied: destination.proxyjump.is_some() || destination.proxycommand.is_some(),
            machines: vec![Machine::new(destination)],
            gate: None,
            whole: destination.digest(),
            target,
            unclear: Vec::new(),
            unknown: false,
        };
        route.follow(destination, resolve, 0);
        let mut names: Vec<_> = route.machines.iter().map(|machine| machine.account.clone()).collect();
        names.sort();
        route.unclear = names.windows(2).filter(|pair| pair[0] == pair[1]).map(|pair| pair[0].clone()).collect();
        route
    }

    fn follow(&mut self, from: &Destination, resolve: &dyn Fn(&str) -> Option<Destination>, depth: usize) {
        let hops = match (&from.proxyjump, &from.proxycommand) {
            (Some(jumps), _) => Some(jumps.split(',').map(|jump| if jump.starts_with("ssh://") { jump.to_owned() } else { format!("ssh://{jump}") }).collect()),
            (None, Some(line)) => proxy_hops(line, &from.user),
            (None, None) => return,
        };
        let Some(hops) = hops.filter(|_| depth < 5) else {
            self.unknown = true;
            return;
        };
        for hop in hops {
            match resolve(&hop) {
                Some(hop) => {
                    let machine = Machine::new(&hop);
                    if depth == 0 {
                        self.gate = Some(machine.address.clone());
                    }
                    self.machines.push(machine);
                    self.follow(&hop, resolve, depth + 1);
                }
                None => self.unknown = true,
            }
        }
    }

    fn login_key(&self, account: &str) -> Option<String> {
        if self.unknown || self.unclear.iter().any(|name| name == account) {
            return None;
        }
        let machine = self.machines.iter().find(|machine| machine.account == account).map_or(&self.whole, |machine| &machine.digest);
        Some(format!("login {account} {machine}"))
    }
}

/// ssh options that change neither where a connection goes nor the name it is asked under.
fn harmless_option(option: &str) -> bool {
    let name = option.split('=').next().unwrap_or_default().to_ascii_lowercase();
    option.contains('=')
        && ["stricthostkeychecking", "userknownhostsfile", "connecttimeout", "serveraliveinterval", "serveralivecountmax", "loglevel", "identityfile", "identitiesonly", "forwardagent", "compression", "batchmode", "tcpkeepalive"].contains(&name.as_str())
}

/// The servers a proxy command signs in to. None when that isn't certain, as for a script.
fn proxy_hops(line: &str, remote_user: &str) -> Option<Vec<String>> {
    let plain = |word: &str| !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "@._-:/\\".contains(c));
    let passes = |word: &str| matches!(word, "%h:%p" | "[%h]:%p" | "%h" | "%p");
    let mut words = line.split_whitespace().skip_while(|word| *word == "exec");
    let program = words.next().filter(|word| plain(word))?;
    let program = program.rsplit(['/', '\\']).next()?.trim_end_matches(".exe").to_ascii_lowercase();
    if ["nc", "ncat", "netcat", "socat", "connect", "corkscrew", "cloudflared"].contains(&program.as_str()) {
        // These only carry the connection, unless the line runs something else as well.
        return (!line.contains([';', '|', '&', '`', '$', '\n', '(', '<', '>']) && !line.to_ascii_lowercase().contains("exec:") && !line.to_ascii_lowercase().contains("system:")).then(Vec::new);
    }
    if program != "ssh" {
        return None;
    }
    let (mut user, mut port, mut host) = (None, None, None);
    while let Some(word) = words.next() {
        let word = word.strip_prefix("%r@").map_or_else(|| word.to_owned(), |host| format!("{remote_user}@{host}"));
        match word.as_str() {
            "-q" | "-T" | "-a" | "-A" | "-x" | "-C" | "-4" | "-6" => {}
            "-i" => { words.next()?; }
            "-o" => { words.next().filter(|word| harmless_option(word))?; }
            "-W" => { words.next().filter(|word| passes(word))?; }
            "-l" => user = Some(words.next().filter(|word| plain(word))?),
            "-p" => port = Some(words.next().filter(|word| plain(word))?),
            _ if host.is_none() && plain(&word) && !word.starts_with('-') && !word.contains([':', '/', '\\']) => host = Some(word.clone()),
            // What runs on the jump host: "nc %h %p".
            _ if host.is_some() && matches!(word.as_str(), "nc" | "netcat" | "ncat") => {
                if !words.all(passes) { return None }
                break;
            }
            _ => return None,
        }
    }
    let host = host?;
    let user = match user {
        Some(_) if host.contains('@') => return None,
        Some(user) => format!("{user}@"),
        None => String::new(),
    };
    Some(vec![format!("ssh://{user}{host}{}", port.map(|port| format!(":{port}")).unwrap_or_default())])
}

fn name_of(destination: &Destination) -> String {
    account(&format!("{}@{}", destination.user, destination.hostkeyalias.as_deref().unwrap_or(&destination.hostname)))
}

/// The name to remember this question's answer under. None: always ask, and keep nothing.
///
/// `names_askers`: this ssh puts the account in front of a server's own words. Without that, any
/// server on the way could word its prompt like another's.
pub fn memory_key(question: &Question, names_askers: bool, route: &dyn Fn() -> Option<Route>) -> Option<String> {
    match question.kind {
        Kind::Passphrase => question.key.as_ref().filter(|_| names_askers).map(|key| format!("key {key}")),
        Kind::Password => {
            let route = route()?;
            let name = match &question.asker {
                Some(asker) if names_askers || !route.proxied => asker,
                None if !route.proxied => &route.target,
                _ => return None,
            };
            route.login_key(name)
        }
        Kind::Code | Kind::Other => None,
    }
}

/// The key for the server's own password, when it can be told apart.
pub fn target_key(route: &Route) -> Option<String> {
    route.login_key(&route.target)
}

/// OpenSSH puts "(user@host)" in front of what a server asks since 8.5.
pub fn names_askers() -> bool {
    installed().is_some_and(|version| version >= (8, 5))
}

/// Before 8.4, ssh asks on a terminal if it finds one, where nobody sees it.
pub fn can_ask() -> bool {
    installed().is_none_or(|version| version >= (8, 4))
}

fn installed() -> Option<(u32, u32)> {
    static KNOWN: OnceLock<Option<(u32, u32)>> = OnceLock::new();
    *KNOWN.get_or_init(|| {
        let out = command(program(), &std::env::temp_dir()).arg("-V").output().ok()?;
        let text = if out.stderr.is_empty() { out.stdout } else { out.stderr };
        version(&String::from_utf8_lossy(&text))
    })
}

fn version(text: &str) -> Option<(u32, u32)> {
    let rest = text.trim().strip_prefix("OpenSSH_")?;
    let rest = rest.strip_prefix("for_Windows_").unwrap_or(rest);
    let (major, rest) = rest.split_once('.')?;
    let minor: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((major.parse().ok()?, minor.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(prompt: &str) -> Kind {
        read(prompt).kind
    }

    #[test]
    fn names_never_decide_what_is_asked() {
        for host in ["shipping", "barcode-api", "spinnaker", "pin", "token", "duo.example.com", "code"] {
            for prompt in [format!("ann@{host}'s password: "), format!("(ann@{host}) Password: "), format!("(ann@{host}) Password for ann@{host}:"), format!("pin@{host}'s password:")] {
                assert_eq!(kind(&prompt), Kind::Password, "{prompt}");
            }
            assert_ne!(kind(&format!("Password for {host}:")), Kind::Code);
        }
        for key in ["/home/ann/.ssh/id_codesign", "/home/token/pin code/key", "C:\\Users\\pin\\.ssh\\id_rsa"] {
            assert_eq!(kind(&format!("Enter passphrase for key '{key}': ")), Kind::Passphrase, "{key}");
            assert_eq!(kind(&format!("Enter PIN for ED25519-SK key {key}: ")), Kind::Other, "{key}");
        }
    }

    #[test]
    fn codes_are_still_codes() {
        for prompt in ["Verification code: ", "(ann@db) Verification code:", "(ann@db) Duo two-factor login\nPasscode or option (1-2): ", "One-time password (OATH) for `ann': ", "OTP:", "Enter PIN:", "(ann@pin) Token:"] {
            assert_eq!(kind(prompt), Kind::Code, "{prompt}");
        }
    }

    #[test]
    fn unclear_or_password_changing_prompts_are_hidden_and_not_remembered() {
        for prompt in ["(ann@db) New password: ", "(ann@db) Retype new password:", "(ann@db) Current password:", "Enter ann@db's old password: ", "Password + token:", "Contraseña:"] {
            assert_eq!(kind(prompt), Kind::Other, "{prompt}");
            assert_eq!(memory_key(&read(prompt), true, &|| Some(direct())), None);
        }
    }

    fn asks(name: &str) -> String {
        format!("The authenticity of host '{name}' can't be established.\nED25519 key fingerprint is SHA256:c+FI/x4.\nThis key is not known by any other names.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ")
    }

    #[test]
    fn a_new_key_is_read_from_what_ssh_asks() {
        let key = new_key(&asks("[db]:2222 ([10.0.0.2]:2222)")).unwrap();
        assert_eq!(key, NewKey { name: "[db]:2222".into(), algorithm: "ED25519".into(), fingerprint: "SHA256:c+FI/x4".into() });
        assert_eq!(new_key(&asks("db (<no hostip for proxy command>)")).unwrap().name, "db");
        assert_eq!(new_key(&asks("db (10.0.0.2)").replace(" is SHA256", " is: SHA256")).unwrap().fingerprint, "SHA256:c+FI/x4", "newer versions");
        assert_eq!(new_key("(ann@db) The authenticity of host 'x' ... key fingerprint is SHA256:a.\ncontinue connecting (yes/no)?"), None);
        assert_eq!(new_key("Accept updated hostkeys? (yes/no): "), None);
        assert_eq!(new_key("The authenticity of host 'db' can't be established.\nAre you sure you want to continue connecting (yes/no)?"), None, "no fingerprint to compare");
    }

    #[test]
    fn the_window_says_which_server_on_the_way_it_is() {
        let ask = |name: &str, route: Option<&Route>| {
            let question = key_question(&new_key(&asks(name)).unwrap(), route);
            (question.server, question.leads_to, question.behind)
        };
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(ask("db (10.0.0.2)", Some(&direct())), ("ann@db".into(), None, None));
        let route = via("bastion");
        assert_eq!(ask("gate.example (1.1.1.1)", Some(&route)), ("gate.example".into(), some("db"), None));
        assert_eq!(ask("db (<no hostip for proxy command>)", Some(&route)), ("db".into(), None, some("gate.example")));
        assert_eq!(ask("db", Some(&via("bastion,far"))).2, some("far"), "the last one before it");
        assert_eq!(ask("elsewhere (2.2.2.2)", Some(&route)), ("elsewhere".into(), None, None));
        assert_eq!(ask("db", Some(&via("bob@same"))), ("db".into(), None, None), "could be either");
        assert_eq!(ask("db", None), ("db".into(), None, None));
        let odd = Route::new(&Destination { port: 2222, hostkeyalias: Some("prod".into()), ..to("ann", "db") }, &resolve);
        assert_eq!(ask("prod (10.0.0.2)", Some(&odd)).0, "ann@db:2222");
        assert_eq!(ask("[db]:2222", Some(&Route::new(&Destination { port: 2222, ..to("ann", "db") }, &resolve))).0, "ann@db:2222");
    }

    fn to(user: &str, host: &str) -> Destination {
        Destination { user: user.into(), hostname: host.into(), port: 22, proxyjump: None, proxycommand: None, hostkeyalias: None }
    }
    fn direct() -> Route {
        Route::new(&to("ann", "db"), &|_| None)
    }
    /// "bastion" is gate.example, "inner" goes through bastion, and "same" is the target's address.
    fn resolve(name: &str) -> Option<Destination> {
        let name = name.trim_start_matches("ssh://");
        let (user, host) = name.split_once('@').unwrap_or(("ann", name));
        let host = host.split(':').next().unwrap();
        Some(match host {
            "bastion" => to(user, "gate.example"),
            "inner" => Destination { proxyjump: Some("bastion".into()), ..to(user, "inner.example") },
            "same" => to(user, "db"),
            "loop" => Destination { proxyjump: Some("loop".into()), ..to(user, "loop") },
            "broken" => return None,
            _ => to(user, host),
        })
    }
    fn via(jump: &str) -> Route {
        Route::new(&Destination { proxyjump: Some(jump.into()), ..to("ann", "db") }, &resolve)
    }
    fn key(prompt: &str, route: &Route, names: bool) -> Option<String> {
        memory_key(&read(prompt), names, &|| Some(route.clone()))
    }

    #[test]
    fn each_server_on_the_way_has_its_own_password() {
        let route = via("ann@bastion");
        let (target, jump) = (key("ann@db's password:", &route, true), key("ann@gate.example's password:", &route, true));
        assert!(target.as_deref().unwrap().starts_with("login ann@db "));
        assert!(jump.as_deref().unwrap().starts_with("login ann@gate.example "));
        assert_eq!(key("(ann@db) Password: ", &route, true), target, "both ways of asking are one account");
        assert_eq!(target_key(&route), target);
        assert_eq!(key("Password: ", &route, true), None, "nobody named");
        // The words after the name are the server's: they can't claim to be someone else.
        assert_eq!(key("(ann@gate.example) ann@db's password:", &route, true), jump);
    }

    #[test]
    fn an_old_ssh_with_a_jump_host_remembers_nothing() {
        for prompt in ["ann@db's password:", "Password:", "Enter passphrase for key '/k':"] {
            assert_eq!(key(prompt, &via("bastion"), false), None, "{prompt}");
        }
        assert_eq!(key("Password:", &direct(), false), target_key(&direct()));
    }

    #[test]
    fn accounts_that_look_the_same_are_never_filled_in() {
        for jump in ["same", "ann@same:2223", "bastion,same", "broken", "loop"] {
            assert_eq!(key("ann@db's password:", &via(jump), true), None, "{jump}");
            assert_eq!(target_key(&via(jump)), None, "{jump}");
        }
        assert!(key("ann@db's password:", &via("bob@same"), true).is_some(), "another user");
        assert!(key("ann@db's password:", &via("inner"), true).is_some());
        let command = |line: &str| Route::new(&Destination { proxycommand: Some(line.into()), ..to("ann", "db") }, &resolve);
        assert_eq!(key("ann@db's password:", &command("ssh -W %h:%p same"), true), None);
        assert!(key("ann@db's password:", &command("ssh -W %h:%p bastion"), true).is_some());
        for line in ["ssh -W %h:%p ann@same", "/usr/bin/ssh -q -l ann -p 2222 same nc %h %p", "ssh -o Port=2 -W %h:%p bastion", "ssh -l ann -W %h:%p bob@same", "ssh -W %h:%p %r@same", "ssh -W %h:%p \"bastion\"", "./jump.sh %h", "nc %h %p; ssh same", "ssh -J same -W %h:%p bastion"] {
            assert_eq!(key("ann@db's password:", &command(line), true), None, "{line}");
        }
        for line in ["ssh -A -i ~/.ssh/k -o StrictHostKeyChecking=no -W %h:%p bastion", "ssh -W %h:%p %r@bastion"] {
            assert!(key("ann@db's password:", &command(line), true).is_some(), "{line}");
        }
        assert!(key("ann@db's password:", &command("nc -X 5 -x proxy:1080 %h %p"), true).is_some());
        assert_eq!(memory_key(&read("ann@db's password:"), true, &|| None), None, "unknown route");
    }

    #[test]
    fn another_machine_behind_the_same_name_is_another_account() {
        let port = |port| target_key(&Route::new(&Destination { port, ..to("ann", "localhost") }, &resolve));
        assert_ne!(port(2222), port(2223));
    }

    #[test]
    fn long_user_names_match_what_ssh_prints() {
        let user = "u".repeat(40);
        let route = Route::new(&to(&user, "DB"), &resolve);
        assert_eq!(key(&format!("{}@db's password:", "u".repeat(30)), &route, true), target_key(&route));
        assert_eq!(key(&format!("({user}@db) Password:"), &route, true), target_key(&route));
    }

    #[test]
    fn versions() {
        assert_eq!(version("OpenSSH_9.6p1 Ubuntu-3ubuntu13.20, OpenSSL 3.0.13"), Some((9, 6)));
        assert_eq!(version("OpenSSH_for_Windows_8.1p1, LibreSSL 3.0.2"), Some((8, 1)));
        assert_eq!(version("OpenSSH_10.2p1"), Some((10, 2)));
        assert_eq!(version("Sun_SSH_1.1"), None);
    }
}
