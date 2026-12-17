use super::{FlowNodeProvenance, LinkToken, TitleKind};
use crate::flowchart::LabeledText;
use std::borrow::Cow;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone)]
pub(super) struct Node<'ast> {
    pub id: Cow<'ast, str>,
    pub seen: bool,
    pub provenance: FlowNodeProvenance,
    pub label: Option<Cow<'ast, str>>,
    pub label_span: Option<merman_model::SourceSpan>,
    pub label_type: TitleKind,
    pub shape: Option<String>,
    pub icon: Option<String>,
    pub form: Option<String>,
    pub pos: Option<String>,
    pub img: Option<String>,
    pub constraint: Option<String>,
    pub asset_width: Option<f64>,
    pub asset_height: Option<f64>,
    pub pin: Option<((f64, f64), merman_model::SourceSpan)>,
    pub styles: Vec<String>,
    pub classes: Vec<String>,
    pub link: Option<String>,
    pub link_target: Option<String>,
    pub have_callback: bool,
}

impl<'ast> Node<'ast> {
    pub(super) fn new(id: Cow<'ast, str>, provenance: FlowNodeProvenance) -> Self {
        Self {
            id,
            seen: false,
            provenance,
            label: None,
            label_span: None,
            label_type: TitleKind::Text,
            shape: None,
            icon: None,
            form: None,
            pos: None,
            img: None,
            constraint: None,
            asset_width: None,
            asset_height: None,
            pin: None,
            styles: Vec::new(),
            classes: Vec::new(),
            link: None,
            link_target: None,
            have_callback: false,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Edge<'ast> {
    pub from: &'ast str,
    pub to: &'ast str,
    pub endpoint_nodes: [Option<usize>; 2],
    pub id: EdgeName<'ast>,
    pub first_id_ordinal: usize,
    pub link: LinkToken<&'ast str>,
    pub label: Option<&'ast LabeledText>,
    pub style: Vec<String>,
    pub classes: Vec<String>,
    pub interpolate: Option<String>,
    pub animate: Option<bool>,
    pub animation: Option<String>,
    pub step: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum EdgeName<'ast> {
    Authored(&'ast str),
    Generated {
        from: &'ast str,
        to: &'ast str,
        counter: usize,
    },
}

impl<'ast> EdgeName<'ast> {
    fn generated_parts(self) -> Option<([Option<&'ast str>; 2], usize)> {
        match self {
            Self::Generated { from, to, counter } => Some(([Some(from), Some(to)], counter)),
            Self::Authored(raw) => {
                let (endpoints, digits) = raw.strip_prefix("L_")?.rsplit_once('_')?;
                if !endpoints.contains('_')
                    || !digits.bytes().all(|byte| byte.is_ascii_digit())
                    || (digits.len() > 1 && digits.starts_with('0'))
                {
                    return None;
                }
                Some(([Some(endpoints), None], digits.parse().ok()?))
            }
        }
    }

    pub(super) fn into_string(self) -> String {
        match self {
            Self::Authored(name) => name.to_owned(),
            Self::Generated { from, to, counter } => format!("L_{from}_{to}_{counter}"),
        }
    }
}

fn spelling_parts(parts: [Option<&str>; 2]) -> impl Iterator<Item = &str> {
    parts.into_iter().flatten().flat_map(|part| part.split('_'))
}

impl PartialEq for EdgeName<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Authored(left), Self::Authored(right)) => left == right,
            (left, right) => left
                .generated_parts()
                .zip(right.generated_parts())
                .is_some_and(|((left, left_count), (right, right_count))| {
                    left_count == right_count && spelling_parts(left).eq(spelling_parts(right))
                }),
        }
    }
}

impl Eq for EdgeName<'_> {}

impl Hash for EdgeName<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if let Some((parts, counter)) = self.generated_parts() {
            true.hash(state);
            counter.hash(state);
            for part in spelling_parts(parts) {
                part.hash(state);
            }
        } else if let Self::Authored(name) = self {
            false.hash(state);
            name.hash(state);
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct EdgeDefaults {
    pub style: Vec<String>,
    pub interpolate: Option<String>,
}
