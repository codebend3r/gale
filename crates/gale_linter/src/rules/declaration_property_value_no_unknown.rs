use gale_css_parser::postcss_tree::{DeclRef, PostcssTree};
use gale_diagnostics::{Diagnostic, Span};

use crate::chars::is_word_or_hyphen_byte;
use crate::data::CSS_WIDE_KEYWORDS;
use crate::lint_env::LintEnv;
use crate::list_rules::{Entries, KeyedList, keyed_option};
use crate::options::{Accept, InvalidOption, Setting, is_object_of_strings};
use crate::rule::{Check, RuleContext, declare_rule};
use crate::standard_syntax::{is_standard_syntax_property, is_standard_syntax_value};

const NAME: &str = "declaration-property-value-no-unknown";

declare_rule! {
  /// Disallow unknown values for known properties.
  ///
  /// This is a conservative first implementation that checks a small set of
  /// properties with well-defined keyword values. It intentionally skips
  /// validation for:
  /// - Values containing `var()`, `env()`, or other function calls
  /// - Custom properties (`--*`)
  /// - Preprocessor syntax (`$variable`, `@variable`, interpolation, Sass nested properties)
  /// - Values with CSS-wide keywords (`inherit`, `initial`, `unset`, `revert`, `revert-layer`)
  ///
  /// Equivalent to Stylelint's `declaration-property-value-no-unknown` rule.
  pub struct DeclarationPropertyValueNoUnknown => DeclarationPropertyValueNoUnknownCheck {
    name: NAME,
    description: "Disallow unknown values for known properties",
    default_severity: Error,
  }
}

/// `declaration-property-value-no-unknown` as configured.
pub struct DeclarationPropertyValueNoUnknownCheck {
  /// `ignoreProperties`: for each property name (or `/regex/`), the values
  /// (names or `/regex/` entries) that are not checked.
  ignore_properties: KeyedList,
}

impl DeclarationPropertyValueNoUnknownCheck {
  /// Stylelint's options: `true`, then `ignoreProperties` (an object of
  /// value lists), `propertiesSyntax` and `typesSyntax` (objects of
  /// strings).  Gale accepts but does not apply the two syntax options.
  fn from_setting(setting: &Setting, _env: &LintEnv) -> Result<Self, Vec<InvalidOption>> {
    let mut options = setting.options();
    options.no_primary();
    let ignore_properties = keyed_option(&mut options, "ignoreProperties", Entries::Patterns);
    options.value("propertiesSyntax", &[Accept::Test(is_object_of_strings)]);
    options.value("typesSyntax", &[Accept::Test(is_object_of_strings)]);
    options.finish()?;
    Ok(Self { ignore_properties })
  }

  /// Stylelint's `optionsMatchesEntry`: the first `ignoreProperties` entry
  /// naming the property decides whether its value is ignored.
  fn is_ignored(&self, prop: &str, value: &str) -> bool {
    self.ignore_properties.first_matches(prop, value)
  }
}

/// Valid single keywords for the `display` property: those css-tree, which
/// Stylelint validates values with, accepts, legacy vendor values included.
const DISPLAY_KEYWORDS: &[&str] = &[
  "-moz-box",
  "-moz-inline-box",
  "-moz-inline-stack",
  "-ms-grid",
  "-ms-inline-flexbox",
  "-ms-inline-grid",
  "-webkit-box",
  "-webkit-flex",
  "-webkit-inline-box",
  "-webkit-inline-flex",
  "block",
  "contents",
  "flex",
  "flow",
  "flow-root",
  "grid",
  "inline",
  "inline-block",
  "inline-flex",
  "inline-grid",
  "inline-list-item",
  "inline-table",
  "list-item",
  "none",
  "ruby",
  "ruby-base",
  "ruby-base-container",
  "ruby-text",
  "ruby-text-container",
  "run-in",
  "table",
  "table-caption",
  "table-cell",
  "table-column",
  "table-column-group",
  "table-footer-group",
  "table-header-group",
  "table-row",
  "table-row-group",
];

/// `display` keywords the css-tree of Stylelint 17 accepts on top of
/// [`DISPLAY_KEYWORDS`].
const DISPLAY_KEYWORDS_SINCE_17: &[&str] = &["grid-lanes", "inline-grid-lanes", "math"];

/// Valid keywords for the `position` property.
const POSITION_KEYWORDS: &[&str] = &["absolute", "fixed", "relative", "static", "sticky"];

/// Valid keywords for the `float` property.
const FLOAT_KEYWORDS: &[&str] = &["inline-end", "inline-start", "left", "none", "right"];

impl Check for DeclarationPropertyValueNoUnknownCheck {
  /// Checks every declaration.
  fn check(&self, tree: &PostcssTree, _ctx: &RuleContext) -> Vec<Diagnostic> {
    let mut all_diags = Vec::new();
    for decl in tree.walk_decls() {
      if !decl.is_standard_syntax()
        || !is_standard_syntax_property(decl.prop())
        || !is_standard_syntax_value(decl.value().trim())
      {
        continue;
      }
      if self.is_ignored(decl.prop(), decl.value().trim()) {
        continue;
      }
      all_diags.extend(self.check_decl(decl));
    }
    all_diags
  }
}

impl DeclarationPropertyValueNoUnknownCheck {
  /// Flags a value keyword the property does not accept. Custom properties and
  /// values containing function calls are skipped as unverifiable.
  fn check_decl(&self, decl: DeclRef) -> Vec<Diagnostic> {
    let property = decl.prop().to_ascii_lowercase();
    let written = decl.value().trim();
    // The value, as Stylelint reports it.
    let value_span = Span::new(decl.value_start(), written.len());

    // Skip custom properties
    if property.starts_with("--") {
      return vec![];
    }

    let value = written.to_ascii_lowercase();

    // Skip empty values (parser may handle these)
    if value.is_empty() {
      return vec![];
    }

    // Skip values containing function calls — too complex to validate statically
    if contains_function_call(&value) {
      return vec![];
    }

    // Skip CSS-wide keywords (valid for any property)
    if is_lowercase_css_wide_keyword(&value) {
      return vec![];
    }

    // Skip values with !important stripped (already handled by parser, but be safe)
    let value_clean = value
      .strip_suffix("!important")
      .map(|v| v.trim())
      .unwrap_or(&value);

    if value_clean.is_empty() || is_lowercase_css_wide_keyword(value_clean) {
      return vec![];
    }

    // Only validate properties we have keyword lists for
    let valid_keywords: Option<&[&str]> = match property.as_str() {
      "display" => Some(DISPLAY_KEYWORDS),
      "position" => Some(POSITION_KEYWORDS),
      "float" => Some(FLOAT_KEYWORDS),
      "text-decoration-skip" => Some(&["none", "auto", "ink", "spaces", "edges", "box-decoration"]),
      _ => None,
    };

    let Some(keywords) = valid_keywords else {
      return vec![];
    };

    // For display, handle multi-keyword syntax (e.g., "inline flex")
    // by checking if each token is valid individually when there are
    // multiple tokens. For single-token values, check directly.
    let tokens: Vec<&str> = value_clean.split_whitespace().collect();

    // For properties that only accept single keywords
    if property == "position" || property == "float" || property == "text-decoration-skip" {
      if tokens.len() != 1 {
        return vec![
          Diagnostic::new(
            NAME,
            format!(
              "Unexpected unknown value \"{}\" for property \"{}\"",
              written,
              decl.prop()
            ),
          )
          .span(decl.span()),
        ];
      }
      if !keywords.contains(&tokens[0]) {
        return vec![
          Diagnostic::new(
            NAME,
            format!(
              "Unexpected unknown value \"{}\" for property \"{}\"",
              written,
              decl.prop()
            ),
          )
          .span(value_span),
        ];
      }
      return vec![];
    }

    // For display: check single-token values against the keyword list.
    // Multi-token display values (CSS Display Level 3) like "inline flex" are
    // harder to validate, so we skip them for now.
    let known_since_17 = property == "display"
      && crate::stylelint_version::stylelint_major_version() >= 17
      && tokens
        .first()
        .is_some_and(|token| DISPLAY_KEYWORDS_SINCE_17.contains(token));
    if tokens.len() == 1 && !keywords.contains(&tokens[0]) && !known_since_17 {
      return vec![
        Diagnostic::new(
          NAME,
          format!(
            "Unexpected unknown value \"{}\" for property \"{}\"",
            written,
            decl.prop()
          ),
        )
        .span(value_span),
      ];
    }

    vec![]
  }
}

/// Returns true if the value contains a CSS function call like `var()`, `env()`,
/// `calc()`, `rgb()`, etc.
fn contains_function_call(value: &str) -> bool {
  // Look for pattern: identifier followed by '('
  let bytes = value.as_bytes();
  for i in 0..bytes.len() {
    if bytes[i] == b'(' && i > 0 {
      // Check that the character before '(' is part of a function name
      let prev = bytes[i - 1];
      if is_word_or_hyphen_byte(prev) {
        return true;
      }
    }
  }
  false
}

/// Whether the value is exactly a lowercase CSS-wide keyword (`inherit`,
/// `initial`, `unset`, `revert` or similar). Case-sensitive, unlike
/// [`crate::data::is_css_wide_keyword`]: `INHERIT` does not match.
fn is_lowercase_css_wide_keyword(value: &str) -> bool {
  CSS_WIDE_KEYWORDS.contains(&value)
}

#[cfg(test)]
mod tests {
  use super::*;

  use crate::testing::{
    CheckSource, configured, ctx_with_source, invalid_options, scss_ctx_with_source,
  };

  fn decl(property: &str, value: &str) -> String {
    format!("a {{ {property}: {value}; }}")
  }

  // --- display ---

  #[test]
  fn allows_valid_display_values() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    for kw in &[
      "block",
      "inline",
      "flex",
      "grid",
      "none",
      "contents",
      "inline-block",
      "inline-flex",
      "inline-grid",
      "table",
      "flow-root",
      "list-item",
    ] {
      let d = rule.check_source(&ctx_with_source(&decl("display", kw)));
      assert!(d.is_empty(), "Expected '{}' to be valid for display", kw);
    }
  }

  #[test]
  fn allows_legacy_vendor_display_values() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    // docusaurus: `display: -webkit-box` for line clamping.
    for value in [
      "-webkit-box",
      "-ms-inline-flexbox",
      "-moz-inline-stack",
      "flow",
    ] {
      let d = rule.check_source(&ctx_with_source(&decl("display", value)));
      assert!(d.is_empty(), "{value}");
    }
    let d = rule.check_source(&ctx_with_source(&decl("display", "-ms-flexbox")));
    assert_eq!(d.len(), 1, "css-tree does not know -ms-flexbox");
  }

  #[test]
  fn reports_invalid_display_value() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    let d = rule.check_source(&ctx_with_source(&decl("display", "banana")));
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("banana"));
    assert!(d[0].message.contains("display"));
    // At the value, wherever it starts.
    assert_eq!(d[0].span, Span::new(13, 6));
    let source = "a { DISPLAY :  Banana; }";
    let d = rule.check_source(&ctx_with_source(source));
    assert_eq!(
      d[0].message,
      "Unexpected unknown value \"Banana\" for property \"DISPLAY\""
    );
    assert_eq!(d[0].span, Span::new(15, 6));
  }

  #[test]
  fn allows_css_wide_keywords_for_display() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    for kw in &["inherit", "initial", "unset", "revert", "revert-layer"] {
      let d = rule.check_source(&ctx_with_source(&decl("display", kw)));
      assert!(d.is_empty(), "Expected '{}' to be valid for display", kw);
    }
  }

  #[test]
  fn skips_display_with_var() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    let d = rule.check_source(&ctx_with_source(&decl("display", "var(--my-display)")));
    assert!(d.is_empty());
  }

  // --- position ---

  #[test]
  fn allows_valid_position_values() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    for kw in &["static", "relative", "absolute", "fixed", "sticky"] {
      let d = rule.check_source(&ctx_with_source(&decl("position", kw)));
      assert!(d.is_empty(), "Expected '{}' to be valid for position", kw);
    }
  }

  #[test]
  fn reports_invalid_position_value() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    let d = rule.check_source(&ctx_with_source(&decl("position", "floating")));
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("floating"));
    assert!(d[0].message.contains("position"));
  }

  // --- float ---

  #[test]
  fn allows_valid_float_values() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    for kw in &["left", "right", "none", "inline-start", "inline-end"] {
      let d = rule.check_source(&ctx_with_source(&decl("float", kw)));
      assert!(d.is_empty(), "Expected '{}' to be valid for float", kw);
    }
  }

  #[test]
  fn reports_invalid_float_value() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    let d = rule.check_source(&ctx_with_source(&decl("float", "center")));
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("center"));
    assert!(d[0].message.contains("float"));
  }

  // --- skip cases ---

  #[test]
  fn skips_custom_properties() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    let d = rule.check_source(&ctx_with_source(&decl("--my-prop", "anything")));
    assert!(d.is_empty());
  }

  #[test]
  fn skips_preprocessor_syntax() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    // primer/css: utilities generated from a map of values.
    for source in [
      "@each $p in $list { .p-#{$p} { position: $p !important; } }",
      "a { display: $display; }",
      "a { display: map.$display; }",
      "a { float: #{$side}; }",
      "a { #{$prop}: banana; }",
    ] {
      let d = rule.check_source(&scss_ctx_with_source(source));
      assert!(d.is_empty(), "{source}");
    }
    let d = rule.check_source(&scss_ctx_with_source("a { position: floating; }"));
    assert_eq!(d.len(), 1);
  }

  #[test]
  fn skips_unknown_properties() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    // We don't validate properties we don't have keyword lists for
    let d = rule.check_source(&ctx_with_source(&decl("color", "banana")));
    assert!(d.is_empty());
  }

  #[test]
  fn skips_values_with_env() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    let d = rule.check_source(&ctx_with_source(&decl(
      "display",
      "env(safe-area-inset-top)",
    )));
    assert!(d.is_empty());
  }

  #[test]
  fn skips_multi_token_display() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    // CSS Display Level 3 multi-keyword syntax
    let d = rule.check_source(&ctx_with_source(&decl("display", "inline flex")));
    assert!(d.is_empty());
  }

  #[test]
  fn reports_multiple_tokens_for_position() {
    let rule = configured(&DeclarationPropertyValueNoUnknown, None);
    let d = rule.check_source(&ctx_with_source(&decl("position", "absolute fixed")));
    assert_eq!(d.len(), 1);
  }

  #[test]
  fn ignore_properties_skips_listed_values() {
    let rule = configured(
      &DeclarationPropertyValueNoUnknown,
      serde_json::json!([true, { "ignoreProperties": { "/^disp/": ["/^fancy/"], "float": "middle" } }]),
    );
    assert!(
      rule
        .check_source(&ctx_with_source(&decl("display", "fancy-box")))
        .is_empty()
    );
    assert!(
      rule
        .check_source(&ctx_with_source(&decl("float", "middle")))
        .is_empty()
    );
    assert_eq!(
      rule
        .check_source(&ctx_with_source(&decl("display", "plain-box")))
        .len(),
      1
    );
  }

  #[test]
  fn options_are_validated_like_stylelint() {
    assert!(
      invalid_options(
        NAME,
        serde_json::json!([true, {
          "ignoreProperties": { "display": ["x"], "/^float/": "y" },
          "propertiesSyntax": { "size": "<length>" },
          "typesSyntax": { "my-type": "<number>" }
        }])
      )
      .is_empty()
    );
    assert_eq!(
      invalid_options(NAME, serde_json::json!("always")),
      ["Unexpected option value \"always\" for rule \"declaration-property-value-no-unknown\""]
    );
    assert_eq!(
      invalid_options(
        NAME,
        serde_json::json!([true, { "propertiesSyntax": { "size": 1 } }])
      ),
      [
        "Invalid value \"{\"size\":1}\" for option \"propertiesSyntax\" of rule \"declaration-property-value-no-unknown\""
      ]
    );
  }
}
