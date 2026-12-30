use gale_css_parser::postcss_tree::PostcssTree;
use gale_diagnostics::{Diagnostic, Edit, Fix};

use crate::important::{important_flag, important_position};
use crate::lint_env::LintEnv;
use crate::options::{InvalidOption, Setting};
use crate::rule::{Check, RuleContext, declare_rule};

const NAME: &str = "declaration-no-important";

declare_rule! {
  /// Reports use of `!important` in declarations.
  ///
  /// Equivalent to Stylelint's `declaration-no-important` rule.
  pub struct DeclarationNoImportant => DeclarationNoImportantCheck {
    name: NAME,
    description: "Disallow !important within declarations",
    default_severity: Warning,
  }
}

/// `declaration-no-important`, which takes no options.
pub struct DeclarationNoImportantCheck;

impl DeclarationNoImportantCheck {
  /// Stylelint validates `{ actual: primary }` with nothing possible: the
  /// rule takes nothing but `true`.
  fn from_setting(setting: &Setting, _env: &LintEnv) -> Result<Self, Vec<InvalidOption>> {
    let mut options = setting.options();
    options.no_primary();
    options.finish()?;
    Ok(Self)
  }
}

impl Check for DeclarationNoImportantCheck {
  /// Flags every `!important` declaration, wherever it sits, as Stylelint's
  /// `walkDecls` does.  The fix removes the flag along with the whitespace
  /// in front of it.
  fn check(&self, tree: &PostcssTree, _ctx: &RuleContext) -> Vec<Diagnostic> {
    tree
      .walk_decls()
      .filter(|decl| decl.important())
      .map(|decl| {
        let message = format!("Unexpected !important in declaration \"{}\"", decl.prop());
        // Point the diagnostic at the `!important` text, so that
        // `disable-line` comments on its line (which may differ from the
        // declaration's first line) suppress it.
        let diagnostic = Diagnostic::new(NAME, message).span(important_position(decl));
        match important_flag(decl) {
          Some(flag) => diagnostic.fix(Fix::new("Remove !important", vec![Edit::new(flag, "")])),
          None => diagnostic,
        }
      })
      .collect()
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use gale_css_parser::Syntax;

  use crate::testing::{CheckSource, configured, context, ctx_with_source, fix};

  #[test]
  fn reports_important() {
    let src = "a { color: red !important; }";
    let d = configured(&DeclarationNoImportant, None).check_source(&ctx_with_source(src));
    assert_eq!(d.len(), 1);
    assert_eq!(
      d[0].message,
      "Unexpected !important in declaration \"color\""
    );
    assert_eq!((d[0].span.offset, d[0].span.length), (15, 10));
    assert!(d[0].fix.is_some());
  }

  #[test]
  fn allows_no_important() {
    let src = "a { color: red; }";
    let d = configured(&DeclarationNoImportant, None).check_source(&ctx_with_source(src));
    assert!(d.is_empty());
  }

  /// The text of each problem in `source`.
  fn reported(source: &str, syntax: Syntax) -> Vec<&str> {
    configured(&DeclarationNoImportant, None)
      .check_source(&context(source, syntax))
      .iter()
      .map(|d| &source[d.span.offset..d.span.end()])
      .collect()
  }

  #[test]
  fn checks_declarations_directly_in_at_rules() {
    for source in [
      "@font-face { font-family: x !important; }",
      "@page { margin: 0 !important; }",
      "a { @media print { top: 0 !important; } }",
    ] {
      for syntax in [Syntax::Css, Syntax::Scss, Syntax::Less] {
        assert_eq!(reported(source, syntax), ["!important"], "{source}");
      }
    }
    for source in [
      "@mixin m { top: 0 !important; }",
      "a { @include m { top: 0 !important; } }",
      "a { @if $b { top: 0 !important; } }",
      "$v: 0 !important;",
    ] {
      assert_eq!(reported(source, Syntax::Scss), ["!important"], "{source}");
    }
  }

  #[test]
  fn fix_removes_the_flag_and_the_space_before_it() {
    let options = serde_json::json!(true);
    for syntax in [Syntax::Css, Syntax::Scss] {
      assert_eq!(
        fix(
          "declaration-no-important",
          options.clone(),
          "a { color: red !IMPORTANT; top: 0 !important }",
          syntax
        ),
        "a { color: red; top: 0 }"
      );
    }
  }

  #[test]
  fn spaced_flag_is_reported_and_fixed() {
    let source = "a { color: red ! important; }";
    assert_eq!(reported(source, Syntax::Css), ["! important"]);
    assert_eq!(
      fix(
        "declaration-no-important",
        serde_json::json!(true),
        source,
        Syntax::Css
      ),
      "a { color: red; }"
    );
  }

  /// `source` after `--fix`.
  fn fixed(source: &str, syntax: Syntax) -> String {
    let options = serde_json::json!(true);
    fix("declaration-no-important", options, source, syntax)
  }

  #[test]
  fn fix_leaves_strings_and_comments_alone() {
    for syntax in [Syntax::Css, Syntax::Scss, Syntax::Less] {
      for (source, expected) in [
        (
          "a { content: \"!important\" !important; }",
          "a { content: \"!important\"; }",
        ),
        (
          "a { top: 0 /* !important */ !important; }",
          "a { top: 0 /* !important */; }",
        ),
        (
          "a { top: 0 !important /* no !important */; }",
          "a { top: 0 /* no !important */; }",
        ),
        (
          "a { background: url(//x.test/a.png) !important; }",
          "a { background: url(//x.test/a.png); }",
        ),
      ] {
        assert_eq!(fixed(source, syntax), expected, "{syntax:?}");
      }
    }
  }

  #[test]
  fn fix_leaves_line_comments_alone() {
    let source = "a { top: 0 !important // no !important\n; }";
    assert_eq!(
      fixed(source, Syntax::Scss),
      "a { top: 0 // no !important\n; }"
    );
    // The parser reads the last flag here, which is in the comment.
    for syntax in [Syntax::Css, Syntax::Less] {
      assert_eq!(fixed(source, syntax), source, "{syntax:?}");
      assert_eq!(reported(source, syntax), ["!important"], "{syntax:?}");
    }
    // The line break that ends the comment stays.
    assert_eq!(
      fixed("a { top: 0 // x\n  !important; }", Syntax::Scss),
      "a { top: 0 // x\n; }"
    );
  }

  #[test]
  fn a_flag_split_by_a_comment_is_reported_without_a_fix() {
    for source in [
      "a { content: \"!important\" !/**/important; }",
      "a { top: 0 !/* !important */ important; }",
    ] {
      for syntax in [Syntax::Css, Syntax::Scss, Syntax::Less] {
        assert_eq!(fixed(source, syntax), source, "{syntax:?}");
        assert_eq!(reported(source, syntax), ["!important"], "{syntax:?}");
      }
    }
  }
}
