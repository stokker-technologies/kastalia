/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Modal dialogs: a dimmed overlay, a titled card and a footer. Information dialogs end in a Close
// button; dialogs that do something end in Cancel and a Confirm button that names the action, with
// Esc as Cancel and Enter as Confirm.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogEntrance, DialogId};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use crate::components::{h_stack, v_stack};
use crate::theme::{Palette, mono_family, serif_family, ui};

/* === Constants === */

/// The width of an ordinary dialog.
const DIALOG_WIDTH: f32 = 440.;

/* === Macros === */

/* === Type Aliases === */

/// Builds a dialog's body from the state it shows.
type Body = dyn Fn(&mut Window, &mut App) -> AnyElement;

/// Reads what a form's Confirm button is now.
type ConfirmState = dyn Fn(&App) -> Option<Confirm>;

/// Reads what a form is titled now.
type Title = dyn Fn(&App) -> SharedString;

/// What a form does when confirmed.
type Action = dyn Fn(&mut Window, &mut App);

/* === Structs === */

/// A dialog's Confirm button as it stands: what it says, whether it reads as dangerous, and whether
/// it can be pressed yet, such as before a required field is filled in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub label: SharedString,
    pub danger: bool,
    pub enabled: bool,
}

/// A dialog that does something: a body, then a footer with Cancel and a Confirm button. Esc, Cancel
/// and a click outside close it unchanged; Enter and Confirm run the action once Confirm is enabled.
pub struct Form {
    title: Rc<Title>,
    width: f32,
    body: Rc<Body>,
    confirm: Rc<ConfirmState>,
    on_confirm: Rc<Action>,
    on_dismiss: Rc<Action>,
    keep_open: bool,
    enter_confirms: bool,
    held: Rc<dyn Fn(&App) -> bool>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Confirm {
    /// The ordinary action of a dialog, such as Create Graph.
    pub fn primary(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            danger: false,
            enabled: true,
        }
    }

    /// An action that removes something, such as Delete Page.
    pub fn danger(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            danger: true,
            enabled: true,
        }
    }

    /// Enables the button only when `enabled` holds.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl Form {
    /// A form titled `title` that runs `on_confirm` when confirmed.
    pub fn new(title: impl Into<SharedString>, on_confirm: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        let title = title.into();
        Self {
            title: Rc::new(move |_| title.clone()),
            width: DIALOG_WIDTH,
            body: Rc::new(|_, _| div().into_any_element()),
            confirm: Rc::new(|_| Some(Confirm::primary("OK"))),
            on_confirm: Rc::new(on_confirm),
            on_dismiss: Rc::new(|_, _| {}),
            keep_open: false,
            enter_confirms: false,
            held: Rc::new(|_| false),
        }
    }

    /// The title, read again on every redraw, for a form with several steps.
    pub fn title(mut self, title: impl Fn(&App) -> SharedString + 'static) -> Self {
        self.title = Rc::new(title);
        self
    }

    /// Runs when the form is closed without its action, such as to stop waiting for something. Only
    /// for a form that is kept open by [`Self::keep_open`].
    pub fn on_dismiss(mut self, on_dismiss: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Rc::new(on_dismiss);
        self
    }

    /// The body, built again whenever the dialog redraws, so it should only read state.
    pub fn body(mut self, body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.body = Rc::new(body);
        self
    }

    /// The Confirm button, read again on every redraw so it can follow the body's state. `None`
    /// leaves only Cancel, for a step where the body's own buttons do the work.
    pub fn confirm(mut self, confirm: impl Fn(&App) -> Option<Confirm> + 'static) -> Self {
        self.confirm = Rc::new(confirm);
        self
    }

    /// A fixed Confirm button.
    pub fn action(self, confirm: Confirm) -> Self {
        self.confirm(move |_| Some(confirm.clone()))
    }

    /// Leaves closing to the action, for one that can fail and should show why, such as Create
    /// Graph with a name already taken.
    pub fn keep_open(mut self) -> Self {
        self.keep_open = true;
        self
    }

    /// Starts with none of the body's controls focused, for a body without a text field: Enter would
    /// otherwise press the first one instead of confirming.
    pub fn enter_confirms(mut self) -> Self {
        self.enter_confirms = true;
        self
    }

    /// While `held` says so, a click outside does not close the form, such as on a step that shows
    /// something only once. Esc and Cancel still do.
    pub fn hold(mut self, held: impl Fn(&App) -> bool + 'static) -> Self {
        self.held = Rc::new(held);
        self
    }

    /// Opens the form as a modal dialog.
    pub fn open(self, window: &mut Window, cx: &mut App) {
        self.open_with_entrance(DialogEntrance::SlideDown, window, cx);
    }

    /// Release resources owned by the body on dismissal, without retaining them for an exit animation.
    pub fn open_scoped(self, window: &mut Window, cx: &mut App) -> DialogId {
        self.open_with_entrance(DialogEntrance::None, window, cx)
    }

    fn open_with_entrance(self, entrance: DialogEntrance, window: &mut Window, cx: &mut App) -> DialogId {
        let Self {
            title,
            width,
            body,
            confirm,
            on_confirm,
            on_dismiss,
            keep_open,
            enter_confirms,
            held,
        } = self;
        let (resting, opening) = (cx.focus_handle(), Cell::new(enter_confirms));
        window.open_dialog(cx, move |dialog, window, cx| {
            let current = confirm(cx);
            let enter = (current.clone(), on_confirm.clone());
            let click = on_confirm.clone();
            let dismissed = on_dismiss.clone();
            if opening.replace(false) {
                resting.focus(window, cx);
            }
            frame(dialog, &title(cx), width)
                .overlay_closable(!held(cx))
                .on_close(move |_, window, cx| dismissed(window, cx))
                .entrance(entrance)
                .child(div().when(enter_confirms, |body| body.track_focus(&resting)).child(body(window, cx)))
                .on_ok(move |_, window, cx| {
                    // Enter Confirms Only What the Button Would: Nothing While It Is Disabled or Absent.
                    let (current, on_confirm) = (&enter.0, enter.1.clone());
                    if !current.as_ref().is_some_and(|confirm| confirm.enabled) {
                        return false;
                    }
                    if keep_open {
                        on_confirm(window, cx);
                        return false;
                    }
                    // The Action Runs Once the Dialog Has Closed, So It May Open Another.
                    window.defer(cx, move |window, cx| on_confirm(window, cx));
                    true
                })
                .footer(footer(
                    on_dismiss.clone(),
                    current.map(|confirm| {
                        let button =
                            Button::new("dialog-confirm").label(confirm.label).small().disabled(!confirm.enabled).child(hint("Enter"));
                        let button = if confirm.danger { button.danger() } else { button.primary() };
                        button.on_click(move |_, window, cx| {
                            if !keep_open {
                                window.close_dialog(cx);
                            }
                            click(window, cx);
                        })
                    }),
                ))
        })
    }
}

/* === Public Functions === */

/// Opens a modal dialog titled `title` whose body `body` builds. The body runs again whenever the
/// dialog redraws, so it should only read state, never create it.
pub fn open(
    window: &mut Window, cx: &mut App, title: impl Into<SharedString>, body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
) {
    open_sized(window, cx, title, DIALOG_WIDTH, body);
}

/// Opens a modal dialog like [`open`], `width` pixels wide, for dialogs with more to show, such as
/// Settings and its tabs.
pub fn open_sized(
    window: &mut Window, cx: &mut App, title: impl Into<SharedString>, width: f32,
    body: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
) {
    let title: SharedString = title.into();
    window.open_dialog(cx, move |dialog, window, cx| {
        frame(dialog, &title, width).child(body(window, cx)).footer(
            h_stack()
                .w_full()
                .justify_end()
                .child(Button::new("dialog-close").label("Close").small().outline().on_click(|_, window, cx| window.close_dialog(cx))),
        )
    });
}

/// Asks before an action that removes something, such as deleting a page: the dialog says what will
/// happen in `paragraphs`, and only its `action` button, styled as dangerous, goes ahead. Cancel, Esc
/// and a click outside leave everything as it was.
pub fn confirm(
    window: &mut Window, cx: &mut App, title: impl Into<SharedString>, paragraphs: Vec<SharedString>, action: impl Into<SharedString>,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
) {
    Form::new(title, on_confirm)
        .body(move |_, cx| {
            let palette = Palette::get(cx);
            v_stack()
                .gap_2()
                .text_size(ui(14.))
                .children(paragraphs.iter().enumerate().map(|(index, paragraph)| {
                    div().when(index > 0, |text| text.text_size(ui(13.)).text_color(palette.muted)).child(paragraph.clone())
                }))
                .into_any_element()
        })
        .action(Confirm::danger(action))
        .open(window, cx);
}

/// The About dialog: the organization pack's logo and name, who provides the build, version,
/// licence and links. A build under another name also says it is based on Kastalia.
pub fn about(window: &mut Window, cx: &mut App) {
    let pack = crate::pack::Pack::get(cx);
    open(window, cx, format!("About {}", pack.name()), move |_, cx| {
        let palette = Palette::get(cx);
        let link = |label: SharedString, url: SharedString| {
            div()
                .id(ElementId::Name(label.clone()))
                .text_color(palette.link)
                .cursor_pointer()
                .child(label)
                .on_click(move |_, _, cx| cx.open_url(&url))
        };
        let logo = pack.crisp_logo(crate::pack::Treatment::Transparent, palette.dark, ui(64.));
        let based = (pack.name() != crate::product!()).then_some(concat!("Based on ", crate::product!(), ", an open-source outliner."));
        let provider = pack.organization().map(|organization| {
            let name = match organization.unit.as_deref().filter(|unit| !unit.trim().is_empty()) {
                Some(unit) => format!("{} · {unit}", organization.name),
                None => organization.name.clone(),
            };
            h_stack().gap_1().child(div().text_color(palette.muted).child("Provided by")).child(
                match organization.website.clone().filter(|website| website.starts_with("https://")) {
                    Some(website) => link(name.into(), website.into()).into_any_element(),
                    None => div().child(name).into_any_element(),
                },
            )
        });
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .children(logo.map(|logo| img(logo).size(ui(64.))))
            .child(div().child("A desktop outliner for linked notes."))
            .children(based.map(|based| div().text_color(palette.muted).child(based)))
            .children(provider)
            .child(
                div()
                    .font_family(mono_family())
                    .text_size(ui(12.))
                    .text_color(palette.muted)
                    .child(format!("Version {} · Apache-2.0", env!("CARGO_PKG_VERSION"))),
            )
            .child(
                h_stack()
                    .gap_4()
                    .pt_1()
                    .child(link("Source".into(), env!("CARGO_PKG_REPOSITORY").into()))
                    .child(link("Licence".into(), "https://www.apache.org/licenses/LICENSE-2.0".into())),
            )
            .into_any_element()
    });
}

/* === Private Functions === */

/// The dialog every Kastalia dialog shares: its title, width, overlay and keyboard handling.
fn frame(dialog: Dialog, title: &SharedString, width: f32) -> Dialog {
    dialog
        .title(div().font_family(serif_family()).text_size(ui(20.)).font_weight(FontWeight::SEMIBOLD).child(title.clone()))
        .w(px(width))
        .overlay(true)
        .overlay_closable(true)
        .keyboard(true)
}

/// A form's footer: Cancel, which also runs `on_dismiss`, then the action when there is one, at the
/// bottom right.
fn footer(on_dismiss: Rc<Action>, confirm: Option<Button>) -> Div {
    h_stack()
        .w_full()
        .justify_end()
        .gap_2()
        .child(Button::new("dialog-cancel").label("Cancel").small().outline().child(hint("Esc")).on_click(move |_, window, cx| {
            on_dismiss(window, cx);
            window.close_dialog(cx);
        }))
        .children(confirm)
}

/// The key that presses a footer button, shown faintly inside it as Zed's dialogs do.
fn hint(key: &'static str) -> Div {
    div().ml_1p5().text_size(ui(11.)).opacity(0.6).child(key)
}

/* === Tests === */
