use std::collections::{HashMap, HashSet};

use gale_css_parser::Syntax;
use gale_css_parser::postcss_tree::{DeclRef, PostcssTree};
use gale_css_parser::value_parser;
use gale_diagnostics::{Diagnostic, Edit, Fix, Span};

use crate::lint_env::LintEnv;
use crate::options::{InvalidOption, Setting};
use crate::rule::{Check, RuleContext, declare_rule};

const NAME: &str = "scss/no-global-function-names";

declare_rule! {
  /// Disallow deprecated global SCSS function calls that should use modules.
  ///
  /// e.g. `adjust-color()` should be `color.adjust()`.
  ///
  /// Unlike stylelint-scss's rule, this one is fixable in SCSS: `--fix`
  /// renames the call to its module function and adds the `@use` it needs
  /// (see [`Check::check`] below).
  pub struct ScssNoGlobalFunctionNames => ScssNoGlobalFunctionNamesCheck {
    name: NAME,
    description: "Disallow global function names that should use Sass modules",
    default_severity: Warning,
  }
}

/// `scss/no-global-function-names`, which takes no options.
pub struct ScssNoGlobalFunctionNamesCheck;

impl ScssNoGlobalFunctionNamesCheck {
  /// Stylelint validates `{ actual: primary }` with nothing possible: the
  /// rule takes nothing but `true`.
  fn from_setting(setting: &Setting, _env: &LintEnv) -> Result<Self, Vec<InvalidOption>> {
    let mut options = setting.options();
    options.no_primary();
    options.finish()?;
    Ok(Self)
  }
}

/// A deprecated global function: its name, the module that replaces it, and
/// the replacement in that module.  A replacement that takes different
/// arguments is written with them.
type DeprecatedGlobal = (&'static str, &'static str, &'static str);

/// The functions stylelint-scss's `no-global-function-names` reports.
const DEPRECATED_GLOBALS: &[DeprecatedGlobal] = &[
  ("abs", "math", "abs"),
  ("adjust-color", "color", "adjust"),
  ("adjust-hue", "color", "adjust($color, $hue: $amount)"),
  ("append", "list", "append"),
  ("blue", "color", "blue"),
  ("call", "meta", "call"),
  ("ceil", "math", "ceil"),
  ("change-color", "color", "change"),
  ("comparable", "math", "compatible"),
  ("complement", "color", "complement"),
  ("content-exists", "meta", "content-exists"),
  ("darken", "color", "adjust($color, $lightness: -$amount)"),
  (
    "desaturate",
    "color",
    "adjust($color, $saturation: -$amount)",
  ),
  ("feature-exists", "meta", "feature-exists"),
  ("floor", "math", "floor"),
  ("function-exists", "meta", "function-exists"),
  ("get-function", "meta", "get-function"),
  ("global-variable-exists", "meta", "global-variable-exists"),
  ("green", "color", "green"),
  ("hue", "color", "hue"),
  ("ie-hex-str", "color", "ie-hex-str"),
  ("index", "list", "index"),
  ("inspect", "meta", "inspect"),
  ("is-superselector", "selector", "is-superselector"),
  ("join", "list", "join"),
  ("keywords", "meta", "keywords"),
  ("length", "list", "length"),
  ("lighten", "color", "adjust($color, $lightness: $amount)"),
  ("lightness", "color", "lightness"),
  ("list-separator", "list", "separator"),
  ("map-get", "map", "get"),
  ("map-has-key", "map", "has-key"),
  ("map-keys", "map", "keys"),
  ("map-merge", "map", "merge"),
  ("map-remove", "map", "remove"),
  ("map-values", "map", "values"),
  ("mix", "color", "mix"),
  ("mixin-exists", "meta", "mixin-exists"),
  ("nth", "list", "nth"),
  ("opacify", "color", "adjust($color, $alpha: -$amount)"),
  ("percentage", "math", "percentage"),
  ("quote", "string", "quote"),
  ("random", "math", "random"),
  ("red", "color", "red"),
  ("saturation", "color", "saturation"),
  ("scale-color", "color", "scale"),
  ("selector-append", "selector", "append"),
  ("selector-extend", "selector", "extend"),
  ("selector-nest", "selector", "nest"),
  ("selector-parse", "selector", "parse"),
  ("selector-replace", "selector", "replace"),
  ("selector-unify", "selector", "unify"),
  ("set-nth", "list", "set-nth"),
  ("simple-selectors", "selector", "simple-selectors"),
  ("str-index", "string", "index"),
  ("str-insert", "string", "insert"),
  ("str-length", "string", "length"),
  ("str-slice", "string", "slice"),
  ("to-lower-case", "string", "to-lower-case"),
  ("to-upper-case", "string", "to-upper-case"),
  (
    "transparentize",
    "color",
    "adjust($color, $alpha: -$amount)",
  ),
  ("type-of", "meta", "type-of"),
  ("unique-id", "string", "unique-id"),
  ("unit", "math", "unit"),
  ("unitless", "math", "is-unitless"),
  ("unquote", "string", "unquote"),
  ("variable-exists", "meta", "variable-exists"),
  ("zip", "list", "zip"),
];

/// Returns the Stylelint-compatible message for a deprecated global function.
/// Matches the exact format produced by stylelint-scss no-global-function-names.
fn function_message(&(name, module, member): &DeprecatedGlobal) -> String {
  let arguments = if member.contains('(') {
    "($color, $amount)"
  } else {
    ""
  };
  format!("Expected {module}.{member} instead of {name}{arguments}")
}

/// A call to a deprecated global function.
struct Call {
  function: &'static DeprecatedGlobal,
  /// Where the function's name starts in the source.
  offset: usize,
  /// Whether renaming the function fixes the call.
  fixable: bool,
}

/// Finds the deprecated global function calls in the value of `decl`.
fn find_calls(decl: DeclRef, calls: &mut Vec<Call>) {
  let value = decl.raw_value();
  let value_fixable = decl.value_fixable();
  value_parser::walk(&value_parser::parse(&value), &mut |node| {
    // Upstream's `interpolationPrefix`: the name in `#{map-get($m, k)}`.
    let name = node
      .value
      .strip_prefix("#{")
      .map_or(node.value, str::trim_start);
    if node.is_function()
      && let Some(function) = DEPRECATED_GLOBALS
        .iter()
        .find(|(global, ..)| *global == name)
    {
      calls.push(Call {
        function,
        offset: decl.value_start() + node.source_index + node.value.len() - name.len(),
        // A replacement with other arguments takes more than a rename.
        fixable: value_fixable && !function.2.contains('('),
      });
    }
    true
  });
}

/// How a file loads a built-in module with `@use "sass:<module>"`.
enum Namespace {
  /// `@use "sass:map"` or `@use "sass:map" as m`: members are `m.get`.
  Named(String),
  /// `@use "sass:map" as *`: members are global again, so there is no
  /// namespace to rename to.
  Star,
}

/// What the file's top-level `@use` rules load, and where a new one goes.
struct Loads {
  /// The built-in modules loaded, by module name (`map` for `sass:map`).
  modules: HashMap<String, Namespace>,
  /// Every namespace a `@use` takes, built-in or not.
  namespaces: HashSet<String>,
  /// Where to insert a new `@use`: just past the `;` of the last `@use`
  /// or `@forward`, else past the `@charset`, else the start of the file.
  insert_at: usize,
  /// Whether `insert_at` follows an existing statement.
  after_statement: bool,
}

impl Loads {
  /// Reads the top-level `@use`, `@forward` and `@charset` rules.
  fn read(tree: &PostcssTree) -> Self {
    let source = tree.source();
    let mut loads = Loads {
      modules: HashMap::new(),
      namespaces: HashSet::new(),
      insert_at: 0,
      after_statement: false,
    };
    let mut after_load = false;
    for at in tree.root_nodes().filter_map(|node| node.as_at_rule()) {
      let name = at.name().to_ascii_lowercase();
      if !matches!(name.as_str(), "use" | "forward" | "charset") {
        continue;
      }
      let statement_end = source
        .get(at.start..)
        .and_then(|rest| rest.find(';'))
        .map(|semi| at.start + semi + 1);
      if let Some(end) = statement_end
        && (name != "charset" || !after_load)
      {
        loads.insert_at = end;
        loads.after_statement = true;
      }
      if name == "charset" {
        continue;
      }
      after_load = true;
      if name != "use" {
        continue;
      }

      let params = at.params().trim();
      let Some(quote @ ('"' | '\'')) = params.chars().next() else {
        continue;
      };
      let Some(url_end) = params[1..].find(quote) else {
        continue;
      };
      let url = &params[1..1 + url_end];
      let rest = &params[2 + url_end..];
      let mut words = rest.split_whitespace();
      let alias = loop {
        match words.next() {
          Some("as") => break words.next(),
          Some(_) => continue,
          None => break None,
        }
      };
      let namespace = match alias {
        Some("*") => Namespace::Star,
        Some(alias) => Namespace::Named(alias.trim_end_matches(';').to_string()),
        None => {
          // The default namespace is the URL's last component, without a
          // partial's leading underscore or a file extension.
          let last = url.rsplit(['/', ':']).next().unwrap_or(url);
          let last = last.trim_start_matches('_');
          let last = last.split('.').next().unwrap_or(last);
          Namespace::Named(last.to_string())
        }
      };
      if let Namespace::Named(namespace) = &namespace {
        loads.namespaces.insert(namespace.clone());
      }
      if let Some(module) = url.strip_prefix("sass:") {
        loads.modules.insert(module.to_string(), namespace);
      }
    }
    loads
  }

  /// The text that loads `modules` at [`Self::insert_at`].
  fn insertion(&self, modules: &[&str]) -> String {
    let lines: String = modules
      .iter()
      .map(|module| format!("@use \"sass:{module}\";"))
      .collect::<Vec<_>>()
      .join("\n");
    if self.after_statement {
      format!("\n{lines}")
    } else {
      format!("{lines}\n\n")
    }
  }
}

impl Check for ScssNoGlobalFunctionNamesCheck {
  /// Reports deprecated global function calls in declaration values.
  ///
  /// In SCSS each report carries a fix, which Stylelint does not have: the
  /// call is renamed to its module function, under the namespace the file
  /// already loads the module with, and the first call of the file whose
  /// module is not loaded yet also adds one `@use` for every such module, in
  /// the order they first appear.  The fix is planned for the whole file, so
  /// no two reports add the same `@use`.  Calls whose arguments change, such
  /// as `darken()`, a module loaded `as *`, and a module whose namespace
  /// another `@use` already takes are reported without a fix, and so are the
  /// calls in a value with a `//` comment, which shifts their offsets.
  fn check(&self, tree: &PostcssTree, ctx: &RuleContext) -> Vec<Diagnostic> {
    if !matches!(ctx.syntax, Syntax::Scss | Syntax::Sass) {
      return vec![];
    }

    let mut calls = Vec::new();
    for decl in tree.walk_decls() {
      find_calls(decl, &mut calls);
    }
    calls.sort_by_key(|call| call.offset);
    // Fixes are computed against SCSS; `--fix` leaves `.sass` files alone.
    if !matches!(ctx.syntax, Syntax::Scss) {
      for call in &mut calls {
        call.fixable = false;
      }
    }

    let loads = Loads::read(tree);
    let needs_load =
      |module: &str| !loads.modules.contains_key(module) && !loads.namespaces.contains(module);
    let mut missing: Vec<&'static str> = Vec::new();
    for call in calls.iter().filter(|call| call.fixable) {
      let (_, module, _) = *call.function;
      if needs_load(module) && !missing.contains(&module) {
        missing.push(module);
      }
    }
    let mut insertion_pending = !missing.is_empty();

    calls
      .iter()
      .map(|call| {
        let (name, module, member) = *call.function;
        let span = Span::new(call.offset, name.len());
        let diag = Diagnostic::new(NAME, function_message(call.function)).span(span);
        if !call.fixable {
          return diag;
        }
        let namespace = match loads.modules.get(module) {
          Some(Namespace::Named(namespace)) => namespace.as_str(),
          Some(Namespace::Star) => return diag,
          None if loads.namespaces.contains(module) => return diag,
          None => module,
        };
        let mut edits = vec![Edit::new(span, format!("{namespace}.{member}"))];
        if insertion_pending && missing.contains(&module) {
          insertion_pending = false;
          edits.push(Edit::new(
            Span::new(loads.insert_at, 0),
            loads.insertion(&missing),
          ));
        }
        diag.fix(Fix::new(format!("Use {namespace}.{member}"), edits))
      })
      .collect()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  use crate::testing::{
    CheckSource, configured, ctx_with_source, invalid_options, scss_ctx_with_source,
  };

  /// A top-level `$color` variable set to `value`.
  fn decl(value: &str) -> String {
    format!("$color: {value};")
  }

  #[test]
  fn skips_non_scss() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    assert!(
      rule
        .check_source(&ctx_with_source(&decl("adjust-color(red, $red: 10)")))
        .is_empty()
    );
  }

  #[test]
  fn reports_deprecated_global() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    let d = rule.check_source(&scss_ctx_with_source(&decl("adjust-color(red, $red: 10)")));
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("adjust-color"));
  }

  #[test]
  fn reports_map_get() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    let d = rule.check_source(&scss_ctx_with_source(&decl("map-get($map, key)")));
    assert_eq!(d.len(), 1);
    assert!(d[0].message.contains("map-get"));
  }

  #[test]
  fn allows_module_function() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    // `color.adjust()` is not a deprecated global.
    let d = rule.check_source(&scss_ctx_with_source(&decl("color.adjust(red, $red: 10)")));
    assert!(d.is_empty());
  }

  #[test]
  fn allows_namespaced_map_get() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    // `map.get()` should not be flagged — it uses a namespace
    let d = rule.check_source(&scss_ctx_with_source(&decl("map.get($map, key)")));
    assert!(d.is_empty());
  }

  #[test]
  fn allows_css_native_min_max() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    // min() and max() are NOT in stylelint-scss deprecated list, not flagged
    let d = rule.check_source(&scss_ctx_with_source(&decl("min(100px, 50vw)")));
    assert!(d.is_empty());
    let d = rule.check_source(&scss_ctx_with_source(&decl("max(100px, 50vw)")));
    assert!(d.is_empty());
  }

  #[test]
  fn allows_css_native_round() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    // round() is NOT in stylelint-scss deprecated list, not flagged
    let d = rule.check_source(&scss_ctx_with_source(&decl("round(1.5)")));
    assert!(d.is_empty());
  }

  #[test]
  fn allows_function_in_string() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    let d = rule.check_source(&scss_ctx_with_source(&decl("\"use map-get() instead\"")));
    assert!(d.is_empty());
  }

  #[test]
  fn allows_non_deprecated() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    let d = rule.check_source(&scss_ctx_with_source(&decl("rgba(0, 0, 0, 0.5)")));
    assert!(d.is_empty());
  }

  /// `source` after `gale --fix` with only this rule on.
  fn fixed(source: &str) -> String {
    crate::testing::fix(
      "scss/no-global-function-names",
      serde_json::json!(true),
      source,
      Syntax::Scss,
    )
  }

  #[test]
  fn fix_renames_the_call_and_loads_the_module() {
    assert_eq!(
      fixed("a {\n  b: map-get($m, a);\n}\n"),
      "@use \"sass:map\";\n\na {\n  b: map.get($m, a);\n}\n"
    );
  }

  #[test]
  fn fix_loads_each_module_once_in_the_order_they_appear() {
    assert_eq!(
      fixed("a {\n  b: str-length(\"x\");\n  c: map-get($m, a);\n  d: map-keys($m);\n}\n"),
      "@use \"sass:string\";\n@use \"sass:map\";\n\n\
       a {\n  b: string.length(\"x\");\n  c: map.get($m, a);\n  d: map.keys($m);\n}\n"
    );
  }

  #[test]
  fn fix_adds_the_use_after_the_last_load_rule() {
    assert_eq!(
      fixed("@use \"config\";\n@forward \"tokens\";\n\na {\n  b: nth($l, 1);\n}\n"),
      "@use \"config\";\n@forward \"tokens\";\n@use \"sass:list\";\n\na {\n  b: list.nth($l, 1);\n}\n"
    );
  }

  #[test]
  fn fix_adds_the_use_after_the_charset() {
    assert_eq!(
      fixed("@charset \"UTF-8\";\n\na {\n  b: unquote(\"x\");\n}\n"),
      "@charset \"UTF-8\";\n@use \"sass:string\";\n\na {\n  b: string.unquote(\"x\");\n}\n"
    );
  }

  #[test]
  fn fix_uses_the_namespace_the_file_gave_the_module() {
    assert_eq!(
      fixed("@use \"sass:map\" as m;\n\na {\n  b: map-get($m, a);\n}\n"),
      "@use \"sass:map\" as m;\n\na {\n  b: m.get($m, a);\n}\n"
    );
    assert_eq!(
      fixed("@use \"sass:math\";\n\na {\n  b: percentage(0.5);\n}\n"),
      "@use \"sass:math\";\n\na {\n  b: math.percentage(0.5);\n}\n"
    );
  }

  #[test]
  fn fix_leaves_what_a_rename_cannot_fix() {
    for source in [
      // The replacement takes different arguments.
      "a {\n  color: darken($c, 10%);\n}\n",
      // The module's members are global again.
      "@use \"sass:map\" as *;\n\na {\n  b: map-get($m, a);\n}\n",
      // Another module already takes the `map` namespace.
      "@use \"src/map\";\n\na {\n  b: map-get($m, a);\n}\n",
    ] {
      assert_eq!(fixed(source), source);
    }
  }

  #[test]
  fn fix_reaches_declarations_in_nested_rules_and_at_rules() {
    assert_eq!(
      fixed(
        "a {\n  b {\n    c: map-get($m, a);\n  }\n  @media print {\n    d: map-keys($m);\n  }\n}\n"
      ),
      "@use \"sass:map\";\n\na {\n  b {\n    c: map.get($m, a);\n  }\n  @media print {\n    d: map.keys($m);\n  }\n}\n"
    );
  }

  #[test]
  fn reports_without_a_fix_in_the_indented_syntax() {
    let diags = crate::testing::lint(
      "scss/no-global-function-names",
      serde_json::json!(true),
      "a\n  b: map-get($m, a)\n",
      Syntax::Sass,
    );
    assert_eq!(diags.len(), 1);
    assert!(diags[0].fix.is_none());
  }

  #[test]
  fn reports_the_call_where_written() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    // The value text also appears in the property.
    let source = "a {\n  $red: red;\n  b: /* c */ red(red);\n}\n";
    let d = rule.check_source(&scss_ctx_with_source(source));
    assert_eq!(d.len(), 1);
    assert_eq!(&source[d[0].span.offset..][..4], "red(");
    assert_eq!(d[0].span.offset, 30);
  }

  #[test]
  fn does_not_report_saturate() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    // Not in stylelint-scss's reported table; also a CSS filter function.
    for value in ["saturate(150%)", "saturate(red, 10%)"] {
      let source = format!("a {{ filter: {value}; }}");
      assert!(
        rule.check_source(&scss_ctx_with_source(&source)).is_empty(),
        "{value}"
      );
    }
    let d = rule.check_source(&scss_ctx_with_source("a { c: darken(red, 5%); }"));
    assert_eq!(d.len(), 1);
  }

  #[test]
  fn does_not_report_calls_in_block_comments() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    let source = "a { c: 1px /* map-get($m, k) */; }";
    assert!(rule.check_source(&scss_ctx_with_source(source)).is_empty());
    // Only the call outside the comment is reported.
    let source = "a { c: /* map-get($m, k) */ darken(red, 5%) /* x */ red(red); }";
    let d = rule.check_source(&scss_ctx_with_source(source));
    assert_eq!(d.len(), 2);
    assert_eq!(&source[d[0].span.offset..][..7], "darken(");
    assert_eq!(&source[d[1].span.offset..][..4], "red(");
    // An unclosed comment hides the rest of the value.
    let source = "a { c: 1px /* map-get($m, k); }";
    assert!(rule.check_source(&scss_ctx_with_source(source)).is_empty());
    // A `/*` inside a string is not a comment.
    let source = "a { c: \"/*\" map-get($m, k); }";
    assert_eq!(rule.check_source(&scss_ctx_with_source(source)).len(), 1);
  }

  #[test]
  fn reads_values_like_postcss_value_parser() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    for value in [
      r#""a\" map-get($m, k)""#,
      "$map-get($m, k)",
      "1+map-get($m, k)",
      "url(map-get($m, k))",
      "1px // map-get($m, k)\n",
    ] {
      let source = format!("a {{ c: {value}; }}");
      assert!(
        rule.check_source(&scss_ctx_with_source(&source)).is_empty(),
        "{value}"
      );
      assert_eq!(fixed(&source), source);
    }
  }

  #[test]
  fn reports_and_fixes_interpolated_calls() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    for (value, renamed) in [
      ("#{map-get($m, k)}", "#{map.get($m, k)}"),
      ("#{ map-get($m, k) }", "#{ map.get($m, k) }"),
    ] {
      let source = format!("a {{ c: {value}; }}");
      let d = rule.check_source(&scss_ctx_with_source(&source));
      assert_eq!(d.len(), 1, "{value}");
      assert_eq!(&source[d[0].span.offset..][..8], "map-get(");
      assert_eq!(
        fixed(&source),
        format!("@use \"sass:map\";\n\na {{ c: {renamed}; }}")
      );
    }
  }

  #[test]
  fn reports_without_a_fix_after_an_inline_comment() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    let source = "a {\n  b: 1px // c\n    map-get($m, k);\n}\n";
    assert_eq!(rule.check_source(&scss_ctx_with_source(source)).len(), 1);
    assert_eq!(fixed(source), source);
    // The call left alone adds no `@use` next to one that is fixed.
    assert_eq!(
      fixed(&format!("{source}d {{\n  e: nth($l, 1);\n}}\n")),
      format!("@use \"sass:list\";\n\n{source}d {{\n  e: list.nth($l, 1);\n}}\n")
    );
  }

  #[test]
  fn darken_message_matches_stylelint() {
    let rule = configured(&ScssNoGlobalFunctionNames, None);
    let d = rule.check_source(&scss_ctx_with_source(&decl("darken($color, 10%)")));
    assert_eq!(d.len(), 1);
    assert_eq!(
      d[0].message,
      "Expected color.adjust($color, $lightness: -$amount) instead of darken($color, $amount)"
    );
  }

  #[test]
  fn options_are_validated_like_stylelint() {
    assert!(invalid_options(NAME, serde_json::json!(true)).is_empty());
    // Upstream validates no secondary options, so it ignores them all.
    assert!(invalid_options(NAME, serde_json::json!([true, { "anything": 1 }])).is_empty());
    assert_eq!(
      invalid_options(NAME, serde_json::json!("always")),
      ["Unexpected option value \"always\" for rule \"scss/no-global-function-names\""]
    );
  }
}
