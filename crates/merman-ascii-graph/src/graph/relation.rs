use super::GraphDirection;
use crate::resource::{AsciiResourceLimitPhase, CheckedOutput, ResourceContext};
use crate::safe_text::SafeTextLine;
use crate::{AsciiError, Result};

pub(crate) fn named_value(
    prefix: &str,
    value: &str,
    profile: crate::options::TerminalWidthProfile,
    resources: &ResourceContext,
) -> Result<SafeTextLine> {
    SafeTextLine::try_build(profile, resources, |builder| {
        builder.push_static(prefix)?;
        builder.push_quoted_text(value)
    })
}

pub(crate) fn group_depths(
    parents: &[Option<usize>],
    cycle_error: impl Fn() -> AsciiError,
    resources: &ResourceContext,
) -> Result<Vec<usize>> {
    let mut depths = filled(parents.len(), 0usize)?;
    let mut path = reserved(parents.len())?;
    for index in 0..parents.len() {
        let mut next = Some(index);
        let mut depth = 0;
        while let Some(group) = next {
            resources.charge_layout_work(1)?;
            match depths[group] {
                usize::MAX => return Err(cycle_error()),
                0 => {
                    depths[group] = usize::MAX;
                    path.push(group);
                    next = parents[group];
                }
                known => {
                    depth = known;
                    break;
                }
            }
        }
        while let Some(group) = path.pop() {
            resources.checkpoint()?;
            depth = resources.checked_work_add(depth, 1)?;
            resources.check_nesting_depth(depth)?;
            depths[group] = depth;
        }
    }
    Ok(depths)
}

pub(crate) fn routes_in_common_scope(
    mut ends: [usize; 2],
    parents: &[Option<usize>],
    depths: &[usize],
    resources: &ResourceContext,
) -> Result<[usize; 2]> {
    while parents[ends[0]] != parents[ends[1]] {
        resources.charge_layout_work(1)?;
        let depth = |end: usize| parents[end].map_or(0, |parent| depths[parent]);
        let index = usize::from(depth(ends[1]) > depth(ends[0]));
        ends[index] = parents[ends[index]].expect("the deeper endpoint has a parent");
    }
    Ok(ends)
}

pub(crate) fn find(
    sets: &mut [(usize, usize)],
    mut index: usize,
    resources: &ResourceContext,
) -> Result<usize> {
    loop {
        resources.charge_layout_work(1)?;
        let parent = sets[index].0;
        if index == parent {
            return Ok(index);
        }
        sets[index].0 = sets[parent].0;
        index = sets[index].0;
    }
}

pub(crate) fn join(
    sets: &mut [(usize, usize)],
    a: usize,
    b: usize,
    resources: &ResourceContext,
) -> Result<()> {
    let mut a = find(sets, a, resources)?;
    let mut b = find(sets, b, resources)?;
    if a != b {
        if sets[a].1 < sets[b].1 {
            std::mem::swap(&mut a, &mut b);
        }
        sets[b].0 = a;
        sets[a].1 += sets[b].1;
    }
    Ok(())
}

pub(crate) fn parse_direction(
    raw: &str,
    family: &'static str,
    feature: &'static str,
) -> Result<GraphDirection> {
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("TB") || raw.eq_ignore_ascii_case("TD") {
        Ok(GraphDirection::TopDown)
    } else if raw.eq_ignore_ascii_case("BT") {
        Ok(GraphDirection::BottomTop)
    } else if raw.eq_ignore_ascii_case("LR") {
        Ok(GraphDirection::LeftRight)
    } else if raw.eq_ignore_ascii_case("RL") {
        Ok(GraphDirection::RightLeft)
    } else {
        Err(AsciiError::UnsupportedFeature {
            diagram_type: family,
            feature,
        })
    }
}

pub(crate) fn reserved<T>(capacity: usize) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(capacity)
        .map_err(|_| allocation_failed())?;
    Ok(values)
}

pub(crate) fn filled<T: Clone>(length: usize, value: T) -> Result<Vec<T>> {
    let mut values = reserved(length)?;
    values.resize(length, value);
    Ok(values)
}

pub(crate) fn try_push<T>(values: &mut Vec<T>, value: T) -> Result<()> {
    values.try_reserve(1).map_err(|_| allocation_failed())?;
    values.push(value);
    Ok(())
}

pub(crate) fn allocation_failed() -> AsciiError {
    AsciiError::allocation_failed(AsciiResourceLimitPhase::LayoutWork.as_str())
}

pub(crate) fn join_text_rows(
    lines: &[SafeTextLine],
    resources: &ResourceContext,
) -> Result<String> {
    let mut text = CheckedOutput::new(resources);
    for (index, line) in lines.iter().enumerate() {
        resources.charge_layout_work(line.plain_bytes().max(1))?;
        if index != 0 {
            text.push_char('\n')?;
        }
        text.push_str(line.as_str())?;
    }
    Ok(text.finish())
}
