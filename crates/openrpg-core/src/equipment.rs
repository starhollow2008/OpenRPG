use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::engine::EngineError;
use crate::namespaced_id::NamespacedId;
use crate::stats::StatBlock;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EquipmentStatModifier {
    stat_id: String,
    value: f64,
}
impl EquipmentStatModifier {
    pub fn new(stat_id: impl Into<String>, value: f64) -> Self {
        Self {
            stat_id: stat_id.into(),
            value,
        }
    }
    pub fn stat_id(&self) -> &str {
        &self.stat_id
    }
    pub fn value(&self) -> f64 {
        self.value
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EquipmentRequirements {
    stats: BTreeMap<String, f64>,
    tags: BTreeSet<String>,
}
impl EquipmentRequirements {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn require_stat(mut self, id: impl Into<String>, minimum: f64) -> Self {
        self.stats.insert(id.into(), minimum);
        self
    }
    pub fn require_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.insert(tag.into());
        self
    }
    pub fn stats(&self) -> &BTreeMap<String, f64> {
        &self.stats
    }
    pub fn tags(&self) -> &BTreeSet<String> {
        &self.tags
    }
    fn validate(&self, stats: &StatBlock, tags: &BTreeSet<String>) -> Result<(), EngineError> {
        for (id, minimum) in &self.stats {
            if stats.final_value(id).unwrap_or(f64::NEG_INFINITY) < *minimum {
                return Err(EngineError::validation(
                    "EQUIPMENT_REQUIREMENT_FAILED",
                    format!("equipment requires {id} >= {minimum}"),
                ));
            }
        }
        if let Some(tag) = self.tags.iter().find(|tag| !tags.contains(*tag)) {
            return Err(EngineError::validation(
                "EQUIPMENT_REQUIREMENT_FAILED",
                format!("equipment requires tag {tag}"),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct EquipmentSlotGroup {
    id: String,
    slots: BTreeSet<String>,
}
impl EquipmentSlotGroup {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            slots: BTreeSet::new(),
        }
    }
    pub fn with_slot(mut self, slot: impl Into<String>) -> Self {
        self.slots.insert(slot.into());
        self
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn slots(&self) -> &BTreeSet<String> {
        &self.slots
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EquipmentSetBonus {
    set_id: String,
    pieces: usize,
    modifiers: Vec<EquipmentStatModifier>,
    passive_abilities: Vec<String>,
}
impl EquipmentSetBonus {
    pub fn new(set_id: impl Into<String>, pieces: usize) -> Result<Self, EngineError> {
        let set_id = set_id.into();
        NamespacedId::parse(&set_id)?;
        if pieces == 0 {
            return Err(EngineError::validation(
                "EQUIPMENT_SET_INVALID",
                "set bonus piece count must be greater than zero",
            ));
        }
        Ok(Self {
            set_id,
            pieces,
            modifiers: Vec::new(),
            passive_abilities: Vec::new(),
        })
    }
    pub fn with_flat_modifier(mut self, stat_id: impl Into<String>, value: f64) -> Self {
        self.modifiers
            .push(EquipmentStatModifier::new(stat_id, value));
        self
    }
    pub fn with_passive(mut self, ability_id: impl Into<String>) -> Self {
        self.passive_abilities.push(ability_id.into());
        self
    }
    pub fn set_id(&self) -> &str {
        &self.set_id
    }
    pub fn pieces(&self) -> usize {
        self.pieces
    }
    pub fn validate(&self) -> Result<(), EngineError> {
        NamespacedId::parse(&self.set_id)?;
        if self.pieces == 0
            || self
                .modifiers
                .iter()
                .any(|modifier| modifier.stat_id.trim().is_empty() || !modifier.value.is_finite())
        {
            return Err(EngineError::validation(
                "EQUIPMENT_SET_INVALID",
                format!(
                    "equipment set bonus {} has invalid piece or modifier values",
                    self.set_id
                ),
            ));
        }
        for ability_id in &self.passive_abilities {
            NamespacedId::parse(ability_id)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EquipmentDefinition {
    item_id: String,
    allowed_slots: Vec<String>,
    flat_modifiers: Vec<EquipmentStatModifier>,
    #[serde(default)]
    required_slots: BTreeSet<String>,
    #[serde(default)]
    requirements: EquipmentRequirements,
    #[serde(default)]
    passive_abilities: Vec<String>,
    #[serde(default)]
    set_id: Option<String>,
    #[serde(default)]
    durability: Option<f64>,
    #[serde(default)]
    broken_modifier_scale: f64,
}
impl EquipmentDefinition {
    pub fn new<const N: usize>(item_id: impl Into<String>, allowed_slots: [&str; N]) -> Self {
        Self {
            item_id: item_id.into(),
            allowed_slots: allowed_slots.into_iter().map(ToString::to_string).collect(),
            flat_modifiers: Vec::new(),
            required_slots: BTreeSet::new(),
            requirements: EquipmentRequirements::default(),
            passive_abilities: Vec::new(),
            set_id: None,
            durability: None,
            broken_modifier_scale: 0.0,
        }
    }
    pub fn with_flat_modifier(mut self, stat_id: impl Into<String>, value: f64) -> Self {
        self.flat_modifiers
            .push(EquipmentStatModifier::new(stat_id, value));
        self
    }
    pub fn with_requirements(mut self, requirements: EquipmentRequirements) -> Self {
        self.requirements = requirements;
        self
    }
    pub fn with_two_handed(mut self, occupied_slots: &[&str]) -> Self {
        self.required_slots = occupied_slots.iter().map(|s| (*s).to_string()).collect();
        self
    }
    pub fn with_passive(mut self, ability_id: impl Into<String>) -> Self {
        self.passive_abilities.push(ability_id.into());
        self
    }
    pub fn with_set(mut self, set_id: impl Into<String>) -> Self {
        self.set_id = Some(set_id.into());
        self
    }
    pub fn with_durability(
        mut self,
        maximum: f64,
        broken_modifier_scale: f64,
    ) -> Result<Self, EngineError> {
        if !maximum.is_finite()
            || maximum <= 0.0
            || !broken_modifier_scale.is_finite()
            || !(0.0..=1.0).contains(&broken_modifier_scale)
        {
            return Err(EngineError::validation(
                "EQUIPMENT_DURABILITY_INVALID",
                "maximum durability must be positive and broken modifier scale must be between zero and one",
            ));
        }
        self.durability = Some(maximum);
        self.broken_modifier_scale = broken_modifier_scale;
        Ok(self)
    }
    pub fn item_id(&self) -> &str {
        &self.item_id
    }
    pub fn allows_slot(&self, slot_id: &str) -> bool {
        self.allowed_slots.iter().any(|slot| slot == slot_id)
    }
    pub fn flat_modifiers(&self) -> &[EquipmentStatModifier] {
        &self.flat_modifiers
    }
    pub fn requirements(&self) -> &EquipmentRequirements {
        &self.requirements
    }
    pub fn passive_abilities(&self) -> &[String] {
        &self.passive_abilities
    }
    pub fn set_id(&self) -> Option<&str> {
        self.set_id.as_deref()
    }
    pub fn max_durability(&self) -> Option<f64> {
        self.durability
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        NamespacedId::parse(&self.item_id)?;
        if self.allowed_slots.is_empty()
            || self.allowed_slots.iter().any(|slot| slot.trim().is_empty())
            || self.allowed_slots.iter().collect::<BTreeSet<_>>().len() != self.allowed_slots.len()
            || self
                .required_slots
                .iter()
                .any(|slot| !self.allowed_slots.contains(slot))
            || self
                .flat_modifiers
                .iter()
                .any(|modifier| modifier.stat_id.trim().is_empty() || !modifier.value.is_finite())
            || self
                .requirements
                .stats
                .values()
                .any(|value| !value.is_finite())
            || self
                .requirements
                .stats
                .keys()
                .any(|id| id.trim().is_empty())
            || self
                .requirements
                .tags
                .iter()
                .any(|tag| tag.trim().is_empty())
            || self
                .durability
                .is_some_and(|value| !value.is_finite() || value <= 0.0)
            || !self.broken_modifier_scale.is_finite()
            || !(0.0..=1.0).contains(&self.broken_modifier_scale)
        {
            return Err(EngineError::validation(
                "EQUIPMENT_DEFINITION_INVALID",
                format!(
                    "equipment definition {} contains invalid slots, modifiers, requirements, or durability",
                    self.item_id
                ),
            ));
        }
        for ability_id in &self.passive_abilities {
            NamespacedId::parse(ability_id)?;
        }
        if let Some(set_id) = &self.set_id {
            NamespacedId::parse(set_id)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Equipment {
    slots: BTreeSet<String>,
    equipped: BTreeMap<String, String>,
    #[serde(default)]
    slot_groups: BTreeMap<String, EquipmentSlotGroup>,
    #[serde(default)]
    durability: BTreeMap<String, f64>,
}
impl Equipment {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.slots.iter().any(|slot| slot.trim().is_empty())
            || self.slot_groups.iter().any(|(id, group)| {
                id != &group.id
                    || group.slots.is_empty()
                    || group.slots.iter().any(|slot| !self.slots.contains(slot))
            })
            || self.equipped.iter().any(|(slot, item)| {
                !self.slots.contains(slot) || NamespacedId::parse(item).is_err()
            })
            || self.durability.iter().any(|(item, value)| {
                NamespacedId::parse(item).is_err() || !value.is_finite() || *value < 0.0
            })
        {
            return Err(EngineError::validation(
                "EQUIPMENT_STATE_INVALID",
                "equipment slots, assignments, or durability values are invalid",
            ));
        }
        Ok(())
    }
    pub fn define_slot(&mut self, slot_id: impl Into<String>) {
        self.slots.insert(slot_id.into());
    }
    pub fn define_slot_group(&mut self, group: EquipmentSlotGroup) {
        for slot in &group.slots {
            self.slots.insert(slot.clone());
        }
        self.slot_groups.insert(group.id.clone(), group);
    }
    pub fn slot_groups(&self) -> impl Iterator<Item = &EquipmentSlotGroup> {
        self.slot_groups.values()
    }
    pub fn equip(
        &mut self,
        definition: &EquipmentDefinition,
        slot_id: &str,
    ) -> Result<Option<String>, EngineError> {
        NamespacedId::parse(definition.item_id())?;
        if !self.slots.contains(slot_id) {
            return Err(EngineError::validation(
                "EQUIPMENT_SLOT_UNKNOWN",
                format!("equipment slot {slot_id} is not defined"),
            ));
        }
        if !definition.allows_slot(slot_id) {
            return Err(EngineError::validation(
                "EQUIPMENT_SLOT_INVALID",
                format!(
                    "item {} cannot equip in slot {slot_id}",
                    definition.item_id()
                ),
            ));
        }
        let occupied = if definition.required_slots.is_empty() {
            vec![slot_id.to_string()]
        } else {
            definition.required_slots.iter().cloned().collect()
        };
        if !occupied.iter().any(|slot| slot == slot_id) {
            return Err(EngineError::validation(
                "EQUIPMENT_SLOT_INVALID",
                "the selected slot must be one of the slots occupied by this item",
            ));
        }
        if occupied.iter().any(|slot| !self.slots.contains(slot)) {
            return Err(EngineError::validation(
                "EQUIPMENT_SLOT_UNKNOWN",
                "a required equipment slot is not defined",
            ));
        }
        if occupied.iter().any(|slot| {
            self.equipped.contains_key(slot)
                && self.equipped.get(slot).map(String::as_str) != Some(definition.item_id())
        }) {
            return Err(EngineError::validation(
                "EQUIPMENT_SLOT_CONFLICT",
                "one or more required equipment slots are occupied",
            ));
        }
        let previous = self.equipped.get(slot_id).cloned();
        if let Some(previous_id) = previous.as_deref().filter(|id| *id != definition.item_id()) {
            self.equipped.retain(|_, equipped| equipped != previous_id);
            self.durability.remove(previous_id);
        }
        for slot in occupied {
            self.equipped.insert(slot, definition.item_id().to_string());
        }
        if let Some(max) = definition.durability {
            self.durability.insert(definition.item_id.clone(), max);
        }
        Ok(previous)
    }
    pub fn equip_with_stats(
        &mut self,
        definition: &EquipmentDefinition,
        slot_id: &str,
        stats: &StatBlock,
        tags: &BTreeSet<String>,
    ) -> Result<Option<String>, EngineError> {
        definition.requirements.validate(stats, tags)?;
        self.equip(definition, slot_id)
    }
    pub fn unequip(&mut self, slot_id: &str) -> Result<Option<String>, EngineError> {
        if !self.slots.contains(slot_id) {
            return Err(EngineError::validation(
                "EQUIPMENT_SLOT_UNKNOWN",
                format!("equipment slot {slot_id} is not defined"),
            ));
        }
        let Some(item) = self.equipped.remove(slot_id) else {
            return Ok(None);
        };
        self.equipped.retain(|_, equipped| equipped != &item);
        self.durability.remove(&item);
        Ok(Some(item))
    }
    pub fn equipped_item(&self, slot_id: &str) -> Option<&str> {
        self.equipped.get(slot_id).map(String::as_str)
    }
    pub fn durability(&self, item_id: &str) -> Option<f64> {
        self.durability.get(item_id).copied()
    }
    pub fn damage_item(&mut self, item_id: &str, amount: f64) -> Result<bool, EngineError> {
        if !amount.is_finite() || amount < 0.0 {
            return Err(EngineError::validation(
                "EQUIPMENT_DURABILITY_INVALID",
                "durability damage must be finite and non-negative",
            ));
        }
        let Some(value) = self.durability.get_mut(item_id) else {
            return Ok(false);
        };
        *value = (*value - amount).max(0.0);
        Ok(*value == 0.0)
    }
    pub fn repair_item(
        &mut self,
        definition: &EquipmentDefinition,
        amount: f64,
    ) -> Result<(), EngineError> {
        if !amount.is_finite() || amount < 0.0 {
            return Err(EngineError::validation(
                "EQUIPMENT_DURABILITY_INVALID",
                "durability repair must be finite and non-negative",
            ));
        }
        if let (Some(value), Some(max)) = (
            self.durability.get_mut(definition.item_id()),
            definition.durability,
        ) {
            *value = (*value + amount).min(max);
        }
        Ok(())
    }
    pub fn passive_abilities<'a>(
        &'a self,
        definitions: impl IntoIterator<Item = &'a EquipmentDefinition>,
    ) -> Vec<&'a str> {
        let by_id = definitions
            .into_iter()
            .map(|d| (d.item_id(), d))
            .collect::<BTreeMap<_, _>>();
        self.equipped
            .values()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|id| by_id.get(id.as_str()))
            .flat_map(|d| d.passive_abilities.iter().map(String::as_str))
            .collect()
    }
    pub fn active_passive_abilities<'a>(
        &'a self,
        definitions: impl IntoIterator<Item = &'a EquipmentDefinition>,
        bonuses: &[EquipmentSetBonus],
    ) -> Vec<String> {
        let definitions = definitions
            .into_iter()
            .map(|d| (d.item_id(), d))
            .collect::<BTreeMap<_, _>>();
        let equipped = self.equipped.values().collect::<BTreeSet<_>>();
        let mut result = equipped
            .iter()
            .filter_map(|id| definitions.get(id.as_str()))
            .flat_map(|d| d.passive_abilities.iter().cloned())
            .collect::<Vec<_>>();
        let mut counts = BTreeMap::<&str, usize>::new();
        for id in equipped {
            if let Some(set) = definitions.get(id.as_str()).and_then(|d| d.set_id()) {
                *counts.entry(set).or_default() += 1;
            }
        }
        for bonus in bonuses {
            if counts
                .get(bonus.set_id.as_str())
                .copied()
                .unwrap_or_default()
                >= bonus.pieces
            {
                result.extend(bonus.passive_abilities.iter().cloned());
            }
        }
        result
    }
    pub fn apply_set_bonuses<'a>(
        &self,
        stats: &mut StatBlock,
        definitions: impl IntoIterator<Item = &'a EquipmentDefinition>,
        bonuses: &[EquipmentSetBonus],
    ) {
        for bonus in bonuses {
            stats.remove_modifiers_by_source(&format!("equipment:set:{}", bonus.set_id));
        }
        let by_id = definitions
            .into_iter()
            .map(|d| (d.item_id(), d))
            .collect::<BTreeMap<_, _>>();
        let mut counts = BTreeMap::<&str, usize>::new();
        for id in self.equipped.values().collect::<BTreeSet<_>>() {
            if let Some(set) = by_id.get(id.as_str()).and_then(|d| d.set_id()) {
                *counts.entry(set).or_default() += 1;
            }
        }
        for bonus in bonuses {
            if counts
                .get(bonus.set_id.as_str())
                .copied()
                .unwrap_or_default()
                >= bonus.pieces
            {
                for modifier in &bonus.modifiers {
                    stats.add_flat_modifier(
                        &modifier.stat_id,
                        format!("equipment:set:{}", bonus.set_id),
                        modifier.value,
                    );
                }
            }
        }
    }
    pub fn apply_stat_modifiers<'a>(
        &self,
        stats: &mut StatBlock,
        definitions: impl IntoIterator<Item = &'a EquipmentDefinition>,
    ) {
        let definitions = definitions
            .into_iter()
            .map(|definition| (definition.item_id(), definition))
            .collect::<BTreeMap<_, _>>();
        for item_id in definitions.keys() {
            stats.remove_modifiers_by_source(&format!("equipment:{item_id}"));
        }
        for item_id in self.equipped.values().collect::<BTreeSet<_>>() {
            let Some(definition) = definitions.get(item_id.as_str()) else {
                continue;
            };
            let scale = match (self.durability.get(item_id.as_str()), definition.durability) {
                (Some(current), Some(_maximum)) if *current <= 0.0 => {
                    definition.broken_modifier_scale
                }
                (Some(current), Some(maximum)) => {
                    (*current / maximum).max(definition.broken_modifier_scale)
                }
                _ => 1.0,
            };
            for modifier in definition.flat_modifiers() {
                stats.add_flat_modifier(
                    modifier.stat_id(),
                    format!("equipment:{item_id}"),
                    modifier.value() * scale,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_handed_items_occupy_both_slots_and_prevent_conflicts() {
        let weapon = EquipmentDefinition::new("test:greatsword", ["main_hand"])
            .with_two_handed(&["main_hand", "off_hand"]);
        let shield = EquipmentDefinition::new("test:shield", ["off_hand"]);
        let mut equipment = Equipment::new();
        equipment.define_slot("main_hand");
        equipment.define_slot("off_hand");
        equipment.equip(&weapon, "main_hand").unwrap();
        assert_eq!(equipment.equipped_item("off_hand"), Some("test:greatsword"));
        assert_eq!(
            equipment.equip(&shield, "off_hand").unwrap_err().code(),
            "EQUIPMENT_SLOT_CONFLICT"
        );
        assert_eq!(
            equipment.unequip("off_hand").unwrap().as_deref(),
            Some("test:greatsword")
        );
        assert_eq!(equipment.equipped_item("main_hand"), None);
    }

    #[test]
    fn requirements_passives_sets_and_durability_affect_equipment() {
        let blade = EquipmentDefinition::new("test:blade", ["main_hand"])
            .with_flat_modifier("core:strength", 4.0)
            .with_requirements(
                EquipmentRequirements::new()
                    .require_stat("core:level", 3.0)
                    .require_tag("warrior"),
            )
            .with_passive("test:parry")
            .with_set("test:knight_set")
            .with_durability(10.0, 0.25)
            .unwrap();
        let bonus = EquipmentSetBonus::new("test:knight_set", 1)
            .unwrap()
            .with_flat_modifier("core:defense", 2.0)
            .with_passive("test:fortify");
        let mut stats = StatBlock::new();
        stats.define_stat("core:level", 5.0);
        stats.define_stat("core:strength", 10.0);
        stats.define_stat("core:defense", 1.0);
        let tags = ["warrior".to_string()].into_iter().collect();
        let mut equipment = Equipment::new();
        equipment.define_slot_group(
            EquipmentSlotGroup::new("hands")
                .with_slot("main_hand")
                .with_slot("off_hand"),
        );
        equipment
            .equip_with_stats(&blade, "main_hand", &stats, &tags)
            .unwrap();
        equipment.damage_item("test:blade", 10.0).unwrap();
        equipment.apply_stat_modifiers(&mut stats, [&blade]);
        equipment.apply_set_bonuses(&mut stats, [&blade], std::slice::from_ref(&bonus));
        assert_eq!(stats.final_value("core:strength"), Some(11.0));
        assert_eq!(stats.final_value("core:defense"), Some(3.0));
        assert_eq!(
            equipment.active_passive_abilities([&blade], &[bonus]),
            vec!["test:parry".to_string(), "test:fortify".to_string()]
        );
    }

    #[test]
    fn recalculating_equipment_modifiers_replaces_previous_contributions() {
        let blade = EquipmentDefinition::new("test:blade", ["main_hand"])
            .with_flat_modifier("core:strength", 4.0)
            .with_set("test:knight_set");
        let bonus = EquipmentSetBonus::new("test:knight_set", 1)
            .unwrap()
            .with_flat_modifier("core:strength", 2.0);
        let mut stats = StatBlock::new();
        stats.define_stat("core:strength", 10.0);
        let mut equipment = Equipment::new();
        equipment.define_slot("main_hand");
        equipment.equip(&blade, "main_hand").unwrap();

        for _ in 0..3 {
            equipment.apply_stat_modifiers(&mut stats, [&blade]);
            equipment.apply_set_bonuses(&mut stats, [&blade], std::slice::from_ref(&bonus));
        }
        assert_eq!(stats.final_value("core:strength"), Some(16.0));

        equipment.unequip("main_hand").unwrap();
        equipment.apply_stat_modifiers(&mut stats, [&blade]);
        equipment.apply_set_bonuses(&mut stats, [&blade], std::slice::from_ref(&bonus));
        assert_eq!(stats.final_value("core:strength"), Some(10.0));
    }
}
