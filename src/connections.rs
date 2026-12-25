use std::path::PathBuf;

use gpui_kit::{
    base::{Disableable, Selectable, StyledExt},
    component::{
        ActiveTheme, Icon, Theme, ThemeMode, WindowExt,
        button::ButtonVariants,
        dialog::DialogId,
        input::{Input, InputState},
        menu::{DropdownMenu, PopupMenuItem},
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    APP_ICON, ConnectionStatus, Dashboard, button,
    profiles::{self, ActivityTimezone, Appearance, Profile, Profiles},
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
    _appearance_subscription: Subscription,
    editor: Editor,
    editor_dialog: Option<DialogId>,
    editor_scroll: ScrollHandle,
    profiles_scroll: ScrollHandle,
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
            _appearance_subscription: appearance_subscription,
            editor: Editor::Closed,
            editor_dialog: None,
            editor_scroll: ScrollHandle::new(),
            profiles_scroll: ScrollHandle::new(),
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
                                    button("about-source")
                                        .link()
                                        .px_0()
                                        .label("Source code")
                                        .on_click(|_, _, cx| {
                                            cx.open_url("https://github.com/godsarmy/beanstalkd-gpui");
                                        }),
                                )
                                .child(
                                    button("about-license")
                                        .link()
                                        .px_0()
                                        .label("Apache License 2.0")
                                        .on_click(|_, _, cx| {
                                            cx.open_url("https://github.com/godsarmy/beanstalkd-gpui/blob/main/LICENSE");
                                        }),
                                ),
                        )
                        .child(
                            button("about-close")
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
        self.deactivate(window, cx);
        self.active_tab = Some(self.tabs.len());
        self.tabs.push(Self::build_tab(
            name,
            address,
            profile,
            &self.profiles,
            window,
            cx,
        ));
        cx.notify();
    }

    fn build_tab(
        name: String,
        address: String,
        profile: Option<usize>,
        profiles: &Profiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ServerTab {
        let connections = cx.weak_entity();
        let dashboard = cx.new(|cx| {
            Dashboard::new(
                address,
                connections,
                profiles.refresh_seconds,
                profiles.activity_timezone,
                window,
                cx,
            )
        });
        let subscription = cx.observe(&dashboard, |_, _, cx| cx.notify());
        ServerTab {
            name,
            profile,
            dashboard,
            _status_subscription: subscription,
        }
    }

    fn deactivate(&self, window: &Window, cx: &mut Context<Self>) {
        if let Some(index) = self.active_tab {
            self.tabs[index]
                .dashboard
                .update(cx, |dashboard, cx| dashboard.deactivate(window, cx));
        }
    }

    fn select_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tab != Some(index) {
            self.deactivate(window, cx);
            self.active_tab = Some(index);
            self.tabs[index]
                .dashboard
                .update(cx, |dashboard, cx| dashboard.activate(window, cx));
        }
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

    fn request_close(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|tab| tab.dashboard.entity_id() == id) else {
            return;
        };
        if let Some(warning) = tab.dashboard.read(cx).close_warning(cx) {
            let owner = cx.weak_entity();
            crate::jobs::confirm(
                window,
                cx,
                "Close tab",
                format!("Close {}? {warning}", tab.name),
                false,
                |_| true,
                move |cx| {
                    let _ = owner.update(cx, |connections, cx| connections.close_tab(id, cx));
                },
            );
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
        self.active_tab = match self.active_tab {
            Some(active) if self.tabs.is_empty() || active == index => {
                self.tabs.len().checked_sub(1).map(|last| index.min(last))
            }
            Some(active) if active > index => Some(active - 1),
            active => active,
        };
        if let Some(index) = self.active_tab {
            self.tabs[index]
                .dashboard
                .update(cx, |dashboard, _| dashboard.active = true);
        }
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
        });
        if matches!(editor, Editor::Add) {
            self.host
                .update(cx, |state, cx| state.set_value("127.0.0.1", window, cx));
            self.port
                .update(cx, |state, cx| state.set_value("11300", window, cx));
        }
        self.editor_scroll.set_offset(point(px(0.), px(0.)));
        let owner = cx.weak_entity();
        let title = if matches!(editor, Editor::Add) {
            "New connection"
        } else {
            "Rename connection"
        };
        self.editor_dialog = Some(window.open_dialog(cx, move |dialog, window, cx| {
            let form = owner.upgrade().map(|owner| {
                owner.update(cx, |connections, cx| connections.editor_form(window, cx))
            });
            let owner = owner.clone();
            dialog
                .title(title)
                .centered()
                .width(px(460.))
                .close_button(false)
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, cx| {
                    let _ = owner.update(cx, |connections, cx| {
                        connections.editor = Editor::Closed;
                        connections.editor_dialog = None;
                        connections.error = None;
                        cx.notify();
                    });
                    true
                })
                .child(div().children(form))
        }));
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
            let (input, index) = if Profile::validated_name(&self.name.read(cx).value()).is_err() {
                (&self.name, 0)
            } else if matches!(self.editor, Editor::Add)
                && Profile::validated_host(&self.host.read(cx).value()).is_err()
            {
                (&self.host, 1)
            } else if matches!(self.editor, Editor::Add)
                && Profile::validated_port(&self.port.read(cx).value()).is_err()
            {
                (&self.port, 2)
            } else {
                (&self.name, 0)
            };
            self.editor_scroll.scroll_to_item(index);
            input.read(cx).focus_handle(cx).focus(window, cx);
            self.error = Some(error);
        }
        if matches!(self.editor, Editor::Closed)
            && let Some(id) = self.editor_dialog.take()
        {
            window.close_dialog_by_id(id, cx);
        }
        cx.notify();
    }

    fn editor_form(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .relative()
                    .vertical_scrollbar(&self.editor_scroll)
                    .child(
                        div()
                            .id("connection-fields")
                            .flex()
                            .flex_col()
                            .gap_2()
                            .max_h(
                                window.viewport_size().height
                                    - px(if self.error.is_some() { 200. } else { 155. }),
                            )
                            .overflow_y_scroll()
                            .track_scroll(&self.editor_scroll)
                            .pr_3()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child("Name")
                                    .child(Input::new(&self.name)),
                            )
                            .when(matches!(self.editor, Editor::Add), |form| {
                                form.child(
                                    div()
                                        .flex_shrink_0()
                                        .child("Host")
                                        .child(Input::new(&self.host)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .w(px(120.))
                                        .child("Port")
                                        .child(Input::new(&self.port)),
                                )
                            }),
                    ),
            )
            .children(self.error.as_ref().map(|error| {
                div()
                    .id("connection-validation")
                    .max_h(px(42.))
                    .overflow_y_scroll()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("cancel-connection")
                            .label("Cancel")
                            .on_click(cx.listener(|connections, _, window, cx| {
                                connections.editor = Editor::Closed;
                                connections.editor_dialog = None;
                                connections.error = None;
                                window.close_dialog(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        button("save-connection")
                            .primary()
                            .label(if matches!(self.editor, Editor::Add) {
                                "Save and Connect"
                            } else {
                                "Rename"
                            })
                            .on_click(cx.listener(|connections, _, window, cx| {
                                connections.save_editor(window, cx)
                            })),
                    ),
            )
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
            self.select_tab(tab, window, cx);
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

    fn saved_connections(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(
                self.profiles
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(index, profile)| {
                        button(("saved-connection", index))
                            .ghost()
                            .flex_shrink_0()
                            .label(format!("{} · {}", profile.name, profile.address()))
                            .on_click(cx.listener(move |connections, _, window, cx| {
                                connections.connect(index, window, cx);
                            }))
                    }),
            )
    }

    fn open_profiles(&self, window: &mut Window, cx: &mut Context<Self>) {
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            let content = owner
                .update(cx, |connections, cx| {
                    div()
                        .relative()
                        .vertical_scrollbar(&connections.profiles_scroll)
                        .child(
                            div()
                                .id("saved-profiles")
                                .max_h(window.viewport_size().height - px(155.))
                                .overflow_y_scroll()
                                .track_scroll(&connections.profiles_scroll)
                                .when(connections.profiles.entries.is_empty(), |list| {
                                    list.child("No saved connections.")
                                })
                                .children(connections.profiles.entries.iter().enumerate().map(
                                    |(index, profile)| {
                                        button(("profile", index))
                                            .ghost()
                                            .w_full()
                                            .justify_start()
                                            .label(format!(
                                                "{} · {}",
                                                profile.name,
                                                profile.address()
                                            ))
                                            .on_click(cx.listener(
                                                move |connections, _, window, cx| {
                                                    window.close_dialog(cx);
                                                    connections.connect(index, window, cx);
                                                },
                                            ))
                                    },
                                )),
                        )
                })
                .ok();
            dialog
                .title("All connections")
                .centered()
                .width(px(460.))
                .child(div().children(content))
                .footer(
                    div().flex().justify_end().child(
                        button("close-profiles")
                            .label("Close")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
    }

    fn edit_refresh_interval(&self, window: &mut Window, cx: &mut Context<Self>) {
        let seconds = self.profiles.refresh_seconds.to_string();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(seconds));
        let error = cx.new(|_| None::<String>);
        let owner = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let field = input.clone();
            let feedback = error.clone();
            let owner = owner.clone();
            dialog
                .title("Auto-refresh interval")
                .centered()
                .width(px(390.))
                .overlay_closable(false)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(
                    div()
                        .child("Seconds between refreshes")
                        .child(Input::new(&input))
                        .children(error.read(cx).iter().cloned()),
                )
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            button("cancel-refresh-interval")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            button("save-refresh-interval")
                                .primary()
                                .label("Save")
                                .on_click(move |_, window, cx| {
                                    let Ok(seconds @ 1..) =
                                        field.read(cx).value().trim().parse::<u32>()
                                    else {
                                        feedback.update(cx, |error, cx| {
                                            *error = Some(
                                                "Enter a positive whole number of seconds.".into(),
                                            );
                                            cx.notify();
                                        });
                                        field.update(cx, |input, cx| input.focus(window, cx));
                                        window.refresh();
                                        return;
                                    };
                                    let result = owner.update(cx, |connections, cx| {
                                        let mut updated = connections.profiles.clone();
                                        updated.refresh_seconds = seconds;
                                        if !connections.persist(updated, cx) {
                                            return connections.error.clone();
                                        }
                                        None
                                    });
                                    match result {
                                        Ok(None) => window.close_dialog(cx),
                                        Ok(Some(message)) => {
                                            feedback.update(cx, |error, cx| {
                                                *error = Some(message);
                                                cx.notify();
                                            });
                                            window.refresh();
                                        }
                                        Err(_) => window.close_dialog(cx),
                                    }
                                }),
                        ),
                )
        });
    }

    pub(crate) fn recent_sent_tubes(&self, address: &str) -> &[String] {
        self.profiles.recent_sent_tubes(address)
    }

    pub(crate) fn record_sent_tube(&mut self, address: &str, tube: String, cx: &mut Context<Self>) {
        let mut updated = self.profiles.clone();
        updated.record_sent_tube(address, tube);
        if updated != self.profiles && !self.persist(updated.clone(), cx) {
            self.profiles = updated;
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
                if updated.refresh_seconds != self.profiles.refresh_seconds {
                    for tab in &self.tabs {
                        tab.dashboard.update(cx, |dashboard, cx| {
                            dashboard.set_refresh_interval(updated.refresh_seconds, cx)
                        });
                    }
                }
                if updated.activity_timezone != self.profiles.activity_timezone {
                    for tab in &self.tabs {
                        tab.dashboard.update(cx, |dashboard, cx| {
                            dashboard.activity_timezone = updated.activity_timezone;
                            cx.notify();
                        });
                    }
                }
                self.profiles = updated;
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
        let panel = div()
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
                                let theme = cx.theme();
                                let (status, icon, color) =
                                    match tab.dashboard.read(cx).connection_status() {
                                        ConnectionStatus::Connected => (
                                            "Connected",
                                            assets::IconName::CircleCheck,
                                            theme.success,
                                        ),
                                        ConnectionStatus::Connecting => (
                                            "Connecting",
                                            assets::IconName::Clock,
                                            theme.muted_foreground,
                                        ),
                                        ConnectionStatus::Offline => {
                                            ("Offline", assets::IconName::CircleX, theme.danger)
                                        }
                                    };
                                let status_label = format!("{} · {status}", tab.name);
                                let selected = self.active_tab == Some(index);
                                let reservation =
                                    tab.dashboard.read(cx).worker.read(cx).reserved_job_id();
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .border_1()
                                    .border_color(border)
                                    .rounded_md()
                                    .child(
                                        button(("server-tab", id))
                                            .ghost()
                                            .max_w(px(235.))
                                            .icon(Icon::from(icon).text_color(color))
                                            .label(tab.name.clone())
                                            .accessibility_label(status_label.clone())
                                            .tooltip(status_label)
                                            .selected(selected)
                                            .on_click(cx.listener(
                                                move |connections, _, window, cx| {
                                                    connections.select_tab(index, window, cx)
                                                },
                                            )),
                                    )
                                    .children(reservation.map(|id| {
                                        div().px_1().text_sm().child(format!("Reserved #{id}"))
                                    }))
                                    .child(
                                        button(("tab-actions", id))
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
                                        button(("close-tab", id))
                                            .ghost()
                                            .label("×")
                                            .accessibility_label(format!("Close {} tab", tab.name))
                                            .on_click(cx.listener(
                                                move |connections, _, window, cx| {
                                                    connections.request_close(id, window, cx)
                                                },
                                            )),
                                    )
                            })),
                    )
                    .child(
                        button("new-server-tab")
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
                                        menu.item(PopupMenuItem::new("New connection").on_click(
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
                                    let all = owner.clone();
                                    menu.separator().item(
                                        PopupMenuItem::new("All connections").on_click(
                                            move |_, window, cx| {
                                                let _ = all.update(cx, |connections, cx| {
                                                    connections.open_profiles(window, cx)
                                                });
                                            },
                                        ),
                                    )
                                }
                            }),
                    )
                    .child(
                        button("app-menu")
                            .ghost()
                            .icon(assets::IconName::Settings)
                            .tooltip("Settings")
                            .accessibility_label("Settings")
                            .dropdown_menu_with_anchor(Anchor::TopRight, {
                                let owner = cx.weak_entity();
                                let appearance = self.profiles.appearance;
                                let activity_timezone = self.profiles.activity_timezone;
                                let unavailable = self.path.is_err();
                                move |menu, window, cx| {
                                    let owner = owner.clone();
                                    let interval_owner = owner.clone();
                                    let timezone_owner = owner.clone();
                                    menu.item(
                                        PopupMenuItem::new("Auto-refresh interval…")
                                            .disabled(unavailable)
                                            .on_click(move |_, window, cx| {
                                                let _ =
                                                    interval_owner.update(cx, |connections, cx| {
                                                        connections
                                                            .edit_refresh_interval(window, cx)
                                                    });
                                            }),
                                    )
                                    .submenu(
                                        "Activity timestamps",
                                        window,
                                        cx,
                                        move |menu, _, _| {
                                            [
                                                (ActivityTimezone::Utc, "UTC"),
                                                (ActivityTimezone::Local, "Local time"),
                                            ]
                                            .into_iter()
                                            .fold(
                                                menu,
                                                |menu, (timezone, label)| {
                                                    let owner = timezone_owner.clone();
                                                    menu.item(
                                                        PopupMenuItem::new(label)
                                                            .checked(activity_timezone == timezone)
                                                            .disabled(unavailable)
                                                            .on_click(move |_, _, cx| {
                                                                let _ = owner.update(
                                                                    cx,
                                                                    |connections, cx| {
                                                                        let mut updated =
                                                                            connections
                                                                                .profiles
                                                                                .clone();
                                                                        updated.activity_timezone =
                                                                            timezone;
                                                                        connections
                                                                            .persist(updated, cx);
                                                                    },
                                                                );
                                                            }),
                                                    )
                                                },
                                            )
                                        },
                                    )
                                    .submenu("Appearance", window, cx, move |menu, _, _| {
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
        let panel = panel.children(
            self.error
                .as_ref()
                .filter(|_| self.editor_dialog.is_none())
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
                        empty.child(
                            div()
                                .id("connection-home")
                                .size_full()
                                .overflow_y_scroll()
                                .child(
                                div()
                                    .p_5()
                                    .flex()
                                    .flex_col()
                                    .items_start()
                                    .gap_2()
                                    .child(
                                        button("new-connection")
                                            .primary()
                                            .label("New connection")
                                            .disabled(self.path.is_err())
                                            .on_click(cx.listener(|connections, _, window, cx| {
                                                connections.edit(Editor::Add, window, cx);
                                            })),
                                    )
                                    .child("For a local server, use host 127.0.0.1 and port 11300.")
                                    .when(!self.profiles.entries.is_empty(), |home| {
                                        home.child("Saved connections")
                                            .child(self.saved_connections(cx))
                                    }),
                            ),
                        )
                    }),
            )
    }
}
