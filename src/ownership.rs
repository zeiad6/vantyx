//! Conservative ownership facts over typed IR (ADR-0056 Stage 1).
//!
//! This module adds **no code generation change**. It classifies each typed
//! [`IrExpr`] into an [`Ownership`] fact and provides a verifier that would
//! reject a hypothetical reclamation site unless its value is proven `Fresh`
//! (or a local proven non-escaping, which Stage 1 does not attempt). Nothing
//! calls the verifier to alter output; existing reclamation (ADR-0054,
//! T-121) is unchanged. The rule is **conservative**: any unknown construct is
//! `MayEscape`.
//!
//! Crucially, ownership is proven from the *runtime contract*, not syntax.
//! In particular `str(Str)` returns its argument and `trim(...)` can return
//! its input unchanged, so neither is `Fresh`. `Fresh` here means "a new
//! allocation not aliased at construction"; it is **not** a last-use proof
//! (that needs Stage-2 flow/liveness analysis) and `Fresh` scalars carry no
//! reclamation payload.

use crate::ir::{IrExpr, IrExprKind, IrStrPart, IrType};

/// Ownership/aliasing fact for a typed IR expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ownership {
    /// Produces a new allocation (or trivially owned scalar) not aliased yet.
    Fresh,
    /// Borrowed from elsewhere (a string literal, a `Str` value).
    Borrowed,
    /// Aliased with a binding, container slot, or owner.
    Aliased,
    /// May be retained, returned, stored, or otherwise escape; or unknown.
    MayEscape,
}

/// Why a reclamation site was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReclamationRejected {
    pub ownership: Ownership,
}

impl std::fmt::Display for ReclamationRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "reclamation requires a Fresh (or proven non-escaping local) value, found {:?}",
            self.ownership
        )
    }
}

impl std::error::Error for ReclamationRejected {}

/// Classify a typed expression. Unknown constructs become `MayEscape`.
pub fn ownership(expr: &IrExpr) -> Ownership {
    match &expr.kind {
        // Trivially owned scalars; nothing to reclaim.
        IrExprKind::Int(_) | IrExprKind::Float(_) | IrExprKind::Bool(_) => Ownership::Fresh,

        // Strings: a literal-only string is static/borrowed. An interpolated
        // string allocates a fresh buffer in codegen, but its ownership is not
        // proven at this site, so be conservative. Never `Fresh` for `Str`,
        // matching T-121 (borrowed `Str` is never freed).
        IrExprKind::Str(parts) => {
            if parts.iter().all(|p| matches!(p, IrStrPart::Text(_))) {
                Ownership::Borrowed
            } else {
                Ownership::MayEscape
            }
        }

        // Reads from a binding / owner are aliased.
        IrExprKind::Var(_) | IrExprKind::Global(_) => Ownership::Aliased,
        IrExprKind::Field { .. } | IrExprKind::Index { .. } | IrExprKind::StrIndex { .. } => {
            Ownership::Aliased
        }

        // Freshly constructed aggregates are not aliased *at construction*.
        // They may still escape; Stage 1 does not prove last-use.
        IrExprKind::List(_)
        | IrExprKind::Map(_)
        | IrExprKind::Construct { .. }
        | IrExprKind::ConstructVariant { .. } => Ownership::Fresh,

        // Calls, builtins, operators, `match`, and anything else: conservative.
        // Notably `str(Str)` returns its argument and `trim` may return its
        // input unchanged; `vantyx_text_trim` conditional ownership is not
        // `Fresh`. Unknown -> `MayEscape`.
        _ => Ownership::MayEscape,
    }
}

/// Stage-1 verifier. A reclamation site is allowed only if the value is
/// `Fresh`. (A separate proven-non-escaping-local path is reserved for
/// Stage 2/3 and is intentionally not claimed here.) Stage 1 does not call
/// this from codegen; nothing is reclaimed by this check.
pub fn verify_reclamation(expr: &IrExpr) -> Result<(), ReclamationRejected> {
    match ownership(expr) {
        Ownership::Fresh => Ok(()),
        ownership => Err(ReclamationRejected { ownership }),
    }
}

/// Whether `display_value` allocates a fresh heap string for this type.
///
/// `Str` returns the borrowed argument and `Bool`/`Unit` return static
/// literals. Every other supported native type renders through a helper that
/// allocates. The match is exhaustive so a new IR type must decide explicitly.
fn display_allocates(ty: &IrType) -> bool {
    match ty {
        IrType::Int | IrType::Float | IrType::List(_) | IrType::Map(_, _) => true,
        IrType::Tuple(_) | IrType::Struct(_) | IrType::Enum(_) => true,
        IrType::Str | IrType::Bool | IrType::Unit => false,
    }
}

/// Whether a typed `Str` expression provably produces a fresh heap string
/// that its caller owns and may free after the value is no longer observable.
///
/// This is the Stage-2 ownership fact used by the top-level `print`
/// reclamation site. It is deliberately narrower than "allocates sometimes":
/// `trim`/`trim_start`/`trim_end` may return their input, so they are owned
/// only when that input is already provably fresh; `repeat` may return its
/// input or a static empty string, so it is never owned. A binding, field,
/// index, call, match result, or any unknown construct is never owned.
pub fn string_owned(expr: &IrExpr) -> bool {
    if expr.ty != IrType::Str {
        return false;
    }
    match &expr.kind {
        IrExprKind::Str(parts) => match parts.as_slice() {
            [] => false,
            [IrStrPart::Text(_)] => false,
            [IrStrPart::Value(value)] => value_renders_owned(value),
            _ => true,
        },
        IrExprKind::Binary {
            op: crate::ast::BinOp::Add,
            ..
        } => true,
        IrExprKind::Builtin { name, args } => match name.as_str() {
            // `str(Str)` returns its argument and `str(Bool)`/`str(Unit)`
            // return static literals; other displays allocate.
            "str" => args.first().is_some_and(value_renders_owned),
            "chr" | "read_file" | "replace" | "join" | "slice" => true,
            "path_join" | "path_parent" | "path_name" | "path_stem" | "path_extension" => true,
            // These may return a fresh input unchanged. They are owned only
            // when that input is itself provably fresh.
            "trim" | "trim_start" | "trim_end" => args.first().is_some_and(string_owned),
            _ => false,
        },
        _ => false,
    }
}

/// Whether a typed list expression provably produces a fresh list header and
/// item buffer that no alias can observe after the consuming `for` loop ends.
///
/// Only a list literal and builtins whose runtime contract always allocates a
/// new list qualify. A binding, field, index, call result, or `match` result
/// may alias a list the program can still reach, so it is never owned. This is
/// a per-expression fact, not a last-use proof.
pub fn list_owned(expr: &IrExpr) -> bool {
    if !matches!(&expr.ty, IrType::List(_)) {
        return false;
    }
    match &expr.kind {
        IrExprKind::List(_) => true,
        IrExprKind::Builtin { name, .. } => fresh_list_builtin(name),
        _ => false,
    }
}

/// Builtins that always return a newly allocated list, never an argument or a
/// borrowed view. `sort` is excluded because it mutates its argument and
/// returns `Unit`; `extend`, `insert`, and `remove_at` also mutate existing
/// lists instead of returning a fresh one.
fn fresh_list_builtin(name: &str) -> bool {
    matches!(
        name,
        "range"
            | "sorted"
            | "reverse"
            | "enumerate"
            | "slice"
            | "split"
            | "split_whitespace"
            | "lines"
            | "keys"
            | "values"
            | "list_dir"
            | "glob"
    )
}

/// Whether a typed map expression provably produces a fresh map that no alias
/// can observe after the consuming `for` loop ends. Only a map literal
/// qualifies, for the same reasons as [`list_owned`].
pub fn map_owned(expr: &IrExpr) -> bool {
    matches!(&expr.ty, IrType::Map(_, _)) && matches!(&expr.kind, IrExprKind::Map(_))
}

/// Whether a typed tuple, struct, or enum expression provably produces a
/// fresh heap value that no alias can observe after its display is rendered.
///
/// Only direct construction qualifies: a tuple literal, a struct constructor,
/// or a variant constructor. Every constructor allocates a new value even for
/// a fieldless variant. A binding, field, index, call, or `match` result may
/// alias a reachable value, so it is never owned. This is a per-expression
/// fact, not a last-use proof.
pub fn aggregate_owned(expr: &IrExpr) -> bool {
    match &expr.ty {
        IrType::Tuple(_) => matches!(&expr.kind, IrExprKind::Tuple(_)),
        IrType::Struct(_) => matches!(&expr.kind, IrExprKind::Construct { .. }),
        IrType::Enum(_) => matches!(&expr.kind, IrExprKind::ConstructVariant { .. }),
        _ => false,
    }
}

/// A value rendered by `display_value`/interpolation. A `Str` value is
/// borrowed unless it is itself a fresh allocation; other types allocate
/// except `Bool`/`Unit`, whose renderings are static literals.
fn value_renders_owned(value: &IrExpr) -> bool {
    match &value.ty {
        IrType::Str => string_owned(value),
        IrType::Bool | IrType::Unit => false,
        other => display_allocates(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::BinOp;
    use crate::ir::IrType;
    use crate::span::Span;

    fn expr(kind: IrExprKind) -> IrExpr {
        IrExpr {
            kind,
            ty: IrType::Int,
            span: Span::new(0, 1),
        }
    }

    fn str_expr(parts: Vec<IrStrPart>) -> IrExpr {
        IrExpr {
            kind: IrExprKind::Str(parts),
            ty: IrType::Str,
            span: Span::new(0, 1),
        }
    }

    fn typed(kind: IrExprKind, ty: IrType) -> IrExpr {
        IrExpr {
            kind,
            ty,
            span: Span::new(0, 1),
        }
    }

    fn string_value(value: IrExpr) -> IrExpr {
        str_expr(vec![IrStrPart::Value(Box::new(value))])
    }

    fn concat(lhs: IrExpr, rhs: IrExpr) -> IrExpr {
        typed(
            IrExprKind::Binary {
                op: BinOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            IrType::Str,
        )
    }

    fn builtin(name: &str, args: Vec<IrExpr>) -> IrExpr {
        typed(
            IrExprKind::Builtin {
                name: name.into(),
                args,
            },
            IrType::Str,
        )
    }

    fn typed_builtin(name: &str, ty: IrType) -> IrExpr {
        typed(
            IrExprKind::Builtin {
                name: name.into(),
                args: vec![],
            },
            ty,
        )
    }

    fn text(value: &str) -> IrExpr {
        str_expr(vec![IrStrPart::Text(value.into())])
    }

    #[test]
    fn scalars_are_fresh() {
        assert_eq!(ownership(&expr(IrExprKind::Int(1))), Ownership::Fresh);
        assert_eq!(ownership(&expr(IrExprKind::Float(1.5))), Ownership::Fresh);
        assert_eq!(ownership(&expr(IrExprKind::Bool(true))), Ownership::Fresh);
    }

    #[test]
    fn string_literal_is_borrowed_interpolated_is_not_fresh() {
        assert_eq!(
            ownership(&str_expr(vec![IrStrPart::Text("x".into())])),
            Ownership::Borrowed
        );
        assert_eq!(ownership(&str_expr(vec![])), Ownership::Borrowed);
        let interp = str_expr(vec![
            IrStrPart::Text("a".into()),
            IrStrPart::Value(Box::new(expr(IrExprKind::Int(1)))),
        ]);
        assert_eq!(ownership(&interp), Ownership::MayEscape);
        assert_ne!(ownership(&interp), Ownership::Fresh);
    }

    #[test]
    fn bindings_and_projections_are_aliased() {
        assert_eq!(
            ownership(&expr(IrExprKind::Var("x".into()))),
            Ownership::Aliased
        );
        assert_eq!(
            ownership(&expr(IrExprKind::Global("g".into()))),
            Ownership::Aliased
        );
        assert_eq!(
            ownership(&expr(IrExprKind::Field {
                base: Box::new(expr(IrExprKind::Var("x".into()))),
                name: "f".into()
            })),
            Ownership::Aliased
        );
        assert_eq!(
            ownership(&expr(IrExprKind::Index {
                base: Box::new(expr(IrExprKind::Var("x".into()))),
                index: Box::new(expr(IrExprKind::Int(0)))
            })),
            Ownership::Aliased
        );
        assert_eq!(
            ownership(&expr(IrExprKind::StrIndex {
                base: Box::new(expr(IrExprKind::Var("x".into()))),
                index: Box::new(expr(IrExprKind::Int(0)))
            })),
            Ownership::Aliased
        );
    }

    #[test]
    fn constructions_are_fresh_not_aliased_at_construction() {
        assert_eq!(ownership(&expr(IrExprKind::List(vec![]))), Ownership::Fresh);
        assert_eq!(ownership(&expr(IrExprKind::Map(vec![]))), Ownership::Fresh);
        assert_eq!(
            ownership(&expr(IrExprKind::Construct {
                name: "P".into(),
                args: vec![],
                eval_order: vec![]
            })),
            Ownership::Fresh
        );
        assert_eq!(
            ownership(&expr(IrExprKind::ConstructVariant {
                enum_name: "E".into(),
                variant: "V".into(),
                tag: 0,
                args: vec![]
            })),
            Ownership::Fresh
        );
    }

    #[test]
    fn calls_builtins_operators_match_are_may_escape() {
        assert_eq!(
            ownership(&expr(IrExprKind::Call {
                name: "f".into(),
                args: vec![]
            })),
            Ownership::MayEscape
        );
        // str(Str) returns its argument; trim may return input unchanged: not Fresh.
        assert_eq!(
            ownership(&expr(IrExprKind::Builtin {
                name: "str".into(),
                args: vec![]
            })),
            Ownership::MayEscape
        );
        assert_eq!(
            ownership(&expr(IrExprKind::Builtin {
                name: "trim".into(),
                args: vec![]
            })),
            Ownership::MayEscape
        );
        assert_eq!(
            ownership(&expr(IrExprKind::Binary {
                op: BinOp::Add,
                lhs: Box::new(expr(IrExprKind::Int(1))),
                rhs: Box::new(expr(IrExprKind::Int(2)))
            })),
            Ownership::MayEscape
        );
    }

    #[test]
    fn string_owned_rejects_literals_and_borrowed_values() {
        assert!(!string_owned(&str_expr(vec![])));
        assert!(!string_owned(&text("x")));
        assert!(!string_owned(&string_value(text("x"))));
        assert!(!string_owned(&string_value(typed(
            IrExprKind::Var("s".into()),
            IrType::Str
        ))));
        assert!(!string_owned(&expr(IrExprKind::Var("s".into()))));
        assert!(!string_owned(&typed(IrExprKind::Int(1), IrType::Int)));
    }

    #[test]
    fn string_owned_accepts_fresh_interpolations_and_concatenations() {
        assert!(string_owned(&string_value(expr(IrExprKind::Int(1)))));
        assert!(string_owned(&concat(text("a"), text("b"))));
        assert!(string_owned(&string_value(concat(text("a"), text("b")))));
        // A multi-part interpolation always builds a fresh buffer.
        assert!(string_owned(&str_expr(vec![
            IrStrPart::Text("a".into()),
            IrStrPart::Value(Box::new(expr(IrExprKind::Int(1)))),
        ])));
    }

    #[test]
    fn string_owned_tracks_builtin_runtime_contracts() {
        // `str` returns a borrowed string for `Str` inputs and static
        // literals for `Bool`/`Unit`; other displays allocate.
        assert!(string_owned(&builtin(
            "str",
            vec![expr(IrExprKind::Int(1))]
        )));
        assert!(!string_owned(&builtin("str", vec![text("x")])));
        assert!(!string_owned(&builtin(
            "str",
            vec![typed(IrExprKind::Bool(true), IrType::Bool)]
        )));
        assert!(!string_owned(&builtin(
            "str",
            vec![typed(IrExprKind::Tuple(vec![]), IrType::Unit)]
        )));
        assert!(string_owned(&builtin(
            "str",
            vec![typed(
                IrExprKind::Tuple(vec![]),
                IrType::Tuple(vec![IrType::Int])
            )]
        )));

        // `trim*` may return its input unchanged, so it is owned only when
        // the input is already provably fresh.
        assert!(!string_owned(&builtin("trim", vec![text("x")])));
        assert!(!string_owned(&builtin(
            "trim",
            vec![expr(IrExprKind::Var("s".into()))]
        )));
        assert!(string_owned(&builtin(
            "trim",
            vec![concat(text("a"), text("b"))]
        )));
        assert!(string_owned(&builtin(
            "trim_start",
            vec![string_value(expr(IrExprKind::Int(1)))]
        )));
        assert!(string_owned(&builtin(
            "trim_end",
            vec![string_value(expr(IrExprKind::Int(1)))]
        )));

        // These always allocate a new buffer.
        for name in [
            "chr",
            "read_file",
            "replace",
            "join",
            "slice",
            "path_join",
            "path_parent",
            "path_name",
            "path_stem",
            "path_extension",
        ] {
            assert!(string_owned(&builtin(name, vec![])), "{name}");
        }

        // `repeat` can return its input or a static empty string; without
        // inspecting the count it is not provably owned.
        assert!(!string_owned(&builtin(
            "repeat",
            vec![concat(text("a"), text("b")), expr(IrExprKind::Int(1))]
        )));
        assert!(!string_owned(&builtin("unknown", vec![])));
    }

    #[test]
    fn list_and_map_owned_follow_construction_and_runtime_contracts() {
        let list_ty = IrType::List(Box::new(IrType::Int));
        let map_ty = IrType::Map(Box::new(IrType::Str), Box::new(IrType::Int));

        assert!(list_owned(&typed(
            IrExprKind::List(vec![]),
            list_ty.clone()
        )));
        for name in [
            "range",
            "sorted",
            "reverse",
            "enumerate",
            "slice",
            "split",
            "split_whitespace",
            "lines",
            "keys",
            "values",
            "list_dir",
            "glob",
        ] {
            assert!(
                list_owned(&typed_builtin(name, list_ty.clone())),
                "{name} always allocates a fresh list"
            );
        }

        // `sort` mutates its argument and returns `Unit`; a binding, call, or
        // expression of another static type may alias a reachable list.
        assert!(!list_owned(&typed_builtin("sort", list_ty.clone())));
        assert!(!list_owned(&typed(
            IrExprKind::Var("xs".into()),
            list_ty.clone()
        )));
        assert!(!list_owned(&typed(
            IrExprKind::Call {
                name: "make".into(),
                args: vec![]
            },
            list_ty.clone()
        )));
        assert!(!list_owned(&typed(IrExprKind::List(vec![]), IrType::Int)));

        assert!(map_owned(&typed(IrExprKind::Map(vec![]), map_ty.clone())));
        assert!(!map_owned(&typed(
            IrExprKind::Var("m".into()),
            map_ty.clone()
        )));
        assert!(!map_owned(&typed(
            IrExprKind::Call {
                name: "make".into(),
                args: vec![]
            },
            map_ty.clone()
        )));
        assert!(!map_owned(&typed(IrExprKind::Map(vec![]), list_ty)));
    }

    #[test]
    fn aggregate_owned_covers_direct_construction_only() {
        let tuple_ty = IrType::Tuple(vec![IrType::Int, IrType::Str]);
        let struct_ty = IrType::Struct("P".into());
        let enum_ty = IrType::Enum("E".into());

        assert!(aggregate_owned(&typed(
            IrExprKind::Tuple(vec![expr(IrExprKind::Int(1))]),
            tuple_ty.clone()
        )));
        assert!(aggregate_owned(&typed(
            IrExprKind::Construct {
                name: "P".into(),
                args: vec![],
                eval_order: vec![],
            },
            struct_ty.clone()
        )));
        assert!(aggregate_owned(&typed(
            IrExprKind::ConstructVariant {
                enum_name: "E".into(),
                variant: "A".into(),
                tag: 0,
                args: vec![],
            },
            enum_ty.clone()
        )));

        // A binding, field, call, or mismatched kind may alias a reachable
        // value or is not a direct allocation.
        assert!(!aggregate_owned(&typed(
            IrExprKind::Var("p".into()),
            struct_ty.clone()
        )));
        assert!(!aggregate_owned(&typed(
            IrExprKind::Call {
                name: "make".into(),
                args: vec![],
            },
            struct_ty
        )));
        assert!(!aggregate_owned(&typed(
            IrExprKind::Tuple(vec![]),
            enum_ty.clone()
        )));
        assert!(!aggregate_owned(&typed(
            IrExprKind::Tuple(vec![]),
            IrType::Int
        )));
        assert!(!aggregate_owned(&typed(
            IrExprKind::ConstructVariant {
                enum_name: "E".into(),
                variant: "A".into(),
                tag: 0,
                args: vec![],
            },
            tuple_ty
        )));
    }

    #[test]
    fn verifier_accepts_fresh_rejects_otherwise() {
        assert!(verify_reclamation(&expr(IrExprKind::Int(1))).is_ok());
        assert!(verify_reclamation(&expr(IrExprKind::List(vec![]))).is_ok());
        assert_eq!(
            verify_reclamation(&expr(IrExprKind::Var("x".into()))),
            Err(ReclamationRejected {
                ownership: Ownership::Aliased
            })
        );
        assert_eq!(
            verify_reclamation(&str_expr(vec![IrStrPart::Text("x".into())])),
            Err(ReclamationRejected {
                ownership: Ownership::Borrowed
            })
        );
        assert_eq!(
            verify_reclamation(&expr(IrExprKind::Call {
                name: "f".into(),
                args: vec![]
            })),
            Err(ReclamationRejected {
                ownership: Ownership::MayEscape
            })
        );
    }
}
