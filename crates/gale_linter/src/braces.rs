//! Finding the braces of a block in source text, for the rules that scan
//! the source rather than the parsed tree, checking what follows an SCSS
//! `@if` or `@else` block, and checking that parentheses pair up.

use gale_css_parser::postcss_tree::{NodeRef, PostcssTree};
use gale_diagnostics::Diagnostic;

use crate::whitespace::char_span;

/// Whether the block whose closing brace is at `closing_brace_pos` opened on
/// the same line: no newline between the brace that opens it and this one.
pub fn is_block_single_line(source: &str, closing_brace_pos: usize) -> bool {
  let bytes = source.as_bytes();
  let mut depth = 1;
  let mut j = closing_brace_pos;
  while j > 0 {
    j -= 1;
    if bytes[j] == b'}' {
      depth += 1;
    } else if bytes[j] == b'{' {
      depth -= 1;
      if depth == 0 {
        let segment = &source[j..closing_brace_pos];
        return !segment.contains('\n');
      }
    }
  }
  true
}

/// An SCSS conditional at-rule, as the `scss/at-if-closing-brace-*` and
/// `scss/at-else-closing-brace-*` rules tell them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conditional {
  /// `@if`.
  If,
  /// `@else`, with or without a condition.
  Else,
}

impl Conditional {
  /// The at-rule's name.
  fn name(self) -> &'static str {
    match self {
      Self::If => "if",
      Self::Else => "else",
    }
  }

  /// The at-rules of `tree` with this name that have a sibling after them,
  /// each with that sibling.
  fn followed<'t>(
    self,
    tree: &'t PostcssTree<'t>,
  ) -> impl Iterator<Item = (NodeRef<'t>, NodeRef<'t>)> {
    tree
      .walk_at_rules()
      .filter(move |at| at.name() == self.name())
      .filter_map(|at| at.node().next().map(|next| (at.node(), next)))
  }
}

/// Whether `node` is an at-rule with one of `names`.
fn is_at_rule(node: NodeRef, names: &[&str]) -> bool {
  node
    .as_at_rule()
    .is_some_and(|at| names.contains(&at.name()))
}

/// stylelint-scss's `sassConditionalBraceNLAfterChecker` with
/// `always-last-in-chain`: a line break after the last statement of a chain,
/// and none before an `@else`.  Reports the character after the brace.
pub fn conditional_newline_after(
  tree: &PostcssTree,
  source: &str,
  conditional: Conditional,
  rule: &'static str,
) -> Vec<Diagnostic> {
  conditional
    .followed(tree)
    .filter_map(|(node, next)| {
      let has_newline = next.before().contains(['\n', '\r']);
      let expectation = match (is_at_rule(next, &["else", "elseif"]), has_newline) {
        (true, true) => "Unexpected",
        (false, false) => "Expected",
        _ => return None,
      };
      let name = conditional.name();
      Some(
        Diagnostic::new(
          rule,
          format!("{expectation} newline after \"}}\" of @{name} statement"),
        )
        .span(char_span(source, node.span().end())),
      )
    })
    .collect()
}

/// stylelint-scss's `sassConditionalBraceSpaceAfterChecker`: one space
/// (`always`) or nothing between a statement and the `@else` after it.
/// Reports the character after the brace.
pub fn conditional_space_after(
  tree: &PostcssTree,
  source: &str,
  conditional: Conditional,
  always: bool,
  rule: &'static str,
) -> Vec<Diagnostic> {
  let (expected, wording) = if always {
    (" ", "Expected single")
  } else {
    ("", "Unexpected")
  };
  conditional
    .followed(tree)
    .filter(|(_, next)| is_at_rule(*next, &["else"]) && next.before() != expected)
    .map(|(node, _)| {
      let name = conditional.name();
      Diagnostic::new(
        rule,
        format!("{wording} space after \"}}\" of @{name} statement"),
      )
      .span(char_span(source, node.span().end()))
    })
    .collect()
}

/// Whether every `)` in `params` closes an earlier `(` and every `(` is
/// closed.
pub fn parens_balance(params: &str) -> bool {
  let mut depth: i32 = 0;
  for ch in params.chars() {
    match ch {
      '(' => depth += 1,
      ')' => {
        depth -= 1;
        if depth < 0 {
          return false;
        }
      }
      _ => {}
    }
  }
  depth == 0
}
