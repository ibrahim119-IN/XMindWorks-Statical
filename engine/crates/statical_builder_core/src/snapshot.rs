//! Keep structural geometry and the block definitions it needs in a text DXF.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

struct Pair<'a> {
    code: u16,
    value: &'a [u8],
    bytes: Range<usize>,
}

struct Entity {
    pairs: Range<usize>,
    main_end: usize,
}

impl Entity {
    fn value<'a>(&self, pairs: &[Pair<'a>], code: u16) -> Option<&'a [u8]> {
        pairs[self.pairs.start..self.main_end]
            .iter()
            .find(|pair| pair.code == code)
            .map(|pair| pair.value)
    }

    fn keep(&self, pairs: &[Pair<'_>], keep: &HashSet<u64>, structural: bool) -> bool {
        (structural
            && pairs[self.pairs.start..self.main_end]
                .iter()
                .any(|pair| {
                    pair.code == 1001 && pair.value == ecad::structural::APP_NAME.as_bytes()
                }))
            || self
                .value(pairs, 5)
                .and_then(|value| std::str::from_utf8(value).ok())
                .and_then(|text| u64::from_str_radix(text, 16).ok())
                .is_some_and(|handle| keep.contains(&handle))
    }

    fn block_names(&self, pairs: &[Pair<'_>]) -> Vec<Vec<u8>> {
        if !matches!(
            pairs[self.pairs.start].value,
            b"INSERT" | b"DIMENSION" | b"ACAD_TABLE"
        ) {
            return Vec::new();
        }
        pairs[self.pairs.start..self.main_end]
            .iter()
            .filter(|pair| pair.code == 2)
            .map(|pair| pair.value.to_ascii_uppercase())
            .collect()
    }

    fn bytes(&self, pairs: &[Pair<'_>]) -> Range<usize> {
        pairs[self.pairs.start].bytes.start..pairs[self.pairs.end - 1].bytes.end
    }
}

struct Block {
    name: Vec<u8>,
    layout: bool,
    entities: Vec<Entity>,
}

pub(crate) fn filter(dxf: &[u8], keep: &HashSet<u64>) -> Result<Vec<u8>, String> {
    filter_entities(dxf, keep, true, None).map(|(bytes, _)| bytes)
}

pub(crate) fn filter_checking_structural(
    dxf: &[u8],
    keep: &HashSet<u64>,
    check: &[u64],
) -> Result<(Vec<u8>, HashSet<u64>), String> {
    let check_set: HashSet<u64> = check.iter().copied().collect();
    filter_entities(dxf, keep, true, Some(&check_set))
}

pub(crate) fn filter_selection(dxf: &[u8], keep: &HashSet<u64>) -> Result<Vec<u8>, String> {
    filter_entities(dxf, keep, false, None).map(|(bytes, _)| bytes)
}

fn pairs(dxf: &[u8]) -> Result<Vec<Pair<'_>>, String> {
    if dxf.starts_with(b"AutoCAD Binary DXF") {
        return Err(
            "snapshot: expected ASCII DXF group pairs; binary DXF is unsupported".to_owned(),
        );
    }
    let mut pairs = Vec::with_capacity((dxf.len() / 12).max(64));
    let mut offset = if dxf.starts_with(b"\xEF\xBB\xBF") { 3 } else { 0 };
    while offset < dxf.len() {
        let start = offset;
        let line = |offset: &mut usize| -> Result<&[u8], String> {
            let start = *offset;
            let bytes = &dxf[start..];
            let mut end_rel = bytes.len();
            for (idx, &byte) in bytes.iter().enumerate() {
                if byte == 0 {
                    return Err(
                        "snapshot: expected ASCII DXF group pairs; binary DXF is unsupported"
                            .to_owned(),
                    );
                }
                if byte == b'\n' {
                    end_rel = idx;
                    break;
                }
            }
            let end = start + end_rel;
            *offset = if end < dxf.len() { end + 1 } else { end };
            Ok(&dxf[start..end])
        };
        let code = line(&mut offset)?;
        if offset == dxf.len() && code.iter().all(u8::is_ascii_whitespace) {
            break;
        }
        let code = std::str::from_utf8(code.trim_ascii())
            .map_err(|error| error.to_string())?
            .parse::<u16>()
            .map_err(|error| format!("snapshot: invalid group code: {error}"))?;
        if offset == dxf.len() {
            return Err("snapshot: group code has no value line".to_owned());
        }
        let value = line(&mut offset)?.trim_ascii();
        pairs.push(Pair {
            code,
            value,
            bytes: start..offset,
        });
    }
    Ok(pairs)
}

fn records(pairs: &[Pair<'_>], range: Range<usize>) -> Result<Vec<Entity>, String> {
    let mut entities: Vec<Entity> = Vec::new();
    let mut start = range.start;
    while start < range.end {
        if pairs[start].code == 999 {
            start += 1;
            continue;
        }
        if pairs[start].code != 0 {
            return Err("snapshot: expected an entity record".to_owned());
        }
        let end = (start + 1..range.end)
            .find(|index| pairs[*index].code == 0)
            .unwrap_or(range.end);
        if matches!(pairs[start].value, b"ATTRIB" | b"VERTEX" | b"SEQEND") {
            let Some(parent) = entities.last_mut() else {
                return Err("snapshot: entity child has no parent".to_owned());
            };
            parent.pairs.end = end;
        } else {
            entities.push(Entity {
                pairs: start..end,
                main_end: end,
            });
        }
        start = end;
    }
    Ok(entities)
}

fn filter_entities(
    dxf: &[u8],
    keep: &HashSet<u64>,
    structural: bool,
    check_structural: Option<&HashSet<u64>>,
) -> Result<(Vec<u8>, HashSet<u64>), String> {
    let dxf = dxf.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(dxf);
    let pairs = pairs(dxf)?;
    let mut entities = Vec::new();
    let mut blocks = Vec::new();
    let mut objects = Vec::new();
    let mut index = 0;
    let mut eof = false;
    while index < pairs.len() {
        let pair = &pairs[index];
        if pair.code == 999 {
            index += 1;
            continue;
        }
        if pair.code == 0 && pair.value == b"EOF" && index + 1 == pairs.len() {
            eof = true;
            break;
        }
        if pair.code != 0 || pair.value != b"SECTION" {
            return Err("snapshot: expected SECTION or EOF".to_owned());
        }
        let Some(name) = pairs.get(index + 1).filter(|pair| pair.code == 2) else {
            return Err("snapshot: SECTION has no name".to_owned());
        };
        let start = index + 2;
        let end = (start..pairs.len())
            .find(|index| pairs[*index].code == 0 && pairs[*index].value == b"ENDSEC")
            .ok_or_else(|| "snapshot: missing ENDSEC".to_owned())?;
        match name.value {
            b"ENTITIES" => entities.extend(records(&pairs, start..end)?),
            b"OBJECTS" => objects.extend(records(&pairs, start..end)?),
            b"BLOCKS" => {
                let mut open: Option<Block> = None;
                for record in records(&pairs, start..end)? {
                    match pairs[record.pairs.start].value {
                        b"BLOCK" => {
                            if open.is_some() {
                                return Err("snapshot: nested BLOCK record".to_owned());
                            }
                            let name = record
                                .value(&pairs, 2)
                                .ok_or_else(|| "snapshot: BLOCK has no name".to_owned())?
                                .to_ascii_uppercase();
                            let layout = name.starts_with(b"*MODEL_SPACE")
                                || name.starts_with(b"*PAPER_SPACE");
                            open = Some(Block {
                                name,
                                layout,
                                entities: Vec::new(),
                            });
                        }
                        b"ENDBLK" => {
                            let block = open
                                .take()
                                .ok_or_else(|| "snapshot: ENDBLK has no BLOCK".to_owned())?;
                            blocks.push(block);
                        }
                        _ => open
                            .as_mut()
                            .ok_or_else(|| "snapshot: entity outside a BLOCK".to_owned())?
                            .entities
                            .push(record),
                    }
                }
                if open.is_some() {
                    return Err("snapshot: BLOCK has no ENDBLK".to_owned());
                }
            }
            _ => {}
        }
        index = end + 1;
    }
    if !eof {
        return Err("snapshot: missing EOF".to_owned());
    }
    let mut needed = HashSet::new();
    let mut pending = Vec::new();
    let no_selection = HashSet::new();
    // The column builder and slab mark constant are crate-private. COLGROUP
    // constructs its names privately too; use the bridge's specified prefixes.
    for block in &blocks {
        if !block.layout
            && (block.name.starts_with(b"STR ")
                || block.name.starts_with(b"SLAB-MARK")
                || (structural
                    && !block.name.starts_with(b"*")
                    && !block.name.contains(&b'|')
                    && block.entities.iter().any(|entity| {
                        pairs[entity.pairs.start].value == b"MLINE"
                            && entity.keep(&pairs, &no_selection, true)
                    })))
        {
            pending.push(block.name.clone());
        }
    }
    for entity in &entities {
        if entity.keep(&pairs, keep, structural) {
            pending.extend(entity.block_names(&pairs));
        }
    }
    for block in &blocks {
        if block.layout {
            for entity in &block.entities {
                if entity.keep(&pairs, keep, true) {
                    pending.extend(entity.block_names(&pairs));
                }
            }
        }
    }
    let by_name: HashMap<_, _> = blocks
        .iter()
        .map(|block| (block.name.as_slice(), block))
        .collect();
    while let Some(name) = pending.pop() {
        if !needed.insert(name.clone()) {
            continue;
        }
        if let Some(block) = by_name.get(name.as_slice()).filter(|block| !block.layout) {
            pending.extend(
                block
                    .entities
                    .iter()
                    .flat_map(|entity| entity.block_names(&pairs)),
            );
        }
    }
    let mut structural_hits = HashSet::new();
    if let Some(check) = check_structural {
        let app_bytes = ecad::structural::APP_NAME.as_bytes();
        let mut inspect = |entity: &Entity| {
            let Some(h) = entity
                .value(&pairs, 5)
                .and_then(|value| std::str::from_utf8(value).ok())
                .and_then(|text| u64::from_str_radix(text, 16).ok())
            else {
                return;
            };
            if check.contains(&h)
                && pairs[entity.pairs.start..entity.main_end]
                    .iter()
                    .any(|pair| pair.code == 1001 && pair.value == app_bytes)
            {
                structural_hits.insert(h);
            }
        };
        for entity in &entities {
            inspect(entity);
        }
        for block in &blocks {
            for entity in &block.entities {
                inspect(entity);
            }
        }
    }
    let mut removed = Vec::new();
    for entity in &entities {
        if !entity.keep(&pairs, keep, structural) {
            removed.push(entity.bytes(&pairs));
        }
    }
    for block in &blocks {
        for entity in &block.entities {
            let retain = if block.layout {
                entity.keep(&pairs, keep, true)
            } else {
                needed.contains(&block.name)
            };
            if !retain {
                removed.push(entity.bytes(&pairs));
            }
        }
    }
    removed.sort_unstable_by_key(|range| range.start);
    let handle = |value: &[u8]| {
        std::str::from_utf8(value)
            .ok()
            .and_then(|text| u64::from_str_radix(text, 16).ok())
    };
    let mut alive = HashSet::new();
    let mut removed_index = 0;
    let mut handle_code = None;
    for pair in &pairs {
        if pair.code == 0 {
            // SECTION contains header variables such as $HANDSEED, not an own handle.
            handle_code = match pair.value {
                b"SECTION" => None,
                b"DIMSTYLE" => Some(105),
                _ => Some(5),
            };
        }
        if handle_code != Some(pair.code) {
            continue;
        }
        handle_code = None;
        while removed
            .get(removed_index)
            .is_some_and(|range| range.end <= pair.bytes.start)
        {
            removed_index += 1;
        }
        if removed
            .get(removed_index)
            .is_some_and(|range| range.contains(&pair.bytes.start))
        {
            continue;
        }
        if let Some(handle) = handle(pair.value) {
            alive.insert(handle);
        }
    }
    loop {
        let before = objects.len();
        objects.retain(|object| {
            let mut depth = 0usize;
            let owner = pairs[object.pairs.start..object.main_end]
                .iter()
                .take_while(|pair| pair.code != 100)
                .find_map(|pair| {
                    match pair.code {
                        102 if pair.value.starts_with(b"{") => depth += 1,
                        102 if pair.value == b"}" => depth = depth.saturating_sub(1),
                        330 if depth == 0 => return Some(pair.value),
                        _ => {}
                    }
                    None
                })
                .and_then(handle);
            if owner.is_none_or(|owner| owner == 0 || alive.contains(&owner)) {
                return true;
            }
            removed.push(object.bytes(&pairs));
            if let Some(handle) = object.value(&pairs, 5).and_then(handle) {
                alive.remove(&handle);
            }
            false
        });
        if objects.len() == before {
            break;
        }
    }
    removed.sort_unstable_by_key(|range| range.start);
    let mut result = Vec::with_capacity(dxf.len());
    let mut copied = 0;
    let mut comments = pairs.iter().filter(|pair| pair.code == 999).peekable();
    for range in removed {
        result.extend_from_slice(&dxf[copied..range.start]);
        while comments
            .peek()
            .is_some_and(|pair| pair.bytes.start < range.end)
        {
            if let Some(pair) = comments.next().filter(|pair| pair.bytes.start >= range.start) {
                result.extend_from_slice(&dxf[pair.bytes.clone()]);
            }
        }
        copied = range.end;
    }
    result.extend_from_slice(&dxf[copied..]);
    Ok((result, structural_hits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::{begin, calls, draw_column, input, load, oracle, save, Folder};
    use codec::entities::{Block, BlockEnd, Dimension, DimensionAligned, Insert, Line, Text};
    use codec::objects::{ObjectType, XRecordEntry, XRecordValue};
    use codec::tables::{BlockRecord, Layer};
    use codec::types::Vector3;
    use codec::{CadDocument, EntityType};
    use ecad::structural::style::{Element, StructStyle};
    use ecad::structural::{StructKind, StructRecord};
    use std::path::Path;

    fn block(document: &mut CadDocument, name: &str, entities: Vec<EntityType>) {
        let owner = document.allocate_handle();
        let mut record = BlockRecord::new(name);
        record.handle = owner;
        record.block_entity_handle = document.allocate_handle();
        record.block_end_handle = document.allocate_handle();
        let mut start = Block::new(name, Vector3::ZERO);
        start.common.handle = record.block_entity_handle;
        start.common.owner_handle = owner;
        let mut end = BlockEnd::new();
        end.common.handle = record.block_end_handle;
        end.common.owner_handle = owner;
        document
            .block_records
            .add(record)
            .expect("the block is defined");
        document.add_entity(EntityType::Block(start)).unwrap();
        for mut entity in entities {
            entity.common_mut().owner_handle = owner;
            document.add_entity(entity).unwrap();
        }
        document.add_entity(EntityType::BlockEnd(end)).unwrap();
    }

    fn content(document: &CadDocument, name: &str) -> Vec<EntityType> {
        document
            .entities_in_block(name)
            .filter(|entity| !matches!(entity, EntityType::Block(_) | EntityType::BlockEnd(_)))
            .cloned()
            .collect()
    }

    #[test]
    fn filter_keeps_structural_and_nested_blocks_and_empties_unneeded_blocks() {
        let _calls = calls();
        let folder = Folder::new("filter");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let path = save(&document, &folder, "empty.dxf");
        let mut app = oracle(&path);
        let column = draw_column(&mut app, [5.0, 5.0, 0.0]);
        document = app.document().unwrap().clone();
        // Reuse the brief's origin and (5,5,0): its X/Y projections give two
        // perpendicular CHAIR lines; its diagonal supplies the other lines.
        let diagonal = || {
            EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(5.0, 5.0, 0.0),
            ))
        };
        block(&mut document, "LEG", vec![diagonal()]);
        block(
            &mut document,
            "CHAIR",
            vec![
                EntityType::Line(Line::from_points(
                    Vector3::ZERO,
                    Vector3::new(5.0, 0.0, 0.0),
                )),
                EntityType::Line(Line::from_points(
                    Vector3::ZERO,
                    Vector3::new(0.0, 5.0, 0.0),
                )),
                EntityType::Insert(Insert::new("LEG", Vector3::ZERO)),
            ],
        );
        block(&mut document, "NESTED", vec![diagonal()]);
        block(
            &mut document,
            "STR NESTED",
            vec![EntityType::Insert(Insert::new("NESTED", Vector3::ZERO))],
        );
        block(&mut document, "UNREFERENCED", vec![diagonal()]);
        let line = document.add_entity(diagonal()).unwrap();
        let chair = document
            .add_entity(EntityType::Insert(Insert::new("CHAIR", Vector3::ZERO)))
            .unwrap();
        let structural = document
            .add_entity(EntityType::Insert(Insert::new("STR NESTED", Vector3::ZERO)))
            .unwrap();
        StructRecord::Object(StructKind::ColumnGroup)
            .write(&mut document, structural)
            .unwrap();
        let path = save(&document, &folder, "snapshot-source.dxf");
        let bytes = std::fs::read(&path).unwrap();
        let source = load(&path);
        let filtered = filter(&bytes, &HashSet::new()).expect("the ASCII drawing filters");
        let filtered_path = folder.0.join("filtered.dxf");
        std::fs::write(&filtered_path, &filtered).unwrap();
        let loaded = load(&filtered_path);
        assert!(loaded.get_entity(codec::Handle::new(column)).is_some());
        assert!(loaded.get_entity(structural).is_some());
        assert!(loaded.get_entity(line).is_none());
        assert!(loaded.get_entity(chair).is_none());
        for name in ["CHAIR", "LEG", "UNREFERENCED"] {
            assert!(loaded.block_records.contains(name));
            assert!(content(&loaded, name).is_empty());
        }
        for record in source.block_records.iter().filter(|record| {
            record.name.to_ascii_uppercase().starts_with("STR ") || record.name == "NESTED"
        }) {
            assert!(!content(&source, &record.name).is_empty());
            assert_eq!(
                content(&loaded, &record.name),
                content(&source, &record.name)
            );
        }
        let kept = filter(&bytes, &HashSet::from([line.value()])).unwrap();
        let (kept, _) = ecad::io::load_bytes_finalized(Path::new("kept.dxf"), kept).unwrap();
        assert_eq!(kept.get_entity(line), source.get_entity(line));
        let lf = String::from_utf8(bytes.clone())
            .unwrap()
            .replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        let crlf = filter(crlf.as_bytes(), &HashSet::new()).unwrap();
        let (crlf, _) = ecad::io::load_bytes_finalized(Path::new("crlf.dxf"), crlf).unwrap();
        assert_eq!(
            crlf.model_space_entities().cloned().collect::<Vec<_>>(),
            loaded.model_space_entities().cloned().collect::<Vec<_>>()
        );
        for name in source.block_records.names() {
            assert_eq!(content(&crlf, name), content(&loaded, name));
        }
        let started = std::time::Instant::now();
        let reply = begin(&path, &folder, "COLUMN", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        eprintln!(
            "Filter fixture begin: {} bytes, total_ms={}, timing_ms={}",
            bytes.len(),
            started.elapsed().as_secs_f64() * 1000.0,
            reply["timing_ms"]
        );
    }

    #[test]
    fn filter_trims_objects_and_keeps_structural_layout_and_selected_dictionaries() {
        let _calls = calls();
        let folder = Folder::new("objects");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let path = save(&document, &folder, "empty.dxf");
        let mut app = oracle(&path);
        let column = codec::Handle::new(draw_column(&mut app, [5.0, 5.0, 0.0]));
        document = app.document().unwrap().clone();
        let line = document
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(5.0, 5.0, 0.0),
            )))
            .unwrap();
        let line_record = document.ensure_xrecord(line, "LINE");
        let line_dictionary = document.extension_dictionary_handle(line).unwrap();
        let column_record = document.ensure_xrecord(column, "INSERT");
        let column_dictionary = document.extension_dictionary_handle(column).unwrap();
        let layout = document
            .objects
            .iter()
            .find_map(|(handle, object)| match object {
                ObjectType::Layout(layout) if layout.name.eq_ignore_ascii_case("Model") => {
                    Some(*handle)
                }
                _ => None,
            })
            .unwrap();
        let style_record = document.ensure_xrecord(layout, "TYREX_STRUCTURAL_STYLE");
        let layout_dictionary = document.extension_dictionary_handle(layout).unwrap();
        let mut style = StructStyle::builtin().clone();
        let look = style.layer(Element::DroppedBeam).clone();
        style.elements.insert(Element::Column, look.clone());
        let record = document
            .xrecord_mut(layout, "TYREX_STRUCTURAL_STYLE")
            .unwrap();
        record.entries = vec![XRecordEntry::new(
            1,
            XRecordValue::String(serde_json::to_string(&(Element::Column, look)).unwrap()),
        )];
        let path = save(&document, &folder, "objects.dxf");
        let bytes = std::fs::read(&path).unwrap();
        let source = load(&path);
        for handle in [
            line_dictionary,
            line_record,
            column_dictionary,
            column_record,
            layout_dictionary,
            style_record,
        ] {
            assert!(source.objects.contains_key(&handle));
        }
        let filtered = filter(&bytes, &HashSet::new()).expect("the ASCII drawing filters");
        let (loaded, _) = ecad::io::load_bytes_finalized(Path::new("filtered.dxf"), filtered)
            .expect("the filtered drawing loads");
        assert!(loaded.get_entity(line).is_none());
        for handle in [line_dictionary, line_record] {
            assert!(!loaded.objects.contains_key(&handle));
        }
        assert_eq!(loaded.get_entity(column), source.get_entity(column));
        for handle in [
            column_dictionary,
            column_record,
            layout,
            layout_dictionary,
            style_record,
        ] {
            assert_eq!(loaded.objects.get(&handle), source.objects.get(&handle));
        }
        assert_eq!(
            StructStyle::read(&loaded, StructStyle::builtin()).unwrap(),
            style
        );
        let selected = filter_selection(&bytes, &HashSet::from([line.value()])).unwrap();
        let (selected, _) = ecad::io::load_bytes_finalized(Path::new("selected.dxf"), selected)
            .expect("the selected drawing loads");
        assert_eq!(selected.get_entity(line), source.get_entity(line));
        for handle in [line_dictionary, line_record] {
            assert_eq!(selected.objects.get(&handle), source.objects.get(&handle));
        }
    }

    #[test]
    fn filter_uses_object_owners_outside_reactors_before_subclasses() {
        let dxf = concat!(
            "0\nSECTION\n2\nTABLES\n",
            "0\nTABLE\n2\nDIMSTYLE\n",
            "0\nDIMSTYLE\n105\nD0\n102\n{ACAD_XDICTIONARY\n360\nD3\n102\n}\n",
            "100\nAcDbSymbolTableRecord\n100\nAcDbDimStyleTableRecord\n2\nSTANDARD\n",
            "0\nENDTAB\n",
            "0\nTABLE\n2\nLAYER\n",
            "0\nLAYER\n5\nD1\n102\n{ACAD_XDICTIONARY\n360\nD4\n102\n}\n",
            "100\nAcDbSymbolTableRecord\n100\nAcDbLayerTableRecord\n2\n0\n",
            "0\nENDTAB\n",
            "0\nTABLE\n2\nBLOCK_RECORD\n",
            "0\nBLOCK_RECORD\n5\nD2\n102\n{ACAD_XDICTIONARY\n360\nD5\n102\n}\n",
            "100\nAcDbSymbolTableRecord\n100\nAcDbBlockTableRecord\n2\n*Model_Space\n",
            "0\nENDTAB\n0\nENDSEC\n",
            "0\nSECTION\n2\nENTITIES\n",
            "0\nLINE\n5\n2A\n330\nD2\n100\nAcDbEntity\n8\n0\n100\nAcDbLine\n",
            "0\nACAD_TABLE\n5\n66\n330\nD2\n100\nAcDbEntity\n8\n0\n100\nAcDbTable\n",
            "0\nENDSEC\n",
            "0\nSECTION\n2\nOBJECTS\n",
            // The root and the dictionaries owned by DIMSTYLE (105), LAYER
            // and BLOCK_RECORD survive with their table records.
            "0\nDICTIONARY\n5\nC\n330\n0\n100\nAcDbDictionary\n",
            "0\nDICTIONARY\n5\nD3\n330\nD0\n100\nAcDbDictionary\n",
            "0\nDICTIONARY\n5\nD4\n330\nD1\n100\nAcDbDictionary\n",
            "0\nDICTIONARY\n5\nD5\n330\nD2\n100\nAcDbDictionary\n",
            // Descendants precede their owners: keeping and removing are transitive.
            "0\nCELLSTYLEMAP\n5\nD7\n330\nD6\n100\nAcDbCellStyleMap\n",
            "0\nDICTIONARY\n5\nD6\n330\n2D\n100\nAcDbDictionary\n",
            "0\nCELLSTYLEMAP\n5\nD8\n330\nD9\n100\nAcDbCellStyleMap\n",
            "0\nDICTIONARY\n5\nD9\n330\n2E\n100\nAcDbDictionary\n",
            // AutoCAD's TABLESTYLE 2D: removed reactor 66, retained owner 2A.
            // Nested 102 groups must both close before the owner is read.
            "0\nTABLESTYLE\n5\n2D\n102\n{ACAD_REACTORS\n330\n66\n",
            "102\n{NESTED\n330\n66\n102\n}\n330\n66\n102\n}\n",
            "330\n2A\n100\nAcDbTableStyle\n",
            // The converse: retained reactor 2A cannot save removed owner 66.
            "0\nTABLESTYLE\n5\n2E\n102\n{ACAD_REACTORS\n330\n2A\n102\n}\n",
            "330\n66\n100\nAcDbTableStyle\n330\n2A\n",
            // No owner before the first subclass: neither 330 is an owner.
            "0\nXRECORD\n5\nE0\n102\n{ACAD_REACTORS\n330\n66\n102\n}\n",
            "100\nAcDbXrecord\n330\n66\n",
            "0\nENDSEC\n0\nEOF\n",
        );
        let filtered = filter(dxf.as_bytes(), &HashSet::from([0x2A])).unwrap();
        let pairs = pairs(&filtered).unwrap();
        let start = pairs
            .iter()
            .position(|pair| pair.code == 2 && pair.value == b"OBJECTS")
            .unwrap()
            + 1;
        let end = (start..pairs.len())
            .find(|index| pairs[*index].code == 0 && pairs[*index].value == b"ENDSEC")
            .unwrap();
        let objects = records(&pairs, start..end).unwrap();
        let kept: Vec<_> = objects
            .iter()
            .map(|object| std::str::from_utf8(object.value(&pairs, 5).unwrap()).unwrap())
            .collect();
        assert_eq!(kept, ["C", "D3", "D4", "D5", "D7", "D6", "2D", "E0"]);
    }

    #[test]
    fn filter_keeps_utf8_layers_and_drops_non_utf8_text_values() {
        let _calls = calls();
        let folder = Folder::new("encoding");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let path = save(&document, &folder, "empty.dxf");
        let mut app = oracle(&path);
        let column = codec::Handle::new(draw_column(&mut app, [0.0, 0.0, 0.0]));
        document = app.document().unwrap().clone();
        for name in ["أعمدة", "ملاحظات"] {
            let mut layer = Layer::new(name);
            layer.handle = document.allocate_handle();
            document.layers.add(layer).expect("the layer is added");
        }
        document.get_entity_mut(column).unwrap().common_mut().layer = "أعمدة".to_owned();
        let mut text = Text::new();
        text.value = "نص".to_owned();
        text.common.layer = "ملاحظات".to_owned();
        let text = document.add_entity(EntityType::Text(text)).unwrap();
        let path = save(&document, &folder, "utf8.dxf");
        let bytes = std::fs::read(&path).unwrap();
        let filtered = filter(&bytes, &HashSet::new()).expect("the UTF-8 drawing filters");
        let (loaded, _) = ecad::io::load_bytes_finalized(Path::new("filtered.dxf"), filtered.clone())
            .expect("the filtered drawing loads");
        let source = load(&path);
        assert_eq!(loaded.get_entity(column), source.get_entity(column));
        assert_eq!(loaded.get_entity(column).unwrap().common().layer, "أعمدة");
        assert!(loaded.get_entity(text).is_none());

        let value = "نص".as_bytes();
        let start = bytes
            .windows(value.len())
            .position(|window| window == value)
            .expect("the TEXT value is UTF-8");
        let mut ansi = bytes.clone();
        drop(ansi.splice(start..start + value.len(), [0xE9]));
        assert!(std::str::from_utf8(&ansi).is_err());
        assert_eq!(filter(&ansi, &HashSet::new()).unwrap(), filtered);

        let reply = begin(&path, &folder, "COLUMN", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        let reply = input(serde_json::json!({"kind":"point","point":[5,5,0]}));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["commit"]["added"].as_array().unwrap().len(), 1);
        let committed = load(Path::new(reply["commit"]["dxf"].as_str().unwrap()));
        assert_eq!(committed.model_space_entities().count(), 1);
        assert!(matches!(
            committed.model_space_entities().next(),
            Some(EntityType::Insert(_))
        ));
    }

    #[test]
    fn filter_keeps_comments_inside_entities_and_blocks_byte_for_byte() {
        let dxf = concat!(
            "0\nSECTION\n2\nENTITIES\n",
            "  999\n entities before \n",
            "0\nLINE\n5\nA\n",
            "  999\n entities after \n",
            "0\nENDSEC\n",
            "0\nSECTION\n2\nBLOCKS\n",
            "  999\n blocks before \n",
            "0\nBLOCK\n2\nUNREFERENCED\n",
            "0\nLINE\n5\nB\n",
            "  999\n blocks after \n",
            "0\nENDBLK\n0\nENDSEC\n0\nEOF\n",
        );
        let expected = concat!(
            "0\nSECTION\n2\nENTITIES\n",
            "  999\n entities before \n",
            "  999\n entities after \n",
            "0\nENDSEC\n",
            "0\nSECTION\n2\nBLOCKS\n",
            "  999\n blocks before \n",
            "0\nBLOCK\n2\nUNREFERENCED\n",
            "  999\n blocks after \n",
            "0\nENDBLK\n0\nENDSEC\n0\nEOF\n",
        );
        assert_eq!(
            filter(dxf.as_bytes(), &HashSet::new()).unwrap(),
            expected.as_bytes()
        );
    }

    #[test]
    fn filter_drops_a_utf8_bom_and_the_result_loads() {
        let dxf = b"\xEF\xBB\xBF0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n";
        for filtered in [
            filter(dxf, &HashSet::new()).unwrap(),
            filter_selection(dxf, &HashSet::new()).unwrap(),
        ] {
            assert_eq!(filtered.as_slice(), &dxf[3..]);
            ecad::io::load_bytes_finalized(Path::new("bom.dxf"), filtered)
                .expect("the filtered drawing loads without a BOM");
        }
    }

    #[test]
    fn filter_keeps_a_selected_dimensions_anonymous_block() {
        let folder = Folder::new("dimension-block");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let mut dimension =
            DimensionAligned::new(Vector3::ZERO, Vector3::new(5.0, 5.0, 0.0));
        dimension.definition_point = Vector3::new(0.0, 5.0, 0.0);
        dimension.base.definition_point = dimension.definition_point;
        let handle = document
            .add_entity(EntityType::Dimension(Dimension::Aligned(dimension)))
            .unwrap();
        let path = save(&document, &folder, "dimension.dxf");
        let source = load(&path);
        let Some(EntityType::Dimension(dimension)) = source.get_entity(handle) else {
            panic!("the saved DIMENSION exists");
        };
        let name = &dimension.base().block_name;
        assert!(name.starts_with("*D"));
        let expected = content(&source, name);
        assert!(!expected.is_empty());
        let filtered = filter(
            &std::fs::read(&path).unwrap(),
            &HashSet::from([handle.value()]),
        )
        .expect("the selected DIMENSION filters");
        let (loaded, _) = ecad::io::load_bytes_finalized(Path::new("filtered.dxf"), filtered)
            .expect("the filtered drawing loads");
        assert_eq!(loaded.get_entity(handle), source.get_entity(handle));
        assert_eq!(content(&loaded, name), expected);
    }

    #[test]
    fn filter_rejects_binary_and_garbage() {
        assert!(filter(b"AutoCAD Binary DXF\r\n\x1a\0", &HashSet::new()).is_err());
        assert!(filter(b"not a drawing", &HashSet::new()).is_err());
    }

    #[test]
    fn filter_keeps_the_mark_catalogue_beside_the_style_record() {
        use ecad::structural::marks::{self, MarkKey, Marks};
        let folder = Folder::new("marks-filter");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let mut marks = Marks::default();
        for kind in [
            StructKind::Column {
                width_cm: 30.0,
                depth_cm: 60.0,
                state: ecad::structural::ColumnState::Continuous,
                rebar: None,
            },
            StructKind::Beam {
                width_cm: 25.0,
                depth_cm: 60.0,
                kind: ecad::structural::BeamKind::Hidden,
                upper_cm: 0.0,
                rebar: None,
            },
        ] {
            marks.mark_for(MarkKey::of(&kind).unwrap()).unwrap();
        }
        marks.set_labels_on(true);
        marks::write(&mut document, &marks).unwrap();
        let path = save(&document, &folder, "marks.dxf");
        let bytes = std::fs::read(&path).unwrap();
        for selection in [HashSet::new(), HashSet::from([1])] {
            let filtered = if selection.is_empty() {
                filter(&bytes, &selection)
            } else {
                filter_selection(&bytes, &selection)
            }
            .expect("the ASCII drawing filters");
            let (loaded, _) = ecad::io::load_bytes_finalized(Path::new("filtered.dxf"), filtered)
                .expect("the filtered drawing loads");
            assert_eq!(marks::read(&loaded), Ok(Some(marks.clone())));
            assert!(marks::labels_on(&loaded));
        }
    }
}
