use std::time::Instant;

use gpui_kit::{
    base::Disableable,
    component::{
        ActiveTheme, IndexPath, WindowExt,
        button::ButtonVariants,
        dialog::DialogId,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        list::{ListDelegate, ListEvent, ListItem, ListState},
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    ActivityResult, button,
    server::{self, Reservation, SendOptions},
};

pub struct JobsChanged;
pub struct JobReserved(pub std::sync::Arc<server::JobDetails>);
pub struct ReservationEnded(pub u64);
type SendCallback = Box<dyn Fn(&mut App, Option<String>, String)>;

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

pub fn open_composer(
    address: String,
    tube: String,
    recent_tubes: Vec<String>,
    window: &mut Window,
    cx: &mut App,
    on_change: impl Fn(&mut App, Option<String>, String) + 'static,
) {
    let input = field(&tube, window, cx);
    let tube_suggestions = (!recent_tubes.is_empty()).then(|| {
        cx.new(|cx| {
            ListState::new(
                TubeSuggestions {
                    input: input.clone(),
                    initial_tube: tube,
                    recent_tubes,
                    matches: Vec::new(),
                    selected: None,
                },
                window,
                cx,
            )
        })
    });
    let composer = cx.new(|cx| Composer {
        _tube_blur: tube_suggestions.as_ref().map(|suggestions| {
            let suggestions = suggestions.clone();
            cx.subscribe_in(&input, window, move |_, _, event, window, cx| {
                if matches!(event, InputEvent::Blur) {
                    suggestions.update(cx, |list, cx| list.set_selected_index(None, window, cx));
                }
            })
        }),
        address,
        tube: input,
        tube_suggestions,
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

struct TubeSuggestions {
    input: Entity<InputState>,
    initial_tube: String,
    recent_tubes: Vec<String>,
    matches: Vec<usize>,
    selected: Option<IndexPath>,
}

impl ListDelegate for TubeSuggestions {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.matches = self
            .recent_tubes
            .iter()
            .enumerate()
            .filter(|(_, tube)| query == self.initial_tube || tube.contains(query))
            .map(|(index, _)| index)
            .collect();
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.matches.len()
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        let index = *self.matches.get(ix.row)?;
        Some(self.recent_tubes[index].clone().into())
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let index = *self.matches.get(ix.row)?;
        Some(
            ListItem::new(index).child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(self.recent_tubes[index].clone()),
            ),
        )
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if let Some(&index) = self.selected.take().and_then(|ix| self.matches.get(ix.row)) {
            let tube = &self.recent_tubes[index];
            self.input
                .update(cx, |input, cx| input.replace_all(tube.as_str(), window, cx));
        }
    }
}

struct Composer {
    address: String,
    tube: Entity<InputState>,
    tube_suggestions: Option<Entity<ListState<TubeSuggestions>>>,
    _tube_blur: Option<Subscription>,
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
        let sent_tube = tube.clone();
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
                    (composer.on_change)(cx, Some(sent_tube), message);
                    if let Some(id) = composer.dialog_id {
                        window.close_dialog_by_id(id, cx);
                    }
                }
                Err(error) => {
                    composer.busy = false;
                    let status = format!("{error} Target: {target}.");
                    (composer.on_change)(cx, None, status.clone());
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
            .pr(crate::DIALOG_SCROLLBAR_GUTTER)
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
                    .when_some(self.tube_suggestions.clone(), |field, suggestions| {
                        field.capture_key_down(move |event, window, cx| {
                            let key = &event.keystroke;
                            if key.key != "enter"
                                || key.modifiers.platform
                                || key.modifiers.control
                                || key.modifiers.alt
                                || key.modifiers.shift
                            {
                                return;
                            }
                            // Some platforms leave Enter unbound inside the dialog.
                            if let Some(index) = suggestions.read(cx).delegate().selected {
                                suggestions.update(cx, |list, cx| {
                                    list.delegate_mut().confirm(false, window, cx);
                                    list.set_selected_index(None, window, cx);
                                    cx.emit(ListEvent::Confirm(index));
                                    cx.notify();
                                });
                                cx.stop_propagation();
                            }
                        })
                    })
                    .flex_shrink_0()
                    .child("Tube")
                    .child(
                        Input::new(&self.tube)
                            .aria_label("Tube")
                            .disabled(self.busy)
                            .when_some(self.tube_suggestions.as_ref(), |input, suggestions| {
                                input.list(suggestions)
                            }),
                    ),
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
                    .mr(-crate::DIALOG_SCROLLBAR_GUTTER)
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

pub struct Worker {
    address: String,
    tube: Option<String>,
    delay: Entity<InputState>,
    editing_delay: bool,
    delay_focus: FocusHandle,
    finishing: Option<u64>,
    reservation: Option<Box<Reservation>>,
    busy: bool,
    status: Option<String>,
    task: Option<Task<()>>,
    expiry_task: Option<Task<()>>,
}

impl EventEmitter<JobsChanged> for Worker {}
impl EventEmitter<JobReserved> for Worker {}
impl EventEmitter<ReservationEnded> for Worker {}
impl EventEmitter<ActivityResult> for Worker {}

impl Worker {
    pub fn new(address: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            address,
            tube: None,
            delay: field("30", window, cx),
            editing_delay: false,
            delay_focus: cx.focus_handle(),
            finishing: None,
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

    pub fn pending_status(&self) -> Option<String> {
        self.busy.then(|| {
            self.tube.as_ref().map_or_else(
                || "Updating reservation…".into(),
                |tube| format!("Reserving the next ready job in {tube}…"),
            )
        })
    }

    pub fn reserved_job_id(&self) -> Option<u64> {
        self.reservation
            .as_ref()
            .map(|reservation| reservation.job.stats.id)
    }

    pub fn remaining(&self, id: u64) -> Option<u64> {
        let reservation = self
            .reservation
            .as_ref()
            .filter(|reservation| reservation.job.stats.id == id)?;
        let remaining = reservation
            .expires_at
            .saturating_duration_since(Instant::now());
        Some(remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0))
    }

    pub fn owns_or_finishing(&self, id: u64) -> bool {
        self.reserved_job_id() == Some(id) || self.finishing == Some(id)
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
            &reservation.job.stats.tube,
            id,
            move |cx| {
                target.upgrade().is_some_and(|worker| {
                    let worker = worker.read(cx);
                    !worker.busy
                        && worker.reservation.as_ref().is_some_and(|reservation| {
                            reservation.job.stats.id == id
                                && reservation.expires_at == deadline
                                && deadline > Instant::now()
                                && reservation.is_connected()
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

    fn cancel_delay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_delay = false;
        self.status = None;
        let focus = self.delay_focus.clone();
        window.on_next_frame(move |window, cx| focus.focus(window, cx));
        cx.notify();
    }

    fn finish(&mut self, action: ReservationAction, cx: &mut Context<Self>) -> bool {
        if self.busy
            || self.reservation.as_ref().is_none_or(|reservation| {
                reservation.expires_at <= Instant::now() || !reservation.is_connected()
            })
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
        self.finishing = Some(reservation.job.stats.id);
        self.expiry_task = None;
        self.tube = None;
        let target = format!(
            "job #{} in {} on {}",
            reservation.job.stats.id, reservation.job.stats.tube, self.address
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
        let id = reservation.job.stats.id;
        let deadline = reservation.expires_at;
        self.reservation = Some(reservation);
        self.editing_delay = false;
        self.expiry_task = Some(cx.spawn(async move |worker, cx| {
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                cx.background_executor()
                    .timer(remaining.min(std::time::Duration::from_secs(1)))
                    .await;
                let keep_watching = worker.update(cx, |worker, cx| {
                    let expired = Instant::now() >= deadline;
                    let connected = worker
                        .reservation
                        .as_ref()
                        .is_some_and(|reservation| reservation.is_connected());
                    if expired || !connected {
                        worker.reservation = None;
                        let message = if expired {
                            format!("Reservation for job #{id} expired.")
                        } else {
                            format!("Reservation connection for job #{id} closed.")
                        };
                        cx.emit(ActivityResult(message));
                        cx.emit(ReservationEnded(id));
                        cx.emit(JobsChanged);
                    }
                    cx.notify();
                    !expired && connected
                });
                if !matches!(keep_watching, Ok(true)) {
                    break;
                }
            }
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
                            reservation.job.stats.id, reservation.job.stats.tube
                        )));
                        worker.tube = None;
                        let job = reservation.job.clone();
                        worker.hold_reservation(reservation, cx);
                        cx.emit(JobReserved(job));
                        None
                    }
                    Ok(WorkerResult::Message(message)) | Err(message) => {
                        cx.emit(ActivityResult(message));
                        None
                    }
                };
                if let Some(id) = worker.finishing.take() {
                    cx.emit(ReservationEnded(id));
                }
                cx.emit(JobsChanged);
                cx.notify();
            });
        }));
    }
}

pub fn job_action_row() -> Div {
    div().flex().flex_wrap().items_end().justify_end().gap_2()
}

impl Render for Worker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = job_action_row();
        let Some(id) = self.reserved_job_id() else {
            return row;
        };
        let row = if self.editing_delay {
            row.on_key_down(cx.listener(|worker, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    worker.cancel_delay(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child("Delay (seconds)")
                    .child(div().w(rems(5.)).child(Input::new(&self.delay))),
            )
            .child(
                button(("apply-reserved-delay", id))
                    .primary()
                    .label("Delay job")
                    .on_click(cx.listener(|worker, _, _, cx| {
                        worker.finish(ReservationAction::Defer, cx);
                    })),
            )
            .child(
                button(("cancel-reserved-delay", id))
                    .label("Cancel")
                    .on_click(cx.listener(|worker, _, window, cx| {
                        worker.cancel_delay(window, cx);
                    })),
            )
        } else {
            row.child(
                button(("release-reserved", id))
                    .primary()
                    .label("Release")
                    .on_click(cx.listener(|worker, _, _, cx| {
                        worker.finish(ReservationAction::Release, cx);
                    })),
            )
            .child(
                button(("delay-reserved", id))
                    .track_focus(&self.delay_focus)
                    .label("Delay job…")
                    .on_click(cx.listener(|worker, _, window, cx| {
                        worker.editing_delay = true;
                        worker.delay.update(cx, |input, cx| {
                            input.set_value("30", window, cx);
                        });
                        let focus = worker.delay.read(cx).focus_handle(cx);
                        window.on_next_frame(move |window, cx| focus.focus(window, cx));
                        cx.notify();
                    })),
            )
            .child(
                button(("bury-reserved", id))
                    .label("Bury job")
                    .on_click(cx.listener(|worker, _, _, cx| {
                        worker.finish(ReservationAction::Bury, cx);
                    })),
            )
            .child(
                button(("delete-reserved", id))
                    .label("Delete job")
                    .on_click(cx.listener(move |worker, _, window, cx| {
                        worker.confirm_delete(id, window, cx);
                    })),
            )
        };
        div().flex().flex_col().gap_2().child(row).children(
            self.status
                .iter()
                .cloned()
                .map(|status| div().text_sm().child(status)),
        )
    }
}
