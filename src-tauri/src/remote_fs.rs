//! Files in remote (SSH) projects, checked on the server where they really are.
//!
//! - Every operation runs one of the fixed scripts below with `/bin/sh -c`. Remote values (the root,
//!   paths, sizes, checksums, search terms) are only ever passed as single-quoted positional
//!   arguments, never written into script source. Values with NUL, newlines or control characters
//!   are refused before anything is sent.
//! - Paths are resolved on the server (`realpath -e`, `readlink -f`, or a portable fallback using plain
//!   `readlink` and `cd -P`), and Rust decides containment by comparing path components, so
//!   `/srv/app2` is never inside `/srv/app`. Anything unresolved, ambiguous or changed is refused.
//! - Reads on Linux open the file first and check `/proc/$$/fd/3` (open-then-check). Elsewhere the
//!   script checks and then reads, which leaves a small race on the server.
//! - Writes are always made in place (route B), keeping the file's owner, group, permission bits,
//!   hard links and other metadata on the inode. Before writing, a backup is created with mode 0600
//!   from the start (umask 077, noclobber) and checked. After writing, setuid/setgid (owners) and
//!   capabilities (root) are restored and checked. Any failure is reported and keeps the backup.
//!   A crash, power loss, full disk or kill -9 during the copy can still leave a partial file:
//!   the backup makes the original recoverable, nothing makes truncation impossible.
//! - Upload integrity is checked with the byte count and POSIX `cksum` (a CRC): this catches a
//!   transfer that was cut short or garbled; it is not a cryptographic check.
use crate::{
    config::SshHost,
    encoding,
    sensitive::{is_sensitive, PathCheck},
    workspace::{Result, Stamp, DISK_CHANGED, DISK_DELETED, READ_ONLY},
};
use std::collections::HashMap;
use tauri::AppHandle;

/// Runs a command line on the server (or, in tests, on this machine) and returns its output.
pub trait Runner {
    fn run(&self, line: &str, input: Option<Vec<u8>>, timeout: u64) -> Result<Vec<u8>>;
    /// The shell that runs the fixed scripts.
    fn shell(&self) -> &str {
        "/bin/sh"
    }
}

/// The real thing: a saved SSH server, through Still's shared connection.
pub struct Ssh<'a> {
    pub app: &'a AppHandle,
    pub host: &'a SshHost,
}

impl Runner for Ssh<'_> {
    fn run(&self, line: &str, input: Option<Vec<u8>>, timeout: u64) -> Result<Vec<u8>> {
        crate::ssh::exec(self.app, self.host, line, input, timeout)
    }
}

pub const TEXT_LIMIT: u64 = 4 * 1024 * 1024;
pub const BINARY_LIMIT: u64 = 64 * 1024 * 1024;

// ---- The fixed scripts ------------------------------------------------------------------------

const PRELUDE: &str = r#"
nl='
'
out() { printf 'STILLFS1 %s %s\n' "$1" "$2"; }
finish() { printf 'STILLFS1 status %s\n' "$1"; exit 0; }
has() { command -v "$1" >/dev/null 2>&1; }
meta() { stat -c '%d:%i %a %u %g %h %s' "$1" 2>/dev/null || stat -f '%d:%i %Mp%Lp %u %g %l %z' "$1" 2>/dev/null; }
ck() { c=$(cksum < "$1" 2>/dev/null) || return 1; set -- $c; [ -n "$2" ] || return 1; printf '%s %s' "$1" "$2"; }
sha() { if has sha256sum; then s=$(sha256sum < "$1") || return 1; elif has shasum; then s=$(shasum -a 256 < "$1") || return 1; else return 1; fi; printf '%s' "${s%% *}"; }
fallback() {
  f=$1; n=0
  while [ -L "$f" ]; do
    n=$((n + 1)); [ "$n" -le 40 ] || return 1
    has readlink || return 1
    l=$(readlink "$f" 2>/dev/null) || return 1
    case $l in ''|*"$nl"*) return 1 ;; /*) f=$l ;; *) f=${f%/*}/$l ;; esac
  done
  if [ -d "$f" ]; then (cd -P "$f" 2>/dev/null && pwd -P); return; fi
  d=${f%/*}; b=${f##*/}
  [ -n "$d" ] || d=/
  case $b in ''|.|..) return 1 ;; esac
  d=$(cd -P "$d" 2>/dev/null && pwd -P) || return 1
  if [ "$d" = / ]; then printf '/%s' "$b"; else printf '%s/%s' "$d" "$b"; fi
}
resolve() {
  RES=''; RESOLVER=''
  case $1 in *"$nl"*) return 1 ;; esac
  if has realpath && RES=$(realpath -e "$1" 2>/dev/null) && [ -n "$RES" ]; then RESOLVER=realpath
  elif has readlink && RES=$(readlink -f "$1" 2>/dev/null) && [ -n "$RES" ]; then RESOLVER=readlink-f
  elif RES=$(fallback "$1"); then RESOLVER=fallback
  else return 1; fi
  case $RES in /*) ;; *) return 1 ;; esac
  case $RES in *"$nl"*) return 1 ;; esac
  case "$RES/" in *//*|*/./*|*/../*) [ "$RES" = / ] || return 1 ;; esac
  [ -e "$RES" ] || return 1
}
inside() { [ "$root" = / ] && return 0; case "$1/" in "$root"/*) return 0 ;; esac; return 1; }
root=$(cd -P "$1" 2>/dev/null && pwd -P) || finish ROOT
case $root in /*) ;; *) finish ROOT ;; esac
out root "$root"
"#;

/// Args: root, path, mode (text|base64), expected resolved path or -, expected identity or -, limit.
const READ: &str = r#"
resolve "$1/$2" || finish UNRESOLVED
t=$RES
inside "$t" || finish OUTSIDE
[ -f "$t" ] || finish NOTFILE
m=$(meta "$t") || finish NOSTAT
ident=${m%% *}; size=${m##* }
out resolved "$t"; out resolver "$RESOLVER"; out ident "$ident"; out size "$size"
[ "$4" = - ] || [ "$4" = "$t" ] || finish CHANGED
[ "$5" = - ] || [ "$5" = "$ident" ] || finish CHANGED
[ "$size" -le "$6" ] 2>/dev/null || finish TOOBIG
[ -r "$t" ] || finish UNREADABLE
#HOOK:BEFORE_OPEN
exec 3<"$t"
if [ -d "/proc/$$/fd" ] && has readlink; then
  o=$(readlink "/proc/$$/fd/3" 2>/dev/null) || finish CHANGED
  [ "$o" = "$t" ] || finish CHANGED
  fi=$(stat -L -c '%d:%i' "/proc/$$/fd/3" 2>/dev/null) || finish CHANGED
  [ "$fi" = "$ident" ] || finish CHANGED
  out opened proc
else
  m2=$(meta "$t") || finish CHANGED
  [ "${m2%% *}" = "$ident" ] || finish CHANGED
  out opened path
fi
#HOOK:OPENED
out status OK
printf 'STILLFS1 data\n'
if [ "$3" = base64 ]; then base64 <&3 | tr -d '\n\r'; else cat <&3; fi
exit 0
"#;

/// Args: root, then relative paths. One answer per path: r<i> (kind identity path), n<i> (a new
/// file: its resolved parent), x<i> (leads outside), u<i> (unresolved).
const RESOLVE_MANY: &str = r#"
base=$1; shift
i=0
for rel do
  i=$((i + 1)); p="$base/$rel"
  if [ -e "$p" ] || [ -L "$p" ]; then
    if ! resolve "$p"; then out "u$i" -
    elif ! inside "$RES"; then out "x$i" -
    elif m=$(meta "$RES"); then
      if [ -d "$RES" ]; then k=d; elif [ -f "$RES" ]; then k=f; else k=o; fi
      out "r$i" "$k ${m%% *} $RES"
    else out "u$i" -; fi
  else
    case $rel in */*) pp="$base/${rel%/*}" ;; *) pp=$base ;; esac
    if ! resolve "$pp" || [ ! -d "$RES" ]; then out "u$i" -
    elif ! inside "$RES"; then out "x$i" -
    else out "n$i" "$RES"; fi
  fi
done
finish OK
"#;

/// Args: root, then relative paths. One answer per path: f<i> (seconds since 1970 it was last changed, and
/// its size), m<i> (certainly missing: the nearest folder that exists is inside the project), u<i> (can't tell).
const STAMPS: &str = r#"
base=$1; shift
i=0
for rel do
  i=$((i + 1)); p="$base/$rel"
  if [ -e "$p" ] || [ -L "$p" ]; then
    if resolve "$p" && inside "$RES" && [ -f "$RES" ] && s=$(stat -c '%Y %s' "$RES" 2>/dev/null || stat -f '%m %z' "$RES" 2>/dev/null); then out "f$i" "$s"
    else out "u$i" -; fi
  else
    near=$rel
    while :; do
      case $near in */*) near=${near%/*}; pp="$base/$near" ;; *) near=''; pp=$base ;; esac
      if [ -z "$near" ] || [ -e "$pp" ] || [ -L "$pp" ]; then break; fi
    done
    if resolve "$pp" && inside "$RES" && [ -x "$RES" ]; then out "m$i" -; else out "u$i" -; fi
  fi
done
finish OK
"#;

/// Args: root, path. Lists a folder inside the project.
const LIST: &str = r#"
if [ -z "$2" ]; then t=$root; else resolve "$1/$2" || finish UNRESOLVED; t=$RES; fi
inside "$t" || finish OUTSIDE
[ -d "$t" ] || finish NOTDIR
cd "$t" 2>/dev/null || finish UNREADABLE
out status OK
printf 'STILLFS1 data\n'
LC_ALL=C ls -1Ap
exit 0
"#;

/// Args: root, op (mkdir|touch|rename|delete), path, target or -.
const FS: &str = r#"
base=$1
place() {
  case $1 in */*) rp=${1%/*} ;; *) rp='' ;; esac
  nm=${1##*/}
  if [ -z "$rp" ]; then pd=$root
  else
    { [ -e "$base/$rp" ] || [ -L "$base/$rp" ]; } || return 3
    resolve "$base/$rp" || return 1
    pd=$RES
  fi
  [ -d "$pd" ] || return 3
  inside "$pd" || return 2
  if [ "$pd" = / ]; then PLACE="/$nm"; else PLACE="$pd/$nm"; fi
}
check() { case $1 in 1) finish UNRESOLVED ;; 2) finish OUTSIDE ;; 3) finish NOPARENT ;; esac; }
place "$3"; check $?
from=$PLACE
there() { [ -e "$1" ] || [ -L "$1" ]; }
case $2 in
  mkdir) there "$from" && finish EXISTS; mkdir "$from" 2>/dev/null || finish FAILED ;;
  touch) there "$from" && finish EXISTS; ( set -C; : > "$from" ) 2>/dev/null || finish FAILED ;;
  rename) there "$from" || finish MISSING; place "$4"; check $?; to=$PLACE; there "$to" && finish EXISTS; mv "$from" "$to" 2>/dev/null || finish FAILED ;;
  copy)
    there "$from" || finish MISSING; place "$4"; check $?; to=$PLACE; there "$to" && finish EXISTS
    [ -d "$from" ] && [ ! -L "$from" ] && case $to in "$from"/*) finish INTOSELF ;; esac
    # The new name is claimed first, in one step that fails if it is taken, so nothing that appeared
    # meanwhile is written over, and only what was made here is removed when the copy fails.
    if [ -L "$from" ]; then
      # Made anew: some BSD cp follow a link given on its own. (The x keeps line breaks at its end.)
      l=$(readlink "$from" 2>/dev/null && echo x) || finish FAILED
      l=${l%??}
      ln -s -- "$l" "$to" 2>/dev/null || { there "$to" && finish EXISTS; finish FAILED; }
      [ -L "$to" ] || finish EXISTS
    elif [ -d "$from" ]; then
      mkdir "$to" 2>/dev/null || { there "$to" && finish EXISTS; finish FAILED; }
      cp -RPp "$from/." "$to/" 2>/dev/null || { chmod -R u+rwx "$to" 2>/dev/null; rm -rf "$to" 2>/dev/null; finish FAILED; }
    elif [ -f "$from" ]; then
      ( set -C; : > "$to" ) 2>/dev/null || { there "$to" && finish EXISTS; finish FAILED; }
      cp -p "$from" "$to" 2>/dev/null || { rm -f "$to" 2>/dev/null; finish FAILED; }
    else finish FAILED; fi ;;
  delete) there "$from" || finish MISSING; rm -rf "$from" 2>/dev/null || finish FAILED ;;
  *) finish BADOP ;;
esac
finish OK
"#;

/// Args: root, query, -F|-E, -i or -, -w or -, folder to stay in or -, then excludes as f:PATTERN (files) or d:PATTERN (folders).
/// A grep without --exclude (BusyBox) searches without any excludes; results are filtered in Rust.
const GREP: &str = r#"
q=$2; m=$3; ci=$4; ww=$5; in=$6; base=$1; shift 6
excl=0; grep --exclude=still-probe --exclude-dir=still-probe -e x /dev/null >/dev/null 2>&1; [ $? -le 1 ] && excl=1
[ $excl = 1 ] && set -- "$@" d:.git d:node_modules d:.venv d:__pycache__
n=$#
for x do
  if [ $excl = 1 ]; then
    case $x in f:*) set -- "$@" "--exclude=${x#f:}" ;; d:*) set -- "$@" "--exclude-dir=${x#d:}" ;; esac
  fi
done
shift $n
[ "$ci" = - ] || set -- "$@" -i
[ "$ww" = - ] || set -- "$@" -w
at=.
if [ "$in" != - ]; then
  resolve "$base/$in" || finish UNRESOLVED
  inside "$RES" || finish OUTSIDE
  [ -d "$RES" ] || finish NOTDIR
  at="./$in"
fi
cd "$root" 2>/dev/null || finish ROOT
out status OK
printf 'STILLFS1 data\n'
grep -rnI "$m" "$@" -e "$q" "$at" 2>/dev/null | head -n 2001
exit 0
"#;

/// Args: root, path, size, cksum, backup id, expected sha256 or -, expected resolved path or -,
/// expected identity or -. The new contents come on standard input.
const WRITE: &str = r#"
p="$1/$2"; name=${2##*/}
if [ -e "$p" ] || [ -L "$p" ]; then
  resolve "$p" || finish UNRESOLVED
  t=$RES
  inside "$t" || finish OUTSIDE
  [ -f "$t" ] || finish NOTFILE
  new=0
else
  case $2 in */*) pp="$1/${2%/*}" ;; *) pp=$1 ;; esac
  resolve "$pp" || finish UNRESOLVED
  [ -d "$RES" ] || finish NOTDIR
  inside "$RES" || finish OUTSIDE
  if [ "$RES" = / ]; then t="/$name"; else t="$RES/$name"; fi
  new=1
fi
out resolved "$t"
[ "$7" = - ] || [ "$7" = "$t" ] || finish CHANGED
has cksum && c0=$(printf x | cksum 2>/dev/null) && [ -n "$c0" ] || finish NOCKSUM
dir=${t%/*}; [ -n "$dir" ] || dir=/
up=$(cd "$dir" 2>/dev/null && mktemp .still-upload-XXXXXXXXXX 2>/dev/null) || finish NOTEMP
case $up in .still-upload-*) ;; *) finish NOTEMP ;; esac
up="$dir/$up"
cat > "$up" || { rm -f "$up"; finish NOSPACE; }
[ "$(ck "$up")" = "$4 $3" ] || { rm -f "$up"; finish TRANSFER; }
if [ "$new" = 1 ]; then
  ( set -C; : > "$t" ) 2>/dev/null || { rm -f "$up"; finish EXISTS; }
  nm=$(meta "$t") || { rm -f "$up"; finish NOSTAT; }
  if cat < "$up" >> "$t" 2>/dev/null && [ "$(ck "$t")" = "$4 $3" ]; then rm -f "$up"; finish OK; fi
  rm -f "$up"
  x=$(meta "$t") && [ ! -L "$t" ] && [ "${x%% *}" = "${nm%% *}" ] && rm -f "$t"
  finish WRITE
fi
m=$(meta "$t") || { rm -f "$up"; finish NOSTAT; }
ident=${m%% *}; r=${m#* }; mode=${r%% *}; r=${r#* }; uid=${r%% *}; r=${r#* }; gid=${r%% *}
[ "$8" = - ] || [ "$8" = "$ident" ] || { rm -f "$up"; finish CHANGED; }
if [ "$6" != - ]; then
  s=$(sha "$t") || { rm -f "$up"; finish NOHASH; }
  [ "$s" = "$6" ] || { rm -f "$up"; finish CHANGED; }
fi
out mode "$mode"
if [ ! -w "$t" ] || [ $(( 0$mode & 0222 )) -eq 0 ]; then rm -f "$up"; finish READONLY; fi
amroot=0; [ "$(id -u 2>/dev/null)" = 0 ] && amroot=1
if [ $(( 0$mode & 06000 )) -ne 0 ] && [ $amroot = 0 ] && [ ! -O "$t" ]; then rm -f "$up"; finish REFUSED_SETID; fi
caps=none; capv=''
if [ "$(uname -s 2>/dev/null)" = Linux ]; then
  if has getfattr; then
    if co=$(getfattr -h -d -m '^security\.capability$' --absolute-names "$t" 2>/dev/null); then [ -n "$co" ] && caps=present; else caps=unknown; fi
  elif has getcap; then
    if co=$(getcap "$t" 2>/dev/null); then [ -n "$co" ] && caps=present; else caps=unknown; fi
  else caps=unknown; fi
fi
out caps "$caps"
if [ "$caps" = present ]; then
  if [ $amroot = 1 ] && has getcap && has setcap && cl=$(getcap "$t" 2>/dev/null) && [ -n "$cl" ]; then
    capv=${cl#"$t"}; capv=${capv# = }; capv=${capv# }
    [ -n "$capv" ] || { rm -f "$up"; finish REFUSED_CAPS; }
  else rm -f "$up"; finish REFUSED_CAPS; fi
elif [ "$caps" = unknown ] && [ $(( 0$mode & 0111 )) -ne 0 ]; then rm -f "$up"; finish REFUSED_CAPS_UNKNOWN; fi
orig=$(ck "$t") || { rm -f "$up"; finish NOREAD; }
bn=$(printf '%.150s' "${t##*/}")
b="$dir/.still-backup-$5-$bn"
out backup "$b"
bident=''
dropb() { [ -L "$b" ] && return 0; x=$(meta "$b") || return 0; [ -n "$bident" ] && [ "${x%% *}" = "$bident" ] && [ -O "$b" ] && rm -f "$b"; return 0; }
( umask 077; set -C; : > "$b" ) 2>/dev/null || { rm -f "$up"; finish BACKUP_CREATE; }
#HOOK:BACKUP_CREATED
bm=$(meta "$b") || { rm -f "$up"; finish BACKUP_INSECURE; }
bident=${bm%% *}; r=${bm#* }; bmode=${r%% *}; r=${r#* }; r=${r#* }; r=${r#* }; blinks=${r%% *}
if [ -L "$b" ] || [ ! -f "$b" ] || [ ! -O "$b" ] || [ $(( 0$bmode )) -ne $(( 0600 )) ] || [ "$blinks" != 1 ]; then
  rm -f "$up"; dropb; finish BACKUP_INSECURE
fi
cat < "$t" >> "$b" 2>/dev/null || { rm -f "$up"; dropb; finish BACKUP_COPY; }
#HOOK:BACKUP_FILLED
x=$(meta "$b") && [ ! -L "$b" ] && [ "${x%% *}" = "$bident" ] && [ "$(ck "$b")" = "$orig" ] || { rm -f "$up"; dropb; finish BACKUP_COPY; }
trap '' HUP INT TERM PIPE
#HOOK:COPY
cat < "$up" > "$t" 2>/dev/null; wrc=$?
#HOOK:COPIED
rm -f "$up"
fixmeta() {
  WHAT=''
  cm=$(meta "$t") || { WHAT='mode owner group'; return 1; }
  r=${cm#* }; cmode=${r%% *}; r=${r#* }; cuid=${r%% *}; r=${r#* }; cgid=${r%% *}
  if [ $(( 0$cmode )) -ne $(( 0$mode )) ]; then
    chmod "$mode" "$t" 2>/dev/null
    cmode=x; cm=$(meta "$t") && r=${cm#* } && cmode=${r%% *}
    [ "$cmode" != x ] && [ $(( 0$cmode )) -eq $(( 0$mode )) ] || WHAT="$WHAT setuid/setgid/mode"
  fi
  [ "$cuid" = "$uid" ] || WHAT="$WHAT owner"
  [ "$cgid" = "$gid" ] || WHAT="$WHAT group"
  if [ -n "$capv" ]; then
    setcap "$capv" "$t" 2>/dev/null
    nc=$(getcap "$t" 2>/dev/null); nv=${nc#"$t"}; nv=${nv# = }; nv=${nv# }
    [ "$nv" = "$capv" ] || WHAT="$WHAT capabilities"
  fi
  [ -z "$WHAT" ]
}
if [ "$wrc" = 0 ] && [ "$(ck "$t")" = "$4 $3" ]; then
  if fixmeta; then dropb; finish OK; fi
  out failed "$WHAT"; finish METADATA_FAILED
fi
x=$(meta "$b") && [ ! -L "$b" ] && [ "${x%% *}" = "$bident" ] && [ "$(ck "$b")" = "$orig" ] || finish BACKUP_INVALID
#HOOK:RESTORE
cat < "$b" > "$t" 2>/dev/null || { out failed contents; finish RESTORE_FAILED; }
[ "$(ck "$t")" = "$orig" ] || { out failed contents; finish RESTORE_FAILED; }
fixmeta || { out failed "$WHAT"; finish RESTORE_FAILED; }
dropb; finish RESTORED
"#;

/// The full script text. Test builds can pause or change things at the marked steps; release
/// builds drop the markers, so the script is fixed text with no hooks.
fn script(body: &str) -> String {
    let text = format!("{PRELUDE}{body}");
    text.lines()
        .map(|line| match line.strip_prefix("#HOOK:") {
            Some(_stage) if cfg!(test) => format!("STAGE={_stage}; [ -z \"${{STILLFS_TEST_HOOK:-}}\" ] || . \"$STILLFS_TEST_HOOK\""),
            Some(_) => String::new(),
            None => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// The command line for the server: the fixed script, then each value as a quoted argument.
pub(crate) fn command_line(shell: &str, body: &str, args: &[&str]) -> Result<String> {
    for arg in args {
        if arg.chars().any(|c| c == '\0' || c.is_control()) {
            return Err("This path or value contains characters Still won't send to a server.".into());
        }
    }
    let mut line = format!("{shell} -c {} still-fs", quote(&script(body)));
    for arg in args {
        line.push(' ');
        line.push_str(&quote(arg));
    }
    Ok(line)
}

// ---- Answers ----------------------------------------------------------------------------------

struct Answer {
    fields: HashMap<String, String>,
    data: Option<Vec<u8>>,
}

impl Answer {
    fn get(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(String::as_str)
    }
    fn status(&self) -> &str {
        self.get("status").unwrap_or("")
    }
}

/// Reads the framed answer. Lines that aren't the script's (a login banner) are ignored; a field
/// given twice, or no status at all, makes the whole answer unusable.
fn parse(out: &[u8]) -> Result<Answer> {
    const MARK: &[u8] = b"STILLFS1 ";
    let mut fields = HashMap::new();
    let mut rest = out;
    let mut data = None;
    while !rest.is_empty() {
        let end = rest.iter().position(|&byte| byte == b'\n').unwrap_or(rest.len());
        let line = &rest[..end];
        let next = if end < rest.len() { &rest[end + 1..] } else { &rest[rest.len()..] };
        if line == b"STILLFS1 data" {
            data = Some(next.to_vec());
            break;
        }
        if let Some(body) = line.strip_prefix(MARK) {
            let body = std::str::from_utf8(body).map_err(|_| unclear())?;
            let (key, value) = body.split_once(' ').unwrap_or((body, ""));
            if fields.insert(key.to_owned(), value.to_owned()).is_some() {
                return Err(unclear());
            }
        }
        rest = next;
    }
    if !fields.contains_key("status") {
        return Err(unclear());
    }
    Ok(Answer { fields, data })
}

fn unclear() -> String {
    "The server gave no clear answer, so Still refused the operation.".into()
}

/// Splits an absolute POSIX path into components, refusing anything ambiguous.
fn components(path: &str) -> Option<Vec<&str>> {
    let rest = path.strip_prefix('/')?;
    if rest.is_empty() {
        return Some(Vec::new());
    }
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.iter().any(|part| part.is_empty() || *part == "." || *part == "..") {
        return None;
    }
    Some(parts)
}

/// Where `path` is inside `root`, compared component by component; None if it isn't (or either
/// path is ambiguous).
pub fn inside(root: &str, path: &str) -> Option<String> {
    let (root, path) = (components(root)?, components(path)?);
    if path.len() < root.len() || path[..root.len()] != root[..] {
        return None;
    }
    Some(path[root.len()..].join("/"))
}

fn check_rel(rel: &str, allow_empty: bool) -> Result<()> {
    if rel.is_empty() {
        return if allow_empty { Ok(()) } else { Err("Expected a path inside the remote folder.".into()) };
    }
    if rel.starts_with('/') || rel.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
        return Err("Expected a path inside the remote folder.".into());
    }
    Ok(())
}

fn check_root(root: &str) -> Result<()> {
    if !root.starts_with('/') {
        return Err("Remote folders need a POSIX shell (Linux, macOS, or BSD) on the server.".into());
    }
    Ok(())
}

fn message(status: &str) -> String {
    match status {
        "ROOT" => "The remote project folder couldn't be opened.".into(),
        "UNRESOLVED" => "Still couldn't work out where this path really leads on the server, so it was refused.".into(),
        "OUTSIDE" => "The path points outside the workspace.".into(),
        "NOTFILE" => "This isn't a regular file.".into(),
        "NOTDIR" => "This isn't a folder.".into(),
        "NOSTAT" => "The server can't report file details (stat), so Still refused the operation.".into(),
        "CHANGED" => "The file changed since you saw it, so nothing was saved.".into(),
        "UNREADABLE" | "NOREAD" => "The file couldn't be read.".into(),
        "NOTEMP" | "NOSPACE" => "The server couldn't store the upload (is the disk full?). Nothing was changed.".into(),
        "TRANSFER" => "The upload didn't arrive complete, so nothing was changed.".into(),
        "NOCKSUM" => "The server has no working cksum tool, so Still can't check what it uploads. Nothing was changed.".into(),
        "EXISTS" => "Something with this name already exists.".into(),
        "WRITE" => "The new file couldn't be written.".into(),
        "NOHASH" => "The server has no SHA-256 tool, so this approved change was refused.".into(),
        "REFUSED_SETID" => "This file has setuid or setgid set and you don't own it, so saving would clear them for good. Nothing was changed.".into(),
        "REFUSED_CAPS" => "This file has file capabilities that saving would remove and Still can't restore, so nothing was changed.".into(),
        "REFUSED_CAPS_UNKNOWN" => "Still can't check this executable for file capabilities on this server, so nothing was changed.".into(),
        "BACKUP_CREATE" => "Still couldn't make a protected backup first (is the disk full, or is the name taken?), so this save didn't write anything.".into(),
        "BACKUP_INSECURE" => "The backup couldn't be protected, so nothing was changed.".into(),
        "BACKUP_COPY" => "The backup copy didn't match the original, so nothing was changed.".into(),
        "RESTORED" => "Not saved: the new contents didn't arrive intact, so the original was put back.".into(),
        "INTOSELF" => "A folder can’t be copied into itself.".into(),
        "READONLY" => READ_ONLY.into(),
        "NOPARENT" => "The parent folder doesn't exist.".into(),
        "MISSING" => "That file or folder doesn't exist.".into(),
        _ => "The remote operation failed.".into(),
    }
}

// ---- Operations -------------------------------------------------------------------------------

/// A file or folder as the server really has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// The resolved absolute path.
    pub path: String,
    /// The same, relative to the resolved project root.
    pub rel: String,
    /// Device and inode, as `dev:ino`.
    pub ident: String,
}

/// What a path is, for the checks.
#[derive(Debug, PartialEq)]
pub enum Place {
    File(Resolved),
    Folder(Resolved),
    /// Doesn't exist yet: where it would be created (resolved parent plus the name), relative to the root.
    New(String),
    Unresolved,
    Outside,
}

/// Resolves several paths in one round trip.
pub fn resolve_many(runner: &dyn Runner, root: &str, rels: &[&str]) -> Result<Vec<Place>> {
    check_root(root)?;
    for rel in rels {
        check_rel(rel, false)?;
    }
    let mut args = vec![root];
    args.extend_from_slice(rels);
    let answer = parse(&runner.run(&command_line(runner.shell(), RESOLVE_MANY, &args)?, None, 60)?)?;
    if answer.status() != "OK" {
        return Err(message(answer.status()));
    }
    let real_root = answer.get("root").ok_or_else(unclear)?.to_owned();
    let mut places = Vec::new();
    for (index, rel) in rels.iter().enumerate() {
        let i = index + 1;
        let found = [("r", answer.get(&format!("r{i}"))), ("n", answer.get(&format!("n{i}"))), ("x", answer.get(&format!("x{i}"))), ("u", answer.get(&format!("u{i}")))];
        let given: Vec<_> = found.iter().filter_map(|(kind, value)| value.map(|value| (*kind, value))).collect();
        let [(kind, value)] = given[..] else { return Err(unclear()) };
        places.push(match kind {
            "r" => {
                let mut parts = value.splitn(3, ' ');
                let (Some(k), Some(ident), Some(path)) = (parts.next(), parts.next(), parts.next()) else { return Err(unclear()) };
                // Rust decides containment, whatever the script said.
                match inside(&real_root, path) {
                    None => Place::Outside,
                    Some(rel) => {
                        let resolved = Resolved { path: path.to_owned(), rel, ident: ident.to_owned() };
                        match k { "f" => Place::File(resolved), "d" => Place::Folder(resolved), _ => Place::Unresolved }
                    }
                }
            }
            "n" => match inside(&real_root, value) {
                None => Place::Outside,
                Some(parent) => {
                    let name = rel.rsplit('/').next().unwrap_or(rel);
                    Place::New(if parent.is_empty() { name.to_owned() } else { format!("{parent}/{name}") })
                }
            },
            "x" => Place::Outside,
            _ => Place::Unresolved,
        });
    }
    Ok(places)
}

/// Resolves a remote path on the server and judges it by the name asked for and by where it really
/// leads. A path that can't be resolved counts as sensitive; one that leads outside is refused.
pub fn judge(runner: &dyn Runner, root: &str, rel: &str) -> Result<(PathCheck, Place)> {
    let place = resolve_many(runner, root, &[rel])?.pop().ok_or_else(unclear)?;
    let target = match &place {
        Place::File(found) | Place::Folder(found) => Some(found.rel.clone()),
        Place::New(rel) => Some(rel.clone()),
        Place::Outside => return Err(message("OUTSIDE")),
        Place::Unresolved => None,
    };
    let check = match target {
        None => PathCheck { sensitive: true, matched: "unresolved" },
        Some(target) => match (is_sensitive(rel), is_sensitive(&target)) {
            (true, _) => PathCheck { sensitive: true, matched: "name" },
            (false, true) => PathCheck { sensitive: true, matched: "target" },
            _ => PathCheck { sensitive: false, matched: "none" },
        },
    };
    Ok((check, place))
}

#[cfg(all(test, unix))]
pub fn check(runner: &dyn Runner, root: &str, rel: &str) -> Result<PathCheck> {
    Ok(judge(runner, root, rel)?.0)
}

/// Reads a file inside the project. With `expect`, only the file that was checked earlier
/// (same resolved path and identity) is read.
pub fn read(runner: &dyn Runner, root: &str, rel: &str, base64: bool, expect: Option<&Resolved>) -> Result<(Vec<u8>, Resolved)> {
    read_up_to(runner, root, rel, base64, expect, if base64 { BINARY_LIMIT } else { TEXT_LIMIT })
}

fn read_up_to(runner: &dyn Runner, root: &str, rel: &str, base64: bool, expect: Option<&Resolved>, limit: u64) -> Result<(Vec<u8>, Resolved)> {
    check_root(root)?;
    check_rel(rel, false)?;
    let (path, ident) = expect.map(|e| (e.path.as_str(), e.ident.as_str())).unwrap_or(("-", "-"));
    let limit_text = limit.to_string();
    let args = [root, rel, if base64 { "base64" } else { "text" }, path, ident, limit_text.as_str()];
    let answer = parse(&runner.run(&command_line(runner.shell(), READ, &args)?, None, 120)?)?;
    match answer.status() {
        "OK" => {}
        "TOOBIG" => return Err(if base64 { "Still shows files up to 64 MB." } else { "The editor opens text files up to 4 MB." }.into()),
        "CHANGED" => return Err("The file changed while it was being read. Try again.".into()),
        other => return Err(message(other)),
    }
    let real_root = answer.get("root").ok_or_else(unclear)?;
    let resolved_path = answer.get("resolved").ok_or_else(unclear)?;
    let rel = inside(real_root, resolved_path).ok_or_else(|| message("OUTSIDE"))?;
    let resolved = Resolved { path: resolved_path.to_owned(), rel, ident: answer.get("ident").ok_or_else(unclear)?.to_owned() };
    let size: usize = answer.get("size").and_then(|size| size.parse().ok()).ok_or_else(unclear)?;
    let data = answer.data.ok_or_else(unclear)?;
    let bytes = if base64 {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(data.trim_ascii()).map_err(|_| unclear())?
    } else {
        data
    };
    // What arrived must be the whole file as it was when checked.
    if bytes.len() != size {
        return Err("The file changed while it was being read. Try again.".into());
    }
    Ok((bytes, resolved))
}

/// Lists a folder inside the project (the output of `ls -1Ap`).
pub fn list(runner: &dyn Runner, root: &str, rel: &str) -> Result<Vec<u8>> {
    check_root(root)?;
    check_rel(rel, true)?;
    let answer = parse(&runner.run(&command_line(runner.shell(), LIST, &[root, rel])?, None, 25)?)?;
    if answer.status() != "OK" {
        return Err(message(answer.status()));
    }
    answer.data.ok_or_else(unclear)
}

/// Creates, renames, copies or deletes inside the project, with every parent resolved on the server.
pub fn file_op(runner: &dyn Runner, root: &str, op: &str, rel: &str, target: Option<&str>) -> Result<()> {
    check_root(root)?;
    check_rel(rel, false)?;
    if let Some(target) = target {
        check_rel(target, false)?;
    }
    let answer = parse(&runner.run(&command_line(runner.shell(), FS, &[root, op, rel, target.unwrap_or("-")])?, None, if op == "copy" { 300 } else { 30 })?)?;
    match answer.status() {
        "OK" => Ok(()),
        other => Err(message(other)),
    }
}

/// Searches the project with grep; protected names are excluded on the server where grep allows
/// it (callers still filter every result by its resolved path).
#[allow(clippy::too_many_arguments)]
pub fn grep(runner: &dyn Runner, root: &str, folder: Option<&str>, query: &str, regex: bool, case_sensitive: bool, whole_word: bool, excludes: &[String]) -> Result<Vec<u8>> {
    check_root(root)?;
    if let Some(folder) = folder {
        check_rel(folder, false)?;
    }
    let mut args: Vec<&str> = vec![root, query, if regex { "-E" } else { "-F" }, if case_sensitive { "-" } else { "-i" }, if whole_word { "-w" } else { "-" }, folder.unwrap_or("-")];
    args.extend(excludes.iter().map(String::as_str));
    let answer = parse(&runner.run(&command_line(runner.shell(), GREP, &args)?, None, 60)?)?;
    if answer.status() != "OK" {
        return Err(message(answer.status()));
    }
    answer.data.ok_or_else(unclear)
}

/// grep excludes built from the shared sensitive-file patterns (a first line of defence only).
pub fn sensitive_excludes() -> Vec<String> {
    crate::sensitive::exclude_globs().into_iter().collect()
}

/// What an approved write expects to find.
pub struct Expect<'a> {
    pub sha256: &'a str,
    pub resolved: &'a str,
    pub ident: &'a str,
}

/// Looks at several files in one round trip, without reading them.
pub fn stamps(runner: &dyn Runner, root: &str, rels: &[&str]) -> Result<Vec<Stamp>> {
    check_root(root)?;
    for rel in rels {
        check_rel(rel, false)?;
    }
    let mut args = vec![root];
    args.extend(rels);
    let answer = parse(&runner.run(&command_line(runner.shell(), STAMPS, &args)?, None, 25)?)?;
    if answer.status() != "OK" {
        return Err(message(answer.status()));
    }
    Ok((1..=rels.len())
        .map(|i| {
            if answer.get(&format!("m{i}")).is_some() {
                return Stamp::no_file("missing");
            }
            let found = answer.get(&format!("f{i}")).and_then(|text| text.split_once(' ')).and_then(|(time, size)| Some((time.parse::<u64>().ok()?, size.parse().ok()?)));
            found.map_or(Stamp::no_file("unknown"), |(time, size)| Stamp { state: "file", modified: Some(time * 1000), size })
        })
        .collect())
}

/// Saves a file that was read earlier as `previous` (with plain line endings), only if the server still
/// has that text: checked here, and again on the server just before the write. The file's own line
/// endings are kept.
pub fn save(runner: &dyn Runner, root: &str, rel: &str, contents: &str, previous: &str) -> Result<()> {
    // Text can grow past what the editor opens, and still has to be saved.
    let (bytes, resolved) = match read_up_to(runner, root, rel, false, None, BINARY_LIMIT) {
        Ok(found) => found,
        Err(error) => {
            let missing = stamps(runner, root, &[rel]).is_ok_and(|found| found[0].state == "missing");
            return Err(if missing { DISK_DELETED.into() } else { error });
        }
    };
    let sha: String = crate::safe_fs::sha256(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
    let (current, encoding) = encoding::decode(bytes).map_err(|_| DISK_CHANGED.to_string())?;
    if plain(&current) != plain(previous) {
        return Err(DISK_CHANGED.into());
    }
    let contents = if current.contains("\r\n") { plain(contents).replace('\n', "\r\n") } else { contents.to_owned() };
    let contents = encoding::encode(contents, encoding)?;
    let expect = |sha256| Some(Expect { sha256, resolved: &resolved.path, ident: &resolved.ident });
    let saved = match write(runner, root, rel, &contents, expect(&sha)) {
        // No SHA-256 tool on this server: the check above and the file's identity have to do.
        Err(error) if error == message("NOHASH") => write(runner, root, rel, &contents, expect("-")),
        other => other,
    };
    saved.map_err(|error| if error == message("CHANGED") { DISK_CHANGED.into() } else { error })
}

fn plain(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// POSIX `cksum`: CRC-32 (polynomial 0x04C11DB7, most significant bit first) over the bytes and
/// then the length. A transfer check only.
pub fn cksum(bytes: &[u8]) -> u32 {
    fn feed(mut crc: u32, byte: u8) -> u32 {
        crc ^= (byte as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04C1_1DB7 } else { crc << 1 };
        }
        crc
    }
    let mut crc = bytes.iter().fold(0u32, |crc, &byte| feed(crc, byte));
    let mut length = bytes.len() as u64;
    while length > 0 {
        crc = feed(crc, (length & 0xff) as u8);
        length >>= 8;
    }
    !crc
}

fn random_id() -> Result<String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| "Couldn't make a backup name.".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Writes a file inside the project, in place, with a protected backup (see the module notes).
pub fn write(runner: &dyn Runner, root: &str, rel: &str, contents: &[u8], expect: Option<Expect>) -> Result<()> {
    write_with_id(runner, root, rel, contents, expect, &random_id()?)
}

pub(crate) fn write_with_id(runner: &dyn Runner, root: &str, rel: &str, contents: &[u8], expect: Option<Expect>, id: &str) -> Result<()> {
    check_root(root)?;
    check_rel(rel, false)?;
    let (size, crc) = (contents.len().to_string(), cksum(contents).to_string());
    let (sha, path, ident) = expect.as_ref().map(|e| (e.sha256, e.resolved, e.ident)).unwrap_or(("-", "-", "-"));
    let args = [root, rel, size.as_str(), crc.as_str(), id, sha, path, ident];
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let backup_hint = format!(".still-backup-{id}-{name}");
    let out = match runner.run(&command_line(runner.shell(), WRITE, &args)?, Some(contents.to_vec()), 120) {
        Ok(out) => out,
        // The connection or the script died part-way: say what may have happened.
        Err(_) => return Err(format!("The save may not have finished. If the file looks wrong, Still kept a backup named {backup_hint} beside it.")),
    };
    let answer = parse(&out).map_err(|_| format!("The save may not have finished. If the file looks wrong, Still kept a backup named {backup_hint} beside it."))?;
    let shown = |key: &str| {
        answer.get(key).map(|path| answer.get("root").and_then(|root| inside(root, path)).unwrap_or_else(|| path.to_owned())).unwrap_or_else(|| backup_hint.clone())
    };
    let what = || answer.get("failed").unwrap_or("").trim().to_owned();
    match answer.status() {
        "OK" => Ok(()),
        "METADATA_FAILED" => Err(format!("The save didn't finish cleanly: the contents were saved, but {} couldn't be restored. Still kept a backup at {}.", what(), shown("backup"))),
        "RESTORE_FAILED" => Err(format!("The save didn't finish cleanly: putting the original back failed ({}). Still kept a backup at {}.", what(), shown("backup"))),
        "BACKUP_INVALID" => Err(format!("The save didn't finish cleanly, and the backup no longer matches the original, so it wasn't used. The file may be incomplete. The backup is at {}.", shown("backup"))),
        other => Err(message(other)),
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests;

#[cfg(all(test, windows))]
#[test]
fn remote_fs_shell_tests_are_not_applicable_on_windows() {
    println!("NOT APPLICABLE: the remote_fs scripts run on SSH servers (POSIX sh), not on Windows; they are tested on Linux and macOS.");
}
