/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// What a Typst function takes and does, for the tooltip shown over a call in block text.
//
// The documentation is Typst's own: its standard library carries each function's docs and the name,
// accepted types, default and docs of each parameter, so every function a snippet can call is
// described the way Typst describes it, without a copy to keep in step. The docs are written in Typst
// markup; a tooltip shows plain text, so only their opening paragraph is kept, with references,
// links and inline code read as the words they show.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::sync::OnceLock;

// Third Party Imports
use typst::foundations::{CastInfo, Func, ParamInfo, Repr, Value};
use typst::{Library, LibraryExt};

// Local Imports

/* === Constants === */

/// The most alternatives a parameter's types list before the rest are left out.
const MAX_TYPES: usize = 5;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A Typst function's documentation, as plain text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionDocs {
    /// The name as called, such as `quote` or `calc.max`.
    pub name: String,

    /// The opening paragraph of its docs.
    pub summary: String,

    /// The parameters, positional ones first, each in the order Typst declares them.
    pub params: Vec<ParamDocs>,

    /// What a call gives back, such as `content`, when Typst says.
    pub returns: Option<String>,
}

/// One parameter of a Typst function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamDocs {
    pub name: String,

    /// The types and values it accepts, such as `length | auto`.
    pub types: String,

    /// The first sentence of its docs.
    pub summary: String,

    /// Whether it is given by position rather than by name.
    pub positional: bool,

    pub required: bool,

    /// Whether it can be given any number of times.
    pub variadic: bool,

    /// Its default, written as Typst code, when it has one.
    pub default: Option<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl FunctionDocs {
    /// The call's signature in one line, such as `quote(body: content) -> content`, naming the
    /// positional parameters only, since a call usually leaves the named ones out.
    pub fn signature(&self) -> String {
        let params: Vec<String> = self
            .params
            .iter()
            .filter(|param| param.positional)
            .map(|param| format!("{}{}: {}", if param.variadic { ".." } else { "" }, param.name, param.types))
            .collect();
        let returns = self.returns.as_ref().map(|returns| format!(" -> {returns}")).unwrap_or_default();
        format!("{}({}){returns}", self.name, params.join(", "))
    }
}

/* === Public Functions === */

/// The docs of the Typst function `name` calls, by name or dotted path, such as `calc.max`; `None`
/// when Typst's standard library has no such function.
pub fn lookup(name: &str) -> Option<FunctionDocs> {
    let mut segments = name.split('.');
    let mut value = library().global.scope().get(segments.next()?)?.read().clone();
    for segment in segments {
        value = value.scope()?.get(segment)?.read().clone();
    }
    let func = match value {
        Value::Func(func) => func,
        Value::Type(ty) => ty.constructor().ok()?,
        _ => return None,
    };
    Some(describe(name, &func))
}

/// The functions of Typst's standard library a block can call by name, alphabetically, each with
/// whether its first positional parameter takes content, so a call to it is written `#name[…]`.
pub fn functions() -> &'static [(String, bool)] {
    static FUNCTIONS: OnceLock<Vec<(String, bool)>> = OnceLock::new();
    FUNCTIONS.get_or_init(|| {
        let mut out: Vec<(String, bool)> = library()
            .global
            .scope()
            .iter()
            .filter(|(_, binding)| binding.deprecation().is_none())
            .filter_map(|(name, binding)| match binding.read() {
                Value::Func(func) => {
                    let content = describe(name, func)
                        .params
                        .first()
                        .is_some_and(|param| param.positional && param.types.split(" | ").any(|kind| kind == "content"));
                    Some((name.to_string(), content))
                }
                _ => None,
            })
            .collect();
        out.sort();
        out
    })
}

/// Every symbol of the Typst module `module`, `sym` or `emoji`, by its full name with modifiers,
/// such as `sym.arrow.r.long`, with the text it writes, in Typst's order.
pub fn symbols(module: &str) -> &'static [(String, String)] {
    static SYM: OnceLock<Vec<(String, String)>> = OnceLock::new();
    static EMOJI: OnceLock<Vec<(String, String)>> = OnceLock::new();
    let cell = match module {
        "sym" => &SYM,
        "emoji" => &EMOJI,
        _ => return &[],
    };
    cell.get_or_init(|| {
        let mut out = Vec::new();
        let Some(Value::Module(found)) = library().global.scope().get(module).map(|binding| binding.read().clone()) else {
            return out;
        };
        for (name, binding) in found.scope().iter() {
            if binding.deprecation().is_some() {
                continue;
            }
            let Value::Symbol(symbol) = binding.read() else { continue };
            for (modifiers, text, deprecated) in symbol.variants() {
                if deprecated.is_some() {
                    continue;
                }
                let mut path = format!("{module}.{name}");
                for modifier in modifiers {
                    path.push('.');
                    path.push_str(modifier);
                }
                out.push((path, text.to_owned()));
            }
        }
        out
    })
}

/* === Private Functions === */

fn library() -> &'static Library {
    static LIBRARY: OnceLock<Library> = OnceLock::new();
    LIBRARY.get_or_init(|| Library::builder().build())
}

fn describe(name: &str, func: &Func) -> FunctionDocs {
    let mut params: Vec<ParamDocs> = func.params().filter_map(|param| param_docs(&param)).collect();
    // Positional Parameters First, as a Call Writes Them; Each Group Keeps Typst's Order.
    params.sort_by_key(|param| !param.positional);
    FunctionDocs {
        name: name.to_owned(),
        summary: func.docs().map(summary).unwrap_or_default(),
        params,
        returns: func.returns().map(types),
    }
}

fn param_docs(param: &ParamInfo) -> Option<ParamDocs> {
    let native = param.to_native()?;
    let summary = first_sentence(&summary(native.docs));
    Some(ParamDocs {
        name: native.name.to_owned(),
        types: types(&native.input),
        summary,
        positional: native.positional,
        required: native.required,
        variadic: native.variadic,
        default: native.default.map(|default| default().repr().to_string()),
    })
}

/// What `info` accepts, such as `length | color | auto`.
fn types(info: &CastInfo) -> String {
    let mut parts: Vec<String> = Vec::new();
    info.walk(|info| {
        let part = match info {
            CastInfo::Any => "any".to_owned(),
            CastInfo::Value(value, _) => value.repr().to_string(),
            CastInfo::Type(ty) => ty.short_name().to_owned(),
            CastInfo::Union(_) => return,
        };
        if !parts.contains(&part) {
            parts.push(part);
        }
    });
    if parts.len() > MAX_TYPES {
        parts.truncate(MAX_TYPES);
        parts.push("…".to_owned());
    }
    parts.join(" | ")
}

/// The opening paragraph of docs written in Typst markup, as plain text on one line.
fn summary(docs: &str) -> String {
    let paragraph: Vec<&str> = docs
        .lines()
        .map(str::trim)
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.is_empty() && !line.starts_with('=') && !line.starts_with("```"))
        .collect();
    plain(&paragraph.join(" "))
}

/// The text up to the end of its first sentence.
fn first_sentence(text: &str) -> String {
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if matches!(c, '.' | '!' | '?') && chars.peek().is_none_or(|(_, next)| next.is_whitespace()) {
            return text[..=index].to_owned();
        }
    }
    text.to_owned()
}

/// Typst markup read as the words it shows: `@target[label]` and `#link("…")[label]` as their
/// label, a bare `@target` as its name, and inline code, `` `{auto}` ``, as the code.
fn plain(markup: &str) -> String {
    let mut out = String::with_capacity(markup.len());
    let mut rest = markup;
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("#link(")
            && let Some(close) = after.find(")[")
            && let Some(end) = after[close + 2..].find(']')
        {
            out.push_str(&after[close + 2..close + 2 + end]);
            rest = &after[close + 3 + end..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('@') {
            let len = after.find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))).unwrap_or(after.len());
            let target = after[..len].trim_end_matches(['.', ':']);
            let after = &after[target.len()..];
            if let Some(label) = after.strip_prefix('[')
                && let Some(end) = label.find(']')
            {
                out.push_str(&label[..end]);
                rest = &label[end + 1..];
            } else {
                // A Reference to a Parameter Is Written `type.param`; Its Last Part Is What It Shows.
                out.push_str(target.rsplit(['.', ':']).next().unwrap_or(target));
                rest = after;
            }
            continue;
        }
        if c == '`'
            && let Some(end) = rest[1..].find('`')
        {
            let code = &rest[1..=end];
            out.push_str(code.strip_prefix('{').and_then(|code| code.strip_suffix('}')).unwrap_or(code));
            rest = &rest[end + 2..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_a_function_from_typsts_own_docs() {
        let quote = lookup("quote").expect("quote is in Typst's library");
        assert_eq!(quote.summary, "Displays a quote alongside an optional attribution.");
        assert_eq!(quote.signature(), "quote(body: content) -> content");
        let attribution = quote.params.iter().find(|param| param.name == "attribution").unwrap();
        assert_eq!(attribution.types, "content | label | none");
        assert!(!attribution.positional && !attribution.required);
    }

    #[test]
    fn lists_functions_and_every_symbol_variant() {
        let functions = functions();
        assert!(functions.iter().any(|(name, content)| name == "strong" && *content));
        assert!(functions.iter().any(|(name, content)| name == "image" && !*content));
        assert!(functions.windows(2).all(|pair| pair[0].0 < pair[1].0));
        let sym = symbols("sym");
        assert!(sym.len() > 1000, "{}", sym.len());
        assert!(sym.iter().any(|(name, text)| name == "sym.arrow.r" && text == "→"));
        assert!(sym.iter().any(|(name, text)| name == "sym.alpha" && text == "α"));
        assert!(symbols("emoji").iter().any(|(name, text)| name.starts_with("emoji.face") && !text.is_empty()));
        assert!(symbols("nope").is_empty());
    }

    #[test]
    fn reads_markup_in_docs_as_plain_words() {
        let strike = lookup("strike").unwrap();
        let stroke = strike.params.iter().find(|param| param.name == "stroke").unwrap();
        assert_eq!(stroke.summary, "How to stroke the line.");
        assert_eq!(plain("When `{auto}`, see @text.fill and #link(\"https://a.b\")[the site]."), "When auto, see fill and the site.");
    }

    #[test]
    fn follows_dotted_paths_and_type_constructors() {
        assert!(lookup("calc.max").is_some_and(|docs| docs.summary.contains("maximum")));
        assert!(lookup("rgb").is_some());
        assert!(lookup("str").is_some(), "a type is described by its constructor");
        assert_eq!(lookup("no-such-function"), None);
        assert_eq!(lookup("calc.nothing"), None);
    }
}
