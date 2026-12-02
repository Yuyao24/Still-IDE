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
| 3a | Remote-project protections | Done (all three platforms pass in run #30) | `cd904fb`, test fix `7c2f010` | [run #29](https://github.com/Yuyao24/Still-IDE/actions/runs/46888150578) (macOS test defect), [run #30](https://github.com/Yuyao24/Still-IDE/actions/runs/46892561602) |
| 3-local | Detect or refuse metadata loss in Step 3's local atomic swap | Scheduled | | |
| 4 | History and backup filtering, safe quarantine clean-up | Done (all three platforms pass in run #31) | `4777fd9` | [run #31](https://github.com/Yuyao24/Still-IDE/actions/runs/46926482296) |
| 5 | Key cache invalidation, secret-field clearing | Done (CI regression run #32 passes on all three platforms; Step 5's own tests are local only) | `695155d` | [run #32](https://github.com/Yuyao24/Still-IDE/actions/runs/46934724816) |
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

## Step 3a: Remote-project protections (`cd904fb` and test fix `7c2f010`; runs #29 and #30)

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

**CI run #29** ([run](https://github.com/Yuyao24/Still-IDE/actions/runs/46888150578))

- **Windows** ([job, attempt 1](https://github.com/Yuyao24/Still-IDE/actions/runs/46888150578/job/143484691641)):
  passed. Rust tests 46 / 46. The remote scripts don't apply on Windows; the test
  `remote_fs::remote_fs_shell_tests_are_not_applicable_on_windows` passed and only records that.
- **Linux** ([job, attempt 1](https://github.com/Yuyao24/Still-IDE/actions/runs/46888150578/job/143484691915)):
  passed.
  - Rust tests 70 / 70, and the remote step 34 / 34, run with `sh` (dash), `bash` and BusyBox.
  - Parity 79 / 79 and agent checks 35 / 35.
  - The `sudo -n` fixtures were available.
- **macOS:**
  - Attempt 1 never started: GitHub reported "The job was not acquired by Runner of type hosted
    even after multiple attempts" (capacity).
  - Attempt 2 ([job](https://github.com/Yuyao24/Still-IDE/actions/runs/46888150578/job/143495168993))
    ran with macOS `sh` and BSD tools: **44 / 45 passed, 1 failed** (see below).

**Tested facts** (run #29)

- Links leading outside the project are refused for read, binary read, write, list, create and
  rename, including a sibling folder that shares the project's name prefix, and a link's target is
  never touched: `remote_fs::tests::links_leading_outside_are_refused_everywhere` (Linux: sh, bash,
  BusyBox; macOS).
- Containment compares whole path components:
  `remote_fs::tests::containment_compares_whole_components` (Linux, macOS).
- A link to `.env` inside the project is sensitive by target, and a new sensitive name is sensitive:
  `remote_fs::tests::links_to_sensitive_files_inside_count_as_sensitive` (Linux, macOS).
- Each resolver works, and with none able to follow a link the editor and the agent are refused:
  `remote_fs::tests::each_resolver_works_and_none_at_all_fails_closed`.
  - Linux sh and bash used `realpath`, then `readlink -f`, then the fallback.
  - BusyBox and macOS used `readlink -f`, then `readlink -f`, then the fallback.
- Dangling links, link loops, a missing root and a relative root fail closed:
  `remote_fs::tests::dangling_links_loops_and_bad_roots_fail_closed` (Linux, macOS).
- Names with spaces, quotes, `$`, backticks, `;`, a leading `-`, glob characters and Unicode round-trip
  exactly; newline, NUL and control characters are refused before sending; no value appears in a
  script's text: `remote_fs::tests::quoted_names_round_trip_exactly`,
  `values_are_only_ever_quoted_arguments` (Linux, macOS).
- Test hooks never reach release scripts: `remote_fs::tests::release_scripts_have_no_test_hooks`.
- Answers with duplicated fields or no status are refused:
  `remote_fs::tests::answers_with_duplicates_or_no_status_are_refused`.
- Still's CRC matches the system `cksum`: `remote_fs::tests::cksum_matches_the_posix_tool` (Linux, macOS).
- Approved writes refuse a changed hash, resolved path or identity, or a missing SHA-256 tool:
  `remote_fs::tests::approved_writes_refuse_a_changed_hash_path_or_identity` (Linux, macOS).
- A file swapped just before opening is caught:
  `remote_fs::tests::a_file_swapped_before_opening_is_caught`.
  - Linux used the `/proc` open-then-check.
  - macOS used check-then-read, because there is no `/proc`.
- Backups:
  - mode 0600 and owned by the user from the moment they exist, even under `umask 000`:
    `a_backup_is_0600_from_the_moment_it_exists`;
  - a taken name (file, link or dangling link) refuses the write: `a_taken_backup_name_refuses_the_write`;
  - an unprotected or mismatched backup, or a full disk, stops before the original is touched:
    `an_unprotected_or_mismatched_backup_stops_before_the_original_is_touched`;
  - no ACL or extended attribute is carried over: `a_backup_carries_no_acl_or_extended_attribute`.

  All four ran on Linux and macOS.
- Writes keep owner, group, inode, mode and the sticky bit: `owner_group_mode_and_sticky_bit_are_kept`.
- Hard links stay shared: `hard_links_stay_shared` (Linux, macOS).
- setuid and setgid are restored after a write: `setuid_and_setgid_are_restored_after_the_write`
  (Linux: sh, bash, BusyBox; macOS).
- Plain-write evidence printed by that test:
  - non-root Linux and macOS clear `4755`, `2755` and `6755` to `755`;
  - Linux keeps `2644`.
- A setuid file owned by someone else is refused, unchanged:
  `setuid_files_owned_by_someone_else_are_refused` (Linux and macOS, with a `sudo -n` fixture; no
  SKIPPED line in either log).
- A file capability, for a non-root session: the write is refused and the capability stays:
  `capabilities_are_refused_or_restored` (Linux, `sudo -n setcap` fixture).
  - Evidence printed by the same test: a plain non-root write removed the capability
    (`getcap` showed nothing).
- Unknown capability state refuses executables only: `unknown_capability_state_refuses_executables_only`
  (Linux).
- POSIX ACLs and user extended attributes are kept by a write: `acls_and_extended_attributes_are_kept`
  (Linux in runs #29 and #30; macOS ACLs and extended attributes in run #30, see below).
- A failed metadata restore is reported, not counted as success, and keeps the backup:
  `a_failed_metadata_restore_is_not_a_success_and_keeps_the_backup` (Linux, macOS).
- Restores are checked (contents, owner, group, mode) before the backup goes. A damaged backup isn't
  used, and failed restores keep the backup: `restoration_is_checked_before_the_backup_goes`
  (Linux, macOS).
- Interruptions (all on Linux and macOS):
  - an upload cut short changes nothing: `an_upload_cut_short_changes_nothing`;
  - HUP, INT, TERM and PIPE sent during the actual copy are ignored, and metadata is restored:
    `hangup_interrupt_terminate_and_pipe_during_the_copy_are_ignored`;
  - `kill -9` mid-copy leaves a partial file and keeps the backup:
    `kill_9_mid_copy_can_leave_a_partial_file_but_keeps_the_backup`.
- A server without a working `cksum` refuses writes: `a_server_without_cksum_refuses_writes`.
- Search works where `grep` has no `--exclude` (BusyBox), and Rust filters the results:
  `grep_excludes_protected_names_where_grep_allows_it` (Linux, macOS).
- The agent's remote routes use resolved paths:
  - a link to `.env` needs approval, a link outside is refused, search finds nothing secret;
  - an approved read runs once, and a write that changed after preparing is refused.

  Test: `agent::tests::remote_agent_routes_use_resolved_paths` (Linux, macOS).
- A backup left by an interrupted write is never exposed through search, `list_files`, reads, checks
  or a link to it: `agent::tests::a_remote_backup_left_by_an_interrupted_write_is_never_exposed`
  (Linux, macOS).
- Still backups are never exposed locally:
  `agent::tests::still_backups_are_never_exposed_to_the_assistant_locally` (Linux).
- Rust and the TypeScript hint agree on all 79 shared cases, including backups of exact-name and
  pattern files and legacy names: `npm run test:sensitive` (Linux).
- What `cp -p` keeps, recorded by `what_cp_p_keeps_is_recorded_as_evidence`:
  - Linux (GNU): mode and ACL kept, extended attribute not;
  - macOS: mode, ACL and extended attribute kept.

  Still doesn't use `cp -p`.

**Run #29: one failure on macOS, a test defect**

- `remote_fs::tests::acls_and_extended_attributes_are_kept` failed on macOS. The test compared the
  whole `ls -le` output, including the size and time that a write is meant to change. The test
  stopped at that assertion, so its macOS extended-attribute check didn't run in #29.

**Run #30** ([run](https://github.com/Yuyao24/Still-IDE/actions/runs/46892561602)), on `7c2f010`

- The fix is test-only: the comparison uses just the ACL entry lines, after first checking the entry
  is present. The extended-attribute assertion is unchanged. No production code changed.
- Job results:
  - [Windows](https://github.com/Yuyao24/Still-IDE/actions/runs/46892561602/job/143500273951):
    passed, Rust tests 46 / 46;
  - [Linux](https://github.com/Yuyao24/Still-IDE/actions/runs/46892561602/job/143500273211):
    passed, Rust tests 70 / 70, remote step 34 / 34, parity 79 / 79, agent checks 35 / 35;
  - [macOS](https://github.com/Yuyao24/Still-IDE/actions/runs/46892561602/job/143500273789):
    passed, 45 / 45.
- **macOS ACLs and extended attributes are kept by a write:**
  `remote_fs::tests::acls_and_extended_attributes_are_kept` passed on macOS. No SKIPPED line was
  printed, so both the ACL entry comparison (`chmod +a`) and the extended-attribute assertion
  (`xattr -w` / `xattr -p`) actually ran. That is now a tested fact (run #30, macOS). All other
  tested facts above were confirmed again in run #30 on the same platforms.
- Same skips as #29 on Linux: the root-session capability restore (R2), and immutable/append-only
  flags.

**Local results** (development machine, Ubuntu with dash, bash and BusyBox 1.36.1; as root and as
a non-root user; not CI evidence; the CI results above take precedence)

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

**Skipped, not applicable, or unverified in CI runs #29 and #30**

- Capability restore by a root session, and a failed capability restore being reported (R2):
  SKIPPED on Linux ("needs a root session"). It ran only locally, as root.
- Immutable and append-only flags on Linux: `immutable_files_fail_safely` reports "ok" on Linux, but
  it only prints UNVERIFIED and returns, because setting the flags needs root. On macOS it ran
  (`chflags uchg`) and passed.
- File capabilities on macOS: not applicable.
- The remote scripts on Windows: not applicable (they run on servers).

**Unverified**

- Immutable and append-only flags on Linux (setting them needs root).
- SELinux, Smack and AppArmor labels (no such hosts in CI).
- Real network and FUSE file systems.
- How BSD/macOS `grep -r` treats links (Rust filters the results regardless).
- On runners or servers without `sudo -n`, the fixture-based cases are skipped and unverified. In run
  #29 they were available and ran on Linux, and the setuid case also ran on macOS.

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

---

## Step 4: History and backup filtering, safe quarantine clean-up (`4777fd9`, run #31)

**What changed**

- **Local history** (`history.rs`) keeps no copy of a file that is protected by name, or by where it
  really leads (`sensitive::check`, the same check file reads use), or whose tab was ever judged
  protected (`everSensitive`, passed by the editor; missing counts as true). A check that fails
  (project folder gone, link leading nowhere) counts as protected. `history_list` returns nothing and
  `history_read` refuses for protected files. Each history folder gets a `meta.json` naming the
  project folder and every path saved into it. Folders are 0700 and copies 0600 on Linux and macOS.
- **Hot-exit backups** (`backup.rs`): Rust gives each entry one of four verdicts.
  - **Protected:** protected name, `everSensitive` true, or the target check says protected
    (including a link that leads nowhere). Never kept.
  - **Unreadable:** not a well-formed entry, or a path outside the project. Never kept.
  - **Keep:** checked and ordinary.
  - **Unverified:** couldn't be checked. Kept, but restored only after a successful Rust check.
  How entries are checked depends on the project:
  - *Local project, folder found:* the name and the real target are checked
    (`sensitive::check`). An entry with no flag (written by released versions, which never wrote
    one) is decided by these checks, not treated as protected. If a check can't run, the entry is
    unverified.
  - *Local project, folder unavailable* (unplugged drive, dropped share): entries that pass the name
    and flag checks are kept as unverified. Nothing is deleted because a folder is missing.
  - *Remote project, or a backup Still can't tie to a project:* entries with the flag false are kept.
    Entries with no flag are unverified.
  Writing and reading:
  - **Unverified entries are never lost by a write.** One that isn't in the new list is carried
    forward until a check settles it: it turns out protected, it's checked and ordinary, or the
    editor reports it `settled` after Rust checked it on restore.
  - `backup_write` reports dropped entries with their reason, and the unverified paths.
  - `backup_read` re-checks every entry. Unverified entries come back marked; the editor restores
    them only after Rust's own check of the file (`read_file_checked` locally, `ssh_read_checked`
    remotely) succeeds and says ordinary. A failed check leaves them in the backup.
  - A restored tab's `everSensitive` comes from that Rust check (`entry.everSensitive === true ||
    file.sensitive`). An ordinary restored edit is backed up again.
  - `backup_forget` removes a forgotten project's backup completely.
  - Data that isn't a JSON list writes nothing. Files are written whole (temporary file, flush,
    rename) as 0600 in a 0700 folder.
- **Hot exit** (`Ide.tsx`): if Rust dropped protected entries, closing asks **Save and close**,
  **Discard and close** or **Cancel**. Each protected file is listed as "may hold secrets, not kept",
  and each file kept without a check as "kept, checked before it comes back". If only unchecked
  edits are involved, Still closes without asking, because nothing is lost. Save stays open if any
  protected file didn't save. If the backup couldn't be written at all, closing asks before
  discarding.
- **Clean-up of old copies** (`quarantine.rs`) runs automatically in the background on the first start
  of this version. It runs again from Settings → Projects → Old copies of protected files. It moves
  copies into `history-quarantine/<run>/items/` inside Still's data folder and deletes nothing:
  - A history folder is named after the project folder's hash and the file path with some characters
    turned into `~`, so `a/.env` and a file literally called `a~.env` share one folder. A folder is
    moved only when **exactly one current file** maps to it (plus any paths in its `meta.json`) and
    that file is protected.
  - Folders that several files map to (**collisions**), folders no current file maps to whose name
    looks protected (**unmatched**), folders of projects not on the project list (**unlisted**) and
    projects too large to walk (over 200,000 entries; **incomplete**) are left in place. Settings lists
    them for review, and they move only when picked there. Settings never says a whole folder is
    an exact match.
  - In backups, only protected and unreadable entries are removed: the original file is moved into
    quarantine, then a copy holding the checked and unverified entries is written back. Unreadable
    backups and stale `.json.partial` files with protected entries are moved whole.
  - Backups whose entries can't be checked are left in place and reported separately in Settings:
    *unavailable* when a listed project's folder can't be found, *unchecked* for released-version
    entries in remote or unplaced backups. Settings lists them apart from protected copies.
  - Each move is recorded in the run's `manifest.json` (temporary file, flush, rename) **before** it
    happens. States are pending, moved (backup original moved, copy not yet written back), done,
    not-moved and conflict. Each start finishes or reports what an interrupted run left behind:
    recovery completes a pending rewrite, marks moves that never happened, and reports anything where
    both copies exist. It never deletes.
  - The first error stops the run, nothing is deleted, and the run isn't marked done, so it runs
    again next start. Existing history, backup and quarantine files are made 0600 and folders 0700.
  - History and backup commands wait (up to a minute) while a clean-up runs. They now run off the main
    thread.
  - **Delete quarantined copies** (typed confirmation) first checks that `history-quarantine` is a real
    folder, not a link or junction, and that its canonical path is the expected one inside Still's
    data folder. It then removes entries without following links. A link, or any Windows reparse
    point such as a junction, is removed itself; what it leads to is untouched.
- CI: `quarantine` tests added to the macOS step. A new step runs them with output shown on Windows
  and Linux, so SKIPPED and NOTE lines appear in the log.

**Tested facts** (CI [run #31](https://github.com/Yuyao24/Still-IDE/actions/runs/46926482296), commit
`4777fd9`, started manually on this branch; all three jobs passed and "Update manifest" was skipped)

- **Linux** (non-root runner):
  - `cargo test --locked`: 98 passed, 0 failed.
  - Protected-copy step (`cargo test --locked quarantine -- --nocapture`): all 28 Step 4 tests ran
    and passed, none printing SKIPPED or NOTE. That includes the tests the Linux runner needed
    non-root for: `an_error_stops_the_run_with_nothing_deleted` (a read-only folder makes the move
    fail; recorded as not-moved, nothing deleted, run not marked done) and the link tests
    (`history_skips_links_to_protected_files`, `backup_local_links_are_judged_by_target`,
    `scan_judges_links_by_target`, `unverified_entries_that_turn_out_protected_are_never_restored`).
  - `npm run test:sensitive` 79/79, `npm run test:agent` 35/35.
- **macOS**: the safe-file, remote and protected-copy step (`cargo test --locked -- safe_fs remote
  quarantine --nocapture --test-threads=1`) passed 73 tests. All 28 Step 4 tests are among them,
  including `an_error_stops_the_run_with_nothing_deleted`, `delete_removes_only_the_quarantine` and
  `delete_refuses_a_quarantine_folder_that_is_a_link`.
- **Windows**:
  - `cargo test --locked`: 70 passed, 0 failed.
  - Protected-copy step: 24 passed. The other four Step 4 tests are Unix-only and not compiled on
    Windows (the four link tests named above).
  - `an_error_stops_the_run_with_nothing_deleted` (Windows version): a file inside the folder held
    open without delete sharing made the folder move fail. It was recorded as not-moved and nothing
    was deleted.
  - `delete_removes_only_the_quarantine`: a junction inside the quarantine (created with
    `mklink /J`) was removed without touching its target. No NOTE was printed, so the file-link
    part ran too.
  - `delete_refuses_a_quarantine_folder_that_is_a_link`: a quarantine folder that is a junction was
    refused and its target left intact.
- Scenarios A, B and C (`scenario_a_an_unavailable_folder_keeps_the_backup`,
  `scenario_b_clean_up_leaves_unavailable_projects_backups`,
  `scenario_c_released_version_backups_are_checked_not_quarantined`) and
  `unchecked_remote_entries_are_carried_until_settled` passed on all three platforms.
- Skips and notes in the same run, all from Step 3a and unchanged from run #30, all on Linux:
  - capability restore (R2) SKIPPED for sh, bash and BusyBox ("needs a root session");
  - `immutable_files_fail_safely` UNVERIFIED (setting the flags needs root);
  - a NOTE that BusyBox grep has no `--exclude`, so Rust's own filter removes those results.
- Warnings: only GitHub's Node.js 20 deprecation notice (actions forced to run on Node.js 24), once
  per platform. No compiler warnings.
- Not tested by this run: the desktop runs (`simstep4`, `simstep4b`, `simstep4c`) run only locally;
  see Local results.

**Local results** (Linux development container; not CI evidence)

- `cargo test --locked quarantine`: 28 passed as root. One of them,
  `an_error_stops_the_run_with_nothing_deleted`, printed SKIPPED and returned early (root can write
  to read-only folders), so 27 ran in full. As the non-root user `stilluser`, all 28 ran and passed,
  with nothing skipped.
- Full `cargo test --locked`: 98 passed. Two printed SKIPPED as root: the test above and
  `setuid_files_owned_by_someone_else_are_refused`. Windows cross-check (`cargo check --all-targets
  --target x86_64-pc-windows-gnu`) is clean; the Windows-only tests compiled but did not run. Clippy
  is clean for the new code.
- Mutation checks:
  - allowing a collision folder to count as an exact match fails 4 tests;
  - making deletion follow links fails `delete_removes_only_the_quarantine`;
  - not carrying unverified entries forward fails 2 tests (scenario A, remote carry-forward);
  - not marking unverified entries on read fails the same 2;
  - treating an unavailable folder as protected fails 4 tests (scenarios A and B, the recheck test,
    the remote carry-forward test).
- `npm run build`, `test:agent` (35/35) and `test:sensitive` (79/79) pass.
- Desktop run `simstep4` (real app, Xvfb), 32/32 checks:
  - no history copy for `.env`, an ordinary file's copy kept 0600 in 0700 folders;
  - the periodic backup holds the ordinary edit and not the `.env` edit;
  - the hot-exit prompt lists `.env`; Cancel stays open, Save and close saves it, Discard and close
    writes it nowhere;
  - on first start, seeded marker copies are moved: the exact history match, and the backup entry,
    with the ordinary entry kept and restored on reopen;
  - the unmatched copy stays and is listed in Settings, then moves when picked;
  - Run clean-up again moves a copy that appeared later;
  - delete empties the quarantine folder; no marker remains anywhere in Still's data folder, and
    ordinary history and the ordinary backup are kept.
- Desktop run `simstep4b`, the probe scenarios as regression checks, 17/17:
  - A, the folder disappears while the project is open:
    - the backup is kept and takes new ordinary edits, while the protected edit is still not kept;
    - the close prompt shows both reasons separately;
    - after Discard and close, the unchecked edit is still in the backup and comes back, as an
      ordinary tab, once the folder returns;
  - B, first start with a listed project's folder unavailable:
    - the backup is left byte-for-byte as it was, and nothing is quarantined;
    - Settings lists it as unavailable (the command and the page);
    - it comes back once the folder returns;
  - C, a released-version backup with no flag:
    - only the protected entry is quarantined;
    - the ordinary entry is restored as an ordinary tab, which is backed up again.
- Desktop run `simstep4c`, closing with the project folder unavailable, 7/7:
  - an edit was made after the last periodic backup, the folder removed and Still closed, all
    within the periodic write's delay, so the edit wasn't on disk beforehand;
  - Still closed without asking, because nothing would be lost;
  - the backup held the latest edit;
  - after the folder was restored and the project reopened, the latest edit and the edit in another
    file were both recovered.
- Markers were random per run and never printed.

**Assumptions**

- The editor's project paths are the same strings that older versions hashed for history folders.
  The clean-up also tries the path without Windows' `\\?\` prefix, with it, and without a trailing
  separator. Projects in the projects folder and on the project list are both used.
- A file rename within Still's data folder is atomic on the platforms Still supports.

**Unverified**

- None of Step 4's automated tests: all ran in run #31 (see Tested facts). The desktop runs
  (`simstep4`, `simstep4b`, `simstep4c`) are local only.

**Known limitations**

- **Matching cannot be complete.** A folder that exactly one current protected file maps to is moved
  whole. If a since-deleted ordinary file once mapped to the same folder, its history moves too
  (quarantined, not deleted). In the other direction, history of a deleted protected file is found
  only if its folder name looks protected. Older history folders have no `meta.json`, so the paths
  that shared a folder in the past can't be known.
- `DefaultHasher` isn't guaranteed to be stable across Rust releases. History written by a build with
  a different hash shows up as **unlisted** and is reported, not moved.
- Unlisted projects and remote backups are judged without the project's files. History from unlisted
  projects is reported only. Remote backup entries are judged by name and `everSensitive`, so a remote
  link to a protected file is dropped only once the editor has flagged its tab.
- The matcher is name-based. Secrets in ordinary files are still kept in history and backups. So is
  history saved under a file's earlier, ordinary name before it was renamed to a protected one.
- **While a project's folder is unavailable**, its backup can only be checked by name and the tab's
  `everSensitive` flag. That flag comes from Rust's check when the file was opened.
  - If, during that time, a file is renamed, replaced or re-linked so that it now leads to a
    protected file (for example on another machine), its last ordinary edit stays on disk, 0600 and
    unverified, until the folder is back. When the project opens, Rust re-checks it and doesn't
    restore it. The next write then drops it.
  - Edits made while the folder is unavailable can't be saved to the project. Closing Still normally
    still keeps them: the close writes the backup from the open tabs, and Rust keeps those entries
    unverified (`simstep4c`). A crash or kill keeps only what the last periodic backup write held.
    That write runs 0.7 s after typing stops.
  - An edit discarded while the folder is unavailable may come back as an unsaved change, because
    unchecked entries are carried forward. It is restored only after the check.
- Released-version entries in remote backups are kept unverified and restored only after the
  server-side check (`ssh_read_checked`) says ordinary. Until then they stay on disk.
- Only `history`, `backups` and `history-quarantine` are made owner-only. Still's data folder itself
  and its other files keep their permissions. On Windows nothing changes; the per-user profile
  folder's permissions apply.
- Quarantined copies stay on disk, unencrypted, until deleted. Deleting doesn't securely erase them
  (SSDs, backups and snapshots may keep data).
- Deletion and the clean-up aren't hardened against another process running as the same user, which
  could swap a folder for a link between the check and the removal. Such a process can already read
  the copies.
- A history or backup command that starts in the moment before the start-up clean-up takes its lock
  runs first. That is harmless because every command filters on its own.

---

## Step 5: Key cache invalidation, secret-field clearing (`695155d`, run #32)

**Findings** (audit #4 and #6, both Low)

- **#4:** inline suggestions kept a copy of the provider's key (`Ide.tsx`, `suggestKey`) and refreshed
  it only when the suggestion provider changed. A key changed or removed in Settings kept being sent
  with every suggestion request until the window was reloaded. The chat and pull requests read the
  key per request and weren't affected.
- **#6:** the GitHub sign-in token field (`SettingsView.tsx`, `signIn`) was cleared only after a
  successful sign-in. A rejected token, or one that failed for any other reason, stayed in the field
  and in memory.
- **Included by decision:** the AI provider key forms (Claude, GitHub Models, OpenAI, Gemini, DeepSeek,
  Kimi) also cleared their field only after a successful save.

**What changed** (frontend only; no Rust changes)

- **`ai.ts`**
  - `keys.set` notifies listeners (`onKeyChange`) after every attempt to save or remove a key. That
    includes a failed attempt, because what's stored may then be uncertain. A failed write still
    rejects with its error.
  - `keyCache()` keeps one provider's key at a time:
    - a change to that provider's key drops the copy, and the next call reads the key again;
    - a change to **any** key while a read is under way makes that read count for nothing: `get`
      returns undefined, the copy isn't stored, and the next call reads again. A generation counter
      does this, so a read that started before a change can never put an old key back;
    - a change to another provider's key keeps the copy.
- **`Ide.tsx`**
  - Inline suggestions use `keyCache`. When it returns undefined, that suggestion is skipped.
  - Removing or changing a key also resets the "needs a key" note, so it can show once again.
- **`SettingsView.tsx`**
  - Every AI key form empties its field as soon as Save is pressed, whatever the outcome.
  - A failed save says "Not saved: …", never "Saved". The form then re-reads from Rust whether a key
    is stored.
  - A failed removal says "Not removed: …". Before this change a failed removal showed nothing.
  - The GitHub sign-in token field is emptied in `finally`, so every outcome clears it: success, a
    401, any other error, a network failure, or a failed account save. Messages are unchanged.

**Tested facts** (CI [run #32](https://github.com/Yuyao24/Still-IDE/actions/runs/46934724816), commit
`695155d`, started manually on this branch; all three jobs passed and "Update manifest" was skipped)

CI runs no Step 5-specific tests. Step 5 changed only frontend code, and CI doesn't run the browser or
desktop tests that cover it; those passed locally (see Local results). For Step 5, run #32 is a
regression check: Step 5 changed no Rust, and the counts match run #31.

- **Linux**: `cargo test --locked` 98 passed, 0 failed. Sensitive-file step 9 passed, protected-copy
  (Step 4) step 28 passed, remote step 36 passed. `npm run test:sensitive` 79/79,
  `npm run test:agent` 35/35.
- **macOS**: the safe-file, remote and protected-copy step passed 73 tests, 0 failed.
- **Windows**: `cargo test --locked` 70 passed, 0 failed. Sensitive-file step 11 passed,
  protected-copy step 24 passed, Credential Manager report 1 passed.
- Skips and notes, all from Step 3a, on Linux, and unchanged from runs #30 and #31:
  - capability restore (R2) SKIPPED for sh, bash and BusyBox ("needs a root session");
  - `immutable_files_fail_safely` UNVERIFIED (setting immutable/append-only flags needs root on
    Linux);
  - a NOTE that BusyBox grep has no `--exclude`, so Rust's own filter removes those results.
  No Step 4 test printed SKIPPED or NOTE (CI has no Step 5 tests).
- Warnings: only GitHub's Node.js 20 deprecation notice (actions forced to run on Node.js 24), once
  per platform. No compiler warnings, no errors.

**Local results** (Linux development container; not CI evidence)

- `keyCache` and `keys.set` (`ai.ts` bundled, Rust's key commands stubbed): 15/15.
  - A change to the cached provider's key drops the copy; removing and re-adding keys work.
  - Another provider's change keeps the copy, with no extra read.
  - A read overtaken by a key change returns undefined, for the same provider and for another one.
    The next read gets the newest key.
  - A failed save rejects with its error and still drops the copy.
  - `stop()` unsubscribes.
- Browser build, real UI, provider endpoints mocked: 27/27.
  - All three key-form types (Claude, GitHub Models, OpenAI): a successful save clears the field and
    says saved. A failed save clears it too, says "Not saved", never "Saved", leaves the stored key
    unchanged, and the form still shows a key is stored. A failed removal says "Not removed"; a
    successful one says removed.
  - Inline suggestions, with keys changed through the Settings UI:
    - key A is used, and after a change the next request carries B;
    - after removal no request is sent, and "needs a key" shows exactly once;
    - a re-added key resumes them;
    - changing the Claude key leaves OpenAI suggestions working with the current key.
- GitHub sign-in, browser build: 7/7. GitHub's API was mocked and a stand-in answered only the account
  commands.
  - A 401, a 500, a network failure, and a failed account save after GitHub accepted the token: the
    field is cleared and the error shown each time, never as signed in.
  - A successful sign-in says signed in. After signing out, the field is empty.
  - The token sent was the one typed.
- Desktop run `simstep5` (real app, real Rust commands, Xvfb): 4/4.
  - The OpenAI form's first save and a replacement save each cleared the field, and Rust held
    exactly the saved key.
  - Removal said removed, and Rust held no key.
  - A deliberately invalid GitHub token was cleared from the field, and the outcome shown wasn't
    "Signed in". In this container the request failed before reaching GitHub ("error sending request
    for url (https://api.github.com/user)"), so the desktop run covered the network-failure path, not
    a real 401.
- No Step 5-specific tests were skipped: every check above ran its full body.
- Mutation checks:
  - removing the generation check fails 2 of the 15;
  - not clearing the sign-in field in `finally` fails 5 of the 7;
  - clearing a key field only after a successful save fails the failed-save check.
- Regression:
  - existing inline-suggestion test (`suggest.cjs`), 9/9;
  - `npm run build`, `test:agent` 35/35, `test:sensitive` 79/79;
  - `cargo test --locked` 98 passed (Rust is unchanged). The suite ran as root, so two of those tests
    returned early and printed `SKIPPED`: `an_error_stops_the_run_with_nothing_deleted` and
    `setuid_files_owned_by_someone_else_are_refused`. The test runner counted them as passed, but
    their test bodies did not execute. Neither is a Step 5 test;
  - desktop sims: 21/21 regression set, E2E 45/45, `simstep2` 8/8, `simstep3` 28/28, `simstep3a`
    15/15, `simstep4` 32/32, `simstep4b` 17/17, `simstep4c` 7/7;
  - `simstep1` 4/7: the three failures are the existing Linux keyring first-save issue (see Step 1).

**Assumptions**

- Still has a single window, and Settings runs in the same page as the editor, so the in-page
  notification reaches every copy of a key.
- `keys.set` is the only code that saves or removes AI keys.

**Unverified**

- Inline-suggestion key rotation in the desktop app. Tauri makes `__TAURI_INTERNALS__.invoke`
  read-only, so the desktop sim can't fake provider responses. The same frontend code is covered in
  the browser build and with Rust's commands stubbed.
- A real 401 from GitHub in the desktop app: the container's request didn't reach GitHub. A real
  successful sign-in wasn't tested, because no real token is used.
- Device (browser) sign-in after this change. It isn't driven in the browser build (React ignores
  clicks on a disabled button), and can't be faked in the desktop app. It calls the same `signIn`
  function, which now always clears the field, and its token never enters the field.

**Known limitations**

- JavaScript strings can't be overwritten: dropped keys and cleared field values stay in memory until
  the garbage collector reclaims them.
- A suggestion request already sent with the old key isn't cancelled.
- After a successful save, the GitHub Models and compatible-provider forms load the model list. If that
  fails, its error replaces the "Saved" message. The key is saved. This behaviour predates Step 5.
- Keys are still handed to the frontend (finding #5, Step 9). This step only stops a changed or
  removed key from being used.
- 3-local stays scheduled and separate; it isn't part of Step 5.
