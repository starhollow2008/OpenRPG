use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::command::CommandOutcome;
use crate::engine::{EngineError, ModuleRegistrar};
use crate::module::ModuleDescriptor;

/// XP thresholds are cumulative: entry `n - 1` is the total XP needed for level `n`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProgressionConfig {
    thresholds: Vec<u64>,
    skill_points_per_level: u32,
    max_level: Option<u32>,
}

impl ProgressionConfig {
    pub fn new(thresholds: Vec<u64>, skill_points_per_level: u32) -> Result<Self, EngineError> {
        if thresholds.is_empty() || thresholds[0] != 0 {
            return Err(EngineError::validation(
                "PROGRESSION_THRESHOLDS_INVALID",
                "XP thresholds must begin at zero",
            ));
        }
        if thresholds.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(EngineError::validation(
                "PROGRESSION_THRESHOLDS_INVALID",
                "XP thresholds must be strictly increasing",
            ));
        }
        Ok(Self {
            max_level: Some(thresholds.len() as u32),
            thresholds,
            skill_points_per_level,
        })
    }

    pub fn thresholds(&self) -> &[u64] {
        &self.thresholds
    }
    pub fn skill_points_per_level(&self) -> u32 {
        self.skill_points_per_level
    }
    pub fn max_level(&self) -> Option<u32> {
        self.max_level
    }

    pub fn threshold_for_level(&self, level: u32) -> Option<u64> {
        if level == 0 {
            return None;
        }
        self.thresholds.get((level - 1) as usize).copied()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Progression {
    xp: u64,
    level: u32,
    skill_points: u32,
    unlocked_perks: BTreeSet<String>,
    #[serde(default)]
    skill_use: BTreeMap<String, u64>,
    #[serde(default)]
    milestones: BTreeSet<String>,
    #[serde(default)]
    classes: BTreeMap<String, u32>,
    #[serde(default)]
    reputation: BTreeMap<String, i64>,
    #[serde(default)]
    story_flags: BTreeSet<String>,
}

/// Supported ways for a game to award progression.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "model", rename_all = "snake_case")]
pub enum ProgressionModel {
    Xp,
    SkillUse {
        skill_id: String,
        uses_per_point: u64,
    },
    Milestone {
        milestone_id: String,
        skill_points: u32,
    },
    Class {
        class_id: String,
        max_level: u32,
    },
    Multiclass {
        class_caps: BTreeMap<String, u32>,
        max_classes: usize,
    },
    Classless,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "signal", rename_all = "snake_case")]
pub enum ProgressionSignal {
    SkillUse { skill_id: String, amount: u64 },
    Milestone { milestone_id: String },
    ClassLevel { class_id: String, level: u32 },
}

/// Conditions that gate a perk, class, milestone, or other progression unlock.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressionGate {
    pub minimum_level: u32,
    pub required_classes: BTreeSet<String>,
    pub minimum_reputation: BTreeMap<String, i64>,
    pub required_story_flags: BTreeSet<String>,
    pub required_milestones: BTreeSet<String>,
}

impl ProgressionGate {
    pub fn is_met(&self, progression: &Progression) -> bool {
        progression.level >= self.minimum_level
            && self
                .required_classes
                .iter()
                .all(|id| progression.classes.contains_key(id))
            && self.minimum_reputation.iter().all(|(id, min)| {
                progression.reputation.get(id).copied().unwrap_or(i64::MIN) >= *min
            })
            && self
                .required_story_flags
                .is_subset(&progression.story_flags)
            && self.required_milestones.is_subset(&progression.milestones)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressionChange {
    pub xp_awarded: u64,
    pub old_level: u32,
    pub new_level: u32,
    pub levels_gained: u32,
    pub skill_points_gained: u32,
}

impl Progression {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn xp(&self) -> u64 {
        self.xp
    }

    /// Adds XP to the persisted total without choosing a level curve.
    /// Games that award levels should use `award_xp` with their configured curve.
    pub fn add_xp_total(&mut self, amount: u64) -> Result<u64, EngineError> {
        self.xp = self.xp.checked_add(amount).ok_or_else(|| {
            EngineError::validation(
                "PROGRESSION_XP_OVERFLOW",
                "awarded XP exceeds the supported total",
            )
        })?;
        Ok(self.xp)
    }
    pub fn level(&self) -> u32 {
        self.level
    }
    pub fn skill_points(&self) -> u32 {
        self.skill_points
    }
    pub fn unlocked_perks(&self) -> &BTreeSet<String> {
        &self.unlocked_perks
    }

    pub fn skill_use(&self) -> &BTreeMap<String, u64> {
        &self.skill_use
    }
    pub fn milestones(&self) -> &BTreeSet<String> {
        &self.milestones
    }
    pub fn classes(&self) -> &BTreeMap<String, u32> {
        &self.classes
    }
    pub fn reputation(&self) -> &BTreeMap<String, i64> {
        &self.reputation
    }
    pub fn story_flags(&self) -> &BTreeSet<String> {
        &self.story_flags
    }

    pub fn record_skill_use(
        &mut self,
        skill_id: &str,
        amount: u64,
        uses_per_point: u64,
    ) -> Result<u32, EngineError> {
        if skill_id.trim().is_empty() || uses_per_point == 0 {
            return Err(EngineError::validation(
                "PROGRESSION_SKILL_USE_INVALID",
                "skill id and uses per point must be valid",
            ));
        }
        let current = self.skill_use.get(skill_id).copied().unwrap_or(0);
        let total = current.checked_add(amount).ok_or_else(|| {
            EngineError::validation(
                "PROGRESSION_SKILL_USE_OVERFLOW",
                "skill use total overflowed",
            )
        })?;
        let gained = (total / uses_per_point).saturating_sub(current / uses_per_point);
        let gained = u32::try_from(gained).map_err(|_| {
            EngineError::validation(
                "PROGRESSION_SKILL_POINT_OVERFLOW",
                "skill use points exceed supported range",
            )
        })?;
        let points = self.skill_points.checked_add(gained).ok_or_else(|| {
            EngineError::validation(
                "PROGRESSION_SKILL_POINT_OVERFLOW",
                "skill point total exceeds supported range",
            )
        })?;
        self.skill_use.insert(skill_id.to_string(), total);
        self.skill_points = points;
        Ok(gained)
    }

    pub fn award_milestone(
        &mut self,
        milestone_id: &str,
        skill_points: u32,
    ) -> Result<bool, EngineError> {
        if milestone_id.trim().is_empty() {
            return Err(EngineError::validation(
                "PROGRESSION_MILESTONE_INVALID",
                "milestone id cannot be empty",
            ));
        }
        if self.milestones.contains(milestone_id) {
            return Ok(false);
        }
        let points = self.skill_points.checked_add(skill_points).ok_or_else(|| {
            EngineError::validation(
                "PROGRESSION_SKILL_POINT_OVERFLOW",
                "skill point total exceeds supported range",
            )
        })?;
        self.milestones.insert(milestone_id.to_string());
        self.skill_points = points;
        Ok(true)
    }

    pub fn set_class_level(
        &mut self,
        class_id: &str,
        level: u32,
        max_level: u32,
    ) -> Result<(), EngineError> {
        if class_id.trim().is_empty() || max_level == 0 || level > max_level {
            return Err(EngineError::validation(
                "PROGRESSION_CLASS_LEVEL_INVALID",
                "class id, level and class cap are invalid",
            ));
        }
        self.classes.insert(class_id.to_string(), level);
        Ok(())
    }

    pub fn set_reputation(&mut self, faction_id: &str, value: i64) -> Result<(), EngineError> {
        if faction_id.trim().is_empty() {
            return Err(EngineError::validation(
                "PROGRESSION_REPUTATION_INVALID",
                "faction id cannot be empty",
            ));
        }
        self.reputation.insert(faction_id.to_string(), value);
        Ok(())
    }

    pub fn set_story_flag(&mut self, flag: &str, enabled: bool) -> Result<(), EngineError> {
        if flag.trim().is_empty() {
            return Err(EngineError::validation(
                "PROGRESSION_STORY_FLAG_INVALID",
                "story flag cannot be empty",
            ));
        }
        if enabled {
            self.story_flags.insert(flag.to_string());
        } else {
            self.story_flags.remove(flag);
        }
        Ok(())
    }

    pub fn validate_model(&self, model: &ProgressionModel) -> Result<(), EngineError> {
        match model {
            ProgressionModel::Xp | ProgressionModel::Classless => Ok(()),
            ProgressionModel::SkillUse {
                skill_id,
                uses_per_point,
            } if !skill_id.trim().is_empty() && *uses_per_point > 0 => Ok(()),
            ProgressionModel::Milestone { milestone_id, .. } if !milestone_id.trim().is_empty() => {
                Ok(())
            }
            ProgressionModel::Class {
                class_id,
                max_level,
            } if !class_id.trim().is_empty() && *max_level > 0 => Ok(()),
            ProgressionModel::Multiclass {
                class_caps,
                max_classes,
            } if *max_classes > 0
                && !class_caps.is_empty()
                && class_caps.values().all(|cap| *cap > 0) =>
            {
                Ok(())
            }
            _ => Err(EngineError::validation(
                "PROGRESSION_MODEL_INVALID",
                "progression model configuration is invalid",
            )),
        }
    }

    pub fn can_unlock(&self, gate: &ProgressionGate) -> bool {
        gate.is_met(self)
    }

    /// Applies a non-XP progression signal under the selected progression model.
    pub fn apply_signal(
        &mut self,
        model: &ProgressionModel,
        signal: ProgressionSignal,
    ) -> Result<u32, EngineError> {
        self.validate_model(model)?;
        match (model, signal) {
            (
                ProgressionModel::SkillUse {
                    skill_id,
                    uses_per_point,
                },
                ProgressionSignal::SkillUse {
                    skill_id: used,
                    amount,
                },
            ) if skill_id == &used => self.record_skill_use(&used, amount, *uses_per_point),
            (
                ProgressionModel::Milestone {
                    milestone_id,
                    skill_points,
                },
                ProgressionSignal::Milestone {
                    milestone_id: reached,
                },
            ) if milestone_id == &reached => {
                Ok(if self.award_milestone(&reached, *skill_points)? {
                    1
                } else {
                    0
                })
            }
            (
                ProgressionModel::Class {
                    class_id,
                    max_level,
                },
                ProgressionSignal::ClassLevel {
                    class_id: selected,
                    level,
                },
            ) if class_id == &selected => {
                self.set_class_level(&selected, level, *max_level)?;
                Ok(level)
            }
            (
                ProgressionModel::Multiclass {
                    class_caps,
                    max_classes,
                },
                ProgressionSignal::ClassLevel { class_id, level },
            ) => {
                let cap = class_caps.get(&class_id).ok_or_else(|| {
                    EngineError::validation(
                        "PROGRESSION_CLASS_UNKNOWN",
                        format!("class {class_id} is not allowed by this multiclass model"),
                    )
                })?;
                if !self.classes.contains_key(&class_id) && self.classes.len() >= *max_classes {
                    return Err(EngineError::validation(
                        "PROGRESSION_MULTICLASS_LIMIT",
                        "maximum number of classes has been reached",
                    ));
                }
                self.set_class_level(&class_id, level, *cap)?;
                Ok(level)
            }
            (ProgressionModel::Classless, ProgressionSignal::SkillUse { skill_id, amount }) => {
                self.record_skill_use(&skill_id, amount, 1)
            }
            (ProgressionModel::Xp, _) => Err(EngineError::validation(
                "PROGRESSION_SIGNAL_UNSUPPORTED",
                "XP progression advances through award_xp",
            )),
            _ => Err(EngineError::validation(
                "PROGRESSION_SIGNAL_MISMATCH",
                "signal does not match the configured progression model",
            )),
        }
    }

    pub fn award_xp(
        &mut self,
        amount: u64,
        config: &ProgressionConfig,
    ) -> Result<ProgressionChange, EngineError> {
        let new_xp = self.xp.checked_add(amount).ok_or_else(|| {
            EngineError::validation(
                "PROGRESSION_XP_OVERFLOW",
                "awarded XP exceeds the supported total",
            )
        })?;
        let old_level = self.level;
        let mut new_level = self.level.max(1);
        for (index, threshold) in config.thresholds.iter().enumerate() {
            if new_xp >= *threshold {
                new_level = (index + 1) as u32;
            } else {
                break;
            }
        }
        if let Some(max) = config.max_level {
            new_level = new_level.min(max);
        }
        let levels_gained = new_level.saturating_sub(old_level);
        let skill_points_gained = levels_gained
            .checked_mul(config.skill_points_per_level)
            .ok_or_else(|| {
                EngineError::validation(
                    "PROGRESSION_SKILL_POINT_OVERFLOW",
                    "level-up skill points exceed the supported total",
                )
            })?;
        let points = self
            .skill_points
            .checked_add(skill_points_gained)
            .ok_or_else(|| {
                EngineError::validation(
                    "PROGRESSION_SKILL_POINT_OVERFLOW",
                    "skill point total exceeds the supported range",
                )
            })?;
        self.xp = new_xp;
        self.level = new_level;
        self.skill_points = points;
        Ok(ProgressionChange {
            xp_awarded: amount,
            old_level,
            new_level,
            levels_gained,
            skill_points_gained,
        })
    }

    pub fn unlock_perk(&mut self, tree: &SkillTree, perk_id: &str) -> Result<(), EngineError> {
        self.unlock_perk_gated(tree, perk_id, &ProgressionGate::default())
    }

    pub fn unlock_perk_gated(
        &mut self,
        tree: &SkillTree,
        perk_id: &str,
        gate: &ProgressionGate,
    ) -> Result<(), EngineError> {
        if !gate.is_met(self) {
            return Err(EngineError::validation(
                "PERK_PROGRESSION_GATE_UNMET",
                format!(
                    "perk {perk_id} has unmet level, class, reputation, story or milestone requirements"
                ),
            ));
        }
        let node = tree.nodes.get(perk_id).ok_or_else(|| {
            EngineError::validation("PERK_UNKNOWN", format!("perk {perk_id} is not defined"))
        })?;
        if self.unlocked_perks.contains(perk_id) {
            return Err(EngineError::validation(
                "PERK_ALREADY_UNLOCKED",
                format!("perk {perk_id} is already unlocked"),
            ));
        }
        for required in &node.prerequisites {
            if !self.unlocked_perks.contains(required) {
                return Err(EngineError::validation(
                    "PERK_PREREQUISITE_MISSING",
                    format!("perk {perk_id} requires {required}"),
                ));
            }
        }
        if self.skill_points < node.cost {
            return Err(EngineError::validation(
                "PERK_INSUFFICIENT_SKILL_POINTS",
                format!("perk {perk_id} costs {} skill points", node.cost),
            ));
        }
        self.skill_points -= node.cost;
        self.unlocked_perks.insert(perk_id.to_string());
        Ok(())
    }
}

/// Optional progression package registrations for event driven progression.
pub struct ProgressionModule;

impl ProgressionModule {
    pub fn descriptor(model: ProgressionModel) -> ModuleDescriptor {
        ModuleDescriptor::new("openrpg-progression", "0.1.0")
            .on_register(move |registrar| register_progression_module(registrar, model.clone()))
    }
}

pub fn register_progression_module(
    registrar: &mut ModuleRegistrar<'_>,
    model: ProgressionModel,
) -> Result<(), EngineError> {
    registrar
        .commands_mut()
        .register("progression:signal", move |context, command| {
            let value = command
                .payload()
                .get("signal")
                .cloned()
                .unwrap_or_else(|| command.payload().clone());
            let signal: ProgressionSignal = serde_json::from_value(value).map_err(|error| {
                EngineError::validation("PROGRESSION_SIGNAL_INVALID", error.to_string())
            })?;
            context.apply_progression_signal(&model, signal)?;
            Ok(CommandOutcome)
        })?;
    registrar
        .queries_mut()
        .register("progression:state", |context, _| {
            serde_json::to_value(context.progression()).map_err(|error| {
                EngineError::internal("PROGRESSION_STATE_SERIALIZE_FAILED", error.to_string())
            })
        })?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillNode {
    id: String,
    prerequisites: BTreeSet<String>,
    cost: u32,
}

impl SkillNode {
    pub fn new(id: impl Into<String>, cost: u32) -> Self {
        Self {
            id: id.into(),
            prerequisites: BTreeSet::new(),
            cost,
        }
    }
    pub fn requiring(mut self, prerequisite: impl Into<String>) -> Self {
        self.prerequisites.insert(prerequisite.into());
        self
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn prerequisites(&self) -> &BTreeSet<String> {
        &self.prerequisites
    }
    pub fn cost(&self) -> u32 {
        self.cost
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SkillTree {
    nodes: BTreeMap<String, SkillNode>,
}

impl SkillTree {
    pub fn new(nodes: impl IntoIterator<Item = SkillNode>) -> Result<Self, EngineError> {
        let mut tree = Self::default();
        for node in nodes {
            let id = node.id.clone();
            if id.trim().is_empty() || tree.nodes.insert(id.clone(), node).is_some() {
                return Err(EngineError::validation(
                    "SKILL_TREE_NODE_INVALID",
                    format!("skill node {id:?} has an empty or duplicate id"),
                ));
            }
        }
        tree.validate()?;
        Ok(tree)
    }

    pub fn nodes(&self) -> &BTreeMap<String, SkillNode> {
        &self.nodes
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        for (id, node) in &self.nodes {
            for prerequisite in &node.prerequisites {
                if !self.nodes.contains_key(prerequisite) {
                    return Err(EngineError::validation(
                        "SKILL_TREE_PREREQUISITE_UNKNOWN",
                        format!("skill node {id} requires unknown node {prerequisite}"),
                    ));
                }
                if prerequisite == id {
                    return Err(EngineError::validation(
                        "SKILL_TREE_CYCLE",
                        format!("skill node {id} depends on itself"),
                    ));
                }
            }
        }
        let mut visiting = BTreeSet::new();
        let mut visited = BTreeSet::new();
        for id in self.nodes.keys() {
            self.visit(id, &mut visiting, &mut visited)?;
        }
        Ok(())
    }

    fn visit(
        &self,
        id: &str,
        visiting: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
    ) -> Result<(), EngineError> {
        if visited.contains(id) {
            return Ok(());
        }
        if !visiting.insert(id.to_string()) {
            return Err(EngineError::validation(
                "SKILL_TREE_CYCLE",
                format!("skill tree contains a dependency cycle at {id}"),
            ));
        }
        if let Some(node) = self.nodes.get(id) {
            for prerequisite in &node.prerequisites {
                self.visit(prerequisite, visiting, visited)?;
            }
        }
        visiting.remove(id);
        visited.insert(id.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn awards_xp_across_multiple_levels_and_points() {
        let config = ProgressionConfig::new(vec![0, 100, 250, 500], 2).unwrap();
        let mut progression = Progression::new();
        let change = progression.award_xp(260, &config).unwrap();
        assert_eq!(
            (change.old_level, change.new_level, change.levels_gained),
            (0, 3, 3)
        );
        assert_eq!(progression.skill_points(), 6);
    }

    #[test]
    fn validates_and_unlocks_perk_dependencies() {
        let tree = SkillTree::new([
            SkillNode::new("root", 1),
            SkillNode::new("branch", 2).requiring("root"),
        ])
        .unwrap();
        let mut progression = Progression {
            skill_points: 3,
            ..Progression::new()
        };
        assert!(progression.unlock_perk(&tree, "branch").is_err());
        progression.unlock_perk(&tree, "root").unwrap();
        progression.unlock_perk(&tree, "branch").unwrap();
        assert_eq!(progression.skill_points(), 0);
    }

    #[test]
    fn rejects_skill_tree_cycles_and_missing_prerequisites() {
        assert_eq!(
            SkillTree::new([
                SkillNode::new("a", 1).requiring("b"),
                SkillNode::new("b", 1).requiring("a")
            ])
            .unwrap_err()
            .code(),
            "SKILL_TREE_CYCLE"
        );
        assert_eq!(
            SkillTree::new([SkillNode::new("a", 1).requiring("missing")])
                .unwrap_err()
                .code(),
            "SKILL_TREE_PREREQUISITE_UNKNOWN"
        );
    }

    #[test]
    fn skill_use_milestones_classes_and_story_reputation_gates_work() {
        let mut progression = Progression::new();
        let skill_model = ProgressionModel::SkillUse {
            skill_id: "sword".into(),
            uses_per_point: 3,
        };
        assert_eq!(
            progression
                .apply_signal(
                    &skill_model,
                    ProgressionSignal::SkillUse {
                        skill_id: "sword".into(),
                        amount: 5
                    }
                )
                .unwrap(),
            1
        );
        let milestone_model = ProgressionModel::Milestone {
            milestone_id: "dragon".into(),
            skill_points: 2,
        };
        assert_eq!(
            progression
                .apply_signal(
                    &milestone_model,
                    ProgressionSignal::Milestone {
                        milestone_id: "dragon".into()
                    }
                )
                .unwrap(),
            1
        );
        progression.set_reputation("guild", 50).unwrap();
        progression.set_story_flag("crown_restored", true).unwrap();
        let gate = ProgressionGate {
            minimum_level: 0,
            minimum_reputation: BTreeMap::from([("guild".into(), 50)]),
            required_story_flags: BTreeSet::from(["crown_restored".into()]),
            required_milestones: BTreeSet::from(["dragon".into()]),
            ..Default::default()
        };
        assert!(progression.can_unlock(&gate));
        let gated_tree = SkillTree::new([SkillNode::new("guild_oath", 0)]).unwrap();
        progression
            .unlock_perk_gated(&gated_tree, "guild_oath", &gate)
            .unwrap();

        let multiclass = ProgressionModel::Multiclass {
            class_caps: BTreeMap::from([("fighter".into(), 10), ("mage".into(), 8)]),
            max_classes: 2,
        };
        progression
            .apply_signal(
                &multiclass,
                ProgressionSignal::ClassLevel {
                    class_id: "fighter".into(),
                    level: 4,
                },
            )
            .unwrap();
        progression
            .apply_signal(
                &multiclass,
                ProgressionSignal::ClassLevel {
                    class_id: "mage".into(),
                    level: 2,
                },
            )
            .unwrap();
        assert_eq!(
            progression
                .apply_signal(
                    &multiclass,
                    ProgressionSignal::ClassLevel {
                        class_id: "thief".into(),
                        level: 1
                    }
                )
                .unwrap_err()
                .code(),
            "PROGRESSION_CLASS_UNKNOWN"
        );
        assert_eq!(progression.classes().len(), 2);

        let single_class = ProgressionModel::Class {
            class_id: "ranger".into(),
            max_level: 5,
        };
        progression
            .apply_signal(
                &single_class,
                ProgressionSignal::ClassLevel {
                    class_id: "ranger".into(),
                    level: 3,
                },
            )
            .unwrap();
        let classless = ProgressionModel::Classless;
        progression
            .apply_signal(
                &classless,
                ProgressionSignal::SkillUse {
                    skill_id: "alchemy".into(),
                    amount: 2,
                },
            )
            .unwrap();
        assert_eq!(progression.skill_use().get("alchemy"), Some(&2));
    }
}
