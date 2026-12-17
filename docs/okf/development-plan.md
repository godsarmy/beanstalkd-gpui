---
type: Development Plan
title: Beanstalkd Desktop Client Development Plan
description: Scope, implementation milestones, and acceptance checks for the cross-platform desktop client.
status: stable
tags:
  - beanstalkd
  - rust
  - gpui
---

# Beanstalkd Desktop Client Development Plan

Build a native macOS, Windows, and Linux app that connects directly to Beanstalkd. The first public release lets users save server profiles, see which tubes are backed up, and inspect jobs without reserving them.

## Technical decisions

- Start with GPUI Kit 1.0.0 and commit the application's Cargo lockfile. Borrow Aurora's server → tube → job workflow and design a desktop layout around it. [GPUI Kit release](https://github.com/longbridge/gpui-kit/releases/tag/v1.0.0) · [Aurora](https://github.com/xuri/aurora)
- Evaluate the async `beanstalkd-rs` client behind a small app-level adapter. The original Schickling client lacks tube listing, tube and job stats, and peek commands. Keep network operations off the UI thread. [Async client API](https://docs.rs/beanstalkd-rs/latest/beanstalkd_rs/enum.Connection.html) · [Schickling client source](https://github.com/schickling/rust-beanstalkd/blob/master/src/beanstalkd.rs)
- Use tube counts and individual job previews. The protocol exposes lookup by ID and peeks for ready, delayed, and buried jobs in the connection's selected tube. [Beanstalkd protocol](https://github.com/beanstalkd/beanstalkd/blob/master/doc/protocol.txt)

## Milestone tracker

Check an item when its acceptance condition passes. Add a PR, CI run, or release link to the item when available.

### M1 · Prove the stack

- [x] Confirm the local Beanstalkd binary works. Beanstalkd 1.13 answered `stats` and `list-tubes` on a temporary loopback port, then the test process was shut down.
- [ ] Open a GPUI Kit window and display server stats and tube names through the Rust client adapter.
- [ ] Add an integration test that starts an isolated Beanstalkd process, seeds a uniquely named tube, checks stats, lists tubes, peeks at the seeded job, and tears down the process. Keep the seed connection alive while checking the tube.
- [ ] Verify connection refusal and a stalled response produce a bounded error while the window stays responsive.
- [ ] Record build and window-launch results for macOS, Windows, and Linux.

### M2 · Build the read-only dashboard

- [ ] Save, edit, and remove named host and port profiles. Confirm profiles survive restart.
- [ ] Show connection state, server stats, and a searchable tube table with ready, reserved, delayed, and buried counts.
- [ ] Show stats for the selected tube with manual refresh and optional polling. Prevent overlapping refreshes and discard stale results when switching servers or tubes.
- [ ] Verify empty, disconnected, loading, and reconnect states against a real server.

### M3 · Inspect jobs and ship the first public release

- [ ] Look up a job by ID and peek at the next ready, delayed, or buried job in the selected tube. Handle missing jobs and jobs that disappear between requests.
- [ ] Show job metadata and render payloads as text, formatted JSON when valid, or a binary preview.
- [ ] Use an integration test to verify that inspection leaves a ready job available for a separate worker to reserve.
- [ ] Package the read-only release for macOS, Windows, and Linux. Smoke-test each artifact by connecting to a real server, opening a tube, and inspecting a seeded job.

### M4 · Add admin actions

- [ ] Add enqueue, kick by job ID, pause and resume for a tube, and delete with confirmation. Show the target server and tube or job ID before acting.
- [ ] Use separate monitoring and mutation connections. Set the target tube before issuing commands that depend on connection state.
- [ ] Test successful, rejected, and ambiguous write outcomes. If a response times out after the write may have reached the server, show the outcome as unknown and require an explicit retry after inspection.
