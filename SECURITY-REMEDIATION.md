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

Steps 1–5 are on the branch `security/step1-windows-credential-tests`. Step 6 is on
`security/step6-run-env` (one commit on top of it), Step 7 on `security/step7-ssh-token` (on top of
Step 6), Step 8 on `security/step8-signing-key-permissions` (on top of Step 7) and Step 9 on
`security/step9-provider-requests` (on top of Step 8). Step 9 was then merged into
`security/step8-signing-key-permissions` through PR #1 (merge commit `5950d8b`), so that branch now
holds Steps 1–9. Nothing has been merged into `main`, released, tagged or added to the updater
manifest.

| Step | Topic | Status | Commit | CI |
|---|---|---|---|---|
| 1 | Windows Credential Manager checks | Done | `1c931d9` | [run #26](https://github.com/Yuyao24/Still-IDE/actions/runs/46785296512) |
| 2 | Shared sensitive-file matcher | Done | `ab1e6bc` | [run #27](https://github.com/Yuyao24/Still-IDE/actions/runs/46789309198) |
| 3 | Agent protection (R1–R10) | Done | `edc8ec6` | [run #28](https://github.com/Yuyao24/Still-IDE/actions/runs/46863667675) |
| 3a | Remote-project protections | Done (all three platforms pass in run #30) | `cd904fb`, test fix `7c2f010` | [run #29](https://github.com/Yuyao24/Still-IDE/actions/runs/46888150578) (macOS test defect), [run #30](https://github.com/Yuyao24/Still-IDE/actions/runs/46892561602) |
| 3-local | Detect or refuse metadata loss in Step 3's local atomic swap | Scheduled | | |
| 4 | History and backup filtering, safe quarantine clean-up | Done (all three platforms pass in run #31) | `4777fd9` | [run #31](https://github.com/Yuyao24/Still-IDE/actions/runs/46926482296) |
| 5 | Key cache invalidation, secret-field clearing | Done (CI regression run #32 passes on all three platforms; Step 5's own tests are local only) | `695155d` | [run #32](https://github.com/Yuyao24/Still-IDE/actions/runs/46934724816) |
| 6 | Run environment variables in the credential store | Committed on branch `security/step6-run-env`; tested locally, CI not run | `39bb686` | |
| 7 | SSH helper token, safe exit clean-up | Committed on branch `security/step7-ssh-token`; tested locally and by hand on Windows, CI not run | `e4e8372` | |
| 8 | Signing-key permissions (verified ACLs) | Committed on branch `security/step8-signing-key-permissions`; tested locally on Linux and by hand on Windows (passes after fix `0ed63a3`); Windows automated tests since run by hand in the developer's full Windows suite on the Step 9 branch (see Step 8), CI not run | `62eac44`, fix `0ed63a3` | |
| 9 | Provider requests through Rust, with redirect and host checks | Committed on branch `security/step9-provider-requests` (implementation up to `072e1ee` covered by the final audit; documentation-only commits `a0e428b` and `47928ca` after it; then, after the final audit and not covered by it, `235c79c` (signing-key status and feedback) `691ca47` (Windows fix for the Step 7 relay test in `src-tauri/src/ssh.rs`, with documentation) and the latest implementation commit, the cancellation-race fix committed after `3fd2f50`; pushed to GitHub (the final audit had seen the branch at `692c78a`); final Windows verification run at `157db04`; merged into `security/step8-signing-key-permissions` through PR #1 (merge commit `5950d8b`), not into `main`; Linux (local, not CI): full Rust suite, TypeScript and Node checks, desktop check; Windows (run by hand and reported by the developer, not CI): full Rust suite, Credential Manager tests, provider-fetch checks, production build, desktop launch, DeepSeek chat, streaming, Stop and invalid-key message, hanging credential helper, GitHub device-flow sign-in, signing-key registration confirmed on GitHub and a commit shown as Verified (at `235c79c`), Step 7 relay tests with the fix now in `691ca47`, and the final verification run at `157db04`; GitHub Models not testable (retired upstream on 30 July 2026); CI not run; several manual checks outstanding (see Step 9); ships as its own release | `690df20` … the cancellation-race fix after `3fd2f50` | |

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

## Step 6: Run environment variables in the credential store (`39bb686`; no CI run yet)

**Process note**

- The agreed order was Step 6, then Step 3-local, then Step 7. Step 3-local was implemented first, as
  uncommitted changes in the main working tree. That was a **process deviation**, not an approved
  reordering. Step 6 is built in a separate worktree and branch (`security/step6-run-env`, from
  committed `f74ee5f`); the uncommitted 3-local work was left untouched.
- A first Step 6 implementation was reviewed, found insufficient (findings M1–M6, L1–L3, L7, L8),
  re-planned and reimplemented. This section describes the reimplementation only.

**Findings**

- Run-configuration variables (often tokens and passwords) were kept in plain text in the page's local
  storage under `still.runconfig.<root>`. A local project and a remote (SSH) project with the same path
  shared that key, so they shared arguments and variables, and the old format didn't record which
  project the values were meant for.

**What is implemented**

- **Rust is the authority** (`src-tauri/src/run_env.rs` and `run_env/`). The page never chooses a
  credential name and never passes variable values to a launch.
- **Storage.**
  - One credential per file, service `dev.still.editor`. Its name is `runenv:v2:` + SHA-256 over
    length-prefixed root, server slot (`local` or `ssh:<host id>`), destination digest, file path and
    the project's generation.
  - The value is `{"v":2,"rev":n,"wid":"…","vars":"…"}`; `wid` is a random write identity, recorded
    in the index entry too.
  - On Linux only the Secret Service is used (`SsCredential`). With no session bus it counts as
    unavailable, and the kernel keyring is never used for run variables. AI keys and database
    passwords stay on the kernel keyring (`keep_default_store`, unchanged).
- **The index** (`run-env-index.json` plus `.bak`, 0600 on Unix, in the local, non-roaming app data
  folder; a record left in the roaming folder by an earlier build moves there once) records names, states and revisions,
  generations, epochs, tombstones, orphans (writes that may or may not have happened), forget
  operations and the per-path records for old shared settings. It holds no values.
  - Every change runs under an in-process mutex plus an exclusive `File::lock` on
    `run-env-index.lock`, on a fresh read of both files.
  - Every change is written durably: temp file, fsync, rename, folder fsync (not on Windows), readback;
    main file, then backup.
  - Each record has a revision: a lineage (its identity), a sequence number
    (`max(previous + 1, clock in ms, floor + 1)`, so it never goes back), a checksum and the lineages it
    replaced. The checksum (`c1:` prefix) is SHA-256 over a canonical form of the parsed JSON value:
    every object's keys sorted, compact, numbers and strings as serde_json writes them, with only the
    top-level `sum` left out. It doesn't depend on this build's struct layout, so a record from a
    newer or older build (unknown or retired fields) verifies. Records written by earlier builds
    (no prefix) are verified over their own bytes with the checksum emptied. Unknown fields are kept
    on every record object, written back unchanged and combined when copies are merged; an object
    that Still deletes or replaces takes its unknown fields with it. A wrong checksum in either
    format is still `index-damaged`, and damaged main/backup handling is unchanged (F2). Recovery within one lineage picks the valid copy with the higher sequence number; a newer
    backup wins over an older main file; equal numbers with different contents are merged, never
    dropping an active forget operation or a tombstone. Two lineages are accepted only when one lists
    the other as replaced (in either file order); otherwise the record fails closed
    (`index-lineage-conflict`). A replaced lineage is never accepted again.
  - Write outcomes: not written (nothing changed), committed, or unknown (resolved by re-reading the
    main file; `index-outcome-unknown` if that can't decide). A failed backup write counts as committed
    with a notice; the backup is repaired later from the main file's bytes.
- **Credentials.**
  - Every write: `pending` recorded first, then write, exact readback, then `committed` (L1).
  - A store that refuses a save gives a session-only value, recorded durably as such.
  - After a restart, a session-only entry gives `session-ended`; it never falls back to an older stored
    copy.
  - A stored copy older than the index's revision gives `stale` (L3). A copy whose write identity is not
    the one the index recorded is never adopted: it is `unreadable` ("written by an operation Still
    can't vouch for"). An entry marked `contested` (a record replaced while the write may have been in
    flight) is read only inside its name's stripe, after re-validating it under the index locks.
  - An entry that doesn't parse, or is ambiguous (several Secret Service items), is `unreadable`. It can
    be replaced or deleted only with a confirmation token describing what is stored now. For an
    ambiguous entry, every exact match is deleted first and the deletion is checked (M3, D5).
  - Saves are compare-and-swap on the revision the dialog loaded.
- **Launch tickets** (`run_env/launch.rs`).
  - `run_env_resolve` evaluates the file under the lock and stores the variables in a single-use ticket
    in this process's memory: 16 fixed slots, 15 s lifetime. The page gets only a token (slot plus a
    32-byte nonce, compared in constant time).
  - The six launch commands (`run_file`, `container_run`, `ssh_run`, `debug_start`,
    `ssh_debug_start`, `profile_start`) take only `env_token` and `legacy_proof`. Each redeems the
    ticket itself; the ticket is consumed first, whatever happens next. Redemption then checks, in
    order:
    1. **The binding:** project, file, operation and debugger or profile mode (derived by Rust from the
       command), target, and the `.env` setting re-read from Rust's own config store.
    2. **The destination or daemon:** the SSH destination from `ssh -G`, or the Docker daemon identity.
    3. **Freshness:** the credential re-read and compared by SHA-256 (or the session value, or the
       plain-text proof).
    4. **The index stamp.**
  - The result is a launch permit.
- **Every process that receives run variables starts through the permit** (`Job::spawn_child`). That
  includes Java's compile and run, jdb, Docker exec and SSH. The permit re-checks the shared index
  under the shared lock, refuses if a forget is active, and spawns while holding the lock. A refused or
  expired permit (120 s) is dropped.
- **Destinations.**
  - **SSH launches** are bound to the `ssh -G` destination (user, hostname, port, proxy jump, proxy
    command, host key alias; D2). They are launched with those values pinned as `-o` options (D3).
  - **A changed destination** gives `destination-changed`. The person can copy the variables to the
    new destination (verified before the old copy is deleted), start fresh, or delete them (M5).
  - **Dev-container launches:** the daemon the person's own environment reaches must have the same
    engine id as the daemon reached with an explicit `--host`/`--context` pin. The launch uses that pin
    with `DOCKER_HOST` and `DOCKER_CONTEXT` removed. The context's metadata files and the full
    container id are part of the binding.
- **Old shared settings (M6).** Each path has a record in Rust with a salted tag:
  `SHA-256(salt ‖ enc(args) ‖ enc(env))`, the same function in the page, checked against shared vectors.
  - Registration is persisted durably even when the evaluation that saw the data is blocked.
  - Every claim, decline and deletion is an explicit, compare-and-swap decision for one path, after
    warnings W1 and W2. Those warnings say the old format shared settings by folder path, didn't record
    which project they were for, and that Still can't tell.
  - A claim moves the variables into the project's credential (verified) before the page may remove
    the path. A delete records its outcome before removal. A path never has neither data nor a durable
    record.
  - A claim made while the store is unavailable needs explicit consent and stays plain text owned by
    that project (`claimed-local`). Each launch of it needs a proof that the old value is unchanged.
    It moves into the store as soon as it can.
  - Conflicts from index merges block until an explicit, safe choice. Changed data needs an explicit
    new round. Interrupted operations resume. Unfinished claims can be cancelled only while the data is
    still there, and their partial credential is deleted under its own generation only.
- **Forget (M4).** Rust's first durable step (R-1, `requested`) is the linearisation point:
  - from R-1 no resolution, redemption or spawn for that project succeeds, in any Still process;
  - operations are `remove` or `delete`, processed one at a time in `(time, id)` order;
  - Home's Delete (first attempt): request → move the folder to the trash → report the folder outcome →
    isolate → clean up → confirm. Isolation of a first-attempt delete is refused (`trash-first`) until
    its folder was reported trashed or found gone, unless performed for a joiner that is a retry or has
    its folder trashed or gone, or the person explicitly overrides. A failed trash is reported and the
    request cancelled. A retry: request → isolate → trash → report → confirm;
  - isolation (R-2) rotates the generation and epoch and tombstones every credential (or records that a
    later rotation already superseded it), and aborts a running rebind;
  - the page then removes its own data, and Rust settles the operation only after the page confirms;
    the settlement lists the joiners it covered (`done-via`) and is kept;
  - a new request joins an operation only while that operation is still `requested`; otherwise it is
    queued; cancelling (only while `requested`) promotes its joiners;
  - a delete's folder outcome (`pending`, `trashed`, `notTrashed`, `gone`) is monotonic and separate
    from the variables. Folder checks run off the locks (single flight, at most 4, 3 s timeout, stuck
    paths quarantined); a conclusive absence records `gone`, which is never described as trashed. The
    person can keep the folder or stop the checks; the page polls the attention list (2 s / 15 s, with
    back-off) and refreshes on Rust's `run-env-forget-changed` event;
  - start-up reconciliation finishes operations known to Rust or to the page;
  - credentials that can't be deleted yet stay as tombstones and are retried; no new project at that
    path can reach them.
- **Index loss (C3).**
  - Both files missing with page evidence of earlier use → `index-lost`, which blocks until the person
    continues without saved variables.
  - Both damaged → `index-damaged`; the files are kept aside if a new record is started.
  - Older than the page's high-water keys → `index-regressed`. Each window keeps its own key (lineage,
    highest sequence seen, retired lineages); a record from a retired lineage is regressed, an unrelated
    one is a lineage conflict. The person chooses against the state they saw (a basis hash, under the
    locks): starting a new record or using a listed one writes a successor that names the replaced
    lineages and carries their safety state (tombstones, settlements, active operations — never entries;
    their unfinished names become orphans for the sweep). A stale basis writes nothing.
  - Per-file `missing` is reported only for entries a surviving index lists.
- **Concurrency (plan revisions 1–9).**
  - **Rule W.** Every credential-store mutation (`set`, `delete`, `delete_all`) runs inside its name's
    stripe (256 stripes: an in-process mutex plus an exclusive lock on `run-env-locks/stripe-XX.lock`,
    folder 0700), after its authority is verified under the index locks inside the stripe, and with the
    index locks released. The runtime's store enforces this in every build: a mutation without the
    stripe and verification for that exact name, or under the index lock, is refused. Lock order:
    leases → one stripe → index mutex → index file lock. A stripe not obtained within 5 s gives
    `credential-busy`.
  - **`delete_all`** affects only Secret Service items whose `username` attribute is the name (the
    search is by service and username, plus target; the keyring-v1 fallback by service and username),
    so its one stripe covers every item it can touch. Elsewhere it is `delete(name)`.
  - **Liveness.** Each process holds a lock on `run-env-instances/<id>.lock`; durable operation records
    (rebind attempts, sweep reservations) are taken over only when their owner instance is dead, or the
    owner is this process and the operation is no longer running.
  - **Rebind (B1)** stages copies under attempt-unique names, re-verifies the attempt per name inside
    the stripe, re-checks the destination, epoch and generation before committing, and otherwise rolls
    back (staged names tombstoned, the old values still usable at the old destination only).
  - **Sweep (B2)** runs in the background: it reserves names, deletes each inside its stripe after
    re-verifying the reservation, and finalises only names it still owns. It is skipped while the store
    is locked (checked without a prompt) and backs off for 10 minutes after the store is unavailable.
    A writer meeting a reservation gets `cleanup-in-progress`; a tombstoned name blocks writers with
    `deletion-pending` until it is swept.
  - **N3.** A ticket resolved for a file with no variables is refused once variables exist.
  - **N6.** The dialog's text is held as a secret until it is serialised.
  - **D4.** Launches that carry variables share an SSH connection only through a destination-specific
    socket (`%C-<12 hex of the destination digest>`) in a private folder (0700, owned, not a symbolic
    link); when the path would exceed 100 bytes they open their own connection
    (`ControlMaster=no`, `ControlPath=none`). Windows has no connection sharing.
- **Fixes after the independent review of revision 9** (defects D1–D9; not committed).
  - **Pending writes have an owner** (process instance and operation; the lease exists before the
    entry). Nobody resolves or replaces a live writer's pending entry: readers wait briefly and then
    report `write-in-progress`; saves and claims refuse. A stopped writer's entry is resolved only
    inside the name's stripe, after re-reading and validating it, and the stripe is held until the
    outcome is recorded. Writers also hold their stripe through phase C; a writer whose entry has
    gone orphans the name in the same write. Migration of claimed plain text checks ownership on
    success and failure (D1, D8).
  - **Rebind copies only values Still can vouch for**: each item records the source entry's write
    identity and revision, the stored value must match both exactly (an older copy is `stale`, any
    other is refused), and contested entries or running writes stop the rebind. Nothing unverified
    gets a fresh identity (D2).
  - **A legacy claim's phase C re-checks** lineage, epoch and generation, active forgets, its own
    entry and the exact `Claiming` operation and target. Otherwise the record is left as it is and
    the written value orphaned (D4). A forget clears a legacy record's target so its credential is
    swept, and only a claim or migration still writing keeps a target alive (D9).
  - **Choosing a record never moves or loses the old ones first**: both files are copied aside
    durably (`run-env-index.replaced-*`), the successor is written, the copies are removed only if
    nothing was written, and an unresolved write puts the original main file back. Set-aside
    records are sources of safety state for later choices, count as evidence of earlier use, and
    are offered as choices (D5).
  - **Retention of credentials from replaced records (D7).** Unfinished writes from a replaced
    record (pending, session-only, tombstoned, orphaned names) are orphaned and swept. Committed
    credentials that only a replaced record refers to are retained: their lineage is retired, so no
    project can use them, and the record stays a choice the next time Still asks the person to
    choose. They are deleted only when the person chooses "Delete them" in the banner that lists
    them; the set-aside files are then renamed `discarded-*`. A name committed in any source record
    is never orphaned because another record lists it. The dialog text says exactly this.
  - **Folder deletion (D3, D6)**: moving the folder and reporting it are separate. A failed move
    cancels (nothing lost); once moved, the forget is never cancelled: the report is retried,
    remembered by the page and made again by reconciliation, which now also runs when the attention
    list refreshes. The attention banner offers only actions Rust accepts: Try again (not for a
    queued operation), Cancel (only an operation's own, still `requested`), Forget variables anyway
    (only the head first-attempt delete, after a confirmation), and the folder decisions. A
    cancelled delete never asks about its folder.
  - **Test harness**: Rule W refusals are reported to the test store before the refusal (they fail
    the test unless it expects them). Each fix was checked by re-introducing the defect: every
    re-introduced defect makes its test fail.
  - **A moved folder's forget is never cancelled (F1).** Once the folder is recorded as trashed or
    gone, `forget_cancel` refuses (`cancel-not-allowed`), a merge never lets a cancellation win over
    a moved folder (the operation is kept or reopened at the current epoch), and the attention
    banner offers neither Cancel nor the override: it says the folder was moved and forgetting
    hasn't finished yet. Cancel still works while the outcome is unknown or the folder wasn't moved.
    A move the page made but couldn't report counts the same on the page: no Cancel or override,
    the "moved" wording, and the cancel action re-sends the report and never sends the cancel
    (D-A). Rust also checks the folder afresh (never a cached result) before accepting a cancel or
    a "not moved" report for a local delete: a conclusive absence records `gone`, so a move that
    failed after the folder went can't be reported as "not moved" into a cancellable forget (T1).
    A check that can't answer leaves the outcome unknown, and Cancel stays available then.
  - **A forget a diverged copy never saw (T2, M2).** When copies merge and the copy with the
    higher epoch (whose entries survive) lacks a forget the other copy holds (requested, isolated
    or finished), or a chosen record lacks one another record holds, that forget is made active
    again at the surviving record's epoch, so its isolation rotates that generation (it can never
    count as superseded or as already isolated by the other copy). If the surviving record holds
    entries for the project, they may be newer than the forget, so they are not deleted: the
    project is blocked at once (no evaluation, launch or save, as for any active forget), and the
    forget is isolated only on the person's decision ("Forget them" in the attention banner, after
    a confirmation that says some variables may have been saved later and can't be recovered) or a
    new forget the person requests for that project. Automatic reconciliation never isolates it,
    and it can't be cancelled (that would make variables the forget never covered usable again).
    "Something to protect" means the surviving record holds an entry the other copy didn't know
    (missing there, or another write identity) or a staged rebind it doesn't share. Unseen forgets
    are found in both directions when the copies have the same epoch and generation, since both
    copies' entries survive then (F-2). A request the surviving record never saw whose target it
    already settled becomes a forget of its own, so it can't be settled as covered by a forget that
    never listed it (F-1; merges, record choice and contribution alike). With nothing to protect,
    nothing waits for the person, and a forget already isolated is left as it is and completes on
    its own (F-3). Only a forget the person asks for ("Remove all", "Delete project") decides a
    waiting forget; New Project's automatic cleanup of its path joins it but never decides it, and
    says so (F-4).
  - **Same epoch, different generations (G-1).** A rebind changes a project's generation without
    changing its epoch. When the record files are replaced with an older copy than the running
    process has already seen (a rollback), the newer copy is authoritative: its generations and
    entries are kept, and the older copy only adds safety state (a forget it holds that the newer
    copy never saw still waits for the person). When two copies genuinely diverged that way (one
    rebound, the other kept saving), neither set of variables is usable and neither is deleted:
    both are held, unusable and never swept, listed in the retained-credentials banner until the
    person chooses "Delete them" or forgets the project; the project continues in a new
    generation, and differing destinations still require a rebind. Every live entry of either
    copy is held, even one the other copy tombstoned: at the same epoch a tombstone comes from a
    rebind or a cleanup, never from a forget, so a newer save of the same file is kept (K-1). A
    held name is never tombstoned by a merge, and a rollback never applies the older copy's
    tombstones, orphans or inherited orphans to a name the newer copy holds (K-2). Forgetting the
    project deletes its held variables whichever way the forget is isolated (rotated, override,
    superseded) and when it is confirmed, including an operation isolated as covered by an
    earlier one (K-3). The banner says these sets can't be restored for use (enter them again),
    and that "Delete them" deletes every retained set, across projects and set-aside records
    (K-4), and that set-aside records stop being choices when they are deleted (N-3). Only the
    person's own forget deletes held variables: forgets record whether they are explicit ("Remove
    all", "Delete project", a request of theirs that joined, or the override), and New Project's
    automatic cleanup or a reconciliation re-request leaves held variables stored and listed
    (N-1). The page remembers with each of its pending forgets whether the person asked for it,
    so when Rust no longer has the operation (its record was replaced) the re-request keeps that.
    The page only remembers a forget once Rust has accepted it and it has moved the folder to the
    trash, been queued, or been isolated; from then on an interrupted "Remove all" stays explicit
    when reconciliation re-requests it. A request the page never remembered (for example one whose
    isolation failed with an error the person was shown) is not replayed if Rust also loses it. An
    automatic cleanup stays automatic, and a pending record without the flag is re-requested as
    automatic (PF-1). A sweep checks just before each deletion that the name is still marked for deletion and
    not held, and a merge drops sweep reservations for names it holds (N-2).
  - **Residual (T-1): rollback detection.** Every write gets a sequence number higher than both
    the highest this process has seen and the high-water evidence, and at least the current time
    in milliseconds. That evidence is kept by the page in its local storage and passed to Rust
    when the record is opened, so it survives restarts but not a cleared or restored webview
    storage. *While a process is running*, files that come back with a lower sequence number than
    it has already seen are treated as a rollback: its newer copy stays authoritative and the older
    copy only adds safety state. *After a restart*, there is no in-memory copy: an older record is
    only recognised as older than expected if the page's evidence survived (Still then asks the
    person); if the evidence was lost too (restored together with the record, or cleared), the
    older record is simply used, and anything written after it is not reachable from it. A
    genuinely newer copy with a lower number (synced from another machine, or written after the
    evidence was lost) is treated as a rollback by a running process: its forgets still apply,
    but its variables become unreachable and are not listed for deletion.
  - **Late writes (P1).** A store call that timed out, or whose process stopped, can still be
    processed by the provider after its stripe was released. Every change now watches a name a write
    may still be on its way to (a pending or session-only entry, a staged rebind name, a claim or
    migration target) when it stops being live, whichever path removed it (a stopped writer's entry
    resolved on an empty store, which also orphans the name; a forget; a rollback; an interrupted
    claim). Merges, normalisation, successor records (a record choice, a new record) and a
    process's contribution of its older copy also watch every such name from any source copy that
    isn't live in the result (D-B), since those steps run before a change's own comparison. The
    watch (`late_watch`, name → wall-clock time) is durable, merged (latest time), carried into
    successor records, never cleared because a record stops referring to the name, and swept even
    when no other set lists the name. A write another writer took over under the same name (a new
    save over a stopped writer's pending or session-only entry, or a merge keeping the other copy's
    entry) is watched too, since the old write can still land after the new one (M1). A deletion
    settles a watched name only if it started at least 15 minutes after the watch and found the
    name empty; until then the name stays tracked and later passes delete it again. A late value is
    never usable, because no entry names it. The window does not prove a write can no longer
    arrive: a write that arrives after the watch was settled (more than 15 minutes late, or after
    the settling deletion's empty read) leaves an orphan in the OS credential store. Still never
    uses it (no entry names it, and forgotten projects have a new generation), but other programs
    with access to that store could read it until it is deleted by hand or overwritten. On Linux, a
    write the Secret Service holds behind an unlock prompt can complete whenever the person
    unlocks, so this is plausible there; no ordering between requests is assumed for any Secret
    Service provider. Residual risk, by provider: a write that a provider
    holds back for longer than the window, or a wall clock moved forward by more than the window,
    isn't covered. On Linux Secret Service, D-Bus calls time out after 2 s on the client while the
    daemon may still process the request; Still calls Windows Credential Manager and macOS
    Keychain synchronously (no timeout wrapper), so there a late completion would need the process
    to stop mid-call; this is from reading the code, not from a runtime test on those systems. Passes run when maintenance is
    requested (startup, launches, saves), not on a timer, so a watched name is deleted by the next
    such pass after the window.
  - **Potential issues P1–P7**: late store completion after a client timeout (now watched; see
    above); the sweep re-checks that the store isn't locked before every call (mitigated); a deleted
    folder keeps its identity for the canonical path every caller passes (mitigated, tested);
    "use the stored copy" adopts only the exact value shown (fixed); a hung live process can hold a
    stripe or reservation until it exits, giving `credential-busy` or `cleanup-in-progress`
    (accepted, bounded waits); the credential-name derivation is pinned by a test (mitigated); a
    lineage beyond the predecessor limit fails closed as unrelated (verified).
- **Secrets in memory** (checked against the locked `zeroize` 1.9.2 source).
  - Variable values, ticket nonces, digests and stamps live in `SecretBytes`. On drop:
    1. its initialised bytes are overwritten with zeroes in place, keeping the length, while the
       allocation is still owned. `<[u8]>::zeroize` is a fill followed by an assembly optimisation
       barrier on x86-64, AArch64 and the other listed targets, and volatile writes elsewhere;
    2. test builds read the same bytes through a borrowed slice;
    3. `Vec::zeroize` zeroes the spare capacity (`len..capacity`, with `write_bytes` plus the barrier),
       zeroes the elements again, and sets the length to 0. The capacity is not shrunk;
    4. the allocation is freed when the field is dropped.
  - So the whole current allocation (initialised bytes and spare capacity) is zeroed before release.
    Not covered: copies that earlier reallocations left behind before a buffer became a
    `SecretBytes`. zeroize documents this limit itself.
  - Still-owned intermediate copies are also zeroed or avoided:
    - the stored-value JSON is serialised into one buffer sized for the worst case, with no
      reallocation and no `serde_json::Value` copy;
    - old shared settings received over IPC (`LegacyIn`) are zeroed on drop;
    - the `.env` text is held as a secret while it is parsed;
    - the SSH command line and any `-e NAME=value` strings for Docker are built at their final size in
      `Zeroizing` buffers, and the SSH argument list is zeroed after use.
    - Debug assertions, exercised by tests, check that those buffers never reallocate.
  - Tests observe the bytes through a borrowed slice inside `Drop`, before the release, never through a
    pointer. Spare capacity can't be observed that way, so its zeroing rests on the zeroize source.
    `Debug` output of secret-bearing types is redacted.
  - New direct dependency: `zeroize = "1.9"`, which resolves to the already-locked 1.9.2.
- **Dependencies.** keyring now also has its `sync-secret-service` and `crypto-rust` features (the Linux
  Secret Service backend, with pure-Rust session encryption). `Cargo.lock` gains 54 package versions.
  The audit (cargo-audit 0.23.0, RustSec database at `9afcb87`, 2026-12-03) found:
  - **Compiled and linked on Linux (14):**
    - `dbus-secret-service` 4.2.0;
    - RustCrypto `aes` 0.8.4, `cbc` 0.1.2, `cipher` 0.4.4, `inout` 0.1.4, `block-padding` 0.3.3,
      `hkdf` 0.12.4 and `hmac` 0.12.1;
    - `num` 0.4.3 with `num-bigint`, `num-complex`, `num-integer`, `num-iter` and `num-rational`.
    - All are MIT OR Apache-2.0, with no RustSec advisory.
    - `dbus` 0.9.12 and `libdbus-sys` (system libdbus) were already linked through `tao`.
    - Not compiled on Windows or macOS.
  - **In `Cargo.lock` only, never compiled (40):** `zbus` 4.4.0, `secret-service` 4.0.0, `zvariant`,
    the `async-*` crates and others. Cargo records them because keyring's `crypto-rust` feature names
    `secret-service?/crypto-rust`, a weak dependency that isn't enabled.
    - `cargo tree --target all` lists none of them, and the build produces no artifacts for them.
    - Three carry "unmaintained" notices: `zbus_names` RUSTSEC-2026-0371, `zvariant` RUSTSEC-2026-0370
      and `zvariant_derive` RUSTSEC-2026-0372. They don't affect the binary.
  - **Unchanged from `f74ee5f`, not from Step 6:**
    - vulnerabilities in `cookie` 0.18.2 (RUSTSEC-2026-0594) and `url` 2.5.8 (RUSTSEC-2026-0592);
    - warnings for `chrono`, `proc-macro-error`, `glib` and the yanked `pin-project-lite`.
  - Test-only: `dbus-secret-service` is also a Linux dev-dependency, for the real Secret Service
    edge-case tests. It adds no package.
- **The page** (`src/runEnv.ts`, `RunConfig.tsx`, `Ide.tsx`, `bridge.ts`, `Home.tsx`, `App.tsx`).
  - Program arguments are kept under v2 keys, separate for local and remote projects.
  - Run, debug and profile go through one function, `launchWithEnv`: it resolves a ticket right before
    the launch and passes only the token (plus, for plain text, a proof read from local storage
    immediately before the invoke). It retries once only for `ticket-missing`, `ticket-expired` or
    `settings-changed`.
  - The dialog shows every blocking state with its explicit ways out, and has "Remove all saved
    variables". The browser preview keeps variables in the tab's memory only.

**Tested facts**

- None yet: nothing is committed and no CI run has executed these tests or the new CI steps.

**Local results** (Linux development container; not CI evidence)

- **`cargo test --locked`, as root, no session bus** (final run): cargo reports 203 passed, 0 failed.
  Seven returned early and printed SKIPPED, so they are **not** counted as executed (196 executed):
  - the five real-store tests (no store);
  - two existing root-only checks.
- **The same test binary, non-root (`stilluser`), no session bus:** 203 reported, 0 failed, 7 SKIPPED
  and not counted (196 executed): the five real-store tests, plus the existing capability and setuid
  checks.
- **The CI credential step's Linux command** (throwaway unlocked GNOME Keyring on a private bus, no
  display, `STILL_REQUIRE_REAL_STORE=1`): 103 passed, 0 skipped, all five required EVIDENCE lines, no
  marker in the log. The two Secret Service edge-case tests also passed in five further fresh-keyring
  repetitions.
- **An existing local-history test failed intermittently**
  (`quarantine::tests::history_keeps_ordinary_files_privately_with_meta`: `left: 1, right: 2` at its
  version count). This is a **pre-existing production bug, not caused by Step 6**:
  - `history.rs` names each version `"{now_ms()}.txt"`, and `quarantine::write_private` opens it with
    create-and-truncate, so a second save to the same history folder in the same millisecond
    overwrites the first version;
  - the test saves two paths that share a folder (`src/app.py` and `src~app.py`) back to back;
  - run alone 400 times, it failed 33 times, always with that signature;
  - a temporary experiment (removed afterwards) saved one path twice back to back: 251 of 300 lost
    the first version, while both saves reported a kept copy;
  - the history code is byte-identical to `f74ee5f`.
  - It is not fixed here; a separate change is proposed.
- **What the run-variable tests cover:**
  - naming;
  - L1 and lost responses;
  - session-only values and session-ended;
  - compare-and-swap;
  - stale and unreadable entries;
  - ambiguous replacement;
  - forget phases, joins, cancel and crash recovery;
  - destination change and rebind;
  - the index: fault injection at every write step, recovery from each file state including a newer
    backup and same-sequence disagreement, regression, loss, the lock, 40 concurrent changes;
  - merge rules;
  - old-settings registration races, claims, deletes, cancel, plain-text claims and migration,
    conflicts;
  - tickets: binding, freshness, expiry, 8-thread single use, eviction, release;
  - permits refused after R-1 across simulated processes (deterministic interleavings and a threaded
    race);
  - zeroing observed for every secret label;
  - Docker identity with a stub `docker` (context, `DOCKER_HOST`, engine id, endpoint edits, full id);
  - shared tag vectors;
  - positive static checks of all six launch commands and every spawn path.
- **`npm run test:run-env`:** 16/16. `npm run build` passes. `test:agent` 35/35, `test:sensitive` 79/79.
- **Desktop app (`simstep6v2`), real app under tauri-driver:**
  - **Throwaway unlocked GNOME Keyring: 28/28.** Local run, run after restart, debug and profile;
    old-settings claim with W1; dev container; SSH run and SSH debug (destination pinned); local/remote
    separation at the same path; project deletion removing exactly its credential.
  - **No credential store: 15/15.** Session-only with warning; session-ended after restart; plain-text
    claim with explicit consent and proof; changed old value blocked.
  - The child program prints a hash of what it received, never the value.
  - No marker appears in the tauri-driver logs, the index files, or any file of the app data folder
    outside WebKit's local storage database.
- **Bugs found and fixed by these tests during the implementation:**
  - a refused claim's rollback was lost inside a failing transaction;
  - a never-written credential name blocked its file;
  - unparseable stored values could be overwritten without confirmation;
  - a resolution that began before a forget's R-1 could take its stamp after it (now gated again under
    the lock, and permits refuse whenever a forget is active);
  - registration was discarded when the evaluation that saw the data was blocked;
  - `ssh -G` got malformed arguments.
- **Full desktop regression** (29 existing sims plus the end-to-end test, against the Step 6 binary):
  - The end-to-end test passed 45/45, and 25 of the 29 sims passed in full.
  - `simfourth` passed 30/30 this time, including the database-login check that failed in earlier
    runs.
  - Known environmental failures:
    - `simtwostep` 1/3: a PAM module is missing in this container;
    - `simstep1` 4/7: the existing kernel-keyring first-save failure for AI keys, which Step 6 doesn't
      change.
  - Two sims failed once and passed on rerun:
    - `simround`: 8/10 when it aborted at its local-history step; 24/24 in each of two reruns.
    - `simstep4b`: aborted after 4 of 17 checks when the WebDriver session ended without a reply;
      17/17 in each of two reruns.
- **Investigation of the `simround` and `simstep4b` failures:**
  - **Six clean repetitions of each:**
    - `simround` failed in runs 1 and 2 (5/7 at "ruff warns…", then 2/4 at "a new test file…",
      both with `missing .cm-content`) and passed 24/24 in runs 3–6;
    - `simstep4b` failed in run 1 (14/16 at "C: restored as an ordinary tab", the editor element was
      null) and passed 17/17 in runs 2–6.
  - **Cause, confirmed:** the sims load the page from the Vite dev server, which watches the whole
    worktree and reloads the page on any file change.
    - Vite's log shows reloads exactly inside the failing runs, from files being formatted and edited
      at the time: 16:56:53–16:57:05 for `simround` run 1, 16:58:41 at the end of `simstep4b` run 1,
      and 16:58:56–16:59:05 for `simround` run 2. There were none during the passing runs.
  - **Controls:**
    - three runs of each under pure CPU load (one busy loop per core) all passed, so load alone isn't
      the cause;
    - three runs of each while a loop touched `main.rs` and rebuilt all failed;
    - a single `touch` of `SECURITY-REMEDIATION.md` 25 s into a run, with nothing else running,
      failed both: `simround` 6/8 and `simstep4b` 15/17, with Vite logging a page reload at that
      second.
  - **Classification:** a test-harness artefact (dev server plus concurrent edits). A packaged app
    has no dev server.
  - **The original regression failures:** that run's Vite log was lost when the container restarted.
    The `SECURITY-REMEDIATION.md` edits made during it make the same cause likely for `simround`, but
    **not confirmed**. `simstep4b`'s "Session terminated without a reply" (the WebDriver session
    dying) isn't explained by a page reload and stays **unexplained**.

**Validation pass** (Linux development container; not CI evidence)

- **Real Linux Secret Service** (throwaway GNOME Keyring on a private bus, no display, so no prompt
  can appear):
  - **Two matching items:** a second item with identical attributes was created in the session
    collection, so it was a real duplicate.
    - Reads gave `unreadable` (ambiguous), with no ticket.
    - Replacing without the confirmation token, or with a wrong token, was refused and both items
      were kept.
    - With the token, every match was deleted, the deletion was checked, and exactly one item with
      the new value remained.
    - `delete_all` then removed a fresh duplicate pair completely.
  - **Locked collection:** the login collection was locked through the Secret Service API.
    - Reads gave `unavailable`, never empty.
    - Evaluation was blocked, with no ticket and no fallback to anything older.
    - A save became session-only and didn't unlock the collection.
    - After the collection was unlocked again (by replacing the daemon with `--unlock`), the stored
      value was byte-identical to the one before.
  - Both tests passed and printed EVIDENCE. CI now requires both on Linux.
- **Two real Still processes** (two still-ide processes sharing HOME, profile, index and keyring,
  driven by two tauri-driver instances): 16 checks passed (`sims6x`).
  - B resolved A's saved variables.
  - After B's R-1, A was refused for each of these:
    - redeeming a ticket it resolved before R-1 (`forget-pending`);
    - resolving again;
    - starting a run from the Run button.
  - A child that A started before R-1 kept running with its variable (150 of 150 heartbeats). This is
    the documented limitation.
  - With R-1 committed while javac (Java's first spawn, through the permit) was running, javac
    finished (`bin/Slow.class` was written). Java's second spawn was then refused: `$ java -cp bin Slow`
    was followed by "Not started: RUNENV:forget-pending", and no run line appeared.
  - An earlier attempt in which R-1 landed before javac started showed the first spawn refused the
    same way.
  - After B cancelled, A ran normally again.
- **Final desktop runs on the final binary:** `simstep6v2` 28/28 with a throwaway keyring and 15/15
  with no store; `sims6x` 25/25.
  - The first final keyring run gave 27/29: its dev-container check failed because the Docker daemon
    wasn't running after a container restart (`docker info` couldn't reach the socket).
  - With dockerd started, the rerun passed 28/28, including the dev-container run.
- **SSH destination change in the desktop app:** 9 checks passed (`sims6x`).
  - A ticket was resolved for `stilluser@127.0.0.1`. `~/.ssh/config` was then changed to send that
    host to `127.0.0.2`, and `ssh_run` was called with the ticket from the page.
    - It was refused (destination check at redemption), and nothing ran.
  - The Run button then stopped with "now connects to …".
  - The dialog showed old and new destinations with the three choices. "Use them for the new
    destination" (confirmed) rebound the variables, after which the run on 127.0.0.2 received them
    and resolution was clean.
  - The change between resolution and launch was made by calling the commands from the page, not by
    pausing the Run button between its two calls.

**What could only be compiled, or wasn't run**

- **Windows:** at the time of this step, `cargo check --target x86_64-pc-windows-gnu --all-targets`
  and `--tests` compiled, and no Windows test ran (including the Credential Manager oversize test):
  no Windows runner was available without pushing, and pushing wasn't allowed. Since then (on the
  Step 9 branch) Step 6's Windows tests, including
  `windows_oversize_values_are_refused_by_the_credential_manager`, have run as part of the
  developer's full Windows `cargo test` runs (run by hand and reported; not CI): 380 passed at
  `157db04`, 381 with the cancellation-race fix, 0 failed, with only the 2 helper tests (not these)
  ignored. **No Windows CI run.**
- **macOS:** not compiled here (the `objc2-exception-helper` build script needs Apple's toolchain).
  Nothing ran. **Unverified.**
- **Secret Service prompts on a real desktop:** keyring connects with no prompt timeout. Where a
  prompter can appear (a locked collection on a desktop session), a store call waits until the person
  answers. Only the headless case, where the prompter can't start and the call fails at once, was
  tested.

**Assumptions**

- Still's own page code reads local storage fresh when it computes the plain-text proof at launch.
  This is enforced by a static check, not by Rust, which can't read local storage.
- Still has one window (a static test fails if that changes). Separate Still processes are isolated by
  their own memory and coordinate only through the index files and the lock.

**Known limitations**

- **Copies Still can't zero:**
  - copies left by reallocations before a buffer became a `SecretBytes` (zeroize's own caveat);
  - the process builder's environment block, and `Command`'s own copies of arguments;
  - the SSH command line (`export NAME='value'` in the local `ssh` process's arguments and on the
    remote shell's command line);
  - `docker exec -e NAME=value` in Docker's arguments (visible to other users through process
    listings), only for names that would change Docker itself, such as `PATH` or `DOCKER_HOST`; the
    others go through Docker's environment (`-e NAME`);
  - the child process's memory;
  - keyring, D-Bus and OS credential-store internals;
  - Tauri IPC and serde buffers;
  - JavaScript strings (the dialog's text, the old settings);
  - WebKit's SQLite (or WebView2's LevelDB) remnants of deleted local-storage values;
  - crash dumps.
- **Another process's memory:** R-1 zeroes only the forgetting process's own tickets. Other processes'
  tickets and permits become unusable at once (through the shared index) but stay in their memory until
  expiry (tickets about 20 s; permits until refused, expired, stopped or finished) or until the process
  exits. A process that aborts doesn't zero its memory.
- **Gaps of milliseconds remain** between the final checks and SSH's own lookup (DNS and IP redirection
  are left to host-key checking), and between the Docker pin check and `docker exec`. A process started
  before R-1 keeps running.
- **Index loss:** after the index is lost (both files) or a new record is started, earlier credentials
  are unreachable, not absent. Still can't list, use or delete them. If app data and local storage are
  both cleared, Still can't tell this apart from a fresh install. A rollback of the index files and the
  page's storage together isn't detected.
- **The advisory lock** binds only current Still instances; network file systems may not honour it.
- **Old shared settings** can still be claimed for the wrong project if the person confirms W1 for it.
- **Podman and other engines** that don't report a Docker engine id are blocked (`container-unknown`).
- **`ssh -G`** runs the person's `Match exec` commands; that output format is required, otherwise the
  result is `destination-unknown`.
- **Out of scope:** the test runner gets only the project's `.env` file, never run variables. Other
  per-root page keys (breakpoints, sessions) are still shared between local and remote projects at the
  same path. AI keys and database passwords on Linux stay on the kernel keyring, with its first-save
  failure.
- **The `simfourth` database-login failure** was seen during the first implementation's regression and
  also happened on pristine `f74ee5f`. It didn't happen in the final regression. Its cause is unknown;
  it looks intermittent.

---

## Step 7: SSH helper token and safe exit clean-up (branch `security/step7-ssh-token`; no CI run yet)

**Findings (audit at `39bb686`)**

- When a server asks for a password or code, OpenSSH runs Still itself as its askpass helper. The
  helper sends the prompt and a token to a listener on `127.0.0.1` and prints the answer. For a
  password prompt Still answers by itself with the password saved this session, so anyone holding
  the token and a host id could get that password without anything appearing on screen.
- The token came from the standard library's hash function (fed with the process id and the time).
  It is seeded with a secret random key, so there is no evidence it was practically guessable, but its
  strength rested on a standard-library detail rather than on a secure random source.
- The token was compared with `!=` (not constant-time).
- The listener started one thread per connection with no limit, and read each request with
  `read_line` without a timeout or a size limit. Failed tokens were not slowed down. The listener is
  reachable by every user of the machine.
- Quitting stopped terminals, jobs, language servers, notebooks and port forwards, but not the
  per-server SSH connections. They ended only because their input pipe closed with the process.
- On Windows, installing an update ends the process with `std::process::exit(0)` from the updater
  plugin, so the quit handler never runs on that path.
- If the listener couldn't start, SSH commands ran without Still's prompt handling.

**What is implemented** (`src-tauri/src/ssh.rs` unless stated)

- **Token:** 32 bytes from `ring::rand::SystemRandom` (the operating system's secure random source,
  through `getrandom`), as 64 lowercase hex characters. If randomness isn't available there is no
  weaker fallback: prompts fail closed (below). The per-attempt id uses the same function.
- **Comparison:** constant-time with `subtle` (`ConstantTimeEq`), after a length check; the length is
  public. An empty expected token never matches. `subtle` 2.6.1 was already in `Cargo.lock` through
  rustls; it is now a direct dependency (`Cargo.toml`), with nothing new downloaded.
- **Listener limits:**
  - A request is one line of at most 8 KiB, read in pieces with the limit checked while reading. A
    line that passes the limit is refused at once, without waiting for a newline or the end of the
    stream.
  - The whole request must arrive within 5 seconds (one deadline, not per read).
  - At most 32 connections are read and checked at once. A connection beyond that gets the rejection
    reply immediately. A connection stops counting as soon as its token is accepted, so an
    authenticated prompt waiting for the person doesn't take a slot.
  - Every rejection (timeout, too long, broken JSON, missing, empty or wrong token, and every slot
    busy) gets the same reply, `{"answer":null}` and a newline, byte for byte the reply to a cancelled
    prompt, and the connection is closed. The checks after the token (refusing host-key questions,
    filling in the saved password) are unchanged.
  - Failed requests are throttled: their reply waits 250 ms, 500 ms, 1 s, then 2 s while failures
    keep coming, back to 250 ms after 30 seconds without one. A throttled connection is handed to a
    single queue thread and releases its slot first, so failures can't fill the slots for longer than
    the 5-second read limit, and they never delay a request with the right token. Up to 256
    connections can wait in the queue; beyond that the reply goes at once.
- **Per run:** the relay starts on the first login prompt of a run, with a new port and token, and
  stays for the rest of the run. Closing it (on quit, or before an update) wakes its accept loop so
  the listener is dropped; a later login starts a new relay with a new port and token.
- **Fail closed:** if the relay, Still's own path or a random attempt id isn't available, SSH still
  runs (so key and agent logins work) but with `SSH_ASKPASS_REQUIRE=force` and a helper that refuses
  every prompt (`STILL_ASKPASS_REFUSE`); no port or token is passed. OpenSSH then never asks any
  other way, so a login that needs a password or code fails with "Still couldn't start its sign-in
  prompt…". This applies to interactive SSH terminals too.
- **Exit clean-up:**
  - Every ssh process Still starts for a server connection or a one-off command is listed with its
    own small lock, separate from the server's connection lock. `Workers::stop_all` kills and reaps
    them without taking the connection lock, so it returns at once even while a request or a login
    prompt (up to 330 seconds) holds that lock; the interrupted request just sees the connection
    close.
  - On `RunEvent::Exit` (`main.rs`), `ssh::shut_down` refuses new ssh processes, stops the listed
    ones, clears the relays and closes the prompt relay, cancelling any prompt on screen.
  - Going Home, switching projects and the overview call none of this, so remote sessions continue
    as before. `ControlPersist=300` is unchanged.
- **Windows update path:** the page now downloads the update, then, on Windows only, calls
  `ssh_before_update`, then installs (`src/updates.ts`; `download` + `install` instead of
  `downloadAndInstall`, same behaviour otherwise). `ssh_before_update` does the same clean-up but
  still allows new connections, so if installing fails Still keeps working. On macOS and Linux the
  restart after installing runs the normal quit clean-up.

**Security properties and their limits**

- **What this protects against:** other users of the same machine (who can reach `127.0.0.1`) and
  blind guessing of the token.
- **What it doesn't:** malware running as the same user. The token travels in the environment of
  the `ssh` process and of the helper, which other processes of the same user can read (for example
  through `/proc/<pid>/environ` on Linux), and such a process can read Still's memory anyway. A
  different channel would be needed to change that; it is out of scope.
- **`SendEnv`:** an SSH configuration with `SendEnv *` (or a pattern matching `STILL_*`) would send
  `STILL_ASKPASS_TOKEN` to the server, if the server also accepts it (`AcceptEnv`). That is rare;
  the token is only useful for this run and only on `127.0.0.1` of this machine.
- **Denial of service by a local user:** another user can still occupy the 32 read slots (each for at
  most 5 seconds at a time) and so make login prompts fail while they keep doing it. This can't be
  prevented on a shared loopback port; it reveals nothing.

**Known limitations**

- On macOS and Linux the shared master connection (`ControlPersist=300`) is a separate background
  process and stays up to 300 seconds after quitting, by design.
- The Windows update path stops only Still's SSH helpers. Terminals, running jobs and the other quit
  clean-ups are still skipped there, as before (outside Step 7's scope).
- A process killed from outside (Task Manager, `kill -9`) runs no clean-up; its ssh children end when
  their input pipe closes.
- Deleting a server still leaves its connection running until quit, and the per-attempt records are
  never pruned (D5 and R4 in the audit; left out by decision).

**Tests added** (`ssh::step7_tests`, 20 tests; they use a local test listener and harmless stand-in
processes, never a server)

- Tokens: 64 lowercase hex characters, no duplicates in 10,000.
- Comparison: equal, unequal, shorter, longer, empty, and empty expected.
- The rejection reply is byte for byte the cancelled-prompt reply.
- A right token is answered at once; a wrong, empty, short or missing token, broken JSON, plain text,
  an empty line and a line closed without a newline all get the same reply and a closed connection.
- Exactly 8 KiB is accepted and one byte more refused; an endless line is refused before the read
  timeout.
- An idle connection, and one that stalls mid-line, are closed after 5 seconds.
- The throttle grows 250 ms → 500 ms → 1 s → 2 s and stays at 2 s.
- With 40 failures in flight (more than the 32 slots), a right token still gets in at once.
- 32 idle connections fill the slots, a 33rd is refused at once, and the slots come back after the
  timeout.
- Closing the gate stops the listener; each relay has its own port and token, and one relay's token
  is refused by another.
- A failed bind starts no relay; without a relay (or attempt id, or helper path) no port or token is
  passed and every prompt is refused; with one, the helper gets its port, token and attempt.
- `stop_all` returns in under 2 seconds while another thread holds the server's lock (a stand-in
  process is stopped); `shut_down` stops everything and refuses processes started afterwards;
  `stop_all` alone still allows new ones; ending a process unlists it.
- Shutting down the prompts closes the relay and cancels a waiting prompt.

**Local results** (Linux container, worktree binary; not CI evidence)

- `cargo test`: 349 passed, 0 failed, 2 ignored (the existing ignored tests); Step 7's 20 pass.
- Mutation checks, each restored afterwards: removing the throttle delay, dropping the size check,
  making `stop_all` wait for the connection locks, and keeping the slot during the throttle each make
  the matching test fail.
- `cargo check --target x86_64-pc-windows-gnu --all-targets` passes. The macOS target can't be
  checked here (its C build step needs Apple's toolchain).
- Clippy: no new warning (the one in `ssh.rs` is existing code).
- TypeScript check passes; `test:sensitive` 79/79, `test:agent` 35/35, `test:run-env` 39/39.
- Desktop sims against the local test servers (fake credentials only):
  - New `simstep7` 29/29: password login through the relay; the worker carries a 64-character hex
    token; a wrong token gets the null reply after the throttle delay, malformed and over-long input
    the same reply, and a right token is not throttled; no prompt appears from the probes; the token
    is not in the page, its local storage or the app's output; going Home keeps the same worker
    process, and coming back needs no password; `ssh_before_update` stops the worker and closes the
    relay, after which files still open over a new connection with a new port and token and the old
    token is refused; after **Quit** no worker or one-off ssh process of Still remains (one shared
    master stays, as designed) and the old relay port refuses connections.
  - Regression: `simtwostep` 10/10 (password then verification code, wrong code, terminal on the
    same connection), `simconnect` 8/8, `simstep3a` 15/15, `simremote2` 9/9, `simrdebug` 9/9.
  - Test-environment notes: this container had lost the two-step test server's PAM configuration,
    which was restored before `simtwostep` passed. Earlier sims had left Step 6 run-variable index
    files behind; they were moved aside, and `simrdebug` was run from a copy that accepts Step 6's
    resulting "record missing" banner. Neither was a Step 7 defect.

**Manual Windows runtime results** (done by hand on a Windows PC, with a local release build of
commit `e4e8372` made with `npm run tauri build -- --no-bundle`, against a password-protected SSH
server; not CI evidence)

- The Windows release build completed, and Still launched.
- Password-protected SSH sign-in through Still's own prompt worked.
- Remote files and the remote terminal worked.
- Going Home and reopening the same remote project (Connect to server, same address and folder)
  kept the session: no second password prompt.
- A normal **Quit** left no `ssh.exe` and no `still-ide.exe` helper process (Task Manager).
- Ending Still from Task Manager (force quit, so no clean-up runs) left no `ssh.exe` process either.

**Unverified**

- Windows CI: Step 7's Rust tests haven't run on Windows in CI (the Actions allowance is used up).
- macOS: no build or test has run (CI not run; the macOS target can't be checked locally).
- The Windows update path (`ssh_before_update` before the installer) during a real update.

Later, on the Step 9 branch: a Windows-only failure of the relay's connection-limit test and its fix
(commit `691ca47`). See "Step 7 relay fix for Windows" in Step 9.

---

## Step 8: Signing-key permissions (branch `security/step8-signing-key-permissions`; no CI run yet)

**Findings (audit at `5eb3d51`)**

- Still signs commits with its own SSH key, `~/.ssh/still_signing` (made by `ssh-keygen` with no
  passphrase; git uses it through `gpg.format ssh`). Still never checked or set who could read the
  private key file.
- macOS and Linux: the mode was whatever `ssh-keygen` chose (normally 0600), never checked.
- Windows: the file inherited the permissions of `%USERPROFILE%\.ssh` (typically you, SYSTEM and
  Administrators). Nothing applied or verified an access list.
- A key made by an earlier version was reused as it was and never looked at again.
- Nothing refused a symbolic link or junction in place of the key, so a permission change would
  have followed it to another file.

**Decisions** (approved before implementation)

1. If the private key can't be protected **and** independently verified, signing is not turned on
   and git's settings are not changed; Settings shows the reason. (Stricter than the roadmap's
   "warn and keep signing".)
2. Windows uses the Windows API directly: the user's SID from the process token, and the access
   list set on an open handle. No `whoami`, no `icacls`, no shell.
3. Verification checks inheritance, the single rule, full control, the owner and effective access.
4. Keys from earlier versions are checked read-only when Settings opens; Settings shows a warning
   and an explicit "Protect the key file" action. Opening Settings never changes permissions.
5. The roadmap's sentence "The key has no passphrase. It can sign commits but can't sign in or
   push." is shown next to the signing toggle.

**What is implemented**

- **`src-tauri/src/key_protect.rs`** (new): `protect` (restrict, then verify independently; success
  only after verification), `check` (verify only) and `refuse_link`. Neither reads, copies, moves,
  deletes or recreates the key. Failure reasons are short ("its permissions are 644, not 600", "it
  is a link, not a file", "Everyone can still open it") and never contain any part of the key.
- **macOS and Linux:**
  - The file must be a regular file owned by this user; a symbolic link is refused (`lstat`).
  - It is opened with `O_NOFOLLOW` (nothing is read), the mode set to 0600 on that handle, and the
    result verified on the handle **and** through the path, which must still name the same file
    (device and inode). The mode must be exactly 0600; any other bit fails.
  - The public key is left alone (normally 0644).
- **Windows:**
  - The user's SID comes from the process token (`OpenProcessToken`, `GetTokenInformation`).
  - The file is opened with `FILE_FLAG_OPEN_REPARSE_POINT`, so a symbolic link or junction is
    opened itself, never followed, and then refused; a directory is refused.
  - The file is first opened with only `READ_CONTROL | WRITE_DAC` (a file's owner always has both,
    even when its own rule is just Modify), and its owner is read. If the owner is already the
    user, `SetSecurityInfo` replaces only the access list: protected (no inheritance), one rule,
    allow full control (`FILE_ALL_ACCESS`) to that SID. Only if the owner differs is the file
    reopened asking for `WRITE_OWNER` too, and the owner set to the user in the same call; if Windows
    refuses that, the reason says the file is owned by another account.
  - Failure reasons say which step was refused: "Windows denied opening it to change its
    permissions", "… to change its owner", "Windows denied changing its permissions", and so on.
  - Then `GetSecurityInfo` reads it back and every rule is checked: the owner is the user's SID;
    the access list is protected; there is exactly one rule; it is a plain allow rule (not
    inherit-only) for the user's SID with full control; and `GetEffectiveRightsFromAclW` gives the
    user read and write, and Everyone, Authenticated Users and Users nothing. A successful
    `SetSecurityInfo` is never taken as proof.
- **Turning signing on** (`signing_enable`, `git.rs`): links at the private or public key's place
  are refused first; a missing key is made with `ssh-keygen` as before; then the private key is
  protected and verified; only then is a missing public key rebuilt and git's three settings
  written. Any failure before that returns "Couldn't restrict who can read the signing key file
  (reason), so Still didn't turn signing on or change your git settings." An existing key is never
  deleted, recreated or rewritten (a key made just before a failure is kept, unchanged, for the
  next attempt).
- **Status** (`git_signing`): when git's `user.signingkey` is Still's key, `protection` is
  "protected" or "needed: reason", from the read-only check.
- **Explicit action** (`git_signing_protect`, new command): protects and verifies Still's key file
  and changes nothing else.
- **Settings** (`src/SettingsView.tsx`): the passphrase sentence; "Only your account can read the
  key file." when protected; otherwise a warning with the reason, "Still hasn't changed it.", and a
  "Protect the key file" button.
- **`src-tauri/Cargo.toml`:** three more features of the same `windows-sys` 0.60 crate
  (`Win32_Security`, `Win32_Security_Authorization`, `Win32_System_Threading`); no new package,
  `Cargo.lock` unchanged.

**Known limitations**

- **Windows administrators** can always take ownership of a file and change its access list. The
  protection is against other ordinary accounts, not administrators.
- **SYSTEM loses access** to the key file, so backup, indexing or antivirus tools running as SYSTEM
  can't read it (by design: only your account remains).
- **Account types:** domain, Microsoft and non-ASCII accounts are covered by the SID-based design
  but are not tested beyond the CI account and the manual check.
- **A key made just before a protection failure** stays on disk unprotected until the next attempt
  or the "Protect the key file" action succeeds; it is not deleted (the roadmap forbids that), and
  git is not set up to use it.
- **The `~/.ssh` folder's own permissions** are outside this step.
- **Other keys:** only Still's own key is checked or changed; a key you configured yourself in git
  is never touched (`protection` is empty for it).

**Tests added**

- `key_protect` (all platforms): a missing file is neither protected nor created; a directory is
  refused.
- `key_protect` (macOS and Linux): an open key (0644) becomes 0600 with its contents unchanged, and
  checking alone changes nothing; every extra bit (0640, 0604, 0700, 4600, 0400) fails the check and
  is corrected; a symbolic link (and a dangling one) is refused, its target keeps its mode and
  contents, and nothing is created through it; a key owned by another account is refused and left
  unchanged (runs as root only).
- `key_protect` (Windows only): a new file inherits and fails the check; protecting a file in a path
  **with a space** leaves a protected list with one rule, owned by the user (checked independently,
  by name, with `GetNamedSecurityInfoW`), contents unchanged; an added "Everyone: read" rule is
  rejected by the check and removed by protecting again; a symbolic link is refused and its target's
  permissions untouched (skipped if the account can't make links).
- `signing_tests` (all platforms, a temporary home whose path has a space): signing makes the key,
  reports "protected" only after verification, and a signed commit verifies; a forced protection
  failure leaves git's three settings unchanged and the key untouched, then a working protection
  reuses the same key; the status check changes nothing, and the explicit action protects an
  opened-up key without changing the key or git's settings (on Windows the test opens the key up
  by restoring inheritance through the API).
- `signing_tests` (macOS and Linux): an existing 0644 key with no public key becomes 0600, unchanged,
  and signs; a link in place of the private or public key is refused with git and the target
  unchanged; an unwritable `.ssh` folder fails with nothing changed (skipped as root).

**Local results** (Linux container; not CI evidence)

- `cargo test`: 360 passed, 0 failed, 2 ignored (the existing ones). That includes Step 8's 11 new
  tests that run on Linux and the updated existing signing test; the 4 Windows-only tests don't run
  here.
- The signing and `key_protect` tests also pass as a non-root user (11/11, before the root-only
  owner test was added), where the unwritable-folder test runs instead of skipping.
- Mutation checks, each restored afterwards: ignoring a protection failure, writing git's settings
  before protecting, chmod-ing through links, and a check that always passes each make the matching
  test fail.
- `cargo check` and clippy for `x86_64-pc-windows-gnu --all-targets` pass with no new warning: the
  Windows code and its tests **compile**; they have **not run**.
- Clippy (Linux): no new warning. TypeScript check passes; `test:sensitive` 79/79, `test:agent`
  35/35, `test:run-env` 39/39.
- Desktop check `simstep8` 17/17, with a throwaway home (the container's own git settings and
  `~/.ssh` were verified unchanged): the passphrase sentence shows; turning signing on reports
  "protected" and the key is 0600; after loosening it to 0644, opening Settings shows the warning
  with the reason and the button **without** changing the file; the button makes it 0600 again
  with the contents and git settings unchanged; with a link in place of the key, turning signing
  on is refused with the reason, git settings unchanged, the link's target untouched and the
  switch left off.

**Manual Windows result, first build (`62eac44`): failed safely**

- On a Windows PC, the key made by Windows OpenSSH's `ssh-keygen` had a protected access list with
  three rules, `BUILTIN\Administrators:(F)`, `NT AUTHORITY\SYSTEM:(F)` and the user `(M)`, owned
  by the user. Settings correctly reported "it has 3 access rules, not one".
- **Protect the key file** failed with "Windows denied access to it" and changed nothing.
- **Cause:** that message comes only from opening the file, so `CreateFileW` failed with error 5
  before `SetSecurityInfo` was reached. It was opened asking for `WRITE_OWNER` every time. Modify
  doesn't include `WRITE_OWNER`, ownership doesn't imply it, the Administrators rule doesn't apply
  to a non-elevated process, and the take-ownership privilege isn't available, so the whole open
  was denied, although the user already owned the file and only needed to replace its access list.
- **Why the tests missed it:** the Windows tests hadn't run (CI not run), and their files inherit
  full control from the temporary folder; on CI's elevated administrator account the Administrators
  rule would also have granted `WRITE_OWNER`.
- **Fix:** described under Windows above: open with only `READ_CONTROL | WRITE_DAC`, ask for
  `WRITE_OWNER` only when the owner differs, and set the owner only then. All checks after the
  change are unchanged.
- **Tests added for it:** a platform-independent test that `WRITE_OWNER` is requested only when the
  owner must change (and that removing that rule fails it); Windows-only tests that the numbers
  match Windows' own constants, that the reported list (Administrators F, SYSTEM F, user Modify,
  owned by the user, no inheritance) is reported as three rules and then protected to one
  full-control rule for the user, owner unchanged, contents unchanged; and that with only "user:
  Modify" the old request (with `WRITE_OWNER`) is denied with error 5 while the new one is allowed
  and protection succeeds (the denial part is skipped, with a note, if the process has
  take-ownership, restore or backup enabled).

**Manual Windows result, after the fix (`0ed63a3`): passed** (done by hand on the same Windows PC,
with a local release build of `0ed63a3`, on the existing key with the three-rule list above; not CI
evidence)

- **Protect the key file** succeeded, and Settings showed "Only your account can read the key
  file."
- `icacls "$env:USERPROFILE\.ssh\still_signing"` showed exactly one entry,
  `LAPTOP-RF7O49CK\yuyao:(F)`: Administrators and SYSTEM removed, no inherited entries.
- GitHub: the public key was already on the account as both an authentication key and a signing
  key. Settings at first still showed the GitHub warning; after signing out of GitHub in Still and
  signing back in, it showed "The key is already on your GitHub account. New commits show as
  Verified." (This concerns the GitHub upload message, not the file protection; its cause wasn't
  investigated.)
- In a separate, disposable test repository (`C:\Users\yuyao\still-signing-test`), a commit made
  with signing on was checked with `git verify-commit HEAD`, against a local allowed-signers file
  holding the public key derived from the existing private key: git reported a good signature. So
  signing still works with the protected key. No git setting outside that test repository was
  changed for the check.

**Observation (not changed in this step)**

- Settings says "The key has no passphrase. It can sign commits but can't sign in or push." That is
  true only while the key is registered on GitHub as a **signing** key. Here it was also registered
  as an **authentication** key (Still only ever adds it as a signing key). Because the key is also
  registered as an authentication key on GitHub, GitHub can accept it for SSH authentication as
  well as commit signing. Whether Still uses it for SSH authentication depends on its SSH
  configuration. The key has no passphrase. Step 8's protection now limits who can read it to your
  account; whether to keep it as an authentication key is your choice on GitHub.

**Unverified**

- **Windows automated tests:** at the time of this step they were compiled only. Since then (on
  the Step 9 branch) the Windows-only tests in `key_protect` and the Windows paths of the shared
  tests have run as part of the developer's full Windows `cargo test` runs (run by hand and
  reported; not CI): 380 passed at `157db04`, 381 with the cancellation-race fix, 0 failed, with
  only the 2 helper tests (not these) ignored. They haven't run in CI. The manual results above
  cover one PC and one account; which account type it is (local or Microsoft) wasn't recorded.
- **macOS:** no build or test has run.
- **Account types:** domain accounts and accounts with non-ASCII names are not tested, nor any
  account type other than the one used above.

---

## Step 9: Provider requests through Rust (branch `security/step9-provider-requests`; no CI run yet)

**Findings (audit at `e2d8b5d`)**

- Every AI provider request (Anthropic, OpenAI, Gemini, DeepSeek, Kimi, GitHub Models) and the
  pull-request view's GitHub API calls were made **from the page**, with the key first fetched into the
  page through `ai_key_get`, which returned any saved key in plain text. A script injection or a
  compromised front-end dependency could have read all of them.
- Redirects weren't checked against the HTTP plugin's allow-list: the plugin checks each hop only when
  `scopeRedirects` is on, and Still didn't turn it on. A redirect from an allowed host was followed to
  any host (up to 10 hops), including an HTTPS-to-HTTP downgrade, an IP address or `localhost`.
- On a cross-host redirect `reqwest` 0.12 drops only `Authorization`, `Cookie`, `Proxy-Authorization`
  and `WWW-Authenticate`; with a 307 or 308 the **request body** (prompts with code) is sent again to
  the new host.
- **Correction to the audit:** the audit said the Anthropic key travels in `x-api-key` and so would
  survive a cross-host redirect. The SDK version Still uses (1.6.0) sends it as
  `Authorization: Bearer`, so the key itself would have been dropped; the request body would not.
- GitHub's device-flow sign-in ran in the page, so the access token was returned to the page.
- The inline-suggestion cache kept a copy of a key in page memory.

**Decisions** (approved before implementation)

1. Move only the transport into Rust; the page keeps its provider logic, parsing, SDK behaviour and
   error messages.
2. `reqwest` 0.12 (already in `Cargo.lock` through the HTTP plugin).
3. GitHub's device-flow exchange in Rust, so the token doesn't return to the page.
4. Provider hosts removed from the page's HTTP allow-list, and `scopeRedirects` on for the rest.
5. The browser preview build has none of the desktop app's credential isolation (documented below).
6. Timeouts: connect 15 s, first response 60 s, 120 s idle between chunks.
7. Its own branch from `e2d8b5d`, and its own release once the criteria below are met.
8. The body is pulled chunk by chunk (back-pressure). Exact headers only, no wildcards. `github-api`
   is limited to the operations Still uses; `github-models` and `github-api` are separate.

**What is implemented**

- **`src-tauri/src/ai_http.rs`** (new), with the policy in **`src-tauri/src/ai_http_policy.json`**
  (new; read by Rust and by the Node check, so there is one list).
  - **Providers:** `anthropic` (`api.anthropic.com`), `openai` (`api.openai.com`), `gemini`
    (`generativelanguage.googleapis.com`), `deepseek` (`api.deepseek.com`), `kimi` (`api.moonshot.ai`),
    `github-models` (`models.github.ai`) and `github-api` (`api.github.com`). Anything else, Ollama
    included, is refused.
  - **Addresses** (the first one and every redirect): HTTPS only, the default port only, the host
    exactly on that provider's list (case and a trailing dot ignored), no IP address, no `localhost`
    or `.localhost`, no user name or password. Methods: `GET` and `POST` only.
  - **`github-api` operations:** list open pull requests (`state=open`, `per_page` 1–100), a pull
    request's files, its comments, and posting a comment, by `/repos/{owner}/{repo}/…` or the
    `/repositories/{id}/…` form GitHub uses when it redirects a renamed repository. Owner and
    repository names are limited to letters, digits, `.`, `_` and `-`; any other path, method or
    query parameter is refused. `github-models` can't reach `api.github.com` and the other way round,
    and each has its own credential (see "Audit follow-up", M2): GitHub Models uses the "github"
    token from Settings → AI; pull requests use only the GitHub account git is signed in to.
  - **Headers:** an exact list per provider, measured from what the code sends today: Anthropic
    `accept`, `content-type`, `anthropic-version`, `anthropic-beta` (Still sends a `betas` list);
    OpenAI, Gemini, DeepSeek and Kimi `accept`, `content-type`; both GitHub ids `accept`,
    `content-type`, `x-github-api-version`. Everything else the page sends is dropped, including
    `authorization`, `x-api-key`, `cookie`, the SDK's `x-stainless-*` telemetry, `user-agent` (Rust
    sends `Still/<version>`) and `anthropic-dangerous-direct-browser-access` (only needed for browser
    cross-origin requests). Values must be printable ASCII, at most 512 characters.
  - **Keys:** read by Rust from the credential store (`ai::stored_key`, held in `Zeroizing`), and added
    as `Authorization: Bearer <key>` (how the SDK and the other providers send them today) on each
    allowed hop, marked sensitive. A provider that needs a key sends nothing without one;
    `github-api` when git isn't signed in to GitHub sends none (public repositories still work). A
    credential is read only after the request has passed every check, and each provider reads only
    its own.
  - **Redirects:** `reqwest`'s own following is off. For 301, 302, 303, 307 and 308 Still resolves the
    `Location` and checks it with the same rules for the same provider **before** connecting; a
    refused destination is never contacted, so it gets neither key nor body. At most 3 redirects.
    303, and 301 or 302 after a `POST`, become `GET` without the body; 307 and 308 keep it.
  - **Bodies:** text up to 32 MiB; a `GET` with a body is refused.
  - **Timeouts:** connect 15 s (client), first response 60 s per hop, 120 s idle between chunks.
  - **Cancellation:** every request is registered under an id the page chooses before any network
    activity; connecting, waiting for headers, each redirect hop and each chunk read race against its
    cancel signal, and cancelling drops the connection. A cancel that arrives before its request
    starts is remembered for 5 minutes, so the start is refused. A request whose body nobody has read
    for 5 minutes is cancelled and forgotten (checked on every new request and by a background sweep
    every minute), and all are cancelled when Still quits.
  - **What goes back:** status, status text and headers minus `set-cookie`, `set-cookie2`,
    `www-authenticate` and `proxy-authenticate`; the body as raw bytes, one chunk per
    `ai_fetch_read`. Errors are fixed sentences (never a key, header, body or address; transport
    errors are mapped to a phrase, never their own text). Nothing is logged. No production code path
    unwraps or panics; only types without secrets implement `Debug`.
  - **Commands:** `ai_fetch_start`, `ai_fetch_read`, `ai_fetch_cancel`, `github_device_start`,
    `github_device_poll`, `github_device_cancel`, `github_sign_in_token` and (audit follow-up)
    `github_account_signed_in`, all limited to the `main` window, as is `github_account_set` now.
- **GitHub sign-in in Rust:** the device code stays in Rust; on approval Rust looks the account up
  (`/user`, `/user/emails`), signs git in (`github_account_store`, the body of the existing
  `github_account_set`) and returns only login, name and email. A pasted token goes into Rust once (it is typed into the page) and is never
  returned. The Client ID is checked; the scopes are fixed in Rust; `verification_uri` must be on
  `https://github.com/`. No redirects are followed.
- **`ai.rs`:** `ai_key_get` is removed; `ai_key_status` and `ai_key_set` accept only the main window.
- **Page:** `providerFetch(remote)` in `src/ai.ts` is a `fetch` that sends through Rust and returns a
  real `Response` (status, headers, `json()`, `text()`, `body.getReader()`), with a `ReadableStream`
  body that pulls each chunk from Rust; aborting calls `ai_fetch_cancel` and rejects with
  `AbortError`, as `fetch` does. The Anthropic SDK gets a placeholder key and this fetch; every other
  provider call, the model lists, inline suggestions (including DeepSeek fill-in-the-middle) and the
  pull-request view use it too. No call site builds a key header. `keys.get` is gone; `keyCache`
  remembers only whether a key is saved (Step 5's invalidation still applies). Chat, inline
  suggestions and Settings check `keys.status` instead.
- **Ollama** stays on the page's HTTP plugin, limited to `http://localhost:*` and
  `http://127.0.0.1:*`, never through `ai_http`, never with a key.
- **`capabilities/main.json`:** the seven provider hosts and `github.com/login/*` are removed; only
  the two localhost entries remain (`gen/schemas/capabilities.json` regenerated). **`tauri.conf.json`:**
  `plugins.http.scopeRedirects` is `true`.
- **`Cargo.toml`:** `reqwest` 0.12 (`rustls-tls`, `http2`, `charset`, `system-proxy`: the features
  already compiled for the HTTP plugin), `tokio` and `url` as direct dependencies; `Cargo.lock` gains
  only those three dependency lines, no new package.
- **CI:** a "Provider request checks" step (Linux) runs the new Node check; the Rust tests run in the
  existing `cargo test` steps on Windows and Linux.

**Audit follow-up** (independent audit of `690df20`: pass with concerns; all items fixed in one batch)

- **M2, credential separation (Option A, approved).** Before, `github-models` and `github-api` both read
  the "github" token saved in Settings → AI. Now:
  - `github-models` reads only that keychain entry ("github"). If it is missing, nothing is sent; the
    signed-in account is never asked for and never sent to `models.github.ai`.
  - `github-api` (pull requests) reads only the token git's credential helper keeps for
    `https://github.com`, in Rust, just before each request (policy key `"github-account"`). If git
    has none, the request goes without any credential, so public repositories can still be read; the
    Models token is never read for it. If git can't be asked, the request fails with "Couldn't ask git
    for the signed-in GitHub account." and nothing is sent.
  - **How the token is read without exposing it:** Rust runs `git credential fill` with only
    `protocol=https` and `host=github.com` on its input, with `GIT_TERMINAL_PROMPT=0`,
    `GCM_INTERACTIVE=never` and empty `GIT_ASKPASS`/`SSH_ASKPASS` (so no prompt or sign-in window can
    appear), stderr discarded, and a 10-second limit after which the process is killed. Only the
    `password=` line of a successful run is kept, in `Zeroizing`; the rest of the output buffer is
    wiped. The token goes straight into the request's `Authorization` header (marked sensitive) and
    is never returned, emitted, logged or put in an error. The page can only ask
    `github_account_signed_in`, which answers yes or no.
  - The pull-request view's messages now say to sign in to GitHub in Settings → Projects (not to add a
    token in Settings → AI), and the Settings help for the GitHub account says it is used for pull
    requests. The browser preview build sends no credential for pull requests.
- **M1, threat-model limit (documented):** see "Known limitations" below.
- **L1:** the model lists cancel the unread body of a failed response, so Rust drops the request at
  once; the registry now cancels requests nobody has read for 5 minutes (was 30 minutes from the
  start), runs that sweep every minute in the background as well as on each new request, and sweeps
  old early-cancel notes.
- **L2:** if the page's abort signal fires while `ai_fetch_start` is finishing, the page cancels the
  request in Rust and throws `AbortError` instead of returning a response.
- **L3:** method, address, operation, body and headers are all checked before any credential store is
  read; a refused request reads nothing.
- **L4:** each device-flow poll also removes every expired sign-in, not only starting a new one.
- **L5:** the sign-in client is HTTPS-only; the policy's test-only plain-HTTP hosts exist only in test
  builds (`#[cfg(test)]`).
- **L6:** `github_account_set` accepts only the main window.

**Known limitations**

- **Not a sandbox (M1).** Step 9 keeps provider keys and GitHub tokens out of the page and limits what
  the provider transport will send. It does not contain a fully compromised page: such a page can
  still use Still's other capabilities, such as the terminal and running processes, and through them
  reach the operating system's credential stores and the network on its own. Those capabilities are
  outside this step.
- **Browser preview build:** keys are kept in the page's session storage and requests use the page's
  own `fetch`; it has none of the desktop app's protection and is for trying the interface only.
- **Typed keys and pasted tokens** pass through the page once, when you type them.
- **Proxies:** `reqwest` honours the system's `HTTPS_PROXY` settings, like the plugin did; a proxy
  sees only the encrypted tunnel.
- **Same-user malware** can still read keys from the credential store or Still's memory; Step 9 keeps
  them out of the page, not out of the user's account.
- **Hosts only, not paths,** for the model providers (the roadmap's rule); only `github-api` is limited
  to operations.
- **GitHub sign-in scope:** the device flow asks for `repo` (read and write access to all of the
  account's repositories), which the pull-request view, pushes and the signing-key upload need. Not
  changed in Step 9; a product-permissions question for later.
- **Test entries:** a Windows Credential Manager test process that is killed outright (not one that
  fails) leaves its uniquely named `dev.still.editor.test.…` entry behind. There is no wildcard
  clean-up, because it could delete another run's live entry.
- **The Step 5 desktop sim** (`simstep5`) now fails three of its checks by design: it confirmed saved
  keys with `ai_key_get`, which no longer exists, and mocked the page-side GitHub sign-in, which now
  runs in Rust. Its Step 5 property still held in that run (the fields were cleared). Because Rust
  bypasses page mocks, that run made the app try to reach `api.openai.com` (loading the model list
  after the sim saved a fake key); this sandbox's proxy refused the connection before it was opened,
  so nothing was sent. The sim needs a Rust-side stand-in before it is used again.

**Tests added**

- `ai_http::tests` (34 after the audit follow-up; 24 originally, real requests to local recording servers that log every connection, header
  and body; plain HTTP to `127.0.0.1` is allowed only through a test-only policy field):
  - the policy lists exactly the seven providers, no credential or wildcard header, and only
    `github-api` has operations; production address rules (downgrade, other port, user name, user name
    hiding another host, other host, look-alike host, another provider's host, IPv4, IPv6,
    `localhost`, `.localhost`, and every method but GET and POST);
  - `github-api` operations allowed and refused (other paths, methods, query values, repeated or extra
    parameters, trailing slash, encoded slash, non-numeric number, the Models host);
  - header filtering per provider, and a line break in a value refused;
  - Rust adds the key and nothing the page claimed as a credential arrives; no key, no connection;
    bad methods and bodies refused before connecting;
  - **refused redirects:** for each of 301, 302, 303, 307 and 308, a redirect to a refused listener
    fails and that listener **accepts zero connections**, while the allowed origin did receive the
    marker key and body (so the test can see them); redirects to `localhost`, HTTPS, a user name,
    another scheme, an IPv6 literal or another provider's host are stopped before any connection;
  - allowed redirects: 307 keeps the method, body and key; 303 becomes GET without the body, with the
    key; a fourth redirect is refused and its destination never contacted;
  - **cancellation:** while connecting (a loopback listener whose accept queue is full), while waiting
    for headers, during a redirect (on the second hop, and before the redirect arrives, when the next
    hop is never contacted), and while streaming; each ends at once and the server sees the
    connection closed; the registry handles a cancel before start, duplicate and invalid ids, and
    reading after the end or after a cancel;
  - **timeouts:** connect (on loopback), first response and idle;
  - errors carry no key, address or port, also for a real connection failure; `set-cookie` and
    `www-authenticate` aren't passed back;
  - GitHub sign-in: the device code and the token stay in Rust (checked on what is serialised for the
    page), pending, slow-down, denied and expired are mapped, the private primary address isn't used,
    bad Client IDs never reach GitHub, a rejected pasted token isn't kept.
  - **audit follow-up (10):** each GitHub provider reads only its own credential (a recording stand-in
    store, and the recording server shows the other token never arrives); a missing Models token
    sends nothing and never asks for the account; signed out, pull requests go with no credential and
    never read the Models token; a git failure sends nothing; ten kinds of invalid request read no
    credential; pull-request paths with `.`, `-` and `_` pass and look-alikes fail; cancelling at 24
    different moments of a start leaves the registry empty and every connection closed; an unread
    request is swept while one being read is kept, old early-cancel notes are swept, and shutdown
    cancels everything and closes the connections; 300 ms gaps pass a 500 ms idle limit over 1.2 s in
    total while an 800 ms gap times out; a cancelled or expired sign-in can't be polled, polling sweeps
    other expired ones, and no token is asked for; the real sign-in client refuses plain HTTP; every
    sensitive command checks the main window.
- `git::signing_tests` (3 new): the account token is read from the helper's output only (none, empty
  and failed runs mean signed out; a missing program is an error); a hanging helper is killed at the
  limit; and the real `git credential fill` path, in a throwaway home with a test helper, returns its
  token, asks only for `https://github.com`, answers at once with no helper, and never runs an
  `GIT_ASKPASS`/`SSH_ASKPASS` program. None of them can reach the real credential store.
- `scripts/check-provider-fetch.mjs` (new, 50 checks; 63 after the audit follow-up, against `scripts/provider-transport-mock.mjs`,
  a stand-in for Rust that applies the same policy file): the real Anthropic SDK streams through the
  transport with exactly the listed headers reaching the provider and only its placeholder leaving
  the page; for OpenAI, Gemini, DeepSeek, Kimi and GitHub Models a streamed reply, the provider's own
  host and key, no key from the page, the model list and an inline suggestion (DeepSeek's at
  `/beta/completions`); error messages for 401, 403, 404, 429, 500, a non-JSON body, GitHub Models'
  401 and Claude's 401; aborting before the answer, mid-stream and mid-reply in the SDK; a
  pull-request list with the GitHub token added; no `keys.get`, no `ai_key_get`; the suggestion
  cache holds a boolean; no marker key in anything the page sent; no `set-cookie` reaching the page;
  Ollama only on localhost, never with a key, and refused by the transport. Added with the audit
  follow-up: pull requests carry the account token and never the Models token; the view's real path
  builders (bundled from `PullRequests.tsx`) produce exactly the paths the Rust test checks, for
  `my-org/my_repo.js` and an SSH remote; signed out, no credential and no fallback; no Models token,
  nothing sent and no account used; the new messages; a refused address reads no credential; failed
  model lists cancel their body (L1); an abort while the start finishes cancels and throws (L2).
- `scripts/check-agent.mjs` now runs through the same stand-in.

**Local results** (Linux container; not CI evidence)

- `cargo test`: 385 passed, 0 failed, 2 ignored (the existing ones), including the 24 new
  `ai_http` tests. The loopback connecting-phase cancellation and connect-timeout tests ran here
  (no skip); the extra test against an unroutable address skipped, because this network refuses it
  at once.
- Mutation checks, each restored afterwards: following a redirect without checking it, not filtering
  headers, not cancelling while waiting for headers, removing the `github-api` operation limit, and
  raising the redirect limit each make the matching test fail.
- `cargo check` and clippy for `x86_64-pc-windows-gnu --all-targets` pass with no warning in the new
  code; clippy on Linux too. The Windows tests (including the loopback redirect and cancellation
  tests) are **compiled only** here.
- TypeScript check passes; `test:sensitive` 79/79, `test:agent` 35/35, `test:run-env` 39/39,
  `test:provider-fetch` 50/50.
- Desktop check `simstep9` 11/11 (throwaway home, no request left the machine): Still starts with the
  new plugin settings; `ai_key_get` doesn't exist; `ai_key_status` works; requests without a key, to a
  GitHub API path outside the list, to plain HTTP or an IP, and for Ollama are refused by Rust before
  sending; the device sign-in checks the Client ID; the page can no longer reach a provider through
  the HTTP plugin; Settings → AI opens with the key field. `simconnect` 8/8.

**Local results after the audit follow-up** (Linux container; not CI evidence)

- `cargo test` (throwaway `HOME`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`), three runs:
  398 passed, 2 ignored in two; the third failed only
  `quarantine::tests::history_keeps_ordinary_files_privately_with_meta`, the known intermittent Step 4
  test (not changed here). `cargo test ai_http` three runs, 34/34 each; `cargo test signing_tests`
  three runs, 9/9 each. One `ai_http` test skips as before (the unroutable address is refused at once
  here); the loopback connecting tests ran.
- Mutation checks, each restored afterwards: removing the L1 body cancel or the L2 abort check makes
  the matching Node checks fail (60/63).
- clippy (`--all-targets`) on Linux and for `x86_64-pc-windows-gnu`, and `cargo check` for the Windows
  target: no warning in the changed code (the remaining warnings are older, elsewhere). The Windows
  code is **compiled only**.
- TypeScript check passes; `test:sensitive` 79/79, `test:agent` 35/35, `test:run-env` 39/39,
  `test:provider-fetch` 63/63.
- Desktop check `simstep9` 13/13 (throwaway home, system git settings off, no request left the
  machine), with two new checks: `github_account_signed_in` answers no, and a refused pull-request
  call is stopped before anything is read or sent. `simconnect` was not re-run.

**Review follow-up** (independent read-only review of `6028537`; fixed on the same branch, local only)

- **Credential reader genuinely bounded (git.rs).** `credential_fill` used to kill only `git` on
  timeout and then join its reader thread, which could block forever if a process git started
  kept the output pipe open. Now the output is read on a thread and waited for with the deadline
  (never joined without one); on timeout the command's whole process group is killed on Unix (it
  is started with `process_group(0)`), or its process tree with System32's `taskkill /T /F` on
  Windows, and a reader still blocked afterwards is abandoned and wipes what it read. If git exits
  but its output never ends, the read fails at the deadline instead of trusting partial output.
  Output is capped at 64 KiB and wiped; the token is kept in `Zeroizing`. Same input
  (`protocol=https`, `host=github.com`), same non-interactive settings, no shell.
- **Signing-key upload uses the same reader.** `github_token()` (used to add the signing key to
  GitHub) now calls `credential_fill` with the same 10-second limit and returns `Zeroizing`; as
  before, any failure means "no token" and the key is left for the user to add.
- **Unknown policy fields are rejected.** `PolicyFile`, `Spec` and `Operation` use
  `deny_unknown_fields` (the file's `comment` is declared), so a misspelt field makes the policy
  invalid and every provider is refused, instead of silently dropping a rule such as the
  pull-request operation limit.
- **Request removal checks identity.** `Requests::forget` removes an entry only if it is the same
  `Arc<Live>` (`Arc::ptr_eq`); an old request can no longer remove a newer one that reused its id.
- **Overall deadline: 15 minutes per request.** A new `Timeouts::overall` covers everything from
  the start to the last byte of the body (credential read, every redirect hop, every chunk); it is
  set once when the request is registered and never restarted. Each hop's first-response wait and
  each chunk's idle wait use the shorter of their own limit and the time left. Requests past it are
  also removed by the sweep. Hitting it gives the usual fixed "The provider didn't answer in time."
  15 minutes is far above long streamed replies (large outputs and extended thinking take minutes)
  while still ending a response that trickles forever.
- **Smaller items:** `read_json` (GitHub sign-in answers) reads a chunk at a time, stops past 1 MiB
  and wipes the raw bytes; the bearer header text, the git `approve` input, the token passed to
  `github_account_store` and the pasted-token and `github_account_set` parameters are now
  `Zeroizing` (the HTTP library's own header copies can't be wiped); `github_account_clear` is
  limited to the main window; at most 4 device sign-ins can wait at once (checked before asking
  GitHub); a cancel that can't be noted because 1000 early cancels are already waiting now returns
  an error instead of claiming success (the page ignores cancel errors and still aborts locally).
- **Not changed:** the sign-in scopes. `repo` grants read and write access to all of the account's
  repositories; it is needed by the pull-request view, pushes and the signing-key upload, and is
  recorded here as a product-permissions question for a later review.

- **Windows Job Object (second review, F1/F2).** On Windows the credential reader now creates a
  Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, starts git **suspended**, puts it in the job,
  then resumes it, so git and every helper it starts (including the `cmd\git.exe` wrapper's child)
  are in the job from their first instruction and can't break away. On timeout the job is
  terminated (`TerminateJobObject`, no waiting); when git finishes normally the kill-on-close limit
  is cleared before the job is closed, so legitimate helper processes behave as before. If Windows
  won't create or assign a job, the reader falls back to System32's `taskkill /T /F`, now started
  with `spawn()` and waited for at most 2 seconds. On every platform, reaping a killed process
  waits at most 2 seconds, so cleanup can't hang. Unix behaviour (process group, `SIGKILL`) is
  unchanged.
- **Windows tests (4, `#[cfg(windows)]`):** a password read through a PowerShell stand-in, with
  missing and failed output meaning signed out and a missing program an error; a hanging command
  killed at the limit (its recorded process id is gone afterwards); a process started by `cmd`'s
  `start /B` that inherits and holds the output pipe after its parent exits is killed with the job
  and the read ends at the limit; and the job itself kills its processes on terminate and on close,
  and leaves them running after release. These compile and link for `x86_64-pc-windows-gnu` here
  but have **not been run**: there is no Windows runtime in this environment.

**Tests added for the review follow-up**

- `git::signing_tests` (3 new, Unix): a command that exits but leaves a child holding its output
  pipe returns an error within the limit and the child is stopped; through real git (throwaway
  home, test helper), a hanging helper and the helper's own child are stopped with git; the
  signing-key reader returns the token, none without a helper, and none (within the limit) for a
  hanging helper. Windows: compiled only; these tests use `sh`, so they don't run there.
- `ai_http::tests` (8 new): unknown fields rejected at the top level, in a provider, as a misspelt
  `operations`, inside an operation, and a wrongly typed query rule, while the real file still
  parses with all rules; forgetting an old request leaves a newer one with the same id; a response
  sending a chunk every 200 ms (idle limit 500 ms) ends at the 1-second overall limit with the
  fixed message and a closed connection; three 450 ms redirect hops exceed a 1.2-second overall
  limit (it isn't restarted per hop); cancelling mid-stream is still immediate; the early-cancel
  limit is reported, existing notes and running requests still work, and notes expire; a fifth
  waiting sign-in is refused without contacting GitHub; `read_json` returns nothing for 2.5 MiB.
- Mutation checks, each restored afterwards: an unbounded wait for the reader (the old behaviour)
  blocks the outlive test for 30 s and fails it; removing `deny_unknown_fields` from `Spec`,
  removing the identity check, dropping the deadline from chunk reads, or restarting it per hop
  each make the matching test fail.

**Local results after the review follow-up** (Linux container; not CI evidence)

- `cargo test` (throwaway `HOME`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`), three
  runs: 409 passed, 0 failed, 2 ignored in each. The intermittent Step 4 quarantine test didn't
  fail in these runs (it is unchanged and still known to be intermittent). Existing skips: one
  `ai_http` connecting test (the unroutable address is refused at once here), and tests that need
  a non-root user or a system credential store.
- `cargo test ai_http` 42/42; `cargo test signing_tests` 12/12.
- clippy (`--all-targets`) on Linux and for `x86_64-pc-windows-gnu`, and `cargo check` for the
  Windows target: no warning in the changed code. Windows code **compiled only**.
- TypeScript check passes; `test:sensitive` 79/79, `test:agent` 35/35, `test:run-env` 39/39,
  `test:provider-fetch` 63/63. Desktop check `simstep9` 13/13 (throwaway home, system git
  settings off).

**Later commits** (after `692c78a`, which was the last commit on GitHub's copy of this branch when
the final audit checked; all on the same branch and since pushed to GitHub; the final Windows
verification was run at `157db04`)

| Commit | What changed |
|---|---|
| `4783375` | Windows credential reader: Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`; git started suspended, put in the job, then resumed; `TerminateJobObject` on timeout; kill limit cleared on normal completion; bounded `taskkill` fallback; every cleanup wait limited to 2 s (details above, "Windows Job Object"). |
| `0a14001` | Test only: the main-window source check normalised line endings, so it works on a Windows (CRLF) checkout. Every command is still checked. |
| `de5fd11` | Provider error text redaction (`safeDetail()` in `src/ai.ts`). A rejected key (401/403) shows only Still's own message; DeepSeek's 401 text had shown the end of the key. Other provider texts (compatible errors, streamed errors, GitHub Models, Claude 400/API errors, pull requests) are filtered: masked fragments, key and token formats, `Bearer` values, values after credential words, addresses, emails, UUIDs and long opaque strings are hidden; 200-character cap. |
| `ee7d853` | `safeDetail()` cuts input to 2 KB (`MAX_DETAIL_INPUT`) before any pattern runs, and patterns are anchored so they can't scan from every position (200,000 letters had taken 67 s; 1 MB now takes about 2 ms). Also hides values after "ending in", after an ellipsis, and quoted after "key". GitHub device-flow errors map known codes to fixed messages; GitHub's `error_description` and unknown codes are never shown. |
| `58f7c92` | Provider error bodies (any status outside 200–299) are read only up to 32 KiB (`MAX_ERROR_BODY`): counted as chunks arrive (Content-Length never trusted); past the limit the request is cancelled in Rust and the body fails with a fixed error, so no cut-off JSON is parsed. Covers `compatError`, `githubError`, the pull-request view and the Anthropic SDK's own error read. A shared `readErrorBody()` enforces the same limit on any `Response`. Successful responses are not limited. |
| `072e1ee` | Test only: each Windows Credential Manager test entry uses its own service name (`dev.still.editor.test.<pid>.<n>.<time>`), still through `entry_in()`; new test `another_runs_entry_for_the_same_provider_is_separate`. Production code unchanged. The last commit the final audit covers (the latest implementation commit when the audit ran; `235c79c` came later). |
| `a0e428b` | Documentation only (this record): the history, results and audit below. No application code, tests or configuration. |
| `47928ca` | Documentation only (this record): which commits are implementation and which documentation, the last known remote state, and Linux, Windows and CI evidence kept apart. No application code, tests or configuration. |
| `235c79c` | Signing-key status and feedback (details below, "Signing-key setup feedback"): GitHub's upload answers told apart; GitHub's public list of the account's signing keys checked without a token; new commands `git_signing_register` and `git_signing_check`, and `git_signing_set`, limited to the main window; a private key named by `user.signingkey` is never returned as the public key; Settings shows signing as ready only when GitHub lists the key. Made after the final audit, which does not cover it. |
| `691ca47` | "Fix Windows SSH rejection handling and document Step 9 verification": the Step 7 relay fix in `src-tauri/src/ssh.rs` (details below, "Step 7 relay fix for Windows") with its 2 regression tests, and this record's Windows results, GitHub Models retirement and review updates. Made after the final audit, which does not cover it. |
| `157db04` | "Update Step 9 documentation for committed SSH fix": documentation only (this record), naming `691ca47` as the commit with the relay fix. No application code, tests or configuration. |

**Windows results (the developer's Windows PC, run by hand and reported; not CI evidence)**

- **Credential Manager tests, before `072e1ee`:** 20 sequential runs of
  `cargo test credential_manager_tests` passed 17 times; `deleting_twice_is_fine` failed with
  "nothing should be left" (`src/ai.rs:203` at the time), while passing when run alone. In one full run the suite
  reported 372 passed, 1 failed, 2 ignored.
- **Cause: suspected, not established.** Every test used one fixed Credential Manager entry per
  provider (e.g. `openai-api-key.dev.still.editor.test`), and Credential Manager is shared by all
  processes of the Windows user, so two test processes running at once could interleave. Nothing in
  one process was found to collide (each test uses its own provider; `db.rs` uses other names;
  nothing re-runs this test inside the suite; the store isn't swapped on Windows). The failure was
  never reproduced in a controlled way, so this explanation is not proven, and the unique names are
  test isolation, not a confirmed fix for every earlier failure.
- **After `072e1ee`:** `cargo test credential_manager_tests -- --test-threads=1`: 7 passed, 0
  failed. 20 sequential runs: 20/20 passed.
- **Full Rust suite at `072e1ee` (the branch tip at the time, before `235c79c`):** `cargo test`:
  374 passed, 0 failed, 2 ignored. (Linux runs 410: several tests are compiled only on one
  platform.)
- **Clippy:** `cargo clippy --all-targets` completed with 16 warnings, all in code Step 9 didn't
  change (`container.rs`, `db.rs`, `docs.rs`, `history.rs`, `jdebug.rs`, `tools.rs`, `git.rs`
  line 603, `process.rs`, `projects.rs`, `ssh.rs`, `terminal.rs`); none in `ai.rs`, `ai_http.rs`
  or `ai_http_tests.rs`. Not changed here.
- **Node:** `npm.cmd run test:provider-fetch`: 100/100.
- **Production build:** `npm.cmd run build`: `tsc --noEmit` passed; Vite built 3,574 modules in
  16.75 s.
- **Desktop (`npm.cmd run tauri dev`):** at first Vite failed with `EBUSY: resource busy or locked`
  while watching a build output inside `src-tauri\target\debug\build\still-ide\…\out\still_ide.exe`.
  Excluding `src-tauri` from Vite's file watcher fixed it (below); Vite then started, Tauri
  compiled and the app opened normally.
- **Real provider, invalid key:** with an invalid DeepSeek key, Still showed its own rejection
  message and no part of the key. (The message the code gives for this case is "DeepSeek rejected
  the key. Check it in Settings → AI."; the exact wording seen was not reported.)
- **Real provider:** DeepSeek chat returned a reply, streaming worked, and Stop interrupted the
  reply.
- **Hanging Git credential helper (manual Test 3b): pass.** With the inherited helper list cleared
  and only a helper that waits 60 seconds added, through a temporary `GIT_CONFIG_PARAMETERS`
  environment override in one PowerShell window (no saved git configuration touched), Still
  showed "Couldn't ask git for the signed-in GitHub account." No `sleep.exe`, `sh.exe` or
  `git-credential-manager.exe` process was left running. The temporary override was removed
  afterwards, and the saved Git configuration was unchanged.
- **GitHub device-flow sign-in (manual Test 4): pass.** An incorrect Client ID produced "GitHub
  didn't start the sign-in (404). Check the Client ID and that Device Flow is enabled on the app";
  cancelling in Still returned to the signed-out state; denying the authorisation on GitHub showed
  "Sign-in was cancelled on GitHub."; a successful authorisation showed "Signed in." and changed
  the button to "Sign out", and the developer confirmed the correct GitHub account was connected.
- **GitHub Models (manual Test 5): blocked, not run.** GitHub has retired GitHub Models, so no
  live request could be made, and the developer has no GitHub Models token. This is an external
  service retirement, not a failure of Still; no GitHub Models result is recorded as passed. See
  "GitHub Models retired" below.
- **Step 7 relay test before the Windows fix: failed.**
  `ssh::step7_tests::at_most_32_connections_are_read_at_once_and_slots_come_back` failed every
  time, also when run alone: with all 32 slots in use (count confirmed), the 33rd connection got an
  empty reply instead of the rejection reply (`src/ssh.rs:2768` at the time). Full suite: 377
  passed, 1 failed, 2 ignored. The results below were run with the `ssh.rs` change that ends
  refused connections normally instead of resetting them, applied as a patch on top of `235c79c`
  before it was committed; `691ca47` contains the same `ssh.rs` change, byte for byte.
- **SSH Step 7 tests:** 22 passed (the earlier 20 plus 2 new regression tests) in each of 20
  consecutive runs (440/440).
- **Full Rust suite (`235c79c` plus that `ssh.rs` change, now `691ca47`):** `cargo test`: 380
  passed, 0 failed, 2 ignored.
- **Rust signing tests:** 11 passed.
- **Clippy:** `cargo clippy --all-targets` completed successfully, with 16 existing warnings.
- **Signing UI tests (Node):** `npm.cmd run test:signing`: 18/18 passed.
- **GitHub signing key (manual): pass.** Registration of the signing key was confirmed for the
  GitHub account `Yuyao24`, and a real commit to the README was pushed and shown as Verified on
  GitHub.
- **Pull-request comment (manual): not verified.** The comment input was enabled, but no comment
  was submitted.
- **Final verification at `157db04` (the pushed branch tip when it was run):** `cargo test`: 380
  passed, 0 failed, 2 ignored; `npm.cmd run test:provider-fetch`: 100/100;
  `npm.cmd run test:signing`: 18/18; TypeScript check and Vite production build passed; SSH Step 7
  tests 440/440 across 20 runs.
  The checkout also holds three uncommitted changes outside Step 9 (`vite.config.ts`,
  `src-tauri/gen/schemas/desktop-schema.json`, `src-tauri/gen/schemas/windows-schema.json`); they
  are not part of the branch.

**GitHub Models retired (external)**

GitHub's changelog entry "GitHub Models is now retired", published 30 July 2026
(https://blog.github.com/changelog/2026-07-30-github-models-is-now-retired/; checked during this
update), says: "GitHub Models is now retired. The playground, model catalog, inference API, and
bring your own key (BYOK) are no longer available to any customer, including existing customers
with active usage." So Still's `github-models` provider (`models.github.ai`) can no longer be
tested against the real service, and requests to it are expected to fail upstream. Its transport
rules, credential separation and error handling remain covered by the automated tests (local
stand-ins only). Whether to keep, hide or remove the GitHub Models provider in Still is a product
decision for a separate change; nothing was changed in Step 9 for it.

**Development change not yet committed: Vite watcher**

On the Windows checkout, `vite.config.ts` was changed locally (not committed, so not in this branch)
to stop Vite watching Rust build output:

```ts
server: {
  port: 1420,
  strictPort: true,
  watch: {
    ignored: ['**/src-tauri/**'],
  },
},
```

It affects only the development server, not the app or its security. Recommended: commit it on its
own (it is what made the Windows desktop run possible). The frontend never imports from
`src-tauri`, so the exclusion hides nothing Vite needs.

**Local results at `072e1ee`** (Linux container, rerun for the final audit; not CI evidence)

- TypeScript check passes; `test:sensitive` 79/79, `test:agent` 35/35, `test:run-env` 39/39,
  `test:provider-fetch` 100/100.
- `cargo test` (throwaway `HOME`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`): 410
  passed, 0 failed, 2 ignored; `cargo test -- ai_http signing_tests`: 55/55.
- Earlier, at `58f7c92`: desktop check `simstep9` 13/13 (not rerun at `072e1ee`, which changed
  only Windows test code).

**Final audit at `072e1ee`**

`072e1ee` is the latest implementation commit the audit covers. `a0e428b` and `47928ca` came after
it and change only this document, so the audit's findings apply to them unchanged. `235c79c`
(signing-key status and feedback) changes application code and came after this audit: **the audit
does not cover it** (see "Signing-key setup feedback" and "Review of `235c79c` and the Step 7 relay
fix" below). Nor does it cover `691ca47`, which adds the Step 7 relay fix in `src-tauri/src/ssh.rs`.

File and line numbers in the Low items below refer to `072e1ee`; later commits have moved some (for
example, the `git.rs` 1046 item is at line 1068 in `235c79c`).

No Critical, High or Medium findings. Checked against the code: provider requests go through Rust
while SDKs and parsing stay in JavaScript; the seven approved hosts; HTTPS only, no IP address,
`localhost`, user name or non-standard port; GET and POST only; listed headers with printable ASCII
values of at most 512 bytes; redirects re-checked per hop, at most 3, key added per allowed hop and
never sent to a refused destination; connect 15 s, headers 60 s, idle 120 s, overall 15 min;
cancellation at every stage; error bodies limited to 32 KiB; keys added in Rust, never returned
to the page, not logged (no logging plugin; `Debug` types hold no secrets; errors are fixed
sentences); GitHub account (git credential helper) and GitHub Models key (Settings → AI) separate,
with no fallback; Windows Job Object clean-up; `Zeroizing` on the main secret paths. Open Low
items (accepted for now, each with a known fix):

- A request removed by the sweep after its deadline, with no read in progress, is reported to the
  page as cancelled rather than timed out (`src-tauri/src/ai_http.rs` 612–614 and 702–704).
- The device-flow limit is checked, unlocked while GitHub is asked, then checked again, so
  simultaneous sign-ins can each contact GitHub, though at most 4 are kept (`ai_http.rs` 937–947).
- Some secret copies aren't wiped: `read_json`'s growing buffer (895), the form body with the
  device code (878), and the `access_token` inside the parsed JSON (1014).
- On Windows, clearing the job's kill limit before closing ignores failure; if it failed, helper
  processes left after a successful read would be ended (`src-tauri/src/git.rs` 1046).
- The chunk that crosses the 32 KiB error-body limit has already arrived from Rust before it is
  discarded; Rust hands over chunks as the network delivers them (`src/ai.ts` 177).
- Older than Step 9: a key typed into Settings reaches Rust as a plain `String` in `ai_key_set`
  (`src-tauri/src/ai.rs` 65; from Step 1).

**Signing-key setup feedback** (commit `235c79c`, on this branch, after a Windows manual test; made
after the final audit, so not covered by it)

On Windows, adding Still's signing key failed because the personal access token lacked "SSH signing
keys: write"; the key was then added by hand, GitHub said it was "already in use", and Settings kept
showing Copy and Open GitHub with no way to confirm whether the key was on the account. Changes:

- **Rust (`src-tauri/src/git.rs`):** upload outcomes are told apart (`added`, `already-in-use`,
  `auth-failed` for 401, `no-permission` for 403/404, `network`, `failed: GitHub answered N`), with no
  raw error text. A new read-only check asks GitHub's public list of the account's signing keys
  (`GET /users/{login}/ssh_signing_keys`, no token sent, so it works whatever the token may do) whether
  this public key is there, comparing key type and data only (GitHub drops comments): `registered`,
  `missing`, `unknown-account`, `rate-limited`, `no-account`, `network` or `failed: …`. Every attempt
  to add the key ends with this check, because an error doesn't prove the key is missing and "already
  in use" doesn't prove it is on this account. The login comes from the signed-in account; if the page
  doesn't know it, from `GET /user` with the token; a name that isn't a valid GitHub user name is never
  sent. New commands `git_signing_register` (adds the existing key again; never makes a new key) and
  `git_signing_check` (checks only); `git_signing_set`, `git_signing_register` and `git_signing_check`
  are limited to the main window. Found while reviewing this change: git lets `user.signingkey` name a
  *private* key file, and Still read that file as "the public key", so its text could reach the page,
  the upload and messages. Only a single public-key line is now accepted (from the matching `.pub`
  file when the setting names a private key); anything else gives an empty key.
- **Settings (`src/signingStatus.ts`, `src/SettingsView.tsx`):** three separate steps (key on this
  computer, added to GitHub, confirmed on GitHub). "Signing is ready" only when GitHub's list confirms
  the key; otherwise "Signing setup isn't finished". Each outcome has its own explanation and next step
  (for a token without permission: the exact permission "SSH signing keys: Read and write", or "Sign in
  through the browser", then Try again). After "already in use" Still doesn't ask for the key to be
  added again; it checks the account and offers the key list on GitHub. Check again (also run when
  Settings opens with signing on), Try again, Copy and Open GitHub each report what happened. Only the
  public key is shown or copied.
- **Tests:** Rust `git::signing_tests` (4 new, local stand-in server: each upload answer; the check's
  answers, no token sent, invalid names never sent; the combined flows; a private key named by `user.signingkey` is never returned) and the updated upload test;
  Node `npm run test:signing` (18 checks over `signingStatus.ts`, including invariants over all 162
  combinations of upload result, check result and account: "ready" or "Confirmed" only when GitHub
  lists the key, "accepted" only after a 2xx, never "add it again" after "already in use", never a
  new key, never key material in a message); a desktop check of the signing section (10/10, throwaway
  home, nobody contacted). Mutation checks: treating "accepted" or "already in use" as ready, or offering
  Copy/Open after "already in use", make `test:signing` fail.
- **Local results for `235c79c`** (Linux container; not CI evidence): at the commit, `cargo test`
  414 passed, 0 failed, 2 ignored; `npm run test:signing` 18/18; TypeScript check passed; Clippy
  16 existing warnings, none in the changed code; the Windows target (`x86_64-pc-windows-gnu`)
  compiled (compile only, nothing run). Before the last change in the commit (the private-key
  check): the desktop check of the signing section 10/10; `test:sensitive` 79/79, `test:agent`
  35/35, `test:run-env` 39/39, `test:provider-fetch` 100/100; production build passed. Rerun with
  the Step 7 relay fix in the tree (before it was committed as `691ca47`):
  `cargo test -- signing_tests sensitive_commands` 17/17, `npm run test:signing` 18/18, TypeScript
  check passed.
- **Manual check (Windows, to do):** with signing on and signed in, open Settings → Projects: it should
  say "Signing is ready" if the key is on the account (the reported case), or explain what is missing.
  With a token lacking the permission, the message should name "SSH signing keys: Read and write" and
  offer Try again; after adding the key by hand, Check again should report it as confirmed and stop
  showing Copy and Open GitHub.
  Reported result (Windows, by hand, not CI): registration confirmed for the account `Yuyao24` and
  a README commit shown as Verified on GitHub (see the Windows results). The permission error with
  a personal access token lacking "SSH signing keys: write" was seen with the earlier flow, before
  `235c79c` (the report above). The new flow has not been tried on Windows or against GitHub with
  such a token; its handling of that answer (`no-permission` and the message naming the
  permission) is covered only by the automated tests, against a local stand-in.

**Step 7 relay fix for Windows** (`src-tauri/src/ssh.rs`; commit `691ca47`, after the final audit,
so not covered by it)

- **Failure:** on Windows, `ssh::step7_tests::at_most_32_connections_are_read_at_once_and_slots_come_back`
  failed every time (see the Windows results above): with all 32 connection slots in use, the 33rd
  connection got an empty reply instead of the rejection reply.
- **Root cause:** a connection refused for having no free slot is never read. The relay wrote the
  rejection reply and closed the socket while the client's request was still unread, or before it
  had arrived. Closing a TCP socket with unread data, or receiving data after closing, makes the
  system reset the connection instead of ending it normally. On Linux the client keeps the reply it
  had already received; on Windows a reset discards data the client has received but not yet
  read, so the reply was lost. Confirmed on Linux: in that case the client's socket was left with a
  reset error after it read the reply, and not when the client sent nothing. The Windows half
  (discarding unread data on a reset) is documented system behaviour, consistent with the empty
  reply; it was not traced on Windows.
- **Design:** after the reply, only the sending side is ended, so the client sees the reply and
  then the end of the stream at once (rejection stays immediate). The connection is then handed to
  a `Closer`, which reads and discards what the client sends and closes once the client has closed,
  or after 2 seconds (`LINGER`), or once more than 8 KiB (`MAX_REQUEST`) has been read, whichever
  comes first. At most 256 connections (`MAX_LINGERING`) wait, served by one thread; beyond that, or
  if the thread can't start, a connection is closed at once as before. Waiting connections hold no
  connection slot and are never authenticated; what they send is never parsed. Closing the relay
  closes them all. Every rejection path uses it (refused at once, throttled, throttle full or
  closed). Unchanged: the 32-connection limit, the identical rejection reply, the throttle.
- **Regression tests (2 new):** `a_refused_connection_ends_normally_whenever_its_request_arrives`
  (all slots full; the request sent at once and only after the reply; requires the full reply, a
  normal end of stream and no reset) and `rejected_connections_wait_to_close_within_bounds` (at most
  256 waiting, all closed after 2 seconds even if the client stays open, a client that keeps sending
  closed after 8 KiB, nothing kept after the relay closes). With the old close put back, both fail
  on Linux ("the relay reset the connection").
- **Linux results** (Linux container; not CI evidence; run on the same change before it was
  committed as `691ca47`): Step 7 tests 22/22, and 22/22 in each of
  20 consecutive runs (440/440); `cargo test` 416 passed, 0 failed, 2 ignored; Clippy 16 existing
  warnings; the Windows target compiled (compile only).
- **Windows results** (run by hand and reported; not CI evidence; run on the same change, applied
  as a patch, before it was committed): see the Windows results above (Step 7 tests 440/440 over
  20 runs; full suite 380 passed, 0 failed, 2 ignored). No CI or macOS run.

**Review of `235c79c` and the Step 7 relay fix** (read-only, by the same assistant that wrote
both changes, so not an independent audit)

No Critical, High or Medium findings. Checked:
- **Signing key:** the token goes only to `https://api.github.com` (the address is fixed in Rust).
  The key-list check sends no token. `ureq` drops the `Authorization` header on redirects (its
  default, `RedirectAuthHeaders::Never`). The login is checked (letters, digits, hyphens, at most 39)
  before it is put in the address. The three signing commands are limited to the main window.
  Answers are read with limits (64 KiB, 1 MiB) and a 15-second limit. Only fixed result words reach
  the page, never GitHub's text. Only a public key line is ever returned, uploaded or shown.
- **Relay fix:** the drain is limited in time, bytes, count and threads, as above. Draining reads
  only from connections that already got the rejection reply, and never parses what it reads.
- Low, accepted:
  - The key-list check reads only the first 100 keys, so an account with more could show the key as
    missing.
  - The login sent by the page is used for the check when it is valid, so a page that names another
    account changes only what Settings shows. Nothing is sent with a credential, and a compromised
    page is outside this step (M1).
  - The `Bearer` header string is an ordinary copy of the token, as in the earlier GitHub requests.
  - A client that keeps the connection open past 2 seconds and keeps sending can still get a reset.
    It already has the reply and the end of the stream by then.
  - The new reset check relies on how Linux reports a reset (a pending socket error). On macOS it
    has not run.

**Cancellation race fix** (`src-tauri/src/ai_http.rs`, `src/ai.ts`; committed after `3fd2f50`;
found in a read-only review of draft PR #1 by the same assistant, so not an independent finding)

- **Race:** `Requests::register` checked the early-cancel list under one lock, released it, then
  added the request to the live list under another; `Requests::cancel` checked the live list, then
  the early list. A cancel landing between the two steps found the request in neither: it was
  noted as an early cancel and the request was still sent. On the page, the abort had already set
  `open = false`, so the follow-up cancel after the start answered sent nothing, and the response
  stayed in Rust until the abandoned-request sweep removed it (300 s unread; the sweep runs every
  60 s, so up to about 360 s). The request was sent only to the provider the user chose; no
  credential was exposed.
- **Rust fix:** one lock order, `live` then `early`. `register` and `cancel` both hold the live
  list while they look at the early list, so a cancel is either noted before `register` checks
  for it, or finds the request registered and cancels it. Unchanged: early-cancel notes (300 s,
  at most 1,000), id checks, the abandoned-request sweep, timeouts and cancel results.
- **Page fix:** when the start answers after an abort, the page always sends `ai_fetch_cancel`
  again rather than relying on the first one (harmless if the first worked).
- **Regression tests:** Rust `a_cancel_arriving_while_a_request_registers_is_never_lost`
  (a test-only hook, absent from normal builds, pauses `register` inside the window for 300 ms
  while another thread cancels; requires the request to end up cancelled and nothing left
  registered; with the fix the result doesn't depend on timing, and catching the old behaviour
  only needs the cancel to finish within the pause), and page check "a cancel lost before the
  start reached Rust is sent again once the start answers" (the test stand-in keeps no
  early-cancel list, so the first cancel is lost). With the old lock order the Rust test fails
  (`Noted` instead of `Running`); with the old page cancel the page check fails (100/101).
- **Linux results** (Linux container; not CI evidence): new Rust test 20/20 runs;
  `cargo test -- ai_http` 44/44; `test:provider-fetch` 101/101; `test:agent` 35/35,
  `test:sensitive` 79/79, `test:run-env` 39/39, `test:signing` 18/18; TypeScript check passed;
  full `cargo test` 416 passed, 1 failed, 2 ignored (the failure is the known intermittent Step 4 test
  `quarantine::tests::history_keeps_ordinary_files_privately_with_meta`, which this fix doesn't
  touch and which also failed before it); Clippy 16 existing warnings, none in `ai_http.rs`; the
  Windows target compiled (compile only).
- **Windows results** (the developer's Windows PC, run by hand and reported; not CI evidence; the
  same change applied as `step9-cancel-race-fix.patch`): full `cargo test` 381 passed, 0 failed,
  2 ignored; `cargo test -- ai_http` 44 passed; `npm.cmd run test:provider-fetch` 101/101;
  `npm.cmd run test:signing` 18/18; TypeScript check and production build passed.
- **Not run:** CI and macOS.

**CI workflow additions** (`.github/workflows/build.yml`, commits `4636f97` and `09799a7`; **not yet
run**: no CI run has used them, so they are not evidence of anything yet)

- **Linux:** a "Signing status checks" step runs `npm run test:signing`, after the other Node checks.
- **macOS:** a "Rust tests (macOS)" step runs the full Rust suite as
  `cargo test --locked -- --skip run_env`, after the existing macOS steps. The `run_env` tests are
  skipped there because they already run against the temporary keychain in "Run environment
  credential tests". Before this, macOS ran only those and the `safe_fs`, `remote` and `quarantine`
  tests.
- Publishing, signing, tagging and the update manifest are unchanged; both steps run before the
  publish step, which still runs only on `main`.

**Unverified** (manual checks still needed; no CI run)

- **Windows:** the signed-in account read through Git Credential Manager for pull requests
  (private repository list, files and a comment, with no console window flashing); the
  signing-key setup feedback above, with and without a signed-in account and with a token lacking
  "SSH signing keys: write". (The hanging-helper check passed, and the signing key was confirmed on
  GitHub with a Verified commit; see the Windows results above.)
- **GitHub:** pasted-token sign-in (including a revoked token rejected by GitHub); the
  pull-request view listing, showing files and commenting, signed in (private repository) and
  signed out (public repository, no credential sent). (Device-flow sign-in passed; see above. On
  Windows the comment input was enabled, but no comment was submitted, so submitting a comment is
  unverified.)
- **Providers other than DeepSeek:** model lists and inline suggestions with a real provider; a
  wrong key shows Still's own "rejected the key" message. GitHub Models can no longer be tested
  (retired upstream, see above).
- **macOS:** no build or test has run.
- **CI:** no run for any Step 9 commit.
