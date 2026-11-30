use super::yaml::WriteFailure;
use crate::AnalysisCancellationToken;
use crate::repair::MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH;
use merman_core::preprocess::SourceConfigRewriteOrder;
use merman_model::json::ordered::OrderedJsonRef;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, btree_map::Entry};

const ORDER_CHECKPOINT_ITEMS: usize = 128;

/// Emits the values from repair evidence in authored order. Source inputs only supply order.
pub(super) struct OrderedYaml<'a> {
    pub(super) value: &'a Value,
    sources: Vec<SourceOrder<'a>>,
    merge_depth: Option<u8>,
}

impl<'a> OrderedYaml<'a> {
    pub(super) fn config(value: &'a Value, order: &'a SourceConfigRewriteOrder) -> Self {
        let sources = std::iter::once(SourceOrder::from(order.compatibility_config.view()))
            .chain(
                order
                    .frontmatter_config
                    .as_ref()
                    .map(|config| SourceOrder::from(config.view())),
            )
            .chain(
                order
                    .directives
                    .iter()
                    .map(|(authored, admitted)| SourceOrder {
                        authored: authored.view(),
                        admitted,
                    }),
            )
            .collect();
        Self {
            value,
            sources,
            merge_depth: Some(2),
        }
    }

    #[cfg(test)]
    pub(super) fn field(value: &'a Value, source: OrderedJsonRef<'a>) -> Self {
        Self {
            value,
            sources: vec![SourceOrder::from(source)],
            merge_depth: None,
        }
    }

    pub(super) fn members(
        &self,
        object: &'a Map<String, Value>,
        cancellation: &AnalysisCancellationToken,
    ) -> Result<OrderedMembers<'a>, WriteFailure> {
        let mut keys = Vec::new();
        let mut members = BTreeMap::<_, Vec<_>>::new();
        for source in &self.sources {
            source.visit_members(cancellation, |key, source| {
                if !object.contains_key(key)
                    || (self.merge_depth.is_some_and(|depth| depth > 0)
                        && source.admitted.is_null())
                {
                    return Ok(());
                }
                let sources = match members.entry(key) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        keys.try_reserve(1).map_err(|_| WriteFailure::Limit)?;
                        keys.push(key);
                        entry.insert(Vec::new())
                    }
                };
                sources.try_reserve(1).map_err(|_| WriteFailure::Limit)?;
                sources.push(source);
                Ok(())
            })?;
        }
        Ok(OrderedMembers {
            object,
            keys: keys.into_iter(),
            members,
            fallback: object.iter(),
            merge_depth: self.merge_depth,
        })
    }

    pub(super) fn items(
        &self,
        items: &'a [Value],
        cancellation: &AnalysisCancellationToken,
    ) -> Result<OrderedItems<'a>, WriteFailure> {
        // Mermaid appends compound items and only deduplicates primitive values. Match the
        // remaining compound items in encounter order, using only the admitted array's values.
        let mut sources = Vec::new();
        for (index, source) in self
            .sources
            .iter()
            .flat_map(|source| source.items())
            .enumerate()
        {
            if index.is_multiple_of(ORDER_CHECKPOINT_ITEMS) {
                cancellation.checkpoint()?;
            }
            if is_compound(source.admitted) {
                sources.try_reserve(1).map_err(|_| WriteFailure::Limit)?;
                sources.push(source);
            }
        }
        let mut count = 0;
        if !sources.is_empty() {
            for (index, item) in items.iter().enumerate() {
                if index.is_multiple_of(ORDER_CHECKPOINT_ITEMS) {
                    cancellation.checkpoint()?;
                }
                count += usize::from(is_compound(item));
            }
        }
        let excess = sources.len().saturating_sub(count);
        let unmatched = count.saturating_sub(sources.len());
        Ok(OrderedItems {
            items: items.iter(),
            orders: sources.into_iter().skip(excess),
            unmatched,
        })
    }
}

pub(super) struct OrderedMembers<'a> {
    object: &'a Map<String, Value>,
    keys: std::vec::IntoIter<&'a str>,
    members: BTreeMap<&'a str, Vec<SourceOrder<'a>>>,
    fallback: serde_json::map::Iter<'a>,
    merge_depth: Option<u8>,
}

impl<'a> OrderedMembers<'a> {
    pub(super) fn next(
        &mut self,
        cancellation: &AnalysisCancellationToken,
    ) -> Result<Option<(&'a str, OrderedYaml<'a>)>, WriteFailure> {
        if let Some(key) = self.keys.next() {
            let value = &self.object[key];
            let mut sources = std::mem::take(self.members.get_mut(key).expect("selected member"));
            // Shallow assignment replaces a whole member, including its internal order.
            if self.merge_depth == Some(0)
                && let Some(last) = sources.pop()
            {
                sources.clear();
                sources.push(last);
            }
            let merge_depth = self.merge_depth.and_then(|depth| depth.checked_sub(1));
            return Ok(Some((
                key,
                OrderedYaml {
                    value,
                    sources,
                    merge_depth,
                },
            )));
        }
        for (index, (key, value)) in self.fallback.by_ref().enumerate() {
            if !self.members.contains_key(key.as_str()) {
                return Ok(Some((
                    key,
                    OrderedYaml {
                        value,
                        sources: Vec::new(),
                        merge_depth: None,
                    },
                )));
            }
            if index.is_multiple_of(ORDER_CHECKPOINT_ITEMS) {
                cancellation.checkpoint()?;
            }
        }
        Ok(None)
    }
}

pub(super) struct OrderedItems<'a> {
    items: std::slice::Iter<'a, Value>,
    orders: std::iter::Skip<std::vec::IntoIter<SourceOrder<'a>>>,
    unmatched: usize,
}

impl<'a> Iterator for OrderedItems<'a> {
    type Item = OrderedYaml<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let value = self.items.next()?;
        let source = if !is_compound(value) {
            None
        } else if self.unmatched == 0 {
            self.orders.next()
        } else {
            self.unmatched -= 1;
            None
        };
        Some(OrderedYaml {
            value,
            sources: source.into_iter().collect(),
            merge_depth: None,
        })
    }
}

fn is_compound(value: &Value) -> bool {
    value.is_object() || value.is_array()
}

#[derive(Clone, Copy)]
struct SourceOrder<'a> {
    authored: OrderedJsonRef<'a>,
    admitted: &'a Value,
}

impl<'a> From<OrderedJsonRef<'a>> for SourceOrder<'a> {
    fn from(authored: OrderedJsonRef<'a>) -> Self {
        Self {
            admitted: authored.value,
            authored,
        }
    }
}

impl<'a> SourceOrder<'a> {
    fn visit_members(
        self,
        cancellation: &AnalysisCancellationToken,
        mut visit: impl FnMut(&'a str, Self) -> Result<(), WriteFailure>,
    ) -> Result<(), WriteFailure> {
        let mut node = self;
        let mut parents = Vec::new();
        loop {
            if let Value::Object(object) = node.admitted {
                for (index, (key, authored)) in node.authored.entries().enumerate() {
                    if index.is_multiple_of(ORDER_CHECKPOINT_ITEMS) {
                        cancellation.checkpoint()?;
                    }
                    if let Some(admitted) = object.get(key) {
                        visit(key, Self { authored, admitted })?;
                    }
                }
            } else if node.admitted.is_array() {
                // Arrays can supply successive object updates to a mapping.
                if parents.len() == MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH {
                    return Err(WriteFailure::Limit);
                }
                parents.try_reserve(1).map_err(|_| WriteFailure::Limit)?;
                parents.push(node.items());
            }

            loop {
                let Some(parent) = parents.last_mut() else {
                    return Ok(());
                };
                if let Some(child) = parent.next() {
                    cancellation.checkpoint()?;
                    node = child;
                    break;
                }
                parents.pop();
            }
        }
    }

    fn items(self) -> impl Iterator<Item = Self> + 'a {
        self.authored
            .value
            .as_array()
            .into_iter()
            .flat_map(move |items| self.authored.items(items))
            .zip(self.admitted.as_array().into_iter().flatten())
            .map(|(authored, admitted)| Self { authored, admitted })
    }
}
