//! Reads revision-store views (port of `revision-store.ts`): the
//! transaction log, the reachable file-node lists, and the object graph.

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::super::errors::{OneNoteError, OrResult};
use super::binary::FileChunkReference;
use super::constants::{file_node_id, FileKind, FileNodeBaseType, StorageFormat};
use super::file_header::{read_file_header, FileHeader};
use super::file_node_list::{read_file_node_list, FileNodeList};
use super::objects::{read_object_graph, ObjectGraph};
use super::options::ReaderOptions;
use super::transaction_log::read_transaction_log;
use std::collections::{HashMap, VecDeque};

/// One parsed revision store: header, root list, every reachable list,
/// and the object graph over them.
#[derive(Debug, Clone)]
pub struct RevisionStore {
    pub header: FileHeader,
    pub root: FileNodeList,
    pub lists: Vec<FileNodeList>,
    pub graph: ObjectGraph,
}

pub fn read_revision_store(file: &[u8], options: &ReaderOptions) -> OrResult<RevisionStore> {
    let header = read_file_header(file, Some(file.len() as u64), options)?;

    if header.storage_format != StorageFormat::RevisionStore {
        return Err(OneNoteError::new(
            "ONENOTE_NOT_REVISION_STORE",
            "The OneNote artifact does not use the desktop MS-ONESTORE encoding.",
        ));
    }
    if header.expected_file_length.is_none() || header.root_file_node_list.is_none() {
        return Err(OneNoteError::new(
            "ONENOTE_REVISION_STORE_HEADER",
            "The revision-store header does not expose its required root structures.",
        ));
    }

    let committed_node_counts = read_transaction_log(file, &header, options)?;
    let root = read_file_node_list(
        file,
        header.root_file_node_list.expect("checked above"),
        header.expected_file_length.expect("checked above"),
        &committed_node_counts,
        options,
    )?;

    validate_root_list(&root, header.file_kind)?;

    let lists = link_reachable_lists(
        file,
        root,
        header.root_file_node_list.expect("checked above").offset,
        header.expected_file_length.expect("checked above"),
        &committed_node_counts,
        options,
    )?;
    let graph = read_object_graph(
        file,
        &lists[0],
        &lists,
        header.expected_file_length.expect("checked above"),
        options,
    )?;

    Ok(RevisionStore {
        header,
        root: lists[0].clone(),
        lists,
        graph,
    })
}

/// Breadth-first walk of every file-node-list reference, reading each
/// child list once and linking it from the referencing node. Node
/// `referenced_list` fields become indices into the returned `Vec`.
fn link_reachable_lists(
    file: &[u8],
    root: FileNodeList,
    root_offset: u64,
    declared_file_length: u64,
    committed_node_counts: &HashMap<u32, u32>,
    options: &ReaderOptions,
) -> OrResult<Vec<FileNodeList>> {
    let mut lists: Vec<FileNodeList> = vec![root];
    let mut by_offset: HashMap<u64, usize> = HashMap::new();
    by_offset.insert(root_offset, 0);
    let mut queue: VecDeque<usize> = VecDeque::new();
    queue.push_back(0);
    let mut total_nodes = lists[0].nodes.len() as u64;

    while let Some(parent_index) = queue.pop_front() {
        // Gather the child references first so the parent borrow ends
        // before new lists are pushed.
        let mut children: Vec<(usize, u64, u64, u64)> = Vec::new();
        {
            let parent = &lists[parent_index];
            for (node_index, node) in parent.nodes.iter().enumerate() {
                let is_list_reference = node.base_type == FileNodeBaseType::FileNodeListReference;
                let usable = node.chunk_reference.as_ref().is_some_and(|reference| {
                    !reference.is_nil && !(reference.offset == 0 && reference.length == 0)
                });
                if !is_list_reference || !usable {
                    continue;
                }
                let reference = node.chunk_reference.as_ref().expect("checked above");
                children.push((
                    node_index,
                    reference.offset,
                    reference.length,
                    node.file_offset,
                ));
            }
        }

        for (node_index, child_offset, child_length, node_file_offset) in children {
            if let Some(&existing) = by_offset.get(&child_offset) {
                lists[parent_index].nodes[node_index].referenced_list = Some(existing);
                continue;
            }

            let Ok(length) = u32::try_from(child_length) else {
                return Err(OneNoteError::at(
                    "ONENOTE_CHUNK_LENGTH",
                    "A file-node list chunk reference exceeds the 32-bit length limit.",
                    node_file_offset,
                ));
            };
            let first_fragment = FileChunkReference {
                offset: child_offset,
                length,
                is_nil: false,
            };
            let child = read_file_node_list(
                file,
                first_fragment,
                declared_file_length,
                committed_node_counts,
                options,
            )?;

            if total_nodes > options.max_file_nodes - child.nodes.len() as u64 {
                return Err(OneNoteError::at(
                    "ONENOTE_FILE_NODE_LIMIT",
                    "The file-node limit was exceeded while traversing referenced lists.",
                    node_file_offset,
                ));
            }
            total_nodes += child.nodes.len() as u64;

            let child_index = lists.len();
            lists.push(child);
            by_offset.insert(child_offset, child_index);
            lists[parent_index].nodes[node_index].referenced_list = Some(child_index);
            queue.push_back(child_index);
        }
    }

    Ok(lists)
}

fn validate_root_list(root: &FileNodeList, file_kind: FileKind) -> OrResult<()> {
    let mut manifest_references = 0;
    let mut root_declarations = 0;

    for node in &root.nodes {
        if node.id == file_node_id::OBJECT_SPACE_MANIFEST_LIST_REFERENCE {
            manifest_references += 1;
        }
        if node.id == file_node_id::OBJECT_SPACE_MANIFEST_ROOT {
            root_declarations += 1;
        }
    }

    if manifest_references < 1 || root_declarations != 1 {
        return Err(OneNoteError::new(
            "ONENOTE_ROOT_FILE_NODE_LIST",
            "The root file-node list does not contain the required object-space references and single root declaration.",
        ));
    }

    for node in &root.nodes {
        let allowed = node.id == file_node_id::OBJECT_SPACE_MANIFEST_LIST_REFERENCE
            || node.id == file_node_id::OBJECT_SPACE_MANIFEST_ROOT
            || node.id == file_node_id::CHUNK_TERMINATOR
            || (file_kind == FileKind::Section
                && node.id == file_node_id::FILE_DATA_STORE_LIST_REFERENCE);

        if !allowed {
            return Err(OneNoteError::at(
                "ONENOTE_ROOT_FILE_NODE_TYPE",
                "The root file-node list contains a file-node type that is not valid at the root.",
                node.file_offset,
            ));
        }
    }
    Ok(())
}
