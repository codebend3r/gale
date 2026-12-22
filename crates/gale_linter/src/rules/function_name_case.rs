use std::ops::Range;

use gale_css_parser::postcss_tree::PostcssTree;
use gale_css_parser::{Syntax, value_parser};
use gale_diagnostics::{Diagnostic, Edit, Fix, Span};

use crate::lint_env::LintEnv;
use crate::options::{InvalidOption, LetterCase, Matchers, Setting};
use crate::rule::{Check, RuleContext, declare_rule};
use crate::standard_syntax::{is_standard_syntax_function, is_standard_syntax_value};

const NAME: &str = "function-name-case";

declare_rule! {
  /// Enforces consistent case for function names.
  ///
  /// Equivalent to Stylelint's `function-name-case` rule.
  /// Supports `"lower"` (default) and `"upper"` primary options.
  ///
  /// Secondary options:
  /// - `ignoreFunctions`: array of function name strings or regex patterns
  ///   (e.g. `"/^get.*$/"`) to ignore.
  pub struct FunctionNameCase => FunctionNameCaseCheck {
    name: NAME,
    description: "Specify lowercase or uppercase for function names",
    default_severity: Warning,
  }
}

/// `function-name-case` as configured.
pub struct FunctionNameCaseCheck {
  /// The case function names are written in.
  case: LetterCase,
  /// `ignoreFunctions`: exact names and `/regex/` entries.
  ignore_functions: Matchers,
}

impl FunctionNameCaseCheck {
  /// Stylelint's options: `"lower"` or `"upper"`, then `ignoreFunctions`.
  /// Gale reads no option as `"lower"`.
  fn from_setting(setting: &Setting, _env: &LintEnv) -> Result<Self, Vec<InvalidOption>> {
    let mut options = setting.options();
    let case = options.primary_case();
    let ignore_functions = options.strings("ignoreFunctions");
    options.finish()?;
    Ok(Self {
      case,
      ignore_functions: Matchers::new(&ignore_functions),
    })
  }
}

/// The camelCase functions of Stylelint's `camelCaseFunctions`: written
/// lowercase when the case is `lower`, they keep their canonical form.
const CAMEL_CASE_FUNCTIONS: &[&str] = &[
  "translateX",
  "translateY",
  "translateZ",
  "scaleX",
  "scaleY",
  "scaleZ",
  "rotateX",
  "rotateY",
  "rotateZ",
  "skewX",
  "skewY",
];

/// The name `function_name` is expected to be written as.
fn expected_name(function_name: &str, case: LetterCase) -> String {
  let lower = function_name.to_lowercase();
  if case == LetterCase::Lower {
    return CAMEL_CASE_FUNCTIONS
      .iter()
      .find(|camel| camel.to_lowercase() == lower)
      .map_or(lower, |camel| (*camel).to_string());
  }
  function_name.to_uppercase()
}

/// The ranges of the `//` comments in a Less value.  PostCSS keeps them in the
/// value, so Stylelint reports the names in them, but a fix would rewrite
/// the author's comment.
fn line_comments(value: &str) -> Vec<Range<usize>> {
  let bytes = value.as_bytes();
  let mut comments = Vec::new();
  let (mut quote, mut parens, mut i) = (None, 0_usize, 0);
  while i < bytes.len() {
    match (quote, bytes[i]) {
      (_, b'\\') => i += 1,
      (Some(open), byte) if byte == open => quote = None,
      (Some(_), _) => {}
      (None, byte @ (b'"' | b'\'')) => quote = Some(byte),
      (None, b'(') => parens += 1,
      (None, b')') => parens = parens.saturating_sub(1),
      (None, b'/') if bytes.get(i + 1) == Some(&b'*') => {
        i = value[i + 2..]
          .find("*/")
          .map_or(bytes.len(), |end| i + end + 3);
      }
      // Inside parentheses `//` is text, as in `url(http://example.com)`.
      (None, b'/') if parens == 0 && bytes.get(i + 1) == Some(&b'/') => {
        let end = value[i..].find('\n').map_or(bytes.len(), |end| i + end);
        comments.push(i..end);
        i = end;
      }
      (None, _) => {}
    }
    i += 1;
  }
  comments
}

impl Check for FunctionNameCaseCheck {
  /// Flags function names not in the configured case, skipping any matched by
  /// `ignoreFunctions`; every declaration is read, whatever holds it.
  fn check(&self, tree: &PostcssTree, ctx: &RuleContext) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for decl in tree.walk_decls() {
      if !decl.value().contains('(') || !is_standard_syntax_value(decl.value()) {
        continue;
      }
      let raw = decl.raw_value();
      let parsed = value_parser::parse(&raw);
      let fixable = decl.value_fixable();
      let comments = if ctx.syntax == Syntax::Less {
        line_comments(&raw)
      } else {
        Vec::new()
      };
      // Stylelint's columns are one short after a `*` or `_` hack, as it
      // counts from the start of the declaration without the hack.
      let hack = decl.prop_start() - decl.span().offset;
      value_parser::walk(&parsed, &mut |node| {
        if !node.is_function() || !is_standard_syntax_function(node) {
          return true;
        }
        let name = node.value;
        if self.ignore_functions.matches(name) {
          return true;
        }
        let expected = expected_name(name, self.case);
        if name == expected {
          return true;
        }
        let written = Span::new(decl.value_start() + node.source_index, name.len());
        let span = Span::new(written.offset - hack, name.len());
        let mut diag = Diagnostic::new(NAME, format!("Expected \"{name}\" to be \"{expected}\""))
          .message_args([name, expected.as_str()])
          .span(span);
        let in_comment = comments
          .iter()
          .any(|comment| comment.contains(&node.source_index));
        if fixable && !in_comment {
          diag = diag.fix(Fix::new(
            format!("Change function name to \"{expected}\""),
            vec![Edit::new(written, &expected)],
          ));
        }
        diags.push(diag);
        true
      });
    }
    diags
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::testing::{CheckSource, configured, fix, invalid_options, lint};
  use serde_json::json;

  fn make_ctx(source: &str) -> RuleContext<'_> {
    RuleContext {
      env: Default::default(),
      file_path: "t.css",
      source,
      syntax: Syntax::Css,
      embedded: None,
    }
  }

  #[test]
  fn reports_uppercase_function() {
    let source = "a { color: RGB(0, 0, 0); }";
    let ctx = make_ctx(source);
    let d = configured(&FunctionNameCase, None).check_source(&ctx);
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("rgb"));
  }

  #[test]
  fn allows_lowercase_function() {
    let source = "a { color: rgb(0, 0, 0); }";
    let ctx = make_ctx(source);
    assert!(
      configured(&FunctionNameCase, None)
        .check_source(&ctx)
        .is_empty()
    );
  }

  #[test]
  fn reports_mixed_case_calc() {
    let source = "a { margin: Calc(100% - 20px); }";
    let ctx = make_ctx(source);
    let d = configured(&FunctionNameCase, None).check_source(&ctx);
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("calc"));
  }

  #[test]
  fn allows_camel_case_function_in_canonical_form() {
    let source = "a { transform: translateX(0); }";
    let ctx = make_ctx(source);
    assert!(
      configured(&FunctionNameCase, None)
        .check_source(&ctx)
        .is_empty()
    );
  }

  #[test]
  fn reports_wrong_case_camel_case_function() {
    let source = "a { transform: TranslateX(0); }";
    let ctx = make_ctx(source);
    let d = configured(&FunctionNameCase, None).check_source(&ctx);
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("translateX"));
  }

  #[test]
  fn upper_mode_reports_lowercase() {
    let opts: serde_json::Value = json!(["upper"]);
    let source = "a { margin: calc(5%); }";
    let ctx = make_ctx(source);
    let d = configured(&FunctionNameCase, opts.clone()).check_source(&ctx);
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("CALC"));
  }

  #[test]
  fn upper_mode_allows_uppercase() {
    let opts: serde_json::Value = json!(["upper"]);
    let source = "a { margin: CALC(5%); }";
    let ctx = make_ctx(source);
    assert!(
      configured(&FunctionNameCase, opts.clone())
        .check_source(&ctx)
        .is_empty()
    );
  }

  #[test]
  fn upper_mode_allows_translatex_uppercase() {
    let opts: serde_json::Value = json!(["upper"]);
    let source = "a { transform: TRANSLATEX(0); }";
    let ctx = make_ctx(source);
    assert!(
      configured(&FunctionNameCase, opts.clone())
        .check_source(&ctx)
        .is_empty()
    );
  }

  #[test]
  fn ignore_functions_exact_match() {
    let opts: serde_json::Value = json!(["lower", {"ignoreFunctions": ["someFunction"]}]);
    let source = "a { color: someFunction(); }";
    let ctx = make_ctx(source);
    assert!(
      configured(&FunctionNameCase, opts.clone())
        .check_source(&ctx)
        .is_empty()
    );
  }

  #[test]
  fn ignore_functions_regex_pattern() {
    let opts: serde_json::Value = json!(["lower", {"ignoreFunctions": ["/^get.*$/"]}]);
    let source = "a { color: getDefaultColor(); }";
    let ctx = make_ctx(source);
    assert!(
      configured(&FunctionNameCase, opts.clone())
        .check_source(&ctx)
        .is_empty()
    );
  }

  #[test]
  fn vendor_prefix_lowercase_mode() {
    let source = "a { background: -webkit-radial-gradient(red, green, blue); }";
    let ctx = make_ctx(source);
    assert!(
      configured(&FunctionNameCase, None)
        .check_source(&ctx)
        .is_empty()
    );
  }

  #[test]
  fn vendor_prefix_uppercase_detected() {
    let source = "a { background: -WEBKIT-radial-gradient(red, green, blue); }";
    let ctx = make_ctx(source);
    let d = configured(&FunctionNameCase, None).check_source(&ctx);
    assert_eq!(d.len(), 1);
  }

  #[test]
  fn correct_column_for_function_name() {
    let source = "a { padding: Some-function(5px); }";
    let ctx = make_ctx(source);
    let d = configured(&FunctionNameCase, None).check_source(&ctx);
    assert_eq!(d.len(), 1);
    // "Some-function" starts at column 14 (1-indexed), byte offset 13
    assert_eq!(d[0].span.offset, 13);
  }

  #[test]
  fn emits_fix_for_uppercase_function() {
    let source = "a { color: RGB(0, 0, 0); }";
    let ctx = make_ctx(source);
    let d = configured(&FunctionNameCase, None).check_source(&ctx);
    assert_eq!(d.len(), 1);
    assert!(d[0].fix.is_some());
    let fix = d[0].fix.as_ref().unwrap();
    assert_eq!(fix.edits.len(), 1);
    assert_eq!(fix.edits[0].new_text, "rgb");
  }

  /// The function names reported in `source`.
  fn reported(source: &str, syntax: Syntax) -> Vec<&str> {
    lint(NAME, json!("lower"), source, syntax)
      .into_iter()
      .map(|d| &source[d.span.offset..d.span.offset + d.span.length])
      .collect()
  }

  #[test]
  fn reads_every_declaration() {
    let css = "@font-face { src: URL(a.woff); }\n:root { --a: RGB(0 0 0); }\n\
      @media print { a { b: Calc(1px); } }";
    assert_eq!(reported(css, Syntax::Css), ["URL", "RGB", "Calc"]);
    let scss = "$a: RGB(0 0 0);\n@mixin m { b: HSL(0 0% 0%); }\n\
      a { c: DARKEN($c, 1%); #{$p}: LAB(0 0 0); }";
    assert_eq!(
      reported(scss, Syntax::Scss),
      ["RGB", "HSL", "DARKEN", "LAB"]
    );
  }

  #[test]
  fn skips_strings_comments_and_urls() {
    let css = "a { content: \"RGB(1)\"; b: /* RGB(1) */ 0; c: url(RGB(1)); }";
    assert!(reported(css, Syntax::Css).is_empty());
  }

  #[test]
  fn skips_values_and_functions_that_are_not_standard_css() {
    // A Sass module function, then values with interpolation or a leading variable.
    let scss = "a { a: map.GET(m, k); c: Calc(#{$a} - 1px); d: #{FOO(1)}; e: $x + RGB(1); }";
    assert!(reported(scss, Syntax::Scss).is_empty());
  }

  #[test]
  fn cases_a_prefixed_name_whole() {
    let css = "a { b: -webkit-Calc(1px); c: -moz-translatex(1px); d: translate3d(0, 0, 0); \
      e: Translate3d(0, 0, 0); }";
    let found: Vec<String> = lint(NAME, json!("lower"), css, Syntax::Css)
      .into_iter()
      .map(|d| d.message)
      .collect();
    assert_eq!(
      found,
      [
        "Expected \"-webkit-Calc\" to be \"-webkit-calc\"",
        "Expected \"Translate3d\" to be \"translate3d\"",
      ]
    );
  }

  #[test]
  fn reports_but_does_not_fix_a_name_in_a_less_line_comment() {
    let less = "a {\n  b: url(http://example.com/a) Calc(1px) // was RGB(2px)\n}\n\
      c { d: \"//\" /* // */ Calc(1px) // RGB(2px)\n  Calc(3px) }";
    assert_eq!(
      reported(less, Syntax::Less),
      ["Calc", "RGB", "Calc", "RGB", "Calc"]
    );
    assert_eq!(
      fix(NAME, json!("lower"), less, Syntax::Less),
      less.replace("Calc", "calc")
    );
  }

  #[test]
  fn fixes_the_name_of_a_hacked_property_where_it_is_written() {
    let css = "a { *b: Calc(1px) }";
    let found = lint(NAME, json!("lower"), css, Syntax::Css);
    assert_eq!(found[0].span.offset + 1, 8);
    assert_eq!(
      fix(NAME, json!("lower"), css, Syntax::Css),
      "a { *b: calc(1px) }"
    );
  }

  #[test]
  fn does_not_fix_a_value_whose_offsets_moved() {
    let scss = "a { b: 1px // c\n RGB(0 0 0); }";
    let d = lint(NAME, json!("lower"), scss, Syntax::Scss);
    assert_eq!(d.len(), 1);
    assert!(d[0].fix.is_none());
  }

  #[test]
  fn options_are_validated_like_stylelint() {
    assert!(
      invalid_options(
        NAME,
        serde_json::json!(["upper", { "ignoreFunctions": "someFunction" }])
      )
      .is_empty()
    );
    assert_eq!(
      invalid_options(NAME, serde_json::json!("camel")),
      ["Invalid option value \"camel\" for rule \"function-name-case\""]
    );
    assert_eq!(
      invalid_options(NAME, serde_json::json!(["lower", { "ignore": ["x"] }])),
      ["Invalid option name \"ignore\" for rule \"function-name-case\""]
    );
  }
}
