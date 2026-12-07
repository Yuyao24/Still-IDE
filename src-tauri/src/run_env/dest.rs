//! Where a launch goes: the effective SSH destination (from `ssh -G`, which applies the person's
//! SSH configuration without connecting) and the Docker daemon a dev-container launch reaches.

use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Destination {
    pub user: String,
    pub hostname: String,
    pub port: u16,
    pub proxyjump: Option<String>,
    pub proxycommand: Option<String>,
    pub hostkeyalias: Option<String>,
}

fn optional(value: Option<&String>) -> Option<String> {
    value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty() && !text.eq_ignore_ascii_case("none"))
}

/// Parses `ssh -G` output (`key value` lines). None when a required field is missing or odd.
pub fn parse_ssh_g(text: &str) -> Option<Destination> {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once(' ') else {
            continue;
        };
        fields
            .entry(key.to_ascii_lowercase())
            .or_insert_with(|| value.trim().to_owned());
    }
    let user = fields.get("user")?.trim().to_owned();
    let hostname = fields.get("hostname")?.trim().to_ascii_lowercase();
    let port: u16 = fields.get("port")?.trim().parse().ok()?;
    if user.is_empty() || hostname.is_empty() || port == 0 || hostname.contains(char::is_whitespace)
    {
        return None;
    }
    Some(Destination {
        user,
        hostname,
        port,
        proxyjump: optional(fields.get("proxyjump")),
        proxycommand: optional(fields.get("proxycommand")),
        hostkeyalias: optional(fields.get("hostkeyalias")),
    })
}

impl Destination {
    pub fn digest(&self) -> String {
        digest(&[
            "dest",
            &self.user,
            &self.hostname,
            &self.port.to_string(),
            self.proxyjump.as_deref().unwrap_or(""),
            self.proxycommand.as_deref().unwrap_or(""),
            self.hostkeyalias.as_deref().unwrap_or(""),
        ])
    }
    pub fn display(&self) -> String {
        let mut text = format!("{}@{}:{}", self.user, self.hostname, self.port);
        if let Some(jump) = &self.proxyjump {
            text.push_str(&format!(" via {jump}"));
        } else if self.proxycommand.is_some() {
            text.push_str(" via a proxy command");
        }
        text
    }
    /// `-o` options that pin the verified destination. Options on the command line take precedence
    /// over the SSH configuration, so a config change after the check can't redirect the launch.
    pub fn pin_options(&self) -> Vec<String> {
        let mut options = vec![
            "-o".into(),
            format!("HostName={}", self.hostname),
            "-o".into(),
            format!("User={}", self.user),
            "-o".into(),
            format!("Port={}", self.port),
        ];
        if let Some(jump) = &self.proxyjump {
            options.extend(["-o".into(), format!("ProxyJump={jump}")]);
        } else if let Some(command) = &self.proxycommand {
            options.extend(["-o".into(), format!("ProxyCommand={command}")]);
        } else {
            options.extend(["-o".into(), "ProxyJump=none".into()]);
        }
        if let Some(alias) = &self.hostkeyalias {
            options.extend(["-o".into(), format!("HostKeyAlias={alias}")]);
        }
        options
    }
}

/// The Docker daemon and container a dev-container launch goes to.
#[derive(Clone, Debug, PartialEq)]
pub struct DockerIdentity {
    pub binary: String,
    /// `--host <endpoint>` (when `DOCKER_HOST` is set) or `--context <name>`; used for every Docker
    /// call of the launch, with `DOCKER_HOST` and `DOCKER_CONTEXT` removed from the environment.
    pub pin: Vec<String>,
    /// The daemon the person's own environment reaches, and the one the pin reaches: must be equal.
    pub user_engine: String,
    pub pinned_engine: String,
    /// SHA-256 of the selected context's metadata files.
    pub meta_digest: String,
    pub container: String,
    pub exec_user: Option<String>,
    pub workspace: String,
}

impl DockerIdentity {
    pub fn digest(&self) -> String {
        digest(&[
            "docker",
            &self.binary,
            &self.pin.join("\u{1f}"),
            &self.user_engine,
            &self.pinned_engine,
            &self.meta_digest,
            &self.container,
            self.exec_user.as_deref().unwrap_or(""),
            &self.workspace,
        ])
    }
}
