//! Non-fatal static lints over a checked program.
//!
//! These lints never change program behavior; they are reported only by
//! `vantyx lint`. The interpreter remains the semantic oracle, so the linter
//! deliberately stays conservative: when a construct is ambiguous, it does not
//! report a finding.
//!
//! Codes:
//! - `L0001`: a local or global binding is never read.
//! - `L0002`: a `var` binding is read but never reassigned; `let` would do.
//! - `L0003`: a statement follows `return`, `break`, or `continue` in the same
//!   block.
//! - `L0004`: a function parameter is never read.
//! - `L0005`: an entry-file function is never called.
//! - `L0006`: an `if`/`elif` condition is a boolean literal, or a `while`
//!   condition is the literal `false`.
//! - `L0007`: a `for` loop variable is never read.
//! - `L0008`: a `match` payload binding is never read.

use crate::ast::{
    Block, Expr, ExprKind, FnDecl, Item, LetPattern, MatchArm, MatchArmBody, Pattern, PatternArg,
    Program, Stmt, StmtKind, StrPart,
};
use crate::diagnostic::{Diagnostic, Diagnostics};
use crate::span::Span;
use std::collections::{HashMap, HashSet};

/// Runs every lint pass over a checked program.
pub fn lint(program: &Program) -> Diagnostics {
    let mut linter = Linter::new();
    linter.run(program);
    linter.diagnostics.items.sort_by_key(|diagnostic| {
        (
            diagnostic.span.file,
            diagnostic.span.start,
            diagnostic.span.end,
        )
    });
    linter.diagnostics
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BindingKind {
    Local,
    Parameter,
    Loop,
    Match,
}

struct Binding {
    name: String,
    span: Span,
    mutable: bool,
    read: bool,
    written: bool,
    tracked: bool,
    kind: BindingKind,
}

#[derive(Default)]
struct Scope {
    names: HashMap<String, usize>,
    declared: Vec<usize>,
}

struct Linter {
    bindings: Vec<Binding>,
    scopes: Vec<Scope>,
    diagnostics: Diagnostics,
    called_functions: HashSet<String>,
}

impl Linter {
    fn new() -> Self {
        Self {
            bindings: Vec::new(),
            scopes: Vec::new(),
            diagnostics: Diagnostics::new(),
            called_functions: HashSet::new(),
        }
    }

    fn run(&mut self, program: &Program) {
        self.push_scope();
        // Top-level `let`/`var` declarations are globals and may be read from
        // any function, including functions declared before them.
        for item in &program.items {
            if let Item::Stmt(stmt) = item {
                match &stmt.kind {
                    StmtKind::Let {
                        mutable,
                        name,
                        name_span,
                        ..
                    } => self.declare(name, *name_span, *mutable, true, BindingKind::Local),
                    StmtKind::LetPattern {
                        mutable, pattern, ..
                    } => self.declare_let_pattern(pattern, *mutable, BindingKind::Local),
                    _ => {}
                }
            }
        }
        let mut entry_functions: Vec<(String, Span)> = Vec::new();
        for item in &program.items {
            match item {
                Item::Fn(function) => {
                    // Only entry-file functions are reported. A function in an
                    // imported module may be called by its own module even when
                    // the flattened program has no visible call.
                    if function.span.file == 0 && function.name != "main" {
                        entry_functions.push((function.name.clone(), function.name_span));
                    }
                    self.function(function);
                }
                Item::Stmt(stmt) => {
                    if let StmtKind::Let { init, .. } | StmtKind::LetPattern { init, .. } =
                        &stmt.kind
                    {
                        // The binding was declared above; walk only the
                        // initializer so it is not declared twice.
                        self.expr(init);
                    } else {
                        self.stmt(stmt);
                    }
                }
                Item::Struct(_) | Item::Enum(_) | Item::Import(_) => {}
            }
        }
        for (name, span) in entry_functions {
            if !self.called_functions.contains(&name) {
                self.diagnostics.push(
                    Diagnostic::warning(
                        "L0005",
                        format!("function `{name}` is never called"),
                        span,
                    )
                    .with_help("remove it or call it"),
                );
            }
        }
        self.pop_scope();
    }

    fn push_scope(&mut self) {
        self.scopes.push(Scope::default());
    }

    fn declare(&mut self, name: &str, span: Span, mutable: bool, tracked: bool, kind: BindingKind) {
        if name == "_" {
            return;
        }
        let Some(scope) = self.scopes.last_mut() else {
            return;
        };
        // Or-pattern alternatives bind the same names in one arm scope. The
        // checker rejects genuine duplicates, so keep the first declaration.
        if scope.names.contains_key(name) {
            return;
        }
        // A leading underscore marks an intentionally unused binding.
        let tracked = tracked && !name.starts_with('_');
        let index = self.bindings.len();
        self.bindings.push(Binding {
            name: name.to_string(),
            span,
            mutable,
            read: false,
            written: false,
            tracked,
            kind,
        });
        scope.names.insert(name.to_string(), index);
        scope.declared.push(index);
    }

    fn lookup(&self, name: &str) -> Option<usize> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.names.get(name).copied())
    }

    fn read(&mut self, name: &str) {
        if let Some(index) = self.lookup(name) {
            self.bindings[index].read = true;
        }
    }

    fn write(&mut self, name: &str) {
        if let Some(index) = self.lookup(name) {
            self.bindings[index].written = true;
        }
    }

    fn pop_scope(&mut self) {
        let Some(scope) = self.scopes.pop() else {
            return;
        };
        for index in scope.declared {
            let binding = &self.bindings[index];
            if !binding.tracked {
                continue;
            }
            let (name, span, mutable, read, written, kind) = (
                binding.name.clone(),
                binding.span,
                binding.mutable,
                binding.read,
                binding.written,
                binding.kind,
            );
            if !read {
                match kind {
                    BindingKind::Parameter => self.diagnostics.push(
                        Diagnostic::warning("L0004", format!("unused parameter `{name}`"), span)
                            .with_help("remove it or prefix the name with `_`"),
                    ),
                    BindingKind::Loop => self.diagnostics.push(
                        Diagnostic::warning(
                            "L0007",
                            format!("unused loop variable `{name}`"),
                            span,
                        )
                        .with_help("replace it with `_` or use it in the loop body"),
                    ),
                    BindingKind::Match => self.diagnostics.push(
                        Diagnostic::warning(
                            "L0008",
                            format!("unused match binding `{name}`"),
                            span,
                        )
                        .with_help("replace it with `_` or use it in the arm"),
                    ),
                    BindingKind::Local => self.diagnostics.push(
                        Diagnostic::warning("L0001", format!("unused binding `{name}`"), span)
                            .with_help("remove it or prefix the name with `_`"),
                    ),
                }
            } else if mutable && !written {
                self.diagnostics.push(
                    Diagnostic::warning(
                        "L0002",
                        format!("`var` binding `{name}` is never reassigned"),
                        span,
                    )
                    .with_help("use `let` instead"),
                );
            }
        }
    }

    fn function(&mut self, function: &FnDecl) {
        self.push_scope();
        for parameter in &function.params {
            // Parameters are reported as `L0004` when unused, distinct from
            // unused locals so callers can tell an interface gap from a dead
            // binding. A leading underscore still marks intent. Destructured
            // parameter names are reported individually so an unused tuple
            // element can be replaced by `_`.
            for (name, span) in parameter.pattern.names() {
                self.declare(name, span, false, true, BindingKind::Parameter);
            }
        }
        self.block(&function.body);
        self.pop_scope();
    }

    fn block(&mut self, block: &Block) {
        self.push_scope();
        let mut terminated: Option<Termination> = None;
        for statement in &block.stmts {
            if let Some(kind) = terminated {
                self.diagnostics.push(
                    Diagnostic::warning("L0003", "unreachable statement", statement.span)
                        .with_note(format!("this statement follows {}", kind.description())),
                );
                // Report only the first unreachable statement in the block and
                // do not lint dead code, which would produce cascading noise.
                break;
            }
            self.stmt(statement);
            terminated = statement_terminates(statement);
        }
        self.pop_scope();
    }

    fn stmt(&mut self, statement: &Stmt) {
        match &statement.kind {
            StmtKind::Let {
                mutable,
                name,
                name_span,
                init,
                ..
            } => {
                // The initializer is evaluated before the binding enters scope.
                self.expr(init);
                self.declare(name, *name_span, *mutable, true, BindingKind::Local);
            }
            StmtKind::LetPattern {
                mutable,
                pattern,
                init,
                ..
            } => {
                self.expr(init);
                self.declare_let_pattern(pattern, *mutable, BindingKind::Local);
            }
            StmtKind::Assign { target, op, value } => {
                self.assign_target(target, op.is_some());
                self.expr(value);
            }
            StmtKind::Expr(expr) => self.expr(expr),
            StmtKind::If {
                cond,
                then_block,
                elifs,
                else_block,
            } => {
                self.expr(cond);
                self.check_if_condition(cond);
                self.block(then_block);
                for (condition, block) in elifs {
                    self.expr(condition);
                    self.check_if_condition(condition);
                    self.block(block);
                }
                if let Some(block) = else_block {
                    self.block(block);
                }
            }
            StmtKind::While { cond, body } => {
                self.expr(cond);
                if matches!(cond.kind, ExprKind::Bool(false)) {
                    self.diagnostics.push(
                        Diagnostic::warning(
                            "L0006",
                            "`while` condition is always false; the body never runs",
                            cond.span,
                        )
                        .with_help("remove the loop or fix the condition"),
                    );
                }
                self.block(body);
            }
            StmtKind::For {
                pattern,
                iter,
                body,
            } => {
                self.expr(iter);
                self.push_scope();
                self.declare_let_pattern(pattern, false, BindingKind::Loop);
                self.block(body);
                self.pop_scope();
            }
            StmtKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.arm(arm);
                }
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.expr(value);
                }
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }

    fn check_if_condition(&mut self, cond: &Expr) {
        let value = match cond.kind {
            ExprKind::Bool(value) => value,
            _ => return,
        };
        let label = if value { "true" } else { "false" };
        self.diagnostics.push(
            Diagnostic::warning(
                "L0006",
                format!("`if` condition is always {label}"),
                cond.span,
            )
            .with_help("remove the branch or use a real condition"),
        );
    }

    fn assign_target(&mut self, target: &Expr, compound: bool) {
        match &target.kind {
            ExprKind::Var(name) => {
                if compound {
                    self.read(name);
                }
                self.write(name);
            }
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            ExprKind::Field { base, .. } => self.expr(base),
            // The checker rejects other assignment targets, but walk them
            // defensively so a future target form cannot hide a read.
            _ => self.expr(target),
        }
    }

    fn expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => {}
            ExprKind::Str(parts) => {
                for part in parts {
                    if let StrPart::Expr(expr) = part {
                        self.expr(expr);
                    }
                }
            }
            ExprKind::Var(name) => self.read(name),
            ExprKind::List(items) | ExprKind::Tuple(items) => {
                for item in items {
                    self.expr(item);
                }
            }
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    self.expr(key);
                    self.expr(value);
                }
            }
            ExprKind::Unary { expr, .. } => self.expr(expr),
            ExprKind::Try { expr } => self.expr(expr),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Var(name) = &callee.kind {
                    self.called_functions.insert(name.clone());
                }
                self.expr(callee);
                for argument in args {
                    self.expr(&argument.value);
                }
            }
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
            }
            ExprKind::Field { base, .. } => self.expr(base),
            ExprKind::Match { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.arm(arm);
                }
            }
        }
    }

    fn arm(&mut self, arm: &MatchArm) {
        self.push_scope();
        self.pattern(&arm.pattern);
        if let Some(guard) = &arm.guard {
            self.expr(guard);
        }
        match &arm.body {
            MatchArmBody::Expr(expr) => self.expr(expr),
            MatchArmBody::Block(block) => self.block(block),
        }
        self.pop_scope();
    }

    fn pattern(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Wildcard { .. } | Pattern::Literal { .. } | Pattern::Range { .. } => {}
            Pattern::Variant { fields, .. }
            | Pattern::Tuple {
                elements: fields, ..
            } => {
                for field in fields {
                    self.pattern_arg(field);
                }
            }
            Pattern::Or { alternatives, .. } => {
                for alternative in alternatives {
                    self.pattern(alternative);
                }
            }
        }
    }

    /// Declares every name bound by an irrefutable binding pattern. Wildcards
    /// are skipped, tuple elements share the binding's mutability, and `kind`
    /// determines the unused-binding diagnostic (`L0001`, `L0004`, `L0007`, or
    /// `L0008`).
    fn declare_let_pattern(&mut self, pattern: &LetPattern, mutable: bool, kind: BindingKind) {
        match pattern {
            LetPattern::Name { name, name_span } => {
                self.declare(name, *name_span, mutable, true, kind);
            }
            LetPattern::Wildcard { .. } => {}
            LetPattern::Tuple { elements, .. } => {
                for element in elements {
                    self.declare_let_pattern(element, mutable, kind);
                }
            }
        }
    }

    fn pattern_arg(&mut self, argument: &PatternArg) {
        match argument {
            PatternArg::Bind { name, name_span } => {
                self.declare(name, *name_span, false, true, BindingKind::Match);
            }
            PatternArg::Wildcard { .. } => {}
            PatternArg::Nested { pattern, .. } => self.pattern(pattern),
        }
    }
}

/// How a statement or block prevents the next statement in the same block from
/// running. Branch terminators are conservative: they are recognized only when
/// every path through the construct terminates.
#[derive(Clone, Copy)]
enum Termination {
    Return,
    Break,
    Continue,
    If,
    Match,
}

impl Termination {
    fn description(self) -> &'static str {
        match self {
            Termination::Return => "a `return`",
            Termination::Break => "a `break`",
            Termination::Continue => "a `continue`",
            Termination::If => "an `if` whose branches all terminate",
            Termination::Match => "a `match` whose arms all terminate",
        }
    }
}

fn direct_terminator(statement: &Stmt) -> Option<Termination> {
    match &statement.kind {
        StmtKind::Return(_) => Some(Termination::Return),
        StmtKind::Break => Some(Termination::Break),
        StmtKind::Continue => Some(Termination::Continue),
        _ => None,
    }
}

/// Returns the first statement that terminates the block, if any. A statement
/// after a terminator is already unreachable, so scanning stops there.
fn block_terminates(block: &Block) -> Option<Termination> {
    block.stmts.iter().find_map(statement_terminates)
}

fn statement_terminates(statement: &Stmt) -> Option<Termination> {
    if let Some(termination) = direct_terminator(statement) {
        return Some(termination);
    }
    match &statement.kind {
        StmtKind::If {
            then_block,
            elifs,
            else_block,
            ..
        } => {
            // Without an `else`, the false path falls through.
            let else_block = else_block.as_ref()?;
            block_terminates(then_block)?;
            for (_, block) in elifs {
                block_terminates(block)?;
            }
            block_terminates(else_block)?;
            Some(Termination::If)
        }
        StmtKind::Match { arms, .. } => {
            // A match with no arms cannot be proven to terminate. With arms,
            // every body must terminate; a failed guard either reaches a later
            // terminating arm or raises the runtime no-match error, so the
            // statement still cannot fall through.
            if arms.is_empty() || !arms.iter().all(match_arm_terminates) {
                return None;
            }
            Some(Termination::Match)
        }
        _ => None,
    }
}

fn match_arm_terminates(arm: &MatchArm) -> bool {
    match &arm.body {
        MatchArmBody::Block(block) => block_terminates(block).is_some(),
        // Match-expression arms are single expressions and cannot contain a
        // `return`, `break`, or `continue` statement.
        MatchArmBody::Expr(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lint_codes(source: &str) -> Vec<String> {
        let result = crate::compile_with_options(source, false);
        assert!(
            !result.has_errors(),
            "unexpected compile errors:\n{}",
            result.diagnostics.render("<test>", source)
        );
        let program = result.program.expect("program");
        lint(&program)
            .items
            .into_iter()
            .map(|diagnostic| diagnostic.code)
            .collect()
    }

    #[test]
    fn unused_local_is_reported() {
        assert_eq!(
            lint_codes("fn main():\n    let unused = 1\n    print(\"ok\")\n"),
            vec!["L0001"]
        );
    }

    #[test]
    fn used_local_is_clean() {
        assert!(lint_codes("fn main():\n    let used = 1\n    print(used)\n").is_empty());
    }

    #[test]
    fn plain_assignment_is_a_write_not_a_read() {
        assert_eq!(
            lint_codes("fn main():\n    var value = 0\n    value = 1\n    print(\"done\")\n"),
            vec!["L0001"]
        );
    }

    #[test]
    fn compound_assignment_reads_and_writes() {
        assert!(
            lint_codes("fn main():\n    var count = 0\n    count += 1\n    print(count)\n")
                .is_empty()
        );
    }

    #[test]
    fn var_never_reassigned_is_reported() {
        assert_eq!(
            lint_codes("fn main():\n    var label = \"x\"\n    print(label)\n"),
            vec!["L0002"]
        );
    }

    #[test]
    fn shadowed_inner_binding_is_reported_but_outer_is_used() {
        assert_eq!(
            lint_codes(
                "fn main():\n    let value = 1\n    print(value)\n    if value > 0:\n        let value = 2\n"
            ),
            vec!["L0001"]
        );
    }

    #[test]
    fn initializer_reads_the_outer_binding() {
        assert!(lint_codes(
            "fn main():\n    let value = 1\n    if value > 0:\n        let value = value + 1\n        print(value)\n"
        )
        .is_empty());
    }

    #[test]
    fn unreachable_after_return_is_reported_once() {
        assert_eq!(
            lint_codes(
                "fn f() -> Int:\n    return 1\n    print(\"dead\")\n    print(\"dead too\")\n\nfn main():\n    print(f())\n"
            ),
            vec!["L0003"]
        );
    }

    #[test]
    fn unreachable_after_break_is_reported() {
        assert_eq!(
            lint_codes(
                "fn main():\n    var i = 0\n    while i < 3:\n        i += 1\n        break\n        print(\"dead\")\n"
            ),
            vec!["L0003"]
        );
    }

    #[test]
    fn if_with_a_return_in_one_branch_is_not_unreachable() {
        assert!(lint_codes(
            "fn f(n: Int) -> Int:\n    if n > 0:\n        return 1\n    return 2\n\nfn main():\n    print(f(1))\n"
        )
        .is_empty());
    }

    #[test]
    fn unreachable_after_all_terminating_if_else_is_reported() {
        assert_eq!(
            lint_codes(
                "fn f(n: Int) -> Int:\n    if n > 0:\n        return 1\n    else:\n        return 2\n    print(\"dead\")\n\nfn main():\n    print(f(1))\n"
            ),
            vec!["L0003"]
        );
    }

    #[test]
    fn unreachable_after_all_terminating_elif_chain_is_reported() {
        assert_eq!(
            lint_codes(
                "fn f(n: Int) -> Int:\n    if n > 0:\n        return 1\n    elif n == 0:\n        return 2\n    else:\n        return 3\n    print(\"dead\")\n\nfn main():\n    print(f(1))\n"
            ),
            vec!["L0003"]
        );
    }

    #[test]
    fn if_without_else_is_not_proven_to_terminate() {
        assert!(lint_codes(
            "fn f(n: Int) -> Int:\n    if n > 0:\n        return 1\n    print(\"reachable\")\n    return 0\n\nfn main():\n    print(f(1))\n"
        )
        .is_empty());
    }

    #[test]
    fn if_with_one_falling_branch_is_not_proven_to_terminate() {
        assert!(lint_codes(
            "fn f(n: Int) -> Int:\n    if n > 0:\n        return 1\n    else:\n        print(\"falls through\")\n    return 2\n\nfn main():\n    print(f(1))\n"
        )
        .is_empty());
    }

    #[test]
    fn unreachable_after_all_terminating_match_is_reported() {
        assert_eq!(
            lint_codes(
                "enum Item:\n    Value(n: Int)\n    Empty\n\nfn f(item: Item) -> Int:\n    match item:\n        Value(n):\n            return n\n        Empty():\n            return 0\n    print(\"dead\")\n\nfn main():\n    print(f(Value(1)))\n"
            ),
            vec!["L0003"]
        );
    }

    #[test]
    fn match_with_one_falling_arm_is_not_proven_to_terminate() {
        assert!(lint_codes(
            "enum Item:\n    Value(n: Int)\n    Empty\n\nfn f(item: Item) -> Int:\n    match item:\n        Value(n):\n            return n\n        Empty():\n            print(\"falls through\")\n    return 0\n\nfn main():\n    print(f(Value(1)))\n"
        )
        .is_empty());
    }

    #[test]
    fn nested_terminating_branches_are_reported() {
        assert_eq!(
            lint_codes(
                "fn f(a: Bool, b: Bool) -> Int:\n    if a:\n        if b:\n            return 1\n        else:\n            return 2\n    else:\n        return 3\n    print(\"dead\")\n\nfn main():\n    print(f(true, false))\n"
            ),
            vec!["L0003"]
        );
    }

    #[test]
    fn guarded_terminating_match_arms_are_reported() {
        assert_eq!(
            lint_codes(
                "enum Item:\n    Value(n: Int)\n    Empty\n\nfn f(item: Item) -> Int:\n    match item:\n        Value(n) if n > 0:\n            return n\n        Value(n):\n            return -n\n        Empty():\n            return 0\n    print(\"dead\")\n\nfn main():\n    print(f(Value(1)))\n"
            ),
            vec!["L0003"]
        );
    }

    #[test]
    fn all_branches_leaving_the_loop_make_following_code_unreachable() {
        assert_eq!(
            lint_codes(
                "fn main():\n    var i = 0\n    while i < 3:\n        i += 1\n        if i == 1:\n            continue\n        else:\n            break\n        print(\"dead\")\n"
            ),
            vec!["L0003"]
        );
    }

    #[test]
    fn unused_match_binding_is_reported() {
        assert_eq!(
            lint_codes(
                "enum Item:\n    Value(n: Int)\n    Empty\n\nfn main():\n    let item = Value(1)\n    let text = match item:\n        Value(n): \"value\"\n        Empty(): \"empty\"\n    print(text)\n"
            ),
            vec!["L0008"]
        );
    }

    #[test]
    fn used_match_binding_is_clean() {
        assert!(lint_codes(
            "enum Item:\n    Value(n: Int)\n    Empty\n\nfn main():\n    let item = Value(1)\n    let text = match item:\n        Value(n): \"value {n}\"\n        Empty(): \"empty\"\n    print(text)\n"
        )
        .is_empty());
    }

    #[test]
    fn unused_global_is_reported() {
        assert_eq!(
            lint_codes("let unused = 1\n\nfn main():\n    print(\"ok\")\n"),
            vec!["L0001"]
        );
    }

    #[test]
    fn global_used_by_a_function_is_clean() {
        assert!(lint_codes(
            "let shared = 1\n\nfn read() -> Int:\n    return shared\n\nfn main():\n    print(read())\n"
        )
        .is_empty());
    }

    #[test]
    fn global_written_by_a_function_is_clean() {
        assert!(lint_codes(
            "var counter = 0\n\nfn bump():\n    counter += 1\n\nfn main():\n    bump()\n    print(counter)\n"
        )
        .is_empty());
    }

    #[test]
    fn underscore_binding_is_ignored() {
        assert!(lint_codes("fn main():\n    let _ = 1\n    print(\"ok\")\n").is_empty());
    }

    #[test]
    fn underscore_prefixed_binding_is_ignored() {
        assert!(lint_codes("fn main():\n    let _unused = 1\n    print(\"ok\")\n").is_empty());
    }

    #[test]
    fn used_parameter_is_clean() {
        assert!(lint_codes(
            "fn identity(value: Int) -> Int:\n    return value\n\nfn main():\n    print(identity(1))\n"
        )
        .is_empty());
    }

    #[test]
    fn unused_parameter_is_reported_once() {
        assert_eq!(
            lint_codes(
                "fn constant(value: Int) -> Int:\n    return 1\n\nfn main():\n    print(constant(1))\n"
            ),
            vec!["L0004"]
        );
    }

    #[test]
    fn unused_parameter_in_void_function_is_reported() {
        assert_eq!(
            lint_codes(
                "fn log(message: Str):\n    print(\"fixed\")\n\nfn main():\n    log(\"x\")\n"
            ),
            vec!["L0004"]
        );
    }

    #[test]
    fn underscore_parameter_is_ignored() {
        assert!(lint_codes(
            "fn constant(_value: Int) -> Int:\n    return 1\n\nfn main():\n    print(constant(1))\n"
        )
        .is_empty());
    }

    #[test]
    fn parameter_read_in_a_nested_block_is_clean() {
        assert!(lint_codes(
            "fn choose(flag: Bool, value: Int) -> Int:\n    if flag:\n        return value\n    return 0\n\nfn main():\n    print(choose(true, 1))\n"
        )
        .is_empty());
    }

    #[test]
    fn unused_parameter_and_unused_local_are_distinct() {
        assert_eq!(
            lint_codes(
                "fn f(value: Int) -> Int:\n    let unused = 2\n    return 1\n\nfn main():\n    print(f(1))\n"
            ),
            vec!["L0004", "L0001"]
        );
    }

    #[test]
    fn unused_loop_variable_is_reported() {
        assert_eq!(
            lint_codes("fn main():\n    for i in range(3):\n        print(\"x\")\n"),
            vec!["L0007"]
        );
    }

    #[test]
    fn used_loop_variable_is_clean() {
        assert!(lint_codes("fn main():\n    for i in range(3):\n        print(i)\n").is_empty());
    }

    #[test]
    fn wildcard_loop_variable_is_ignored() {
        assert!(
            lint_codes("fn main():\n    for _ in range(3):\n        print(\"x\")\n").is_empty()
        );
    }

    #[test]
    fn unused_function_is_reported() {
        assert_eq!(
            lint_codes("fn helper() -> Int:\n    return 1\n\nfn main():\n    print(\"ok\")\n"),
            vec!["L0005"]
        );
    }

    #[test]
    fn called_function_is_clean() {
        assert!(
            lint_codes("fn helper() -> Int:\n    return 1\n\nfn main():\n    print(helper())\n")
                .is_empty()
        );
    }

    #[test]
    fn recursive_function_is_clean() {
        assert!(lint_codes(
            "fn countdown(n: Int) -> Int:\n    if n <= 0:\n        return 0\n    return countdown(n - 1)\n\nfn main():\n    print(countdown(3))\n"
        )
        .is_empty());
    }

    #[test]
    fn constant_if_condition_is_reported() {
        assert_eq!(
            lint_codes("fn main():\n    if true:\n        print(1)\n"),
            vec!["L0006"]
        );
        assert_eq!(
            lint_codes("fn main():\n    if false:\n        print(1)\n"),
            vec!["L0006"]
        );
    }

    #[test]
    fn while_true_is_not_reported() {
        assert!(lint_codes(
            "fn main():\n    var i = 0\n    while true:\n        i += 1\n        if i == 3:\n            break\n    print(i)\n"
        )
        .is_empty());
    }

    #[test]
    fn while_false_is_reported() {
        assert_eq!(
            lint_codes("fn main():\n    while false:\n        print(1)\n    print(2)\n"),
            vec!["L0006"]
        );
    }

    #[test]
    fn unreachable_in_match_arm_block_is_reported() {
        assert_eq!(
            lint_codes(
                "fn f(n: Int) -> Int:\n    match n:\n        0:\n            return 1\n            print(\"dead\")\n        _:\n            return 2\n\nfn main():\n    print(f(0))\n"
            ),
            vec!["L0003"]
        );
    }
}
