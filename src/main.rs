mod connections;
mod lookup;
mod preview;
mod profiles;
mod server;

use connections::{ConnectionChanged, Connections};
use gpui_kit::{
    base::{Disableable, Selectable, StyledExt},
    component::{
        ActiveTheme, Root,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};
use server::{JobQueue, ServerSnapshot, TubeSnapshot};

enum ConnectionState {
    Loading,
    Connected(Box<ServerSnapshot>),
    Failed(String),
}

enum PeekState {
    Idle,
    Loading(JobQueue),
    Finished(JobQueue, Result<Option<mamenoki::Job>, String>),
}

struct Dashboard {
    address: String,
    state: ConnectionState,
    refresh_task: Option<Task<()>>,
    search: Entity<InputState>,
    connections: Entity<Connections>,
    lookup: Entity<lookup::JobLookup>,
    selected_tube: Option<String>,
    peek: PeekState,
    peek_task: Option<Task<()>>,
    _search_subscription: Subscription,
    _connection_subscription: Subscription,
}

impl Dashboard {
    fn new(override_address: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search tubes"));
        let subscription = cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let connections = cx.new(|cx| Connections::new(override_address, window, cx));
        let address = connections.read(cx).address();
        let connection_subscription = cx.subscribe(
            &connections,
            |dashboard, _, event: &ConnectionChanged, cx| dashboard.switch_connection(&event.0, cx),
        );
        let lookup = cx.new(|cx| lookup::JobLookup::new(address.clone(), window, cx));
        let mut dashboard = Self {
            address,
            state: ConnectionState::Loading,
            refresh_task: None,
            search,
            connections,
            lookup,
            selected_tube: None,
            peek: PeekState::Idle,
            peek_task: None,
            _search_subscription: subscription,
            _connection_subscription: connection_subscription,
        };
        dashboard.refresh(cx);
        dashboard
    }

    fn switch_connection(&mut self, address: &str, cx: &mut Context<Self>) {
        self.address = address.to_string();
        self.selected_tube = None;
        self.lookup
            .update(cx, |lookup, cx| lookup.switch_connection(address, cx));
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.reset_peek();
        self.state = ConnectionState::Loading;
        cx.notify();

        let address = self.address.clone();
        let fetch = cx.background_spawn(async move { server::snapshot(&address) });
        self.refresh_task = Some(cx.spawn(async move |dashboard, cx| {
            let result = fetch.await;
            let _ = dashboard.update(cx, |dashboard, cx| {
                dashboard.state = match result {
                    Ok(snapshot) => {
                        if dashboard.selected_tube.as_ref().is_some_and(|selected| {
                            !snapshot.tubes.iter().any(|tube| tube.name == *selected)
                        }) {
                            dashboard.selected_tube = None;
                        }
                        ConnectionState::Connected(Box::new(snapshot))
                    }
                    Err(error) => ConnectionState::Failed(error),
                };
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
        let theme = cx.theme();
        let border = theme.border;
        let muted = theme.muted_foreground;
        let selection = theme.accent;
        let heading = format!("Tubes ({}/{})", matching.len(), snapshot.tubes.len());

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
                    .child(div().w(px(200.)).child(Input::new(&self.search))),
            )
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
                            .child(div().flex_1().min_w_0().child("Tube"))
                            .children(["Ready", "Reserved", "Delayed", "Buried"].map(count_cell)),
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
                        let counts = tube.stats.as_ref().ok().map(|stats| {
                            [
                                stats.jobs_ready,
                                stats.jobs_reserved,
                                stats.jobs_delayed,
                                stats.jobs_buried,
                            ]
                        });

                        let row = table_row()
                            .border_b_1()
                            .border_color(border)
                            .when(is_selected, |row| row.bg(selection))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Button::new(SharedString::from(format!("tube:{name}")))
                                        .ghost()
                                        .w_full()
                                        .label(name.clone())
                                        .selected(is_selected)
                                        .on_click(cx.listener(move |dashboard, _, _, cx| {
                                            dashboard.select_tube(&name, cx);
                                        })),
                                ),
                            )
                            .children((0..4).map(|index| {
                                count_cell(counts.map_or_else(
                                    || "—".to_string(),
                                    |values| values[index].to_string(),
                                ))
                            }));

                        div().child(row).when(is_selected, |row| {
                            row.child(tube_details(tube, cx))
                                .child(self.job_inspector(cx))
                        })
                    })),
            )
    }

    fn job_inspector(&self, cx: &mut Context<Self>) -> Div {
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
                div().flex().flex_wrap().gap_2().children(
                    [
                        (JobQueue::Ready, "Peek Ready"),
                        (JobQueue::Delayed, "Peek Delayed"),
                        (JobQueue::Buried, "Peek Buried"),
                    ]
                    .map(|(queue, label)| {
                        Button::new(label)
                            .label(label)
                            .disabled(matches!(self.peek, PeekState::Loading(_)))
                            .on_click(cx.listener(move |dashboard, _, _, cx| {
                                dashboard.peek(queue, cx);
                            }))
                    }),
                ),
            );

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
    div().flex().items_center().gap_2().px_3().py_2().text_sm()
}

fn count_cell(label: impl Into<SharedString>) -> Div {
    div()
        .w(px(72.))
        .flex_shrink_0()
        .text_right()
        .child(label.into())
}

fn tube_details(tube: &TubeSnapshot, cx: &App) -> Div {
    let theme = cx.theme();
    let panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_b_1()
        .border_color(theme.border)
        .child(div().font_semibold().child(tube.name.clone()));

    match &tube.stats {
        Ok(stats) => panel.child(div().flex().flex_wrap().gap_4().text_sm().children([
            format!("Total jobs: {}", stats.total_jobs),
            format!("Watching: {}", stats.watching),
            format!("Waiting: {}", stats.waiting),
            format!("Using: {}", stats.using),
            format!("Pause time left: {}s", stats.pause_time_left),
        ])),
        Err(error) => panel.child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(format!("Tube stats unavailable: {error}")),
        ),
    }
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
                Button::new("refresh")
                    .primary()
                    .label("Refresh")
                    .disabled(matches!(self.state, ConnectionState::Loading))
                    .on_click(cx.listener(|dashboard, _, _, cx| dashboard.refresh(cx))),
            );

        let body = match &self.state {
            ConnectionState::Loading => div().p_5().child("Loading server stats and tubes…"),
            ConnectionState::Failed(error) => div()
                .p_5()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().font_semibold().child("Could not load server"))
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(error.clone()),
                ),
            ConnectionState::Connected(snapshot) => div()
                .flex()
                .flex_col()
                .gap_5()
                .p_5()
                .child(overview(snapshot, cx))
                .child(self.tube_table(snapshot, cx)),
        };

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
                    .child(self.connections.clone())
                    .child(self.lookup.clone())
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

    application().with_assets(assets::Assets).run(move |cx| {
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
            let dashboard = cx.new(|cx| Dashboard::new(override_address, window, cx));
            cx.new(|cx| Root::new(dashboard, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
