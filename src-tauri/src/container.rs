//! Dev containers: a project with `.devcontainer/devcontainer.json` (or `.devcontainer.json`) can
//! run its code, tests and terminals inside that container. Still builds or pulls the image, starts
//! a container with the project folder mounted, and runs things there with `docker exec`. When the
//! Dev Containers CLI (`devcontainer`) is installed, Still lets it bring the container up, so
//! features and Docker Compose setups work as well.
use crate::{
    process::{command, parse_args, plain_path, Jobs},
    tests::{emit_report, jacoco_reports, java_sources, parse_coverage, parse_jacoco, parse_junit, parse_unittest, TestResult, GRADLE_JACOCO, JACOCO},
    tools::{find, installed},
    workspace::{relative, root, Result},
};
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, State};

fn err(error: impl std::fmt::Display) -> String { error.to_string() }

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct ContainerInfo {
    /// The config file, relative to the project; empty when the project has none.
    config: String,
    name: String,
    /// Docker is installed and its engine answers.
    docker: bool,
    /// "none" (not made yet), "stopped" or "running".
    state: String,
    id: Option<String>,
    workspace: String,
    image: Option<String>,
    note: Option<String>,
}

/// devcontainer.json allows comments and trailing commas; serde_json doesn't.
fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let (mut index, mut in_string) = (0, false);
    while index < chars.len() {
        let char = chars[index];
        if in_string {
            out.push(char);
            if char == '\\' && index + 1 < chars.len() { out.push(chars[index + 1]); index += 1 }
            else if char == '"' { in_string = false }
        } else if char == '"' { in_string = true; out.push(char) }
        else if char == '/' && chars.get(index + 1) == Some(&'/') { while index < chars.len() && chars[index] != '\n' { index += 1 } continue }
        else if char == '/' && chars.get(index + 1) == Some(&'*') { index += 2; while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') { index += 1 } index += 2; continue }
        else { out.push(char) }
        index += 1;
    }
    // Trailing commas before } or ].
    let mut cleaned = String::with_capacity(out.len());
    let bytes: Vec<char> = out.chars().collect();
    let (mut in_string, mut escaped) = (false, false);
    for (index, char) in bytes.iter().enumerate() {
        if in_string {
            cleaned.push(*char);
            // Only a backslash that isn't escaped itself keeps the string open: "C:\\\\" ends here.
            if escaped { escaped = false } else if *char == '\\' { escaped = true } else if *char == '"' { in_string = false }
            continue;
        }
        if *char == '"' { in_string = true }
        if *char == ',' {
            let next = bytes[index + 1..].iter().find(|item| !item.is_whitespace());
            if matches!(next, Some('}') | Some(']')) { continue }
        }
        cleaned.push(*char);
    }
    cleaned
}

struct Config { file: PathBuf, value: serde_json::Value }

fn load(cwd: &Path) -> Option<Config> {
    let mut candidates = vec![cwd.join(".devcontainer/devcontainer.json"), cwd.join(".devcontainer.json")];
    if let Ok(entries) = std::fs::read_dir(cwd.join(".devcontainer")) {
        let mut nested: Vec<PathBuf> = entries.flatten().map(|entry| entry.path().join("devcontainer.json")).filter(|path| path.is_file()).collect();
        nested.sort();
        candidates.extend(nested);
    }
    let file = candidates.into_iter().find(|path| path.is_file())?;
    let text = std::fs::read_to_string(&file).ok()?;
    let value = serde_json::from_str(&strip_jsonc(text.trim_start_matches('\u{feff}'))).ok()?;
    Some(Config { file, value })
}

fn hash(text: &str) -> String {
    let mut value: u64 = 0xcbf29ce484222325;
    for byte in text.bytes() { value ^= byte as u64; value = value.wrapping_mul(0x100000001b3) }
    format!("{:08x}", value as u32)
}

fn folder_name(cwd: &Path) -> String {
    cwd.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_else(|| "project".into())
}

/// The label that marks this project's container (Still's own, or one the Dev Containers CLI made).
fn label(cwd: &Path) -> String { format!("still.root={}", hash(&crate::projects::plain(&cwd.to_string_lossy()))) }

fn docker(cwd: &Path) -> Option<PathBuf> { installed(cwd, "docker") }

fn workspace_folder(config: &Config, cwd: &Path) -> String {
    config.value["workspaceFolder"].as_str().map(String::from).unwrap_or_else(|| format!("/workspaces/{}", folder_name(cwd)))
}

/// The project's container: its id and whether it's running.
fn find_container(docker: &Path, cwd: &Path) -> Option<(String, bool)> {
    let out = command(docker, cwd).args(["ps", "-a", "--filter", &format!("label={}", label(cwd)), "--format", "{{.ID}} {{.State}}"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next()?;
    let (id, state) = line.split_once(' ')?;
    Some((id.to_owned(), state.trim() == "running"))
}

fn engine_answers(docker: &Path) -> bool {
    command(docker, &std::env::temp_dir()).args(["version", "--format", "{{.Server.Version}}"]).output().is_ok_and(|out| out.status.success())
}

fn info(cwd: &Path) -> ContainerInfo {
    let Some(config) = load(cwd) else { return ContainerInfo { state: "none".into(), ..Default::default() } };
    let relative = config.file.strip_prefix(cwd).map(|path| path.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    let name = config.value["name"].as_str().map(String::from).unwrap_or_else(|| folder_name(cwd));
    let workspace = workspace_folder(&config, cwd);
    let image = config.value["image"].as_str().map(String::from);
    let mut result = ContainerInfo { config: relative, name, state: "none".into(), workspace, image, ..Default::default() };
    let Some(docker) = docker(cwd) else { result.note = Some("Docker isn't installed. Install Docker Desktop (or Docker Engine) to use the dev container.".into()); return result };
    if !engine_answers(&docker) { result.note = Some("Docker is installed but its engine isn't running. Start Docker Desktop, then try again.".into()); return result }
    result.docker = true;
    if let Some((id, running)) = find_container(&docker, cwd) { result.id = Some(id); result.state = if running { "running".into() } else { "stopped".into() } }
    result
}

/// What the project's dev container is, and whether it's running.
#[tauri::command]
pub async fn container_status(root_path: String) -> Result<ContainerInfo> {
    tauri::async_runtime::spawn_blocking(move || Ok(info(&root(&root_path)?))).await.map_err(err)?
}

fn string_list(value: &serde_json::Value) -> Vec<String> {
    match value {
        serde_json::Value::String(text) => vec![text.clone()],
        serde_json::Value::Array(items) => items.iter().filter_map(|item| item.as_str().map(String::from)).collect(),
        _ => Vec::new(),
    }
}

/// `docker run --mount` for the project. Its value is read as CSV, so a comma or quote in a path needs quotes.
fn mount(source: &str, target: &str) -> String {
    let field = |name: &str, path: &str| {
        let text = format!("{name}={path}");
        if text.contains([',', '"']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
    };
    format!("type=bind,{},{}", field("source", source), field("target", target))
}

#[derive(Default)]
struct Ports {
    /// For `docker run -p`.
    publish: Vec<String>,
    /// Ports of other services, which only Docker Compose (through the Dev Containers CLI) has.
    skipped: Vec<String>,
    /// Those whose settings name an address other computers can reach.
    open: Vec<String>,
}

/// The ports a config asks for. They are published on this computer only: Docker's own default is
/// every network interface, past the firewall. An `appPort` that names an address keeps it.
fn published(value: &serde_json::Value) -> Ports {
    let mut ports = Ports::default();
    let listed = |name: &str| match &value[name] { serde_json::Value::Array(items) => items.clone(), serde_json::Value::Null => Vec::new(), one => vec![one.clone()] };
    let number = |text: &str| text.parse::<u16>().is_ok_and(|port| port > 0);
    // 8000 or 8000-8010, for the container's side also with /tcp or /udp.
    let range = |text: &str| text.split('-').count() <= 2 && text.split('-').all(number);
    for (name, item) in listed("forwardPorts").into_iter().map(|item| ("forwardPorts", item)).chain(listed("appPort").into_iter().map(|item| ("appPort", item))) {
        let text = match &item { serde_json::Value::Number(port) => port.to_string(), serde_json::Value::String(text) => text.trim().to_owned(), _ => continue };
        let (plain, protocol) = match text.split_once('/') { Some((plain, protocol)) => (plain, format!("/{protocol}")), None => (text.as_str(), String::new()) };
        let (rest, inside) = plain.rsplit_once(':').map_or((None, plain), |(rest, inside)| (Some(rest), inside));
        if !range(inside) || !["", "/tcp", "/udp"].contains(&protocol.as_str()) { ports.skipped.push(text); continue }
        let publish = match rest {
            None => format!("127.0.0.1:{inside}:{inside}{protocol}"),
            Some(outside) if range(outside) => format!("127.0.0.1:{outside}:{inside}{protocol}"),
            Some("localhost" | "127.0.0.1") => format!("127.0.0.1:{inside}:{inside}{protocol}"),
            // address:port:port
            Some(rest) if name == "appPort" => {
                let (address, outside) = rest.rsplit_once(':').unwrap_or((rest, inside));
                let ip = address.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>();
                let (Ok(ip), true) = (ip, outside.is_empty() || range(outside)) else { ports.skipped.push(text); continue };
                if !ip.is_loopback() { ports.open.push(text.clone()); }
                format!("{address}:{outside}:{inside}{protocol}")
            }
            Some(_) => { ports.skipped.push(text); continue }
        };
        if !ports.publish.contains(&publish) { ports.publish.push(publish); }
    }
    ports
}

/// Whether a container Still made has ports on every network interface, as earlier versions made them.
fn open_before(docker: &Path, cwd: &Path, id: &str) -> bool {
    let mut inspect = command(docker, cwd);
    inspect.args(["inspect", "--format", "{{index .Config.Labels \"still.project\"}}\n{{json .HostConfig.PortBindings}}", id]);
    docker_text(inspect).is_some_and(|text| text.split_once('\n').is_some_and(|(made_by_still, bindings)| !made_by_still.trim().is_empty() && any_interface(bindings)))
}

/// Docker's `PortBindings`: {"8000/tcp":[{"HostIp":"","HostPort":"8000"}]}; no address means every interface.
fn any_interface(bindings: &str) -> bool {
    let bindings: serde_json::Value = serde_json::from_str(bindings).unwrap_or_default();
    bindings.as_object().into_iter().flat_map(|ports| ports.values()).flat_map(|list| list.as_array().into_iter().flatten()).any(|binding| matches!(binding["HostIp"].as_str(), None | Some("" | "0.0.0.0" | "::")))
}

/// Gives `docker run` or `docker exec` variables for the container. `-e NAME` alone makes Docker take the
/// value from its own environment, which other users can't see, unlike its command line. A variable
/// that would change what Docker itself does goes on the command line after all.
fn pass_env(cmd: &mut std::process::Command, vars: &[(&str, &str)]) {
    const DOCKERS_OWN: &[&str] = &["PATH", "PATHEXT", "HOME", "USER", "USERNAME", "USERPROFILE", "HOMEDRIVE", "HOMEPATH", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "PROGRAMFILES", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "TMP", "TEMP", "TMPDIR", "TERM", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"];
    const FAMILIES: &[&str] = &["DOCKER", "BUILDKIT", "BUILDX", "COMPOSE", "MOBY", "OTEL", "LD_", "DYLD_", "GO", "SSL_CERT", "SSH_", "XDG_", "DBUS_", "CGO"];
    for (at, (key, value)) in vars.iter().enumerate() {
        // The last one wins, as it does with `-e NAME=value`.
        if vars[at + 1..].iter().any(|(later, _)| later == key) { continue }
        let upper = key.to_ascii_uppercase();
        let dockers = DOCKERS_OWN.contains(&upper.as_str()) || FAMILIES.iter().any(|family| upper.starts_with(family));
        // Windows sees `Name` and `NAME` as one variable; the container doesn't.
        let twin = vars.iter().any(|(other, _)| other != key && other.eq_ignore_ascii_case(key));
        if dockers || twin || key.is_empty() || key.contains('=') {
            // Built at its final size and zeroed when dropped (`Command` keeps its own copy).
            let mut pair = zeroize::Zeroizing::new(String::with_capacity(key.len() + 1 + value.len()));
            pair.push_str(key);
            pair.push('=');
            pair.push_str(value);
            cmd.arg("-e").arg(pair.as_str());
        } else {
            cmd.env(key, value).arg("-e").arg(key);
        }
    }
}

/// A lifecycle command (string for the shell, array for a program, object of several) in the container.
fn lifecycle(job: &crate::process::Job, docker: &Path, cwd: &Path, id: &str, workspace: &str, user: Option<&str>, value: &serde_json::Value, label: &str) -> Result<()> {
    let commands: Vec<serde_json::Value> = match value {
        serde_json::Value::Object(map) => map.values().cloned().collect(),
        serde_json::Value::Null => Vec::new(),
        other => vec![other.clone()],
    };
    for item in commands {
        let mut cmd = exec_base(docker, cwd, id, workspace, user, false, &[]);
        match &item {
            serde_json::Value::String(text) => { cmd.args(["sh", "-c", text]); }
            serde_json::Value::Array(_) => { cmd.args(string_list(&item)); }
            _ => continue,
        }
        job.emit("command", format!("$ {label}: {}\n", item.as_str().map(String::from).unwrap_or_else(|| string_list(&item).join(" "))));
        let (code, _) = job.run(&mut cmd, false)?;
        if code != 0 { return Err(format!("The dev container's {label} failed (exit code {code}).")) }
    }
    Ok(())
}

fn exec_base(docker: &Path, cwd: &Path, id: &str, workspace: &str, user: Option<&str>, interactive: bool, env: &[(String, String)]) -> std::process::Command {
    let mut cmd = command(docker, cwd);
    cmd.arg("exec");
    if interactive { cmd.arg("-i"); }
    cmd.args(["-w", workspace]);
    if let Some(user) = user { cmd.args(["-u", user]); }
    for (key, value) in env { cmd.arg("-e").arg(format!("{key}={value}")); }
    cmd.arg(id);
    cmd
}

/// Builds or pulls the image and starts the container (or starts the one already made).
#[tauri::command]
pub fn container_up(app: AppHandle, jobs: State<Jobs>, id: String, root_path: String, rebuild: Option<bool>) -> Result<()> {
    let cwd = root(&root_path)?;
    crate::trust::require(&cwd)?;
    let config = load(&cwd).ok_or("This project has no dev container (.devcontainer/devcontainer.json).")?;
    let docker = docker(&cwd).ok_or("Docker isn't installed. Install Docker Desktop (or Docker Engine) to use the dev container.")?;
    let events = app.clone();
    let rebuild = rebuild.unwrap_or(false);
    jobs.start(app, id, false, move |job| {
        if !engine_answers(&docker) { return Err("Docker's engine isn't running. Start Docker Desktop, then try again.".into()) }
        let value = &config.value;
        let workspace = workspace_folder(&config, &cwd);
        let user = value["remoteUser"].as_str().or(value["containerUser"].as_str()).map(String::from);
        let existing = find_container(&docker, &cwd);
        if rebuild {
            if let Some((old, _)) = &existing {
                job.emit("command", "$ docker rm -f (the old container)\n".into());
                let _ = job.run(command(&docker, &cwd).args(["rm", "-f", old]), false)?;
            }
        } else if let Some((existing, running)) = &existing {
            if open_before(&docker, &cwd, existing) && published(value).open.is_empty() {
                job.emit("stderr", "This dev container was made by an earlier version of Still, and its ports are open to other computers on your network. Rebuild the container to keep them on this computer.\n".into());
            }
            if !running {
                job.emit("command", "$ docker start\n".into());
                let (code, _) = job.run(command(&docker, &cwd).args(["start", existing]), false)?;
                if code != 0 { return Ok((code, Vec::new())) }
                lifecycle(job, &docker, &cwd, existing, &workspace, user.as_deref(), &value["postStartCommand"], "postStartCommand")?;
            } else { job.emit("stdout", "The dev container is already running.\n".into()) }
            let _ = events.emit("container-changed", ());
            return Ok((0, Vec::new()));
        }
        let config_dir = config.file.parent().unwrap_or(&cwd).to_path_buf();
        // The Dev Containers CLI handles features and Compose; use it when it's there.
        let cli = find(&cwd, "devcontainer");
        let needs_cli = value.get("dockerComposeFile").is_some() || value["features"].as_object().is_some_and(|features| !features.is_empty());
        if let Some(cli) = cli.filter(|_| needs_cli || value.get("image").is_none() && value.get("build").is_none() && value.get("dockerFile").is_none()) {
            let mut cmd = command(&cli, &cwd);
            cmd.args(["up", "--workspace-folder"]).arg(plain_path(&cwd).as_ref()).args(["--id-label", &label(&cwd)]);
            if rebuild { cmd.arg("--remove-existing-container"); }
            job.emit("command", "$ devcontainer up\n".into());
            let (code, _) = job.run(&mut cmd, false)?;
            let _ = events.emit("container-changed", ());
            return Ok((code, Vec::new()));
        }
        if needs_cli {
            return Err(if value.get("dockerComposeFile").is_some() { "This dev container uses Docker Compose. Install the Dev Containers CLI (npm install -g @devcontainers/cli) and Still will use it." } else { "This dev container uses features. Install the Dev Containers CLI (npm install -g @devcontainers/cli) and Still will use it." }.into());
        }
        // The image: build the Dockerfile, or use (and pull) the named image.
        let build = value.get("build").cloned().unwrap_or(serde_json::Value::Null);
        let dockerfile = build["dockerfile"].as_str().or(build["dockerFile"].as_str()).or(value["dockerFile"].as_str()).map(String::from);
        let image = if let Some(dockerfile) = dockerfile {
            let context = config_dir.join(build["context"].as_str().or(value["context"].as_str()).unwrap_or("."));
            let tag = format!("still-{}-{}", folder_name(&cwd).to_lowercase().chars().filter(|char| char.is_ascii_alphanumeric() || *char == '-').collect::<String>(), hash(&cwd.to_string_lossy()));
            let mut cmd = command(&docker, &cwd);
            cmd.args(["build", "-t", &tag, "-f"]).arg(plain_path(&config_dir.join(&dockerfile)).as_ref());
            if let Some(args) = build["args"].as_object() { for (key, value) in args { if let Some(value) = value.as_str() { cmd.arg("--build-arg").arg(format!("{key}={value}")); } } }
            if let Some(target) = build["target"].as_str() { cmd.args(["--target", target]); }
            cmd.arg(plain_path(&context).as_ref());
            job.emit("command", format!("$ docker build -f {dockerfile}\n"));
            let (code, _) = job.run(&mut cmd, false)?;
            if code != 0 { return Ok((code, Vec::new())) }
            tag
        } else if let Some(image) = value["image"].as_str() {
            let present = command(&docker, &cwd).args(["image", "inspect", image]).output().is_ok_and(|out| out.status.success());
            if !present {
                job.emit("command", format!("$ docker pull {image}\n"));
                let (code, _) = job.run(command(&docker, &cwd).args(["pull", image]), false)?;
                if code != 0 { return Ok((code, Vec::new())) }
            }
            image.to_owned()
        } else {
            return Err("The dev container config names no image or Dockerfile.".into());
        };
        let mut cmd = command(&docker, &cwd);
        cmd.args(["run", "-d", "--label", &label(&cwd), "--label", &format!("still.project={}", folder_name(&cwd))]);
        cmd.arg("--mount").arg(mount(&crate::projects::plain(&cwd.to_string_lossy()), &workspace));
        cmd.args(["-w", &workspace]);
        if let Some(env) = value["containerEnv"].as_object() { let env: Vec<(&str, &str)> = env.iter().filter_map(|(key, value)| Some((key.as_str(), value.as_str()?))).collect(); pass_env(&mut cmd, &env); }
        let ports = published(value);
        for port in &ports.publish { cmd.arg("-p").arg(port); }
        for port in &ports.skipped { job.emit("stderr", format!("Port {port} isn't forwarded: Still can only forward the dev container's own ports.\n")); }
        for port in &ports.open { job.emit("stderr", format!("Port {port} is open to other computers on your network, as the dev container's settings ask.\n")); }
        if let Some(user) = value["containerUser"].as_str() { cmd.args(["-u", user]); }
        cmd.args(string_list(&value["runArgs"]));
        // Keep the container up with a small loop, unless the config says to run the image's own command.
        let keep = value["overrideCommand"].as_bool().unwrap_or(true);
        if keep { cmd.args(["--entrypoint", "/bin/sh"]); }
        cmd.arg(&image);
        if keep { cmd.args(["-c", "trap 'exit 0' TERM INT; while sleep 1000 & wait $!; do :; done"]); }
        job.emit("command", format!("$ docker run {image} (project mounted at {workspace})\n"));
        let (code, _) = job.run(&mut cmd, false)?;
        if code != 0 { return Ok((code, Vec::new())) }
        let (made, _) = find_container(&docker, &cwd).ok_or("The container started but Docker can't find it.")?;
        lifecycle(job, &docker, &cwd, &made, &workspace, user.as_deref(), &value["onCreateCommand"], "onCreateCommand")?;
        lifecycle(job, &docker, &cwd, &made, &workspace, user.as_deref(), &value["postCreateCommand"], "postCreateCommand")?;
        lifecycle(job, &docker, &cwd, &made, &workspace, user.as_deref(), &value["postStartCommand"], "postStartCommand")?;
        job.emit("stdout", format!("The dev container is running. Runs, tests and new terminals use it.\n"));
        let _ = events.emit("container-changed", ());
        Ok((0, Vec::new()))
    })
}

#[tauri::command]
pub async fn container_stop(app: AppHandle, root_path: String, remove: Option<bool>) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = root(&root_path)?;
        let docker = docker(&cwd).ok_or("Docker isn't installed.")?;
        if let Some((id, _)) = find_container(&docker, &cwd) {
            let args: Vec<&str> = if remove.unwrap_or(false) { vec!["rm", "-f", &id] } else { vec!["stop", "-t", "3", &id] };
            let out = command(&docker, &cwd).args(args).output().map_err(err)?;
            if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()) }
        }
        let _ = app.emit("container-changed", ());
        Ok(())
    }).await.map_err(err)?
}

/// A Docker command addressed only by `pin` (`--host …` or `--context …`): `DOCKER_HOST` and
/// `DOCKER_CONTEXT` are removed from its environment, so the flags alone choose the daemon.
fn pinned_command(docker: &Path, cwd: &Path, pin: &[String]) -> std::process::Command {
    let mut cmd = command(docker, cwd);
    cmd.env_remove("DOCKER_HOST")
        .env_remove("DOCKER_CONTEXT")
        .args(pin);
    cmd
}

fn docker_text(mut cmd: std::process::Command) -> Option<String> {
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn context_meta_digest() -> String {
    let base = std::env::var_os("DOCKER_CONFIG")
        .map(PathBuf::from)
        .or_else(|| crate::projects::dirs_home().map(|home| home.join(".docker")));
    let mut parts: Vec<String> = Vec::new();
    if let Some(meta) = base.map(|base| base.join("contexts").join("meta")) {
        let mut stack = vec![meta];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    parts.push(format!(
                        "{}={}",
                        path.to_string_lossy(),
                        crate::run_env::hex(&crate::run_env::sha256(&bytes))
                    ));
                }
            }
        }
    }
    parts.sort();
    crate::run_env::digest(&parts.iter().map(String::as_str).collect::<Vec<_>>())
}

/// The daemon and container a dev-container launch reaches. The daemon the person's environment
/// selects (Docker's own precedence) must be the one the explicit pin reaches, by engine id; Still
/// never relies on its own reading of Docker's precedence rules.
pub fn daemon_identity(
    cwd: &Path,
) -> std::result::Result<crate::run_env::dest::DockerIdentity, crate::run_env::Block> {
    use crate::run_env::Block;
    let fail = || Block::new("container-unknown");
    let config = load(cwd).ok_or_else(fail)?;
    let docker = docker(cwd).ok_or_else(fail)?;
    let mut user = command(&docker, cwd);
    user.args(["info", "--format", "{{.ID}}"]);
    let user_engine = docker_text(user)
        .filter(|id| !id.is_empty())
        .ok_or_else(fail)?;
    let pin: Vec<String> = match std::env::var("DOCKER_HOST") {
        Ok(host) if !host.trim().is_empty() => vec!["--host".into(), host],
        _ => {
            let mut show = command(&docker, cwd);
            show.args(["context", "show"]);
            let name = docker_text(show)
                .filter(|name| !name.is_empty())
                .ok_or_else(fail)?;
            vec!["--context".into(), name]
        }
    };
    let mut pinned = pinned_command(&docker, cwd, &pin);
    pinned.args(["info", "--format", "{{.ID}}"]);
    let pinned_engine = docker_text(pinned)
        .filter(|id| !id.is_empty())
        .ok_or_else(fail)?;
    if pinned_engine != user_engine {
        return Err(fail());
    }
    let mut ps = pinned_command(&docker, cwd, &pin);
    ps.args([
        "ps",
        "-a",
        "--filter",
        &format!("label={}", label(cwd)),
        "--format",
        "{{.ID}} {{.State}}",
    ]);
    let listing = docker_text(ps).ok_or_else(fail)?;
    let (id, state) = listing
        .lines()
        .next()
        .and_then(|line| line.split_once(' '))
        .ok_or_else(fail)?;
    if state.trim() != "running" {
        return Err(fail());
    }
    let mut inspect = pinned_command(&docker, cwd, &pin);
    inspect.args(["inspect", "--format", "{{.Id}}", id]);
    let container = docker_text(inspect)
        .filter(|full| full.len() >= 12)
        .ok_or_else(fail)?;
    Ok(crate::run_env::dest::DockerIdentity {
        binary: docker.to_string_lossy().into_owned(),
        pin,
        user_engine,
        pinned_engine,
        meta_digest: context_meta_digest(),
        container,
        exec_user: config.value["remoteUser"].as_str().map(String::from),
        workspace: workspace_folder(&config, cwd),
    })
}

/// The running container for a project, or why there isn't one.
fn running(cwd: &Path) -> Result<(PathBuf, String, String, Option<String>)> {
    let config = load(cwd).ok_or("This project has no dev container.")?;
    let docker = docker(cwd).ok_or("Docker isn't installed.")?;
    let (id, running) = find_container(&docker, cwd).ok_or("The dev container isn't made yet. Start it first (Dev container → Start).")?;
    if !running { return Err("The dev container is stopped. Start it first (Dev container → Start).".into()) }
    let user = config.value["remoteUser"].as_str().map(String::from);
    Ok((docker, id, workspace_folder(&config, cwd), user))
}

fn quote(value: &str) -> String { format!("'{}'", value.replace('\'', "'\\''")) }

/// Runs a file inside the dev container, with input, output and Stop like a local run.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn container_run(
    app: AppHandle,
    jobs: State<Jobs>,
    id: String,
    root_path: String,
    path: String,
    args: Option<String>,
    env_token: String,
    legacy_proof: Option<String>,
) -> Result<()> {
    let cwd = root(&root_path)?;
    crate::trust::require(&cwd)?;
    let rel = relative(&path)?.to_string_lossy().replace('\\', "/");
    let args = parse_args(args)?;
    let target = crate::run_env::FileRef {
        root: root_path.clone(),
        host_id: None,
        path: path.clone(),
    };
    let permit = crate::run_env::launch::redeem_for(
        &app,
        &env_token,
        legacy_proof.as_deref(),
        &target,
        crate::run_env::launch::Op::Run,
        "container",
    )?;
    // The daemon and container used are exactly the ones the ticket was redeemed for.
    let identity =
        daemon_identity(&cwd).map_err(|block| format!("Not started: RUNENV:{}", block.code))?;
    if identity.digest() != permit.target_digest() {
        return Err("Not started: RUNENV:binding-mismatch".into());
    }
    let extension = path.rsplit_once('.').map(|(_, ext)| ext.to_lowercase()).unwrap_or_default();
    let runner = match extension.as_str() {
        "py" => "python3 -u",
        "js" | "mjs" | "cjs" => "node",
        "ts" | "mts" => "npx --yes tsx",
        "sh" | "bash" => "bash",
        "java" => "java",
        "go" => "go run",
        "rb" => "ruby",
        "rs" => return Err("Rust files run with cargo in the container's terminal for now.".into()),
        _ => return Err("In the dev container Still runs Python, JavaScript, TypeScript, shell, Java, Go and Ruby files.".into()),
    };
    let line = format!("{runner} {}{}", quote(&rel), args.iter().map(|arg| format!(" {}", quote(arg))).collect::<String>());
    jobs.start(app, id, true, move |job| {
        job.use_permit(permit, None);
        job.emit("command", format!("$ (dev container) {line}\n"));
        let mut cmd = pinned_command(Path::new(&identity.binary), &cwd, &identity.pin);
        cmd.arg("exec").arg("-i").args(["-w", &identity.workspace]);
        if let Some(user) = &identity.exec_user {
            cmd.args(["-u", user]);
        }
        // Docker takes the variables from its own environment (`pass_env`); the permit checks the spawn.
        job.with_permit(|text, dotenv| {
            let vars = crate::run_env::launch::project_env(&cwd, dotenv, text);
            let vars: Vec<(&str, &str)> = vars.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect();
            pass_env(&mut cmd, &vars);
        });
        cmd.arg(&identity.container).args(["sh", "-c", &line]);
        let (code, _) = job.run_last(&mut cmd, false)?;
        Ok((code, Vec::new()))
    })
}

/// Runs the tests inside the dev container; results and coverage come back as for a local run.
#[tauri::command]
pub fn container_tests(app: AppHandle, jobs: State<Jobs>, root_path: String, id: String, target: Option<String>, language: String, coverage: Option<bool>) -> Result<()> {
    let cwd = root(&root_path)?;
    crate::trust::require(&cwd)?;
    let (docker, container, workspace, user) = running(&cwd)?;
    let want = coverage.unwrap_or(false);
    let target = target.filter(|value| !value.trim().is_empty());
    if target.as_deref().is_some_and(|value| value.starts_with('-')) { return Err("Unknown test.".into()) }
    let events = app.clone();
    let report_id = id.clone();
    jobs.start(app, id, true, move |job| {
        let exec = |interactive: bool| exec_base(&docker, &cwd, &container, &workspace, user.as_deref(), interactive, &[]);
        let fetch = |path: &str| -> Option<String> {
            let out = exec(false).args(["cat", path]).output().ok()?;
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
        };
        let mut results: Vec<TestResult> = Vec::new();
        let mut found_coverage = None;
        let (code, tool) = if language == "java" {
            let maven = cwd.join("pom.xml").is_file();
            let mut line = if maven { "mvn -q -B".to_owned() } else if cwd.join("gradlew").is_file() { "./gradlew test --console=plain".to_owned() } else { "gradle test --console=plain".to_owned() };
            if maven {
                if want { line += &format!(" {JACOCO}:prepare-agent"); }
                line += " test";
                if want { line += &format!(" {JACOCO}:report -Dmaven.test.failure.ignore=true"); }
                if let Some(value) = &target { line += &format!(" {} -Dsurefire.failIfNoSpecifiedTests=false", quote(&format!("-Dtest={value}"))); }
            } else {
                if want {
                    let script = std::env::temp_dir().join("still-jacoco.gradle");
                    std::fs::write(&script, GRADLE_JACOCO).map_err(err)?;
                    let _ = command(&docker, &cwd).arg("cp").arg(&script).arg(format!("{container}:/tmp/still-jacoco.gradle")).output();
                    line += " --init-script /tmp/still-jacoco.gradle --continue";
                }
                if let Some(value) = &target { line += &format!(" --tests {}", quote(&value.replace('#', "."))); }
            }
            let report_dir = cwd.join(if maven { "target/surefire-reports" } else { "build/test-results/test" });
            let _ = std::fs::remove_dir_all(&report_dir);
            for report in jacoco_reports(&cwd) { let _ = std::fs::remove_file(report); }
            job.emit("command", format!("$ (dev container) {line}\n"));
            let (code, _) = job.run(exec(true).args(["sh", "-c", &line]), false)?;
            // Reports land in the project folder, which is shared with the container.
            for entry in std::fs::read_dir(&report_dir).into_iter().flatten().flatten() {
                if entry.path().extension().is_some_and(|ext| ext == "xml") { if let Ok(xml) = std::fs::read_to_string(entry.path()) { parse_junit(&xml, &mut results); } }
            }
            if want {
                let mut map = std::collections::HashMap::new();
                let sources = java_sources(&cwd);
                for report in jacoco_reports(&cwd) { if let Ok(xml) = std::fs::read_to_string(&report) { parse_jacoco(&xml, &sources, &mut map); } }
                found_coverage = Some(map);
            }
            (code, if maven { "maven" } else { "gradle" })
        } else {
            let has_pytest = exec(false).args(["python3", "-c", "import pytest"]).output().is_ok_and(|out| out.status.success());
            if has_pytest {
                let mut line = "python3 -m pytest -q --tb=short -o junit_family=xunit1 -p no:cacheprovider --junitxml=/tmp/still-pytest.xml".to_owned();
                if want { line += " --cov=. --cov-report=json:/tmp/still-coverage.json --cov-report="; }
                if let Some(value) = &target { line += &format!(" {}", quote(value)); }
                let _ = exec(false).args(["rm", "-f", "/tmp/still-pytest.xml", "/tmp/still-coverage.json"]).output();
                job.emit("command", format!("$ (dev container) {line}\n"));
                let (code, _) = job.run(exec(true).args(["sh", "-c", &line]), false)?;
                if let Some(xml) = fetch("/tmp/still-pytest.xml") { parse_junit(&xml, &mut results); }
                if want { found_coverage = fetch("/tmp/still-coverage.json").map(|json| parse_coverage(&json, Path::new(&workspace))); }
                (code, "pytest")
            } else {
                job.emit("command", "$ (dev container) python3 -m unittest discover -v\n".into());
                let (code, output) = job.run(exec(true).args(["python3", "-m", "unittest", "discover", "-v"]), true)?;
                results.extend(parse_unittest(&output, &cwd));
                (code, "unittest")
            }
        };
        emit_report(&events, report_id, tool.into(), results, found_coverage);
        Ok((code, Vec::new()))
    })
}

/// The program and arguments for a terminal inside the project's container.
pub fn terminal_command(cwd: &Path) -> Result<(PathBuf, Vec<String>)> {
    crate::trust::require(cwd)?;
    let (docker, id, workspace, user) = running(cwd)?;
    let mut args = vec!["exec".to_owned(), "-it".to_owned(), "-w".to_owned(), workspace, "-e".to_owned(), "TERM=xterm-256color".to_owned()];
    if let Some(user) = user { args.push("-u".into()); args.push(user); }
    args.push(id);
    args.extend(["sh".to_owned(), "-c".to_owned(), "if command -v bash >/dev/null 2>&1; then exec bash -l; else exec sh -l; fi".to_owned()]);
    Ok((docker, args))
}

#[cfg(test)]
mod check {
    #[test]
    fn reads_jsonc() {
        let text = "{\n  // a comment\n  \"name\": \"web // not a comment\",\n  /* block */ \"image\": \"python:3.12\",\n  \"forwardPorts\": [8000, 5432,],\n}\n";
        let value: serde_json::Value = serde_json::from_str(&super::strip_jsonc(text)).expect("valid JSON");
        assert_eq!(value["name"], "web // not a comment");
        assert_eq!(value["forwardPorts"][1], 5432);
    }

    #[test]
    fn reads_strings_that_end_in_a_backslash() {
        let text = r#"{ "folder": "C:\\", "quote": "say \"hi\", ]", "list": ["a\\",], }"#;
        let value: serde_json::Value = serde_json::from_str(&super::strip_jsonc(text)).expect("valid JSON");
        assert_eq!((value["folder"].as_str(), value["quote"].as_str(), value["list"][0].as_str()), (Some(r"C:\"), Some(r#"say "hi", ]"#), Some(r"a\")));
    }

    #[test]
    fn ports_stay_on_this_computer() {
        let ports = super::published(&serde_json::json!({
            "forwardPorts": [8000, "5432", "3000:3001", "localhost:9000", "db:5432", 8000, 0, 99999, "0.0.0.0:7000"],
            "appPort": [8000, "8080:80", "53:53/udp", "9100-9101:9100-9101", "0.0.0.0:7000:7000", "127.0.0.1:7001:7001", "[::1]:7002:7002", "nonsense"],
        }));
        assert_eq!(ports.publish, ["127.0.0.1:8000:8000", "127.0.0.1:5432:5432", "127.0.0.1:3000:3001", "127.0.0.1:9000:9000", "127.0.0.1:8080:80", "127.0.0.1:53:53/udp", "127.0.0.1:9100-9101:9100-9101", "0.0.0.0:7000:7000", "127.0.0.1:7001:7001", "[::1]:7002:7002"]);
        assert_eq!(ports.skipped, ["db:5432", "0", "99999", "0.0.0.0:7000", "nonsense"]);
        assert_eq!(ports.open, ["0.0.0.0:7000:7000"]);
        assert_eq!(super::published(&serde_json::json!({ "appPort": 3000 })).publish, ["127.0.0.1:3000:3000"]);
        assert!(super::published(&serde_json::json!({})).publish.is_empty());
    }

    #[test]
    fn notices_ports_made_open_before() {
        assert!(super::any_interface(r#"{"8000/tcp":[{"HostIp":"","HostPort":"8000"}]}"#));
        assert!(!super::any_interface(r#"{"8000/tcp":[{"HostIp":"127.0.0.1","HostPort":"8000"}]}"#));
        assert!(!super::any_interface("{}") && !super::any_interface("null") && !super::any_interface(""));
    }

    #[test]
    fn mounts_a_path_with_a_comma() {
        assert_eq!(super::mount("/home/me/app", "/workspaces/app"), "type=bind,source=/home/me/app,target=/workspaces/app");
        assert_eq!(super::mount("/a,b", "/w/a,b"), r#"type=bind,"source=/a,b","target=/w/a,b""#);
        assert_eq!(super::mount(r#"/a"b"#, "/w"), r#"type=bind,"source=/a""b",target=/w"#);
    }

    #[test]
    fn variables_stay_off_dockers_command_line() {
        let mut cmd = std::process::Command::new("docker");
        super::pass_env(&mut cmd, &[("TOKEN", "old"), ("PATH", "/x"), ("DOCKER_HOST", "tcp://x"), ("TOKEN", "s3cret"), ("Name", "a"), ("NAME", "b")]);
        let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
        assert_eq!(args, ["-e", "PATH=/x", "-e", "DOCKER_HOST=tcp://x", "-e", "TOKEN", "-e", "Name=a", "-e", "NAME=b"]);
        let env: Vec<_> = cmd.get_envs().map(|(key, value)| (key.to_str().unwrap(), value.unwrap().to_str().unwrap())).collect();
        assert_eq!(env, [("TOKEN", "s3cret")]);
    }
}
