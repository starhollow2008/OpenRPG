use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::engine::EngineError;
use crate::rules::{FormulaRegistry, RuleValue};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum StatModifierKind {
    Flat,
    Percent,
}

/// How modifiers sharing a scaling group contribute to a stat.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatModifierStacking {
    #[default]
    Additive,
    Highest,
    Lowest,
    Replace,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatModifier {
    source: String,
    kind: StatModifierKind,
    value: f64,
    #[serde(default)]
    priority: i32,
    #[serde(default)]
    stacking: StatModifierStacking,
    #[serde(default)]
    source_tags: BTreeSet<String>,
    #[serde(default)]
    scaling_group: Option<String>,
    #[serde(default)]
    expires_at_tick: Option<u64>,
}

impl StatModifier {
    pub fn flat(source: impl Into<String>, value: f64) -> Self {
        Self {
            source: source.into(),
            kind: StatModifierKind::Flat,
            value,
            priority: 0,
            stacking: StatModifierStacking::Additive,
            source_tags: BTreeSet::new(),
            scaling_group: None,
            expires_at_tick: None,
        }
    }

    pub fn percent(source: impl Into<String>, value: f64) -> Self {
        Self {
            source: source.into(),
            kind: StatModifierKind::Percent,
            value,
            priority: 0,
            stacking: StatModifierStacking::Additive,
            source_tags: BTreeSet::new(),
            scaling_group: None,
            expires_at_tick: None,
        }
    }

    pub fn with_metadata(
        mut self,
        priority: i32,
        stacking: StatModifierStacking,
        source_tags: impl IntoIterator<Item = String>,
        scaling_group: Option<String>,
        expires_at_tick: Option<u64>,
    ) -> Self {
        self.priority = priority;
        self.stacking = stacking;
        self.source_tags = source_tags.into_iter().collect();
        self.scaling_group = scaling_group;
        self.expires_at_tick = expires_at_tick;
        self
    }

    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn priority(&self) -> i32 {
        self.priority
    }
    pub fn stacking(&self) -> StatModifierStacking {
        self.stacking
    }
    pub fn source_tags(&self) -> &BTreeSet<String> {
        &self.source_tags
    }
    pub fn scaling_group(&self) -> Option<&str> {
        self.scaling_group.as_deref()
    }
    pub fn expires_at_tick(&self) -> Option<u64> {
        self.expires_at_tick
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatValue {
    base: f64,
    floor: Option<f64>,
    cap: Option<f64>,
    #[serde(default)]
    modifiers: Vec<StatModifier>,
    #[serde(default)]
    derived_formula: Option<String>,
}

impl StatValue {
    fn new(base: f64) -> Self {
        Self {
            base,
            floor: None,
            cap: None,
            modifiers: Vec::new(),
            derived_formula: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatBlock {
    #[serde(default)]
    stats: BTreeMap<String, StatValue>,
    #[serde(default)]
    categories: BTreeMap<String, String>,
}

impl StatBlock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn define_stat(&mut self, id: impl Into<String>, base: f64) {
        self.stats.insert(id.into(), StatValue::new(base));
    }

    pub fn define_category(&mut self, id: impl Into<String>, value: impl Into<String>) {
        self.categories.insert(id.into(), value.into());
    }

    pub fn category_value(&self, id: &str) -> Option<&str> {
        self.categories.get(id).map(String::as_str)
    }

    pub fn categories(&self) -> &BTreeMap<String, String> {
        &self.categories
    }

    pub fn add_modifier_with_metadata(
        &mut self,
        id: &str,
        modifier: StatModifier,
    ) -> Result<(), EngineError> {
        if modifier.source.trim().is_empty()
            || !modifier.value.is_finite()
            || modifier.source_tags.iter().any(|tag| tag.trim().is_empty())
            || modifier
                .scaling_group
                .as_ref()
                .is_some_and(|group| group.trim().is_empty())
        {
            return Err(EngineError::validation(
                "STAT_MODIFIER_INVALID",
                "modifier metadata and value must be valid",
            ));
        }
        let stat = self.stats.get_mut(id).ok_or_else(|| {
            EngineError::validation("STAT_UNKNOWN", format!("stat {id} is not defined"))
        })?;
        stat.modifiers.push(modifier);
        Ok(())
    }

    pub fn remove_modifiers_by_tag(&mut self, tag: &str) {
        for stat in self.stats.values_mut() {
            stat.modifiers
                .retain(|modifier| !modifier.source_tags.contains(tag));
        }
    }

    /// Remove temporary modifiers whose exclusive expiry tick has arrived.
    pub fn expire_modifiers(&mut self, current_tick: u64) -> usize {
        let mut removed = 0;
        for stat in self.stats.values_mut() {
            let before = stat.modifiers.len();
            stat.modifiers.retain(|modifier| {
                modifier
                    .expires_at_tick
                    .is_none_or(|tick| current_tick < tick)
            });
            removed += before - stat.modifiers.len();
        }
        removed
    }

    pub fn define_stat_checked(
        &mut self,
        id: impl Into<String>,
        base: f64,
    ) -> Result<(), EngineError> {
        let id = id.into();
        if id.trim().is_empty() || !base.is_finite() {
            return Err(EngineError::validation(
                "STAT_VALUE_INVALID",
                "stat IDs must be non-empty and base values must be finite",
            ));
        }
        self.define_stat(id, base);
        Ok(())
    }

    pub fn set_base(&mut self, id: &str, base: f64) -> Result<(), EngineError> {
        if !base.is_finite() {
            return Err(EngineError::validation(
                "STAT_VALUE_INVALID",
                "stat base value must be finite",
            ));
        }
        let stat = self.stats.get_mut(id).ok_or_else(|| {
            EngineError::validation("STAT_UNKNOWN", format!("stat {id} is not defined"))
        })?;
        stat.base = base;
        Ok(())
    }

    pub fn set_derived_formula(
        &mut self,
        id: &str,
        formula: impl Into<String>,
    ) -> Result<(), EngineError> {
        let formula = formula.into();
        if formula.trim().is_empty() || formula.len() > 4096 {
            return Err(EngineError::validation(
                "STAT_FORMULA_INVALID",
                "derived stat formula must be non-empty and at most 4096 bytes",
            ));
        }
        let stat = self.stats.get_mut(id).ok_or_else(|| {
            EngineError::validation("STAT_UNKNOWN", format!("stat {id} is not defined"))
        })?;
        stat.derived_formula = Some(formula);
        Ok(())
    }

    pub fn derived_value(
        &self,
        id: &str,
        formulas: &FormulaRegistry,
        context: &BTreeMap<String, RuleValue>,
    ) -> Result<Option<f64>, EngineError> {
        let Some(stat) = self.stats.get(id) else {
            return Ok(None);
        };
        let Some(formula) = stat.derived_formula.as_deref() else {
            return Ok(None);
        };
        let mut formula_context = context.clone();
        formula_context.insert("base".into(), RuleValue::Number(stat.base));
        let (value, _) = formulas.evaluate_formula(formula, &formula_context)?;
        if !value.is_finite() {
            return Err(EngineError::validation(
                "STAT_FORMULA_INVALID",
                "derived stat formula returned a non-finite value",
            ));
        }
        Ok(Some(resolve_stat_value(stat, value)))
    }

    pub fn set_bounds_checked(
        &mut self,
        id: &str,
        floor: Option<f64>,
        cap: Option<f64>,
    ) -> Result<(), EngineError> {
        if floor.is_some_and(|value| !value.is_finite())
            || cap.is_some_and(|value| !value.is_finite())
            || matches!((floor, cap), (Some(floor), Some(cap)) if floor > cap)
        {
            return Err(EngineError::validation(
                "STAT_BOUNDS_INVALID",
                "stat bounds must be finite and floor cannot exceed cap",
            ));
        }
        if !self.stats.contains_key(id) {
            return Err(EngineError::validation(
                "STAT_UNKNOWN",
                format!("stat {id} is not defined"),
            ));
        }
        self.set_bounds(id, floor, cap);
        Ok(())
    }

    pub fn add_flat_modifier_checked(
        &mut self,
        id: &str,
        source: impl Into<String>,
        value: f64,
    ) -> Result<(), EngineError> {
        let source = source.into();
        if source.trim().is_empty() || !value.is_finite() {
            return Err(EngineError::validation(
                "STAT_MODIFIER_INVALID",
                "modifier source must be non-empty and value must be finite",
            ));
        }
        if !self.stats.contains_key(id) {
            return Err(EngineError::validation(
                "STAT_UNKNOWN",
                format!("stat {id} is not defined"),
            ));
        }
        self.add_flat_modifier(id, source, value);
        Ok(())
    }

    pub fn add_percent_modifier_checked(
        &mut self,
        id: &str,
        source: impl Into<String>,
        value: f64,
    ) -> Result<(), EngineError> {
        let source = source.into();
        if source.trim().is_empty() || !value.is_finite() {
            return Err(EngineError::validation(
                "STAT_MODIFIER_INVALID",
                "modifier source must be non-empty and value must be finite",
            ));
        }
        if !self.stats.contains_key(id) {
            return Err(EngineError::validation(
                "STAT_UNKNOWN",
                format!("stat {id} is not defined"),
            ));
        }
        self.add_percent_modifier(id, source, value);
        Ok(())
    }

    pub fn set_bounds(&mut self, id: &str, floor: Option<f64>, cap: Option<f64>) {
        if let Some(stat) = self.stats.get_mut(id) {
            stat.floor = floor;
            stat.cap = cap;
        }
    }

    pub fn add_flat_modifier(&mut self, id: &str, source: impl Into<String>, value: f64) {
        if let Some(stat) = self.stats.get_mut(id) {
            stat.modifiers.push(StatModifier::flat(source, value));
        }
    }

    pub fn add_percent_modifier(&mut self, id: &str, source: impl Into<String>, value: f64) {
        if let Some(stat) = self.stats.get_mut(id) {
            stat.modifiers.push(StatModifier::percent(source, value));
        }
    }

    /// Remove every modifier contributed by `source` across all stats.
    /// This lets derived systems rebuild their contributions after state changes.
    pub fn remove_modifiers_by_source(&mut self, source: &str) {
        for stat in self.stats.values_mut() {
            stat.modifiers.retain(|modifier| modifier.source != source);
        }
    }

    pub fn base_value(&self, id: &str) -> Option<f64> {
        self.stats.get(id).map(|stat| stat.base)
    }

    pub fn final_value(&self, id: &str) -> Option<f64> {
        let stat = self.stats.get(id)?;
        Some(resolve_stat_value(stat, stat.base))
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        for (id, stat) in &self.stats {
            if id.trim().is_empty()
                || !stat.base.is_finite()
                || stat.floor.is_some_and(|value| !value.is_finite())
                || stat.cap.is_some_and(|value| !value.is_finite())
                || matches!((stat.floor, stat.cap), (Some(floor), Some(cap)) if floor > cap)
                || stat
                    .derived_formula
                    .as_ref()
                    .is_some_and(|formula| formula.trim().is_empty() || formula.len() > 4096)
                || stat.modifiers.iter().any(|modifier| {
                    modifier.source.trim().is_empty()
                        || !modifier.value.is_finite()
                        || modifier.source_tags.iter().any(|tag| tag.trim().is_empty())
                        || modifier
                            .scaling_group
                            .as_ref()
                            .is_some_and(|group| group.trim().is_empty())
                })
            {
                return Err(EngineError::validation(
                    "STAT_BLOCK_INVALID",
                    format!("stat block entry {id} contains invalid values"),
                ));
            }
        }
        if self
            .categories
            .iter()
            .any(|(id, value)| id.trim().is_empty() || value.trim().is_empty())
        {
            return Err(EngineError::validation(
                "STAT_BLOCK_INVALID",
                "categorical stat IDs and values must be non-empty",
            ));
        }
        Ok(())
    }
}

fn resolve_stat_value(stat: &StatValue, base: f64) -> f64 {
    let mut modifiers = stat.modifiers.iter().collect::<Vec<_>>();
    modifiers.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.source.cmp(&b.source))
    });
    let mut groups: BTreeMap<(StatModifierKind, String), Vec<&StatModifier>> = BTreeMap::new();
    let mut resolved = Vec::new();
    for modifier in modifiers {
        if let Some(group) = &modifier.scaling_group {
            groups
                .entry((modifier.kind.clone(), group.clone()))
                .or_default()
                .push(modifier);
        } else {
            resolved.push(modifier);
        }
    }
    for (_, mut group) in groups {
        group.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then_with(|| a.source.cmp(&b.source))
        });
        let mode = group
            .last()
            .map(|modifier| modifier.stacking)
            .unwrap_or_default();
        match mode {
            StatModifierStacking::Additive => resolved.extend(group),
            StatModifierStacking::Highest => {
                if let Some(value) = group.into_iter().max_by(|a, b| a.value.total_cmp(&b.value)) {
                    resolved.push(value);
                }
            }
            StatModifierStacking::Lowest => {
                if let Some(value) = group.into_iter().min_by(|a, b| a.value.total_cmp(&b.value)) {
                    resolved.push(value);
                }
            }
            StatModifierStacking::Replace => {
                if let Some(value) = group.pop() {
                    resolved.push(value);
                }
            }
        }
    }
    resolved.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.source.cmp(&b.source))
    });
    let flat_total = resolved
        .iter()
        .filter(|modifier| modifier.kind == StatModifierKind::Flat)
        .map(|modifier| modifier.value)
        .sum::<f64>();
    let percent_total = resolved
        .iter()
        .filter(|modifier| modifier.kind == StatModifierKind::Percent)
        .map(|modifier| modifier.value)
        .sum::<f64>();
    let mut value = (base + flat_total) * (1.0 + percent_total);
    if let Some(floor) = stat.floor {
        value = value.max(floor);
    }
    if let Some(cap) = stat.cap {
        value = value.min(cap);
    }
    value
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResourceValue {
    max: f64,
    current: f64,
}

impl ResourceValue {
    fn new(max: f64, current: f64) -> Self {
        Self {
            max,
            current: current.clamp(0.0, max),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResourcePool {
    resources: BTreeMap<String, ResourceValue>,
}

impl ResourcePool {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn define(&mut self, id: impl Into<String>, max: f64, current: f64) {
        self.resources
            .insert(id.into(), ResourceValue::new(max, current));
    }

    pub fn define_checked(
        &mut self,
        id: impl Into<String>,
        max: f64,
        current: f64,
    ) -> Result<(), EngineError> {
        let id = id.into();
        if id.trim().is_empty()
            || !max.is_finite()
            || max < 0.0
            || !current.is_finite()
            || current < 0.0
            || current > max
        {
            return Err(EngineError::validation(
                "RESOURCE_VALUE_INVALID",
                "resource ID must be non-empty and current/max values must be finite and within bounds",
            ));
        }
        self.define(id, max, current);
        Ok(())
    }

    pub fn current(&self, id: &str) -> Option<f64> {
        self.resources.get(id).map(|resource| resource.current)
    }

    pub fn max(&self, id: &str) -> Option<f64> {
        self.resources.get(id).map(|resource| resource.max)
    }

    pub fn spend(&mut self, id: &str, amount: f64) -> Result<(), EngineError> {
        let resource = self.resource_mut(id)?;
        if amount < 0.0 {
            return Err(EngineError::validation(
                "RESOURCE_AMOUNT_INVALID",
                "resource spend amount must be non-negative",
            ));
        }
        if resource.current < amount {
            return Err(EngineError::validation(
                "RESOURCE_INSUFFICIENT",
                format!("resource {id} has insufficient current value"),
            ));
        }
        resource.current -= amount;
        Ok(())
    }

    pub fn restore(&mut self, id: &str, amount: f64) -> Result<(), EngineError> {
        let resource = self.resource_mut(id)?;
        if amount < 0.0 {
            return Err(EngineError::validation(
                "RESOURCE_AMOUNT_INVALID",
                "resource restore amount must be non-negative",
            ));
        }
        resource.current = (resource.current + amount).min(resource.max);
        Ok(())
    }

    fn resource_mut(&mut self, id: &str) -> Result<&mut ResourceValue, EngineError> {
        self.resources.get_mut(id).ok_or_else(|| {
            EngineError::validation("RESOURCE_UNKNOWN", format!("resource {id} is not defined"))
        })
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        for (id, resource) in &self.resources {
            if id.trim().is_empty()
                || !resource.max.is_finite()
                || resource.max < 0.0
                || !resource.current.is_finite()
                || resource.current < 0.0
                || resource.current > resource.max
            {
                return Err(EngineError::validation(
                    "RESOURCE_POOL_INVALID",
                    format!("resource {id} contains invalid values"),
                ));
            }
        }
        Ok(())
    }
}
