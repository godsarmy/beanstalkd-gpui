# Beanstalkd GPUI

Beanstalkd GPUI is a desktop client for [Beanstalkd](https://beanstalkd.github.io/), built with Rust and GPUI Kit. Connect to multiple servers, see which tubes are backed up, inspect jobs without changing the queue, and manage reservations from the Jobs pane.

## Download

Choose an archive from the [GitHub releases](https://github.com/godsarmy/beanstalkd-gpui/releases). Beanstalkd runs separately. You can connect to an existing server or start one locally.

| Platform | Release asset | Launch after extraction |
| --- | --- | --- |
| macOS Apple Silicon | `beanstalkd-gpui-macos-aarch64.zip` | Open `Beanstalkd GPUI.app` |
| Linux x86_64 or ARM64 | `beanstalkd-gpui-linux-x86_64.tar.gz` or `beanstalkd-gpui-linux-aarch64.tar.gz` | Run `./beanstalkd-gpui` |
| Windows x86_64 or ARM64 | `beanstalkd-gpui-windows-x86_64.zip` or `beanstalkd-gpui-windows-aarch64.zip` | Open `beanstalkd-gpui.exe` |

## Connect and inspect

1. Choose **New connection** on the welcome screen. For a local Beanstalkd instance, use host `127.0.0.1` and port `11300`. Use **+** for new or recent connections, or open **All connections** to find any saved profile.
2. Type in **Filter by name** to narrow the tube list as you type. Use the adjacent sort dropdown to order tubes by name, ready jobs, or buried jobs. In a narrow pane, the sort dropdown moves below the filter. Select a tube to expand its details and close the previous tube. Use the chevron to collapse the details and keep the tube selected. Select **Peek Ready**, **Peek Delayed**, or **Peek Buried** to display the next job in the Jobs pane without reserving it.
3. Enter a known ID in **Find job by ID** and select **Look up** to search all tubes on that server. Each server tab retains its job cards. Peeking moves the job to the top of the list and updates its card if it is already there. In a narrow window, use **Jobs** and **Back to tubes** to move between the two views.
4. Use **Refresh** or turn on **Auto-refresh** to update counts. Set the interval under **Settings → Auto-refresh interval**. The default is five seconds. If the server goes offline, the last successful counts are labeled stale. Select **Retry** to reconnect in place.

## Manage tubes and jobs

- **Reserve next** in the expanded tube’s **Actions** section holds the next ready job and opens its card in Jobs. If the card is already in the list, the app scrolls to it. The live countdown appears beside the **Reserved** badge. Use **Release**, **Delay job…**, **Bury job**, or **Delete job** in the card’s bottom action row. **Delay job…** releases the reservation immediately and keeps the job delayed for the specified time.
- **Pause** prompts for a duration and blocks new reservations on that tube. You can still Peek during the pause. **Resume tube** ends the pause early. **Kick Jobs** moves up to the specified number of buried jobs to Ready, or delayed jobs if none are buried. The expanded tube’s **Stats** section shows its worker and job counts.
- **Send job** opens the composer with the selected tube or `default`. The editable Tube field suggests recent destinations for that server. The form includes priority, delay, and time to run.

Server tabs use a green checkmark for connected servers and a red icon for offline servers. The connection error heading is also red. Blue **Reserved** text identifies the reservation in Jobs and on its server tab. Amber **Buried** text in Jobs marks a job that needs an explicit action to return to Ready. The state labels and icons are available in both Light and Dark appearance.

The bottom status strip shows the latest action result for the current server tab. Select **Activity** to open the scrollable history and see the activity count. The history shows the latest 100 results per tab, newest first. Timestamps default to UTC. Choose **Settings → Timestamp format → Local time** to display activity, dashboard updates, and job inspection times in your system timezone with its UTC offset. Routine auto-refresh successes are omitted.

## Build and test

Build with stable Rust and the platform dependencies listed in the [native builds workflow](.github/workflows/native-builds.yml).

```sh
cargo build --locked
cargo run --locked
```

To try the app locally, start Beanstalkd in a separate terminal with `beanstalkd -l 127.0.0.1 -p 11300`. Pass an address directly with `cargo run --locked -- 127.0.0.1:11300`.

```sh
cargo test --locked
cargo test --locked -- --ignored
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
```

The ignored integration test starts its own Beanstalkd process and requires `beanstalkd` on PATH. The macOS desktop regression runs with `python3 tests/desktop_reservation.py` and needs a foreground desktop session, Xcode command-line tools, Screen Recording, and Accessibility. It covers reservation lifecycle, scrolling, recovery, the composer, and UTC and local timestamps on the dashboard, in Jobs, and in Activity. To build the app bundle, run `./scripts/package-macos.sh`.

## Project

- [Development plan and milestones](docs/okf/development-plan.md)
- [Apache License 2.0](LICENSE)
