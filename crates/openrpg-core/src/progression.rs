use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::engine::EngineError;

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
    pub fn level(&self) -> u32 {
        self.level
    }
    pub fn skill_points(&self) -> u32 {
        self.skill_points
    }
    pub fn unlocked_perks(&self) -> &BTreeSet<String> {
        &self.unlocked_perks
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
}
