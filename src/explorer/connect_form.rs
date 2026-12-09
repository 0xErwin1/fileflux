//! The Connect to Server form: what each protocol shows, the recent servers
//! and the keyring caption (pure, unit tested), and the form's view, built
//! from Bolt's modal, input, dropdown, checkbox and button like the other
//! dialogs of the explorer. The address it builds comes from
//! [`fileflux::core::network::build_uri`]; nothing here forms an address.

use bolt::controls::{Button, Checkbox, Input};
use bolt::tokens::Spacing;
use fileflux::core::bookmarks::NetworkBookmark;
use fileflux::core::network::{FormField, Protocol, ServerUri, preview};
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px,
};

use super::network::{ConnectDialog, ConnectFlag, TestStatus};
use super::scale;
use super::view::Explorer;

/// The caption under Remember password while the keyring is unknown.
pub(crate) const KEYRING_CHECKING: &str = "Checking the system keyring\u{2026}";
/// The caption when a keyring keeps the password.
pub(crate) const KEYRING_SAVED: &str = "Saved in the system keyring, never in the address.";
/// The caption when there is no keyring.
pub(crate) const KEYRING_MISSING: &str = "No keyring found: the password is asked for each time.";
/// What SFTP says about keys.
const SSH_HINT: &str =
    "SSH keys come from ssh-agent and ~/.ssh/config; there is no key file to pick.";
/// What Nextcloud says about two-factor authentication.
const APP_HINT: &str = "With two-factor authentication on, create an app password in your \
     Nextcloud security settings and use it here.";

/// Which fields the form shows for a protocol.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FormLayout {
    pub(crate) host_label: &'static str,
    pub(crate) share: bool,
    pub(crate) folder: Option<&'static str>,
    /// The Nextcloud path, derived from the user.
    pub(crate) derived: bool,
    pub(crate) domain: bool,
    pub(crate) user: bool,
    pub(crate) password: bool,
    pub(crate) remember: bool,
    pub(crate) ssh_hint: bool,
    pub(crate) app_hint: bool,
}

/// The fields for `protocol`; `guest` (the guest or anonymous box) hides the
/// user, the password and the domain.
pub(crate) fn layout(protocol: Protocol, guest: bool) -> FormLayout {
    let account = !(guest && protocol.anonymous_label().is_some());
    FormLayout {
        host_label: if protocol == Protocol::Nextcloud {
            "Server"
        } else {
            "Host"
        },
        share: protocol == Protocol::Smb,
        folder: match protocol {
            Protocol::Nextcloud => None,
            Protocol::Dav | Protocol::Davs => Some("Path"),
            _ => Some("Folder"),
        },
        derived: protocol == Protocol::Nextcloud,
        domain: protocol == Protocol::Smb && account,
        user: account,
        password: account,
        remember: account,
        ssh_hint: protocol == Protocol::Sftp,
        app_hint: protocol == Protocol::Nextcloud,
    }
}

/// The greyed examples of every field: the one place they are written.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Placeholders {
    pub(crate) name: &'static str,
    pub(crate) host: &'static str,
    pub(crate) port: String,
    pub(crate) share: &'static str,
    pub(crate) folder: &'static str,
    pub(crate) domain: &'static str,
    pub(crate) user: &'static str,
}

/// The examples for `protocol`.
pub(crate) fn placeholders(protocol: Protocol) -> Placeholders {
    Placeholders {
        name: "Optional: shown in the sidebar",
        host: match protocol {
            Protocol::Smb | Protocol::Dav => "nas.local",
            Protocol::Davs | Protocol::Nextcloud => "cloud.example.org",
            _ => "files.example.org",
        },
        port: protocol
            .default_port()
            .map_or_else(|| "Optional".to_owned(), |port| port.to_string()),
        share: "media",
        folder: match protocol {
            Protocol::Smb => "photos/2026",
            Protocol::Dav | Protocol::Davs => "/remote.php/dav/files/ana/",
            Protocol::Ftp | Protocol::Ftps => "/pub",
            _ => "/home/ana",
        },
        domain: "WORKGROUP",
        user: "ana",
    }
}

/// Whether Remember password can be checked, and the caption under it.
/// `available` is `None` until the keyring was probed.
pub(crate) fn keyring_note(available: Option<bool>) -> (bool, &'static str) {
    match available {
        None => (false, KEYRING_CHECKING),
        Some(true) => (true, KEYRING_SAVED),
        Some(false) => (false, KEYRING_MISSING),
    }
}

/// A server of the dialog's list: saved as a bookmark, or only connected to
/// in this session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecentServer {
    pub(crate) uri: ServerUri,
    pub(crate) title: Option<String>,
    pub(crate) saved: bool,
}

impl RecentServer {
    pub(crate) fn name(&self) -> String {
        self.uri.label(self.title.as_deref())
    }
}

/// The saved servers, then the session's quick picks that are not saved,
/// newest first; an address that does not parse is dropped.
pub(crate) fn recent_rows(bookmarks: &[NetworkBookmark], session: &[String]) -> Vec<RecentServer> {
    let mut rows: Vec<RecentServer> = bookmarks
        .iter()
        .map(|bookmark| RecentServer {
            uri: bookmark.uri.clone(),
            title: bookmark.title.clone(),
            saved: true,
        })
        .collect();
    for text in session {
        if let Ok(uri) = ServerUri::parse(text)
            && !rows.iter().any(|row| row.uri.same_as(&uri))
        {
            rows.push(RecentServer {
                uri,
                title: None,
                saved: false,
            });
        }
    }
    rows
}

/// What a click on a server of the list does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    /// A saved server connects, with its saved password.
    Connect,
    /// A server of this session fills the form.
    Fill,
}

/// What clicking `server` does.
pub(crate) fn pick_for(server: &RecentServer) -> Pick {
    if server.saved {
        Pick::Connect
    } else {
        Pick::Fill
    }
}

/// The dialog's body: the recent servers on the left, the form and the
/// address preview on the right.
pub(crate) fn render(
    this: &Explorer,
    state: &ConnectDialog,
    weak: &WeakEntity<Explorer>,
    cx: &mut Context<Explorer>,
) -> AnyElement {
    let colors = bolt::colors(cx);
    let mono = bolt::fonts::editor_family(cx);
    let form = state.form(cx);
    let fields = layout(state.protocol, state.anonymous);
    let (enabled, caption) = keyring_note(this.network.keyring.available());
    let error_for = |field: FormField| {
        state
            .error
            .as_ref()
            .filter(|error| error.field == field)
            .map(|error| error.message.clone())
    };
    let labelled = |label: &'static str, content: AnyElement| {
        div()
            .flex()
            .items_start()
            .gap(Spacing::MD)
            .child(
                div()
                    .w(px(104.0))
                    .flex_none()
                    .pt(px(6.0))
                    .text_size(px(scale::caption(cx)))
                    .text_color(colors.foreground)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(content))
            .into_any_element()
    };
    let field = |label: &'static str,
                 id: &'static str,
                 input: &gpui::Entity<bolt::controls::InputState>,
                 error: Option<String>| {
        labelled(
            label,
            Input::new(input)
                .id(id)
                .aria_label(label)
                .w_full()
                .small()
                .error(error)
                .into_any_element(),
        )
    };
    let caption_line = |text: &'static str| {
        div()
            .text_size(px(scale::caption(cx)))
            .text_color(colors.muted)
            .child(text)
            .into_any_element()
    };
    let flag = |id: &'static str,
                label: &'static str,
                checked: bool,
                disabled: bool,
                which: ConnectFlag| {
        let weak = weak.clone();
        Checkbox::new(id)
            .checked(checked)
            .disabled(disabled)
            .label(label)
            .on_click(move |value, _window, cx| {
                let value = *value;
                if let Err(error) = weak.update(cx, |this, cx| {
                    this.set_connect_flag(which, value, cx);
                }) {
                    log::debug!("the dialog outlived its explorer: {error}");
                }
            })
            .into_any_element()
    };

    let recent: Vec<AnyElement> = state
        .recent
        .iter()
        .enumerate()
        .map(|(index, server)| {
            let pick = weak.clone();
            div()
                .id(("explorer-connect-recent", index))
                .flex()
                .flex_col()
                .px(Spacing::MD)
                .py(px(6.0))
                .cursor_pointer()
                .hover(|row| row.bg(colors.line))
                .child(
                    div()
                        .truncate()
                        .text_color(colors.strong)
                        .child(if server.saved {
                            format!("{} \u{b7} saved", server.name())
                        } else {
                            server.name()
                        }),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(mono.clone())
                        .text_size(px(scale::mono(cx)))
                        .text_color(colors.muted)
                        .child(server.uri.to_string()),
                )
                .on_click(move |_event, window, cx| {
                    if let Err(error) = pick.update(cx, |this, cx| {
                        this.pick_recent_server(index, window, cx);
                    }) {
                        log::debug!("the dialog outlived its explorer: {error}");
                    }
                })
                .into_any_element()
        })
        .collect();
    let left = div()
        .w(px(232.0))
        .flex_none()
        .flex()
        .flex_col()
        .gap(Spacing::SM)
        .pr(Spacing::MD)
        .border_r_1()
        .border_color(colors.line)
        .child(
            div()
                .text_size(px(scale::header(cx)))
                .text_color(colors.muted)
                .child("Recent servers"),
        )
        .children(recent)
        .child(div().px(Spacing::MD).child(caption_line(
            "Saved servers and the ones connected to this session. Passwords are never listed.",
        )));

    let mut right = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(Spacing::MD)
        .child(field("Name", "explorer-connect-name", &state.name, None))
        .child(labelled(
            "Protocol",
            div().child(state.menu.clone()).into_any_element(),
        ))
        .child(field(
            fields.host_label,
            "explorer-connect-host",
            &state.host,
            error_for(FormField::Host),
        ));
    right = right.child(field(
        "Port",
        "explorer-connect-port",
        &state.port,
        error_for(FormField::Port),
    ));
    if fields.share {
        right = right.child(field(
            "Share",
            "explorer-connect-share",
            &state.share,
            error_for(FormField::Share),
        ));
    }
    if let Some(label) = fields.folder {
        right = right.child(field(label, "explorer-connect-path", &state.path, None));
    }
    if fields.derived {
        let user = form.user.trim();
        right = right.child(labelled(
            "Path (derived)",
            div()
                .font_family(mono.clone())
                .text_size(px(scale::mono(cx)))
                .text_color(colors.muted)
                .child(format!(
                    "/remote.php/dav/files/{}/",
                    if user.is_empty() { "user" } else { user }
                ))
                .into_any_element(),
        ));
    }
    if let Some(label) = state.protocol.anonymous_label() {
        right = right.child(flag(
            "explorer-connect-anonymous",
            label,
            state.anonymous,
            false,
            ConnectFlag::Anonymous,
        ));
    }
    if fields.domain {
        right = right.child(field(
            "Domain or workgroup",
            "explorer-connect-domain",
            &state.domain,
            error_for(FormField::Domain),
        ));
    }
    if fields.user {
        right = right.child(field(
            "User",
            "explorer-connect-user",
            &state.user,
            error_for(FormField::User),
        ));
    }
    if fields.password {
        let reveal = weak.clone();
        right = right.child(labelled(
            "Password",
            div()
                .flex()
                .items_start()
                .gap(Spacing::SM)
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&state.password)
                            .id("explorer-connect-password")
                            .aria_label("Password")
                            .secret(true)
                            .w_full()
                            .small(),
                    ),
                )
                .child(
                    Button::new(
                        "explorer-connect-reveal",
                        if state.reveal { "Hide" } else { "Show" },
                    )
                    .secondary()
                    .on_click(move |_event, window, cx| {
                        if let Err(error) = reveal.update(cx, |this, cx| {
                            this.toggle_connect_reveal(window, cx);
                        }) {
                            log::debug!("the dialog outlived its explorer: {error}");
                        }
                    }),
                )
                .into_any_element(),
        ));
    }
    if fields.remember {
        right = right
            .child(flag(
                "explorer-connect-remember",
                "Remember password",
                state.remember && enabled,
                !enabled,
                ConnectFlag::Remember,
            ))
            .child(caption_line(caption));
    }
    if fields.ssh_hint {
        right = right.child(caption_line(SSH_HINT));
    }
    if fields.app_hint {
        right = right.child(caption_line(APP_HINT));
    }
    let address = div()
        .flex()
        .items_center()
        .gap(Spacing::MD)
        .pt(Spacing::MD)
        .border_t_1()
        .border_color(colors.line)
        .child(
            div()
                .flex_none()
                .text_size(px(scale::caption(cx)))
                .text_color(colors.foreground)
                .child("Address"),
        )
        .child(
            div()
                .id("explorer-connect-preview")
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(mono)
                .text_size(px(scale::mono(cx)))
                .text_color(colors.strong)
                .child(preview(&form)),
        );
    // The connection test's result, or what is running.
    let status = this.network.test.as_ref().map(|status| {
        let (text, color) = match status {
            TestStatus::Running => ("Testing the connection\u{2026}".to_owned(), colors.muted),
            TestStatus::Works(text) => (text.clone(), colors.success),
            TestStatus::Failed(message) => (message.clone(), colors.danger),
        };
        div()
            .id("explorer-connect-status")
            .text_size(px(scale::caption(cx)))
            .text_color(color)
            .child(text)
    });
    div()
        .flex()
        .flex_col()
        .gap(Spacing::MD)
        .child(div().flex().gap(Spacing::MD).child(left).child(right))
        .child(address)
        .children(status)
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn saved(text: &str, title: Option<&str>) -> NetworkBookmark {
        NetworkBookmark {
            uri: ServerUri::parse(text).expect("valid"),
            title: title.map(str::to_owned),
        }
    }

    #[test]
    fn each_protocol_shows_its_own_fields() {
        let sftp = layout(Protocol::Sftp, false);
        assert!(sftp.user && sftp.password && sftp.ssh_hint);
        assert!(!sftp.share && !sftp.domain && !sftp.app_hint);
        assert_eq!((sftp.host_label, sftp.folder), ("Host", Some("Folder")));

        let smb = layout(Protocol::Smb, false);
        assert!(smb.share && smb.domain && smb.user);

        let dav = layout(Protocol::Davs, false);
        assert!(dav.user && !dav.share);
        assert_eq!(dav.folder, Some("Path"));

        let cloud = layout(Protocol::Nextcloud, false);
        assert_eq!(cloud.host_label, "Server");
        assert!(cloud.derived && cloud.app_hint && cloud.user);
        assert_eq!(cloud.folder, None);
    }

    #[test]
    fn guest_and_anonymous_hide_the_account_and_the_password() {
        for protocol in [Protocol::Smb, Protocol::Ftp, Protocol::Ftps] {
            let guest = layout(protocol, true);
            assert!(
                !guest.user && !guest.password && !guest.domain && !guest.remember,
                "{protocol:?}"
            );
        }
        let sftp = layout(Protocol::Sftp, true);
        assert!(sftp.user && sftp.password, "sftp has no anonymous box");
    }

    #[test]
    fn a_saved_server_connects_and_a_session_one_fills_the_form() {
        let rows = recent_rows(&[saved("sftp://ana@h/srv", None)], &["ftp://x/".to_owned()]);
        assert_eq!(
            rows.iter().map(pick_for).collect::<Vec<_>>(),
            [Pick::Connect, Pick::Fill]
        );
    }

    #[test]
    fn the_keyring_caption_follows_the_probe() {
        assert_eq!(keyring_note(None), (false, KEYRING_CHECKING));
        assert_eq!(keyring_note(Some(true)), (true, KEYRING_SAVED));
        assert_eq!(
            keyring_note(Some(false)),
            (
                false,
                "No keyring found: the password is asked for each time."
            )
        );
    }

    #[test]
    fn placeholders_follow_the_protocol() {
        assert_eq!(placeholders(Protocol::Sftp).port, "22");
        assert_eq!(placeholders(Protocol::Ftp).port, "21");
        assert_eq!(placeholders(Protocol::Smb).port, "Optional");
        assert_eq!(placeholders(Protocol::Davs).port, "443");
        let smb = placeholders(Protocol::Smb);
        assert_eq!(
            (smb.host, smb.share, smb.folder, smb.domain, smb.user),
            ("nas.local", "media", "photos/2026", "WORKGROUP", "ana")
        );
    }

    #[test]
    fn a_session_server_spelled_with_its_default_port_is_the_saved_one() {
        let bookmarks = [saved("sftp://ana@h:22/srv", None)];
        let rows = recent_rows(&bookmarks, &["sftp://ana@h/srv".to_owned()]);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows.first().is_some_and(|row| row.saved));
    }

    #[test]
    fn saved_servers_come_first_and_the_session_adds_only_new_ones() {
        let bookmarks = [
            saved("sftp://ana@h/srv", Some("Work")),
            saved("smb://nas/m", None),
        ];
        let session = [
            "smb://nas/m".to_owned(),
            "ftp://x/".to_owned(),
            "not an address".to_owned(),
        ];
        let rows = recent_rows(&bookmarks, &session);
        assert_eq!(
            rows.iter()
                .map(|row| (row.uri.to_string(), row.saved))
                .collect::<Vec<_>>(),
            [
                ("sftp://ana@h/srv".to_owned(), true),
                ("smb://nas/m".to_owned(), true),
                ("ftp://x/".to_owned(), false),
            ]
        );
        assert_eq!(
            rows.first().map(RecentServer::name).as_deref(),
            Some("Work")
        );
        assert_eq!(rows.get(2).map(RecentServer::name).as_deref(), Some("x"));
    }
}
