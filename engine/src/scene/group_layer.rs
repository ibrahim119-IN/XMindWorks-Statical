// Auto-split from scene/mod.rs. Groups: the GROUP dictionary, the group
// objects, and the persistent reactor each member keeps on the groups it is in.
use super::*;

pub(super) struct GroupExpansionCache {
    epoch: u64,
    groups: Vec<Vec<Handle>>,
    memberships: HashMap<Handle, Vec<usize>>,
}

/// A group about to be created. `name: None` makes an unnamed group, named
/// `*A1`, `*A2`, ... as AutoCAD names it.
pub struct NewGroup {
    pub name: Option<String>,
    pub description: String,
    pub selectable: bool,
    pub handles: Vec<Handle>,
}

/// Why a group name cannot be used. The command line turns it into the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupNameError {
    /// The name is empty.
    Empty,
    /// The name starts with `*`, which AutoCAD reserves for unnamed groups.
    ReservedStar(String),
    /// Another group already has the name (ignoring case).
    InUse(String),
}

/// Grip ids from this value up are a group's centre grip: `id -
/// GROUP_CENTRE_GRIP_BASE` indexes the group's members in the tab's list of
/// group grip members. No entity grip id reaches this range.
pub const GROUP_CENTRE_GRIP_BASE: usize = 1 << 40;

/// Whether grip id `id` is a group centre grip (see [`GROUP_CENTRE_GRIP_BASE`]).
pub fn is_group_centre_grip(id: usize) -> bool {
    id >= GROUP_CENTRE_GRIP_BASE
}

/// Why a group operation was refused. A refused operation changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupError {
    Name(GroupNameError),
    /// No object to put in the group exists in the drawing.
    NoObjects,
    /// The group named by the handle is not in the drawing.
    NoSuchGroup,
}

/// AutoCAD's rules for a group name, over the names already in use: not
/// empty, not starting with `*` (reserved for unnamed groups), and not the
/// name of another group, ignoring case. The scene and the group commands
/// check names through this one function.
pub fn check_group_name_against<'a>(
    name: &str,
    mut existing: impl Iterator<Item = &'a str>,
) -> Result<(), GroupNameError> {
    if name.is_empty() {
        return Err(GroupNameError::Empty);
    }
    if name.starts_with('*') {
        return Err(GroupNameError::ReservedStar(name.to_string()));
    }
    match existing.find(|used| used.eq_ignore_ascii_case(name)) {
        Some(used) => Err(GroupNameError::InUse(used.to_string())),
        None => Ok(()),
    }
}

impl Scene {
    // ── Group helpers ──────────────────────────────────────────────────────

    pub fn groups(&self) -> impl Iterator<Item = &codec::objects::Group> {
        self.document.objects.values().filter_map(|obj| match obj {
            ObjectType::Group(g) => Some(g),
            _ => None,
        })
    }

    /// The group named `name`. AutoCAD group names ignore case.
    pub fn group_named(&self, name: &str) -> Option<&codec::objects::Group> {
        self.groups().find(|group| group.name.eq_ignore_ascii_case(name))
    }

    /// Returns the names of all groups that contain `handle`.
    pub fn group_names_for_entity(&self, handle: Handle) -> Vec<String> {
        self.groups()
            .filter(|g| g.contains(handle))
            .map(|g| g.name.clone())
            .collect()
    }

    /// The first `*A<n>` name that no group uses: the name of an unnamed group.
    pub fn next_unnamed_group_name(&self) -> String {
        (1usize..)
            .map(|n| format!("*A{n}"))
            .find(|name| self.group_named(name).is_none())
            .unwrap_or_else(|| "*A".to_string())
    }

    /// Checks a name typed for a group, ignoring `except` (a group renamed to
    /// its own name keeps it). Empty and `*` names are refused, and so is a
    /// name another group uses.
    pub fn check_group_name(
        &self,
        name: &str,
        except: Option<Handle>,
    ) -> Result<(), GroupNameError> {
        check_group_name_against(
            name,
            self.groups()
                .filter(|group| Some(group.handle) != except)
                .map(|group| group.name.as_str()),
        )
    }

    /// Whether group selection is on: PICKSTYLE bit 1 (value 1 or 3).
    pub fn group_selection_on(&self) -> bool {
        self.document.header.pick_style & 1 != 0
    }

    /// The boxes of the selected groups the renderer draws (GROUPDISPLAYMODE 2),
    /// a transient overlay that is not part of the document.
    pub fn set_group_box_wires(&mut self, wires: Vec<WireModel>) {
        self.group_box_wires = wires;
    }

    /// Whether associative hatch selection is on: PICKSTYLE bit 2 (value 2 or 3).
    pub fn associative_hatch_selection_on(&self) -> bool {
        self.document.header.pick_style & 2 != 0
    }

    /// Creates a named group with no description, selectable, as the older
    /// callers expect. Refuses a name already in use, changing nothing.
    pub fn create_group(&mut self, name: String, handles: Vec<Handle>) -> Result<Handle, GroupError> {
        self.insert_group(NewGroup {
            name: Some(name),
            description: String::new(),
            selectable: true,
            handles,
        })
    }

    /// Creates a group from `spec`. Members are the objects of `spec.handles`
    /// that exist in the drawing (each once); each keeps the group as a
    /// persistent reactor. Refuses a name already in use, or no members.
    pub fn insert_group(&mut self, spec: NewGroup) -> Result<Handle, GroupError> {
        let members = self.existing_members(&spec.handles);
        if members.is_empty() {
            return Err(GroupError::NoObjects);
        }
        let name = match spec.name.as_deref() {
            Some(name) => {
                self.check_group_name(name, None).map_err(GroupError::Name)?;
                name.to_string()
            }
            None => self.next_unnamed_group_name(),
        };
        let dict = self.document.header.acad_group_dict_handle;
        let gh = self.document.allocate_handle();
        self.record_group_undo(&[gh], &members);
        let mut group = codec::objects::Group::new(name.clone());
        group.handle = gh;
        group.owner = dict;
        group.unnamed = spec.name.is_none();
        group.description = spec.description;
        group.selectable = spec.selectable;
        group.add_entities(members.iter().copied());
        self.document.objects.insert(gh, ObjectType::Group(group));
        self.add_group_dictionary_entry(&name, gh);
        self.set_member_reactors(gh, &members, true);
        Ok(gh)
    }

    /// Recreate every *live* group whose full membership was copied.
    ///
    /// Partial group copies intentionally remain ungrouped: copying one member
    /// out of a group should not create a new one-member fragment. When the
    /// whole source group is in `handle_map`, the copies form a new unnamed
    /// group, as AutoCAD makes it, and the source keeps its name.
    ///
    /// The in-drawing COPY / ARRAY path: the source groups still live in this
    /// document, so gather them here and hand them to [`Scene::recreate_groups`].
    /// The clipboard paste path snapshots its groups instead (they may come from
    /// another drawing) and calls `recreate_groups` directly — one shared body
    /// so all copy routes preserve groups identically.
    pub fn copy_complete_groups(
        &mut self,
        handle_map: &rustc_hash::FxHashMap<Handle, Handle>,
    ) -> usize {
        if handle_map.is_empty() {
            return 0;
        }
        let sources: Vec<_> = self
            .document
            .objects
            .values()
            .filter_map(|obj| match obj {
                ObjectType::Group(g)
                    if !g.entities.is_empty()
                        && g.entities.iter().all(|h| handle_map.contains_key(h)) =>
                {
                    Some(g.clone())
                }
                _ => None,
            })
            .collect();
        self.recreate_groups(sources, handle_map)
    }

    /// Recreate each group in `sources` in this document, remapping its member
    /// handles through `handle_map` (source → new). Each recreated group is an
    /// unnamed group of its own (`*A<n>`) with the source's description and
    /// selectable flag. Members absent from the map are dropped; a group left
    /// with no members is skipped.
    ///
    /// Shared by the in-drawing COPY/ARRAY path ([`Scene::copy_complete_groups`],
    /// live source groups) and the clipboard paste path (groups snapshotted into
    /// the clipboard at copy time), so a fully-copied group stays grouped whether
    /// the copy lands in the same drawing or a different file.
    pub fn recreate_groups(
        &mut self,
        sources: Vec<codec::objects::Group>,
        handle_map: &rustc_hash::FxHashMap<Handle, Handle>,
    ) -> usize {
        let group_dict_handle = self.document.header.acad_group_dict_handle;
        let mut copied = 0;
        for source in sources {
            let entities: Vec<Handle> = source
                .entities
                .iter()
                .filter_map(|h| handle_map.get(h).copied())
                .collect();
            if entities.is_empty() {
                continue;
            }
            let name = self.next_unnamed_group_name();
            let gh = self.document.allocate_handle();
            // The copies themselves are new objects the copy command already
            // recorded as added, so only the group objects are recorded here.
            self.record_group_objects(&[gh]);
            let mut group = codec::objects::Group::new(name.clone());
            group.handle = gh;
            group.owner = group_dict_handle;
            group.unnamed = true;
            group.description = source.description.clone();
            group.selectable = source.selectable;
            group.add_entities(entities.iter().copied());
            self.document.objects.insert(gh, ObjectType::Group(group));
            self.add_group_dictionary_entry(&name, gh);
            self.set_member_reactors(gh, &entities, true);
            copied += 1;
        }
        copied
    }

    /// Adds the objects to group `gh`. Returns how many were not members already.
    pub fn group_add_members(&mut self, gh: Handle, handles: &[Handle]) -> usize {
        let current: HashSet<Handle> = match self.document.objects.get(&gh) {
            Some(ObjectType::Group(group)) => group.entities.iter().copied().collect(),
            _ => return 0,
        };
        let added: Vec<Handle> = self
            .existing_members(handles)
            .into_iter()
            .filter(|h| !current.contains(h))
            .collect();
        if added.is_empty() {
            return 0;
        }
        self.record_group_undo(&[gh], &added);
        if let Some(ObjectType::Group(group)) = self.document.objects.get_mut(&gh) {
            group.add_entities(added.iter().copied());
        }
        self.set_member_reactors(gh, &added, true);
        added.len()
    }

    /// Takes the objects out of group `gh`. Returns how many were members.
    /// A group left with no members stays, as AutoCAD keeps it.
    pub fn group_remove_members(&mut self, gh: Handle, handles: &[Handle]) -> usize {
        let members: HashSet<Handle> = match self.document.objects.get(&gh) {
            Some(ObjectType::Group(group)) => group.entities.iter().copied().collect(),
            _ => return 0,
        };
        let removed: Vec<Handle> = self
            .existing_members(handles)
            .into_iter()
            .filter(|h| members.contains(h))
            .collect();
        if removed.is_empty() {
            return 0;
        }
        self.record_group_undo(&[gh], &removed);
        if let Some(ObjectType::Group(group)) = self.document.objects.get_mut(&gh) {
            for handle in &removed {
                group.remove_entity(*handle);
            }
        }
        self.set_member_reactors(gh, &removed, false);
        removed.len()
    }

    /// Renames group `gh`. A name in use by another group is refused and the
    /// group keeps its name. Renaming an unnamed group makes it named.
    pub fn group_rename(&mut self, gh: Handle, new_name: &str) -> Result<(), GroupError> {
        if !matches!(self.document.objects.get(&gh), Some(ObjectType::Group(_))) {
            return Err(GroupError::NoSuchGroup);
        }
        self.check_group_name(new_name, Some(gh))
            .map_err(GroupError::Name)?;
        self.record_group_undo(&[gh], &[]);
        self.remove_group_dictionary_entry(gh);
        if let Some(ObjectType::Group(group)) = self.document.objects.get_mut(&gh) {
            group.name = new_name.to_string();
            group.unnamed = false;
        }
        self.add_group_dictionary_entry(new_name, gh);
        Ok(())
    }

    /// Sets whether group `gh` can be picked as one object.
    pub fn group_set_selectable(&mut self, gh: Handle, selectable: bool) -> Result<(), GroupError> {
        if !matches!(self.document.objects.get(&gh), Some(ObjectType::Group(_))) {
            return Err(GroupError::NoSuchGroup);
        }
        self.record_group_undo(&[gh], &[]);
        if let Some(ObjectType::Group(group)) = self.document.objects.get_mut(&gh) {
            group.selectable = selectable;
        }
        Ok(())
    }

    /// Reverses the member order of group `gh`.
    pub fn group_reverse_order(&mut self, gh: Handle) -> Result<(), GroupError> {
        if !matches!(self.document.objects.get(&gh), Some(ObjectType::Group(_))) {
            return Err(GroupError::NoSuchGroup);
        }
        self.record_group_undo(&[gh], &[]);
        if let Some(ObjectType::Group(group)) = self.document.objects.get_mut(&gh) {
            group.entities.reverse();
        }
        Ok(())
    }

    /// Moves the member at position `from` of group `gh` to position `to`.
    /// Returns false when either position is outside the group.
    pub fn group_move_member(&mut self, gh: Handle, from: usize, to: usize) -> bool {
        let len = match self.document.objects.get(&gh) {
            Some(ObjectType::Group(group)) => group.entities.len(),
            _ => return false,
        };
        if from >= len || to >= len {
            return false;
        }
        self.record_group_undo(&[gh], &[]);
        if let Some(ObjectType::Group(group)) = self.document.objects.get_mut(&gh) {
            let handle = group.entities.remove(from);
            group.entities.insert(to, handle);
        }
        true
    }

    /// Dissolves group `gh`; its objects stay. False when there is no such group.
    pub fn dissolve_group(&mut self, gh: Handle) -> bool {
        self.dissolve_groups(&[gh]) == 1
    }

    /// Dissolves all groups that contain any of the given handles.
    /// Returns the number of groups removed.
    pub fn delete_groups_containing(&mut self, handles: &[Handle]) -> usize {
        let groups: Vec<Handle> = self
            .groups()
            .filter(|g| handles.iter().any(|h| g.contains(*h)))
            .map(|g| g.handle)
            .collect();
        self.dissolve_groups(&groups)
    }

    /// Removes the groups `groups` and the reactors they left on their members.
    fn dissolve_groups(&mut self, groups: &[Handle]) -> usize {
        let owned: Vec<(Handle, Vec<Handle>)> = groups
            .iter()
            .filter_map(|gh| match self.document.objects.get(gh) {
                Some(ObjectType::Group(group)) => Some((*gh, group.entities.clone())),
                _ => None,
            })
            .collect();
        if owned.is_empty() {
            return 0;
        }
        let group_handles: Vec<Handle> = owned.iter().map(|(gh, _)| *gh).collect();
        let members: Vec<Handle> = owned.iter().flat_map(|(_, m)| m.iter().copied()).collect();
        self.record_group_undo(&group_handles, &members);
        for (gh, group_members) in &owned {
            self.remove_group_dictionary_entry(*gh);
            self.document.objects.remove(gh);
            self.set_member_reactors(*gh, group_members, false);
        }
        owned.len()
    }

    /// Return `handles` plus every member of a selectable group containing one of
    /// them (PICKSTYLE bit 1, group selection). The rollover highlight uses this:
    /// a group rolls over as one unit.
    pub fn handles_expanded_for_groups(&self, handles: &[Handle]) -> HashSet<Handle> {
        let mut expanded: HashSet<Handle> = handles.iter().copied().collect();
        if self.group_selection_on() {
            let mut cache = self.group_expansion_cache.borrow_mut();
            if cache
                .as_ref()
                .is_none_or(|cache| cache.epoch != self.geometry_epoch)
            {
                #[cfg(test)]
                layer_visibility_index_tests::GROUP_EXPANSION_BUILDS
                    .with(|count| count.set(count.get() + 1));
                let mut groups = Vec::new();
                let mut memberships: HashMap<Handle, Vec<usize>> = HashMap::default();
                for group in self.groups().filter(|group| group.selectable) {
                    let index = groups.len();
                    for &handle in &group.entities {
                        memberships.entry(handle).or_default().push(index);
                    }
                    groups.push(group.entities.clone());
                }
                *cache = Some(GroupExpansionCache {
                    epoch: self.geometry_epoch,
                    groups,
                    memberships,
                });
            }
            if let Some(cache) = cache.as_ref() {
                for handle in handles {
                    if let Some(groups) = cache.memberships.get(handle) {
                        for &index in groups {
                            expanded.extend(cache.groups[index].iter().copied());
                        }
                    }
                }
            }
        }
        expanded
    }

    pub(crate) fn invalidate_group_expansion(&self) {
        *self.group_expansion_cache.borrow_mut() = None;
    }

    /// Return `handles` plus what a pick of them selects under PICKSTYLE: the
    /// group expansion (bit 1) and the boundary objects of an associative hatch
    /// among them (bit 2, associative hatch selection). Selection uses this; the
    /// rollover highlights only the group expansion, not hatch boundaries.
    pub fn handles_expanded_for_pick_style(&self, handles: &[Handle]) -> HashSet<Handle> {
        let mut expanded = self.handles_expanded_for_groups(handles);
        if self.associative_hatch_selection_on() {
            for handle in handles {
                let Some(EntityType::Hatch(hatch)) = self.document.get_entity(*handle) else {
                    continue;
                };
                if !hatch.is_associative {
                    continue;
                }
                for path in &hatch.paths {
                    expanded.extend(
                        path.boundary_handles
                            .iter()
                            .copied()
                            .filter(|boundary| self.document.get_entity(*boundary).is_some()),
                    );
                }
            }
        }
        expanded
    }

    /// If any handle belongs to a selectable group, also select every member.
    pub fn expand_selection_for_groups(&mut self, handles: &[Handle]) {
        let previous_len = self.selected.len();
        self.selected
            .extend(self.handles_expanded_for_pick_style(handles));
        if self.selected.len() != previous_len {
            self.bump_selection_set();
        }
    }

    /// Partition selected entity handles into visual objects for operations
    /// such as edge alignment. A selectable CAD group is one object and must
    /// receive one shared transform; treating its member lines independently
    /// can collapse a rectangle or triangle onto its own edge.
    pub fn selected_object_units(&self, handles: &[Handle]) -> Vec<Vec<Handle>> {
        let selected: HashSet<Handle> = handles.iter().copied().collect();
        let mut claimed = HashSet::default();
        let mut units = Vec::new();
        for group in self.groups().filter(|group| group.selectable) {
            let members: Vec<_> = group
                .entities
                .iter()
                .copied()
                .filter(|handle| selected.contains(handle))
                .collect();
            if !members.is_empty()
                && members.iter().all(|handle| !claimed.contains(handle))
                && group
                    .entities
                    .iter()
                    .all(|handle| selected.contains(handle))
            {
                claimed.extend(members.iter().copied());
                units.push(members);
            }
        }
        units.extend(
            handles
                .iter()
                .copied()
                .filter(|handle| !claimed.contains(handle))
                .map(|handle| vec![handle]),
        );
        units
    }

    // ── Group bookkeeping shared by the operations above ─────────────────

    /// The objects of `handles` that exist in the drawing, each once, in order.
    fn existing_members(&self, handles: &[Handle]) -> Vec<Handle> {
        let mut seen: HashSet<Handle> = HashSet::default();
        handles
            .iter()
            .copied()
            .filter(|h| self.document.get_entity(*h).is_some() && seen.insert(*h))
            .collect()
    }

    /// Adds `gh` under `name` in the group dictionary.
    fn add_group_dictionary_entry(&mut self, name: &str, gh: Handle) {
        let dict = self.document.header.acad_group_dict_handle;
        if let Some(ObjectType::Dictionary(dictionary)) = self.document.objects.get_mut(&dict) {
            dictionary.add_entry(name, gh);
        }
    }

    /// Removes the dictionary entry that names group `gh`.
    fn remove_group_dictionary_entry(&mut self, gh: Handle) {
        let dict = self.document.header.acad_group_dict_handle;
        if let Some(ObjectType::Dictionary(dictionary)) = self.document.objects.get_mut(&dict) {
            dictionary.entries.retain(|(_, handle)| *handle != gh);
        }
    }

    /// Adds (`attach`) or removes the reactor `gh` on each member.
    fn set_member_reactors(&mut self, gh: Handle, members: &[Handle], attach: bool) {
        for &member in members {
            if let Some(entity) = self.document.get_entity_mut(member) {
                let reactors = &mut entity.common_mut().reactors;
                if attach {
                    if !reactors.contains(&gh) {
                        reactors.push(gh);
                    }
                } else {
                    reactors.retain(|reactor| *reactor != gh);
                }
            }
        }
    }

    /// Before-images for an undo step that changes group objects and members.
    fn record_group_undo(&mut self, groups: &[Handle], members: &[Handle]) {
        self.record_group_objects(groups);
        if !self.is_recording_undo() {
            return;
        }
        for &member in members {
            let before = self.document.get_entity_arc(member);
            self.record_undo_before(member, before);
        }
    }

    /// Before-images of the group dictionary and of `groups`.
    fn record_group_objects(&mut self, groups: &[Handle]) {
        self.invalidate_group_expansion();
        if !self.is_recording_undo() {
            return;
        }
        let dict = self.document.header.acad_group_dict_handle;
        let dict_before = self.document.objects.get(&dict).cloned();
        self.record_undo_object_before(dict, dict_before);
        for &gh in groups {
            let before = self.document.objects.get(&gh).cloned();
            self.record_undo_object_before(gh, before);
        }
    }
}

#[cfg(test)]
mod group_expansion_tests {
    use super::*;
    use crate::scene::Scene;

    #[test]
    fn group_expansion_pulls_in_siblings_and_nothing_else() {
        use codec::entities::{EntityType, Line};
        use codec::types::Vector3;

        let mut scene = Scene::new();
        let mut line = |x: f64| {
            scene.add_entity(EntityType::Line(Line::from_points(
                Vector3::new(x, 0.0, 0.0),
                Vector3::new(x + 1.0, 0.0, 0.0),
            )))
        };
        let (a, b, c) = (line(0.0), line(1.0), line(2.0));
        let (d, e) = (line(3.0), line(4.0));
        let lonely = line(9.0);
        scene.create_group("GRUPPO".to_string(), vec![a, b, c]).expect("group");
        scene.create_group("ALTRO".to_string(), vec![d, e]).expect("group");

        // One member pulls in its siblings, and only its own group's.
        let from_a = scene.handles_expanded_for_pick_style(&[a]);
        assert_eq!(
            from_a,
            [a, b, c].into_iter().collect::<HashSet<_>>(),
            "selecting a member must select that group and no other",
        );

        // An entity in no group expands to itself.
        assert_eq!(
            scene.handles_expanded_for_pick_style(&[lonely]),
            [lonely].into_iter().collect::<HashSet<_>>(),
        );

        // Touching both groups pulls in both, and nothing outside them.
        let both = scene.handles_expanded_for_pick_style(&[a, e]);
        assert_eq!(both, [a, b, c, d, e].into_iter().collect::<HashSet<_>>());
        assert!(!both.contains(&lonely));
    }

    /// `selected_object_units` is `Scene::selected_object_units`'s
    /// counterpart for operations like edge alignment (`ALIGNTOP`, etc.):
    /// a complete, fully-selected group collapses to one unit sharing a
    /// single transform, so aligning a triangle's edge to another object
    /// moves the whole triangle rather than collapsing its own lines onto
    /// each other.
    #[test]
    fn selected_object_units_keep_a_complete_group_together() {
        use codec::entities::{EntityType, Line};
        use codec::types::Vector3;

        let mut scene = Scene::new();
        let mut line = |x: f64| {
            scene.add_entity(EntityType::Line(Line::from_points(
                Vector3::new(x, 0.0, 0.0),
                Vector3::new(x + 1.0, 0.0, 0.0),
            )))
        };
        let (a, b, c, standalone) = (line(0.0), line(1.0), line(2.0), line(10.0));
        scene.create_group("triangle".into(), vec![a, b, c]).expect("group");

        let units = scene.selected_object_units(&[a, b, c, standalone]);
        assert_eq!(units.len(), 2);
        assert!(units.iter().any(|unit| unit == &vec![a, b, c]));
        assert!(units.iter().any(|unit| unit == &vec![standalone]));
    }
}

#[cfg(test)]
mod group_bookkeeping_tests {
    use super::*;
    use codec::entities::{EntityType, Line};
    use codec::types::Vector3;

    fn line(scene: &mut Scene, x: f64) -> Handle {
        scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(x, 0.0, 0.0),
            Vector3::new(x + 1.0, 0.0, 0.0),
        )))
    }

    fn reactors(scene: &Scene, handle: Handle) -> Vec<Handle> {
        scene
            .document
            .get_entity(handle)
            .map(|e| e.common().reactors.clone())
            .unwrap_or_default()
    }

    /// Copying every member of a group makes the copies an unnamed group of
    /// their own, as AutoCAD does; the source keeps its name and members.
    #[test]
    fn copying_a_whole_group_makes_an_unnamed_group_of_the_copies() {
        let mut scene = Scene::new();
        let (a, b) = (line(&mut scene, 0.0), line(&mut scene, 1.0));
        let source = scene.create_group("MYG".to_string(), vec![a, b]).expect("group");
        let (a2, b2) = (line(&mut scene, 5.0), line(&mut scene, 6.0));
        let map: rustc_hash::FxHashMap<Handle, Handle> = [(a, a2), (b, b2)].into_iter().collect();

        assert_eq!(scene.copy_complete_groups(&map), 1);

        let copy = scene
            .groups()
            .find(|group| group.unnamed)
            .expect("the copies are an unnamed group");
        assert_eq!(copy.name, "*A1");
        assert_eq!(copy.entities, vec![a2, b2]);
        assert!(reactors(&scene, a2).contains(&copy.handle));
        assert!(reactors(&scene, b2).contains(&copy.handle));
        let named = scene.group_named("MYG").expect("source keeps its name");
        assert_eq!(named.handle, source);
        assert_eq!(named.entities, vec![a, b]);
        assert!(reactors(&scene, a).contains(&source));
    }

    #[test]
    fn dissolving_a_group_removes_the_reactor_from_each_member() {
        let mut scene = Scene::new();
        let (a, b) = (line(&mut scene, 0.0), line(&mut scene, 1.0));
        let gh = scene.create_group("MYG".to_string(), vec![a, b]).expect("group");
        assert_eq!(scene.delete_groups_containing(&[a]), 1);
        assert!(scene.group_named("MYG").is_none());
        assert!(reactors(&scene, a).is_empty());
        assert!(reactors(&scene, b).is_empty());
        assert!(!reactors(&scene, a).contains(&gh));
    }

    #[test]
    fn a_name_in_use_is_refused_and_nothing_changes() {
        let mut scene = Scene::new();
        let (a, b) = (line(&mut scene, 0.0), line(&mut scene, 1.0));
        let first = scene.create_group("MYG".to_string(), vec![a]).expect("group");
        let second = scene.create_group("ZZ".to_string(), vec![b]).expect("group");

        assert_eq!(
            scene.group_rename(second, "myg"),
            Err(GroupError::Name(GroupNameError::InUse("MYG".to_string()))),
            "names ignore case"
        );
        assert_eq!(scene.group_named("ZZ").map(|g| g.handle), Some(second));
        assert_eq!(
            scene.create_group("Myg".to_string(), vec![b]),
            Err(GroupError::Name(GroupNameError::InUse("MYG".to_string())))
        );
        assert_eq!(scene.group_named("MYG").map(|g| g.handle), Some(first));
        assert_eq!(scene.group_named("MYG").expect("group").entities, vec![a]);
        assert!(reactors(&scene, b).contains(&second));
        assert!(!reactors(&scene, b).contains(&first));
    }

    #[test]
    fn group_selection_off_expands_nothing() {
        let mut scene = Scene::new();
        let (a, b) = (line(&mut scene, 0.0), line(&mut scene, 1.0));
        scene.create_group("MYG".to_string(), vec![a, b]).expect("group");
        scene.document.header.pick_style = 0;
        assert_eq!(
            scene.handles_expanded_for_pick_style(&[a]),
            [a].into_iter().collect::<HashSet<_>>()
        );
        scene.document.header.pick_style = 2;
        assert_eq!(
            scene.handles_expanded_for_pick_style(&[a]),
            [a].into_iter().collect::<HashSet<_>>(),
            "hatch selection alone does not select groups"
        );
        scene.document.header.pick_style = 3;
        assert_eq!(
            scene.handles_expanded_for_pick_style(&[a]),
            [a, b].into_iter().collect::<HashSet<_>>()
        );
    }

    #[test]
    fn an_unselectable_group_does_not_expand_selection() {
        let mut scene = Scene::new();
        let (a, b) = (line(&mut scene, 0.0), line(&mut scene, 1.0));
        let gh = scene.create_group("MYG".to_string(), vec![a, b]).expect("group");
        scene.group_set_selectable(gh, false).expect("group exists");
        assert_eq!(
            scene.handles_expanded_for_pick_style(&[a]),
            [a].into_iter().collect::<HashSet<_>>()
        );
    }
}
