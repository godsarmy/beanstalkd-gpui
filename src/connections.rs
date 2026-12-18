use std::path::PathBuf;

use gpui_kit::{
    base::{Disableable, Selectable, StyledExt},
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
    },
    prelude::FluentBuilder,
    *,
};

use crate::profiles::{self, DEFAULT_ADDRESS, Profile, Profiles};

pub struct ConnectionChanged(pub String);

#[derive(Clone, Copy)]
enum Editor {
    Closed,
    Add,
    Edit(usize),
}

pub struct Connections {
    path: Result<PathBuf, String>,
    profiles: Profiles,
    override_address: Option<String>,
    expanded: bool,
    editor: Editor,
    error: Option<String>,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
}

impl EventEmitter<ConnectionChanged> for Connections {}

impl Connections {
    pub fn new(
        override_address: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let loaded = profiles::config_path().and_then(|path| {
            profiles::load(&path)
                .map(|profiles| (path.clone(), profiles))
                .map_err(|error| format!("Could not load {}. {error}", path.display()))
        });
        let (path, profiles, error) = match loaded {
            Ok((path, profiles)) => (Ok(path), profiles, None),
            Err(error) => (Err(error.clone()), Profiles::default(), Some(error)),
        };
        Self {
            path,
            profiles,
            override_address,
            expanded: error.is_some(),
            editor: Editor::Closed,
            error,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Name")),
            host: cx.new(|cx| InputState::new(window, cx).placeholder("Hostname or IP")),
            port: cx.new(|cx| InputState::new(window, cx).placeholder("Port")),
        }
    }

    pub fn address(&self) -> String {
        self.override_address
            .clone()
            .or_else(|| self.profiles.active_profile().map(Profile::address))
            .unwrap_or_else(|| DEFAULT_ADDRESS.into())
    }

    fn edit(&mut self, editor: Editor, window: &mut Window, cx: &mut Context<Self>) {
        self.editor = editor;
        self.error = None;
        let (name, host, port) = match editor {
            Editor::Edit(index) => {
                let profile = &self.profiles.entries[index];
                (
                    profile.name.as_str(),
                    profile.host.as_str(),
                    profile.port.to_string(),
                )
            }
            _ => ("", "", "11300".into()),
        };
        self.name
            .update(cx, |state, cx| state.set_value(name, window, cx));
        self.host
            .update(cx, |state, cx| state.set_value(host, window, cx));
        self.port
            .update(cx, |state, cx| state.set_value(port, window, cx));
        cx.notify();
    }

    fn save_editor(&mut self, cx: &mut Context<Self>) {
        let index = match self.editor {
            Editor::Closed => return,
            Editor::Add => None,
            Editor::Edit(index) => Some(index),
        };
        let result = Profile::from_fields(
            &self.name.read(cx).value(),
            &self.host.read(cx).value(),
            &self.port.read(cx).value(),
        );
        let mut profiles = self.profiles.clone();
        match result.and_then(|profile| profiles.save_profile(index, profile)) {
            Ok(()) => {
                if self.persist(profiles, cx) {
                    self.activate(cx);
                }
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    fn connect(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut profiles = self.profiles.clone();
        profiles.active = Some(index);
        if self.persist(profiles, cx) {
            self.activate(cx);
        }
    }

    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        let removing_current =
            self.override_address.is_none() && self.profiles.active == Some(index);
        let mut profiles = self.profiles.clone();
        profiles.remove(index);
        if self.persist(profiles, cx) && removing_current {
            self.activate(cx);
        }
    }

    fn persist(&mut self, updated: Profiles, cx: &mut Context<Self>) -> bool {
        let result = self
            .path
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|path| profiles::save(path, &updated));
        cx.notify();
        match result {
            Ok(()) => {
                self.profiles = updated;
                self.editor = Editor::Closed;
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(format!("Could not save connections. {error}"));
                false
            }
        }
    }

    fn activate(&mut self, cx: &mut Context<Self>) {
        self.override_address = None;
        cx.emit(ConnectionChanged(self.address()));
    }
}

impl Render for Connections {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let active = self
            .override_address
            .is_none()
            .then_some(self.profiles.active)
            .flatten();
        let label = if self.override_address.is_some() {
            "Command-line endpoint"
        } else {
            self.profiles
                .active_profile()
                .map_or("Local connection", |profile| profile.name.as_str())
        };
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("connections")
                            .label(if self.expanded {
                                "Hide Connections"
                            } else {
                                "Connections"
                            })
                            .on_click(cx.listener(|connections, _, _, cx| {
                                connections.expanded = !connections.expanded;
                                cx.notify();
                            })),
                    )
                    .child(div().text_sm().text_color(muted).child(label.to_string())),
            );

        if self.expanded {
            panel = panel
                .when(self.profiles.entries.is_empty(), |panel| {
                    panel.child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child("No saved connections"),
                    )
                })
                .children(
                    self.profiles
                        .entries
                        .iter()
                        .enumerate()
                        .map(|(index, profile)| {
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(profile.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(muted)
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(profile.address()),
                                        ),
                                )
                                .child(
                                    Button::new(("connect", index))
                                        .label(if active == Some(index) {
                                            "Selected"
                                        } else {
                                            "Connect"
                                        })
                                        .selected(active == Some(index))
                                        .disabled(active == Some(index))
                                        .on_click(cx.listener(move |connections, _, _, cx| {
                                            connections.connect(index, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("edit-connection", index))
                                        .label("Edit")
                                        .on_click(cx.listener(
                                            move |connections, _, window, cx| {
                                                connections.edit(Editor::Edit(index), window, cx);
                                            },
                                        )),
                                )
                                .child(
                                    Button::new(("remove-connection", index))
                                        .label("Remove")
                                        .on_click(cx.listener(move |connections, _, _, cx| {
                                            connections.remove(index, cx)
                                        })),
                                )
                        }),
                )
                .when(self.path.is_ok(), |panel| {
                    panel.child(
                        div().child(
                            Button::new("add-connection")
                                .label("Add Connection")
                                .on_click(cx.listener(|connections, _, window, cx| {
                                    connections.edit(Editor::Add, window, cx);
                                })),
                        ),
                    )
                })
                .when(!matches!(self.editor, Editor::Closed), |panel| {
                    panel.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_3()
                            .border_1()
                            .border_color(border)
                            .rounded_md()
                            .child(div().font_semibold().child(match self.editor {
                                Editor::Edit(_) => "Edit Connection",
                                _ => "New Connection",
                            }))
                            .child(div().child("Name").child(Input::new(&self.name)))
                            .child(div().child("Host").child(Input::new(&self.host)))
                            .child(
                                div()
                                    .w(px(120.))
                                    .child("Port")
                                    .child(Input::new(&self.port)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        Button::new("save-connection")
                                            .primary()
                                            .label("Save and Connect")
                                            .on_click(cx.listener(|connections, _, _, cx| {
                                                connections.save_editor(cx)
                                            })),
                                    )
                                    .child(
                                        Button::new("cancel-connection").label("Cancel").on_click(
                                            cx.listener(|connections, _, _, cx| {
                                                connections.editor = Editor::Closed;
                                                connections.error = None;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    )
                });
        }

        panel.children(
            self.error
                .as_ref()
                .map(|error| div().text_sm().child(error.clone())),
        )
    }
}
