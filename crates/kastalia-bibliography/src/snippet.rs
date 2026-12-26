/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Imports === */

use std::collections::HashSet;
use typst_syntax::ast;

/* === Public Functions === */

/// Literal reference targets and citation labels in source order. Computed labels need evaluation
/// and are left to the worker. Raw text, strings and comments are never scanned as markup.
pub fn cited_keys(source: &str) -> Vec<String> {
    let tree = typst_syntax::parse(source);
    let mut stack = vec![&tree];
    let mut keys = Vec::new();
    let mut labels = HashSet::new();
    while let Some(node) = stack.pop() {
        if let Some(reference) = node.cast::<ast::Ref>() {
            keys.push(reference.target().to_owned());
        } else if let Some(call) = node.cast::<ast::FuncCall>()
            && let Some(key) = citation_key(call)
        {
            keys.push(key);
        }
        if let Some(label) = node.cast::<ast::Label>() {
            labels.insert(label.get());
        }
        // Only labels in markup define a target. A code argument such as cite(<key>) is a use.
        for child in node.children().rev() {
            if child.cast::<ast::Label>().is_none() || node.kind() == typst_syntax::SyntaxKind::Markup {
                stack.push(child);
            }
        }
    }
    keys.retain(|key| !labels.contains(key.as_str()));
    keys
}

/* === Private Functions === */

fn citation_key(call: ast::FuncCall<'_>) -> Option<String> {
    use ast::{Arg, Expr};
    let Expr::Ident(function) = call.callee() else { return None };
    let key = call.args().items().find_map(|arg| match arg {
        Arg::Pos(value) if function.as_str() == "cite" => Some(value),
        Arg::Named(named) if function.as_str() == "quote" && named.name().as_str() == "attribution" => Some(named.expr()),
        _ => None,
    })?;
    match key {
        Expr::Label(label) => Some(label.get().to_owned()),
        Expr::FuncCall(label) if matches!(label.callee(), Expr::Ident(name) if name.as_str() == "label") => {
            match label.args().items().next()? {
                Arg::Pos(Expr::Str(value)) => Some(value.get().to_string()),
                _ => None,
            }
        }
        _ => None,
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quote_attributions_are_citations() {
        assert_eq!(cited_keys("#quote(block: true, attribution: <author>)[Body]"), ["author"]);
        assert_eq!(cited_keys("#quote(attribution: [@one #cite(<two>)])[Body]"), ["one", "two"]);
        assert!(cited_keys("#other(attribution: <author>)[Body]").is_empty());
    }

    #[test]
    fn finds_literal_citations() {
        let source = r#"#box[@first[p. 2] #cite(<second>, form: "year") #cite(label("a/b"))]
            `@raw` #text("@string") // @comment
            \@escaped <location> #ref(<figure>)"#;
        assert_eq!(cited_keys(source), ["first", "second", "a/b"]);
        assert_eq!(cited_keys("@local #box[Hi] <local> @other"), ["other"]);
    }
}
