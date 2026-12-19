---
type: Development Plan
title: beanstalkd-gpui Development Plan
description: Scope, implementation milestones, and acceptance checks for the cross-platform desktop client.
status: stable
tags:
  - beanstalkd
  - rust
  - gpui
---

# beanstalkd-gpui Development Plan

Build a native macOS, Windows, and Linux app that connects directly to Beanstalkd. The first public release lets users save server profiles, see which tubes are backed up, and inspect jobs without reserving them.

## Technical decisions

- Start with GPUI Kit 1.0.0 and commit the application's Cargo lockfile. Borrow Aurora's server → tube → job workflow and design a desktop layout around it. [GPUI Kit release](https://github.com/longbridge/gpui-kit/releases/tag/v1.0.0) · [Aurora](https://github.com/xuri/aurora)
- Use the async `mamenoki` TCP client behind an app-level adapter for server stats and tube discovery. Schickling's client is published as `beanstalkd` 0.4.1. It supports blocking TCP and server stats, but its public API lacks `list-tubes`, `stats-tube`, and `peek`. The separate `beanstalkd-rs` 0.3.0 crate imports Unix sockets unconditionally. Validate a byte-oriented client before implementing binary job previews. Keep network operations off the UI thread. [Mamenoki](https://docs.rs/mamenoki/0.1.1/mamenoki/) · [Schickling client source](https://docs.rs/crate/beanstalkd/0.4.1/source/src/beanstalkd.rs) · [beanstalkd-rs source](https://docs.rs/crate/beanstalkd-rs/0.3.0/source/src/lib.rs)
- Use tube counts and individual job previews. The protocol exposes lookup by ID and peeks for ready, delayed, and buried jobs in the connection's selected tube. [Beanstalkd protocol](https://github.com/beanstalkd/beanstalkd/blob/master/doc/protocol.txt)

## Run the prototype

Start Beanstalkd in one terminal with `beanstalkd -l 127.0.0.1 -p 11300`. In another, run `cargo run --locked`. Use **+** to start a new connection or reopen one of the last three connections. The menu shows each recent server’s name and address. Each tab’s **⋯** menu offers **Rename…** and **Reconnect**. The gear menu offers **Appearance**, **Help**, and **About**. Profiles and the appearance preference are stored in `beanstalkd-gpui/connections.json` under the OS user configuration directory. The last selected saved server opens at startup. Use `cargo run --locked -- HOST:PORT` to open a temporary endpoint.

Run `cargo test --locked` for unit and connection error tests and `cargo test --locked -- --ignored` for the live test, which starts its own temporary Beanstalkd process from PATH.

## App icon and packaging

On macOS, run `./scripts/package-macos.sh` to build `target/macos/Beanstalkd GPUI.app` for the host architecture. The script generates the bundle’s `.icns` from the [shared SVG](../../assets/app-icon.svg) and signs the bundle locally with an ad hoc signature.

Use the same SVG as the source for a multi-size `.ico` when adding Windows packaging and as the scalable launcher icon when adding a Linux package.

## Milestone tracker

Check an item when its acceptance condition passes. Add a PR, CI run, or release link to the item when available.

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
