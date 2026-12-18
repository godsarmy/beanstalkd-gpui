use gpui_kit::{
    base::{Disableable, StyledExt},
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    *,
};

use crate::{
    jobs::JobsChanged,
    preview,
    server::{self, JobDetails},
};

enum LookupState {
    Idle,
    InvalidId,
    Loading(u64),
    Canceling(u64),
    Canceled(String),
    CancelFailed(u64, String),
    Finished(u64, Result<Option<JobDetails>, String>),
}

pub struct JobLookup {
    address: String,
    input: Entity<InputState>,
    state: LookupState,
    task: Option<Task<()>>,
    confirming: bool,
    _input_subscription: Subscription,
}

impl JobLookup {
    pub fn new(address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Job ID"));
        let subscription = cx.subscribe(&input, |lookup, _, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => lookup.submit(cx),
            InputEvent::Change => {
                if matches!(lookup.state, LookupState::Canceling(_)) {
                    return;
                }
                lookup.task = None;
                lookup.confirming = false;
                lookup.state = LookupState::Idle;
                cx.notify();
            }
            _ => {}
        });

        Self {
            address,
            input,
            state: LookupState::Idle,
            task: None,
            confirming: false,
            _input_subscription: subscription,
        }
    }

    pub fn switch_connection(&mut self, address: &str, cx: &mut Context<Self>) {
        self.address = address.to_string();
        self.task = None;
        self.confirming = false;
        self.state = LookupState::Idle;
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.state,
            LookupState::Loading(_) | LookupState::Canceling(_)
        ) {
            return;
        }
        let Some(id) = parse_job_id(&self.input.read(cx).value()) else {
            self.state = LookupState::InvalidId;
            cx.notify();
            return;
        };

        self.confirming = false;
        self.state = LookupState::Loading(id);
        cx.notify();

        let address = self.address.clone();
        let fetch = cx.background_spawn(async move { server::lookup_job(&address, id) });
        self.task = Some(cx.spawn(async move |lookup, cx| {
            let result = fetch.await;
            let _ = lookup.update(cx, |lookup, cx| {
                lookup.state = LookupState::Finished(id, result);
                cx.notify();
            });
        }));
    }

    fn cancel_job(&mut self, cx: &mut Context<Self>) {
        let LookupState::Finished(id, Ok(Some(_))) = self.state else {
            return;
        };
        self.confirming = false;
        self.state = LookupState::Canceling(id);
        cx.notify();
        let address = self.address.clone();
        let work = cx.background_spawn(async move { server::cancel(&address, id) });
        self.task = Some(cx.spawn(async move |lookup, cx| {
            let result = work.await;
            let _ = lookup.update(cx, |lookup, cx| {
                lookup.state = match result {
                    Ok(message) => LookupState::Canceled(message),
                    Err(error) => LookupState::CancelFailed(id, error),
                };
                cx.emit(JobsChanged);
                cx.notify();
            });
        }));
    }
}

impl EventEmitter<JobsChanged> for JobLookup {}

impl Render for JobLookup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let form = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_5()
            .border_b_1()
            .border_color(border)
            .child(div().font_semibold().child("Job lookup"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div().w(px(220.)).child(
                            Input::new(&self.input)
                                .disabled(matches!(self.state, LookupState::Canceling(_))),
                        ),
                    )
                    .child(
                        Button::new("lookup-job")
                            .primary()
                            .label("Look Up")
                            .disabled(matches!(
                                self.state,
                                LookupState::Loading(_) | LookupState::Canceling(_)
                            ))
                            .on_click(cx.listener(|lookup, _, _, cx| lookup.submit(cx))),
                    ),
            );

        match &self.state {
            LookupState::Idle => form,
            LookupState::InvalidId => form.child("Enter a positive job ID using digits only."),
            LookupState::Canceled(message) => form.child(message.clone()),
            LookupState::CancelFailed(id, error) => {
                form.child(format!("Could not cancel job #{id}. {error}"))
            }
            LookupState::Canceling(id) => form.child(format!("Canceling job #{id}…")),
            LookupState::Loading(id) => form.child(format!("Looking up job #{id}…")),
            LookupState::Finished(id, Ok(None)) => form.child(format!("Job #{id} was not found.")),
            LookupState::Finished(id, Err(error)) => {
                form.child(format!("Could not look up job #{id}. {error}"))
            }
            LookupState::Finished(_, Ok(Some(job))) => form
                .child(
                    div()
                        .font_semibold()
                        .child(format!("Job #{}", job.stats.id)),
                )
                .child(div().flex().flex_wrap().gap_4().text_sm().children([
                    format!("Tube: {}", job.stats.tube),
                    format!("State: {}", job.stats.state),
                    format!("Priority: {}", job.stats.priority),
                ]))
                .child(preview::payload_panel("lookup-payload", &job.payload, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("cancel-looked-up")
                                .label("Cancel Message")
                                .on_click(cx.listener(|lookup, _, _, cx| {
                                    lookup.confirming = true;
                                    cx.notify();
                                })),
                        )
                        .children(self.confirming.then(|| {
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(format!(
                                    "Delete job #{} from {}?",
                                    job.stats.id, job.stats.tube
                                ))
                                .child(
                                    Button::new("confirm-lookup-delete")
                                        .danger()
                                        .label("Delete")
                                        .on_click(
                                            cx.listener(|lookup, _, _, cx| lookup.cancel_job(cx)),
                                        ),
                                )
                                .child(Button::new("keep-looked-up").label("Keep").on_click(
                                    cx.listener(|lookup, _, _, cx| {
                                        lookup.confirming = false;
                                        cx.notify();
                                    }),
                                ))
                        })),
                ),
        }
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
