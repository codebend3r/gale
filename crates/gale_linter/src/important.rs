//! Finding the `!important` of a declaration, for the rules that report it.

use std::sync::LazyLock;

use gale_css_parser::postcss_tree::DeclRef;
use gale_css_parser::value_parser;
use gale_diagnostics::Span;
use regex::Regex;

/// `!important` as Stylelint's `getImportantPosition` looks for it.
static IMPORTANT: LazyLock<Regex> =
  LazyLock::new(|| Regex::new(r"(?i)!\s*important\b").expect("valid regex"));

/// Where Stylelint reports the `!important` of `decl`: the first text that
/// spells it, even in a string or comment, or the whole declaration when
/// none does.
pub fn important_position(decl: DeclRef) -> Span {
  let span = decl.span();
  IMPORTANT.find(decl.source_text()).map_or(span, |found| {
    Span::new(span.offset + found.start(), found.len())
  })
}

/// The flag that makes `decl` important, with the spaces in front of it: what
/// a fix removes.  `None` when a comment splits the flag, or when it follows
/// `//` on its line, which outside SCSS is no comment to the parser but may
/// be one to the author.
pub fn important_flag(decl: DeclRef) -> Option<Span> {
  let value = decl.written_value();
  // The value ends where the parser split the flag off.
  let value_end = decl.value_start() + value.len();
  let rest = decl
    .source_text()
    .get(value_end.checked_sub(decl.span().offset)?..)?;
  let flag = IMPORTANT.find(rest)?;
  let gap = &rest[..flag.start()];
  if !gap.trim().is_empty() {
    return None;
  }
  let line = if gap.contains('\n') {
    ""
  } else {
    &value[value.rfind('\n').map_or(0, |at| at + 1)..]
  };
  let has_line_comment = value_parser::parse(line)
    .windows(2)
    .any(|pair| pair[0].is_slash() && pair[1].is_slash());
  if has_line_comment {
    return None;
  }
  let kept = gap.trim_end_matches([' ', '\t']).len();
  Some(Span::from_range(value_end + kept, value_end + flag.end()))
}
