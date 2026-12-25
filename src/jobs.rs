use std::time::Instant;

use gpui_kit::{
    base::{Disableable, StyledExt},
    component::{
        ActiveTheme, WindowExt,
        button::ButtonVariants,
        dialog::DialogId,
        input::{Input, InputState, Textarea, TextareaState},
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    ActivityResult, button, preview,
    server::{self, Reservation, SendOptions},
};

pub struct JobsChanged;
type SendCallback = Box<dyn Fn(&mut App, bool, String)>;

pub fn confirm(
    window: &mut Window,
    cx: &mut App,
    title: &'static str,
    message: String,
    danger: bool,
    valid: impl Fn(&App) -> bool + 'static,
    apply: impl Fn(&mut App) + 'static,
) {
    let apply = std::rc::Rc::new(apply);
    let valid = std::rc::Rc::new(valid);
    let cancel_focus = cx.focus_handle();
    let initial_focus = cancel_focus.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let apply = apply.clone();
        let enabled = valid(cx);
        let valid = valid.clone();
        dialog
            .title(title)
            .width((window.viewport_size().width - px(24.)).min(px(480.)))
            .centered()
            .close_button(false)
            .overlay_closable(false)
            .child(
                div()
                    .id("confirmation-body")
                    .max_h(window.viewport_size().height - px(155.))
                    .overflow_y_scroll()
                    .child(message.clone()),
            )
            .footer(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .on_key_down(|event, window, cx| {
                        if event.keystroke.key == "escape" {
                            window.close_dialog(cx);
                            cx.stop_propagation();
                        }
                    })
                    .child(
                        button("cancel-confirmation")
                            .label("Cancel")
                            .track_focus(&cancel_focus)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        button("apply-confirmation")
                            .label(title)
                            .disabled(!enabled)
                            .when(danger, |button| button.danger())
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                if valid(cx) {
                                    apply(cx);
                                }
                            }),
                    ),
            )
    });
    window.on_next_frame(move |window, cx| initial_focus.focus(window, cx));
}

pub fn confirm_delete(
    window: &mut Window,
    cx: &mut App,
    address: &str,
    tube: &str,
    id: u64,
    valid: impl Fn(&App) -> bool + 'static,
    apply: impl Fn(&mut App) + 'static,
) {
    confirm(
        window,
        cx,
        "Delete job",
        format!("Delete job #{id} from {tube} on {address}? Deletion is permanent."),
        true,
        valid,
        apply,
    );
}

pub fn manage_reservation(worker: &Entity<Worker>, window: &mut Window, cx: &mut App) {
    let release_focus = worker.read(cx).release_focus.clone();
    let worker = worker.downgrade();
    window.open_dialog(cx, move |dialog, window, _| {
        dialog
            .title("Manage reservation")
            .centered()
            .width((window.viewport_size().width - px(24.)).min(px(560.)))
            .close_button(false)
            .overlay_closable(false)
            .child(
                div()
                    .id("reservation-body")
                    .max_h(window.viewport_size().height - px(155.))
                    .overflow_y_scroll()
                    .children(worker.upgrade()),
            )
            .footer(
                div().flex().justify_end().child(
                    button("close-reservation")
                        .label("Close")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
    window.on_next_frame(move |window, cx| release_focus.focus(window, cx));
}

pub fn open_composer(
    address: String,
    tube: String,
    window: &mut Window,
    cx: &mut App,
    on_change: impl Fn(&mut App, bool, String) + 'static,
) {
    let composer = cx.new(|cx| Composer {
        address,
        tube: field(&tube, window, cx),
        payload: cx.new(|cx| {
            let rows = if window.viewport_size().height < px(440.) {
                2
            } else {
                4
            };
            TextareaState::new(window, cx).rows(rows)
        }),
        priority: field("1024", window, cx),
        delay: field("0", window, cx),
        ttr: field("60", window, cx),
        error: None,
        scroll: ScrollHandle::new(),
        dialog_id: None,
        busy: false,
        task: None,
        on_change: Box::new(on_change),
    });
    let view = composer.clone();
    let id = window.open_dialog(cx, move |dialog, window, _| {
        dialog
            .title("Send job")
            .centered()
            .width((window.viewport_size().width - px(24.)).min(px(480.)))
            .close_button(false)
            .keyboard(false)
            .overlay_closable(false)
            .child(view.clone())
    });
    composer.update(cx, |composer, _| composer.dialog_id = Some(id));
}

fn field(value: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()))
}

struct Composer {
    address: String,
    tube: Entity<InputState>,
    payload: Entity<TextareaState>,
    priority: Entity<InputState>,
    delay: Entity<InputState>,
    ttr: Entity<InputState>,
    error: Option<String>,
    dialog_id: Option<DialogId>,
    busy: bool,
    task: Option<Task<()>>,
    on_change: SendCallback,
    scroll: ScrollHandle,
}

impl Composer {
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let tube = self.tube.read(cx).value().trim().to_string();
        if !server::valid_tube_name(&tube) {
            self.invalid(
                "Enter a valid tube name (1–200 protocol characters).",
                self.tube.clone(),
                1,
                window,
                cx,
            );
            return;
        }
        let [priority, delay, ttr] = [&self.priority, &self.delay, &self.ttr]
            .map(|field| field.read(cx).value().trim().parse::<u32>().ok());
        let (Some(priority), Some(delay), Some(time_to_run @ 1..)) = (priority, delay, ttr) else {
            let (field, message) = if priority.is_none() {
                (&self.priority, "Enter a priority from 0 to 4,294,967,295.")
            } else if delay.is_none() {
                (
                    &self.delay,
                    "Enter a delay from 0 to 4,294,967,295 seconds.",
                )
            } else {
                (
                    &self.ttr,
                    "Enter a time to run from 1 to 4,294,967,295 seconds.",
                )
            };
            self.invalid(message, field.clone(), 3, window, cx);
            return;
        };
        let payload = self.payload.read(cx).value().to_string();
        let address = self.address.clone();
        self.busy = true;
        self.error = None;
        cx.notify();
        let target = format!("{tube} on {address}");
        let work = cx.background_spawn(async move {
            server::send(
                &address,
                &tube,
                payload,
                SendOptions {
                    priority,
                    delay,
                    time_to_run,
                },
            )
        });
        self.task = Some(cx.spawn_in(window, async move |composer, cx| {
            let result = work.await;
            let _ = composer.update_in(cx, |composer, window, cx| match result {
                Ok(message) => {
                    (composer.on_change)(cx, true, message);
                    if let Some(id) = composer.dialog_id {
                        window.close_dialog_by_id(id, cx);
                    }
                }
                Err(error) => {
                    composer.busy = false;
                    let status = format!("{error} Target: {target}.");
                    (composer.on_change)(cx, false, status.clone());
                    composer.error = Some(status);
                    composer.scroll.scroll_to_bottom();
                    cx.notify();
                }
            });
        }));
    }
    fn invalid(
        &mut self,
        message: &str,
        field: Entity<InputState>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = Some(message.to_owned());
        self.scroll.scroll_to_item(index);
        field.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let error_color = cx.theme().danger;
        let form = div()
            .id("composer-body")
            .flex()
            .flex_col()
            .gap_2()
            .pr_3()
            .max_h(
                window.viewport_size().height - px(if self.error.is_some() { 200. } else { 155. }),
            )
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(muted)
                    .child(self.address.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .child("Tube")
                    .child(Input::new(&self.tube).disabled(self.busy)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .child("Payload")
                    .child(Textarea::new(&self.payload).disabled(self.busy)),
            )
            .child(
                div().flex().flex_shrink_0().gap_2().children(
                    [
                        ("Priority", &self.priority),
                        ("Delay (s)", &self.delay),
                        ("Time to run (s)", &self.ttr),
                    ]
                    .map(|(label, field)| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(label)
                            .child(Input::new(field).disabled(self.busy))
                    }),
                ),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .relative()
                    .vertical_scrollbar(&self.scroll)
                    .child(form),
            )
            .children(self.error.as_ref().map(|error| {
                div()
                    .id("send-error")
                    .max_h(px(42.))
                    .overflow_y_scroll()
                    .text_sm()
                    .text_color(error_color)
                    .child(error.clone())
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("close-composer")
                            .label("Close")
                            .disabled(self.busy)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        button("send-job")
                            .primary()
                            .label(if self.busy { "Sending…" } else { "Send job" })
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|composer, _, window, cx| composer.send(window, cx)),
                            ),
                    ),
            )
    }
}

enum WorkerResult {
    Consumed(Box<Reservation>),
    Message(String),
}

enum ReservationAction {
    Release,
    Defer,
    Bury,
    Delete,
}

pub struct ReservationSummary<'a> {
    pub id: u64,
    pub tube: &'a str,
    pub seconds: u64,
}

pub struct Worker {
    address: String,
    tube: Option<String>,
    delay: Entity<InputState>,
    release_focus: FocusHandle,
    reservation: Option<Box<Reservation>>,
    busy: bool,
    status: Option<String>,
    task: Option<Task<()>>,
    expiry_task: Option<Task<()>>,
    viewer: preview::Viewer,
}

impl EventEmitter<JobsChanged> for Worker {}
impl EventEmitter<ActivityResult> for Worker {}

impl Worker {
    pub fn new(address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            address,
            tube: None,
            delay: field("30", window, cx),
            release_focus: cx.focus_handle(),
            reservation: None,
            busy: false,
            status: None,
            task: None,
            expiry_task: None,
            viewer: preview::Viewer::default(),
        }
    }

    pub fn close_warning(&self) -> Option<&'static str> {
        if self.busy {
            Some("A message action is still running. It may finish on the server after closing.")
        } else if self.reservation.is_some() {
            Some("Closing releases the reservation and returns its message to the queue.")
        } else {
            None
        }
    }

    pub fn status(&self) -> Option<String> {
        if self.busy {
            Some(self.tube.as_ref().map_or_else(
                || "Working…".into(),
                |tube| format!("Reserving the next ready job in {tube}…"),
            ))
        } else {
            self.status.clone()
        }
    }

    pub fn general_status(&self) -> Option<String> {
        self.tube.is_none().then(|| self.status()).flatten()
    }

    pub fn reservation_status(&self, tube: &str) -> Option<String> {
        (self.tube.as_deref() == Some(tube))
            .then(|| self.status())
            .flatten()
    }

    pub fn clear_reservation_status(&mut self, tube: &str) {
        if !self.busy && self.tube.as_deref() == Some(tube) {
            self.tube = None;
            self.status = None;
        }
    }

    pub fn reserved_job_id(&self) -> Option<u64> {
        self.reservation
            .as_ref()
            .map(|reservation| reservation.job.id)
    }

    pub fn summary(&self) -> Option<ReservationSummary<'_>> {
        let reservation = self.reservation.as_ref()?;
        let remaining = reservation
            .expires_at
            .saturating_duration_since(Instant::now());
        Some(ReservationSummary {
            id: reservation.job.id,
            tube: &reservation.tube,
            seconds: remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0),
        })
    }

    pub fn can_consume(&self) -> bool {
        !self.busy && self.reservation.is_none()
    }

    pub fn consume(&mut self, tube: String, cx: &mut Context<Self>) {
        if !self.can_consume() {
            return;
        }
        self.tube = Some(tube.clone());
        let address = self.address.clone();
        let target = format!("{tube} on {address}");
        self.start(cx, move || {
            server::consume(&address, tube.clone())
                .map(|result| match result {
                    Some(reservation) => WorkerResult::Consumed(Box::new(reservation)),
                    None if server::tube_is_paused(&address, &tube) => WorkerResult::Message(
                        format!("No job could be reserved from {tube} because it was paused."),
                    ),
                    None => WorkerResult::Message(format!("No job could be reserved from {tube}.")),
                })
                .map_err(|error| format!("{error} Reservation target: {target}."))
        });
    }

    fn confirm_delete(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reservation) = self.reservation.as_ref() else {
            return;
        };
        let deadline = reservation.expires_at;
        let worker = cx.weak_entity();
        let target = worker.clone();
        confirm_delete(
            window,
            cx,
            &self.address,
            &reservation.tube,
            id,
            move |cx| {
                target.upgrade().is_some_and(|worker| {
                    let worker = worker.read(cx);
                    !worker.busy
                        && worker.reservation.as_ref().is_some_and(|reservation| {
                            reservation.job.id == id
                                && reservation.expires_at == deadline
                                && deadline > Instant::now()
                        })
                })
            },
            move |cx| {
                let _ = worker.update(cx, |worker, cx| {
                    worker.finish(ReservationAction::Delete, cx)
                });
            },
        );
    }

    fn finish(&mut self, action: ReservationAction, cx: &mut Context<Self>) -> bool {
        if self.busy
            || self
                .reservation
                .as_ref()
                .is_none_or(|reservation| reservation.expires_at <= Instant::now())
        {
            return false;
        }
        let delay = if matches!(action, ReservationAction::Defer) {
            let Ok(delay @ 1..) = self.delay.read(cx).value().trim().parse::<u32>() else {
                self.status = Some("Enter a delay of at least 1 second.".into());
                cx.notify();
                return false;
            };
            delay
        } else {
            0
        };
        let Some(reservation) = self.reservation.take() else {
            return false;
        };
        self.expiry_task = None;
        self.tube = None;
        let target = format!(
            "job #{} in {} on {}",
            reservation.job.id, reservation.tube, self.address
        );
        self.start(cx, move || {
            match action {
                ReservationAction::Release => reservation.defer(0),
                ReservationAction::Defer => reservation.defer(delay),
                ReservationAction::Bury => reservation.bury(),
                ReservationAction::Delete => reservation.cancel(),
            }
            .map(WorkerResult::Message)
            .map_err(|error| format!("{error} Target: {target}."))
        });
        true
    }

    fn hold_reservation(&mut self, reservation: Box<Reservation>, cx: &mut Context<Self>) {
        let id = reservation.job.id;
        let deadline = reservation.expires_at;
        self.reservation = Some(reservation);
        self.viewer = preview::Viewer::default();
        self.expiry_task = Some(cx.spawn(async move |worker, cx| {
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                cx.background_executor()
                    .timer(remaining.min(std::time::Duration::from_secs(1)))
                    .await;
                if worker.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let _ = worker.update(cx, |worker, cx| {
                worker.reservation = None;
                let message = format!("Reservation for job #{id} expired.");
                worker.status = Some(message.clone());
                cx.emit(ActivityResult(message));
                cx.emit(JobsChanged);
                cx.notify();
            });
        }));
    }

    fn start(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> Result<WorkerResult, String> + Send + 'static,
    ) {
        self.busy = true;
        self.status = None;
        cx.notify();
        let work = cx.background_spawn(async move { work() });
        self.task = Some(cx.spawn(async move |worker, cx| {
            let result = work.await;
            let _ = worker.update(cx, |worker, cx| {
                worker.busy = false;
                worker.status = match result {
                    Ok(WorkerResult::Consumed(reservation)) => {
                        cx.emit(ActivityResult(format!(
                            "Reserved job #{} in tube “{}”.",
                            reservation.job.id, reservation.tube
                        )));
                        worker.tube = None;
                        worker.hold_reservation(reservation, cx);
                        None
                    }
                    Ok(WorkerResult::Message(message)) | Err(message) => {
                        cx.emit(ActivityResult(message.clone()));
                        Some(message)
                    }
                };
                cx.emit(JobsChanged);
                cx.notify();
            });
        }));
    }
}

impl Render for Worker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut card = div();
        if self.busy || self.status.is_some() || self.reservation.is_some() {
            card = card
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border);
        }
        if let Some(reservation) = &self.reservation {
            let id = reservation.job.id;
            card = card
                .child(div().font_semibold().child(format!("Reserved job #{id}")))
                .child(div().text_sm().child(format!(
                    "Tube: {} · Reservation expires at the job’s time-to-run limit",
                    reservation.tube
                )))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            button("release-reserved")
                                .primary()
                                .label("Release")
                                .track_focus(&self.release_focus)
                                .on_click(cx.listener(|worker, _, window, cx| {
                                    if worker.finish(ReservationAction::Release, cx) {
                                        window.close_dialog(cx);
                                    }
                                })),
                        )
                        .child(
                            button("bury-reserved")
                                .label("Bury job")
                                .on_click(cx.listener(|worker, _, _, cx| {
                                    worker.finish(ReservationAction::Bury, cx);
                                })),
                        )
                        .child(button("delete-reserved").label("Delete job").on_click(
                            cx.listener(move |worker, _, window, cx| {
                                worker.confirm_delete(id, window, cx);
                            }),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_2()
                        .child(
                            div()
                                .w(px(135.))
                                .text_sm()
                                .child("Delay (seconds)")
                                .child(Input::new(&self.delay)),
                        )
                        .child(button("defer").label("Defer").on_click(cx.listener(
                            |worker, _, _, cx| {
                                worker.finish(ReservationAction::Defer, cx);
                            },
                        ))),
                )
                .child(self.viewer.render(
                    ("reserved-payload", id),
                    &reservation.job.payload,
                    ((window.viewport_size().height - px(155.)) / 2.).min(px(220.)),
                    cx,
                ));
        }
        card.children(self.busy.then_some("Working…"))
            .children(self.status.iter().cloned())
    }
}
