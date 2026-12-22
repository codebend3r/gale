use gale_css_parser::css_tokenizer::{self, ComponentValue, Token, TokenType};
use gale_css_parser::postcss_tree::PostcssTree;
use gale_diagnostics::{Diagnostic, Span};

use crate::js_number::{to_fixed, to_js_string};
use crate::lint_env::LintEnv;
use crate::options::{
  Accept, InvalidOption, Matchers, Setting, is_object_of_non_negative_integers,
};
use crate::rule::{Check, RuleContext, declare_rule};

const NAME: &str = "number-max-precision";

declare_rule! {
  /// Reports numbers with more than 4 decimal places.
  ///
  /// Equivalent to Stylelint's `number-max-precision` rule (default: 4).
  pub struct NumberMaxPrecision => NumberMaxPrecisionCheck {
    name: NAME,
    description: "Limit the number of decimal places allowed in numbers",
    default_severity: Warning,
  }
}

/// `number-max-precision` as configured.
pub struct NumberMaxPrecisionCheck {
  /// The most decimal places a number may have.
  max: usize,
  /// Declarations of these properties are skipped.
  ignore_properties: Matchers,
  /// Numbers with these units are skipped (`%` for percentages).
  ignore_units: Matchers,
  /// The precision inside functions, by name or `/regex/`, in the config's
  /// order.
  inside_functions: Vec<(String, usize)>,
}

/// The precision allowed when the config gives none.
const MAX_PRECISION: usize = 4;

impl NumberMaxPrecisionCheck {
  /// Stylelint's options: a whole number of zero or more, then
  /// `ignoreProperties`, `ignoreUnits` and `insideFunctions`.  Gale reads no
  /// number as 4.
  fn from_setting(setting: &Setting, _env: &LintEnv) -> Result<Self, Vec<InvalidOption>> {
    let mut options = setting.options();
    let max = options.primary_number(&[Accept::NonNegativeInteger]);
    let ignore_properties = options.matchers("ignoreProperties");
    let ignore_units = options.matchers("ignoreUnits");
    let inside_functions = options
      .value(
        "insideFunctions",
        &[Accept::Test(is_object_of_non_negative_integers)],
      )
      .and_then(|value| value.as_object())
      .into_iter()
      .flatten()
      .filter_map(|(name, precision)| Some((name.clone(), precision.as_f64()? as usize)))
      .collect();
    options.finish()?;
    Ok(Self {
      max: max.map_or(MAX_PRECISION, |max| max as usize),
      ignore_properties,
      ignore_units,
      inside_functions,
    })
  }

  /// The precision inside the function `name` (lower case), where `outer`
  /// applies around it.
  fn precision_inside(&self, name: &str, outer: usize) -> usize {
    let exact = self.inside_functions.iter().find(|(key, _)| key == name);
    exact
      .or_else(|| {
        self
          .inside_functions
          .iter()
          .find(|(key, _)| Matchers::new(&[key]).matches(name))
      })
      .map_or(outer, |(_, precision)| *precision)
  }

  /// Reports the numbers in `values`, whose text starts `offset` bytes into
  /// the source.  The arguments of `url()` are not looked at.
  fn check_values(
    &self,
    values: &[ComponentValue],
    precision: usize,
    offset: usize,
    diags: &mut Vec<Diagnostic>,
  ) {
    for value in values {
      match value {
        ComponentValue::Token(token) => self.check_token(token, precision, offset, diags),
        ComponentValue::Function { name, value, .. } => {
          let name = name.value.to_ascii_lowercase();
          if name != "url" {
            let precision = self.precision_inside(&name, precision);
            self.check_values(value, precision, offset, diags);
          }
        }
        ComponentValue::SimpleBlock { value, .. } => {
          self.check_values(value, precision, offset, diags);
        }
        ComponentValue::Whitespace(_) | ComponentValue::Comment(_) => {}
      }
    }
  }

  /// Reports `token` when it is a number with too many decimal places.
  fn check_token(
    &self,
    token: &Token,
    precision: usize,
    offset: usize,
    diags: &mut Vec<Diagnostic>,
  ) {
    let unit = match token.kind {
      TokenType::Number => "",
      TokenType::Dimension => token.unit.as_str(),
      TokenType::Percentage => "%",
      _ => return,
    };
    if !unit.is_empty() && self.ignore_units.matches(unit) {
      return;
    }
    if decimals(&token.raw) <= precision {
      return;
    }
    let actual = to_js_string(token.number);
    let expected = to_fixed(token.number, precision);
    diags.push(
      Diagnostic::new(NAME, format!("Expected \"{actual}\" to be \"{expected}\""))
        .message_args([actual.as_str(), expected.as_str()])
        .span(Span::new(
          offset + token.start,
          (token.end - token.start).saturating_sub(unit.len()),
        )),
    );
  }

  /// Checks `text`, a declaration's value or an at-rule's params, which
  /// starts `offset` bytes into the source.
  fn check_text(&self, text: &str, offset: usize, diags: &mut Vec<Diagnostic>) {
    // Most values hold no decimal point, so need no tokenizing.
    if !text.contains('.') {
      return;
    }
    let tokens = css_tokenizer::tokenize(text);
    let values = css_tokenizer::parse_list_of_component_values(tokens);
    self.check_values(&values, self.max, offset, diags);
  }
}

impl Check for NumberMaxPrecisionCheck {
  /// Flags every number with more decimal places than allowed, in every
  /// declaration and in the params of every at-rule but `@import`.
  fn check(&self, tree: &PostcssTree, _ctx: &RuleContext) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for at_rule in tree.walk_at_rules() {
      if !at_rule.name().eq_ignore_ascii_case("import") {
        self.check_text(&at_rule.raw_params(), at_rule.params_start(), &mut diags);
      }
    }
    for decl in tree.walk_decls() {
      if !self.ignore_properties.matches(decl.prop()) {
        // Stylelint counts from the start of the declaration, which a `*`
        // or `_` hack is part of, but not from the hack's end: its columns
        // are one short there.
        let hack = decl.prop_start() - decl.span().offset;
        self.check_text(&decl.raw_value(), decl.value_start() - hack, &mut diags);
      }
    }
    diags
  }
}

/// The digits after the first point that has any, in a number as written
/// (Stylelint's `/\d*\.(\d+)/`).
fn decimals(raw: &str) -> usize {
  raw
    .split('.')
    .skip(1)
    .map(|rest| rest.bytes().take_while(u8::is_ascii_digit).count())
    .find(|&count| count > 0)
    .unwrap_or(0)
}

#[cfg(test)]
mod tests {
  use super::*;
  use gale_css_parser::Syntax;
  use serde_json::{Value, json};

  use crate::testing::{invalid_options, lint};

  /// The reports for `a { width: <value>; }` in CSS.
  fn width(options: Value, value: &str) -> Vec<Diagnostic> {
    lint(
      NAME,
      options,
      &format!("a {{ width: {value}; }}"),
      Syntax::Css,
    )
  }

  #[test]
  fn reports_excess_precision() {
    assert_eq!(width(json!(4), "0.12345em").len(), 1);
  }

  #[test]
  fn allows_within_precision() {
    assert!(width(json!(4), "0.1234em").is_empty());
    assert!(width(json!(4), "10px").is_empty());
  }

  #[test]
  fn reports_every_number_of_a_value() {
    assert_eq!(width(json!(4), "0.12345 0.6789 0.123456").len(), 2);
  }

  /// The messages and reported text for `source`.
  fn reports(options: Value, source: &str, syntax: Syntax) -> Vec<(String, &str)> {
    lint(NAME, options, source, syntax)
      .into_iter()
      .map(|d| {
        (
          d.message,
          &source[d.span.offset..d.span.offset + d.span.length],
        )
      })
      .collect()
  }

  #[test]
  fn reports_every_declaration_and_at_rule_but_import() {
    let css = "@media (min-width: 1.12345px) { a { top: 0 } }\n\
      @import url(x.css) screen and (max-width: 2.12345px);\n\
      @font-face { size-adjust: 3.12345%; }\n\
      :root { --x: 4.12345px; }\n\
      a { @media print { top: 5.12345px; } }";
    let found: Vec<&str> = reports(json!(4), css, Syntax::Css)
      .into_iter()
      .map(|(_, text)| text)
      .collect();
    assert_eq!(found, ["1.12345", "3.12345", "4.12345", "5.12345"]);
  }

  #[test]
  fn counts_the_column_of_a_hacked_property_as_stylelint_does() {
    let css = "a { *c: 1.12345px; _d: 2.12345px }";
    let columns: Vec<usize> = lint(NAME, json!(4), css, Syntax::Css)
      .into_iter()
      .map(|d| d.span.offset + 1)
      .collect();
    assert_eq!(columns, [8, 23]);
  }

  #[test]
  fn reports_scss_variables_and_at_rule_params() {
    let scss = "$a: 1.12345px; @include foo(2.12345);";
    assert_eq!(reports(json!(4), scss, Syntax::Scss).len(), 2);
  }

  #[test]
  fn skips_strings_comments_urls_and_hex_colours() {
    let css = "a { content: \"1.12345\"; b: url(a1.12345.png) /* 1.12345 */;\n\
      c: url(\"a.png\" 1.12345); d: #112345; }";
    assert!(reports(json!(4), css, Syntax::Css).is_empty());
  }

  #[test]
  fn honours_ignore_properties_and_ignore_units() {
    let options =
      json!([4, { "ignoreProperties": ["/^--/", "top"], "ignoreUnits": ["%", "/em$/"] }]);
    let css = "a { --x: 1.12345px; top: 2.12345px; left: 3.12345%; right: 4.12345rem; \
      bottom: 5.12345px; }";
    let found = reports(options, css, Syntax::Css);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, "5.12345");
  }

  #[test]
  fn takes_the_precision_of_the_closest_listed_function() {
    let options = json!([4, { "insideFunctions": { "/^okl/": 5, "rgb": 0 } }]);
    let css = "a { a: oklch(calc(0.12345) 0.123456 1); b: rgb(1.5 2 3); }";
    let found: Vec<String> = reports(options, css, Syntax::Css)
      .into_iter()
      .map(|(message, _)| message)
      .collect();
    assert_eq!(
      found,
      [
        "Expected \"0.123456\" to be \"0.12346\"",
        "Expected \"1.5\" to be \"2\""
      ]
    );
  }

  #[test]
  fn words_the_number_as_javascript_does() {
    let css = "a { a: -0.000015px; b: 1.100000px; c: .123456em; d: 1.123456e2px; e: 1.00005px; }";
    let found: Vec<String> = reports(json!(4), css, Syntax::Css)
      .into_iter()
      .map(|(message, _)| message)
      .collect();
    assert_eq!(
      found,
      [
        "Expected \"-0.000015\" to be \"-0.0000\"",
        "Expected \"1.1\" to be \"1.1000\"",
        "Expected \"0.123456\" to be \"0.1235\"",
        "Expected \"112.3456\" to be \"112.3456\"",
        "Expected \"1.00005\" to be \"1.0001\"",
      ]
    );
  }

  #[test]
  fn honours_array_form_primary_option() {
    // `[2, { ... }]` is Stylelint's standard shape; the max must be read
    // from element 0, not from the array itself.
    let d = width(json!([2, {}]), "1.234px");
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("to be \"1.23\""), "{}", d[0].message);
  }

  #[test]
  fn array_form_can_disable_by_raising_max() {
    assert!(width(json!([6, {}]), "1.234px").is_empty());
  }

  #[test]
  fn reports_the_source_literal_at_its_column() {
    let source = "a { width: 1.123456789px !important; }";
    let d = lint(NAME, json!(2), source, Syntax::Css);
    assert_eq!(d.len(), 1);
    assert!(
      d[0].message.contains("\"1.123456789\""),
      "should quote the source literal, got: {}",
      d[0].message
    );
    assert_eq!(
      (d[0].span.offset, d[0].span.length),
      (source.find("1.123456789").unwrap(), 11),
      "should point at the number, not the declaration start"
    );
  }

  #[test]
  fn options_are_validated_like_stylelint() {
    assert!(
      invalid_options(
        NAME,
        serde_json::json!([2, {
          "ignoreProperties": ["/^my-/"],
          "ignoreUnits": ["px"],
          "insideFunctions": { "/^(?:rgb|hsl)a?$/": 0 }
        }])
      )
      .is_empty()
    );
    assert_eq!(
      invalid_options(NAME, serde_json::json!(-1)),
      ["Invalid option value \"-1\" for rule \"number-max-precision\""]
    );
    assert_eq!(
      invalid_options(NAME, serde_json::json!(1.5)),
      ["Invalid option value \"1.5\" for rule \"number-max-precision\""]
    );
    assert_eq!(
      invalid_options(
        NAME,
        serde_json::json!([2, { "insideFunctions": { "rgb": "x" } }])
      ),
      [
        "Invalid value \"{\"rgb\":\"x\"}\" for option \"insideFunctions\" of rule \"number-max-precision\""
      ]
    );
  }
}
