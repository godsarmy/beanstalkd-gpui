use std::path::PathBuf;

use gpui_kit::{
    base::{Disableable, Selectable, StyledExt},
    component::{
        ActiveTheme, Theme, ThemeMode, WindowExt,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    Dashboard,
    profiles::{self, Appearance, Profile, Profiles},
};

struct ServerTab {
    name: String,
    profile: Option<usize>,
    dashboard: Entity<Dashboard>,
    _status_subscription: Subscription,
}

#[derive(Clone, Copy)]
enum Editor {
    Closed,
    Add,
    Edit(usize),
}

pub struct Connections {
    path: Result<PathBuf, String>,
    profiles: Profiles,
    tabs: Vec<ServerTab>,
    active_tab: Option<usize>,
    closing: Option<EntityId>,
    expanded: bool,
    settings_open: bool,
    tab_menu: Option<usize>,
    removing: Option<usize>,
    _appearance_subscription: Subscription,
    editor: Editor,
    error: Option<String>,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
}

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
        let startup = override_address
            .map(|address| ("Command-line server".into(), address, None))
            .or_else(|| {
                profiles
                    .active_profile()
                    .map(|profile| (profile.name.clone(), profile.address(), profiles.active))
            });
        Self::apply_appearance(profiles.appearance, window, cx);
        let appearance_subscription =
            cx.observe_window_appearance(window, |connections, window, cx| {
                if connections.profiles.appearance == Appearance::System {
                    Self::apply_appearance(Appearance::System, window, cx);
                }
            });
        let mut connections = Self {
            path,
            profiles,
            tabs: Vec::new(),
            active_tab: None,
            closing: None,
            expanded: false,
            settings_open: false,
            tab_menu: None,
            removing: None,
            _appearance_subscription: appearance_subscription,
            editor: Editor::Closed,
            error,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Name")),
            host: cx.new(|cx| InputState::new(window, cx).placeholder("Hostname or IP")),
            port: cx.new(|cx| InputState::new(window, cx).placeholder("Port")),
        };
        if let Some((name, address, profile)) = startup {
            connections.open_tab(name, address, profile, window, cx);
        }
        connections
    }

    fn apply_appearance(appearance: Appearance, window: &mut Window, cx: &mut App) {
        let mode = match appearance {
            Appearance::System => window.appearance().into(),
            Appearance::Light => ThemeMode::Light,
            Appearance::Dark => ThemeMode::Dark,
        };
        if cx.theme().mode != mode {
            Theme::change(mode, Some(window), cx);
        }
    }

    fn set_appearance(
        &mut self,
        appearance: Appearance,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut updated = self.profiles.clone();
        updated.appearance = appearance;
        if self.persist(updated, cx) {
            Self::apply_appearance(appearance, window, cx);
        }
    }

    fn show_about(window: &mut Window, cx: &mut App) {
        window.open_dialog(cx, |dialog, _, _| {
            dialog.title("About beanstalkd-gpui").child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(concat!("Version ", env!("CARGO_PKG_VERSION")))
                    .child("Desktop client for Beanstalkd")
                    .child("Apache License 2.0"),
            )
        });
    }

    fn open_tab(
        &mut self,
        name: String,
        address: String,
        profile: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_tab = Some(self.tabs.len());
        self.tabs
            .push(Self::build_tab(name, address, profile, window, cx));
        cx.notify();
    }

    fn build_tab(
        name: String,
        address: String,
        profile: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ServerTab {
        let dashboard = cx.new(|cx| Dashboard::new(address, window, cx));
        let subscription = cx.observe(&dashboard, |_, _, cx| cx.notify());
        ServerTab {
            name,
            profile,
            dashboard,
            _status_subscription: subscription,
        }
    }

    fn select_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.active_tab = Some(index);
        self.closing = None;
        self.tab_menu = None;
        self.removing = None;
        self.remember_selection(cx);
    }

    fn remember_selection(&mut self, cx: &mut Context<Self>) {
        let profile = match self.active_tab {
            Some(index) if self.tabs[index].profile.is_none() => return,
            Some(index) => self.tabs[index].profile,
            None => None,
        };
        if self.path.is_ok() && self.profiles.active != profile {
            let mut updated = self.profiles.clone();
            updated.active = profile;
            self.persist(updated, cx);
        }
        cx.notify();
    }

    fn request_close(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.dashboard.entity_id() == id) else {
            return;
        };
        if tab.dashboard.read(cx).close_warning(cx).is_some() {
            self.closing = Some(id);
            cx.notify();
        } else {
            self.close_tab(id, cx);
        }
    }

    fn close_tab(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.dashboard.entity_id() == id)
        else {
            return;
        };
        let closing_saved_tab = self.tabs.remove(index).profile.is_some();
        self.closing = None;
        self.tab_menu = None;
        self.removing = None;
        self.active_tab = match self.active_tab {
            Some(active) if self.tabs.is_empty() || active == index => {
                self.tabs.len().checked_sub(1).map(|last| index.min(last))
            }
            Some(active) if active > index => Some(active - 1),
            active => active,
        };
        if closing_saved_tab || self.active_tab.is_some() {
            self.remember_selection(cx);
        }
        cx.notify();
    }

    fn edit(&mut self, editor: Editor, window: &mut Window, cx: &mut Context<Self>) {
        self.editor = editor;
        self.expanded = true;
        self.settings_open = false;
        self.tab_menu = None;
        self.removing = None;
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
            _ => ("", "localhost", "11300".into()),
        };
        self.name.update(cx, |state, cx| {
            state.set_value(name, window, cx);
            state.focus(window, cx);
        });
        self.host
            .update(cx, |state, cx| state.set_value(host, window, cx));
        self.port
            .update(cx, |state, cx| state.set_value(port, window, cx));
        cx.notify();
    }

    fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = match self.editor {
            Editor::Closed => return,
            Editor::Add => None,
            Editor::Edit(index) => Some(index),
        };
        let mut profiles = self.profiles.clone();
        let result = Profile::from_fields(
            &self.name.read(cx).value(),
            &self.host.read(cx).value(),
            &self.port.read(cx).value(),
        )
        .and_then(|profile| {
            let endpoint_changed =
                index.is_some_and(|index| profile.address() != profiles.entries[index].address());
            let open_tab =
                index.and_then(|index| self.tabs.iter().position(|tab| tab.profile == Some(index)));
            if endpoint_changed
                && let Some(tab) = open_tab
                && let Some(warning) = self.tabs[tab].dashboard.read(cx).close_warning(cx)
            {
                return Err(format!(
                    "Finish or close this tab before changing the address. {warning}"
                ));
            }
            profiles.save_profile(index, profile)?;
            Ok((open_tab, endpoint_changed))
        });
        match result {
            Ok((open_tab, endpoint_changed)) => {
                if self.persist(profiles, cx)
                    && let Some(index) = self.profiles.active
                {
                    let profile = &self.profiles.entries[index];
                    if let Some(tab) = open_tab {
                        if endpoint_changed {
                            self.tabs[tab] = Self::build_tab(
                                profile.name.clone(),
                                profile.address(),
                                Some(index),
                                window,
                                cx,
                            );
                        } else {
                            self.tabs[tab].name = profile.name.clone();
                        }
                    }
                    self.connect(index, window, cx);
                }
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    fn connect(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter().position(|tab| tab.profile == Some(index)) {
            self.select_tab(tab, cx);
        } else {
            let profile = &self.profiles.entries[index];
            self.open_tab(
                profile.name.clone(),
                profile.address(),
                Some(index),
                window,
                cx,
            );
            self.remember_selection(cx);
        }
        self.expanded = false;
        self.tab_menu = None;
        self.removing = None;
        self.editor = Editor::Closed;
        cx.notify();
    }

    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        let open_tab = self
            .tabs
            .iter()
            .find(|tab| tab.profile == Some(index))
            .map(|tab| tab.dashboard.entity_id());
        let mut profiles = self.profiles.clone();
        profiles.remove(index);
        if self.persist(profiles, cx) {
            self.removing = None;
            self.tab_menu = None;
            for tab in &mut self.tabs {
                if let Some(profile) = tab.profile.as_mut()
                    && *profile > index
                {
                    *profile -= 1;
                }
            }
            if let Some(id) = open_tab {
                self.close_tab(id, cx);
            }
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
}

impl Render for Connections {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let active = self.active_tab.and_then(|index| self.tabs[index].profile);
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("server-tabs")
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .overflow_x_scroll()
                            .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                                let id = tab.dashboard.entity_id();
                                let status = tab.dashboard.read(cx).tab_status();
                                let selected = self.active_tab == Some(index);
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .border_1()
                                    .border_color(border)
                                    .rounded_md()
                                    .child(
                                        Button::new(("server-tab", id))
                                            .ghost()
                                            .max_w(px(235.))
                                            .label(format!("{} · {status}", tab.name))
                                            .tooltip(format!("{} · {status}", tab.name))
                                            .selected(selected)
                                            .on_click(cx.listener(move |connections, _, _, cx| {
                                                connections.select_tab(index, cx)
                                            })),
                                    )
                                    .children(tab.profile.map(|profile| {
                                        Button::new(("tab-actions", id))
                                            .ghost()
                                            .label("⋯")
                                            .accessibility_label(format!(
                                                "Actions for {}",
                                                tab.name
                                            ))
                                            .on_click(cx.listener(move |connections, _, _, cx| {
                                                connections.tab_menu = (connections.tab_menu
                                                    != Some(profile))
                                                .then_some(profile);
                                                connections.expanded = false;
                                                connections.settings_open = false;
                                                connections.removing = None;
                                                cx.notify();
                                            }))
                                    }))
                                    .child(
                                        Button::new(("close-tab", id))
                                            .ghost()
                                            .label("×")
                                            .accessibility_label(format!("Close {} tab", tab.name))
                                            .on_click(cx.listener(move |connections, _, _, cx| {
                                                connections.request_close(id, cx)
                                            })),
                                    )
                            })),
                    )
                    .child(
                        Button::new("new-server-tab")
                            .label("+")
                            .accessibility_label("Open or add server")
                            .disabled(self.path.is_err())
                            .on_click(cx.listener(|connections, _, window, cx| {
                                let show = !connections.expanded;
                                connections.settings_open = false;
                                connections.tab_menu = None;
                                connections.removing = None;
                                connections.editor = Editor::Closed;
                                connections.expanded = show;
                                if show && connections.profiles.entries.is_empty() {
                                    connections.edit(Editor::Add, window, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("settings")
                            .ghost()
                            .label("⚙")
                            .tooltip("Settings")
                            .accessibility_label("Settings")
                            .on_click(cx.listener(|connections, _, _, cx| {
                                connections.settings_open = !connections.settings_open;
                                connections.expanded = false;
                                connections.editor = Editor::Closed;
                                connections.tab_menu = None;
                                connections.removing = None;
                                cx.notify();
                            })),
                    ),
            );
        if let Some(id) = self.closing
            && let Some(tab) = self.tabs.iter().find(|tab| tab.dashboard.entity_id() == id)
        {
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(format!(
                        "Close {}? {}",
                        tab.name,
                        tab.dashboard.read(cx).close_warning(cx).unwrap_or("")
                    ))
                    .child(
                        Button::new("confirm-close")
                            .danger()
                            .label("Close Tab")
                            .on_click(cx.listener(move |connections, _, _, cx| {
                                connections.close_tab(id, cx)
                            })),
                    )
                    .child(
                        Button::new("keep-tab")
                            .label("Keep Open")
                            .on_click(cx.listener(|connections, _, _, cx| {
                                connections.closing = None;
                                cx.notify();
                            })),
                    ),
            );
        }

        if self.settings_open {
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .py_2()
                    .child(div().font_semibold().child("Settings"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child("Appearance")
                            .children(
                                [
                                    (Appearance::System, "System"),
                                    (Appearance::Light, "Light"),
                                    (Appearance::Dark, "Dark"),
                                ]
                                .map(|(appearance, label)| {
                                    Button::new(label)
                                        .label(label)
                                        .selected(self.profiles.appearance == appearance)
                                        .disabled(self.path.is_err())
                                        .on_click(cx.listener(move |connections, _, window, cx| {
                                            connections.set_appearance(appearance, window, cx);
                                        }))
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("help")
                                    .ghost()
                                    .label("Beanstalkd Help ↗")
                                    .on_click(|_, _, cx| {
                                        cx.open_url("https://beanstalkd.github.io/")
                                    }),
                            )
                            .child(
                                Button::new("about")
                                    .ghost()
                                    .label("About")
                                    .on_click(|_, window, cx| Self::show_about(window, cx)),
                            ),
                    ),
            );
        }

        if let Some(index) = self.tab_menu {
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(self.profiles.entries[index].name.clone())
                    .child(
                        Button::new("edit-tab-connection")
                            .label("Edit Connection")
                            .on_click(cx.listener(move |connections, _, window, cx| {
                                connections.edit(Editor::Edit(index), window, cx)
                            })),
                    )
                    .child(
                        Button::new("remove-tab-connection")
                            .label("Remove Connection")
                            .on_click(cx.listener(move |connections, _, _, cx| {
                                connections.removing = Some(index);
                                cx.notify();
                            })),
                    ),
            );
        }

        if let Some(index) = self.removing {
            let warning = self
                .tabs
                .iter()
                .find(|tab| tab.profile == Some(index))
                .map(|tab| {
                    tab.dashboard
                        .read(cx)
                        .close_warning(cx)
                        .unwrap_or("This also closes its tab.")
                });

            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(format!(
                        "Remove {}? {}",
                        self.profiles.entries[index].name,
                        warning.unwrap_or("")
                    ))
                    .child(
                        Button::new("confirm-remove")
                            .danger()
                            .label("Remove")
                            .on_click(cx.listener(move |connections, _, _, cx| {
                                connections.remove(index, cx)
                            })),
                    )
                    .child(
                        Button::new("keep-profile")
                            .label("Keep")
                            .on_click(cx.listener(|connections, _, _, cx| {
                                connections.removing = None;
                                cx.notify();
                            })),
                    ),
            );
        }

        if self.expanded && matches!(self.editor, Editor::Closed) {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().font_semibold().child("Open Server"))
                    .child(
                        Button::new("add-server")
                            .primary()
                            .label("New Connection")
                            .on_click(cx.listener(|connections, _, window, cx| {
                                connections.edit(Editor::Add, window, cx)
                            })),
                    ),
            );
            let saved = div()
                .id("saved-server-list")
                .flex()
                .flex_col()
                .gap_2()
                .max_h(px(220.))
                .overflow_y_scroll()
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
                                            "Open Tab"
                                        })
                                        .selected(active == Some(index))
                                        .disabled(active == Some(index))
                                        .on_click(cx.listener(
                                            move |connections, _, window, cx| {
                                                connections.connect(index, window, cx)
                                            },
                                        )),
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
                                        .label("Remove Saved")
                                        .on_click(cx.listener(move |connections, _, _, cx| {
                                            connections.removing = Some(index);
                                            cx.notify();
                                        })),
                                )
                        }),
                );
            panel = panel.child(saved);
        }
        if self.expanded && !matches!(self.editor, Editor::Closed) {
            panel = panel.child(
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
                                    .on_click(cx.listener(|connections, _, window, cx| {
                                        connections.save_editor(window, cx)
                                    })),
                            )
                            .child(Button::new("cancel-connection").label("Cancel").on_click(
                                cx.listener(|connections, _, _, cx| {
                                    connections.editor = Editor::Closed;
                                    connections.error = None;
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }

        let panel = panel.children(
            self.error
                .as_ref()
                .map(|error| div().text_sm().child(error.clone())),
        );
        let active = self
            .active_tab
            .map(|index| self.tabs[index].dashboard.clone());
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(panel)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .children(active.clone())
                    .when(active.is_none(), |empty| {
                        empty.child(div().p_5().child("Use + to open or add a server."))
                    }),
            )
    }
}
