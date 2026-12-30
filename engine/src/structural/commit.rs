//! A structural commit: one object and the drawing-only pieces that belong to
//! it, committed together in one undo step (`CmdResult::CommitStructural`).
//!
//! The object's `TYREX_STRUCT` record is already on the object. The app
//! commits the object first, takes its handle, then writes each piece's
//! `Piece` record with that handle as parent and links each hatch piece to the
//! object. A replaced object (Convert) keeps its handle when it keeps its kind.

use codec::{EntityType, Handle};

use super::PieceKind;

/// One structural object and its pieces.
pub struct StructuralCommit {
    /// The object as it is to be drawn, carrying its own record.
    pub object: EntityType,
    /// The existing entity this object takes the place of (Convert). An object
    /// of the same kind keeps its handle; one of another kind is added under a
    /// new handle and the original is erased, as TRIM replaces entities. `None`
    /// adds a new object.
    pub replaces: Option<Handle>,
    /// The drawing-only pieces of the object, each with its part kind. A hatch
    /// piece is made associative to the object. A slab's rib hatch is associative
    /// to the solid band that comes just before it, so the pieces of a slab over
    /// several bays are listed bay by bay: band, ribs, band, ribs.
    pub pieces: Vec<(PieceKind, EntityType)>,
}
