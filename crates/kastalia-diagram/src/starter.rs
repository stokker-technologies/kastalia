/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Ready-made D2 for people who do not know the language yet: whole starter diagrams, small pieces
// to add to a diagram, and a short guide to the syntax. Each starter keeps its own names, so one
// added under another diagram stands beside it instead of joining it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

/* === Constants === */

/// The D2 tour, for everything the guide leaves out.
pub const TOUR: &str = "https://d2lang.com/tour/intro";

/// Whole diagrams to start from, by title.
pub const STARTERS: [Snippet; 7] = [
    Snippet {
        title: "Flowchart",
        source: "start: Start {shape: oval}\n\
                 idea: Is It Clear? {shape: diamond}\n\
                 write: Write It Down\n\
                 ask: Ask Someone\n\
                 end: Done {shape: oval}\n\
                 start -> idea\n\
                 idea -> write: yes\n\
                 idea -> ask: no\n\
                 ask -> idea\n\
                 write -> end",
    },
    Snippet {
        title: "Sequence Diagram",
        source: "sign-in: Sign In {\n  \
                 shape: sequence_diagram\n  \
                 user: User\n  \
                 app: App\n  \
                 server: Server\n  \
                 user -> app: types a password\n  \
                 app -> server: checks it\n  \
                 server -> app: session\n  \
                 app -> user: welcome\n\
                 }",
    },
    Snippet {
        title: "Architecture",
        source: "clients: Clients {\n  \
                 web: Web App\n  \
                 phone: Phone App {shape: rectangle}\n\
                 }\n\
                 cloud: Cloud {\n  \
                 api: API\n  \
                 queue: Jobs {shape: queue}\n  \
                 db: Database {shape: cylinder}\n  \
                 api -> db\n  \
                 api -> queue\n\
                 }\n\
                 clients.web -> cloud.api\n\
                 clients.phone -> cloud.api",
    },
    Snippet {
        title: "Database Tables",
        source: "users: {\n  \
                 shape: sql_table\n  \
                 id: int {constraint: primary_key}\n  \
                 name: text\n\
                 }\n\
                 posts: {\n  \
                 shape: sql_table\n  \
                 id: int {constraint: primary_key}\n  \
                 author: int {constraint: foreign_key}\n  \
                 title: text\n\
                 }\n\
                 posts.author -> users.id",
    },
    Snippet {
        title: "Class Diagram",
        source: "Page: {\n  \
                 shape: class\n  \
                 +title: string\n  \
                 +blocks: \"[]Block\"\n  \
                 +rename(title string): void\n\
                 }\n\
                 Block: {\n  \
                 shape: class\n  \
                 +text: string\n  \
                 -children: int\n\
                 }\n\
                 Page -> Block: holds",
    },
    Snippet {
        title: "Org Chart",
        source: "lead: Lead {shape: person}\n\
                 design: Design\n\
                 build: Build\n\
                 ship: Ship\n\
                 lead -> design\n\
                 lead -> build\n\
                 lead -> ship",
    },
    Snippet {
        title: "Grid",
        source: "week: Week {\n  \
                 grid-columns: 3\n  \
                 mon: Mon\n  \
                 tue: Tue\n  \
                 wed: Wed\n  \
                 thu: Thu\n  \
                 fri: Fri\n  \
                 weekend: Weekend\n\
                 }",
    },
];

/// Small pieces to add at the caret, by title.
pub const PIECES: [Snippet; 8] = [
    Snippet { title: "Shape", source: "name: Label" },
    Snippet {
        title: "Connection",
        source: "a -> b: label",
    },
    Snippet {
        title: "Two-Way Connection",
        source: "a <-> b",
    },
    Snippet {
        title: "Container",
        source: "group: Group {\n  a\n  b\n}",
    },
    Snippet {
        title: "Shape Kind",
        source: "db: Database {shape: cylinder}",
    },
    Snippet {
        title: "Style",
        source: "name: Label {\n  style.fill: honeydew\n  style.stroke-dash: 3\n}",
    },
    Snippet {
        title: "Markdown Text",
        source: "note: |md\n  # Note\n  Some **bold** text\n|",
    },
    Snippet {
        title: "Comment",
        source: "# A note for people reading the source",
    },
];

/// The syntax guide: what to write, and what it does.
pub const GUIDE: [(&str, &str); 10] = [
    ("a", "A shape named a"),
    ("a: Label", "A shape with a label"),
    ("a -> b", "A connection; also <-, <-> and --"),
    ("a -> b: label", "A labelled connection"),
    ("a.shape: circle", "A shape kind: oval, diamond, cylinder, person, cloud, queue, hexagon, page"),
    ("g: { a; b }", "A container holding a and b; g.a -> g.b connects inside it"),
    ("a.style.fill: pink", "Styles: fill, stroke, stroke-dash, border-radius, shadow, font-color"),
    ("shape: sequence_diagram", "Makes the container it is in a sequence diagram"),
    ("grid-columns: 3", "Lays a container's shapes out in a grid"),
    ("# note", "A comment"),
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A piece of D2 with a title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snippet {
    pub title: &'static str,
    pub source: &'static str,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// `source` with the starter `starter` added: in place of a diagram that holds nothing but its
/// settings, or under the diagram after a blank line.
pub fn add_starter(source: &str, starter: &str) -> String {
    let body = source.trim_end();
    if body.is_empty() {
        return starter.to_owned();
    }
    if crate::config::settings_only(source) {
        return format!("{body}\n{starter}");
    }
    format!("{body}\n\n{starter}")
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Theme, draw};

    #[test]
    fn every_starter_and_piece_draws() {
        let theme = Theme::new([("N1", "#112233")]);
        for snippet in STARTERS.iter().chain(&PIECES) {
            draw(snippet.source, &theme).unwrap_or_else(|error| panic!("{}: {error}", snippet.title));
        }
        let all = STARTERS.iter().fold(String::new(), |source, starter| add_starter(&source, starter.source));
        draw(&all, &theme).expect("starters stand beside each other");
    }

    #[test]
    fn a_starter_replaces_an_empty_diagram_and_follows_settings() {
        assert_eq!(add_starter("", "a"), "a");
        assert_eq!(add_starter("x -> y\n", "a"), "x -> y\n\na");
        assert_eq!(add_starter("direction: right\n", "a"), "direction: right\na");
        let configured = crate::config::set_config("", crate::config::SKETCH, Some("true"));
        assert_eq!(add_starter(&configured, "a"), format!("{}\na", configured.trim_end()));
    }
}
