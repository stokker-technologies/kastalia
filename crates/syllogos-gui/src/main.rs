/* ***
 *
 * Syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */


// The Syllogos desktop outliner.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports


/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

fn main() {
    use gpui_kit::*;
    struct Hello;
    impl Render for Hello {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child("hello")
        }
    }
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Hello)).expect("window");
    });
}

/* === Private Functions === */

/* === Tests === */
