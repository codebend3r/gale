// Ported from stylelint-declaration-strict-value 1.13.0
// (https://github.com/AndyOGo/stylelint-declaration-strict-value):
//
// The MIT License (MIT)
//
// Copyright (c) 2016 Andreas Deuschlinger
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

use std::borrow::Cow;
use std::sync::{Arc, LazyLock};

use gale_css_parser::Syntax;
use gale_css_parser::postcss_tree::{DeclRef, NodeRef, PostcssTree};
use gale_diagnostics::{Diagnostic, Span};
use regex::Regex;
use serde_json::{Map, Value};

use crate::lint_env::LintEnv;
use crate::options::{InvalidOption, Matchers, Setting, is_truthy};
use crate::pattern;
use crate::rule::{Check, RuleContext, declare_rule};

const NAME: &str = "scale-unlimited/declaration-strict-value";

declare_rule! {
  /// Requires the listed properties to take a variable, a function or one of
  /// the listed values.
  ///
  /// Equivalent to `stylelint-declaration-strict-value`, without
  /// `expandShorthand` (refused when on) and the JavaScript `autoFixFunc`.
  pub struct ScaleUnlimitedDeclarationStrictValue => ScaleUnlimitedDeclarationStrictValueCheck {
    name: NAME,
    description: "Require variables, functions or listed values for properties",
    default_severity: Warning,
    primary_option_array: true,
  }
}

/// `scale-unlimited/declaration-strict-value` as configured.
pub struct ScaleUnlimitedDeclarationStrictValueCheck {
  properties: Vec<StrictProperty>,
  /// `ignoreAtRules`: at-rules, as `@name params`, whose declarations pass,
  /// each with the properties that do, or `None` when all of them do.
  ignored_at_rules: Vec<(Matchers, Option<Matchers>)>,
}

/// One entry of the primary option, with the secondary options that apply
/// to it.
struct StrictProperty {
  /// The property, a name or a `/regex/`.
  property: Matchers,
  /// `ignoreVariables`: whether a variable is accepted.
  variables: bool,
  /// `ignoreFunctions`: whether a function is accepted.
  functions: bool,
  /// `ignoreKeywords`, which the plugin joins into one regular
  /// expression.
  keywords: Option<Arc<pattern::Regex>>,
  /// `ignoreValues`.
  values: Matchers,
  /// What a report says was expected: `variable, function or keyword`.
  expected: String,
}

impl ScaleUnlimitedDeclarationStrictValueCheck {
  /// The plugin's options: a property or a list of them, then the
  /// secondary options, which it validates as one object.
  fn from_setting(setting: &Setting, _env: &LintEnv) -> Result<Self, Vec<InvalidOption>> {
    let mut options = setting.options();
    let properties = options.primary_test(is_text_or_list);
    let secondary = setting.secondary();
    // `[true, {...}]`: `true` names no property.
    if setting.primary().is_none() && secondary.is_some() {
      options.report(InvalidOption::rejected(NAME, &Value::Bool(true)));
    }
    if let Some(value) = secondary
      && !value.as_object().is_some_and(is_valid_secondary)
    {
      options.report(InvalidOption::rejected(NAME, value));
    }
    let option = |key: &str| secondary.and_then(|given| given.get(key));
    if option("expandShorthand") == Some(&Value::Bool(true)) {
      options.report(InvalidOption::new(format!(
        "Option \"expandShorthand\" of rule \"{NAME}\" is not supported"
      )));
    }
    options.finish()?;

    Ok(Self {
      properties: properties
        .map(texts)
        .unwrap_or_default()
        .iter()
        .map(|entry| StrictProperty::new(entry, option))
        .collect(),
      ignored_at_rules: option("ignoreAtRules")
        .map(ignored_at_rules)
        .unwrap_or_default(),
    })
  }

  /// Whether `decl` sits in an at-rule that `ignoreAtRules` names for its
  /// property.
  fn is_ignored(&self, decl: DeclRef) -> bool {
    let mut names = self
      .ignored_at_rules
      .iter()
      .filter(|(_, properties)| properties.as_ref().is_none_or(|p| p.matches(decl.prop())))
      .map(|(name, _)| name)
      .peekable();
    if names.peek().is_none() {
      return false;
    }
    let at_rules: Vec<String> = decl
      .ancestors()
      .filter_map(NodeRef::as_at_rule)
      .map(|at| match at.params().trim() {
        "" => format!("@{}", at.name()),
        params => format!("@{} {params}", at.name()),
      })
      .collect();
    names.any(|name| at_rules.iter().any(|at_rule| name.matches(at_rule)))
  }
}

impl StrictProperty {
  /// The primary option's `entry`, which is also the key of the secondary
  /// options that differ per property.
  fn new<'v>(entry: &str, option: impl Fn(&str) -> Option<&'v Value>) -> Self {
    // Both default to `true`, for every property.
    let flag = |key: &str| match option(key) {
      Some(Value::Object(flags)) => (true, flags.get(entry).is_none_or(is_truthy)),
      value => {
        let on = value.is_none_or(is_truthy);
        (on, on)
      }
    };
    let (some_variables, variables) = flag("ignoreVariables");
    let (some_functions, functions) = flag("ignoreFunctions");
    let list = |key: &str| {
      option(key)
        .filter(|value| is_truthy(value))
        .map(|value| match value {
          Value::Object(lists) => lists
            .get(entry)
            .or_else(|| lists.get(""))
            .map(texts)
            .unwrap_or_default(),
          value => texts(value),
        })
    };
    let keywords = list("ignoreKeywords");
    let values = list("ignoreValues");
    let kinds: Vec<&str> = [
      (some_variables, "variable"),
      (some_functions, "function"),
      (keywords.is_some() || values.is_some(), "keyword"),
    ]
    .into_iter()
    .filter_map(|(accepted, kind)| accepted.then_some(kind))
    .collect();
    Self {
      property: Matchers::new(&[entry]),
      variables,
      functions,
      keywords: keywords
        .filter(|words| !words.is_empty())
        .and_then(|words| pattern::compile(&format!("^{}$", words.join("$|^"))).ok()),
      values: Matchers::new(&values.unwrap_or_default()),
      expected: match kinds.as_slice() {
        [] => "keyword".to_string(),
        [kind] => kind.to_string(),
        [kinds @ .., last] => format!("{} or {last}", kinds.join(", ")),
      },
    }
  }

  /// Whether `value` is one the options accept.  `module_values` are the
  /// names the file's CSS modules `@value` rules define.
  fn accepts(&self, value: &str, module_values: &[&str]) -> bool {
    (self.variables && (VARIABLE.is_match(value) || is_module_value(value, module_values)))
      || (self.functions && is_function(value))
      || self
        .keywords
        .as_ref()
        .is_some_and(|keywords| pattern::is_match(keywords, value))
      || self.values.matches(value)
  }
}

/// `ignoreAtRules`: names, or a map from names to `true`, `false` or the
/// properties they apply to.
fn ignored_at_rules(value: &Value) -> Vec<(Matchers, Option<Matchers>)> {
  match value {
    Value::Object(at_rules) => at_rules
      .iter()
      .filter(|(_, properties)| *properties != &Value::Bool(false))
      .map(|(name, properties)| {
        let properties = (!properties.is_boolean()).then(|| Matchers::new(&texts(properties)));
        (Matchers::new(&[name]), properties)
      })
      .collect(),
    names => vec![(Matchers::new(&texts(names)), None)],
  }
}

/// Whether `value` is a string or a number.
fn is_text(value: &Value) -> bool {
  value.is_string() || value.is_number()
}

/// Whether `value` is a string, a number or a list of them.
fn is_text_or_list(value: &Value) -> bool {
  is_text(value)
    || value
      .as_array()
      .is_some_and(|items| items.iter().all(is_text))
}

/// The strings of a value that passes [`is_text_or_list`], numbers written
/// out.
fn texts(value: &Value) -> Vec<String> {
  let text = |value: &Value| match value {
    Value::String(text) => text.clone(),
    other => other.to_string(),
  };
  match value {
    Value::Array(items) => items.iter().map(text).collect(),
    other => vec![text(other)],
  }
}

/// The plugin's `validOptions`.
fn is_valid_secondary(options: &Map<String, Value>) -> bool {
  let map_of = |value: &Value, test: fn(&Value) -> bool| {
    value
      .as_object()
      .is_some_and(|entries| entries.values().all(test))
  };
  options.iter().all(|(key, value)| match key.as_str() {
    "ignoreVariables" | "ignoreFunctions" => {
      value.is_boolean() || value.is_null() || map_of(value, Value::is_boolean)
    }
    "ignoreKeywords" | "ignoreValues" => is_text_or_list(value) || map_of(value, is_text_or_list),
    "ignoreAtRules" => {
      is_text_or_list(value) || map_of(value, |v| v.is_boolean() || is_text_or_list(v))
    }
    "expandShorthand" | "recurseLonghand" | "disableFix" => value.is_boolean() || value.is_null(),
    "severity" | "message" | "autoFixFunc" => value.is_string() || value.is_null(),
    _ => false,
  })
}

/// The plugin's `reVar`: a Sass, Less or custom property variable, with or
/// without a minus sign or a Sass namespace.
static VARIABLE: LazyLock<Regex> = LazyLock::new(|| {
  Regex::new(
    r"^-?(?:@.+|(?:(?:[a-zA-Z_-]|[^\x20-\x7F])+(?:[a-zA-Z0-9_-]|[^\x20-\x7F])*\.)?\$.+|var\(\s*--[\s\S]+\))$",
  )
  .expect("valid regex")
});

/// The plugin's `cssLoaderValues`, `/^-?(:?a|b)$/` for the names `a` and `b`.
/// Without names it is `/^-?(:?)$/`, which accepts a lone `-` or `:` (as in
/// `$a - $b`) and an empty value.
fn is_module_value(value: &str, names: &[&str]) -> bool {
  let (first, others) = names.split_first().unwrap_or((&"", &[]));
  let is_name =
    |text: &str| text == *first || text.strip_prefix(':') == Some(*first) || others.contains(&text);
  is_name(value) || value.strip_prefix('-').is_some_and(is_name)
}

/// The plugin's `reFunc`: text that ends with `)`, has a `(` after its first
/// character, and does not start with a custom property's `var()`.
fn is_function(value: &str) -> bool {
  let is_variable = value
    .strip_prefix("var(")
    .is_some_and(|rest| rest.trim_start().starts_with("--"));
  !is_variable && value.ends_with(')') && value.rfind('(').is_some_and(|open| open > 0)
}

/// A Less value without its `//` comments, which postcss-less does not keep
/// in it.  The line break after a comment stays.
fn without_line_comments(value: &str) -> Cow<'_, str> {
  let mut kept = String::new();
  let (mut start, mut quote, mut escaped, mut comment) = (0, None, false, false);
  let mut previous = ' ';
  for (at, c) in value.char_indices() {
    match (quote, c) {
      _ if comment => {
        if c == '\n' {
          comment = false;
          start = at;
        }
      }
      (Some(_), _) if escaped => escaped = false,
      (Some(_), '\\') => escaped = true,
      (Some(open), _) if c == open => quote = None,
      (Some(_), _) => {}
      (None, '"' | '\'') => quote = Some(c),
      (None, '/') if previous.is_whitespace() && value[at..].starts_with("//") => {
        kept.push_str(&value[start..at]);
        comment = true;
        start = value.len();
      }
      (None, _) => {}
    }
    previous = c;
  }
  if start == 0 {
    return Cow::Borrowed(value);
  }
  kept.push_str(&value[start..]);
  Cow::Owned(kept.trim_start().to_string())
}

/// `value` split at spaces, tabs and line breaks outside parentheses and
/// strings, as the plugin's `list.space` does, or `value` whole when that
/// gives fewer than two parts.
fn split_spaces(value: &str) -> Vec<&str> {
  let (mut depth, mut quote, mut escaped) = (0usize, None, false);
  let parts: Vec<&str> = value
    .split(|c: char| {
      match (quote, c) {
        (Some(_), _) if escaped => escaped = false,
        (Some(_), '\\') => escaped = true,
        (Some(open), _) if c == open => quote = None,
        (Some(_), _) => {}
        (None, '"' | '\'') => quote = Some(c),
        (None, '(') => depth += 1,
        (None, ')') => depth = depth.saturating_sub(1),
        (None, ' ' | '\n' | '\t') => return depth == 0,
        (None, _) => {}
      }
      false
    })
    .map(str::trim)
    .filter(|part| !part.is_empty())
    .collect();
  if parts.len() < 2 { vec![value] } else { parts }
}

impl Check for ScaleUnlimitedDeclarationStrictValueCheck {
  /// Flags a declaration of a listed property at its first space-separated
  /// part that is none of what the options accept.
  fn check(&self, tree: &PostcssTree, ctx: &RuleContext) -> Vec<Diagnostic> {
    let module_values: Vec<&str> = tree
      .walk_at_rules()
      .filter(|at| at.name() == "value")
      .filter_map(|at| at.params().split(':').next())
      .map(str::trim)
      .collect();
    let mut diagnostics = Vec::new();
    for decl in tree.walk_decls() {
      let prop = decl.prop();
      // Declarations of variables.
      if prop.starts_with(['@', '$']) || prop.starts_with("--") {
        continue;
      }
      for strict in &self.properties {
        if !strict.property.matches(prop) || self.is_ignored(decl) {
          continue;
        }
        let value = match ctx.syntax {
          Syntax::Less => without_line_comments(decl.value()),
          _ => Cow::Borrowed(decl.value()),
        };
        let parts = split_spaces(&value);
        let Some(part) = parts
          .into_iter()
          .find(|part| !strict.accepts(part, &module_values))
        else {
          continue;
        };
        // The plugin passes the declaration's own end, which Stylelint
        // reads as exclusive, so the last character is left out.
        let span = decl.span();
        diagnostics.push(
          Diagnostic::new(
            NAME,
            format!("Expected {} for \"{part}\" of \"{prop}\"", strict.expected),
          )
          .message_placeholders(&[
            ("${types}", &strict.expected),
            ("${value}", part),
            ("${property}", prop),
          ])
          .span(Span::new(span.offset, span.length.saturating_sub(1))),
        );
      }
    }
    diagnostics
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  use crate::testing::{CheckSource, configured, context, invalid_options, lint};

  /// The messages for `source`, without their common start.
  fn reported(options: Value, source: &str, syntax: Syntax) -> Vec<String> {
    configured(&ScaleUnlimitedDeclarationStrictValue, options)
      .check_source(&context(source, syntax))
      .into_iter()
      .map(|d| d.message.replacen("Expected ", "", 1))
      .collect()
  }

  #[test]
  fn requires_a_variable_or_function() {
    let source = "a { color: #fff; background-color: red; COLOR: red; }";
    let d = configured(&ScaleUnlimitedDeclarationStrictValue, json!("color"))
      .check_source(&context(source, Syntax::Css));
    assert_eq!(d.len(), 1);
    assert_eq!(
      d[0].message,
      "Expected variable or function for \"#fff\" of \"color\""
    );
    // As the plugin reports it: without the last character.
    assert_eq!(&source[d[0].span.offset..d[0].span.end()], "color: #fff");
  }

  #[test]
  fn accepts_variables_and_functions() {
    for (value, syntax) in [
      ("var(--x)", Syntax::Css),
      ("-var( --x, red)", Syntax::Css),
      ("rgb(0 0 0 / 50%)", Syntax::Css),
      ("$x", Syntax::Scss),
      ("-$x", Syntax::Scss),
      ("tokens.$x", Syntax::Scss),
      ("@x", Syntax::Less),
      ("var(--x) !important", Syntax::Css),
    ] {
      let source = format!("a {{ color: {value}; }}");
      assert!(
        reported(json!("color"), &source, syntax).is_empty(),
        "{value}"
      );
    }
    // A CSS modules value, and declarations of variables.
    let source = "@value brand: #fff; a { color: brand; border-color: -brand; }";
    assert!(reported(json!("/color$/"), source, Syntax::Css).is_empty());
    let source = "$color: red; a { --color: red; }";
    assert!(reported(json!("/color$/"), source, Syntax::Scss).is_empty());
  }

  #[test]
  fn checks_every_part_and_reports_the_first() {
    let property = json!("scrollbar-color");
    for (value, bad) in [
      ("var(--a) red", Some("red")),
      ("blue red", Some("blue")),
      ("var(--a)\n  rgb(0 0 0)", None),
    ] {
      let source = format!("a {{ scrollbar-color: {value}; }}");
      let expected: Vec<_> = bad
        .iter()
        .map(|bad| format!("variable or function for \"{bad}\" of \"scrollbar-color\""))
        .collect();
      assert_eq!(
        reported(property.clone(), &source, Syntax::Css),
        expected,
        "{value}"
      );
    }
  }

  #[test]
  fn accepts_what_the_empty_list_of_module_values_does() {
    for source in [
      "a { margin: $a - $b; }",
      "a { margin: -; }",
      "a { margin: ; }",
    ] {
      assert!(
        reported(json!("margin"), source, Syntax::Scss).is_empty(),
        "{source}"
      );
    }
    // With a name, only the names are accepted.
    assert_eq!(
      reported(
        json!("margin"),
        "@value gap: 1px; a { margin: $a - $b; margin: gap -gap :gap; }",
        Syntax::Scss
      ),
      ["variable or function for \"-\" of \"margin\""]
    );
  }

  #[test]
  fn line_comments_are_no_part_of_the_value() {
    for syntax in [Syntax::Less, Syntax::Scss] {
      for (value, bad) in [
        ("\n// note\n10px", "10px"),
        ("\n// one\n// two\n10px", "10px"),
        ("/* note */ 10px", "10px"),
        ("10px // note\n", "10px "),
        ("var(--a) // note\n  10px", "10px"),
        ("10px // one\n  // two\n  var(--a)", "10px"),
        ("url(//x.test/a) \"b // c\"", "\"b // c\""),
      ] {
        assert_eq!(
          reported(
            json!("margin"),
            &format!("a {{ margin: {value}; }}"),
            syntax
          ),
          [format!("variable or function for \"{bad}\" of \"margin\"")],
          "{value} in {syntax:?}"
        );
      }
      let source = "a { margin:\n// note\nvar(--a); }";
      assert!(reported(json!("margin"), source, syntax).is_empty());
    }
  }

  #[test]
  fn fills_the_placeholders_of_a_custom_message() {
    let message = "${property}: use a ${types}, not ${value} (${value})";
    let d = lint(
      NAME,
      json!(["color", { "message": message }]),
      "a { color: red; }",
      Syntax::Css,
    );
    assert_eq!(d.len(), 1);
    assert_eq!(
      d[0].message,
      "color: use a variable or function, not red (${value})"
    );
  }

  #[test]
  fn options_apply_per_property() {
    let source = "a { color: inherit; fill: inherit; stroke: $x; z-index: 10; }";
    assert_eq!(
      reported(
        json!([
          ["color", "/^fill|stroke$/", "z-index"],
          {
            "ignoreValues": { "": ["/^\\d+$/"], "color": "inherit" },
            "ignoreVariables": { "/^fill|stroke$/": false },
          }
        ]),
        source,
        Syntax::Scss
      ),
      [
        "variable, function or keyword for \"inherit\" of \"fill\"",
        "variable, function or keyword for \"$x\" of \"stroke\"",
      ]
    );
    assert_eq!(
      reported(
        json!(["color", { "ignoreVariables": false, "ignoreFunctions": null, "ignoreKeywords": ["inherit", "un.*"] }]),
        "a { color: inherit; color: unset; color: rgb(0 0 0); }",
        Syntax::Css
      ),
      ["keyword for \"rgb(0 0 0)\" of \"color\""]
    );
  }

  #[test]
  fn at_rules_can_be_ignored() {
    let source = "@media print { a { color: red; top: 0; } } a { color: red; }";
    for (at_rules, count) in [
      (json!("@media print"), 1),
      (json!("@media"), 3),
      (json!(["/^@media/"]), 1),
      (json!({ "/^@media/": true }), 1),
      (json!({ "/^@media/": false }), 3),
      (json!({ "/^@media/": ["color"] }), 2),
    ] {
      let options = json!([["color", "top"], { "ignoreAtRules": at_rules }]);
      assert_eq!(
        reported(options, source, Syntax::Css).len(),
        count,
        "{at_rules}"
      );
    }
  }

  #[test]
  fn options_are_validated_like_the_plugin() {
    for valid in [
      json!("color"),
      json!([["color", "/x/"]]),
      json!(["color", { "ignoreValues": [0, "inherit"], "disableFix": true, "autoFixFunc": "./fix.js" }]),
    ] {
      assert!(invalid_options(NAME, valid.clone()).is_empty(), "{valid}");
    }
    for invalid in [
      json!([[["color"]]]),
      json!(["color", { "ignoreValues": null }]),
      json!(["color", { "ignoreVariables": "yes" }]),
      json!(["color", { "ignore": ["x"] }]),
      json!(["color", { "expandShorthand": true }]),
      json!([true, { "disableFix": true }]),
    ] {
      assert_eq!(invalid_options(NAME, invalid.clone()).len(), 1, "{invalid}");
    }
  }
}
