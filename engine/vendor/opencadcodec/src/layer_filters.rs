//! Layer filters of the Layer Properties Manager, stored the way AutoCAD 2018
//! writes them (reference: `plan/autocad/ref/layer-filters-2018.dxf`):
//!
//! - `ACLYDICTIONARY`, in the named-objects dictionary, holds one XRECORD per
//!   filter under keys `*A1`, `*A2` ...: a property filter (marker
//!   `AcLyLayerFilter`, name in 300, expression in 301) or a group filter
//!   (marker `AcLyLayerGroup`, name in 300, one 330 per member layer).
//! - `ACAD_LAYERFILTERS`, also in the named-objects dictionary, keeps the older
//!   record of each property filter under the filter's name.
//!
//! Filters are plain records here: which layers a filter shows is decided by the
//! application, which evaluates the expression.

use crate::objects::{Dictionary, DictionaryCloningFlags, ObjectType, XRecord, XRecordEntry};
use crate::types::Handle;
use crate::CadDocument;

const LAYER_FILTER_DICTIONARY: &str = "ACLYDICTIONARY";
const LEGACY_LAYER_FILTER_DICTIONARY: &str = "ACAD_LAYERFILTERS";
const PROPERTY_MARKER: &str = "AcLyLayerFilter";
const GROUP_MARKER: &str = "AcLyLayerGroup";

/// What a layer filter selects.
#[derive(Debug, Clone, PartialEq)]
pub enum LayerFilterKind {
    /// The layers whose properties match `expression`, as typed, e.g. `NAME=="E-*"`.
    Property { expression: String },
    /// A hand-picked group of layers, by layer handle.
    Group { members: Vec<Handle> },
}

/// One layer filter of the drawing.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerFilter {
    pub name: String,
    pub kind: LayerFilterKind,
    /// The filter records nested under this property filter: the 330 references
    /// its record holds, each the handle of another filter record of the same
    /// dictionary. They are kept as stored, and a filter that nests them shows
    /// them flat too. A group filter's 330 references are its member layers, so
    /// `nested` is written for property filters only.
    pub nested: Vec<Handle>,
}

impl CadDocument {
    /// The drawing's layer filters, in the order they are stored.
    pub fn layer_filters(&self) -> Vec<LayerFilter> {
        self.layer_filter_records()
            .into_iter()
            .map(|(_, filter)| filter)
            .collect()
    }

    /// The drawing's layer filters in stored order, each with the handle of its
    /// record. A filter's `nested` handles are these record handles.
    pub fn layer_filter_records(&self) -> Vec<(Handle, LayerFilter)> {
        let Some(dictionary_handle) = self.named_dictionary_handle(LAYER_FILTER_DICTIONARY) else {
            return Vec::new();
        };
        let Some(ObjectType::Dictionary(dictionary)) = self.objects.get(&dictionary_handle) else {
            return Vec::new();
        };
        dictionary
            .entries
            .iter()
            .filter_map(|(_, handle)| match self.objects.get(handle) {
                Some(ObjectType::XRecord(record)) => {
                    decode_layer_filter(record).map(|filter| (*handle, filter))
                }
                _ => None,
            })
            .collect()
    }

    /// Creates the filter, or replaces the filter of the same name (names ignore
    /// case). Returns the handle of its record.
    pub fn store_layer_filter(&mut self, filter: LayerFilter) -> Handle {
        let dictionary_handle = self.ensure_named_dictionary(LAYER_FILTER_DICTIONARY);
        let (key, record_handle) = match self.layer_filter_entry(dictionary_handle, &filter.name) {
            Some(existing) => existing,
            None => {
                let key = match self.objects.get(&dictionary_handle) {
                    Some(ObjectType::Dictionary(dictionary)) => next_layer_filter_key(dictionary),
                    _ => "*A1".to_string(),
                };
                (key, self.allocate_handle())
            }
        };

        self.write_layer_filter_record(record_handle, dictionary_handle, &filter);
        let is_property = matches!(filter.kind, LayerFilterKind::Property { .. });
        if let Some(ObjectType::Dictionary(dictionary)) = self.objects.get_mut(&dictionary_handle) {
            let position = dictionary
                .entries
                .iter()
                .position(|(entry_key, _)| entry_key == &key);
            match position {
                Some(index) => dictionary.entries[index].1 = record_handle,
                None => dictionary.add_entry(key, record_handle),
            }
        }

        self.store_legacy_layer_filter(&filter.name, &filter.kind, is_property);
        record_handle
    }

    /// Deletes the named filter and its legacy record. The filters nested under
    /// it stay, shown flat, and the filters that nested it no longer refer to it.
    /// Returns `false` when there is no such filter.
    pub fn delete_layer_filter(&mut self, name: &str) -> bool {
        let Some(dictionary_handle) = self.named_dictionary_handle(LAYER_FILTER_DICTIONARY) else {
            return false;
        };
        let Some((key, record_handle)) = self.layer_filter_entry(dictionary_handle, name) else {
            return false;
        };
        if let Some(ObjectType::Dictionary(dictionary)) = self.objects.get_mut(&dictionary_handle) {
            dictionary
                .entries
                .retain(|(entry_key, _)| entry_key != &key);
        }
        self.objects.remove(&record_handle);
        self.remove_legacy_layer_filter(name);
        let parents: Vec<LayerFilter> = self
            .layer_filters()
            .into_iter()
            .filter(|filter| filter.nested.contains(&record_handle))
            .collect();
        for mut parent in parents {
            parent.nested.retain(|handle| *handle != record_handle);
            self.store_layer_filter(parent);
        }
        true
    }

    /// Renames the filter `old` to `new` in place: its record keeps its handle, so
    /// the filters nested under it and the filters that nest it are unchanged.
    /// Returns `false` when there is no filter called `old`.
    pub fn rename_layer_filter(&mut self, old: &str, new: &str) -> bool {
        let Some(dictionary_handle) = self.named_dictionary_handle(LAYER_FILTER_DICTIONARY) else {
            return false;
        };
        let Some((_, record_handle)) = self.layer_filter_entry(dictionary_handle, old) else {
            return false;
        };
        let Some(ObjectType::XRecord(record)) = self.objects.get(&record_handle) else {
            return false;
        };
        let Some(mut filter) = decode_layer_filter(record) else {
            return false;
        };
        filter.name = new.to_string();
        self.remove_legacy_layer_filter(old);
        self.write_layer_filter_record(record_handle, dictionary_handle, &filter);
        let is_property = matches!(filter.kind, LayerFilterKind::Property { .. });
        self.store_legacy_layer_filter(&filter.name, &filter.kind, is_property);
        true
    }

    /// Writes the record of `filter` under `handle`, owned by `dictionary`.
    fn write_layer_filter_record(
        &mut self,
        handle: Handle,
        dictionary: Handle,
        filter: &LayerFilter,
    ) {
        let mut record = XRecord::new();
        record.handle = handle;
        record.owner = dictionary;
        record.reactors = vec![dictionary];
        record.cloning_flags = DictionaryCloningFlags::KeepExisting;
        for entry in encode_layer_filter(filter) {
            record.add_entry(entry);
        }
        self.objects.insert(handle, ObjectType::XRecord(record));
    }

    /// Drops the legacy record that the filter called `name` keeps, if it has one.
    fn remove_legacy_layer_filter(&mut self, name: &str) {
        let Some(legacy) = self.named_dictionary_handle(LEGACY_LAYER_FILTER_DICTIONARY) else {
            return;
        };
        let Some((legacy_key, legacy_handle)) = self.layer_filter_entry_by_key(legacy, name) else {
            return;
        };
        if let Some(ObjectType::Dictionary(dictionary)) = self.objects.get_mut(&legacy) {
            dictionary
                .entries
                .retain(|(entry_key, _)| entry_key != &legacy_key);
        }
        self.objects.remove(&legacy_handle);
    }

    /// Writes the older per-filter record of a property filter, or drops the one
    /// a group filter of that name had.
    fn store_legacy_layer_filter(&mut self, name: &str, kind: &LayerFilterKind, is_property: bool) {
        let legacy = if is_property {
            self.ensure_named_dictionary(LEGACY_LAYER_FILTER_DICTIONARY)
        } else {
            match self.named_dictionary_handle(LEGACY_LAYER_FILTER_DICTIONARY) {
                Some(handle) => handle,
                None => return,
            }
        };
        let existing = self.layer_filter_entry_by_key(legacy, name);
        if !is_property {
            if let Some((key, handle)) = existing {
                if let Some(ObjectType::Dictionary(dictionary)) = self.objects.get_mut(&legacy) {
                    dictionary
                        .entries
                        .retain(|(entry_key, _)| entry_key != &key);
                }
                self.objects.remove(&handle);
            }
            return;
        }
        let LayerFilterKind::Property { expression } = kind else {
            return;
        };
        let (key, handle) = match existing {
            Some((key, handle)) => (key, handle),
            None => (name.to_string(), self.allocate_handle()),
        };
        let mut record = XRecord::new();
        record.handle = handle;
        record.owner = legacy;
        record.reactors = vec![legacy];
        record.cloning_flags = DictionaryCloningFlags::KeepExisting;
        for entry in [
            XRecordEntry::string(1, name),
            XRecordEntry::string(1, legacy_name_pattern(expression)),
            XRecordEntry::string(1, "*"),
            XRecordEntry::string(1, "*"),
            XRecordEntry::int16(70, 0),
            XRecordEntry::string(1, "*"),
            XRecordEntry::string(1, "*"),
            XRecordEntry::string(1001, "ACAD"),
            XRecordEntry::string(1000, format!("( {expression} )")),
        ] {
            record.add_entry(entry);
        }
        self.objects.insert(handle, ObjectType::XRecord(record));
        if let Some(ObjectType::Dictionary(dictionary)) = self.objects.get_mut(&legacy) {
            if !dictionary
                .entries
                .iter()
                .any(|(entry_key, _)| entry_key == &key)
            {
                dictionary.add_entry(key, handle);
            }
        }
    }

    fn named_dictionary_handle(&self, key: &str) -> Option<Handle> {
        match self.objects.get(&self.header.named_objects_dict_handle) {
            Some(ObjectType::Dictionary(root)) => root.get(key),
            _ => None,
        }
    }

    /// The dictionary under `key` in the named-objects dictionary, created when missing.
    fn ensure_named_dictionary(&mut self, key: &str) -> Handle {
        if let Some(handle) = self.named_dictionary_handle(key) {
            if matches!(self.objects.get(&handle), Some(ObjectType::Dictionary(_))) {
                return handle;
            }
        }
        let root = self.header.named_objects_dict_handle;
        let handle = self.allocate_handle();
        let mut dictionary = Dictionary::new();
        dictionary.handle = handle;
        dictionary.owner = root;
        dictionary.reactors = vec![root];
        self.objects
            .insert(handle, ObjectType::Dictionary(dictionary));
        if let Some(ObjectType::Dictionary(root_dictionary)) = self.objects.get_mut(&root) {
            let position = root_dictionary
                .entries
                .iter()
                .position(|(entry_key, _)| entry_key.eq_ignore_ascii_case(key));
            match position {
                Some(index) => root_dictionary.entries[index].1 = handle,
                None => root_dictionary.add_entry(key, handle),
            }
        }
        handle
    }

    /// The dictionary entry of the filter called `name`, in `dictionary`.
    fn layer_filter_entry(&self, dictionary: Handle, name: &str) -> Option<(String, Handle)> {
        let Some(ObjectType::Dictionary(dictionary)) = self.objects.get(&dictionary) else {
            return None;
        };
        dictionary
            .entries
            .iter()
            .find_map(|(key, handle)| match self.objects.get(handle) {
                Some(ObjectType::XRecord(record))
                    if decode_layer_filter(record)
                        .is_some_and(|filter| filter.name.eq_ignore_ascii_case(name)) =>
                {
                    Some((key.clone(), *handle))
                }
                _ => None,
            })
    }

    /// The entry of `dictionary` whose key is `name` (keys ignore case).
    fn layer_filter_entry_by_key(
        &self,
        dictionary: Handle,
        name: &str,
    ) -> Option<(String, Handle)> {
        match self.objects.get(&dictionary) {
            Some(ObjectType::Dictionary(dictionary)) => dictionary
                .entries
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .cloned(),
            _ => None,
        }
    }
}

fn decode_layer_filter(record: &XRecord) -> Option<LayerFilter> {
    let marker = entry_string(&record.entries, 1)?;
    let name = entry_string(&record.entries, 300)?.to_string();
    let references = || -> Vec<Handle> {
        record
            .entries
            .iter()
            .filter(|entry| entry.code == 330)
            .filter_map(|entry| entry.value.as_handle())
            .collect()
    };
    let (kind, nested) = match marker {
        PROPERTY_MARKER => (
            LayerFilterKind::Property {
                expression: entry_string(&record.entries, 301)
                    .unwrap_or_default()
                    .to_string(),
            },
            references(),
        ),
        GROUP_MARKER => (
            LayerFilterKind::Group {
                members: references(),
            },
            Vec::new(),
        ),
        _ => return None,
    };
    Some(LayerFilter { name, kind, nested })
}

fn encode_layer_filter(filter: &LayerFilter) -> Vec<XRecordEntry> {
    match &filter.kind {
        LayerFilterKind::Property { expression } => {
            let mut entries = vec![
                XRecordEntry::string(1, PROPERTY_MARKER),
                XRecordEntry::int32(90, 1),
                XRecordEntry::string(300, filter.name.clone()),
                XRecordEntry::string(301, expression.clone()),
            ];
            entries.extend(
                filter
                    .nested
                    .iter()
                    .map(|nested| XRecordEntry::handle(330, *nested)),
            );
            entries
        }
        LayerFilterKind::Group { members } => {
            let mut entries = vec![
                XRecordEntry::bool(290, true),
                XRecordEntry::string(1, GROUP_MARKER),
                XRecordEntry::int32(90, 1),
                XRecordEntry::string(300, filter.name.clone()),
            ];
            entries.extend(
                members
                    .iter()
                    .map(|member| XRecordEntry::handle(330, *member)),
            );
            entries
        }
    }
}

/// The name pattern the older record keeps: `NAME=="E-*"` leaves `E-*`, any other
/// expression leaves `*`, which the older releases read as every layer.
fn legacy_name_pattern(expression: &str) -> String {
    expression
        .trim()
        .strip_prefix("NAME==")
        .map(str::trim)
        .and_then(|quoted| quoted.strip_prefix('"')?.strip_suffix('"'))
        .map(str::to_string)
        .unwrap_or_else(|| "*".to_string())
}

/// The next free `*A<n>` key of an `ACLYDICTIONARY`.
fn next_layer_filter_key(dictionary: &Dictionary) -> String {
    let highest = dictionary
        .entries
        .iter()
        .filter_map(|(key, _)| key.strip_prefix("*A")?.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    format!("*A{}", highest + 1)
}

fn entry_string(entries: &[XRecordEntry], code: i32) -> Option<&str> {
    entries
        .iter()
        .find(|entry| entry.code == code)
        .and_then(|entry| entry.value.as_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::dwg::{DwgReader, DwgWriter};
    use crate::io::dxf::{DxfReader, DxfWriter};
    use crate::types::DxfVersion;
    use std::io::Cursor;

    /// A property filter and a group filter of one layer, as AutoCAD 2018 holds them.
    fn sample() -> CadDocument {
        let mut document = CadDocument::new();
        let mut arch = crate::tables::Layer::new("ARCH");
        arch.handle = document.allocate_handle();
        let arch_handle = arch.handle;
        let _ = document.layers.add(arch);
        document.store_layer_filter(LayerFilter {
            name: "ELEC".to_string(),
            kind: LayerFilterKind::Property {
                expression: "NAME==\"E-*\"".to_string(),
            },
            nested: Vec::new(),
        });
        document.store_layer_filter(LayerFilter {
            name: "ARCH".to_string(),
            kind: LayerFilterKind::Group {
                members: vec![arch_handle],
            },
            nested: Vec::new(),
        });
        document
    }

    fn nested_of(document: &CadDocument, name: &str) -> Vec<Handle> {
        document
            .layer_filters()
            .into_iter()
            .find(|filter| filter.name == name)
            .map(|filter| filter.nested)
            .unwrap_or_default()
    }

    #[test]
    fn a_filter_nested_under_another_keeps_its_reference_through_round_trips_and_edits() {
        let mut document = sample();
        let child = document.store_layer_filter(LayerFilter {
            name: "ELEC-LIGHT".to_string(),
            kind: LayerFilterKind::Property {
                expression: "NAME==\"E-L*\"".to_string(),
            },
            nested: Vec::new(),
        });
        document.store_layer_filter(LayerFilter {
            name: "ELEC".to_string(),
            kind: LayerFilterKind::Property {
                expression: "NAME==\"E-*\"".to_string(),
            },
            nested: vec![child],
        });

        let bytes = DxfWriter::new(&document).write_to_vec().unwrap();
        let decoded = DxfReader::from_reader(Cursor::new(bytes))
            .unwrap()
            .read()
            .unwrap();
        assert_eq!(nested_of(&decoded, "ELEC"), vec![child]);
        assert_eq!(
            decoded.layer_filters().len(),
            3,
            "the nested filter is listed too"
        );

        document.version = DxfVersion::AC1024;
        let bytes = DwgWriter::write_to_vec(&document).unwrap();
        let decoded = DwgReader::from_stream(Cursor::new(bytes)).read().unwrap();
        assert_eq!(nested_of(&decoded, "ELEC"), vec![child]);

        // Storing the parent again, as an edit of its expression does, keeps the reference.
        let mut parent = document
            .layer_filters()
            .into_iter()
            .find(|filter| filter.name == "ELEC")
            .unwrap();
        parent.kind = LayerFilterKind::Property {
            expression: "NAME==\"E-E*\"".to_string(),
        };
        document.store_layer_filter(parent);
        assert_eq!(nested_of(&document, "ELEC"), vec![child]);

        // Renaming the nested filter keeps its record, so the parent still refers to it.
        assert!(document.rename_layer_filter("ELEC-LIGHT", "ELEC-LAMP"));
        assert_eq!(nested_of(&document, "ELEC"), vec![child]);
        assert_eq!(
            legacy_entry_count(&document),
            2,
            "ELEC and ELEC-LAMP each keep one legacy record"
        );

        // Deleting the nested filter takes its reference out of the parent.
        assert!(document.delete_layer_filter("ELEC-LAMP"));
        assert!(nested_of(&document, "ELEC").is_empty());
        assert_eq!(document.layer_filters().len(), 2);
    }

    #[test]
    fn filters_survive_a_dxf_round_trip() {
        let document = sample();
        let bytes = DxfWriter::new(&document).write_to_vec().unwrap();
        let decoded = DxfReader::from_reader(Cursor::new(bytes))
            .unwrap()
            .read()
            .unwrap();
        assert_eq!(decoded.layer_filters(), document.layer_filters());
        assert_eq!(decoded.layer_filters().len(), 2);
        assert!(decoded
            .named_dictionary_handle(LEGACY_LAYER_FILTER_DICTIONARY)
            .is_some());
    }

    #[test]
    fn filters_survive_a_dwg_round_trip() {
        let mut document = sample();
        document.version = DxfVersion::AC1024;
        let bytes = DwgWriter::write_to_vec(&document).unwrap();
        let decoded = DwgReader::from_stream(Cursor::new(bytes)).read().unwrap();
        assert_eq!(decoded.layer_filters(), document.layer_filters());
        assert_eq!(decoded.layer_filters().len(), 2);
    }

    #[test]
    fn storing_a_name_again_replaces_the_filter_and_delete_drops_its_legacy_record() {
        let mut document = sample();
        document.store_layer_filter(LayerFilter {
            name: "elec".to_string(),
            kind: LayerFilterKind::Property {
                expression: "NAME==\"W-*\"".to_string(),
            },
            nested: Vec::new(),
        });
        let filters = document.layer_filters();
        assert_eq!(filters.len(), 2, "a name ignoring case is the same filter");
        assert_eq!(
            filters[0].kind,
            LayerFilterKind::Property {
                expression: "NAME==\"W-*\"".to_string()
            }
        );
        assert_eq!(legacy_entry_count(&document), 1);

        assert!(document.delete_layer_filter("ELEC"));
        assert!(!document.delete_layer_filter("ELEC"));
        assert_eq!(document.layer_filters().len(), 1);
        assert_eq!(legacy_entry_count(&document), 0);
    }

    fn legacy_entry_count(document: &CadDocument) -> usize {
        match document
            .named_dictionary_handle(LEGACY_LAYER_FILTER_DICTIONARY)
            .and_then(|handle| document.objects.get(&handle))
        {
            Some(ObjectType::Dictionary(dictionary)) => dictionary.entries.len(),
            _ => 0,
        }
    }

    #[test]
    fn the_legacy_name_pattern_is_the_name_of_a_plain_name_expression() {
        assert_eq!(legacy_name_pattern("NAME==\"E-*\""), "E-*");
        assert_eq!(legacy_name_pattern("NOT FROZEN"), "*");
    }
}
