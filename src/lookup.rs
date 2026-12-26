use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, SystemTime},
};

use gpui_kit::{
    base::{Disableable, ElementExt, StyledExt},
    component::{
        ActiveTheme, ColorName, Sizable,
        button::ButtonVariants,
        input::{Input, InputEvent, InputState},
        tag::Tag,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    ActivityResult, button,
    jobs::{JobsChanged, Worker, job_action_row},
    preview,
    server::{self, JobDetails, JobQueue},
};

#[derive(Clone, Copy)]
enum Action {
    Delete,
    Delay(u32),
    Bury,
    MakeReady,
}

impl Action {
    fn run(self, address: &str, id: u64, tube: &str) -> Result<String, String> {
        match self {
            Self::Delete => server::delete_queued(address, tube, id),
            Self::Bury => server::bury_queued(address, tube, id),
            Self::Delay(seconds) => server::delay_job(address, id, seconds),
            Self::MakeReady => server::make_ready(address, id),
        }
    }

    fn pending(self) -> &'static str {
        match self {
            Self::Delete => "Deleting job…",
            Self::Bury => "Burying job…",
            Self::Delay(_) => "Delaying job…",
            Self::MakeReady => "Making job ready…",
        }
    }
}

struct JobCard {
    job: Arc<JobDetails>,
    viewer: preview::Viewer,
    inspected: SystemTime,
    delay_input: Option<Entity<InputState>>,
    details_open: bool,
    verified: bool,
    status: String,
    peeked: bool,
}

fn upsert_card(cards: &mut Vec<JobCard>, job: impl Into<Arc<JobDetails>>, status: String) -> bool {
    let job = job.into();
    let inspected = SystemTime::now();
    if let Some(card) = cards
        .iter_mut()
        .find(|card| card.job.stats.id == job.stats.id)
    {
        card.job = job;
        card.inspected = inspected;
        card.verified = true;
        card.status = status;
        card.peeked = false;
        false
    } else {
        cards.insert(
            0,
            JobCard {
                job,
                viewer: preview::Viewer::default(),
                inspected,
                delay_input: None,
                details_open: false,
                verified: true,
                status,
                peeked: false,
            },
        );
        true
    }
}

fn promote_peeked_card(cards: &mut Vec<JobCard>, job: JobDetails) {
    let index = cards
        .iter()
        .position(|card| card.job.stats.id == job.stats.id);
    upsert_card(cards, job, String::new());
    if let Some(index) = index.filter(|&index| index > 0) {
        let card = cards.remove(index);
        cards.insert(0, card);
    }
    cards[0].peeked = true;
}

#[derive(Default)]
struct PendingReveal(bool);

impl PendingReveal {
    fn begin(&mut self) {
        self.0 = true;
    }
    fn leave_view(&mut self) {
        self.0 = false;
    }
    fn complete(&mut self) -> bool {
        std::mem::take(&mut self.0)
    }
}

pub struct Submitted;
impl EventEmitter<Submitted> for JobLookup {}

pub struct JobLookup {
    address: String,
    worker: Entity<Worker>,
    reservation_refreshes: VecDeque<u64>,
    input: Entity<InputState>,
    cards: Vec<JobCard>,
    input_error: String,
    pending: Option<(u64, Option<Action>)>,
    peeking: Option<JobQueue>,
    task: Option<Task<()>>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    body_height: preview::BodyHeight,
    reveal_on_completion: PendingReveal,
    _input_subscription: Subscription,
}

impl JobLookup {
    pub fn new(
        address: String,
        worker: Entity<Worker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find job by ID"));
        let subscription = cx.subscribe(&input, |lookup, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => lookup.submit(cx),
            InputEvent::Change if lookup.pending.is_none() => {
                lookup.input_error.clear();
                cx.notify();
            }
            _ => {}
        });

        Self {
            address,
            worker,
            reservation_refreshes: VecDeque::new(),
            input,
            cards: Vec::new(),
            input_error: String::new(),
            pending: None,
            peeking: None,
            task: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            body_height: preview::BodyHeight::default(),
            reveal_on_completion: PendingReveal::default(),
            _input_subscription: subscription,
        }
    }

    pub fn close_warning(&self) -> Option<&'static str> {
        matches!(self.pending, Some((_, Some(_))))
            .then_some("A job action is still running. It may finish on the server after closing.")
    }

    pub fn show_reserved(&mut self, job: Arc<JobDetails>, cx: &mut Context<Self>) {
        let id = job.stats.id;
        upsert_card(&mut self.cards, job, String::new());
        if let Some(card) = self.card_mut(id) {
            card.delay_input = None;
        }
        self.reveal_on_completion.leave_view();
        self.scroll_to_job(id);
        cx.notify();
    }

    pub fn scroll_to_job(&self, id: u64) {
        if let Some(index) = self.card_index(id) {
            self.scroll.scroll_to_top_of_item(index);
        }
    }

    pub fn reservation_ended(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(card) = self.card_mut(id) {
            card.verified = false;
            card.status = "Refreshing job…".into();
        }
        self.reservation_refreshes.push_back(id);
        self.refresh_ended_reservation(cx);
        cx.notify();
    }

    fn refresh_ended_reservation(&mut self, cx: &mut Context<Self>) {
        if !self.is_busy()
            && let Some(id) = self.reservation_refreshes.pop_front()
        {
            self.request_job(id, None, false, cx);
        }
    }

    fn card_mut(&mut self, id: u64) -> Option<&mut JobCard> {
        self.cards.iter_mut().find(|card| card.job.stats.id == id)
    }

    fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.worker.read(cx).owns_or_finishing(id) {
            return;
        }
        match self.pending {
            Some((pending, Some(_))) if pending == id => return,
            Some((pending, None)) if pending == id => {
                self.task = None;
                self.pending = None;
                self.reveal_on_completion.leave_view();
                self.input_error.clear();
            }
            _ => {}
        }
        self.remove_card(id);
        self.refresh_ended_reservation(cx);
        cx.notify();
    }

    fn remove_card(&mut self, id: u64) {
        let Some(index) = self.card_index(id) else {
            return;
        };
        let top = self.scroll.top_item();
        self.cards.remove(index);
        if index <= top && !self.cards.is_empty() {
            self.scroll.scroll_to_top_of_item(
                top.saturating_sub(usize::from(index < top))
                    .min(self.cards.len() - 1),
            );
        }
    }

    fn card_index(&self, id: u64) -> Option<usize> {
        self.cards.iter().position(|card| card.job.stats.id == id)
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        let Some(id) = parse_job_id(&self.input.read(cx).value()) else {
            self.input_error = "Enter a positive job ID using digits only.".into();
            cx.notify();
            return;
        };

        self.open_job(id, cx);
    }

    pub fn pending_status(&self) -> Option<String> {
        self.peeking
            .map(|queue| format!("Looking for a {} job…", queue.name()))
            .or_else(|| {
                self.pending.map(|(id, action)| match action {
                    Some(action) => action.pending().into(),
                    None => format!("Looking up job #{id}…"),
                })
            })
    }

    pub fn is_busy(&self) -> bool {
        self.pending.is_some() || self.peeking.is_some()
    }

    pub fn peek(&mut self, tube: String, queue: JobQueue, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        self.peeking = Some(queue);
        self.reveal_on_completion.begin();
        cx.emit(Submitted);
        cx.notify();

        let address = self.address.clone();
        let work = cx.background_spawn(async move {
            let result = server::peek(&address, &tube, queue);
            (tube, result)
        });
        self.task = Some(cx.spawn(async move |lookup, cx| {
            let (tube, result) = work.await;
            let _ = lookup.update(cx, |lookup, cx| {
                lookup.peeking = None;
                let reveal = lookup.reveal_on_completion.complete();
                let message = match result {
                    Ok(Some(job)) => {
                        let id = job.stats.id;
                        let anchor = lookup
                            .cards
                            .get(lookup.scroll.top_item())
                            .map(|card| card.job.stats.id);
                        if !lookup.worker.read(cx).owns_or_finishing(id) {
                            promote_peeked_card(&mut lookup.cards, job);
                            if reveal {
                                lookup.scroll.scroll_to_top_of_item(0);
                            } else if let Some(index) = anchor.and_then(|id| lookup.card_index(id))
                            {
                                lookup.scroll.scroll_to_top_of_item(index);
                            }
                        }
                        format!("Peeked at job #{id} in tube “{tube}”.")
                    }
                    Ok(None) => format!("No {} jobs in tube “{tube}”.", queue.name()),
                    Err(error) => format!("Couldn’t peek at tube “{tube}”. {error}"),
                };
                cx.emit(ActivityResult(message));
                lookup.refresh_ended_reservation(cx);
                cx.notify();
            });
        }));
    }

    fn open_job(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }

        cx.emit(Submitted);
        if let Some(index) = self.card_index(id) {
            self.scroll.scroll_to_top_of_item(index);
        } else {
            self.reveal_on_completion.begin();
        }
        self.request(id, None, cx);
    }

    fn confirm_delete(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.cards.iter().find(|card| card.job.stats.id == id) else {
            return;
        };
        let tube = card.job.stats.tube.clone();
        let target = tube.clone();
        let inspected = card.inspected;
        let owner = cx.weak_entity();
        let check = owner.clone();
        crate::jobs::confirm_delete(
            window,
            cx,
            &self.address,
            &tube,
            id,
            move |cx| {
                check.upgrade().is_some_and(|lookup| {
                    let lookup = lookup.read(cx);
                    !lookup.is_busy()
                        && lookup.cards.iter().any(|card| {
                            card.job.stats.id == id
                                && card.job.stats.tube == target
                                && card.verified
                                && card.inspected == inspected
                                && matches!(
                                    card.job.stats.state.as_str(),
                                    "ready" | "delayed" | "buried"
                                )
                        })
                })
            },
            move |cx| {
                let _ = owner.update(cx, |lookup, cx| {
                    lookup.request(id, Some(Action::Delete), cx)
                });
            },
        );
    }

    fn apply_delay(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(card) = self.card_mut(id) else {
            return;
        };
        let Some(input) = &card.delay_input else {
            return;
        };
        let delay = input.read(cx).value();
        let Some(seconds) = parse_job_id(&delay).and_then(|seconds| u32::try_from(seconds).ok())
        else {
            card.status = "Enter a delay from 1 to 4,294,967,295 seconds.".into();
            cx.notify();
            return;
        };
        self.request(id, Some(Action::Delay(seconds)), cx);
    }

    pub fn set_results_visible(&mut self, visible: bool) {
        if !visible {
            self.reveal_on_completion.leave_view();
        }
    }

    fn request(&mut self, id: u64, action: Option<Action>, cx: &mut Context<Self>) {
        self.request_job(id, action, true, cx);
    }

    fn request_job(
        &mut self,
        id: u64,
        action: Option<Action>,
        report_lookup: bool,
        cx: &mut Context<Self>,
    ) {
        if self.is_busy() || (action.is_some() && self.worker.read(cx).owns_or_finishing(id)) {
            return;
        }
        let target_tube = self
            .card_mut(id)
            .map(|card| card.job.stats.tube.clone())
            .unwrap_or_default();
        self.pending = Some((id, action));
        self.input_error.clear();
        if let Some(card) = self.card_mut(id) {
            card.delay_input = None;
            card.status = action.map_or("Refreshing job…", Action::pending).into();
        }
        cx.notify();

        let address = self.address.clone();
        let work = cx.background_spawn(async move {
            let outcome = action.map(|action| {
                action.run(&address, id, &target_tube).map_err(|error| {
                    format!("{error} Target job #{id} in {target_tube} on {address}.")
                })
            });
            let result = server::lookup_job(&address, id);
            (outcome, result)
        });
        self.task = Some(cx.spawn(async move |lookup, cx| {
            let (outcome, result) = work.await;
            let _ = lookup.update(cx, |lookup, cx| {
                lookup.pending = None;
                let reveal = lookup.reveal_on_completion.complete();
                if let Some(outcome) = outcome {
                    let message = match outcome {
                        Ok(message) | Err(message) => message,
                    };
                    cx.emit(ActivityResult(message));
                } else if report_lookup {
                    let message = match &result {
                        Ok(Some(job)) => format!("Found job #{id} in tube “{}”.", job.stats.tube),
                        Ok(None) => format!("Job #{id} was not found."),
                        Err(error) => format!("Couldn’t look up job #{id}. {error}"),
                    };
                    cx.emit(ActivityResult(message));
                }
                if lookup.worker.read(cx).owns_or_finishing(id) {
                    if let Some(card) = lookup.card_mut(id) {
                        card.status.clear();
                    }
                } else {
                    match result {
                        Ok(Some(job)) => {
                            let anchor = lookup.scroll.top_item();
                            if upsert_card(&mut lookup.cards, job, String::new()) {
                                if reveal {
                                    lookup.scroll.set_offset(point(px(0.), px(0.)));
                                } else if lookup.cards.len() > 1 {
                                    lookup.scroll.scroll_to_top_of_item(anchor + 1);
                                }
                            }
                        }
                        Ok(None) => lookup.remove_card(id),
                        Err(error) => {
                            let status = format!("Could not read job #{id}. {error}");
                            if let Some(card) = lookup.card_mut(id) {
                                card.verified = false;
                                card.status =
                                    format!("{status} Showing the last successful inspection.");
                            } else if action.is_some() {
                                cx.emit(ActivityResult(status));
                            }
                        }
                    }
                }
                if action.is_some() {
                    cx.emit(JobsChanged);
                }
                lookup.refresh_ended_reservation(cx);
                cx.notify();
            });
        }));
    }

    fn set_delay_input(
        &mut self,
        id: u64,
        input: Option<Entity<InputState>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(card) = self.card_mut(id) {
            card.delay_input = input;
            card.status.clear();
            cx.notify();
        }
    }

    fn render_job(
        &self,
        card: &JobCard,
        preview_height: Pixels,
        local_zone: Option<&jiff::tz::TimeZone>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let job = &card.job;
        let stats = &job.stats;
        let id = stats.id;
        let worker = self.worker.read(cx);
        let live_time_left = worker.remaining(id);
        let owned = worker.owns_or_finishing(id);
        let state = if owned {
            "reserved"
        } else if !card.verified && stats.state == "reserved" {
            "Unknown"
        } else {
            stats.state.as_str()
        };
        let busy = self.is_busy();
        let queued = card.verified
            && !self.reservation_refreshes.contains(&id)
            && matches!(state, "ready" | "delayed" | "buried");
        let header_actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                button("lookup-refresh")
                    .ghost()
                    .icon(assets::IconName::RefreshCw)
                    .tooltip("Refresh job")
                    .accessibility_label(format!("Refresh job #{id}"))
                    .disabled(busy || owned)
                    .on_click(cx.listener(move |lookup, _, _, cx| lookup.request(id, None, cx))),
            )
            .child(
                button("lookup-dismiss")
                    .ghost()
                    .label("×")
                    .tooltip("Close job card")
                    .accessibility_label(format!("Close job #{id} card"))
                    .disabled(
                        owned || matches!(self.pending, Some((pending, Some(_))) if pending == id),
                    )
                    .on_click(cx.listener(move |lookup, _, window, cx| {
                        lookup.dismiss(id, cx);
                        lookup.focus.focus(window, cx);
                    })),
            );

        job_card(cx)
            .id(("lookup-card", id))
            .child(job_header(
                id,
                state,
                live_time_left,
                header_actions,
                job_metadata(
                    &stats.tube,
                    card.inspected,
                    if card.peeked { "Peeked" } else { "Inspected" },
                    local_zone,
                    cx,
                ),
                cx,
            ))
            .when(!card.status.is_empty(), |view| {
                view.child(div().text_sm().child(card.status.clone()))
            })
            .child(
                card.viewer
                    .render(("lookup-payload", id), &job.payload, preview_height, cx),
            )
            .child(job_metrics_with_reservation(
                stats,
                card.inspected,
                local_zone,
                card.verified && !owned,
                false,
                cx,
            ))
            .child(job_details(
                stats,
                card.details_open,
                false,
                button(("lookup-details", id)).on_click(cx.listener(move |lookup, _, _, cx| {
                    if let Some(card) = lookup.card_mut(id) {
                        card.details_open = !card.details_open;
                        cx.notify();
                    }
                })),
                cx,
            ))
            .when(queued || owned, |view| {
                view.child(
                    div()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .pt_3()
                        .when(queued, |footer| footer.child(self.render_actions(card, cx)))
                        .when(live_time_left.is_some(), |footer| {
                            footer.child(self.worker.clone())
                        })
                        .when(owned && live_time_left.is_none(), |footer| {
                            footer.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Updating reservation…"),
                            )
                        }),
                )
            })
    }

    fn render_actions(&self, card: &JobCard, cx: &mut Context<Self>) -> Div {
        let job = &card.job;
        let id = job.stats.id;
        let busy = self.is_busy();
        let row = job_action_row();
        let back = || {
            button("lookup-action-back")
                .label("Cancel")
                .on_click(cx.listener(move |lookup, _, _, cx| lookup.set_delay_input(id, None, cx)))
        };
        match &card.delay_input {
            None => row
                .when(job.stats.state == "ready", |row| {
                    row.child(
                        button("lookup-delay")
                            .flex_shrink_0()
                            .label("Delay job")
                            .disabled(busy)
                            .on_click(cx.listener(move |lookup, _, window, cx| {
                                let input =
                                    cx.new(|cx| InputState::new(window, cx).placeholder("Seconds"));
                                input.read(cx).focus_handle(cx).focus(window, cx);
                                lookup.set_delay_input(id, Some(input), cx);
                            })),
                    )
                })
                .when(
                    matches!(job.stats.state.as_str(), "delayed" | "buried"),
                    |row| {
                        row.child(
                            button("lookup-ready")
                                .label("Make ready")
                                .disabled(busy)
                                .on_click(cx.listener(move |lookup, _, _, cx| {
                                    lookup.request(id, Some(Action::MakeReady), cx)
                                })),
                        )
                    },
                )
                .when(
                    matches!(job.stats.state.as_str(), "ready" | "delayed"),
                    |row| {
                        row.child(
                            button("lookup-bury")
                                .flex_shrink_0()
                                .label("Bury job")
                                .disabled(busy)
                                .on_click(cx.listener(move |lookup, _, _, cx| {
                                    lookup.request(id, Some(Action::Bury), cx)
                                })),
                        )
                    },
                )
                .child(
                    button("lookup-delete")
                        .flex_shrink_0()
                        .label("Delete job")
                        .disabled(busy)
                        .on_click(cx.listener(move |lookup, _, window, cx| {
                            lookup.confirm_delete(id, window, cx)
                        })),
                ),
            Some(input) => row
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .child("Delay (seconds)")
                        .child(div().w(rems(5.)).child(Input::new(input))),
                )
                .child(
                    button("lookup-confirm-delay")
                        .primary()
                        .flex_shrink_0()
                        .label("Delay job")
                        .disabled(busy)
                        .on_click(cx.listener(move |lookup, _, _, cx| lookup.apply_delay(id, cx))),
                )
                .child(back()),
        }
    }
}

fn job_card(cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_4()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
}

fn job_header(
    id: u64,
    state: &str,
    live_time_left: Option<u64>,
    controls: Div,
    metadata: Div,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(job_title(id, state, live_time_left, cx))
                .child(controls.flex_grow_1().justify_end()),
        )
        .child(metadata)
}

fn job_title(id: u64, state: &str, live_time_left: Option<u64>, cx: &App) -> Div {
    let badge = Tag::secondary()
        .small()
        .text_xs()
        .when(state == "reserved", |badge| {
            badge.text_color(crate::reserved_status_color(cx))
        })
        .when(state == "buried", |badge| {
            let shade = if cx.theme().is_dark() { 400 } else { 800 };
            badge.text_color(ColorName::Amber.scale(shade))
        });
    let state = match state {
        "ready" => "Ready",
        "delayed" => "Delayed",
        "reserved" => "Reserved",
        "buried" => "Buried",
        other => other,
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(div().text_lg().font_semibold().child(format!("Job #{id}")))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(badge.child(state.to_owned()))
                .when_some(live_time_left, |status, seconds| {
                    status.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{seconds} s left")),
                    )
                }),
        )
}

fn job_metadata(
    tube: &str,
    time: SystemTime,
    label: &str,
    local_zone: Option<&jiff::tz::TimeZone>,
    cx: &App,
) -> Div {
    use crate::{TimestampPrecision, format_timestamp};

    let muted = cx.theme().muted_foreground;
    let short_time = format_timestamp(time, local_zone, TimestampPrecision::Minutes);
    let full_time = format_timestamp(time, local_zone, TimestampPrecision::Seconds);
    let tooltip = format!("{label} at {full_time}");
    div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .justify_between()
        .gap_x_3()
        .gap_y_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .max_w_full()
                .text_sm()
                .child(
                    div()
                        .id("job-tube-icon")
                        .flex_shrink_0()
                        .role(Role::Image)
                        .aria_label("Tube")
                        .tooltip(|window, cx| Tooltip::new("Tube").build(window, cx))
                        .child(crate::tube_icon(cx)),
                )
                .child(div().min_w_0().child(tube.to_owned())),
        )
        .child(
            div()
                .id("job-observed-at")
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_xs()
                .text_color(muted)
                .child(format!("{label} {short_time}"))
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx)),
        )
}

fn job_metrics_with_reservation(
    stats: &mamenoki::JobStatistics,
    inspected: SystemTime,
    local_zone: Option<&jiff::tz::TimeZone>,
    show_time_left: bool,
    short: bool,
    cx: &App,
) -> Div {
    let time_left = if show_time_left {
        match stats.state.as_str() {
            "delayed" => Some(("Delay remaining", format!("{} s", stats.time_left))),
            "reserved" => Some(("Reservation remaining", format!("{} s", stats.time_left))),
            _ => None,
        }
    } else {
        None
    };
    let age = job_metric_tile("Age", format!("{} s", stats.age), short, cx)
        .id("job-age")
        .when_some(
            inspected
                .checked_sub(Duration::from_secs(u64::from(stats.age)))
                .and_then(|time| jiff::Timestamp::try_from(time).ok()),
            |tile, created| {
                let local_zone = local_zone.cloned();
                tile.tooltip(move |window, cx| {
                    let format = if local_zone.is_some() {
                        "%Y-%m-%d %H:%M:%S %:z"
                    } else {
                        "%Y-%m-%d %H:%M:%S UTC"
                    };
                    let time =
                        created.to_zoned(local_zone.clone().unwrap_or(jiff::tz::TimeZone::UTC));
                    Tooltip::new(format!("Approx. created {}", time.strftime(format)))
                        .build(window, cx)
                })
            },
        );
    job_metric_tiles(
        [
            job_metric_tile("Priority", stats.priority.to_string(), short, cx).into_any_element(),
            age.into_any_element(),
        ]
        .into_iter()
        .chain(
            time_left
                .map(|(label, value)| job_metric_tile(label, value, short, cx).into_any_element()),
        ),
    )
}

fn job_metric_tile(label: &'static str, value: String, short: bool, cx: &App) -> Div {
    crate::stat_tile(label, value, short, cx)
        .flex_basis(rems(8.))
        .flex_grow_1()
}

fn job_metric_tiles(tiles: impl IntoIterator<Item = impl IntoElement>) -> Div {
    div().w_full().flex().flex_wrap().gap_1().children(tiles)
}

fn job_details(
    stats: &mamenoki::JobStatistics,
    open: bool,
    short: bool,
    toggle: gpui_kit::component::button::Button,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_2()
        .child(
            toggle
                .ghost()
                .label(if open { "Hide details" } else { "Show details" }),
        )
        .when(open, |view| {
            view.child(job_metric_tiles(
                [
                    ("Time to run", format!("{} s", stats.time_to_run)),
                    ("Reserves", stats.reserves.to_string()),
                    ("Releases", stats.releases.to_string()),
                    ("Timeouts", stats.timeouts.to_string()),
                    ("Buries", stats.buries.to_string()),
                    ("Kicks", stats.kicks.to_string()),
                ]
                .into_iter()
                .map(|(label, value)| job_metric_tile(label, value, short, cx)),
            ))
        })
}

impl EventEmitter<JobsChanged> for JobLookup {}
impl EventEmitter<ActivityResult> for JobLookup {}

impl JobLookup {
    pub fn focus_results(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    pub fn count(&self) -> usize {
        self.cards.len()
    }

    fn form(&self, cx: &mut Context<Self>) -> Div {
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
                    .child(div().min_w_0().flex_1().child(Input::new(&self.input)))
                    .child(
                        button("lookup-job")
                            .primary()
                            .label("Look up")
                            .disabled(self.is_busy())
                            .on_click(cx.listener(|lookup, _, window, cx| {
                                lookup.submit(cx);
                                lookup.input.read(cx).focus_handle(cx).focus(window, cx);
                            })),
                    ),
            )
            .when(!self.input_error.is_empty(), |view| {
                view.child(div().text_sm().child(self.input_error.clone()))
            })
    }

    pub fn results(
        &self,
        preview_height: Pixels,
        local_zone: Option<&jiff::tz::TimeZone>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        crate::scroll_frame(("lookup-results-frame", cx.entity_id()), &self.scroll)
            .on_prepaint(self.body_height.measure())
            .child(
                crate::scroll_body(
                    ("lookup-results", cx.entity_id()),
                    &self.scroll,
                    &self.focus,
                    cx,
                )
                .flex()
                .flex_col()
                .gap_2()
                .pl_2()
                .pr_4()
                .when(self.cards.is_empty() && self.pending.is_none(), |body| {
                    body.child("Enter a job ID to search.")
                })
                .children(self.cards.iter().map(|card| {
                    self.render_job(
                        card,
                        self.body_height.preview_cap(preview_height),
                        local_zone,
                        cx,
                    )
                })),
            )
    }
}

impl Render for JobLookup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.form(cx)
    }
}

fn parse_job_id(input: &str) -> Option<u64> {
    let digits = input.trim();
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok().filter(|id| *id != 0)
}

#[cfg(test)]
mod tests {
    use super::parse_job_id;

    fn job(id: u64, tube: &str) -> super::JobDetails {
        super::JobDetails {
            stats: mamenoki::JobStatistics {
                id,
                tube: tube.into(),
                state: "ready".into(),
                priority: 1024,
                age: 0,
                delay: 0,
                time_to_run: 60,
                time_left: 60,
                file: 0,
                reserves: 0,
                timeouts: 0,
                releases: 0,
                buries: 0,
                kicks: 0,
            },
            payload: super::preview::Payload::new(Vec::new()),
        }
    }

    #[test]
    fn lookup_deduplicates_and_updates_cards_in_place() {
        let mut cards = Vec::new();
        assert!(super::upsert_card(
            &mut cards,
            job(1, "alpha"),
            String::new()
        ));
        assert!(super::upsert_card(
            &mut cards,
            job(2, "bravo"),
            String::new()
        ));
        assert!(!super::upsert_card(
            &mut cards,
            job(1, "alpha"),
            "Refreshed".into()
        ));
        assert_eq!(
            cards
                .iter()
                .map(|card| card.job.stats.id)
                .collect::<Vec<_>>(),
            [2, 1]
        );
        assert_eq!(cards[1].status, "Refreshed");
    }

    #[test]
    fn peek_promotes_an_existing_card_and_preserves_its_details_state() {
        let mut cards = Vec::new();
        super::promote_peeked_card(&mut cards, job(1, "alpha"));
        super::promote_peeked_card(&mut cards, job(2, "bravo"));
        super::promote_peeked_card(&mut cards, job(3, "charlie"));
        cards[2].details_open = true;
        let mut updated = job(1, "alpha");
        updated.stats.priority = 42;

        super::promote_peeked_card(&mut cards, updated);

        assert_eq!(
            cards
                .iter()
                .map(|card| card.job.stats.id)
                .collect::<Vec<_>>(),
            [1, 3, 2]
        );
        assert_eq!(cards[0].job.stats.priority, 42);
        assert!(cards[0].details_open);
        assert!(cards[0].peeked);
    }

    #[test]
    fn switching_views_during_a_pending_lookup_cancels_only_the_reveal() {
        let mut reveal = super::PendingReveal::default();
        reveal.begin();
        reveal.leave_view();
        let mut cards = Vec::new();
        assert!(super::upsert_card(
            &mut cards,
            job(3, "alpha"),
            String::new()
        ));
        assert!(!reveal.complete());
        assert_eq!(cards[0].job.stats.id, 3);
        reveal.begin();
        assert!(reveal.complete());
        assert!(!reveal.complete());
    }

    #[test]
    fn parses_positive_job_ids_in_the_protocol_range() {
        assert_eq!(parse_job_id("  42\n"), Some(42));
        assert_eq!(parse_job_id("18446744073709551615"), Some(u64::MAX));
        for invalid in [
            "",
            "0",
            "+1",
            "-1",
            "1 2",
            "1e3",
            "١",
            "18446744073709551616",
        ] {
            assert_eq!(parse_job_id(invalid), None, "{invalid}");
        }
    }
}
