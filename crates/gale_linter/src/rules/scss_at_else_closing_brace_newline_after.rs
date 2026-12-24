use gale_css_parser::Syntax;
use gale_css_parser::postcss_tree::PostcssTree;
use gale_diagnostics::Diagnostic;

use crate::braces::{Conditional, conditional_newline_after};
use crate::lint_env::LintEnv;
use crate::options::{InvalidOption, Setting};
use crate::rule::{Check, RuleContext, declare_rule};

const NAME: &str = "scss/at-else-closing-brace-newline-after";

declare_rule! {
  /// Require or disallow a newline after the closing brace of `@else`
  /// statements.
  ///
  /// Default: `"always-last-in-chain"` — require a newline after an `@else`
  /// that ends its chain, and disallow one before another `@else`.
  ///
  /// Equivalent to `scss/at-else-closing-brace-newline-after`.
  pub struct ScssAtElseClosingBraceNewlineAfter => ScssAtElseClosingBraceNewlineAfterCheck {
    name: NAME,
    description: "Require or disallow a newline after the closing brace of @else statements",
    default_severity: Warning,
  }
}

/// `scss/at-else-closing-brace-newline-after`, whose only primary option is
/// `"always-last-in-chain"`.
pub struct ScssAtElseClosingBraceNewlineAfterCheck;

impl ScssAtElseClosingBraceNewlineAfterCheck {
  /// stylelint-scss's options: `"always-last-in-chain"`, then a secondary
  /// object whose only key is `disableFix` (which every rule takes), so any
  /// other key is unknown.
  fn from_setting(setting: &Setting, _env: &LintEnv) -> Result<Self, Vec<InvalidOption>> {
    let mut options = setting.options();
    options.primary_one_of(&["always-last-in-chain"]);
    options.disable_fix();
    options.finish()?;
    Ok(Self)
  }
}

impl Check for ScssAtElseClosingBraceNewlineAfterCheck {
  /// Flags an `@else` block followed by an `@else` on another line, or by
  /// anything else on the same line.
  fn check(&self, tree: &PostcssTree, ctx: &RuleContext) -> Vec<Diagnostic> {
    if !matches!(ctx.syntax, Syntax::Scss | Syntax::Sass) {
      return vec![];
    }
    conditional_newline_after(tree, ctx.source, Conditional::Else, NAME)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  use crate::testing::{CheckSource, configured, ctx_with_source, scss_ctx_with_source};

  #[test]
  fn allows_newline_after_else() {
    let rule = configured(&ScssAtElseClosingBraceNewlineAfter, None);
    let ctx = scss_ctx_with_source("@if $c { a: b; } @else { c: d; }\n.foo {}");
    let d = rule.check_source(&ctx);
    assert!(d.is_empty());
  }

  #[test]
  fn allows_eof_after_else() {
    let rule = configured(&ScssAtElseClosingBraceNewlineAfter, None);
    let ctx = scss_ctx_with_source("@if $c { a: b; } @else { c: d; }");
    let d = rule.check_source(&ctx);
    assert!(d.is_empty());
  }

  #[test]
  fn skips_non_scss() {
    let rule = configured(&ScssAtElseClosingBraceNewlineAfter, None);
    let ctx = ctx_with_source("@else { } .foo {}");
    assert!(rule.check_source(&ctx).is_empty());
  }

  #[test]
  fn reports_like_stylelint_scss() {
    let rule = configured(&ScssAtElseClosingBraceNewlineAfter, None);
    for (source, expected) in [
      (
        "@if $a {} @else if $b {}\n@else {}",
        Some((24, "Unexpected newline after \"}\" of @else statement")),
      ),
      (
        "@if $a {} @else if $b {} c {}",
        Some((24, "Expected newline after \"}\" of @else statement")),
      ),
      (
        "@if $a {} @else {} c {}",
        Some((18, "Expected newline after \"}\" of @else statement")),
      ),
      ("c { @if $a {} @else {} }", None),
      ("@if $a {} @else if $b {} @else {}", None),
    ] {
      let reports = rule.check_source(&scss_ctx_with_source(source));
      let found: Vec<_> = reports
        .iter()
        .map(|d| (d.span.offset, d.message.as_str()))
        .collect();
      assert_eq!(found, Vec::from_iter(expected), "{source}");
    }
  }

  #[test]
  fn options_are_validated_like_stylelint_scss() {
    use crate::testing::invalid_options;
    let valid = serde_json::json!(["always-last-in-chain", { "disableFix": true }]);
    assert!(invalid_options(NAME, valid).is_empty());
    assert_eq!(
      invalid_options(NAME, serde_json::json!("always")),
      ["Invalid option value \"always\" for rule \"scss/at-else-closing-brace-newline-after\""]
    );
    assert_eq!(
      invalid_options(
        NAME,
        serde_json::json!(["always-last-in-chain", { "ignore": ["x"] }])
      ),
      ["Invalid option name \"ignore\" for rule \"scss/at-else-closing-brace-newline-after\""]
    );
  }
}
