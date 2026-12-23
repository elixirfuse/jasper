//! Iteratively reads the object graph (port of `objects.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::super::errors::{OneNoteError, OrResult};
use super::binary::{read_guid, read_uint16, read_uint32, read_uint64, EMPTY_GUID};
use super::constants::file_node_id;
use super::file_header::ExtendedGuid;
use super::file_node_list::{FileNode, FileNodeList};
use super::options::ReaderOptions;
use super::property_set::{read_property_set, PropertySet};
use std::collections::{HashMap, HashSet};

const FILE_DATA_HEADER: &str = "bde316e7-2665-4511-a4c4-8d4d0b7a9eac";
const FILE_DATA_FOOTER: &str = "71fba722-0f79-4a0b-bb13-899256426b24";

/// A root object declared for one revision role.
#[derive(Debug, Clone)]
pub struct RootObjectReference {
    pub object_id: ExtendedGuid,
    pub role: u32,
}

/// One revision-role association, ordered by appearance.
#[derive(Debug, Clone)]
pub struct RoleAssociation {
    pub context_id: Option<ExtendedGuid>,
    pub role: u32,
    pub order: u64,
}

/// One revision manifest from the revision manifest lists.
#[derive(Debug, Clone)]
pub struct RevisionManifest {
    pub id: ExtendedGuid,
    pub dependency_id: Option<ExtendedGuid>,
    pub role: u32,
    pub is_encrypted: bool,
    pub context_id: Option<ExtendedGuid>,
    pub object_space_id: Option<ExtendedGuid>,
    pub root_objects: Vec<RootObjectReference>,
    pub role_associations: Vec<RoleAssociation>,
}

/// One revision-store object declaration.
#[derive(Debug, Clone)]
pub struct RevisionStoreObject {
    pub id: ExtendedGuid,
    pub jcid: u32,
    pub reference_count: u32,
    pub revision_id: Option<ExtendedGuid>,
    pub is_revision: bool,
    pub property_set: Option<PropertySet>,
    pub file_data_reference: Option<String>,
    pub file_extension: Option<String>,
}

/// One materialized embedded asset payload.
#[derive(Debug, Clone)]
pub struct FileDataStoreObject {
    pub reference_id: String,
    pub payload: Vec<u8>,
}

/// The object graph of one revision store.
#[derive(Debug, Clone, Default)]
pub struct ObjectGraph {
    pub revisions: Vec<RevisionManifest>,
    pub objects: Vec<RevisionStoreObject>,
    pub file_data_objects: Vec<FileDataStoreObject>,
}

/// Stable identity string of an ExtendedGUID (`guid:index`).
pub fn key_of(id: &ExtendedGuid) -> String {
    format!("{}:{}", id.identifier, id.value)
}

pub fn is_empty_guid(id: &ExtendedGuid) -> bool {
    id.identifier == EMPTY_GUID && id.value == 0
}

fn read_extended_guid_at(data: &[u8], offset: u64) -> OrResult<ExtendedGuid> {
    Ok(ExtendedGuid {
        identifier: read_guid(data, offset)?,
        value: read_uint32(data, offset + 16)?,
        encoded_length: 20,
    })
}

fn resolve_compact_id(
    data: &[u8],
    offset: u64,
    global_ids: &HashMap<u32, String>,
    absolute_offset: u64,
) -> OrResult<ExtendedGuid> {
    let compact = read_uint32(data, offset)?;
    let identifier = global_ids.get(&(compact >> 8)).ok_or_else(|| {
        OneNoteError::at(
            "ONENOTE_COMPACT_ID",
            "A CompactID references a missing global-identification table entry.",
            absolute_offset,
        )
    })?;

    Ok(ExtendedGuid {
        identifier: identifier.clone(),
        value: compact & 0xff,
        encoded_length: 4,
    })
}

fn read_byte(data: &[u8], offset: u64) -> OrResult<u8> {
    if offset >= data.len() as u64 {
        return Err(OneNoteError::at(
            "ONENOTE_TRUNCATED_STRUCTURE",
            "The OneNote file ended before a required structure could be read.",
            offset,
        ));
    }
    Ok(data[offset as usize])
}

fn read_storage_string(
    data: &[u8],
    position: u64,
    absolute_offset: u64,
) -> OrResult<(String, u64)> {
    let character_count = read_uint32(data, position)?;
    let position = position + 4;

    let bytes = character_count as u64 * 2;
    if character_count > 0x3fff_ffff || position > data.len() as u64 - bytes.min(data.len() as u64)
    {
        return Err(OneNoteError::at(
            "ONENOTE_STORAGE_STRING",
            "A StringInStorageBuffer length exceeds its containing structure.",
            absolute_offset + position - 4,
        ));
    }

    let start = position as usize;
    let end = start + bytes as usize;
    if end > data.len() {
        return Err(OneNoteError::at(
            "ONENOTE_STORAGE_STRING",
            "A StringInStorageBuffer length exceeds its containing structure.",
            absolute_offset + position - 4,
        ));
    }

    let value = utf16le_decode(&data[start..end]);
    Ok((value, end as u64))
}

/// Decodes UTF-16LE bytes, replacing lone surrogates.
pub(crate) fn utf16le_decode(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Encodes a string as UTF-16LE.
#[allow(dead_code)]
pub(crate) fn utf16le_encode(value: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len() * 2);
    for unit in value.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

struct ListFrame<'a> {
    list: &'a FileNodeList,
    global_ids: HashMap<u32, String>,
    current_revision: Option<ExtendedGuid>,
    current_object_space: Option<ExtendedGuid>,
    next_node_index: usize,
}

struct GraphReader<'a> {
    file: &'a [u8],
    declared_file_length: u64,
    options: &'a ReaderOptions,
    result: ObjectGraph,
    visited: HashSet<u64>,
    known_revisions: HashMap<String, RevisionManifest>,
    known_jcids: HashMap<String, u32>,
    next_role_association_order: u64,
    total_asset_bytes: u64,
    total_object_bytes: u64,
}

impl<'a> GraphReader<'a> {
    fn process_list(&mut self, list: &'a FileNodeList) -> OrResult<()> {
        if !self.visited.insert(list.offset) {
            return Ok(());
        }

        let mut frames: Vec<ListFrame<'a>> = vec![ListFrame {
            list,
            global_ids: HashMap::new(),
            current_revision: None,
            current_object_space: None,
            next_node_index: 0,
        }];

        while let Some(frame) = frames.last_mut() {
            if frame.next_node_index >= frame.list.nodes.len() {
                frames.pop();
                continue;
            }

            let node = &frame.list.nodes[frame.next_node_index];
            frame.next_node_index += 1;
            let referenced = node.referenced_list;
            let node_id = node.id;
            self.process_node(node, frame)?;

            if let Some(child_index) = referenced {
                // The caller hands us indices into `lists`; resolve through
                // the closure-provided resolver below via `referenced_list`.
                let child = self.resolve_list_child(list, child_index)?;
                if self.visited.insert(child.offset) {
                    let inherited = if node_id == file_node_id::OBJECT_GROUP_LIST_REFERENCE {
                        frame.current_revision.clone()
                    } else {
                        None
                    };
                    frames.push(ListFrame {
                        list: child,
                        global_ids: HashMap::new(),
                        current_revision: inherited.clone(),
                        current_object_space: inherited
                            .as_ref()
                            .and_then(|id| self.known_revisions.get(&key_of(id)))
                            .and_then(|m| m.object_space_id.clone()),
                        next_node_index: 0,
                    });
                }
            }
        }

        Ok(())
    }

    fn resolve_list_child<'l>(
        &self,
        parent: &'l FileNodeList,
        index: usize,
    ) -> OrResult<&'l FileNodeList> {
        let _ = parent;
        let _ = index;
        unreachable!("resolve_list_child is replaced at call sites")
    }

    fn process_node(&mut self, node: &FileNode, frame: &mut ListFrame<'a>) -> OrResult<()> {
        let data = &self.file[node.data.start..node.data.end];
        match node.id {
            file_node_id::REVISION_MANIFEST_LIST_START => {
                frame.current_object_space = Some(read_extended_guid_at(data, 0)?);
            }

            file_node_id::REVISION_MANIFEST_START4
            | file_node_id::REVISION_MANIFEST_START6
            | file_node_id::REVISION_MANIFEST_START7 => {
                let mut revision = self.read_revision_manifest(node, data)?;
                revision.object_space_id = frame.current_object_space.clone();
                revision.role_associations.push(RoleAssociation {
                    context_id: revision.context_id.clone(),
                    role: revision.role,
                    order: self.next_role_association_order,
                });
                self.next_role_association_order += 1;

                if self.known_revisions.contains_key(&key_of(&revision.id)) {
                    return Err(OneNoteError::at(
                        "ONENOTE_REVISION_ID",
                        "A revision manifest identifier is duplicated.",
                        node.file_offset,
                    ));
                }

                self.known_revisions
                    .insert(key_of(&revision.id), revision.clone());
                frame.current_revision = Some(revision.id.clone());
                self.result.revisions.push(revision);
            }

            file_node_id::REVISION_ROLE_DECLARATION => {
                self.read_revision_role_declaration(
                    node,
                    data,
                    &frame.current_object_space,
                    false,
                )?;
            }
            file_node_id::REVISION_ROLE_AND_CONTEXT_DECLARATION => {
                self.read_revision_role_declaration(node, data, &frame.current_object_space, true)?;
            }

            file_node_id::GLOBAL_ID_TABLE_START | file_node_id::GLOBAL_ID_TABLE_START2 => {
                frame.global_ids.clear();
            }
            file_node_id::GLOBAL_ID_TABLE_ENTRY => {
                read_global_id_entry(node, data, &mut frame.global_ids)?;
            }

            file_node_id::ROOT_OBJECT_REFERENCE2 | file_node_id::ROOT_OBJECT_REFERENCE3 => {
                if let Some(revision) = frame.current_revision.clone() {
                    read_root_reference(
                        node,
                        data,
                        &frame.global_ids,
                        self.known_revision_mut(&revision),
                    )?;
                }
            }

            file_node_id::OBJECT_DECLARATION_WITH_REF_COUNT
            | file_node_id::OBJECT_DECLARATION_WITH_REF_COUNT2
            | file_node_id::OBJECT_DECLARATION2_REF_COUNT
            | file_node_id::OBJECT_DECLARATION2_LARGE_REF_COUNT
            | file_node_id::READ_ONLY_OBJECT_DECLARATION2_REF_COUNT
            | file_node_id::READ_ONLY_OBJECT_DECLARATION2_LARGE_REF_COUNT
            | file_node_id::OBJECT_REVISION_WITH_REF_COUNT
            | file_node_id::OBJECT_REVISION_WITH_REF_COUNT2 => {
                self.read_object(
                    node,
                    data,
                    &frame.global_ids,
                    frame.current_revision.as_ref(),
                )?;
            }

            file_node_id::OBJECT_DECLARATION_FILE_DATA3_REF_COUNT
            | file_node_id::OBJECT_DECLARATION_FILE_DATA3_LARGE_REF_COUNT => {
                self.read_file_data_declaration(
                    node,
                    data,
                    &frame.global_ids,
                    frame.current_revision.as_ref(),
                )?;
            }

            file_node_id::FILE_DATA_STORE_OBJECT_REFERENCE => {
                self.read_file_data_store_object(node, data)?;
            }

            _ => {}
        }
        Ok(())
    }

    fn known_revision_mut(&mut self, id: &ExtendedGuid) -> &mut RevisionManifest {
        self.known_revisions
            .get_mut(&key_of(id))
            .expect("revision known")
    }

    fn read_revision_manifest(&self, node: &FileNode, data: &[u8]) -> OrResult<RevisionManifest> {
        let id = read_extended_guid_at(data, 0)?;
        let dependency = read_extended_guid_at(data, 20)?;
        let role_offset: u64 = if node.id == file_node_id::REVISION_MANIFEST_START4 {
            48
        } else {
            40
        };

        let mut manifest = RevisionManifest {
            id,
            dependency_id: if is_empty_guid(&dependency) {
                None
            } else {
                Some(dependency)
            },
            role: read_uint32(data, role_offset)?,
            is_encrypted: read_uint16(data, role_offset + 4)? != 0,
            context_id: None,
            object_space_id: None,
            root_objects: Vec::new(),
            role_associations: Vec::new(),
        };

        if node.id == file_node_id::REVISION_MANIFEST_START7 {
            manifest.context_id = Some(read_extended_guid_at(data, 46)?);
        }
        Ok(manifest)
    }

    fn read_revision_role_declaration(
        &mut self,
        node: &FileNode,
        data: &[u8],
        current_object_space: &Option<ExtendedGuid>,
        includes_context: bool,
    ) -> OrResult<()> {
        let revision_id = read_extended_guid_at(data, 0)?;
        let role = read_uint32(data, 20)?;

        if role > 0xffff {
            return Err(OneNoteError::at(
                "ONENOTE_REVISION_ROLE",
                "A revision-role label has nonzero reserved high bytes.",
                node.file_offset + 20,
            ));
        }

        let revision = self.known_revisions.get(&key_of(&revision_id)).ok_or_else(|| {
            OneNoteError::at(
                "ONENOTE_REVISION_ROLE_TARGET",
                "A revision-role declaration does not reference a preceding revision in the current object space.",
                node.file_offset,
            )
        })?;
        let space_matches = match (&current_object_space, &revision.object_space_id) {
            (Some(current), Some(space)) => key_of(current) == key_of(space),
            _ => false,
        };
        if !space_matches {
            return Err(OneNoteError::at(
                "ONENOTE_REVISION_ROLE_TARGET",
                "A revision-role declaration does not reference a preceding revision in the current object space.",
                node.file_offset,
            ));
        }

        let mut context_id: Option<ExtendedGuid> = None;
        if includes_context {
            let context = read_extended_guid_at(data, 24)?;
            if !is_empty_guid(&context) {
                context_id = Some(context);
            }
        }

        let revision = self.known_revisions.get_mut(&key_of(&revision_id)).unwrap();
        revision.role_associations.push(RoleAssociation {
            context_id,
            role,
            order: self.next_role_association_order,
        });
        self.next_role_association_order += 1;
        Ok(())
    }

    fn read_object(
        &mut self,
        node: &FileNode,
        data: &[u8],
        global_ids: &HashMap<u32, String>,
        revision: Option<&ExtendedGuid>,
    ) -> OrResult<()> {
        if self.result.objects.len() as u64 >= self.options.max_objects {
            return Err(OneNoteError::at(
                "ONENOTE_OBJECT_LIMIT",
                "The object declaration limit was exceeded.",
                node.file_offset,
            ));
        }
        let reference = node
            .chunk_reference
            .filter(|r| !r.is_nil && !(r.offset == 0 && r.length == 0))
            .ok_or_else(|| {
                OneNoteError::at(
                    "ONENOTE_OBJECT_REFERENCE",
                    "An object declaration does not reference object data.",
                    node.file_offset,
                )
            })?;

        let body_offset = reference.encoded_length as u64;
        let id = resolve_compact_id(
            data,
            body_offset,
            global_ids,
            node.file_offset + body_offset,
        )?;
        let is_revision = node.id == file_node_id::OBJECT_REVISION_WITH_REF_COUNT
            || node.id == file_node_id::OBJECT_REVISION_WITH_REF_COUNT2;

        let jcid: u32;

        let reference_count: u32 = if node.id == file_node_id::OBJECT_DECLARATION_WITH_REF_COUNT
            || node.id == file_node_id::OBJECT_DECLARATION_WITH_REF_COUNT2
        {
            jcid = 0x0002_0001;
            let count_offset = body_offset + 10;
            if node.id == file_node_id::OBJECT_DECLARATION_WITH_REF_COUNT {
                read_byte(data, count_offset)? as u32
            } else {
                read_uint32(data, count_offset)?
            }
        } else if is_revision {
            jcid = self.known_jcids.get(&key_of(&id)).copied().unwrap_or(0);
            let flags_offset = body_offset + 4;
            if node.id == file_node_id::OBJECT_REVISION_WITH_REF_COUNT {
                (read_byte(data, flags_offset)? >> 2) as u32
            } else {
                read_uint32(data, flags_offset + 4)?
            }
        } else {
            jcid = read_uint32(data, body_offset + 4)?;
            let count_offset = body_offset + 9;
            let large = node.id == file_node_id::OBJECT_DECLARATION2_LARGE_REF_COUNT
                || node.id == file_node_id::READ_ONLY_OBJECT_DECLARATION2_LARGE_REF_COUNT;
            if large {
                read_uint32(data, count_offset)?
            } else {
                read_byte(data, count_offset)? as u32
            }
        };

        let mut record = RevisionStoreObject {
            id,
            jcid,
            reference_count,
            revision_id: revision.cloned(),
            is_revision,
            property_set: None,
            file_data_reference: None,
            file_extension: None,
        };

        let encrypted = revision
            .and_then(|id| self.known_revisions.get(&key_of(id)))
            .map(|r| r.is_encrypted)
            .unwrap_or(false);
        if !encrypted {
            // Nothing stops many declarations naming the same chunk, and
            // each one re-parses and copies it (length-prefixed values are
            // owned `Vec`s), so a small file could demand terabytes. Every
            // object's data is its own chunk in a well-formed store, so
            // the parsed total cannot legitimately exceed the file itself.
            self.total_object_bytes = self.total_object_bytes.saturating_add(reference.length);
            if self.total_object_bytes > self.file.len() as u64 {
                return Err(OneNoteError::at(
                    "ONENOTE_OBJECT_DATA_LIMIT",
                    "Object declarations re-read more data than the file holds.",
                    node.file_offset,
                ));
            }
            let object_data =
                self.referenced_range(&reference, 0, reference.length, "object property set")?;
            record.property_set = Some(read_property_set(
                object_data,
                global_ids,
                self.options,
                reference.offset,
            )?);
        }

        if jcid != 0 {
            self.known_jcids.insert(key_of(&record.id), jcid);
        }
        self.result.objects.push(record);
        Ok(())
    }

    fn read_file_data_declaration(
        &mut self,
        node: &FileNode,
        data: &[u8],
        global_ids: &HashMap<u32, String>,
        revision: Option<&ExtendedGuid>,
    ) -> OrResult<()> {
        if self.result.objects.len() as u64 >= self.options.max_objects {
            return Err(OneNoteError::at(
                "ONENOTE_OBJECT_LIMIT",
                "The object declaration limit was exceeded.",
                node.file_offset,
            ));
        }

        let id = resolve_compact_id(data, 0, global_ids, node.file_offset)?;
        let jcid = read_uint32(data, 4)?;
        let large = node.id == file_node_id::OBJECT_DECLARATION_FILE_DATA3_LARGE_REF_COUNT;
        let reference_count = if large {
            read_uint32(data, 8)?
        } else {
            read_byte(data, 8)? as u32
        };

        let reference = read_storage_string(data, if large { 12 } else { 9 }, node.file_offset)?;
        let extension = read_storage_string(data, reference.1, node.file_offset)?;

        self.known_jcids.insert(key_of(&id), jcid);
        self.result.objects.push(RevisionStoreObject {
            id,
            jcid,
            reference_count,
            revision_id: revision.cloned(),
            is_revision: false,
            property_set: None,
            file_data_reference: Some(reference.0),
            file_extension: Some(extension.0),
        });
        Ok(())
    }

    fn read_file_data_store_object(&mut self, node: &FileNode, data: &[u8]) -> OrResult<()> {
        let Some(reference) = node
            .chunk_reference
            .filter(|r| !r.is_nil && !(r.offset == 0 && r.length == 0))
        else {
            return Ok(());
        };

        let reference_id = read_guid(data, reference.encoded_length as u64)?;
        if reference.length < 52 {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_DATA_LENGTH",
                "A FileDataStoreObject is shorter than its required framing.",
                reference.offset,
            ));
        }

        let header = self.referenced_range(&reference, 0, 36, "file-data store object header")?;
        let length = read_uint64(header, 16)?;

        if length > reference.length - 52 {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_DATA_LENGTH",
                "A FileDataStoreObject payload length exceeds its containing frame.",
                reference.offset + 16,
            ));
        }
        if length > self.options.max_asset_bytes
            || self
                .total_asset_bytes
                .checked_add(length)
                .is_none_or(|total| total > self.options.max_total_asset_bytes)
        {
            // Only this attachment is left out. An error here would lose
            // every page of the section; without a payload the attachment is
            // reported as skipped where the page refers to it.
            return Ok(());
        }

        let footer = self.referenced_range(
            &reference,
            reference.length - 16,
            16,
            "file-data store object footer",
        )?;
        if read_guid(header, 0)? != FILE_DATA_HEADER || read_guid(footer, 0)? != FILE_DATA_FOOTER {
            return Err(OneNoteError::at(
                "ONENOTE_FILE_DATA_FRAMING",
                "A FileDataStoreObject has invalid framing GUIDs.",
                reference.offset,
            ));
        }

        let payload =
            self.referenced_range(&reference, 36, length, "file-data store object payload")?;
        self.total_asset_bytes += payload.len() as u64;
        self.result.file_data_objects.push(FileDataStoreObject {
            reference_id,
            payload: payload.to_vec(),
        });
        Ok(())
    }

    fn referenced_range(
        &self,
        reference: &super::file_node_list::FileNodeChunkReference,
        relative_offset: u64,
        length: u64,
        name: &str,
    ) -> OrResult<&'a [u8]> {
        let absolute_offset = reference.offset + relative_offset;
        let end = absolute_offset.checked_add(length).ok_or_else(|| {
            OneNoteError::at(
                "ONENOTE_REFERENCE_RANGE",
                "A referenced range overflows the file length.",
                reference.offset,
            )
        })?;
        if end > self.file.len() as u64 {
            return Err(OneNoteError::at(
                "ONENOTE_REFERENCE_RANGE",
                format!("A {name} range crosses the end of the file."),
                reference.offset,
            ));
        }
        Ok(&self.file[absolute_offset as usize..end as usize])
    }
}

fn read_global_id_entry(
    node: &FileNode,
    data: &[u8],
    global_ids: &mut HashMap<u32, String>,
) -> OrResult<()> {
    let index = read_uint32(data, 0)?;

    if index >= 0xff_ffff || global_ids.contains_key(&index) {
        return Err(OneNoteError::at(
            "ONENOTE_GLOBAL_ID_INDEX",
            "A global-identification table index is invalid or duplicated.",
            node.file_offset,
        ));
    }

    let identifier = read_guid(data, 4)?;
    if identifier == EMPTY_GUID {
        return Err(OneNoteError::at(
            "ONENOTE_GLOBAL_ID_GUID",
            "A global-identification table contains an empty GUID.",
            node.file_offset + 4,
        ));
    }

    global_ids.insert(index, identifier);
    Ok(())
}

fn read_root_reference(
    node: &FileNode,
    data: &[u8],
    global_ids: &HashMap<u32, String>,
    revision: &mut RevisionManifest,
) -> OrResult<()> {
    let is_extended = node.id == file_node_id::ROOT_OBJECT_REFERENCE3;
    let object_id = if is_extended {
        read_extended_guid_at(data, 0)?
    } else {
        resolve_compact_id(data, 0, global_ids, node.file_offset)?
    };

    revision.root_objects.push(RootObjectReference {
        object_id,
        role: read_uint32(data, if is_extended { 20 } else { 4 })?,
    });
    Ok(())
}

/// Walks the reachable file-node lists and builds the object graph.
pub fn read_object_graph(
    file: &[u8],
    root: &FileNodeList,
    lists: &[FileNodeList],
    declared_file_length: u64,
    options: &ReaderOptions,
) -> OrResult<ObjectGraph> {
    let mut reader = GraphReader {
        file,
        declared_file_length,
        options,
        result: ObjectGraph::default(),
        visited: HashSet::new(),
        known_revisions: HashMap::new(),
        known_jcids: HashMap::new(),
        next_role_association_order: 0,
        total_asset_bytes: 0,
        total_object_bytes: 0,
    };
    reader.walk(root, lists)?;
    // The walker records root references and role declarations against the
    // `known_revisions` map, which holds clones of the manifests — replay
    // the accumulated vectors back onto the graph's revision list (the
    // reference mutates one shared object; here the two copies are synced).
    let known_revisions = std::mem::take(&mut reader.known_revisions);
    for revision in &mut reader.result.revisions {
        if let Some(latest) = known_revisions.get(&key_of(&revision.id)) {
            revision.role_associations = latest.role_associations.clone();
            revision.root_objects = latest.root_objects.clone();
        }
    }
    reader.known_revisions = known_revisions;
    Ok(reader.result)
}

impl<'a> GraphReader<'a> {
    /// Iterative DFS over `lists` links (each node's `referenced_list` is an
    /// index into `lists` once `revision_store::link_reachable_lists` ran).
    fn walk(&mut self, root: &'a FileNodeList, lists: &'a [FileNodeList]) -> OrResult<()> {
        if !self.visited.insert(root.offset) {
            return Ok(());
        }

        let mut frames: Vec<ListFrame<'a>> = vec![ListFrame {
            list: root,
            global_ids: HashMap::new(),
            current_revision: None,
            current_object_space: None,
            next_node_index: 0,
        }];

        while let Some(frame) = frames.last_mut() {
            if frame.next_node_index >= frame.list.nodes.len() {
                frames.pop();
                continue;
            }

            let index = frame.next_node_index;
            frame.next_node_index += 1;
            let node = &frame.list.nodes[index];
            let child_index = node.referenced_list;
            let node_id = node.id;
            let node_data = &self.file[node.data.start..node.data.end];
            self.process_node_data(node_id, node.file_offset, node, node_data, frame)?;

            if let Some(child_index) = child_index {
                let child: &'a FileNodeList = &lists[child_index];
                if self.visited.insert(child.offset) {
                    let inherited = if node_id == file_node_id::OBJECT_GROUP_LIST_REFERENCE {
                        frame.current_revision.clone()
                    } else {
                        None
                    };
                    let current_object_space = inherited
                        .as_ref()
                        .and_then(|id| self.known_revisions.get(&key_of(id)))
                        .and_then(|m| m.object_space_id.clone());
                    frames.push(ListFrame {
                        list: child,
                        global_ids: HashMap::new(),
                        current_revision: inherited,
                        current_object_space,
                        next_node_index: 0,
                    });
                }
            }
        }

        Ok(())
    }

    fn process_node_data(
        &mut self,
        _node_id: u32,
        _file_offset: u64,
        node: &FileNode,
        _data: &[u8],
        frame: &mut ListFrame<'a>,
    ) -> OrResult<()> {
        self.process_node(node, frame)
    }
}
