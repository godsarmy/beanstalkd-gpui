---
type: Development Plan
title: beanstalkd-gpui Development Plan
description: Desktop client milestones, UX review, and acceptance checks for monitoring, inspecting, and managing Beanstalkd jobs.
status: stable
tags:
  - beanstalkd
  - rust
  - gpui
---

# beanstalkd-gpui Development Plan

Beanstalkd GPUI is a native macOS, Windows, and Linux client that connects directly to Beanstalkd. It supports monitoring, job inspection, and queue administration.

## Current app behavior

- Tube rows expand inline to show **Actions** and **Stats**. The three Peek actions open a job card in Jobs and leave the queue unchanged.
- **Reserve next** opens or reveals the reserved job card in Jobs. The header shows **Reserved** and a live countdown. The card’s bottom action row provides **Release**, **Delay job…**, **Bury job**, and **Delete job**. When the reservation expires or its connection closes, the app refreshes the job state and removes the reservation controls.
- **Timestamp format** switches dashboard updates, job observation times, and Activity history between UTC and system local time. Open tabs use the new format immediately.
- Active reservations use blue text. The server tab uses a green checkmark when connected and a red icon when offline. Server connection errors use a red heading.
- The [README walkthrough](../../README.md#connect-and-inspect) documents the current labels and navigation. The UX review, milestone tracker, and older local regression evidence below record the earlier design and its verification.

Before tagging, check formatting, Clippy, and the Rust tests including the ignored live Beanstalkd integration test. The [native builds workflow](../../.github/workflows/native-builds.yml) runs on `main` and version tags. A version tag publishes a GitHub prerelease when all five native builds succeed.

## UX review · v0.1.2

This review covers a macOS walkthrough with a temporary Beanstalkd 1.13 server, four tubes, and 25 jobs, plus a review of the connection, lookup, and reservation code. M8 covers validation with users.

| Task | Friction observed in v0.1.2 | Milestone |
| --- | --- | --- |
| Inspect a job safely | **Consume** is the strongest button beside the three Peek actions. It immediately reserves a job. Collapsing the tube leaves a small bookmark as the only indication of which tube owns the reservation. | M5 |
| Work in a small window | At 520 px wide, a long tube name overlapped counts. At the minimum height the composer opened with **Close** and **Send** out of view. | M5 |
| Find a backlog or a job | At the default 820 × 700 size, even four tubes pushed the job ID field below the fold. Opening the first tube put pause controls above Peek and the resulting payload below the window. | M6 |
| Connect or recover | First launch points to a distant **+**. The menu exposes only three recent profiles. After a failed refresh the old counts remain visible without a timestamp, and **Reconnect** lives in a tab menu. | M7 |

### Implementation order

Use M5–M8 as the current work list. M1–M4 document the existing behavior and earlier release checks. Capture baseline views before changing the UI. Keep each step buildable and run its regression checks as it lands.

| Step | Deliverable | Main files |
| --- | --- | --- |
| [M5](#m5--prevent-accidental-writes-and-fix-clipped-controls) | Safe actions, persistent reservation access, small-window fixes | `main.rs`, `jobs.rs`, `lookup.rs`, `connections.rs` |
| [M6](#m6--build-the-two-panel-dashboard) | Independent panels, sorting, lookup history, payload viewer | `main.rs`, `lookup.rs`, `preview.rs`, `jobs.rs` |
| [M7](#m7--make-connections-and-recovery-self-explanatory) | Saved connections, status and recovery, send form | `connections.rs`, `profiles.rs`, `main.rs`, `jobs.rs` |
| [M8](#m8--verify-the-redesigned-workflows) | Regression evidence and updated walkthrough | `tests/`, Rust test modules, `README.md` |

Keep the existing per-tab state, separate monitoring and action connections, and read-only Peek semantics. Keep network work off the UI thread. Use the existing theme and GPUI controls. Preserve the distinction between inspecting the next job in a queue and looking up a known ID. Neither operation lists every job in a tube.

### Proposed dashboard

Connect → find a tube by name or count → peek → read the payload. A known job ID goes straight to lookup across all tubes on the active server.

```text
[Local]  [Staging]  [+]                                                            [Settings]
Local · 127.0.0.1:11300 · Connected      Updated 4 s ago   [Refresh] [Auto-refresh every 5 s]
Ready 16     Reserved 0     Delayed 9     Buried 0                [Server details] [Send job]

[Filter tubes…       ]                    4 of 4 │ [Tube] [Jobs (3)]
Tube          Ready ↓  Reserved  Delayed  Buried │
─────────────────────────────────────────────────┼───────────────────────────────────────────
> webhooks         12         0        6       0 │ webhooks                     [Reserve next] [Pause tube]
  billing           3         0        2       0 │ Inspect without reserving
  receipts          1         0        1       0 │ [Peek Ready] [Peek Delayed] [Peek Buried]
  default           0         0        0       0 │ Job #8 · Ready when peeked
                                                 │ { "event": "order.created" }
```

Everything above the horizontal rule stays in place. **Jobs (3)** opens the pinned **Find job by ID** form above three lookup cards. Each body scrolls independently when it overflows. Below 800 px, opening a tube or choosing the **Jobs (n)** shortcut replaces the list. **Back to tubes** restores the list.

## Technical decisions

- Start with GPUI Kit 1.0.0 and commit the application's Cargo lockfile. Borrow Aurora's server → tube → job workflow and design a desktop layout around it. [GPUI Kit release](https://github.com/longbridge/gpui-kit/releases/tag/v1.0.0) · [Aurora](https://github.com/xuri/aurora)
- Use the async `mamenoki` TCP client behind an app-level adapter for server stats and tube discovery. Schickling's client is published as `beanstalkd` 0.4.1. It supports blocking TCP and server stats, but its public API lacks `list-tubes`, `stats-tube`, and `peek`. The separate `beanstalkd-rs` 0.3.0 crate imports Unix sockets unconditionally. Validate a byte-oriented client before implementing binary job previews. Keep network operations off the UI thread. [Mamenoki](https://docs.rs/mamenoki/0.1.1/mamenoki/) · [Schickling client source](https://docs.rs/crate/beanstalkd/0.4.1/source/src/beanstalkd.rs) · [beanstalkd-rs source](https://docs.rs/crate/beanstalkd-rs/0.3.0/source/src/lib.rs)
- Use tube counts and individual job previews. The protocol exposes lookup by ID and peeks for ready, delayed, and buried jobs in the connection's selected tube. [Beanstalkd protocol](https://github.com/beanstalkd/beanstalkd/blob/master/doc/protocol.txt)

## Run locally

Start Beanstalkd in one terminal with `beanstalkd -l 127.0.0.1 -p 11300`. In another, run `cargo run --locked`. Choose **New connection** on the welcome screen. Use **+** to add another server, open a recent profile, or browse **All connections**. Use **Rename server** below the server metrics to change the tab name. Select **Retry** in the server view to reconnect after a failed refresh. The **Settings** menu includes the auto-refresh interval, timestamp format, and appearance. Profiles, appearance, timestamp format, and refresh interval are stored in `beanstalkd-gpui/connections.json` under the OS user configuration directory. The last selected saved server opens at startup. Use `cargo run --locked -- HOST:PORT` to open a temporary endpoint.

Run `cargo test --locked` for unit and connection error tests and `cargo test --locked -- --ignored` for the live test, which starts its own temporary Beanstalkd process from PATH.

## App icon and packaging

On macOS, run `./scripts/package-macos.sh` to build `target/macos/Beanstalkd GPUI.app` for the host architecture. The script generates the bundle’s `.icns` from the [shared SVG](../../assets/app-icon.svg) and signs the bundle locally with an ad hoc signature.

Use the same SVG as the source for a multi-size `.ico` when adding Windows packaging and as the scalable launcher icon when adding a Linux package.

## Milestone tracker

These milestones record the implementation at each stage. In particular, the reservation dialog and separate Tube inspector in M5 and M6 preceded the Jobs card workflow described in the [release baseline](#v030-release-baseline). Check an open item when its acceptance condition passes and add supporting evidence when available.

### M1 · Prove the stack

- [x] Confirm the local Beanstalkd binary works. Beanstalkd 1.13 answered `stats` and `list-tubes` on a temporary loopback port, then the test process was shut down.
- [x] Open a GPUI Kit window and display server stats and tube names through the Rust client adapter.
- [x] Add an integration test that starts an isolated Beanstalkd process, seeds a uniquely named tube, checks stats, lists tubes, peeks at the seeded job, and tears down the process. Keep the seed connection alive while checking the tube.
- [x] Verify connection refusal and stalled responses on macOS. The window rendered its loading state during the stalled request and displayed the timeout after three seconds.
- [x] Build and launch the prototype on macOS Apple Silicon. Verified the rendered server overview and seeded tube against Beanstalkd 1.13.
- [ ] Build and launch the prototype on Windows.
- [ ] Build and launch the prototype on Linux.

### M2 · Build the read-only dashboard

- [x] Save and rename connection profiles. Open each server in its own tab with independent tube selection, job inspection, reservations, and auto-refresh. Closing a tab keeps its profile and confirms when a reservation is held.
- [x] Show connection state, server stats, and a searchable tube table with ready, reserved, delayed, and buried counts. The live test checks all four counts against a seeded tube.
- [x] Show stats for the selected tube. Manual refresh updates the table and keeps the selection when the tube still exists.
- [x] Add optional five-second auto-refresh, off at startup. Keep the selected tube and preview visible during refresh. Run one refresh at a time per tab and keep responses scoped to their tab.
- [x] Verify empty, disconnected, loading, and reconnect states against a real server. On macOS with local Beanstalkd 1.13, the empty tube reported no ready jobs, pausing the server exposed the initial loading state, and stopping it showed Offline while retaining the last snapshot. After restart, the tab's Reconnect action restored the dashboard and Peek Ready displayed a newly seeded job that stayed ready.

### M3 · Inspect jobs and ship the first public release

- [x] Peek at the next ready job in the selected tube. Show the job ID, state at peek time, and a plain-text payload preview. Handle an empty tube and request errors.
- [x] Peek at the next delayed or buried job in the selected tube. The live test checks that both jobs retain their state after inspection.
- [x] Look up a job by ID across all tubes. Show the tube, state, priority, and text preview. Handle missing jobs and jobs deleted between the payload and metadata requests.
- [x] Show additional job metadata, format valid JSON, and display binary payloads in hex. Peek, lookup, and reservation previews preserve the original bytes, including surrounding whitespace and line breaks.
- [x] Use an integration test to verify that inspection leaves a ready job available for a separate worker to reserve.
- [ ] Package the read-only release for macOS, Windows, and Linux. Smoke-test each artifact by connecting to a real server, opening a tube, and inspecting a seeded job.

### M4 · Add admin actions

- [x] Send a message from a composer with an explicit server, tube, priority, delay, and time to run.
- [x] Consume from a selected tube. Keep the reservation connection open so the reserved message can be deferred or canceled before it expires.
- [x] Cancel a reserved or looked-up job with explicit confirmation. The live test covers send, consume, defer, and cancel.
- [x] Add kick by job ID and pause or resume a tube. Use **Make ready** in Job Lookup and **Pause tube** or **Resume tube** in the selected tube. The live test verifies that a pause blocks new reservations, Peek still sees the ready job, and Resume makes the job reservable again.
- [x] Bury a reserved job while keeping its priority. The live test verifies that the job can be peeked while buried and moved back to Ready by ID.
- [x] Use separate monitoring and action connections. Set the target tube before issuing commands that depend on connection state.
- [x] Test successful, rejected, and ambiguous write outcomes. The live test checks successful writes, a rejected pause on a missing tube, and a send that Beanstalkd accepts while a proxy withholds the reply. On macOS, the composer reported **Outcome unknown** and directed the user to inspect the queue before retrying. The job was ready and the app sent it only once.

### M5 · Prevent accidental writes and fix clipped controls

Start here. Make these safeguards work in the current dashboard, then carry them into M6. Update the affected desktop tests in the same change as each label or interaction. Keep the server commands, profile format, and pinned GPUI Kit dependency intact.

#### M5.1 · Separate inspection from administration

- [x] In [src/main.rs](../../src/main.rs), change `job_inspector` and `tube_details`. Put the tube name, **Inspect without reserving**, and the three Peek buttons above stats and administrative controls. Give **Peek Ready** the strongest emphasis. Keep **Peek Delayed** and **Peek Buried** visible. Selecting a tube only selects it.
- [x] Put **Reserve next**, **Pause** or **Resume tube**, and **Kick Jobs** in the expanded tube’s **Actions** section. Show the target tube and an editable duration in the pause dialog. Keep Peek available on paused tubes.
- [x] In [src/jobs.rs](../../src/jobs.rs) and [src/lookup.rs](../../src/lookup.rs), use the same **Delete job** confirmation for both paths. Name the endpoint, tube, and job ID. State that deletion is permanent. Focus **Cancel** first. Escape cancels. Give only the final **Delete job** button danger styling. Check the original target is still valid before dispatch, especially if a reservation expired while the dialog was open.
- [x] Preserve state-specific actions. A ready lookup result supports **Delay job**, a delayed or buried job supports **Make ready**, and queued jobs support deletion. Manage this app’s reservation through **Release**, **Delay job…**, **Bury job**, and **Delete job** on its owning connection. Keep the existing restrictions on jobs reserved by other workers. Use “Deleted job” in success feedback.

**Pass when** a separate worker can still reserve a peeked job, canceling either deletion leaves the job intact, and double-clicking a pending action sends at most one command.

#### M5.2 · Keep a reservation reachable

- [x] Keep one `Worker` per `Dashboard` and display **Reserved #ID** on the owning server tab, including when that tab is inactive.
- [x] Open or reveal the reserved job in Jobs after reserving it. Keep its card available when selecting another tube, filtering out the owner tube, or losing the monitoring connection. Disable the card’s close control while the app owns the reservation. Closing the server tab warns that it releases the job.
- [x] Show the remaining time beside **Reserved** without extending the reservation. Refresh the job state and remove the reservation controls on expiry.

**Pass when** filtering out the owner tube leaves the card and its actions available in Jobs. Delaying that job affects only the selected job. A short reservation expires without a lingering badge or enabled delete confirmation.

#### M5.3 · Handle small windows

- [x] Retain the 520 × 320 minimum and 820 × 700 default. Use the available content bounds for layout. When a table row would overlap, stack the name above labeled counts. Let long names truncate in the list and expose the full name on selection. Keep counts legible, including large values.
- [x] Bound the connection editor, composer, reservation dialog, and confirmations to the viewport. Keep title and action row visible, scroll only the form body when necessary, and reveal the first invalid field. Return focus to the opener on dismissal. While a write is pending, keep its progress visible and prevent repeat submission.

**Pass when** a user can connect, edit send options, read an error, cancel, and manage a reservation at minimum size without resizing or reaching an offscreen button.

### M6 · Build the two-panel dashboard

Implement M6.1–M6.5 in order. The key interaction is **two independent vertical scrollbars**. The left one scrolls tube rows. The right one scrolls the active inspector or job results. The job ID field remains fixed while results move beneath it.

#### M6.1 · Replace the page scroll with bounded panels

- [x] In `Dashboard::render`, remove the single `dashboard` vertical scroll container around the overview, tube table, and lookup. Keep `Connections` as the owner of server tabs. Use a full-height column with fixed controls followed by a workspace that fills the remaining height. Keep the existing horizontal tab strip independent.
- [x] Replace the repeated app title and tall overview cards with endpoint, connection state, last update, **Refresh**, **Auto-refresh**, and **Send job**. Put Ready, Reserved, Delayed, and Buried totals on one compact line. Show version, uptime, and connection count on the update line. Use M7.2 for freshness and errors.
- [x] Give each panel a fixed toolbar and a separate bounded body. Apply `flex_1()` and `min_h_0()` through the shrinking flex ancestors, `min_w_0()` on both columns, and prevent rows and cards from shrinking to avoid overflow. Keep toolbar, column headers, and scrollbars aligned. Reserve space so the thumb never covers numbers or action buttons.

| Area | Stays in place | Scrolls vertically |
| --- | --- | --- |
| App and server | Tabs, server controls, summary, active reservation | Nothing |
| Left panel | **Filter tubes**, result count, sort controls or column headings | Tube rows only |
| Right panel | **Tube** and **Jobs (n)** tabs, with **Find job by ID** and **Look up** pinned in **Jobs** | Selected tube details or the full stack of job cards |
| Dialog | Title and footer actions | Form or reservation body, when needed |

Use these starting dimensions in logical pixels. Centralize the decisions in a testable layout helper. Adjust measured spacing if needed to pass the size checks.

| Available width | Layout and behavior |
| --- | --- |
| 1,080 and above | Two panels with a divider. Start the left at 46% with at least 480 px. Show Tube, Ready, Reserved, Delayed, and Buried if they fit. Use stacked rows when the actual content needs more room. |
| 800–1,079 | Keep both panels visible at the default size. Give the left about 44% and use stacked rows with the tube name above a strip of counts and muted labels. Use compact sort controls. Let Peek buttons wrap. |
| 520–799 | Show one body at a time. Start with the tube list. Keep **Filter tubes** and a **Jobs (n)** shortcut above it. Opening a row or the shortcut shows the corresponding tab with **Back to tubes**. Back restores the list. |

At short heights, condense the fixed header first. Keep the endpoint, status, four totals, active search controls, and reservation access visible. Leave room for at least one usable row or result. At 820 × 700, show the tube filter, the search field when **Jobs** is selected, and at least four tube rows without scrolling.

#### M6.2 · Wire the scrollbars and preserve position

- [x] Create persistent GPUI `ScrollHandle` values per server tab for tube rows, tube details, and lookup results. Render only the active right body. Keep handles outside `render` and scope element IDs to the tab, panel, and job or tube. Each visible overflowing body gets its own draggable vertical thumb. Use the theme’s visibility behavior and hide an unnecessary scrollbar when content fits.
- [x] With the pinned kit, import `gpui_kit::component::scroll::ScrollableElement`. Use a relative frame around a uniquely identified, bounded body with `overflow_y_scroll()` and `track_scroll(&handle)`. Attach `vertical_scrollbar(&handle)` to that frame using the same handle. Place fixed controls outside the frame. Make rows or cards direct scroll children if using `scroll_to_item` or `scroll_to_top_of_item` by index.
- [x] Wheel and trackpad input move the body under the pointer. Dragging a thumb affects its own panel only. Page Up, Page Down, Home, and End operate on the focused list or results. Respect editing keys in focused inputs. Reaching an edge must leave the other panel stationary. Keep the panel’s keyboard focus visible.

| Event | Left panel | Right panel |
| --- | --- | --- |
| Filter or explicitly change sort | Start at the first match. Keep selection by tube name. | Keep the current view and position, even if the selected tube is filtered out. |
| Open a different tube | Highlight the row and move only enough to reveal it. | Show **Tube** at the top. Clear the prior tube’s peek. Preserve lookup cards and their offset. |
| Submit a valid ID | Preserve filter, sort, selection, and scroll. | Show **Jobs**. Reveal the requested card or status. Leave ID input ready for the next lookup. |
| Switch **Tube** / **Jobs**, resize, or switch tabs | Restore the previous visible row and focus where possible. | Restore the corresponding view and offset. Keep the draft ID, cards, and preview. |
| Refresh counts manually or automatically | Anchor by first visible tube name when ordering changes. Clamp if it disappears. | Preserve focus, preview, cards, and offset. Never rerun Peek or lookup on a timer. |
| Dismiss or refresh one card | No movement. | Keep the current reading position when possible. Clamp to the remaining content and move focus to a surviving control. |

**Pass when** both panels overflow and either can move from top to bottom while the other panel, both search fields, and server summary stay still. Verify with a wheel or trackpad, thumb dragging, and keyboard. Resize across both breakpoints and back without losing the selected tube or results.

#### M6.3 · Make the tube list easy to scan

- [x] Split `tube_table` into toolbar, headings, and rows. Remove inline expansion. Make the full row clickable and keyboard selectable, with distinct hover, focus, and selected states. Arrow keys move focus, Enter opens the focused tube, and selecting the same tube again keeps its preview. On compact layouts, **Back to tubes** or Escape returns focus to the originating row.
- [x] Keep case-insensitive name filtering and “n of total”. Default to name ascending. Allow sorting by Ready and Buried, highest first on initial click, then toggle direction. Show the active direction, break ties by name ascending, and keep unavailable stats last. Right-align numeric columns. Show missing counts as “—” with the error in details. Distinguish “No tubes” from “No matches” with **Clear filter**.
- [x] In **Tube**, pin the tube name and direct reservation and pause controls above Peek controls and the latest result. Use **Stats** below **Inspections** for watching, waiting, using, urgent jobs and jobs created since startup. Show the remaining pause time reported by the server beside the name. If a refresh removes the tube, clear its selection and preview, explain the change, and preserve unrelated lookup results and reservations.
- [x] Show loading, empty queue, error with retry, or job ID with state and time at peek. Keep the results tied to the initiating tube and queue. Ignore a late response after changing tubes. At default size, a peek from the top reveals the first payload line or status without scrolling past stats.

#### M6.4 · Put lookup in the right panel

- [x] Keep one `JobLookup` entity per tab. Split its current `Render` output into the pinned ID form and a scrollable results body. Reuse `input`, `parse_job_id`, `submit`, `request`, and `render_job`. Have both Enter and **Look up** follow one submission path. Notify `Dashboard` of a valid submission so it can open **Jobs** immediately. Avoid mounting the same input twice as layouts change.
- [x] Default the right panel to **Tube** with “Select a tube to inspect its next job.” The pinned ID field in **Jobs** searches the active server across all tubes, independent of the filter and selection. **Jobs (n)** shows the number of retained cards. Switching views preserves both sets of state. In compact mode, remember the last inspector view when returning to the list and provide a way back to **Jobs (n)** without resubmitting.
- [x] Keep one pending lookup or lookup action at a time. Disable duplicate submission while pending. Show the requested ID during loading. If the user changes views or tabs before completion, update the originating tab in the background and leave the new view, scroll, and focus alone.
- [x] Use a single vertical list for all result cards. Show job ID, state, tube, and inspection time first, then payload and metadata. Show eligible job commands directly on the card alongside Refresh job and Dismiss. Dismissing a card affects local history only. Keep the existing protection against dismissing a pending write.

| Request or result | Expected behavior |
| --- | --- |
| Empty, zero, nonnumeric, or overflowing ID | Show the validation error beside the input and keep focus there. Make no network request. Keep existing results. |
| Successful new ID | Insert the card first and reveal its header. Do not alter tube selection, even when the result belongs to another tube. |
| Explicit lookup of an ID already displayed | Refresh and reveal the existing card by ID. Keep one copy. A card’s own **Refresh job** updates it in place. |
| Missing job or deletion during lookup | Remove that ID’s obsolete card, show “Job #… was not found” near the lookup field, and retain other cards. |
| Network failure | Keep the last successful card with its timestamp and a stale warning. Offer **Refresh job**. For a new ID show the error by the form and allow retry. |
| Last card dismissed | Show “Enter a job ID to search this server.” Keep the input and **Tube** selector available. |

**Pass when** the user can look up at least ten jobs in different tubes, scroll down the results, enter another ID without scrolling back, and return to the same selected tube. The results scrollbar responds independently of the tube list.

#### M6.5 · Share the payload viewer

- [x] Consolidate payload rendering in [src/preview.rs](../../src/preview.rs). Reuse it for peek, lookup, and reservation. Keep **Raw** and **Formatted JSON** for JSON, plain text for other valid text, hex for binary, and a distinct empty state. Use monospace, preserve whitespace, and wrap long lines visually without changing the bytes.
- [ ] Let short previews grow naturally. For a preview taller than the available space, cap its viewport at the smaller of 220 px and half the containing body height. Give only overflowing previews a local vertical scrollbar. Leave surrounding space to scroll the parent. At a preview boundary allow continued scrolling in its own parent panel. Never move the opposite panel. Use a separate handle per preview, keyed by tab, source, and job ID.
- [ ] Retain the existing 16,384-character text and 1,024-byte hex preview limits and show a truncation notice. **Copy original text** copies the complete original text, including whitespace, in either text mode. Hide it for binary data. Show brief copy feedback. Keep the raw/formatted choice and preview offset independent for each card.

**Pass when** two long cards can scroll independently, a short card has no inner scrollbar, and the original text copies exactly from a truncated formatted preview.

### M7 · Make connections and recovery self-explanatory

#### M7.1 · Connect and reopen

- [x] In [src/connections.rs](../../src/connections.rs), replace “Use +” with **New connection**, an example using `127.0.0.1` and `11300`, and saved profiles by name and address. Keep **+** for new and recent connections. Add **All connections** backed by `Profiles::entries` in [src/profiles.rs](../../src/profiles.rs), retaining the three recent shortcuts.
- [x] Reuse the existing editor, validation, and `connect` path. Focus the first invalid field and preserve entries on error. Selecting an already open profile activates its tab. Retain last-selected startup, temporary command-line endpoints, rename, and appearance preferences. Explain configuration load or save errors where the user can see them.

**Pass when** four saved profiles survive a restart, the oldest can be reopened without retyping, and opening it twice leaves one tab.

#### M7.2 · Explain freshness and recover in place

- [x] Record the last successful update per tab in `Dashboard::refresh`. Keep the timestamp unchanged on failure. Show the connection state on its server tab, with **Retry** in the dashboard after a failed refresh. Keep the last successful update time visible. Keep the address and state readable with long tab names. Use a text label alongside any status color.
- [x] If a snapshot exists, label it stale and keep counts visible. Without a snapshot, show a concise error and recovery action in the empty area. Keep full error details accessible. Use `request_refresh` for **Retry** and for a post-write refresh that must run after an existing fetch. Preserve one in-flight fetch per tab, five-second polling off by default, and tab-scoped results.
- [ ] Show a successful, rejected, or unknown write outcome separately from any follow-up read failure. Keep **Outcome unknown** visible with the target and guidance to inspect the job or queue before retrying. Never automatically resend a write on refresh, reconnect, or tab switch.

**Pass when** stopping and restarting the test server shows stale counts with the original update time, then reconnects in place. A second tab remains usable throughout.

#### M7.3 · Simplify sending

- [x] Use **Send job** for the toolbar and dialog. Bind the dialog to the initiating server and prefill the selected tube or `default`. Keep endpoint, editable tube, and payload visible. Show priority, delay, and time to run directly in the form, with defaults of 1024, 0 s, and 60 s. Suggest recent destinations for the initiating server in the editable Tube field.
- [x] Validate the tube name, integer ranges, and positive time to run. Reveal invalid options, keep the entire draft on failure, and disable repeat submission while sending. On success, close the dialog, show job ID and tube, and refresh the originating dashboard. Preserve the server’s distinction between accepted and buried on send.

**Pass when** the default send needs only a payload and submission, invalid options can be corrected without retyping, and a withheld reply produces one send and an explicit unknown outcome.

### M8 · Verify the redesigned workflows

#### Regression checks during implementation

Run the relevant tests after each milestone and the complete set before handoff. Use isolated loopback servers and temporary profiles for destructive or failure tests. The ignored Rust tests start their own Beanstalkd process. The desktop script needs a foreground macOS session, Xcode command-line tools, Screen Recording, and Accessibility.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
cargo test --locked -- --ignored
python3 tests/desktop_reservation.py
```

- [x] Add unit tests for layout boundaries (799/800 and 1,079/1,080), name filtering, count sorting with ties and unavailable stats, selection by name, lookup deduplication, and view changes during pending requests. Preserve existing server and byte-level preview tests.
- [x] Update [tests/desktop_reservation.py](../../tests/desktop_reservation.py) and [tests/desktop_input.swift](../../tests/desktop_input.swift). Verify **Reserve next** reveals the job card, the card stays accessible in Jobs after filtering, and the card updates after release, delay, or expiry. Check the server state and verify Peek leaves a ready job available. Cover canceling deletion from the reserved job card.
- [x] Add a desktop scrolling scenario. Extend the helper to set window bounds, scroll over a named panel, and check visible text in each panel separately. Seed 50 distinct tubes with known count differences and at least ten known job IDs. Include long names, JSON, large text, and binary payloads. Use two server tabs with overlapping IDs and distinct payloads to catch cross-tab leaks.

- [x] Add a desktop scenario that loads UTC and Local time preferences against a fixed test timezone. Check the dashboard update timestamp, the Peeked timestamp in Jobs, and the Activity history after a manual refresh.

#### Acceptance matrix

| Check | Steps and expected evidence |
| --- | --- |
| Independent scrolling | At 820 × 700 and 1,280 × 800, scroll the tube list until its first visible name changes. Record that name. Look up ten jobs and scroll the results until the visible job changes. The recorded tube, ID field, headings, and server controls stay put. Reverse the test and drag both thumbs. |
| Restoration | Scroll both panels partway, enable auto-refresh, wait through two cycles, switch tabs and return, then resize through single- and two-panel layouts. Verify selection, filter, sort, preview, ID draft, cards, and visible anchors survive. |
| Safe inspection | Peek at ready, delayed, buried, and empty queues. Check server state. Look up a job in another tube, repeat the ID, dismiss it, and confirm dismissal never deletes the job. Cancel deletion from both paths. |
| Small windows | At 520 × 320 and 520 × 700 verify long names, large counts, **Back to tubes**, reservation access, and every dialog footer. Check keyboard access to fields below the fold. |
| Recovery | Test initial refusal, stale snapshot, reconnect, vanished tube, missing job, and a write whose reply is withheld. Confirm no duplicate write and no unexpected navigation. |
| Timestamp switching | With two tabs open, switch **Settings → Timestamp format** between UTC and Local time. Check dashboard updates, Activity, job timestamps, and their tooltips without refreshing either server. Restart and confirm the setting persists. |
| Keyboard and appearance | Repeat the main paths in light and dark modes. Check Tab order, visible focus, accessible control names, arrow keys, Enter, Escape, and focus restoration. Selection, stale data, and reservations must be understandable without color or hover. |

- [ ] Run the matrix on macOS, Windows, and Linux. Capture matched before-and-after views for default, minimum, and wide layouts. Record platform, size, scenario, result, and any untested cases. Keep checks open when evidence is missing.
- [ ] Give new users a server address. Ask them to find the tube with the most ready jobs among 50, read the next payload, then find a supplied ID in another tube. Record time, wrong turns, requests for help, and any unintended queue changes. Aim for both paths unaided with zero unintended reservations or writes.
- [x] Update the [README walkthrough](../../README.md#connect-and-inspect) to match the shipped labels and navigation. Report changed files, test commands and outcomes, manual observations, and remaining gaps. Mark milestones complete only after their acceptance checks pass.


#### Historical local regression evidence

The baseline desktop reservation test passed before UI edits. The Rust unit and isolated live integration tests passed after M5, M6, and M7. The final run on macOS Apple Silicon with Beanstalkd 1.13 passed `cargo fmt --all -- --check`, `cargo build --locked`, `cargo test --locked` (19 tests), `cargo test --locked -- --ignored` (1 live integration test), and `python3 tests/desktop_reservation.py`.

| Area | Local evidence |
| --- | --- |
| Safe inspection and reservation | A separate worker reserved a peeked job. Escape canceled deletion through lookup and reservation, dismissing a card left the job ready, Defer affected only the owning job while its tube was filtered out, and a short reservation expired with its confirmation open. A separate desktop smoke test verified the pause target and duration, Peek during the pause, and Resume. The live test also covers delayed and buried Peek, queued-target checks, and accepted and rejected administration commands. |
| Dashboard and restoration | At 820 × 700 and 1,280 × 800, wheel input moved the two panels independently. At 820 × 700, each thumb moved its own panel. Home and End worked in the tube list and compact results. Page Up and Page Down worked in the focused tube list. The scenario retained ten cards, refreshed the same ID in place, preserved both scroll positions through auto-refresh, and restored the selected tube and Peek when switching tabs and resizing. The two test servers had overlapping IDs and distinct payloads. |
| Connections and recovery | The oldest of four saved profiles opened from **All connections** and reopening it preserved its existing tab and results. Stopping the primary server showed **Offline** with its previous update time and counts while the secondary tab remained usable. **Reconnect** restored the primary dashboard and reported the vanished tube. |
| Minimum window and sending | The 520 × 320 capture shows both search fields and a complete tube row. At that size the desktop script exposed and corrected a blank-name error in the light-mode connection editor. At the same size, the reservation dialog exposed Close and Defer, and the desktop script sent a job with defaults, then rejected a zero time to run and sent the original draft after correction. The live test verified exactly one send when the server accepted the job and a proxy withheld the reply. |

Matched macOS captures use the same isolated 50-tube fixture. The files are in `target/ux-evidence/` at 820 × 700, 520 × 320, and 1,280 × 800 logical pixels.

Windows, Linux, and the first-time-user observation session remain open. The full matrix also requires completion of light-mode and keyboard coverage, nested payload scrolling and clipboard checks, and a desktop run with a withheld write reply. The Rust tests cover byte preservation and the withheld-reply protocol behavior.

Changed files include `src/main.rs`, `src/connections.rs`, `src/profiles.rs`, `src/jobs.rs`, `src/lookup.rs`, `src/preview.rs`, `src/server.rs`, both desktop test files, and the README and milestone tracker.
