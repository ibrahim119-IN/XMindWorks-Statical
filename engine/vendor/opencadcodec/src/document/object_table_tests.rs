//! The object link index of [`ObjectTable`] stays equal to a full rebuild. The
//! mutations that go through `insert`, `remove` and `get_mut` cost no whole-table
//! build; a mutable walk of the table costs exactly one, on the next read.

use std::collections::HashMap;

use crate::document::{ObjectLink, ObjectTable};
use crate::objects::{Group, ObjectType, XRecord};
use crate::types::Handle;

fn group(name: &str, owner: u64, members: &[u64]) -> ObjectType {
    let mut group = Group::new(name);
    group.owner = Handle::new(owner);
    group.entities = members.iter().map(|&member| Handle::new(member)).collect();
    ObjectType::Group(group)
}

fn xrecord(owner: u64) -> ObjectType {
    let mut record = XRecord::new();
    record.owner = Handle::new(owner);
    ObjectType::XRecord(record)
}

fn assert_exact(table: &mut ObjectTable, step: &str) {
    let links = table.links().clone();
    assert_eq!(
        links,
        table.rebuilt_links(),
        "the object links are exact {step}"
    );
}

#[test]
fn insert_get_mut_and_remove_keep_the_links_exact_without_a_whole_table_build() {
    let mut table = ObjectTable::default();
    table.insert(Handle::new(0x100), group("A", 0x10, &[0x1, 0x2]));
    table.insert(Handle::new(0x101), xrecord(0x2));
    assert_exact(&mut table, "after two inserts");
    assert_eq!(table.links().naming(Handle::new(0x2)).len(), 2);

    if let Some(ObjectType::Group(group)) = table.get_mut(&Handle::new(0x100)) {
        group.entities.retain(|member| *member != Handle::new(0x1));
        group.entities.push(Handle::new(0x3));
    }
    assert_exact(&mut table, "after a member change through get_mut");
    assert!(table.links().naming(Handle::new(0x1)).is_empty());
    assert_eq!(
        table.links().naming(Handle::new(0x3)),
        &[(Handle::new(0x100), ObjectLink::GroupMember)]
    );

    table.remove(&Handle::new(0x101));
    assert_exact(&mut table, "after a remove");
    assert!(table
        .links()
        .naming(Handle::new(0x2))
        .iter()
        .all(|(_, link)| *link != ObjectLink::Owner));
    assert_eq!(
        table.full_builds(),
        0,
        "insert, get_mut and remove rebuild nothing"
    );
}

#[test]
fn a_mutable_walk_of_the_table_costs_one_build_and_the_links_are_then_exact() {
    let mut table: ObjectTable = (0..50u64)
        .map(|k| (Handle::new(0x200 + k), xrecord(0x9)))
        .collect();
    assert_exact(&mut table, "after the table is collected");
    let builds = table.full_builds();

    for object in table.values_mut() {
        if let ObjectType::XRecord(record) = object {
            record.owner = Handle::new(0x8);
        }
    }
    assert_exact(&mut table, "after the owners change through values_mut");
    assert_eq!(
        table.full_builds(),
        builds + 1,
        "a mutable walk costs one whole-table build"
    );
    assert_eq!(table.links().naming(Handle::new(0x8)).len(), 50);
    assert!(table.links().naming(Handle::new(0x9)).is_empty());
}

#[test]
fn a_table_made_from_a_map_builds_its_links_once_on_first_read() {
    let map: HashMap<Handle, ObjectType> = [(Handle::new(0x300), group("G", 0x30, &[0x31]))]
        .into_iter()
        .collect();
    let mut table = ObjectTable::from(map);
    assert_eq!(table.full_builds(), 0, "no link is built before it is read");
    assert_exact(&mut table, "after the table is made from a map");
    assert_eq!(table.full_builds(), 1);
    assert_eq!(
        table.links().naming(Handle::new(0x31)),
        &[(Handle::new(0x300), ObjectLink::GroupMember)]
    );
}
