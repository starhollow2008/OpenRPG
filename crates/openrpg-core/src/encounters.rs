use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{engine::EngineError, namespaced_id::NamespacedId, rng::DeterministicRng};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EncounterType {
    Combat,
    Dialogue,
    Exploration,
    SkillChallenge,
    Random,
    Boss,
    Scripted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SpawnGroup {
    id: String,
    entity_id: String,
    min_count: u32,
    max_count: u32,
}

impl SpawnGroup {
    pub fn new(
        id: impl Into<String>,
        entity_id: impl Into<String>,
        min_count: u32,
        max_count: u32,
    ) -> Result<Self, EngineError> {
        let id = id.into();
        let entity_id = entity_id.into();
        NamespacedId::parse(&id)?;
        NamespacedId::parse(&entity_id)?;
        if min_count == 0 || min_count > max_count {
            return Err(invalid(
                "ENCOUNTER_SPAWN_RANGE_INVALID",
                "spawn count range must satisfy 0 < min <= max",
            ));
        }
        Ok(Self {
            id,
            entity_id,
            min_count,
            max_count,
        })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn entity_id(&self) -> &str {
        &self.entity_id
    }
    pub fn min_count(&self) -> u32 {
        self.min_count
    }
    pub fn max_count(&self) -> u32 {
        self.max_count
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EncounterScaling {
    /// Additional entities per party member above the first.
    additional_per_member: u32,
    /// Optional fixed count adjustment, applied after party scaling.
    flat_adjustment: i32,
}

impl EncounterScaling {
    pub fn new(additional_per_member: u32, flat_adjustment: i32) -> Self {
        Self {
            additional_per_member,
            flat_adjustment,
        }
    }
    pub fn additional_per_member(&self) -> u32 {
        self.additional_per_member
    }
    pub fn flat_adjustment(&self) -> i32 {
        self.flat_adjustment
    }

    fn apply(&self, base: u32, party_size: u32) -> Result<u32, EngineError> {
        let party_bonus = self
            .additional_per_member
            .checked_mul(party_size.saturating_sub(1))
            .ok_or_else(|| invalid("ENCOUNTER_SCALING_OVERFLOW", "party scaling overflow"))?;
        let scaled = i64::from(base) + i64::from(party_bonus) + i64::from(self.flat_adjustment);
        u32::try_from(scaled.max(0)).map_err(|_| {
            invalid(
                "ENCOUNTER_SCALING_OVERFLOW",
                "scaled spawn count exceeds u32",
            )
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EncounterDefinition {
    id: String,
    encounter_type: EncounterType,
    spawn_groups: Vec<SpawnGroup>,
    scaling: Option<EncounterScaling>,
    required_flags: Vec<String>,
    rewards: Vec<String>,
}

impl EncounterDefinition {
    pub fn new(id: impl Into<String>, encounter_type: EncounterType) -> Result<Self, EngineError> {
        let id = id.into();
        NamespacedId::parse(&id)?;
        Ok(Self {
            id,
            encounter_type,
            spawn_groups: Vec::new(),
            scaling: None,
            required_flags: Vec::new(),
            rewards: Vec::new(),
        })
    }
    pub fn with_spawn_group(mut self, group: SpawnGroup) -> Self {
        self.spawn_groups.push(group);
        self
    }
    pub fn with_scaling(mut self, scaling: EncounterScaling) -> Self {
        self.scaling = Some(scaling);
        self
    }
    pub fn requiring_flag(mut self, flag: impl Into<String>) -> Self {
        self.required_flags.push(flag.into());
        self
    }
    pub fn with_reward(mut self, reward_id: impl Into<String>) -> Result<Self, EngineError> {
        let reward_id = reward_id.into();
        NamespacedId::parse(&reward_id)?;
        self.rewards.push(reward_id);
        Ok(self)
    }
    /// Validates definition-level references before any random state is consumed.
    pub fn validate(&self) -> Result<(), EngineError> {
        NamespacedId::parse(&self.id)?;
        let mut group_ids = std::collections::BTreeSet::new();
        for group in &self.spawn_groups {
            NamespacedId::parse(&group.id)?;
            NamespacedId::parse(&group.entity_id)?;
            if group.min_count == 0
                || group.min_count > group.max_count
                || !group_ids.insert(&group.id)
            {
                return Err(invalid(
                    "ENCOUNTER_SPAWN_GROUP_INVALID",
                    format!(
                        "encounter {} has an invalid or duplicate spawn group {}",
                        self.id, group.id
                    ),
                ));
            }
        }
        let mut flags = std::collections::BTreeSet::new();
        if self
            .required_flags
            .iter()
            .any(|flag| flag.trim().is_empty() || !flags.insert(flag))
        {
            return Err(invalid(
                "ENCOUNTER_REQUIRED_FLAG_INVALID",
                format!(
                    "encounter {} has an empty or duplicate required flag",
                    self.id
                ),
            ));
        }
        for reward in &self.rewards {
            NamespacedId::parse(reward)?;
        }
        Ok(())
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn encounter_type(&self) -> &EncounterType {
        &self.encounter_type
    }
    pub fn spawn_groups(&self) -> &[SpawnGroup] {
        &self.spawn_groups
    }
    pub fn rewards(&self) -> &[String] {
        &self.rewards
    }
    pub fn required_flags(&self) -> &[String] {
        &self.required_flags
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SpawnedGroup {
    group_id: String,
    entity_id: String,
    count: u32,
}
impl SpawnedGroup {
    pub fn group_id(&self) -> &str {
        &self.group_id
    }
    pub fn entity_id(&self) -> &str {
        &self.entity_id
    }
    pub fn count(&self) -> u32 {
        self.count
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EncounterStatus {
    Active,
    Completed,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EncounterState {
    encounter_id: String,
    status: EncounterStatus,
    spawned_groups: Vec<SpawnedGroup>,
    party_size: u32,
    completed_tick: Option<u64>,
    failure_reason: Option<String>,
}

impl EncounterState {
    pub fn start(
        definition: &EncounterDefinition,
        party_size: u32,
        rng: &mut DeterministicRng,
    ) -> Result<Self, EngineError> {
        definition.validate()?;
        if party_size == 0 {
            return Err(invalid(
                "ENCOUNTER_PARTY_SIZE_INVALID",
                "party size must be greater than zero",
            ));
        }
        let mut spawned_groups = Vec::with_capacity(definition.spawn_groups.len());
        for group in &definition.spawn_groups {
            let base = rng.range_u32(group.min_count..=group.max_count);
            let count = match &definition.scaling {
                Some(scaling) => scaling.apply(base, party_size)?,
                None => base,
            };
            if count > 0 {
                spawned_groups.push(SpawnedGroup {
                    group_id: group.id.clone(),
                    entity_id: group.entity_id.clone(),
                    count,
                });
            }
        }
        Ok(Self {
            encounter_id: definition.id.clone(),
            status: EncounterStatus::Active,
            spawned_groups,
            party_size,
            completed_tick: None,
            failure_reason: None,
        })
    }
    pub fn encounter_id(&self) -> &str {
        &self.encounter_id
    }
    pub fn status(&self) -> &EncounterStatus {
        &self.status
    }
    pub fn spawned_groups(&self) -> &[SpawnedGroup] {
        &self.spawned_groups
    }
    pub fn party_size(&self) -> u32 {
        self.party_size
    }
    pub fn completed_tick(&self) -> Option<u64> {
        self.completed_tick
    }
    pub fn failure_reason(&self) -> Option<&str> {
        self.failure_reason.as_deref()
    }
    pub fn complete(&mut self, tick: u64) -> Result<(), EngineError> {
        self.finish(EncounterStatus::Completed, tick, None)
    }
    pub fn fail(&mut self, tick: u64, reason: impl Into<String>) -> Result<(), EngineError> {
        let reason = reason.into();
        if reason.trim().is_empty() {
            return Err(invalid(
                "ENCOUNTER_FAILURE_REASON_INVALID",
                "failure reason cannot be empty",
            ));
        }
        self.finish(EncounterStatus::Failed, tick, Some(reason))
    }
    fn finish(
        &mut self,
        status: EncounterStatus,
        tick: u64,
        reason: Option<String>,
    ) -> Result<(), EngineError> {
        if self.status != EncounterStatus::Active {
            return Err(invalid(
                "ENCOUNTER_ALREADY_FINISHED",
                "encounter has already finished",
            ));
        }
        self.status = status;
        self.completed_tick = Some(tick);
        self.failure_reason = reason;
        Ok(())
    }
}

/// Returns whether every required world flag is present and true.
pub fn conditions_met(required_flags: &[String], flags: &BTreeMap<String, bool>) -> bool {
    required_flags
        .iter()
        .all(|flag| flags.get(flag).copied().unwrap_or(false))
}

fn invalid(code: &str, message: impl Into<String>) -> EngineError {
    EngineError::validation(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_spawn_scaling_and_completion_work() {
        let definition = EncounterDefinition::new("game:forest", EncounterType::Combat)
            .unwrap()
            .with_spawn_group(SpawnGroup::new("game:wolves", "game:wolf", 2, 2).unwrap())
            .with_scaling(EncounterScaling::new(1, 0))
            .with_reward("game:fangs")
            .unwrap();
        let mut a = DeterministicRng::seeded(42);
        let mut b = DeterministicRng::seeded(42);
        let mut first = EncounterState::start(&definition, 3, &mut a).unwrap();
        let second = EncounterState::start(&definition, 3, &mut b).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.spawned_groups()[0].count(), 4);
        first.complete(12).unwrap();
        assert_eq!(first.status(), &EncounterStatus::Completed);
        assert!(first.complete(13).is_err());
    }

    #[test]
    fn required_flags_must_all_be_true() {
        let required = vec!["gate_open".into(), "boss_awake".into()];
        let flags = BTreeMap::from([("gate_open".into(), true), ("boss_awake".into(), false)]);
        assert!(!conditions_met(&required, &flags));
    }

    #[test]
    fn invalid_duplicate_spawn_groups_fail_before_rng_is_consumed() {
        let definition = EncounterDefinition::new("game:forest", EncounterType::Combat)
            .unwrap()
            .with_spawn_group(SpawnGroup::new("game:wolves", "game:wolf", 1, 2).unwrap())
            .with_spawn_group(SpawnGroup::new("game:wolves", "game:dire_wolf", 1, 1).unwrap());
        let mut rng = DeterministicRng::seeded(42);
        let initial_state = rng.state();
        assert_eq!(
            definition.validate().unwrap_err().code(),
            "ENCOUNTER_SPAWN_GROUP_INVALID"
        );
        assert_eq!(
            EncounterState::start(&definition, 1, &mut rng)
                .unwrap_err()
                .code(),
            "ENCOUNTER_SPAWN_GROUP_INVALID"
        );
        assert_eq!(rng.state(), initial_state);
    }
}
