//! Conservative lexical binding resolution for the single-buffer language
//! server.
//!
//! This is not the type checker. It resolves names by lexical scope so
//! references and rename can avoid touching shadowed bindings. Unresolved
//! names (builtins, imported declarations, fields, and named arguments) stay
//! unresolved and are never renamed. Type positions resolve only against
//! top-level struct and enum declarations, not against value bindings.

use std::collections::BTreeMap;

use crate::ast::{
    Block, Expr, ExprKind, FnDecl, Item, LetPattern, MatchArm, MatchArmBody, Pattern, PatternArg,
    Program, Stmt, StmtKind, StrPart, TypeExpr, TypeExprKind,
};
use crate::span::Span;

/// What introduced a binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindingKind {
    Function,
    Struct,
    Enum,
    Variant,
    Parameter,
    Local,
    ForLoop,
    Pattern,
}

/// One declaration that can own references.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Binding {
    pub name: String,
    pub declaration: Span,
    pub kind: BindingKind,
}

/// One identifier occurrence, resolved to a binding when possible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Occurrence {
    pub name: String,
    pub span: Span,
    pub binding: Option<usize>,
}

/// All bindings and identifier occurrences in one parsed buffer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Resolution {
    pub bindings: Vec<Binding>,
    pub occurrences: Vec<Occurrence>,
}

impl Resolution {
    /// Returns the binding under `offset`, preferring a position inside a
    /// token and falling back to the end of a token.
    pub fn binding_at(&self, offset: u32) -> Option<usize> {
        let mut at_end = None;
        for occurrence in &self.occurrences {
            let Some(binding) = occurrence.binding else {
                continue;
            };
            if occurrence.span.start <= offset && offset < occurrence.span.end {
                return Some(binding);
            }
            if occurrence.span.start < offset && offset == occurrence.span.end {
                at_end = Some(binding);
            }
        }
        at_end
    }

    /// Returns the occurrence under `offset`, using the same rule as
    /// [`Resolution::binding_at`].
    pub fn occurrence_at(&self, offset: u32) -> Option<&Occurrence> {
        let mut at_end = None;
        for occurrence in &self.occurrences {
            if occurrence.span.start <= offset && offset < occurrence.span.end {
                return Some(occurrence);
            }
            if occurrence.span.start < offset && offset == occurrence.span.end {
                at_end = Some(occurrence);
            }
        }
        at_end
    }

    pub fn binding(&self, id: usize) -> Option<&Binding> {
        self.bindings.get(id)
    }

    /// Returns whether any occurrence other than `except` uses `name`.
    ///
    /// Rename uses this conservatively: a new name is refused if any binding
    /// or unresolved identifier anywhere in the file already uses it, even in
    /// a disjoint scope. Unresolved identifiers matter because the
    /// single-buffer server does not resolve imports, so renaming a local to
    /// an imported function's name could silently shadow that import.
    pub fn has_other_occurrence_named(&self, name: &str, except: usize) -> bool {
        self.occurrences
            .iter()
            .any(|occurrence| occurrence.name == name && occurrence.binding != Some(except))
    }
}

/// Resolves every identifier in `program` against lexical scopes.
pub(crate) fn resolve(program: &Program) -> Resolution {
    let mut resolver = Resolver::default();
    resolver.declare_globals(program);
    resolver.walk_program(program);
    resolver.finish()
}

/// Returns whether `name` is a valid Vantyx identifier.
///
/// The lexer accepts ASCII letters, digits, and underscores, with a letter or
/// underscore first. Rename uses this before producing edits.
pub(crate) fn is_valid_identifier(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// Collects the occurrences of `binding`, optionally including its declaration.
pub(crate) fn references(
    resolution: &Resolution,
    binding: usize,
    include_declaration: bool,
) -> Vec<Span> {
    let declaration = resolution
        .bindings
        .get(binding)
        .map(|binding| binding.declaration);
    let mut spans: Vec<Span> = resolution
        .occurrences
        .iter()
        .filter(|occurrence| occurrence.binding == Some(binding))
        .filter(|occurrence| include_declaration || Some(occurrence.span) != declaration)
        .map(|occurrence| occurrence.span)
        .collect();
    spans.sort_by_key(|span| (span.start, span.end));
    spans.dedup();
    spans
}

#[derive(Default)]
struct Resolver {
    bindings: Vec<Binding>,
    occurrences: Vec<Occurrence>,
    globals: BTreeMap<String, usize>,
    scopes: Vec<BTreeMap<String, usize>>,
}

impl Resolver {
    fn finish(mut self) -> Resolution {
        self.occurrences
            .sort_by_key(|occurrence| (occurrence.span.start, occurrence.span.end));
        Resolution {
            bindings: self.bindings,
            occurrences: self.occurrences,
        }
    }

    fn declare_globals(&mut self, program: &Program) {
        for item in &program.items {
            match item {
                Item::Fn(function) => {
                    self.declare_global(&function.name, function.name_span, BindingKind::Function);
                }
                Item::Struct(declaration) => {
                    self.declare_global(
                        &declaration.name,
                        declaration.name_span,
                        BindingKind::Struct,
                    );
                }
                Item::Enum(declaration) => {
                    self.declare_global(
                        &declaration.name,
                        declaration.name_span,
                        BindingKind::Enum,
                    );
                    for variant in &declaration.variants {
                        self.declare_global(&variant.name, variant.name_span, BindingKind::Variant);
                    }
                }
                Item::Stmt(statement) => match &statement.kind {
                    StmtKind::Let {
                        name, name_span, ..
                    } => {
                        self.declare_global(name, *name_span, BindingKind::Local);
                    }
                    StmtKind::LetPattern { pattern, .. } => {
                        for (name, span) in let_pattern_names(pattern) {
                            self.declare_global(name, span, BindingKind::Local);
                        }
                    }
                    _ => {}
                },
                Item::Import(_) => {}
            }
        }
    }

    fn declare_global(&mut self, name: &str, span: Span, kind: BindingKind) -> usize {
        let id = self.push_binding(name, span, kind);
        self.globals.insert(name.to_string(), id);
        id
    }

    fn declare_local(&mut self, name: &str, span: Span, kind: BindingKind) -> usize {
        let id = self.push_binding(name, span, kind);
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), id);
        } else {
            self.globals.insert(name.to_string(), id);
        }
        id
    }

    fn push_binding(&mut self, name: &str, span: Span, kind: BindingKind) -> usize {
        let id = self.bindings.len();
        self.bindings.push(Binding {
            name: name.to_string(),
            declaration: span,
            kind,
        });
        self.occurrences.push(Occurrence {
            name: name.to_string(),
            span,
            binding: Some(id),
        });
        id
    }

    fn resolve_name(&self, name: &str) -> Option<usize> {
        for scope in self.scopes.iter().rev() {
            if let Some(id) = scope.get(name) {
                return Some(*id);
            }
        }
        self.globals.get(name).copied()
    }

    fn resolve_type_name(&self, name: &str) -> Option<usize> {
        self.globals.get(name).copied().filter(|id| {
            matches!(
                self.bindings.get(*id).map(|binding| binding.kind),
                Some(BindingKind::Struct | BindingKind::Enum)
            )
        })
    }

    fn record_use(&mut self, name: &str, span: Span) {
        let binding = self.resolve_name(name);
        self.occurrences.push(Occurrence {
            name: name.to_string(),
            span,
            binding,
        });
    }

    fn record_type_use(&mut self, name: &str, span: Span) {
        let binding = self.resolve_type_name(name);
        self.occurrences.push(Occurrence {
            name: name.to_string(),
            span,
            binding,
        });
    }

    fn push_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn walk_program(&mut self, program: &Program) {
        for item in &program.items {
            match item {
                Item::Fn(function) => self.walk_function(function),
                Item::Struct(declaration) => {
                    for field in &declaration.fields {
                        self.walk_type(&field.ty);
                    }
                }
                Item::Enum(declaration) => {
                    for variant in &declaration.variants {
                        for field in &variant.fields {
                            self.walk_type(&field.ty);
                        }
                    }
                }
                Item::Import(_) => {}
                Item::Stmt(statement) => self.walk_statement(statement, false),
            }
        }
    }

    fn walk_function(&mut self, function: &FnDecl) {
        self.push_scope();
        for parameter in &function.params {
            for (name, name_span) in parameter.pattern.names() {
                self.declare_local(name, name_span, BindingKind::Parameter);
            }
        }
        for parameter in &function.params {
            if let Some(ty) = &parameter.ty {
                self.walk_type(ty);
            }
        }
        if let Some(ret) = &function.ret {
            self.walk_type(ret);
        }
        self.walk_block(&function.body);
        self.pop_scope();
    }

    fn walk_block(&mut self, block: &Block) {
        self.push_scope();
        for statement in &block.stmts {
            self.walk_statement(statement, true);
        }
        self.pop_scope();
    }

    fn walk_statement(&mut self, statement: &Stmt, declare_lets: bool) {
        match &statement.kind {
            StmtKind::Let {
                name,
                name_span,
                ty,
                init,
                ..
            } => {
                self.walk_expr(init);
                if let Some(ty) = ty {
                    self.walk_type(ty);
                }
                if declare_lets {
                    self.declare_local(name, *name_span, BindingKind::Local);
                }
            }
            StmtKind::LetPattern {
                pattern, ty, init, ..
            } => {
                self.walk_expr(init);
                if let Some(ty) = ty {
                    self.walk_type(ty);
                }
                if declare_lets {
                    self.declare_let_pattern(pattern, BindingKind::Local);
                }
            }
            StmtKind::Assign { target, value, .. } => {
                self.walk_expr(target);
                self.walk_expr(value);
            }
            StmtKind::Expr(expression) => self.walk_expr(expression),
            StmtKind::If {
                cond,
                then_block,
                elifs,
                else_block,
            } => {
                self.walk_expr(cond);
                self.walk_block(then_block);
                for (condition, block) in elifs {
                    self.walk_expr(condition);
                    self.walk_block(block);
                }
                if let Some(block) = else_block {
                    self.walk_block(block);
                }
            }
            StmtKind::While { cond, body } => {
                self.walk_expr(cond);
                self.walk_block(body);
            }
            StmtKind::For {
                pattern,
                iter,
                body,
            } => {
                self.walk_expr(iter);
                self.push_scope();
                self.declare_let_pattern(pattern, BindingKind::ForLoop);
                self.walk_block(body);
                self.pop_scope();
            }
            StmtKind::Match { scrutinee, arms } => {
                self.walk_expr(scrutinee);
                self.walk_arms(arms);
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.walk_expr(value);
                }
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }

    fn declare_let_pattern(&mut self, pattern: &LetPattern, kind: BindingKind) {
        match pattern {
            LetPattern::Name { name, name_span } => {
                self.declare_local(name, *name_span, kind);
            }
            LetPattern::Wildcard { .. } => {}
            LetPattern::Tuple { elements, .. } => {
                for element in elements {
                    self.declare_let_pattern(element, kind);
                }
            }
        }
    }

    fn walk_arms(&mut self, arms: &[MatchArm]) {
        for arm in arms {
            self.push_scope();
            self.walk_pattern(&arm.pattern, true);
            if let Some(guard) = &arm.guard {
                self.walk_expr(guard);
            }
            match &arm.body {
                MatchArmBody::Expr(expression) => self.walk_expr(expression),
                MatchArmBody::Block(block) => self.walk_block(block),
            }
            self.pop_scope();
        }
    }

    fn walk_pattern(&mut self, pattern: &Pattern, declare: bool) {
        match pattern {
            Pattern::Variant {
                name,
                name_span,
                fields,
                ..
            } => {
                // A pattern variant is always a constructor name, even when a
                // local value happens to share it.
                let binding = self.globals.get(name).copied().filter(|id| {
                    self.bindings.get(*id).map(|binding| binding.kind) == Some(BindingKind::Variant)
                });
                self.occurrences.push(Occurrence {
                    name: name.clone(),
                    span: *name_span,
                    binding,
                });
                for field in fields {
                    self.walk_pattern_arg(field, declare);
                }
            }
            Pattern::Tuple { elements, .. } => {
                for element in elements {
                    self.walk_pattern_arg(element, declare);
                }
            }
            Pattern::Or { alternatives, .. } => {
                for (index, alternative) in alternatives.iter().enumerate() {
                    self.walk_pattern(alternative, declare && index == 0);
                }
            }
            Pattern::Wildcard { .. } | Pattern::Literal { .. } | Pattern::Range { .. } => {}
        }
    }

    fn walk_pattern_arg(&mut self, argument: &PatternArg, declare: bool) {
        match argument {
            PatternArg::Bind { name, name_span } => {
                if declare {
                    self.declare_local(name, *name_span, BindingKind::Pattern);
                } else {
                    self.record_use(name, *name_span);
                }
            }
            PatternArg::Wildcard { .. } => {}
            PatternArg::Nested { pattern, .. } => self.walk_pattern(pattern, declare),
        }
    }

    fn walk_expr(&mut self, expression: &Expr) {
        match &expression.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => {}
            ExprKind::Str(parts) => {
                for part in parts {
                    if let StrPart::Expr(expression) = part {
                        self.walk_expr(expression);
                    }
                }
            }
            ExprKind::Var(name) => self.record_use(name, expression.span),
            ExprKind::List(elements) | ExprKind::Tuple(elements) => {
                for element in elements {
                    self.walk_expr(element);
                }
            }
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    self.walk_expr(key);
                    self.walk_expr(value);
                }
            }
            ExprKind::Unary { expr, .. } | ExprKind::Try { expr } => self.walk_expr(expr),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.walk_expr(lhs);
                self.walk_expr(rhs);
            }
            ExprKind::Call { callee, args } => {
                self.walk_expr(callee);
                for argument in args {
                    self.walk_expr(&argument.value);
                }
            }
            ExprKind::Index { base, index } => {
                self.walk_expr(base);
                self.walk_expr(index);
            }
            ExprKind::Field { base, .. } => self.walk_expr(base),
            ExprKind::Match { scrutinee, arms } => {
                self.walk_expr(scrutinee);
                self.walk_arms(arms);
            }
        }
    }

    fn walk_type(&mut self, ty: &TypeExpr) {
        match &ty.kind {
            TypeExprKind::Name { name, args } => {
                let start = ty.span.start as usize;
                let span = ty.span.sub(start, start + name.len());
                self.record_type_use(name, span);
                for argument in args {
                    self.walk_type(argument);
                }
            }
            TypeExprKind::Tuple(elements) => {
                for element in elements {
                    self.walk_type(element);
                }
            }
        }
    }
}

fn let_pattern_names(pattern: &LetPattern) -> Vec<(&str, Span)> {
    match pattern {
        LetPattern::Name { name, name_span } => vec![(name.as_str(), *name_span)],
        LetPattern::Wildcard { .. } => Vec::new(),
        LetPattern::Tuple { elements, .. } => elements.iter().flat_map(let_pattern_names).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    fn resolve_source(source: &str) -> Resolution {
        let lexed = crate::lexer::lex(source);
        assert!(!lexed.diagnostics.has_errors());
        let (program, diagnostics) = parser::parse(source, lexed.tokens);
        assert!(!diagnostics.has_errors());
        resolve(&program)
    }

    fn binding_named(resolution: &Resolution, name: &str) -> usize {
        resolution
            .bindings
            .iter()
            .position(|binding| binding.name == name)
            .unwrap_or_else(|| panic!("no binding named {name}"))
    }

    fn reference_texts<'a>(
        source: &'a str,
        resolution: &Resolution,
        binding: usize,
    ) -> Vec<&'a str> {
        references(resolution, binding, true)
            .into_iter()
            .map(|span| &source[span.start as usize..span.end as usize])
            .collect()
    }

    #[test]
    fn resolves_a_function_declaration_and_calls() {
        let source = "fn helper() -> Int:\n    return 1\n\nfn main():\n    return helper()\n";
        let resolution = resolve_source(source);
        let helper = binding_named(&resolution, "helper");
        assert_eq!(
            reference_texts(source, &resolution, helper),
            vec!["helper", "helper"]
        );
    }

    #[test]
    fn resolves_parameters_and_locals() {
        let source =
            "fn add(value: Int) -> Int:\n    let doubled = value + value\n    return doubled\n";
        let resolution = resolve_source(source);
        let value = binding_named(&resolution, "value");
        let doubled = binding_named(&resolution, "doubled");
        assert_eq!(
            reference_texts(source, &resolution, value),
            vec!["value", "value", "value"]
        );
        assert_eq!(
            reference_texts(source, &resolution, doubled),
            vec!["doubled", "doubled"]
        );
    }

    #[test]
    fn shadowed_bindings_stay_separate() {
        let source = "fn main():\n    let value = 1\n    if true:\n        let value = 2\n        print(value)\n    print(value)\n";
        let resolution = resolve_source(source);
        let bindings: Vec<usize> = resolution
            .bindings
            .iter()
            .enumerate()
            .filter_map(|(id, binding)| (binding.name == "value").then_some(id))
            .collect();
        assert_eq!(bindings.len(), 2);
        assert_eq!(
            reference_texts(source, &resolution, bindings[0]),
            vec!["value", "value"]
        );
        assert_eq!(
            reference_texts(source, &resolution, bindings[1]),
            vec!["value", "value"]
        );
    }

    #[test]
    fn resolves_for_and_match_bindings() {
        let source = "enum Option:\n    Some(value: Int)\n    None\n\nfn main():\n    for item in [1, 2]:\n        print(item)\n    match Some(1):\n        Some(value):\n            print(value)\n        None:\n            print(0)\n";
        let resolution = resolve_source(source);
        let item = binding_named(&resolution, "item");
        let value = binding_named(&resolution, "value");
        assert_eq!(
            reference_texts(source, &resolution, item),
            vec!["item", "item"]
        );
        assert_eq!(
            reference_texts(source, &resolution, value),
            vec!["value", "value"]
        );
    }

    #[test]
    fn resolves_tuple_parameters_and_loop_patterns() {
        let source = "fn show(pair: (Int, Int)):\n    for (index, item) in enumerate([pair]):\n        print(index, item)\n    print(pair)\n";
        let resolution = resolve_source(source);
        let pair = binding_named(&resolution, "pair");
        let index = binding_named(&resolution, "index");
        let item = binding_named(&resolution, "item");
        assert_eq!(
            reference_texts(source, &resolution, pair),
            vec!["pair", "pair", "pair"]
        );
        assert_eq!(
            reference_texts(source, &resolution, index),
            vec!["index", "index"]
        );
        assert_eq!(
            reference_texts(source, &resolution, item),
            vec!["item", "item"]
        );
    }

    #[test]
    fn resolves_struct_annotations_and_constructors() {
        let source = "struct Point:\n    x: Int\n\nfn make() -> Point:\n    return Point(x=1)\n";
        let resolution = resolve_source(source);
        let point = binding_named(&resolution, "Point");
        assert_eq!(
            reference_texts(source, &resolution, point),
            vec!["Point", "Point", "Point"]
        );
    }

    #[test]
    fn resolves_enum_variants_in_patterns_and_calls() {
        let source = "enum Shape:\n    Circle(radius: Float)\n\nfn area(shape: Shape) -> Float:\n    match shape:\n        Circle(radius):\n            return radius\n";
        let resolution = resolve_source(source);
        let circle = binding_named(&resolution, "Circle");
        assert_eq!(
            reference_texts(source, &resolution, circle),
            vec!["Circle", "Circle"]
        );
    }

    #[test]
    fn excludes_the_declaration_when_requested() {
        let source = "fn helper() -> Int:\n    return 1\n\nfn main():\n    return helper()\n";
        let resolution = resolve_source(source);
        let helper = binding_named(&resolution, "helper");
        let spans = references(&resolution, helper, false);
        assert_eq!(spans.len(), 1);
        assert_eq!(
            &source[spans[0].start as usize..spans[0].end as usize],
            "helper"
        );
    }

    #[test]
    fn binding_at_prefers_the_token_under_the_cursor() {
        let source = "fn helper() -> Int:\n    return 1\n\nfn main():\n    return helper()\n";
        let resolution = resolve_source(source);
        let offset = source.rfind("helper").expect("call") as u32;
        let binding = resolution.binding_at(offset).expect("binding");
        assert_eq!(resolution.bindings[binding].name, "helper");
        assert!(resolution.occurrence_at(offset).is_some());
    }

    #[test]
    fn refuses_a_new_name_used_by_an_unresolved_identifier() {
        let source =
            "import \"lib.vtx\"\n\nfn main():\n    let value = helper()\n    print(value)\n";
        let resolution = resolve_source(source);
        let value = binding_named(&resolution, "value");
        assert!(resolution.has_other_occurrence_named("helper", value));
        assert!(!resolution.has_other_occurrence_named("value", value));
        assert!(!resolution.has_other_occurrence_named("other", value));
    }

    #[test]
    fn validates_identifiers() {
        assert!(is_valid_identifier("value"));
        assert!(is_valid_identifier("_value2"));
        assert!(!is_valid_identifier(""));
        assert!(!is_valid_identifier("2value"));
        assert!(!is_valid_identifier("two words"));
        assert!(!is_valid_identifier("héllo"));
    }
}
