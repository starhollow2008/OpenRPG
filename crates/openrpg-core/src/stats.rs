use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::engine::EngineError;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StatModifierKind {
    Flat,
    Percent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatModifier {
    source: String,
    kind: StatModifierKind,
    value: f64,
}

impl StatModifier {
    pub fn flat(source: impl Into<String>, value: f64) -> Self {
        Self {
            source: source.into(),
            kind: StatModifierKind::Flat,
            value,
        }
    }

    pub fn percent(source: impl Into<String>, value: f64) -> Self {
        Self {
            source: source.into(),
            kind: StatModifierKind::Percent,
            value,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatValue {
    base: f64,
    floor: Option<f64>,
    cap: Option<f64>,
    modifiers: Vec<StatModifier>,
}

impl StatValue {
    fn new(base: f64) -> Self {
        Self {
            base,
            floor: None,
            cap: None,
            modifiers: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatBlock {
    stats: BTreeMap<String, StatValue>,
}

impl StatBlock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn define_stat(&mut self, id: impl Into<String>, base: f64) {
        self.stats.insert(id.into(), StatValue::new(base));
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
        let flat_total = stat
            .modifiers
            .iter()
            .filter(|modifier| modifier.kind == StatModifierKind::Flat)
            .map(|modifier| modifier.value)
            .sum::<f64>();
        let percent_total = stat
            .modifiers
            .iter()
            .filter(|modifier| modifier.kind == StatModifierKind::Percent)
            .map(|modifier| modifier.value)
            .sum::<f64>();

        let mut value = (stat.base + flat_total) * (1.0 + percent_total);
        if let Some(floor) = stat.floor {
            value = value.max(floor);
        }
        if let Some(cap) = stat.cap {
            value = value.min(cap);
        }
        Some(value)
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        for (id, stat) in &self.stats {
            if id.trim().is_empty()
                || !stat.base.is_finite()
                || stat.floor.is_some_and(|value| !value.is_finite())
                || stat.cap.is_some_and(|value| !value.is_finite())
                || matches!((stat.floor, stat.cap), (Some(floor), Some(cap)) if floor > cap)
                || stat.modifiers.iter().any(|modifier| {
                    modifier.source.trim().is_empty() || !modifier.value.is_finite()
                })
            {
                return Err(EngineError::validation(
                    "STAT_BLOCK_INVALID",
                    format!("stat block entry {id} contains invalid values"),
                ));
            }
        }
        Ok(())
    }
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
