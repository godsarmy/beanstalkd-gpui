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
    base::{Disableable, StyledExt},
    component::{
        ActiveTheme, Icon, IndexPath, Root, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        clipboard::Clipboard,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement,
        select::{Select, SelectEvent, SelectItem, SelectState},
        switch::Switch,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use server::{JobQueue, ServerSnapshot, SnapshotError, TubeSnapshot};

const APP_ICON: &str = "app-icon.svg";

fn button(id: impl Into<ElementId>) -> Button {
    Button::new(id).active(|style| style.opacity(0.60))
}

fn details_toggle(toggle: Button, expanded: bool) -> Button {
    let size = gpui_kit::component::Size::Medium;
    toggle
        .ghost()
        .with_size(size)
        .label(if expanded {
            "Hide details"
        } else {
            "Show details"
        })
        .aria_expanded(expanded)
        .child(
            Icon::from(if expanded {
                assets::IconName::ChevronUp
            } else {
                assets::IconName::ChevronDown
            })
            .with_size(size),
        )
}

fn pane_heading(title: &'static str, count: Option<String>, cx: &App) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .text_sm()
        .child(div().flex_shrink_0().font_semibold().child(title))
        .children(count.map(|count| div().text_color(cx.theme().muted_foreground).child(count)))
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

assets::icon_assets!(ExtraIcons, [Clock, Layers]);

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == APP_ICON {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../assets/app-icon.svg"
            ))));
        }
        match ExtraIcons.load(path)? {
            Some(asset) => Ok(Some(asset)),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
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

fn tube_metric_width(
    panel_width: Pixels,
    rem_size: Pixels,
    widest_count: Pixels,
) -> Option<Pixels> {
    let max_width = (panel_width - px(66.)) / 5.;
    (widest_count <= max_width).then(|| (rem_size * 4.25).max(widest_count).min(max_width))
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

const PANE_INSET: Rems = rems(0.5);
const DIALOG_SCROLLBAR_GUTTER: Rems = rems(0.75);
const SCROLLBAR_GUTTER: Rems = rems(0.5);
const TUBE_ROW_INSET: Rems = rems(0.25);
const SCROLL_FOCUS_BORDER: Pixels = px(1.);
const SERVER_SUMMARY_ACTION_GAP: Rems = rems(0.375);

fn scroll_content_insets<E: Styled>(element: E, rem: Pixels) -> E {
    let inset = PANE_INSET.to_pixels(rem) - SCROLL_FOCUS_BORDER;
    element
        .pl(inset)
        .pr(inset + SCROLLBAR_GUTTER.to_pixels(rem))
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

enum ConnectionStatus {
    Connected,
    Connecting,
    Offline,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RefreshKind {
    Background,
    Manual,
}

struct ActivityResult(String);

#[derive(Clone, Copy)]
enum TubeAction {
    Pause,
    MakeJobsReady,
}

struct Dashboard {
    address: String,
    connections: WeakEntity<Connections>,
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
    refresh_in_progress: Option<RefreshKind>,
    refresh_pending: bool,
    poll_task: Option<Task<()>>,
    refresh_seconds: u32,
    refresh_task: Option<Task<()>>,
    search: Entity<InputState>,
    matching: Vec<String>,
    tube_sort: Entity<SelectState<Vec<TubeSort>>>,
    row_scroll: ScrollHandle,
    columns: bool,
    row_focus: FocusHandle,
    dashboard_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    send_focus: FocusHandle,
    rename_server_focus: FocusHandle,
    server_details_open: bool,
    server_details_focus: FocusHandle,
    server_summary_scroll: ScrollHandle,
    server_summary_focus: FocusHandle,
    focused_tube: Option<String>,
    tube_expanded: bool,
    compact_inspector: bool,
    tube_notice: Option<String>,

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
    _search_subscription: Subscription,
    _sort_subscription: Subscription,
    _jobs_subscriptions: [Subscription; 9],
}

impl Dashboard {
    fn new(
        address: String,
        connections: WeakEntity<Connections>,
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
        let worker = cx.new(|cx| jobs::Worker::new(address.clone(), window, cx));
        let lookup =
            cx.new(|cx| lookup::JobLookup::new(address.clone(), worker.clone(), window, cx));
        let pause_seconds = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("Seconds");
            input.set_value("60", window, cx);
            input
        });
        let jobs_subscriptions = [
            cx.subscribe(&worker, |dashboard, _, _: &jobs::JobsChanged, cx| {
                dashboard.request_refresh(cx);
            }),
            cx.subscribe_in(
                &worker,
                window,
                |dashboard, _, event: &jobs::JobReserved, window, cx| {
                    dashboard.lookup.update(cx, |lookup, cx| {
                        lookup.show_reserved(event.0.clone(), cx);
                    });
                    if dashboard.active {
                        dashboard.reveal_reserved_job(event.0.stats.id, window, cx);
                    }
                    cx.notify();
                },
            ),
            cx.subscribe(
                &worker,
                |dashboard, _, event: &jobs::ReservationEnded, cx| {
                    dashboard
                        .lookup
                        .update(cx, |lookup, cx| lookup.reservation_ended(event.0, cx));
                },
            ),
            cx.subscribe(&lookup, |dashboard, _, _: &lookup::Submitted, cx| {
                dashboard.compact_inspector = true;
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
            connections,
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
            refresh_in_progress: None,
            refresh_pending: false,
            poll_task: None,
            refresh_seconds,
            refresh_task: None,
            search,
            matching: Vec::new(),
            tube_sort,
            row_scroll: ScrollHandle::new(),
            columns: false,
            row_focus: cx.focus_handle(),
            dashboard_focus: cx.focus_handle(),
            previous_focus: None,
            send_focus: cx.focus_handle(),
            rename_server_focus: cx.focus_handle(),
            server_details_open: false,
            server_details_focus: cx.focus_handle(),
            server_summary_scroll: ScrollHandle::new(),
            server_summary_focus: cx.focus_handle(),
            focused_tube: None,
            tube_expanded: false,
            compact_inspector: false,
            tube_notice: None,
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
            _search_subscription: subscription,
            _sort_subscription: sort_subscription,
            _jobs_subscriptions: jobs_subscriptions,
        };
        dashboard.refresh(RefreshKind::Background, cx);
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
                        .update(cx, |dashboard, cx| {
                            dashboard.refresh(RefreshKind::Background, cx)
                        })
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
        if self.refresh_in_progress.is_some() {
            self.refresh_pending = true;
        } else {
            self.refresh(RefreshKind::Background, cx);
        }
    }

    fn refresh(&mut self, kind: RefreshKind, cx: &mut Context<Self>) {
        if let Some(in_progress) = &mut self.refresh_in_progress {
            if kind == RefreshKind::Manual && *in_progress == RefreshKind::Background {
                *in_progress = RefreshKind::Manual;
                cx.notify();
            }
            return;
        }
        self.refresh_in_progress = Some(kind);
        if kind == RefreshKind::Manual {
            cx.notify();
        }

        let address = self.address.clone();
        let started = Instant::now();
        let fetch = cx.background_spawn(async move { server::snapshot(&address) });
        self.refresh_task = Some(cx.spawn(async move |dashboard, cx| {
            let result = fetch.await;
            let _ = dashboard.update(cx, |dashboard, cx| {
                let manual = dashboard.refresh_in_progress.take() == Some(RefreshKind::Manual);
                match result {
                    Ok(snapshot) => {
                        if let Some(name) =
                            vanished_selection(&mut dashboard.selected_tube, &snapshot.tubes)
                        {
                            dashboard.tube_notice =
                                Some(format!("{name} disappeared during refresh."));
                            dashboard.tube_expanded = false;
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
                        dashboard
                            .lookup
                            .update(cx, |lookup, _| lookup.set_results_visible(false));
                    }
                }
                if std::mem::take(&mut dashboard.refresh_pending) {
                    dashboard.refresh(RefreshKind::Background, cx);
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
            self.selected_tube = Some(name.to_owned());
            self.tube_notice = None;
        }
        if let Some(index) = self.matching.iter().position(|item| item == name) {
            self.row_scroll.scroll_to_item(index);
        }
        self.focused_tube = Some(name.to_owned());
        self.tube_expanded = true;
        self.row_focus.focus(window, cx);
        cx.notify();
    }

    fn collapse_tube(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tube_expanded = false;
        self.row_focus.focus(window, cx);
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
        self.lookup
            .update(cx, |lookup, _| lookup.set_results_visible(false));
    }

    fn back_to_tubes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.compact_inspector = false;
        self.lookup
            .update(cx, |lookup, _| lookup.set_results_visible(false));
        self.row_focus.focus(window, cx);
        cx.notify();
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
}

impl Dashboard {
    fn tube_toolbar(
        &self,
        metric_width: Option<Pixels>,
        rem: Pixels,
        stack_controls: bool,
        jobs_shortcut: Option<Button>,
        cx: &mut Context<Self>,
    ) -> Div {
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
            .px(PANE_INSET)
            .flex_shrink_0()
            .child(
                pane_heading("Tubes", tube_count, cx)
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
                            .child(Input::new(&self.search).cleanable(true)),
                    )
                    .child(
                        div().w(rems(10.)).max_w_full().flex_shrink_0().child(
                            Select::new(&self.tube_sort).accessibility_label("Sort tubes by"),
                        ),
                    ),
            )
            .when_some(metric_width, |toolbar, width| {
                toolbar.child(
                    div()
                        .flex()
                        .items_center()
                        .pl(TUBE_ROW_INSET)
                        .pr(SCROLLBAR_GUTTER.to_pixels(rem) + TUBE_ROW_INSET.to_pixels(rem))
                        .gap_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(div().flex_1().min_w_0().child("Tube"))
                        .children(
                            ["Ready", "Reserved", "Delayed", "Buried"].map(|label| {
                                div().w(width).flex_shrink_0().text_right().child(label)
                            }),
                        ),
                )
            })
    }

    fn tube_rows(
        &self,
        metric_width: Option<Pixels>,
        panel_width: Pixels,
        rem: Pixels,
        short: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let columns = metric_width.is_some();
        let sort = self.current_tube_sort(cx);
        let theme = cx.theme();
        let border = theme.border;
        let accent = theme.accent;
        let muted = theme.muted_foreground;
        let ring = theme.ring;
        let mut body = scroll_content_insets(
            scroll_body(
                ("tube-rows", cx.entity_id()),
                &self.row_scroll,
                &self.row_focus,
                cx,
            ),
            rem,
        )
        .flex()
        .flex_col()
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
                "left" if dashboard.tube_expanded => {
                    dashboard.collapse_tube(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" | "right" => {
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
                                .disabled(self.refresh_in_progress == Some(RefreshKind::Manual))
                                .on_click(cx.listener(|dashboard, _, _, cx| {
                                    dashboard.refresh(RefreshKind::Manual, cx);
                                })),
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
                        let expanded = selected && self.tube_expanded;
                        let focused = self.focused_tube.as_deref() == Some(&name);
                        let counts = tube_counts(tube);
                        let cell_width = (panel_width - px(46.)) / 4.;
                        let pairs = !columns
                            && counts.is_some_and(|counts| {
                                counts
                                    .iter()
                                    .any(|count| count_width(*count) + px(6.) > cell_width)
                            });
                        let value_width = if let Some(width) = metric_width {
                            width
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
                                    .min_w_0()
                                    .when_some(metric_width, |cell, width| {
                                        cell.w(width).flex_shrink_0().text_right()
                                    })
                                    .when(!columns, |cell| cell.flex_1())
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
                        let chevron_label = if expanded {
                            format!("Collapse tube {name}")
                        } else {
                            format!("Expand tube {name}")
                        };
                        let chevron = button("toggle-tube")
                            .ghost()
                            .xsmall()
                            .flex_shrink_0()
                            .icon(if expanded {
                                assets::IconName::ChevronDown
                            } else {
                                assets::IconName::ChevronRight
                            })
                            .accessibility_label(chevron_label.clone())
                            .tooltip(chevron_label)
                            .tab_stop(true)
                            .on_click(cx.listener({
                                let name = name.clone();
                                move |dashboard, _, window, cx| {
                                    cx.stop_propagation();
                                    if expanded {
                                        dashboard.collapse_tube(window, cx);
                                    } else {
                                        dashboard.select_tube(&name, window, cx);
                                    }
                                }
                            }));
                        let row = div()
                            .id("header")
                            .flex()
                            .flex_shrink_0()
                            .relative()
                            .gap_1()
                            .when(columns, |row| row.gap_2())
                            .when(!columns, |row| row.flex_col())
                            .px(TUBE_ROW_INSET)
                            .py_1()
                            .text_sm()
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
                                    .child(div().min_w_0().truncate().child(name.clone()))
                                    .child(chevron),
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
                            }));
                        div()
                            .id(SharedString::from(tube.name.clone()))
                            .flex()
                            .flex_col()
                            .flex_shrink_0()
                            .border_b_1()
                            .border_color(border)
                            .child(row)
                            .when(expanded, |item| {
                                item.child(self.expanded_tube(tube, short, cx))
                            })
                    }),
            );
        }
        scroll_frame(("tube-rows-frame", cx.entity_id()), &self.row_scroll).child(body)
    }

    fn expanded_tube(&self, tube: &TubeSnapshot, short: bool, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .px_3()
            .py_2()
            .gap_3()
            .child(self.tube_actions(tube, short, cx))
            .child(self.tube_stats(tube, short, cx))
    }

    fn tube_actions(&self, tube: &TubeSnapshot, short: bool, cx: &mut Context<Self>) -> Div {
        let remaining = self.pause_remaining(&tube.name);
        let pause_left = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
        let paused = pause_left > 0;
        let busy = self.tube_pause_task.is_some();
        let can_reserve = self.can_reserve(&tube.name, cx);
        let name = tube.name.clone();
        let muted = cx.theme().muted_foreground;
        let action_group = || div().flex().flex_wrap().items_center().gap_1();
        tube_section("Actions", short)
            .when(pause_left > 0, |details| {
                details.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("Paused · resumes in {pause_left} s")),
                )
            })
            .child(
                action_group()
                    .child(
                        action_group().children(
                            [
                                (JobQueue::Ready, "Peek Ready"),
                                (JobQueue::Delayed, "Peek Delayed"),
                                (JobQueue::Buried, "Peek Buried"),
                            ]
                            .map(|(queue, label)| {
                                button(label)
                                    .label(label)
                                    .disabled(self.lookup.read(cx).is_busy())
                                    .on_click(cx.listener(move |dashboard, _, window, cx| {
                                        let Some(tube) = dashboard.selected_tube.clone() else {
                                            return;
                                        };
                                        dashboard.lookup.update(cx, |lookup, cx| {
                                            lookup.peek(tube, queue, cx);
                                            if panel_layout(window.viewport_size().width)
                                                == PanelLayout::Compact
                                            {
                                                lookup.focus_results(window, cx);
                                            }
                                        });
                                    }))
                            }),
                        ),
                    )
                    .child(
                        action_group()
                            .child(
                                button("reserve-ready-job")
                                    .label("Reserve next")
                                    .disabled(!can_reserve)
                                    .on_click(cx.listener(move |dashboard, _, _, cx| {
                                        dashboard.reserve_next(name.clone(), cx);
                                    })),
                            )
                            .child(
                                button("tube-pause")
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
                                    .label(if self.kick_task.is_some() {
                                        "Kicking jobs…"
                                    } else {
                                        "Kick Jobs"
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
        let section = tube_section("Stats", short);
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
                    rems(20.),
                    rems(9.75),
                    &[
                        ("Urgent among ready", stats.jobs_urgent.to_string()),
                        ("Created since startup", stats.total_jobs.to_string()),
                    ],
                )),
        )
    }

    fn reveal_reserved_job(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.compact_inspector = true;
        self.lookup.update(cx, |lookup, cx| {
            lookup.scroll_to_job(id);
            if !window.has_active_dialog(cx) {
                lookup.focus_results(window, cx);
            }
        });
        cx.notify();
    }

    fn reserve_next(&mut self, tube: String, cx: &mut Context<Self>) {
        if self.selected_tube.as_deref() != Some(&tube) || !self.can_reserve(&tube, cx) {
            return;
        }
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
                "Kick Jobs",
                "Kick",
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
}

fn reserved_status_color(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() {
        theme.blue
    } else {
        gpui_kit::component::ColorName::Blue.scale(700)
    }
}

fn format_timestamp(time: SystemTime, local_zone: Option<&jiff::tz::TimeZone>) -> String {
    let timestamp = jiff::Timestamp::try_from(time).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let (zone, format) = match local_zone {
        Some(zone) => (zone.clone(), "%H:%M:%S %:z"),
        None => (jiff::tz::TimeZone::UTC, "%H:%M:%S UTC"),
    };
    timestamp.to_zoned(zone).strftime(format).to_string()
}

fn timestamp_indicator(
    id: &'static str,
    time: SystemTime,
    label: &str,
    local_zone: Option<&jiff::tz::TimeZone>,
    cx: &App,
) -> Stateful<Div> {
    let timestamp = format_timestamp(time, local_zone);
    let description = format!("{label} at {timestamp}");
    let muted = cx.theme().muted_foreground;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1()
        .flex_shrink_0()
        .whitespace_nowrap()
        .text_xs()
        .text_color(muted)
        .aria_label(description.clone())
        .child(
            Icon::from(assets::IconName::Clock)
                .small()
                .text_color(muted),
        )
        .child(timestamp)
        .tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx))
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let local_zone = (self.activity_timezone == profiles::ActivityTimezone::Local)
            .then(jiff::tz::TimeZone::system);
        let local_zone = local_zone.as_ref();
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
            .child(self.server_header(viewport.height, short, local_zone, cx));
        let offline_reservation =
            self.refresh_error.is_some() && self.worker.read(cx).reserved_job_id().is_some();
        if let Some(error) = &self.refresh_error
            && !offline_reservation
        {
            return dashboard
                .child(self.connection_error(error, cx).flex_1())
                .child(self.activity_footer(viewport.height, local_zone, window.rem_size(), cx));
        }
        let tube_width = match layout {
            PanelLayout::Compact => viewport.width,
            PanelLayout::Stacked => viewport.width * 0.44,
            PanelLayout::Columns => (viewport.width * 0.46).max(px(480.)),
        };
        let metric_width = if layout == PanelLayout::Columns {
            let widest_count = self
                .snapshot
                .iter()
                .flat_map(|snapshot| &snapshot.tubes)
                .filter_map(tube_counts)
                .flatten()
                .map(count_width)
                .fold(px(0.), Pixels::max);
            tube_metric_width(tube_width, window.rem_size(), widest_count)
        } else {
            None
        };
        let columns = metric_width.is_some();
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
        let jobs_count_label = match jobs_count {
            1 => "1 job shown".to_owned(),
            count => format!("{count} jobs shown"),
        };
        let show_tube_list = !offline_reservation && (!compact || !self.compact_inspector);
        let jobs_tab = || {
            button("lookup-inspector")
                .label("Jobs")
                .on_click(cx.listener(|dashboard, _, window, cx| {
                    dashboard.compact_inspector = true;
                    cx.notify();
                    dashboard
                        .lookup
                        .update(cx, |lookup, cx| lookup.focus_results(window, cx));
                }))
        };

        let filter = self.tube_toolbar(
            metric_width,
            window.rem_size(),
            tube_width < window.rem_size() * 24.,
            (compact && show_tube_list).then(jobs_tab),
            cx,
        );
        let jobs = (!compact || !show_tube_list).then(|| {
            let results = self.lookup.update(cx, |lookup, cx| {
                lookup.results(preview_height, local_zone, window.rem_size(), cx)
            });
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .gap_1()
                .child(
                    pane_heading("Jobs", Some(jobs_count_label), cx)
                        .px_2()
                        .flex_shrink_0()
                        .when(compact && !offline_reservation, |heading| {
                            heading.child(div().ml_auto().child(
                                button("back-to-tubes").label("Back to tubes").on_click(
                                    cx.listener(|dashboard, _, window, cx| {
                                        dashboard.back_to_tubes(window, cx)
                                    }),
                                ),
                            ))
                        }),
                )
                .child(lookup_form)
                .children(
                    self.tube_notice
                        .as_ref()
                        .map(|notice| div().px_2().child(notice.clone())),
                )
                .child(results)
        });
        let workspace = div().flex_1().min_h_0().min_w_0().overflow_hidden().flex();
        let workspace = if offline_reservation {
            workspace
                .flex_col()
                .children(
                    self.refresh_error
                        .as_ref()
                        .map(|error| self.connection_error(error, cx).max_h(viewport.height / 4.)),
                )
                .children(jobs)
        } else if compact {
            workspace
                .flex_col()
                .gap_1()
                .when(show_tube_list, |workspace| {
                    workspace.child(filter).child(self.tube_rows(
                        None,
                        tube_width,
                        window.rem_size(),
                        short,
                        cx,
                    ))
                })
                .children(jobs)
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
                        .child(self.tube_rows(
                            metric_width,
                            tube_width,
                            window.rem_size(),
                            short,
                            cx,
                        )),
                )
                .children(jobs)
        };

        dashboard.child(workspace).child(self.activity_footer(
            viewport.height,
            local_zone,
            window.rem_size(),
            cx,
        ))
    }
}

impl Dashboard {
    fn server_details(&self, short: bool, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let details = self.snapshot.as_ref().map(|snapshot| {
            let stats = &snapshot.stats;
            let items = [
                ("Connections", stats.current_connections.to_string()),
                ("Producers", stats.producers.to_string()),
                ("Workers", stats.workers.to_string()),
                ("Waiting workers", stats.waiting.to_string()),
                ("Tubes", stats.tubes.to_string()),
                ("Total jobs", stats.total_jobs.to_string()),
                ("Job timeouts", stats.job_timeouts.to_string()),
                ("Job size limit (B)", stats.max_job_size.to_string()),
            ];
            div()
                .grid()
                .grid_cols(4)
                .gap_1()
                .children(items.map(|(label, value)| stat_tile(label, value, short, cx)))
        });
        div()
            .flex_shrink_0()
            .when(details.is_none(), |content| {
                content.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("No server statistics available."),
                )
            })
            .children(details)
    }

    fn send_button(&self, cx: &mut Context<Self>) -> Button {
        button("open-composer")
            .label("Send job")
            .track_focus(&self.send_focus)
            .disabled(self.refresh_error.is_some())
            .on_click(cx.listener(move |dashboard, _, window, cx| {
                dashboard.send_focus.focus(window, cx);
                let owner = cx.weak_entity();
                let connections = dashboard.connections.clone();
                let address = dashboard.address.clone();
                let recent_tubes = connections.upgrade().map_or_else(Vec::new, |connections| {
                    connections.read(cx).recent_sent_tubes(&address).to_vec()
                });
                jobs::open_composer(
                    address.clone(),
                    dashboard
                        .selected_tube
                        .clone()
                        .unwrap_or_else(|| "default".into()),
                    recent_tubes,
                    window,
                    cx,
                    move |cx, sent_tube, status| {
                        let success = sent_tube.is_some();
                        if let Some(tube) = sent_tube {
                            let _ = connections.update(cx, |connections, cx| {
                                connections.record_sent_tube(&address, tube, cx);
                            });
                        }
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
            .px(PANE_INSET)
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
                            .text_color(cx.theme().red)
                            .child(format!("Can’t connect to beanstalkd · {}", error.summary())),
                    )
                    .child(
                        button("toggle-connection-details")
                            .ghost()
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

    fn server_header(
        &self,
        height: Pixels,
        short: bool,
        local_zone: Option<&jiff::tz::TimeZone>,
        cx: &mut Context<Self>,
    ) -> Div {
        let border = cx.theme().border;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let offline = self.refresh_error.is_some();
        let updated = self.last_update.map(|time| {
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap_1()
                .flex_shrink_0()
                .when(offline, |status| status.child("Stale"))
                .child(timestamp_indicator(
                    "server-updated",
                    time,
                    "Updated",
                    local_zone,
                    cx,
                ))
        });
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_1()
            .px(PANE_INSET)
            .pt_1()
            // Balance the collapsed action row against the next pane without moving it.
            .pb(if self.server_details_open {
                rems(0.25).to_pixels(cx.theme().font_size)
            } else {
                rems(0.125).to_pixels(cx.theme().font_size) - SCROLL_FOCUS_BORDER
            })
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
                            .w_24()
                            .icon(assets::IconName::RefreshCw)
                            .loading(self.refresh_in_progress == Some(RefreshKind::Manual))
                            .label(if offline { "Retry" } else { "Refresh" })
                            .on_click(cx.listener(|dashboard, _, _, cx| {
                                dashboard.refresh(RefreshKind::Manual, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_2()
                    .gap_y_1()
                    .text_xs()
                    .text_color(muted)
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
                    .children(updated),
            )
            .child(self.server_summary(height, short, cx))
    }

    fn server_summary(
        &self,
        height: Pixels,
        short: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let totals = self.snapshot.as_ref().map(|snapshot| {
            let stats = &snapshot.stats;
            [
                stats.jobs_ready,
                stats.jobs_reserved,
                stats.jobs_delayed,
                stats.jobs_buried,
            ]
        });
        let rem = cx.theme().font_size;
        // Reserve room for the tube and job panes when the details are expanded.
        let max_height = (height - rems(16.).to_pixels(rem)).max(rems(4.).to_pixels(rem));
        div()
            .relative()
            .mx(-SCROLL_FOCUS_BORDER)
            .vertical_scrollbar(&self.server_summary_scroll)
            .child(
                scroll_body(
                    "server-summary",
                    &self.server_summary_scroll,
                    &self.server_summary_focus,
                    cx,
                )
                .h_auto()
                .aria_label("Server summary")
                .tab_stop(self.server_details_open && short)
                .when(short, |summary| summary.line_height(rems(1.)))
                .when(self.server_details_open, |summary| {
                    summary.max_h(max_height)
                })
                .flex()
                .flex_col()
                .gap(
                    SERVER_SUMMARY_ACTION_GAP.to_pixels(rem)
                        + if self.server_details_open {
                            px(0.)
                        } else {
                            SCROLL_FOCUS_BORDER
                        },
                )
                .child(div().flex().flex_shrink_0().gap_1().children(
                    COUNT_LABELS.into_iter().enumerate().map(|(index, label)| {
                        stat_tile(
                            label,
                            totals.map_or_else(|| "—".into(), |counts| counts[index].to_string()),
                            short,
                            cx,
                        )
                        .flex_1()
                    }),
                ))
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            details_toggle(button("open-server-details"), self.server_details_open)
                                .track_focus(&self.server_details_focus)
                                .on_click(cx.listener(|dashboard, _, window, cx| {
                                    dashboard.server_details_focus.focus(window, cx);
                                    dashboard.server_details_open = !dashboard.server_details_open;
                                    if dashboard.server_details_open {
                                        dashboard.server_summary_scroll.scroll_to_top_of_item(1);
                                    } else {
                                        dashboard
                                            .server_summary_scroll
                                            .set_offset(point(px(0.), px(0.)));
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(self.send_button(cx))
                                .child(
                                    button("rename-server")
                                        .label("Rename server")
                                        .track_focus(&self.rename_server_focus)
                                        .on_click(cx.listener(|dashboard, _, window, cx| {
                                            let id = cx.entity_id();
                                            dashboard.rename_server_focus.focus(window, cx);
                                            let _ = dashboard.connections.update(
                                                cx,
                                                |connections, cx| {
                                                    connections.edit_server_name(id, window, cx);
                                                },
                                            );
                                        })),
                                ),
                        ),
                )
                .when(self.server_details_open, |summary| {
                    summary.child(self.server_details(short, cx))
                }),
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
        local_zone: Option<&jiff::tz::TimeZone>,
        rem: Pixels,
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

        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .border_t_1()
            .border_color(border)
            .when(self.activity_open, |footer| {
                footer.child(
                    div().h(history_height).flex().flex_col().child(
                        scroll_frame(("activity-frame", cx.entity_id()), &self.activity_scroll)
                            .child(
                                scroll_content_insets(
                                    scroll_body(
                                        ("activity-history", cx.entity_id()),
                                        &self.activity_scroll,
                                        &self.activity_focus,
                                        cx,
                                    ),
                                    rem,
                                )
                                .py_1()
                                .text_sm()
                                .line_height(rems(1.25))
                                .children(
                                    self.activity.iter().map(|(time, message)| {
                                        let timestamp = format_timestamp(*time, local_zone);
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
                    .px(PANE_INSET)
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
                    .child(
                        button("server-activity")
                            .ghost()
                            .flex_shrink_0()
                            .label("Activity")
                            .child(
                                Icon::from(if self.activity_open {
                                    assets::IconName::ChevronDown
                                } else {
                                    assets::IconName::ChevronUp
                                })
                                .with_size(gpui_kit::component::Size::Medium),
                            )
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
    #[test]
    fn clock_icon_is_available_to_the_app() {
        use super::{AppAssets, AssetSource, assets::IconName};

        let path = IconName::Clock.path();
        assert!(AppAssets.load(path.as_ref()).unwrap().is_some());
    }

    use super::{
        PanelLayout, TubeSnapshot, TubeSort, matching_tubes, panel_layout, vanished_selection,
    };
    use gpui_kit::px;

    #[test]
    fn timestamps_use_the_offset_at_the_observed_instant() {
        use super::format_timestamp;
        let zone = jiff::tz::TimeZone::get("America/Toronto").unwrap();
        let winter = "2026-01-15T02:03:04Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .into();
        let summer = "2026-07-15T02:03:04Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .into();

        assert_eq!(format_timestamp(winter, None), "02:03:04 UTC");
        assert_eq!(format_timestamp(summer, None), "02:03:04 UTC");
        assert_eq!(format_timestamp(winter, Some(&zone)), "21:03:04 -05:00");
        assert_eq!(format_timestamp(summer, Some(&zone)), "22:03:04 -04:00");
    }

    #[test]
    fn local_timestamps_distinguish_the_repeated_hour_after_dst() {
        use super::format_timestamp;

        let zone = jiff::tz::TimeZone::get("America/Toronto").unwrap();
        for (utc, expected) in [
            ("2026-11-01T05:30:00Z", "01:30:00 -04:00"),
            ("2026-11-01T06:30:00Z", "01:30:00 -05:00"),
        ] {
            let time = utc.parse::<jiff::Timestamp>().unwrap().into();
            assert_eq!(format_timestamp(time, Some(&zone)), expected);
        }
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
