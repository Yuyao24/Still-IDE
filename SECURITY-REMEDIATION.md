# Security remediation record

The running record of Still's security remediation: what each step changed, the evidence for it,
and what is still assumed, unverified or limited. It is updated with every step.

**Rules for this document**

- **Tested facts** name the test that shows them and the CI run (and platform) that executed it.
  Nothing goes there without both.
- **Local results** are runs on a development machine. They are useful, but they are not CI
  evidence and are listed separately.
- **Assumptions** are relied on but not tested. **Unverified** items could not be run anywhere
  yet. **Known limitations** are accepted gaps.

All work is on the branch `security/step1-windows-credential-tests`. Nothing has been merged into
`main`, released, tagged or added to the updater manifest.

| Step | Topic | Status | Commit | CI |
|---|---|---|---|---|
| 1 | Windows Credential Manager checks | Done | `1c931d9` | [run #26](https://github.com/Yuyao24/Still-IDE/actions/runs/46785296512) |
| 2 | Shared sensitive-file matcher | Done | `ab1e6bc` | [run #27](https://github.com/Yuyao24/Still-IDE/actions/runs/46789309198) |
| 3 | Agent protection (R1–R10) | Done | `edc8ec6` | [run #28](https://github.com/Yuyao24/Still-IDE/actions/runs/46863667675) |
| 3a | Remote-project protections | Implemented, awaiting commit and CI | (pending) | (pending) |
| 3-local | Detect or refuse metadata loss in Step 3's local atomic swap | Scheduled | | |
| 4 | History and backup filtering, safe quarantine clean-up | Not started | | |
| 5 | Key cache invalidation, sign-in field clearing | Not started | | |
| 6 | Run environment variables in the credential store | Not started | | |
| 7 | SSH helper token, safe exit clean-up | Not started | | |
| 8 | Signing-key permissions (verified ACLs) | Not started | | |
| 9 | Provider requests through Rust, with redirect and host checks | Not started | | |

---

## Step 1: Windows Credential Manager checks (`1c931d9`, run #26)

**Tested facts** (run #26)

- Save, read, update and delete round trip in Credential Manager, using a disposable test service:
  `ai::credential_manager_tests::save_read_update_delete` (Windows).
- Deleting twice is fine: `ai::credential_manager_tests::deleting_twice_is_fine` (Windows).
- 1,280 UTF-16 units fit and 1,281 are refused:
  `ai::credential_manager_tests::longest_key_is_1280_utf16_units` (Windows).
- 640 emoji fit and 641 are refused: `ai::credential_manager_tests::emoji_count_as_two_units` (Windows).
- The database password lands in the keychain, not the session fallback:
  `db::credential_manager_tests::database_password_save_read_update_forget` (Windows).
- Credentials are stored with persistence 3 (enterprise):
  `ai::credential_manager_tests::credential_persistence` (Windows, value printed in the log).

**Unverified**

- The manual check on the owner's own PC (entries appear, update and disappear; leak scan of
  `%APPDATA%` and `%LOCALAPPDATA%`). Instructions were given; the result hasn't been reported.

**Known limitations**

- Pre-existing, out of scope: on Linux the keyring backend fails the first save of a new key
  ("No matching entry found in secure storage").

---

## Step 2: Shared sensitive-file matcher (`ab1e6bc`, run #27)

**Tested facts** (run #27)

- Rust and the TypeScript display hint agree on every shared case:
  `npm run test:sensitive` (Linux, 55 / 55 at the time).
- Shared cases, requested additions (`id_dsa`, `.envrc`), boundary checks first, new files and
  links judged by target: `sensitive::tests::*` (Windows and Linux).
- Windows spellings (`.env.`, `.env `, `.env::$DATA`, `.ENV`), 8.3 short names and junctions:
  `sensitive::tests::windows_spellings_of_a_name`, `windows_short_names`, `windows_junctions`
  (Windows; no SKIPPED lines, so 8.3 names were available).
- File listing skips junctions: `workspace::junction_tests::listing_skips_junctions` (Windows).

---

## Step 3: Agent protection (`edc8ec6`, run #28)

**Tested facts** (run #28)

- Safe local file operations (open, then check where the open file really is; atomic replacement):
  - all platforms: `safe_fs::tests::*`, 11 tests on macOS, plus the Windows set;
  - macOS (real `renameatx_np` with `RENAME_SWAP`):
    `writing_the_approved_file_replaces_it_and_leaves_nothing_behind`,
    `a_file_substituted_just_before_the_swap_is_swapped_back_untouched`,
    `a_change_in_place_just_before_the_swap_is_swapped_back`,
    `a_failed_swap_back_deletes_nothing_and_reports_where_the_file_is`;
  - Windows: `windows_holds_the_approved_file_while_replacing_it`,
    `windows_never_overwrites_a_file_that_took_the_name_meanwhile`.
- Approved operations run once, including 16 concurrent commits; changes, swaps and replaced
  folders between prepare and commit are refused; lifecycle clearing works; errors carry no
  contents: `agent::tests::*` (Windows and Linux).
- Windows spellings and a junction to an outside `.aws` folder need approval:
  `agent::tests::windows_spellings_and_junctions_need_approval` (Windows).
- Delivery once, redaction and exact-copy scrubbing for Claude, an OpenAI-compatible provider and
  Ollama; generic "not applied" answers; attachment checked on every send:
  `npm run test:agent` (Linux, 32 / 32 at the time).

**Unverified**

- A real file system without an atomic swap; the refusal path was only simulated
  (`safe_fs::tests::no_atomic_swap_means_no_write`).
- Windows: a new file takes the name and the original is then successfully moved back. Only the
  "both fail, original kept aside" case was tested.
- Whether Anthropic accepts tool-call arguments that were scrubbed inside an active tool loop.
  Only simulated providers were used.

**Known limitations**

- **Step 3's local atomic swap (decision D):** an approved agent edit or write of a local sensitive
  file replaces the file. That keeps the mode, including setuid and setgid, but **not** ACLs,
  extended attributes, security labels or file capabilities. The file also ends up owned by the
  user who wrote it, and hard links are separated. Detection and refusal are scheduled
  ("3-local" above).
- Claude's signed thinking is resent unchanged to Anthropic during an active tool loop, because
  the API requires it; it is dropped when the loop ends.
- Scrubbing is partial: paraphrases, values under 8 characters, encoded copies and partial quotes
  can remain.
- A compromised webview can still use the editor's own commands until Step 9.

---

## Step 3a: Remote-project protections (implemented; commit and CI pending)

**What changed**

- Every remote file operation, for the editor and the agent alike, goes through fixed `/bin/sh`
  scripts (`src-tauri/src/remote_fs.rs`). Remote values are only quoted positional arguments.
  Paths are resolved on the server, and containment is decided in Rust by path components.
  Unresolved, ambiguous or changed paths are refused.
- Remote reads on Linux open the file first and check `/proc/$$/fd/3`; elsewhere they check, then
  read.
- Remote writes are always made in place ("route B"):
  - a byte count and POSIX `cksum` **transfer check** on the upload (a CRC, not cryptographic);
  - a backup that is mode 0600 from creation (umask 077, noclobber) and checked before the
    original is touched;
  - the copy runs with HUP, INT, TERM and PIPE ignored;
  - setuid and setgid are restored for owners, and capabilities for root;
  - failures are reported and keep the backup.
- Still's own temporary and backup files (`.still-backup-`, `.still-upload-`, `.still-save-`,
  `.still-agent-`, and legacy `*.still-<digits>`) are sensitive whatever the original was called.
  They are omitted from the agent's `list_files`, and labelled "Still backup" in the editor.

**Tested facts:** none yet. They are added after the CI run.

**Local results** (development machine, Ubuntu with dash, bash and BusyBox 1.36.1; as root and as
a non-root user; not CI evidence)

- `remote_fs::tests::*` (32 tests) and the remote agent tests pass in both runs.
- What a plain in-place write clears on Linux:
  - as a **non-root** user: setuid, and setgid with group-execute, are cleared (`4755`, `2755` and
    `6755` all become `755`); `2644` is kept;
  - as **root**: setuid and setgid are kept, but file capabilities are **removed**.
- Route B restores setuid and setgid in every case above. As root it restores capabilities, and a
  failed capability restore is reported, never treated as success.
- GNU `cp -p` keeps the mode and ACLs but **not** extended attributes. Still doesn't use `cp -p` for
  backups.
- Debian's BusyBox build has no `cksum` applet. Writes on such a server are refused with a clear
  message, not a misleading transfer error.
- BusyBox `grep` supports neither `--exclude` nor `--exclude-dir`, so remote search on such servers
  previously returned nothing. It now searches without excludes, and Rust filters the results.
- BusyBox `realpath` has no `-e`, so `readlink -f` is used instead.

**Assumptions**

- The SSH login shell can run `/bin/sh -c` with single-quoted arguments.
- `getfattr` and `getcap` report file capabilities completely.
- On platforms where no ACL or extended-attribute test could run, in-place writes keep them as they
  do on the tested ones.

**Unverified**

- Immutable and append-only flags on Linux (setting them needs root).
- SELinux, Smack and AppArmor labels (no such hosts in CI).
- Real network and FUSE file systems.
- How BSD/macOS `grep -r` treats links (Rust filters the results regardless).
- These are unverified wherever `sudo -n` isn't available (the log says SKIPPED):
  - setuid file owned by someone else is refused;
  - a capability on the file is refused for a non-root session;
  - restoring a capability fails;
  - kernel evidence that a plain write removes capabilities.

**Known limitations**

- Route B can leave a **partial destination** after a server crash, power loss, full disk or
  `kill -9` during the copy. The 0600 backup makes the original recoverable only if the backup was
  written and is intact. Truncation is **not** impossible.
- Backups can be left behind. They are sensitive and 0600, but they are copies of possibly secret
  data until deleted.
- Off Linux, remote reads have a check-then-read race. All remote writes can race with another
  process on the server.
- Hard links, bind mounts and container mounts on the server are not detected.
- Timestamps change on every write.
- Servers without `stat` or `cksum`, or without a SHA-256 tool for approved writes, are refused.
- Still's SSH layer retries a command once on a fresh connection if the connection breaks. A write
  that was cut off can therefore run again. The first attempt may also still finish on the server,
  because its copy phase ignores hang-ups. In the local desktop run, killing the connection during a
  3 MB save twice ended with the complete new file both times. If the first attempt had created its
  backup, the retry finds the backup name taken and reports that it wrote nothing; the file then
  holds whatever the first attempt left.
- Run, debug, tests, language servers, the terminal and the remote Java debugger's source reads
  stay outside path checks, by design. They are gated by command approval or are the person's own
  actions.
