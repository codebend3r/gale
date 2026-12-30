use gale_css_parser::postcss_tree::PostcssTree;
use gale_css_parser::value_parser;
use gale_diagnostics::{Diagnostic, Span};

use crate::hex_colors::is_valid_hex;
use crate::lint_env::LintEnv;
use crate::options::{InvalidOption, Setting};
use crate::rule::{Check, RuleContext, declare_rule};
use crate::rules::spacing::index_in;

const NAME: &str = "color-no-invalid-hex";

declare_rule! {
  pub struct ColorNoInvalidHex => ColorNoInvalidHexCheck {
    name: NAME,
    description: "Disallow invalid hex colors",
    default_severity: Error,
  }
}

/// `color-no-invalid-hex`, which takes no options.
pub struct ColorNoInvalidHexCheck;

impl ColorNoInvalidHexCheck {
  /// Stylelint validates `{ actual: primary }` with nothing possible: the
  /// rule takes nothing but `true`.
  fn from_setting(setting: &Setting, _env: &LintEnv) -> Result<Self, Vec<InvalidOption>> {
    let mut options = setting.options();
    options.no_primary();
    options.finish()?;
    Ok(Self)
  }
}

impl Check for ColorNoInvalidHexCheck {
  /// Flags the words of every declaration's value that start with an invalid
  /// hex color, at the color, as Stylelint reports it: functions whose name
  /// ends in `url` are left alone.
  fn check(&self, tree: &PostcssTree, _ctx: &RuleContext) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for decl in tree.walk_decls() {
      // Stylelint reads `decl.value`, without the comments next to spaces,
      // and counts from the start of the declaration without a `*` or `_`
      // hack: its columns are early by what each leaves out.
      let hack = decl.prop_start() - decl.span().offset;
      let value = decl.value();
      if !value.contains('#') || value.contains('[') {
        continue;
      }
      let parsed = value_parser::parse(value);
      value_parser::walk(&parsed, &mut |node| {
        if node.is_function() && node.value.ends_with("url") {
          return false;
        }
        if !node.is_word() {
          return true;
        }
        let Some(rest) = node.value.strip_prefix('#') else {
          return true;
        };
        let digits = rest.bytes().take_while(u8::is_ascii_alphanumeric).count();
        if digits == 0 {
          return true;
        }
        let hex = &node.value[..=digits];
        if !is_valid_hex(hex) {
          let at = |index| index_in(tree.source(), decl.value_start() - hack, value, index);
          let start = at(node.source_index);
          diags.push(
            Diagnostic::new(NAME, format!("Unexpected invalid hex color \"{hex}\""))
              .message_args([hex])
              .span(Span::from_range(start, at(node.source_index + hex.len()))),
          );
        }
        true
      });
    }
    diags
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  use crate::testing::{CheckSource, configured, ctx_with_source, invalid_options, lint};
  use gale_css_parser::Syntax;
  use serde_json::json;

  fn check(value: &str) -> Vec<Diagnostic> {
    let source = format!("a {{ color: {value}; }}");
    configured(&ColorNoInvalidHex, None).check_source(&ctx_with_source(&source))
  }

  #[test]
  fn reports_invalid_hex_chars() {
    let d = check("#gg0000");
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("#gg0000"));
    // At the color, as Stylelint reports it.
    assert_eq!(d[0].span, Span::new(11, 7));
  }

  #[test]
  fn reports_invalid_hex_length() {
    assert_eq!(check("#12345").len(), 1);
  }

  #[test]
  fn allows_valid_hex() {
    assert!(check("#fff").is_empty());
    assert!(check("#ff00ff").is_empty());
    assert!(check("#ff00ff80").is_empty());
  }

  #[test]
  fn skips_comments_and_urls() {
    assert!(check("red /* #zz */").is_empty());
    assert!(check("url(a.svg#zz)").is_empty());
  }

  /// The column and colour of each report in a one-line `source`.
  fn reported(source: &str, syntax: Syntax) -> Vec<(usize, &str)> {
    lint(NAME, json!(true), source, syntax)
      .into_iter()
      .map(|d| {
        let color = d.message.split('"').nth(1).unwrap_or_default();
        let start = d.span.offset;
        let found = source
          .find(color)
          .map_or("", |_| &source[start..start + d.span.length]);
        (start + 1, found)
      })
      .collect()
  }

  #[test]
  fn reads_every_declaration() {
    assert_eq!(
      reported(":root { --a: #12345; }", Syntax::Css),
      [(14, "#12345")]
    );
    assert_eq!(
      reported("@font-face { x: #zz; }", Syntax::Css),
      [(17, "#zz")]
    );
    assert_eq!(reported("$a: #12345;", Syntax::Scss), [(5, "#12345")]);
    // Only a lower case `url` is left alone.
    assert_eq!(
      reported("@font-face { x: URL(#zz); }", Syntax::Css).len(),
      1
    );
  }

  #[test]
  fn reads_only_the_words_of_a_value() {
    let css = "a { b: \"#gg\"; c: src-url(#zz); d: x#zz; e: [#zz]; f: //x; }";
    assert!(reported(css, Syntax::Css).is_empty());
  }

  #[test]
  fn counts_columns_as_stylelint_does() {
    // A hack and a comment dropped from the value each move the column back.
    let columns = |css| {
      lint(NAME, json!(true), css, Syntax::Css)
        .into_iter()
        .map(|d| d.span.offset + 1)
        .collect::<Vec<_>>()
    };
    assert_eq!(columns("a { *b: #12345 }"), [8]);
    assert_eq!(columns("a { b: 1px /* x */ #12 }"), [13]);
  }

  #[test]
  fn counts_the_characters_of_a_comment_as_stylelint_does() {
    // Stylelint reports columns 13 to 16, which end inside the comment.
    let css = "a { b: 1px /* \u{e9}\u{e9}\u{e9}\u{e9} */ #12 \u{e9}}";
    let found = lint(NAME, json!(true), css, Syntax::Css);
    let texts: Vec<_> = found
      .iter()
      .map(|d| &css[d.span.offset..d.span.offset + d.span.length])
      .collect();
    assert_eq!(texts, ["* \u{e9}"]);
  }

  #[test]
  fn options_are_validated_like_stylelint() {
    assert!(invalid_options(NAME, serde_json::json!([true, { "anything": 1 }])).is_empty());
    assert_eq!(
      invalid_options(NAME, serde_json::json!("always")),
      ["Unexpected option value \"always\" for rule \"color-no-invalid-hex\""]
    );
  }
}
