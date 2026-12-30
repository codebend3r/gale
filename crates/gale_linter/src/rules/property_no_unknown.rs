use gale_css_parser::postcss_tree::{NodeRef, PostcssTree};
use gale_diagnostics::{Diagnostic, Span};

use crate::autoprefixable::vendor_prefix_len;
use crate::data::is_known_property;
use crate::lint_env::LintEnv;
use crate::options::{InvalidOption, Matchers, Setting};
use crate::rule::{Check, RuleContext, declare_rule};
use crate::standard_syntax::is_standard_syntax_property;

const NAME: &str = "property-no-unknown";

/// Stylelint's `nestingSupportedAtKeywords`: the at-rules that hold
/// declarations of CSS properties; any other ancestor makes them descriptors.
const NESTING_SUPPORTED_AT_RULES: &[&str] = &[
  "apply",
  "container",
  "layer",
  "media",
  "scope",
  "starting-style",
  "supports",
];

/// Stylelint's `isDescriptorDeclaration`.
fn is_descriptor_declaration(node: NodeRef) -> bool {
  node
    .ancestors()
    .filter_map(NodeRef::as_at_rule)
    .any(|at| !NESTING_SUPPORTED_AT_RULES.contains(&at.name().to_ascii_lowercase().as_str()))
}

declare_rule! {
  pub struct PropertyNoUnknown => PropertyNoUnknownCheck {
    name: NAME,
    description: "Disallow unknown properties",
    default_severity: Warning,
  }
}

/// `property-no-unknown` as configured.
pub struct PropertyNoUnknownCheck {
  /// `ignoreProperties`: exact names and `/regex/` entries.
  ignore_properties: Matchers,
  /// `ignoreSelectors`: the selectors of rules whose properties are not
  /// checked.
  ignore_selectors: Matchers,
  /// `ignoreAtRules`: the at-rules whose properties are not checked.
  ignore_at_rules: Matchers,
}

impl PropertyNoUnknownCheck {
  /// Stylelint's options: `true`, then `ignoreProperties`, `checkPrefixed`,
  /// `ignoreSelectors` and `ignoreAtRules`.  Gale accepts but does not yet
  /// apply `checkPrefixed`: it carries no vendor-prefixed property data.
  fn from_setting(setting: &Setting, _env: &LintEnv) -> Result<Self, Vec<InvalidOption>> {
    let mut options = setting.options();
    options.no_primary();
    let ignore_properties = options.matchers("ignoreProperties");
    options.flag("checkPrefixed");
    let ignore_selectors = options.matchers("ignoreSelectors");
    let ignore_at_rules = options.matchers("ignoreAtRules");
    options.finish()?;
    Ok(Self {
      ignore_properties,
      ignore_selectors,
      ignore_at_rules,
    })
  }
}

impl Check for PropertyNoUnknownCheck {
  /// Flags properties that are not standard CSS, skipping any matched by
  /// `ignoreProperties`; descriptors of at-rules such as `@font-face` and
  /// `@keyframes` are not properties.
  fn check(&self, tree: &PostcssTree, _ctx: &RuleContext) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for decl in tree.walk_decls() {
      let prop = decl.prop();
      if !decl.is_standard_syntax() || is_descriptor_declaration(decl.node()) {
        continue;
      }
      if !is_standard_syntax_property(prop) || prop.starts_with("--") || vendor_prefix_len(prop) > 0
      {
        continue;
      }
      if self.ignore_properties.matches(prop) {
        continue;
      }
      if let Some(rule) = decl.parent().and_then(NodeRef::as_rule)
        && self.ignore_selectors.matches(rule.selector())
      {
        continue;
      }
      if decl
        .node()
        .ancestors()
        .filter_map(NodeRef::as_at_rule)
        .any(|at| self.ignore_at_rules.matches(at.name()))
      {
        continue;
      }
      if !is_known_property(prop) {
        // Stylelint reports the property, not the whole declaration.
        let start = decl.prop_start();
        diags.push(
          Diagnostic::new(NAME, format!("Unexpected unknown property \"{prop}\""))
            .span(Span::from_range(start, start + prop.len())),
        );
      }
    }
    diags
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use gale_css_parser::Syntax;

  use crate::testing::{CheckSource, configured, context, ctx_with_source, lint};
  use serde_json::json;

  /// A rule `sel` holding the declarations `props`.
  fn style_node(sel: &str, props: &[(&str, &str)]) -> String {
    let decls: String = props.iter().map(|(p, v)| format!(" {p}: {v};")).collect();
    format!("{sel} {{{decls} }}")
  }

  #[test]
  fn reports_unknown() {
    let rule = configured(&PropertyNoUnknown, None);
    let node = style_node("a", &[("colr", "red")]);
    let d = rule.check_source(&ctx_with_source(&node));
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("colr"));
    // At the property, as Stylelint reports it.
    assert_eq!(d[0].span, Span::new(4, 4));
  }

  #[test]
  fn allows_known() {
    let rule = configured(&PropertyNoUnknown, None);
    let node = style_node("a", &[("color", "red"), ("COLOR", "red")]);
    assert!(rule.check_source(&ctx_with_source(&node)).is_empty());
  }

  #[test]
  fn skips_custom_and_vendor() {
    let rule = configured(&PropertyNoUnknown, None);
    let node = style_node("a", &[("--my-var", "1"), ("-webkit-appearance", "none")]);
    assert!(rule.check_source(&ctx_with_source(&node)).is_empty());
  }

  #[test]
  fn skips_preprocessor_declarations() {
    let rule = configured(&PropertyNoUnknown, None);
    let scss = "a { $v: 1; #{$p}-x: 1; font: { family: x; } }";
    assert!(rule.check_source(&context(scss, Syntax::Scss)).is_empty());
    let less = "a { @v: 1; .m(); }";
    assert!(rule.check_source(&context(less, Syntax::Less)).is_empty());
  }

  /// The line and property of each report in `source`.
  fn reported(options: serde_json::Value, source: &str, syntax: Syntax) -> Vec<(usize, &str)> {
    lint(NAME, options, source, syntax)
      .into_iter()
      .map(|d| {
        let line = source[..d.span.offset].matches('\n').count() + 1;
        (line, &source[d.span.offset..d.span.offset + d.span.length])
      })
      .collect()
  }

  #[test]
  fn reads_the_declarations_of_at_rules_that_nest_css() {
    let css = "@media print { colr: red; }\n\
      @supports (a: b) { colr: red; }\n\
      a { @container x (width > 1px) { colr: red; } }";
    assert_eq!(
      reported(json!(true), css, Syntax::Css),
      [(1, "colr"), (2, "colr"), (3, "colr")]
    );
  }

  #[test]
  fn skips_the_descriptors_of_other_at_rules() {
    let scss = "@keyframes k { to { colr: red; } }\n\
      @font-face { colr: x; }\n\
      @mixin m { a { colr: x; } }\n\
      a { @include n { colr: x; } }";
    assert!(reported(json!(true), scss, Syntax::Scss).is_empty());
  }

  #[test]
  fn skips_less_merge_properties() {
    let less = "a { colr+: 1; colr+_: 2; }";
    assert!(reported(json!(true), less, Syntax::Less).is_empty());
  }

  #[test]
  fn skips_only_a_whole_vendor_prefix() {
    let css = "a { -x-colr: 1; -colr: 2; }";
    assert_eq!(reported(json!(true), css, Syntax::Css), [(1, "-colr")]);
  }

  #[test]
  fn honours_ignore_at_rules() {
    let options = json!([true, { "ignoreAtRules": ["/^sup/", "media"] }]);
    let css = "@supports (a: b) { colr: x; }\n@media print { a { colr: x; } }\na { colr: x; }";
    assert_eq!(reported(options, css, Syntax::Css), [(3, "colr")]);
  }

  #[test]
  fn ignore_properties_is_case_sensitive() {
    let options = json!([true, { "ignoreProperties": ["mso-foo", "/^mso-b/"] }]);
    let css = "a { Mso-Foo: 1; mso-bar: 1; mso-foo: 1 }";
    assert_eq!(reported(options, css, Syntax::Css), [(1, "Mso-Foo")]);
  }

  #[test]
  fn ignore_properties_exact() {
    let node = style_node("a", &[("mso-padding-alt", "0")]);
    let opts = serde_json::json!({ "ignoreProperties": ["mso-padding-alt"] });
    let rule = configured(&PropertyNoUnknown, opts.clone());
    assert!(rule.check_source(&ctx_with_source(&node)).is_empty());
  }

  #[test]
  fn ignore_properties_regex_pattern() {
    let node = style_node("a", &[("mso-padding-alt", "0"), ("mso-table-lspace", "0")]);
    let opts = serde_json::json!({ "ignoreProperties": ["/^mso-/"] });
    let rule = configured(&PropertyNoUnknown, opts.clone());
    assert!(rule.check_source(&ctx_with_source(&node)).is_empty());
  }

  #[test]
  fn ignore_properties_regex_does_not_match_other() {
    let node = style_node("a", &[("colr", "red")]);
    let opts = serde_json::json!({ "ignoreProperties": ["/^mso-/"] });
    let rule = configured(&PropertyNoUnknown, opts.clone());
    assert_eq!(rule.check_source(&ctx_with_source(&node)).len(), 1);
  }

  #[test]
  fn options_are_validated_like_stylelint() {
    use crate::testing::invalid_options;
    let valid = serde_json::json!([true, {
      "ignoreProperties": ["/^mso-/"],
      "checkPrefixed": true,
      "ignoreSelectors": [":export"],
      "ignoreAtRules": ["/^my-/"]
    }]);
    assert!(invalid_options(NAME, valid).is_empty());
    assert_eq!(
      invalid_options(NAME, serde_json::json!([true, { "checkPrefixed": "yes" }])),
      ["Invalid value \"yes\" for option \"checkPrefixed\" of rule \"property-no-unknown\""]
    );
  }

  #[test]
  fn ignore_selectors_skips_matching_rules() {
    let rule = configured(
      &PropertyNoUnknown,
      serde_json::json!([true, { "ignoreSelectors": ["/^:export/"] }]),
    );
    let ignored = style_node(":export", &[("colr", "red")]);
    assert!(rule.check_source(&ctx_with_source(&ignored)).is_empty());
    let checked = style_node("a", &[("colr", "red")]);
    assert_eq!(rule.check_source(&ctx_with_source(&checked)).len(), 1);
  }
}
