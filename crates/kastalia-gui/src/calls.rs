/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Typst calls in the block editor: coloured as code, and described on hover.
//
// While a block is edited, each `#name(…)[…]` call's name takes the theme's function colour, and
// its argument names, strings and numbers the colours code uses for them, so a call stands out from
// the prose around it. The colours are the editor's text decorations, set again whenever the text
// changes. Resting the pointer on a function's name shows a card under it with the call's
// signature, what the function does and each parameter, read from Typst's own documentation.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::input::{InlineToken, InputContent, InputHitArea, TextDecoration};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::theme::{Palette, mono_family, ui};
use kastalia_domain::file_block;
use kastalia_domain::markup::{self, CallTokenKind};
use kastalia_math::docs::{self, FunctionDocs, ParamDocs};

/* === Constants === */

/// How long the pointer rests on a name before its card shows.
const DELAY: Duration = Duration::from_millis(350);

/// The card's width.
const WIDTH: f32 = 420.;

/// The most parameters the card lists; the names of the rest follow.
const PARAMS: usize = 4;

/// The most left-out parameters named before the rest are counted.
const ALSO: usize = 8;

/// The card's greatest height, and its distance from the name.
const HEIGHT: f32 = 380.;
const GAP: f32 = 4.;

/* === Structs === */

/// The Typst calls in the edited text.
#[derive(Default)]
pub struct Calls {
    /// The function name under the pointer, for its docs card.
    pub(crate) docs: Option<CallDocs>,

    /// The text whose calls are coloured, so they are coloured once per change.
    pub(crate) marked: RefCell<String>,
}

/// The function name under the pointer in the editor, and whether its card shows yet.
pub struct CallDocs {
    /// The name's bytes in the editor's text, `#` included.
    pub range: Range<usize>,
    pub docs: Rc<FunctionDocs>,
    pub shown: bool,
    _wait: Task<()>,
}

/* === Implementations === */

impl Outliner {
    /// Colours the Typst calls in the editor's text and shows its files as cards, unless that text is
    /// already marked.
    pub(crate) fn mark_calls(&self, cx: &mut App) {
        let value = self.editor.read(cx).value().to_string();
        if *self.calls.marked.borrow() == value {
            return;
        }
        let decorations = decorations(&value, &self.palette);
        let files = files(&value);
        self.calls.marked.replace(value);
        self.editor.update(cx, |editor, cx| {
            editor.set_decorations(decorations, cx);
            // Refused While Text Is Being Composed, Which Keeps the Files It Had; the Next Change Asks Again.
            editor.set_tokens(files, cx).ok();
        });
    }

    /// Follows the pointer over the editor: a function's name starts its card's wait, anything else
    /// closes the card.
    pub(crate) fn hover_call(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let found = {
            let editor = self.editor.read(cx);
            match editor.hit_test(position).map(|hit| hit.area) {
                Some(InputHitArea::Text { offset, .. }) => {
                    let value = editor.value();
                    markup::call_name_at(&value, offset).map(|(range, name)| (used_arguments(&value, &range), range, name.to_owned()))
                }
                _ => None,
            }
        };
        let Some((used, range, name)) = found else {
            self.close_call_docs(cx);
            return;
        };
        if self.calls.docs.as_ref().is_some_and(|current| current.range == range) {
            return;
        }
        let Some(mut docs) = lookup(&name) else {
            self.close_call_docs(cx);
            return;
        };
        // The Arguments the Call Already Gives Come First, Then the Positional Ones, as Typst Orders Them.
        docs.params.sort_by_key(|param| (!used.contains(&param.name), !param.positional));
        let wait = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            this.update(cx, |this, cx| {
                if let Some(current) = this.calls.docs.as_mut() {
                    current.shown = true;
                    cx.notify();
                }
            })
            .ok();
        });
        let was_shown = self.calls.docs.as_ref().is_some_and(|current| current.shown);
        self.calls.docs = Some(CallDocs {
            range,
            docs: Rc::new(docs),
            shown: false,
            _wait: wait,
        });
        if was_shown {
            cx.notify();
        }
    }

    /// Closes the card, as typing, leaving the name or leaving the block does.
    pub(crate) fn close_call_docs(&mut self, cx: &mut Context<Self>) {
        if self.calls.docs.take().is_some_and(|current| current.shown) {
            cx.notify();
        }
    }

    /// The card of the function name under the pointer, once it has rested there: under the name, or
    /// above it when the window has no room below, so it never covers the name it describes.
    pub(crate) fn render_call_docs(&self, viewport: Pixels, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let current = self.calls.docs.as_ref().filter(|current| current.shown && self.editing.is_some())?;
        let bounds = self.editor.read(cx).range_to_bounds(&current.range)?;
        let (corner, at) = if bounds.bottom() + px(GAP + HEIGHT) <= viewport {
            (Anchor::TopLeft, point(bounds.left(), bounds.bottom() + px(GAP)))
        } else {
            (Anchor::BottomLeft, point(bounds.left(), bounds.top() - px(GAP)))
        };
        Some(
            deferred(anchored().anchor(corner).position(at).snap_to_window_with_margin(px(8.)).child(card(&current.docs, &self.palette)))
                .with_priority(2),
        )
    }
}

/* === Public Functions === */

/// `text` with each file in it as one unit, which the caret passes and Backspace removes whole.
fn files(text: &str) -> InputContent {
    file_block::spans(text).into_iter().fold(InputContent::new(text), |content, (range, held)| {
        let token = InlineToken::new(held.file.hash.clone(), &text[range.clone()]).with_label(held.file.name.clone());
        // One the Editor Cannot Show as a Unit Stays as Its Call.
        content.clone().with_token(range, token).unwrap_or(content)
    })
}

/// The text decorations that colour the Typst calls in `text`.
pub fn decorations(text: &str, palette: &Palette) -> Vec<TextDecoration> {
    markup::call_tokens(text)
        .into_iter()
        .map(|token| {
            let color = match token.kind {
                CallTokenKind::Function => palette.syntax.function,
                CallTokenKind::Argument => palette.syntax.property,
                CallTokenKind::String => palette.syntax.string,
                CallTokenKind::Number => palette.syntax.number,
                CallTokenKind::Tag => palette.syntax.tag,
                CallTokenKind::Variable => palette.syntax.kind,
            };
            TextDecoration::new(
                token.range,
                HighlightStyle {
                    color: Some(color),
                    ..HighlightStyle::default()
                },
            )
        })
        .collect()
}

/// The docs of the function `name` calls: Typst's, or Kastalia's own for the calls it adds.
pub fn lookup(name: &str) -> Option<FunctionDocs> {
    match name {
        "time" => Some(FunctionDocs {
            name: "time".into(),
            summary: "A moment in a recording, shown as its time. Clicking it plays the recording from there.".into(),
            params: vec![
                ParamDocs {
                    name: "position".into(),
                    types: "m:ss | h:mm:ss".into(),
                    summary: "How far into the recording, with optional fractions of a second.".into(),
                    positional: true,
                    required: true,
                    variadic: false,
                    default: None,
                },
                ParamDocs {
                    name: "recording".into(),
                    types: "block reference".into(),
                    summary: "The block holding the recording; without it, the nearest one above.".into(),
                    positional: true,
                    required: false,
                    variadic: false,
                    default: None,
                },
            ],
            returns: None,
        }),
        "tag" => Some(FunctionDocs {
            name: "tag".into(),
            summary: "Tags the block with a tag of any name. #name is the short form for a name that is a Typst identifier Typst itself does not define.".into(),
            params: vec![ParamDocs {
                name: "name".into(),
                types: "str".into(),
                summary: "The tag's name.".into(),
                positional: true,
                required: true,
                variadic: false,
                default: None,
            }],
            returns: None,
        }),
        _ => docs::lookup(name),
    }
}

/* === Private Functions === */

/// The names of the arguments given to the call whose name is at `name` in `text`.
fn used_arguments(text: &str, name: &Range<usize>) -> Vec<String> {
    let Some(call) = markup::call(text, name.start).filter(|_| text[name.clone()].starts_with('#')) else { return Vec::new() };
    markup::call_tokens(text)
        .into_iter()
        .filter(|token| token.kind == CallTokenKind::Argument && token.range.start > name.end && token.range.end <= call.end)
        .map(|token| text[token.range].to_owned())
        .collect()
}

fn card(docs: &FunctionDocs, palette: &Palette) -> impl IntoElement + use<> {
    let shown = docs.params.len().min(PARAMS);
    let rest: Vec<&str> = docs.params[shown..].iter().map(|param| param.name.as_str()).collect();
    v_stack()
        .id("call-docs")
        .occlude()
        .w(ui(WIDTH))
        .max_h(px(HEIGHT))
        .overflow_hidden()
        .gap_2()
        .p_3()
        .rounded_md()
        .bg(palette.ground)
        .border_1()
        .border_color(palette.rule)
        .shadow_lg()
        .text_size(ui(13.))
        .child(div().font_family(mono_family()).text_color(palette.syntax.function).child(docs.signature()))
        .when(!docs.summary.is_empty(), |card| card.child(div().text_color(palette.ink).child(docs.summary.clone())))
        .when(shown > 0, |card| {
            card.child(
                v_stack()
                    .gap_1()
                    .pt_1()
                    .border_t_1()
                    .border_color(palette.rule)
                    .children(docs.params[..shown].iter().map(|param| param_row(param, palette))),
            )
        })
        .when(!rest.is_empty(), |card| card.child(div().text_color(palette.faint).child(also(&rest))))
}

/// The names of the parameters the card leaves out, the first few in full.
fn also(names: &[&str]) -> String {
    match names.len() {
        count if count > ALSO => format!("Also: {}, and {} more", names[..ALSO].join(", "), count - ALSO),
        _ => format!("Also: {}", names.join(", ")),
    }
}

fn param_row(param: &ParamDocs, palette: &Palette) -> impl IntoElement + use<> {
    let name = format!("{}{}", if param.variadic { ".." } else { "" }, param.name);
    let default = param.default.as_ref().map(|default| format!(" = {default}")).unwrap_or_default();
    v_stack()
        .child(
            h_stack()
                .items_start()
                .gap_1p5()
                .font_family(mono_family())
                .child(div().flex_none().text_color(palette.syntax.property).child(name))
                .child(div().flex_1().min_w_0().text_color(palette.muted).child(format!("{}{default}", param.types)))
                .when(param.required, |row| row.child(div().flex_none().text_color(palette.faint).child("required"))),
        )
        .when(!param.summary.is_empty(), |row| row.child(div().text_color(palette.muted).child(param.summary.clone())))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn colours_names_arguments_and_values_from_the_palette() {
        let palette = crate::theme::Palette::light();
        let text = r#"#text(fill: "red", size: 2pt)[x]"#;
        let colours: Vec<(&str, Hsla)> =
            decorations(text, &palette).into_iter().map(|decoration| (&text[decoration.range], decoration.style.color.unwrap())).collect();
        assert_eq!(
            colours,
            vec![
                ("#text", palette.syntax.function),
                ("fill", palette.syntax.property),
                ("\"red\"", palette.syntax.string),
                ("size", palette.syntax.property),
                ("2pt", palette.syntax.number),
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn describes_typst_functions_and_kastalias_own() {
        assert_eq!(lookup("quote").unwrap().signature(), "quote(body: content) -> content");
        assert!(lookup("time").is_some_and(|docs| docs.summary.contains("recording")));
        assert!(lookup("nothing-here").is_none());
    }
}
