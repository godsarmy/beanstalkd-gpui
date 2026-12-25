mod connections;
mod jobs;
mod lookup;
mod preview;
mod profiles;
mod server;

use std::{
    cmp::Ordering,
    collections::{HashMap, VecDeque},
    time::{Duration, Instant, SystemTime},
};

use connections::Connections;
use gpui_kit::{
    base::{Disableable, ElementExt, StyledExt},
    component::{
        ActiveTheme, Icon, IndexPath, Root, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        clipboard::Clipboard,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement,
        select::{Select, SelectEvent, SelectItem, SelectState},
        switch::Switch,
        tab::{Tab, TabBar},
    },
    prelude::FluentBuilder,
    *,
};
use server::{JobQueue, ServerSnapshot, SnapshotError, TubeSnapshot};

const APP_ICON: &str = "app-icon.svg";

fn button(id: impl Into<ElementId>) -> Button {
    Button::new(id).active(|style| style.opacity(0.60))
}

fn tube_icon(cx: &App) -> Icon {
    Icon::from(assets::IconName::Layers)
        .small()
        .text_color(cx.theme().muted_foreground)
}

fn tube_section(title: &'static str, compact: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .when(!compact, |section| section.gap_1())
        .child(
            div()
                .text_sm()
                .font_semibold()
                .whitespace_nowrap()
                .when(compact, |heading| heading.line_height(px(16.)))
                .child(title),
        )
}

fn stat_tile(label: &'static str, value: String, short: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .min_w_0()
        .rounded_md()
        .bg(theme.muted)
        .px_2()
        .when(!short, |tile| tile.py_1())
        .child(
            div()
                .font_semibold()
                .when(short, |value| value.text_sm())
                .child(value),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(label),
        )
}

assets::icon_assets!(TubeAssets, [Layers]);

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == APP_ICON {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../assets/app-icon.svg"
            ))));
        }
        match TubeAssets.load(path)? {
            Some(asset) => Ok(Some(asset)),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = assets::Assets.list(path)?;
        paths.extend(TubeAssets.list(path)?);
        Ok(paths)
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

impl SelectItem for TubeSort {
    type Value = Self;

    fn title(&self) -> SharedString {
        match self {
            Self::Name => "Name A–Z",
            Self::Ready(true) => "Most ready jobs",
            Self::Ready(false) => "Fewest ready jobs",
            Self::Buried(true) => "Most buried jobs",
            Self::Buried(false) => "Fewest buried jobs",
        }
        .into()
    }

    fn value(&self) -> &Self::Value {
        self
    }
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

enum ConnectionStatus {
    Connected,
    Connecting,
    Offline,
}

struct ActivityResult(String);

#[derive(Clone, Copy)]
enum TubeAction {
    Pause,
    MakeJobsReady,
}

struct Dashboard {
    address: String,
    snapshot: Option<ServerSnapshot>,
    refresh_error: Option<SnapshotError>,
    error_details_open: bool,
    last_update: Option<SystemTime>,
    activity: VecDeque<(SystemTime, String)>,
    activity_timezone: profiles::ActivityTimezone,
    activity_open: bool,
    activity_scroll: ScrollHandle,
    activity_focus: FocusHandle,
    activity_button_focus: FocusHandle,
    refreshing: bool,
    refresh_pending: bool,
    poll_task: Option<Task<()>>,
    refresh_seconds: u32,
    refresh_task: Option<Task<()>>,
    search: Entity<InputState>,
    matching: Vec<String>,
    tube_sort: Entity<SelectState<Vec<TubeSort>>>,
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
    peek_viewer: preview::Viewer,

    lookup: Entity<lookup::JobLookup>,
    worker: Entity<jobs::Worker>,
    selected_tube: Option<String>,
    pause_seconds: Entity<InputState>,
    tube_pause_task: Option<Task<()>>,
    kick_task: Option<Task<()>>,
    pause_observations: HashMap<String, (Instant, u32)>,
    pause_clock: Option<Task<()>>,
    tube_pause_status: Option<(String, String)>,
    active: bool,
    reservation_opener: Option<String>,
    peek: PeekState,
    peek_stats: Option<Result<Option<mamenoki::JobStatistics>, String>>,
    peek_details_open: bool,
    peek_task: Option<Task<()>>,
    _search_subscription: Subscription,
    _sort_subscription: Subscription,
    _jobs_subscriptions: [Subscription; 7],
}

impl Dashboard {
    fn new(
        address: String,
        refresh_seconds: u32,
        activity_timezone: profiles::ActivityTimezone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by name"));
        let subscription = cx.subscribe(&search, |dashboard, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                dashboard.reorder(false, cx);
                cx.notify();
            }
        });
        let tube_sort = cx.new(|cx| {
            SelectState::new(
                vec![
                    TubeSort::Name,
                    TubeSort::Ready(true),
                    TubeSort::Ready(false),
                    TubeSort::Buried(true),
                    TubeSort::Buried(false),
                ],
                Some(IndexPath::default()),
                window,
                cx,
            )
        });
        let sort_subscription = cx.subscribe(
            &tube_sort,
            |dashboard, _, _: &SelectEvent<Vec<TubeSort>>, cx| {
                dashboard.reorder(false, cx);
                cx.notify();
            },
        );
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
            cx.observe(&worker, |_, _, cx| cx.notify()),
            cx.subscribe(&worker, |dashboard, _, result: &ActivityResult, cx| {
                dashboard.record_activity(result.0.clone(), cx);
            }),
            cx.subscribe(&lookup, |dashboard, _, result: &ActivityResult, cx| {
                dashboard.record_activity(result.0.clone(), cx);
            }),
            cx.subscribe(&lookup, |dashboard, _, _: &jobs::JobsChanged, cx| {
                dashboard.request_refresh(cx)
            }),
        ];
        let mut dashboard = Self {
            address,
            snapshot: None,
            refresh_error: None,
            error_details_open: false,
            last_update: None,
            activity: VecDeque::new(),
            activity_timezone,
            activity_open: false,
            activity_scroll: ScrollHandle::new(),
            activity_focus: cx.focus_handle(),
            activity_button_focus: cx.focus_handle(),
            refreshing: false,
            refresh_pending: false,
            poll_task: None,
            refresh_seconds,
            refresh_task: None,
            search,
            matching: Vec::new(),
            tube_sort,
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
            peek_viewer: preview::Viewer::default(),
            lookup,
            worker,
            selected_tube: None,
            pause_seconds,
            tube_pause_task: None,
            kick_task: None,
            pause_observations: HashMap::new(),
            pause_clock: None,
            tube_pause_status: None,
            active: true,
            reservation_opener: None,
            peek: PeekState::Idle,
            peek_stats: None,
            peek_details_open: false,
            peek_task: None,
            _search_subscription: subscription,
            _sort_subscription: sort_subscription,
            _jobs_subscriptions: jobs_subscriptions,
        };
        dashboard.refresh(false, cx);
        dashboard
    }

    fn connection_status(&self) -> ConnectionStatus {
        if self.refresh_error.is_some() {
            ConnectionStatus::Offline
        } else if self.snapshot.is_some() {
            ConnectionStatus::Connected
        } else {
            ConnectionStatus::Connecting
        }
    }

    fn close_warning(&self, cx: &App) -> Option<&'static str> {
        self.worker
            .read(cx)
            .close_warning()
            .or_else(|| self.lookup.read(cx).close_warning())
            .or_else(|| {
                self.kick_task
                    .as_ref()
                    .map(|_| "Making jobs ready is still in progress.")
            })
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
                        .update(cx, |dashboard, cx| dashboard.refresh(false, cx))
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
            self.refresh(false, cx);
        }
    }

    fn refresh(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        cx.notify();

        let address = self.address.clone();
        let started = Instant::now();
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
                        let observed = Instant::now();
                        let mut previous = std::mem::take(&mut dashboard.pause_observations);
                        for tube in &snapshot.tubes {
                            let last = previous.remove(&tube.name);
                            // A refresh started before a pause acknowledgement may contain older stats.
                            let state = match (&tube.stats, last) {
                                (Ok(stats), last)
                                    if last.is_none_or(|(time, _)| time < started) =>
                                {
                                    Some((observed, stats.pause_time_left))
                                }
                                (_, last) => last,
                            };
                            if let Some(state) = state {
                                dashboard
                                    .pause_observations
                                    .insert(tube.name.clone(), state);
                            }
                        }
                        dashboard.update_pause_clock(cx);
                        dashboard.snapshot = Some(snapshot);
                        dashboard.reorder(true, cx);
                        dashboard.refresh_error = None;
                        dashboard.error_details_open = false;
                        dashboard.last_update = Some(SystemTime::now());
                        if manual {
                            dashboard.record_activity("Refreshed server stats.".into(), cx);
                        }
                    }
                    Err(error) => {
                        if manual || dashboard.refresh_error.is_none() {
                            dashboard.record_activity(
                                format!("Couldn’t refresh server stats. {}", error.summary()),
                                cx,
                            );
                        }
                        dashboard.refresh_error = Some(error);
                        dashboard.reservation_opener = None;
                        dashboard
                            .lookup
                            .update(cx, |lookup, _| lookup.set_results_visible(false));
                    }
                }
                if std::mem::take(&mut dashboard.refresh_pending) {
                    dashboard.refresh(false, cx);
                }
                cx.notify();
            });
        }));
    }

    fn current_tube_sort(&self, cx: &App) -> TubeSort {
        self.tube_sort
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or_default()
    }

    fn reorder(&mut self, preserve_anchor: bool, cx: &App) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let next = matching_tubes(
            &snapshot.tubes,
            &self.search.read(cx).value(),
            self.current_tube_sort(cx),
        );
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
        self.peek_stats = None;
        self.peek_details_open = false;
        self.peek_viewer = preview::Viewer::default();
    }

    fn pause_remaining(&self, tube: &str) -> Duration {
        self.pause_observations
            .get(tube)
            .map_or(Duration::ZERO, |(observed, seconds)| {
                Duration::from_secs((*seconds).into()).saturating_sub(observed.elapsed())
            })
    }

    fn can_reserve(&self, tube: &str, cx: &App) -> bool {
        self.tube_pause_task.is_none()
            && self.pause_remaining(tube).is_zero()
            && self.worker.read(cx).can_consume()
    }

    fn update_pause_clock(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut deadlines: Vec<_> = self
            .pause_observations
            .values()
            .map(|(observed, seconds)| *observed + Duration::from_secs((*seconds).into()))
            .filter(|deadline| *deadline > now)
            .collect();
        deadlines.sort_unstable();
        deadlines.dedup();
        self.pause_clock = (!deadlines.is_empty()).then(|| {
            cx.spawn(async move |dashboard, cx| {
                for deadline in deadlines {
                    loop {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        cx.background_executor()
                            .timer(remaining.min(Duration::from_secs(1)))
                            .await;
                        if dashboard.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                    if dashboard
                        .update(cx, |dashboard, cx| dashboard.request_refresh(cx))
                        .is_err()
                    {
                        return;
                    }
                }
            })
        });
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
                if result.is_ok() {
                    dashboard
                        .pause_observations
                        .insert(tube.clone(), (Instant::now(), seconds));
                    dashboard.update_pause_clock(cx);
                }
                let message = match &result {
                    Ok(()) if resume => format!("Resumed tube “{tube}”."),
                    Ok(()) => format!("Paused tube “{tube}” for {seconds} seconds."),
                    Err(error) => {
                        format!("{error} Target: tube “{tube}” on {}.", dashboard.address)
                    }
                };
                dashboard.tube_pause_status =
                    (resume || result.is_err()).then(|| (tube, message.clone()));
                dashboard.record_activity(message, cx);
                dashboard.request_refresh(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn make_jobs_ready(&mut self, tube: String, limit: u32, cx: &mut Context<Self>) {
        if self.kick_task.is_some() {
            return;
        }

        let address = self.address.clone();
        let work = cx.background_spawn(async move {
            let result = server::make_jobs_ready(&address, &tube, limit);
            (tube, result)
        });
        self.kick_task = Some(cx.spawn(async move |dashboard, cx| {
            let (tube, result) = work.await;
            let _ = dashboard.update(cx, |dashboard, cx| {
                dashboard.kick_task = None;
                let message = match result {
                    Ok(1) => format!("Made 1 job ready in “{tube}”."),
                    Ok(count) => format!("Made {count} jobs ready in “{tube}”."),
                    Err(error) => {
                        format!("{error} Target: tube “{tube}” on {}.", dashboard.address)
                    }
                };
                dashboard.record_activity(message, cx);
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
        self.reset_peek();
        self.peek = PeekState::Loading(queue);
        cx.notify();

        let address = self.address.clone();
        let peek_address = address.clone();
        let peek_tube = tube.clone();
        let fetch =
            cx.background_spawn(async move { server::peek(&peek_address, &peek_tube, queue) });
        self.peek_task = Some(cx.spawn(async move |dashboard, cx| {
            let result = fetch.await;
            let id = result
                .as_ref()
                .ok()
                .and_then(|job| job.as_ref())
                .map(|job| job.id);
            if dashboard
                .update(cx, |dashboard, cx| {
                    let message = match &result {
                        Ok(Some(job)) => format!("Peeked at job #{} in tube “{tube}”.", job.id),
                        Ok(None) => {
                            format!("No {} job to peek at in tube “{tube}”.", queue.name())
                        }
                        Err(error) => format!("Couldn’t peek at tube “{tube}”. {error}"),
                    };
                    dashboard.peek = PeekState::Finished(queue, result, SystemTime::now());
                    dashboard.record_activity(message, cx);
                })
                .is_err()
            {
                return;
            }
            if let Some(id) = id {
                let stats = cx
                    .background_spawn(async move {
                        server::job_stats(&address, id)
                            .map(|stats| stats.filter(|stats| stats.tube == tube))
                    })
                    .await;
                let _ = dashboard.update(cx, |dashboard, cx| {
                    dashboard.peek_stats = Some(stats);
                    cx.notify();
                });
            }
        }));
    }
}

impl Dashboard {
    fn tube_toolbar(
        &self,
        columns: bool,
        stack_controls: bool,
        jobs_shortcut: Option<Button>,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let tube_count = self.snapshot.as_ref().map(|snapshot| {
            let total = snapshot.tubes.len();
            if self.search.read(cx).value().trim().is_empty() {
                match total {
                    1 => "1 tube".to_owned(),
                    _ => format!("{total} tubes"),
                }
            } else {
                format!("{} of {total} tubes", self.matching.len())
            }
        });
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
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_sm()
                            .font_semibold()
                            .child("Tubes"),
                    )
                    .children(
                        tube_count.map(|count| div().text_sm().text_color(muted).child(count)),
                    )
                    .children(jobs_shortcut.map(|button| div().ml_auto().child(button))),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .when(stack_controls, |row| row.flex_col().items_stretch())
                    .when(!stack_controls, |row| row.items_center())
                    .child(
                        div()
                            .min_w_0()
                            .when(!stack_controls, |filter| filter.flex_1())
                            .child(Input::new(&self.search).small().cleanable(true)),
                    )
                    .child(
                        div().w(rems(10.)).max_w_full().flex_shrink_0().child(
                            Select::new(&self.tube_sort)
                                .small()
                                .accessibility_label("Sort tubes by"),
                        ),
                    ),
            )
            .when(columns, |toolbar| {
                toolbar.child(
                    div()
                        .flex()
                        .items_center()
                        .pl(px(5.))
                        .pr(px(13.))
                        .gap_2()
                        .text_xs()
                        .text_color(muted)
                        .child(div().flex_1().min_w_0().child("Tube"))
                        .children(
                            ["Ready", "Reserved", "Delayed", "Buried"]
                                .map(|label| div().flex_1().min_w_0().text_right().child(label)),
                        ),
                )
            })
    }

    fn tube_rows(
        &self,
        columns: bool,
        panel_width: Pixels,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sort = self.current_tube_sort(cx);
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
                .child(match &self.snapshot {
                    None => "Loading server stats and tubes…",
                    Some(snapshot) if snapshot.tubes.is_empty() => "No tubes",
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
                                    cx.listener(|dashboard, _, _, cx| dashboard.refresh(true, cx)),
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
                                    (index, sort),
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
                                            .when(value.is_none() && !active, |value| {
                                                value.text_color(muted)
                                            })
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
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .min_w_0()
                                    .line_height(px(18.))
                                    .when(selected, |name| name.font_semibold())
                                    .when(columns, |name| name.flex_1())
                                    .child(tube_icon(cx))
                                    .child(div().min_w_0().truncate().child(name.clone())),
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

    fn tube_header(&self, tube: &TubeSnapshot, short: bool, cx: &mut Context<Self>) -> Div {
        let remaining = self.pause_remaining(&tube.name);
        let pause_left = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
        let paused = pause_left > 0;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = theme.border;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .when(!short, |section| section.pb_1())
            .border_b_1()
            .border_color(border)
            .flex_shrink_0()
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_2()
                    .child(
                        div()
                            .min_w_0()
                            .max_w_full()
                            .font_semibold()
                            .child(tube.name.clone()),
                    )
                    .when(paused, |title| {
                        title.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("Paused · resumes in {pause_left} s")),
                        )
                    }),
            )
    }

    fn tube_actions(&self, tube: &TubeSnapshot, short: bool, cx: &mut Context<Self>) -> Div {
        let paused = !self.pause_remaining(&tube.name).is_zero();
        let busy = self.tube_pause_task.is_some();
        let manages_reservation = self
            .worker
            .read(cx)
            .summary()
            .is_some_and(|summary| summary.tube == tube.name);
        let can_reserve = self.can_reserve(&tube.name, cx);
        let name = tube.name.clone();
        let muted = cx.theme().muted_foreground;
        tube_section("Actions", short)
            .px_3()
            .py_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        button("reserve-ready-job")
                            .when(short, |button| button.small())
                            .label(if manages_reservation {
                                "Manage reserved job"
                            } else {
                                "Reserve next"
                            })
                            .disabled(!manages_reservation && !can_reserve)
                            .on_click(cx.listener(move |dashboard, _, window, cx| {
                                if dashboard
                                    .worker
                                    .read(cx)
                                    .summary()
                                    .is_some_and(|summary| summary.tube == name)
                                {
                                    jobs::manage_reservation(&dashboard.worker, window, cx);
                                } else {
                                    dashboard.reserve_next(name.clone(), cx);
                                }
                            })),
                    )
                    .child(
                        button("tube-pause")
                            .when(short, |button| button.small())
                            .label(if paused { "Resume tube" } else { "Pause" })
                            .disabled(busy)
                            .on_click(cx.listener({
                                let name = tube.name.clone();
                                move |dashboard, _, window, cx| {
                                    if paused {
                                        dashboard.apply_pause(name.clone(), 0, cx);
                                    } else {
                                        dashboard.open_tube_action(
                                            TubeAction::Pause,
                                            name.clone(),
                                            window,
                                            cx,
                                        );
                                    }
                                }
                            })),
                    )
                    .child(
                        button("make-jobs-ready")
                            .when(short, |button| button.small())
                            .label(if self.kick_task.is_some() {
                                "Making jobs ready…"
                            } else {
                                "Make jobs ready"
                            })
                            .disabled(self.kick_task.is_some())
                            .on_click(cx.listener({
                                let name = tube.name.clone();
                                move |dashboard, _, window, cx| {
                                    dashboard.open_tube_action(
                                        TubeAction::MakeJobsReady,
                                        name.clone(),
                                        window,
                                        cx,
                                    );
                                }
                            })),
                    ),
            )
            .children(
                self.tube_pause_status
                    .as_ref()
                    .filter(|(name, _)| name == &tube.name)
                    .map(|(_, message)| div().text_sm().text_color(muted).child(message.clone())),
            )
    }

    fn tube_stats(&self, tube: &TubeSnapshot, short: bool, cx: &mut Context<Self>) -> Div {
        let section = tube_section("Stats", short)
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border);
        let stats = match &tube.stats {
            Ok(stats) => stats,
            Err(error) => {
                return section.child(
                    div()
                        .min_w_0()
                        .text_sm()
                        .child(format!("Stats unavailable. {error}")),
                );
            }
        };
        let group = |title, width, tile_width, metrics: &[(&'static str, String)]| {
            div()
                .flex()
                .flex_col()
                .flex_basis(width)
                .flex_grow_1()
                .min_w_0()
                .gap_1()
                .child(div().font_medium().child(title))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(metrics.iter().map(|(label, count)| {
                            stat_tile(label, count.clone(), short, cx)
                                .flex_basis(tile_width)
                                .flex_grow_1()
                        })),
                )
        };
        section.child(
            div()
                .flex()
                .flex_wrap()
                .gap_x_4()
                .gap_y_2()
                .text_sm()
                .child(group(
                    "Workers",
                    rems(13.),
                    rems(4.125),
                    &[
                        ("Watching", stats.watching.to_string()),
                        ("Waiting", stats.waiting.to_string()),
                        ("Using", stats.using.to_string()),
                    ],
                ))
                .child(group(
                    "Jobs",
                    rems(23.),
                    rems(11.25),
                    &[
                        ("Urgent among ready", stats.jobs_urgent.to_string()),
                        ("Created since startup", stats.total_jobs.to_string()),
                    ],
                )),
        )
    }

    fn reserve_next(&mut self, tube: String, cx: &mut Context<Self>) {
        if self.selected_tube.as_deref() != Some(&tube) || !self.can_reserve(&tube, cx) {
            return;
        }
        self.reservation_opener = Some(tube.clone());
        self.worker
            .update(cx, |worker, cx| worker.consume(tube, cx));
        cx.notify();
    }

    fn open_tube_action(
        &self,
        action: TubeAction,
        tube: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.weak_entity();
        let (field, title, action_label, description, label, invalid_message) = match action {
            TubeAction::Pause => (
                self.pause_seconds.clone(),
                "Pause tube",
                "Pause",
                "Blocks new reservations.",
                "Duration (seconds)",
                "Enter at least 1 second as a whole number.",
            ),
            TubeAction::MakeJobsReady => (
                cx.new(|cx| {
                    let mut input = InputState::new(window, cx);
                    input.set_value("1", window, cx);
                    input
                }),
                "Make jobs ready",
                "Make jobs ready",
                "Moves buried jobs to Ready. If none are buried, moves delayed jobs early.",
                "Job limit",
                "Enter a whole number from 1 to 4,294,967,295.",
            ),
        };
        let scope = format!("Tube: {tube}");
        let validation = cx.new(|_| false);
        window.open_dialog(cx, move |dialog, _, cx| {
            let input = field.clone();
            let error = validation.clone();
            let owner = owner.clone();
            let tube = tube.clone();
            let invalid = *validation.read(cx);
            dialog
                .title(title)
                .centered()
                .width(px(440.))
                .close_button(false)
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_sm().child(scope.clone()))
                        .child(div().text_sm().child(description))
                        .child(div().w(px(180.)).child(label).child(Input::new(&field)))
                        .when(invalid, |form| {
                            form.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().danger)
                                    .child(invalid_message),
                            )
                        }),
                )
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button("cancel-tube-action")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            button("apply-tube-action")
                                .primary()
                                .label(action_label)
                                .on_click(move |_, window, cx| {
                                    let Ok(value @ 1..) =
                                        input.read(cx).value().trim().parse::<u32>()
                                    else {
                                        error.update(cx, |invalid, cx| {
                                            *invalid = true;
                                            cx.notify();
                                        });
                                        input.update(cx, |input, cx| input.focus(window, cx));
                                        window.refresh();
                                        return;
                                    };
                                    window.close_dialog(cx);
                                    let _ = owner.update(cx, |dashboard, cx| match action {
                                        TubeAction::Pause => {
                                            dashboard.apply_pause(tube.clone(), value, cx)
                                        }
                                        TubeAction::MakeJobsReady => {
                                            dashboard.make_jobs_ready(tube.clone(), value, cx)
                                        }
                                    });
                                }),
                        ),
                )
        });
    }

    fn job_inspector(&self, preview_height: Pixels, short: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let border = theme.border;
        let controls = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(
                [
                    (JobQueue::Ready, "Peek Ready"),
                    (JobQueue::Delayed, "Peek Delayed"),
                    (JobQueue::Buried, "Peek Buried"),
                ]
                .map(|(queue, label)| {
                    button(label)
                        .when(short, |button| button.small())
                        .when(matches!(queue, JobQueue::Ready), |button| button.primary())
                        .label(label)
                        .disabled(matches!(self.peek, PeekState::Loading(_)))
                        .on_click(cx.listener(move |dashboard, _, _, cx| {
                            dashboard.peek(queue, cx);
                        }))
                }),
            );
        let panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pb_2()
            .when(!short, |panel| panel.pt_2())
            .border_b_1()
            .border_color(border)
            .child(tube_section("Inspections", short).child(controls));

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
            PeekState::Finished(queue, Ok(Some(job)), time) => {
                let id = job.id;
                let tube = self.selected_tube.as_deref().unwrap_or_default();
                let stats = self
                    .peek_stats
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .and_then(Option::as_ref);
                let state = stats.map_or(queue.name(), |stats| stats.state.as_str());
                let open_job = div().flex().child(
                    button("open-peeked-job")
                        .label("Open in Jobs")
                        .when(short, |button| button.small())
                        .disabled(self.lookup.read(cx).is_busy())
                        .on_click(cx.listener(move |dashboard, _, window, cx| {
                            dashboard.lookup.update(cx, |lookup, cx| {
                                lookup.open_peeked_job(id, window, cx);
                            });
                        })),
                );
                let card = lookup::job_card(cx)
                    .id(("peek-card", id))
                    .child(lookup::job_header(
                        id,
                        state,
                        open_job,
                        lookup::job_metadata(tube, *time, "Peeked", cx),
                    ))
                    .child(self.peek_viewer.render(
                        ("peek-payload", id),
                        &job.payload,
                        preview_height,
                        cx,
                    ))
                    .children(match &self.peek_stats {
                        None => Some("Loading job stats…".to_owned()),
                        Some(Ok(None)) => Some("Job is no longer available.".to_owned()),
                        Some(Err(error)) => Some(format!("Stats unavailable. {error}")),
                        Some(Ok(Some(_))) if state != queue.name() => {
                            Some(format!("Peeked while {queue_state}. State changed before stats were loaded.", queue_state = queue.name()))
                        }
                        Some(Ok(Some(_))) => None,
                    }.map(|message| div().text_sm().child(message)))
                    .when_some(stats, |panel, stats| {
                        panel
                            .child(lookup::job_metrics(stats, short, cx))
                            .child(lookup::job_details(
                                stats,
                                self.peek_details_open,
                                short,
                                button("peek-details").on_click(cx.listener(|dashboard, _, _, cx| {
                                    dashboard.peek_details_open = !dashboard.peek_details_open;
                                    cx.notify();
                                })),
                                cx,
                            ))
                    });
                panel.child(card)
            }
        }
    }
}

fn utc_clock(time: SystemTime) -> (u64, u64, u64) {
    let since_epoch = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let clock = since_epoch % 86_400;
    (clock / 3600, clock / 60 % 60, clock % 60)
}

fn activity_timestamp(time: SystemTime, local_zone: Option<&jiff::tz::TimeZone>) -> String {
    if let Some(zone) = local_zone
        && let Ok(timestamp) = jiff::Timestamp::try_from(time)
    {
        return timestamp
            .to_zoned(zone.clone())
            .strftime("%H:%M:%S %:z")
            .to_string();
    }
    let (hour, minute, second) = utc_clock(time);
    format!("{hour:02}:{minute:02}:{second:02} UTC")
}

fn observation_age(time: SystemTime, label: &str) -> String {
    let (hour, minute, second) = utc_clock(time);
    format!("{label} {hour:02}:{minute:02}:{second:02} UTC")
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let layout = panel_layout(viewport.width);
        let compact = layout == PanelLayout::Compact;
        let short = viewport.height < px(470.);
        let dashboard = div()
            .id(("dashboard", cx.entity_id()))
            .track_focus(&self.dashboard_focus)
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .on_key_down(
                cx.listener(move |dashboard, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key != "escape" {
                        return;
                    }
                    if dashboard.activity_open {
                        dashboard.activity_open = false;
                        dashboard.activity_button_focus.focus(window, cx);
                        cx.notify();
                        cx.stop_propagation();
                    } else if compact
                        && dashboard.refresh_error.is_none()
                        && dashboard.compact_inspector
                    {
                        dashboard.back_to_tubes(window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(self.server_header(short, viewport.width < px(640.), cx));
        if let Some(error) = &self.refresh_error {
            return dashboard
                .child(self.connection_error(error, cx).flex_1())
                .child(self.activity_footer(viewport.height, true, cx));
        }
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
        let lookup_form = self.lookup.clone();
        let jobs_count = lookup_form.read(cx).count();
        let show_tube_list = !compact || !self.compact_inspector;
        let jobs_tab = || {
            button("lookup-inspector")
                .label(format!("Jobs ({jobs_count})"))
                .on_click(cx.listener(|dashboard, _, window, cx| {
                    dashboard.show_inspector(Inspector::Jobs, cx);
                    dashboard
                        .lookup
                        .update(cx, |lookup, cx| lookup.focus_results(window, cx));
                }))
        };

        let tabs = TabBar::new(("inspector-tabs", cx.entity_id()))
            .mx_2()
            .underline()
            .flex_shrink_0()
            .selected_index(usize::from(self.inspector == Inspector::Jobs))
            .child(Tab::new().label("Tube"))
            .child(Tab::new().label(format!("Jobs ({jobs_count})")))
            .when(compact, |tabs| {
                tabs.prefix(button("back-to-tubes").label("Back to tubes").on_click(
                    cx.listener(|dashboard, _, window, cx| dashboard.back_to_tubes(window, cx)),
                ))
            })
            .on_click(cx.listener(|dashboard, index, _, cx| {
                dashboard.show_inspector([Inspector::Tube, Inspector::Jobs][*index], cx);
            }));
        let filter = self.tube_toolbar(
            columns,
            tube_width < window.rem_size() * 24.,
            (compact && show_tube_list).then(jobs_tab),
            cx,
        );
        let selected = self.snapshot.as_ref().and_then(|snapshot| {
            snapshot
                .tubes
                .iter()
                .find(|tube| self.selected_tube.as_deref() == Some(&tube.name))
        });
        let inspector_body = (!compact || !show_tube_list).then(|| match self.inspector {
            Inspector::Tube => {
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
                        body.child(self.tube_stats(tube, short, cx))
                            .child(self.job_inspector(
                                self.tube_body_height.preview_cap(preview_height),
                                short,
                                cx,
                            ))
                            .child(self.tube_actions(tube, short, cx))
                    })
                    .when(selected.is_none(), |body| {
                        body.child(div().p_2().child("Select a tube to inspect its next job."))
                    }),
                )
            }
            Inspector::Jobs => {
                let reservation = self
                    .worker
                    .read(cx)
                    .summary()
                    .map(|summary| (summary.id, summary.seconds));
                self.lookup.update(cx, |lookup, cx| {
                    lookup.results(preview_height, reservation, cx)
                })
            }
        });
        let tube_header = (self.inspector == Inspector::Tube && (!compact || !show_tube_list))
            .then(|| selected.map(|tube| self.tube_header(tube, short, cx)))
            .flatten();
        let manages_reservation_in_tube = tube_header.is_some()
            && self
                .worker
                .read(cx)
                .summary()
                .is_some_and(|summary| selected.is_some_and(|tube| tube.name == summary.tube));
        let inspector = || {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .when(!short || self.inspector == Inspector::Jobs, |panel| {
                    panel.gap_1()
                })
                .child(tabs)
                .when(self.inspector == Inspector::Jobs, |panel| {
                    panel.child(lookup_form)
                })
                .children(tube_header)
                .children(inspector_body)
        };
        let workspace = div().flex_1().min_h_0().min_w_0().overflow_hidden().flex();
        let workspace = if compact {
            workspace
                .flex_col()
                .gap_1()
                .when(show_tube_list, |workspace| {
                    workspace
                        .child(filter)
                        .child(self.tube_rows(false, tube_width, cx))
                })
                .when(!show_tube_list, |workspace| workspace.child(inspector()))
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
                .child(inspector())
        };

        dashboard.child(workspace).child(self.activity_footer(
            viewport.height,
            !manages_reservation_in_tube,
            cx,
        ))
    }
}

impl Dashboard {
    fn send_button(&self, cx: &mut Context<Self>) -> Button {
        button("open-composer")
            .label("Send job")
            .track_focus(&self.send_focus)
            .disabled(self.refresh_error.is_some())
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
                            dashboard.record_activity(status, cx);
                            if success {
                                dashboard.request_refresh(cx);
                            }
                        });
                    },
                );
            }))
    }

    fn connection_error(&self, error: &SnapshotError, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("connection-error")
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .py_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_x_2()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(format!("Can’t connect to beanstalkd · {}", error.summary())),
                    )
                    .child(
                        button("toggle-connection-details")
                            .ghost()
                            .small()
                            .label(if self.error_details_open {
                                "Hide error details"
                            } else {
                                "Show error details"
                            })
                            .on_click(cx.listener(|dashboard, _, _, cx| {
                                dashboard.error_details_open = !dashboard.error_details_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.error_details_open, |panel| {
                let details = error.details();
                panel.child(
                    div()
                        .mt_1()
                        .flex()
                        .items_start()
                        .gap_2()
                        .rounded_md()
                        .bg(cx.theme().muted)
                        .p_2()
                        .child(div().min_w_0().flex_1().text_sm().child(details.to_owned()))
                        .child(
                            Clipboard::new("copy-connection-error")
                                .small()
                                .tooltip("Copy error details")
                                .accessibility_label("Copy error details")
                                .value(format!("{}\n{details}", self.address)),
                        ),
                )
            })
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
        let offline = self.refresh_error.is_some();
        let updated = self.last_update.map(|time| {
            observation_age(
                time,
                if offline {
                    "Stale · Updated"
                } else {
                    "Updated"
                },
            )
        });
        let actions = self
            .send_button(cx)
            .flex_shrink_0()
            .when(narrow, |button| button.small());
        let (top_actions, lower_actions) = if narrow {
            (None, Some(actions.ml_auto()))
        } else {
            (Some(actions), None)
        };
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
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_sm()
                            .truncate()
                            .child(self.address.clone()),
                    )
                    .child(self.refresh_switch(cx))
                    .child(
                        button("refresh")
                            .flex_shrink_0()
                            .w(px(84.))
                            .disabled(self.refreshing)
                            .label(match (offline, self.refreshing) {
                                (true, true) => "Retrying…",
                                (true, false) => "Retry",
                                (false, true) => "Refreshing…",
                                (false, false) => "Refresh",
                            })
                            .on_click(cx.listener(|dashboard, _, _, cx| {
                                dashboard.refresh(true, cx);
                            })),
                    )
                    .children(top_actions),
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
                    .children(lower_actions),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .children(COUNT_LABELS.into_iter().enumerate().map(|(index, label)| {
                        stat_tile(
                            label,
                            totals.map_or_else(|| "—".into(), |counts| counts[index].to_string()),
                            short,
                            cx,
                        )
                        .flex_1()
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

    fn record_activity(&mut self, message: String, cx: &mut Context<Self>) {
        self.activity.push_front((SystemTime::now(), message));
        self.activity.truncate(100);
        cx.notify();
    }

    fn activity_footer(
        &self,
        height: Pixels,
        show_reservation_shortcut: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = theme.border;
        let mono_font = theme.mono_font_family.clone();
        let history_height = (height / 3.)
            .min((height - px(260.)).max(px(48.)))
            .min(px(200.));
        let status = if self.activity_open {
            Some(match self.activity.len() {
                1 => "1 activity".to_owned(),
                count => format!("{count} activities"),
            })
        } else {
            self.worker
                .read(cx)
                .pending_status()
                .or_else(|| self.lookup.read(cx).pending_status())
                .or_else(|| self.activity.front().map(|(_, message)| message.clone()))
        };
        let show_reservation_shortcut =
            show_reservation_shortcut && self.worker.read(cx).summary().is_some();

        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .border_t_1()
            .border_color(border)
            .when(self.activity_open, |footer| {
                let local_zone = (self.activity_timezone == profiles::ActivityTimezone::Local)
                    .then(jiff::tz::TimeZone::system);
                footer.child(
                    div().h(history_height).flex().flex_col().child(
                        scroll_frame(("activity-frame", cx.entity_id()), &self.activity_scroll)
                            .child(
                                scroll_body(
                                    ("activity-history", cx.entity_id()),
                                    &self.activity_scroll,
                                    &self.activity_focus,
                                    cx,
                                )
                                .px_2()
                                .pr_4()
                                .py_1()
                                .text_sm()
                                .line_height(rems(1.25))
                                .children(
                                    self.activity.iter().map(|(time, message)| {
                                        let timestamp =
                                            activity_timestamp(*time, local_zone.as_ref());
                                        div()
                                            .flex()
                                            .gap_2()
                                            .py_0p5()
                                            .child(
                                                div()
                                                    .w(rems(if local_zone.is_some() {
                                                        9.
                                                    } else {
                                                        7.
                                                    }))
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .font_family(mono_font.clone())
                                                    .text_color(muted)
                                                    .child(timestamp),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .whitespace_normal()
                                                    .child(message.clone()),
                                            )
                                    }),
                                ),
                            ),
                    ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .when(self.activity_open, |status| status.text_color(muted))
                            .children(status),
                    )
                    .when(show_reservation_shortcut, |row| {
                        row.child(
                            button("manage-reservation")
                                .small()
                                .label("Manage reservation")
                                .track_focus(&self.manage_focus)
                                .flex_shrink_0()
                                .on_click(cx.listener(|dashboard, _, window, cx| {
                                    if dashboard.worker.read(cx).summary().is_some() {
                                        dashboard.manage_focus.focus(window, cx);
                                        jobs::manage_reservation(&dashboard.worker, window, cx);
                                    }
                                })),
                        )
                    })
                    .child(
                        button("server-activity")
                            .ghost()
                            .small()
                            .flex_shrink_0()
                            .label("Activity")
                            .icon(if self.activity_open {
                                assets::IconName::ChevronDown
                            } else {
                                assets::IconName::ChevronUp
                            })
                            .accessibility_label(if self.activity_open {
                                "Hide activity"
                            } else {
                                "Show activity"
                            })
                            .track_focus(&self.activity_button_focus)
                            .tab_stop(true)
                            .on_click(cx.listener(|dashboard, _, window, cx| {
                                dashboard.activity_open = !dashboard.activity_open;
                                if dashboard.activity_open {
                                    dashboard.activity_scroll.set_offset(point(px(0.), px(0.)));
                                    dashboard.activity_focus.focus(window, cx);
                                } else {
                                    dashboard.activity_button_focus.focus(window, cx);
                                }
                                cx.notify();
                            })),
                    ),
            )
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
                size(px(900.), px(700.)),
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
    fn activity_timestamp_formats_utc_and_local_offsets() {
        let time = std::time::SystemTime::UNIX_EPOCH;
        let local_zone =
            jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_seconds(-18_000).unwrap());
        assert_eq!(super::activity_timestamp(time, None), "00:00:00 UTC");
        assert_eq!(
            super::activity_timestamp(time, Some(&local_zone)),
            "19:00:00 -05:00"
        );
    }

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
