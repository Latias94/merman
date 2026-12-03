use crate::{Error, Result, layout_work::OperationLayoutWorkControl};
use merman_model::families::er::{ErDiagramModel, ErGroupMember, ErRenderTopology, ErSubgraph};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Write as _;

fn bad_topology() -> Error {
    Error::InvalidModel {
        message: "ER source topology does not match the model occurrences".into(),
    }
}

/// Resolve ambiguous source names before measuring boxes and sharing the layout with the painter.
pub(crate) fn project(
    model: &ErDiagramModel,
    source: Option<&ErRenderTopology>,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<ErDiagramModel>> {
    if model.subgraphs.is_empty() {
        return Ok(None);
    }
    if let Some(source) = source
        && (source.declared_entities.len() != model.entities.len()
            || source.group_members.len() != model.subgraphs.len()
            || source.relationship_groups.len() != model.relationships.len())
    {
        return Err(bad_topology());
    }
    work.charge_adapter(model.subgraphs.len())?;
    let mut by_alias: FxHashMap<_, _> = work.try_hash_map(model.subgraphs.len())?;
    for (index, group) in model.subgraphs.iter().enumerate() {
        work.charge_adapter(0)?;
        by_alias.insert(group.id.as_str(), index);
    }
    let declared = |index| source.is_none_or(|source| source.declared_entities[index]);
    let collides = |index, name: &str, id: &str| {
        by_alias.contains_key(id) || (declared(index) && by_alias.contains_key(name))
    };
    work.charge_adapter(model.entities.len())?;
    let unique_names = by_alias.len() == model.subgraphs.len()
        && !model
            .entities
            .iter()
            .enumerate()
            .any(|(index, (name, entity))| collides(index, name, &entity.id));
    if unique_names {
        match source {
            None => return Ok(None),
            Some(source) if group_membership_matches(model, source, &by_alias, work)? => {
                return Ok(None);
            }
            Some(_) => {}
        }
    }

    let mut by_entity_id: FxHashMap<_, _> = work.try_hash_map(model.entities.len())?;
    let occupied_capacity = work.checked_add(
        work.checked_mul(model.entities.len(), 2)?,
        work.checked_add(
            model.subgraphs.len(),
            work.checked_mul(model.relationships.len(), 2)?,
        )?,
    )?;
    let mut occupied = FxHashSet::default();
    occupied
        .try_reserve(occupied_capacity)
        .map_err(|_| work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit))?;
    for (index, (name, entity)) in model.entities.iter().enumerate() {
        work.charge_adapter(work.checked_add(name.len(), entity.id.len())?)?;
        if by_entity_id.insert(entity.id.as_str(), index).is_some() {
            return Err(Error::InvalidModel {
                message: format!("duplicate ER entity ID {}", entity.id),
            });
        }
        occupied.insert(name.as_str());
        occupied.insert(entity.id.as_str());
    }
    for group in &model.subgraphs {
        work.charge_adapter(group.id.len().max(1))?;
        occupied.insert(group.id.as_str());
    }
    for relation in &model.relationships {
        for id in [&relation.entity_a, &relation.entity_b] {
            work.charge_adapter(id.len().max(1))?;
            occupied.insert(id.as_str());
        }
    }
    let mut group_ids = work.try_vec_with_capacity(model.subgraphs.len())?;
    let mut suffix = 0usize;
    for (index, group) in model.subgraphs.iter().enumerate() {
        work.charge_adapter(0)?;
        let alias = group.id.as_str();
        if by_alias[alias] == index && !by_entity_id.contains_key(alias) {
            group_ids.push(work.try_string(&group.id)?);
        } else {
            loop {
                suffix = work.checked_add(suffix, 1)?;
                const GROUP_SUFFIX: &str = "-merman-er-group-";
                let length = work.checked_add(
                    work.checked_add(alias.len(), GROUP_SUFFIX.len())?,
                    suffix.ilog10() as usize + 1,
                )?;
                work.charge_adapter(length)?;
                let mut candidate = String::new();
                candidate.try_reserve_exact(length).map_err(|_| {
                    work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit)
                })?;
                let _ = write!(candidate, "{alias}{GROUP_SUFFIX}{suffix}");
                if !occupied.contains(candidate.as_str()) {
                    group_ids.push(candidate);
                    break;
                }
            }
        }
    }
    drop(occupied);

    let mut visible_entities = work.try_vec_with_capacity(model.entities.len())?;
    let mut projected = ErDiagramModel {
        acc_title: model.acc_title.clone(),
        acc_descr: model.acc_descr.clone(),
        direction: model.direction.clone(),
        classes: model.classes.clone(),
        ..ErDiagramModel::default()
    };
    projected
        .entities
        .try_reserve(model.entities.len())
        .map_err(|_| work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit))?;
    for (index, (name, entity)) in model.entities.iter().enumerate() {
        work.charge_adapter(1)?;
        let visible = declared(index) || !by_alias.contains_key(name.as_str());
        visible_entities.push(visible);
        if visible {
            work.charge_adapter(
                work.checked_add(entity.attributes.len(), entity.css_styles.len())?,
            )?;
            // Membership uses generated entity IDs so a subgraph alias never captures a leaf.
            projected.entities.insert(entity.id.clone(), entity.clone());
        }
    }
    let mut subgraphs = work.try_vec_with_capacity(model.subgraphs.len())?;
    for (index, original) in model.subgraphs.iter().enumerate() {
        work.charge_adapter(work.checked_add(original.nodes.len(), original.css_styles.len())?)?;
        let mut group = ErSubgraph {
            id: work.try_string(&group_ids[index])?,
            title: original.title.clone(),
            label_type: original.label_type.clone(),
            dir: original.dir.clone(),
            classes: original.classes.clone(),
            css_styles: original.css_styles.clone(),
            nodes: work.try_vec_with_capacity(source.map_or(original.nodes.len(), |source| {
                source.group_members[index].len()
            }))?,
        };
        let fallback = || {
            original.nodes.iter().filter_map(|member| {
                let entity = model.entities.get_index_of(member);
                if member == &original.id && entity.is_some() {
                    return entity.map(ErGroupMember::Entity);
                }
                by_alias
                    .get(member.as_str())
                    .copied()
                    .map(ErGroupMember::Subgraph)
                    .or_else(|| entity.map(ErGroupMember::Entity))
            })
        };
        let captured = source.map(|source| source.group_members[index].iter().copied());
        let legacy = source.is_none().then(fallback);
        for member in captured
            .into_iter()
            .flatten()
            .chain(legacy.into_iter().flatten())
        {
            work.charge_adapter(1)?;
            let id = match member {
                ErGroupMember::Entity(entity) => {
                    if !*visible_entities.get(entity).ok_or_else(bad_topology)? {
                        continue;
                    }
                    model
                        .entities
                        .get_index(entity)
                        .ok_or_else(bad_topology)?
                        .1
                        .id
                        .as_str()
                }
                ErGroupMember::Subgraph(child) => {
                    group_ids.get(child).ok_or_else(bad_topology)?.as_str()
                }
            };
            group.nodes.push(work.try_string(id)?);
        }
        subgraphs.push(group);
    }
    let resolve = |index: usize, end: usize, id: &str| -> Result<String> {
        if let Some(group) = source.and_then(|source| source.relationship_groups[index][end]) {
            return group_ids.get(group).cloned().ok_or_else(bad_topology);
        }
        if let Some(entity) = by_entity_id.get(id).copied() {
            if visible_entities[entity] {
                return Ok(id.to_owned());
            }
            let (name, _) = model.entities.get_index(entity).ok_or_else(bad_topology)?;
            return Ok(group_ids[by_alias[name.as_str()]].clone());
        }
        Ok(by_alias
            .get(id)
            .map_or_else(|| id.to_owned(), |&group| group_ids[group].clone()))
    };
    let mut relationships = work.try_vec_with_capacity(model.relationships.len())?;
    for (index, relation) in model.relationships.iter().enumerate() {
        work.charge_adapter(1)?;
        let mut relation = relation.clone();
        relation.entity_a = resolve(index, 0, &relation.entity_a)?;
        relation.entity_b = resolve(index, 1, &relation.entity_b)?;
        relationships.push(relation);
    }
    projected.relationships = relationships;
    projected.subgraphs = subgraphs;
    Ok(Some(projected))
}

fn group_membership_matches(
    model: &ErDiagramModel,
    source: &ErRenderTopology,
    by_alias: &FxHashMap<&str, usize>,
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    work.charge_adapter(model.subgraphs.len())?;
    let mut declared_parents = work.try_filled(model.subgraphs.len(), None)?;
    for (parent, members) in source.group_members.iter().enumerate() {
        work.charge_adapter(members.len())?;
        for &member in members {
            if let ErGroupMember::Subgraph(child) = member {
                let slot = declared_parents.get_mut(child).ok_or_else(bad_topology)?;
                if slot.replace(parent).is_some() {
                    return Ok(false);
                }
            }
        }
    }

    // The Mermaid-compatible member list also collects relationship endpoints. Compare
    // the group aliases in it with the actual nesting captured by the parser.
    for (parent, group) in model.subgraphs.iter().enumerate() {
        work.charge_adapter(group.nodes.len())?;
        for name in &group.nodes {
            if let Some(&child) = by_alias.get(name.as_str())
                && child != parent
                && declared_parents[child].take() != Some(parent)
            {
                return Ok(false);
            }
        }
    }
    Ok(declared_parents.into_iter().all(|parent| parent.is_none()))
}
