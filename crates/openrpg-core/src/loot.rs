use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{engine::EngineError, namespaced_id::NamespacedId, rng::DeterministicRng};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum Rarity {
    Common,
    Uncommon,
    Rare,
    Epic,
    Legendary,
    Custom(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct QuantityRange {
    min: u32,
    max: u32,
}
impl QuantityRange {
    pub fn new(min: u32, max: u32) -> Result<Self, EngineError> {
        if min == 0 || min > max {
            return Err(invalid(
                "LOOT_QUANTITY_RANGE_INVALID",
                "quantity range must satisfy 0 < min <= max",
            ));
        }
        Ok(Self { min, max })
    }
    pub fn min(&self) -> u32 {
        self.min
    }
    pub fn max(&self) -> u32 {
        self.max
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct DropCondition {
    required_tags: BTreeSet<String>,
    excluded_tags: BTreeSet<String>,
}
impl DropCondition {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn requiring(mut self, tag: impl Into<String>) -> Self {
        self.required_tags.insert(tag.into());
        self
    }
    pub fn excluding(mut self, tag: impl Into<String>) -> Self {
        self.excluded_tags.insert(tag.into());
        self
    }
    pub fn matches(&self, context: &LootContext) -> bool {
        self.required_tags.is_subset(&context.tags) && self.excluded_tags.is_disjoint(&context.tags)
    }
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LootContext {
    tags: BTreeSet<String>,
}
impl LootContext {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.insert(tag.into());
        self
    }
    pub fn tags(&self) -> &BTreeSet<String> {
        &self.tags
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LootEntry {
    item_id: String,
    weight: u32,
    quantity: QuantityRange,
    rarity: Rarity,
    unique: bool,
    condition: DropCondition,
}
impl LootEntry {
    pub fn new(
        item_id: impl Into<String>,
        weight: u32,
        quantity: QuantityRange,
    ) -> Result<Self, EngineError> {
        let item_id = item_id.into();
        NamespacedId::parse(&item_id)?;
        if weight == 0 {
            return Err(invalid(
                "LOOT_WEIGHT_INVALID",
                "loot entry weight must be greater than zero",
            ));
        }
        Ok(Self {
            item_id,
            weight,
            quantity,
            rarity: Rarity::Common,
            unique: false,
            condition: DropCondition::default(),
        })
    }
    pub fn with_rarity(mut self, rarity: Rarity) -> Self {
        self.rarity = rarity;
        self
    }
    pub fn unique(mut self) -> Self {
        self.unique = true;
        self
    }
    pub fn with_condition(mut self, condition: DropCondition) -> Self {
        self.condition = condition;
        self
    }
    pub fn item_id(&self) -> &str {
        &self.item_id
    }
    pub fn weight(&self) -> u32 {
        self.weight
    }
    pub fn quantity(&self) -> &QuantityRange {
        &self.quantity
    }
    pub fn rarity(&self) -> &Rarity {
        &self.rarity
    }
    pub fn is_unique(&self) -> bool {
        self.unique
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LootTable {
    id: String,
    entries: Vec<LootEntry>,
}
impl LootTable {
    pub fn new(id: impl Into<String>) -> Result<Self, EngineError> {
        let id = id.into();
        NamespacedId::parse(&id)?;
        Ok(Self {
            id,
            entries: Vec::new(),
        })
    }
    pub fn with_entry(mut self, entry: LootEntry) -> Self {
        self.entries.push(entry);
        self
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn entries(&self) -> &[LootEntry] {
        &self.entries
    }

    /// Performs `rolls` weighted draws. Unique items can appear at most once per generation.
    pub fn generate(
        &self,
        rolls: u32,
        context: &LootContext,
        rng: &mut DeterministicRng,
    ) -> Result<Vec<LootDrop>, EngineError> {
        let mut drops = Vec::new();
        let mut unique_seen = BTreeSet::new();
        for _ in 0..rolls {
            let eligible = self
                .entries
                .iter()
                .filter(|entry| {
                    entry.condition.matches(context)
                        && (!entry.unique || !unique_seen.contains(&entry.item_id))
                })
                .collect::<Vec<_>>();
            let total_weight = eligible.iter().try_fold(0_u32, |total, entry| {
                total.checked_add(entry.weight).ok_or_else(|| {
                    invalid("LOOT_WEIGHT_OVERFLOW", "eligible loot weights exceed u32")
                })
            })?;
            if total_weight == 0 {
                break;
            }
            let roll = rng.range_u32(1..=total_weight);
            let mut cursor = roll;
            let selected = eligible
                .into_iter()
                .find(|entry| {
                    if cursor <= entry.weight {
                        true
                    } else {
                        cursor -= entry.weight;
                        false
                    }
                })
                .expect("positive total weight must select an entry");
            let quantity = rng.range_u32(selected.quantity.min..=selected.quantity.max);
            if selected.unique {
                unique_seen.insert(selected.item_id.clone());
            }
            drops.push(LootDrop {
                item_id: selected.item_id.clone(),
                quantity,
                rarity: selected.rarity.clone(),
            });
        }
        Ok(drops)
    }

    /// Runs independent generations from consecutive deterministic seeds for balance previews.
    pub fn simulate(
        &self,
        generations: u32,
        rolls_per_generation: u32,
        context: &LootContext,
        seed: u64,
    ) -> Result<LootSimulation, EngineError> {
        let mut counts = std::collections::BTreeMap::<String, u64>::new();
        let mut total_items = 0_u64;
        for index in 0..generations {
            let mut rng = DeterministicRng::seeded(seed.wrapping_add(u64::from(index)));
            for drop in self.generate(rolls_per_generation, context, &mut rng)? {
                *counts.entry(drop.item_id).or_default() += u64::from(drop.quantity);
                total_items += u64::from(drop.quantity);
            }
        }
        Ok(LootSimulation {
            generations,
            total_items,
            item_quantities: counts,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LootDrop {
    item_id: String,
    quantity: u32,
    rarity: Rarity,
}
impl LootDrop {
    pub fn item_id(&self) -> &str {
        &self.item_id
    }
    pub fn quantity(&self) -> u32 {
        self.quantity
    }
    pub fn rarity(&self) -> &Rarity {
        &self.rarity
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LootSimulation {
    generations: u32,
    total_items: u64,
    item_quantities: std::collections::BTreeMap<String, u64>,
}
impl LootSimulation {
    pub fn generations(&self) -> u32 {
        self.generations
    }
    pub fn total_items(&self) -> u64 {
        self.total_items
    }
    pub fn item_quantities(&self) -> &std::collections::BTreeMap<String, u64> {
        &self.item_quantities
    }
}

fn invalid(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::validation(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> LootTable {
        LootTable::new("game:wolf_loot")
            .unwrap()
            .with_entry(LootEntry::new("game:pelt", 70, QuantityRange::new(1, 2).unwrap()).unwrap())
            .with_entry(
                LootEntry::new("game:fang", 30, QuantityRange::new(1, 1).unwrap())
                    .unwrap()
                    .with_rarity(Rarity::Uncommon)
                    .unique(),
            )
    }

    #[test]
    fn seeded_generation_is_reproducible_and_unique_is_enforced() {
        let table = table();
        let context = LootContext::new();
        let mut a = DeterministicRng::seeded(123);
        let mut b = DeterministicRng::seeded(123);
        let first = table.generate(20, &context, &mut a).unwrap();
        assert_eq!(first, table.generate(20, &context, &mut b).unwrap());
        assert_eq!(
            first
                .iter()
                .filter(|drop| drop.item_id() == "game:fang")
                .count(),
            1
        );
    }

    #[test]
    fn conditions_filter_drops_and_simulation_counts_items() {
        let table = LootTable::new("game:rare_only").unwrap().with_entry(
            LootEntry::new("game:gem", 1, QuantityRange::new(1, 1).unwrap())
                .unwrap()
                .with_condition(DropCondition::new().requiring("cave")),
        );
        let mut rng = DeterministicRng::seeded(1);
        assert!(
            table
                .generate(5, &LootContext::new(), &mut rng)
                .unwrap()
                .is_empty()
        );
        let result = table
            .simulate(4, 2, &LootContext::new().with_tag("cave"), 10)
            .unwrap();
        assert_eq!(result.total_items(), 8);
        assert_eq!(result.item_quantities()["game:gem"], 8);
    }
}
