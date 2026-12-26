/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Blocks that cannot be shown as written. A block whose diagram does not draw, whose formulas do
// not typeset, whose drawing has lines this version cannot read, or whose media has no codec on
// this device describes what went wrong as a `Problem`: a title, the error, the steps that fix
// it and the fixes the app can do. The outline shows each problem as a `BlockError` card under
// the block, where its attachments sit. A new block type reports its problems in
// `Outliner::block_problems` and needs nothing else.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::components::{BlockError, v_stack};
use crate::menu::CheckForUpdates;
use kastalia_domain::NodeId;

/* === Constants === */

/// Where the D2 language is explained.
const D2_TOUR: &str = "https://d2lang.com/tour/intro";

/// Where Typst's math notation is explained.
const TYPST_MATH: &str = "https://typst.app/docs/reference/math/";

/// Where Typst's code mode, which `#` snippets use, is explained.
const TYPST_SCRIPTING: &str = "https://typst.app/docs/reference/scripting/";

/// How many skipped drawing lines are listed by number before the rest are counted.
const LISTED_LINES: usize = 8;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What is wrong with a block, and how its reader fixes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// What went wrong, in Title Case, such as "This Diagram Cannot Be Drawn".
    pub title: SharedString,

    /// The error as the parser or decoder gave it.
    pub detail: Option<SharedString>,

    /// The steps that fix the block, each a sentence.
    pub steps: Vec<SharedString>,

    /// The fixes the app can do, shown as buttons.
    pub fixes: Vec<Fix>,
}

/* === Enums === */

/// A fix the error card offers as a button.
#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    /// Opens the block's text in the editor.
    EditSource,

    /// Opens Help > Check for Updates, for content written by a newer Kastalia.
    CheckForUpdates,

    /// Opens a file block's file with the system's default app.
    OpenFile(String),

    /// Opens a page that explains the syntax, in the browser.
    Learn { label: SharedString, url: SharedString },
}

/* === Traits === */

/* === Implementations === */

impl Problem {
    /// A problem titled `title` with no detail, steps or fixes yet.
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            detail: None,
            steps: Vec::new(),
            fixes: Vec::new(),
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn step(mut self, step: impl Into<SharedString>) -> Self {
        self.steps.push(step.into());
        self
    }

    pub fn fix(mut self, fix: Fix) -> Self {
        self.fixes.push(fix);
        self
    }

    /// A D2 diagram that does not draw; `message` is what D2 said.
    pub fn diagram(message: impl Into<SharedString>) -> Self {
        Self::new("This Diagram Cannot Be Drawn")
            .detail(message)
            .step("Choose Edit Source, or click the block, to open its D2 text.")
            .step("Fix the line the error names. The preview under the editor redraws as you type.")
            .step("Press Escape once the preview shows the diagram.")
            .fix(Fix::EditSource)
            .fix(Fix::learn("D2 Language Tour", D2_TOUR))
    }

    /// Formulas or Typst snippets that do not typeset; `messages` holds what Typst said for each.
    pub fn formulas(messages: &[String]) -> Self {
        let title = match messages.len() {
            1 => "A Formula Cannot Be Typeset".to_owned(),
            count => format!("{count} Formulas Cannot Be Typeset"),
        };
        let mut seen: Vec<&str> = Vec::new();
        for message in messages {
            if !seen.contains(&message.as_str()) {
                seen.push(message);
            }
        }
        Self::new(title)
            .detail(seen.join("\n"))
            .step("The formulas that failed are underlined in red. Rest the pointer on one to read its error.")
            .step("Choose Edit Source, or click the block, and fix the text between the $ signs, or after # for a snippet.")
            .step("Press Escape to typeset the block again.")
            .fix(Fix::EditSource)
            .fix(Fix::learn("Typst Math", TYPST_MATH))
            .fix(Fix::learn("Typst Code", TYPST_SCRIPTING))
    }

    /// A drawing whose fence body has lines that did not read, counted from 1 within the body.
    pub fn drawing(unread: &[usize]) -> Self {
        let listed: Vec<String> = unread.iter().take(LISTED_LINES).map(usize::to_string).collect();
        let mut lines = listed.join(", ");
        if unread.len() > LISTED_LINES {
            lines.push_str(&format!(" and {} more", unread.len() - LISTED_LINES));
        }
        let (title, detail) = match unread.len() {
            1 => ("Part of This Drawing Cannot Be Read".to_owned(), format!("Line {lines} of the drawing was skipped.")),
            count => (format!("{count} Lines of This Drawing Cannot Be Read"), format!("Lines {lines} of the drawing were skipped.")),
        };
        Self::new(title)
            .detail(detail)
            .step("If the drawing was made in a newer Kastalia, update Kastalia and the skipped lines will show.")
            .step("Otherwise choose Edit Source and fix or remove the skipped lines, counted from the line after ```drawing.")
            .step("Drawing on the canvas saves only what it shows, so it drops the skipped lines.")
            .fix(Fix::EditSource)
            .fix(Fix::CheckForUpdates)
    }
}

impl Fix {
    pub fn learn(label: impl Into<SharedString>, url: impl Into<SharedString>) -> Self {
        Self::Learn { label: label.into(), url: url.into() }
    }
}

impl Outliner {
    /// The error cards of `block`, under it with the same padding as its attachments.
    pub(crate) fn render_problems(&self, block: NodeId, problems: Vec<Problem>, cx: &mut Context<Self>) -> AnyElement {
        v_stack()
            .id(("block-errors", key(block)))
            .w_full()
            .gap_2()
            .py_2()
            .children(problems.into_iter().enumerate().map(|(index, problem)| {
                let card = BlockError::new(("block-error", index), problem.title);
                let card = match problem.detail {
                    Some(detail) => card.detail(detail),
                    None => card,
                };
                let card = problem.steps.into_iter().fold(card, BlockError::step);
                problem.fixes.into_iter().enumerate().fold(card, |card, (at, fix)| card.action(self.render_fix(block, at, fix, cx)))
            }))
            .into_any_element()
    }

    /// One fix as a button; the first fix is the one most readers want, so it stands out.
    fn render_fix(&self, block: NodeId, at: usize, fix: Fix, cx: &mut Context<Self>) -> Button {
        let button = Button::new(("fix", at)).small();
        let button = if at == 0 { button.outline() } else { button.ghost() };
        match fix {
            Fix::EditSource => button.label("Edit Source").on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.edit(block, Caret::End, window, cx);
            })),
            Fix::CheckForUpdates => button.label("Check for Updates…").on_click(|_, window, cx| {
                cx.stop_propagation();
                window.dispatch_action(Box::new(CheckForUpdates), cx);
            }),
            Fix::OpenFile(hash) => button.label("Open File").on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_block_file(block, &hash, window, cx);
            })),
            Fix::Learn { label, url } => button.label(label).on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.open_url(&url);
            }),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn problems_say_what_failed_and_how_to_fix_it() {
        let diagram = Problem::diagram("4:3: unexpected text");
        assert_eq!(diagram.detail.as_deref(), Some("4:3: unexpected text"));
        assert_eq!(diagram.fixes[0], Fix::EditSource);
        assert!(!diagram.steps.is_empty());

        // The same error twice is shown once, and the title counts the formulas.
        let formulas = Problem::formulas(&["unknown variable: x".into(), "unknown variable: x".into()]);
        assert_eq!(formulas.title.as_ref(), "2 Formulas Cannot Be Typeset");
        assert_eq!(formulas.detail.as_deref(), Some("unknown variable: x"));
    }

    #[::core::prelude::v1::test]
    fn drawings_list_the_skipped_lines() {
        assert_eq!(Problem::drawing(&[3]).detail.as_deref(), Some("Line 3 of the drawing was skipped."));
        let many: Vec<usize> = (1..=10).collect();
        let problem = Problem::drawing(&many);
        assert_eq!(problem.title.as_ref(), "10 Lines of This Drawing Cannot Be Read");
        assert_eq!(problem.detail.as_deref(), Some("Lines 1, 2, 3, 4, 5, 6, 7, 8 and 2 more of the drawing were skipped."));
        assert!(problem.fixes.contains(&Fix::CheckForUpdates));
    }
}
