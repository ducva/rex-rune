# Tabs by state (#276)

Based on [Dominic Rubas's terminal inventory and sidebar](https://github.com/shuv1337/rex-rune/issues/276),
adapted to the local tab, workspace and activity models on `f0147521`.

## What is listed

One row is one known tab of a connected host. A session the status sweep has
not reached yet can have no rows. The rail applies the sidebar host filter
with its active-host exception, regardless of the old session tree's disclosure
state. Both surfaces show Activity coverage while results are incomplete.
Machine counts include folded rows and wait for that machine's sweep to finish.
The finder includes all connected hosts and all runs. Neither surface
subscribes, attaches, acknowledges activity or asks for titles, processes
or layouts. Only the ordinary Sidebar position requests session-tree prefetch.

The tab keeps its explicit label or the cached title the toolbar would use.
In place of a default label without a title it shows `<session> tab <n>`.
The finder matches this name, the machine and the first line of the displayed
message. It never inspects a terminal buffer. Additional metadata for unopened
sessions is a [separate decision](https://github.com/shuv1337/rex-rune/issues/342).

## Order and selection

Display Needs you, Idle, Running, Paused, Done, omitting empty sections.
Resolve conflicts in a different order:

1. Muted or Activity in tabs off: Idle, without a word, message or age.
2. Blocked, error, failed progress or an unseen bell: Needs you.
3. Paused progress: Paused.
4. Working or active or indeterminate progress: Running. Keep the row in
   Running for two seconds across a gap, unless trouble or a pause intervenes.
5. A Done record or an unseen completion: Done. Everything else: Idle.

The existing Activity clock orders each section newest first. Unknown ages
come last. Ties retain saved host order, then Rex session and tab order.
Percentages do not reset clocks. A single visible-list deadline covers holds
and elapsed labels. Running shows the first three and the focused tab;
Show all is window-local. Done is never folded.

`session.switch` opens Find a terminal while this rail is visible. Switch
session stays available through Commands and the session button. Closing the
sidebar restores toolbar tabs and the ordinary switcher. A finder selection
follows `(HostId, session, window)` across updates and hold expiry. Enter
refuses a vanished row. Explicit choices go through Activity navigation,
including focus of an existing split. Only the keyboard slot is selected.
Closing a tab never selects another machine on account of state order.
The tab menu, double-click rename and middle-click close use the captured
target and normal confirmation policy. Sorted rows do not accept reordering
drags. Tab numbers and relative moves still refer to the session's own order.
Known limit: if opening a tab reorders the rail between clicks, a double-click
may not start rename.

## Checks

- `terminals_tests` exercises classification, folded counts, cached names,
  duplicate IDs across machines, clocks, filter visibility, offline Retry,
  incomplete coverage, a host wake between press and release, and selection
  as the first result arrives or a hold expires. Its local listing
  test observes the host command queues while opening, expanding, searching
  and dismissing the finder.
- `settings` and `settings_tests` cover legacy files, the two-key merge,
  search, fitting and saving. `command_tests`, `menu_tests`, `slots_tests`
  and `independent_tab_tests` cover dispatch, rebinding, workspace focus
  and the client's own active tab.
- `scripts/status-sweep-private.py --bench 12` on a disposable private server
  matched the [sweep baseline](M3.2-status-sweep.md#results): 11 background
  layout reads and 88 background status reads for 12 sessions, 60 tabs and
  96 panes. The script counts all detached status reads now. Matching the
  96 distinct block IDs in `wire.json` to `before.json` puts eight in the
  selected session. All eight title and eight process reads, and all attaches,
  were for that session. Views, sizes and owners matched before and after.
  This measures the worker; the UI command-queue test checks that the new
  surfaces do not add requests.

For each capture use a fresh directory and a separate invocation. `REX_276`
is `rail`, `reading`, `machines`, `finder`, `filtered` or `settings`, followed by `-dark`
or `-light`, optionally `-min` for 640×480 with toolbar buttons hidden
instead of 1024×700. The fixture has eight machines, two offline.

```sh
xvfb-run -a env -u RUNE_GPU_BACKEND \
  VK_DRIVER_FILES=/usr/share/vulkan/icd.d/nvidia_icd.json \
  REX_276=rail-dark REX_TEST_SNAP_DIR="$(mktemp -d)" \
  cargo test --locked --all-features --bin rex-rune by_state_draw -- --ignored --nocapture
```
