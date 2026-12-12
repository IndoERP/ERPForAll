// SPDX-License-Identifier: MIT OR Apache-2.0
//! Request-local, exact grouped sums. A report may split one population by a
//! relation's category, or repeat tests on the second grouping relation. Read
//! the shared groups once, never across requests, principals or column periods.
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct Node {
    pub(super) sum: Decimal,
    children: BTreeMap<i64, Node>,
}

impl Node {
    fn add(&mut self, path: &[i64], amount: Decimal) -> Result<()> {
        self.sum = self
            .sum
            .checked_add(amount)
            .ok_or_else(|| bad("A report sum is too large."))?;
        if let Some((key, rest)) = path.split_first() {
            self.children.entry(*key).or_default().add(rest, amount)?;
        }
        Ok(())
    }

    pub(super) fn child(&self, keys: &[(String, Key)]) -> Option<&Self> {
        match keys {
            [] => Some(self),
            [(_, Key::Id(Some(id)))] => self.children.get(id),
            _ => None,
        }
    }

    pub(super) fn first_ids(&self, limit: u64) -> impl Iterator<Item = i64> + '_ {
        self.children.keys().take(limit as usize).copied()
    }

    pub(super) fn page(
        &self,
        end: u64,
        related: &Records,
        group: &str,
        specs: Vec<String>,
    ) -> Result<(Groups, u64, Option<Decimal>)> {
        let mut rows = Vec::with_capacity(self.children.len().min(end as usize));
        let mut rest = Decimal::ZERO;
        for (&id, child) in &self.children {
            if rows.len() as u64 >= end {
                rest = rest
                    .checked_add(child.sum)
                    .ok_or_else(|| bad("A report sum is too large."))?;
            } else {
                rows.push(vec![
                    GroupValue::Records(related.browse([id])?),
                    GroupValue::Decimal(child.sum),
                ]);
            }
        }
        Ok((
            Groups::from_rows(vec![group.to_owned()], specs, rows)?,
            self.children.len() as u64,
            Some(rest),
        ))
    }
}

type Rollup = BTreeMap<usize, Node>;

// Restrict this plan to flat conjunctions. In particular never lose a runtime
// restriction added by ReportDef::restricted_to, even when the XML is unchanged.
fn terms(agg: &Agg) -> Option<Vec<Json>> {
    let input: Json = serde_json::from_str(&agg.domain_text).ok()?;
    if Domain::from_json(&input).ok()? != agg.domain {
        return None;
    }
    let terms = input.as_array()?;
    terms
        .iter()
        .all(|v| v.as_array().is_some_and(|a| a.len() == 3))
        .then(|| terms.clone())
}

pub(super) async fn prepare(cx: &mut ReportCx<'_>, def: &ReportDef, o: &Options) -> Result<Rollup> {
    if o.column_groups.len() != 1 || o.order.is_some() {
        return Ok(Rollup::new());
    }
    let mut parts = Vec::new();
    for (i, line) in def.lines.iter().enumerate() {
        let mut expressions = aggs(line);
        let Some((_, agg)) = expressions.next() else {
            continue;
        };
        if line.optional
            || expressions.next().is_some()
            || natives(line).next().is_some()
            || line.group.is_empty()
            || line.group.len() > 2
            || line.group.iter().any(|g| g.comodel.is_none())
            || !agg
                .field
                .as_deref()
                .and_then(|f| cx.env().registry().model(&agg.model)?.field(f))
                .is_some_and(|f| f.ty.type_name() == "monetary" && f.store)
        {
            return Ok(Rollup::new());
        }
        let Some(filters) = terms(agg) else {
            return Ok(Rollup::new());
        };
        parts.push((i, agg, filters));
    }
    let Some(&(index, first, _)) = parts.first() else {
        return Ok(Rollup::new());
    };
    let line = &def.lines[index];
    if parts.len() < 2
        || parts.iter().any(|(i, a, _)| {
            a.model != first.model
                || a.date != first.date
                || a.field != first.field
                || def.lines[*i].groupby != line.groupby
        })
    {
        return Ok(Rollup::new());
    }
    let result = if line.group.len() == 1 {
        categories(cx, o, line, &parts).await?
    } else {
        relations(cx, o, line, &parts).await?
    };
    Ok(result.unwrap_or_default())
}

type Part<'a> = (usize, &'a Agg, Vec<Json>);

async fn categories(
    cx: &mut ReportCx<'_>,
    o: &Options,
    line: &LineDef,
    parts: &[Part<'_>],
) -> Result<Option<Rollup>> {
    let (_, first, filters) = &parts[0];
    let Some((last, prefix)) = filters.split_last() else {
        return Ok(None);
    };
    let Some(dimension) = last[0].as_str() else {
        return Ok(None);
    };
    let group = &line.group[0];
    let Some(field) = dimension.strip_prefix(&format!("{}.", group.name)) else {
        return Ok(None);
    };
    if !group
        .comodel
        .as_ref()
        .and_then(|m| cx.env().registry().model(m))
        .and_then(|m| m.field(field))
        .is_some_and(|f| f.store && f.ty.type_name() == "selection")
    {
        return Ok(None);
    }
    let mut buckets = BTreeMap::new();
    let mut out = Rollup::new();
    for (i, agg, terms) in parts {
        let Some((clause, common)) = terms.split_last() else {
            return Ok(None);
        };
        if common != prefix || agg.date_scope != first.date_scope || clause[0] != last[0] {
            return Ok(None);
        }
        let values = match clause[1].as_str() {
            Some("=") => std::slice::from_ref(&clause[2]),
            Some("in") => match clause[2].as_array() {
                Some(v) => v.as_slice(),
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        for value in values {
            let Some(key) = value.as_str() else {
                return Ok(None);
            };
            if buckets.insert(key, *i).is_some() {
                return Ok(None);
            }
        }
        out.insert(*i, Node::default());
    }
    let mut combined = (*first).clone();
    let mut terms = prefix.to_vec();
    terms.push(json!([dimension, "in", buckets.keys().collect::<Vec<_>>()]));
    combined.domain = Domain::from_json(&Json::Array(terms))?;
    let limit = cx.bounds().max_screen_lines;
    let query = ReadGroup::new(scope(cx.env(), &combined, o, 0)?)
        .groupby([dimension, group.name.as_str()])
        .aggregates([spec(first)])
        .limit(limit as u64 + 1);
    let groups = cx
        .env()
        .records(&first.model)?
        ._read_group(cx.tx(), query)
        .await?;
    if groups.len() > limit {
        return Ok(None);
    }
    for (row, v) in groups.column(0).iter().enumerate() {
        let GroupValue::Str(key) = v else {
            return Ok(None);
        };
        let Some(node) = buckets.get(key.as_ref()).and_then(|i| out.get_mut(i)) else {
            return Ok(None);
        };
        let Some(id) = groups.column(1)[row].record_id() else {
            return Ok(None);
        };
        node.add(&[id.get()], numeric(groups.column(2).get(row))?)?;
    }
    Ok(Some(out))
}

async fn relations(
    cx: &mut ReportCx<'_>,
    o: &Options,
    line: &LineDef,
    parts: &[Part<'_>],
) -> Result<Option<Rollup>> {
    let group = &line.group[1];
    let Some(target) = group.comodel.as_deref() else {
        return Ok(None);
    };
    let Some(model) = cx.env().registry().model(target) else {
        return Ok(None);
    };
    if model.field("active").is_some() {
        return Ok(None);
    }
    let prefix = format!("{}.", group.name);
    let mut batches: Vec<(_, Domain, Vec<_>)> = Vec::new();
    let mut out = Rollup::new();
    let mut shared = false;
    for (i, agg, terms) in parts {
        let mut filters = Vec::new();
        let mut probes = Vec::new();
        for term in terms {
            if let Some(field) = term[0].as_str().and_then(|x| x.strip_prefix(&prefix)) {
                if !matches!(term[1].as_str(), Some("any" | "not any"))
                    || !model
                        .field(field)
                        .is_some_and(|f| f.ty.type_name() == "one2many")
                {
                    return Ok(None);
                }
                probes.push((
                    Domain::from_json(&json!([[field, "any", term[2]]]))?,
                    term[1] == "any",
                ));
            } else {
                filters.push(term.clone())
            }
        }
        let domain = Domain::from_json(&Json::Array(filters))?;
        if let Some((_, _, members)) = batches
            .iter_mut()
            .find(|(s, d, _)| *s == agg.date_scope && *d == domain)
        {
            shared = true;
            members.push((*i, probes));
        } else {
            batches.push((agg.date_scope, domain, vec![(*i, probes)]));
        }
        out.insert(*i, Node::default());
    }
    if !shared {
        return Ok(None);
    }
    let env = cx.env().clone();
    // Bound the *classified* rows too, even if several logical lines overlap.
    let mut budget = cx.bounds().max_screen_lines.saturating_mul(8);
    let mut classified = budget;
    for (date_scope, domain, members) in batches {
        let mut agg = parts[0].1.clone();
        agg.date_scope = date_scope;
        agg.domain = domain;
        let query = ReadGroup::new(scope(&env, &agg, o, 0)?)
            .groupby(line.groupby.clone())
            .aggregates([spec(&agg)])
            .limit(budget as u64 + 1);
        let groups = env.records(&agg.model)?._read_group(cx.tx(), query).await?;
        if groups.len() > budget {
            return Ok(None);
        }
        budget -= groups.len();
        if groups.is_empty() {
            continue;
        }
        let mut flags = std::collections::HashMap::new();
        if members.iter().any(|(_, p)| !p.is_empty()) {
            let ids: BTreeSet<_> = groups
                .column(1)
                .iter()
                .filter_map(GroupValue::record_id)
                .map(|id| id.get())
                .collect();
            let related = env.records(target)?;
            let candidates = Domain::from_json(&json!([["id", "in", ids]]))?;
            // A denied related row must retain the original domain semantics.
            if related.search_count(cx.tx(), &candidates, None).await? != ids.len() as u64 {
                return Ok(None);
            }
            for (probe, _) in members.iter().flat_map(|(_, p)| p) {
                if flags.contains_key(probe) {
                    continue;
                }
                let found = related
                    .search(cx.tx(), &(candidates.clone() & probe.clone()))
                    .await?;
                flags.insert(
                    probe.clone(),
                    found.ids().into_iter().collect::<BTreeSet<_>>(),
                );
            }
        }
        for row in 0..groups.len() {
            let (Some(a), Some(b)) = (
                groups.column(0)[row].record_id(),
                groups.column(1)[row].record_id(),
            ) else {
                return Ok(None);
            };
            let amount = numeric(groups.column(2).get(row))?;
            for (i, probes) in &members {
                if probes
                    .iter()
                    .all(|(probe, positive)| flags[probe].contains(&b.get()) == *positive)
                {
                    if classified == 0 {
                        return Ok(None);
                    }
                    classified -= 1;
                    out.get_mut(i)
                        .ok_or_else(|| Error::internal("Missing report group."))?
                        .add(&[a.get(), b.get()], amount)?;
                }
            }
        }
    }
    Ok(Some(out))
}
