//! Materializes object spaces by replaying revisions oldest-first (port
//! of `object-space.ts`).

// Binary-format parity layer: structures mirror the reference format
// wholesale; not every field has a wired reader yet.
#![allow(dead_code)]

use super::super::onestore::file_header::ExtendedGuid;
use super::super::onestore::objects::{
    key_of, FileDataStoreObject, RevisionManifest, RevisionStoreObject,
};
use super::super::onestore::revision_store::RevisionStore;
use super::schema::HEADER_CELL_OBJECT_SPACE_ID;
use std::collections::HashMap;

/// One materialized object space: the replayed current state of one
/// object-space identity.
#[derive(Debug, Clone)]
pub struct MaterializedObjectSpace<'a> {
    pub revision: &'a RevisionManifest,
    objects: HashMap<String, &'a RevisionStoreObject>,
    roots: HashMap<u32, String>,
}

impl<'a> MaterializedObjectSpace<'a> {
    pub fn get_object(&self, id: &ExtendedGuid) -> Option<&'a RevisionStoreObject> {
        self.objects.get(&key_of(id)).copied()
    }

    pub fn get_root(&self, role: u32) -> Option<&'a RevisionStoreObject> {
        let root_id = self.roots.get(&role)?;
        self.objects.get(root_id).copied()
    }
}

/// Replays revision chains into the current view of each object space.
pub struct ObjectSpaceMaterializer<'a> {
    revisions: HashMap<String, &'a RevisionManifest>,
    spaces: HashMap<String, Vec<&'a RevisionManifest>>,
    objects_by_revision: HashMap<String, Vec<&'a RevisionStoreObject>>,
    file_data: HashMap<String, &'a FileDataStoreObject>,
    cache: HashMap<String, Option<MaterializedObjectSpace<'a>>>,
}

impl<'a> ObjectSpaceMaterializer<'a> {
    pub fn new(store: &'a RevisionStore) -> Self {
        let mut revisions: HashMap<String, &'a RevisionManifest> = HashMap::new();
        let mut spaces: HashMap<String, Vec<&'a RevisionManifest>> = HashMap::new();

        for revision in &store.graph.revisions {
            revisions.insert(key_of(&revision.id), revision);

            if let Some(object_space_id) = &revision.object_space_id {
                let key = key_of(object_space_id);
                spaces.entry(key).or_default().push(revision);
            }
        }

        let mut objects_by_revision: HashMap<String, Vec<&'a RevisionStoreObject>> = HashMap::new();
        for object in &store.graph.objects {
            let Some(revision_id) = &object.revision_id else {
                continue;
            };
            objects_by_revision
                .entry(key_of(revision_id))
                .or_default()
                .push(object);
        }

        let file_data: HashMap<String, &'a FileDataStoreObject> = store
            .graph
            .file_data_objects
            .iter()
            .map(|item| (item.reference_id.clone(), item))
            .collect();

        Self {
            revisions,
            spaces,
            objects_by_revision,
            file_data,
            cache: HashMap::new(),
        }
    }

    /// The current space whose role-1 root declares `jcid`, skipping the
    /// header-cell space.
    pub fn find_current_space_by_root_jcid(
        &mut self,
        jcid: u32,
    ) -> Option<MaterializedObjectSpace<'a>> {
        let keys: Vec<String> = self.spaces.keys().cloned().collect();
        for key in keys {
            let revisions = &self.spaces[&key];
            let Some(object_space_id) = &revisions[0].object_space_id else {
                continue;
            };
            if object_space_id.identifier == HEADER_CELL_OBJECT_SPACE_ID
                && object_space_id.value == 1
            {
                continue;
            }

            let space = self.try_get_space(object_space_id, None);
            if space
                .as_ref()
                .and_then(|space| space.get_root(1))
                .map(|root| root.jcid)
                == Some(jcid)
            {
                return space;
            }
        }

        None
    }

    /// The current revision chain for one object-space identity.
    pub fn try_get_space(
        &mut self,
        id: &ExtendedGuid,
        context_id: Option<&ExtendedGuid>,
    ) -> Option<MaterializedObjectSpace<'a>> {
        let key = space_key(id, context_id);
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }

        let revisions = self.spaces.get(&key_of(id))?;

        let mut current: Option<&'a RevisionManifest> = None;
        let mut best_order: i64 = -1;
        for revision in revisions {
            if revision.is_encrypted {
                continue;
            }
            for association in &revision.role_associations {
                if association.role != 1 {
                    continue;
                }
                if !context_equals(association.context_id.as_ref(), context_id) {
                    continue;
                }
                if association.order as i64 >= best_order {
                    best_order = association.order as i64;
                    current = Some(revision);
                }
            }
        }

        let Some(current) = current else {
            self.cache.insert(key, None);
            return None;
        };

        let mut objects: HashMap<String, &'a RevisionStoreObject> = HashMap::new();
        let mut roots: HashMap<u32, String> = HashMap::new();

        for revision in self.get_revision_chain(current) {
            for declaration in self
                .objects_by_revision
                .get(&key_of(&revision.id))
                .into_iter()
                .flatten()
            {
                objects.insert(key_of(&declaration.id), declaration);
            }
            for root in &revision.root_objects {
                roots.insert(root.role, key_of(&root.object_id));
            }
        }

        let space = MaterializedObjectSpace {
            revision: current,
            objects,
            roots,
        };
        self.cache.insert(key.clone(), Some(space.clone()));
        Some(space)
    }

    /// The revision and all of its dependencies, oldest first.
    pub fn get_revision_chain(&self, revision: &'a RevisionManifest) -> Vec<&'a RevisionManifest> {
        let mut chain: Vec<&'a RevisionManifest> = Vec::new();
        let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut current: Option<&'a RevisionManifest> = Some(revision);

        while let Some(revision) = current {
            let key = key_of(&revision.id);
            if visited.contains(&key) {
                break;
            }
            visited.insert(key);
            chain.push(revision);
            let current_space = revision.object_space_id.as_ref().map(key_of);
            current = revision
                .dependency_id
                .as_ref()
                .and_then(|dependency| self.revisions.get(&key_of(dependency)))
                .copied()
                .filter(|dep| dep.object_space_id.as_ref().map(key_of) == current_space);
        }

        chain.reverse();
        chain
    }

    /// Resolves a `<ifndf>` file-data reference to its payload.
    pub fn resolve_file_data(&self, item: &RevisionStoreObject) -> Option<&'a [u8]> {
        let reference = item.file_data_reference.as_ref()?;
        if !reference.to_lowercase().starts_with("<ifndf>") {
            return None;
        }

        let mut value = reference[7..].trim().to_string();
        while value.ends_with('\0') {
            value.pop();
        }
        if value.starts_with('{') {
            value.remove(0);
        }
        if value.ends_with('}') {
            value.pop();
        }
        let value = value.to_lowercase();
        self.file_data
            .get(&value)
            .map(|item| item.payload.as_slice())
    }
}

/// Identity of an object-space view: the space id plus its context.
pub fn space_key(id: &ExtendedGuid, context_id: Option<&ExtendedGuid>) -> String {
    format!(
        "{}|{}",
        key_of(id),
        context_id
            .map(key_of)
            .unwrap_or_else(|| "default".to_string())
    )
}

fn context_equals(left: Option<&ExtendedGuid>, right: Option<&ExtendedGuid>) -> bool {
    match (left, right) {
        (None, right) => right.is_none(),
        (Some(_), None) => false,
        (Some(left), Some(right)) => key_of(left) == key_of(right),
    }
}
