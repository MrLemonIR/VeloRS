//! Entity obstruction against a voxel shape, for block placement. Entity
//! storage and lifecycle supply the immutable candidate snapshots here.
//!
//! Placement semantics (vanilla `CollisionContext.placement(player)` +
//! `Level.isUnobstructed(state, pos, context)`, harmonized to Bedrock):
//! NO entity is excluded from the query — not the placer, not a fellow
//! passenger of the placer's vehicle, not the vehicle itself. A block
//! whose collision shape overlaps any of them is refused, which is what
//! stops a player placing a block inside their own hitbox and suffocating.
//! (The movement-collision query is the one that excludes the moving
//! entity; reusing that exclusion here was the self-placement bug.)
//!
//! Wiring: [`EntityIdentity`] is used across collision/movement/ray and
//! gameplay/client crates. The obstruction query ([`is_unobstructed`] with
//! [`ObstructionEntity`]/[`EntityObstructionWorld`]/[`bedrock_blocks_building`])
//! has a production caller in the root server's placement path
//! (`placement_unobstructed`), so that surface stays `pub`;
//! [`shape_meets_box`] has no external caller and stays crate-private. The
//! separate `Level::is_unobstructed` stub (`level/mod.rs`, always `true`,
//! called from `level/place.rs` and `level/feature_world.rs`) still needs
//! its integrator to route through this query and delete the stub.
use velors_core::geometry::{Aabb, ShapeError, ShapeOp, Vec3, VoxelShape, COLLISION_EPSILON};

/// Object identity within the caller's entity snapshot, including its generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntityIdentity(pub u64);
#[derive(Clone, Copy, Debug)]
pub struct ObstructionEntity {
    pub identity: EntityIdentity,
    pub bounds: Aabb,
    pub removed: bool,
    pub spectator: bool,
    pub blocks_building: bool,
}
/// Velors `Entity.blocksBuilding`, harmonized to Bedrock entity short
/// names. Living entities and vehicles block building; so do the
/// non-living entities whose Velors constructors set `blocksBuilding`
/// (armor stands, primed TNT, falling blocks and end crystals). The
/// ender dragon is named too: it is living, but the caller's mob
/// table has no entry for it, so its `living` flag arrives `false`
/// and it would otherwise not block building at all. The Bedrock
/// `villager_v2`/`zombie_villager_v2` ids are named for the same
/// reason: they are the live Bedrock villager actors, but the
/// caller's mob table is keyed by the v1 names, so a v2 actor
/// arrives with `living == false`. Likewise `tropicalfish` and
/// `zombie_pigman` are the Bedrock actor ids for the living mobs
/// the table keys as `tropical_fish`/`zombified_piglin`, so they
/// too arrive with `living == false`. Likewise `player`,
/// `npc` and `agent` are living Bedrock actors with no
/// mob-table entry at all, so they too arrive with
/// `living == false`. Items,
/// projectiles, paintings, frames and other generic actors do not.
pub fn bedrock_blocks_building(short: &str, living: bool, vehicle: bool) -> bool {
    // Accept the full Bedrock identifier as well as the short name; a
    // namespaced non-living blocker must not silently stop blocking.
    // The Bedrock boat/minecart ids are named here for the same reason:
    // their Velors constructors (`AbstractBoat`/`AbstractMinecart`) set
    // `blocksBuilding`, so a namespaced id must still block even when the
    // caller's bare-short-name vehicle check did not recognize it. The
    // Velors per-wood boat ids and the furnace/spawner minecarts are
    // `AbstractBoat`/`AbstractMinecart` subclasses too, so they block by
    // name as well; bamboo is a raft, never a boat, and no other wood
    // is a raft. The `vehicle` flag still covers caller-classified
    // vehicles beyond these vanilla ids.
    // The common living/vehicle case needs no name inspection at all.
    if living || vehicle {
        return true;
    }
    let short = short.strip_prefix("minecraft:").unwrap_or(short);
    matches!(
        short,
        "armor_stand"
            | "ender_dragon"
            | "villager_v2"
            | "zombie_villager_v2"
            | "tropicalfish"
            | "zombie_pigman"
            | "player"
            | "npc"
            | "agent"
            | "tnt"
            | "falling_block"
            | "end_crystal"
            | "ender_crystal"
            | "boat"
            | "chest_boat"
            | "oak_boat"
            | "oak_chest_boat"
            | "spruce_boat"
            | "spruce_chest_boat"
            | "birch_boat"
            | "birch_chest_boat"
            | "jungle_boat"
            | "jungle_chest_boat"
            | "acacia_boat"
            | "acacia_chest_boat"
            | "dark_oak_boat"
            | "dark_oak_chest_boat"
            | "mangrove_boat"
            | "mangrove_chest_boat"
            | "cherry_boat"
            | "cherry_chest_boat"
            | "pale_oak_boat"
            | "pale_oak_chest_boat"
            | "bamboo_raft"
            | "bamboo_chest_raft"
            | "minecart"
            | "chest_minecart"
            | "hopper_minecart"
            | "tnt_minecart"
            | "command_block_minecart"
            | "furnace_minecart"
            | "spawner_minecart"
    )
}

pub trait EntityObstructionWorld {
    type Error;
    /// Preserve native query order. Implementations may return a broad-phase
    /// superset: spectator and exact AABB filters are enforced below. The
    /// placer is part of the candidate set like every other entity —
    /// placement excludes nobody (see the module doc).
    fn obstruction_candidates(
        &mut self,
        bounds: Aabb,
    ) -> Result<Vec<ObstructionEntity>, Self::Error>;
}
// PartialEq/Eq are load-bearing: callers and tests compare
// `Result<bool, ObstructionError<E>>` directly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObstructionError<E> {
    World(E),
    Shape(ShapeError),
}
impl<E: std::fmt::Display> std::fmt::Display for ObstructionError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::World(e) => e.fmt(f),
            Self::Shape(e) => e.fmt(f),
        }
    }
}
impl<E: std::error::Error + 'static> std::error::Error for ObstructionError<E> {}

/// Whether `shape` overlaps `bounds`
/// (`Shapes.joinIsNotEmpty(shape, Shapes.create(bounds), BooleanOp.AND)`).
/// Returns `Err(ShapeError)` when the merged grid exceeds the shape size limit.
pub(crate) fn shape_meets_box(shape: &VoxelShape, bounds: Aabb) -> Result<bool, ShapeError> {
    let Some(shape_bounds) = shape.bounds() else {
        return Ok(false);
    };
    if !bounds.intersects(shape_bounds) {
        return Ok(false);
    }
    // The shape's boxes are its exact decomposition, so a candidate
    // meeting none of them cannot meet the shape: answer without
    // building the candidate shape or merging grids. This also
    // keeps a candidate in the empty part of a complex shape from
    // erroring on the merged-grid limit (which the placement caller
    // reads as obstructed). The probe is inflated by the collision
    // epsilon because `from_box` may snap a near-grid candidate
    // edge outward by just under that much; anything the snap
    // could reach still falls through to the exact join below.
    let probe = bounds.inflate(Vec3::new(
        COLLISION_EPSILON,
        COLLISION_EPSILON,
        COLLISION_EPSILON,
    ));
    if !shape.boxes().iter().any(|b| probe.intersects(*b)) {
        return Ok(false);
    }
    let other = VoxelShape::from_box(bounds)?;
    shape.join_is_not_empty(&other, ShapeOp::AND)
}

/// Whether a block with collision `shape` may be placed: no
/// building-blocking entity's AABB shares volume with the shape.
/// Touching a face is not sharing volume, so jump-placing under
/// your feet and placing flush against your hitbox edge stay legal,
/// exactly as vanilla's strict AABB intersection answers.
pub fn is_unobstructed<W: EntityObstructionWorld>(
    world: &mut W,
    shape: &VoxelShape,
) -> Result<bool, ObstructionError<W::Error>> {
    let Some(bounds) = shape.bounds() else {
        return Ok(true);
    };
    let candidates = world
        .obstruction_candidates(bounds)
        .map_err(ObstructionError::World)?;
    for entity in candidates {
        // Cheap flag filters first, so broad-phase extras (items,
        // spectators) never pay for the AABB test. Nobody is
        // excluded by identity: the placer obstructs their own
        // placement like any other entity.
        if entity.spectator || entity.removed || !entity.blocks_building {
            continue;
        }
        // `shape_meets_box` performs the bounds-intersection test
        // itself, so repeating `entity.bounds.intersects(bounds)`
        // here would only duplicate it per surviving candidate.
        if shape_meets_box(shape, entity.bounds).map_err(ObstructionError::Shape)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use velors_core::geometry::Vec3;

    #[test]
    fn bedrock_blocks_building_covers_velors_non_living_blockers() {
        for short in [
            "armor_stand",
            // Living, but the caller's mob table has no dragon
            // entry, so it arrives with `living == false`.
            "ender_dragon",
            "tnt",
            "falling_block",
            "end_crystal",
            "ender_crystal",
        ] {
            assert!(bedrock_blocks_building(short, false, false), "{short}");
        }
        assert!(bedrock_blocks_building("zombie", true, false));
        assert!(bedrock_blocks_building("boat", false, true));
        // Living/vehicle classification wins regardless of name, even
        // for ids that never block by name alone.
        assert!(bedrock_blocks_building("minecraft:item", true, false));
        assert!(bedrock_blocks_building("item", false, true));
        for short in ["item", "arrow", "painting", "item_frame", "xp_orb"] {
            assert!(!bedrock_blocks_building(short, false, false), "{short}");
        }
        // Full Bedrock identifiers classify like their short names.
        assert!(bedrock_blocks_building("minecraft:tnt", false, false));
        assert!(bedrock_blocks_building(
            "minecraft:ender_crystal",
            false,
            false
        ));
        assert!(!bedrock_blocks_building("minecraft:item", false, false));
        // Bedrock boat/minecart ids block by name too: a namespaced id
        // must not silently stop blocking when the caller's vehicle
        // check only recognized the bare short name.
        for short in [
            "boat",
            "chest_boat",
            "minecart",
            "chest_minecart",
            "hopper_minecart",
            "tnt_minecart",
            "command_block_minecart",
            "minecraft:boat",
            "minecraft:chest_boat",
            "minecraft:minecart",
            "minecraft:tnt_minecart",
        ] {
            assert!(bedrock_blocks_building(short, false, false), "{short}");
        }
    }

    #[test]
    fn bedrock_villager_v2_ids_block_building_by_name() {
        // `villager_v2`/`zombie_villager_v2` are the live Bedrock
        // villager actors, but the caller's mob table is keyed by
        // the v1 names, so they arrive with `living == false` and
        // must still block building like any living entity.
        for short in [
            "villager_v2",
            "zombie_villager_v2",
            "minecraft:villager_v2",
            "minecraft:zombie_villager_v2",
        ] {
            assert!(bedrock_blocks_building(short, false, false), "{short}");
        }
        // No other versioned spelling is a vanilla actor id.
        for short in ["villager_v3", "zombie_villager_v3", "villager_v2_v2"] {
            assert!(!bedrock_blocks_building(short, false, false), "{short}");
        }
    }

    #[test]
    fn bedrock_actor_ids_keyed_differently_in_mob_table_block_building() {
        // `tropicalfish`/`zombie_pigman` are the Bedrock actor ids
        // (actor_identifiers) for the living mobs the caller's mob
        // table keys as `tropical_fish`/`zombified_piglin`, so they
        // arrive with `living == false` and must still block
        // building like any living entity.
        for short in [
            "tropicalfish",
            "zombie_pigman",
            "minecraft:tropicalfish",
            "minecraft:zombie_pigman",
        ] {
            assert!(bedrock_blocks_building(short, false, false), "{short}");
        }
        // Near-miss spellings are not Bedrock actor ids.
        for short in ["tropicalfish_v2", "zombie_pigmen", "pigman"] {
            assert!(!bedrock_blocks_building(short, false, false), "{short}");
        }
    }

    #[test]
    fn bedrock_living_actors_without_mob_table_entries_block_building() {
        // `player`/`npc`/`agent` are living Bedrock actors
        // (actor_identifiers) with no entry in the caller's mob
        // table, so they arrive with `living == false` and must
        // still block building like any living entity; otherwise
        // a block could be placed inside a summoned NPC/agent.
        for short in [
            "player",
            "npc",
            "agent",
            "minecraft:player",
            "minecraft:npc",
            "minecraft:agent",
        ] {
            assert!(bedrock_blocks_building(short, false, false), "{short}");
        }
        // Near-miss spellings are not Bedrock actor ids.
        for short in ["players", "npc_v2", "agents"] {
            assert!(!bedrock_blocks_building(short, false, false), "{short}");
        }
    }

    #[test]
    fn velors_boat_and_minecart_variant_ids_block_building_by_name() {
        // Every Velors `AbstractBoat`/`AbstractMinecart` subclass id
        // blocks even when the caller's vehicle check only recognized
        // the generic Bedrock `boat`/`minecart` names.
        for short in [
            "oak_boat",
            "oak_chest_boat",
            "spruce_boat",
            "spruce_chest_boat",
            "birch_boat",
            "birch_chest_boat",
            "jungle_boat",
            "jungle_chest_boat",
            "acacia_boat",
            "acacia_chest_boat",
            "dark_oak_boat",
            "dark_oak_chest_boat",
            "mangrove_boat",
            "mangrove_chest_boat",
            "cherry_boat",
            "cherry_chest_boat",
            "pale_oak_boat",
            "pale_oak_chest_boat",
            "bamboo_raft",
            "bamboo_chest_raft",
            "furnace_minecart",
            "spawner_minecart",
            "minecraft:oak_chest_boat",
            "minecraft:bamboo_raft",
            "minecraft:furnace_minecart",
        ] {
            assert!(bedrock_blocks_building(short, false, false), "{short}");
        }
        // Invented spellings are not vanilla boat/raft ids: bamboo has
        // no boat form, no other wood is a raft, and an unknown wood
        // or doubled marker does not become a blocker by suffix.
        for short in [
            "bamboo_boat",
            "bamboo_chest_boat",
            "oak_raft",
            "oak_chest_raft",
            "foo_boat",
            "boat_boat",
        ] {
            assert!(!bedrock_blocks_building(short, false, false), "{short}");
        }
    }

    #[test]
    fn shape_meets_box_tests_exact_shape_overlap() {
        let lower_slab = VoxelShape::from_box(Aabb::new(
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.5, 1.0),
        ))
        .unwrap();
        let above = Aabb::new(Vec3::new(0.2, 0.5, 0.2), Vec3::new(0.8, 1.8, 0.8));
        let inside = Aabb::new(Vec3::new(0.2, 0.4, 0.2), Vec3::new(0.8, 1.8, 0.8));
        assert_eq!(shape_meets_box(&lower_slab, above), Ok(false));
        assert_eq!(shape_meets_box(&lower_slab, inside), Ok(true));
        assert_eq!(shape_meets_box(&VoxelShape::empty(), inside), Ok(false));
    }

    struct Candidates(Vec<ObstructionEntity>);

    impl EntityObstructionWorld for Candidates {
        type Error = std::convert::Infallible;

        fn obstruction_candidates(
            &mut self,
            _bounds: Aabb,
        ) -> Result<Vec<ObstructionEntity>, Self::Error> {
            Ok(self.0.clone())
        }
    }

    fn entity(id: u64) -> ObstructionEntity {
        ObstructionEntity {
            identity: EntityIdentity(id),
            bounds: Aabb::new(
                Vec3::new(0.2, 0.0, 0.2),
                Vec3::new(0.8, 1.8, 0.8),
            ),
            removed: false,
            spectator: false,
            blocks_building: true,
        }
    }

    #[test]
    fn placement_excludes_nobody_not_even_the_placer() {
        // Regression (self-placement suffocation): the placer
        // standing in the target cell obstructs their own block,
        // exactly like another player or a mob there. The old
        // query excluded the placer and their vehicle's other
        // passengers, so the block landed inside the placer.
        let shape = VoxelShape::block();
        let placer = entity(1);
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![placer]), &shape),
            Ok(false)
        );
        // A fellow passenger / the vehicle itself is just another
        // candidate: it obstructs too.
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![entity(6)]), &shape),
            Ok(false)
        );

        // Spectators, removed entities and entities that do not
        // block building (items, projectiles, paintings) never
        // obstruct placement.
        let mut spectator = entity(3);
        spectator.spectator = true;
        let mut removed = entity(4);
        removed.removed = true;
        let mut non_blocking = entity(5);
        non_blocking.blocks_building = false;
        assert_eq!(
            is_unobstructed(
                &mut Candidates(vec![spectator, removed, non_blocking]),
                &shape,
            ),
            Ok(true)
        );
        // A no-collision block (torch, rail, one snow layer, ...)
        // has an empty shape and places even inside the placer.
        assert_eq!(
            is_unobstructed(
                &mut Candidates(vec![placer]),
                &VoxelShape::empty(),
            ),
            Ok(true)
        );
    }

    #[test]
    fn jump_place_and_flush_edge_do_not_obstruct() {
        let shape = VoxelShape::block();
        // Returned by a broad-phase superset but outside the shape bounds.
        let mut outside = entity(2);
        outside.bounds = Aabb::new(Vec3::new(2.0, 0.0, 2.0), Vec3::new(2.8, 1.8, 2.8));
        // Flush against the block's side face (hitbox edge exactly
        // on the cell boundary): zero-volume overlap, no obstruction.
        let mut touching = entity(3);
        touching.bounds = Aabb::new(Vec3::new(1.0, 0.0, 0.2), Vec3::new(1.6, 1.8, 0.8));
        // Jump-place: feet exactly on the placed block's top face.
        let mut jumped = entity(4);
        jumped.bounds = Aabb::new(Vec3::new(0.2, 1.0, 0.2), Vec3::new(0.8, 2.8, 0.8));
        assert_eq!(
            is_unobstructed(
                &mut Candidates(vec![outside, touching, jumped]),
                &shape,
            ),
            Ok(true)
        );
        // A hair inside the edge, or feet a hair below the top
        // face mid-jump, still shares volume and obstructs.
        let mut edge_overlap = entity(5);
        edge_overlap.bounds =
            Aabb::new(Vec3::new(0.99, 0.0, 0.2), Vec3::new(1.59, 1.8, 0.8));
        let mut low_jump = entity(6);
        low_jump.bounds =
            Aabb::new(Vec3::new(0.2, 0.99, 0.2), Vec3::new(0.8, 2.79, 0.8));
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![edge_overlap]), &shape),
            Ok(false)
        );
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![low_jump]), &shape),
            Ok(false)
        );
    }

    #[test]
    fn partial_shape_obstructs_only_where_its_boxes_are() {
        // Bottom slab in the feet cell: the placer's legs share
        // volume with the slab box, so it is refused; standing on
        // top of that slab (feet at its top face) it places.
        let bottom_slab = VoxelShape::from_box(Aabb::new(
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.5, 1.0),
        ))
        .unwrap();
        let in_cell = entity(1);
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![in_cell]), &bottom_slab),
            Ok(false)
        );
        let mut on_slab = entity(2);
        on_slab.bounds =
            Aabb::new(Vec3::new(0.2, 0.5, 0.2), Vec3::new(0.8, 2.3, 0.8));
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![on_slab]), &bottom_slab),
            Ok(true)
        );
        // Top slab in the head cell of a player standing in the
        // cell below it: shape y 1.5..2.0 against a 1.8-tall
        // hitbox shares volume; a sneaking (1.5) hitbox only
        // touches it.
        let top_slab = VoxelShape::from_box(Aabb::new(
            Vec3::new(0.0, 1.5, 0.0),
            Vec3::new(1.0, 2.0, 1.0),
        ))
        .unwrap();
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![in_cell]), &top_slab),
            Ok(false)
        );
        let mut sneaking = entity(3);
        sneaking.bounds =
            Aabb::new(Vec3::new(0.2, 0.0, 0.2), Vec3::new(0.8, 1.5, 0.8));
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![sneaking]), &top_slab),
            Ok(true)
        );
    }

    struct Failing;

    impl EntityObstructionWorld for Failing {
        type Error = &'static str;

        fn obstruction_candidates(
            &mut self,
            _bounds: Aabb,
        ) -> Result<Vec<ObstructionEntity>, Self::Error> {
            Err("snapshot unavailable")
        }
    }

    #[test]
    fn world_errors_propagate_and_empty_shape_short_circuits() {
        let shape = VoxelShape::block();
        // A failed snapshot is an error, never silently "unobstructed".
        assert_eq!(
            is_unobstructed(&mut Failing, &shape),
            Err(ObstructionError::World("snapshot unavailable"))
        );
        // An empty shape short-circuits before querying the world at all.
        assert_eq!(
            is_unobstructed(&mut Failing, &VoxelShape::empty()),
            Ok(true)
        );
    }

    #[test]
    fn unobstructed_filters_run_before_the_exact_shape_join() {
        // Same grid shape whose exact join exceeds the size limit
        // (see the test below): a candidate that reaches the join
        // errors, so `Ok(true)` proves filtered candidates never do,
        // even when their bounds overlap the shape exactly.
        let axis: Vec<f64> = (0..=1024).map(|i| f64::from(i) / 1024.0).collect();
        let mut occupied = vec![false; 1024 * 1024];
        occupied[0] = true;
        occupied[1024 * 1024 - 1] = true;
        let shape =
            VoxelShape::from_grid([axis.clone(), axis, vec![0.0, 1.0]], &occupied).unwrap();

        let mut blocker = entity(2);
        blocker.bounds = Aabb::new(Vec3::new(0.0, 0.0, 0.25), Vec3::new(1.0, 1.0, 0.75));
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![blocker]), &shape),
            Err(ObstructionError::Shape(ShapeError::TooLarge))
        );

        let mut non_blocking = entity(3);
        non_blocking.bounds = blocker.bounds;
        non_blocking.blocks_building = false;
        let mut spectator = entity(4);
        spectator.bounds = blocker.bounds;
        spectator.spectator = true;
        let mut removed = entity(5);
        removed.bounds = blocker.bounds;
        removed.removed = true;
        // A real blocker, but outside the shape bounds: the
        // intersection test inside `shape_meets_box` rejects it
        // before the join, so it cannot error either.
        let mut outside = entity(6);
        outside.bounds = Aabb::new(Vec3::new(2.0, 0.0, 2.0), Vec3::new(3.0, 1.0, 3.0));
        assert_eq!(
            is_unobstructed(
                &mut Candidates(vec![non_blocking, spectator, removed, outside]),
                &shape,
            ),
            Ok(true)
        );
    }

    #[test]
    fn a_blocker_whose_join_exceeds_the_grid_limit_is_an_error_not_clear() {
        let axis: Vec<f64> = (0..=1024).map(|i| f64::from(i) / 1024.0).collect();
        let mut occupied = vec![false; 1024 * 1024];
        occupied[0] = true;
        occupied[1024 * 1024 - 1] = true;
        let shape = VoxelShape::from_grid([axis.clone(), axis, vec![0.0, 1.0]], &occupied).unwrap();
        let err = shape_meets_box(
            &shape,
            Aabb::new(Vec3::new(0.0, 0.0, 0.25), Vec3::new(1.0, 1.0, 0.75)),
        );
        assert_eq!(err, Err(ShapeError::TooLarge));
    }

    #[test]
    fn a_blocker_in_the_empty_part_of_a_complex_shape_is_clear_not_an_error() {
        // Same over-limit grid shape as above (occupied corner
        // cells only), but the candidate sits in its empty middle:
        // it meets the shape bounds yet no occupied box, so it is
        // clear, not a merged-grid error the caller would read as
        // obstructed.
        let axis: Vec<f64> = (0..=1024).map(|i| f64::from(i) / 1024.0).collect();
        let mut occupied = vec![false; 1024 * 1024];
        occupied[0] = true;
        occupied[1024 * 1024 - 1] = true;
        let shape = VoxelShape::from_grid([axis.clone(), axis, vec![0.0, 1.0]], &occupied).unwrap();
        let middle = Aabb::new(Vec3::new(0.25, 0.25, 0.25), Vec3::new(0.75, 0.75, 0.75));
        assert_eq!(shape_meets_box(&shape, middle), Ok(false));
        let mut blocker = entity(2);
        blocker.bounds = middle;
        assert_eq!(
            is_unobstructed(&mut Candidates(vec![blocker]), &shape),
            Ok(true)
        );
    }
}
