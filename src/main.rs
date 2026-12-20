mod connections;
mod jobs;
mod lookup;
mod preview;
mod profiles;
mod server;

use std::{
    cmp::Ordering,
    time::{Duration, SystemTime},
};

use connections::Connections;
use gpui_kit::{
    base::{Disableable, ElementExt, Selectable, StyledExt},
    component::{
        ActiveTheme, Root, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement,
        switch::Switch,
    },
    prelude::FluentBuilder,
    *,
};
use server::{JobQueue, ServerSnapshot, TubeSnapshot};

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
        assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        assets::Assets.list(path)
    }
}

const COUNT_LABELS: [&str; 4] = ["Ready", "Reserved", "Delayed", "Buried"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelLayout {
    Compact,
    Stacked,
    Columns,
}

fn panel_layout(width: Pixels) -> PanelLayout {
    if width < px(800.) {
        PanelLayout::Compact
    } else if width < px(1080.) {
        PanelLayout::Stacked
    } else {
        PanelLayout::Columns
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TubeSort {
    #[default]
    Name,
    Ready(bool),
    Buried(bool),
}

fn count_width(count: u64) -> Pixels {
    px((count.checked_ilog10().unwrap_or(0) + 1) as f32 * 8.)
}

fn tube_column_width(panel_width: Pixels) -> Pixels {
    (panel_width - px(66.)) / 5.
}

fn tube_counts(tube: &TubeSnapshot) -> Option<[u64; 4]> {
    tube.stats.as_ref().ok().map(|stats| {
        [
            stats.jobs_ready,
            stats.jobs_reserved,
            stats.jobs_delayed,
            stats.jobs_buried,
        ]
    })
}

fn matching_tubes(tubes: &[TubeSnapshot], query: &str, sort: TubeSort) -> Vec<String> {
    let query = query.trim().to_ascii_lowercase();
    let mut tubes: Vec<_> = tubes
        .iter()
        .filter(|tube| tube.name.to_ascii_lowercase().contains(&query))
        .collect();
    tubes.sort_by(|left, right| {
        let order = match sort {
            TubeSort::Name => Ordering::Equal,
            TubeSort::Ready(descending) => count_order(
                tube_counts(left).map(|c| c[0]),
                tube_counts(right).map(|c| c[0]),
                descending,
            ),
            TubeSort::Buried(descending) => count_order(
                tube_counts(left).map(|c| c[3]),
                tube_counts(right).map(|c| c[3]),
                descending,
            ),
        };
        order.then_with(|| left.name.cmp(&right.name))
    });
    tubes.into_iter().map(|tube| tube.name.clone()).collect()
}

fn vanished_selection(selection: &mut Option<String>, tubes: &[TubeSnapshot]) -> Option<String> {
    if selection
        .as_ref()
        .is_some_and(|name| !tubes.iter().any(|tube| tube.name == *name))
    {
        return selection.take();
    }
    None
}

fn count_order(left: Option<u64>, right: Option<u64>, descending: bool) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) if descending => right.cmp(&left),
        (Some(left), Some(right)) => left.cmp(&right),
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inspector {
    Tube,
    Jobs,
}

fn scroll_body(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    focus: &FocusHandle,
    cx: &App,
) -> Stateful<Div> {
    let scrolling = handle.clone();
    let focus_handle = focus.clone();
    let ring = cx.theme().ring;
    div()
        .id(id)
        .size_full()
        .min_h_0()
        .min_w_0()
        .overflow_y_scroll()
        .track_scroll(handle)
        .track_focus(focus)
        .tab_stop(true)
        .border_1()
        .border_color(transparent_black())
        .focus_visible(move |style| style.border_color(ring))
        .on_key_down(move |event, window, cx| {
            let current = scrolling.offset();
            let page = scrolling.bounds().size.height;
            let end = -scrolling.max_offset().y;
            let next = match event.keystroke.key.as_str() {
                "pageup" => current.y + page,
                "pagedown" => current.y - page,
                "home" => px(0.),
                "end" => end,
                _ => return,
            };
            if !focus_handle.is_focused(window) {
                return;
            }
            scrolling.set_offset(point(px(0.), next.max(end).min(px(0.))));
            window.refresh();
            cx.stop_propagation();
        })
}

fn scroll_frame(id: impl Into<ElementId>, handle: &ScrollHandle) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .vertical_scrollbar(handle)
}

enum PeekState {
    Idle,
    Loading(JobQueue),
    Finished(JobQueue, Result<Option<server::Job>, String>, SystemTime),
}

struct Dashboard {
    address: String,
    snapshot: Option<ServerSnapshot>,
    refresh_error: Option<String>,
    last_update: Option<SystemTime>,
    send_status: Option<String>,
    refreshing: bool,
    refresh_pending: bool,
    poll_task: Option<Task<()>>,
    refresh_seconds: u32,
    refresh_task: Option<Task<()>>,
    search: Entity<InputState>,
    matching: Vec<String>,
    sort: TubeSort,
    row_scroll: ScrollHandle,
    columns: bool,
    tube_scroll: ScrollHandle,
    row_focus: FocusHandle,
    tube_focus: FocusHandle,
    dashboard_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    manage_focus: FocusHandle,
    send_focus: FocusHandle,
    tube_body_height: preview::BodyHeight,
    focused_tube: Option<String>,
    inspector: Inspector,
    compact_inspector: bool,
    tube_notice: Option<String>,
    tube_details_open: bool,
    peek_viewer: preview::Viewer,

    lookup: Entity<lookup::JobLookup>,
    worker: Entity<jobs::Worker>,
    selected_tube: Option<String>,
    pause_seconds: Entity<InputState>,
    tube_pause_task: Option<Task<()>>,
    tube_pause_status: Option<(String, String)>,
    tube_actions: bool,
    active: bool,
    reservation_opener: Option<String>,
    peek: PeekState,
    peek_task: Option<Task<()>>,
    _search_subscription: Subscription,
    _jobs_subscriptions: [Subscription; 4],
}

impl Dashboard {
    fn new(
        address: String,
        refresh_seconds: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter tubes"));
        let subscription = cx.subscribe(&search, |dashboard, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                dashboard.reorder(false, cx);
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
            cx.subscribe_in(
                &worker,
                window,
                |dashboard, _, _: &jobs::JobsChanged, window, cx| {
                    dashboard.request_refresh(cx);
                    if let Some(tube) = dashboard.reservation_opener.take()
                        && dashboard.active
                        && dashboard.selected_tube.as_deref() == Some(&tube)
                        && dashboard.worker.read(cx).reserved_job_id().is_some()
                        && !window.has_active_dialog(cx)
                    {
                        jobs::manage_reservation(&dashboard.worker, window, cx);
                    }
                    cx.notify();
                },
            ),
            cx.subscribe(&lookup, |dashboard, _, _: &lookup::Submitted, cx| {
                dashboard.inspector = Inspector::Jobs;
                dashboard.compact_inspector = true;
                dashboard.reservation_opener = None;
                cx.notify();
            }),
            cx.observe(&lookup, |_, _, cx| cx.notify()),
            cx.subscribe(&lookup, |dashboard, _, _: &jobs::JobsChanged, cx| {
                dashboard.request_refresh(cx)
            }),
        ];
        let mut dashboard = Self {
            address,
            snapshot: None,
            refresh_error: None,
            last_update: None,
            send_status: None,
            refreshing: false,
            refresh_pending: false,
            poll_task: None,
            refresh_seconds,
            refresh_task: None,
            search,
            matching: Vec::new(),
            sort: TubeSort::Name,
            row_scroll: ScrollHandle::new(),
            columns: false,
            tube_scroll: ScrollHandle::new(),
            row_focus: cx.focus_handle(),
            tube_focus: cx.focus_handle(),
            dashboard_focus: cx.focus_handle(),
            previous_focus: None,
            manage_focus: cx.focus_handle(),
            send_focus: cx.focus_handle(),
            tube_body_height: preview::BodyHeight::default(),
            focused_tube: None,
            inspector: Inspector::Tube,
            compact_inspector: false,
            tube_notice: None,
            tube_details_open: false,
            peek_viewer: preview::Viewer::default(),
            lookup,
            worker,
            selected_tube: None,
            pause_seconds,
            tube_pause_task: None,
            tube_pause_status: None,
            tube_actions: false,
            active: true,
            reservation_opener: None,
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
        let interval = Duration::from_secs(self.refresh_seconds.into());
        self.poll_task = enabled.then(|| {
            cx.spawn(async move |dashboard, cx| {
                loop {
                    cx.background_executor().timer(interval).await;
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

    fn set_refresh_interval(&mut self, seconds: u32, cx: &mut Context<Self>) {
        self.refresh_seconds = seconds;
        if self.poll_task.take().is_some() {
            self.set_auto_refresh(true, cx);
        }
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
                        if let Some(name) =
                            vanished_selection(&mut dashboard.selected_tube, &snapshot.tubes)
                        {
                            dashboard.tube_notice =
                                Some(format!("{name} disappeared during refresh."));
                            dashboard.reset_peek();
                        }
                        dashboard.snapshot = Some(snapshot);
                        dashboard.reorder(true, cx);
                        dashboard.refresh_error = None;
                        dashboard.last_update = Some(SystemTime::now());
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

    fn reorder(&mut self, preserve_anchor: bool, cx: &App) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let next = matching_tubes(&snapshot.tubes, &self.search.read(cx).value(), self.sort);
        if preserve_anchor {
            if self.matching != next {
                let top = self.row_scroll.top_item();
                if let Some(index) = self
                    .matching
                    .get(top)
                    .and_then(|name| next.iter().position(|item| item == name))
                    .or_else(|| next.len().checked_sub(1).map(|last| top.min(last)))
                {
                    self.row_scroll.scroll_to_top_of_item(index);
                }
            }
        } else {
            self.row_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.matching = next;
    }

    fn select_tube(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_tube.as_deref() != Some(name) {
            self.reset_peek();
            self.tube_actions = false;
            self.tube_details_open = false;
            self.reservation_opener = None;
            self.selected_tube = Some(name.to_owned());
            self.tube_notice = None;
            self.tube_scroll.set_offset(point(px(0.), px(0.)));
        }
        if let Some(index) = self.matching.iter().position(|item| item == name) {
            self.row_scroll.scroll_to_item(index);
        }
        self.focused_tube = Some(name.to_owned());
        self.show_inspector(Inspector::Tube, cx);
        if panel_layout(window.viewport_size().width) == PanelLayout::Compact {
            self.tube_focus.focus(window, cx);
        } else {
            self.row_focus.focus(window, cx);
        }
    }

    fn choose_inspector(
        &mut self,
        inspector: Inspector,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_inspector(inspector, cx);
        if panel_layout(window.viewport_size().width) == PanelLayout::Compact {
            match inspector {
                Inspector::Tube => self.tube_focus.focus(window, cx),
                Inspector::Jobs => self
                    .lookup
                    .update(cx, |lookup, cx| lookup.focus_results(window, cx)),
            }
        }
    }

    fn show_inspector(&mut self, inspector: Inspector, cx: &mut Context<Self>) {
        self.inspector = inspector;
        self.compact_inspector = true;
        self.reservation_opener = None;
        self.lookup.update(cx, |lookup, _| {
            lookup.set_results_visible(inspector == Inspector::Jobs)
        });
        cx.notify();
    }

    fn activate(&mut self, window: &mut Window, _: &mut Context<Self>) {
        self.active = true;
        if let Some(focus) = self.previous_focus.clone() {
            window.on_next_frame(move |window, cx| focus.focus(window, cx));
        }
    }

    fn deactivate(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.dashboard_focus.contains_focused(window, cx) {
            self.previous_focus = window.focused(cx);
        }
        self.active = false;
        self.reservation_opener = None;
        self.lookup
            .update(cx, |lookup, _| lookup.set_results_visible(false));
    }

    fn back_to_tubes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compact_inspector = false;
        self.reservation_opener = None;
        self.lookup
            .update(cx, |lookup, _| lookup.set_results_visible(false));
        self.row_focus.focus(window, cx);
        cx.notify();
    }

    fn reset_peek(&mut self) {
        self.peek_task = None;
        self.peek = PeekState::Idle;
        self.peek_viewer = preview::Viewer::default();
    }

    fn apply_pause(&mut self, tube: String, seconds: u32, cx: &mut Context<Self>) {
        if self.tube_pause_task.is_some() {
            return;
        }
        let resume = seconds == 0;
        let progress = if resume { "Resuming" } else { "Pausing" };
        self.tube_pause_status = Some((tube.clone(), format!("{progress} {tube}…")));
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
                    Err(error) => format!("{error} Target: {tube} on {}.", dashboard.address),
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

        if matches!(self.peek, PeekState::Loading(_)) {
            return;
        }
        self.peek = PeekState::Loading(queue);
        cx.notify();

        let address = self.address.clone();
        let fetch = cx.background_spawn(async move { server::peek(&address, &tube, queue) });
        self.peek_task = Some(cx.spawn(async move |dashboard, cx| {
            let result = fetch.await;
            let _ = dashboard.update(cx, |dashboard, cx| {
                dashboard.peek_viewer = preview::Viewer::default();
                dashboard.peek = PeekState::Finished(queue, result, SystemTime::now());
                cx.notify();
            });
        }));
    }
}

impl Dashboard {
    fn reservation_bar(&self, cx: &mut Context<Self>) -> Div {
        let worker = self.worker.read(cx);
        let summary = worker.summary();
        let status = worker.status();
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .text_sm()
            .when_some(summary, |bar, summary| {
                bar.child(
                    div()
                        .flex_shrink_0()
                        .child(format!("Reserved #{}", summary.id)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("· {} ·", summary.tube)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .child(format!("~{} s left", summary.seconds)),
                )
                .child(
                    button("manage-reservation")
                        .label("Manage reservation")
                        .track_focus(&self.manage_focus)
                        .flex_shrink_0()
                        .on_click(cx.listener(|dashboard, _, window, cx| {
                            dashboard.manage_focus.focus(window, cx);
                            jobs::manage_reservation(&dashboard.worker, window, cx);
                        })),
                )
            })
            .children(status.map(|status| div().min_w_0().truncate().child(status)))
    }

    fn tube_toolbar(&self, columns: bool, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.search)))
                    .child(div().text_sm().child(format!(
                            "{} of {}",
                            self.matching.len(),
                            self.snapshot
                                .as_ref()
                                .map_or(0, |snapshot| snapshot.tubes.len())
                        ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(columns, |row| row.pl(px(5.)).pr(px(13.)).gap_2())
                    .text_xs()
                    .text_color(muted)
                    .children(
                        [
                            ("Tube", TubeSort::Name),
                            ("Ready", TubeSort::Ready(true)),
                            ("Reserved", TubeSort::Name),
                            ("Delayed", TubeSort::Name),
                            ("Buried", TubeSort::Buried(true)),
                        ]
                        .into_iter()
                        .enumerate()
                        .filter_map(|(index, (label, sort))| {
                            if matches!(index, 2 | 3) {
                                return columns
                                    .then(|| div().flex_1().min_w_0().text_right().child(label));
                            }
                            let direction = match (self.sort, sort) {
                                (TubeSort::Name, TubeSort::Name) => " ↑",
                                (TubeSort::Ready(true), TubeSort::Ready(_))
                                | (TubeSort::Buried(true), TubeSort::Buried(_)) => " ↓",
                                (TubeSort::Ready(false), TubeSort::Ready(_))
                                | (TubeSort::Buried(false), TubeSort::Buried(_)) => " ↑",
                                _ => "",
                            };
                            Some(
                                div()
                                    .when(columns, |header| {
                                        header
                                            .flex()
                                            .flex_1()
                                            .min_w_0()
                                            .when(index > 0, |header| header.justify_end())
                                    })
                                    .child(
                                        button(label)
                                            .ghost()
                                            .when(columns, |button| button.px_0())
                                            .when(!columns, |button| button.px_1())
                                            .small()
                                            .selected(!direction.is_empty())
                                            .label(format!("{label}{direction}"))
                                            .on_click(cx.listener(move |dashboard, _, _, cx| {
                                                dashboard.sort = match (dashboard.sort, sort) {
                                                    (
                                                        TubeSort::Ready(descending),
                                                        TubeSort::Ready(_),
                                                    ) => TubeSort::Ready(!descending),
                                                    (
                                                        TubeSort::Buried(descending),
                                                        TubeSort::Buried(_),
                                                    ) => TubeSort::Buried(!descending),
                                                    (_, sort) => sort,
                                                };
                                                dashboard.reorder(false, cx);
                                                cx.notify();
                                            })),
                                    ),
                            )
                        }),
                    ),
            )
    }

    fn tube_rows(
        &self,
        columns: bool,
        panel_width: Pixels,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let border = theme.border;
        let accent = theme.accent;
        let muted = theme.muted_foreground;
        let ring = theme.ring;
        let mut body = scroll_body(
            ("tube-rows", cx.entity_id()),
            &self.row_scroll,
            &self.row_focus,
            cx,
        )
        .flex()
        .flex_col()
        .px_2()
        .pr_4()
        .on_key_down(cx.listener(|dashboard, event: &KeyDownEvent, window, cx| {
            if !dashboard.row_focus.is_focused(window) || dashboard.matching.is_empty() {
                return;
            }
            let current = dashboard
                .focused_tube
                .as_ref()
                .and_then(|name| dashboard.matching.iter().position(|item| item == name));
            let next = match event.keystroke.key.as_str() {
                "up" => current.map_or(0, |index| index.saturating_sub(1)),
                "down" => current.map_or(0, |index| (index + 1).min(dashboard.matching.len() - 1)),
                "enter" => {
                    let name = dashboard.matching[current.unwrap_or(0)].clone();
                    dashboard.select_tube(&name, window, cx);
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            };
            dashboard.focused_tube = Some(dashboard.matching[next].clone());
            dashboard.row_scroll.scroll_to_item(next);
            cx.stop_propagation();
            cx.notify();
        }));
        if self.matching.is_empty() {
            body = body
                .child(match (&self.snapshot, &self.refresh_error) {
                    (None, Some(_)) => "Could not load server. See Activity for the full error.",
                    (None, None) => "Loading server stats and tubes…",
                    (Some(snapshot), _) if snapshot.tubes.is_empty() => "No tubes",
                    _ => "No matches",
                })
                .when(
                    self.snapshot.is_none() && self.refresh_error.is_some(),
                    |body| {
                        body.child(
                            button("reconnect-empty")
                                .label("Reconnect")
                                .disabled(self.refreshing)
                                .on_click(
                                    cx.listener(|dashboard, _, _, cx| {
                                        dashboard.request_refresh(cx)
                                    }),
                                ),
                        )
                    },
                )
                .when(
                    self.snapshot
                        .as_ref()
                        .is_some_and(|snapshot| !snapshot.tubes.is_empty()),
                    |body| {
                        body.child(button("clear-filter").label("Clear filter").on_click(
                            cx.listener(|dashboard, _, window, cx| {
                                dashboard.search.update(cx, |input, cx| {
                                    input.set_value("", window, cx);
                                    input.focus(window, cx);
                                });
                                dashboard.reorder(false, cx);
                                cx.notify();
                            }),
                        ))
                    },
                );
        }
        if let Some(snapshot) = &self.snapshot {
            let by_name: std::collections::HashMap<_, _> = snapshot
                .tubes
                .iter()
                .map(|tube| (tube.name.as_str(), tube))
                .collect();
            body = body.children(
                self.matching
                    .iter()
                    .filter_map(|name| by_name.get(name.as_str()))
                    .map(|tube| {
                        let name = tube.name.clone();
                        let selected = self.selected_tube.as_deref() == Some(&name);
                        let focused = self.focused_tube.as_deref() == Some(&name);
                        let counts = tube_counts(tube);
                        let cell_width = (panel_width - px(46.)) / 4.;
                        let pairs = !columns
                            && counts.is_some_and(|counts| {
                                counts
                                    .iter()
                                    .any(|count| count_width(*count) + px(6.) > cell_width)
                            });
                        let value_width = if columns {
                            tube_column_width(panel_width)
                        } else if pairs {
                            (panel_width - px(38.)) / 2.
                        } else {
                            cell_width
                        };
                        let count_cell =
                            |(index, label): (usize, &str)| {
                                let value = counts.map(|counts| counts[index]);
                                let active = matches!(
                                    (index, self.sort),
                                    (0, TubeSort::Ready(_)) | (3, TubeSort::Buried(_))
                                );
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .when(columns, |cell| cell.text_right())
                                    .child(
                                        div()
                                            .line_height(px(18.))
                                            .whitespace_nowrap()
                                            .when(!columns, |value| value.font_semibold())
                                            .when(
                                                value.is_some_and(|count| {
                                                    count_width(count) + px(8.) > value_width
                                                }),
                                                |value| value.text_xs(),
                                            )
                                            .when(active, |value| value.font_bold())
                                            .when(
                                                value.is_none_or(|count| count == 0) && !active,
                                                |value| value.text_color(muted),
                                            )
                                            .child(value.map_or_else(
                                                || "—".into(),
                                                |count| count.to_string(),
                                            )),
                                    )
                                    .when(!columns, |cell| {
                                        cell.child(
                                            div()
                                                .text_xs()
                                                .line_height(px(15.))
                                                .text_color(muted)
                                                .child(label.to_owned()),
                                        )
                                    })
                            };
                        div()
                            .id(SharedString::from(name.clone()))
                            .flex()
                            .flex_shrink_0()
                            .relative()
                            .gap_1()
                            .when(columns, |row| row.gap_2())
                            .when(!columns, |row| row.flex_col())
                            .px_1()
                            .py_1()
                            .text_sm()
                            .border_b_1()
                            .border_color(border)
                            .when(selected, |row| row.bg(accent))
                            .when(focused, |row| {
                                row.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_1()
                                        .bottom_1()
                                        .w(px(2.))
                                        .bg(ring),
                                )
                            })
                            .hover(move |row| row.bg(accent))
                            .cursor_pointer()
                            .aria_label(name.clone())
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .line_height(px(18.))
                                    .when(selected, |name| name.font_semibold())
                                    .when(columns, |name| name.flex_1())
                                    .child(name.clone()),
                            )
                            .when(columns, |row| {
                                row.children(COUNT_LABELS.into_iter().enumerate().map(count_cell))
                            })
                            .when(!columns, |row| {
                                let mut values = COUNT_LABELS.into_iter().enumerate();
                                if pairs {
                                    row.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(
                                                div().flex().gap_1().children(
                                                    values.by_ref().take(2).map(count_cell),
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .gap_1()
                                                    .children(values.map(count_cell)),
                                            ),
                                    )
                                } else {
                                    row.child(div().flex().gap_1().children(values.map(count_cell)))
                                }
                            })
                            .on_click(cx.listener(move |dashboard, _, window, cx| {
                                dashboard.select_tube(&name, window, cx)
                            }))
                    }),
            );
        }
        scroll_frame(("tube-rows-frame", cx.entity_id()), &self.row_scroll).child(body)
    }

    fn tube_details(
        &self,
        tube: &TubeSnapshot,
        preview_height: Pixels,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(theme.border)
            .child(div().font_semibold().child(tube.name.clone()));

        let stats = tube.stats.as_ref().ok();
        let paused = stats.is_some_and(|stats| stats.pause_time_left > 0);
        let busy = self.tube_pause_task.is_some();
        let name = tube.name.clone();
        let target = name.clone();
        panel
            .when(paused, |panel| panel.child("Paused"))
                        .child(button("tube-actions").label("Tube actions")
                .on_click(cx.listener(|dashboard, _, _, cx| {
                    dashboard.tube_actions = !dashboard.tube_actions;
                    cx.notify();
                })))
            .child(self.job_inspector(preview_height, cx))
            .when(self.tube_actions, |panel| panel
                .child("The next ready job becomes temporarily unavailable to other workers and may differ from the preview.")
                .child(button("consume-message").label("Reserve next ready job")
                    .disabled(!self.worker.read(cx).can_consume())
                    .on_click(cx.listener(move |dashboard, _, _, cx| {
                        if dashboard.worker.read(cx).can_consume() {
                            dashboard.reservation_opener = Some(target.clone());
                            dashboard.worker.update(cx, |worker, cx| worker.consume(target.clone(), cx));
                            cx.notify();
                        }
                    })))
                .child(div().flex().flex_wrap().items_end().gap_2()
                    .when(!paused, |row| row.child(div().w(px(160.)).text_sm()
                        .child("Pause duration (seconds)")
                        .child(Input::new(&self.pause_seconds).disabled(busy))))
                    .child(button("tube-pause").label(if paused { "Resume tube" } else { "Pause tube…" })
                        .disabled(busy)
                        .on_click(cx.listener(move |dashboard, _, window, cx| {
                            if paused {
                                dashboard.apply_pause(name.clone(), 0, cx);
                            } else {
                                dashboard.confirm_pause(name.clone(), window, cx);
                            }
                        })))))
            .children(self.tube_pause_status.as_ref().map(|(_, message)| div().text_sm().child(message.clone())))
            .child(button("tube-details").ghost().label("Tube details").on_click(cx.listener(|dashboard, _, _, cx| {
                dashboard.tube_details_open = !dashboard.tube_details_open;
                cx.notify();
            })))
            .children(stats.filter(|_| self.tube_details_open).map(|stats| div().flex().flex_wrap().gap_2().text_sm().children([
                format!("Watching: {}", stats.watching), format!("Waiting: {}", stats.waiting),
                format!("Using: {}", stats.using), format!("Pause time left: {} s", stats.pause_time_left),
                format!("Urgent within Ready: {}", stats.jobs_urgent),
                format!("Created since startup: {}", stats.total_jobs),
            ])))
            .children(tube.stats.as_ref().err().map(|error| div().text_sm().child(format!("Tube stats unavailable: {error}"))))
    }

    fn confirm_pause(&mut self, tube: String, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(seconds @ 1..) = self.pause_seconds.read(cx).value().trim().parse::<u32>() else {
            self.tube_pause_status = Some((tube, "Enter a positive number of seconds.".into()));
            self.pause_seconds
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
            cx.notify();
            return;
        };
        let owner = cx.weak_entity();
        jobs::confirm(
            window,
            cx,
            "Pause tube",
            format!("Pause {tube} on {} for {seconds} seconds?", self.address),
            false,
            |_| true,
            move |cx| {
                let _ = owner.update(cx, |dashboard, cx| {
                    dashboard.apply_pause(tube.clone(), seconds, cx)
                });
            },
        );
    }

    fn job_inspector(&self, preview_height: Pixels, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let panel = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(theme.border)
            .child("Inspect without reserving")
            .child(
                div().flex().flex_wrap().gap_2().children(
                    [
                        (JobQueue::Ready, "Peek Ready"),
                        (JobQueue::Delayed, "Peek Delayed"),
                        (JobQueue::Buried, "Peek Buried"),
                    ]
                    .map(|(queue, label)| {
                        button(label)
                            .when(matches!(queue, JobQueue::Ready), |button| button.primary())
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
            PeekState::Finished(queue, Ok(None), _) => {
                panel.child(format!("No {} jobs in this tube.", queue.name()))
            }
            PeekState::Finished(queue, Err(error), _) => {
                let queue = *queue;
                panel.child(error.clone()).child(
                    button("retry-peek").label("Retry peek").on_click(
                        cx.listener(move |dashboard, _, _, cx| dashboard.peek(queue, cx)),
                    ),
                )
            }
            PeekState::Finished(queue, Ok(Some(job)), time) => panel
                .child(div().font_semibold().child(format!(
                    "Job #{} · State when peeked: {}",
                    job.id,
                    queue.name()
                )))
                .child(div().text_sm().child(observation_age(*time, "Peeked")))
                .child(self.peek_viewer.render(
                    ("peek-payload", job.id),
                    &job.payload,
                    preview_height,
                    cx,
                )),
        }
    }
}

fn observation_age(time: SystemTime, label: &str) -> String {
    let since_epoch = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let clock = since_epoch % 86_400;
    format!(
        "{label} {:02}:{:02}:{:02} UTC",
        clock / 3600,
        clock / 60 % 60,
        clock % 60
    )
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let layout = panel_layout(viewport.width);
        let compact = layout == PanelLayout::Compact;
        let short = viewport.height < px(470.);
        let tube_width = match layout {
            PanelLayout::Compact => viewport.width,
            PanelLayout::Stacked => viewport.width * 0.44,
            PanelLayout::Columns => (viewport.width * 0.46).max(px(480.)),
        };
        let columns = layout == PanelLayout::Columns
            && self.snapshot.as_ref().is_none_or(|snapshot| {
                let cell_width = tube_column_width(tube_width);
                snapshot
                    .tubes
                    .iter()
                    .filter_map(tube_counts)
                    .all(|counts| counts.iter().all(|count| count_width(*count) <= cell_width))
            });
        if self.columns != columns {
            self.row_scroll
                .scroll_to_top_of_item(self.row_scroll.top_item());
            self.columns = columns;
        }
        let border = cx.theme().border;
        let preview_height =
            ((viewport.height - px(if short { 185. } else { 235. })) / 2.).clamp(px(32.), px(220.));
        let filter = self.tube_toolbar(columns, cx);
        let lookup_form = self.lookup.clone();
        let jobs_count = lookup_form.read(cx).count();
        let show_list = !compact || !self.compact_inspector;
        let selectors = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .px_2()
            .flex_shrink_0()
            .when(compact && self.compact_inspector, |bar| {
                bar.child(button("back-to-tubes").label("Back to tubes").on_click(
                    cx.listener(|dashboard, _, window, cx| dashboard.back_to_tubes(window, cx)),
                ))
            })
            .child(
                button("tube-inspector")
                    .label("Tube")
                    .selected(self.inspector == Inspector::Tube && (!compact || !show_list))
                    .on_click(cx.listener(|dashboard, _, window, cx| {
                        dashboard.choose_inspector(Inspector::Tube, window, cx)
                    })),
            )
            .child(
                button("lookup-inspector")
                    .label(format!("Jobs ({jobs_count})"))
                    .selected(self.inspector == Inspector::Jobs && (!compact || !show_list))
                    .on_click(cx.listener(|dashboard, _, window, cx| {
                        dashboard.choose_inspector(Inspector::Jobs, window, cx)
                    })),
            );

        let inspector_body = (!compact || !show_list).then(|| match self.inspector {
            Inspector::Tube => {
                let selected = self.snapshot.as_ref().and_then(|snapshot| {
                    snapshot
                        .tubes
                        .iter()
                        .find(|tube| self.selected_tube.as_deref() == Some(&tube.name))
                });
                scroll_frame(("tube-inspector-frame", cx.entity_id()), &self.tube_scroll).child(
                    scroll_body(
                        ("tube-inspector-body", cx.entity_id()),
                        &self.tube_scroll,
                        &self.tube_focus,
                        cx,
                    )
                    .pr_3()
                    .on_prepaint(self.tube_body_height.measure())
                    .children(
                        self.tube_notice
                            .as_ref()
                            .map(|notice| div().p_2().child(notice.clone())),
                    )
                    .when_some(selected, |body, tube| {
                        body.child(self.tube_details(
                            tube,
                            self.tube_body_height.preview_cap(preview_height),
                            cx,
                        ))
                    })
                    .when(selected.is_none(), |body| {
                        body.child(div().p_2().child(
                            "Select a tube to inspect its next job, or enter a job ID above.",
                        ))
                    }),
                )
            }
            Inspector::Jobs => self
                .lookup
                .update(cx, |lookup, cx| lookup.results(preview_height, cx)),
        });
        let workspace = div().flex_1().min_h_0().min_w_0().flex();
        let workspace = if compact && short && show_list {
            workspace
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .child(div().flex_1().min_w_0().child(filter))
                        .child(div().flex_1().min_w_0().child(lookup_form).child(selectors)),
                )
                .child(self.tube_rows(false, tube_width, cx))
        } else if compact {
            workspace
                .flex_col()
                .gap_1()
                .when(show_list, |workspace| workspace.child(filter))
                .child(lookup_form)
                .child(selectors)
                .when(show_list, |workspace| {
                    workspace.child(self.tube_rows(false, tube_width, cx))
                })
                .children(inspector_body)
        } else {
            workspace
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .min_w_0()
                        .gap_1()
                        .w(relative(if layout == PanelLayout::Columns {
                            0.46
                        } else {
                            0.44
                        }))
                        .when(layout == PanelLayout::Columns, |left| left.min_w(px(480.)))
                        .border_r_1()
                        .border_color(border)
                        .child(filter)
                        .child(self.tube_rows(columns, tube_width, cx)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .gap_1()
                        .child(lookup_form)
                        .child(selectors)
                        .children(inspector_body),
                )
        };

        div()
            .id(("dashboard", cx.entity_id()))
            .track_focus(&self.dashboard_focus)
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .on_key_down(
                cx.listener(move |dashboard, event: &KeyDownEvent, window, cx| {
                    if compact && dashboard.compact_inspector && event.keystroke.key == "escape" {
                        dashboard.back_to_tubes(window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(self.server_header(short, viewport.width < px(640.), cx))
            .child(self.reservation_bar(cx))
            .children(
                self.tube_pause_status
                    .as_ref()
                    .map(|(_, status)| status)
                    .or(self.send_status.as_ref())
                    .map(|status| div().px_2().text_sm().truncate().child(status.clone())),
            )
            .child(workspace)
    }
}

impl Dashboard {
    fn send_button(&self, cx: &mut Context<Self>) -> Button {
        button("open-composer")
            .label("Send job")
            .track_focus(&self.send_focus)
            .on_click(cx.listener(move |dashboard, _, window, cx| {
                dashboard.send_focus.focus(window, cx);
                let owner = cx.weak_entity();
                jobs::open_composer(
                    dashboard.address.clone(),
                    dashboard
                        .selected_tube
                        .clone()
                        .unwrap_or_else(|| "default".into()),
                    window,
                    cx,
                    move |cx, success, status| {
                        let _ = owner.update(cx, |dashboard, cx| {
                            dashboard.send_status = Some(status);
                            if success {
                                dashboard.request_refresh(cx);
                            }
                            cx.notify();
                        });
                    },
                );
            }))
    }

    fn server_header(&self, short: bool, narrow: bool, cx: &mut Context<Self>) -> Div {
        let border = cx.theme().border;
        let totals = self.snapshot.as_ref().map(|snapshot| {
            let stats = &snapshot.stats;
            [
                stats.jobs_ready,
                stats.jobs_reserved,
                stats.jobs_delayed,
                stats.jobs_buried,
            ]
        });
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let tile = theme.muted;
        let has_activity = self.refresh_error.is_some()
            || self.send_status.is_some()
            || self.lookup.read(cx).write_status().is_some()
            || self.worker.read(cx).status().is_some()
            || self.tube_pause_status.is_some();
        let updated = self.last_update.map(|time| {
            observation_age(
                time,
                if self.refresh_error.is_some() {
                    "Stale · Updated"
                } else {
                    "Updated"
                },
            )
        });
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_1()
            .px_2()
            .pb_1()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().min_w_0().flex_1().text_sm().truncate().child(format!(
                        "{} · {}",
                        self.tab_status(),
                        self.address
                    )))
                    .child(self.refresh_switch(cx))
                    .child(
                        button("refresh")
                            .flex_shrink_0()
                            .when(self.refreshing, |button| button.primary())
                            .label(if self.refresh_error.is_some() {
                                "Reconnect"
                            } else {
                                "Refresh"
                            })
                            .on_click(cx.listener(|dashboard, _, _, cx| {
                                if !dashboard.refreshing {
                                    dashboard.request_refresh(cx);
                                }
                            })),
                    )
                    .when(!narrow, |row| row.child(self.send_button(cx))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .children(updated.map(|stamp| div().flex_shrink_0().child(stamp)))
                    .children(self.snapshot.as_ref().map(|snapshot| {
                        let stats = &snapshot.stats;
                        div().min_w_0().truncate().child(format!(
                            "Version {} · {} connection{} · {} s uptime",
                            stats.version,
                            stats.current_connections,
                            if stats.current_connections == 1 {
                                ""
                            } else {
                                "s"
                            },
                            stats.uptime
                        ))
                    }))
                    .when(narrow, |row| row.child(self.send_button(cx).small()))
                    .when(has_activity, |row| {
                        row.child(
                            button("server-activity")
                                .ghost()
                                .small()
                                .label("Activity")
                                .on_click(cx.listener(|dashboard, _, window, cx| {
                                    dashboard.open_activity(window, cx)
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .children(COUNT_LABELS.into_iter().enumerate().map(|(index, label)| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .rounded_md()
                            .bg(tile)
                            .px_2()
                            .when(!short, |cell| cell.py_1())
                            .child(
                                div()
                                    .font_semibold()
                                    .when(short, |value| value.text_sm())
                                    .child(totals.map_or_else(
                                        || "—".into(),
                                        |counts| counts[index].to_string(),
                                    )),
                            )
                            .child(div().text_xs().text_color(muted).child(label))
                    })),
            )
    }

    fn refresh_switch(&self, cx: &mut Context<Self>) -> Switch {
        Switch::new("auto-refresh")
            .label("Auto-refresh")
            .checked(self.poll_task.is_some())
            .on_change(
                cx.listener(|dashboard, enabled, _, cx| dashboard.set_auto_refresh(*enabled, cx)),
            )
    }

    fn open_activity(&self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            let details = owner
                .update(cx, |dashboard, cx| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(dashboard.address.clone())
                        .children(dashboard.refresh_error.iter().cloned())
                        .children(dashboard.send_status.iter().cloned())
                        .children(dashboard.lookup.read(cx).write_status().map(str::to_owned))
                        .children(dashboard.worker.read(cx).status())
                        .children(
                            dashboard
                                .tube_pause_status
                                .as_ref()
                                .map(|(_, status)| status.clone()),
                        )
                })
                .ok();
            dialog
                .title("Server activity")
                .centered()
                .width(px(460.))
                .child(
                    div()
                        .id("server-details-body")
                        .max_h(window.viewport_size().height - px(155.))
                        .overflow_y_scroll()
                        .children(details),
                )
                .footer(
                    div().flex().justify_end().child(
                        button("server-details-close")
                            .label("Close")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
    }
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

#[cfg(test)]
mod tests {
    use super::{
        PanelLayout, TubeSnapshot, TubeSort, matching_tubes, panel_layout, vanished_selection,
    };
    use gpui_kit::px;

    #[test]
    fn dashboard_layout_boundaries() {
        assert_eq!(panel_layout(px(799.)), PanelLayout::Compact);
        assert_eq!(panel_layout(px(800.)), PanelLayout::Stacked);
        assert_eq!(panel_layout(px(1079.)), PanelLayout::Stacked);
        assert_eq!(panel_layout(px(1080.)), PanelLayout::Columns);
    }

    fn tube(name: &str, counts: Option<(u64, u64)>) -> TubeSnapshot {
        TubeSnapshot {
            name: name.into(),
            stats: counts
                .map(|(jobs_ready, jobs_buried)| mamenoki::TubeStatistics {
                    name: name.into(),
                    jobs_ready,
                    jobs_buried,
                    jobs_urgent: 0,
                    jobs_reserved: 0,
                    jobs_delayed: 0,
                    total_jobs: jobs_ready + jobs_buried,
                    using: 0,
                    waiting: 0,
                    watching: 0,
                    pause: 0,
                    cmd_delete: 0,
                    cmd_pause_tube: 0,
                    pause_time_left: 0,
                })
                .ok_or_else(|| "Unavailable".into()),
        }
    }

    #[test]
    fn filters_by_name_and_sorts_counts_with_stable_ties_and_missing_stats_last() {
        let tubes = [
            tube("jobs-z", Some((2, 5))),
            tube("jobs-b", Some((2, 5))),
            tube("jobs-0", None),
            tube("jobs-a", Some((8, 1))),
            tube("other", Some((0, 0))),
        ];
        let names = |sort| matching_tubes(&tubes, "  JOBS- ", sort);
        assert_eq!(
            names(TubeSort::Name),
            ["jobs-0", "jobs-a", "jobs-b", "jobs-z"]
        );
        assert_eq!(
            names(TubeSort::Ready(true)),
            ["jobs-a", "jobs-b", "jobs-z", "jobs-0"]
        );
        assert_eq!(
            names(TubeSort::Ready(false)),
            ["jobs-b", "jobs-z", "jobs-a", "jobs-0"]
        );
        assert_eq!(
            names(TubeSort::Buried(true)),
            ["jobs-b", "jobs-z", "jobs-a", "jobs-0"]
        );
        assert_eq!(
            names(TubeSort::Buried(false)),
            ["jobs-a", "jobs-b", "jobs-z", "jobs-0"]
        );
    }

    #[test]
    fn selection_uses_name_across_count_changes_and_clears_when_removed() {
        let mut selected = Some("jobs".into());
        let tubes = [tube("other", Some((99, 0))), tube("jobs", None)];
        assert_eq!(vanished_selection(&mut selected, &tubes), None);
        assert_eq!(selected.as_deref(), Some("jobs"));
        assert_eq!(
            vanished_selection(&mut selected, &tubes[..1]).as_deref(),
            Some("jobs")
        );
        assert!(selected.is_none());
    }
}
