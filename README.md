# Beanstalkd GPUI

Beanstalkd GPUI is a desktop client for [Beanstalkd](https://beanstalkd.github.io/), built with Rust and GPUI Kit. Connect to multiple servers, see which tubes are backed up, and inspect jobs without reserving them.

## Download

Choose an archive from the [GitHub releases](https://github.com/godsarmy/beanstalkd-gpui/releases). Beanstalkd runs separately. You can connect to an existing server or start one locally.

| Platform | Release asset | Launch after extraction |
| --- | --- | --- |
| macOS Apple Silicon | `beanstalkd-gpui-macos-aarch64.zip` | Open `Beanstalkd GPUI.app` |
| Linux x86_64 or ARM64 | `beanstalkd-gpui-linux-x86_64.tar.gz` or `beanstalkd-gpui-linux-aarch64.tar.gz` | Run `./beanstalkd-gpui` |
| Windows x86_64 or ARM64 | `beanstalkd-gpui-windows-x86_64.zip` or `beanstalkd-gpui-windows-aarch64.zip` | Open `beanstalkd-gpui.exe` |

## Connect and inspect

1. Open the app and select **+** to add a server. For a local Beanstalkd instance, use host `127.0.0.1` and port `11300`.
2. Open a tube and select **Peek Ready**, **Peek Delayed**, or **Peek Buried**. To find a specific job across tubes, enter its ID under **Job lookup**.
3. Use **Refresh** or enable **Auto-refresh** to update the queue counts. Use **Send Message** to enqueue a job or **Consume** to reserve the next ready job in a tube.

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
```

The ignored integration test starts its own Beanstalkd process and requires `beanstalkd` on PATH. On macOS, run `./scripts/package-macos.sh` to build the app bundle.

## Project

- [Development plan and milestones](docs/okf/development-plan.md)
- [Apache License 2.0](LICENSE)
