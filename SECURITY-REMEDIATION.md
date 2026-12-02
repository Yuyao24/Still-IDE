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
