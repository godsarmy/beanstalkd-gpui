use std::time::Instant;

use gpui_kit::{
    base::{Disableable, StyledExt},
    component::{
        ActiveTheme, WindowExt,
        button::ButtonVariants,
        dialog::DialogId,
        input::{Input, InputState, Textarea, TextareaState},
        notification::Notification,
    },
    *,
};

use crate::{
    button, preview,
    server::{self, Reservation, SendOptions},
};

pub struct JobsChanged;
type ChangeCallback = Box<dyn Fn(&mut App)>;

pub fn open_composer(
    address: String,
    tube: String,
    window: &mut Window,
    cx: &mut App,
    on_change: impl Fn(&mut App) + 'static,
) {
    let composer = cx.new(|cx| Composer {
        address,
        tube: field(&tube, window, cx),
        payload: cx.new(|cx| TextareaState::new(window, cx).rows(8)),
        priority: field("1024", window, cx),
        delay: field("0", window, cx),
        ttr: field("60", window, cx),
        error: None,
        dialog_id: None,
        busy: false,
        task: None,
        on_change: Box::new(on_change),
    });
    let view = composer.clone();
    let id = window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Send Message")
            .width(px(480.))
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
    on_change: ChangeCallback,
}

impl Composer {
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let read = |field: &Entity<InputState>| field.read(cx).value().trim().parse::<u32>();
        let (Ok(priority), Ok(delay), Ok(time_to_run @ 1..)) =
            (read(&self.priority), read(&self.delay), read(&self.ttr))
        else {
            self.error = Some("Enter whole numbers for priority and delay, and at least 1 second for time to run.".into());
            cx.notify();
            return;
        };
        let tube = self.tube.read(cx).value().trim().to_string();
        let payload = self.payload.read(cx).value().to_string();
        let address = self.address.clone();
        self.busy = true;
        self.error = None;
        cx.notify();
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
                    (composer.on_change)(cx);
                    if let Some(id) = composer.dialog_id {
                        window.close_dialog_by_id(id, cx);
                    }
                    window.push_notification(Notification::success(message), cx);
                }
                Err(error) => {
                    composer.busy = false;
                    composer.error = Some(error);
                    cx.notify();
                }
            });
        }));
    }
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let error_color = cx.theme().danger;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(self.address.clone()),
            )
            .child(
                div()
                    .child("Tube")
                    .child(Input::new(&self.tube).disabled(self.busy)),
            )
            .child(
                div()
                    .child("Payload")
                    .child(Textarea::new(&self.payload).disabled(self.busy)),
            )
            .child(
                div().flex().gap_3().children(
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
            )
            .children(
                self.error
                    .as_ref()
                    .map(|error| div().text_sm().text_color(error_color).child(error.clone())),
            )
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
                            .label(if self.busy { "Sending…" } else { "Send" })
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|composer, _, window, cx| composer.send(window, cx)),
                            ),
                    ),
            )
    }
}

enum WorkerResult {
    Consumed(Option<Box<Reservation>>),
    Message(String),
}

enum ReservationAction {
    Defer,
    Bury,
    Delete,
}

pub struct Worker {
    address: String,
    tube: Option<String>,
    delay: Entity<InputState>,
    reservation: Option<Box<Reservation>>,
    busy: bool,
    status: Option<String>,
    task: Option<Task<()>>,
    expiry_task: Option<Task<()>>,
}

impl EventEmitter<JobsChanged> for Worker {}

impl Worker {
    pub fn new(address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            address,
            tube: None,
            delay: field("30", window, cx),
            reservation: None,
            busy: false,
            status: None,
            task: None,
            expiry_task: None,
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

    pub fn tube(&self) -> Option<&str> {
        self.tube.as_deref()
    }

    pub fn reserved_job_id(&self) -> Option<u64> {
        self.reservation
            .as_ref()
            .map(|reservation| reservation.job.id)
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
        self.start(cx, move || {
            server::consume(&address, tube)
                .map(|result| WorkerResult::Consumed(result.map(Box::new)))
        });
    }

    fn confirm_delete(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let worker = cx.weak_entity();
        let cancel_focus = cx.focus_handle();
        let delete_focus = cx.focus_handle();
        window.open_dialog(cx, move |dialog, _, _| {
            let worker = worker.clone();
            dialog
                .title(format!("Permanently delete job #{id}?"))
                .close_button(false)
                .overlay_closable(false)
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button("cancel-delete")
                                .label("Cancel")
                                .track_focus(&cancel_focus)
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            button("confirm-reserved-delete")
                                .danger()
                                .label("Delete Job")
                                .track_focus(&delete_focus)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let _ = worker.update(cx, |worker, cx| {
                                        if worker
                                            .reservation
                                            .as_ref()
                                            .is_some_and(|reservation| reservation.job.id == id)
                                        {
                                            worker.finish(ReservationAction::Delete, cx);
                                        }
                                    });
                                }),
                        ),
                )
        });
    }

    fn finish(&mut self, action: ReservationAction, cx: &mut Context<Self>) {
        let delay = if matches!(action, ReservationAction::Defer) {
            let Ok(delay @ 1..) = self.delay.read(cx).value().trim().parse::<u32>() else {
                self.status = Some("Enter a delay of at least 1 second.".into());
                cx.notify();
                return;
            };
            delay
        } else {
            0
        };
        let Some(reservation) = self.reservation.take() else {
            return;
        };
        self.expiry_task = None;
        self.start(cx, move || {
            match action {
                ReservationAction::Defer => reservation.defer(delay),
                ReservationAction::Bury => reservation.bury(),
                ReservationAction::Delete => reservation.cancel(),
            }
            .map(WorkerResult::Message)
        });
    }

    fn hold_reservation(&mut self, reservation: Box<Reservation>, cx: &mut Context<Self>) {
        let id = reservation.job.id;
        let remaining = reservation
            .expires_at
            .saturating_duration_since(Instant::now());
        self.reservation = Some(reservation);
        let timer = cx.background_executor().timer(remaining);
        self.expiry_task = Some(cx.spawn(async move |worker, cx| {
            timer.await;
            let _ = worker.update(cx, |worker, cx| {
                worker.reservation = None;
                worker.status = Some(format!("Reservation for job #{id} expired."));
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
                    Ok(WorkerResult::Consumed(Some(reservation))) => {
                        worker.hold_reservation(reservation, cx);
                        None
                    }
                    Ok(WorkerResult::Consumed(None)) => {
                        Some("No ready messages in this tube.".into())
                    }
                    Ok(WorkerResult::Message(message)) | Err(message) => Some(message),
                };
                cx.emit(JobsChanged);
                cx.notify();
            });
        }));
    }
}

impl Render for Worker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                .child(
                    div()
                        .font_semibold()
                        .child(format!("Reserved message #{id}")),
                )
                .child(div().text_sm().child(format!(
                    "Tube: {} · Reservation expires at the job’s time-to-run limit",
                    reservation.tube
                )))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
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
                        )))
                        .child(
                            button("bury-reserved")
                                .label("Bury job")
                                .on_click(cx.listener(|worker, _, _, cx| {
                                    worker.finish(ReservationAction::Bury, cx);
                                })),
                        )
                        .child(button("delete-reserved").label("Delete Job").on_click(
                            cx.listener(move |worker, _, window, cx| {
                                worker.confirm_delete(id, window, cx);
                            }),
                        )),
                )
                .child(preview::payload_panel(
                    "reserved-payload",
                    &reservation.job.payload,
                    cx,
                ));
        }
        card.children(self.busy.then_some("Working…"))
            .children(self.status.iter().cloned())
    }
}
