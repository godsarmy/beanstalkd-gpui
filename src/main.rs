mod connections;
mod jobs;
mod lookup;
mod preview;
mod profiles;
mod server;

use std::time::Duration;

use connections::Connections;
use gpui_kit::{
    base::{Disableable, Selectable, StyledExt},
    component::{
        ActiveTheme, Root,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        switch::Switch,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use server::{JobQueue, ServerSnapshot, TubeSnapshot};

assets::icon_assets!(ReservationIcons, [Bookmark]);

const APP_ICON: &str = "app-icon.svg";

fn button(id: impl Into<ElementId>) -> Button {
    Button::new(id).active(|style| style.opacity(0.60))
}

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == APP_ICON {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../assets/app-icon.svg"
            ))));
        }
        if let Some(icon) = ReservationIcons.load(path)? {
            return Ok(Some(icon));
        }
        assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = assets::Assets.list(path)?;
        paths.extend(ReservationIcons.list(path)?);
        Ok(paths)
    }
}

const POLL_INTERVAL: Duration = Duration::from_secs(5);
const TUBE_COLUMNS: [(&str, &str); 6] = [
    ("Ready", "Available for a worker to reserve."),
    (
        "Urgent",
        "Ready jobs with priority below 1024. Included in Ready.",
    ),
    ("Reserved", "Picked up by a worker."),
    ("Delayed", "Waiting for their delay to expire."),
    (
        "Buried",
        "Held until kicked back into the ready queue or deleted.",
    ),
    (
        "Total",
        "Jobs created in this tube since the server started, including deleted jobs.",
    ),
];

enum PeekState {
    Idle,
    Loading(JobQueue),
    Finished(JobQueue, Result<Option<server::Job>, String>),
}

struct Dashboard {
    address: String,
    snapshot: Option<ServerSnapshot>,
    refresh_error: Option<String>,
    refreshing: bool,
    refresh_pending: bool,
    poll_task: Option<Task<()>>,
    refresh_task: Option<Task<()>>,
    search: Entity<InputState>,
    lookup: Entity<lookup::JobLookup>,
    worker: Entity<jobs::Worker>,
    selected_tube: Option<String>,
    pause_seconds: Entity<InputState>,
    tube_pause_task: Option<Task<()>>,
    tube_pause_status: Option<(String, String)>,
    show_tube_columns: bool,
    peek: PeekState,
    peek_task: Option<Task<()>>,
    _search_subscription: Subscription,
    _jobs_subscriptions: [Subscription; 2],
}

impl Dashboard {
    fn new(address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search tubes"));
        let subscription = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let lookup = cx.new(|cx| lookup::JobLookup::new(address.clone(), window, cx));
        let worker = cx.new(|cx| jobs::Worker::new(address.clone(), window, cx));
        let pause_seconds = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Seconds");
            input.set_value("60", window, cx);
            input
        });
        let jobs_subscriptions = [
            cx.subscribe(&worker, |dashboard, _, _: &jobs::JobsChanged, cx| {
                dashboard.refresh(cx);
                cx.notify();
            }),
            cx.subscribe(&lookup, |dashboard, _, _: &jobs::JobsChanged, cx| {
                dashboard.refresh(cx)
            }),
        ];
        let mut dashboard = Self {
            address,
            snapshot: None,
            refresh_error: None,
            refreshing: false,
            refresh_pending: false,
            poll_task: None,
            refresh_task: None,
            search,
            lookup,
            worker,
            selected_tube: None,
            pause_seconds,
            tube_pause_task: None,
            tube_pause_status: None,
            show_tube_columns: false,
            peek: PeekState::Idle,
            peek_task: None,
            _search_subscription: subscription,
            _jobs_subscriptions: jobs_subscriptions,
        };
        dashboard.refresh(cx);
        dashboard
    }

    fn tab_status(&self) -> &'static str {
        if self.refresh_error.is_some() {
            "Offline"
        } else if self.snapshot.is_some() {
            "Connected"
        } else {
            "Connecting"
        }
    }

    fn close_warning(&self, cx: &App) -> Option<&'static str> {
        self.worker
            .read(cx)
            .close_warning()
            .or_else(|| self.lookup.read(cx).close_warning())
    }

    fn set_auto_refresh(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled == self.poll_task.is_some() {
            return;
        }
        self.poll_task = enabled.then(|| {
            cx.spawn(async move |dashboard, cx| {
                loop {
                    cx.background_executor().timer(POLL_INTERVAL).await;
                    if dashboard
                        .update(cx, |dashboard, cx| dashboard.refresh(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        cx.notify();
    }

    fn request_refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            self.refresh_pending = true;
        } else {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        cx.notify();

        let address = self.address.clone();
        let fetch = cx.background_spawn(async move { server::snapshot(&address) });
        self.refresh_task = Some(cx.spawn(async move |dashboard, cx| {
            let result = fetch.await;
            let _ = dashboard.update(cx, |dashboard, cx| {
                dashboard.refreshing = false;
                match result {
                    Ok(snapshot) => {
                        if dashboard.selected_tube.as_ref().is_some_and(|selected| {
                            !snapshot.tubes.iter().any(|tube| tube.name == *selected)
                        }) {
                            dashboard.selected_tube = None;
                            dashboard.reset_peek();
                        }
                        dashboard.snapshot = Some(snapshot);
                        dashboard.refresh_error = None;
                    }
                    Err(error) => dashboard.refresh_error = Some(error),
                }
                if std::mem::take(&mut dashboard.refresh_pending) {
                    dashboard.refresh(cx);
                }
                cx.notify();
            });
        }));
    }

    fn select_tube(&mut self, name: &str, cx: &mut Context<Self>) {
        self.reset_peek();
        self.selected_tube =
            (self.selected_tube.as_deref() != Some(name)).then(|| name.to_string());
        cx.notify();
    }

    fn reset_peek(&mut self) {
        self.peek_task = None;
        self.peek = PeekState::Idle;
    }

    fn change_tube_pause(&mut self, tube: String, resume: bool, cx: &mut Context<Self>) {
        if self.tube_pause_task.is_some() {
            return;
        }
        let seconds = if resume {
            0
        } else {
            let value = self.pause_seconds.read(cx).value();
            match value.trim().parse::<u32>() {
                Ok(seconds) if seconds > 0 => seconds,
                _ => {
                    self.tube_pause_status =
                        Some((tube, "Enter a positive number of seconds.".into()));
                    cx.notify();
                    return;
                }
            }
        };

        self.tube_pause_status = None;
        let address = self.address.clone();
        let work = cx.background_spawn(async move {
            let result = server::pause_tube(&address, &tube, seconds);
            (tube, result)
        });
        self.tube_pause_task = Some(cx.spawn(async move |dashboard, cx| {
            let (tube, result) = work.await;
            let _ = dashboard.update(cx, |dashboard, cx| {
                dashboard.tube_pause_task = None;
                let message = match result {
                    Ok(()) if resume => format!("Resumed {tube}."),
                    Ok(()) => format!("Paused {tube} for {seconds} seconds."),
                    Err(error) => error,
                };
                dashboard.tube_pause_status = Some((tube, message));
                dashboard.request_refresh(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn peek(&mut self, queue: JobQueue, cx: &mut Context<Self>) {
        let Some(tube) = self.selected_tube.clone() else {
            return;
        };

        self.peek = PeekState::Loading(queue);
        cx.notify();

        let address = self.address.clone();
        let fetch = cx.background_spawn(async move { server::peek(&address, &tube, queue) });
        self.peek_task = Some(cx.spawn(async move |dashboard, cx| {
            let result = fetch.await;
            let _ = dashboard.update(cx, |dashboard, cx| {
                dashboard.peek = PeekState::Finished(queue, result);
                cx.notify();
            });
        }));
    }
}

impl Dashboard {
    fn tube_table(&self, snapshot: &ServerSnapshot, cx: &mut Context<Self>) -> Div {
        let query = self.search.read(cx).value().trim().to_ascii_lowercase();
        let matching: Vec<_> = snapshot
            .tubes
            .iter()
            .filter(|tube| tube.name.to_ascii_lowercase().contains(&query))
            .collect();
        let worker = self.worker.read(cx);
        let worker_tube = worker.tube().map(str::to_owned);
        let reserved_job_id = worker.reserved_job_id();
        let working = reserved_job_id.is_none() && !worker.can_consume();
        let hidden_worker = worker_tube
            .as_deref()
            .filter(|name| !matching.iter().any(|tube| tube.name == *name));
        let theme = cx.theme();
        let border = theme.border;
        let muted = theme.muted_foreground;
        let selection = theme.accent;
        let shown = matching.len();
        let total = snapshot.tubes.len();
        let heading = if shown == total {
            format!("Tubes ({total})")
        } else {
            format!("Tubes ({shown} of {total})")
        };

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().font_semibold().child(heading))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().w(px(200.)).child(Input::new(&self.search)))
                            .child(
                                button("tube-column-help")
                                    .ghost()
                                    .label("?")
                                    .tooltip("Explain tube counts")
                                    .selected(self.show_tube_columns)
                                    .on_click(cx.listener(|dashboard, _, _, cx| {
                                        dashboard.show_tube_columns = !dashboard.show_tube_columns;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when(self.show_tube_columns, |view| {
                view.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .border_1()
                        .border_color(border)
                        .rounded_md()
                        .p_3()
                        .text_sm()
                        .text_color(muted)
                        .children(
                            TUBE_COLUMNS.map(|(label, meaning)| {
                                div().child(format!("{label} — {meaning}"))
                            }),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .border_1()
                    .rounded_md()
                    .border_color(border)
                    .child(
                        table_row()
                            .text_color(muted)
                            .border_b_1()
                            .border_color(border)
                            .child(tube_name_cell().child(div().px_2().child("Tube")))
                            .children(TUBE_COLUMNS.map(|(label, _)| count_cell(label))),
                    )
                    .when(matching.is_empty(), |table| {
                        let message = if snapshot.tubes.is_empty() {
                            "No tubes"
                        } else {
                            "No matching tubes"
                        };
                        table.child(div().px_3().py_2().text_color(muted).child(message))
                    })
                    .children(matching.into_iter().map(|tube| {
                        let name = tube.name.clone();
                        let is_selected = self.selected_tube.as_deref() == Some(&tube.name);
                        let owns_worker = worker_tube.as_deref() == Some(tube.name.as_str());
                        let counts = tube.stats.as_ref().ok().map(|stats| {
                            [
                                stats.jobs_ready,
                                stats.jobs_urgent,
                                stats.jobs_reserved,
                                stats.jobs_delayed,
                                stats.jobs_buried,
                                stats.total_jobs,
                            ]
                            .map(|count| count.to_string())
                        });

                        let row = table_row()
                            .border_b_1()
                            .border_color(border)
                            .when(is_selected, |row| row.bg(selection))
                            .child(
                                tube_name_cell()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .max_w_full()
                                            .child(
                                                button(SharedString::from(format!("tube:{name}")))
                                                    .ghost()
                                                    .min_w_0()
                                                    .px_2()
                                                    .label(name.clone())
                                                    .tooltip(name.clone())
                                                    .selected(is_selected)
                                                    .on_click(cx.listener(
                                                        move |dashboard, _, _, cx| {
                                                            dashboard.select_tube(&name, cx);
                                                        },
                                                    )),
                                            )
                                            .when_some(
                                                reserved_job_id.filter(|_| owns_worker),
                                                |row, id| {
                                                    row.child(
                                                        div()
                                                            .id("tube-reservation")
                                                            .flex_shrink_0()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .size(px(18.))
                                                            .text_color(muted)
                                                            .child(assets::IconName::Bookmark)
                                                            .tooltip(move |window, cx| {
                                                                Tooltip::new(format!(
                                                                    "job #{id} reserved"
                                                                ))
                                                                .build(window, cx)
                                                            }),
                                                    )
                                                },
                                            ),
                                    )
                                    .when(!is_selected && owns_worker && working, |cell| {
                                        cell.child(div().px_2().text_color(muted).child("Working…"))
                                    }),
                            )
                            .children(
                                counts
                                    .unwrap_or_else(|| TUBE_COLUMNS.map(|_| "—".to_string()))
                                    .map(count_cell),
                            );

                        div().child(row).when(is_selected, |row| {
                            row.child(self.tube_details(tube, cx))
                                .child(self.job_inspector(owns_worker, cx))
                        })
                    })),
            )
            .children(hidden_worker.map(|tube| self.tube_worker_fallback(tube)))
    }

    fn tube_details(&self, tube: &TubeSnapshot, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(theme.border)
            .child(div().font_semibold().child(tube.name.clone()));

        let stats = match &tube.stats {
            Ok(stats) => stats,
            Err(error) => {
                return panel.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(format!("Tube stats unavailable: {error}")),
                );
            }
        };
        let paused = stats.pause_time_left > 0;
        let busy = self.tube_pause_task.is_some() || self.refreshing;
        let name = tube.name.clone();
        panel
            .child(div().flex().flex_wrap().gap_4().text_sm().children([
                format!("Watching: {}", stats.watching),
                format!("Waiting: {}", stats.waiting),
                format!("Using: {}", stats.using),
                format!("Pause time left: {}s", stats.pause_time_left),
            ]))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_2()
                    .when(!paused, |row| {
                        row.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .w(px(145.))
                                .text_sm()
                                .child("Pause duration (s)")
                                .child(Input::new(&self.pause_seconds).disabled(busy)),
                        )
                    })
                    .child(
                        button("tube-pause")
                            .label(if paused { "Resume tube" } else { "Pause tube" })
                            .disabled(busy)
                            .on_click(cx.listener(move |dashboard, _, _, cx| {
                                dashboard.change_tube_pause(name.clone(), paused, cx);
                            })),
                    ),
            )
            .children(
                self.tube_pause_status
                    .as_ref()
                    .filter(|(name, _)| *name == tube.name)
                    .map(|(_, message)| div().text_sm().child(message.clone())),
            )
    }

    fn tube_worker_fallback(&self, tube: &str) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_semibold().child(format!("Tube {tube}")))
            .child(self.worker.clone())
    }

    fn job_inspector(&self, owns_worker: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let panel = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("consume-message")
                            .primary()
                            .label("Consume")
                            .disabled(!self.worker.read(cx).can_consume())
                            .on_click(cx.listener(|dashboard, _, _, cx| {
                                if let Some(tube) = dashboard.selected_tube.clone() {
                                    dashboard
                                        .worker
                                        .update(cx, |worker, cx| worker.consume(tube, cx));
                                    cx.notify();
                                }
                            })),
                    )
                    .children(
                        [
                            (JobQueue::Ready, "Peek Ready"),
                            (JobQueue::Delayed, "Peek Delayed"),
                            (JobQueue::Buried, "Peek Buried"),
                        ]
                        .map(|(queue, label)| {
                            button(label)
                                .label(label)
                                .disabled(matches!(self.peek, PeekState::Loading(_)))
                                .on_click(cx.listener(move |dashboard, _, _, cx| {
                                    dashboard.peek(queue, cx);
                                }))
                        }),
                    ),
            );

        let panel = panel.when(owns_worker, |panel| panel.child(self.worker.clone()));

        match &self.peek {
            PeekState::Idle => panel,
            PeekState::Loading(queue) => {
                panel.child(format!("Looking for a {} job…", queue.name()))
            }
            PeekState::Finished(queue, Ok(None)) => {
                panel.child(format!("No {} jobs in this tube.", queue.name()))
            }
            PeekState::Finished(_, Err(error)) => panel.child(error.clone()),
            PeekState::Finished(queue, Ok(Some(job))) => panel
                .child(div().font_semibold().child(format!(
                    "Job #{} · State when peeked: {}",
                    job.id,
                    queue.name()
                )))
                .child(preview::payload_panel("peek-payload", &job.payload, cx)),
        }
    }
}

fn table_row() -> Div {
    div().flex().items_center().gap_1().px_3().py_2().text_sm()
}

fn tube_name_cell() -> Div {
    div()
        .w(relative(0.25))
        .min_w_0()
        .flex()
        .flex_col()
        .items_start()
}

fn count_cell(label: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w(px(64.))
        .whitespace_nowrap()
        .text_right()
        .child(label.into())
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.background;
        let foreground = theme.foreground;
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .p_5()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xl().font_semibold().child("beanstalkd-gpui"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(self.address.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(
                        Switch::new("auto-refresh")
                            .label("Auto-refresh")
                            .checked(self.poll_task.is_some())
                            .tooltip("Refresh server and tube counts every five seconds.")
                            .on_change(cx.listener(|dashboard, enabled, _, cx| {
                                dashboard.set_auto_refresh(*enabled, cx);
                            })),
                    )
                    .child(
                        button("open-composer")
                            .primary()
                            .label("Send Message")
                            .on_click(cx.listener(|dashboard, _, window, cx| {
                                let owner = cx.weak_entity();
                                let tube = dashboard
                                    .selected_tube
                                    .clone()
                                    .unwrap_or_else(|| "default".to_string());
                                jobs::open_composer(
                                    dashboard.address.clone(),
                                    tube,
                                    window,
                                    cx,
                                    move |cx| {
                                        let _ = owner.update(cx, |dashboard, cx| {
                                            dashboard.request_refresh(cx);
                                        });
                                    },
                                );
                            })),
                    )
                    .child(
                        button("refresh")
                            .primary()
                            .label(if self.refreshing {
                                "Refreshing…"
                            } else {
                                "Refresh"
                            })
                            .disabled(self.refreshing)
                            .on_click(cx.listener(|dashboard, _, _, cx| dashboard.refresh(cx))),
                    ),
            );

        let body = div()
            .flex()
            .flex_col()
            .gap_5()
            .p_5()
            .children(self.refresh_error.as_ref().map(|error| {
                let title = if self.snapshot.is_some() {
                    "Refresh failed. Showing the last successful update."
                } else {
                    "Could not load server"
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().font_semibold().child(title))
                    .child(error.clone())
            }))
            .when(
                self.snapshot.is_none() && self.refresh_error.is_none(),
                |body| body.child("Loading server stats and tubes…"),
            )
            .when_some(self.snapshot.as_ref(), |body, snapshot| {
                body.child(overview(snapshot, cx))
            })
            .when_some(self.snapshot.as_ref(), |body, snapshot| {
                body.child(
                    div()
                        .pt_5()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(self.tube_table(snapshot, cx)),
                )
            })
            .when(self.snapshot.is_none(), |body| {
                body.children(self.worker.read(cx).tube().map(|tube| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().font_semibold().child("Tubes"))
                        .child(self.tube_worker_fallback(tube))
                }))
            })
            .child(self.lookup.clone());

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(background)
            .text_color(foreground)
            .child(header)
            .child(
                div()
                    .id("dashboard")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

fn overview(snapshot: &ServerSnapshot, cx: &App) -> Div {
    let theme = cx.theme();
    let stats = &snapshot.stats;
    let metrics = [
        ("Ready", stats.jobs_ready),
        ("Reserved", stats.jobs_reserved),
        ("Delayed", stats.jobs_delayed),
        ("Buried", stats.jobs_buried),
    ];

    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().font_semibold().child("Server overview"))
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(format!(
                    "Version {} · {} connections · {}s uptime",
                    stats.version, stats.current_connections, stats.uptime,
                )),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(metrics.map(|(label, count)| {
                    div()
                        .flex_1()
                        .min_w(px(95.))
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .p_3()
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(label),
                        )
                        .child(div().text_xl().font_semibold().child(count.to_string()))
                })),
        )
}

fn main() {
    let override_address = std::env::args().nth(1);

    application().with_assets(AppAssets).run(move |cx| {
        init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(820.), px(700.)),
                cx,
            ))),
            window_min_size: Some(size(px(520.), px(320.))),
            titlebar: Some(TitlebarOptions {
                title: Some("beanstalkd-gpui".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        open_window(options, cx, |window, cx| {
            let connections = cx.new(|cx| Connections::new(override_address, window, cx));
            cx.new(|cx| Root::new(connections, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
