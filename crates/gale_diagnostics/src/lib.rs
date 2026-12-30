use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Severity
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
  Error,
  Warning,
}

impl std::fmt::Display for Severity {
  /// Renders the severity as its lowercase Stylelint name.
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      Severity::Error => write!(f, "error"),
      Severity::Warning => write!(f, "warning"),
    }
  }
}

// ---------------------------------------------------------------------------
// Span
// ---------------------------------------------------------------------------

/// A byte-offset span into the source text.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Span {
  /// Byte offset from the start of the source.
  pub offset: usize,
  /// Length in bytes.
  pub length: usize,
}

impl Span {
  /// Builds a span from a byte offset and a byte length.
  pub fn new(offset: usize, length: usize) -> Self {
    Self { offset, length }
  }

  /// Create a span from a start (inclusive) and end (exclusive) byte offset.
  pub fn from_range(start: usize, end: usize) -> Self {
    debug_assert!(end >= start, "Span end must be >= start");
    Self {
      offset: start,
      length: end - start,
    }
  }

  /// The exclusive end byte offset.
  pub fn end(&self) -> usize {
    self.offset + self.length
  }
}

// ---------------------------------------------------------------------------
// SourceLineIndex
// ---------------------------------------------------------------------------

/// A character outside ASCII, which takes more bytes than UTF-16 units.
#[derive(Debug, Clone, Copy)]
struct WideChar {
  /// Byte offset where the character starts.
  start: usize,
  /// Byte offset just past it.
  end: usize,
  /// How many more bytes than UTF-16 code units the text up to and
  /// including this character takes.
  extra_after: usize,
}

/// Pre-built index for O(log n) byte-offset to line/column lookups.
///
/// Offsets are bytes, as every span in gale is.  Columns are what Stylelint
/// reports: PostCSS counts JavaScript string indices, which are UTF-16 code
/// units, so a character outside the Basic Multilingual Plane (an emoji)
/// takes two columns and any other character one, whatever its UTF-8
/// length.
///
/// This is gale's one line index: the parser, the PostCSS-style tree, the
/// Sass converter, the formatters and the language server all use it.
#[derive(Debug, Clone)]
pub struct SourceLineIndex {
  /// `line_starts[i]` is the byte offset where line `i` (0-indexed) begins.
  /// Line 0 always starts at byte 0.
  line_starts: Vec<usize>,
  /// The non-ASCII characters, in order.
  wide: Vec<WideChar>,
  /// Bytes taken by a byte order mark at the very start, which PostCSS
  /// drops before counting columns.
  bom: usize,
}

impl SourceLineIndex {
  /// Build a line index from the given source text.
  pub fn build(source: &str) -> Self {
    let mut line_starts = vec![0usize];
    for (i, b) in source.bytes().enumerate() {
      if b == b'\n' {
        line_starts.push(i + 1);
      }
    }
    let mut wide = Vec::new();
    if !source.is_ascii() {
      let mut extra = 0;
      for (start, ch) in source.char_indices().filter(|(_, ch)| !ch.is_ascii()) {
        extra += ch.len_utf8() - ch.len_utf16();
        wide.push(WideChar {
          start,
          end: start + ch.len_utf8(),
          extra_after: extra,
        });
      }
    }
    let bom = if source.starts_with('\u{FEFF}') {
      '\u{FEFF}'.len_utf8()
    } else {
      0
    };
    Self {
      line_starts,
      wide,
      bom,
    }
  }

  /// The 1-indexed line holding byte offset `offset`.
  pub fn line(&self, offset: usize) -> usize {
    match self.line_starts.binary_search(&offset) {
      Ok(exact) => exact + 1,
      Err(insert) => insert,
    }
  }

  /// The byte offset where 1-indexed `line` starts, or `None` past the
  /// last line.
  pub fn line_start(&self, line: usize) -> Option<usize> {
    line
      .checked_sub(1)
      .and_then(|i| self.line_starts.get(i))
      .copied()
  }

  /// Convert a byte offset to the 1-indexed (line, column) Stylelint
  /// reports: the column counts UTF-16 code units from the start of the
  /// line, not counting a byte order mark at the start of the file.
  ///
  /// An offset inside a multibyte character (a rule bug) counts from the
  /// start of that character.  One past the end of the text counts as
  /// though the text went on in ASCII.
  pub fn offset_to_location(&self, offset: usize) -> (usize, usize) {
    let line = self.line(offset);
    let mut line_start = self.line_starts[line - 1];
    if line == 1 {
      line_start = self.bom.min(offset);
    }
    (line, self.units_between(line_start, offset) + 1)
  }

  /// Convert a byte offset to a 1-indexed line and a 0-indexed UTF-16
  /// column counting every character of the line, a byte order mark
  /// included: the `Position` the Language Server Protocol uses, but for
  /// the 1-based line.
  pub fn offset_to_utf16_position(&self, offset: usize) -> (usize, usize) {
    let line = self.line(offset);
    let line_start = self.line_starts[line - 1];
    (line, self.units_between(line_start, offset))
  }

  /// UTF-16 code units in the text from byte `from` to byte `to`.
  fn units_between(&self, from: usize, to: usize) -> usize {
    self
      .units_before(to)
      .saturating_sub(self.units_before(from))
  }

  /// UTF-16 code units in the text before byte `offset`.
  fn units_before(&self, offset: usize) -> usize {
    // The characters that start before the offset.
    let count = self.wide.partition_point(|ch| ch.start < offset);
    let Some(last) = count.checked_sub(1).map(|i| self.wide[i]) else {
      return offset;
    };
    if offset < last.end {
      // Inside `last`: count from its start.
      let extra_before = count.checked_sub(2).map_or(0, |i| self.wide[i].extra_after);
      return last.start - extra_before;
    }
    offset - last.extra_after
  }
}

// ---------------------------------------------------------------------------
// Edit & Fix
// ---------------------------------------------------------------------------

/// A single text replacement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
  /// The span of text to replace.
  pub span: Span,
  /// The replacement text.
  pub new_text: String,
}

impl Edit {
  /// Builds an edit replacing `span` with `new_text`.
  pub fn new(span: Span, new_text: impl Into<String>) -> Self {
    Self {
      span,
      new_text: new_text.into(),
    }
  }
}

/// An auto-fix that can be applied to resolve a diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fix {
  pub description: String,
  pub edits: Vec<Edit>,
}

impl Fix {
  /// Builds a fix from a description and the edits that apply it.
  pub fn new(description: impl Into<String>, edits: Vec<Edit>) -> Self {
    Self {
      description: description.into(),
      edits,
    }
  }
}

// ---------------------------------------------------------------------------
// Diagnostic
// ---------------------------------------------------------------------------

/// Another source location explaining a diagnostic (for example, the
/// first occurrence of a duplicate). Offsets use the diagnostic's source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedLocation {
  pub span: Span,
  pub message: String,
}

/// How the message of a problem reporting a caught panic starts.
pub const INTERNAL_ERROR_PREFIX: &str = "Internal error ";

/// A single lint diagnostic emitted by a rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
  /// The rule that produced this diagnostic (e.g. `"color-no-invalid-hex"`).
  pub rule_name: String,
  /// Human-readable message.
  pub message: String,
  /// Severity level.
  pub severity: Severity,
  /// Location in the source text.
  pub span: Span,
  /// Path to the file this diagnostic belongs to (set by the runner).
  pub file_path: String,
  /// Optional auto-fix.
  pub fix: Option<Fix>,
  /// Documentation URL from the rule's `url` secondary option, surfaced as
  /// the `url` field of a Stylelint warning.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub url: Option<String>,
  /// What Stylelint passes the rule's message as `messageArgs`, such as the
  /// offending name and the pattern for a `*-pattern` rule.  A custom
  /// `message` option is filled in from these.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub message_args: Vec<String>,
  /// The placeholders a plugin rule fills in a custom `message` itself, such
  /// as `${value}`, each with its text.  They replace `message_args`.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub message_placeholders: Vec<(String, String)>,
  /// Supporting locations, relocated alongside the primary span.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub related: Vec<RelatedLocation>,
  /// Whether the message is printed as is, without the ` (rule-name)`
  /// suffix: a custom message under a Stylelint older than 16.25.
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub bare_message: bool,
}

/// The `rule_name` that marks a [`Diagnostic`] as an invalid rule option
/// rather than a problem in the source.
///
/// Rules report a bad option (a pattern that does not compile, say) through
/// the same `Vec<Diagnostic>` as everything else; the runner moves these into
/// [`LintResult::invalid_option_warnings`], as Stylelint keeps them apart from
/// `warnings`.  Build them with [`Diagnostic::invalid_option`].
pub const INVALID_OPTION: &str = "invalidOption";

/// The `rule_name` of Stylelint's `reportNeedlessDisables` reports, named
/// after its CLI flag as Stylelint names it.
pub const NEEDLESS_DISABLES: &str = "--report-needless-disables";
/// The `rule_name` of Stylelint's `reportInvalidScopeDisables` reports.
pub const INVALID_SCOPE_DISABLES: &str = "--report-invalid-scope-disables";
/// The `rule_name` of Stylelint's `reportDescriptionlessDisables` reports.
pub const DESCRIPTIONLESS_DISABLES: &str = "--report-descriptionless-disables";
/// The `rule_name` of Stylelint's `reportUnscopedDisables` reports.
pub const UNSCOPED_DISABLES: &str = "--report-unscoped-disables";
/// The `rule_name` of the reports a rule's `reportDisables: true` secondary
/// option asks for, named after the option as Stylelint names it.
pub const REPORT_DISABLES: &str = "reportDisables";

/// Every `rule_name` a report about a configuration comment carries (see
/// [`Diagnostic::is_comment_problem`]).
pub const COMMENT_PROBLEMS: [&str; 5] = [
  NEEDLESS_DISABLES,
  INVALID_SCOPE_DISABLES,
  DESCRIPTIONLESS_DISABLES,
  UNSCOPED_DISABLES,
  REPORT_DISABLES,
];

impl Diagnostic {
  /// An invalid-option report carrying Stylelint's wording, e.g.
  /// `Invalid option value "[" for rule "selector-class-pattern"`.
  pub fn invalid_option(message: impl Into<String>) -> Self {
    Self::new(INVALID_OPTION, message).severity(Severity::Error)
  }

  /// Whether this is an invalid-option report (see [`INVALID_OPTION`]).
  pub fn is_invalid_option(&self) -> bool {
    self.rule_name == INVALID_OPTION
  }

  /// Whether this diagnostic is about a `stylelint-disable` comment rather
  /// than a rule violation.
  ///
  /// Stylelint emits these (`--report-needless-disables` and friends, plus
  /// the per-rule `reportDisables`) through a separate path whose warning
  /// text does not carry the ` (rule-name)` suffix ordinary warnings get.
  pub fn is_comment_problem(&self) -> bool {
    COMMENT_PROBLEMS.contains(&self.rule_name.as_str())
  }

  /// Whether this reports a panic gale caught (in a rule, the parser or the
  /// disable scanner) rather than a problem in the CSS.
  pub fn is_internal_error(&self) -> bool {
    self.message.starts_with(INTERNAL_ERROR_PREFIX)
  }

  /// Whether this is Stylelint's `Unknown rule <name>.` report for a
  /// configured name that is no rule.  Stylelint adds those straight to the
  /// result, so their text carries no ` (rule-name)` suffix either.
  pub fn is_unknown_rule(&self) -> bool {
    self
      .message
      .strip_prefix("Unknown rule ")
      .and_then(|rest| rest.strip_prefix(self.rule_name.as_str()))
      .is_some_and(|rest| rest.starts_with('.'))
  }

  /// The warning text Stylelint's formatters print: the message with the
  /// rule name appended, except for comment problems and unknown rules.
  ///
  /// Like Stylelint's `appendRuleName`, a message that already ends with
  /// `(rule-name)` (a custom `message` written that way) is left as is
  /// rather than getting the suffix twice.
  pub fn stylelint_text(&self) -> String {
    if self.bare_message
      || self.is_comment_problem()
      || self.is_unknown_rule()
      || self.ends_with_rule_name()
    {
      self.message.clone()
    } else {
      format!("{} ({})", self.message, self.rule_name)
    }
  }

  /// Whether the message already ends with `(rule-name)`.
  fn ends_with_rule_name(&self) -> bool {
    self
      .message
      .strip_suffix(')')
      .and_then(|rest| rest.strip_suffix(self.rule_name.as_str()))
      .is_some_and(|rest| rest.ends_with('('))
  }

  /// Start building a diagnostic for the given rule.
  pub fn new(rule_name: impl Into<String>, message: impl Into<String>) -> Self {
    Self {
      rule_name: rule_name.into(),
      message: message.into(),
      severity: Severity::Warning,
      span: Span::new(0, 0),
      file_path: String::new(),
      fix: None,
      url: None,
      message_args: Vec::new(),
      message_placeholders: Vec::new(),
      related: Vec::new(),
      bare_message: false,
    }
  }

  /// Sets the values a custom `message` is filled in from (Stylelint's
  /// `messageArgs`). Builder method.
  pub fn message_args<I, S>(mut self, args: I) -> Self
  where
    I: IntoIterator<Item = S>,
    S: Into<String>,
  {
    self.message_args = args.into_iter().map(Into::into).collect();
    self
  }

  /// Set the placeholders the rule fills in a custom `message` itself (see
  /// [`Diagnostic::message_placeholders`]).
  pub fn message_placeholders(mut self, placeholders: &[(&str, &str)]) -> Self {
    self.message_placeholders = placeholders
      .iter()
      .map(|(name, text)| (name.to_string(), text.to_string()))
      .collect();
    self
  }

  /// Adds a supporting source location. Builder method.
  pub fn related(mut self, span: Span, message: impl Into<String>) -> Self {
    self.related.push(RelatedLocation {
      span,
      message: message.into(),
    });
    self
  }

  /// Sets the severity. Builder method.
  pub fn severity(mut self, severity: Severity) -> Self {
    self.severity = severity;
    self
  }

  /// Sets the source span. Builder method.
  pub fn span(mut self, span: Span) -> Self {
    self.span = span;
    self
  }

  /// Sets the owning file path. Builder method.
  pub fn file_path(mut self, path: impl Into<String>) -> Self {
    self.file_path = path.into();
    self
  }

  /// Sets the rule documentation URL. Builder method.
  pub fn url(mut self, url: impl Into<String>) -> Self {
    self.url = Some(url.into());
    self
  }

  /// Attaches an auto-fix. Builder method.
  pub fn fix(mut self, fix: Fix) -> Self {
    self.fix = Some(fix);
    self
  }
}

impl std::fmt::Display for Diagnostic {
  /// Renders the diagnostic as `severity: message (rule-name)`.
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(
      f,
      "{}: {} ({})",
      self.severity, self.message, self.rule_name
    )
  }
}

// ---------------------------------------------------------------------------
// LintResult
// ---------------------------------------------------------------------------

/// The result of linting a single file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LintResult {
  /// Path to the file that was linted.
  pub file_path: String,
  /// All diagnostics found in this file.
  pub diagnostics: Vec<Diagnostic>,
  /// The original source code of the file.
  pub source: String,
  /// Stylelint's `invalidOptionWarnings`: one text per invalid rule option
  /// that applied to this file, such as a pattern that does not compile.
  /// They are not problems in the source, but they fail the run.
  #[serde(default)]
  pub invalid_option_warnings: Vec<String>,
}

impl LintResult {
  /// Bundles a file's path, source and diagnostics into one result.
  pub fn new(
    file_path: impl Into<String>,
    source: impl Into<String>,
    diagnostics: Vec<Diagnostic>,
  ) -> Self {
    Self {
      file_path: file_path.into(),
      source: source.into(),
      diagnostics,
      invalid_option_warnings: Vec::new(),
    }
  }

  /// Returns `true` if there are no diagnostics.
  pub fn is_empty(&self) -> bool {
    self.diagnostics.is_empty()
  }

  /// Stylelint's `errored`: an error-severity problem, or any invalid rule
  /// option.
  pub fn errored(&self) -> bool {
    !self.invalid_option_warnings.is_empty()
      || self
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error)
  }

  /// Number of diagnostics with the given severity.
  pub fn count_by_severity(&self, severity: Severity) -> usize {
    self
      .diagnostics
      .iter()
      .filter(|d| d.severity == severity)
      .count()
  }
}

// ---------------------------------------------------------------------------
// Fix application engine
// ---------------------------------------------------------------------------

/// Apply all fixes from the given diagnostics to the source text.
/// Returns the fixed source and the count of applied fixes.
/// Edits are applied from end to start to preserve earlier offsets.
/// Overlapping edits are skipped.
pub fn apply_fixes(source: &str, diagnostics: &[Diagnostic]) -> (String, usize) {
  // Collect all edits from diagnostics that have fixes.
  let mut edits: Vec<&Edit> = diagnostics
    .iter()
    .filter_map(|d| d.fix.as_ref())
    .flat_map(|f| &f.edits)
    .collect();

  if edits.is_empty() {
    return (source.to_string(), 0);
  }

  // Sort edits by offset descending so we apply from end to start.
  edits.sort_by_key(|e| std::cmp::Reverse(e.span.offset));

  let mut result = source.to_string();
  let mut applied = 0;
  let mut last_offset = usize::MAX;

  for edit in &edits {
    let start = edit.span.offset;
    let end = start + edit.span.length;

    // Skip overlapping edits.
    if end > last_offset {
      continue;
    }

    // Bounds check.
    if end > result.len() {
      continue;
    }

    // UTF-8 boundary check.
    if !result.is_char_boundary(start) || !result.is_char_boundary(end) {
      continue;
    }

    result.replace_range(start..end, &edit.new_text);
    last_offset = start;
    applied += 1;
  }

  (result, applied)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn span_from_range() {
    let span = Span::from_range(10, 20);
    assert_eq!(span.offset, 10);
    assert_eq!(span.length, 10);
    assert_eq!(span.end(), 20);
  }

  #[test]
  fn offsets_resolve_to_lines_and_columns() {
    let src = "abc\ndef\nghi";
    let index = SourceLineIndex::build(src);
    assert_eq!(index.offset_to_location(0), (1, 1));
    assert_eq!(index.offset_to_location(5), (2, 2)); // 'e' in "def"
    assert_eq!(index.line(src.len()), 3);
    assert_eq!(index.line_start(2), Some(4));
    assert_eq!(index.line_start(4), None);
  }

  #[test]
  fn columns_count_utf16_units_like_stylelint() {
    // `é` and `中` take one column, an emoji two, whatever their bytes.
    let src = "a { content: \"é中😀\"; }\nb {}";
    let index = SourceLineIndex::build(src);
    let close = src.find('}').unwrap();
    assert_eq!(index.offset_to_location(close), (1, 22));
    assert_eq!(index.offset_to_location(close + 1), (1, 23));
    // Lines after the text keep counting from their own start.
    assert_eq!(index.offset_to_location(src.rfind('{').unwrap()), (2, 3));
  }

  #[test]
  fn columns_skip_a_byte_order_mark_like_postcss() {
    let src = "\u{FEFF}a {}\nb {}";
    let index = SourceLineIndex::build(src);
    assert_eq!(index.offset_to_location(0), (1, 1));
    assert_eq!(index.offset_to_location(3), (1, 1));
    assert_eq!(index.offset_to_location(src.find('{').unwrap()), (1, 3));
    assert_eq!(index.offset_to_location(src.rfind('{').unwrap()), (2, 3));
    // The LSP position counts it.
    assert_eq!(
      index.offset_to_utf16_position(src.find('{').unwrap()),
      (1, 3)
    );
  }

  #[test]
  fn columns_inside_or_past_a_character_stay_put() {
    let src = "a😀b";
    let index = SourceLineIndex::build(src);
    // Every offset inside the emoji is the emoji's column.
    for offset in 1..5 {
      assert_eq!(index.offset_to_location(offset), (1, 2), "{offset}");
    }
    assert_eq!(index.offset_to_location(5), (1, 4));
    assert_eq!(index.offset_to_location(6), (1, 5));
    assert_eq!(index.offset_to_location(9), (1, 8));
  }

  #[test]
  fn diagnostic_builder() {
    let diag = Diagnostic::new("color-no-invalid-hex", "Invalid hex color")
      .severity(Severity::Error)
      .span(Span::new(12, 4))
      .file_path("test.css");

    assert_eq!(diag.rule_name, "color-no-invalid-hex");
    assert_eq!(diag.severity, Severity::Error);
    assert_eq!(diag.span.offset, 12);
    assert_eq!(diag.file_path, "test.css");
    assert!(diag.fix.is_none());
  }

  #[test]
  fn diagnostic_with_fix() {
    let fix = Fix::new(
      "Replace with valid hex",
      vec![Edit::new(Span::new(12, 4), "#fff")],
    );
    let diag = Diagnostic::new("color-no-invalid-hex", "Invalid hex color").fix(fix);

    assert!(diag.fix.is_some());
    assert_eq!(diag.fix.as_ref().unwrap().edits.len(), 1);
  }

  #[test]
  fn lint_result_helpers() {
    let result = LintResult::new("test.css", "body { color: red; }", vec![]);
    assert!(result.is_empty());
    assert_eq!(result.count_by_severity(Severity::Error), 0);
  }

  #[test]
  fn apply_fixes_single_edit() {
    let source = "a { color: #ffffff; }";
    let diags = vec![
      Diagnostic::new("color-hex-length", "shorten")
        .span(Span::new(11, 7))
        .fix(Fix::new(
          "Shorten hex",
          vec![Edit::new(Span::new(11, 7), "#fff")],
        )),
    ];
    let (fixed, count) = apply_fixes(source, &diags);
    assert_eq!(fixed, "a { color: #fff; }");
    assert_eq!(count, 1);
  }

  #[test]
  fn apply_fixes_multiple_edits() {
    let source = "a { margin: 0px; padding: 0em; }";
    let diags = vec![
      Diagnostic::new("length-zero-no-unit", "remove unit")
        .span(Span::new(12, 3))
        .fix(Fix::new(
          "Remove unit",
          vec![Edit::new(Span::new(12, 3), "0")],
        )),
      Diagnostic::new("length-zero-no-unit", "remove unit")
        .span(Span::new(26, 3))
        .fix(Fix::new(
          "Remove unit",
          vec![Edit::new(Span::new(26, 3), "0")],
        )),
    ];
    let (fixed, count) = apply_fixes(source, &diags);
    assert_eq!(fixed, "a { margin: 0; padding: 0; }");
    assert_eq!(count, 2);
  }

  #[test]
  fn apply_fixes_no_fixes() {
    let source = "a { color: red; }";
    let diags = vec![Diagnostic::new("some-rule", "no fix available").span(Span::new(0, 1))];
    let (fixed, count) = apply_fixes(source, &diags);
    assert_eq!(fixed, source);
    assert_eq!(count, 0);
  }

  #[test]
  fn url_is_absent_from_serialised_output_unless_set() {
    let plain = Diagnostic::new("block-no-empty", "Unexpected empty block");
    let json = serde_json::to_string(&plain).unwrap();
    assert!(!json.contains("\"url\""), "{json}");

    let with_url = plain.url("https://example.com/rule");
    let json = serde_json::to_string(&with_url).unwrap();
    assert!(
      json.contains("\"url\":\"https://example.com/rule\""),
      "{json}"
    );
  }

  #[test]
  fn invalid_options_make_a_result_errored() {
    let mut result = LintResult::new("a.css", "a {}", vec![]);
    assert!(!result.errored());
    result
      .invalid_option_warnings
      .push("Invalid option value \"[\" for rule \"x\"".to_string());
    assert!(result.errored());

    let marker = Diagnostic::invalid_option("Invalid option value");
    assert!(marker.is_invalid_option());
    assert_eq!(marker.severity, Severity::Error);
  }

  #[test]
  fn unknown_rule_reports_carry_no_rule_suffix() {
    let unknown = Diagnostic::new(
      "block-no-emty",
      "Unknown rule block-no-emty. Did you mean block-no-empty?",
    );
    assert!(unknown.is_unknown_rule());
    assert_eq!(
      unknown.stylelint_text(),
      "Unknown rule block-no-emty. Did you mean block-no-empty?"
    );
    // A rule message that merely mentions another name is left alone.
    let other = Diagnostic::new("some-rule", "Unknown rule other-rule.");
    assert!(!other.is_unknown_rule());
    assert_eq!(
      other.stylelint_text(),
      "Unknown rule other-rule. (some-rule)"
    );
  }

  #[test]
  fn stylelint_text_does_not_repeat_a_rule_name_the_message_ends_with() {
    let custom = Diagnostic::new(
      "selector-class-pattern",
      "Selector should be kebab-case (selector-class-pattern)",
    );
    assert_eq!(
      custom.stylelint_text(),
      "Selector should be kebab-case (selector-class-pattern)"
    );
    // Stylelint checks for `(rule-name)` alone, without the space.
    let tight = Diagnostic::new("block-no-empty", "Empty(block-no-empty)");
    assert_eq!(tight.stylelint_text(), "Empty(block-no-empty)");
    // Another rule's name, or the name mid-message, still gets the suffix.
    let other = Diagnostic::new("block-no-empty", "See (color-named)");
    assert_eq!(other.stylelint_text(), "See (color-named) (block-no-empty)");
    let middle = Diagnostic::new("block-no-empty", "(block-no-empty) here");
    assert_eq!(
      middle.stylelint_text(),
      "(block-no-empty) here (block-no-empty)"
    );
  }

  #[test]
  fn bare_messages_get_no_rule_suffix() {
    let mut d = Diagnostic::new("keyframes-name-pattern", "Expected kebab-case")
      .message_args(["slideIn", "^[a-z-]+$"]);
    assert_eq!(d.message_args, vec!["slideIn", "^[a-z-]+$"]);
    assert_eq!(
      d.stylelint_text(),
      "Expected kebab-case (keyframes-name-pattern)"
    );
    d.bare_message = true;
    assert_eq!(d.stylelint_text(), "Expected kebab-case");
  }

  #[test]
  fn stylelint_text_appends_rule_name_except_for_comment_problems() {
    let plain = Diagnostic::new("block-no-empty", "Unexpected empty block");
    assert_eq!(
      plain.stylelint_text(),
      "Unexpected empty block (block-no-empty)"
    );
    assert!(!plain.is_comment_problem());

    for rule in [
      "--report-needless-disables",
      "--report-invalid-scope-disables",
      "--report-descriptionless-disables",
      "--report-unscoped-disables",
      "reportDisables",
    ] {
      let d = Diagnostic::new(rule, "About a comment");
      assert!(d.is_comment_problem(), "{rule}");
      assert_eq!(d.stylelint_text(), "About a comment", "{rule}");
    }
  }
}
