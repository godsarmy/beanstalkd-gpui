use std::path::PathBuf;

use gpui_kit::{
    base::{Disableable, Selectable, StyledExt},
    component::{
        ActiveTheme, Theme, ThemeMode, WindowExt,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    APP_ICON, Dashboard,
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
    Rename(EntityId),
}

pub struct Connections {
    path: Result<PathBuf, String>,
    profiles: Profiles,
    tabs: Vec<ServerTab>,
    active_tab: Option<usize>,
    closing: Option<EntityId>,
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
        window.open_dialog(cx, |dialog, _, cx| {
            let theme = cx.theme();
            dialog
                .centered()
                .width(px(420.))
                .p_6()
                .close_button(false)
                .title(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(img(APP_ICON).size(px(56.)).flex_shrink_0())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_xl().font_semibold().child("Beanstalkd GPUI"))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_normal()
                                        .text_color(theme.muted_foreground)
                                        .child(concat!("Version ", env!("CARGO_PKG_VERSION"))),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Desktop client for Beanstalkd"),
                )
                .footer(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .border_t_1()
                        .border_color(theme.border)
                        .pt_3()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_3()
                                .child(
                                    Button::new("about-source")
                                        .link()
                                        .px_0()
                                        .label("Source code")
                                        .on_click(|_, _, cx| {
                                            cx.open_url("https://github.com/godsarmy/beanstalkd-gpui");
                                        }),
                                )
                                .child(
                                    Button::new("about-license")
                                        .link()
                                        .px_0()
                                        .label("Apache License 2.0")
                                        .on_click(|_, _, cx| {
                                            cx.open_url("https://github.com/godsarmy/beanstalkd-gpui/blob/main/LICENSE");
                                        }),
                                ),
                        )
                        .child(
                            Button::new("about-close")
                                .primary()
                                .label("Close")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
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
        self.remember_selection(cx);
    }

    fn remember_selection(&mut self, cx: &mut Context<Self>) {
        let profile = match self.active_tab {
            Some(index) if self.tabs[index].profile.is_none() => return,
            Some(index) => self.tabs[index].profile,
            None => None,
        };
        let mut updated = self.profiles.clone();
        updated.select(profile);
        if self.path.is_ok() && updated != self.profiles {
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
        self.error = None;
        let name = match editor {
            Editor::Rename(id) => self
                .tabs
                .iter()
                .find(|tab| tab.dashboard.entity_id() == id)
                .map_or("", |tab| tab.name.as_str()),
            _ => "",
        };
        self.name.update(cx, |state, cx| {
            state.set_value(name, window, cx);
            state.focus(window, cx);
        });
        if matches!(editor, Editor::Add) {
            self.host
                .update(cx, |state, cx| state.set_value("localhost", window, cx));
            self.port
                .update(cx, |state, cx| state.set_value("11300", window, cx));
        }
        cx.notify();
    }

    fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = match self.editor {
            Editor::Closed => return,
            Editor::Rename(id) => self.rename(id, cx),
            Editor::Add => Profile::from_fields(
                &self.name.read(cx).value(),
                &self.host.read(cx).value(),
                &self.port.read(cx).value(),
            )
            .and_then(|profile| {
                let mut profiles = self.profiles.clone();
                profiles.add_profile(profile)?;
                if self.persist(profiles, cx)
                    && let Some(index) = self.profiles.active
                {
                    self.connect(index, window, cx);
                }
                Ok(())
            }),
        };
        if let Err(error) = result {
            self.error = Some(error);
            cx.notify();
        }
    }

    fn rename(&mut self, id: EntityId, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.dashboard.entity_id() == id)
        else {
            self.editor = Editor::Closed;
            cx.notify();
            return Ok(());
        };
        let name = Profile::validated_name(&self.name.read(cx).value())?.to_owned();
        if let Some(profile_index) = self.tabs[index].profile {
            let mut updated = self.profiles.clone();
            updated.rename_profile(profile_index, &name)?;
            if !self.persist(updated, cx) {
                return Ok(());
            }
        }
        self.tabs[index].name = name;
        self.editor = Editor::Closed;
        self.error = None;
        cx.notify();
        Ok(())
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
        self.editor = Editor::Closed;
        cx.notify();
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
                                    .child(
                                        Button::new(("tab-actions", id))
                                            .ghost()
                                            .label("⋯")
                                            .accessibility_label(format!(
                                                "Actions for {}",
                                                tab.name
                                            ))
                                            .dropdown_menu_with_anchor(Anchor::TopRight, {
                                                let owner = cx.weak_entity();
                                                let dashboard = tab.dashboard.downgrade();
                                                move |menu, _, _| {
                                                    let owner = owner.clone();
                                                    let dashboard = dashboard.clone();
                                                    menu.item(
                                                        PopupMenuItem::new("Rename…").on_click(
                                                            move |_, window, cx| {
                                                                let _ = owner.update(
                                                                    cx,
                                                                    |connections, cx| {
                                                                        connections.edit(
                                                                            Editor::Rename(id),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                            },
                                                        ),
                                                    )
                                                    .item(PopupMenuItem::new("Reconnect").on_click(
                                                        move |_, _, cx| {
                                                            let _ = dashboard.update(
                                                                cx,
                                                                |dashboard, cx| {
                                                                    dashboard.request_refresh(cx)
                                                                },
                                                            );
                                                        },
                                                    ))
                                                }
                                            }),
                                    )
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
                            .ghost()
                            .icon(assets::IconName::Plus)
                            .tooltip("Open or add server")
                            .accessibility_label("Open or add server")
                            .disabled(self.path.is_err())
                            .dropdown_menu_with_anchor(Anchor::TopRight, {
                                let owner = cx.weak_entity();
                                let recent: Vec<_> = self
                                    .profiles
                                    .recent
                                    .iter()
                                    .filter_map(|&index| {
                                        self.profiles
                                            .entries
                                            .get(index)
                                            .map(|profile| (index, profile.clone()))
                                    })
                                    .collect();
                                move |menu, _, _| {
                                    let editor = owner.clone();
                                    let mut menu =
                                        menu.item(PopupMenuItem::new("New Connection…").on_click(
                                            move |_, window, cx| {
                                                let _ = editor.update(cx, |connections, cx| {
                                                    connections.edit(Editor::Add, window, cx);
                                                });
                                            },
                                        ));
                                    if !recent.is_empty() {
                                        menu = menu.separator();
                                    }
                                    for (index, profile) in &recent {
                                        let index = *index;
                                        let owner = owner.clone();
                                        let name = profile.name.clone();
                                        let address = profile.address();
                                        let label = format!("{name}, {address}");
                                        menu = menu.item(
                                            PopupMenuItem::element(move |_, cx| {
                                                div()
                                                    .flex()
                                                    .w_full()
                                                    .items_center()
                                                    .gap_4()
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .whitespace_nowrap()
                                                            .text_ellipsis()
                                                            .child(name.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_color(cx.theme().muted_foreground)
                                                            .child(address.clone()),
                                                    )
                                            })
                                            .accessibility_label(label)
                                            .on_click(move |_, window, cx| {
                                                let _ = owner.update(cx, |connections, cx| {
                                                    connections.connect(index, window, cx);
                                                });
                                            }),
                                        );
                                    }
                                    menu
                                }
                            }),
                    )
                    .child(
                        Button::new("app-menu")
                            .ghost()
                            .icon(assets::IconName::Settings)
                            .tooltip("App Menu")
                            .accessibility_label("App Menu")
                            .dropdown_menu_with_anchor(Anchor::TopRight, {
                                let owner = cx.weak_entity();
                                let appearance = self.profiles.appearance;
                                let unavailable = self.path.is_err();
                                move |menu, window, cx| {
                                    let owner = owner.clone();
                                    menu.submenu("Appearance", window, cx, move |menu, _, _| {
                                        [
                                            (Appearance::System, "System"),
                                            (Appearance::Light, "Light"),
                                            (Appearance::Dark, "Dark"),
                                        ]
                                        .into_iter()
                                        .fold(
                                            menu,
                                            |menu, (mode, name)| {
                                                let owner = owner.clone();
                                                menu.item(
                                                    PopupMenuItem::new(name)
                                                        .checked(appearance == mode)
                                                        .disabled(unavailable)
                                                        .on_click(move |_, window, cx| {
                                                            let _ = owner.update(
                                                                cx,
                                                                |connections, cx| {
                                                                    connections.set_appearance(
                                                                        mode, window, cx,
                                                                    );
                                                                },
                                                            );
                                                        }),
                                                )
                                            },
                                        )
                                    })
                                    .link("Help", "https://beanstalkd.github.io/")
                                    .item(
                                        PopupMenuItem::new("About").on_click(|_, window, cx| {
                                            Self::show_about(window, cx);
                                        }),
                                    )
                                }
                            }),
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

        if !matches!(self.editor, Editor::Closed) {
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
                        Editor::Rename(_) => "Rename Connection",
                        _ => "New Connection",
                    }))
                    .child(div().child("Name").child(Input::new(&self.name)))
                    .when(matches!(self.editor, Editor::Add), |form| {
                        form.child(div().child("Host").child(Input::new(&self.host)))
                            .child(
                                div()
                                    .w(px(120.))
                                    .child("Port")
                                    .child(Input::new(&self.port)),
                            )
                    })
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("save-connection")
                                    .primary()
                                    .label(if matches!(self.editor, Editor::Add) {
                                        "Save and Connect"
                                    } else {
                                        "Rename"
                                    })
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
