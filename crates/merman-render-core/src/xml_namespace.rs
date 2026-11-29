//! Source-backed namespace bindings with interned URI identities.

use std::borrow::Cow;
use std::collections::{HashMap, TryReserveError};

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
pub(crate) const XLINK_NAMESPACE: &str = "http://www.w3.org/1999/xlink";
pub(crate) const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
pub(crate) const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns/";

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Namespace {
    Empty,
    Svg,
    Xlink,
    Xml,
    Xmlns,
    Other(usize),
}

struct NamespaceBinding<'xml> {
    prefix: &'xml str,
    namespace: Namespace,
    previous: Option<usize>,
}

/// One namespace view. Raw and normalized bindings use separate instances.
#[derive(Default)]
pub(crate) struct NamespaceScopes<'xml> {
    bindings: Vec<NamespaceBinding<'xml>>,
    active: HashMap<&'xml str, usize>,
    uris: HashMap<Cow<'xml, str>, usize>,
}

impl<'xml> NamespaceScopes<'xml> {
    pub(crate) fn scope_start(&self) -> usize {
        self.bindings.len()
    }

    #[cfg(feature = "svg-parse")]
    pub(crate) fn declared_in_scope(&self, prefix: &str, scope: usize) -> bool {
        self.active.get(prefix).is_some_and(|&index| index >= scope)
    }

    pub(crate) fn bind(
        &mut self,
        prefix: &'xml str,
        uri: Cow<'xml, str>,
    ) -> Result<(), TryReserveError> {
        let namespace = match uri.as_ref() {
            "" => Namespace::Empty,
            SVG_NAMESPACE => Namespace::Svg,
            XLINK_NAMESPACE => Namespace::Xlink,
            XML_NAMESPACE => Namespace::Xml,
            XMLNS_NAMESPACE => Namespace::Xmlns,
            uri_text => {
                // Expanded-name comparisons use this identity. A long URI is hashed here,
                // rather than every time an attribute uses its prefix.
                if let Some(&index) = self.uris.get(uri_text) {
                    Namespace::Other(index)
                } else {
                    let index = self.uris.len();
                    self.uris.try_reserve(1)?;
                    self.uris.insert(uri, index);
                    Namespace::Other(index)
                }
            }
        };
        let index = self.bindings.len();
        self.bindings.try_reserve(1)?;
        let previous = if let Some(active) = self.active.get_mut(prefix) {
            Some(std::mem::replace(active, index))
        } else {
            self.active.try_reserve(1)?;
            self.active.insert(prefix, index);
            None
        };
        self.bindings.push(NamespaceBinding {
            prefix,
            namespace,
            previous,
        });
        Ok(())
    }

    pub(crate) fn lookup(&self, prefix: &str) -> Option<Namespace> {
        self.active
            .get(prefix)
            .map(|&index| self.bindings[index].namespace)
    }

    pub(crate) fn restore(&mut self, scope: usize) {
        for binding in self.bindings.drain(scope..).rev() {
            if let Some(previous) = binding.previous {
                *self
                    .active
                    .get_mut(binding.prefix)
                    .expect("an active binding has a shadowed predecessor") = previous;
            } else {
                self.active.remove(binding.prefix);
            }
        }
    }
}
