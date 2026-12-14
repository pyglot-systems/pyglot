//! Grammar-source instantiation of the shared position-component stage.
//!
//! The position algebra ([`crate::component`]) is domain-neutral: it derives
//! nullable/FIRST/LAST/FOLLOW with ordered source causes over authored
//! occurrence identities and never looks inside a leaf. What the grammar domain
//! contributes is the instantiation: spans are grammar-source spans, and the
//! position labels are terminal-or-call identities ([`super::candidate::PositionSymbol`]).
//!
//! A grammar reference stays an atomic position even when its resolved callee
//! is language-nullable: recursive call/return nullability belongs to parser
//! analysis, not to the caller's authored position algebra. Counted repetition
//! does not occur in grammar source (the textual grammar parser has no count
//! syntax), so the algebra's counted-repetition refusal is unreachable here and
//! is mapped as a typed construction failure rather than a panic.

use super::span::Span;

/// Grammar-source instantiation of the shared structural position relations.
pub(super) type PositionRelations = crate::component::PositionRelations<Span>;
/// Grammar-source instantiation of the shared relation causes.
pub(crate) type RelationCause = crate::component::RelationCause<Span>;
