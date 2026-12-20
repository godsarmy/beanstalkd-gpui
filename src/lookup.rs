use std::time::SystemTime;

use gpui_kit::{
    base::{Disableable, ElementExt, StyledExt},
    component::{
        ActiveTheme,
        button::ButtonVariants,
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    button,
    jobs::JobsChanged,
    preview,
    server::{self, JobDetails},
};

#[derive(Clone, Copy)]
enum Action {
    Delete,
    Delay(u32),
    MakeReady,
}

impl Action {
    fn run(self, address: &str, id: u64, tube: &str) -> Result<String, String> {
        match self {
            Self::Delete => server::delete_queued(address, tube, id),
            Self::Delay(seconds) => server::delay_job(address, id, seconds),
            Self::MakeReady => server::make_ready(address, id),
        }
    }

    fn pending(self) -> &'static str {
        match self {
            Self::Delete => "Deleting job…",
            Self::Delay(_) => "Delaying job…",
            Self::MakeReady => "Making job ready…",
        }
    }
}

#[derive(Default)]
enum ActionPanel {
    #[default]
    Closed,
    Menu,
    Delay(Entity<InputState>),
}

struct JobCard {
    job: JobDetails,
    viewer: preview::Viewer,
    inspected: SystemTime,
    panel: ActionPanel,
    status: String,
}

fn upsert_card(cards: &mut Vec<JobCard>, job: JobDetails, status: String) -> bool {
    let inspected = SystemTime::now();
    if let Some(card) = cards
        .iter_mut()
        .find(|card| card.job.stats.id == job.stats.id)
    {
        card.job = job;
        card.inspected = inspected;
        card.status = status;
        false
    } else {
        cards.insert(
            0,
            JobCard {
                job,
                viewer: preview::Viewer::default(),
                inspected,
                panel: ActionPanel::Closed,
                status,
            },
        );
        true
    }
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
    input: Entity<InputState>,
    cards: Vec<JobCard>,
    status: String,
    write_status: Option<String>,
    pending: Option<(u64, Option<Action>)>,
    task: Option<Task<()>>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    body_height: preview::BodyHeight,
    reveal_on_completion: PendingReveal,
    _input_subscription: Subscription,
}

impl JobLookup {
    pub fn new(address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find job by ID"));
        let subscription = cx.subscribe(&input, |lookup, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => lookup.submit(cx),
            InputEvent::Change if lookup.pending.is_none() => {
                lookup.status.clear();
                cx.notify();
            }
            _ => {}
        });

        Self {
            address,
            input,
            cards: Vec::new(),
            status: String::new(),
            write_status: None,
            pending: None,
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

    fn card_mut(&mut self, id: u64) -> Option<&mut JobCard> {
        self.cards.iter_mut().find(|card| card.job.stats.id == id)
    }

    fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        match self.pending {
            Some((pending, Some(_))) if pending == id => return,
            Some((pending, None)) if pending == id => {
                self.task = None;
                self.pending = None;
                self.reveal_on_completion.leave_view();
                self.status.clear();
            }
            _ => {}
        }
        self.remove_card(id);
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
        if self.pending.is_some() {
            return;
        }
        let Some(id) = parse_job_id(&self.input.read(cx).value()) else {
            self.status = "Enter a positive job ID using digits only.".into();
            cx.notify();
            return;
        };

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
                    lookup.pending.is_none()
                        && lookup.cards.iter().any(|card| {
                            card.job.stats.id == id
                                && card.job.stats.tube == target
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
        let ActionPanel::Delay(input) = &card.panel else {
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
        if self.pending.is_some() {
            return;
        }
        let target_tube = self
            .card_mut(id)
            .map(|card| card.job.stats.tube.clone())
            .unwrap_or_default();
        self.pending = Some((id, action));
        self.status = if action.is_none() {
            format!("Looking up job #{id}…")
        } else {
            String::new()
        };
        if let Some(card) = self.card_mut(id) {
            card.panel = ActionPanel::Closed;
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
                let deleted = matches!(action, Some(Action::Delete))
                    && outcome.as_ref().is_some_and(Result::is_ok);
                if let Some(outcome) = outcome {
                    lookup.write_status = Some(match outcome {
                        Ok(message) | Err(message) => message,
                    });
                }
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
                        lookup.status.clear();
                    }
                    Ok(None) => {
                        lookup.remove_card(id);
                        lookup.status = if deleted {
                            String::new()
                        } else {
                            format!("Job #{id} was not found.")
                        };
                    }
                    Err(error) => {
                        let status = format!("Could not read job #{id}. {error}");
                        if let Some(card) = lookup.card_mut(id) {
                            card.status =
                                format!("{status} Showing the last successful inspection.");
                            lookup.status.clear();
                        } else {
                            lookup.status = status;
                        }
                    }
                }
                if action.is_some() {
                    cx.emit(JobsChanged);
                }
                cx.notify();
            });
        }));
    }

    fn set_panel(&mut self, id: u64, panel: ActionPanel, cx: &mut Context<Self>) {
        if let Some(card) = self.card_mut(id) {
            card.panel = panel;
            card.status.clear();
            cx.notify();
        }
    }

    fn render_job(
        &self,
        card: &JobCard,
        preview_height: Pixels,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let job = &card.job;
        let stats = &job.stats;
        let id = stats.id;
        let busy = self.pending.is_some();
        let theme = cx.theme();
        let border = theme.border;
        let muted = theme.muted_foreground;
        let state = match stats.state.as_str() {
            "ready" => "Ready",
            "delayed" => "Delayed",
            "reserved" => "Reserved",
            "buried" => "Buried",
            other => other,
        };
        let queued = matches!(stats.state.as_str(), "ready" | "delayed" | "buried");
        let time_left = match stats.state.as_str() {
            "delayed" => Some(("Delay remaining", format!("{} s", stats.time_left))),
            "reserved" => Some(("Reservation remaining", format!("{} s", stats.time_left))),
            _ => None,
        };
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                button("lookup-refresh")
                    .label("Refresh job")
                    .disabled(busy)
                    .on_click(cx.listener(move |lookup, _, _, cx| lookup.request(id, None, cx))),
            )
            .when(queued, |row| {
                row.child(
                    button("lookup-actions")
                        .label("Actions")
                        .disabled(busy)
                        .on_click(cx.listener(move |lookup, _, _, cx| {
                            if let Some(card) = lookup.card_mut(id) {
                                let panel = if matches!(card.panel, ActionPanel::Closed) {
                                    ActionPanel::Menu
                                } else {
                                    ActionPanel::Closed
                                };
                                lookup.set_panel(id, panel, cx);
                            }
                        })),
                )
            })
            .child(
                button("lookup-dismiss")
                    .label("Dismiss")
                    .tooltip("Dismiss job from lookup")
                    .accessibility_label(format!("Dismiss job #{id}"))
                    .disabled(matches!(self.pending, Some((pending, Some(_))) if pending == id))
                    .on_click(cx.listener(move |lookup, _, window, cx| {
                        lookup.dismiss(id, cx);
                        lookup.focus.focus(window, cx);
                    })),
            );

        div()
            .id(("lookup-card", id))
            .flex_shrink_0()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_semibold()
                                            .child(format!("Job #{}", stats.id)),
                                    )
                                    .child(
                                        div()
                                            .rounded_md()
                                            .border_1()
                                            .border_color(border)
                                            .px_2()
                                            .text_sm()
                                            .child(state.to_owned()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().font_semibold().child("Tube"))
                                    .child(div().text_sm().child(stats.tube.clone())),
                            ),
                    )
                    .child(actions),
            )
            .when(
                queued && !matches!(card.panel, ActionPanel::Closed),
                |view| view.child(self.render_actions(card, cx)),
            )
            .when(!card.status.is_empty(), |view| {
                view.child(div().text_sm().child(card.status.clone()))
            })
            .child(
                div()
                    .text_sm()
                    .child(crate::observation_age(card.inspected, "Inspected")),
            )
            .child(
                card.viewer
                    .render(("lookup-payload", id), &job.payload, preview_height, cx),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_4()
                    .child(metric("Priority", stats.priority.to_string(), muted))
                    .child(metric("Age", format!("{} s", stats.age), muted))
                    .children(time_left.map(|(name, value)| metric(name, value, muted)))
                    .children([
                        metric("Time to run", format!("{} s", stats.time_to_run), muted),
                        metric("Reserves", stats.reserves.to_string(), muted),
                        metric("Releases", stats.releases.to_string(), muted),
                        metric("Timeouts", stats.timeouts.to_string(), muted),
                        metric("Buries", stats.buries.to_string(), muted),
                        metric("Kicks", stats.kicks.to_string(), muted),
                    ]),
            )
    }

    fn render_actions(&self, card: &JobCard, cx: &mut Context<Self>) -> Div {
        let job = &card.job;
        let id = job.stats.id;
        let busy = self.pending.is_some();
        let row = div().flex().flex_wrap().items_end().gap_2();
        let back = || {
            button("lookup-action-back").label("Back").on_click(
                cx.listener(move |lookup, _, _, cx| lookup.set_panel(id, ActionPanel::Menu, cx)),
            )
        };
        match &card.panel {
            ActionPanel::Closed => div(),
            ActionPanel::Menu => row
                .when(job.stats.state == "ready", |row| {
                    row.child(
                        button("lookup-delay")
                            .flex_shrink_0()
                            .label("Delay job")
                            .on_click(cx.listener(move |lookup, _, window, cx| {
                                let input =
                                    cx.new(|cx| InputState::new(window, cx).placeholder("Seconds"));
                                lookup.set_panel(id, ActionPanel::Delay(input), cx);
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
                .child(
                    button("lookup-delete")
                        .flex_shrink_0()
                        .label("Delete job")
                        .disabled(busy)
                        .on_click(cx.listener(move |lookup, _, window, cx| {
                            lookup.confirm_delete(id, window, cx)
                        })),
                ),
            ActionPanel::Delay(input) => row
                .child(
                    div()
                        .w(px(145.))
                        .text_sm()
                        .child("Delay (seconds)")
                        .child(Input::new(input)),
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

fn metric(label: &'static str, value: String, muted: Hsla) -> Div {
    div()
        .min_w(px(88.))
        .flex()
        .flex_col()
        .gap_1()
        .text_sm()
        .child(div().text_color(muted).child(label))
        .child(div().font_semibold().child(value))
}

impl EventEmitter<JobsChanged> for JobLookup {}

impl JobLookup {
    pub fn write_status(&self) -> Option<&str> {
        self.write_status.as_deref()
    }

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
                            .disabled(self.pending.is_some())
                            .on_click(cx.listener(|lookup, _, window, cx| {
                                lookup.submit(cx);
                                lookup.input.read(cx).focus_handle(cx).focus(window, cx);
                            })),
                    ),
            )
            .children(
                self.write_status
                    .as_ref()
                    .map(|message| div().text_sm().truncate().child(message.clone())),
            )
            .when(!self.status.is_empty(), |view| {
                view.child(div().text_sm().child(self.status.clone()))
            })
    }

    pub fn results(&self, preview_height: Pixels, cx: &mut Context<Self>) -> Stateful<Div> {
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
                    body.child("Enter a job ID to search this server.")
                })
                .children(self.cards.iter().map(|card| {
                    self.render_job(card, self.body_height.preview_cap(preview_height), cx)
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
