use gpui_kit::{
    base::{Disableable, StyledExt},
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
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
    fn run(self, address: &str, id: u64) -> Result<String, String> {
        match self {
            Self::Delete => server::cancel(address, id).map(|_| format!("Deleted job #{id}.")),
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
    Delete,
    Delay(Entity<InputState>),
}

struct JobCard {
    job: JobDetails,
    pretty_payload: Option<String>,
    raw: bool,
    panel: ActionPanel,
    status: String,
}

pub struct JobLookup {
    address: String,
    input: Entity<InputState>,
    cards: Vec<JobCard>,
    status: String,
    pending: Option<(u64, Option<Action>)>,
    task: Option<Task<()>>,
    _input_subscription: Subscription,
}

impl JobLookup {
    pub fn new(address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Job ID"));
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
            pending: None,
            task: None,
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
            }
            _ => {}
        }
        self.cards.retain(|card| card.job.stats.id != id);
        cx.notify();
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

        self.request(id, None, cx);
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

    fn request(&mut self, id: u64, action: Option<Action>, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.pending = Some((id, action));
        self.status.clear();
        if let Some(card) = self.card_mut(id) {
            card.panel = ActionPanel::Closed;
            card.status = action.map_or("Refreshing job…", Action::pending).into();
        } else {
            self.status = format!("Looking up job #{id}…");
        }
        cx.notify();

        let address = self.address.clone();
        let work = cx.background_spawn(async move {
            let status = action.map(|action| match action.run(&address, id) {
                Ok(message) => message,
                Err(error) => error,
            });
            let result = server::lookup_job(&address, id).map(|job| {
                job.map(|job| {
                    let pretty = serde_json::from_str::<serde_json::Value>(&job.payload)
                        .ok()
                        .and_then(|value| serde_json::to_string_pretty(&value).ok());
                    (job, pretty)
                })
            });
            (status, result)
        });
        self.task = Some(cx.spawn(async move |lookup, cx| {
            let (status, result) = work.await;
            let _ = lookup.update(cx, |lookup, cx| {
                lookup.pending = None;
                let mut status = status.unwrap_or_default();
                match result {
                    Ok(Some((job, pretty_payload))) => {
                        if let Some(card) = lookup.card_mut(id) {
                            card.job = job;
                            card.pretty_payload = pretty_payload;
                            card.status = status;
                        } else {
                            lookup.cards.insert(
                                0,
                                JobCard {
                                    job,
                                    pretty_payload,
                                    raw: false,
                                    panel: ActionPanel::Closed,
                                    status,
                                },
                            );
                        }
                        lookup.status.clear();
                    }
                    Ok(None) => {
                        lookup.cards.retain(|card| card.job.stats.id != id);
                        if !matches!(action, Some(Action::Delete)) || status.is_empty() {
                            if !status.is_empty() {
                                status.push(' ');
                            }
                            status.push_str(&format!("Job #{id} was not found."));
                        }
                        lookup.status = status;
                    }
                    Err(error) => {
                        if !status.is_empty() {
                            status.push(' ');
                        }
                        status.push_str(&format!("Could not read job #{id}. {error}"));
                        if let Some(card) = lookup.card_mut(id) {
                            card.status = status;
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

    fn render_job(&self, card: &JobCard, cx: &mut Context<Self>) -> Stateful<Div> {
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
        let formatted = card.pretty_payload.as_deref().filter(|_| !card.raw);
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                Button::new("lookup-refresh")
                    .label("Refresh")
                    .disabled(busy)
                    .on_click(cx.listener(move |lookup, _, _, cx| lookup.request(id, None, cx))),
            )
            .when(queued, |row| {
                row.child(
                    Button::new("lookup-actions")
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
                Button::new("lookup-dismiss")
                    .label("×")
                    .tooltip("Dismiss job from lookup")
                    .disabled(matches!(self.pending, Some((pending, Some(_))) if pending == id))
                    .on_click(cx.listener(move |lookup, _, _, cx| lookup.dismiss(id, cx))),
            );

        div()
            .id(("lookup-card", id))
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
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().font_semibold().child("Payload"))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .when(card.pretty_payload.is_some(), |row| {
                                        row.child(
                                            Button::new("lookup-raw")
                                                .label(if card.raw {
                                                    "Formatted JSON"
                                                } else {
                                                    "Raw"
                                                })
                                                .on_click(cx.listener(move |lookup, _, _, cx| {
                                                    if let Some(card) = lookup.card_mut(id) {
                                                        card.raw = !card.raw;
                                                        cx.notify();
                                                    }
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("lookup-copy").label("Copy payload").on_click(
                                            cx.listener(move |lookup, _, _, cx| {
                                                let busy = lookup
                                                    .pending
                                                    .is_some_and(|(pending, _)| pending == id);
                                                if let Some(card) = lookup.card_mut(id) {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            card.job.payload.clone(),
                                                        ),
                                                    );
                                                    if !busy {
                                                        card.status = "Payload copied.".into();
                                                    }
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        preview::payload_body(
                            "lookup-payload",
                            formatted.unwrap_or(&job.payload),
                            cx,
                        )
                        .font_family("Menlo"),
                    ),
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
            Button::new("lookup-action-back").label("Back").on_click(
                cx.listener(move |lookup, _, _, cx| lookup.set_panel(id, ActionPanel::Menu, cx)),
            )
        };
        match &card.panel {
            ActionPanel::Closed => div(),
            ActionPanel::Menu => row
                .when(job.stats.state == "ready", |row| {
                    row.child(Button::new("lookup-delay").label("Delay job…").on_click(
                        cx.listener(move |lookup, _, window, cx| {
                            let input =
                                cx.new(|cx| InputState::new(window, cx).placeholder("Seconds"));
                            lookup.set_panel(id, ActionPanel::Delay(input), cx);
                        }),
                    ))
                })
                .when(
                    matches!(job.stats.state.as_str(), "delayed" | "buried"),
                    |row| {
                        row.child(
                            Button::new("lookup-ready")
                                .label("Make ready")
                                .disabled(busy)
                                .on_click(cx.listener(move |lookup, _, _, cx| {
                                    lookup.request(id, Some(Action::MakeReady), cx)
                                })),
                        )
                    },
                )
                .child(
                    Button::new("lookup-delete")
                        .label("Delete job…")
                        .on_click(cx.listener(move |lookup, _, _, cx| {
                            lookup.set_panel(id, ActionPanel::Delete, cx)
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
                    Button::new("lookup-confirm-delay")
                        .primary()
                        .label("Delay job")
                        .disabled(busy)
                        .on_click(cx.listener(move |lookup, _, _, cx| lookup.apply_delay(id, cx))),
                )
                .child(back()),
            ActionPanel::Delete => row
                .child(format!(
                    "Delete job #{} from {}?",
                    job.stats.id, job.stats.tube
                ))
                .child(
                    Button::new("lookup-confirm-delete")
                        .danger()
                        .label("Delete job")
                        .disabled(busy)
                        .on_click(cx.listener(move |lookup, _, _, cx| {
                            lookup.request(id, Some(Action::Delete), cx)
                        })),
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

impl Render for JobLookup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .pt_5()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().font_semibold().child("Job lookup"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(220.)).child(Input::new(&self.input)))
                    .child(
                        Button::new("lookup-job")
                            .primary()
                            .label("Look Up")
                            .disabled(self.pending.is_some())
                            .on_click(cx.listener(|lookup, _, _, cx| lookup.submit(cx))),
                    ),
            )
            .when(!self.status.is_empty(), |view| {
                view.child(div().text_sm().child(self.status.clone()))
            })
            .children(self.cards.iter().map(|card| self.render_job(card, cx)))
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
