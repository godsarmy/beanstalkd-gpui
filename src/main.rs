mod server;

use gpui_kit::{
    base::{Disableable, StyledExt},
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants},
    },
    prelude::FluentBuilder,
    *,
};
use server::ServerSnapshot;

enum ConnectionState {
    Loading,
    Connected(Box<ServerSnapshot>),
    Failed(String),
}

struct Dashboard {
    address: String,
    state: ConnectionState,
    refresh_task: Option<Task<()>>,
}

impl Dashboard {
    fn new(address: String, cx: &mut Context<Self>) -> Self {
        let mut dashboard = Self {
            address,
            state: ConnectionState::Loading,
            refresh_task: None,
        };
        dashboard.refresh(cx);
        dashboard
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.state = ConnectionState::Loading;
        cx.notify();

        let address = self.address.clone();
        let fetch = cx.background_spawn(async move { server::snapshot(&address) });
        self.refresh_task = Some(cx.spawn(async move |dashboard, cx| {
            let result = fetch.await;
            let _ = dashboard.update(cx, |dashboard, cx| {
                dashboard.state = match result {
                    Ok(snapshot) => ConnectionState::Connected(Box::new(snapshot)),
                    Err(error) => ConnectionState::Failed(error),
                };
                cx.notify();
            });
        }));
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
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
            ConnectionState::Connected(snapshot) => overview(snapshot, cx),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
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
        .gap_5()
        .p_5()
        .child(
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
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .font_semibold()
                        .child(format!("Tubes ({})", snapshot.tubes.len())),
                )
                .when(snapshot.tubes.is_empty(), |list| {
                    list.child(div().text_color(theme.muted_foreground).child("No tubes"))
                })
                .children(snapshot.tubes.iter().map(|tube| {
                    div()
                        .border_b_1()
                        .border_color(theme.border)
                        .py_2()
                        .child(tube.clone())
                })),
        )
}

fn main() {
    let address = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:11300".to_string());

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
                size(px(820.), px(600.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("beanstalkd-gpui".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        open_window(options, cx, |_, cx| {
            cx.new(|cx| Dashboard::new(address, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
